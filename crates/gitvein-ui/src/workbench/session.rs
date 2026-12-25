//! Workspace loading, background watcher event dispatch, debounced file-index rebuild,
//! async `config.toml` hot-reload & persistence, and `state.json` session persistence.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use gitvein_config::{
    load_config, save_config, save_session_state, AppConfig, WindowBoundsState, WorkspaceConfig,
    WorkspaceSessionState,
};
use gitvein_search::{build_file_index, build_replace_regex, replace_in_files_within_roots};
use gitvein_workspace::{
    build_workspace_tree, discover_workspace_repos, tree::refresh_dir_node, RepoId, WatchSignal,
    WorkspaceWatcher,
};
use gpui::{App, Context, Window};
use tracing::warn;

use crate::i18n::UiLocale;

use super::dock_manager::{
    collect_persisted_doc_paths, legacy_tabs_to_layout, parse_dock_area_state, PanelEntry,
};
use super::file_tree::{flatten_tree_rows, merge_refreshed_tree_preserving_live_state};
use super::{WorkbenchWindow, WorkspaceRuntime};

impl WorkbenchWindow {
    /// Captures current workspace dock layout + window geometry into `self.session_state`.
    pub(super) fn snapshot_session_state(&mut self, window: &Window, cx: &App) {
        if !self.active_workspace_id.is_empty() {
            let last_repo = self
                .active_runtime()
                .and_then(|rt| rt.last_repo_id.as_ref().map(|r| r.0.clone()));
            let dock_state = self.dock.dump_state(cx);
            let dock_layout = serde_json::to_value(&dock_state).ok();
            let left_tabs = self.dock.persisted_tabs(cx);
            let split_open = self.dock.group_count(cx) > 1;

            let ws_state = WorkspaceSessionState {
                last_repo_id: last_repo,
                split_open,
                active_pane: "left".to_string(),
                left_tabs,
                left_active_tab: None,
                right_tabs: Vec::new(),
                right_active_tab: None,
                dock_layout,
            };
            self.session_state
                .workspace_states
                .insert(self.active_workspace_id.clone(), ws_state);
        }

        let wb_bounds = window.bounds();
        self.session_state.window_bounds = Some(WindowBoundsState {
            x: f32::from(wb_bounds.origin.x),
            y: f32::from(wb_bounds.origin.y),
            width: f32::from(wb_bounds.size.width),
            height: f32::from(wb_bounds.size.height),
            maximized: window.is_maximized(),
        });
        self.session_state.active_workspace_id = if self.active_workspace_id.is_empty() {
            None
        } else {
            Some(self.active_workspace_id.clone())
        };
        self.session_state.sidebar_open = self.sidebar_open;
    }

    /// Synchronously persists session state to disk (used right before window exit).
    pub(super) fn persist_current_workspace_session(&mut self, window: &Window, cx: &App) {
        self.snapshot_session_state(window, cx);
        if let Err(err) = save_session_state(&self.state_path, &self.session_state) {
            warn!("failed to save state.json: {err}");
        }
    }

    /// Asynchronously persists session state on `cx.background_executor()` (used on workspace switch).
    pub(super) fn persist_current_workspace_session_async(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.snapshot_session_state(window, cx);
        let state_path = self.state_path.clone();
        let snapshot = self.session_state.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(err) = save_session_state(&state_path, &snapshot) {
                    warn!("failed to save state.json: {err}");
                }
            })
            .detach();
    }

    /// Performs the actual workspace switch (callers must check dirty documents first).
    pub(super) fn perform_switch_workspace(
        &mut self,
        ws_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_workspace_id == ws_id {
            return;
        }
        self.persist_current_workspace_session_async(window, cx);
        self._index_debounce_task = None;
        self.active_workspace_id = ws_id.clone();
        self.dock.clear_all(window, cx);
        self.load_workspace(ws_id, true, window, cx);
        cx.notify();
    }

    pub(super) fn load_workspace(
        &mut self,
        ws_id: String,
        restore_tabs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_cfg) = self
            .config
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .cloned()
        else {
            return;
        };
        let gen = self.workspace_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let gen_counter = Arc::clone(&self.workspace_gen);
        let discovery_cfg = self.config.discovery.clone();
        let git_service = Arc::clone(&self.git_service);
        let debounce_ms = self.config.git.watch_debounce_ms;
        let saved_ws_state_for_bg = self.session_state.workspace_states.get(&ws_id).cloned();

        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let roots = ws_cfg.resolve_roots().unwrap_or_default();
                    let exclude_dirs = ws_cfg.effective_exclude_dirs(&discovery_cfg);
                    let max_depth = ws_cfg.effective_max_depth(&discovery_cfg);
                    let discovery = discover_workspace_repos(
                        &roots,
                        max_depth,
                        discovery_cfg.max_dirs,
                        discovery_cfg.follow_symlinks,
                        &exclude_dirs,
                    );
                    let file_tree = build_workspace_tree(&roots, &discovery.repos, &exclude_dirs);
                    let root_paths: Vec<PathBuf> = roots.iter().map(|r| r.path.clone()).collect();
                    let file_index = Arc::new(build_file_index(
                        &root_paths,
                        &discovery.repos,
                        &exclude_dirs,
                        50_000,
                    ));

                    // Validate & canonicalize persisted document paths off the UI thread
                    let mut valid_persisted_docs: HashMap<PathBuf, PathBuf> = HashMap::new();
                    if let Some(ws_st) = &saved_ws_state_for_bg {
                        for raw in collect_persisted_doc_paths(ws_st) {
                            if raw.is_file() {
                                let canon =
                                    std::fs::canonicalize(&raw).unwrap_or_else(|_| raw.clone());
                                valid_persisted_docs.insert(raw, canon);
                            }
                        }
                    }

                    // Concurrent repo summaries across all discovered repos
                    let mut summaries = HashMap::new();
                    std::thread::scope(|scope| {
                        let handles: Vec<_> = discovery
                            .repos
                            .iter()
                            .map(|repo| {
                                let svc = Arc::clone(&git_service);
                                let children = discovery.child_repo_roots(&repo.id);
                                let r = repo.clone();
                                scope.spawn(move || (r.id.clone(), svc.repo_summary(&r, &children)))
                            })
                            .collect();
                        for h in handles {
                            if let Ok((rid, Ok(sum))) = h.join() {
                                summaries.insert(rid, sum);
                            }
                        }
                    });

                    // Evict stale cached git engines for repos outside the newly active workspace
                    let active_repo_ids: HashSet<RepoId> =
                        discovery.repos.iter().map(|r| r.id.clone()).collect();
                    git_service.retain_repos(&active_repo_ids);

                    let watcher = WorkspaceWatcher::start(
                        &roots,
                        discovery.repos.clone(),
                        exclude_dirs.clone(),
                        debounce_ms,
                    )
                    .ok()
                    .map(Arc::new);

                    (
                        roots,
                        exclude_dirs,
                        discovery,
                        summaries,
                        file_tree,
                        file_index,
                        watcher,
                        valid_persisted_docs,
                    )
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let (
                roots,
                exclude_dirs,
                discovery,
                summaries,
                file_tree,
                file_index,
                watcher,
                valid_persisted_docs,
            ) = loaded;

            let _ = this.update_in(cx, |wb, window, cx| {
                let saved_ws_state = wb.session_state.workspace_states.get(&ws_id).cloned();
                let last_repo_id = saved_ws_state
                    .as_ref()
                    .and_then(|s| s.last_repo_id.as_ref())
                    .map(|id| RepoId(id.clone()))
                    .filter(|rid| discovery.repo_by_id(rid).is_some())
                    .or_else(|| discovery.repos.first().map(|r| r.id.clone()));

                let root_paths: Vec<PathBuf> = roots.iter().map(|r| r.path.clone()).collect();
                wb.search_view.update(cx, |sv, cx| {
                    sv.set_workspace_scope(
                        root_paths,
                        discovery.repos.clone(),
                        exclude_dirs.clone(),
                        window,
                        cx,
                    );
                });

                let visible_rows = flatten_tree_rows(&file_tree);
                wb.runtimes.insert(
                    ws_id.clone(),
                    WorkspaceRuntime {
                        roots,
                        exclude_dirs,
                        discovery,
                        repo_summaries: summaries,
                        file_tree,
                        visible_rows,
                        file_index,
                        last_repo_id,
                    },
                );

                wb.install_watcher(watcher, window, cx);

                if restore_tabs {
                    wb.restore_or_open_default_tabs(
                        saved_ws_state,
                        &valid_persisted_docs,
                        window,
                        cx,
                    );
                } else {
                    wb.sync_graph_tabs_repo_options(cx);
                }
                let queued_files = std::mem::take(&mut wb.pending_post_switch_files);
                for file_path in queued_files {
                    wb.open_document_canonical(file_path, false, false, None, window, cx);
                }
                wb.sync_watcher_open_files();
                wb.sync_command_palette_flags(window, cx);
                wb.sync_repo_overview_items(cx);
                wb.sync_settings_diagnostics(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Pre-warms dirty repo dots ONLY for inactive workspaces not already cached in `self.runtimes`.
    pub(super) fn preload_rail_dirty_dots(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let other_workspaces: Vec<WorkspaceConfig> = self
            .config
            .workspaces
            .iter()
            .filter(|w| w.id != self.active_workspace_id && !self.runtimes.contains_key(&w.id))
            .cloned()
            .collect();
        if other_workspaces.is_empty() {
            return;
        }
        let discovery_cfg = self.config.discovery.clone();
        let git_service = Arc::clone(&self.git_service);

        cx.spawn_in(window, async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    let mut out = Vec::new();
                    for ws in other_workspaces {
                        let roots = ws.resolve_roots().unwrap_or_default();
                        let excludes = ws.effective_exclude_dirs(&discovery_cfg);
                        let disc = discover_workspace_repos(
                            &roots,
                            ws.effective_max_depth(&discovery_cfg),
                            discovery_cfg.max_dirs,
                            discovery_cfg.follow_symlinks,
                            &excludes,
                        );
                        let mut summaries = HashMap::new();
                        for repo in &disc.repos {
                            let children = disc.child_repo_roots(&repo.id);
                            if let Ok(sum) = git_service.repo_summary(repo, &children) {
                                summaries.insert(repo.id.clone(), sum);
                            }
                        }
                        out.push((ws.id, roots, excludes, disc, summaries));
                    }
                    out
                })
                .await;

            let _ = this.update(cx, |wb, cx| {
                for (ws_id, roots, excludes, disc, summaries) in results {
                    wb.runtimes
                        .entry(ws_id)
                        .or_insert_with(|| WorkspaceRuntime {
                            roots,
                            exclude_dirs: excludes,
                            discovery: disc,
                            repo_summaries: summaries,
                            file_tree: Vec::new(),
                            visible_rows: Vec::new(),
                            file_index: Arc::new(Vec::new()),
                            last_repo_id: None,
                        });
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn install_watcher(
        &mut self,
        watcher: Option<Arc<WorkspaceWatcher>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._watcher_task = None;
        self.watcher_mode = watcher.as_ref().map(|w| w.mode);
        let receiver = watcher.as_ref().map(|w| w.receiver.clone());
        self.watcher = watcher;
        self.sync_settings_diagnostics(cx);

        let Some(rx) = receiver else {
            return;
        };

        self._watcher_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Ok(signal) = rx.recv().await {
                let updated = this.update_in(cx, |wb, window, cx| {
                    wb.handle_watch_signal(signal, window, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        }));
    }

    fn handle_watch_signal(
        &mut self,
        signal: WatchSignal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match signal {
            WatchSignal::GitMetaChanged { repo_ids } => {
                self.refresh_repo_summaries(repo_ids, true, window, cx);
            }
            WatchSignal::WorktreeChanged { repo_ids, .. } => {
                self.refresh_repo_summaries(repo_ids, true, window, cx);
            }
            WatchSignal::TreeChanged { parent_dirs } => {
                self.handle_tree_changed_async(parent_dirs, window, cx);
                self.schedule_file_index_refresh(window, cx);
            }
            WatchSignal::OpenFileModified { paths } => {
                // Pure in-memory canonical path comparison (zero `std::fs::canonicalize` on UI thread!)
                let matching_docs: Vec<_> = self
                    .dock
                    .entries()
                    .filter_map(|(_, entry)| match entry {
                        PanelEntry::Document {
                            canonical_path,
                            view,
                            ..
                        } if paths.iter().any(|p| p == canonical_path) => Some(view.clone()),
                        _ => None,
                    })
                    .collect();
                for view in matching_docs {
                    view.update(cx, |doc, cx| {
                        doc.handle_external_disk_change(window, cx);
                    });
                }
            }
        }
    }

    /// Runs `watcher.watch_new_subdirs(&parent_dirs)` and `refresh_dir_node` off the UI thread.
    fn handle_tree_changed_async(
        &mut self,
        parent_dirs: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rt) = self.active_runtime() else {
            return;
        };
        let ws_id = self.active_workspace_id.clone();
        let gen = self.workspace_gen.load(Ordering::Relaxed);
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

        cx.spawn_in(window, async move |this, cx| {
            let refreshed = cx
                .background_executor()
                .spawn(async move {
                    if let Some(w) = &watcher {
                        let _ = w.watch_new_subdirs(&parent_dirs);
                    }
                    let mut changed = false;
                    for dir in &parent_dirs {
                        if refresh_dir_node(
                            &mut tree_snapshot,
                            primary_root.as_deref(),
                            dir,
                            &repo_map,
                            &excl,
                        ) {
                            changed = true;
                        }
                    }
                    (changed, tree_snapshot)
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }
            let (changed, mut refreshed_tree) = refreshed;
            if !changed {
                return;
            }
            let _ = this.update(cx, |wb, cx| {
                if wb.active_workspace_id != ws_id {
                    return;
                }
                if let Some(rt) = wb.runtimes.get_mut(&ws_id) {
                    merge_refreshed_tree_preserving_live_state(&rt.file_tree, &mut refreshed_tree);
                    rt.file_tree = refreshed_tree;
                    rt.rebuild_visible_rows();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Debounces `refresh_active_file_index` by 2.5s so rapid edits/builds don't spam 50k-file scans.
    fn schedule_file_index_refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._index_debounce_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2500))
                .await;
            let _ = this.update_in(cx, |wb, window, cx| {
                wb.refresh_active_file_index(window, cx);
            });
        }));
    }

    pub(super) fn refresh_active_file_index(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rt) = self.active_runtime() else {
            return;
        };
        let ws_id = self.active_workspace_id.clone();
        let root_paths: Vec<PathBuf> = rt.roots.iter().map(|r| r.path.clone()).collect();
        let repos = rt.discovery.repos.clone();
        let excludes = rt.exclude_dirs.clone();
        let gen = self.index_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let gen_counter = Arc::clone(&self.index_gen);

        cx.spawn_in(window, async move |this, cx| {
            let file_index =
                cx.background_executor()
                    .spawn(async move {
                        Arc::new(build_file_index(&root_paths, &repos, &excludes, 50_000))
                    })
                    .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }
            let _ = this.update(cx, |wb, _| {
                if let Some(rt) = wb.runtimes.get_mut(&ws_id) {
                    rt.file_index = file_index;
                }
            });
        })
        .detach();
    }

    pub(super) fn refresh_repo_summaries(
        &mut self,
        repo_ids: Vec<RepoId>,
        reload_open_graphs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rt) = self.active_runtime() else {
            return;
        };
        let targets: Vec<_> = if repo_ids.is_empty() {
            rt.discovery.repos.clone()
        } else {
            rt.discovery
                .repos
                .iter()
                .filter(|r| repo_ids.contains(&r.id))
                .cloned()
                .collect()
        };
        if targets.is_empty() {
            return;
        }
        let children_map: Vec<_> = targets
            .into_iter()
            .map(|r| {
                let children = rt.discovery.child_repo_roots(&r.id);
                (r, children)
            })
            .collect();
        let git_service = Arc::clone(&self.git_service);
        let ws_id = self.active_workspace_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let summaries = cx
                .background_executor()
                .spawn(async move {
                    let mut out = Vec::new();
                    for (repo, children) in children_map {
                        if let Ok(sum) = git_service.repo_summary(&repo, &children) {
                            out.push((repo.id, sum));
                        }
                    }
                    out
                })
                .await;

            let _ = this.update_in(cx, |wb, window, cx| {
                let updated_ids: HashSet<RepoId> =
                    summaries.iter().map(|(id, _)| id.clone()).collect();
                if let Some(rt) = wb.runtimes.get_mut(&ws_id) {
                    for (rid, sum) in summaries {
                        rt.repo_summaries.insert(rid, sum);
                    }
                }
                wb.sync_graph_tabs_repo_options(cx);
                if reload_open_graphs {
                    let graphs: Vec<_> = wb
                        .dock
                        .entries()
                        .filter_map(|(_, entry)| match entry {
                            PanelEntry::GitGraph { repo_id, view, .. }
                                if updated_ids.contains(repo_id) =>
                            {
                                Some(view.clone())
                            }
                            _ => None,
                        })
                        .collect();
                    for gv in graphs {
                        gv.update(cx, |v, cx| v.reload_graph(window, cx));
                    }
                }
                wb.sync_repo_overview_items(cx);
                wb.sync_settings_diagnostics(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn restore_or_open_default_tabs(
        &mut self,
        saved: Option<WorkspaceSessionState>,
        valid_persisted_docs: &HashMap<PathBuf, PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut restored_any = false;

        if let Some(ws_state) = saved {
            let valid_repos: HashSet<RepoId> = self
                .active_runtime()
                .map(|rt| rt.discovery.repos.iter().map(|r| r.id.clone()).collect())
                .unwrap_or_default();

            let parsed_tree = ws_state
                .dock_layout
                .as_ref()
                .and_then(|val| {
                    parse_dock_area_state(
                        val,
                        |rid| valid_repos.contains(rid),
                        |p| valid_persisted_docs.contains_key(p),
                    )
                })
                .or_else(|| {
                    legacy_tabs_to_layout(
                        &ws_state,
                        |rid| valid_repos.contains(rid),
                        |p| valid_persisted_docs.contains_key(p),
                    )
                });

            if let Some(tree) = parsed_tree {
                restored_any =
                    self.install_restored_dock_layout(tree, valid_persisted_docs, window, cx);
            }
        }

        if !restored_any {
            let first_repo = self
                .active_runtime()
                .and_then(|rt| rt.discovery.repos.first().map(|r| r.id.clone()));
            if let Some(rid) = first_repo {
                self.open_repo_graph(rid, false, window, cx);
            } else {
                // Pure document workspace: open README.md or first file if present
                let first_doc = self.active_runtime().and_then(|rt| {
                    rt.file_index
                        .iter()
                        .find(|f| f.file_name.eq_ignore_ascii_case("README.md"))
                        .or_else(|| rt.file_index.first())
                        .map(|f| f.path.clone())
                });
                if let Some(path) = first_doc {
                    self.open_document(path, false, false, None, window, cx);
                }
            }
        }
    }

    pub(super) fn sync_watcher_open_files(&self) {
        if let Some(watcher) = &self.watcher {
            let paths = self.dock.open_document_paths();
            watcher.set_open_files_canonical(paths);
        }
    }

    pub(super) fn hot_reload_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config_path = self.config_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { load_config(&config_path) })
                .await;

            let _ = this.update_in(cx, |wb, window, cx| match res {
                Ok(mut new_cfg) => {
                    new_cfg.sanitize();
                    wb.apply_config_in_memory(new_cfg, true, None, window, cx);
                    if let Some(modal) = &wb.settings_modal {
                        let cfg = wb.config.clone();
                        let app = wb.appearance.clone();
                        modal.update(cx, |m, cx| m.sync_config(cfg, app, window, cx));
                    }
                    let msg = match wb.appearance.locale {
                        UiLocale::ZhCn => "config.toml 已热重载",
                        UiLocale::EnUs => "config.toml reloaded",
                    };
                    wb.show_toast(msg, window, cx);
                }
                Err(err) => {
                    let msg = match wb.appearance.locale {
                        UiLocale::ZhCn => format!("config.toml 解析失败: {err}"),
                        UiLocale::EnUs => format!("Failed to parse config.toml: {err}"),
                    };
                    wb.show_toast(msg, window, cx);
                }
            });
        })
        .detach();
    }

    /// Applies `new_cfg` in-memory immediately and persists `config.toml` asynchronously
    /// on `cx.background_executor()` (coalescing rapid edits in order).
    pub(super) fn apply_and_save_config(
        &mut self,
        mut new_cfg: AppConfig,
        reload_active_workspace: bool,
        activate_workspace_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        new_cfg.sanitize();
        self.enqueue_async_config_save(new_cfg.clone(), window, cx);
        self.apply_config_in_memory(
            new_cfg,
            reload_active_workspace,
            activate_workspace_id,
            window,
            cx,
        );
    }

    fn enqueue_async_config_save(
        &mut self,
        cfg: AppConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_config_save = Some(cfg);
        if self.config_save_in_flight {
            return;
        }
        self.kick_next_config_save(window, cx);
    }

    fn kick_next_config_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cfg_to_write) = self.pending_config_save.take() else {
            self.config_save_in_flight = false;
            return;
        };
        self.config_save_in_flight = true;
        let path = self.config_path.clone();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { save_config(&path, &cfg_to_write) })
                .await;

            let _ = this.update_in(cx, |wb, window, cx| {
                if let Err(err) = res {
                    warn!("failed to save config.toml: {err}");
                    let msg = match wb.appearance.locale {
                        UiLocale::ZhCn => format!("保存 config.toml 失败: {err}"),
                        UiLocale::EnUs => format!("Failed to save config.toml: {err}"),
                    };
                    wb.show_toast(msg, window, cx);
                }
                wb.kick_next_config_save(window, cx);
            });
        })
        .detach();
    }

    pub(super) fn apply_config_in_memory(
        &mut self,
        new_cfg: AppConfig,
        reload_active_workspace: bool,
        activate_workspace_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let diff_limit_changed =
            self.config.git.max_diff_file_bytes != new_cfg.git.max_diff_file_bytes;
        let page_size_changed = self.config.git.commit_page_size != new_cfg.git.commit_page_size;
        let workspaces_changed = self.config.workspaces != new_cfg.workspaces;

        self.config = new_cfg;
        let valid_ids: HashSet<String> = self
            .config
            .workspaces
            .iter()
            .map(|w| w.id.clone())
            .collect();
        self.runtimes.retain(|k, _| valid_ids.contains(k));

        // Hot-update max_diff_file_bytes atomically in-place without replacing `Arc<GitService>`
        if diff_limit_changed {
            self.git_service
                .set_max_diff_file_bytes(self.config.git.max_diff_file_bytes);
        }
        if diff_limit_changed || page_size_changed {
            let svc = Arc::clone(&self.git_service);
            let page_size = self.config.git.commit_page_size;
            let graphs: Vec<_> = self
                .dock
                .entries()
                .filter_map(|(_, entry)| match entry {
                    PanelEntry::GitGraph { view, .. } => Some(view.clone()),
                    _ => None,
                })
                .collect();
            for gv in graphs {
                gv.update(cx, |v, cx| {
                    v.update_git_preferences(Arc::clone(&svc), page_size, cx);
                });
            }
        }

        self.apply_appearance_everywhere(window, cx);

        if let Some(target_id) = activate_workspace_id {
            if valid_ids.contains(&target_id) {
                if self.active_workspace_id != target_id {
                    self.perform_switch_workspace(target_id, window, cx);
                } else {
                    self.load_workspace(target_id, false, window, cx);
                }
                if workspaces_changed {
                    self.preload_rail_dirty_dots(window, cx);
                }
                return;
            }
        }

        if !valid_ids.contains(&self.active_workspace_id) {
            if let Some(first) = self.config.workspaces.first() {
                let next_id = first.id.clone();
                self.active_workspace_id = next_id.clone();
                self.dock.clear_all(window, cx);
                self.load_workspace(next_id, true, window, cx);
            } else {
                self.active_workspace_id.clear();
                self.dock.clear_all(window, cx);
                self.watcher = None;
                self.watcher_mode = None;
                self._watcher_task = None;
                self._index_debounce_task = None;
                let git_service = Arc::clone(&self.git_service);
                cx.background_executor()
                    .spawn(async move {
                        git_service.retain_repos(&HashSet::new());
                    })
                    .detach();
            }
        } else if reload_active_workspace && !self.active_workspace_id.is_empty() {
            let active_id = self.active_workspace_id.clone();
            self.load_workspace(active_id, false, window, cx);
        }

        // Only preload dirty dots when workspace definitions actually changed (never on theme/scale/font/locale changes!)
        if workspaces_changed {
            self.preload_rail_dirty_dots(window, cx);
        }
        cx.notify();
    }

    pub(super) fn handle_workspace_replace_all(
        &mut self,
        query: gitvein_search::ContentSearchQuery,
        replacement: String,
        target_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let re = match build_replace_regex(&query) {
            Ok(r) => r,
            Err(err) => {
                let msg = match self.appearance.locale {
                    UiLocale::ZhCn => format!("替换正则错误: {err}"),
                    UiLocale::EnUs => format!("Invalid replace regex: {err}"),
                };
                self.show_toast(msg, window, cx);
                return;
            }
        };

        let allowed_roots: Vec<PathBuf> = self
            .active_runtime()
            .map(|rt| rt.roots.iter().map(|r| r.path.clone()).collect())
            .unwrap_or_default();

        // 1. Update open dirty documents in-memory (preserving Undo; zero fs::canonicalize on UI thread)
        let mut open_dirty_paths = HashSet::new();
        let mut in_mem_count = 0usize;
        let mut in_mem_files = 0usize;
        let open_docs: Vec<_> = self
            .dock
            .entries()
            .filter_map(|(_, entry)| match entry {
                PanelEntry::Document {
                    canonical_path,
                    view,
                    ..
                } => Some((canonical_path.clone(), view.clone())),
                _ => None,
            })
            .collect();

        for (canon, view) in open_docs {
            if view.read(cx).is_dirty() {
                open_dirty_paths.insert(canon);
                let n = view.update(cx, |doc, cx| {
                    doc.apply_in_memory_replace(&re, &replacement, query.use_regex, window, cx)
                });
                if n > 0 {
                    in_mem_count += n;
                    in_mem_files += 1;
                }
            }
        }

        // 2. Replace non-dirty disk files safely within workspace roots in background
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    replace_in_files_within_roots(
                        &target_paths,
                        &allowed_roots,
                        &open_dirty_paths,
                        &query,
                        &replacement,
                    )
                })
                .await;

            let _ = this.update_in(cx, |wb, window, cx| {
                match res {
                    Ok(summary) => {
                        // Immediately refresh open clean DocumentViews modified on disk
                        let modified_set: HashSet<&Path> = summary
                            .modified_paths
                            .iter()
                            .map(PathBuf::as_path)
                            .collect();
                        let clean_views_to_reload: Vec<_> = wb
                            .dock
                            .entries()
                            .filter_map(|(_, entry)| match entry {
                                PanelEntry::Document {
                                    canonical_path,
                                    view,
                                    ..
                                } if modified_set.contains(canonical_path.as_path())
                                    && !view.read(cx).is_dirty() =>
                                {
                                    Some(view.clone())
                                }
                                _ => None,
                            })
                            .collect();
                        for view in clean_views_to_reload {
                            view.update(cx, |doc, cx| doc.reload_if_clean(window, cx));
                        }

                        let total_files = summary.files_modified + in_mem_files;
                        let total_rep = summary.replacements + in_mem_count;
                        let failed = summary.failed_files.len();
                        let toast = match wb.appearance.locale {
                            UiLocale::ZhCn => {
                                if failed > 0 {
                                    format!(
                                        "已完成替换：{total_files} 个文件（{total_rep} 处），{failed} 个文件跳过/失败"
                                    )
                                } else {
                                    format!("已完成全局替换：{total_files} 个文件，共 {total_rep} 处")
                                }
                            }
                            UiLocale::EnUs => {
                                if failed > 0 {
                                    format!(
                                        "Replaced {total_rep} occurrences across {total_files} files ({failed} skipped/failed)"
                                    )
                                } else {
                                    format!(
                                        "Replaced {total_rep} occurrences across {total_files} files"
                                    )
                                }
                            }
                        };
                        wb.show_toast(toast, window, cx);
                        wb.search_view
                            .update(cx, |sv, cx| sv.trigger_search(window, cx));
                    }
                    Err(err) => {
                        let msg = match wb.appearance.locale {
                            UiLocale::ZhCn => format!("替换失败: {err}"),
                            UiLocale::EnUs => format!("Replace failed: {err}"),
                        };
                        wb.show_toast(msg, window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
