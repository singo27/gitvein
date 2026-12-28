//! Inline Commit / Working Tree / Compare Preview drawer (VS Code Git Graph style):
//! continuous graph rail on the left, commit metadata + full message on the left half,
//! changed files directory tree / flat list on the right half (click a file to open
//! left/right split compare tabs), and a vertical mini-toolbar on the far right.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gitvein_config::Locale;
use gitvein_git::FileChangeKind;
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, uniform_list, AnyElement, App, Context, Entity,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels,
    Point, StatefulInteractiveElement as _, Styled, Window,
};
use gpui_component::menu::PopupMenuItem;

use super::change_tree::{flatten_changed_files, FlatChangeRowKind};
use super::graph_canvas::render_graph_passthrough_cell;
use super::{
    format_full_timestamp, short_label, GitGraphContextMenuBuilder, GitGraphContextMenuRequest,
    GitGraphEvent, GitGraphOpenInOtherSplitRequest, GitGraphOpenRevisionFileRequest, GitGraphView,
};
use crate::context_menu::ContextTarget;
use crate::i18n::strings;
use crate::theme::GitVeinColors;

/// Renders the inline preview drawer directly beneath the expanded commit / working-tree /
/// compare-target row inside the virtualized Git Graph list.
pub(super) fn render_inline_preview(
    entity: Entity<GitGraphView>,
    row_idx: usize,
    compact: bool,
    graph_w: f32,
    cx: &App,
) -> AnyElement {
    let view = entity.read(cx);
    let c = view.colors;
    let locale = view.appearance.locale;
    let s = strings(locale);
    let is_en = locale == Locale::EnUs;
    let preview_h = view.appearance.scale(216.0);
    let is_compare = view.compare_hash.is_some();
    let files = view.active_files();
    let file_count = files.len();
    let flat_mode = view.change_tree_flat;
    let is_commit_meta = !is_compare && view.details.as_ref().is_some_and(|d| !d.is_uncommitted);
    let copy_sha_target = if is_commit_meta {
        view.details.as_ref().map(|d| d.hash.clone())
    } else {
        None
    };

    let files_header = if is_en {
        format!("Changed Files ({file_count})")
    } else {
        format!("变动文件 ({file_count})")
    };
    let files_hint = if is_en {
        "Click file for side-by-side compare"
    } else {
        "点击文件左右分屏对比"
    };

    let ent_meta_ctx = entity.clone();
    let ent_clear_cmp = entity.clone();
    let ent_close = entity.clone();
    let ent_tree = entity.clone();
    let ent_flat = entity.clone();
    let ent_copy = entity.clone();

    let left_col = if is_compare {
        let from_short = view
            .selected_hash
            .as_deref()
            .map(short_label)
            .unwrap_or_default();
        let to_short = view
            .compare_hash
            .as_deref()
            .map(short_label)
            .unwrap_or_default();
        let compare_title = if is_en {
            format!("Compare: {from_short} ↔ {to_short}")
        } else {
            format!("提交对比: {from_short} ↔ {to_short}")
        };
        let compare_desc = if is_en {
            format!(
                "{file_count} changed files between {from_short} and {to_short}. Click a file on the right to open both revisions side by side."
            )
        } else {
            format!(
                "{from_short} 与 {to_short} 之间共有 {file_count} 个变动文件。点击右侧文件将在主区域左右分屏打开两版本对比。"
            )
        };
        let clear_label = if is_en {
            "Clear Compare"
        } else {
            "清除对比"
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(c.foreground))
                    .child(compare_title),
            )
            .child(
                div()
                    .text_color(rgb(c.muted_foreground))
                    .child(compare_desc),
            )
            .child(
                div()
                    .id("inline-preview-clear-compare")
                    .self_start()
                    .px_2()
                    .py_0p5()
                    .rounded(px(4.0))
                    .bg(GitVeinColors::with_alpha(c.warning, 0.16))
                    .border_1()
                    .border_color(GitVeinColors::with_alpha(c.warning, 0.55))
                    .text_color(rgb(c.foreground))
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        ent_clear_cmp.update(cx, |this, cx| {
                            this.clear_comparison(window, cx);
                        });
                    })
                    .child(clear_label),
            )
            .into_any_element()
    } else if let Some(details) = view.details.as_ref() {
        let parents = details.parents.clone();
        if details.is_uncommitted {
            let wt_title = if is_en {
                format!("Working Tree · {} uncommitted changes", details.files.len())
            } else {
                format!("Working Tree · {} 个未提交改动文件", details.files.len())
            };
            let wt_hint = if is_en {
                "Read-only graph review. Click any file on the right to open HEAD snapshot on the left and the live editable file on the right."
            } else {
                "只读审阅。点击右侧变动文件，将在主区域左右分屏打开对比（左侧 HEAD 快照，右侧可编辑工作区文件）。"
            };
            let ent_parents = entity.clone();
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(c.warning))
                        .child(wt_title),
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
                                let ent_p = ent_parents.clone();
                                div()
                                    .id(("inline-parent-sha", pi))
                                    .px_1()
                                    .rounded(px(3.0))
                                    .bg(rgb(c.card))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .text_color(rgb(c.link))
                                    .hover(move |st| st.border_color(rgb(c.primary)))
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        let h = jump_hash.clone();
                                        ent_p.update(cx, |this, cx| {
                                            this.jump_to_commit(h, window, cx);
                                        });
                                    })
                                    .child(short)
                            })),
                    )
                })
                .child(
                    div()
                        .pt_1()
                        .border_t_1()
                        .border_color(GitVeinColors::with_alpha(c.border, 0.7))
                        .text_color(rgb(c.muted_foreground))
                        .child(wt_hint),
                )
                .into_any_element()
        } else {
            let commit_hash = details.hash.clone();
            let author_line = if details.author_email.is_empty() {
                details.author.clone()
            } else {
                format!("{} <{}>", details.author, details.author_email)
            };
            let committer_line = if details.committer_email.is_empty() {
                details.committer.clone()
            } else {
                format!("{} <{}>", details.committer, details.committer_email)
            };
            let date_line = format_full_timestamp(details.author_date);
            let body_text = details.body.clone();
            let ent_parents = entity.clone();

            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(c.foreground))
                                .child("Commit:"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(c.muted_foreground))
                                .child(commit_hash),
                        ),
                )
                .when(!parents.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_wrap()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(s.git_graph.parents_label),
                            )
                            .children(parents.into_iter().enumerate().map(|(pi, p)| {
                                let short = short_label(&p);
                                let jump_hash = p.clone();
                                let ent_p = ent_parents.clone();
                                div()
                                    .id(("inline-parent-sha", pi))
                                    .px_1()
                                    .rounded(px(3.0))
                                    .bg(rgb(c.card))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .text_color(rgb(c.link))
                                    .hover(move |st| st.border_color(rgb(c.primary)))
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        let h = jump_hash.clone();
                                        ent_p.update(cx, |this, cx| {
                                            this.jump_to_commit(h, window, cx);
                                        });
                                    })
                                    .child(short)
                            })),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(c.foreground))
                                .child("Author:"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(c.muted_foreground))
                                .child(author_line),
                        ),
                )
                .when(!committer_line.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child("Committer:"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(rgb(c.muted_foreground))
                                    .child(committer_line),
                            ),
                    )
                })
                .when(!date_line.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child("Date:"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(rgb(c.muted_foreground))
                                    .child(date_line),
                            ),
                    )
                })
                .child(
                    div()
                        .mt_1p5()
                        .pt_1p5()
                        .border_t_1()
                        .border_color(GitVeinColors::with_alpha(c.border, 0.7))
                        .text_color(rgb(c.foreground))
                        .child(body_text),
                )
                .into_any_element()
        }
    } else {
        let loading_msg = if is_en {
            "Loading commit details..."
        } else {
            "正在加载提交详情..."
        };
        div()
            .text_color(rgb(c.muted_foreground))
            .child(loading_msg)
            .into_any_element()
    };

    let list_row_count = if flat_mode {
        files.len()
    } else {
        flatten_changed_files(files, &view.collapsed_change_dirs).len()
    };
    let ent_list = entity.clone();

    div()
        .id(("inline-commit-preview", row_idx))
        .h(px(preview_h))
        .w_full()
        .bg(rgb(c.sidebar))
        .border_b_1()
        .border_color(rgb(c.border))
        .flex()
        .flex_row()
        .overflow_hidden()
        .text_xs()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(!compact, |this| {
            this.child(
                div()
                    .pl_2()
                    .h_full()
                    .flex_shrink_0()
                    .child(render_graph_passthrough_cell(
                        Arc::clone(&view.layout),
                        row_idx,
                        graph_w,
                        view.appearance.ui_scale,
                        c,
                    )),
            )
        })
        // Left: Commit / Working Tree / Compare metadata + message
        .child(
            div()
                .id("inspector-commit-meta")
                .w_2_5()
                .min_w(px(220.0))
                .h_full()
                .border_r_1()
                .border_color(rgb(c.border))
                .p_2p5()
                .overflow_y_scroll()
                .when(is_commit_meta, |d| {
                    d.on_mouse_down(
                        MouseButton::Right,
                        move |ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let pos = ev.position;
                            ent_meta_ctx.update(cx, |this, cx| {
                                open_commit_meta_context_menu(this, pos, window, cx);
                            });
                        },
                    )
                })
                .child(left_col),
        )
        // Right: Changed files directory tree or flat list
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .h(px(26.0))
                        .flex_shrink_0()
                        .px_2p5()
                        .border_b_1()
                        .border_color(GitVeinColors::with_alpha(c.border, 0.65))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_color(rgb(c.muted_foreground))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(c.foreground))
                                .child(files_header),
                        )
                        .child(div().truncate().child(files_hint)),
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
                            uniform_list(
                                "inspector-files-list",
                                list_row_count,
                                move |range, _window, cx| {
                                    let view = ent_list.read(cx);
                                    let c = view.colors;
                                    let row_h = view.appearance.tree_row_height();
                                    let indent_step = view.appearance.scale(12.0);
                                    let files = view.active_files();
                                    let selected_idx = view.selected_file_idx;
                                    let repo_id = view.repo.id.clone();

                                    if view.change_tree_flat {
                                        return range
                                            .map(|file_idx| {
                                                let Some(file) = files.get(file_idx) else {
                                                    return div().h(px(row_h)).into_any_element();
                                                };
                                                render_changed_file_row(
                                                    &ent_list,
                                                    view,
                                                    file_idx,
                                                    file_idx,
                                                    &file.path,
                                                    0.0,
                                                    row_h,
                                                    selected_idx,
                                                    &repo_id,
                                                    c,
                                                )
                                            })
                                            .collect();
                                    }

                                    let rows =
                                        flatten_changed_files(files, &view.collapsed_change_dirs);
                                    range
                                        .map(|idx| {
                                            let Some(row) = rows.get(idx) else {
                                                return div().h(px(row_h)).into_any_element();
                                            };
                                            let indent = (row.depth as f32) * indent_step;
                                            match &row.kind {
                                                FlatChangeRowKind::Dir {
                                                    expanded,
                                                    file_count,
                                                    additions,
                                                    deletions,
                                                } => {
                                                    let dir_path = row.path.clone();
                                                    let ent_dir = ent_list.clone();
                                                    let chevron =
                                                        if *expanded { "▾" } else { "▸" };
                                                    div()
                                                        .id(("changed-dir", idx))
                                                        .h(px(row_h))
                                                        .w_full()
                                                        .pl(px(indent + 4.0))
                                                        .pr_1p5()
                                                        .rounded(px(4.0))
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .text_xs()
                                                        .hover(|st| {
                                                            st.bg(GitVeinColors::with_alpha(
                                                                c.foreground,
                                                                0.05,
                                                            ))
                                                        })
                                                        .cursor_pointer()
                                                        .on_click(move |_, _, cx| {
                                                            let p = dir_path.clone();
                                                            ent_dir.update(cx, |this, cx| {
                                                                this.toggle_change_dir(p, cx);
                                                            });
                                                        })
                                                        .child(
                                                            div()
                                                                .w(px(12.0))
                                                                .flex_shrink_0()
                                                                .text_color(rgb(c.muted_foreground))
                                                                .child(chevron),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_color(rgb(c.foreground))
                                                                .font_weight(
                                                                    gpui::FontWeight::MEDIUM,
                                                                )
                                                                .child(row.name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .text_color(rgb(c.muted_foreground))
                                                                .child(format!("{file_count}")),
                                                        )
                                                        .when(*additions > 0, |d| {
                                                            d.child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .text_color(rgb(c.success))
                                                                    .child(format!("+{additions}")),
                                                            )
                                                        })
                                                        .when(*deletions > 0, |d| {
                                                            d.child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .text_color(rgb(c.error))
                                                                    .child(format!("-{deletions}")),
                                                            )
                                                        })
                                                        .into_any_element()
                                                }
                                                FlatChangeRowKind::File { file_idx } => {
                                                    render_changed_file_row(
                                                        &ent_list,
                                                        view,
                                                        idx,
                                                        *file_idx,
                                                        &row.name,
                                                        indent,
                                                        row_h,
                                                        selected_idx,
                                                        &repo_id,
                                                        c,
                                                    )
                                                }
                                            }
                                        })
                                        .collect()
                                },
                            )
                            .track_scroll(&view.files_scroll)
                            .flex_1()
                            .min_h_0(),
                        ),
                ),
        )
        // Far-right vertical mini-toolbar (Figure 2 style)
        .child(
            div()
                .w(px(30.0))
                .flex_shrink_0()
                .h_full()
                .bg(rgb(c.card))
                .border_l_1()
                .border_color(rgb(c.border))
                .py_1p5()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .id("inline-preview-close")
                        .size(px(22.0))
                        .rounded(px(4.0))
                        .text_color(rgb(c.muted_foreground))
                        .hover(move |st| st.bg(rgb(c.accent)).text_color(rgb(c.foreground)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            ent_close.update(cx, |this, cx| {
                                this.close_inline_preview(cx);
                            });
                        })
                        .child("×"),
                )
                .child(div().w(px(14.0)).h(px(1.0)).bg(rgb(c.border)))
                .child(
                    div()
                        .id("inline-preview-tree-mode")
                        .size(px(22.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if !flat_mode {
                            rgb(c.primary)
                        } else {
                            gpui::transparent_black().into()
                        })
                        .bg(if !flat_mode {
                            GitVeinColors::with_alpha(c.primary, 0.16)
                        } else {
                            gpui::transparent_black()
                        })
                        .text_color(if !flat_mode {
                            rgb(c.foreground)
                        } else {
                            rgb(c.muted_foreground)
                        })
                        .hover(move |st| st.bg(rgb(c.accent)).text_color(rgb(c.foreground)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            ent_tree.update(cx, |this, cx| {
                                if this.change_tree_flat {
                                    this.change_tree_flat = false;
                                    cx.notify();
                                }
                            });
                        })
                        .child("↳"),
                )
                .child(
                    div()
                        .id("inline-preview-flat-mode")
                        .size(px(22.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if flat_mode {
                            rgb(c.primary)
                        } else {
                            gpui::transparent_black().into()
                        })
                        .bg(if flat_mode {
                            GitVeinColors::with_alpha(c.primary, 0.16)
                        } else {
                            gpui::transparent_black()
                        })
                        .text_color(if flat_mode {
                            rgb(c.foreground)
                        } else {
                            rgb(c.muted_foreground)
                        })
                        .hover(move |st| st.bg(rgb(c.accent)).text_color(rgb(c.foreground)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            ent_flat.update(cx, |this, cx| {
                                if !this.change_tree_flat {
                                    this.change_tree_flat = true;
                                    cx.notify();
                                }
                            });
                        })
                        .child("≡"),
                )
                .when_some(copy_sha_target, |this, hash| {
                    let toast = strings(locale)
                        .context_menu
                        .toast_copied_full_hash
                        .to_string();
                    this.child(
                        div()
                            .id("inline-preview-copy-sha")
                            .size(px(22.0))
                            .rounded(px(4.0))
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |st| st.bg(rgb(c.accent)).text_color(rgb(c.foreground)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(move |_, _, cx| {
                                let h = hash.clone();
                                let t = toast.clone();
                                ent_copy.update(cx, |this, cx| {
                                    this.copy_text_with_toast(h, t, cx);
                                });
                            })
                            .child("⎘"),
                    )
                }),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_changed_file_row(
    entity: &Entity<GitGraphView>,
    view: &GitGraphView,
    row_id_idx: usize,
    file_idx: usize,
    display_name: &str,
    indent: f32,
    row_h: f32,
    selected_idx: usize,
    repo_id: &gitvein_workspace::RepoId,
    c: GitVeinColors,
) -> AnyElement {
    let Some(file) = view.active_files().get(file_idx) else {
        return div().h(px(row_h)).into_any_element();
    };
    let is_sel = file_idx == selected_idx;
    let status_color = match file.kind {
        FileChangeKind::Added | FileChangeKind::Untracked => c.success,
        FileChangeKind::Deleted => c.error,
        FileChangeKind::Modified => c.warning,
        FileChangeKind::Renamed => c.primary,
    };
    let disk_exists = view.existing_disk_files.contains(&file.path);
    let is_deleted = file.kind == FileChangeKind::Deleted || !disk_exists;
    let ctx_target = ContextTarget::GitInspectorFile {
        repo_id: repo_id.clone(),
        repo_root: view.repo.root_path.clone(),
        rel_path: file.path.clone(),
        is_deleted,
    };
    let is_ctx = view.is_context_highlighted(&ctx_target);
    let ent_row = entity.clone();
    let ent_ctx = entity.clone();

    div()
        .id(("changed-file", row_id_idx))
        .h(px(row_h))
        .w_full()
        .pl(px(indent + 4.0))
        .pr_1p5()
        .rounded(px(4.0))
        .flex()
        .items_center()
        .gap_1p5()
        .text_xs()
        .bg(if is_sel {
            GitVeinColors::with_alpha(c.primary, 0.14)
        } else if is_ctx {
            GitVeinColors::with_alpha(c.primary, 0.08)
        } else {
            gpui::transparent_black()
        })
        .when(is_ctx, |d| {
            d.border_1()
                .border_color(GitVeinColors::with_alpha(c.primary, 0.55))
        })
        .hover(move |st| {
            if !is_sel && !is_ctx {
                st.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
            } else {
                st
            }
        })
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Right,
            move |ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let pos = ev.position;
                ent_ctx.update(cx, |this, cx| {
                    open_inspector_file_context_menu(this, file_idx, pos, window, cx);
                });
            },
        )
        .on_click(move |_, window, cx| {
            ent_row.update(cx, |this, cx| {
                this.select_changed_file(file_idx, true, window, cx);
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
                .child(display_name.to_string()),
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
        .into_any_element()
}

fn open_inspector_file_context_menu(
    view: &mut GitGraphView,
    file_idx: usize,
    position: Point<Pixels>,
    _window: &mut Window,
    cx: &mut Context<GitGraphView>,
) {
    view.dismiss_popups(cx);
    let Some(file) = view.active_files().get(file_idx).cloned() else {
        return;
    };

    let rel_path = file.path.clone();
    let full_path = view.repo.root_path.join(&rel_path);
    let full_path_str = full_path.to_string_lossy().into_owned();
    let file_name = Path::new(&rel_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| rel_path.clone());
    let disk_exists = view.existing_disk_files.contains(&rel_path);
    let is_deleted = file.kind == FileChangeKind::Deleted || !disk_exists;
    let open_revision = view
        .concrete_revision_for_open()
        .filter(|_| file.kind != FileChangeKind::Deleted);
    let repo_id = view.repo.id.clone();

    let target = ContextTarget::GitInspectorFile {
        repo_id: repo_id.clone(),
        repo_root: view.repo.root_path.clone(),
        rel_path: rel_path.clone(),
        is_deleted,
    };

    let all_strings = strings(view.appearance.locale);
    let cm = all_strings.context_menu;
    let gg = all_strings.git_graph;
    let weak = cx.entity().downgrade();

    let builder: GitGraphContextMenuBuilder = Rc::new(move |menu, _window, _cx| {
        let open_path = full_path.clone();
        let w_open = weak.clone();
        let split_path = full_path.clone();
        let w_split = weak.clone();
        let rev_opt = open_revision.clone();
        let rev_repo_id = repo_id.clone();
        let rev_rel_path = rel_path.clone();
        let w_rev = weak.clone();
        let hist_rel = rel_path.clone();
        let w_hist = weak.clone();
        let rel_copy = rel_path.clone();
        let w_rel = weak.clone();
        let abs_copy = full_path_str.clone();
        let w_abs = weak.clone();
        let name_copy = file_name.clone();
        let w_name = weak.clone();
        let reveal_path = full_path.clone();

        menu.item(PopupMenuItem::new(cm.compare_in_new_tab).on_click({
            let w_cmp = weak.clone();
            let file_for_cmp = file.clone();
            move |_, _, cx| {
                let _ = w_cmp.update(cx, |this, cx| {
                    this.emit_file_compare(&file_for_cmp, cx);
                });
            }
        }))
        .item(
            PopupMenuItem::new(cm.open_workspace_file)
                .disabled(is_deleted)
                .on_click(move |_, _, cx| {
                    let _ = w_open.update(cx, |_, cx| {
                        cx.emit(GitGraphEvent::OpenFileForEdit {
                            path: open_path.clone(),
                        });
                    });
                }),
        )
        .item(
            PopupMenuItem::new(cm.open_in_split)
                .disabled(is_deleted)
                .on_click(move |_, _, cx| {
                    let _ = w_split.update(cx, |_, cx| {
                        cx.emit(GitGraphOpenInOtherSplitRequest {
                            path: split_path.clone(),
                            line: None,
                        });
                    });
                }),
        )
        .item(
            PopupMenuItem::new(gg.open_at_revision_menu)
                .disabled(rev_opt.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(revision) = rev_opt.clone() {
                        let _ = w_rev.update(cx, |_, cx| {
                            cx.emit(GitGraphOpenRevisionFileRequest {
                                repo_id: rev_repo_id.clone(),
                                revision,
                                rel_path: rev_rel_path.clone(),
                            });
                        });
                    }
                }),
        )
        .item(
            PopupMenuItem::new(cm.filter_file_history).on_click(move |_, window, cx| {
                let _ = w_hist.update(cx, |this, cx| {
                    this.filter_file_history(hist_rel.clone(), window, cx);
                });
            }),
        )
        .separator()
        .item(
            PopupMenuItem::new(cm.copy_repo_relative_path).on_click(move |_, _, cx| {
                let _ = w_rel.update(cx, |this, cx| {
                    this.copy_text_with_toast(
                        rel_copy.clone(),
                        cm.toast_copied_path.to_string(),
                        cx,
                    );
                });
            }),
        )
        .item(
            PopupMenuItem::new(cm.copy_absolute_path).on_click(move |_, _, cx| {
                let _ = w_abs.update(cx, |this, cx| {
                    this.copy_text_with_toast(
                        abs_copy.clone(),
                        cm.toast_copied_path.to_string(),
                        cx,
                    );
                });
            }),
        )
        .item(
            PopupMenuItem::new(cm.copy_file_name).on_click(move |_, _, cx| {
                let _ = w_name.update(cx, |this, cx| {
                    this.copy_text_with_toast(name_copy.clone(), cm.toast_copied.to_string(), cx);
                });
            }),
        )
        .item(
            PopupMenuItem::new(cm.reveal_in_file_manager)
                .disabled(is_deleted)
                .on_click(move |_, _, cx| {
                    cx.reveal_path(&reveal_path);
                }),
        )
    });

    cx.emit(GitGraphContextMenuRequest {
        position,
        target,
        builder,
    });
}

fn open_commit_meta_context_menu(
    view: &mut GitGraphView,
    position: Point<Pixels>,
    _window: &mut Window,
    cx: &mut Context<GitGraphView>,
) {
    view.dismiss_popups(cx);
    if view.compare_hash.is_some() {
        return;
    }
    let Some(details) = view.details.as_ref().filter(|d| !d.is_uncommitted) else {
        return;
    };

    let hash = details.hash.clone();
    let author_and_email = if details.author_email.is_empty() {
        details.author.clone()
    } else {
        format!("{} <{}>", details.author, details.author_email)
    };
    let parent_items = view.format_parent_menu_items(&details.parents);

    let target = ContextTarget::GitGraphCommit {
        repo_id: view.repo.id.clone(),
        commit_hash: hash.clone(),
    };

    let cm = strings(view.appearance.locale).context_menu;
    let weak = cx.entity().downgrade();

    let builder: GitGraphContextMenuBuilder = Rc::new(move |mut menu, window, cx| {
        let h_copy = hash.clone();
        let w_hash = weak.clone();
        let ae_copy = author_and_email.clone();
        let w_author = weak.clone();

        menu = menu
            .item(
                PopupMenuItem::new(cm.copy_full_hash).on_click(move |_, _, cx| {
                    let _ = w_hash.update(cx, |this, cx| {
                        this.copy_text_with_toast(
                            h_copy.clone(),
                            cm.toast_copied_full_hash.to_string(),
                            cx,
                        );
                    });
                }),
            )
            .item(
                PopupMenuItem::new(cm.copy_author_and_email).on_click(move |_, _, cx| {
                    let _ = w_author.update(cx, |this, cx| {
                        this.copy_text_with_toast(ae_copy.clone(), cm.toast_copied.to_string(), cx);
                    });
                }),
            );

        if parent_items.len() == 1 {
            let (parent_hash, _) = parent_items[0].clone();
            let parent_short = short_label(&parent_hash);
            let w_parent = weak.clone();
            menu = menu.item(
                PopupMenuItem::new(format!("{} ({parent_short})", cm.jump_to_parent)).on_click(
                    move |_, window, cx| {
                        let _ = w_parent.update(cx, |this, cx| {
                            this.jump_to_commit(parent_hash.clone(), window, cx);
                        });
                    },
                ),
            );
        } else if parent_items.len() > 1 {
            let parents_sub = parent_items.clone();
            let w_parents = weak.clone();
            menu = menu.submenu(cm.jump_to_parent, window, cx, move |mut sub, _, _| {
                for (parent_hash, label) in &parents_sub {
                    let p = parent_hash.clone();
                    let w_p = w_parents.clone();
                    sub = sub.item(PopupMenuItem::new(label.clone()).on_click(
                        move |_, window, cx| {
                            let _ = w_p.update(cx, |this, cx| {
                                this.jump_to_commit(p.clone(), window, cx);
                            });
                        },
                    ));
                }
                sub
            });
        }

        menu
    });

    cx.emit(GitGraphContextMenuRequest {
        position,
        target,
        builder,
    });
}
