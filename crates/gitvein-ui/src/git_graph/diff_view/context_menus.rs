//! Diff row context menu actions (copy line/hunk/file diff, jump to editor, toggle layout).

use std::rc::Rc;

use gitvein_config::DiffMode;
use gitvein_git::{DiffDocument, FileChangeKind};
use gpui::{Context, Pixels, Point, Window};
use gpui_component::menu::PopupMenuItem;

use super::highlight::{extract_diff_code_line, FlatDiffRow};
use crate::context_menu::{format_unified_file_diff, format_unified_hunk, ContextTarget};
use crate::git_graph::{
    GitGraphContextMenuBuilder, GitGraphContextMenuRequest, GitGraphOpenFileAtLineRequest,
    GitGraphOpenRevisionFileRequest, GitGraphView,
};
use crate::i18n::strings;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SplitClickSide {
    Left,
    Right,
}

#[allow(dead_code)]
pub(super) fn open_diff_row_context_menu(
    view: &mut GitGraphView,
    row_idx: usize,
    split_side: Option<SplitClickSide>,
    position: Point<Pixels>,
    _window: &mut Window,
    cx: &mut Context<GitGraphView>,
) {
    view.dismiss_popups(cx);
    let Some(doc) = view.active_diff.as_ref() else {
        return;
    };
    let DiffDocument::Text { path, hunks, .. } = doc else {
        return;
    };
    let Some(hl) = view.highlighted_diff.as_ref() else {
        return;
    };
    let Some(row) = hl.rows(view.diff_mode).get(row_idx) else {
        return;
    };

    let (hunk_index, new_lineno, line_code) = match row {
        FlatDiffRow::HunkHeader { hunk_index, .. } => (*hunk_index, None, None),
        FlatDiffRow::InlineLine {
            hunk_index,
            kind,
            new_lineno,
            content,
            ..
        } => (
            *hunk_index,
            new_lineno.map(|n| n as usize),
            Some(extract_diff_code_line(*kind, content.as_ref())),
        ),
        FlatDiffRow::SplitLine {
            hunk_index,
            left,
            right,
        } => {
            let preferred_cell = match split_side {
                Some(SplitClickSide::Left) => left.as_ref().or(right.as_ref()),
                Some(SplitClickSide::Right) | None => right.as_ref().or(left.as_ref()),
            };
            let code =
                preferred_cell.map(|cell| extract_diff_code_line(cell.kind, cell.content.as_ref()));
            let new_ln = right.as_ref().map(|cell| cell.lineno as usize);
            (*hunk_index, new_ln, code)
        }
    };

    let rel_path = path.clone();
    let full_disk_path = view.repo.root_path.join(&rel_path);
    let disk_exists = view.existing_disk_files.contains(&rel_path);
    let hunk_text = hunks.get(hunk_index).map(format_unified_hunk);
    let file_diff_text = format_unified_file_diff(doc);
    let current_mode = view.diff_mode;
    let is_deleted_in_rev = view
        .active_files()
        .get(view.selected_file_idx)
        .is_some_and(|f| f.path == rel_path && f.kind == FileChangeKind::Deleted);
    let open_revision = view
        .concrete_revision_for_open()
        .filter(|_| !is_deleted_in_rev);
    let repo_id = view.repo.id.clone();

    view.context_diff_row_idx = Some(row_idx);

    let target = ContextTarget::GitDiffLine {
        repo_id: repo_id.clone(),
        repo_root: view.repo.root_path.clone(),
        rel_path: rel_path.clone(),
        new_lineno,
        hunk_index,
    };

    let all_strings = strings(view.appearance.locale);
    let cm = all_strings.context_menu;
    let gg = all_strings.git_graph;
    let weak = cx.entity().downgrade();

    let builder: GitGraphContextMenuBuilder = Rc::new(move |menu, _window, _cx| {
        let code_opt = line_code.clone();
        let w_line = weak.clone();
        let hunk_opt = hunk_text.clone();
        let w_hunk = weak.clone();
        let file_opt = file_diff_text.clone();
        let w_file = weak.clone();

        let jump_enabled = new_lineno.is_some() && disk_exists;
        let jump_label = match new_lineno {
            Some(n) => format!("{} (:{n})", cm.jump_to_editor_line),
            None => cm.jump_to_editor_line.to_string(),
        };
        let jump_path = full_disk_path.clone();
        let w_jump = weak.clone();

        let rev_opt = open_revision.clone();
        let rev_repo_id = repo_id.clone();
        let rev_rel_path = rel_path.clone();
        let w_rev = weak.clone();

        let (toggle_label, next_mode) = match current_mode {
            DiffMode::Inline => (cm.switch_diff_side_by_side, DiffMode::SideBySide),
            DiffMode::SideBySide => (cm.switch_diff_inline, DiffMode::Inline),
        };
        let w_toggle = weak.clone();

        menu.item(
            PopupMenuItem::new(cm.copy_diff_line)
                .disabled(code_opt.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(text) = code_opt.clone() {
                        let _ = w_line.update(cx, |this, cx| {
                            this.copy_text_with_toast(text, cm.toast_copied.to_string(), cx);
                        });
                    }
                }),
        )
        .item(
            PopupMenuItem::new(cm.copy_diff_hunk)
                .disabled(hunk_opt.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(text) = hunk_opt.clone() {
                        let _ = w_hunk.update(cx, |this, cx| {
                            this.copy_text_with_toast(text, cm.toast_copied_hunk.to_string(), cx);
                        });
                    }
                }),
        )
        .item(
            PopupMenuItem::new(cm.copy_file_diff)
                .disabled(file_opt.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(text) = file_opt.clone() {
                        let _ = w_file.update(cx, |this, cx| {
                            this.copy_text_with_toast(
                                text,
                                cm.toast_copied_file_diff.to_string(),
                                cx,
                            );
                        });
                    }
                }),
        )
        .separator()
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
            PopupMenuItem::new(jump_label)
                .disabled(!jump_enabled)
                .on_click(move |_, _, cx| {
                    let _ = w_jump.update(cx, |_, cx| {
                        cx.emit(GitGraphOpenFileAtLineRequest {
                            path: jump_path.clone(),
                            line: new_lineno,
                        });
                    });
                }),
        )
        .item(PopupMenuItem::new(toggle_label).on_click(move |_, _, cx| {
            let _ = w_toggle.update(cx, |this, cx| {
                this.set_diff_mode(next_mode, cx);
            });
        }))
    });

    cx.emit(GitGraphContextMenuRequest {
        position,
        target,
        builder,
    });
}
