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
    AppConfig, AppSessionState, DEFAULT_UI_SCALE, MAX_UI_SCALE, MIN_UI_SCALE, ResolvedRoot,
    ThemeMode, UI_SCALE_STEP, WorkspaceConfig, shorten_home_path,
};
use gitvein_git::{GitService, RepoSummary};
use gitvein_search::IndexedFile;
use gitvein_workspace::{
    FileTreeNode, RepoId, WatchMode, WorkspaceDiscovery, WorkspaceWatcher, resolve_repo_for_path,
};
use gpui::{
    App, AppContext as _, Axis, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, MouseMoveEvent, ParentElement as _, PathPromptOptions, Render,
    StatefulInteractiveElement as _, Styled, Subscription, Task, UniformListScrollHandle, Window,
    div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::dock::{DockEvent, DockLayout, PanelId, panel_handle};
use gpui_component::{h_resizable, resizable_panel};
use tracing::info;

use crate::editor::{DocumentCloseRequest, DocumentEvent, DocumentSaveResult, DocumentView};
use crate::git_graph::{GitGraphCloseRequest, GitGraphEvent, GitGraphView, RepoOption};
use crate::i18n::{UiLocale, strings};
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

use dock_manager::{DockManager, PanelEntry, RestoredLayoutNode, RestoredPanelSpec};
use file_tree::{FlatTreeRow, flatten_tree_rows};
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
    _settings_sub: Option<Subscription>,

    save_prompt: Option<SavePromptState>,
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
            _settings_sub: None,
            save_prompt: None,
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
            _subscriptions: vec![dock_sub, search_sub, appearance_sub],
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

        Some((view, title, vec![ev_sub, close_sub]))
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

        (view, title, vec![ev_sub, close_sub, save_res_sub])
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
        if self.force_close_window {
            self.persist_current_workspace_session(window, cx);
            return true;
        }
        let dirty_docs = self.dock.dirty_documents(cx);
        if let Some(prompt) = SavePromptState::new(PendingDirtyAction::CloseWindow, dirty_docs) {
            self.settings_modal = None;
            self._settings_sub = None;
            self.quick_open = None;
            self._quick_open_sub = None;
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
            let dirty_docs = self.dock.dirty_documents(cx);
            if let Some(prompt) =
                SavePromptState::new(PendingDirtyAction::ApplyPendingConfig, dirty_docs)
            {
                self.pending_config_change =
                    Some((new_cfg, reload_active_workspace, activate_workspace_id));
                self.settings_modal = None;
                self._settings_sub = None;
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
                self.close_document_unchecked(&path, window, cx);
            }
            PendingDirtyAction::SwitchWorkspace { workspace_id } => {
                self.perform_switch_workspace(workspace_id, window, cx);
            }
            PendingDirtyAction::CloseWindow => {
                self.force_close_window = true;
                self.persist_current_workspace_session(window, cx);
                window.remove_window();
            }
            PendingDirtyAction::ApplyPendingConfig => {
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
            modal.update(cx, |m, cx| m.set_appearance(app, cx));
        }
        cx.notify();
    }

    pub(super) fn open_settings(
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
                wb.request_apply_config_from_settings(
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
                let p = wb.canonical_config_path.clone();
                wb.open_document(p, false, true, None, window, cx);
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
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                if let Some(prompt) = &this.save_prompt {
                    if !prompt.saving {
                        this.cancel_save_prompt(cx);
                    }
                    return;
                }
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
            });

        self.window_frame.with_resize_handles(root)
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
