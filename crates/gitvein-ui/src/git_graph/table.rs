//! Virtualized commit graph table rows and ref badges.

use std::sync::Arc;

use gitvein_config::Locale;
use gitvein_git::{CommitRow, RefBadgeKind, UNCOMMITTED_HASH};
use gpui::{
    div, prelude::FluentBuilder as _, px, rems, rgb, uniform_list, Context, Entity,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled,
};

use super::graph_canvas::{graph_column_width_scaled, render_graph_cell};
use super::{format_timestamp, GitGraphView};
use crate::context_menu::ContextTarget;
use crate::i18n::strings;
use crate::theme::GitVeinColors;

pub(super) enum RowEntry<'a> {
    Uncommitted(usize),
    Commit(&'a CommitRow),
}

impl GitGraphView {
    pub(super) fn render_graph_table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let app = &self.appearance;
        let s = strings(app.locale);
        let is_en = app.locale == Locale::EnUs;
        let history_active = self.is_history_search_active();
        let compact_mode = history_active || self.layout.compact_mode;
        let graph_w = graph_column_width_scaled(&self.layout, app.ui_scale);
        let date_w = app.scale(96.0);
        let author_w = app.scale(86.0);
        let sha_w = app.scale(64.0);
        let row_count = self.total_rows();
        let more_available =
            !history_active && self.page.as_ref().is_some_and(|p| p.more_available);

        div()
            .id("git-graph-table")
            .track_focus(&self.table_focus_handle)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.handle_graph_key_down(ev, window, cx);
            }))
            .when(history_active, |this| {
                let status_text = if self.history_search_loading {
                    s.git_graph.searching_history.to_string()
                } else if let Some(err) = &self.history_search_error {
                    err.clone()
                } else {
                    format!(
                        "{} {}",
                        self.history_search_hits.len(),
                        s.git_graph.history_matches_label
                    )
                };
                this.child(
                    div()
                        .h(px(app.scale(26.0)))
                        .flex_shrink_0()
                        .bg(GitVeinColors::with_alpha(c.primary, 0.1))
                        .border_b_1()
                        .border_color(GitVeinColors::with_alpha(c.primary, 0.35))
                        .px_2()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .truncate()
                                .text_color(if self.history_search_error.is_some() {
                                    rgb(c.error)
                                } else {
                                    rgb(c.foreground)
                                })
                                .child(status_text),
                        )
                        .child(
                            div()
                                .id("graph-exit-history-search")
                                .px_2()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.foreground))
                                .hover(move |st| st.border_color(rgb(c.primary)))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.exit_history_search(window, cx);
                                }))
                                .child(s.git_graph.clear_history_search),
                        ),
                )
            })
            .child(
                // Table header
                div()
                    .h(px(app.scale(26.0)))
                    .flex_shrink_0()
                    .bg(rgb(c.sidebar))
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .px_2()
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(rgb(c.muted_foreground))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .when(!compact_mode, |this| {
                        this.child(
                            div()
                                .w(px(graph_w))
                                .flex_shrink_0()
                                .child(s.git_graph.col_graph),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .child(s.git_graph.col_description),
                    )
                    .child(
                        div()
                            .w(px(date_w))
                            .flex_shrink_0()
                            .child(s.git_graph.col_date),
                    )
                    .child(
                        div()
                            .w(px(author_w))
                            .flex_shrink_0()
                            .child(s.git_graph.col_author),
                    )
                    .child(
                        div()
                            .w(px(sha_w))
                            .flex_shrink_0()
                            .text_right()
                            .child(s.git_graph.col_commit),
                    ),
            )
            .child(if history_active {
                if self.history_search_loading && row_count == 0 {
                    div()
                        .flex_1()
                        .p_6()
                        .text_xs()
                        .text_color(rgb(c.muted_foreground))
                        .child(s.git_graph.searching_history)
                        .into_any_element()
                } else if let Some(err) = &self.history_search_error {
                    div()
                        .flex_1()
                        .p_6()
                        .text_xs()
                        .text_color(rgb(c.error))
                        .child(err.clone())
                        .into_any_element()
                } else if row_count == 0 {
                    div()
                        .flex_1()
                        .p_6()
                        .text_xs()
                        .text_color(rgb(c.muted_foreground))
                        .child(s.git_graph.no_history_matches)
                        .into_any_element()
                } else {
                    let entity = cx.entity().clone();
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            uniform_list(
                                "git-history-search-rows",
                                row_count,
                                move |range, _window, cx| {
                                    let view = entity.read(cx);
                                    let c = view.colors;
                                    let locale = view.appearance.locale;
                                    let row_h = view.appearance.graph_row_height();
                                    let date_w = view.appearance.scale(96.0);
                                    let author_w = view.appearance.scale(86.0);
                                    let sha_w = view.appearance.scale(64.0);
                                    let sel_hash = view.selected_hash.as_deref();
                                    let cmp_hash = view.compare_hash.as_deref();

                                    range
                                        .map(|idx| {
                                            let Some(hit) = view.history_search_hits.get(idx)
                                            else {
                                                return div().h(px(row_h)).into_any_element();
                                            };
                                            let is_sel = sel_hash == Some(hit.hash.as_str());
                                            let is_cmp = cmp_hash == Some(hit.hash.as_str());
                                            let row_bg = if is_sel {
                                                GitVeinColors::with_alpha(c.primary, 0.16)
                                            } else if is_cmp {
                                                GitVeinColors::with_alpha(c.warning, 0.18)
                                            } else {
                                                gpui::transparent_black()
                                            };
                                            let ent_click = entity.clone();
                                            let click_hash = hit.hash.clone();
                                            let date_str = format_timestamp(hit.timestamp, locale);

                                            div()
                                                .id(("history-hit-row", idx))
                                                .h(px(row_h))
                                                .w_full()
                                                .px_2()
                                                .flex()
                                                .items_center()
                                                .bg(row_bg)
                                                .border_b_1()
                                                .border_color(GitVeinColors::with_alpha(
                                                    c.border, 0.35,
                                                ))
                                                .hover(move |st| {
                                                    if !is_sel && !is_cmp {
                                                        st.bg(GitVeinColors::with_alpha(
                                                            c.foreground,
                                                            0.05,
                                                        ))
                                                    } else {
                                                        st
                                                    }
                                                })
                                                .text_xs()
                                                .cursor_pointer()
                                                .on_click(move |ev, window, cx| {
                                                    let shift = ev.modifiers().shift;
                                                    let h = click_hash.clone();
                                                    ent_click.update(cx, |this, cx| {
                                                        window.focus(&this.table_focus_handle, cx);
                                                        this.select_commit(h, shift, window, cx);
                                                    });
                                                })
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .px_2()
                                                        .truncate()
                                                        .text_size(rems(0.8125))
                                                        .text_color(rgb(c.foreground))
                                                        .child(hit.subject.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(date_w))
                                                        .flex_shrink_0()
                                                        .truncate()
                                                        .text_color(rgb(c.muted_foreground))
                                                        .child(date_str),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(author_w))
                                                        .flex_shrink_0()
                                                        .truncate()
                                                        .text_color(rgb(c.muted_foreground))
                                                        .child(hit.author.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(sha_w))
                                                        .flex_shrink_0()
                                                        .text_right()
                                                        .text_color(rgb(c.muted_foreground))
                                                        .child(hit.short_hash.clone()),
                                                )
                                                .into_any_element()
                                        })
                                        .collect()
                                },
                            )
                            .track_scroll(&self.list_scroll)
                            .flex_1()
                            .min_h_0(),
                        )
                        .into_any_element()
                }
            } else if let Some(err) = &self.error {
                let msg = if is_en {
                    format!("Failed to load repository history: {err}")
                } else {
                    format!("无法读取仓库历史: {err}")
                };
                div()
                    .flex_1()
                    .p_6()
                    .text_xs()
                    .text_color(rgb(c.error))
                    .child(msg)
                    .into_any_element()
            } else if self.loading && row_count == 0 {
                div()
                    .flex_1()
                    .p_6()
                    .text_xs()
                    .text_color(rgb(c.muted_foreground))
                    .child(s.git_graph.loading_graph)
                    .into_any_element()
            } else if row_count == 0 {
                div()
                    .flex_1()
                    .p_6()
                    .text_xs()
                    .text_color(rgb(c.muted_foreground))
                    .child(s.git_graph.no_matching_commits)
                    .into_any_element()
            } else {
                let entity = cx.entity().clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        uniform_list("git-graph-rows", row_count, move |range, _window, cx| {
                            let view = entity.read(cx);
                            let c = view.colors;
                            let locale = view.appearance.locale;
                            let s = strings(locale);
                            let is_en = locale == Locale::EnUs;
                            let ui_scale = view.appearance.ui_scale;
                            let row_h = view.appearance.graph_row_height();
                            let badge_h = view.appearance.scale(18.0);
                            let date_w = view.appearance.scale(96.0);
                            let author_w = view.appearance.scale(86.0);
                            let sha_w = view.appearance.scale(64.0);
                            let layout = Arc::clone(&view.layout);
                            let compact = layout.compact_mode;
                            let gw = graph_column_width_scaled(&layout, ui_scale);
                            let show_remotes = view.query.show_remote_branches;
                            let sel_hash = view.selected_hash.as_deref();
                            let cmp_hash = view.compare_hash.as_deref();

                            range
                                .map(|idx| {
                                    let Some(entry) = view.row_commit_at(idx) else {
                                        return div().h(px(row_h)).into_any_element();
                                    };
                                    let (
                                        hash_owned,
                                        subject,
                                        date_str,
                                        author,
                                        short,
                                        is_uncommitted,
                                        refs,
                                    ) = match entry {
                                        RowEntry::Uncommitted(cnt) => (
                                            UNCOMMITTED_HASH.to_string(),
                                            format!("{} ({cnt})", s.git_graph.uncommitted_changes),
                                            if is_en { "Worktree" } else { "工作区" }.to_string(),
                                            "Working Tree".to_string(),
                                            "WORK".to_string(),
                                            true,
                                            Vec::new(),
                                        ),
                                        RowEntry::Commit(cm) => (
                                            cm.hash.clone(),
                                            cm.subject.clone(),
                                            format_timestamp(cm.timestamp, locale),
                                            cm.author.clone(),
                                            cm.short_hash.clone(),
                                            false,
                                            cm.refs
                                                .iter()
                                                .filter(|r| {
                                                    show_remotes
                                                        || r.kind != RefBadgeKind::RemoteBranch
                                                })
                                                .cloned()
                                                .collect(),
                                        ),
                                    };
                                    let is_sel = sel_hash == Some(hash_owned.as_str());
                                    let is_cmp = cmp_hash == Some(hash_owned.as_str());
                                    let ctx_target = if is_uncommitted {
                                        ContextTarget::GitGraphUncommitted {
                                            repo_id: view.repo.id.clone(),
                                        }
                                    } else {
                                        ContextTarget::GitGraphCommit {
                                            repo_id: view.repo.id.clone(),
                                            commit_hash: hash_owned.clone(),
                                        }
                                    };
                                    let is_ctx = view.is_context_highlighted(&ctx_target);
                                    let row_bg = if is_sel {
                                        GitVeinColors::with_alpha(c.primary, 0.16)
                                    } else if is_cmp {
                                        GitVeinColors::with_alpha(c.warning, 0.18)
                                    } else if is_ctx {
                                        GitVeinColors::with_alpha(c.primary, 0.08)
                                    } else {
                                        gpui::transparent_black()
                                    };
                                    let ent_click = entity.clone();
                                    let ent_ctx = entity.clone();
                                    let click_hash = hash_owned.clone();

                                    div()
                                        .id(("commit-row", idx))
                                        .h(px(row_h))
                                        .w_full()
                                        .px_2()
                                        .flex()
                                        .items_center()
                                        .bg(row_bg)
                                        .when(is_ctx, |d| {
                                            d.border_1().border_color(GitVeinColors::with_alpha(
                                                c.primary, 0.55,
                                            ))
                                        })
                                        .when(!is_ctx, |d| {
                                            d.border_b_1().border_color(GitVeinColors::with_alpha(
                                                c.border, 0.35,
                                            ))
                                        })
                                        .hover(move |st| {
                                            if !is_sel && !is_cmp && !is_ctx {
                                                st.bg(GitVeinColors::with_alpha(c.foreground, 0.05))
                                            } else {
                                                st
                                            }
                                        })
                                        .text_xs()
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            move |ev: &MouseDownEvent, window, cx| {
                                                cx.stop_propagation();
                                                let pos = ev.position;
                                                ent_ctx.update(cx, |this, cx| {
                                                    this.open_graph_row_context_menu(
                                                        idx, pos, window, cx,
                                                    );
                                                });
                                            },
                                        )
                                        .on_click(move |ev, window, cx| {
                                            let shift = ev.modifiers().shift;
                                            let h = click_hash.clone();
                                            ent_click.update(cx, |this, cx| {
                                                window.focus(&this.table_focus_handle, cx);
                                                this.select_commit(h, shift, window, cx);
                                            });
                                        })
                                        .when(!compact, |this| {
                                            this.child(render_graph_cell(
                                                Arc::clone(&layout),
                                                idx,
                                                gw,
                                                ui_scale,
                                                c,
                                            ))
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .px_2()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .overflow_hidden()
                                                .children(refs.into_iter().enumerate().map(
                                                    |(badge_idx, badge)| {
                                                        render_ref_badge(
                                                            &badge.name,
                                                            badge.kind,
                                                            idx,
                                                            badge_idx,
                                                            badge_h,
                                                            c,
                                                            entity.clone(),
                                                        )
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(rems(0.8125))
                                                        .text_color(if is_uncommitted {
                                                            rgb(c.warning)
                                                        } else {
                                                            rgb(c.foreground)
                                                        })
                                                        .when(is_uncommitted, |d| {
                                                            d.font_weight(gpui::FontWeight::MEDIUM)
                                                        })
                                                        .child(subject),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(date_w))
                                                .flex_shrink_0()
                                                .truncate()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(date_str),
                                        )
                                        .child(
                                            div()
                                                .w(px(author_w))
                                                .flex_shrink_0()
                                                .truncate()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(author),
                                        )
                                        .child(
                                            div()
                                                .w(px(sha_w))
                                                .flex_shrink_0()
                                                .text_right()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(short),
                                        )
                                        .into_any_element()
                                })
                                .collect()
                        })
                        .track_scroll(&self.list_scroll)
                        .flex_1()
                        .min_h_0(),
                    )
                    .when(more_available, |this| {
                        let page_size = self.page_size;
                        this.child(
                            div()
                                .id("graph-load-more")
                                .h(px(self.appearance.scale(28.0)))
                                .flex_shrink_0()
                                .bg(rgb(c.sidebar))
                                .border_t_1()
                                .border_color(rgb(c.border))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(rgb(c.link))
                                .hover(move |st| st.bg(rgb(c.accent)))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.load_more_commits(window, cx);
                                }))
                                .child(format!("{} (+{page_size})", s.git_graph.load_more)),
                        )
                    })
                    .into_any_element()
            })
    }
}

fn render_ref_badge(
    name: &str,
    kind: RefBadgeKind,
    row_idx: usize,
    badge_idx: usize,
    height_px: f32,
    c: GitVeinColors,
    entity: Entity<GitGraphView>,
) -> gpui::AnyElement {
    let (bg, border, fg, prefix) = match kind {
        RefBadgeKind::Head => (
            GitVeinColors::with_alpha(c.primary, 0.22),
            GitVeinColors::with_alpha(c.primary, 0.65),
            c.foreground,
            "● ",
        ),
        RefBadgeKind::LocalBranch => (
            GitVeinColors::with_alpha(c.success, 0.16),
            GitVeinColors::with_alpha(c.success, 0.55),
            c.foreground,
            "",
        ),
        RefBadgeKind::RemoteBranch => (
            GitVeinColors::with_alpha(c.graph_colors[2], 0.14),
            GitVeinColors::with_alpha(c.graph_colors[2], 0.48),
            c.muted_foreground,
            "",
        ),
        RefBadgeKind::Tag => (
            GitVeinColors::with_alpha(c.warning, 0.16),
            GitVeinColors::with_alpha(c.warning, 0.55),
            c.foreground,
            "🏷 ",
        ),
        RefBadgeKind::Stash => (
            GitVeinColors::with_alpha(c.graph_colors[4], 0.16),
            GitVeinColors::with_alpha(c.graph_colors[4], 0.55),
            c.foreground,
            "▤ ",
        ),
    };
    let label = format!("{prefix}{name}");
    if kind == RefBadgeKind::Tag {
        let tag_name = name.to_string();
        div()
            .id(SharedString::from(format!(
                "tag-badge-{row_idx}-{badge_idx}"
            )))
            .px_1p5()
            .h(px(height_px))
            .rounded(px(4.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .text_color(rgb(fg))
            .hover(move |st| {
                st.border_color(rgb(c.warning))
                    .bg(GitVeinColors::with_alpha(c.warning, 0.28))
            })
            .flex()
            .items_center()
            .flex_shrink_0()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                let tag = tag_name.clone();
                entity.update(cx, |this, cx| {
                    this.open_tag_details(tag, window, cx);
                });
            })
            .child(label)
            .into_any_element()
    } else {
        div()
            .px_1p5()
            .h(px(height_px))
            .rounded(px(4.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .text_color(rgb(fg))
            .flex()
            .items_center()
            .flex_shrink_0()
            .child(label)
            .into_any_element()
    }
}
