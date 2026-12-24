//! Root WorkbenchWindow orchestrating Workspace Rail, Pure File Tree, Content Search,
//! Multi-Tab Split Panes (`GitGraphView` + `DocumentView`), Quick Open, Watcher & Session State.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, MouseButton, MouseMoveEvent, ParentElement as _, PathPromptOptions, Render,
    StatefulInteractiveElement as _, Styled, Subscription, Task, UniformListScrollHandle, Window,
    div, prelude::FluentBuilder as _, px, rems, rgb, uniform_list,
};
use gpui_component::{h_resizable, resizable_panel};
use tracing::{info, warn};
use gitvein_config::{
    AppConfig, AppSessionState, DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE, PersistedTab,
    ResolvedRoot, ThemeMode, UI_SCALE_STEP, WindowBoundsState, WorkspaceConfig,
    WorkspaceSessionState, load_config, save_config, save_session_state, shorten_home_path,
};
use gitvein_git::{GitService, RepoSummary};
use gitvein_search::{IndexedFile, build_file_index, build_replace_regex, replace_in_files};
use gitvein_workspace::{
    FileTreeNode, RepoId, WatchMode, WatchSignal, WorkspaceDiscovery, WorkspaceWatcher,
    build_workspace_tree, discover_workspace_repos, resolve_repo_for_path,
    tree::{flatten_visible_nodes, refresh_dir_node, toggle_dir_node},
};

use crate::editor::{DocumentEvent, DocumentView};
use crate::git_graph::{GitGraphEvent, GitGraphView, RepoOption};
use crate::linux_window::WindowFrame;
use crate::search::{ContentSearchEvent, ContentSearchView, QuickOpenEvent, QuickOpenModal};
use crate::settings::{SettingsEvent, SettingsModal, SettingsSection};
use crate::theme::{AppearanceSettings, GitVeinColors, apply_appearance};
use crate::{
    CloseActiveTab, DismissOverlay, FindInDocument, FocusGraphFilter, OpenContentSearch,
    OpenSettings, QuickOpenFile, ReplaceInDocument, ResetZoom, SaveDocument, SwitchWorkspace1,
    SwitchWorkspace2, SwitchWorkspace3, SwitchWorkspace4, SwitchWorkspace5, SwitchWorkspace6,
    SwitchWorkspace7, SwitchWorkspace8, SwitchWorkspace9, ToggleGitGraph, ToggleMarkdownMode,
    ToggleSidebar, ToggleSplitPane, ZoomIn, ZoomOut,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarMode {
    Files,
    ContentSearch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneSide {
    Left,
    Right,
}

impl PaneSide {
    fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

enum TabItem {
    GitGraph {
        id: String,
        repo_id: RepoId,
        title: String,
        view: Entity<GitGraphView>,
        _sub: Subscription,
    },
    Document {
        id: String,
        path: PathBuf,
        title: String,
        view: Entity<DocumentView>,
        _sub: Subscription,
    },
}

impl TabItem {
    fn id(&self) -> &str {
        match self {
            Self::GitGraph { id, .. } | Self::Document { id, .. } => id,
        }
    }

    fn is_graph(&self) -> bool {
        matches!(self, Self::GitGraph { .. })
    }

    fn graph_repo_id(&self) -> Option<&RepoId> {
        match self {
            Self::GitGraph { repo_id, .. } => Some(repo_id),
            Self::Document { .. } => None,
        }
    }

    fn doc_path(&self) -> Option<&Path> {
        match self {
            Self::Document { path, .. } => Some(path.as_path()),
            Self::GitGraph { .. } => None,
        }
    }

    fn to_persisted(&self) -> PersistedTab {
        match self {
            Self::GitGraph { repo_id, .. } => PersistedTab::GitGraph {
                repo_id: repo_id.0.clone(),
            },
            Self::Document { path, .. } => PersistedTab::Document { path: path.clone() },
        }
    }
}

#[derive(Default)]
struct PaneState {
    tabs: Vec<TabItem>,
    active_idx: Option<usize>,
}

impl PaneState {
    fn active_tab(&self) -> Option<&TabItem> {
        self.active_idx.and_then(|i| self.tabs.get(i))
    }

    fn find_tab_idx(&self, id: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.id() == id)
    }

    fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active_idx = None;
        } else if let Some(cur) = self.active_idx {
            if cur >= self.tabs.len() {
                self.active_idx = Some(self.tabs.len() - 1);
            } else if cur == idx && cur > 0 {
                self.active_idx = Some(cur - 1);
            }
        }
    }
}

#[derive(Debug, Clone)]
struct FlatTreeRow {
    path: PathBuf,
    name: String,
    is_dir: bool,
    depth: usize,
    repo_root: Option<RepoId>,
    is_truncation_placeholder: bool,
    expanded: bool,
}

fn flatten_tree_rows(tree: &[FileTreeNode]) -> Vec<FlatTreeRow> {
    flatten_visible_nodes(tree)
        .into_iter()
        .map(|n| FlatTreeRow {
            path: n.path.clone(),
            name: n.name.clone(),
            is_dir: n.is_dir,
            depth: n.depth,
            repo_root: n.repo_root.clone(),
            is_truncation_placeholder: n.is_truncation_placeholder,
            expanded: n.expanded,
        })
        .collect()
}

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

impl Default for WorkspaceRuntime {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            exclude_dirs: Vec::new(),
            discovery: WorkspaceDiscovery::default(),
            repo_summaries: HashMap::new(),
            file_tree: Vec::new(),
            visible_rows: Vec::new(),
            file_index: Arc::new(Vec::new()),
            last_repo_id: None,
        }
    }
}

impl WorkspaceRuntime {
    fn rebuild_visible_rows(&mut self) {
        self.visible_rows = flatten_tree_rows(&self.file_tree);
    }
}

pub struct WorkbenchWindow {
    config_path: PathBuf,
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
    split_open: bool,
    active_pane: PaneSide,
    left_pane: PaneState,
    right_pane: PaneState,

    search_view: Entity<ContentSearchView>,
    quick_open: Option<Entity<QuickOpenModal>>,
    _quick_open_sub: Option<Subscription>,
    settings_modal: Option<Entity<SettingsModal>>,
    _settings_sub: Option<Subscription>,

    watcher: Option<WorkspaceWatcher>,
    watcher_mode: Option<WatchMode>,
    _watcher_task: Option<Task<()>>,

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
        let appearance = apply_appearance(&config.ui, Some(window), cx);
        let colors = appearance.colors;
        let git_service = Arc::new(GitService::new(config.git.max_diff_file_bytes));

        let active_workspace_id = session_state
            .active_workspace_id
            .clone()
            .filter(|id| config.workspaces.iter().any(|w| &w.id == id))
            .or_else(|| config.workspaces.first().map(|w| w.id.clone()))
            .unwrap_or_default();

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
                let target = if *split_right {
                    PaneSide::Right
                } else {
                    this.active_pane
                };
                this.open_document(path.clone(), Some(target), true, Some(*line_number), window, cx);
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

        let appearance_sub = cx.observe_window_appearance(window, |this, window, cx| {
            if this.config.ui.theme == ThemeMode::System {
                this.apply_appearance_everywhere(window, cx);
            }
        });

        let sidebar_open = session_state.sidebar_open;
        let mut wb = Self {
            config_path,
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
            split_open: false,
            active_pane: PaneSide::Left,
            left_pane: PaneState::default(),
            right_pane: PaneState::default(),
            search_view,
            quick_open: None,
            _quick_open_sub: None,
            settings_modal: None,
            _settings_sub: None,
            watcher: None,
            watcher_mode: None,
            _watcher_task: None,
            toast_message: None,
            _toast_task: None,
            workspace_gen: Arc::new(AtomicU64::new(0)),
            index_gen: Arc::new(AtomicU64::new(0)),
            tree_scroll: UniformListScrollHandle::new(),
            window_frame: WindowFrame::default(),
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![search_sub, appearance_sub],
        };

        // Ensure global shortcuts (Ctrl+P, Ctrl+G, Ctrl+Shift+F, Ctrl+1..9) work immediately on startup.
        window.focus(&wb.focus_handle, cx);

        // Pre-warm dirty summaries for inactive workspaces lightly in background, and fully load active workspace.
        if !active_workspace_id.is_empty() {
            wb.load_workspace(active_workspace_id, true, window, cx);
        }
        wb.preload_rail_dirty_dots(window, cx);
        wb
    }

    fn show_toast(&mut self, msg: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) {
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

    fn active_ws_config(&self) -> Option<&WorkspaceConfig> {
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

    fn pane(&self, side: PaneSide) -> &PaneState {
        match side {
            PaneSide::Left => &self.left_pane,
            PaneSide::Right => &self.right_pane,
        }
    }

    fn pane_mut(&mut self, side: PaneSide) -> &mut PaneState {
        match side {
            PaneSide::Left => &mut self.left_pane,
            PaneSide::Right => &mut self.right_pane,
        }
    }

    fn persist_current_workspace_session(&mut self, window: &Window) {
        if !self.active_workspace_id.is_empty() {
            let last_repo = self
                .active_runtime()
                .and_then(|rt| rt.last_repo_id.as_ref().map(|r| r.0.clone()));
            let ws_state = WorkspaceSessionState {
                last_repo_id: last_repo,
                split_open: self.split_open,
                active_pane: self.active_pane.as_str().to_string(),
                left_tabs: self.left_pane.tabs.iter().map(TabItem::to_persisted).collect(),
                left_active_tab: self.left_pane.active_idx,
                right_tabs: self
                    .right_pane
                    .tabs
                    .iter()
                    .map(TabItem::to_persisted)
                    .collect(),
                right_active_tab: self.right_pane.active_idx,
                dock_layout: None,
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

        if let Err(err) = save_session_state(&self.state_path, &self.session_state) {
            warn!("failed to save state.json: {err}");
        }
    }

    fn switch_workspace(&mut self, ws_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_workspace_id == ws_id {
            return;
        }
        self.persist_current_workspace_session(window);
        self.active_workspace_id = ws_id.clone();
        self.left_pane = PaneState::default();
        self.right_pane = PaneState::default();
        self.split_open = false;
        self.active_pane = PaneSide::Left;
        self.load_workspace(ws_id, true, window, cx);
        cx.notify();
    }

    fn load_workspace(
        &mut self,
        ws_id: String,
        restore_tabs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_cfg) = self.config.workspaces.iter().find(|w| w.id == ws_id).cloned() else {
            return;
        };
        let gen = self.workspace_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let gen_counter = Arc::clone(&self.workspace_gen);
        let discovery_cfg = self.config.discovery.clone();
        let git_service = Arc::clone(&self.git_service);
        let debounce_ms = self.config.git.watch_debounce_ms;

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

                    let watcher = WorkspaceWatcher::start(
                        &roots,
                        discovery.repos.clone(),
                        exclude_dirs.clone(),
                        debounce_ms,
                    )
                    .ok();

                    (roots, exclude_dirs, discovery, summaries, file_tree, file_index, watcher)
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let (roots, exclude_dirs, discovery, summaries, file_tree, file_index, watcher) = loaded;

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

                // Install active workspace watcher and background event consumer loop
                wb.install_watcher(watcher, window, cx);

                if restore_tabs {
                    wb.restore_or_open_default_tabs(saved_ws_state, window, cx);
                } else {
                    wb.sync_graph_tabs_repo_options(cx);
                }
                wb.sync_watcher_open_files();
                cx.notify();
            });
        })
        .detach();
    }

    fn preload_rail_dirty_dots(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let other_workspaces: Vec<WorkspaceConfig> = self
            .config
            .workspaces
            .iter()
            .filter(|w| w.id != self.active_workspace_id)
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
                    wb.runtimes.entry(ws_id).or_insert_with(|| WorkspaceRuntime {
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

    fn install_watcher(
        &mut self,
        watcher: Option<WorkspaceWatcher>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._watcher_task = None;
        self.watcher_mode = watcher.as_ref().map(|w| w.mode);
        let receiver = watcher.as_ref().map(|w| w.receiver.clone());
        self.watcher = watcher;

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
                self.refresh_repo_summaries(repo_ids.clone(), true, window, cx);
            }
            WatchSignal::WorktreeChanged { repo_ids, .. } => {
                self.refresh_repo_summaries(repo_ids, true, window, cx);
            }
            WatchSignal::TreeChanged { parent_dirs } => {
                if let Some(rt) = self.active_runtime_mut() {
                    let repo_map: HashMap<PathBuf, RepoId> = rt
                        .discovery
                        .repos
                        .iter()
                        .map(|r| (r.root_path.clone(), r.id.clone()))
                        .collect();
                    let excl: HashSet<String> = rt.exclude_dirs.iter().cloned().collect();
                    let primary_root = if rt.roots.len() == 1 {
                        Some(rt.roots[0].path.as_path())
                    } else {
                        None
                    };
                    for dir in parent_dirs {
                        refresh_dir_node(&mut rt.file_tree, primary_root, &dir, &repo_map, &excl);
                    }
                    rt.rebuild_visible_rows();
                }
                // Refresh Ctrl+P file index in background so newly created/deleted files appear immediately.
                self.refresh_active_file_index(window, cx);
                cx.notify();
            }
            WatchSignal::OpenFileModified { paths } => {
                for pane in [&self.left_pane, &self.right_pane] {
                    for tab in &pane.tabs {
                        if let TabItem::Document { path, view, .. } = tab {
                            let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                            if paths.iter().any(|p| p == &canonical || p == path) {
                                view.update(cx, |doc, cx| {
                                    doc.handle_external_disk_change(window, cx);
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    fn refresh_active_file_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            let file_index = cx
                .background_executor()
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

    fn refresh_repo_summaries(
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
                    for pane in [&wb.left_pane, &wb.right_pane] {
                        for tab in &pane.tabs {
                            if let TabItem::GitGraph { repo_id, view, .. } = tab {
                                if updated_ids.contains(repo_id) {
                                    view.update(cx, |gv, cx| gv.reload_graph(window, cx));
                                }
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn restore_or_open_default_tabs(
        &mut self,
        saved: Option<WorkspaceSessionState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut restored_any = false;
        if let Some(ws_state) = saved {
            for tab in ws_state.left_tabs {
                match tab {
                    PersistedTab::GitGraph { repo_id } => {
                        let rid = RepoId(repo_id);
                        if self.active_runtime().and_then(|r| r.discovery.repo_by_id(&rid)).is_some() {
                            self.open_repo_graph(rid, Some(PaneSide::Left), window, cx);
                            restored_any = true;
                        }
                    }
                    PersistedTab::Document { path } if path.is_file() => {
                        self.open_document(path, Some(PaneSide::Left), false, None, window, cx);
                        restored_any = true;
                    }
                    _ => {}
                }
            }
            if let Some(idx) = ws_state.left_active_tab {
                if idx < self.left_pane.tabs.len() {
                    self.left_pane.active_idx = Some(idx);
                }
            }

            for tab in ws_state.right_tabs {
                match tab {
                    PersistedTab::GitGraph { repo_id } => {
                        let rid = RepoId(repo_id);
                        if self.active_runtime().and_then(|r| r.discovery.repo_by_id(&rid)).is_some() {
                            self.open_repo_graph(rid, Some(PaneSide::Right), window, cx);
                            restored_any = true;
                        }
                    }
                    PersistedTab::Document { path } if path.is_file() => {
                        self.open_document(path, Some(PaneSide::Right), false, None, window, cx);
                        restored_any = true;
                    }
                    _ => {}
                }
            }
            if let Some(idx) = ws_state.right_active_tab {
                if idx < self.right_pane.tabs.len() {
                    self.right_pane.active_idx = Some(idx);
                }
            }
            self.split_open = ws_state.split_open && !self.right_pane.tabs.is_empty();
            self.active_pane = if ws_state.active_pane == "right" && self.split_open {
                PaneSide::Right
            } else {
                PaneSide::Left
            };
        }

        if !restored_any {
            let first_repo = self
                .active_runtime()
                .and_then(|rt| rt.discovery.repos.first().map(|r| r.id.clone()));
            if let Some(rid) = first_repo {
                self.open_repo_graph(rid, Some(PaneSide::Left), window, cx);
            } else {
                // Pure document workspace: open first README/markdown or first file if present
                let first_doc = self.active_runtime().and_then(|rt| {
                    rt.file_index
                        .iter()
                        .find(|f| f.file_name.eq_ignore_ascii_case("README.md"))
                        .or_else(|| rt.file_index.first())
                        .map(|f| f.path.clone())
                });
                if let Some(path) = first_doc {
                    self.open_document(path, Some(PaneSide::Left), false, None, window, cx);
                }
            }
        }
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

    fn sync_graph_tabs_repo_options(&self, cx: &mut Context<Self>) {
        let opts = self.repo_options();
        for pane in [&self.left_pane, &self.right_pane] {
            for tab in &pane.tabs {
                if let TabItem::GitGraph { view, .. } = tab {
                    view.update(cx, |gv, cx| gv.update_available_repos(opts.clone(), cx));
                }
            }
        }
    }

    fn sync_watcher_open_files(&self) {
        if let Some(watcher) = &self.watcher {
            let mut paths = Vec::new();
            for pane in [&self.left_pane, &self.right_pane] {
                for tab in &pane.tabs {
                    if let TabItem::Document { path, .. } = tab {
                        paths.push(path.clone());
                    }
                }
            }
            watcher.set_open_files(paths);
        }
    }

    fn is_repo_graph_visible(&self, repo_id: &RepoId) -> bool {
        let left_match = self
            .left_pane
            .active_tab()
            .and_then(TabItem::graph_repo_id)
            == Some(repo_id);
        let right_match = self.split_open
            && self
                .right_pane
                .active_tab()
                .and_then(TabItem::graph_repo_id)
                == Some(repo_id);
        left_match || right_match
    }

    fn resolve_context_repo_id(&self, cx: &App) -> Option<RepoId> {
        if let Some(tab) = self.pane(self.active_pane).active_tab() {
            match tab {
                TabItem::GitGraph { repo_id, .. } => return Some(repo_id.clone()),
                TabItem::Document { view, .. } => {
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

    fn open_repo_graph(
        &mut self,
        repo_id: RepoId,
        target_pane: Option<PaneSide>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane_side = target_pane.unwrap_or(self.active_pane);
        if pane_side == PaneSide::Right && !self.split_open {
            self.split_open = true;
        }
        let tab_id = format!("graph:{}", repo_id.0);
        if let Some(existing_idx) = self.pane(pane_side).find_tab_idx(&tab_id) {
            self.pane_mut(pane_side).active_idx = Some(existing_idx);
            self.active_pane = pane_side;
            if let Some(rt) = self.active_runtime_mut() {
                rt.last_repo_id = Some(repo_id);
            }
            cx.notify();
            return;
        }

        let Some((repo, children, opts)) = self.active_runtime().and_then(|rt| {
            let repo = rt.discovery.repo_by_id(&repo_id)?.clone();
            let children = rt.discovery.child_repo_roots(&repo_id);
            Some((repo, children, self.repo_options()))
        }) else {
            return;
        };

        if let Some(rt) = self.active_runtime_mut() {
            rt.last_repo_id = Some(repo_id.clone());
        }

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

        let sub = cx.subscribe_in(&view, window, move |wb, gv, ev, window, cx| match ev {
            GitGraphEvent::SwitchRepo(new_rid) => {
                wb.switch_graph_view_repo(pane_side, gv.clone(), new_rid.clone(), window, cx);
            }
            GitGraphEvent::OpenFileForEdit { path } => {
                wb.open_document(path.clone(), Some(pane_side.opposite()), true, None, window, cx);
            }
            GitGraphEvent::Toast(msg) => wb.show_toast(msg.clone(), window, cx),
        });

        let pane = self.pane_mut(pane_side);
        pane.tabs.push(TabItem::GitGraph {
            id: tab_id,
            repo_id,
            title,
            view,
            _sub: sub,
        });
        pane.active_idx = Some(pane.tabs.len() - 1);
        self.active_pane = pane_side;
        cx.notify();
    }

    fn switch_graph_view_repo(
        &mut self,
        pane_side: PaneSide,
        gv: Entity<GitGraphView>,
        new_repo_id: RepoId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new_tab_id = format!("graph:{}", new_repo_id.0);
        if let Some(existing_idx) = self.pane(pane_side).find_tab_idx(&new_tab_id) {
            self.pane_mut(pane_side).active_idx = Some(existing_idx);
            if let Some(rt) = self.active_runtime_mut() {
                rt.last_repo_id = Some(new_repo_id);
            }
            cx.notify();
            return;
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
        let pane = self.pane_mut(pane_side);
        if let Some(TabItem::GitGraph {
            id, repo_id, title, ..
        }) = pane.tabs.iter_mut().find(|t| match t {
            TabItem::GitGraph { view, .. } => view == &gv,
            _ => false,
        }) {
            *id = new_tab_id;
            *repo_id = new_repo_id;
            *title = new_title;
        }
        cx.notify();
    }

    fn toggle_repo_graph(&mut self, repo_id: RepoId, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane(self.active_pane);
        if let Some(active_idx) = pane.active_idx {
            if pane.tabs.get(active_idx).and_then(TabItem::graph_repo_id) == Some(&repo_id) {
                self.close_tab(self.active_pane, active_idx, cx);
                return;
            }
        }
        self.open_repo_graph(repo_id, Some(self.active_pane), window, cx);
    }

    fn toggle_global_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane(self.active_pane);
        if let Some(active_idx) = pane.active_idx {
            if pane.tabs.get(active_idx).is_some_and(TabItem::is_graph) {
                self.close_tab(self.active_pane, active_idx, cx);
                return;
            }
        }
        if let Some(rid) = self.resolve_context_repo_id(cx) {
            self.open_repo_graph(rid, Some(self.active_pane), window, cx);
        } else {
            self.show_toast("当前工作区未发现 Git 仓库", window, cx);
        }
    }

    fn open_document(
        &mut self,
        path: PathBuf,
        target_pane: Option<PaneSide>,
        force_edit: bool,
        jump_line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane_side = target_pane.unwrap_or(self.active_pane);
        if pane_side == PaneSide::Right && !self.split_open {
            self.split_open = true;
        }
        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        let tab_id = format!("doc:{}", canonical.display());

        if let Some(existing_idx) = self.pane(pane_side).find_tab_idx(&tab_id) {
            self.pane_mut(pane_side).active_idx = Some(existing_idx);
            self.active_pane = pane_side;
            if let Some(ln) = jump_line {
                if let Some(TabItem::Document { view, .. }) = self.pane(pane_side).tabs.get(existing_idx) {
                    view.update(cx, |doc, cx| doc.jump_to_line(ln, force_edit, window, cx));
                }
            }
            cx.notify();
            return;
        }

        let (rel_path, repo_id, repo_name) = self
            .active_runtime()
            .map(|rt| {
                let rel = rt
                    .roots
                    .iter()
                    .find_map(|r| canonical.strip_prefix(&r.path).ok())
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|| canonical.to_string_lossy().into_owned());
                let rid = resolve_repo_for_path(&rt.discovery.repos, &canonical);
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
        let path_for_doc = canonical.clone();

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

        let sub = cx.subscribe_in(&view, window, move |wb, _, ev, window, cx| match ev {
            DocumentEvent::Saved { path } => {
                let cfg_canon =
                    std::fs::canonicalize(&wb.config_path).unwrap_or_else(|_| wb.config_path.clone());
                let saved_canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                if saved_canon == cfg_canon || path == &wb.config_path {
                    wb.hot_reload_config(window, cx);
                }
            }
            DocumentEvent::OpenRepoGraph(rid) => {
                wb.open_repo_graph(rid.clone(), Some(pane_side.opposite()), window, cx);
            }
            DocumentEvent::Toast(msg) => wb.show_toast(msg.clone(), window, cx),
        });

        let pane = self.pane_mut(pane_side);
        pane.tabs.push(TabItem::Document {
            id: tab_id,
            path: canonical,
            title,
            view,
            _sub: sub,
        });
        pane.active_idx = Some(pane.tabs.len() - 1);
        self.active_pane = pane_side;
        self.sync_watcher_open_files();
        cx.notify();
    }

    fn hot_reload_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match load_config(&self.config_path) {
            Ok(mut new_cfg) => {
                new_cfg.sanitize();
                self.apply_config_in_memory(new_cfg, true, None, window, cx);
                if let Some(modal) = &self.settings_modal {
                    let cfg = self.config.clone();
                    let app = self.appearance.clone();
                    modal.update(cx, |m, cx| m.sync_config(cfg, app, window, cx));
                }
                self.show_toast("config.toml 已热重载", window, cx);
            }
            Err(err) => {
                self.show_toast(format!("config.toml 解析失败: {err}"), window, cx);
            }
        }
    }

    fn apply_and_save_config(
        &mut self,
        mut new_cfg: AppConfig,
        reload_active_workspace: bool,
        activate_workspace_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        new_cfg.sanitize();
        if let Err(err) = save_config(&self.config_path, &new_cfg) {
            warn!("failed to save config.toml: {err}");
            self.show_toast(format!("保存 config.toml 失败: {err}"), window, cx);
            return;
        }
        self.apply_config_in_memory(
            new_cfg,
            reload_active_workspace,
            activate_workspace_id,
            window,
            cx,
        );
    }

    fn apply_config_in_memory(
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

        self.config = new_cfg;
        let valid_ids: HashSet<String> = self
            .config
            .workspaces
            .iter()
            .map(|w| w.id.clone())
            .collect();
        self.runtimes.retain(|k, _| valid_ids.contains(k));

        if diff_limit_changed {
            self.git_service = Arc::new(GitService::new(self.config.git.max_diff_file_bytes));
        }
        if diff_limit_changed || page_size_changed {
            let svc = Arc::clone(&self.git_service);
            let page_size = self.config.git.commit_page_size;
            for pane in [&self.left_pane, &self.right_pane] {
                for tab in &pane.tabs {
                    if let TabItem::GitGraph { view, .. } = tab {
                        view.update(cx, |v, cx| {
                            v.update_git_preferences(Arc::clone(&svc), page_size, cx);
                        });
                    }
                }
            }
        }

        self.apply_appearance_everywhere(window, cx);

        if let Some(target_id) = activate_workspace_id {
            if valid_ids.contains(&target_id) {
                self.active_workspace_id = target_id.clone();
                self.load_workspace(target_id, false, window, cx);
                self.preload_rail_dirty_dots(window, cx);
                return;
            }
        }

        if !valid_ids.contains(&self.active_workspace_id) {
            if let Some(first) = self.config.workspaces.first() {
                self.active_workspace_id = first.id.clone();
                let id = self.active_workspace_id.clone();
                self.load_workspace(id, false, window, cx);
            } else {
                self.active_workspace_id.clear();
                self.watcher = None;
                self.watcher_mode = None;
                self._watcher_task = None;
            }
        } else if reload_active_workspace && !self.active_workspace_id.is_empty() {
            let active_id = self.active_workspace_id.clone();
            self.load_workspace(active_id, false, window, cx);
        }

        self.preload_rail_dirty_dots(window, cx);
        cx.notify();
    }

    fn close_tab(&mut self, side: PaneSide, idx: usize, cx: &mut Context<Self>) {
        self.pane_mut(side).close_tab(idx);
        if side == PaneSide::Right && self.right_pane.tabs.is_empty() {
            self.split_open = false;
            self.active_pane = PaneSide::Left;
        }
        self.sync_watcher_open_files();
        cx.notify();
    }

    fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.split_open = !self.split_open;
        if self.split_open && self.right_pane.tabs.is_empty() {
            // Populate right pane with a useful second repo or first document
            let left_repo = self
                .left_pane
                .active_tab()
                .and_then(TabItem::graph_repo_id)
                .cloned();
            let second_repo = self.active_runtime().and_then(|rt| {
                rt.discovery
                    .repos
                    .iter()
                    .find(|r| Some(&r.id) != left_repo.as_ref())
                    .or_else(|| rt.discovery.repos.first())
                    .map(|r| r.id.clone())
            });
            if let Some(rid) = second_repo {
                self.open_repo_graph(rid, Some(PaneSide::Right), window, cx);
            }
        }
        if !self.split_open {
            self.active_pane = PaneSide::Left;
        }
        cx.notify();
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        self.show_toast(format!("UI 缩放：{pct}%"), window, cx);
    }

    fn apply_appearance_everywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.appearance = apply_appearance(&self.config.ui, Some(window), cx);
        self.colors = self.appearance.colors;
        let app = self.appearance.clone();
        self.search_view
            .update(cx, |sv, cx| sv.set_appearance(app.clone(), cx));
        if let Some(qo) = &self.quick_open {
            qo.update(cx, |q, cx| q.set_appearance(app.clone(), cx));
        }
        for pane in [&self.left_pane, &self.right_pane] {
            for tab in &pane.tabs {
                match tab {
                    TabItem::GitGraph { view, .. } => {
                        view.update(cx, |v, cx| v.set_appearance(app.clone(), cx))
                    }
                    TabItem::Document { view, .. } => {
                        view.update(cx, |v, cx| v.set_appearance(app.clone(), cx))
                    }
                }
            }
        }
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |m, cx| m.set_appearance(app, cx));
        }
        cx.notify();
    }

    fn open_settings(
        &mut self,
        initial_section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                wb.apply_and_save_config(
                    (**config).clone(),
                    *reload_active_workspace,
                    activate_workspace_id.clone(),
                    window,
                    cx,
                );
            }
            SettingsEvent::OpenRawConfig => {
                wb.settings_modal = None;
                wb._settings_sub = None;
                let p = wb.config_path.clone();
                wb.open_document(p, Some(wb.active_pane), true, None, window, cx);
            }
            SettingsEvent::ReloadFromDisk => {
                wb.hot_reload_config(window, cx);
            }
            SettingsEvent::Close => {
                wb.settings_modal = None;
                wb._settings_sub = None;
                window.focus(&wb.focus_handle, cx);
                cx.notify();
            }
        });
        self.settings_modal = Some(modal);
        self._settings_sub = Some(sub);
        cx.notify();
    }

    fn prompt_quick_add_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("选择工作区文件夹".into()),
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
                        wb.apply_and_save_config(new_cfg, true, Some(id), window, cx);
                        wb.show_toast("已添加工作区并保存至 config.toml", window, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                let target = if *split_right {
                    PaneSide::Right
                } else {
                    wb.active_pane
                };
                wb.open_document(path.clone(), Some(target), false, None, window, cx);
            }
        });
        self.quick_open = Some(modal);
        self._quick_open_sub = Some(sub);
        cx.notify();
    }

    fn open_content_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = true;
        self.sidebar_mode = SidebarMode::ContentSearch;
        self.search_view
            .update(cx, |sv, cx| sv.focus_query(window, cx));
        cx.notify();
    }

    fn handle_workspace_replace_all(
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
                self.show_toast(format!("替换正则错误: {err}"), window, cx);
                return;
            }
        };

        // 1. Update open dirty documents in-memory (preserving Undo)
        let mut open_dirty_paths = HashSet::new();
        let mut in_mem_count = 0usize;
        let mut in_mem_files = 0usize;
        for pane in [&self.left_pane, &self.right_pane] {
            for tab in &pane.tabs {
                if let TabItem::Document { path, view, .. } = tab {
                    if view.read(cx).is_dirty() {
                        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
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
            }
        }

        // 2. Replace non-dirty disk files in background
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    replace_in_files(&target_paths, &open_dirty_paths, &query, &replacement)
                })
                .await;

            let _ = this.update_in(cx, |wb, window, cx| {
                match res {
                    Ok(summary) => {
                        let total_files = summary.files_modified + in_mem_files;
                        let total_rep = summary.replacements + in_mem_count;
                        wb.show_toast(
                            format!("已完成全局替换：{total_files} 个文件，共 {total_rep} 处"),
                            window,
                            cx,
                        );
                        wb.search_view
                            .update(cx, |sv, cx| sv.trigger_search(window, cx));
                    }
                    Err(err) => {
                        wb.show_toast(format!("替换失败: {err}"), window, cx);
                    }
                }
                cx.notify();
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
            self.switch_workspace(id, window, cx);
        }
    }

    /* ---------- Renderers ---------- */

    fn render_titlebar(&self, is_fullscreen: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let ws_name = self
            .active_ws_config()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| "未配置工作区".to_string());
        let ws_path = self
            .active_ws_config()
            .map(WorkspaceConfig::display_path)
            .unwrap_or_default();
        let active_is_graph = self
            .pane(self.active_pane)
            .active_tab()
            .is_some_and(TabItem::is_graph);

        let drag_middle = self.window_frame.drag_region(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(c.foreground))
                        .child("GitVein"),
                )
                .child(div().text_color(rgb(c.muted_foreground)).child("/"))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(c.foreground))
                        .child(ws_name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(c.muted_foreground))
                        .pl_1()
                        .child(ws_path),
                ),
        );

        let titlebar_pl = if cfg!(target_os = "macos") && !is_fullscreen {
            px(78.0_f32.max(self.appearance.scale(78.0)))
        } else {
            px(self.appearance.scale(8.0))
        };
        let tb_btn = px(self.appearance.scale(24.0));

        div()
            .h(px(self.appearance.titlebar_height()))
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.sidebar))
            .border_b_1()
            .border_color(rgb(c.border))
            .pl(titlebar_pl)
            .pr_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("titlebar-toggle-sidebar")
                            .size(tb_btn)
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(if self.sidebar_open {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .hover(move |s| s.bg(rgb(c.card)).text_color(rgb(c.foreground)))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_open = !this.sidebar_open;
                                cx.notify();
                            }))
                            .child("◧"),
                    )
                    .child(drag_middle),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("titlebar-toggle-graph")
                            .size(tb_btn)
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if active_is_graph {
                                rgb(c.primary)
                            } else {
                                gpui::transparent_black().into()
                            })
                            .bg(if active_is_graph {
                                GitVeinColors::with_alpha(c.primary, 0.2)
                            } else {
                                gpui::transparent_black()
                            })
                            .text_color(if active_is_graph {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .hover(move |s| s.bg(rgb(c.card)).text_color(rgb(c.foreground)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_global_graph(window, cx);
                            }))
                            .child("⎇"),
                    )
                    .child(
                        div()
                            .id("titlebar-toggle-split")
                            .size(tb_btn)
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if self.split_open {
                                rgb(c.primary)
                            } else {
                                gpui::transparent_black().into()
                            })
                            .bg(if self.split_open {
                                GitVeinColors::with_alpha(c.primary, 0.2)
                            } else {
                                gpui::transparent_black()
                            })
                            .text_color(if self.split_open {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .hover(move |s| s.bg(rgb(c.card)).text_color(rgb(c.foreground)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_split(window, cx);
                            }))
                            .child("◫"),
                    )
                    .when_some(
                        {
                            let wb_for_close = cx.entity().clone();
                            self.window_frame.render_csd_controls(c, move |window, cx| {
                                wb_for_close.update(cx, |wb, _| {
                                    wb.persist_current_workspace_session(window);
                                });
                            })
                        },
                        |this, controls| this.child(controls),
                    ),
            )
    }

    fn render_workspace_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let rail_w = px(self.appearance.rail_width());
        let btn_sz = px(self.appearance.scale(34.0));
        div()
            .w(rail_w)
            .flex_shrink_0()
            .h_full()
            .bg(rgb(c.sidebar))
            .border_r_1()
            .border_color(rgb(c.border))
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .children(self.config.workspaces.iter().enumerate().map(|(i, ws)| {
                        let is_active = ws.id == self.active_workspace_id;
                        let short = ws.effective_short_label();
                        let ws_id = ws.id.clone();
                        let has_dirty = self
                            .runtimes
                            .get(&ws.id)
                            .is_some_and(|rt| rt.repo_summaries.values().any(|s| s.dirty_count > 0));
                        div()
                            .id(("ws-rail", i))
                            .relative()
                            .size(btn_sz)
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(if is_active { rgb(c.primary) } else { rgb(c.border) })
                            .bg(if is_active {
                                rgb(c.primary)
                            } else {
                                rgb(c.card)
                            })
                            .text_color(if is_active {
                                rgb(c.primary_foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .hover(move |s| {
                                if !is_active {
                                    s.border_color(rgb(c.primary)).text_color(rgb(c.foreground))
                                } else {
                                    s
                                }
                            })
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.switch_workspace(ws_id.clone(), window, cx);
                            }))
                            .child(short)
                            .when(has_dirty, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(-2.0))
                                        .right(px(-2.0))
                                        .size(px(8.0))
                                        .rounded_full()
                                        .bg(rgb(c.warning))
                                        .border_1()
                                        .border_color(rgb(c.sidebar)),
                                )
                            })
                    }))
                    .child(
                        div()
                            .id("rail-add-workspace")
                            .size(btn_sz)
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(rgb(c.border))
                            .bg(gpui::transparent_black())
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |s| {
                                s.border_color(rgb(c.primary))
                                    .bg(rgb(c.card))
                                    .text_color(rgb(c.foreground))
                            })
                            .text_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.prompt_quick_add_workspace(window, cx);
                            }))
                            .child("+"),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("rail-toggle-theme")
                            .size(btn_sz)
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .hover(move |s| {
                                s.border_color(rgb(c.border))
                                    .bg(rgb(c.card))
                                    .text_color(rgb(c.foreground))
                            })
                            .text_color(rgb(c.muted_foreground))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_theme(window, cx);
                            }))
                            .child("◐"),
                    )
                    .child(
                        div()
                            .id("rail-open-config")
                            .size(btn_sz)
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .hover(move |s| {
                                s.border_color(rgb(c.border))
                                    .bg(rgb(c.card))
                                    .text_color(rgb(c.foreground))
                            })
                            .text_color(rgb(c.muted_foreground))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(SettingsSection::Appearance, window, cx);
                            }))
                            .child("⚙"),
                    ),
            )
    }

    fn render_repo_pill(
        &self,
        id_prefix: &'static str,
        split_prefix: &'static str,
        idx: usize,
        repo_id: &RepoId,
        entity: Entity<WorkbenchWindow>,
    ) -> impl IntoElement {
        let c = self.colors;
        let summary = self
            .active_runtime()
            .and_then(|rt| rt.repo_summaries.get(repo_id));
        let branch = summary
            .map(|s| s.head_label.clone())
            .unwrap_or_else(|| "git".to_string());
        let dirty = summary.map_or(0, |s| s.dirty_count);
        let active = self.is_repo_graph_visible(repo_id);
        let rid_toggle = repo_id.clone();
        let rid_split = repo_id.clone();
        let ent_toggle = entity.clone();
        let ent_split = entity;
        let pill_h = px(self.appearance.scale(20.0));
        let branch_max_w = px(self.appearance.scale(66.0));

        div()
            .ml_auto()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .child(
                div()
                    .id((id_prefix, idx))
                    .h(pill_h)
                    .px_1p5()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(if active {
                        GitVeinColors::with_alpha(c.primary, 0.72)
                    } else {
                        rgb(c.border).into()
                    })
                    .bg(if active {
                        GitVeinColors::with_alpha(c.primary, 0.22)
                    } else {
                        rgb(c.card).into()
                    })
                    .text_color(if active {
                        rgb(c.foreground)
                    } else {
                        rgb(c.muted_foreground)
                    })
                    .hover(move |s| s.border_color(rgb(c.primary)).text_color(rgb(c.foreground)))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        let rid = rid_toggle.clone();
                        ent_toggle.update(cx, |this, cx| {
                            this.toggle_repo_graph(rid, window, cx);
                        });
                    })
                    .child("⎇")
                    .child(div().max_w(branch_max_w).truncate().child(branch))
                    .when(dirty > 0, |d| {
                        d.child(
                            div()
                                .text_color(rgb(c.warning))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(format!("~{dirty}")),
                        )
                    }),
            )
            .child(
                div()
                    .id((split_prefix, idx))
                    .h(pill_h)
                    .px_1()
                    .rounded(px(4.0))
                    .bg(rgb(c.background))
                    .border_1()
                    .border_color(rgb(c.border))
                    .text_color(rgb(c.muted_foreground))
                    .hover(move |s| s.border_color(rgb(c.primary)).text_color(rgb(c.foreground)))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        let rid = rid_split.clone();
                        ent_split.update(cx, |this, cx| {
                            this.open_repo_graph(rid, Some(PaneSide::Right), window, cx);
                        });
                    })
                    .child("◫"),
            )
    }

    fn render_file_tree_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let ws_root_label = self
            .active_runtime()
            .and_then(|rt| rt.roots.first())
            .map(|r| format!("{}/", r.display_name))
            .or_else(|| self.active_ws_config().map(|w| w.name.clone()))
            .unwrap_or_else(|| "工作区".to_string());
        let root_repo_id = self
            .active_runtime()
            .and_then(|rt| rt.discovery.root_repo_id.clone());
        let repo_count = self
            .active_runtime()
            .map_or(0, |rt| rt.discovery.repos.len());
        let dirty_repos = self.active_runtime().map_or(0, |rt| {
            rt.repo_summaries
                .values()
                .filter(|s| s.dirty_count > 0)
                .count()
        });
        let excluded_count = self
            .active_runtime()
            .map_or(0, |rt| rt.exclude_dirs.len());
        let row_count = self
            .active_runtime()
            .map_or(0, |rt| rt.visible_rows.len());
        let wb_entity = cx.entity().clone();

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_xs()
            .child(
                // Tree Header
                div()
                    .h(px(self.appearance.scale(36.0)))
                    .flex_shrink_0()
                    .px_2p5()
                    .bg(rgb(c.card))
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .truncate()
                                    .child(ws_root_label),
                            )
                            .when(root_repo_id.is_none() && repo_count > 0, |d| {
                                d.child(
                                    div()
                                        .text_color(rgb(c.muted_foreground))
                                        .flex_shrink_0()
                                        .child(format!("({repo_count} git)")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .when_some(root_repo_id.as_ref(), |this, rid| {
                                this.child(self.render_repo_pill(
                                    "root-pill",
                                    "root-pill-split",
                                    0,
                                    rid,
                                    wb_entity.clone(),
                                ))
                            })
                            .child(
                                div()
                                    .id("sidebar-open-search")
                                    .size(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |s| s.bg(rgb(c.accent)).text_color(rgb(c.foreground)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_content_search(window, cx);
                                    }))
                                    .child("⌕"),
                            )
                            .child(
                                div()
                                    .id("sidebar-refresh-ws")
                                    .size(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |s| s.bg(rgb(c.accent)).text_color(rgb(c.foreground)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let id = this.active_workspace_id.clone();
                                        if !id.is_empty() {
                                            this.load_workspace(id, false, window, cx);
                                            this.show_toast("已重新扫描工作区与 Git 状态", window, cx);
                                        }
                                    }))
                                    .child("↻"),
                            ),
                    ),
            )
            .child(if row_count == 0 {
                div()
                    .flex_1()
                    .p_4()
                    .text_color(rgb(c.muted_foreground))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child("尚未配置工作区，点击左侧 + 或打开设置中心添加文件夹 / .code-workspace")
                    .child(
                        div()
                            .id("empty-open-settings")
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(5.0))
                            .bg(rgb(c.primary))
                            .text_color(rgb(c.primary_foreground))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(SettingsSection::Workspaces, window, cx);
                            }))
                            .child("打开设置 / 添加工作区"),
                    )
                    .child(
                        div()
                            .id("empty-open-config")
                            .px_2()
                            .py_1()
                            .rounded(px(4.0))
                            .bg(rgb(c.card))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |s| s.text_color(rgb(c.foreground)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                let p = this.config_path.clone();
                                this.open_document(
                                    p,
                                    Some(this.active_pane),
                                    true,
                                    None,
                                    window,
                                    cx,
                                );
                            }))
                            .child("编辑 config.toml"),
                    )
                    .into_any_element()
            } else {
                // Virtualized file tree body (26px fixed row height via `uniform_list`)
                let ent_list = wb_entity.clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .px_1p5()
                    .py_1()
                    .flex()
                    .flex_col()
                    .child(
                        uniform_list("file-tree-list", row_count, move |range, _window, cx| {
                            let wb = ent_list.read(cx);
                            let c = wb.colors;
                            let tree_row_h = wb.appearance.tree_row_height();
                            let indent_step = wb.appearance.scale(12.0);
                            let indent_base = wb.appearance.scale(6.0);
                            let chevron_w = wb.appearance.scale(12.0);
                            let file_pad = wb.appearance.scale(14.0);
                            let active_left_doc = wb
                                .left_pane
                                .active_tab()
                                .and_then(TabItem::doc_path)
                                .map(Path::to_path_buf);
                            let active_right_doc = if wb.split_open {
                                wb.right_pane
                                    .active_tab()
                                    .and_then(TabItem::doc_path)
                                    .map(Path::to_path_buf)
                            } else {
                                None
                            };
                            let Some(rt) = wb.active_runtime() else {
                                return Vec::new();
                            };

                            range
                                .map(|idx| {
                                    let Some(node) = rt.visible_rows.get(idx) else {
                                        return div().h(px(tree_row_h)).into_any_element();
                                    };
                                    let indent = (node.depth as f32) * indent_step + indent_base;
                                    if node.is_truncation_placeholder {
                                        return div()
                                            .h(px(tree_row_h))
                                            .pl(px(indent + chevron_w))
                                            .flex()
                                            .items_center()
                                            .text_color(rgb(c.warning))
                                            .child(node.name.clone())
                                            .into_any_element();
                                    }
                                    if node.is_dir {
                                        let dir_path = node.path.clone();
                                        let repo_active = node
                                            .repo_root
                                            .as_ref()
                                            .is_some_and(|rid| wb.is_repo_graph_visible(rid));
                                        let ent_dir = ent_list.clone();
                                        div()
                                            .id(("tree-dir", idx))
                                            .h(px(tree_row_h))
                                            .w_full()
                                            .pl(px(indent))
                                            .pr_1p5()
                                            .rounded(px(4.0))
                                            .text_size(rems(0.8125))
                                            .bg(if repo_active {
                                                GitVeinColors::with_alpha(c.card, 0.8)
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .hover(move |s| {
                                                if !repo_active {
                                                    s.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                                                } else {
                                                    s
                                                }
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .cursor_pointer()
                                            .on_click(move |_, _, cx| {
                                                let p = dir_path.clone();
                                                ent_dir.update(cx, |this, cx| {
                                                    if let Some(rt) = this.active_runtime_mut() {
                                                        let repo_map: HashMap<PathBuf, RepoId> = rt
                                                            .discovery
                                                            .repos
                                                            .iter()
                                                            .map(|r| (r.root_path.clone(), r.id.clone()))
                                                            .collect();
                                                        let excl: HashSet<String> =
                                                            rt.exclude_dirs.iter().cloned().collect();
                                                        toggle_dir_node(
                                                            &mut rt.file_tree,
                                                            &p,
                                                            &repo_map,
                                                            &excl,
                                                        );
                                                        rt.rebuild_visible_rows();
                                                    }
                                                    cx.notify();
                                                });
                                            })
                                            .child(
                                                div()
                                                    .w(px(chevron_w))
                                                    .flex_shrink_0()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(if node.expanded { "▾" } else { "▸" }),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(c.foreground))
                                                    .child(node.name.clone()),
                                            )
                                            .when_some(node.repo_root.as_ref(), |d, rid| {
                                                d.child(wb.render_repo_pill(
                                                    "dir-pill",
                                                    "dir-pill-split",
                                                    idx + 1,
                                                    rid,
                                                    ent_list.clone(),
                                                ))
                                            })
                                            .into_any_element()
                                    } else {
                                        let is_open = active_left_doc.as_ref() == Some(&node.path)
                                            || active_right_doc.as_ref() == Some(&node.path);
                                        let is_md = node.name.ends_with(".md");
                                        let open_path = node.path.clone();
                                        let split_path = node.path.clone();
                                        let ent_open = ent_list.clone();
                                        let ent_split = ent_list.clone();
                                        div()
                                            .id(("tree-file", idx))
                                            .h(px(tree_row_h))
                                            .w_full()
                                            .pl(px(indent + file_pad))
                                            .pr_1p5()
                                            .rounded(px(4.0))
                                            .text_size(rems(0.8125))
                                            .bg(if is_open {
                                                rgb(c.card).into()
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .text_color(if is_open {
                                                rgb(c.foreground)
                                            } else {
                                                rgb(c.muted_foreground)
                                            })
                                            .hover(move |s| {
                                                s.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                                                    .text_color(rgb(c.foreground))
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_1()
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                let p = open_path.clone();
                                                ent_open.update(cx, |this, cx| {
                                                    this.open_document(
                                                        p,
                                                        Some(this.active_pane),
                                                        false,
                                                        None,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(format!(
                                                        "{} {}",
                                                        if is_md { "◈" } else { "◇" },
                                                        node.name
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id(("tree-file-split", idx))
                                                    .px_1()
                                                    .rounded(px(3.0))
                                                    .bg(rgb(c.background))
                                                    .border_1()
                                                    .border_color(rgb(c.border))
                                                    .text_color(rgb(c.muted_foreground))
                                                    .hover(move |s| {
                                                        s.border_color(rgb(c.primary))
                                                            .text_color(rgb(c.foreground))
                                                    })
                                                    .flex_shrink_0()
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(move |_, window, cx| {
                                                        let p = split_path.clone();
                                                        ent_split.update(cx, |this, cx| {
                                                            this.open_document(
                                                                p,
                                                                Some(PaneSide::Right),
                                                                false,
                                                                None,
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    })
                                                    .child("◫"),
                                            )
                                            .into_any_element()
                                    }
                                })
                                .collect()
                        })
                        .track_scroll(&self.tree_scroll)
                        .flex_1()
                        .min_h_0(),
                    )
                    .into_any_element()
            })
            .child(
                // Footer
                div()
                    .h(px(self.appearance.scale(26.0)))
                    .flex_shrink_0()
                    .px_2p5()
                    .border_t_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_color(rgb(c.muted_foreground))
                    .child(format!("已排除 {excluded_count} 类目录"))
                    .child(if dirty_repos > 0 {
                        format!("{repo_count} 仓 · {dirty_repos} 脏")
                    } else {
                        format!("{repo_count} 仓")
                    }),
            )
    }

    fn render_pane(&self, side: PaneSide, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let pane = self.pane(side);
        let is_focused = self.active_pane == side;
        let side_label = match side {
            PaneSide::Left => "左屏",
            PaneSide::Right => "右屏",
        };

        let active_body = match pane.active_tab() {
            Some(TabItem::GitGraph { view, .. }) => view.clone().into_any_element(),
            Some(TabItem::Document { view, .. }) => view.clone().into_any_element(),
            None => div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_xs()
                .text_color(rgb(c.muted_foreground))
                .child("点击左侧文件打开查看/编辑，或按 Ctrl+G / 点击行尾 [⎇] 打开 Git Graph")
                .into_any_element(),
        };

        div()
            .id(("pane-container", side as usize))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(c.background))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if this.active_pane != side {
                        this.active_pane = side;
                        cx.notify();
                    }
                }),
            )
            .child(
                // Tab bar
                div()
                    .h(px(self.appearance.scale(34.0)))
                    .flex_shrink_0()
                    .bg(rgb(c.sidebar))
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .px_1p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .text_size(rems(0.8125))
                    .child(
                        div()
                            .id(("pane-tabs-scroll", side as usize))
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .overflow_x_scroll()
                            .children(pane.tabs.iter().enumerate().map(|(i, tab)| {
                                let is_active = pane.active_idx == Some(i);
                                let dirty = match tab {
                                    TabItem::Document { view, .. } => view.read(cx).is_dirty(),
                                    TabItem::GitGraph { .. } => false,
                                };
                                let icon = match tab {
                                    TabItem::GitGraph { .. } => "⎇",
                                    TabItem::Document { view, .. } => {
                                        if view.read(cx).is_markdown() {
                                            "◈"
                                        } else {
                                            "◇"
                                        }
                                    }
                                };
                                let label = match tab {
                                    TabItem::GitGraph { title, .. } => format!("{title} Graph"),
                                    TabItem::Document { title, .. } => title.clone(),
                                };
                                let id_key = (side as usize) * 10_000 + i;
                                let tab_h = px(self.appearance.scale(26.0));
                                div()
                                    .id(("pane-tab", id_key))
                                    .h(tab_h)
                                    .px_2()
                                    .rounded_t(px(5.0))
                                    .border_t_1()
                                    .border_l_1()
                                    .border_r_1()
                                    .border_color(if is_active {
                                        if is_focused {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.border)
                                        }
                                    } else {
                                        gpui::transparent_black().into()
                                    })
                                    .bg(if is_active {
                                        rgb(c.background)
                                    } else {
                                        gpui::transparent_black().into()
                                    })
                                    .text_color(if is_active {
                                        rgb(c.foreground)
                                    } else {
                                        rgb(c.muted_foreground)
                                    })
                                    .hover(move |s| {
                                        if !is_active {
                                            s.bg(rgb(c.card)).text_color(rgb(c.foreground))
                                        } else {
                                            s
                                        }
                                    })
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .flex_shrink_0()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.active_pane = side;
                                        this.pane_mut(side).active_idx = Some(i);
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .text_color(if tab.is_graph() {
                                                rgb(c.primary)
                                            } else {
                                                rgb(c.muted_foreground)
                                            })
                                            .child(icon),
                                    )
                                    .child(label)
                                    .when(dirty, |d| {
                                        d.child(
                                            div()
                                                .size(px(6.0))
                                                .rounded_full()
                                                .bg(rgb(c.warning)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id(("pane-tab-close", id_key))
                                            .px_1()
                                            .rounded(px(3.0))
                                            .text_color(rgb(c.muted_foreground))
                                            .hover(move |s| {
                                                s.bg(rgb(c.card)).text_color(rgb(c.foreground))
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.close_tab(side, i, cx);
                                            }))
                                            .child("×"),
                                    )
                            })),
                    )
                    .when(self.split_open, |this| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(if is_focused {
                                    GitVeinColors::with_alpha(c.primary, 0.16)
                                } else {
                                    gpui::transparent_black()
                                })
                                .text_color(if is_focused {
                                    rgb(c.foreground)
                                } else {
                                    rgb(c.muted_foreground)
                                })
                                .flex_shrink_0()
                                .child(side_label),
                        )
                    }),
            )
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(active_body))
    }

    fn render_statusbar(&self) -> impl IntoElement {
        let c = self.colors;
        let active_info = match self.pane(self.active_pane).active_tab() {
            Some(TabItem::GitGraph { title, .. }) => format!("Git Graph · {title} (只读)"),
            Some(TabItem::Document { title, .. }) => format!("文档 · {title} · UTF-8"),
            None => "UTF-8".to_string(),
        };
        let fallback_hint = matches!(self.watcher_mode, Some(WatchMode::GitOnlyFallback));
        let scale_pct = (self.appearance.ui_scale * 100.0).round() as i32;
        let shortcut_hint = if cfg!(target_os = "macos") {
            "⌘P 快开 · ⌘⇧F 搜索 · ⌘G Graph · ⌘\\ 分屏 · ⌘, 设置 · ⌘±/0 缩放"
        } else {
            "Ctrl+P 快开 · Ctrl+Shift+F 搜索 · Ctrl+G Graph · Ctrl+\\ 分屏 · Ctrl+, 设置 · Ctrl+±/0 缩放"
        };

        div()
            .h(px(self.appearance.statusbar_height()))
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.sidebar))
            .border_t_1()
            .border_color(rgb(c.border))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .text_xs()
            .text_color(rgb(c.muted_foreground))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .child(div().size(px(7.0)).rounded_full().bg(rgb(c.success)))
                            .child("gix 只读引擎"),
                    )
                    .when(fallback_hint, |d| {
                        d.child(
                            div()
                                .text_color(rgb(c.warning))
                                .flex_shrink_0()
                                .child("监听已降级为 .git 元数据模式"),
                        )
                    })
                    .child(div().truncate().child(shortcut_hint)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .when(scale_pct != 100, |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .rounded(px(3.0))
                                .bg(rgb(c.card))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.foreground))
                                .child(format!("{scale_pct}%")),
                        )
                    })
                    .child(active_info),
            )
    }
}

impl Render for WorkbenchWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window_frame.update(window, cx);
        let c = self.colors;
        let sidebar_width = px(self
            .session_state
            .sidebar_width
            .unwrap_or(self.config.ui.sidebar_width)
            .clamp(200.0, 520.0));

        let center_dock = if self.split_open {
            h_resizable("center-split-dock")
                .child(resizable_panel().child(self.render_pane(PaneSide::Left, cx)))
                .child(resizable_panel().child(self.render_pane(PaneSide::Right, cx)))
                .into_any_element()
        } else {
            self.render_pane(PaneSide::Left, cx).into_any_element()
        };

        let root = div()
            .id("workbench-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(rgb(c.background))
            .text_color(rgb(c.foreground))
            .when_some(self.appearance.ui_font_family.clone(), |d, f| d.font_family(f))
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
            .on_action(cx.listener(|this, _: &CloseActiveTab, _, cx| {
                if let Some(idx) = this.pane(this.active_pane).active_idx {
                    this.close_tab(this.active_pane, idx, cx);
                }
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
            .on_action(cx.listener(|this, _: &SaveDocument, _, cx| {
                if let Some(TabItem::Document { view, .. }) = this.pane(this.active_pane).active_tab() {
                    view.update(cx, |doc, cx| doc.save(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &FindInDocument, window, cx| {
                match this.pane(this.active_pane).active_tab() {
                    Some(TabItem::Document { view, .. }) => {
                        view.update(cx, |doc, cx| doc.open_find_bar(false, window, cx));
                    }
                    Some(TabItem::GitGraph { view, .. }) => {
                        view.update(cx, |gv, cx| gv.focus_filter(window, cx));
                    }
                    None => {}
                }
            }))
            .on_action(cx.listener(|this, _: &ReplaceInDocument, window, cx| {
                if let Some(TabItem::Document { view, .. }) = this.pane(this.active_pane).active_tab() {
                    view.update(cx, |doc, cx| doc.open_find_bar(true, window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &FocusGraphFilter, window, cx| {
                if let Some(TabItem::GitGraph { view, .. }) = this.pane(this.active_pane).active_tab() {
                    view.update(cx, |gv, cx| gv.focus_filter(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleMarkdownMode, _, cx| {
                if let Some(TabItem::Document { view, .. }) = this.pane(this.active_pane).active_tab() {
                    view.update(cx, |doc, cx| doc.toggle_markdown_mode(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                if this.settings_modal.is_some() {
                    this.settings_modal = None;
                    this._settings_sub = None;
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
                let mut dismissed_graph_popup = false;
                for pane in [&this.left_pane, &this.right_pane] {
                    if let Some(TabItem::GitGraph { view, .. }) = pane.active_tab() {
                        if view.update(cx, |gv, cx| gv.dismiss_popups(cx)) {
                            dismissed_graph_popup = true;
                        }
                    }
                }
                if dismissed_graph_popup {
                    return;
                }
                if let Some(TabItem::Document { view, .. }) =
                    this.pane(this.active_pane).active_tab()
                {
                    view.update(cx, |doc, cx| {
                        doc.close_find_bar(cx);
                    });
                }
            }))
            .child(self.render_titlebar(window.is_fullscreen(), cx))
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
            .child(self.render_statusbar())
            .when_some(self.quick_open.clone(), |this, modal| this.child(modal))
            .when_some(self.settings_modal.clone(), |this, modal| this.child(modal))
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
            });

        self.window_frame.with_resize_handles(root)
    }
}

/// Persists session state before window close (hooked by `gitvein-app`).
pub fn save_on_close(view: &Entity<WorkbenchWindow>, window: &Window, cx: &mut App) {
    info!("persisting gitvein session state before exit");
    view.update(cx, |wb, _| {
        wb.persist_current_workspace_session(window);
    });
}
