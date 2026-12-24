//! Commit Inspector pane: commit metadata header, parent jump pills, and virtualized changed
//! files list (`uniform_list`) paired with the Diff pane.

use gitvein_config::{DiffMode, InspectorPos, Locale};
use gitvein_git::FileChangeKind;
use gpui::{
    Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px, rgb,
    uniform_list,
};

use super::diff_view::render_diff_pane;
use super::{GitGraphEvent, GitGraphView, format_timestamp, short_label};
use crate::i18n::strings;
use crate::theme::GitVeinColors;

/// Renders the entire Commit Inspector (header + left details/files pane + right/bottom diff pane).
pub(super) fn render_inspector(
    view: &GitGraphView,
    cx: &mut Context<GitGraphView>,
) -> impl IntoElement {
    let c = view.colors;
    let s = strings(view.appearance.locale);
    let is_en = view.appearance.locale == Locale::EnUs;
    let is_right = view.inspector_pos == InspectorPos::Right;
    let files = view.active_files();
    let active_file = files.get(view.selected_file_idx);

    let header_title = match (&view.selected_hash, &view.compare_hash, &view.details) {
        (Some(a), Some(b), _) => format!(
            "{} {} ↔ {}",
            if is_en { "Compare" } else { "对比" },
            short_label(a),
            short_label(b)
        ),
        (_, None, Some(d)) if d.is_uncommitted => {
            format!("Working Tree · {}", s.git_graph.uncommitted_changes)
        }
        (_, None, Some(d)) => format!("{}  {}", d.short_hash, d.body.lines().next().unwrap_or("")),
        _ => {
            if is_en {
                "No Commit Selected".to_string()
            } else {
                "未选择提交".to_string()
            }
        }
    };

    let container = div()
        .size_full()
        .bg(rgb(c.sidebar))
        .border_color(rgb(c.border))
        .flex()
        .flex_col()
        .overflow_hidden();

    let container = if is_right {
        container.border_l_1()
    } else {
        container.border_t_1()
    };

    let side_by_side_label = if is_en { "Side-by-Side" } else { "并排" };

    container
        .child(
            // Inspector top bar
            div()
                .h(px(30.0))
                .flex_shrink_0()
                .bg(rgb(c.card))
                .border_b_1()
                .border_color(rgb(c.border))
                .px_2()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(c.foreground))
                        .child(header_title),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .flex_shrink_0()
                        .child(render_diff_mode_btn(view, "Inline", DiffMode::Inline, cx))
                        .child(render_diff_mode_btn(
                            view,
                            side_by_side_label,
                            DiffMode::SideBySide,
                            cx,
                        )),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .when(is_right, |d| d.flex_col())
                .when(!is_right, |d| d.flex_row())
                .overflow_hidden()
                .child(render_inspector_left(view, is_right, cx))
                .child(render_diff_pane(view, active_file, cx)),
        )
}

fn render_diff_mode_btn(
    view: &GitGraphView,
    label: &'static str,
    mode: DiffMode,
    cx: &mut Context<GitGraphView>,
) -> impl IntoElement {
    let c = view.colors;
    let active = view.diff_mode == mode;
    let id = match mode {
        DiffMode::Inline => "diff-mode-inline",
        DiffMode::SideBySide => "diff-mode-side-by-side",
    };
    div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded(px(4.0))
        .border_1()
        .border_color(if active { rgb(c.primary) } else { rgb(c.border) })
        .bg(if active {
            rgb(c.primary)
        } else {
            rgb(c.background)
        })
        .text_color(if active {
            rgb(c.primary_foreground)
        } else {
            rgb(c.muted_foreground)
        })
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.diff_mode = mode;
            cx.notify();
        }))
        .child(label)
}

fn render_inspector_left(
    view: &GitGraphView,
    is_right: bool,
    cx: &mut Context<GitGraphView>,
) -> impl IntoElement {
    let c = view.colors;
    let locale = view.appearance.locale;
    let s = strings(locale);
    let is_en = locale == Locale::EnUs;
    let file_count = view.active_files().len();

    let pane = div()
        .flex_shrink_0()
        .border_color(rgb(c.border))
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_hidden();
    let pane = if is_right {
        pane.h(px(190.0)).w_full().border_b_1()
    } else {
        pane.w(px(290.0)).h_full().border_r_1()
    };

    let files_header = if is_en {
        format!("Changed Files ({file_count})")
    } else {
        format!("变动文件 ({file_count})")
    };

    let entity = cx.entity().clone();

    pane.when(view.compare_hash.is_none(), |this| {
        this.when_some(view.details.as_ref(), |this, details| {
            let parents = details.parents.clone();
            let author_line = if details.author_email.is_empty() {
                details.author.clone()
            } else {
                format!("{} <{}>", details.author, details.author_email)
            };
            let date_line = if details.author_date > 0 {
                format_timestamp(details.author_date, locale)
            } else {
                String::new()
            };
            this.child(
                div()
                    .p_2()
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_color(rgb(c.muted_foreground))
                            .child(div().truncate().child(author_line))
                            .child(div().flex_shrink_0().child(date_line)),
                    )
                    .child(
                        div()
                            .text_color(rgb(c.foreground))
                            .max_h(px(54.0))
                            .overflow_hidden()
                            .child(details.body.clone()),
                    )
                    .when(!parents.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .flex_wrap()
                                .text_color(rgb(c.muted_foreground))
                                .child(s.git_graph.parents_label)
                                .children(parents.into_iter().enumerate().map(|(pi, p)| {
                                    let short = short_label(&p);
                                    let jump_hash = p.clone();
                                    div()
                                        .id(("parent-sha", pi))
                                        .px_1()
                                        .rounded(px(3.0))
                                        .bg(rgb(c.card))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(rgb(c.link))
                                        .hover(move |st| st.border_color(rgb(c.primary)))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.scroll_to_commit_hash(&jump_hash);
                                            this.select_commit(
                                                jump_hash.clone(),
                                                false,
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child(short)
                                })),
                        )
                    }),
            )
        })
    })
    .child(
        div()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(GitVeinColors::with_alpha(c.border, 0.6))
            .flex()
            .items_center()
            .justify_between()
            .text_xs()
            .text_color(rgb(c.muted_foreground))
            .child(files_header)
            .child(s.git_graph.read_only_review),
    )
    .child(
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .p_1()
            .flex()
            .flex_col()
            .child(
                uniform_list("inspector-files-list", file_count, move |range, _window, cx| {
                    let view = entity.read(cx);
                    let c = view.colors;
                    let row_h = view.appearance.tree_row_height();
                    let is_en = view.appearance.locale == Locale::EnUs;
                    let hist_btn_label: SharedString = if is_en { "H".into() } else { "史".into() };
                    let edit_btn_label: SharedString = if is_en { "E".into() } else { "编".into() };
                    let selected_idx = view.selected_file_idx;
                    let files = view.active_files();

                    range
                        .map(|idx| {
                            let Some(file) = files.get(idx) else {
                                return div().h(px(row_h)).into_any_element();
                            };
                            let is_sel = idx == selected_idx;
                            let status_color = match file.kind {
                                FileChangeKind::Added | FileChangeKind::Untracked => c.success,
                                FileChangeKind::Deleted => c.error,
                                FileChangeKind::Modified => c.warning,
                                FileChangeKind::Renamed => c.primary,
                            };
                            let path_for_select = file.path.clone();
                            let old_path_for_select = file.old_path.clone();
                            let path_for_history = file.path.clone();
                            let full_disk_path = view.repo.root_path.join(&file.path);
                            let disk_exists = view.existing_disk_files.contains(&file.path);
                            let ent_row = entity.clone();
                            let ent_hist = entity.clone();
                            let ent_edit = entity.clone();

                            div()
                                .id(("changed-file", idx))
                                .h(px(row_h))
                                .w_full()
                                .px_1p5()
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .bg(if is_sel {
                                    GitVeinColors::with_alpha(c.primary, 0.16)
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
                                .cursor_pointer()
                                .on_click(move |_, window, cx| {
                                    let p = path_for_select.clone();
                                    let op = old_path_for_select.clone();
                                    ent_row.update(cx, |this, cx| {
                                        this.selected_file_idx = idx;
                                        this.load_active_file_diff(p, Some(op), window, cx);
                                        cx.notify();
                                    });
                                })
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .flex_shrink_0()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(rgb(status_color))
                                        .child(file.kind.short_code()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(rgb(c.foreground))
                                        .child(file.path.clone()),
                                )
                                .when_some(file.additions, |d, a| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(rgb(c.success))
                                            .child(format!("+{a}")),
                                    )
                                })
                                .when_some(file.deletions, |d, del| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(rgb(c.error))
                                            .child(format!("-{del}")),
                                    )
                                })
                                .child(
                                    div()
                                        .id(("file-hist-btn", idx))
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
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |_, window, cx| {
                                            let p = path_for_history.clone();
                                            ent_hist.update(cx, |this, cx| {
                                                this.query.path_filter = Some(p);
                                                this.reload_graph(window, cx);
                                            });
                                        })
                                        .child(hist_btn_label.clone()),
                                )
                                .when(disk_exists, |d| {
                                    let edit_path = full_disk_path.clone();
                                    let label = edit_btn_label.clone();
                                    d.child(
                                        div()
                                            .id(("file-edit-btn", idx))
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
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(move |_, _, cx| {
                                                let p = edit_path.clone();
                                                ent_edit.update(cx, |_, cx| {
                                                    cx.emit(GitGraphEvent::OpenFileForEdit {
                                                        path: p,
                                                    });
                                                });
                                            })
                                            .child(label),
                                    )
                                })
                                .into_any_element()
                        })
                        .collect()
                })
                .track_scroll(&view.files_scroll)
                .flex_1()
                .min_h_0(),
            ),
    )
}
