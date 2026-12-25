//! Root `WorkbenchWindow` coordinator orchestrating Workspace Rail, Virtualized File Tree,
//! Content Search, `gpui_component::dock::DockArea` + `DockSkin` center panes,
//! Dirty-Save Confirmation Dialog, Quick Open, Settings, Watcher & Session State.

mod dock_manager;
mod file_tree;
pub mod fs_dialog;
mod save_prompt;
mod session;
mod statusbar;
mod titlebar;
mod workspace_rail;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use gitvein_config::{
    AppConfig, AppSessionState, DEFAULT_UI_SCALE, InspectorPos, MAX_UI_SCALE, MIN_UI_SCALE,
    ResolvedRoot, ThemeMode, UI_SCALE_STEP, WorkspaceConfig, shorten_home_path,
};
use gitvein_git::{GitService, RepoSummary};
use gitvein_search::IndexedFile;
use gitvein_workspace::{
    FileTreeNode, RepoId, WatchMode, WorkspaceDiscovery, WorkspaceWatcher,
    fs_ops::{
        DeleteMode, FsOpError, create_dir_safe, create_file_safe, delete_entry_safe,
        rename_entry_safe,
    },
    resolve_repo_for_path,
    tree::{load_children, refresh_dir_node},
};
use gpui::{
    App, AppContext as _, Axis, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseMoveEvent, ParentElement as _, PathPromptOptions,
    Pixels, Point, Render, StatefulInteractiveElement as _, Styled, Subscription, Task,
    UniformListScrollHandle, Window, div, point, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::dock::{DockEvent, DockLayout, PanelId, panel_handle};
use gpui_component::menu::{PopupMenu, PopupMenuItem, ShowContextMenu};
use gpui_component::{h_resizable, resizable_panel};
use tracing::info;

use crate::context_menu::{
    ContextMenuHost, ContextMenuOwner, ContextTarget, TabCloseScope, plan_tab_batch_close,
};
use crate::editor::{
    DocumentCloseRequest, DocumentContextMenuRequest, DocumentEvent,
    DocumentOpenFileHistoryRequest, DocumentSaveResult, DocumentTabContextMenuRequest,
    DocumentToastRequest, DocumentView,
};
use crate::git_graph::{
    GitGraphCloseRequest, GitGraphContextMenuRequest, GitGraphEvent,
    GitGraphOpenFileAtLineRequest, GitGraphOpenInOtherSplitRequest, GitGraphTabContextMenuRequest,
    GitGraphToastRequest, GitGraphView, RepoOption,
};
use crate::i18n::{UiLocale, strings};
use crate::linux_window::WindowFrame;
use crate::search::{
    ContentSearchEvent, ContentSearchView, QuickOpenEvent, QuickOpenModal,
    SearchContextMenuRequest, SearchOpenFileHistoryRequest, SearchOpenInOtherSplitRequest,
    SearchToastRequest,
};
use crate::settings::{
    SettingsEvent, SettingsModal, SettingsPathContextMenuRequest, SettingsSection,
};
use crate::theme::{AppearanceSettings, GitVeinColors, apply_appearance};
use crate::{
    CloseActiveTab, DismissOverlay, FindInDocument, FocusGraphFilter, OpenContentSearch,
    OpenSettings, QuickOpenFile, ReplaceInDocument, ResetZoom, SaveDocument, SwitchWorkspace1,
    SwitchWorkspace2, SwitchWorkspace3, SwitchWorkspace4, SwitchWorkspace5, SwitchWorkspace6,
    SwitchWorkspace7, SwitchWorkspace8, SwitchWorkspace9, ToggleGitGraph, ToggleMarkdownMode,
    ToggleSidebar, ToggleSplitPane, ZoomIn, ZoomOut,
};

use dock_manager::{DockManager, PanelEntry, RestoredLayoutNode, RestoredPanelSpec};
use file_tree::{
    FlatTreeRow, expand_dir_path_in_tree, find_owning_root, flatten_tree_rows, is_markdown_path,
    merge_refreshed_tree_preserving_live_state, relative_path_slash,
};
use fs_dialog::{
    FsDeleteMode, FsDialogEvent, FsDialogState, FsDialogView, FsDirtyDocNotice, FsEntryKind,
};
use save_prompt::{DirtyDocSummary, PendingDirtyAction, SaveProgressOutcome, SavePromptState};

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
    settings_modal: Option<Entity<SettingsModal>>,
    _settings_subs: Vec<Subscription>,
    fs_dialog: Option<Entity<FsDialogView>>,
    _fs_dialog_sub: Option<Subscription>,
    context_menu: ContextMenuHost,

    save_prompt: Option<SavePromptState>,
    pending_batch_close: Option<Vec<PanelId>>,
    pending_config_change: Option<(AppConfig, bool, Option<String>)>,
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
        let dock_sub = cx.subscribe_in(&dock_area, window, |this, _, ev: &DockEvent, window, cx| {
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
        let search_sub = cx.subscribe_in(&search_view, window, |this, _, ev, window, cx| match ev {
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
        let mut wb = Self {
            config_path,
            canonical_config_path,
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
            settings_modal: None,
            _settings_subs: Vec::new(),
            fs_dialog: None,
            _fs_dialog_sub: None,
            context_menu: ContextMenuHost::new(),
            save_prompt: None,
            pending_batch_close: None,
            pending_config_change: None,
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

        // Ensure global shortcuts work immediately on startup.
        window.focus(&wb.focus_handle, cx);

        if !active_workspace_id.is_empty() {
            wb.load_workspace(active_workspace_id, true, window, cx);
        }
        wb.preload_rail_dirty_dots(window, cx);
        wb
    }

    pub(super) fn show_toast(
        &mut self,
        msg: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toast_message = Some(msg.into());
        cx.notify();
        self._toast_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2600))
                .await;
            let _ = this.update(cx, |wb, cx| {
                wb.toast_message = None;
                cx.notify();
            });
        }));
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
                PanelEntry::Document { view, .. } => {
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

        let close_sub = cx.subscribe_in(
            &view,
            window,
            |wb, _, req: &DocumentCloseRequest, window, cx| {
                wb.request_close_document_by_path(req.0.clone(), window, cx);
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
            |wb, _, req: &DocumentTabContextMenuRequest, window, cx| {
                wb.open_doc_tab_context_menu(req.path.clone(), req.position, window, cx);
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
                close_sub,
                save_res_sub,
                ctx_menu_sub,
                tab_menu_sub,
                file_history_sub,
                toast_sub,
            ],
        )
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
                            let canonical = valid_persisted_docs
                                .get(&path)
                                .cloned()
                                .unwrap_or(path);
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
        let existing = self.dock.panel_id_for_path(&path);
        let (canonical, existing_id) = if let Some(pid) = existing {
            (path, Some(pid))
        } else {
            let canon = std::fs::canonicalize(&path).unwrap_or(path);
            let pid = self.dock.panel_id_for_path(&canon);
            (canon, pid)
        };

        if let Some(pid) = existing_id {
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
            if let Some((node_id, panels, _)) =
                groups.iter().find(|(_, panels, _)| panels.contains(&active_id))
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

    fn request_close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active_id) = self.dock.resolve_active_panel(window, cx) else {
            return;
        };
        let Some(entry) = self.dock.entry(active_id) else {
            return;
        };
        match entry {
            PanelEntry::GitGraph { .. } => {
                self.dock.remove_panel(active_id, window, cx);
                cx.notify();
            }
            PanelEntry::Document { canonical_path, .. } => {
                let path = canonical_path.clone();
                self.request_close_document_by_path(path, window, cx);
            }
        }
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

    pub(super) fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_mode = if self.colors.is_dark {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        let mut new_cfg = self.config.clone();
        new_cfg.ui.theme = next_mode;
        self.apply_and_save_config(new_cfg, false, None, window, cx);
        if let Some(modal) = &self.settings_modal {
            let cfg = self.config.clone();
            let app = self.appearance.clone();
            modal.update(cx, |m, cx| m.sync_config(cfg, app, window, cx));
        }
    }

    fn adjust_ui_scale(&mut self, delta: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        let next = match delta {
            Some(d) => ((self.config.ui.ui_scale + d) * 100.0).round() / 100.0,
            None => DEFAULT_UI_SCALE,
        }
        .clamp(MIN_UI_SCALE, MAX_UI_SCALE);
        let pct = (next * 100.0).round() as i32;
        if (next - self.config.ui.ui_scale).abs() > 0.001 {
            let mut new_cfg = self.config.clone();
            new_cfg.ui.ui_scale = next;
            self.apply_and_save_config(new_cfg, false, None, window, cx);
            if let Some(modal) = &self.settings_modal {
                let cfg = self.config.clone();
                let app = self.appearance.clone();
                modal.update(cx, |m, cx| m.sync_config(cfg, app, window, cx));
            }
        }
        let msg = match self.appearance.locale {
            UiLocale::ZhCn => format!("UI 缩放：{pct}%"),
            UiLocale::EnUs => format!("UI Scale: {pct}%"),
        };
        self.show_toast(msg, window, cx);
    }

    pub(super) fn apply_appearance_everywhere(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.appearance = apply_appearance(&self.config.ui, Some(window), cx);
        self.colors = self.appearance.colors;
        let app = self.appearance.clone();
        self.search_view
            .update(cx, |sv, cx| sv.set_appearance(app.clone(), cx));
        if let Some(qo) = &self.quick_open {
            qo.update(cx, |q, cx| q.set_appearance(app.clone(), cx));
        }
        let entries_views: Vec<_> = self
            .dock
            .entries()
            .map(|(_, entry)| match entry {
                PanelEntry::GitGraph { view, .. } => (Some(view.clone()), None),
                PanelEntry::Document { view, .. } => (None, Some(view.clone())),
            })
            .collect();
        for (gv, dv) in entries_views {
            if let Some(v) = gv {
                v.update(cx, |view, cx| view.set_appearance(app.clone(), cx));
            }
            if let Some(v) = dv {
                v.update(cx, |view, cx| view.set_appearance(app.clone(), cx));
            }
        }
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |m, cx| m.set_appearance(app.clone(), cx));
        }
        if let Some(dlg) = &self.fs_dialog {
            dlg.update(cx, |d, cx| d.set_appearance(app, cx));
        }
        cx.notify();
    }

    pub(super) fn open_settings(
        &mut self,
        initial_section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_context_menu(window, cx);
        self.quick_open = None;
        self._quick_open_sub = None;
        let cfg = self.config.clone();
        let cfg_path = self.config_path.clone();
        let state_path = self.state_path.clone();
        let app = self.appearance.clone();
        let modal = cx.new(|cx| {
            SettingsModal::new(initial_section, cfg, cfg_path, state_path, app, window, cx)
        });
        let sub = cx.subscribe_in(&modal, window, |wb, _, ev, window, cx| match ev {
            SettingsEvent::ConfigChanged {
                config,
                reload_active_workspace,
                activate_workspace_id,
            } => {
                wb.request_apply_config_from_settings(
                    (**config).clone(),
                    *reload_active_workspace,
                    activate_workspace_id.clone(),
                    window,
                    cx,
                );
            }
            SettingsEvent::OpenRawConfig => {
                wb.dismiss_context_menu(window, cx);
                wb.settings_modal = None;
                wb._settings_subs.clear();
                let p = wb.canonical_config_path.clone();
                wb.open_document(p, false, true, None, window, cx);
            }
            SettingsEvent::ReloadFromDisk => {
                wb.hot_reload_config(window, cx);
            }
            SettingsEvent::Close => {
                wb.dismiss_context_menu(window, cx);
                wb.settings_modal = None;
                wb._settings_subs.clear();
                window.focus(&wb.focus_handle, cx);
                cx.notify();
            }
        });
        let path_ctx_sub = cx.subscribe_in(
            &modal,
            window,
            |wb, _, req: &SettingsPathContextMenuRequest, window, cx| {
                wb.open_settings_path_context_menu(req.clone(), window, cx);
            },
        );
        self.settings_modal = Some(modal);
        self._settings_subs = vec![sub, path_ctx_sub];
        cx.notify();
    }

    pub(super) fn open_settings_for_workspace(
        &mut self,
        workspace_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings(SettingsSection::Workspaces, window, cx);
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |m, cx| {
                m.select_workspace_by_id(&workspace_id, window, cx);
            });
        }
    }

    pub(super) fn prompt_import_code_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt_title = match self.appearance.locale {
            UiLocale::ZhCn => "选择 VS Code .code-workspace 文件",
            UiLocale::EnUs => "Select VS Code .code-workspace File",
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt_title.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |wb, window, cx| {
                        let mut new_cfg = wb.config.clone();
                        let existing: HashSet<String> =
                            new_cfg.workspaces.iter().map(|w| w.id.clone()).collect();
                        let name = path
                            .file_stem()
                            .map(|n| n.to_string_lossy().into_owned())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "Code Workspace".to_string());
                        let id = WorkspaceConfig::unique_id(&name, &existing);
                        new_cfg.workspaces.push(WorkspaceConfig {
                            id: id.clone(),
                            name,
                            short_label: None,
                            roots: Vec::new(),
                            code_workspace: Some(shorten_home_path(&path)),
                            max_depth: None,
                            exclude_dirs: Vec::new(),
                            ephemeral: false,
                        });
                        wb.request_apply_config_from_settings(new_cfg, true, Some(id), window, cx);
                        let msg = match wb.appearance.locale {
                            UiLocale::ZhCn => "已导入 .code-workspace 并保存至 config.toml",
                            UiLocale::EnUs => "Imported .code-workspace and saved to config.toml",
                        };
                        wb.show_toast(msg, window, cx);
                    });
                }
            }
        })
        .detach();
    }

    pub(super) fn prompt_quick_add_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt_title = match self.appearance.locale {
            UiLocale::ZhCn => "选择工作区文件夹",
            UiLocale::EnUs => "Select Workspace Folder",
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(prompt_title.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update_in(cx, |wb, window, cx| {
                    let mut new_cfg = wb.config.clone();
                    let mut existing: HashSet<String> =
                        new_cfg.workspaces.iter().map(|w| w.id.clone()).collect();
                    let mut last_id = None;
                    for path in paths {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "Workspace".to_string());
                        let id = WorkspaceConfig::unique_id(&name, &existing);
                        existing.insert(id.clone());
                        new_cfg.workspaces.push(WorkspaceConfig {
                            id: id.clone(),
                            name,
                            short_label: None,
                            roots: vec![shorten_home_path(&path)],
                            code_workspace: None,
                            max_depth: None,
                            exclude_dirs: Vec::new(),
                            ephemeral: false,
                        });
                        last_id = Some(id);
                    }
                    if let Some(id) = last_id {
                        wb.request_apply_config_from_settings(new_cfg, true, Some(id), window, cx);
                        let msg = match wb.appearance.locale {
                            UiLocale::ZhCn => "已添加工作区并保存至 config.toml",
                            UiLocale::EnUs => "Workspace added and saved to config.toml",
                        };
                        wb.show_toast(msg, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_context_menu(window, cx);
        let files = self
            .active_runtime()
            .map(|rt| Arc::clone(&rt.file_index))
            .unwrap_or_else(|| Arc::new(Vec::new()));
        let appearance = self.appearance.clone();
        let modal = cx.new(|cx| QuickOpenModal::new(files, appearance, window, cx));
        let sub = cx.subscribe_in(&modal, window, |wb, _, ev, window, cx| match ev {
            QuickOpenEvent::Close => {
                wb.quick_open = None;
                wb._quick_open_sub = None;
                cx.notify();
            }
            QuickOpenEvent::SelectFile { path, split_right } => {
                wb.quick_open = None;
                wb._quick_open_sub = None;
                wb.open_document(path.clone(), *split_right, false, None, window, cx);
            }
        });
        self.quick_open = Some(modal);
        self._quick_open_sub = Some(sub);
        cx.notify();
    }

    pub(super) fn open_content_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = true;
        self.sidebar_mode = SidebarMode::ContentSearch;
        self.search_view
            .update(cx, |sv, cx| sv.focus_query(window, cx));
        cx.notify();
    }

    pub(super) fn open_content_search_in_dir(
        &mut self,
        include_glob: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_open = true;
        self.sidebar_mode = SidebarMode::ContentSearch;
        self.search_view
            .update(cx, |sv, cx| sv.set_include_filter(include_glob, window, cx));
        cx.notify();
    }

    pub(super) fn open_document_markdown_mode(
        &mut self,
        path: PathBuf,
        edit_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_document(path, false, edit_mode, None, window, cx);
    }

    pub(super) fn open_file_git_history(
        &mut self,
        repo_id: RepoId,
        rel_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_repo_graph(repo_id.clone(), false, window, cx);
        if let Some(pid) = self.dock.panel_id_for_repo(&repo_id) {
            if let Some(PanelEntry::GitGraph { view, .. }) = self.dock.entry(pid) {
                let gv = view.clone();
                let filter_path = rel_path.clone();
                gv.update(cx, |v, cx| v.filter_file_history(filter_path, window, cx));
            }
        }
        let label = strings(self.appearance.locale).git_graph.file_history;
        self.show_toast(format!("{label}: {rel_path}"), window, cx);
    }

    /* ---------- Unified Context Menu Host & Dock Tab Menus (SDD-08) ---------- */

    fn sync_context_highlights(&self, cx: &mut Context<Self>) {
        let active_target = self.context_menu.active_target().cloned();

        let search_target = match &active_target {
            Some(ContextTarget::SearchFileGroup { .. })
            | Some(ContextTarget::SearchMatchRow { .. }) => active_target.clone(),
            _ => None,
        };
        self.search_view
            .update(cx, |sv, cx| sv.set_context_highlight(search_target, cx));

        let graphs: Vec<(RepoId, Entity<GitGraphView>)> = self
            .dock
            .entries()
            .filter_map(|(_, entry)| match entry {
                PanelEntry::GitGraph { repo_id, view, .. } => {
                    Some((repo_id.clone(), view.clone()))
                }
                _ => None,
            })
            .collect();

        for (repo_id, view) in graphs {
            let graph_target = match &active_target {
                Some(ContextTarget::GitGraphCommit { repo_id: rid, .. })
                | Some(ContextTarget::GitGraphUncommitted { repo_id: rid })
                | Some(ContextTarget::GitInspectorFile { repo_id: rid, .. })
                | Some(ContextTarget::GitDiffLine { repo_id: rid, .. })
                    if *rid == repo_id =>
                {
                    active_target.clone()
                }
                _ => None,
            };
            view.update(cx, |gv, cx| gv.set_context_highlight(graph_target, cx));
        }
    }

    pub(super) fn dismiss_context_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let was_open = self.context_menu.dismiss_in(window, cx);
        self.sync_context_highlights(cx);
        was_open
    }

    pub(super) fn open_context_menu<F>(
        &mut self,
        position: Point<Pixels>,
        target: ContextTarget,
        builder: F,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu,
    {
        self.context_menu
            .open_at(position, target, builder, window, cx);
        self.sync_context_highlights(cx);
    }

    pub(super) fn open_doc_tab_context_menu(
        &mut self,
        path: PathBuf,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pid) = self.dock.panel_id_for_path(&path) else {
            return;
        };
        let (canonical_path, is_dirty, is_markdown, doc_repo_id) = match self.dock.entry(pid) {
            Some(PanelEntry::Document {
                canonical_path,
                view,
                ..
            }) => {
                let doc = view.read(cx);
                (
                    canonical_path.clone(),
                    doc.is_dirty(),
                    doc.is_markdown() || is_markdown_path(canonical_path),
                    doc.repo_id().cloned(),
                )
            }
            _ => return,
        };

        let items = self.dock.tab_items_in_group_containing(pid, cx);
        let has_others = !plan_tab_batch_close(&items, &pid, TabCloseScope::Others).is_empty();
        let has_right = !plan_tab_batch_close(&items, &pid, TabCloseScope::ToRight).is_empty();
        let has_all = !plan_tab_batch_close(&items, &pid, TabCloseScope::All).is_empty();
        let can_move_split = self
            .dock
            .panel_group_info(pid, cx)
            .is_some_and(|(_, tabs_in_group, total_groups)| total_groups > 1 || tabs_in_group >= 2);

        let rel_path = self
            .active_runtime()
            .and_then(|rt| find_owning_root(&rt.roots, &canonical_path))
            .map(|root| relative_path_slash(&root, &canonical_path))
            .unwrap_or_else(|| canonical_path.to_string_lossy().replace('\\', "/"));
        let file_name = canonical_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_path.clone());
        let repo_rel = doc_repo_id.as_ref().and_then(|rid| {
            let repo = self.active_runtime()?.discovery.repo_by_id(rid)?;
            Some(relative_path_slash(&repo.root_path, &canonical_path))
        });

        let s = strings(self.appearance.locale).context_menu;
        let wb = cx.entity().clone();
        let target = ContextTarget::DockDocTab {
            path: canonical_path.clone(),
        };

        self.open_context_menu(
            position,
            target,
            move |mut menu, _, _| {
                // 1. Close / Close Others / Close to Right / Close All
                let p_close = canonical_path.clone();
                let wb_close = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.close_tab).on_click(
                    move |_, window, cx| {
                        let p = p_close.clone();
                        wb_close.update(cx, |this, cx| {
                            this.request_close_document_by_path(p, window, cx);
                        });
                    },
                ));

                let wb_others = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_other_tabs)
                        .disabled(!has_others)
                        .on_click(move |_, window, cx| {
                            wb_others.update(cx, |this, cx| {
                                this.request_batch_close_tabs(
                                    pid,
                                    TabCloseScope::Others,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );

                let wb_right = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_tabs_to_right)
                        .disabled(!has_right)
                        .on_click(move |_, window, cx| {
                            wb_right.update(cx, |this, cx| {
                                this.request_batch_close_tabs(
                                    pid,
                                    TabCloseScope::ToRight,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );

                let wb_all = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_all_tabs)
                        .disabled(!has_all)
                        .on_click(move |_, window, cx| {
                            wb_all.update(cx, |this, cx| {
                                this.request_batch_close_tabs(pid, TabCloseScope::All, window, cx);
                            });
                        }),
                );

                menu = menu.separator();

                // 2. Move to Other Split / Save / Toggle Markdown / File Git History
                let wb_split = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.move_to_split)
                        .disabled(!can_move_split)
                        .on_click(move |_, window, cx| {
                            wb_split.update(cx, |this, cx| {
                                if this.dock.move_panel_to_other_split(pid, window, cx) {
                                    cx.notify();
                                }
                            });
                        }),
                );

                if is_dirty {
                    let wb_save = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.save).on_click(move |_, _, cx| {
                        wb_save.update(cx, |this, cx| {
                            if let Some(PanelEntry::Document { view, .. }) = this.dock.entry(pid) {
                                let v = view.clone();
                                v.update(cx, |doc, cx| doc.save(cx));
                            }
                        });
                    }));
                }

                if is_markdown {
                    let wb_md = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.toggle_markdown_preview).on_click(
                        move |_, _, cx| {
                            wb_md.update(cx, |this, cx| {
                                if let Some(PanelEntry::Document { view, .. }) =
                                    this.dock.entry(pid)
                                {
                                    let v = view.clone();
                                    v.update(cx, |doc, cx| doc.toggle_markdown_mode(cx));
                                }
                            });
                        },
                    ));
                }

                if let (Some(rid), Some(rrel)) = (doc_repo_id.clone(), repo_rel.clone()) {
                    let wb_hist = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.view_file_git_history).on_click(
                        move |_, window, cx| {
                            let r = rid.clone();
                            let rp = rrel.clone();
                            wb_hist.update(cx, |this, cx| {
                                this.open_file_git_history(r, rp, window, cx);
                            });
                        },
                    ));
                }

                menu = menu.separator();

                // 3. Copy Relative / Absolute / File Name / Reveal in System
                let rel_copy = rel_path;
                let wb_rel = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.copy_relative_path).on_click(
                    move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(rel_copy.clone()));
                        wb_rel.update(cx, |this, cx| {
                            this.show_toast(s.toast_copied_path, window, cx);
                        });
                    },
                ));

                let abs_copy = canonical_path.display().to_string();
                let wb_abs = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.copy_absolute_path).on_click(
                    move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                        wb_abs.update(cx, |this, cx| {
                            this.show_toast(s.toast_copied_path, window, cx);
                        });
                    },
                ));

                let name_copy = file_name;
                let wb_name = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.copy_file_name).on_click(
                    move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(name_copy.clone()));
                        wb_name.update(cx, |this, cx| {
                            this.show_toast(s.toast_copied, window, cx);
                        });
                    },
                ));

                let rev_path = canonical_path;
                menu = menu.item(PopupMenuItem::new(s.reveal_in_file_manager).on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&rev_path);
                    },
                ));

                menu
            },
            window,
            cx,
        );
    }

    pub(super) fn open_graph_tab_context_menu(
        &mut self,
        repo_id: RepoId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pid) = self.dock.panel_id_for_repo(&repo_id) else {
            return;
        };
        let repo_root = self
            .active_runtime()
            .and_then(|rt| rt.discovery.repo_by_id(&repo_id))
            .map(|r| r.root_path.clone());

        let items = self.dock.tab_items_in_group_containing(pid, cx);
        let has_others = !plan_tab_batch_close(&items, &pid, TabCloseScope::Others).is_empty();
        let has_right = !plan_tab_batch_close(&items, &pid, TabCloseScope::ToRight).is_empty();
        let has_all = !plan_tab_batch_close(&items, &pid, TabCloseScope::All).is_empty();

        let s = strings(self.appearance.locale).context_menu;
        let current_insp_pos = match self.dock.entry(pid) {
            Some(PanelEntry::GitGraph { view, .. }) => view.read(cx).inspector_pos(),
            _ => self.config.ui.default_inspector_pos,
        };
        let insp_toggle_label = match current_insp_pos {
            InspectorPos::Bottom => s.inspector_position_right,
            InspectorPos::Right => s.inspector_position_bottom,
        };
        let wb = cx.entity().clone();
        let target = ContextTarget::DockGraphTab {
            repo_id: repo_id.clone(),
        };

        self.open_context_menu(
            position,
            target,
            move |mut menu, _, _| {
                // 1. Close / Close Others / Close to Right / Close All
                let rid_close = repo_id.clone();
                let wb_close = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.close_tab).on_click(
                    move |_, window, cx| {
                        let r = rid_close.clone();
                        wb_close.update(cx, |this, cx| {
                            this.close_graph_by_repo(&r, window, cx);
                        });
                    },
                ));

                let wb_others = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_other_tabs)
                        .disabled(!has_others)
                        .on_click(move |_, window, cx| {
                            wb_others.update(cx, |this, cx| {
                                this.request_batch_close_tabs(
                                    pid,
                                    TabCloseScope::Others,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );

                let wb_right = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_tabs_to_right)
                        .disabled(!has_right)
                        .on_click(move |_, window, cx| {
                            wb_right.update(cx, |this, cx| {
                                this.request_batch_close_tabs(
                                    pid,
                                    TabCloseScope::ToRight,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );

                let wb_all = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_all_tabs)
                        .disabled(!has_all)
                        .on_click(move |_, window, cx| {
                            wb_all.update(cx, |this, cx| {
                                this.request_batch_close_tabs(pid, TabCloseScope::All, window, cx);
                            });
                        }),
                );

                menu = menu.separator();

                // 2. Refresh Commit Graph / Toggle Inspector Position
                let rid_refresh = repo_id.clone();
                let wb_refresh = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.refresh_commit_graph).on_click(
                    move |_, window, cx| {
                        let r = rid_refresh.clone();
                        wb_refresh.update(cx, |this, cx| {
                            if let Some(PanelEntry::GitGraph { view, .. }) = this.dock.entry(pid) {
                                let gv = view.clone();
                                gv.update(cx, |v, cx| v.refresh_graph(window, cx));
                            }
                            this.refresh_repo_summaries(vec![r], false, window, cx);
                        });
                    },
                ));

                let wb_insp = wb.clone();
                menu = menu.item(PopupMenuItem::new(insp_toggle_label).on_click(
                    move |_, _, cx| {
                        wb_insp.update(cx, |this, cx| {
                            if let Some(PanelEntry::GitGraph { view, .. }) = this.dock.entry(pid) {
                                let gv = view.clone();
                                gv.update(cx, |v, cx| v.toggle_inspector_pos(cx));
                            }
                        });
                    },
                ));

                menu = menu.separator();

                // 3. Copy Repo Path / Reveal Repo Root
                if let Some(root) = repo_root {
                    let abs_copy = root.display().to_string();
                    let wb_copy = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.copy_repo_path).on_click(
                        move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                            wb_copy.update(cx, |this, cx| {
                                this.show_toast(s.toast_copied_path, window, cx);
                            });
                        },
                    ));

                    let rev_path = root;
                    menu = menu.item(PopupMenuItem::new(s.reveal_repo_in_file_manager).on_click(
                        move |_, _, cx| {
                            cx.reveal_path(&rev_path);
                        },
                    ));
                } else {
                    menu = menu
                        .item(PopupMenuItem::new(s.copy_repo_path).disabled(true))
                        .item(PopupMenuItem::new(s.reveal_repo_in_file_manager).disabled(true));
                }

                menu
            },
            window,
            cx,
        );
    }

    fn open_settings_path_context_menu(
        &mut self,
        req: SettingsPathContextMenuRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = strings(self.appearance.locale).context_menu;
        let copy_label = if req.is_symlink_target {
            s.copy_symlink_target
        } else {
            s.copy_path
        };
        let path_for_copy = req.path.display().to_string();
        let path_for_reveal = req.path.clone();
        let wb = cx.entity().clone();
        let target = ContextTarget::SettingsPathCard { path: req.path };

        self.open_context_menu(
            req.position,
            target,
            move |menu, _, _| {
                menu.item(PopupMenuItem::new(copy_label).on_click(move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path_for_copy.clone()));
                    wb.update(cx, |this, cx| {
                        this.show_toast(s.toast_copied_path, window, cx);
                    });
                }))
                .item(PopupMenuItem::new(s.reveal_in_file_manager).on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&path_for_reveal);
                    },
                ))
            },
            window,
            cx,
        );
    }

    fn handle_show_context_menu_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fs_dialog.is_some()
            || self.save_prompt.is_some()
            || self.settings_modal.is_some()
            || self.quick_open.is_some()
        {
            return;
        }

        let vp = window.viewport_size();
        let center_pos = point(
            (vp.width * 0.5).max(px(120.0)),
            (vp.height * 0.25).max(px(80.0)),
        );

        if let Some(entry) = self.dock.active_entry(window, cx) {
            match entry {
                PanelEntry::Document {
                    canonical_path,
                    view,
                    ..
                } => {
                    let path = canonical_path.clone();
                    let doc_view = view.clone();
                    if doc_view.read(cx).is_loaded() {
                        doc_view.update(cx, |doc, cx| {
                            doc.open_context_menu(center_pos, window, cx);
                        });
                    } else {
                        self.open_doc_tab_context_menu(path, center_pos, window, cx);
                    }
                    return;
                }
                PanelEntry::GitGraph { repo_id, .. } => {
                    let rid = repo_id.clone();
                    self.open_graph_tab_context_menu(rid, center_pos, window, cx);
                    return;
                }
            }
        }

        if self.sidebar_open && self.sidebar_mode == SidebarMode::Files {
            let root = self
                .active_runtime()
                .and_then(|rt| rt.roots.first())
                .map(|r| r.path.clone());
            let root_repo = self
                .active_runtime()
                .and_then(|rt| rt.discovery.root_repo_id.clone());
            let target = ContextTarget::FileTreeEmpty { root: root.clone() };
            let sidebar_pos = point(px(self.appearance.rail_width() + 24.0), px(72.0));
            self.open_file_tree_root_menu(root, root_repo, target, sidebar_pos, window, cx);
            return;
        }

        if !self.active_workspace_id.is_empty() {
            let ws_id = self.active_workspace_id.clone();
            let rail_pos = point(px(self.appearance.rail_width() + 8.0), px(56.0));
            self.open_workspace_rail_item_menu(ws_id, rail_pos, window, cx);
        }
    }

    /* ---------- File Tree Safe File Management (`FsDialogView` + `fs_ops`) ---------- */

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
        let sub = cx.subscribe_in(&dialog, window, |wb, dlg, ev: &FsDialogEvent, window, cx| {
            wb.handle_fs_dialog_event(dlg.clone(), ev.clone(), window, cx);
        });
        self.fs_dialog = Some(dialog);
        self._fs_dialog_sub = Some(sub);
        cx.notify();
    }

    fn close_fs_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                        .spawn(async move { create_file_safe(&parent_bg, &name_bg, &allowed_roots) })
                        .await;

                    let _ = this.update_in(cx, |wb, window, cx| match res {
                        Ok(created_path) => {
                            wb.close_fs_dialog(window, cx);
                            if wb.active_workspace_id == ws_id {
                                wb.refresh_dir_after_fs_op_async(
                                    parent_dir,
                                    true,
                                    None,
                                    window,
                                    cx,
                                );
                                wb.refresh_active_file_index(window, cx);
                                wb.refresh_owning_repo_for_path(&created_path, window, cx);
                                wb.open_document(created_path, false, true, None, window, cx);
                            }
                            let msg = strings(wb.appearance.locale).context_menu.toast_created_file;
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
                            let msg =
                                strings(wb.appearance.locale).context_menu.toast_created_folder;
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
                            let renamed = rename_entry_safe(&target_bg, &new_name_bg, &allowed_roots)?;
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
                                        parent,
                                        false,
                                        None,
                                        window,
                                        cx,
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
                                        parent,
                                        false,
                                        None,
                                        window,
                                        cx,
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
                    let rid = resolve_repo_for_path(&rt.discovery.repos, &new_doc_path);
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
            .and_then(|rt| resolve_repo_for_path(&rt.discovery.repos, path));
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
        let gen = self.workspace_gen.load(std::sync::atomic::Ordering::Relaxed);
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

    fn switch_workspace_by_index(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ws) = self.config.workspaces.get(index) {
            let id = ws.id.clone();
            self.request_switch_workspace(id, window, cx);
        }
    }

    fn render_empty_center_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let s = strings(self.appearance.locale);
        let has_repos = self
            .active_runtime()
            .is_some_and(|rt| !rt.discovery.repos.is_empty());

        let brand_sz = px(self.appearance.scale(52.0));

        div()
            .absolute()
            .inset_0()
            .bg(rgb(c.background))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .text_xs()
            .text_color(rgb(c.muted_foreground))
            .child(gpui::img(crate::brand::app_icon_large()).size(brand_sz))
            .child(s.sidebar.empty_workbench_hint)
            .when(has_repos, |this| {
                this.child(
                    div()
                        .id("empty-center-open-graph")
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(rgb(c.primary))
                        .text_color(rgb(c.primary_foreground))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_global_graph(window, cx);
                        }))
                        .child(format!("⎇ {}", s.sidebar.open_git_graph)),
                )
            })
    }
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
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.open_settings(SettingsSection::Appearance, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, window, cx| {
                this.adjust_ui_scale(Some(UI_SCALE_STEP), window, cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, window, cx| {
                this.adjust_ui_scale(Some(-UI_SCALE_STEP), window, cx);
            }))
            .on_action(cx.listener(|this, _: &ResetZoom, window, cx| {
                this.adjust_ui_scale(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &QuickOpenFile, window, cx| {
                this.open_quick_open(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenContentSearch, window, cx| {
                this.open_content_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleGitGraph, window, cx| {
                this.toggle_global_graph(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSplitPane, window, cx| {
                this.toggle_split(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_open = !this.sidebar_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CloseActiveTab, window, cx| {
                this.request_close_active_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchWorkspace1, window, cx| {
                this.switch_workspace_by_index(0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchWorkspace2, window, cx| {
                this.switch_workspace_by_index(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchWorkspace3, window, cx| {
                this.switch_workspace_by_index(2, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchWorkspace4, window, cx| {
                this.switch_workspace_by_index(3, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchWorkspace5, window, cx| {
                this.switch_workspace_by_index(4, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchWorkspace6, window, cx| {
                this.switch_workspace_by_index(5, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchWorkspace7, window, cx| {
                this.switch_workspace_by_index(6, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchWorkspace8, window, cx| {
                this.switch_workspace_by_index(7, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchWorkspace9, window, cx| {
                this.switch_workspace_by_index(8, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SaveDocument, window, cx| {
                if let Some(PanelEntry::Document { view, .. }) =
                    this.dock.active_entry(window, cx)
                {
                    let view = view.clone();
                    view.update(cx, |doc, cx| doc.save(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &FindInDocument, window, cx| {
                match this.dock.active_entry(window, cx) {
                    Some(PanelEntry::Document { view, .. }) => {
                        let view = view.clone();
                        view.update(cx, |doc, cx| doc.open_find_bar(false, window, cx));
                    }
                    Some(PanelEntry::GitGraph { view, .. }) => {
                        let view = view.clone();
                        view.update(cx, |gv, cx| gv.focus_filter(window, cx));
                    }
                    None => {}
                }
            }))
            .on_action(cx.listener(|this, _: &ReplaceInDocument, window, cx| {
                if let Some(PanelEntry::Document { view, .. }) =
                    this.dock.active_entry(window, cx)
                {
                    let view = view.clone();
                    view.update(cx, |doc, cx| doc.open_find_bar(true, window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &FocusGraphFilter, window, cx| {
                if let Some(PanelEntry::GitGraph { view, .. }) =
                    this.dock.active_entry(window, cx)
                {
                    let view = view.clone();
                    view.update(cx, |gv, cx| gv.focus_filter(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleMarkdownMode, window, cx| {
                if let Some(PanelEntry::Document { view, .. }) =
                    this.dock.active_entry(window, cx)
                {
                    let view = view.clone();
                    view.update(cx, |doc, cx| doc.toggle_markdown_mode(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ShowContextMenu, window, cx| {
                this.handle_show_context_menu_action(window, cx);
            }))
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                // Esc always closes an open context menu first before modals or search bars.
                if this.dismiss_context_menu(window, cx) {
                    return;
                }
                if let Some(dlg) = &this.fs_dialog {
                    if !dlg.read(cx).state().submitting {
                        this.close_fs_dialog(window, cx);
                    }
                    return;
                }
                if let Some(prompt) = &this.save_prompt {
                    if !prompt.saving {
                        this.cancel_save_prompt(cx);
                    }
                    return;
                }
                if this.settings_modal.is_some() {
                    this.settings_modal = None;
                    this._settings_subs.clear();
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                    return;
                }
                if this.quick_open.is_some() {
                    this.quick_open = None;
                    this._quick_open_sub = None;
                    cx.notify();
                    return;
                }
                let graphs: Vec<_> = this
                    .dock
                    .entries()
                    .filter_map(|(_, e)| match e {
                        PanelEntry::GitGraph { view, .. } => Some(view.clone()),
                        _ => None,
                    })
                    .collect();
                let mut dismissed_graph_popup = false;
                for gv in graphs {
                    if gv.update(cx, |view, cx| view.dismiss_popups(cx)) {
                        dismissed_graph_popup = true;
                    }
                }
                if dismissed_graph_popup {
                    return;
                }
                if let Some(PanelEntry::Document { view, .. }) =
                    this.dock.active_entry(window, cx)
                {
                    let view = view.clone();
                    view.update(cx, |doc, cx| {
                        doc.close_find_bar(cx);
                    });
                }
            }))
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
            .when_some(self.quick_open.clone(), |this, modal| this.child(modal))
            .when_some(self.settings_modal.clone(), |this, modal| this.child(modal))
            .when_some(self.fs_dialog.clone(), |this, modal| this.child(modal))
            .when_some(self.render_save_prompt(cx), |this, modal| this.child(modal))
            .when_some(self.toast_message.clone(), |this, msg| {
                this.child(
                    div()
                        .absolute()
                        .bottom(px(32.0))
                        .right(px(16.0))
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(rgb(c.card))
                        .border_1()
                        .border_color(rgb(c.primary))
                        .shadow_lg()
                        .text_xs()
                        .text_color(rgb(c.foreground))
                        .child(msg),
                )
            })
            .when_some(self.context_menu.render_overlay(cx), |this, overlay| {
                this.child(overlay)
            });

        self.window_frame.with_resize_handles(root)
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
