//! Safe file-tree filesystem operations (`FsDialogView` orchestration, atomic rename/delete
//! document migration, and asynchronous directory refresh).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvein_workspace::{
    fs_ops::{
        create_dir_safe, create_file_safe, delete_entry_safe, rename_entry_safe, DeleteMode,
        FsOpError,
    },
    resolve_repo_for_canonical_path,
    tree::{load_children, refresh_dir_node},
    FileTreeNode, RepoId,
};
use gpui::{AppContext as _, Context, Entity, Window};

use super::file_tree::{
    expand_dir_path_in_tree, find_owning_root, merge_refreshed_tree_preserving_live_state,
    relative_path_slash,
};
use super::fs_dialog::{
    FsDeleteMode, FsDialogEvent, FsDialogState, FsDialogView, FsDirtyDocNotice, FsEntryKind,
};
use super::WorkbenchWindow;
use crate::i18n::{strings, UiLocale};

impl WorkbenchWindow {
    fn allowed_workspace_roots(&self) -> Vec<PathBuf> {
        self.active_runtime()
            .map(|rt| rt.roots.iter().map(|r| r.path.clone()).collect())
            .unwrap_or_default()
    }

    fn display_path_for_fs_dialog(&self, path: &Path) -> String {
        self.active_runtime()
            .and_then(|rt| find_owning_root(&rt.roots, path))
            .map(|root| {
                if path == root {
                    root.file_name()
                        .map(|n| format!("{}/", n.to_string_lossy()))
                        .unwrap_or_else(|| root.display().to_string())
                } else {
                    relative_path_slash(&root, path)
                }
            })
            .unwrap_or_else(|| path.display().to_string())
    }

    pub(super) fn open_new_file_dialog(
        &mut self,
        parent_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let display_parent = self.display_path_for_fs_dialog(&parent_dir);
        let state = FsDialogState::new_file(parent_dir, display_parent);
        self.open_fs_dialog(state, window, cx);
    }

    pub(super) fn open_new_folder_dialog(
        &mut self,
        parent_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let display_parent = self.display_path_for_fs_dialog(&parent_dir);
        let state = FsDialogState::new_folder(parent_dir, display_parent);
        self.open_fs_dialog(state, window, cx);
    }

    pub(super) fn open_rename_dialog(
        &mut self,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_context_menu(window, cx);
        let ws_id = self.active_workspace_id.clone();
        let target_bg = target.clone();
        cx.spawn_in(window, async move |this, cx| {
            let entry_kind = cx
                .background_executor()
                .spawn(async move { detect_fs_entry_kind(&target_bg) })
                .await;

            let _ = this.update_in(cx, |wb, window, cx| {
                if wb.active_workspace_id != ws_id {
                    return;
                }
                let current_name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let display_path = wb.display_path_for_fs_dialog(&target);
                let state = FsDialogState::rename(target, current_name, entry_kind, display_path);
                wb.open_fs_dialog(state, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn open_delete_dialog(
        &mut self,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_context_menu(window, cx);
        let ws_id = self.active_workspace_id.clone();
        let target_bg = target.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (entry_kind, canonical_target) = cx
                .background_executor()
                .spawn(async move {
                    let kind = detect_fs_entry_kind(&target_bg);
                    let canon = resolve_entry_without_following_leaf(&target_bg);
                    (kind, canon)
                })
                .await;

            let _ = this.update_in(cx, |wb, window, cx| {
                if wb.active_workspace_id != ws_id {
                    return;
                }
                let dirty_docs: Vec<FsDirtyDocNotice> = wb
                    .dock
                    .dirty_documents(cx)
                    .into_iter()
                    .filter(|d| {
                        d.path == target
                            || d.path.starts_with(&target)
                            || d.path == canonical_target
                            || d.path.starts_with(&canonical_target)
                    })
                    .map(|d| FsDirtyDocNotice {
                        path: d.path,
                        title: d.title,
                    })
                    .collect();
                let display_path = wb.display_path_for_fs_dialog(&target);
                let state = FsDialogState::delete(target, entry_kind, display_path, dirty_docs);
                wb.open_fs_dialog(state, window, cx);
            });
        })
        .detach();
    }

    fn open_fs_dialog(
        &mut self,
        state: FsDialogState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_context_menu(window, cx);
        self.quick_open = None;
        self._quick_open_sub = None;
        self.settings_modal = None;
        self._settings_subs.clear();

        let appearance = self.appearance.clone();
        let dialog = cx.new(|cx| FsDialogView::new(state, appearance, window, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            |wb, dlg, ev: &FsDialogEvent, window, cx| {
                wb.handle_fs_dialog_event(dlg.clone(), ev.clone(), window, cx);
            },
        );
        self.fs_dialog = Some(dialog);
        self._fs_dialog_sub = Some(sub);
        cx.notify();
    }

    pub(super) fn close_fs_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fs_dialog = None;
        self._fs_dialog_sub = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn handle_fs_dialog_event(
        &mut self,
        dialog: Entity<FsDialogView>,
        ev: FsDialogEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let allowed_roots = self.allowed_workspace_roots();
        let ws_id = self.active_workspace_id.clone();

        match ev {
            FsDialogEvent::Cancel => {
                self.close_fs_dialog(window, cx);
            }
            FsDialogEvent::ConfirmCreateFile { parent_dir, name } => {
                let parent_bg = parent_dir.clone();
                let name_bg = name.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(
                            async move { create_file_safe(&parent_bg, &name_bg, &allowed_roots) },
                        )
                        .await;

                    let _ = this.update_in(cx, |wb, window, cx| match res {
                        Ok(created_path) => {
                            wb.close_fs_dialog(window, cx);
                            if wb.active_workspace_id == ws_id {
                                wb.refresh_dir_after_fs_op_async(
                                    parent_dir, true, None, window, cx,
                                );
                                wb.refresh_active_file_index(window, cx);
                                wb.refresh_owning_repo_for_path(&created_path, window, cx);
                                wb.open_document(created_path, false, true, None, window, cx);
                            }
                            let msg = strings(wb.appearance.locale)
                                .context_menu
                                .toast_created_file;
                            wb.show_toast(msg, window, cx);
                        }
                        Err(err) => {
                            let msg = format_fs_op_error(&err, wb.appearance.locale);
                            dialog.update(cx, |d, cx| d.set_error(msg, cx));
                        }
                    });
                })
                .detach();
            }
            FsDialogEvent::ConfirmCreateFolder { parent_dir, name } => {
                let parent_bg = parent_dir.clone();
                let name_bg = name.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { create_dir_safe(&parent_bg, &name_bg, &allowed_roots) })
                        .await;

                    let _ = this.update_in(cx, |wb, window, cx| match res {
                        Ok(created_dir) => {
                            wb.close_fs_dialog(window, cx);
                            if wb.active_workspace_id == ws_id {
                                wb.refresh_dir_after_fs_op_async(
                                    parent_dir,
                                    true,
                                    Some(created_dir),
                                    window,
                                    cx,
                                );
                                wb.refresh_active_file_index(window, cx);
                            }
                            let msg = strings(wb.appearance.locale)
                                .context_menu
                                .toast_created_folder;
                            wb.show_toast(msg, window, cx);
                        }
                        Err(err) => {
                            let msg = format_fs_op_error(&err, wb.appearance.locale);
                            dialog.update(cx, |d, cx| d.set_error(msg, cx));
                        }
                    });
                })
                .detach();
            }
            FsDialogEvent::ConfirmRename { target, new_name } => {
                let target_bg = target.clone();
                let new_name_bg = new_name.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let old_resolved = resolve_entry_without_following_leaf(&target_bg);
                            let renamed =
                                rename_entry_safe(&target_bg, &new_name_bg, &allowed_roots)?;
                            Ok::<_, FsOpError>((old_resolved, renamed))
                        })
                        .await;

                    let _ = this.update_in(cx, |wb, window, cx| match res {
                        Ok((old_resolved, new_path)) => {
                            wb.close_fs_dialog(window, cx);
                            if wb.active_workspace_id == ws_id {
                                wb.migrate_renamed_documents(&old_resolved, &new_path, cx);
                                if old_resolved != target {
                                    wb.migrate_renamed_documents(&target, &new_path, cx);
                                }
                                if let Some(parent) = new_path.parent().map(Path::to_path_buf) {
                                    wb.refresh_dir_after_fs_op_async(
                                        parent, false, None, window, cx,
                                    );
                                }
                                wb.refresh_active_file_index(window, cx);
                                wb.refresh_owning_repo_for_path(&new_path, window, cx);
                            }
                            let msg = strings(wb.appearance.locale).context_menu.toast_renamed;
                            wb.show_toast(msg, window, cx);
                        }
                        Err(err) => {
                            let msg = format_fs_op_error(&err, wb.appearance.locale);
                            dialog.update(cx, |d, cx| d.set_error(msg, cx));
                        }
                    });
                })
                .detach();
            }
            FsDialogEvent::ConfirmDelete { target, mode } => {
                let target_bg = target.clone();
                let bg_mode = match mode {
                    FsDeleteMode::Trash => DeleteMode::Trash,
                    FsDeleteMode::Permanent => DeleteMode::Permanent,
                };
                cx.spawn_in(window, async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let old_resolved = resolve_entry_without_following_leaf(&target_bg);
                            delete_entry_safe(&target_bg, &allowed_roots, bg_mode)?;
                            Ok::<_, FsOpError>(old_resolved)
                        })
                        .await;

                    let _ = this.update_in(cx, |wb, window, cx| match res {
                        Ok(old_resolved) => {
                            wb.close_fs_dialog(window, cx);
                            if wb.active_workspace_id == ws_id {
                                wb.close_deleted_documents(&old_resolved, window, cx);
                                if old_resolved != target {
                                    wb.close_deleted_documents(&target, window, cx);
                                }
                                if let Some(parent) = old_resolved
                                    .parent()
                                    .or_else(|| target.parent())
                                    .map(Path::to_path_buf)
                                {
                                    wb.refresh_dir_after_fs_op_async(
                                        parent, false, None, window, cx,
                                    );
                                }
                                wb.refresh_active_file_index(window, cx);
                                wb.refresh_owning_repo_for_path(&old_resolved, window, cx);
                            }
                            let cm = strings(wb.appearance.locale).context_menu;
                            let msg = match mode {
                                FsDeleteMode::Trash => cm.toast_moved_to_trash,
                                FsDeleteMode::Permanent => cm.toast_deleted_permanently,
                            };
                            wb.show_toast(msg, window, cx);
                        }
                        Err(FsOpError::TrashUnavailable(reason)) => {
                            dialog.update(cx, |d, cx| d.mark_trash_unavailable(Some(reason), cx));
                        }
                        Err(err) => {
                            let msg = format_fs_op_error(&err, wb.appearance.locale);
                            dialog.update(cx, |d, cx| d.set_error(msg, cx));
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn migrate_renamed_documents(
        &mut self,
        old_path: &Path,
        new_path: &Path,
        cx: &mut Context<Self>,
    ) {
        let migrated = self.dock.migrate_renamed_paths(old_path, new_path);
        if migrated.is_empty() {
            return;
        }
        // Compute updated metadata for each migrated open DocumentView while preserving dirty buffers & Undo.
        for (_pid, _old_doc_path, new_doc_path, view) in migrated {
            let (new_rel_path, new_repo_id, new_repo_name) = self
                .active_runtime()
                .map(|rt| {
                    let rel = find_owning_root(&rt.roots, &new_doc_path)
                        .map(|r| relative_path_slash(&r, &new_doc_path))
                        .unwrap_or_else(|| new_doc_path.to_string_lossy().replace('\\', "/"));
                    let rid = resolve_repo_for_canonical_path(&rt.discovery.repos, &new_doc_path);
                    let rname = rid
                        .as_ref()
                        .and_then(|id| rt.discovery.repo_by_id(id))
                        .map(|r| r.name.clone());
                    (rel, rid, rname)
                })
                .unwrap_or_else(|| {
                    (
                        new_doc_path.to_string_lossy().replace('\\', "/"),
                        None,
                        None,
                    )
                });
            view.update(cx, |doc, cx| {
                doc.relocate_path(new_doc_path, new_rel_path, new_repo_id, new_repo_name, cx);
            });
        }
        self.sync_watcher_open_files();
        cx.notify();
    }

    fn close_deleted_documents(
        &mut self,
        deleted_path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pids = self.dock.panel_ids_under_path(deleted_path);
        if pids.is_empty() {
            return;
        }
        for pid in pids {
            self.dock.remove_panel(pid, window, cx);
        }
        self.sync_watcher_open_files();
        cx.notify();
    }

    fn refresh_owning_repo_for_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repo_id = self
            .active_runtime()
            .and_then(|rt| resolve_repo_for_canonical_path(&rt.discovery.repos, path));
        if let Some(rid) = repo_id {
            self.refresh_repo_summaries(vec![rid], true, window, cx);
        }
    }

    fn refresh_dir_after_fs_op_async(
        &mut self,
        parent_dir: PathBuf,
        expand_parent: bool,
        extra_watch_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rt) = self.active_runtime() else {
            return;
        };
        let ws_id = self.active_workspace_id.clone();
        let gen = self
            .workspace_gen
            .load(std::sync::atomic::Ordering::Relaxed);
        let gen_counter = Arc::clone(&self.workspace_gen);
        let mut tree_snapshot = rt.file_tree.clone();
        let repo_map: HashMap<PathBuf, RepoId> = rt
            .discovery
            .repos
            .iter()
            .map(|r| (r.root_path.clone(), r.id.clone()))
            .collect();
        let excl: HashSet<String> = rt.exclude_dirs.iter().cloned().collect();
        let primary_root = if rt.roots.len() == 1 {
            Some(rt.roots[0].path.clone())
        } else {
            None
        };
        let watcher = self.watcher.clone();
        let parent_for_bg = parent_dir.clone();

        cx.spawn_in(window, async move |this, cx| {
            let refreshed_tree = cx
                .background_executor()
                .spawn(async move {
                    if let Some(w) = &watcher {
                        let mut dirs = vec![parent_for_bg.clone()];
                        if let Some(extra) = extra_watch_dir {
                            dirs.push(extra);
                        }
                        let _ = w.watch_new_subdirs(&dirs);
                    }

                    // Ensure unloaded directories still get loaded when creating inside a collapsed folder.
                    let loaded_unopened = load_unloaded_dir_in_snapshot(
                        &mut tree_snapshot,
                        &parent_for_bg,
                        &repo_map,
                        &excl,
                    );
                    if !loaded_unopened {
                        let _ = refresh_dir_node(
                            &mut tree_snapshot,
                            primary_root.as_deref(),
                            &parent_for_bg,
                            &repo_map,
                            &excl,
                        );
                    }
                    tree_snapshot
                })
                .await;

            if gen_counter.load(std::sync::atomic::Ordering::Relaxed) != gen {
                return;
            }
            let _ = this.update(cx, |wb, cx| {
                if wb.active_workspace_id != ws_id {
                    return;
                }
                if let Some(rt) = wb.runtimes.get_mut(&ws_id) {
                    let mut next_tree = refreshed_tree;
                    merge_refreshed_tree_preserving_live_state(&rt.file_tree, &mut next_tree);
                    if expand_parent {
                        expand_dir_path_in_tree(&mut next_tree, &parent_dir);
                    }
                    rt.file_tree = next_tree;
                    rt.rebuild_visible_rows();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

fn detect_fs_entry_kind(path: &Path) -> FsEntryKind {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => FsEntryKind::Symlink,
        Ok(meta) if meta.is_dir() => FsEntryKind::Folder,
        _ => FsEntryKind::File,
    }
}

fn resolve_entry_without_following_leaf(path: &Path) -> PathBuf {
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            return canon_parent.join(name);
        }
    }
    path.to_path_buf()
}

fn load_unloaded_dir_in_snapshot(
    nodes: &mut [FileTreeNode],
    target_dir: &Path,
    repo_map: &HashMap<PathBuf, RepoId>,
    exclude_dirs: &HashSet<String>,
) -> bool {
    for node in nodes.iter_mut() {
        if !node.is_dir {
            continue;
        }
        if node.path == target_dir {
            if !node.children_loaded {
                node.children = load_children(&node.path, node.depth + 1, repo_map, exclude_dirs);
                node.children_loaded = true;
                node.expanded = true;
                return true;
            }
            return false;
        }
        if node.children_loaded
            && load_unloaded_dir_in_snapshot(&mut node.children, target_dir, repo_map, exclude_dirs)
        {
            return true;
        }
    }
    false
}

fn format_fs_op_error(err: &FsOpError, locale: UiLocale) -> String {
    match (err, locale) {
        (FsOpError::AlreadyExists(_), UiLocale::ZhCn) => "目标名称已存在".to_string(),
        (FsOpError::AlreadyExists(_), UiLocale::EnUs) => {
            "An entry with that name already exists".to_string()
        }
        (FsOpError::ProtectedGitPath(_), UiLocale::ZhCn) => {
            "拒绝修改受保护的 .git 元数据目录".to_string()
        }
        (FsOpError::ProtectedGitPath(_), UiLocale::EnUs) => {
            "Refusing to modify protected .git metadata".to_string()
        }
        (FsOpError::WorkspaceRootProtected(_), UiLocale::ZhCn) => {
            "不能直接重命名或删除工作区根目录".to_string()
        }
        (FsOpError::WorkspaceRootProtected(_), UiLocale::EnUs) => {
            "Cannot rename or delete a workspace root directly".to_string()
        }
        (FsOpError::OutsideWorkspaceRoots(_), UiLocale::ZhCn) => {
            "目标路径超出当前工作区根目录范围".to_string()
        }
        (FsOpError::OutsideWorkspaceRoots(_), UiLocale::EnUs) => {
            "Target path escapes the active workspace roots".to_string()
        }
        (FsOpError::InvalidName(detail), UiLocale::ZhCn) => format!("无效名称：{detail}"),
        (FsOpError::InvalidName(detail), UiLocale::EnUs) => format!("Invalid name: {detail}"),
        (FsOpError::TrashUnavailable(detail), UiLocale::ZhCn) => {
            format!("回收站不可用：{detail}")
        }
        (FsOpError::TrashUnavailable(detail), UiLocale::EnUs) => {
            format!("Trash unavailable: {detail}")
        }
        (FsOpError::Io(io_err), UiLocale::ZhCn) => format!("文件系统错误：{io_err}"),
        (FsOpError::Io(io_err), UiLocale::EnUs) => format!("Filesystem error: {io_err}"),
    }
}
