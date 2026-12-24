//! VS Code-style workspace content search panel (`Ctrl+Shift+F`) and
//! `nucleo`-powered fuzzy file quick-open modal (`Ctrl+P`).

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled, Subscription, Window, div,
    prelude::FluentBuilder as _, px, rems, rgb,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::Sizable;
use gitvein_search::{
    ContentSearchQuery, ContentSearchResult, IndexedFile, QuickOpenMatch, fuzzy_search_files,
    search_workspace_content,
};
use gitvein_workspace::DiscoveredRepo;

use crate::theme::{AppearanceSettings, GitVeinColors};

/* ---------- Workspace Content Search View (`Ctrl+Shift+F`) ---------- */

#[derive(Debug, Clone)]
pub enum ContentSearchEvent {
    BackToFiles,
    OpenMatch {
        path: PathBuf,
        line_number: usize,
        split_right: bool,
    },
    ReplaceAll {
        query: ContentSearchQuery,
        replacement: String,
        target_paths: Vec<PathBuf>,
    },
}

pub struct ContentSearchView {
    roots: Vec<PathBuf>,
    repos: Vec<DiscoveredRepo>,
    exclude_dirs: Vec<String>,
    appearance: AppearanceSettings,
    colors: GitVeinColors,

    query_input: Entity<InputState>,
    replace_input: Entity<InputState>,
    include_input: Entity<InputState>,
    exclude_input: Entity<InputState>,

    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
    replace_open: bool,
    filter_open: bool,
    collapsed_files: HashSet<PathBuf>,

    searching: bool,
    result: ContentSearchResult,
    error: Option<String>,
    generation: Arc<AtomicU64>,

    results_scroll: ScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ContentSearchEvent> for ContentSearchView {}

impl Focusable for ContentSearchView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ContentSearchView {
    pub fn new(
        roots: Vec<PathBuf>,
        repos: Vec<DiscoveredRepo>,
        exclude_dirs: Vec<String>,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let query_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索当前工作区文件内容..."));
        let replace_input = cx.new(|cx| InputState::new(window, cx).placeholder("替换为..."));
        let include_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("包含路径，如 *.rs, docs/"));
        let exclude_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("额外排除，如 *.lock, test"));

        let s1 = cx.subscribe_in(&query_input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::Change) {
                this.trigger_search(window, cx);
            }
        });
        let s2 = cx.subscribe_in(&include_input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::Change) {
                this.trigger_search(window, cx);
            }
        });
        let s3 = cx.subscribe_in(&exclude_input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::Change) {
                this.trigger_search(window, cx);
            }
        });

        Self {
            roots,
            repos,
            exclude_dirs,
            appearance,
            colors,
            query_input,
            replace_input,
            include_input,
            exclude_input,
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
            replace_open: false,
            filter_open: false,
            collapsed_files: HashSet::new(),
            searching: false,
            result: ContentSearchResult::default(),
            error: None,
            generation: Arc::new(AtomicU64::new(0)),
            results_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![s1, s2, s3],
        }
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        cx.notify();
    }

    pub fn set_workspace_scope(
        &mut self,
        roots: Vec<PathBuf>,
        repos: Vec<DiscoveredRepo>,
        exclude_dirs: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.roots = roots;
        self.repos = repos;
        self.exclude_dirs = exclude_dirs;
        self.collapsed_files.clear();
        if !self.query_input.read(cx).value().is_empty() {
            self.trigger_search(window, cx);
        } else {
            self.result = ContentSearchResult::default();
            cx.notify();
        }
    }

    pub fn focus_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
            inp.select_all(window, cx);
        });
    }

    pub fn current_query(&self, cx: &App) -> ContentSearchQuery {
        ContentSearchQuery {
            pattern: self.query_input.read(cx).value().to_string(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            use_regex: self.use_regex,
            include_globs: self.include_input.read(cx).value().to_string(),
            exclude_globs: self.exclude_input.read(cx).value().to_string(),
            ..Default::default()
        }
    }

    pub fn trigger_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.current_query(cx);
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if query.pattern.is_empty() {
            self.searching = false;
            self.error = None;
            self.result = ContentSearchResult::default();
            cx.notify();
            return;
        }

        self.searching = true;
        self.error = None;
        let roots = self.roots.clone();
        let repos = self.repos.clone();
        let excludes = self.exclude_dirs.clone();
        let gen_counter = Arc::clone(&self.generation);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    search_workspace_content(&roots, &repos, &excludes, &query, &gen_counter, gen)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.generation.load(Ordering::Relaxed) != gen {
                    return;
                }
                view.searching = false;
                match res {
                    Ok(search_res) => {
                        if !search_res.cancelled {
                            view.result = search_res;
                            view.error = None;
                        }
                    }
                    Err(err) => {
                        view.error = Some(err.to_string());
                        view.result = ContentSearchResult::default();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_opt_btn(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        on_toggle: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = self.colors;
        div()
            .id(id)
            .h(px(22.0))
            .px_1p5()
            .rounded(px(4.0))
            .border_1()
            .border_color(if active {
                rgb(c.primary)
            } else {
                rgb(c.border)
            })
            .bg(if active {
                GitVeinColors::with_alpha(c.primary, 0.2)
            } else {
                rgb(c.background).into()
            })
            .text_color(if active {
                rgb(c.foreground)
            } else {
                rgb(c.muted_foreground)
            })
            .flex()
            .items_center()
            .text_xs()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                on_toggle(this, window, cx);
                this.trigger_search(window, cx);
            }))
            .child(label)
    }
}

impl Render for ContentSearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let query_str = self.query_input.read(cx).value();
        let has_matches = self.result.total_matches > 0;

        div()
            .id("content-search-panel")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_xs()
            .child(
                // Header
                div()
                    .h(px(36.0))
                    .flex_shrink_0()
                    .px_2p5()
                    .bg(rgb(c.card))
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child("内容搜索"),
                            )
                            .child(div().text_color(rgb(c.muted_foreground)).child("ripgrep")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("search-toggle-replace")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .text_color(if self.replace_open {
                                        rgb(c.foreground)
                                    } else {
                                        rgb(c.muted_foreground)
                                    })
                                    .hover(move |s| s.bg(rgb(c.accent)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.replace_open = !this.replace_open;
                                        cx.notify();
                                    }))
                                    .child("替换"),
                            )
                            .child(
                                div()
                                    .id("search-toggle-filter")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .text_color(if self.filter_open {
                                        rgb(c.foreground)
                                    } else {
                                        rgb(c.muted_foreground)
                                    })
                                    .hover(move |s| s.bg(rgb(c.accent)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.filter_open = !this.filter_open;
                                        cx.notify();
                                    }))
                                    .child("···"),
                            )
                            .child(
                                div()
                                    .id("search-back-files")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .hover(move |s| s.border_color(rgb(c.primary)))
                                    .text_color(rgb(c.foreground))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(ContentSearchEvent::BackToFiles);
                                    }))
                                    .child("文件树"),
                            ),
                    ),
            )
            .child(
                // Controls area
                div()
                    .p_2()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(Input::new(&self.query_input).xsmall().cleanable(true))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(self.render_opt_btn(
                                "opt-case",
                                "Aa",
                                self.case_sensitive,
                                |this, _, _| this.case_sensitive = !this.case_sensitive,
                                cx,
                            ))
                            .child(self.render_opt_btn(
                                "opt-word",
                                "ab",
                                self.whole_word,
                                |this, _, _| this.whole_word = !this.whole_word,
                                cx,
                            ))
                            .child(self.render_opt_btn(
                                "opt-regex",
                                ".*",
                                self.use_regex,
                                |this, _, _| this.use_regex = !this.use_regex,
                                cx,
                            )),
                    )
                    .when(self.replace_open, |this| {
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&self.replace_input).xsmall()),
                                )
                                .child(
                                    div()
                                        .id("ws-replace-all-btn")
                                        .h(px(24.0))
                                        .px_2()
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if has_matches {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.border)
                                        })
                                        .bg(rgb(c.card))
                                        .text_color(if has_matches {
                                            rgb(c.foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .flex()
                                        .items_center()
                                        .flex_shrink_0()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.result.total_matches == 0 {
                                                return;
                                            }
                                            let query = this.current_query(cx);
                                            let replacement =
                                                this.replace_input.read(cx).value().to_string();
                                            let target_paths: Vec<PathBuf> = this
                                                .result
                                                .groups
                                                .iter()
                                                .map(|g| g.path.clone())
                                                .collect();
                                            cx.emit(ContentSearchEvent::ReplaceAll {
                                                query,
                                                replacement,
                                                target_paths,
                                            });
                                        }))
                                        .child("全部替换"),
                                ),
                        )
                    })
                    .when(self.filter_open, |this| {
                        this.child(Input::new(&self.include_input).xsmall())
                            .child(Input::new(&self.exclude_input).xsmall())
                    })
                    .child(if let Some(err) = &self.error {
                        div()
                            .text_color(rgb(c.error))
                            .truncate()
                            .child(format!("正则/过滤错误: {err}"))
                    } else if self.searching {
                        div()
                            .text_color(rgb(c.muted_foreground))
                            .child("正在并行搜索...")
                    } else if query_str.is_empty() {
                        div()
                            .text_color(rgb(c.muted_foreground))
                            .child("输入关键字在工作区文件内搜索")
                    } else {
                        let trunc = if self.result.truncated {
                            " (已截断)"
                        } else {
                            ""
                        };
                        div()
                            .text_color(rgb(c.muted_foreground))
                            .child(format!(
                                "{} 个结果 · {} 个文件 · {}ms{trunc}",
                                self.result.total_matches,
                                self.result.groups.len(),
                                self.result.elapsed_ms
                            ))
                    }),
            )
            .child(
                // Results list
                div()
                    .id("ws-search-results")
                    .track_scroll(&self.results_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(self.result.groups.iter().enumerate().map(|(gi, group)| {
                        let collapsed = self.collapsed_files.contains(&group.path);
                        let toggle_path = group.path.clone();
                        let rel_dir = group
                            .relative_path
                            .rsplit_once('/')
                            .map(|(d, _)| d.to_string())
                            .unwrap_or_default();

                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id(("sr-group", gi))
                                    .px_1p5()
                                    .py_1()
                                    .rounded(px(4.0))
                                    .hover(move |s| s.bg(GitVeinColors::with_alpha(c.foreground, 0.06)))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.collapsed_files.remove(&toggle_path) {
                                            this.collapsed_files.insert(toggle_path.clone());
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .w(px(12.0))
                                            .text_color(rgb(c.muted_foreground))
                                            .child(if collapsed { "▸" } else { "▾" }),
                                    )
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(c.foreground))
                                            .truncate()
                                            .child(group.file_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(rgb(c.muted_foreground))
                                            .child(rel_dir),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .rounded_full()
                                            .bg(rgb(c.card))
                                            .border_1()
                                            .border_color(rgb(c.border))
                                            .text_color(rgb(c.foreground))
                                            .flex_shrink_0()
                                            .child(group.matches.len().to_string()),
                                    ),
                            )
                            .when(!collapsed, |this| {
                                this.child(
                                    div()
                                        .pl_3()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .children(group.matches.iter().enumerate().map(|(mi, m)| {
                                            let hit_path = group.path.clone();
                                            let split_path = group.path.clone();
                                            let ln = m.line_number;
                                            let id_key = gi * 10_000 + mi;
                                            div()
                                                .id(("sr-hit", id_key))
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded(px(4.0))
                                                .hover(move |s| {
                                                    s.bg(GitVeinColors::with_alpha(c.foreground, 0.07))
                                                })
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.emit(ContentSearchEvent::OpenMatch {
                                                        path: hit_path.clone(),
                                                        line_number: ln,
                                                        split_right: false,
                                                    });
                                                }))
                                                .child(
                                                    div()
                                                        .w(px(self.appearance.scale(30.0)))
                                                        .flex_shrink_0()
                                                        .text_right()
                                                        .text_color(rgb(c.muted_foreground))
                                                        .child(ln.to_string()),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .text_size(px(
                                                            self.appearance.effective_code_px
                                                        ))
                                                        .when_some(
                                                            self.appearance
                                                                .mono_font_family
                                                                .clone(),
                                                            |d, f| d.font_family(f),
                                                        )
                                                        .child(render_highlighted_preview(
                                                            &m.line_preview,
                                                            &m.highlight_ranges,
                                                            c,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .id(("sr-split", id_key))
                                                        .px_1()
                                                        .rounded(px(3.0))
                                                        .bg(rgb(c.background))
                                                        .border_1()
                                                        .border_color(rgb(c.border))
                                                        .text_color(rgb(c.muted_foreground))
                                                        .hover(move |s| {
                                                            s.border_color(rgb(c.primary))
                                                                .text_color(rgb(c.foreground))
                                                        })
                                                        .flex_shrink_0()
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            |_, _, cx| cx.stop_propagation(),
                                                        )
                                                        .on_click(cx.listener(move |_, _, _, cx| {
                                                            cx.emit(ContentSearchEvent::OpenMatch {
                                                                path: split_path.clone(),
                                                                line_number: ln,
                                                                split_right: true,
                                                            });
                                                        }))
                                                        .child("◫"),
                                                )
                                        })),
                                )
                            })
                    })),
            )
    }
}

fn render_highlighted_preview(
    preview: &str,
    ranges: &[Range<usize>],
    c: GitVeinColors,
) -> impl IntoElement {
    let mut row = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .whitespace_nowrap();
    let mut cursor = 0usize;
    for r in ranges {
        if r.start > cursor && r.start <= preview.len() && preview.is_char_boundary(r.start) {
            row = row.child(
                div()
                    .text_color(rgb(c.muted_foreground))
                    .child(preview[cursor..r.start].to_string()),
            );
        }
        if r.end <= preview.len()
            && r.start < r.end
            && preview.is_char_boundary(r.start)
            && preview.is_char_boundary(r.end)
        {
            row = row.child(
                div()
                    .bg(GitVeinColors::with_alpha(c.warning, 0.35))
                    .text_color(rgb(c.foreground))
                    .rounded(px(2.0))
                    .child(preview[r.start..r.end].to_string()),
            );
            cursor = r.end;
        }
    }
    if cursor < preview.len() {
        row = row.child(
            div()
                .text_color(rgb(c.muted_foreground))
                .child(preview[cursor..].to_string()),
        );
    }
    row
}

/* ---------- Quick Open Modal (`Ctrl+P`) ---------- */

#[derive(Debug, Clone)]
pub enum QuickOpenEvent {
    Close,
    SelectFile { path: PathBuf, split_right: bool },
}

pub struct QuickOpenModal {
    files: Arc<Vec<IndexedFile>>,
    matches: Vec<QuickOpenMatch>,
    selected_idx: usize,
    input: Entity<InputState>,
    appearance: AppearanceSettings,
    colors: GitVeinColors,
    scroll_handle: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<QuickOpenEvent> for QuickOpenModal {}

impl QuickOpenModal {
    pub fn new(
        files: Arc<Vec<IndexedFile>>,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("模糊搜索当前工作区文件（含非 Git 共享文档）...")
        });
        input.update(cx, |inp, cx| inp.focus(window, cx));

        let matches = fuzzy_search_files(&files, "", 50);
        let sub = cx.subscribe_in(&input, window, |this, inp, ev, _, cx| match ev {
            InputEvent::Change => {
                let q = inp.read(cx).value();
                this.matches = fuzzy_search_files(&this.files, q.as_ref(), 50);
                this.selected_idx = 0;
                cx.notify();
            }
            InputEvent::PressEnter { secondary, .. } => {
                if let Some(hit) = this.matches.get(this.selected_idx) {
                    cx.emit(QuickOpenEvent::SelectFile {
                        path: hit.file.path.clone(),
                        split_right: *secondary,
                    });
                }
            }
            _ => {}
        });

        Self {
            files,
            matches,
            selected_idx: 0,
            input,
            appearance,
            colors,
            scroll_handle: ScrollHandle::new(),
            _subscriptions: vec![sub],
        }
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        cx.notify();
    }

    pub fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let len = self.matches.len() as isize;
        self.selected_idx = (self.selected_idx as isize + delta).rem_euclid(len) as usize;
        self.scroll_handle.scroll_to_item(self.selected_idx);
        cx.notify();
    }
}

impl Render for QuickOpenModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let count = self.matches.len();
        let selected_idx = self.selected_idx;

        div()
            .id("quick-open-backdrop")
            .absolute()
            .inset_0()
            .bg(GitVeinColors::with_alpha(c.background, 0.72))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(56.0))
            .px_4()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(QuickOpenEvent::Close)),
            )
            .capture_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "down" => {
                        this.move_selection(1, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    "up" => {
                        this.move_selection(-1, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    "escape" => {
                        cx.emit(QuickOpenEvent::Close);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("quick-open-card")
                    .w(px(self.appearance.scale(620.0)))
                    .max_w(gpui::relative(0.92))
                    .max_h(gpui::relative(0.80))
                    .rounded(px(8.0))
                    .bg(rgb(c.card))
                    .border_1()
                    .border_color(rgb(c.border))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .p_2p5()
                            .border_b_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.primary))
                                    .text_color(rgb(c.primary_foreground))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .flex_shrink_0()
                                    .child(if cfg!(target_os = "macos") { "⌘P" } else { "Ctrl+P" }),
                            )
                            .child(div().flex_1().child(Input::new(&self.input).small()))
                            .child(
                                div()
                                    .id("quick-open-esc")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .text_xs()
                                    .text_color(rgb(c.muted_foreground))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(QuickOpenEvent::Close);
                                    }))
                                    .child("ESC"),
                            ),
                    )
                    .child(
                        div()
                            .id("quick-open-list")
                            .track_scroll(&self.scroll_handle)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_1p5()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .children(self.matches.iter().enumerate().map(|(i, m)| {
                                let is_sel = i == selected_idx;
                                let p_open = m.file.path.clone();
                                let p_split = m.file.path.clone();
                                let is_md = m.file.file_name.ends_with(".md");
                                div()
                                    .id(("qo-item", i))
                                    .px_2()
                                    .py_1p5()
                                    .text_size(rems(0.8125))
                                    .rounded(px(4.0))
                                    .bg(if is_sel {
                                        GitVeinColors::with_alpha(c.primary, 0.18)
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .hover(move |s| {
                                        if !is_sel {
                                            s.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                                        } else {
                                            s
                                        }
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(QuickOpenEvent::SelectFile {
                                            path: p_open.clone(),
                                            split_right: false,
                                        });
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(if is_md { "◈" } else { "◇" }),
                                            )
                                            .child(
                                                div()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(c.foreground))
                                                    .flex_shrink_0()
                                                    .child(m.file.file_name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(m.file.rel_path.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(("qo-split", i))
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded(px(3.0))
                                            .bg(rgb(c.background))
                                            .border_1()
                                            .border_color(rgb(c.border))
                                            .hover(move |s| s.border_color(rgb(c.primary)))
                                            .text_color(rgb(c.muted_foreground))
                                            .flex_shrink_0()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(QuickOpenEvent::SelectFile {
                                                    path: p_split.clone(),
                                                    split_right: true,
                                                });
                                            }))
                                            .child("◫"),
                                    )
                            })),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .bg(rgb(c.sidebar))
                            .border_t_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(rgb(c.muted_foreground))
                            .child("Enter 打开 · Ctrl+Enter / ◫ 右侧分屏打开")
                            .child(format!("{count} 项")),
                    ),
            )
    }
}
