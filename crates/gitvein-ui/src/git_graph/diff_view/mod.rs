//! Virtualized Diff viewer with background-thread `syntect` + `two-face` syntax highlighting.
//!
//! Computes flattened Inline & Side-by-Side rows and TextMate semantic token spans off the UI
//! thread right after `GitService::file_diff_with_old_path` completes, so `uniform_list` renders
//! in O(viewport) with zero regex parsing on the main thread and instant theme/preset switching.

mod context_menus;
mod highlight;

pub use highlight::{
    build_line_highlight_runs, find_syntax_for_path, has_hidden_context, highlight_single_line,
    intraline_emphasis_bg, resolve_highlight_style, FlatDiffRow, HighlightedCell, HighlightedDiff,
    LineHighlightSpans,
};

use std::ops::Range;
use std::sync::Arc;

use gitvein_config::Locale;
use gitvein_git::{
    DiffDocument, DiffLineKind, FileChangeItem, FileChangeKind, DEFAULT_CONTEXT_LINES,
};
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, uniform_list, Context, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled, StyledText,
};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::ActiveTheme as _;

use self::context_menus::{open_diff_row_context_menu, SplitClickSide};
use super::{GitGraphEvent, GitGraphOpenRevisionFileRequest, GitGraphView};
use crate::context_menu::ContextTarget;
use crate::i18n::strings;
use crate::theme::GitVeinColors;

#[allow(dead_code)]
fn render_highlighted_text(
    content: &SharedString,
    spans: &[(Range<usize>, &'static str)],
    emphasized_ranges: &[Range<usize>],
    kind: DiffLineKind,
    c: GitVeinColors,
    highlight_theme: &HighlightTheme,
) -> gpui::AnyElement {
    if content.is_empty() {
        return div().child(" ").into_any_element();
    }

    let runs = build_line_highlight_runs(
        content.as_ref(),
        spans,
        emphasized_ranges,
        kind,
        c,
        Some(highlight_theme),
    );

    if runs.is_empty() {
        div()
            .text_color(rgb(c.foreground))
            .child(content.clone())
            .into_any_element()
    } else {
        StyledText::new(content.clone())
            .with_highlights(runs)
            .into_any_element()
    }
}

/// Renders the right/bottom Diff pane inside the commit inspector using a virtualized
/// `uniform_list` backed by pre-computed `HighlightedDiff` rows.
#[allow(dead_code)]
pub(super) fn render_diff_pane(
    view: &GitGraphView,
    active_file: Option<&FileChangeItem>,
    cx: &mut Context<GitGraphView>,
) -> impl IntoElement {
    let c = view.colors;
    let s = strings(view.appearance.locale);
    let is_en = view.appearance.locale == Locale::EnUs;
    let repo_root = view.repo.root_path.clone();

    let body = if view.diff_loading {
        div()
            .p_4()
            .text_color(rgb(c.muted_foreground))
            .child(s.git_graph.loading_diff)
            .into_any_element()
    } else if let Some(doc) = &view.active_diff {
        match doc {
            DiffDocument::Binary { path, size_bytes } => {
                let sz = size_bytes
                    .map(|b| format!(" ({} KB)", b / 1024))
                    .unwrap_or_default();
                let msg = if is_en {
                    format!("Binary file, text diff skipped: {path}{sz}")
                } else {
                    format!("二进制文件，跳过文本 Diff：{path}{sz}")
                };
                div()
                    .p_6()
                    .text_color(rgb(c.muted_foreground))
                    .child(msg)
                    .into_any_element()
            }
            DiffDocument::TooLarge {
                path,
                size_bytes,
                limit_bytes,
            } => {
                let msg = if is_en {
                    format!(
                        "File too large ({} KB > {} KB limit), skipped to keep UI responsive: {path}",
                        size_bytes / 1024,
                        limit_bytes / 1024
                    )
                } else {
                    format!(
                        "文件过大（{} KB > 上限 {} KB），已拦截以保护 UI 流畅度：{path}",
                        size_bytes / 1024,
                        limit_bytes / 1024
                    )
                };
                div()
                    .p_6()
                    .text_color(rgb(c.warning))
                    .child(msg)
                    .into_any_element()
            }
            DiffDocument::Text { hunks, .. } if hunks.is_empty() => div()
                .p_4()
                .text_color(rgb(c.muted_foreground))
                .child(s.git_graph.no_text_diff_changes)
                .into_any_element(),
            DiffDocument::Text { .. } => {
                let row_count = view
                    .highlighted_diff
                    .as_ref()
                    .map_or(0, |hl| hl.rows(view.diff_mode).len());
                let entity = cx.entity().clone();
                uniform_list("git-diff-rows", row_count, move |range, _window, cx| {
                    let highlight_theme = Arc::clone(&cx.theme().highlight_theme);
                    let view = entity.read(cx);
                    let c = view.colors;
                    let mode = view.diff_mode;
                    let line_h = view.appearance.code_line_height_px;
                    let gutter_w = (view.appearance.effective_code_px * 3.1).round().max(36.0);
                    let split_gutter_w =
                        (view.appearance.effective_code_px * 2.8).round().max(34.0);
                    let sign_w = (view.appearance.effective_code_px * 1.4).round().max(16.0);
                    let Some(hl) = view.highlighted_diff.as_ref() else {
                        return Vec::new();
                    };
                    let doc_rel_path = match view.active_diff.as_ref() {
                        Some(DiffDocument::Text { path, .. }) => path.clone(),
                        _ => String::new(),
                    };
                    let rows = hl.rows(mode);

                    range
                        .map(|idx| {
                            let Some(row) = rows.get(idx) else {
                                return div().h(px(line_h)).into_any_element();
                            };
                            match row {
                                FlatDiffRow::HunkHeader { hunk_index, header } => {
                                    let ctx_target = ContextTarget::GitDiffLine {
                                        repo_id: view.repo.id.clone(),
                                        repo_root: view.repo.root_path.clone(),
                                        rel_path: doc_rel_path.clone(),
                                        new_lineno: None,
                                        hunk_index: *hunk_index,
                                    };
                                    let is_ctx = view.is_diff_row_highlighted(idx, &ctx_target);
                                    let is_active_hunk =
                                        view.active_hunk_index == Some(*hunk_index);
                                    let ent_ctx = entity.clone();
                                    let hunk_bg = if is_active_hunk {
                                        GitVeinColors::with_alpha(
                                            c.primary,
                                            if c.is_dark { 0.22 } else { 0.18 },
                                        )
                                    } else {
                                        GitVeinColors::with_alpha(c.primary, 0.1)
                                    };
                                    div()
                                        .id(("diff-hunk", idx))
                                        .h(px(line_h))
                                        .w_full()
                                        .px_2()
                                        .flex()
                                        .items_center()
                                        .bg(hunk_bg)
                                        .when(is_active_hunk && !is_ctx, |d| {
                                            d.border_l_2().border_color(rgb(c.primary))
                                        })
                                        .when(is_ctx, |d| {
                                            d.border_1().border_color(GitVeinColors::with_alpha(
                                                c.primary, 0.55,
                                            ))
                                        })
                                        .text_color(if is_active_hunk {
                                            rgb(c.foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .when(is_active_hunk, |d| {
                                            d.font_weight(gpui::FontWeight::MEDIUM)
                                        })
                                        .truncate()
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            move |ev: &MouseDownEvent, window, cx| {
                                                cx.stop_propagation();
                                                let pos = ev.position;
                                                ent_ctx.update(cx, |this, cx| {
                                                    open_diff_row_context_menu(
                                                        this, idx, None, pos, window, cx,
                                                    );
                                                });
                                            },
                                        )
                                        .child(header.clone())
                                        .into_any_element()
                                }
                                FlatDiffRow::InlineLine {
                                    hunk_index,
                                    kind,
                                    old_lineno,
                                    new_lineno,
                                    content,
                                    spans,
                                    emphasized_ranges,
                                } => {
                                    let ctx_target = ContextTarget::GitDiffLine {
                                        repo_id: view.repo.id.clone(),
                                        repo_root: view.repo.root_path.clone(),
                                        rel_path: doc_rel_path.clone(),
                                        new_lineno: new_lineno.map(|n| n as usize),
                                        hunk_index: *hunk_index,
                                    };
                                    let is_ctx = view.is_diff_row_highlighted(idx, &ctx_target);
                                    let ent_ctx = entity.clone();
                                    let (bg, sign, sign_color) = match kind {
                                        DiffLineKind::Added => (
                                            GitVeinColors::with_alpha(c.success, 0.14),
                                            "+",
                                            c.success,
                                        ),
                                        DiffLineKind::Deleted => {
                                            (GitVeinColors::with_alpha(c.error, 0.14), "-", c.error)
                                        }
                                        DiffLineKind::Context => (
                                            if is_ctx {
                                                GitVeinColors::with_alpha(c.primary, 0.08)
                                            } else {
                                                gpui::transparent_black()
                                            },
                                            " ",
                                            c.muted_foreground,
                                        ),
                                    };
                                    div()
                                        .id(("diff-inline", idx))
                                        .h(px(line_h))
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .bg(bg)
                                        .when(is_ctx, |d| {
                                            d.border_1().border_color(GitVeinColors::with_alpha(
                                                c.primary, 0.55,
                                            ))
                                        })
                                        .line_height(px(line_h))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            move |ev: &MouseDownEvent, window, cx| {
                                                cx.stop_propagation();
                                                let pos = ev.position;
                                                ent_ctx.update(cx, |this, cx| {
                                                    open_diff_row_context_menu(
                                                        this, idx, None, pos, window, cx,
                                                    );
                                                });
                                            },
                                        )
                                        .child(
                                            div()
                                                .w(px(gutter_w))
                                                .flex_shrink_0()
                                                .pr_1p5()
                                                .text_right()
                                                .text_color(rgb(c.muted_foreground))
                                                .border_r_1()
                                                .border_color(GitVeinColors::with_alpha(
                                                    c.border, 0.4,
                                                ))
                                                .child(
                                                    old_lineno
                                                        .map(|n| n.to_string())
                                                        .unwrap_or_default(),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(gutter_w))
                                                .flex_shrink_0()
                                                .pr_1p5()
                                                .text_right()
                                                .text_color(rgb(c.muted_foreground))
                                                .border_r_1()
                                                .border_color(GitVeinColors::with_alpha(
                                                    c.border, 0.4,
                                                ))
                                                .child(
                                                    new_lineno
                                                        .map(|n| n.to_string())
                                                        .unwrap_or_default(),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(sign_w))
                                                .flex_shrink_0()
                                                .text_center()
                                                .text_color(rgb(sign_color))
                                                .child(sign),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .pr_2()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_color(rgb(c.foreground))
                                                .child(render_highlighted_text(
                                                    content,
                                                    spans,
                                                    emphasized_ranges,
                                                    *kind,
                                                    c,
                                                    &highlight_theme,
                                                )),
                                        )
                                        .into_any_element()
                                }
                                FlatDiffRow::SplitLine {
                                    hunk_index,
                                    left,
                                    right,
                                } => {
                                    let ctx_target = ContextTarget::GitDiffLine {
                                        repo_id: view.repo.id.clone(),
                                        repo_root: view.repo.root_path.clone(),
                                        rel_path: doc_rel_path.clone(),
                                        new_lineno: right.as_ref().map(|cell| cell.lineno as usize),
                                        hunk_index: *hunk_index,
                                    };
                                    let is_ctx = view.is_diff_row_highlighted(idx, &ctx_target);
                                    let ent_left = entity.clone();
                                    let ent_right = entity.clone();
                                    let left_bg = left.as_ref().map_or(
                                        GitVeinColors::with_alpha(c.sidebar, 0.35),
                                        |cell| match cell.kind {
                                            DiffLineKind::Deleted => {
                                                GitVeinColors::with_alpha(c.error, 0.14)
                                            }
                                            _ if is_ctx => {
                                                GitVeinColors::with_alpha(c.primary, 0.08)
                                            }
                                            _ => gpui::transparent_black(),
                                        },
                                    );
                                    let right_bg = right.as_ref().map_or(
                                        GitVeinColors::with_alpha(c.sidebar, 0.35),
                                        |cell| match cell.kind {
                                            DiffLineKind::Added => {
                                                GitVeinColors::with_alpha(c.success, 0.14)
                                            }
                                            _ if is_ctx => {
                                                GitVeinColors::with_alpha(c.primary, 0.08)
                                            }
                                            _ => gpui::transparent_black(),
                                        },
                                    );
                                    div()
                                        .id(("diff-split", idx))
                                        .h(px(line_h))
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .line_height(px(line_h))
                                        .when(is_ctx, |d| {
                                            d.border_1().border_color(GitVeinColors::with_alpha(
                                                c.primary, 0.55,
                                            ))
                                        })
                                        .when(!is_ctx, |d| {
                                            d.border_b_1().border_color(GitVeinColors::with_alpha(
                                                c.border, 0.18,
                                            ))
                                        })
                                        .child(
                                            div()
                                                .id(("diff-split-left", idx))
                                                .w_1_2()
                                                .h_full()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .bg(left_bg)
                                                .border_r_1()
                                                .border_color(GitVeinColors::with_alpha(
                                                    c.border, 0.6,
                                                ))
                                                .on_mouse_down(
                                                    MouseButton::Right,
                                                    move |ev: &MouseDownEvent, window, cx| {
                                                        cx.stop_propagation();
                                                        let pos = ev.position;
                                                        ent_left.update(cx, |this, cx| {
                                                            open_diff_row_context_menu(
                                                                this,
                                                                idx,
                                                                Some(SplitClickSide::Left),
                                                                pos,
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    },
                                                )
                                                .child(
                                                    div()
                                                        .w(px(split_gutter_w))
                                                        .flex_shrink_0()
                                                        .pr_1p5()
                                                        .text_right()
                                                        .text_color(rgb(c.muted_foreground))
                                                        .child(
                                                            left.as_ref()
                                                                .map(|cell| cell.lineno.to_string())
                                                                .unwrap_or_default(),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .px_1p5()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_color(rgb(c.foreground))
                                                        .when_some(left.as_ref(), |d, cell| {
                                                            d.child(render_highlighted_text(
                                                                &cell.content,
                                                                &cell.spans,
                                                                &cell.emphasized_ranges,
                                                                cell.kind,
                                                                c,
                                                                &highlight_theme,
                                                            ))
                                                        }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(("diff-split-right", idx))
                                                .w_1_2()
                                                .h_full()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .bg(right_bg)
                                                .on_mouse_down(
                                                    MouseButton::Right,
                                                    move |ev: &MouseDownEvent, window, cx| {
                                                        cx.stop_propagation();
                                                        let pos = ev.position;
                                                        ent_right.update(cx, |this, cx| {
                                                            open_diff_row_context_menu(
                                                                this,
                                                                idx,
                                                                Some(SplitClickSide::Right),
                                                                pos,
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    },
                                                )
                                                .child(
                                                    div()
                                                        .w(px(split_gutter_w))
                                                        .flex_shrink_0()
                                                        .pr_1p5()
                                                        .text_right()
                                                        .text_color(rgb(c.muted_foreground))
                                                        .child(
                                                            right
                                                                .as_ref()
                                                                .map(|cell| cell.lineno.to_string())
                                                                .unwrap_or_default(),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .px_1p5()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_color(rgb(c.foreground))
                                                        .when_some(right.as_ref(), |d, cell| {
                                                            d.child(render_highlighted_text(
                                                                &cell.content,
                                                                &cell.spans,
                                                                &cell.emphasized_ranges,
                                                                cell.kind,
                                                                c,
                                                                &highlight_theme,
                                                            ))
                                                        }),
                                                ),
                                        )
                                        .into_any_element()
                                }
                            }
                        })
                        .collect()
                })
                .track_scroll(&view.diff_scroll)
                .flex_1()
                .min_h_0()
                .into_any_element()
            }
        }
    } else {
        div()
            .p_4()
            .text_color(rgb(c.muted_foreground))
            .child(s.git_graph.select_file_for_diff)
            .into_any_element()
    };

    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .bg(rgb(c.background))
        .flex()
        .flex_col()
        .overflow_hidden()
        .when_some(active_file, |this, file| {
            let hist_path = file.path.clone();
            let disk_path = repo_root.join(&file.path);
            let exists = view.existing_disk_files.contains(&file.path);
            let hunk_total = view.hunk_row_indices.len();
            let hunk_current = view
                .active_hunk_index
                .map_or(1, |i| i + 1)
                .min(hunk_total.max(1));
            let hidden_ctx = view.active_diff.as_ref().is_some_and(has_hidden_context);
            let is_expanded_ctx = view.diff_context_lines > DEFAULT_CONTEXT_LINES;
            let open_rev = view
                .concrete_revision_for_open()
                .filter(|_| file.kind != FileChangeKind::Deleted);
            let rev_repo_id = view.repo.id.clone();
            let rev_rel_path = file.path.clone();
            this.child(
                div()
                    .h(px(28.0))
                    .flex_shrink_0()
                    .px_2p5()
                    .bg(rgb(c.card))
                    .border_b_1()
                    .border_color(rgb(c.border))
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
                            .child(file.path.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .when(hunk_total > 0, |d| {
                                d.child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(GitVeinColors::with_alpha(c.primary, 0.14))
                                        .border_1()
                                        .border_color(GitVeinColors::with_alpha(c.primary, 0.4))
                                        .text_color(rgb(c.foreground))
                                        .child(format!("Hunk {hunk_current} / {hunk_total}")),
                                )
                                .child(
                                    div()
                                        .id("diff-hdr-prev-hunk")
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(rgb(c.muted_foreground))
                                        .hover(move |st| {
                                            st.border_color(rgb(c.primary))
                                                .text_color(rgb(c.foreground))
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.prev_hunk(cx);
                                        }))
                                        .child(format!("↑ {}", s.git_graph.prev_hunk)),
                                )
                                .child(
                                    div()
                                        .id("diff-hdr-next-hunk")
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(rgb(c.muted_foreground))
                                        .hover(move |st| {
                                            st.border_color(rgb(c.primary))
                                                .text_color(rgb(c.foreground))
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.next_hunk(cx);
                                        }))
                                        .child(format!("↓ {}", s.git_graph.next_hunk)),
                                )
                            })
                            .when(hidden_ctx, |d| {
                                d.child(
                                    div()
                                        .id("diff-hdr-expand-20")
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(rgb(c.muted_foreground))
                                        .hover(move |st| {
                                            st.border_color(rgb(c.primary))
                                                .text_color(rgb(c.foreground))
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.expand_diff_context(20, window, cx);
                                        }))
                                        .child(s.git_graph.expand_context_20),
                                )
                                .child(
                                    div()
                                        .id("diff-hdr-expand-all")
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(rgb(c.muted_foreground))
                                        .hover(move |st| {
                                            st.border_color(rgb(c.primary))
                                                .text_color(rgb(c.foreground))
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.expand_all_diff_context(window, cx);
                                        }))
                                        .child(s.git_graph.expand_all_context),
                                )
                            })
                            .when(is_expanded_ctx, |d| {
                                d.child(
                                    div()
                                        .id("diff-hdr-collapse-ctx")
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(rgb(c.muted_foreground))
                                        .hover(move |st| {
                                            st.border_color(rgb(c.primary))
                                                .text_color(rgb(c.foreground))
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reset_diff_context(window, cx);
                                        }))
                                        .child(s.git_graph.collapse_context),
                                )
                            })
                            .when_some(open_rev, |d, revision| {
                                let rid = rev_repo_id.clone();
                                let rel = rev_rel_path.clone();
                                d.child(
                                    div()
                                        .id("diff-hdr-open-revision")
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(rgb(c.foreground))
                                        .hover(move |st| st.border_color(rgb(c.primary)))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(GitGraphOpenRevisionFileRequest {
                                                repo_id: rid.clone(),
                                                revision: revision.clone(),
                                                rel_path: rel.clone(),
                                            });
                                        }))
                                        .child(s.git_graph.open_at_revision),
                                )
                            })
                            .child(
                                div()
                                    .id("diff-hdr-history")
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |st| {
                                        st.border_color(rgb(c.primary))
                                            .text_color(rgb(c.foreground))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.query.path_filter = Some(hist_path.clone());
                                        this.reload_graph(window, cx);
                                    }))
                                    .child(s.git_graph.file_history),
                            )
                            .when(exists, |d| {
                                let p = disk_path.clone();
                                d.child(
                                    div()
                                        .id("diff-hdr-edit")
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(rgb(c.foreground))
                                        .hover(move |st| st.border_color(rgb(c.primary)))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(GitGraphEvent::OpenFileForEdit {
                                                path: p.clone(),
                                            });
                                        }))
                                        .child(s.git_graph.open_to_edit),
                                )
                            }),
                    ),
            )
        })
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .text_size(px(view.appearance.effective_code_px))
                .when_some(view.appearance.mono_font_family.clone(), |d, f| {
                    d.font_family(f)
                })
                .child(body),
        )
}
