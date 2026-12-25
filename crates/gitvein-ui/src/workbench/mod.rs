//! Root `WorkbenchWindow` coordinator orchestrating Workspace Rail, Virtualized File Tree,
//! Content Search, `gpui_component::dock::DockArea` + `DockSkin` center panes,
//! Dirty-Save Confirmation Dialog, Quick Open, Settings, Watcher & Session State.

mod actions;
mod context_menus;
mod dock_manager;
mod file_tree;
pub mod fs_dialog;
mod fs_ops;
mod overlays;
mod repo_overview;
mod save_prompt;
mod session;
mod statusbar;
mod titlebar;
mod workspace_rail;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use gitvein_config::{AppConfig, AppSessionState, ResolvedRoot, ThemeMode, WorkspaceConfig};
use gitvein_git::{GitService, RepoSummary};
use gitvein_search::IndexedFile;
use gitvein_workspace::{
    resolve_repo_for_path, FileTreeNode, RepoId, WatchMode, WorkspaceDiscovery, WorkspaceWatcher,
};
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, App, AppContext as _, Axis, Context, Entity,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseMoveEvent,
    ParentElement as _, Render, Styled, Subscription, Task, UniformListScrollHandle, Window,
};
use gpui_component::dock::{panel_handle, DockEvent, DockLayout, PanelId};
use gpui_component::{h_resizable, resizable_panel};
use tracing::info;

use crate::context_menu::{plan_tab_batch_close, ContextMenuHost, ContextMenuOwner, TabCloseScope};
use crate::editor::{
    DocumentCloseRequest, DocumentContextMenuRequest, DocumentEvent,
    DocumentOpenFileHistoryRequest, DocumentOpenWorkspaceFileRequest, DocumentSaveResult,
    DocumentTabContextMenuRequest, DocumentToastRequest, DocumentView,
};
use crate::git_graph::{
    GitGraphCloseRequest, GitGraphContextMenuRequest, GitGraphEvent, GitGraphOpenFileAtLineRequest,
    GitGraphOpenInOtherSplitRequest, GitGraphOpenRevisionFileRequest,
    GitGraphTabContextMenuRequest, GitGraphToastRequest, GitGraphView, RepoOption,
};
use crate::i18n::{strings, UiLocale};
use crate::linux_window::WindowFrame;
use crate::search::{
    CommandPaletteModal, ContentSearchEvent, ContentSearchView, QuickOpenModal,
    SearchContextMenuRequest, SearchOpenFileHistoryRequest, SearchOpenInOtherSplitRequest,
    SearchToastRequest,
};
use crate::settings::SettingsModal;
use crate::theme::{apply_appearance, AppearanceSettings, GitVeinColors};

use dock_manager::{DockManager, PanelEntry};
use file_tree::{flatten_tree_rows, relative_path_slash, FlatTreeRow};
use fs_dialog::FsDialogView;

pub use dock_manager::{
    collect_persisted_doc_paths, legacy_tabs_to_layout, parse_dock_area_state,
    strip_non_persisted_panel_states, PanelKey, PanelRegistryIndex, RestoredLayoutNode,
    RestoredPanelSpec, RevisionSnapshotKey,
};
pub use repo_overview::{
    compute_repo_overview_counts, filter_and_sort_repos, format_repo_relative_path,
    RepoOverviewCounts, RepoOverviewEvent, RepoOverviewFilter, RepoOverviewItem, RepoOverviewModal,
};
pub use save_prompt::{DirtyDocSummary, PendingDirtyAction, SaveProgressOutcome, SavePromptState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarMode {
    Files,
    ContentSearch,
}

#[derive(Default)]
struct WorkspaceRuntime {
    roots: Vec<ResolvedRoot>,
    exclude_dirs: Vec<String>,
    discovery: WorkspaceDiscovery,
    repo_summaries: HashMap<RepoId, RepoSummary>,
    file_tree: Vec<FileTreeNode>,
    visible_rows: Vec<FlatTreeRow>,
    file_index: Arc<Vec<IndexedFile>>,
    last_repo_id: Option<RepoId>,
}

impl WorkspaceRuntime {
    fn rebuild_visible_rows(&mut self) {
        self.visible_rows = flatten_tree_rows(&self.file_tree);
    }
}

pub struct WorkbenchWindow {
    config_path: PathBuf,
    canonical_config_path: PathBuf,
    config_is_symlink: bool,
    state_path: PathBuf,
    config: AppConfig,
    session_state: AppSessionState,
    appearance: AppearanceSettings,
    colors: GitVeinColors,

    active_workspace_id: String,
    runtimes: HashMap<String, WorkspaceRuntime>,
    git_service: Arc<GitService>,

    sidebar_open: bool,
    sidebar_mode: SidebarMode,
    dock: DockManager,

    search_view: Entity<ContentSearchView>,
    quick_open: Option<Entity<QuickOpenModal>>,
    _quick_open_sub: Option<Subscription>,
    command_palette: Option<Entity<CommandPaletteModal>>,
    _command_palette_sub: Option<Subscription>,
    repo_overview: Option<Entity<RepoOverviewModal>>,
    _repo_overview_sub: Option<Subscription>,
    settings_modal: Option<Entity<SettingsModal>>,
    _settings_subs: Vec<Subscription>,
    fs_dialog: Option<Entity<FsDialogView>>,
    _fs_dialog_sub: Option<Subscription>,
    context_menu: ContextMenuHost,

    save_prompt: Option<SavePromptState>,
    pending_batch_close: Option<Vec<PanelId>>,
    pending_config_change: Option<(AppConfig, bool, Option<String>)>,
    pending_post_switch_files: Vec<PathBuf>,
    force_close_window: bool,

    pending_config_save: Option<AppConfig>,
    config_save_in_flight: bool,

    watcher: Option<Arc<WorkspaceWatcher>>,
    watcher_mode: Option<WatchMode>,
    _watcher_task: Option<Task<()>>,
    _index_debounce_task: Option<Task<()>>,

    toast_message: Option<String>,
    _toast_task: Option<Task<()>>,

    workspace_gen: Arc<AtomicU64>,
    index_gen: Arc<AtomicU64>,
    tree_scroll: UniformListScrollHandle,
    window_frame: WindowFrame,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for WorkbenchWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ContextMenuOwner for WorkbenchWindow {
    fn context_menu_host_mut(&mut self) -> &mut ContextMenuHost {
        &mut self.context_menu
    }

    fn on_context_menu_dismissed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.sync_context_highlights(cx);
    }
}

impl WorkbenchWindow {
    pub fn new(
        config_path: PathBuf,
        state_path: PathBuf,
        mut config: AppConfig,
        session_state: AppSessionState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        config.sanitize();
        let canonical_config_path =
            std::fs::canonicalize(&config_path).unwrap_or_else(|_| config_path.clone());
        let appearance = apply_appearance(&config.ui, Some(window), cx);
        let colors = appearance.colors;
        let git_service = Arc::new(GitService::new(config.git.max_diff_file_bytes));

        let active_workspace_id = session_state
            .active_workspace_id
            .clone()
            .filter(|id| config.workspaces.iter().any(|w| &w.id == id))
            .or_else(|| config.workspaces.first().map(|w| w.id.clone()))
            .unwrap_or_default();

        let dock = DockManager::new(window, cx);
        let dock_area = dock.dock_area().clone();
        let dock_sub =
            cx.subscribe_in(&dock_area, window, |this, _, ev: &DockEvent, window, cx| {
                if matches!(ev, DockEvent::LayoutChanged) {
                    this.on_dock_layout_changed(window, cx);
                }
            });

        let search_view = cx.new(|cx| {
            ContentSearchView::new(
                Vec::new(),
                Vec::new(),
                Vec::new(),
                appearance.clone(),
                window,
                cx,
            )
        });
        let search_sub =
            cx.subscribe_in(&search_view, window, |this, _, ev, window, cx| match ev {
                ContentSearchEvent::BackToFiles => {
                    this.sidebar_mode = SidebarMode::Files;
                    cx.notify();
                }
                ContentSearchEvent::OpenMatch {
                    path,
                    line_number,
                    split_right,
                } => {
                    this.open_document(
                        path.clone(),
                        *split_right,
                        true,
                        Some(*line_number),
                        window,
                        cx,
                    );
                }
                ContentSearchEvent::ReplaceAll {
                    query,
                    replacement,
                    target_paths,
                } => {
                    this.handle_workspace_replace_all(
                        query.clone(),
                        replacement.clone(),
                        target_paths.clone(),
                        window,
                        cx,
                    );
                }
            });

        let search_ctx_menu_sub = cx.subscribe_in(
            &search_view,
            window,
            |this, _, req: &SearchContextMenuRequest, window, cx| {
                let builder = req.builder.clone();
                this.open_context_menu(
                    req.position,
                    req.target.clone(),
                    move |menu, window, cx| builder(menu, window, cx),
                    window,
                    cx,
                );
            },
        );
        let search_split_sub = cx.subscribe_in(
            &search_view,
            window,
            |this, _, req: &SearchOpenInOtherSplitRequest, window, cx| {
                this.open_document(req.path.clone(), true, true, req.line, window, cx);
            },
        );
        let search_history_sub = cx.subscribe_in(
            &search_view,
            window,
            |this, _, req: &SearchOpenFileHistoryRequest, window, cx| {
                let resolved = this.active_runtime().and_then(|rt| {
                    let rid = resolve_repo_for_path(&rt.discovery.repos, &req.path)?;
                    let repo = rt.discovery.repo_by_id(&rid)?;
                    let rel = relative_path_slash(&repo.root_path, &req.path);
                    Some((rid, rel))
                });
                if let Some((rid, rel_path)) = resolved {
                    this.open_file_git_history(rid, rel_path, window, cx);
                }
            },
        );
        let search_toast_sub = cx.subscribe_in(
            &search_view,
            window,
            |this, _, req: &SearchToastRequest, window, cx| {
                this.show_toast(req.0.clone(), window, cx);
            },
        );

        let appearance_sub = cx.observe_window_appearance(window, |this, window, cx| {
            if this.config.ui.theme == ThemeMode::System {
                this.apply_appearance_everywhere(window, cx);
            }
        });

        let sidebar_open = session_state.sidebar_open;
        let config_path_for_symlink = config_path.clone();
        let mut wb = Self {
            config_path,
            canonical_config_path,
            config_is_symlink: false,
            state_path,
            config,
            session_state,
            appearance,
            colors,
            active_workspace_id: active_workspace_id.clone(),
            runtimes: HashMap::new(),
            git_service,
            sidebar_open,
            sidebar_mode: SidebarMode::Files,
            dock,
            search_view,
            quick_open: None,
            _quick_open_sub: None,
            command_palette: None,
            _command_palette_sub: None,
            repo_overview: None,
            _repo_overview_sub: None,
            settings_modal: None,
            _settings_subs: Vec::new(),
            fs_dialog: None,
            _fs_dialog_sub: None,
            context_menu: ContextMenuHost::new(),
            save_prompt: None,
            pending_batch_close: None,
            pending_config_change: None,
            pending_post_switch_files: Vec::new(),
            force_close_window: false,
            pending_config_save: None,
            config_save_in_flight: false,
            watcher: None,
            watcher_mode: None,
            _watcher_task: None,
            _index_debounce_task: None,
            toast_message: None,
            _toast_task: None,
            workspace_gen: Arc::new(AtomicU64::new(0)),
            index_gen: Arc::new(AtomicU64::new(0)),
            tree_scroll: UniformListScrollHandle::new(),
            window_frame: WindowFrame::default(),
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![
                dock_sub,
                search_sub,
                search_ctx_menu_sub,
                search_split_sub,
                search_history_sub,
                search_toast_sub,
                appearance_sub,
            ],
        };

        // Detect config.toml symlink status off the UI thread for live diagnostics telemetry.
        cx.spawn_in(window, async move |this, cx| {
            let is_symlink = cx
                .background_executor()
                .spawn(async move {
                    std::fs::symlink_metadata(&config_path_for_symlink)
                        .ok()
                        .is_some_and(|m| m.file_type().is_symlink())
                })
                .await;
            let _ = this.update(cx, |wb, cx| {
                wb.config_is_symlink = is_symlink;
                wb.sync_settings_diagnostics(cx);
            });
        })
        .detach();

        // Ensure global shortcuts work immediately on startup.
        window.focus(&wb.focus_handle, cx);

        if !active_workspace_id.is_empty() {
            wb.load_workspace(active_workspace_id, true, window, cx);
        }
        wb.preload_rail_dirty_dots(window, cx);
        wb
    }

    pub(super) fn active_ws_config(&self) -> Option<&WorkspaceConfig> {
        self.config
            .workspaces
            .iter()
            .find(|w| w.id == self.active_workspace_id)
    }

    fn active_runtime(&self) -> Option<&WorkspaceRuntime> {
        self.runtimes.get(&self.active_workspace_id)
    }

    fn active_runtime_mut(&mut self) -> Option<&mut WorkspaceRuntime> {
        self.runtimes.get_mut(&self.active_workspace_id)
    }

    fn on_dock_layout_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.dock.sync_after_layout_change(window, cx);
        self.sync_watcher_open_files();
        self.sync_command_palette_flags(window, cx);
        self.sync_repo_overview_items(cx);
        cx.notify();
    }

    fn repo_options(&self) -> Vec<RepoOption> {
        let Some(rt) = self.active_runtime() else {
            return Vec::new();
        };
        rt.discovery
            .repos
            .iter()
            .map(|repo| RepoOption {
                repo: repo.clone(),
                summary: rt.repo_summaries.get(&repo.id).cloned(),
            })
            .collect()
    }

    pub(super) fn sync_graph_tabs_repo_options(&self, cx: &mut Context<Self>) {
        let opts = self.repo_options();
        let views: Vec<_> = self
            .dock
            .entries()
            .filter_map(|(_, entry)| match entry {
                PanelEntry::GitGraph { view, .. } => Some(view.clone()),
                _ => None,
            })
            .collect();
        for view in views {
            view.update(cx, |gv, cx| gv.update_available_repos(opts.clone(), cx));
        }
    }

    fn resolve_context_repo_id(&self, window: &Window, cx: &App) -> Option<RepoId> {
        if let Some(entry) = self.dock.active_entry(window, cx) {
            match entry {
                PanelEntry::GitGraph { repo_id, .. } => return Some(repo_id.clone()),
                PanelEntry::Document { view, .. } | PanelEntry::RevisionSnapshot { view, .. } => {
                    if let Some(rid) = view.read(cx).repo_id() {
                        if self
                            .active_runtime()
                            .and_then(|rt| rt.discovery.repo_by_id(rid))
                            .is_some()
                        {
                            return Some(rid.clone());
                        }
                    }
                }
            }
        }
        let rt = self.active_runtime()?;
        rt.last_repo_id
            .clone()
            .or_else(|| rt.discovery.repos.first().map(|r| r.id.clone()))
    }

    /* ---------- Panel Creation & Dock Layout Restore ---------- */

    fn build_graph_entity(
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
                toast_sub,
            ],
        ))
    }

    fn build_document_entity(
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
                let rid = resolve_repo_for_path(&rt.discovery.repos, canonical);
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
        repo: gitvein_workspace::DiscoveredRepo,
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

    fn install_restored_dock_layout(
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

    /// Resolves incoming CLI / single-instance IPC target paths (directories, `.code-workspace`,
    /// or individual files) off the UI thread, switches to a matching or ephemeral workspace
    /// (respecting dirty-save prompts), and opens any requested file(s) in `DockManager`.
    pub fn open_external_targets(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let workspaces_snapshot = self.config.workspaces.clone();
        let active_ws_id = self.active_workspace_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let plan = cx
                .background_executor()
                .spawn(async move {
                    let targets = resolve_and_classify_external_targets(&paths);
                    let candidates = resolve_workspace_match_candidates(&workspaces_snapshot);
                    plan_external_targets(&targets, &candidates, &active_ws_id)
                })
                .await;

            let Some(plan) = plan else {
                return;
            };

            let _ = this.update_in(cx, |wb, window, cx| {
                wb.apply_external_target_plan(plan, window, cx);
            });
        })
        .detach();
    }

    fn apply_external_target_plan(
        &mut self,
        plan: ExternalTargetPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_ws_id =
            match plan.workspace {
                ExternalWorkspaceResolution::KeepActive => self.active_workspace_id.clone(),
                ExternalWorkspaceResolution::SwitchExisting(id) => id,
                ExternalWorkspaceResolution::AddEphemeral(ws_cfg) => {
                    // Re-check deduplication against live workspaces in case two IPC requests raced.
                    if let Some(existing) = self.config.workspaces.iter().find(|w| {
                        w.roots == ws_cfg.roots && w.code_workspace == ws_cfg.code_workspace
                    }) {
                        existing.id.clone()
                    } else {
                        let existing_ids: HashSet<String> = self
                            .config
                            .workspaces
                            .iter()
                            .map(|w| w.id.clone())
                            .collect();
                        let mut cfg = ws_cfg;
                        if existing_ids.contains(&cfg.id) {
                            cfg.id = format!(
                                "cli-{}",
                                WorkspaceConfig::unique_id(&cfg.name, &existing_ids)
                            );
                        }
                        let id = cfg.id.clone();
                        // Ephemeral only — never written to config.toml
                        self.config.workspaces.insert(0, cfg);
                        id
                    }
                }
            };

        if target_ws_id == self.active_workspace_id {
            if self.active_runtime().is_some() {
                for file in plan.files_to_open {
                    self.open_document_canonical(file, false, false, None, window, cx);
                }
            } else {
                // Workspace is still loading asynchronously (e.g. cold start); queue files.
                self.pending_post_switch_files.extend(plan.files_to_open);
            }
            cx.notify();
            return;
        }

        self.pending_post_switch_files = plan.files_to_open;
        self.request_switch_workspace(target_ws_id, window, cx);
    }

    fn close_graph_by_repo(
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

    fn close_document_unchecked(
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

    /* ---------- Dirty-Save Confirmation Guards ---------- */

    fn request_close_document_by_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirty_doc = self
            .dock
            .panel_id_for_path(&path)
            .and_then(|pid| self.dock.entry(pid))
            .and_then(|entry| match entry {
                PanelEntry::Document {
                    canonical_path,
                    title,
                    view,
                    ..
                } if view.read(cx).is_dirty() => Some(DirtyDocSummary {
                    path: canonical_path.clone(),
                    title: title.clone(),
                }),
                _ => None,
            });

        if let Some(summary) = dirty_doc {
            self.dismiss_context_menu(window, cx);
            self.pending_batch_close = None;
            self.save_prompt = SavePromptState::new(
                PendingDirtyAction::CloseDocument {
                    path: summary.path.clone(),
                },
                vec![summary],
            );
            cx.notify();
        } else {
            self.close_document_unchecked(&path, window, cx);
        }
    }

    pub(super) fn request_batch_close_tabs(
        &mut self,
        anchor: PanelId,
        scope: TabCloseScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = self.dock.tab_items_in_group_containing(anchor, cx);
        let plan = plan_tab_batch_close(&items, &anchor, scope);
        if plan.is_empty() {
            return;
        }

        if !plan.has_dirty() {
            for pid in plan.targets {
                self.dock.remove_panel(pid, window, cx);
            }
            self.sync_watcher_open_files();
            cx.notify();
            return;
        }

        let dirty_summaries: Vec<DirtyDocSummary> = plan
            .dirty_targets
            .iter()
            .filter_map(|pid| match self.dock.entry(*pid) {
                Some(PanelEntry::Document {
                    canonical_path,
                    title,
                    ..
                }) => Some(DirtyDocSummary {
                    path: canonical_path.clone(),
                    title: title.clone(),
                }),
                _ => None,
            })
            .collect();

        if let Some(first_dirty) = dirty_summaries.first() {
            self.dismiss_context_menu(window, cx);
            self.pending_batch_close = Some(plan.targets);
            self.save_prompt = SavePromptState::new(
                PendingDirtyAction::CloseDocument {
                    path: first_dirty.path.clone(),
                },
                dirty_summaries,
            );
            cx.notify();
        } else {
            for pid in plan.targets {
                self.dock.remove_panel(pid, window, cx);
            }
            self.sync_watcher_open_files();
            cx.notify();
        }
    }

    pub(super) fn request_close_panel_by_id(
        &mut self,
        pid: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.dock.entry(pid) else {
            return;
        };
        match entry {
            PanelEntry::GitGraph { .. } | PanelEntry::RevisionSnapshot { .. } => {
                self.dock.remove_panel(pid, window, cx);
                cx.notify();
            }
            PanelEntry::Document { canonical_path, .. } => {
                let path = canonical_path.clone();
                self.request_close_document_by_path(path, window, cx);
            }
        }
    }

    fn request_close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active_id) = self.dock.resolve_active_panel(window, cx) else {
            return;
        };
        self.request_close_panel_by_id(active_id, window, cx);
    }

    pub(super) fn request_switch_workspace(
        &mut self,
        ws_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_context_menu(window, cx);
        if self.active_workspace_id == ws_id {
            return;
        }
        let dirty_docs = self.dock.dirty_documents(cx);
        if let Some(prompt) = SavePromptState::new(
            PendingDirtyAction::SwitchWorkspace {
                workspace_id: ws_id.clone(),
            },
            dirty_docs,
        ) {
            self.pending_batch_close = None;
            self.save_prompt = Some(prompt);
            cx.notify();
        } else {
            self.perform_switch_workspace(ws_id, window, cx);
        }
    }

    /// Guard called by `on_window_should_close` (macOS/Linux/Windows) and CSD close button.
    /// Returns `true` to allow immediate close (after persisting session state), or `false`
    /// to veto close and display the dirty-save confirmation dialog.
    pub(super) fn request_close_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.dismiss_context_menu(window, cx);
        if self.force_close_window {
            self.persist_current_workspace_session(window, cx);
            return true;
        }
        let dirty_docs = self.dock.dirty_documents(cx);
        if let Some(prompt) = SavePromptState::new(PendingDirtyAction::CloseWindow, dirty_docs) {
            self.settings_modal = None;
            self._settings_subs.clear();
            self.quick_open = None;
            self._quick_open_sub = None;
            self.command_palette = None;
            self._command_palette_sub = None;
            self.repo_overview = None;
            self._repo_overview_sub = None;
            self.fs_dialog = None;
            self._fs_dialog_sub = None;
            self.pending_batch_close = None;
            self.save_prompt = Some(prompt);
            cx.notify();
            false
        } else {
            self.persist_current_workspace_session(window, cx);
            true
        }
    }

    fn request_apply_config_from_settings(
        &mut self,
        new_cfg: AppConfig,
        reload_active_workspace: bool,
        activate_workspace_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leaving_active_ws = {
            let new_ids: HashSet<&str> = new_cfg.workspaces.iter().map(|w| w.id.as_str()).collect();
            let active_removed = !self.active_workspace_id.is_empty()
                && !new_ids.contains(self.active_workspace_id.as_str());
            let switching_to_other = activate_workspace_id
                .as_deref()
                .is_some_and(|id| id != self.active_workspace_id);
            active_removed || switching_to_other
        };

        if leaving_active_ws {
            self.dismiss_context_menu(window, cx);
            let dirty_docs = self.dock.dirty_documents(cx);
            if let Some(prompt) =
                SavePromptState::new(PendingDirtyAction::ApplyPendingConfig, dirty_docs)
            {
                self.pending_config_change =
                    Some((new_cfg, reload_active_workspace, activate_workspace_id));
                self.settings_modal = None;
                self._settings_subs.clear();
                self.pending_batch_close = None;
                self.save_prompt = Some(prompt);
                cx.notify();
                return;
            }
        }

        self.apply_and_save_config(
            new_cfg,
            reload_active_workspace,
            activate_workspace_id,
            window,
            cx,
        );
    }

    pub(super) fn cancel_save_prompt(&mut self, cx: &mut Context<Self>) {
        self.save_prompt = None;
        self.pending_batch_close = None;
        self.pending_config_change = None;
        self.pending_post_switch_files.clear();
        cx.notify();
    }

    pub(super) fn confirm_save_prompt_discard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.save_prompt.take() else {
            return;
        };
        self.execute_pending_dirty_action(prompt.action, window, cx);
    }

    pub(super) fn confirm_save_prompt_save_all(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths_to_save = match self.save_prompt.as_mut() {
            Some(prompt) => prompt.begin_save_all(),
            None => return,
        };
        if paths_to_save.is_empty() {
            return;
        }
        cx.notify();

        for path in paths_to_save {
            let doc_view = self
                .dock
                .panel_id_for_path(&path)
                .and_then(|pid| self.dock.entry(pid))
                .and_then(|entry| match entry {
                    PanelEntry::Document { view, .. } => Some(view.clone()),
                    _ => None,
                });
            if let Some(view) = doc_view {
                view.update(cx, |doc, cx| doc.save_with_result(window, cx));
            } else {
                // Document was closed in the meantime; treat as failure to be safe
                self.handle_document_save_result(path, false, window, cx);
                return;
            }
        }
    }

    fn handle_document_save_result(
        &mut self,
        path: PathBuf,
        ok: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = match self.save_prompt.as_mut() {
            Some(prompt) => prompt.record_save_result(&path, ok),
            None => return,
        };
        match outcome {
            SaveProgressOutcome::InProgress => {
                cx.notify();
            }
            SaveProgressOutcome::AllSaved(action) => {
                self.save_prompt = None;
                self.execute_pending_dirty_action(action, window, cx);
            }
            SaveProgressOutcome::Failed { failed_path } => {
                self.save_prompt = None;
                self.pending_batch_close = None;
                self.pending_config_change = None;
                let file_name = failed_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| failed_path.display().to_string());
                let msg = match self.appearance.locale {
                    UiLocale::ZhCn => format!("保存 {file_name} 失败，已取消操作"),
                    UiLocale::EnUs => format!("Failed to save {file_name}; action cancelled"),
                };
                self.show_toast(msg, window, cx);
            }
        }
    }

    fn execute_pending_dirty_action(
        &mut self,
        action: PendingDirtyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PendingDirtyAction::CloseDocument { path } => {
                if let Some(batch) = self.pending_batch_close.take() {
                    for pid in batch {
                        self.dock.remove_panel(pid, window, cx);
                    }
                    self.sync_watcher_open_files();
                    cx.notify();
                } else {
                    self.close_document_unchecked(&path, window, cx);
                }
            }
            PendingDirtyAction::SwitchWorkspace { workspace_id } => {
                self.dismiss_context_menu(window, cx);
                self.perform_switch_workspace(workspace_id, window, cx);
            }
            PendingDirtyAction::CloseWindow => {
                self.force_close_window = true;
                self.persist_current_workspace_session(window, cx);
                window.remove_window();
            }
            PendingDirtyAction::ApplyPendingConfig => {
                self.dismiss_context_menu(window, cx);
                if let Some((cfg, reload, activate)) = self.pending_config_change.take() {
                    self.apply_and_save_config(cfg, reload, activate, window, cx);
                }
            }
        }
    }

    /* ---------- Appearance, Modals & Global Actions ---------- */
}

impl Render for WorkbenchWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window_frame.update(window, cx);
        self.dock.sync_active_from_focus(window, cx);

        let c = self.colors;
        let sidebar_width = px(self
            .session_state
            .sidebar_width
            .unwrap_or(self.config.ui.sidebar_width)
            .clamp(200.0, 520.0));
        let dock_is_empty = self.dock.is_empty(cx);

        let center_dock = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(c.background))
            .child(self.dock.dock_area().clone())
            .when(dock_is_empty, |this| {
                this.child(self.render_empty_center_overlay(cx))
            })
            .into_any_element();

        let root = div()
            .id("workbench-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(rgb(c.background))
            .text_color(rgb(c.foreground))
            .when_some(self.appearance.ui_font_family.clone(), |d, f| {
                d.font_family(f)
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, _| {
                this.window_frame.handle_drag(ev, window);
            }));

        let root = Self::attach_workbench_actions(root, cx)
            .child(self.render_titlebar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_workspace_rail(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .overflow_hidden()
                            .child(if self.sidebar_open {
                                let sidebar_content = match self.sidebar_mode {
                                    SidebarMode::Files => {
                                        self.render_file_tree_sidebar(cx).into_any_element()
                                    }
                                    SidebarMode::ContentSearch => {
                                        self.search_view.clone().into_any_element()
                                    }
                                };
                                let wb_resize = cx.entity().clone();
                                h_resizable("workbench-main-split")
                                    .on_resize(move |state, _, cx| {
                                        if let Some(first_w) = state.read(cx).sizes().first() {
                                            let w = f32::from(*first_w).clamp(200.0, 520.0);
                                            wb_resize.update(cx, |wb, _| {
                                                wb.session_state.sidebar_width = Some(w);
                                            });
                                        }
                                    })
                                    .child(
                                        resizable_panel()
                                            .size(sidebar_width)
                                            .size_range(px(200.0)..px(520.0))
                                            .child(
                                                div()
                                                    .size_full()
                                                    .bg(rgb(c.sidebar))
                                                    .border_r_1()
                                                    .border_color(rgb(c.border))
                                                    .overflow_hidden()
                                                    .child(sidebar_content),
                                            ),
                                    )
                                    .child(resizable_panel().child(center_dock))
                                    .into_any_element()
                            } else {
                                center_dock
                            }),
                    ),
            )
            .child(self.render_statusbar(window, cx))
            .when_some(self.settings_modal.clone(), |this, modal| this.child(modal))
            .when_some(self.quick_open.clone(), |this, modal| this.child(modal))
            .when_some(self.repo_overview.clone(), |this, modal| this.child(modal))
            .when_some(self.command_palette.clone(), |this, modal| {
                this.child(modal)
            })
            .when_some(self.render_save_prompt(cx), |this, modal| this.child(modal))
            .when_some(self.fs_dialog.clone(), |this, modal| this.child(modal))
            .when_some(self.render_toast_overlay(), |this, toast| this.child(toast))
            .when_some(self.context_menu.render_overlay(cx), |this, overlay| {
                this.child(overlay)
            });

        self.window_frame.with_resize_handles(root)
    }
}

/* ---------- External CLI / IPC Target Resolution Helpers (Pure & Background-Safe) ---------- */

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExternalTargetKind {
    CodeWorkspace(PathBuf),
    Directory(PathBuf),
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkspaceMatchCandidate {
    id: String,
    roots: Vec<PathBuf>,
    code_workspace: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExternalWorkspaceResolution {
    KeepActive,
    SwitchExisting(String),
    AddEphemeral(WorkspaceConfig),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExternalTargetPlan {
    workspace: ExternalWorkspaceResolution,
    files_to_open: Vec<PathBuf>,
}

fn is_code_workspace_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("code-workspace"))
}

fn resolve_and_classify_external_targets(raw_paths: &[PathBuf]) -> Vec<ExternalTargetKind> {
    let mut out = Vec::with_capacity(raw_paths.len());
    for raw in raw_paths {
        let expanded = gitvein_config::expand_tilde(&raw.to_string_lossy());
        let canonical = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        if is_code_workspace_path(&canonical) {
            out.push(ExternalTargetKind::CodeWorkspace(canonical));
        } else if canonical.is_dir() {
            out.push(ExternalTargetKind::Directory(canonical));
        } else if canonical.is_file() {
            out.push(ExternalTargetKind::File(canonical));
        }
    }
    out
}

fn resolve_workspace_match_candidates(
    workspaces: &[WorkspaceConfig],
) -> Vec<WorkspaceMatchCandidate> {
    workspaces
        .iter()
        .map(|ws| {
            let roots = ws
                .roots
                .iter()
                .map(|r| {
                    let p = gitvein_config::expand_tilde(r);
                    std::fs::canonicalize(&p).unwrap_or(p)
                })
                .collect();
            let code_workspace = ws.code_workspace.as_deref().map(|cw| {
                let p = gitvein_config::expand_tilde(cw);
                std::fs::canonicalize(&p).unwrap_or(p)
            });
            WorkspaceMatchCandidate {
                id: ws.id.clone(),
                roots,
                code_workspace,
            }
        })
        .collect()
}

fn find_matching_workspace_for_path(
    target: &Path,
    is_code_ws: bool,
    candidates: &[WorkspaceMatchCandidate],
    active_ws_id: &str,
) -> Option<String> {
    if is_code_ws {
        return candidates
            .iter()
            .find(|c| c.code_workspace.as_deref() == Some(target))
            .map(|c| c.id.clone());
    }

    // Score by (exact_match, deepest root component count, is_active_workspace)
    let mut best: Option<(bool, usize, bool, String)> = None;
    for cand in candidates {
        for root in &cand.roots {
            if target == root || target.starts_with(root) {
                let exact = target == root;
                let depth = root.components().count();
                let is_active = cand.id == active_ws_id;
                let key = (exact, depth, is_active);
                let replace = match &best {
                    None => true,
                    Some((b_exact, b_depth, b_active, _)) => key > (*b_exact, *b_depth, *b_active),
                };
                if replace {
                    best = Some((exact, depth, is_active, cand.id.clone()));
                }
            }
        }
    }
    best.map(|(_, _, _, id)| id)
}

fn build_ephemeral_workspace_config(
    target: &Path,
    is_code_ws: bool,
    existing_ids: &HashSet<String>,
) -> WorkspaceConfig {
    let name = if is_code_ws {
        target
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Workspace".to_string())
    } else {
        target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Workspace".to_string())
    };
    let mut id = format!("cli-{}", name.to_lowercase().replace(' ', "-"));
    if existing_ids.contains(&id) {
        let path_hash = RepoId::from_canonical_path(target);
        id = format!("{id}-{}", &path_hash.0[..path_hash.0.len().min(12)]);
    }
    if existing_ids.contains(&id) {
        id = format!("cli-{}", WorkspaceConfig::unique_id(&name, existing_ids));
    }

    WorkspaceConfig {
        id,
        name,
        short_label: None,
        roots: if is_code_ws {
            Vec::new()
        } else {
            vec![target.to_string_lossy().into_owned()]
        },
        code_workspace: if is_code_ws {
            Some(target.to_string_lossy().into_owned())
        } else {
            None
        },
        max_depth: None,
        exclude_dirs: Vec::new(),
        ephemeral: true,
    }
}

fn plan_external_targets(
    targets: &[ExternalTargetKind],
    candidates: &[WorkspaceMatchCandidate],
    active_ws_id: &str,
) -> Option<ExternalTargetPlan> {
    if targets.is_empty() {
        return None;
    }

    let mut files_to_open: Vec<PathBuf> = Vec::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let mut primary_code_ws: Option<&Path> = None;
    let mut primary_dir: Option<&Path> = None;

    for t in targets {
        match t {
            ExternalTargetKind::CodeWorkspace(p) => {
                if primary_code_ws.is_none() {
                    primary_code_ws = Some(p.as_path());
                }
            }
            ExternalTargetKind::Directory(p) => {
                if primary_dir.is_none() {
                    primary_dir = Some(p.as_path());
                }
            }
            ExternalTargetKind::File(p) => {
                if seen_files.insert(p.clone()) {
                    files_to_open.push(p.clone());
                }
            }
        }
    }

    let existing_ids: HashSet<String> = candidates.iter().map(|c| c.id.clone()).collect();

    let workspace =
        if let Some(cw_path) = primary_code_ws {
            match find_matching_workspace_for_path(cw_path, true, candidates, active_ws_id) {
                Some(id) if id == active_ws_id => ExternalWorkspaceResolution::KeepActive,
                Some(id) => ExternalWorkspaceResolution::SwitchExisting(id),
                None => ExternalWorkspaceResolution::AddEphemeral(
                    build_ephemeral_workspace_config(cw_path, true, &existing_ids),
                ),
            }
        } else if let Some(dir_path) = primary_dir {
            match find_matching_workspace_for_path(dir_path, false, candidates, active_ws_id) {
                Some(id) if id == active_ws_id => ExternalWorkspaceResolution::KeepActive,
                Some(id) => ExternalWorkspaceResolution::SwitchExisting(id),
                None => ExternalWorkspaceResolution::AddEphemeral(
                    build_ephemeral_workspace_config(dir_path, false, &existing_ids),
                ),
            }
        } else {
            let first_file = files_to_open.first()?;
            match find_matching_workspace_for_path(first_file, false, candidates, active_ws_id) {
                Some(id) if id == active_ws_id => ExternalWorkspaceResolution::KeepActive,
                Some(id) => ExternalWorkspaceResolution::SwitchExisting(id),
                None => {
                    let parent = first_file.parent().unwrap_or(first_file.as_path());
                    ExternalWorkspaceResolution::AddEphemeral(build_ephemeral_workspace_config(
                        parent,
                        false,
                        &existing_ids,
                    ))
                }
            }
        };

    Some(ExternalTargetPlan {
        workspace,
        files_to_open,
    })
}

/// Persists session state before window close (compatibility helper).
pub fn save_on_close(view: &Entity<WorkbenchWindow>, window: &Window, cx: &mut App) {
    info!("persisting gitvein session state before exit");
    view.update(cx, |wb, cx| {
        wb.persist_current_workspace_session(window, cx);
    });
}

/// Dirty-aware window-close hook for `window.on_window_should_close`.
/// Returns `false` and opens the save confirmation dialog if unsaved documents exist;
/// otherwise persists session state and returns `true`.
pub fn handle_window_should_close(
    view: &Entity<WorkbenchWindow>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let should_close = view.update(cx, |wb, cx| wb.request_close_window(window, cx));
    if should_close {
        info!("persisted gitvein session state; allowing window close");
    }
    should_close
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws_cand(id: &str, roots: &[&str], cw: Option<&str>) -> WorkspaceMatchCandidate {
        WorkspaceMatchCandidate {
            id: id.to_string(),
            roots: roots.iter().map(PathBuf::from).collect(),
            code_workspace: cw.map(PathBuf::from),
        }
    }

    #[test]
    fn external_targets_match_existing_workspace_and_prefer_deepest_root() {
        let candidates = vec![
            ws_cand("parent-ws", &["/work"], None),
            ws_cand("sub-ws", &["/work/project-a"], None),
            ws_cand("code-ws", &[], Some("/work/multi.code-workspace")),
        ];

        // File inside nested workspace switches to deepest matching root
        let plan = plan_external_targets(
            &[ExternalTargetKind::File(PathBuf::from(
                "/work/project-a/src/lib.rs",
            ))],
            &candidates,
            "parent-ws",
        )
        .expect("plan");
        assert_eq!(
            plan.workspace,
            ExternalWorkspaceResolution::SwitchExisting("sub-ws".into())
        );
        assert_eq!(
            plan.files_to_open,
            vec![PathBuf::from("/work/project-a/src/lib.rs")]
        );

        // File inside already-active workspace keeps active without switching
        let keep_plan = plan_external_targets(
            &[
                ExternalTargetKind::File(PathBuf::from("/work/project-a/a.rs")),
                ExternalTargetKind::File(PathBuf::from("/work/project-a/a.rs")),
                ExternalTargetKind::File(PathBuf::from("/work/project-a/b.rs")),
            ],
            &candidates,
            "sub-ws",
        )
        .expect("plan");
        assert_eq!(keep_plan.workspace, ExternalWorkspaceResolution::KeepActive);
        assert_eq!(
            keep_plan.files_to_open,
            vec![
                PathBuf::from("/work/project-a/a.rs"),
                PathBuf::from("/work/project-a/b.rs"),
            ]
        );

        // .code-workspace exact match
        let cw_plan = plan_external_targets(
            &[ExternalTargetKind::CodeWorkspace(PathBuf::from(
                "/work/multi.code-workspace",
            ))],
            &candidates,
            "parent-ws",
        )
        .expect("plan");
        assert_eq!(
            cw_plan.workspace,
            ExternalWorkspaceResolution::SwitchExisting("code-ws".into())
        );
        assert!(cw_plan.files_to_open.is_empty());
    }

    #[test]
    fn external_targets_create_ephemeral_workspace_for_unmatched_dir_or_file() {
        let candidates = vec![ws_cand("cli-other", &["/existing/other"], None)];

        // Unmatched file -> ephemeral workspace rooted at parent dir
        let file_plan = plan_external_targets(
            &[ExternalTargetKind::File(PathBuf::from(
                "/tmp/scratch/notes.md",
            ))],
            &candidates,
            "cli-other",
        )
        .expect("plan");
        match file_plan.workspace {
            ExternalWorkspaceResolution::AddEphemeral(ws) => {
                assert!(ws.ephemeral);
                assert_eq!(ws.name, "scratch");
                assert_eq!(ws.roots, vec!["/tmp/scratch".to_string()]);
                assert!(ws.code_workspace.is_none());
            }
            other => panic!("expected ephemeral workspace, got {other:?}"),
        }
        assert_eq!(
            file_plan.files_to_open,
            vec![PathBuf::from("/tmp/scratch/notes.md")]
        );

        // Unmatched directory with colliding base id gets disambiguated ephemeral id
        let dir_plan = plan_external_targets(
            &[ExternalTargetKind::Directory(PathBuf::from("/tmp/other"))],
            &candidates,
            "cli-other",
        )
        .expect("plan");
        match dir_plan.workspace {
            ExternalWorkspaceResolution::AddEphemeral(ws) => {
                assert!(ws.ephemeral);
                assert_ne!(ws.id, "cli-other");
                assert!(ws.id.starts_with("cli-other-"));
                assert_eq!(ws.roots, vec!["/tmp/other".to_string()]);
            }
            other => panic!("expected ephemeral workspace, got {other:?}"),
        }

        // Unmatched .code-workspace -> ephemeral workspace with code_workspace field
        let cw_plan = plan_external_targets(
            &[ExternalTargetKind::CodeWorkspace(PathBuf::from(
                "/tmp/demo.code-workspace",
            ))],
            &candidates,
            "cli-other",
        )
        .expect("plan");
        match cw_plan.workspace {
            ExternalWorkspaceResolution::AddEphemeral(ws) => {
                assert!(ws.ephemeral);
                assert_eq!(ws.name, "demo");
                assert!(ws.roots.is_empty());
                assert_eq!(
                    ws.code_workspace.as_deref(),
                    Some("/tmp/demo.code-workspace")
                );
            }
            other => panic!("expected ephemeral workspace, got {other:?}"),
        }
    }
}
