//! VS Code-style workspace content search panel (`Ctrl+Shift+F` / `⌘⇧F`) and
//! `nucleo`-powered fuzzy file quick-open modal (`Ctrl+P` / `⌘P`).

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gitvein_search::{
    ContentSearchQuery, ContentSearchResult, IndexedFile, QuickOpenMatch, fuzzy_search_files,
    search_workspace_content,
};
use gitvein_workspace::DiscoveredRepo;
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels,
    Point, Render, ScrollHandle, StatefulInteractiveElement as _, Styled, Subscription,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, rems, rgb, uniform_list,
};
use gpui_component::Sizable;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{PopupMenu, PopupMenuItem};

use crate::context_menu::{ContextTarget, format_path_line};
use crate::i18n::{UiLocale, fmt_shortcut, strings};
use crate::theme::{AppearanceSettings, GitVeinColors};

/* ---------- Virtualized Search Row Flattening ---------- */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlatSearchRow {
    FileHeader { group_idx: usize },
    MatchRow { group_idx: usize, match_idx: usize },
}

/// Flattens grouped search results into a single linear row list for `uniform_list`,
/// omitting match rows for any file path present in `collapsed_files`.
pub fn flatten_search_rows(
    result: &ContentSearchResult,
    collapsed_files: &HashSet<PathBuf>,
) -> Vec<FlatSearchRow> {
    let mut rows = Vec::new();
    for (group_idx, group) in result.groups.iter().enumerate() {
        rows.push(FlatSearchRow::FileHeader { group_idx });
        if !collapsed_files.contains(&group.path) {
            for match_idx in 0..group.matches.len() {
                rows.push(FlatSearchRow::MatchRow {
                    group_idx,
                    match_idx,
                });
            }
        }
    }
    rows
}

/* ---------- Workspace Content Search View (`Ctrl+Shift+F` / `⌘⇧F`) ---------- */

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

/// Menu builder closure type used by [`SearchContextMenuRequest`].
pub type SearchContextMenuBuilder =
    Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static>;

/// Request to open the window-level single-instance themed `PopupMenu` for a search result row
/// (SDD-08 §3.8).
pub struct SearchContextMenuRequest {
    pub position: Point<Pixels>,
    pub target: ContextTarget,
    pub builder: SearchContextMenuBuilder,
}

/// Request to open a search result file (optionally jumping to a 1-based line) in the other split pane.
#[derive(Debug, Clone)]
pub struct SearchOpenInOtherSplitRequest {
    pub path: PathBuf,
    pub line: Option<usize>,
}

/// Request to open Git File History for a search result file.
#[derive(Debug, Clone)]
pub struct SearchOpenFileHistoryRequest {
    pub path: PathBuf,
}

/// Localized toast notification request emitted by content search context menu actions.
#[derive(Debug, Clone)]
pub struct SearchToastRequest(pub String);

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
    context_highlight: Option<ContextTarget>,

    searching: bool,
    result: ContentSearchResult,
    flat_rows: Vec<FlatSearchRow>,
    error: Option<String>,
    generation: Arc<AtomicU64>,

    results_scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ContentSearchEvent> for ContentSearchView {}
impl EventEmitter<SearchContextMenuRequest> for ContentSearchView {}
impl EventEmitter<SearchOpenInOtherSplitRequest> for ContentSearchView {}
impl EventEmitter<SearchOpenFileHistoryRequest> for ContentSearchView {}
impl EventEmitter<SearchToastRequest> for ContentSearchView {}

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
        let s = strings(appearance.locale);
        let query_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(s.search.search_placeholder));
        let replace_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(s.search.replace_placeholder));
        let include_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(s.search.include_placeholder));
        let exclude_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(s.search.exclude_placeholder));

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
            context_highlight: None,
            searching: false,
            result: ContentSearchResult::default(),
            flat_rows: Vec::new(),
            error: None,
            generation: Arc::new(AtomicU64::new(0)),
            results_scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![s1, s2, s3],
        }
    }

    fn rebuild_flat_rows(&mut self) {
        self.flat_rows = flatten_search_rows(&self.result, &self.collapsed_files);
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        cx.notify();
    }

    /// Updates the non-destructive right-click highlight target synced from `ContextMenuHost`.
    pub fn set_context_highlight(
        &mut self,
        target: Option<ContextTarget>,
        cx: &mut Context<Self>,
    ) {
        if self.context_highlight != target {
            self.context_highlight = target;
            cx.notify();
        }
    }

    /// Pre-fills the include glob filter (e.g. from File Tree "Search in This Directory"),
    /// expands the filter section, focuses the search query input, and refreshes results.
    pub fn set_include_filter(
        &mut self,
        include_glob: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filter_open = true;
        self.include_input.update(cx, |inp, cx| {
            inp.set_value(include_glob, window, cx);
        });
        self.focus_query(window, cx);
        self.trigger_search(window, cx);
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
            self.rebuild_flat_rows();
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
            self.rebuild_flat_rows();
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
                            view.rebuild_flat_rows();
                        }
                    }
                    Err(err) => {
                        view.error = Some(err.to_string());
                        view.result = ContentSearchResult::default();
                        view.rebuild_flat_rows();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_group(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.collapsed_files.remove(&path) {
            self.collapsed_files.insert(path);
        }
        self.rebuild_flat_rows();
        cx.notify();
    }

    fn collapse_all_groups(&mut self, cx: &mut Context<Self>) {
        self.collapsed_files
            .extend(self.result.groups.iter().map(|g| g.path.clone()));
        self.rebuild_flat_rows();
        cx.notify();
    }

    fn expand_all_groups(&mut self, cx: &mut Context<Self>) {
        if !self.collapsed_files.is_empty() {
            self.collapsed_files.clear();
            self.rebuild_flat_rows();
            cx.notify();
        }
    }

    fn open_file_group_context_menu(
        &mut self,
        group_idx: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self.result.groups.get(group_idx) else {
            return;
        };

        let path = group.path.clone();
        let rel_path = group.relative_path.clone();
        let has_repo = group.repo_id.is_some();
        let first_line = group.matches.first().map(|m| m.line_number);
        let is_collapsed = self.collapsed_files.contains(&path);
        let all_collapsed = !self.result.groups.is_empty()
            && self
                .result
                .groups
                .iter()
                .all(|g| self.collapsed_files.contains(&g.path));
        let any_collapsed = self
            .result
            .groups
            .iter()
            .any(|g| self.collapsed_files.contains(&g.path));

        let target = ContextTarget::SearchFileGroup { path: path.clone() };
        let locale = self.appearance.locale;
        let view = cx.weak_entity();

        let builder = Rc::new(
            move |menu: PopupMenu, _window: &mut Window, _cx: &mut Context<PopupMenu>| {
                let s = strings(locale);
                let cm = s.context_menu;

                // Open File
                let open_path = path.clone();
                let open_line = first_line.unwrap_or(1);
                let view_open = view.clone();
                let mut menu = menu.item(PopupMenuItem::new(cm.open).on_click(move |_, _, cx| {
                    let _ = view_open.update(cx, |_, cx| {
                        cx.emit(ContentSearchEvent::OpenMatch {
                            path: open_path.clone(),
                            line_number: open_line,
                            split_right: false,
                        });
                    });
                }));

                // Open in Other Split
                let split_path = path.clone();
                let view_split = view.clone();
                menu = menu.item(PopupMenuItem::new(cm.open_in_split).on_click(
                    move |_, _, cx| {
                        let _ = view_split.update(cx, |_, cx| {
                            cx.emit(SearchOpenInOtherSplitRequest {
                                path: split_path.clone(),
                                line: first_line,
                            });
                        });
                    },
                ));

                // Collapse / Expand Group
                let toggle_label = if is_collapsed {
                    cm.expand_file_results
                } else {
                    cm.collapse_file_results
                };
                let toggle_path = path.clone();
                let view_toggle = view.clone();
                menu = menu.item(PopupMenuItem::new(toggle_label).on_click(move |_, _, cx| {
                    let _ = view_toggle.update(cx, |this, cx| {
                        this.toggle_group(toggle_path.clone(), cx);
                    });
                }));

                // Collapse All
                let view_collapse_all = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(cm.collapse_all_results)
                        .disabled(all_collapsed)
                        .on_click(move |_, _, cx| {
                            let _ = view_collapse_all.update(cx, |this, cx| {
                                this.collapse_all_groups(cx);
                            });
                        }),
                );

                // Expand All
                let view_expand_all = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(cm.expand_all_results)
                        .disabled(!any_collapsed)
                        .on_click(move |_, _, cx| {
                            let _ = view_expand_all.update(cx, |this, cx| {
                                this.expand_all_groups(cx);
                            });
                        }),
                );

                // View File Git History (when file belongs to a Git repository)
                if has_repo {
                    let hist_path = path.clone();
                    let view_hist = view.clone();
                    menu = menu.item(PopupMenuItem::new(cm.view_file_git_history).on_click(
                        move |_, _, cx| {
                            let _ = view_hist.update(cx, |_, cx| {
                                cx.emit(SearchOpenFileHistoryRequest {
                                    path: hist_path.clone(),
                                });
                            });
                        },
                    ));
                }

                menu = menu.separator();

                // Copy Relative Path
                let rel_copy = rel_path.clone();
                let view_rel = view.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_relative_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(rel_copy.clone()));
                        let _ = view_rel.update(cx, |_, cx| {
                            cx.emit(SearchToastRequest(cm.toast_copied_path.to_string()));
                        });
                    },
                ));

                // Copy Absolute Path
                let abs_copy = path.to_string_lossy().into_owned();
                let view_abs = view.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_absolute_path).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                        let _ = view_abs.update(cx, |_, cx| {
                            cx.emit(SearchToastRequest(cm.toast_copied_path.to_string()));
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

        cx.emit(SearchContextMenuRequest {
            position,
            target,
            builder,
        });
    }

    fn open_match_row_context_menu(
        &mut self,
        group_idx: usize,
        match_idx: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self.result.groups.get(group_idx) else {
            return;
        };
        let Some(m) = group.matches.get(match_idx) else {
            return;
        };

        let path = group.path.clone();
        let rel_path = group.relative_path.clone();
        let line_number = m.line_number;
        let matched_line = m.line_preview.clone();
        let target = ContextTarget::SearchMatchRow {
            path: path.clone(),
            line_number,
        };
        let locale = self.appearance.locale;
        let view = cx.weak_entity();

        let builder = Rc::new(
            move |menu: PopupMenu, _window: &mut Window, _cx: &mut Context<PopupMenu>| {
                let s = strings(locale);
                let cm = s.context_menu;

                // Open & Jump to Line
                let open_path = path.clone();
                let view_open = view.clone();
                let mut menu = menu.item(PopupMenuItem::new(cm.open_and_jump_to_line).on_click(
                    move |_, _, cx| {
                        let _ = view_open.update(cx, |_, cx| {
                            cx.emit(ContentSearchEvent::OpenMatch {
                                path: open_path.clone(),
                                line_number,
                                split_right: false,
                            });
                        });
                    },
                ));

                // Open in Other Split & Jump
                let split_path = path.clone();
                let view_split = view.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new(cm.open_split_and_jump_to_line).on_click(
                            move |_, _, cx| {
                                let _ = view_split.update(cx, |_, cx| {
                                    cx.emit(SearchOpenInOtherSplitRequest {
                                        path: split_path.clone(),
                                        line: Some(line_number),
                                    });
                                });
                            },
                        ),
                    )
                    .separator();

                // Copy Matched Line Text
                let line_copy = matched_line.clone();
                let view_line = view.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_match_line).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(line_copy.clone()));
                        let _ = view_line.update(cx, |_, cx| {
                            cx.emit(SearchToastRequest(cm.toast_copied.to_string()));
                        });
                    },
                ));

                // Copy path:line Reference
                let path_line = format_path_line(&rel_path, line_number);
                let view_ref = view.clone();
                menu = menu.item(PopupMenuItem::new(cm.copy_path_line).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(path_line.clone()));
                        let _ = view_ref.update(cx, |_, cx| {
                            cx.emit(SearchToastRequest(cm.toast_copied_path_line.to_string()));
                        });
                    },
                ));

                menu
            },
        );

        cx.emit(SearchContextMenuRequest {
            position,
            target,
            builder,
        });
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
        let locale = self.appearance.locale;
        let s = strings(locale);
        let query_str = self.query_input.read(cx).value();
        let has_matches = self.result.total_matches > 0;
        let row_count = self.flat_rows.len();
        let entity = cx.entity().clone();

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
                                    .child(s.search.content_search_title),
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
                                    .hover(move |st| st.bg(rgb(c.accent)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.replace_open = !this.replace_open;
                                        cx.notify();
                                    }))
                                    .child(s.search.toggle_replace),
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
                                    .hover(move |st| st.bg(rgb(c.accent)))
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
                                    .hover(move |st| st.border_color(rgb(c.primary)))
                                    .text_color(rgb(c.foreground))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(ContentSearchEvent::BackToFiles);
                                    }))
                                    .child(s.search.back_to_tree),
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
                                        .child(s.search.replace_all),
                                ),
                        )
                    })
                    .when(self.filter_open, |this| {
                        this.child(Input::new(&self.include_input).xsmall())
                            .child(Input::new(&self.exclude_input).xsmall())
                    })
                    .child(if let Some(err) = &self.error {
                        let msg = match locale {
                            UiLocale::ZhCn => format!("正则/过滤错误: {err}"),
                            UiLocale::EnUs => format!("Regex/filter error: {err}"),
                        };
                        div().text_color(rgb(c.error)).truncate().child(msg)
                    } else if self.searching {
                        div()
                            .text_color(rgb(c.muted_foreground))
                            .child(s.search.searching_parallel)
                    } else if query_str.is_empty() {
                        div()
                            .text_color(rgb(c.muted_foreground))
                            .child(s.search.search_empty_hint)
                    } else {
                        let summary = match locale {
                            UiLocale::ZhCn => {
                                let trunc = if self.result.truncated {
                                    " (已截断)"
                                } else {
                                    ""
                                };
                                format!(
                                    "{} 个结果 · {} 个文件 · {}ms{trunc}",
                                    self.result.total_matches,
                                    self.result.groups.len(),
                                    self.result.elapsed_ms
                                )
                            }
                            UiLocale::EnUs => {
                                let trunc = if self.result.truncated {
                                    " (truncated)"
                                } else {
                                    ""
                                };
                                format!(
                                    "{} results · {} files · {}ms{trunc}",
                                    self.result.total_matches,
                                    self.result.groups.len(),
                                    self.result.elapsed_ms
                                )
                            }
                        };
                        div().text_color(rgb(c.muted_foreground)).child(summary)
                    }),
            )
            .child(
                // Virtualized search results list (`uniform_list`)
                div()
                    .flex_1()
                    .min_h_0()
                    .px_1p5()
                    .py_1()
                    .flex()
                    .flex_col()
                    .child(
                        uniform_list("ws-search-results", row_count, move |range, _window, cx| {
                            let view = entity.read(cx);
                            let c = view.colors;
                            let row_h = view.appearance.tree_row_height();
                            let line_no_w = view.appearance.scale(30.0);
                            let code_px = view.appearance.effective_code_px;
                            let mono_font = view.appearance.mono_font_family.clone();

                            range
                                .map(|row_idx| {
                                    let Some(&row) = view.flat_rows.get(row_idx) else {
                                        return div().h(px(row_h)).into_any_element();
                                    };
                                    match row {
                                        FlatSearchRow::FileHeader { group_idx } => {
                                            let Some(group) = view.result.groups.get(group_idx) else {
                                                return div().h(px(row_h)).into_any_element();
                                            };
                                            let collapsed =
                                                view.collapsed_files.contains(&group.path);
                                            let is_ctx_highlighted = matches!(
                                                view.context_highlight.as_ref(),
                                                Some(ContextTarget::SearchFileGroup { path })
                                                    if path == &group.path
                                            );
                                            let toggle_path = group.path.clone();
                                            let rel_dir = group
                                                .relative_path
                                                .rsplit_once('/')
                                                .map(|(d, _)| d.to_string())
                                                .unwrap_or_default();
                                            let ent = entity.clone();
                                            let ent_ctx = entity.clone();

                                            div()
                                                .id(("sr-group", group_idx))
                                                .h(px(row_h))
                                                .px_1p5()
                                                .rounded(px(4.0))
                                                .border_1()
                                                .border_color(if is_ctx_highlighted {
                                                    GitVeinColors::with_alpha(c.primary, 0.55)
                                                } else {
                                                    gpui::transparent_black()
                                                })
                                                .when(is_ctx_highlighted, |st| {
                                                    st.bg(GitVeinColors::with_alpha(
                                                        c.primary,
                                                        0.08,
                                                    ))
                                                })
                                                .hover(move |st| {
                                                    if is_ctx_highlighted {
                                                        st
                                                    } else {
                                                        st.bg(GitVeinColors::with_alpha(
                                                            c.foreground,
                                                            0.06,
                                                        ))
                                                    }
                                                })
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Right,
                                                    move |ev: &MouseDownEvent, _, cx| {
                                                        cx.stop_propagation();
                                                        let pos = ev.position;
                                                        ent_ctx.update(cx, |this, cx| {
                                                            this.open_file_group_context_menu(
                                                                group_idx, pos, cx,
                                                            );
                                                        });
                                                    },
                                                )
                                                .on_click(move |_, _, cx| {
                                                    let path = toggle_path.clone();
                                                    ent.update(cx, |this, cx| {
                                                        this.toggle_group(path, cx);
                                                    });
                                                })
                                                .child(
                                                    div()
                                                        .w(px(12.0))
                                                        .flex_shrink_0()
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
                                                )
                                                .into_any_element()
                                        }
                                        FlatSearchRow::MatchRow {
                                            group_idx,
                                            match_idx,
                                        } => {
                                            let Some(group) = view.result.groups.get(group_idx) else {
                                                return div().h(px(row_h)).into_any_element();
                                            };
                                            let Some(m) = group.matches.get(match_idx) else {
                                                return div().h(px(row_h)).into_any_element();
                                            };
                                            let hit_path = group.path.clone();
                                            let split_path = group.path.clone();
                                            let ln = m.line_number;
                                            let is_ctx_highlighted = matches!(
                                                view.context_highlight.as_ref(),
                                                Some(ContextTarget::SearchMatchRow {
                                                    path,
                                                    line_number
                                                }) if path == &group.path && *line_number == ln
                                            );
                                            let id_key = group_idx * 10_000 + match_idx;
                                            let ent_open = entity.clone();
                                            let ent_split = entity.clone();
                                            let ent_ctx = entity.clone();

                                            div()
                                                .id(("sr-hit", id_key))
                                                .h(px(row_h))
                                                .pl_4()
                                                .pr_1p5()
                                                .rounded(px(4.0))
                                                .border_1()
                                                .border_color(if is_ctx_highlighted {
                                                    GitVeinColors::with_alpha(c.primary, 0.55)
                                                } else {
                                                    gpui::transparent_black()
                                                })
                                                .when(is_ctx_highlighted, |st| {
                                                    st.bg(GitVeinColors::with_alpha(
                                                        c.primary,
                                                        0.08,
                                                    ))
                                                })
                                                .hover(move |st| {
                                                    if is_ctx_highlighted {
                                                        st
                                                    } else {
                                                        st.bg(GitVeinColors::with_alpha(
                                                            c.foreground,
                                                            0.07,
                                                        ))
                                                    }
                                                })
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Right,
                                                    move |ev: &MouseDownEvent, _, cx| {
                                                        cx.stop_propagation();
                                                        let pos = ev.position;
                                                        ent_ctx.update(cx, |this, cx| {
                                                            this.open_match_row_context_menu(
                                                                group_idx, match_idx, pos, cx,
                                                            );
                                                        });
                                                    },
                                                )
                                                .on_click(move |_, _, cx| {
                                                    let path = hit_path.clone();
                                                    ent_open.update(cx, |_, cx| {
                                                        cx.emit(ContentSearchEvent::OpenMatch {
                                                            path,
                                                            line_number: ln,
                                                            split_right: false,
                                                        });
                                                    });
                                                })
                                                .child(
                                                    div()
                                                        .w(px(line_no_w))
                                                        .flex_shrink_0()
                                                        .text_right()
                                                        .text_color(rgb(c.muted_foreground))
                                                        .child(ln.to_string()),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .text_size(px(code_px))
                                                        .when_some(mono_font.clone(), |d, f| {
                                                            d.font_family(f)
                                                        })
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
                                                        .hover(move |st| {
                                                            st.border_color(rgb(c.primary))
                                                                .text_color(rgb(c.foreground))
                                                        })
                                                        .flex_shrink_0()
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            |_, _, cx| cx.stop_propagation(),
                                                        )
                                                        .on_click(move |_, _, cx| {
                                                            let path = split_path.clone();
                                                            ent_split.update(cx, |_, cx| {
                                                                cx.emit(
                                                                    ContentSearchEvent::OpenMatch {
                                                                        path,
                                                                        line_number: ln,
                                                                        split_right: true,
                                                                    },
                                                                );
                                                            });
                                                        })
                                                        .child("◫"),
                                                )
                                                .into_any_element()
                                        }
                                    }
                                })
                                .collect()
                        })
                        .track_scroll(&self.results_scroll)
                        .flex_1()
                        .min_h_0(),
                    ),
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

/* ---------- Quick Open Modal (`Ctrl+P` / `⌘P`) ---------- */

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
    generation: Arc<AtomicU64>,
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
        let s = strings(appearance.locale);
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(s.search.quick_open_placeholder)
        });
        input.update(cx, |inp, cx| inp.focus(window, cx));

        let matches = fuzzy_search_files(&files, "", 50);
        let generation = Arc::new(AtomicU64::new(0));
        let sub = cx.subscribe_in(&input, window, |this, inp, ev, window, cx| match ev {
            InputEvent::Change => {
                let q = inp.read(cx).value().to_string();
                let gen = this.generation.fetch_add(1, Ordering::SeqCst) + 1;
                let files = Arc::clone(&this.files);
                cx.spawn_in(window, async move |this, cx| {
                    let next_matches = cx
                        .background_executor()
                        .spawn(async move { fuzzy_search_files(&files, &q, 50) })
                        .await;
                    let _ = this.update(cx, |modal, cx| {
                        if modal.generation.load(Ordering::Relaxed) != gen {
                            return;
                        }
                        modal.matches = next_matches;
                        modal.selected_idx = 0;
                        cx.notify();
                    });
                })
                .detach();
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
            generation,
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
        let locale = self.appearance.locale;
        let s = strings(locale);
        let count = self.matches.len();
        let selected_idx = self.selected_idx;
        let quick_open_badge = fmt_shortcut("P");
        let split_shortcut = fmt_shortcut("Enter");
        let footer_hint = match locale {
            UiLocale::ZhCn => format!("Enter 打开 · {split_shortcut} / ◫ 右侧分屏打开"),
            UiLocale::EnUs => format!("Enter open · {split_shortcut} / ◫ open in split pane"),
        };
        let count_label = if count == 0 {
            s.search.no_results.to_string()
        } else {
            match locale {
                UiLocale::ZhCn => format!("{count} 项"),
                UiLocale::EnUs => format!("{count} items"),
            }
        };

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
                                    .child(quick_open_badge),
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
                                    .hover(move |st| {
                                        if !is_sel {
                                            st.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                                        } else {
                                            st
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
                                            .hover(move |st| st.border_color(rgb(c.primary)))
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
                            .child(footer_hint)
                            .child(count_label),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitvein_search::{FileSearchGroup, LineMatch};

    fn sample_search_result() -> ContentSearchResult {
        ContentSearchResult {
            groups: vec![
                FileSearchGroup {
                    path: PathBuf::from("/ws/src/a.rs"),
                    relative_path: "src/a.rs".to_string(),
                    file_name: "a.rs".to_string(),
                    repo_id: None,
                    matches: vec![
                        LineMatch {
                            line_number: 10,
                            line_preview: "fn alpha()".to_string(),
                            highlight_ranges: vec![Range { start: 3, end: 8 }],
                        },
                        LineMatch {
                            line_number: 25,
                            line_preview: "let alpha = 1;".to_string(),
                            highlight_ranges: vec![Range { start: 4, end: 9 }],
                        },
                    ],
                },
                FileSearchGroup {
                    path: PathBuf::from("/ws/src/b.rs"),
                    relative_path: "src/b.rs".to_string(),
                    file_name: "b.rs".to_string(),
                    repo_id: None,
                    matches: vec![LineMatch {
                        line_number: 3,
                        line_preview: "use alpha;".to_string(),
                        highlight_ranges: vec![Range { start: 4, end: 9 }],
                    }],
                },
            ],
            total_matches: 3,
            truncated: false,
            cancelled: false,
            elapsed_ms: 4,
        }
    }

    #[test]
    fn flatten_search_rows_handles_empty_full_and_collapsed_groups() {
        let empty = ContentSearchResult::default();
        assert!(flatten_search_rows(&empty, &HashSet::new()).is_empty());

        let result = sample_search_result();
        let full = flatten_search_rows(&result, &HashSet::new());
        assert_eq!(
            full,
            vec![
                FlatSearchRow::FileHeader { group_idx: 0 },
                FlatSearchRow::MatchRow {
                    group_idx: 0,
                    match_idx: 0
                },
                FlatSearchRow::MatchRow {
                    group_idx: 0,
                    match_idx: 1
                },
                FlatSearchRow::FileHeader { group_idx: 1 },
                FlatSearchRow::MatchRow {
                    group_idx: 1,
                    match_idx: 0
                },
            ]
        );

        // Collapse first group: its header stays, its 2 match rows disappear, second group remains expanded.
        let mut collapsed = HashSet::new();
        collapsed.insert(PathBuf::from("/ws/src/a.rs"));
        let partial = flatten_search_rows(&result, &collapsed);
        assert_eq!(
            partial,
            vec![
                FlatSearchRow::FileHeader { group_idx: 0 },
                FlatSearchRow::FileHeader { group_idx: 1 },
                FlatSearchRow::MatchRow {
                    group_idx: 1,
                    match_idx: 0
                },
            ]
        );

        // Collapse both groups: only headers remain.
        collapsed.insert(PathBuf::from("/ws/src/b.rs"));
        let headers_only = flatten_search_rows(&result, &collapsed);
        assert_eq!(
            headers_only,
            vec![
                FlatSearchRow::FileHeader { group_idx: 0 },
                FlatSearchRow::FileHeader { group_idx: 1 },
            ]
        );
    }
}
