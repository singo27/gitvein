//! Git Graph toolbar, repository selector dropdown, and branch filter dropdown.

use gitvein_config::{InspectorPos, Locale};
use gpui::{
    anchored, deferred, div, point, prelude::FluentBuilder as _, px, rgb, Anchor, Context,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled,
};
use gpui_component::input::Input;
use gpui_component::Sizable;

use super::{format_author_dropdown_label, short_label, GitGraphEvent, GitGraphView};
use crate::i18n::strings;
use crate::theme::GitVeinColors;

impl GitGraphView {
    pub(super) fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let is_en = locale == Locale::EnUs;

        let cur_summary = self
            .available_repos
            .iter()
            .find(|r| r.repo.id == self.repo.id)
            .and_then(|r| r.summary.as_ref());
        let repo_label = match cur_summary {
            Some(sum) if sum.dirty_count > 0 => {
                format!(
                    "{} · {} (~{})",
                    self.repo.name, sum.head_label, sum.dirty_count
                )
            }
            Some(sum) => format!("{} · {}", self.repo.name, sum.head_label),
            None => self.repo.name.clone(),
        };
        let branch_label = self
            .query
            .branch
            .as_deref()
            .unwrap_or(if is_en { "All" } else { "全部" })
            .to_string();
        let branch_prefix = if is_en { "Branch" } else { "分支" };
        let author_label = self
            .query
            .author
            .as_deref()
            .unwrap_or(if is_en { "All" } else { "全部" })
            .to_string();
        let repo_was_open = self.repo_dropdown_open;
        let branch_was_open = self.branch_dropdown_open;
        let author_was_open = self.author_dropdown_open;
        let show_remotes = self.query.show_remote_branches;
        let history_mode = self.history_search_mode;
        let remotes_label = match (show_remotes, is_en) {
            (true, true) => "☑ Remotes",
            (false, true) => "☐ Remotes",
            (true, false) => "☑ 远端",
            (false, false) => "☐ 远端",
        };
        let history_toggle_label = format!(
            "{} {}",
            if history_mode { "☑" } else { "☐" },
            s.git_graph.full_history_search
        );
        let compact_active = self.is_history_search_active()
            || self.layout.compact_mode
            || !self.query.text_filter.trim().is_empty();
        let compact_badge_label = if is_en { "Compact" } else { "紧凑列表" };
        let path_filter = self.query.path_filter.clone();
        let compare_badge = match (&self.selected_hash, &self.compare_hash) {
            (Some(a), Some(b)) => Some(format!(
                "{} {} ↔ {} ×",
                if is_en { "Compare" } else { "对比" },
                short_label(a),
                short_label(b)
            )),
            _ => None,
        };
        let pos_label = match (self.inspector_pos, is_en) {
            (InspectorPos::Bottom, true) => "Inspector: Bottom",
            (InspectorPos::Right, true) => "Inspector: Right",
            (InspectorPos::Bottom, false) => "详情: 底部",
            (InspectorPos::Right, false) => "详情: 右侧",
        };
        let insp_label = match (self.inspector_open, is_en) {
            (true, true) => "Hide Inspector",
            (false, true) => "Show Inspector",
            (true, false) => "收起详情",
            (false, false) => "显示详情",
        };

        div()
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.card))
            .border_b_1()
            .border_color(rgb(c.border))
            .px_2()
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
                            .relative()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("graph-repo-switcher")
                                    .h(px(24.0))
                                    .max_w(px(220.0))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(if self.repo_dropdown_open {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.border)
                                    })
                                    .text_color(rgb(c.foreground))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            if this.repo_dropdown_open == repo_was_open {
                                                this.repo_dropdown_open = !repo_was_open;
                                                this.branch_dropdown_open = false;
                                                this.author_dropdown_open = false;
                                                this.dismiss_tag_popover(cx);
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child(div().min_w_0().truncate().child(repo_label))
                                    .child(div().flex_shrink_0().child("▾")),
                            )
                            .when(self.repo_dropdown_open, |this| {
                                this.child(
                                    div().absolute().top_full().left_0().child(
                                        deferred(
                                            anchored()
                                                .anchor(Anchor::TopLeft)
                                                .offset(point(px(0.0), px(4.0)))
                                                .snap_to_window_with_margin(px(8.0))
                                                .child(self.render_repo_dropdown_menu(cx)),
                                        )
                                        .with_priority(1),
                                    ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("graph-branch-switcher")
                                    .h(px(24.0))
                                    .max_w(px(160.0))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(if self.branch_dropdown_open {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.border)
                                    })
                                    .text_color(rgb(c.foreground))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            if this.branch_dropdown_open == branch_was_open {
                                                this.branch_dropdown_open = !branch_was_open;
                                                this.repo_dropdown_open = false;
                                                this.author_dropdown_open = false;
                                                this.dismiss_tag_popover(cx);
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(format!("{branch_prefix}: {branch_label}")),
                                    )
                                    .child(div().flex_shrink_0().child("▾")),
                            )
                            .when(self.branch_dropdown_open, |this| {
                                this.child(
                                    div().absolute().top_full().left_0().child(
                                        deferred(
                                            anchored()
                                                .anchor(Anchor::TopLeft)
                                                .offset(point(px(0.0), px(4.0)))
                                                .snap_to_window_with_margin(px(8.0))
                                                .child(self.render_branch_dropdown_menu(cx)),
                                        )
                                        .with_priority(1),
                                    ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("graph-author-switcher")
                                    .h(px(24.0))
                                    .max_w(px(160.0))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .bg(if self.query.author.is_some() {
                                        GitVeinColors::with_alpha(c.primary, 0.14)
                                    } else {
                                        rgb(c.background).into()
                                    })
                                    .border_1()
                                    .border_color(
                                        if self.author_dropdown_open || self.query.author.is_some()
                                        {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.border)
                                        },
                                    )
                                    .text_color(rgb(c.foreground))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            if this.author_dropdown_open == author_was_open {
                                                let next_open = !author_was_open;
                                                this.author_dropdown_open = next_open;
                                                this.repo_dropdown_open = false;
                                                this.branch_dropdown_open = false;
                                                this.dismiss_tag_popover(cx);
                                                if next_open
                                                    && !this.authors_loaded
                                                    && !this.authors_loading
                                                {
                                                    this.load_repo_authors(window, cx);
                                                }
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child(div().min_w_0().truncate().child(format!(
                                        "{}: {author_label}",
                                        s.git_graph.author_prefix
                                    )))
                                    .child(div().flex_shrink_0().child("▾")),
                            )
                            .when(self.author_dropdown_open, |this| {
                                this.child(
                                    div().absolute().top_full().left_0().child(
                                        deferred(
                                            anchored()
                                                .anchor(Anchor::TopLeft)
                                                .offset(point(px(0.0), px(4.0)))
                                                .snap_to_window_with_margin(px(8.0))
                                                .child(self.render_author_dropdown_menu(cx)),
                                        )
                                        .with_priority(1),
                                    ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("graph-toggle-remotes")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if show_remotes {
                                GitVeinColors::with_alpha(c.primary, 0.55)
                            } else {
                                rgb(c.border).into()
                            })
                            .bg(if show_remotes {
                                GitVeinColors::with_alpha(c.primary, 0.14)
                            } else {
                                rgb(c.background).into()
                            })
                            .text_color(if show_remotes {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.query.show_remote_branches = !this.query.show_remote_branches;
                                this.reload_graph(window, cx);
                            }))
                            .child(remotes_label),
                    )
                    .child(
                        div()
                            .w(px(176.0))
                            .child(Input::new(&self.filter_input).xsmall().cleanable(true)),
                    )
                    .child(
                        div()
                            .id("graph-toggle-history-search")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if history_mode {
                                GitVeinColors::with_alpha(c.primary, 0.55)
                            } else {
                                rgb(c.border).into()
                            })
                            .bg(if history_mode {
                                GitVeinColors::with_alpha(c.primary, 0.14)
                            } else {
                                rgb(c.background).into()
                            })
                            .text_color(if history_mode {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_history_search_mode(window, cx);
                            }))
                            .child(history_toggle_label),
                    )
                    .when(compact_active, |this| {
                        this.child(
                            div()
                                .h(px(22.0))
                                .px_1p5()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.primary, 0.14))
                                .border_1()
                                .border_color(GitVeinColors::with_alpha(c.primary, 0.45))
                                .text_color(rgb(c.primary))
                                .flex()
                                .items_center()
                                .flex_shrink_0()
                                .child(compact_badge_label),
                        )
                    })
                    .when_some(path_filter, |this, path| {
                        this.child(
                            div()
                                .id("graph-clear-path-filter")
                                .h(px(24.0))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.primary, 0.16))
                                .border_1()
                                .border_color(GitVeinColors::with_alpha(c.primary, 0.55))
                                .text_color(rgb(c.foreground))
                                .flex()
                                .items_center()
                                .gap_1()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.query.path_filter = None;
                                    this.reload_graph(window, cx);
                                }))
                                .child(format!("{}: {path} ×", s.git_graph.file_history)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .when_some(compare_badge, |this, label| {
                        this.child(
                            div()
                                .id("graph-clear-compare")
                                .h(px(24.0))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.warning, 0.2))
                                .border_1()
                                .border_color(GitVeinColors::with_alpha(c.warning, 0.6))
                                .text_color(rgb(c.foreground))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.compare_hash = None;
                                    this.compare_files = None;
                                    if let Some(h) = this.selected_hash.clone() {
                                        this.load_details(h, window, cx);
                                    }
                                    cx.notify();
                                }))
                                .child(label),
                        )
                    })
                    .child(
                        div()
                            .id("graph-toggle-pos")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |st| {
                                st.text_color(rgb(c.foreground))
                                    .border_color(rgb(c.primary))
                            })
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_pos = match this.inspector_pos {
                                    InspectorPos::Bottom => InspectorPos::Right,
                                    InspectorPos::Right => InspectorPos::Bottom,
                                };
                                cx.notify();
                            }))
                            .child(pos_label),
                    )
                    .child(
                        div()
                            .id("graph-toggle-inspector")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |st| {
                                st.text_color(rgb(c.foreground))
                                    .border_color(rgb(c.primary))
                            })
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = !this.inspector_open;
                                cx.notify();
                            }))
                            .child(insp_label),
                    ),
            )
    }

    fn render_repo_dropdown_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        div()
            .id("repo-dropdown-menu")
            .occlude()
            .w(px(280.0))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .bg(rgb(c.card))
            .border_1()
            .border_color(rgb(c.border))
            .rounded(px(6.0))
            .shadow_lg()
            .p_1()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.repo_dropdown_open {
                    this.repo_dropdown_open = false;
                    cx.notify();
                }
            }))
            .children(self.available_repos.iter().enumerate().map(|(i, opt)| {
                let is_cur = opt.repo.id == self.repo.id;
                let target_id = opt.repo.id.clone();
                let label = match &opt.summary {
                    Some(sum) if sum.dirty_count > 0 => {
                        format!(
                            "{} · {} (~{})",
                            opt.repo.name, sum.head_label, sum.dirty_count
                        )
                    }
                    Some(sum) => format!("{} · {}", opt.repo.name, sum.head_label),
                    None => opt.repo.name.clone(),
                };
                div()
                    .id(("repo-opt", i))
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .text_xs()
                    .truncate()
                    .bg(if is_cur {
                        GitVeinColors::with_alpha(c.primary, 0.2)
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(rgb(c.foreground))
                    .hover(move |st| st.bg(rgb(c.accent)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.repo_dropdown_open = false;
                        cx.emit(GitGraphEvent::SwitchRepo(target_id.clone()));
                        cx.notify();
                    }))
                    .child(label)
            }))
    }

    fn render_branch_dropdown_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let s = strings(self.appearance.locale);
        let branches: Vec<String> = self
            .page
            .as_ref()
            .map(|p| p.branches.clone())
            .unwrap_or_default();
        div()
            .id("branch-dropdown-menu")
            .occlude()
            .w(px(240.0))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .bg(rgb(c.card))
            .border_1()
            .border_color(rgb(c.border))
            .rounded(px(6.0))
            .shadow_lg()
            .p_1()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.branch_dropdown_open {
                    this.branch_dropdown_open = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("branch-opt-all")
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .text_xs()
                    .truncate()
                    .bg(if self.query.branch.is_none() {
                        GitVeinColors::with_alpha(c.primary, 0.2)
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(rgb(c.foreground))
                    .hover(move |st| st.bg(rgb(c.accent)))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.branch_dropdown_open = false;
                        this.query.branch = None;
                        this.reload_graph(window, cx);
                    }))
                    .child(s.git_graph.all_branches),
            )
            .children(branches.into_iter().enumerate().map(|(i, b)| {
                let is_cur = self.query.branch.as_deref() == Some(b.as_str());
                let branch_name = b.clone();
                div()
                    .id(("branch-opt", i))
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .text_xs()
                    .truncate()
                    .bg(if is_cur {
                        GitVeinColors::with_alpha(c.primary, 0.2)
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(rgb(c.foreground))
                    .hover(move |st| st.bg(rgb(c.accent)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.branch_dropdown_open = false;
                        this.query.branch = Some(branch_name.clone());
                        this.reload_graph(window, cx);
                    }))
                    .child(b)
            }))
    }

    fn render_author_dropdown_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let s = strings(self.appearance.locale).git_graph;
        let authors = self.repo_authors.clone();
        let loading = self.authors_loading;
        div()
            .id("author-dropdown-menu")
            .occlude()
            .w(px(280.0))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .bg(rgb(c.card))
            .border_1()
            .border_color(rgb(c.border))
            .rounded(px(6.0))
            .shadow_lg()
            .p_1()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.author_dropdown_open {
                    this.author_dropdown_open = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("author-opt-all")
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .text_xs()
                    .truncate()
                    .bg(if self.query.author.is_none() {
                        GitVeinColors::with_alpha(c.primary, 0.2)
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(rgb(c.foreground))
                    .hover(move |st| st.bg(rgb(c.accent)))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.author_dropdown_open = false;
                        this.query.author = None;
                        this.reload_graph(window, cx);
                    }))
                    .child(s.all_authors),
            )
            .when(loading, |d| {
                d.child(
                    div()
                        .px_2()
                        .py_1p5()
                        .text_xs()
                        .text_color(rgb(c.muted_foreground))
                        .child(s.loading_authors),
                )
            })
            .when(!loading && authors.is_empty(), |d| {
                d.child(
                    div()
                        .px_2()
                        .py_1p5()
                        .text_xs()
                        .text_color(rgb(c.muted_foreground))
                        .child(s.no_authors),
                )
            })
            .children(authors.into_iter().enumerate().map(|(i, author)| {
                let is_cur = self.query.author.as_deref() == Some(author.name.as_str());
                let label = format_author_dropdown_label(&author);
                let author_name = author.name;
                div()
                    .id(("author-opt", i))
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .text_xs()
                    .truncate()
                    .bg(if is_cur {
                        GitVeinColors::with_alpha(c.primary, 0.2)
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(rgb(c.foreground))
                    .hover(move |st| st.bg(rgb(c.accent)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.author_dropdown_open = false;
                        this.query.author = Some(author_name.clone());
                        this.reload_graph(window, cx);
                    }))
                    .child(label)
            }))
    }
}
