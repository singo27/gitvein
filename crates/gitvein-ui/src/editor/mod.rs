//! Minimal document viewer & code editor (`gpui-component` `Editor` + `syntect`)
//! and basic read-only Markdown preview (`TextView::markdown`).

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::input::{
    Editor, EditorState, InputEvent, LineDecoration, LineDecorationCollection,
    LineDecorationProvider, Position,
};
use gpui_component::text::TextView;
use gitvein_config::write_file_atomic_preserving_symlink;
use gitvein_git::is_binary_bytes;
use gitvein_workspace::RepoId;

use crate::theme::{AppearanceSettings, GitVeinColors};

struct HighlightLineProvider {
    row_zero_based: usize,
    primary_hex: u32,
}

impl LineDecorationProvider for HighlightLineProvider {
    fn line_decorations(&self, rows: Range<usize>, _cx: &App) -> Vec<LineDecoration> {
        if rows.contains(&self.row_zero_based) {
            vec![
                LineDecoration::new(self.row_zero_based)
                    .with_background(GitVeinColors::with_alpha(self.primary_hex, 0.22)),
            ]
        } else {
            Vec::new()
        }
    }
}

pub const MAX_EDITABLE_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const TRUNCATED_PREVIEW_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocViewMode {
    Preview,
    Edit,
}

#[derive(Debug, Clone)]
pub enum DocLoadState {
    Loaded,
    Binary {
        size_bytes: u64,
    },
    TooLarge {
        size_bytes: u64,
        truncated_preview: Option<String>,
    },
    Error(String),
}

#[derive(Debug, Clone)]
pub enum DocumentEvent {
    Saved { path: PathBuf },
    OpenRepoGraph(RepoId),
    Toast(String),
}

pub struct DocumentView {
    path: PathBuf,
    rel_path: String,
    title: String,
    repo_id: Option<RepoId>,
    repo_name: Option<String>,
    language: String,
    is_markdown: bool,
    view_mode: DocViewMode,
    load_state: DocLoadState,

    editor_state: Entity<EditorState>,
    highlight_decorations: Option<LineDecorationCollection>,

    saved_content: String,
    last_disk_hash: u64,
    is_dirty: bool,
    soft_wrap: bool,
    external_conflict: bool,
    highlight_line: Option<usize>,

    appearance: AppearanceSettings,
    colors: GitVeinColors,
    preview_scroll: ScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DocumentEvent> for DocumentView {}

impl Focusable for DocumentView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DocumentView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        path: PathBuf,
        rel_path: String,
        repo_id: Option<RepoId>,
        repo_name: Option<String>,
        appearance: AppearanceSettings,
        force_edit: bool,
        jump_line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_path.clone());
        let language = detect_language(&path);
        let is_markdown = language == "markdown";
        let view_mode = if is_markdown && !force_edit && jump_line.is_none() {
            DocViewMode::Preview
        } else {
            DocViewMode::Edit
        };

        let (initial_text, load_state, disk_hash) = read_document_safely(&path);
        let lang_clone = language.clone();
        let init_clone = initial_text.clone();

        let editor_state = cx.new(|cx| {
            let mut st = EditorState::new(window, cx)
                .language(lang_clone)
                .line_number(true)
                .soft_wrap(false)
                .searchable(true)
                .default_value(init_clone);
            if let Some(ln) = jump_line {
                let target = Position::new(ln.saturating_sub(1) as u32, 0);
                st.set_cursor_position(target, window, cx);
            }
            st
        });

        let highlight_decorations = jump_line.map(|ln| {
            let provider: Rc<dyn LineDecorationProvider> = Rc::new(HighlightLineProvider {
                row_zero_based: ln.saturating_sub(1),
                primary_hex: colors.primary,
            });
            editor_state.update(cx, |st, cx| {
                st.create_line_decorations_collection(provider, cx)
            })
        });

        let sub = cx.subscribe_in(&editor_state, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let current = state.read(cx).value();
                let dirty = current.as_ref() != this.saved_content.as_str();
                if this.is_dirty != dirty {
                    this.is_dirty = dirty;
                    cx.notify();
                }
            }
        });

        Self {
            path,
            rel_path,
            title,
            repo_id,
            repo_name,
            language,
            is_markdown,
            view_mode,
            load_state,
            editor_state,
            highlight_decorations,
            saved_content: initial_text,
            last_disk_hash: disk_hash,
            is_dirty: false,
            soft_wrap: false,
            external_conflict: false,
            highlight_line: jump_line,
            appearance,
            colors,
            preview_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![sub],
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn repo_id(&self) -> Option<&RepoId> {
        self.repo_id.as_ref()
    }

    pub fn is_dirty(&self) -> bool {
        self.is_dirty
    }

    pub fn is_markdown(&self) -> bool {
        self.is_markdown
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        if let Some(ln) = self.highlight_line {
            self.apply_highlight_line_decoration(ln, cx);
        }
        cx.notify();
    }

    pub fn toggle_markdown_mode(&mut self, cx: &mut Context<Self>) {
        if !self.is_markdown {
            return;
        }
        self.view_mode = match self.view_mode {
            DocViewMode::Preview => DocViewMode::Edit,
            DocViewMode::Edit => DocViewMode::Preview,
        };
        cx.notify();
    }

    /// Opens `gpui-component`'s native built-in Find / Replace overlay inside `Editor`
    /// (with live match highlighting, Next/Prev navigation, case/word toggles, and Replace).
    pub fn open_find_bar(
        &mut self,
        replace_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return;
        }
        if self.is_markdown && self.view_mode == DocViewMode::Preview {
            self.view_mode = DocViewMode::Edit;
        }
        self.editor_state.update(cx, |st, cx| {
            st.focus(window, cx);
            st.open_search(replace_mode, cx);
        });
        cx.notify();
    }

    pub fn close_find_bar(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = self.editor_state.read(cx).search_session().open;
        if was_open {
            self.editor_state.update(cx, |st, cx| st.close_search(cx));
            cx.notify();
            return true;
        }
        false
    }

    fn apply_highlight_line_decoration(&mut self, line_no: usize, cx: &mut Context<Self>) {
        let provider: Rc<dyn LineDecorationProvider> = Rc::new(HighlightLineProvider {
            row_zero_based: line_no.saturating_sub(1),
            primary_hex: self.colors.primary,
        });
        if let Some(coll) = &self.highlight_decorations {
            coll.set_provider(provider, cx);
        } else {
            let coll = self.editor_state.update(cx, |st, cx| {
                st.create_line_decorations_collection(provider, cx)
            });
            self.highlight_decorations = Some(coll);
        }
    }

    pub fn jump_to_line(
        &mut self,
        line_no: usize,
        force_edit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if force_edit || self.is_markdown {
            self.view_mode = DocViewMode::Edit;
        }
        self.highlight_line = Some(line_no);
        self.apply_highlight_line_decoration(line_no, cx);
        let pos = Position::new(line_no.saturating_sub(1) as u32, 0);
        self.editor_state.update(cx, |state, cx| {
            state.set_cursor_position(pos, window, cx);
            state.focus(window, cx);
        });
        cx.notify();
    }

    /// Applies an in-memory regex replacement (used by workspace Replace All on open dirty buffers).
    pub fn apply_in_memory_replace(
        &mut self,
        re: &regex::Regex,
        replacement: &str,
        use_regex: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return 0;
        }
        let current = self.editor_state.read(cx).value().to_string();
        let count = re.find_iter(&current).count();
        if count == 0 {
            return 0;
        }
        let next = if use_regex {
            re.replace_all(&current, replacement).into_owned()
        } else {
            re.replace_all(&current, regex::NoExpand(replacement))
                .into_owned()
        };
        self.editor_state.update(cx, |state, cx| {
            state.set_value(next, window, cx);
        });
        self.is_dirty = true;
        cx.notify();
        count
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return;
        }
        let content = self.editor_state.read(cx).value().to_string();
        let new_hash = hash_str(&content);
        match write_file_atomic_preserving_symlink(&self.path, content.as_bytes()) {
            Ok(()) => {
                self.saved_content = content;
                self.last_disk_hash = new_hash;
                self.is_dirty = false;
                self.external_conflict = false;
                cx.emit(DocumentEvent::Saved {
                    path: self.path.clone(),
                });
                cx.emit(DocumentEvent::Toast(format!("已保存 {}", self.title)));
                cx.notify();
            }
            Err(err) => {
                cx.emit(DocumentEvent::Toast(format!("保存失败: {err}")));
            }
        }
    }

    /// Handles `WatchSignal::OpenFileModified` for this document on a background thread.
    pub fn handle_external_disk_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (disk_text, load_state, disk_hash) = cx
                .background_executor()
                .spawn(async move { read_document_safely(&path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if disk_hash == doc.last_disk_hash {
                    return;
                }
                if !doc.is_dirty {
                    doc.load_state = load_state;
                    doc.saved_content = disk_text.clone();
                    doc.last_disk_hash = disk_hash;
                    doc.external_conflict = false;
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(disk_text, window, cx);
                    });
                    cx.notify();
                } else {
                    doc.external_conflict = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn reload_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (disk_text, load_state, disk_hash) = read_document_safely(&self.path);
        self.load_state = load_state;
        self.saved_content = disk_text.clone();
        self.last_disk_hash = disk_hash;
        self.is_dirty = false;
        self.external_conflict = false;
        self.editor_state.update(cx, |state, cx| {
            state.set_value(disk_text, window, cx);
        });
        cx.emit(DocumentEvent::Toast(format!("已重新加载 {}", self.title)));
        cx.notify();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let is_dirty = self.is_dirty;
        let is_edit = self.view_mode == DocViewMode::Edit;
        let repo_badge = self
            .repo_id
            .clone()
            .zip(self.repo_name.clone());

        div()
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.card))
            .border_b_1()
            .border_color(rgb(c.border))
            .px_2p5()
            .py_1()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_color(rgb(c.muted_foreground))
                            .child(self.rel_path.clone()),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .flex_shrink_0()
                            .child(self.language.clone()),
                    )
                    .when_some(repo_badge, |this, (rid, rname)| {
                        this.child(
                            div()
                                .id("doc-open-repo-graph")
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.muted_foreground))
                                .hover(move |s| {
                                    s.border_color(rgb(c.primary)).text_color(rgb(c.foreground))
                                })
                                .flex_shrink_0()
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(DocumentEvent::OpenRepoGraph(rid.clone()));
                                }))
                                .child(format!("⎇ {rname}")),
                        )
                    })
                    .when_some(self.highlight_line, |this, ln| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.primary, 0.16))
                                .text_color(rgb(c.foreground))
                                .flex_shrink_0()
                                .child(format!("Ln {ln}")),
                        )
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(if is_dirty {
                                rgb(c.warning)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .child(if is_dirty { "● 未保存" } else { "已保存" }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .when(self.is_markdown, |this| {
                        let is_prev = self.view_mode == DocViewMode::Preview;
                        this.child(
                            div()
                                .flex()
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(rgb(c.border))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .id("doc-mode-preview")
                                        .px_2()
                                        .py_0p5()
                                        .bg(if is_prev {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.background)
                                        })
                                        .text_color(if is_prev {
                                            rgb(c.primary_foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.view_mode = DocViewMode::Preview;
                                            cx.notify();
                                        }))
                                        .child("基础预览"),
                                )
                                .child(
                                    div()
                                        .id("doc-mode-edit")
                                        .px_2()
                                        .py_0p5()
                                        .bg(if !is_prev {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.background)
                                        })
                                        .text_color(if !is_prev {
                                            rgb(c.primary_foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.view_mode = DocViewMode::Edit;
                                            cx.notify();
                                        }))
                                        .child("源码编辑"),
                                ),
                        )
                    })
                    .when(is_edit && matches!(self.load_state, DocLoadState::Loaded), |this| {
                        let wrap = self.soft_wrap;
                        this.child(
                            div()
                                .id("doc-toggle-wrap")
                                .h(px(24.0))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(if wrap {
                                    GitVeinColors::with_alpha(c.primary, 0.16)
                                } else {
                                    rgb(c.background).into()
                                })
                                .border_1()
                                .border_color(if wrap { rgb(c.primary) } else { rgb(c.border) })
                                .text_color(if wrap {
                                    rgb(c.foreground)
                                } else {
                                    rgb(c.muted_foreground)
                                })
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.soft_wrap = !this.soft_wrap;
                                    let wrap = this.soft_wrap;
                                    this.editor_state.update(cx, |st, cx| {
                                        st.set_soft_wrap(wrap, window, cx);
                                    });
                                    cx.notify();
                                }))
                                .child("换行"),
                        )
                        .child({
                            let search_open = self.editor_state.read(cx).search_session().open;
                            div()
                                .id("doc-toggle-find")
                                .h(px(24.0))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(if search_open {
                                    rgb(c.primary)
                                } else {
                                    rgb(c.border)
                                })
                                .text_color(rgb(c.muted_foreground))
                                .hover(move |s| {
                                    s.border_color(rgb(c.primary)).text_color(rgb(c.foreground))
                                })
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.editor_state.read(cx).search_session().open {
                                        this.close_find_bar(cx);
                                    } else {
                                        this.open_find_bar(true, window, cx);
                                    }
                                }))
                                .child("查找/替换")
                        })
                        .child(
                            div()
                                .id("doc-save-btn")
                                .h(px(self.appearance.scale(24.0)))
                                .px_2()
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(if is_dirty { rgb(c.primary) } else { rgb(c.border) })
                                .bg(if is_dirty {
                                    rgb(c.primary)
                                } else {
                                    rgb(c.background)
                                })
                                .text_color(if is_dirty {
                                    rgb(c.primary_foreground)
                                } else {
                                    rgb(c.muted_foreground)
                                })
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                                .child("保存 Ctrl+S"),
                        )
                    }),
            )
    }

    fn render_conflict_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        div()
            .w_full()
            .flex_shrink_0()
            .px_3()
            .py_1p5()
            .bg(GitVeinColors::with_alpha(c.warning, 0.16))
            .border_b_1()
            .border_color(GitVeinColors::with_alpha(c.warning, 0.55))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .text_color(rgb(c.foreground))
                    .child("磁盘文件已被外部修改（本地存在未保存改动）"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("doc-conflict-reload")
                            .px_2()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(rgb(c.warning))
                            .text_color(rgb(c.primary_foreground))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_from_disk(window, cx);
                            }))
                            .child("重新加载放弃本地改动"),
                    )
                    .child(
                        div()
                            .id("doc-conflict-keep")
                            .px_2()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.foreground))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.external_conflict = false;
                                cx.notify();
                            }))
                            .child("忽略并保留当前编辑"),
                    ),
            )
    }
}

impl Render for DocumentView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let current_text = self.editor_state.read(cx).value();

        div()
            .id("document-view-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(c.background))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.render_toolbar(cx))
            .when(self.external_conflict, |this| {
                this.child(self.render_conflict_banner(cx))
            })
            .child(match &self.load_state {
                DocLoadState::Binary { size_bytes } => div()
                    .flex_1()
                    .p_8()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(c.muted_foreground))
                    .child(format!(
                        "检测到二进制文件（{} KB），不支持在文本编辑器中打开。",
                        size_bytes / 1024
                    ))
                    .child(format!("路径: {}", self.path.display()))
                    .into_any_element(),
                DocLoadState::TooLarge {
                    size_bytes,
                    truncated_preview,
                } => {
                    let preview_clone = truncated_preview.clone();
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(
                            div()
                                .p_4()
                                .bg(rgb(c.card))
                                .border_b_1()
                                .border_color(rgb(c.border))
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .child(
                                    div()
                                        .text_color(rgb(c.warning))
                                        .child(format!(
                                            "超大文件保护：文件大小 {:.2} MiB 超过 5 MiB 上限",
                                            *size_bytes as f64 / (1024.0 * 1024.0)
                                        )),
                                )
                                .when(preview_clone.is_none(), |d| {
                                    d.child(
                                        div()
                                            .id("doc-load-truncated")
                                            .px_2()
                                            .py_1()
                                            .rounded(px(4.0))
                                            .bg(rgb(c.background))
                                            .border_1()
                                            .border_color(rgb(c.border))
                                            .hover(move |s| s.border_color(rgb(c.primary)))
                                            .text_color(rgb(c.foreground))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let snippet =
                                                    read_truncated_prefix(&this.path, TRUNCATED_PREVIEW_BYTES);
                                                if let DocLoadState::TooLarge {
                                                    truncated_preview, ..
                                                } = &mut this.load_state
                                                {
                                                    *truncated_preview = Some(snippet);
                                                }
                                                cx.notify();
                                            }))
                                            .child("只读截断预览前 64KB"),
                                    )
                                }),
                        )
                        .when_some(preview_clone, |this, snippet| {
                            this.child(
                                div()
                                    .id("doc-truncated-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_scroll()
                                    .p_4()
                                    .text_size(px(self.appearance.effective_code_px))
                                    .line_height(px(self.appearance.code_line_height_px))
                                    .when_some(self.appearance.mono_font_family.clone(), |d, f| {
                                        d.font_family(f)
                                    })
                                    .text_color(rgb(c.foreground))
                                    .child(SharedString::from(snippet)),
                            )
                        })
                        .into_any_element()
                }
                DocLoadState::Error(msg) => div()
                    .flex_1()
                    .p_6()
                    .text_xs()
                    .text_color(rgb(c.error))
                    .child(format!("无法打开文件: {msg}"))
                    .into_any_element(),
                DocLoadState::Loaded => {
                    if self.is_markdown && self.view_mode == DocViewMode::Preview {
                        let md_id = SharedString::from(format!("md-preview-{}", self.path.display()));
                        div()
                            .id("markdown-preview-scroll")
                            .track_scroll(&self.preview_scroll)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_6()
                            .text_size(px(self.appearance.effective_code_px))
                            .child(
                                div().max_w(px(self.appearance.scale(820.0))).child(
                                    TextView::markdown(md_id, current_text)
                                        .selectable(true),
                                ),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .child(
                                Editor::new(&self.editor_state)
                                    .h(gpui::relative(1.0))
                                    .bordered(false),
                            )
                            .into_any_element()
                    }
                }
            })
    }
}

fn read_document_safely(path: &Path) -> (String, DocLoadState, u64) {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(err) => return (String::new(), DocLoadState::Error(err.to_string()), 0),
    };
    let size = meta.len();
    if size > MAX_EDITABLE_FILE_BYTES {
        return (
            String::new(),
            DocLoadState::TooLarge {
                size_bytes: size,
                truncated_preview: None,
            },
            0,
        );
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(err) => return (String::new(), DocLoadState::Error(err.to_string()), 0),
    };
    if is_binary_bytes(&bytes) {
        return (String::new(), DocLoadState::Binary { size_bytes: size }, 0);
    }
    match String::from_utf8(bytes) {
        Ok(text) => {
            let h = hash_str(&text);
            (text, DocLoadState::Loaded, h)
        }
        Err(_) => (String::new(), DocLoadState::Binary { size_bytes: size }, 0),
    }
}

fn read_truncated_prefix(path: &Path, limit: usize) -> String {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return "无法读取文件".to_string();
    };
    let mut buf = vec![0u8; limit];
    let n = file.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    String::from_utf8_lossy(&buf).into_owned()
}

fn hash_str(s: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

pub fn detect_language(path: &Path) -> String {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_lowercase();
        match lower.as_str() {
            "makefile" | "gnumakefile" => return "makefile".to_string(),
            "dockerfile" => return "dockerfile".to_string(),
            "cargo.lock" => return "toml".to_string(),
            _ => {}
        }
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .as_deref()
    {
        Some("rs") => "rust",
        Some("md" | "markdown") => "markdown",
        Some("ts" | "mts" | "cts") => "typescript",
        Some("tsx") => "tsx",
        Some("js" | "mjs" | "cjs") => "javascript",
        Some("jsx") => "jsx",
        Some("py") => "python",
        Some("go") => "go",
        Some("toml") => "toml",
        Some("json" | "code-workspace") => "json",
        Some("yaml" | "yml") => "yaml",
        Some("sh" | "bash" | "zsh") => "bash",
        Some("html" | "htm") => "html",
        Some("css") => "css",
        Some("scss") => "scss",
        Some("sql") => "sql",
        Some("c" | "h") => "c",
        Some("cc" | "cpp" | "cxx" | "hpp") => "cpp",
        Some("java") => "java",
        Some("kt" | "kts") => "kotlin",
        Some("xml" | "svg") => "xml",
        Some("ini" | "cfg" | "conf") => "ini",
        Some("diff" | "patch") => "diff",
        _ => "plaintext",
    }
    .to_string()
}
