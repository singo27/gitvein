//! Panel entity builders, dock layout restoration, and split/document/graph tab openers
//! for `WorkbenchWindow`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvein_workspace::{resolve_repo_for_canonical_path, DiscoveredRepo, RepoId};
use gpui::{px, AppContext as _, Axis, Context, Entity, Subscription, Window};
use gpui_component::dock::{panel_handle, DockLayout, PanelId};

use super::dock_manager::{PanelEntry, RestoredLayoutNode, RestoredPanelSpec, RevisionSnapshotKey};
use super::WorkbenchWindow;
use crate::editor::{
    DocumentCloseRequest, DocumentContextMenuRequest, DocumentEvent,
    DocumentOpenFileHistoryRequest, DocumentOpenWorkspaceFileRequest, DocumentSaveResult,
    DocumentTabContextMenuRequest, DocumentToastRequest, DocumentView,
};
use crate::git_graph::{
    GitGraphCloseRequest, GitGraphContextMenuRequest, GitGraphEvent, GitGraphOpenFileAtLineRequest,
    GitGraphOpenFileCompareRequest, GitGraphOpenInOtherSplitRequest,
    GitGraphOpenRevisionFileRequest, GitGraphTabContextMenuRequest, GitGraphToastRequest,
    GitGraphView,
};
use crate::i18n::{strings, UiLocale};

impl WorkbenchWindow {
    pub(super) fn build_graph_entity(
        &mut self,
        repo_id: &RepoId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<GitGraphView>, String, Vec<Subscription>)> {
        let (repo, children, opts) = self.active_runtime().and_then(|rt| {
            let repo = rt.discovery.repo_by_id(repo_id)?.clone();
            let children = rt.discovery.child_repo_roots(repo_id);
            Some((repo, children, self.repo_options()))
        })?;

        let title = repo.name.clone();
        let git_service = Arc::clone(&self.git_service);
        let appearance = self.appearance.clone();
        let initial_batch = self.config.git.initial_commit_batch;
        let page_size = self.config.git.commit_page_size;
        let diff_mode = self.config.ui.default_diff_mode;
        let insp_pos = self.config.ui.default_inspector_pos;

        let view = cx.new(|cx| {
            GitGraphView::new(
                repo,
                children,
                opts,
                git_service,
                appearance,
                initial_batch,
                page_size,
                diff_mode,
                insp_pos,
                window,
                cx,
            )
        });

        let ev_sub = cx.subscribe_in(&view, window, |wb, gv, ev, window, cx| match ev {
            GitGraphEvent::SwitchRepo(new_rid) => {
                wb.switch_graph_view_repo(gv.clone(), new_rid.clone(), window, cx);
            }
            GitGraphEvent::OpenFileForEdit { path } => {
                wb.open_document(path.clone(), true, true, None, window, cx);
            }
            GitGraphEvent::Toast(msg) => wb.show_toast(msg.clone(), window, cx),
        });

        let close_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &GitGraphCloseRequest, window, cx| {
                wb.close_graph_by_repo(&req.0, window, cx);
            },
        );

        let ctx_menu_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &GitGraphContextMenuRequest, window, cx| {
                let builder = req.builder.clone();
                wb.open_context_menu(
                    req.position,
                    req.target.clone(),
                    move |menu, window, cx| builder(menu, window, cx),
                    window,
                    cx,
                );
            },
        );

        let tab_menu_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &GitGraphTabContextMenuRequest, window, cx| {
                wb.open_graph_tab_context_menu(req.repo_id.clone(), req.position, window, cx);
            },
        );

        let split_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &GitGraphOpenInOtherSplitRequest, window, cx| {
                wb.open_document(req.path.clone(), true, true, req.line, window, cx);
            },
        );

        let open_at_line_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &GitGraphOpenFileAtLineRequest, window, cx| {
                wb.open_document(req.path.clone(), false, true, req.line, window, cx);
            },
        );

        let open_revision_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &GitGraphOpenRevisionFileRequest, window, cx| {
                wb.open_revision_snapshot(
                    req.repo_id.clone(),
                    req.revision.clone(),
                    req.rel_path.clone(),
                    false,
                    window,
                    cx,
                );
            },
        );

        let open_compare_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &GitGraphOpenFileCompareRequest, window, cx| {
                wb.open_file_compare(req, window, cx);
            },
        );

        let toast_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &GitGraphToastRequest, window, cx| {
                wb.show_toast(req.0.clone(), window, cx);
            },
        );

        Some((
            view,
            title,
            vec![
                ev_sub,
                close_sub,
                ctx_menu_sub,
                tab_menu_sub,
                split_sub,
                open_at_line_sub,
                open_revision_sub,
                open_compare_sub,
                toast_sub,
            ],
        ))
    }

    pub(super) fn build_document_entity(
        &mut self,
        canonical: &Path,
        force_edit: bool,
        jump_line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<DocumentView>, String, Vec<Subscription>) {
        let (rel_path, repo_id, repo_name) = self
            .active_runtime()
            .map(|rt| {
                let rel = rt
                    .roots
                    .iter()
                    .find_map(|r| canonical.strip_prefix(&r.path).ok())
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|| canonical.to_string_lossy().into_owned());
                let rid = resolve_repo_for_canonical_path(&rt.discovery.repos, canonical);
                let rname = rid
                    .as_ref()
                    .and_then(|id| rt.discovery.repo_by_id(id))
                    .map(|r| r.name.clone());
                (rel, rid, rname)
            })
            .unwrap_or_else(|| (canonical.to_string_lossy().into_owned(), None, None));

        let title = canonical
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_path.clone());
        let appearance = self.appearance.clone();
        let path_for_doc = canonical.to_path_buf();

        let view = cx.new(|cx| {
            DocumentView::new(
                path_for_doc,
                rel_path,
                repo_id,
                repo_name,
                appearance,
                force_edit,
                jump_line,
                window,
                cx,
            )
        });

        let ev_sub = cx.subscribe_in(&view, window, |wb, _, ev, window, cx| match ev {
            DocumentEvent::Saved { path } => {
                // Pure in-memory comparison against cached canonical config path
                if path == &wb.canonical_config_path || path == &wb.config_path {
                    wb.hot_reload_config(window, cx);
                }
            }
            DocumentEvent::OpenRepoGraph(rid) => {
                wb.open_repo_graph(rid.clone(), true, window, cx);
            }
            DocumentEvent::Toast(msg) => wb.show_toast(msg.clone(), window, cx),
        });

        let open_live_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &DocumentOpenWorkspaceFileRequest, window, cx| {
                wb.open_live_workspace_file(req.0.clone(), window, cx);
            },
        );

        let close_sub = cx.subscribe_in(
            &view,
            window,
            |wb, dv, _req: &DocumentCloseRequest, window, cx| {
                let pid = PanelId::from(dv.entity_id());
                wb.request_close_panel_by_id(pid, window, cx);
            },
        );

        let save_res_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, res: &DocumentSaveResult, window, cx| {
                wb.handle_document_save_result(res.path.clone(), res.ok, window, cx);
            },
        );

        let ctx_menu_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &DocumentContextMenuRequest, window, cx| {
                let builder = req.builder.clone();
                wb.open_context_menu(
                    req.position,
                    req.target.clone(),
                    move |menu, window, cx| builder(menu, window, cx),
                    window,
                    cx,
                );
            },
        );

        let tab_menu_sub = cx.subscribe_in(
            &view,
            window,
            |wb, dv, req: &DocumentTabContextMenuRequest, window, cx| {
                let pid = PanelId::from(dv.entity_id());
                wb.open_doc_tab_context_menu(pid, req.position, window, cx);
            },
        );

        let file_history_sub = cx.subscribe_in(
            &view,
            window,
            |wb, dv, req: &DocumentOpenFileHistoryRequest, window, cx| {
                let doc_path = dv.read(cx).path().to_path_buf();
                let repo_rel = wb
                    .active_runtime()
                    .and_then(|rt| rt.discovery.repo_by_id(&req.repo_id))
                    .and_then(|repo| doc_path.strip_prefix(&repo.root_path).ok())
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|| req.rel_path.clone());
                wb.open_file_git_history(req.repo_id.clone(), repo_rel, window, cx);
            },
        );

        let toast_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &DocumentToastRequest, window, cx| {
                wb.show_toast(req.0.clone(), window, cx);
            },
        );

        (
            view,
            title,
            vec![
                ev_sub,
                open_live_sub,
                close_sub,
                save_res_sub,
                ctx_menu_sub,
                tab_menu_sub,
                file_history_sub,
                toast_sub,
            ],
        )
    }

    fn build_revision_snapshot_entity(
        &mut self,
        repo: DiscoveredRepo,
        revision: String,
        rel_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (PathBuf, String, Entity<DocumentView>, Vec<Subscription>) {
        let git_service = Arc::clone(&self.git_service);
        let appearance = self.appearance.clone();
        let live_path = repo.root_path.join(&rel_path);
        let view = cx.new(|cx| {
            DocumentView::new_revision_snapshot(
                repo,
                git_service,
                revision,
                rel_path,
                appearance,
                window,
                cx,
            )
        });
        let title = view.read(cx).title().to_string();

        let ev_sub = cx.subscribe_in(&view, window, |wb, _, ev, window, cx| match ev {
            DocumentEvent::Saved { .. } => {}
            DocumentEvent::OpenRepoGraph(rid) => {
                wb.open_repo_graph(rid.clone(), true, window, cx);
            }
            DocumentEvent::Toast(msg) => wb.show_toast(msg.clone(), window, cx),
        });

        let open_live_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &DocumentOpenWorkspaceFileRequest, window, cx| {
                wb.open_live_workspace_file(req.0.clone(), window, cx);
            },
        );

        let close_sub = cx.subscribe_in(
            &view,
            window,
            |wb, dv, _req: &DocumentCloseRequest, window, cx| {
                let pid = PanelId::from(dv.entity_id());
                wb.request_close_panel_by_id(pid, window, cx);
            },
        );

        let ctx_menu_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &DocumentContextMenuRequest, window, cx| {
                let builder = req.builder.clone();
                wb.open_context_menu(
                    req.position,
                    req.target.clone(),
                    move |menu, window, cx| builder(menu, window, cx),
                    window,
                    cx,
                );
            },
        );

        let tab_menu_sub = cx.subscribe_in(
            &view,
            window,
            |wb, dv, req: &DocumentTabContextMenuRequest, window, cx| {
                let pid = PanelId::from(dv.entity_id());
                wb.open_doc_tab_context_menu(pid, req.position, window, cx);
            },
        );

        let file_history_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &DocumentOpenFileHistoryRequest, window, cx| {
                wb.open_file_git_history(req.repo_id.clone(), req.rel_path.clone(), window, cx);
            },
        );

        let toast_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &DocumentToastRequest, window, cx| {
                wb.show_toast(req.0.clone(), window, cx);
            },
        );

        (
            live_path,
            title,
            view,
            vec![
                ev_sub,
                open_live_sub,
                close_sub,
                ctx_menu_sub,
                tab_menu_sub,
                file_history_sub,
                toast_sub,
            ],
        )
    }

    pub(super) fn open_file_compare(
        &mut self,
        req: &GitGraphOpenFileCompareRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sides = &req.sides;
        let has_left = sides.left_revision.is_some();
        let has_right = sides.right_revision.is_some() || sides.open_live_right;
        if !has_left && !has_right {
            return;
        }
        if let Some(revision) = sides.left_revision.clone() {
            self.open_revision_snapshot(
                req.repo_id.clone(),
                revision,
                sides.left_path.clone(),
                false,
                window,
                cx,
            );
        }
        let split_right = has_left && has_right;
        if sides.open_live_right {
            let live = req.live_root.join(&sides.right_path);
            self.open_document(live, split_right, false, None, window, cx);
        } else if let Some(revision) = sides.right_revision.clone() {
            self.open_revision_snapshot(
                req.repo_id.clone(),
                revision,
                sides.right_path.clone(),
                split_right,
                window,
                cx,
            );
        }
    }

    pub(super) fn open_revision_snapshot(
        &mut self,
        repo_id: RepoId,
        revision: String,
        rel_path: String,
        split_right: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = RevisionSnapshotKey {
            repo_id: repo_id.clone(),
            revision: revision.clone(),
            rel_path: rel_path.clone(),
        };
        if let Some(existing_id) = self.dock.panel_id_for_revision(&key) {
            if split_right {
                let active_group = self
                    .dock
                    .resolve_active_panel(window, cx)
                    .and_then(|aid| self.dock.panel_group_info(aid, cx))
                    .map(|(nid, _, _)| nid);
                let snap_group = self
                    .dock
                    .panel_group_info(existing_id, cx)
                    .map(|(nid, _, _)| nid);
                if active_group.is_some() && active_group == snap_group {
                    self.dock.move_panel_to_other_split(existing_id, window, cx);
                }
            }
            self.dock.select_panel(existing_id, window, cx);
            cx.notify();
            return;
        }
        let Some(repo) = self
            .active_runtime()
            .and_then(|rt| rt.discovery.repo_by_id(&repo_id))
            .cloned()
        else {
            return;
        };
        let (live_path, title, view, subs) =
            self.build_revision_snapshot_entity(repo, revision, rel_path, window, cx);
        self.dock.open_revision_snapshot(
            key,
            live_path,
            title,
            view,
            subs,
            split_right,
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn open_live_workspace_file(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Fast path: already open in DockManager
        if let Some(existing_id) = self.dock.panel_id_for_path(&path) {
            self.dock.select_panel(existing_id, window, cx);
            cx.notify();
            return;
        }
        // Validate existence and canonicalize off the UI thread (zero main-thread I/O)
        let target = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let resolved = cx
                .background_executor()
                .spawn(async move {
                    if target.is_file() {
                        Some(std::fs::canonicalize(&target).unwrap_or(target))
                    } else {
                        None
                    }
                })
                .await;
            let _ = this.update_in(cx, |wb, window, cx| match resolved {
                Some(canonical) => {
                    wb.open_document_canonical(canonical, false, false, None, window, cx);
                }
                None => {
                    let display = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    let prefix = strings(wb.appearance.locale)
                        .statusbar
                        .live_file_missing_prefix;
                    wb.show_toast(format!("{prefix}{display}"), window, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn install_restored_dock_layout(
        &mut self,
        node: RestoredLayoutNode,
        valid_persisted_docs: &HashMap<PathBuf, PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut built_any = false;
        let layout = self.build_dock_layout_from_restored(
            node,
            valid_persisted_docs,
            &mut built_any,
            window,
            cx,
        );
        if built_any {
            if let Some(dock_layout) = layout {
                self.dock.set_center_layout(dock_layout, window, cx);
                return true;
            }
        }
        false
    }

    fn build_dock_layout_from_restored(
        &mut self,
        node: RestoredLayoutNode,
        valid_persisted_docs: &HashMap<PathBuf, PathBuf>,
        built_any: &mut bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<DockLayout> {
        match node {
            RestoredLayoutNode::Split { axis, children } => {
                let mut built_children = Vec::new();
                for (child, size) in children {
                    if let Some(child_layout) = self.build_dock_layout_from_restored(
                        child,
                        valid_persisted_docs,
                        built_any,
                        window,
                        cx,
                    ) {
                        built_children.push((child_layout, size.map(px)));
                    }
                }
                if built_children.is_empty() {
                    return None;
                }
                let mut split = match axis {
                    Axis::Horizontal => DockLayout::h_split(),
                    Axis::Vertical => DockLayout::v_split(),
                };
                for (child_layout, size) in built_children {
                    split = split.child(child_layout, size);
                }
                Some(split)
            }
            RestoredLayoutNode::Tabs {
                panels,
                active_index,
            } => {
                let mut tabs = DockLayout::tabs();
                let mut count = 0usize;
                for spec in panels {
                    match spec {
                        RestoredPanelSpec::GitGraph { repo_id } => {
                            if let Some((view, title, subs)) =
                                self.build_graph_entity(&repo_id, window, cx)
                            {
                                let pid = PanelId::from(view.entity_id());
                                let handle = panel_handle(view.clone());
                                self.dock.register_entry(
                                    pid,
                                    PanelEntry::GitGraph {
                                        repo_id,
                                        title,
                                        view,
                                        _subs: subs,
                                    },
                                );
                                tabs = tabs.panel_view(handle, cx);
                                count += 1;
                                *built_any = true;
                            }
                        }
                        RestoredPanelSpec::Document { path } => {
                            let canonical =
                                valid_persisted_docs.get(&path).cloned().unwrap_or(path);
                            let (view, title, subs) =
                                self.build_document_entity(&canonical, false, None, window, cx);
                            let pid = PanelId::from(view.entity_id());
                            let handle = panel_handle(view.clone());
                            self.dock.register_entry(
                                pid,
                                PanelEntry::Document {
                                    canonical_path: canonical,
                                    title,
                                    view,
                                    _subs: subs,
                                },
                            );
                            tabs = tabs.panel_view(handle, cx);
                            count += 1;
                            *built_any = true;
                        }
                    }
                }
                if count == 0 {
                    None
                } else {
                    Some(tabs.active_index(active_index.min(count - 1)))
                }
            }
        }
    }

    pub(super) fn open_repo_graph(
        &mut self,
        repo_id: RepoId,
        split_right: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing_id) = self.dock.panel_id_for_repo(&repo_id) {
            self.dock.select_panel(existing_id, window, cx);
            if let Some(rt) = self.active_runtime_mut() {
                rt.last_repo_id = Some(repo_id);
            }
            cx.notify();
            return;
        }

        let Some((view, title, subs)) = self.build_graph_entity(&repo_id, window, cx) else {
            return;
        };

        if let Some(rt) = self.active_runtime_mut() {
            rt.last_repo_id = Some(repo_id.clone());
        }

        self.dock.insert_panel(
            PanelEntry::GitGraph {
                repo_id,
                title,
                view,
                _subs: subs,
            },
            split_right,
            window,
            cx,
        );
        cx.notify();
    }

    fn switch_graph_view_repo(
        &mut self,
        gv: Entity<GitGraphView>,
        new_repo_id: RepoId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gv_panel_id = PanelId::from(gv.entity_id());
        if let Some(existing_id) = self.dock.panel_id_for_repo(&new_repo_id) {
            if existing_id != gv_panel_id {
                self.dock.select_panel(existing_id, window, cx);
                if let Some(rt) = self.active_runtime_mut() {
                    rt.last_repo_id = Some(new_repo_id);
                }
                cx.notify();
                return;
            }
        }

        let Some((repo, children)) = self.active_runtime().and_then(|rt| {
            let repo = rt.discovery.repo_by_id(&new_repo_id)?.clone();
            let children = rt.discovery.child_repo_roots(&new_repo_id);
            Some((repo, children))
        }) else {
            return;
        };

        let new_title = repo.name.clone();
        gv.update(cx, |view, cx| {
            view.switch_to_repo(repo, children, window, cx);
        });
        if let Some(rt) = self.active_runtime_mut() {
            rt.last_repo_id = Some(new_repo_id.clone());
        }
        self.dock
            .update_graph_repo(gv_panel_id, new_repo_id, new_title);
        cx.notify();
    }

    pub(super) fn toggle_repo_graph(
        &mut self,
        repo_id: RepoId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing_id) = self.dock.panel_id_for_repo(&repo_id) {
            if self.dock.is_repo_graph_visible(&repo_id, cx) {
                self.dock.remove_panel(existing_id, window, cx);
                cx.notify();
                return;
            }
            self.dock.select_panel(existing_id, window, cx);
            if let Some(rt) = self.active_runtime_mut() {
                rt.last_repo_id = Some(repo_id);
            }
            cx.notify();
            return;
        }
        self.open_repo_graph(repo_id, false, window, cx);
    }

    pub(super) fn toggle_global_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(active_id) = self.dock.resolve_active_panel(window, cx) {
            if self.dock.entry(active_id).is_some_and(PanelEntry::is_graph) {
                self.dock.remove_panel(active_id, window, cx);
                cx.notify();
                return;
            }
        }
        if let Some(rid) = self.resolve_context_repo_id(window, cx) {
            self.open_repo_graph(rid, false, window, cx);
        } else {
            let msg = match self.appearance.locale {
                UiLocale::ZhCn => "当前工作区未发现 Git 仓库",
                UiLocale::EnUs => "No Git repositories found in the active workspace",
            };
            self.show_toast(msg, window, cx);
        }
    }

    pub(super) fn open_document(
        &mut self,
        path: PathBuf,
        split_right: bool,
        force_edit: bool,
        jump_line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Fast path: check already-registered canonical path in-memory first
        if self.dock.panel_id_for_path(&path).is_some() {
            self.open_document_canonical(path, split_right, force_edit, jump_line, window, cx);
            return;
        }
        // Canonicalize off the UI thread so callers never stall on disk I/O
        cx.spawn_in(window, async move |this, cx| {
            let canonical = cx
                .background_executor()
                .spawn(async move { std::fs::canonicalize(&path).unwrap_or(path) })
                .await;
            let _ = this.update_in(cx, |wb, window, cx| {
                wb.open_document_canonical(
                    canonical,
                    split_right,
                    force_edit,
                    jump_line,
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    pub(super) fn open_document_canonical(
        &mut self,
        canonical: PathBuf,
        split_right: bool,
        force_edit: bool,
        jump_line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pid) = self.dock.panel_id_for_path(&canonical) {
            if split_right {
                let active_group = self
                    .dock
                    .resolve_active_panel(window, cx)
                    .and_then(|aid| self.dock.panel_group_info(aid, cx))
                    .map(|(nid, _, _)| nid);
                let doc_group = self.dock.panel_group_info(pid, cx).map(|(nid, _, _)| nid);
                if active_group.is_some() && active_group == doc_group {
                    self.dock.move_panel_to_other_split(pid, window, cx);
                }
            }
            self.dock.select_panel(pid, window, cx);
            if let Some(ln) = jump_line {
                if let Some(PanelEntry::Document { view, .. }) = self.dock.entry(pid) {
                    let view = view.clone();
                    view.update(cx, |doc, cx| doc.jump_to_line(ln, force_edit, window, cx));
                }
            }
            cx.notify();
            return;
        }

        let (view, title, subs) =
            self.build_document_entity(&canonical, force_edit, jump_line, window, cx);
        self.dock.insert_panel(
            PanelEntry::Document {
                canonical_path: canonical,
                title,
                view,
                _subs: subs,
            },
            split_right,
            window,
            cx,
        );
        self.sync_watcher_open_files();
        cx.notify();
    }

    pub(super) fn close_graph_by_repo(
        &mut self,
        repo_id: &RepoId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pid) = self.dock.panel_id_for_repo(repo_id) {
            self.dock.remove_panel(pid, window, cx);
            cx.notify();
        }
    }

    pub(super) fn close_document_unchecked(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pid) = self.dock.panel_id_for_path(path) {
            self.dock.remove_panel(pid, window, cx);
            self.sync_watcher_open_files();
            cx.notify();
        }
    }

    pub(super) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dock.group_count(cx) > 1 {
            self.dock.collapse_splits_into_single_group(window, cx);
            cx.notify();
            return;
        }

        // Open a second repo not yet open, or split the active tab right if >= 2 tabs exist
        let open_repos: HashSet<RepoId> = self
            .dock
            .entries()
            .filter_map(|(_, e)| e.graph_repo_id().cloned())
            .collect();
        let next_repo = self.active_runtime().and_then(|rt| {
            rt.discovery
                .repos
                .iter()
                .find(|r| !open_repos.contains(&r.id))
                .map(|r| r.id.clone())
        });
        if let Some(rid) = next_repo {
            self.open_repo_graph(rid, true, window, cx);
            return;
        }

        if let Some(active_id) = self.dock.resolve_active_panel(window, cx) {
            let groups = self.dock.all_tabs_groups(cx);
            if let Some((node_id, panels, _)) = groups
                .iter()
                .find(|(_, panels, _)| panels.contains(&active_id))
            {
                if panels.len() >= 2 {
                    self.dock
                        .split_existing_panel_right(*node_id, active_id, window, cx);
                    cx.notify();
                    return;
                }
            }
        }

        // Otherwise open a first non-open document in a right split if available
        let next_doc = self.active_runtime().and_then(|rt| {
            rt.file_index
                .iter()
                .find(|f| self.dock.panel_id_for_path(&f.path).is_none())
                .map(|f| f.path.clone())
        });
        if let Some(path) = next_doc {
            self.open_document(path, true, false, None, window, cx);
        }
    }
}
