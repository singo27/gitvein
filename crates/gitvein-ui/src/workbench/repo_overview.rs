//! Multi-Repository Overview modal (`Ctrl+Shift+G` / `⌘⇧G`) displaying all discovered
//! root and nested Git repositories in the active workspace with branch, ahead/behind,
//! dirty counts, quick filter pills, search, refresh, and one-click Git Graph opening.

use std::path::Path;

use gitvein_config::ResolvedRoot;
use gitvein_workspace::RepoId;
use gpui::{
    div, prelude::FluentBuilder as _, px, rems, rgb, AppContext as _, Context, Entity,
    EventEmitter, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled,
    Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::Sizable;

use crate::i18n::strings;
use crate::theme::{AppearanceSettings, GitVeinColors};

/// Filter mode for the Multi-Repo Overview list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepoOverviewFilter {
    #[default]
    All,
    Dirty,
    AheadBehind,
}

/// Summary row representing a single discovered Git repository in the active workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoOverviewItem {
    pub repo_id: RepoId,
    pub name: String,
    pub relative_path: String,
    pub is_root: bool,
    pub head_label: String,
    pub ahead: u32,
    pub behind: u32,
    pub dirty_count: usize,
    pub is_open_in_dock: bool,
}

impl RepoOverviewItem {
    pub fn is_dirty(&self) -> bool {
        self.dirty_count > 0
    }

    pub fn has_ahead_or_behind(&self) -> bool {
        self.ahead > 0 || self.behind > 0
    }
}

/// Aggregate repository status counts displayed on the filter pills.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RepoOverviewCounts {
    pub total: usize,
    pub dirty: usize,
    pub ahead_behind: usize,
}

/// Computes aggregate counts across all discovered repositories.
pub fn compute_repo_overview_counts(items: &[RepoOverviewItem]) -> RepoOverviewCounts {
    let mut counts = RepoOverviewCounts {
        total: items.len(),
        dirty: 0,
        ahead_behind: 0,
    };
    for item in items {
        if item.is_dirty() {
            counts.dirty += 1;
        }
        if item.has_ahead_or_behind() {
            counts.ahead_behind += 1;
        }
    }
    counts
}

/// Formats a repository's display path relative to the owning workspace root.
pub fn format_repo_relative_path(roots: &[ResolvedRoot], repo_root: &Path) -> String {
    if let Some(root) = roots
        .iter()
        .filter(|r| repo_root.starts_with(&r.path))
        .max_by_key(|r| r.path.components().count())
    {
        if repo_root == root.path {
            return if roots.len() > 1 {
                format!("{}/", root.display_name)
            } else {
                ".".to_string()
            };
        }
        if let Ok(rel) = repo_root.strip_prefix(&root.path) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if roots.len() > 1 {
                return format!("{}/{rel_str}", root.display_name);
            }
            return rel_str;
        }
    }
    repo_root.to_string_lossy().replace('\\', "/")
}

/// Filters and deterministically sorts repositories by filter pill and search query.
///
/// Sort order:
/// 1. Workspace root repositories first
/// 2. Dirty repositories before clean repositories
/// 3. Repositories with ahead/behind divergence before synced ones
/// 4. Alphabetical by lowercase name, then relative path
pub fn filter_and_sort_repos(
    items: &[RepoOverviewItem],
    filter: RepoOverviewFilter,
    query: &str,
) -> Vec<RepoOverviewItem> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|tok| tok.to_lowercase())
        .collect();

    let mut out: Vec<RepoOverviewItem> = items
        .iter()
        .filter(|item| match filter {
            RepoOverviewFilter::All => true,
            RepoOverviewFilter::Dirty => item.is_dirty(),
            RepoOverviewFilter::AheadBehind => item.has_ahead_or_behind(),
        })
        .filter(|item| {
            if tokens.is_empty() {
                return true;
            }
            let haystack = format!(
                "{} {} {}",
                item.name.to_lowercase(),
                item.relative_path.to_lowercase(),
                item.head_label.to_lowercase()
            );
            tokens.iter().all(|tok| haystack.contains(tok.as_str()))
        })
        .cloned()
        .collect();

    out.sort_by(|a, b| {
        b.is_root
            .cmp(&a.is_root)
            .then_with(|| b.is_dirty().cmp(&a.is_dirty()))
            .then_with(|| b.has_ahead_or_behind().cmp(&a.has_ahead_or_behind()))
            .then_with(|| b.dirty_count.cmp(&a.dirty_count))
            .then_with(|| (b.ahead + b.behind).cmp(&(a.ahead + a.behind)))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.relative_path.cmp(&b.relative_path))
    });

    out
}

/// Events emitted by [`RepoOverviewModal`] back to `WorkbenchWindow`.
#[derive(Debug, Clone)]
pub enum RepoOverviewEvent {
    OpenRepo { repo_id: RepoId, split_right: bool },
    Refresh,
    Close,
}

/// Modal Multi-Repository Overview overlay (`Ctrl+Shift+G` / `⌘⇧G`).
pub struct RepoOverviewModal {
    workspace_name: String,
    items: Vec<RepoOverviewItem>,
    filtered: Vec<RepoOverviewItem>,
    counts: RepoOverviewCounts,
    filter: RepoOverviewFilter,
    query: String,
    selected_idx: usize,
    input: Entity<InputState>,
    appearance: AppearanceSettings,
    colors: GitVeinColors,
    scroll_handle: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RepoOverviewEvent> for RepoOverviewModal {}

impl RepoOverviewModal {
    pub fn new(
        workspace_name: String,
        items: Vec<RepoOverviewItem>,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let s = strings(appearance.locale);
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(s.sidebar.repo_overview_search_placeholder)
        });
        input.update(cx, |inp, cx| inp.focus(window, cx));

        let counts = compute_repo_overview_counts(&items);
        let filtered = filter_and_sort_repos(&items, RepoOverviewFilter::All, "");

        let sub = cx.subscribe_in(&input, window, |this, inp, ev, _window, cx| match ev {
            InputEvent::Change => {
                this.query = inp.read(cx).value().to_string();
                this.rebuild_filtered(cx);
            }
            InputEvent::PressEnter { .. } => {
                this.open_selected(false, cx);
            }
            _ => {}
        });

        Self {
            workspace_name,
            items,
            filtered,
            counts,
            filter: RepoOverviewFilter::All,
            query: String::new(),
            selected_idx: 0,
            input,
            appearance,
            colors,
            scroll_handle: ScrollHandle::new(),
            _subscriptions: vec![sub],
        }
    }

    pub fn update_items(
        &mut self,
        workspace_name: String,
        items: Vec<RepoOverviewItem>,
        cx: &mut Context<Self>,
    ) {
        self.workspace_name = workspace_name;
        self.counts = compute_repo_overview_counts(&items);
        self.items = items;
        self.rebuild_filtered(cx);
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        cx.notify();
    }

    fn set_filter(&mut self, filter: RepoOverviewFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.rebuild_filtered(cx);
        }
    }

    fn rebuild_filtered(&mut self, cx: &mut Context<Self>) {
        let prev_repo = self
            .filtered
            .get(self.selected_idx)
            .map(|r| r.repo_id.clone());
        self.filtered = filter_and_sort_repos(&self.items, self.filter, &self.query);
        self.selected_idx = prev_repo
            .and_then(|rid| self.filtered.iter().position(|r| r.repo_id == rid))
            .unwrap_or(0);
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.filtered.len();
        if len == 0 {
            return;
        }
        let next = ((self.selected_idx as isize) + delta).rem_euclid(len as isize) as usize;
        if next != self.selected_idx {
            self.selected_idx = next;
            self.scroll_handle.scroll_to_item(next);
            cx.notify();
        }
    }

    fn open_selected(&mut self, split_right: bool, cx: &mut Context<Self>) {
        if let Some(item) = self.filtered.get(self.selected_idx) {
            cx.emit(RepoOverviewEvent::OpenRepo {
                repo_id: item.repo_id.clone(),
                split_right,
            });
        }
    }
}

impl Render for RepoOverviewModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let s = strings(self.appearance.locale).sidebar;
        let selected_idx = self.selected_idx;
        let active_filter = self.filter;
        let counts = self.counts;
        let total_repos = self.items.len();

        let filter_pills = [
            (
                "ro-filter-all",
                RepoOverviewFilter::All,
                format!("{} ({})", s.repo_overview_filter_all, counts.total),
            ),
            (
                "ro-filter-dirty",
                RepoOverviewFilter::Dirty,
                format!("{} ({})", s.repo_overview_filter_dirty, counts.dirty),
            ),
            (
                "ro-filter-ab",
                RepoOverviewFilter::AheadBehind,
                format!(
                    "{} ({})",
                    s.repo_overview_filter_ahead_behind, counts.ahead_behind
                ),
            ),
        ];

        let card_w = px(self.appearance.scale(700.0));
        let card_max_h = px(self.appearance.scale(540.0));

        div()
            .id("repo-overview-backdrop")
            .absolute()
            .inset_0()
            .bg(GitVeinColors::with_alpha(c.background, 0.65))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(self.appearance.scale(64.0)))
            .px_4()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.emit(RepoOverviewEvent::Close);
                }),
            )
            .capture_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.emit(RepoOverviewEvent::Close);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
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
                    "enter" => {
                        let split = ev.keystroke.modifiers.control
                            || ev.keystroke.modifiers.platform
                            || ev.keystroke.modifiers.alt;
                        this.open_selected(split, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("repo-overview-card")
                    .w(card_w)
                    .max_w(gpui::relative(0.92))
                    .max_h(card_max_h)
                    .rounded(px(10.0))
                    .bg(rgb(c.card))
                    .border_1()
                    .border_color(rgb(c.border))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Header
                    .child(
                        div()
                            .h(px(self.appearance.scale(42.0)))
                            .flex_shrink_0()
                            .px_4()
                            .bg(rgb(c.sidebar))
                            .border_b_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(c.foreground))
                                            .child(s.repo_overview_title),
                                    )
                                    .when(!self.workspace_name.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded(px(4.0))
                                                .bg(rgb(c.background))
                                                .border_1()
                                                .border_color(rgb(c.border))
                                                .text_xs()
                                                .text_color(rgb(c.muted_foreground))
                                                .truncate()
                                                .child(self.workspace_name.clone()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .id("repo-overview-refresh")
                                            .px_2()
                                            .py_1()
                                            .rounded(px(5.0))
                                            .bg(rgb(c.background))
                                            .border_1()
                                            .border_color(rgb(c.border))
                                            .text_xs()
                                            .text_color(rgb(c.foreground))
                                            .hover(move |st| {
                                                st.border_color(rgb(c.primary)).bg(rgb(c.accent))
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(RepoOverviewEvent::Refresh);
                                            }))
                                            .child(format!("↻ {}", s.repo_overview_refresh)),
                                    )
                                    .child(
                                        div()
                                            .id("repo-overview-close")
                                            .size(px(24.0))
                                            .rounded(px(5.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(rgb(c.muted_foreground))
                                            .hover(move |st| {
                                                st.bg(rgb(c.accent)).text_color(rgb(c.foreground))
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(RepoOverviewEvent::Close);
                                            }))
                                            .child("×"),
                                    ),
                            ),
                    )
                    // Filter bar + search input
                    .child(
                        div()
                            .px_4()
                            .py_2p5()
                            .border_b_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(Input::new(&self.input).small().cleanable(true))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .flex_wrap()
                                    .children(filter_pills.into_iter().map(
                                        |(id, filter_kind, label)| {
                                            let is_active = active_filter == filter_kind;
                                            div()
                                                .id(id)
                                                .px_2p5()
                                                .py_1()
                                                .rounded(px(5.0))
                                                .border_1()
                                                .border_color(if is_active {
                                                    rgb(c.primary)
                                                } else {
                                                    rgb(c.border)
                                                })
                                                .bg(if is_active {
                                                    GitVeinColors::with_alpha(c.primary, 0.2)
                                                } else {
                                                    rgb(c.background).into()
                                                })
                                                .text_xs()
                                                .font_weight(if is_active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(if is_active {
                                                    rgb(c.foreground)
                                                } else {
                                                    rgb(c.muted_foreground)
                                                })
                                                .hover(move |st| {
                                                    st.border_color(rgb(c.primary))
                                                        .text_color(rgb(c.foreground))
                                                })
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_filter(filter_kind, cx);
                                                }))
                                                .child(label)
                                        },
                                    )),
                            ),
                    )
                    // Repo list body
                    .child(
                        div()
                            .id("repo-overview-list")
                            .flex_1()
                            .min_h(px(140.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .p_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(if self.filtered.is_empty() {
                                vec![div()
                                    .py_8()
                                    .px_4()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_xs()
                                    .text_color(rgb(c.muted_foreground))
                                    .child(if total_repos == 0 {
                                        s.repo_overview_empty
                                    } else {
                                        s.repo_overview_no_match
                                    })
                                    .into_any_element()]
                            } else {
                                self.filtered
                                    .iter()
                                    .enumerate()
                                    .map(|(idx, item)| {
                                        let is_selected = idx == selected_idx;
                                        let rid_open = item.repo_id.clone();
                                        let rid_split = item.repo_id.clone();
                                        let ahead = item.ahead;
                                        let behind = item.behind;
                                        let dirty = item.dirty_count;
                                        let is_clean = dirty == 0 && ahead == 0 && behind == 0;

                                        div()
                                            .id(("repo-overview-row", idx))
                                            .px_3()
                                            .py_2()
                                            .rounded(px(6.0))
                                            .border_1()
                                            .border_color(if is_selected {
                                                GitVeinColors::with_alpha(c.primary, 0.72)
                                            } else {
                                                rgb(c.border).into()
                                            })
                                            .bg(if is_selected {
                                                GitVeinColors::with_alpha(c.primary, 0.14)
                                            } else {
                                                rgb(c.background).into()
                                            })
                                            .hover(move |st| {
                                                st.border_color(rgb(c.primary)).bg(
                                                    GitVeinColors::with_alpha(c.primary, 0.12),
                                                )
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected_idx = idx;
                                                cx.emit(RepoOverviewEvent::OpenRepo {
                                                    repo_id: rid_open.clone(),
                                                    split_right: false,
                                                });
                                            }))
                                            // Left: repo name, badges, relative path
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_0p5()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .min_w_0()
                                                            .child(
                                                                div()
                                                                    .text_size(rems(0.8125))
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(rgb(c.foreground))
                                                                    .truncate()
                                                                    .child(item.name.clone()),
                                                            )
                                                            .when(item.is_root, |d| {
                                                                d.child(
                                                                    div()
                                                                        .px_1p5()
                                                                        .rounded(px(3.0))
                                                                        .bg(
                                                                            GitVeinColors::with_alpha(
                                                                                c.primary, 0.16,
                                                                            ),
                                                                        )
                                                                        .text_size(px(10.0))
                                                                        .text_color(rgb(c.primary))
                                                                        .flex_shrink_0()
                                                                        .child(
                                                                            s.repo_overview_root_badge,
                                                                        ),
                                                                )
                                                            })
                                                            .when(item.is_open_in_dock, |d| {
                                                                d.child(
                                                                    div()
                                                                        .px_1p5()
                                                                        .rounded(px(3.0))
                                                                        .bg(
                                                                            GitVeinColors::with_alpha(
                                                                                c.success, 0.16,
                                                                            ),
                                                                        )
                                                                        .text_size(px(10.0))
                                                                        .text_color(rgb(c.success))
                                                                        .flex_shrink_0()
                                                                        .child(
                                                                            s.repo_overview_open_badge,
                                                                        ),
                                                                )
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(c.muted_foreground))
                                                            .truncate()
                                                            .child(item.relative_path.clone()),
                                                    ),
                                            )
                                            // Right: branch, ahead/behind, dirty/clean, split button
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .child(
                                                        div()
                                                            .px_2()
                                                            .py_0p5()
                                                            .rounded(px(4.0))
                                                            .bg(rgb(c.card))
                                                            .border_1()
                                                            .border_color(rgb(c.border))
                                                            .text_color(rgb(c.foreground))
                                                            .max_w(px(self.appearance.scale(150.0)))
                                                            .truncate()
                                                            .child(format!("⎇ {}", item.head_label)),
                                                    )
                                                    .when(ahead > 0, |d| {
                                                        d.child(
                                                            div()
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded(px(4.0))
                                                                .bg(GitVeinColors::with_alpha(
                                                                    c.success, 0.15,
                                                                ))
                                                                .text_color(rgb(c.success))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .child(format!("↑{ahead}")),
                                                        )
                                                    })
                                                    .when(behind > 0, |d| {
                                                        d.child(
                                                            div()
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded(px(4.0))
                                                                .bg(GitVeinColors::with_alpha(
                                                                    c.link, 0.16,
                                                                ))
                                                                .text_color(rgb(c.link))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .child(format!("↓{behind}")),
                                                        )
                                                    })
                                                    .when(dirty > 0, |d| {
                                                        d.child(
                                                            div()
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded(px(4.0))
                                                                .bg(GitVeinColors::with_alpha(
                                                                    c.error, 0.14,
                                                                ))
                                                                .text_color(rgb(c.warning))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .child(format!("~{dirty}")),
                                                        )
                                                    })
                                                    .when(is_clean, |d| {
                                                        d.child(
                                                            div()
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded(px(4.0))
                                                                .text_color(rgb(c.muted_foreground))
                                                                .child(s.repo_overview_clean_badge),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .id(("repo-overview-split", idx))
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded(px(4.0))
                                                            .bg(rgb(c.card))
                                                            .border_1()
                                                            .border_color(rgb(c.border))
                                                            .text_color(rgb(c.muted_foreground))
                                                            .hover(move |st| {
                                                                st.border_color(rgb(c.primary))
                                                                    .text_color(rgb(c.foreground))
                                                            })
                                                            .cursor_pointer()
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |_, _, _, cx| {
                                                                    cx.emit(
                                                                        RepoOverviewEvent::OpenRepo {
                                                                            repo_id: rid_split
                                                                                .clone(),
                                                                            split_right: true,
                                                                        },
                                                                    );
                                                                },
                                                            ))
                                                            .child("◫"),
                                                    ),
                                            )
                                            .into_any_element()
                                    })
                                    .collect()
                            }),
                    )
                    // Footer
                    .child(
                        div()
                            .h(px(self.appearance.scale(30.0)))
                            .flex_shrink_0()
                            .px_4()
                            .bg(rgb(c.sidebar))
                            .border_t_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(rgb(c.muted_foreground))
                            .child(s.repo_overview_footer_hint)
                            .child(format!("{}/{}", self.filtered.len(), total_repos)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[allow(clippy::too_many_arguments)]
    fn sample_repo(
        id: &str,
        name: &str,
        rel: &str,
        is_root: bool,
        branch: &str,
        ahead: u32,
        behind: u32,
        dirty: usize,
    ) -> RepoOverviewItem {
        RepoOverviewItem {
            repo_id: RepoId(id.to_string()),
            name: name.to_string(),
            relative_path: rel.to_string(),
            is_root,
            head_label: branch.to_string(),
            ahead,
            behind,
            dirty_count: dirty,
            is_open_in_dock: false,
        }
    }

    #[test]
    fn repo_overview_counts_and_filtering() {
        let items = vec![
            sample_repo("r1", "monorepo", ".", true, "main", 0, 0, 0),
            sample_repo("r2", "web-app", "apps/web", false, "feat/ui", 2, 0, 4),
            sample_repo("r3", "core-sdk", "libs/core", false, "main", 0, 3, 0),
            sample_repo("r4", "docs", "docs", false, "release", 1, 1, 2),
        ];

        let counts = compute_repo_overview_counts(&items);
        assert_eq!(
            counts,
            RepoOverviewCounts {
                total: 4,
                dirty: 2,
                ahead_behind: 3,
            }
        );

        let all = filter_and_sort_repos(&items, RepoOverviewFilter::All, "");
        assert_eq!(all.len(), 4);
        // Root repo first, then dirty repos ordered by dirty count, then ahead/behind
        assert_eq!(all[0].repo_id, RepoId("r1".into()));
        assert_eq!(all[1].repo_id, RepoId("r2".into()));
        assert_eq!(all[2].repo_id, RepoId("r4".into()));
        assert_eq!(all[3].repo_id, RepoId("r3".into()));

        let dirty_only = filter_and_sort_repos(&items, RepoOverviewFilter::Dirty, "");
        assert_eq!(
            dirty_only
                .iter()
                .map(|i| i.repo_id.0.as_str())
                .collect::<Vec<_>>(),
            vec!["r2", "r4"]
        );

        let ab_only = filter_and_sort_repos(&items, RepoOverviewFilter::AheadBehind, "");
        assert_eq!(
            ab_only
                .iter()
                .map(|i| i.repo_id.0.as_str())
                .collect::<Vec<_>>(),
            vec!["r2", "r4", "r3"]
        );

        // Multi-token search across name, path, and branch
        let searched = filter_and_sort_repos(&items, RepoOverviewFilter::All, "apps feat");
        assert_eq!(searched.len(), 1);
        assert_eq!(searched[0].repo_id, RepoId("r2".into()));

        let no_match = filter_and_sort_repos(&items, RepoOverviewFilter::Dirty, "core-sdk");
        assert!(no_match.is_empty());
    }

    #[test]
    fn format_repo_relative_path_handles_single_and_multi_root() {
        let single = vec![ResolvedRoot {
            path: PathBuf::from("/ws/project"),
            display_name: "project".to_string(),
        }];
        assert_eq!(
            format_repo_relative_path(&single, Path::new("/ws/project")),
            "."
        );
        assert_eq!(
            format_repo_relative_path(&single, Path::new("/ws/project/packages/api")),
            "packages/api"
        );

        let multi = vec![
            ResolvedRoot {
                path: PathBuf::from("/ws/a"),
                display_name: "alpha".to_string(),
            },
            ResolvedRoot {
                path: PathBuf::from("/ws/b"),
                display_name: "beta".to_string(),
            },
        ];
        assert_eq!(
            format_repo_relative_path(&multi, Path::new("/ws/a")),
            "alpha/"
        );
        assert_eq!(
            format_repo_relative_path(&multi, Path::new("/ws/b/sub/repo")),
            "beta/sub/repo"
        );
    }
}
