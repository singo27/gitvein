//! Minimal document viewer & code editor (`gpui-component` `Editor` + `syntect`)
//! and basic read-only Markdown preview (`TextView::markdown`).

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gitvein_config::write_file_atomic_preserving_symlink;
use gitvein_git::decode_text_bytes;
use gitvein_workspace::RepoId;
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels,
    Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled,
    Subscription, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_component::input::{
    Copy, Cut, Editor, EditorState, InputEvent, LineDecoration, LineDecorationCollection,
    LineDecorationProvider, Paste, Position, SelectAll,
};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::native_menu::NativeMenu;
use gpui_component::text::TextView;

use crate::context_menu::{ContextTarget, format_path_line};
use crate::i18n::{UiLocale, fmt_shortcut, strings};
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
    Loading,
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

/// Separate typed close request emitted by the dock panel tab `×` button so
/// close handling can intercept dirty documents without modifying `DocumentEvent`.
#[derive(Debug, Clone)]
pub struct DocumentCloseRequest(pub PathBuf);

/// Separate typed save-completion event emitted after an asynchronous save finishes,
/// allowing dirty-save confirmation dialogs to resume workspace switches or tab closes.
#[derive(Debug, Clone)]
pub struct DocumentSaveResult {
    pub path: PathBuf,
    pub ok: bool,
}

/// Menu builder closure type used by [`DocumentContextMenuRequest`].
pub type DocumentContextMenuBuilder =
    Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static>;

/// Request to open the window-level single-instance themed `PopupMenu` for the Code Editor
/// or Markdown Preview surface (SDD-08 §2.3 & §3.4).
pub struct DocumentContextMenuRequest {
    pub position: Point<Pixels>,
    pub target: ContextTarget,
    pub builder: DocumentContextMenuBuilder,
}

/// Request to open the window-level themed `PopupMenu` for this Document Dock tab (SDD-08 §3.3).
#[derive(Debug, Clone)]
pub struct DocumentTabContextMenuRequest {
    pub path: PathBuf,
    pub position: Point<Pixels>,
}

/// Request to open Git File History for this document inside its owning repository.
#[derive(Debug, Clone)]
pub struct DocumentOpenFileHistoryRequest {
    pub repo_id: RepoId,
    pub rel_path: String,
}

/// Localized toast notification request emitted by editor/preview context menu actions.
#[derive(Debug, Clone)]
pub struct DocumentToastRequest(pub String);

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
    saving: bool,
    loading_preview: bool,
    load_generation: u64,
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
impl EventEmitter<DocumentCloseRequest> for DocumentView {}
impl EventEmitter<DocumentSaveResult> for DocumentView {}
impl EventEmitter<DocumentContextMenuRequest> for DocumentView {}
impl EventEmitter<DocumentTabContextMenuRequest> for DocumentView {}
impl EventEmitter<DocumentOpenFileHistoryRequest> for DocumentView {}
impl EventEmitter<DocumentToastRequest> for DocumentView {}
impl EventEmitter<PanelEvent> for DocumentView {}

impl Focusable for DocumentView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for DocumentView {
    fn panel_name(&self) -> &'static str {
        "DocumentView"
    }

    fn closable(&self, _cx: &App) -> bool {
        // Prevent DockArea / DockSkin from bypassing dirty-save prompts.
        false
    }

    fn zoomable(&self, _cx: &App) -> bool {
        true
    }

    fn dump(&self, _cx: &App) -> PanelState {
        PanelState {
            panel_name: self.panel_name().into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({
                "path": self.path.to_string_lossy()
            })),
        }
    }
}

impl Panel for DocumentView {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        None
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    fn title_bar(&self, _cx: &App) -> bool {
        true
    }

    fn title(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let icon = if self.is_markdown { "◈" } else { "◇" };
        let close_id = SharedString::from(format!("doc-tab-close-{}", self.path.display()));
        let close_path = self.path.clone();
        let tab_path = self.path.clone();

        div()
            .flex()
            .items_center()
            .gap_1p5()
            .text_xs()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(DocumentTabContextMenuRequest {
                        path: tab_path.clone(),
                        position: ev.position,
                    });
                }),
            )
            .child(div().text_color(rgb(c.muted_foreground)).child(icon))
            .child(
                div()
                    .text_color(rgb(c.foreground))
                    .child(self.title.clone()),
            )
            .when(self.is_dirty, |this| {
                this.child(div().text_color(rgb(c.warning)).child("●"))
            })
            .child(
                div()
                    .id(close_id)
                    .px_1()
                    .rounded(px(3.0))
                    .text_color(rgb(c.muted_foreground))
                    .hover(move |s| {
                        s.bg(GitVeinColors::with_alpha(c.foreground, 0.12))
                            .text_color(rgb(c.foreground))
                    })
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DocumentCloseRequest(close_path.clone()));
                    }))
                    .child("×"),
            )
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

        let lang_clone = language.clone();
        let editor_state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang_clone)
                .line_number(true)
                .soft_wrap(false)
                .searchable(true)
        });

        let sub = cx.subscribe_in(&editor_state, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) && matches!(this.load_state, DocLoadState::Loaded) {
                let current = state.read(cx).value();
                let dirty = current.as_ref() != this.saved_content.as_str();
                if this.is_dirty != dirty {
                    this.is_dirty = dirty;
                    cx.notify();
                }
            }
        });

        let load_generation = 1u64;
        let load_path = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (disk_text, load_state, disk_hash) = cx
                .background_executor()
                .spawn(async move { read_document_safely(&load_path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != load_generation {
                    return;
                }
                doc.load_state = load_state;
                doc.saved_content = disk_text.clone();
                doc.last_disk_hash = disk_hash;
                doc.is_dirty = false;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(disk_text, window, cx);
                    });
                    if let Some(ln) = doc.highlight_line {
                        doc.apply_highlight_line_decoration(ln, cx);
                        let pos = Position::new(ln.saturating_sub(1) as u32, 0);
                        doc.editor_state.update(cx, |state, cx| {
                            state.set_cursor_position(pos, window, cx);
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();

        Self {
            path,
            rel_path,
            title,
            repo_id,
            repo_name,
            language,
            is_markdown,
            view_mode,
            load_state: DocLoadState::Loading,
            editor_state,
            highlight_decorations: None,
            saved_content: String::new(),
            last_disk_hash: 0,
            is_dirty: false,
            saving: false,
            loading_preview: false,
            load_generation,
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

    pub fn rel_path(&self) -> &str {
        &self.rel_path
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

    pub fn is_saving(&self) -> bool {
        self.saving
    }

    pub fn is_markdown(&self) -> bool {
        self.is_markdown
    }

    pub fn view_mode(&self) -> DocViewMode {
        self.view_mode
    }

    pub fn is_loaded(&self) -> bool {
        matches!(self.load_state, DocLoadState::Loaded)
    }

    /// Migrates this open document to a new path after a File Tree rename while preserving
    /// its in-memory text buffer, dirty flag, cursor/selection, and Undo history.
    pub fn relocate_path(
        &mut self,
        new_path: PathBuf,
        new_rel_path: String,
        new_repo_id: Option<RepoId>,
        new_repo_name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let new_title = new_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| new_rel_path.clone());
        let new_language = detect_language(&new_path);
        let new_is_markdown = new_language == "markdown";

        self.path = new_path;
        self.rel_path = new_rel_path;
        self.title = new_title;
        self.repo_id = new_repo_id;
        self.repo_name = new_repo_name;

        if self.language != new_language {
            self.language = new_language.clone();
            self.editor_state.update(cx, |state, cx| {
                state.set_highlighter(new_language, cx);
            });
        }

        self.is_markdown = new_is_markdown;
        if !self.is_markdown && self.view_mode == DocViewMode::Preview {
            self.view_mode = DocViewMode::Edit;
        }
        cx.notify();
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        if matches!(self.load_state, DocLoadState::Loaded) {
            if let Some(ln) = self.highlight_line {
                self.apply_highlight_line_decoration(ln, cx);
            }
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
        if matches!(self.load_state, DocLoadState::Loaded) {
            self.apply_highlight_line_decoration(line_no, cx);
            let pos = Position::new(line_no.saturating_sub(1) as u32, 0);
            self.editor_state.update(cx, |state, cx| {
                state.set_cursor_position(pos, window, cx);
                state.focus(window, cx);
            });
        }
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

    /// Saves the document asynchronously on a background thread and emits both
    /// `DocumentEvent::Saved` (on success) and `DocumentSaveResult`.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            cx.emit(DocumentSaveResult {
                path: self.path.clone(),
                ok: false,
            });
            return;
        }
        if self.saving {
            return;
        }
        let content = self.editor_state.read(cx).value().to_string();
        let new_hash = hash_str(&content);
        let path = self.path.clone();
        let bytes = content.as_bytes().to_vec();
        self.saving = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let write_res = cx
                .background_executor()
                .spawn(async move { write_file_atomic_preserving_symlink(&path, &bytes) })
                .await;

            let _ = this.update(cx, |doc, cx| {
                doc.saving = false;
                let locale = doc.appearance.locale;
                match write_res {
                    Ok(()) => {
                        let current_now = doc.editor_state.read(cx).value();
                        doc.saved_content = content;
                        doc.last_disk_hash = new_hash;
                        doc.is_dirty = current_now.as_ref() != doc.saved_content.as_str();
                        doc.external_conflict = false;
                        cx.emit(DocumentEvent::Saved {
                            path: doc.path.clone(),
                        });
                        cx.emit(DocumentSaveResult {
                            path: doc.path.clone(),
                            ok: true,
                        });
                        let toast = match locale {
                            UiLocale::ZhCn => format!("已保存 {}", doc.title),
                            UiLocale::EnUs => format!("Saved {}", doc.title),
                        };
                        cx.emit(DocumentEvent::Toast(toast));
                    }
                    Err(err) => {
                        cx.emit(DocumentSaveResult {
                            path: doc.path.clone(),
                            ok: false,
                        });
                        let toast = match locale {
                            UiLocale::ZhCn => format!("保存失败: {err}"),
                            UiLocale::EnUs => format!("Save failed: {err}"),
                        };
                        cx.emit(DocumentEvent::Toast(toast));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Convenience alias for `save` accepting `&mut Window` for callers holding a window reference.
    pub fn save_with_result(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.save(cx);
    }

    /// Handles `WatchSignal::OpenFileModified` for this document on a background thread.
    pub fn handle_external_disk_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let path = self.path.clone();
        let gen = self.load_generation;
        cx.spawn_in(window, async move |this, cx| {
            let (disk_text, load_state, disk_hash) = cx
                .background_executor()
                .spawn(async move { read_document_safely(&path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != gen || doc.saving {
                    return;
                }
                if disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Loaded)
                    && matches!(load_state, DocLoadState::Loaded)
                {
                    return;
                }
                if !doc.is_dirty {
                    doc.load_state = load_state;
                    doc.saved_content = disk_text.clone();
                    doc.last_disk_hash = disk_hash;
                    doc.external_conflict = false;
                    if matches!(doc.load_state, DocLoadState::Loaded) {
                        doc.editor_state.update(cx, |state, cx| {
                            state.set_value(disk_text, window, cx);
                        });
                    }
                    cx.notify();
                } else {
                    doc.external_conflict = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reloads the file asynchronously from disk when the buffer is clean (used by workspace
    /// Replace All to refresh open clean editors immediately even in `GitOnlyFallback` mode).
    pub fn reload_if_clean(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_dirty || self.saving {
            return;
        }
        self.load_generation = self.load_generation.wrapping_add(1);
        let gen = self.load_generation;
        let path = self.path.clone();

        cx.spawn_in(window, async move |this, cx| {
            let (disk_text, load_state, disk_hash) = cx
                .background_executor()
                .spawn(async move { read_document_safely(&path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != gen || doc.is_dirty || doc.saving {
                    return;
                }
                if disk_hash == doc.last_disk_hash
                    && matches!(doc.load_state, DocLoadState::Loaded)
                    && matches!(load_state, DocLoadState::Loaded)
                {
                    return;
                }
                doc.load_state = load_state;
                doc.saved_content = disk_text.clone();
                doc.last_disk_hash = disk_hash;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(disk_text, window, cx);
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let gen = self.load_generation;
        let path = self.path.clone();

        cx.spawn_in(window, async move |this, cx| {
            let (disk_text, load_state, disk_hash) = cx
                .background_executor()
                .spawn(async move { read_document_safely(&path) })
                .await;

            let _ = this.update_in(cx, |doc, window, cx| {
                if doc.load_generation != gen {
                    return;
                }
                doc.load_state = load_state;
                doc.saved_content = disk_text.clone();
                doc.last_disk_hash = disk_hash;
                doc.is_dirty = false;
                doc.external_conflict = false;
                if matches!(doc.load_state, DocLoadState::Loaded) {
                    doc.editor_state.update(cx, |state, cx| {
                        state.set_value(disk_text, window, cx);
                    });
                }
                let toast = match doc.appearance.locale {
                    UiLocale::ZhCn => format!("已重新加载 {}", doc.title),
                    UiLocale::EnUs => format!("Reloaded {}", doc.title),
                };
                cx.emit(DocumentEvent::Toast(toast));
                cx.notify();
            });
        })
        .detach();
    }

    fn load_truncated_preview(&mut self, cx: &mut Context<Self>) {
        if self.loading_preview {
            return;
        }
        self.loading_preview = true;
        let path = self.path.clone();
        let gen = self.load_generation;
        let locale = self.appearance.locale;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let snippet = cx
                .background_executor()
                .spawn(async move { read_truncated_prefix(&path, TRUNCATED_PREVIEW_BYTES, locale) })
                .await;

            let _ = this.update(cx, |doc, cx| {
                doc.loading_preview = false;
                if doc.load_generation != gen {
                    return;
                }
                if let DocLoadState::TooLarge {
                    truncated_preview, ..
                } = &mut doc.load_state
                {
                    *truncated_preview = Some(snippet);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let is_dirty = self.is_dirty;
        let is_saving = self.saving;
        let is_edit = self.view_mode == DocViewMode::Edit;
        let repo_badge = self.repo_id.clone().zip(self.repo_name.clone());
        let save_shortcut = fmt_shortcut("S");

        let status_label = if matches!(self.load_state, DocLoadState::Loading) {
            match locale {
                UiLocale::ZhCn => "加载中...".to_string(),
                UiLocale::EnUs => "Loading...".to_string(),
            }
        } else if is_saving {
            match locale {
                UiLocale::ZhCn => "保存中...".to_string(),
                UiLocale::EnUs => "Saving...".to_string(),
            }
        } else if is_dirty {
            format!("● {}", s.editor.unsaved_indicator)
        } else {
            match locale {
                UiLocale::ZhCn => "已保存".to_string(),
                UiLocale::EnUs => "Saved".to_string(),
            }
        };

        let save_btn_label = if is_saving {
            match locale {
                UiLocale::ZhCn => "保存中...".to_string(),
                UiLocale::EnUs => "Saving...".to_string(),
            }
        } else {
            format!("{} {save_shortcut}", s.editor.save)
        };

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
                                .hover(move |st| {
                                    st.border_color(rgb(c.primary)).text_color(rgb(c.foreground))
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
                            .child(status_label),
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
                                        .child(s.editor.basic_preview),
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
                                        .child(s.editor.source_edit),
                                ),
                        )
                    })
                    .when(
                        is_edit && matches!(self.load_state, DocLoadState::Loaded),
                        |this| {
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
                                    .border_color(if wrap {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.border)
                                    })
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
                                    .child(s.editor.word_wrap),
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
                                    .hover(move |st| {
                                        st.border_color(rgb(c.primary))
                                            .text_color(rgb(c.foreground))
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
                                    .child(s.editor.find_replace)
                            })
                            .child(
                                div()
                                    .id("doc-save-btn")
                                    .h(px(self.appearance.scale(24.0)))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(if is_dirty {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.border)
                                    })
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
                                    .child(save_btn_label),
                            )
                        },
                    ),
            )
    }

    /// Opens the appropriate themed context menu (Markdown Preview or Code Editor) at `position`
    /// for keyboard (`Shift+F10`) or programmatic invocation.
    pub fn open_context_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return;
        }
        if self.is_markdown && self.view_mode == DocViewMode::Preview {
            self.open_markdown_preview_context_menu(position, window, cx);
        } else {
            self.open_editor_context_menu(position, cx);
        }
    }

    fn open_editor_context_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return;
        }

        let (capabilities, hit, editor_focus) = {
            let state = self.editor_state.read(cx);
            let hit = state.hit_test(position).or_else(|| state.context_menu_hit());
            (
                state.context_menu_capabilities(),
                hit,
                state.focus_handle(cx),
            )
        };
        let line = hit.and_then(|h| h.row).map(|r| r + 1);

        let target = ContextTarget::EditorText {
            path: self.path.clone(),
            line,
            is_markdown: self.is_markdown,
            is_dirty: self.is_dirty,
        };

        let locale = self.appearance.locale;
        let is_dirty = self.is_dirty;
        let is_saving = self.saving;
        let is_markdown = self.is_markdown;
        let path = self.path.clone();
        let rel_path = self.rel_path.clone();
        let repo_id = self.repo_id.clone();
        let doc = cx.weak_entity();
        let editor_state = self.editor_state.clone();

        let builder = Rc::new(
            move |menu: PopupMenu, _window: &mut Window, cx: &mut Context<PopupMenu>| {
                let s = strings(locale);
                let cm = s.context_menu;

                // Keep the editor's selection visibly highlighted while our themed PopupMenu is focused.
                let menu_focus = menu.focus_handle(cx);
                editor_state.update(cx, |state, cx| {
                    state.set_selection_focus(Some(menu_focus), cx);
                });

                let editable = capabilities.is_editable();
                let copyable = capabilities.is_copyable();
                let disabled = capabilities.is_disabled();

                let mut menu = menu
                    .action_context(editor_focus.clone())
                    .menu_with_disabled(cm.cut, Box::new(Cut), !(editable && copyable))
                    .menu_with_disabled(cm.copy, Box::new(Copy), !copyable)
                    .menu_with_disabled(cm.paste, Box::new(Paste), !editable)
                    .menu_with_disabled(cm.select_all, Box::new(SelectAll), disabled)
                    .separator();

                // Save
                let doc_save = doc.clone();
                menu = menu.item(
                    PopupMenuItem::new(cm.save)
                        .disabled(!is_dirty || is_saving)
                        .on_click(move |_, _, cx| {
                            let _ = doc_save.update(cx, |this, cx| this.save(cx));
                        }),
                );

                // Find
                let doc_find = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.find).on_click(move |_, window, cx| {
                    let _ = doc_find.update(cx, |this, cx| {
                        this.open_find_bar(false, window, cx);
                    });
                }));

                // Replace
                let doc_replace = doc.clone();
                menu = menu.item(
                    PopupMenuItem::new(cm.replace).on_click(move |_, window, cx| {
                        let _ = doc_replace.update(cx, |this, cx| {
                            this.open_find_bar(true, window, cx);
                        });
                    }),
                );

                // Markdown: Switch to Preview Mode
                if is_markdown {
                    let doc_preview = doc.clone();
                    menu = menu.item(PopupMenuItem::new(cm.switch_to_preview).on_click(
                        move |_, _, cx| {
                            let _ = doc_preview.update(cx, |this, cx| {
                                this.view_mode = DocViewMode::Preview;
                                cx.notify();
                            });
                        },
                    ));
                }

                menu = menu.separator();

                // Copy path:line reference when cursor/click hit a line
                if let Some(line_no) = line {
                    let ref_text = format_path_line(&rel_path, line_no);
                    let doc_toast = doc.clone();
                    menu = menu.item(PopupMenuItem::new(cm.copy_path_line).on_click(
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(ref_text.clone()));
                            let _ = doc_toast.update(cx, |_, cx| {
                                cx.emit(DocumentToastRequest(cm.toast_copied_path_line.to_string()));
                            });
                        },
                    ));
                }

                // View File Git History (when document belongs to a Git repository)
                if let Some(rid) = repo_id.clone() {
                    let history_rel = rel_path.clone();
                    let doc_hist = doc.clone();
                    menu = menu.item(PopupMenuItem::new(cm.view_file_git_history).on_click(
                        move |_, _, cx| {
                            let _ = doc_hist.update(cx, |_, cx| {
                                cx.emit(DocumentOpenFileHistoryRequest {
                                    repo_id: rid.clone(),
                                    rel_path: history_rel.clone(),
                                });
                            });
                        },
                    ));
                }

                // Copy Relative Path
                let rel_copy = rel_path.clone();
                let doc_rel = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_relative_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(rel_copy.clone()));
                        let _ = doc_rel.update(cx, |_, cx| {
                            cx.emit(DocumentToastRequest(cm.toast_copied_path.to_string()));
                        });
                    },
                ));

                // Copy Absolute Path
                let abs_copy = path.to_string_lossy().into_owned();
                let doc_abs = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_absolute_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                        let _ = doc_abs.update(cx, |_, cx| {
                            cx.emit(DocumentToastRequest(cm.toast_copied_path.to_string()));
                        });
                    },
                ));

                // Reveal in System
                let reveal_path = path.clone();
                menu = menu.item(PopupMenuItem::new(cm.reveal_in_file_manager).on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&reveal_path);
                    },
                ));

                menu
            },
        );

        cx.emit(DocumentContextMenuRequest {
            position,
            target,
            builder,
        });
    }

    fn open_markdown_preview_context_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.load_state, DocLoadState::Loaded) {
            return;
        }

        let target = ContextTarget::MarkdownPreview {
            path: self.path.clone(),
        };

        // Preserve focus on TextView (when inside this DocumentView) so dispatching `Copy`
        // copies the user's current Markdown preview selection without leaking to another pane.
        let copy_action_target = window
            .focused(cx)
            .filter(|_| self.focus_handle.contains_focused(window, cx))
            .unwrap_or_else(|| self.focus_handle.clone());

        let locale = self.appearance.locale;
        let path = self.path.clone();
        let rel_path = self.rel_path.clone();
        let repo_id = self.repo_id.clone();
        let doc = cx.weak_entity();
        let editor_state = self.editor_state.clone();

        let builder = Rc::new(
            move |menu: PopupMenu, _window: &mut Window, _cx: &mut Context<PopupMenu>| {
                let s = strings(locale);
                let cm = s.context_menu;

                let mut menu = menu
                    .action_context(copy_action_target.clone())
                    .menu(cm.copy_selected_text, Box::new(Copy));

                // Copy All Markdown Source
                let ed_copy = editor_state.clone();
                let doc_copy = doc.clone();
                menu = menu
                    .item(PopupMenuItem::new(cm.copy_all_markdown).on_click(move |_, _, cx| {
                        let source = ed_copy.read(cx).value().to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(source));
                        let _ = doc_copy.update(cx, |_, cx| {
                            cx.emit(DocumentToastRequest(cm.toast_copied.to_string()));
                        });
                    }))
                    .separator();

                // Switch to Source Editor
                let doc_edit = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.switch_to_source).on_click(
                    move |_, window, cx| {
                        let _ = doc_edit.update(cx, |this, cx| {
                            this.view_mode = DocViewMode::Edit;
                            this.editor_state.update(cx, |st, cx| st.focus(window, cx));
                            cx.notify();
                        });
                    },
                ));

                // View File Git History (when document belongs to a Git repository)
                if let Some(rid) = repo_id.clone() {
                    let history_rel = rel_path.clone();
                    let doc_hist = doc.clone();
                    menu = menu.item(PopupMenuItem::new(cm.view_file_git_history).on_click(
                        move |_, _, cx| {
                            let _ = doc_hist.update(cx, |_, cx| {
                                cx.emit(DocumentOpenFileHistoryRequest {
                                    repo_id: rid.clone(),
                                    rel_path: history_rel.clone(),
                                });
                            });
                        },
                    ));
                }

                // Copy Relative Path
                let rel_copy = rel_path.clone();
                let doc_rel = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_relative_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(rel_copy.clone()));
                        let _ = doc_rel.update(cx, |_, cx| {
                            cx.emit(DocumentToastRequest(cm.toast_copied_path.to_string()));
                        });
                    },
                ));

                // Copy Absolute Path
                let abs_copy = path.to_string_lossy().into_owned();
                let doc_abs = doc.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_absolute_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                        let _ = doc_abs.update(cx, |_, cx| {
                            cx.emit(DocumentToastRequest(cm.toast_copied_path.to_string()));
                        });
                    },
                ));

                // Reveal in System
                let reveal_path = path.clone();
                menu = menu.item(PopupMenuItem::new(cm.reveal_in_file_manager).on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&reveal_path);
                    },
                ));

                menu
            },
        );

        cx.emit(DocumentContextMenuRequest {
            position,
            target,
            builder,
        });
    }

    fn render_conflict_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let s = strings(self.appearance.locale);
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
                    .child(s.editor.external_conflict_banner),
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
                            .child(s.editor.reload_discard_local),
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
                            .child(s.editor.ignore_keep_local),
                    ),
            )
    }
}

impl Render for DocumentView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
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
                DocLoadState::Loading => div()
                    .flex_1()
                    .p_8()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(c.muted_foreground))
                    .child(match locale {
                        UiLocale::ZhCn => format!("正在读取 {}...", self.title),
                        UiLocale::EnUs => format!("Loading {}...", self.title),
                    })
                    .into_any_element(),
                DocLoadState::Binary { size_bytes } => {
                    let msg = match locale {
                        UiLocale::ZhCn => format!(
                            "检测到二进制文件（{} KB），不支持在文本编辑器中打开。",
                            size_bytes / 1024
                        ),
                        UiLocale::EnUs => format!(
                            "Binary file detected ({} KB); cannot be opened in the text editor.",
                            size_bytes / 1024
                        ),
                    };
                    let path_line = match locale {
                        UiLocale::ZhCn => format!("路径: {}", self.path.display()),
                        UiLocale::EnUs => format!("Path: {}", self.path.display()),
                    };
                    div()
                        .flex_1()
                        .p_8()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_xs()
                        .text_color(rgb(c.muted_foreground))
                        .child(msg)
                        .child(path_line)
                        .into_any_element()
                }
                DocLoadState::TooLarge {
                    size_bytes,
                    truncated_preview,
                } => {
                    let preview_clone = truncated_preview.clone();
                    let loading_preview = self.loading_preview;
                    let mib = *size_bytes as f64 / (1024.0 * 1024.0);
                    let banner_msg = match locale {
                        UiLocale::ZhCn => {
                            format!("超大文件保护：文件大小 {mib:.2} MiB 超过 5 MiB 上限")
                        }
                        UiLocale::EnUs => {
                            format!("Large file guard: {mib:.2} MiB exceeds the 5 MiB limit")
                        }
                    };
                    let preview_btn_label = if loading_preview {
                        match locale {
                            UiLocale::ZhCn => "正在读取前 64KB...",
                            UiLocale::EnUs => "Loading first 64KB...",
                        }
                    } else {
                        s.editor.truncated_readonly_preview
                    };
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
                                .child(div().text_color(rgb(c.warning)).child(banner_msg))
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
                                            .hover(move |st| st.border_color(rgb(c.primary)))
                                            .text_color(rgb(c.foreground))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.load_truncated_preview(cx);
                                            }))
                                            .child(preview_btn_label),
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
                DocLoadState::Error(msg) => {
                    let err_line = match locale {
                        UiLocale::ZhCn => format!("无法打开文件: {msg}"),
                        UiLocale::EnUs => format!("Unable to open file: {msg}"),
                    };
                    div()
                        .flex_1()
                        .p_6()
                        .text_xs()
                        .text_color(rgb(c.error))
                        .child(err_line)
                        .into_any_element()
                }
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
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.open_markdown_preview_context_menu(
                                        ev.position,
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .child(
                                div().max_w(px(self.appearance.scale(820.0))).child(
                                    TextView::markdown(md_id, current_text).selectable(true),
                                ),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .id("code-editor-container")
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.open_editor_context_menu(ev.position, cx);
                                }),
                            )
                            .child(
                                Editor::new(&self.editor_state)
                                    .h(gpui::relative(1.0))
                                    .bordered(false)
                                    .context_menu(|_, _, _| NativeMenu::new()),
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
    match decode_text_bytes(&bytes) {
        Some(text) => {
            let h = hash_str(&text);
            (text, DocLoadState::Loaded, h)
        }
        None => (String::new(), DocLoadState::Binary { size_bytes: size }, 0),
    }
}

fn read_truncated_prefix(path: &Path, limit: usize, locale: UiLocale) -> String {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return match locale {
            UiLocale::ZhCn => "无法读取文件".to_string(),
            UiLocale::EnUs => "Unable to read file".to_string(),
        };
    };
    let mut buf = vec![0u8; limit];
    let n = file.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    // Align to even byte boundary if UTF-16 BOM is present before decoding.
    if (buf.starts_with(&[0xFF, 0xFE]) || buf.starts_with(&[0xFE, 0xFF])) && !buf.len().is_multiple_of(2) {
        buf.pop();
    }
    if let Some(decoded) = decode_text_bytes(&buf) {
        decoded
    } else {
        String::from_utf8_lossy(&buf).into_owned()
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gitvein-editor-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn read_document_safely_handles_utf8_gb18030_utf16_binary_and_too_large() {
        let dir = unique_temp_dir("encodings");

        // 1. UTF-8
        let utf8_path = dir.join("utf8.txt");
        fs::write(&utf8_path, "Hello, GitVein!\n中文 UTF-8\n").unwrap();
        let (text, state, hash) = read_document_safely(&utf8_path);
        assert!(matches!(state, DocLoadState::Loaded));
        assert_eq!(text, "Hello, GitVein!\n中文 UTF-8\n");
        assert_ne!(hash, 0);

        // 2. GB18030 ("中文测试")
        let gb_path = dir.join("gb18030.txt");
        let gb_bytes: &[u8] = &[0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4];
        fs::write(&gb_path, gb_bytes).unwrap();
        let (text, state, hash) = read_document_safely(&gb_path);
        assert!(matches!(state, DocLoadState::Loaded));
        assert_eq!(text, "中文测试");
        assert_ne!(hash, 0);

        // 3. UTF-16LE BOM ("Hi\n")
        let utf16le_path = dir.join("utf16le.txt");
        let utf16le_bytes: &[u8] = &[0xFF, 0xFE, b'H', 0x00, b'i', 0x00, b'\n', 0x00];
        fs::write(&utf16le_path, utf16le_bytes).unwrap();
        let (text, state, _) = read_document_safely(&utf16le_path);
        assert!(matches!(state, DocLoadState::Loaded));
        assert_eq!(text, "Hi\n");

        // 4. UTF-16BE BOM ("OK")
        let utf16be_path = dir.join("utf16be.txt");
        let utf16be_bytes: &[u8] = &[0xFE, 0xFF, 0x00, b'O', 0x00, b'K'];
        fs::write(&utf16be_path, utf16be_bytes).unwrap();
        let (text, state, _) = read_document_safely(&utf16be_path);
        assert!(matches!(state, DocLoadState::Loaded));
        assert_eq!(text, "OK");

        // 5. NUL binary file
        let bin_path = dir.join("image.png");
        let bin_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        fs::write(&bin_path, bin_bytes).unwrap();
        let (text, state, hash) = read_document_safely(&bin_path);
        assert!(text.is_empty());
        assert_eq!(hash, 0);
        assert!(matches!(
            state,
            DocLoadState::Binary { size_bytes } if size_bytes == bin_bytes.len() as u64
        ));

        // 6. >5 MiB TooLarge guard
        let large_path = dir.join("huge.log");
        let large_size = MAX_EDITABLE_FILE_BYTES + 1;
        let file = fs::File::create(&large_path).unwrap();
        file.set_len(large_size).unwrap();
        drop(file);
        let (text, state, hash) = read_document_safely(&large_path);
        assert!(text.is_empty());
        assert_eq!(hash, 0);
        assert!(matches!(
            state,
            DocLoadState::TooLarge {
                size_bytes,
                truncated_preview: None
            } if size_bytes == large_size
        ));

        // 7. Missing file returns Error
        let missing_path = dir.join("does-not-exist.rs");
        let (_, state, _) = read_document_safely(&missing_path);
        assert!(matches!(state, DocLoadState::Error(_)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_language_recognizes_filenames_and_extensions() {
        assert_eq!(detect_language(Path::new("Makefile")), "makefile");
        assert_eq!(detect_language(Path::new("/tmp/GNUmakefile")), "makefile");
        assert_eq!(detect_language(Path::new("Dockerfile")), "dockerfile");
        assert_eq!(detect_language(Path::new("Cargo.lock")), "toml");
        assert_eq!(detect_language(Path::new("src/main.rs")), "rust");
        assert_eq!(detect_language(Path::new("README.MD")), "markdown");
        assert_eq!(detect_language(Path::new("index.tsx")), "tsx");
        assert_eq!(detect_language(Path::new("script.py")), "python");
        assert_eq!(detect_language(Path::new("app.code-workspace")), "json");
        assert_eq!(detect_language(Path::new("patch.diff")), "diff");
        assert_eq!(detect_language(Path::new("notes.unknownext")), "plaintext");
    }
}
