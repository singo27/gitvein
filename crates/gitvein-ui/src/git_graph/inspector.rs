//! Commit Inspector pane: commit metadata header, parent jump pills, and virtualized changed
//! files list (`uniform_list`) paired with the Diff pane.

use std::path::Path;
use std::rc::Rc;

use gitvein_config::{DiffMode, InspectorPos, Locale};
use gitvein_git::FileChangeKind;
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, uniform_list, Context, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, SharedString,
    StatefulInteractiveElement as _, Styled, Window,
};
use gpui_component::menu::PopupMenuItem;

use super::diff_view::render_diff_pane;
use super::{
    format_timestamp, short_label, GitGraphContextMenuBuilder, GitGraphContextMenuRequest,
    GitGraphEvent, GitGraphOpenInOtherSplitRequest, GitGraphOpenRevisionFileRequest, GitGraphView,
};
use crate::context_menu::ContextTarget;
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

    let has_commit_meta =
        view.compare_hash.is_none() && view.details.as_ref().is_some_and(|d| !d.is_uncommitted);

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
                        .id("inspector-header-title")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(c.foreground))
                        .when(has_commit_meta, |d| {
                            d.on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    open_commit_meta_context_menu(this, ev.position, window, cx);
                                }),
                            )
                        })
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
        .border_color(if active {
            rgb(c.primary)
        } else {
            rgb(c.border)
        })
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
            this.set_diff_mode(mode, cx);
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
            let is_commit = !details.is_uncommitted;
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
            let body_text = if details.is_uncommitted {
                match locale {
                    Locale::ZhCn => format!(
                        "当前工作区存在 {} 个未提交改动文件（只读审阅，点击下方文件查看 Diff 或跳转编辑）。",
                        details.files.len()
                    ),
                    Locale::EnUs => {
                        let file_noun = if details.files.len() == 1 {
                            "file"
                        } else {
                            "files"
                        };
                        format!(
                            "{} uncommitted changed {file_noun} in the working tree (read-only review; select a file to inspect its diff or open to edit).",
                            details.files.len()
                        )
                    }
                }
            } else {
                details.body.clone()
            };
            this.child(
                div()
                    .id("inspector-commit-meta")
                    .p_2()
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .when(is_commit, |d| {
                        d.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                open_commit_meta_context_menu(this, ev.position, window, cx);
                            }),
                        )
                    })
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
                            .child(body_text),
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
                uniform_list(
                    "inspector-files-list",
                    file_count,
                    move |range, _window, cx| {
                        let view = entity.read(cx);
                        let c = view.colors;
                        let row_h = view.appearance.tree_row_height();
                        let is_en = view.appearance.locale == Locale::EnUs;
                        let hist_btn_label: SharedString =
                            if is_en { "H".into() } else { "史".into() };
                        let rev_btn_label: SharedString =
                            if is_en { "R".into() } else { "版".into() };
                        let edit_btn_label: SharedString =
                            if is_en { "E".into() } else { "编".into() };
                        let selected_idx = view.selected_file_idx;
                        let files = view.active_files();
                        let concrete_rev = view.concrete_revision_for_open();
                        let repo_id = view.repo.id.clone();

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
                                let path_for_rev = file.path.clone();
                                let rev_for_row = concrete_rev
                                    .clone()
                                    .filter(|_| file.kind != FileChangeKind::Deleted);
                                let full_disk_path = view.repo.root_path.join(&file.path);
                                let disk_exists = view.existing_disk_files.contains(&file.path);
                                let is_deleted =
                                    file.kind == FileChangeKind::Deleted || !disk_exists;
                                let ctx_target = ContextTarget::GitInspectorFile {
                                    repo_id: repo_id.clone(),
                                    repo_root: view.repo.root_path.clone(),
                                    rel_path: file.path.clone(),
                                    is_deleted,
                                };
                                let is_ctx = view.is_context_highlighted(&ctx_target);
                                let ent_row = entity.clone();
                                let ent_ctx = entity.clone();
                                let ent_hist = entity.clone();
                                let ent_rev = entity.clone();
                                let ent_edit = entity.clone();
                                let rid_for_rev = repo_id.clone();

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
                                    } else if is_ctx {
                                        GitVeinColors::with_alpha(c.primary, 0.08)
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .when(is_ctx, |d| {
                                        d.border_1().border_color(GitVeinColors::with_alpha(
                                            c.primary, 0.55,
                                        ))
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
                                                open_inspector_file_context_menu(
                                                    this, idx, pos, window, cx,
                                                );
                                            });
                                        },
                                    )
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
                                    .when_some(rev_for_row, |d, revision| {
                                        let rel = path_for_rev.clone();
                                        let rid = rid_for_rev.clone();
                                        let label = rev_btn_label.clone();
                                        d.child(
                                            div()
                                                .id(("file-rev-btn", idx))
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
                                                    let req = GitGraphOpenRevisionFileRequest {
                                                        repo_id: rid.clone(),
                                                        revision: revision.clone(),
                                                        rel_path: rel.clone(),
                                                    };
                                                    ent_rev.update(cx, |_, cx| {
                                                        cx.emit(req);
                                                    });
                                                })
                                                .child(label),
                                        )
                                    })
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
                    },
                )
                .track_scroll(&view.files_scroll)
                .flex_1()
                .min_h_0(),
            ),
    )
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

        menu.item(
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
