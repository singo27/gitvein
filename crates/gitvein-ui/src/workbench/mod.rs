//! Root `WorkbenchWindow` coordinator orchestrating Workspace Rail, Virtualized File Tree,
//! Content Search, `gpui_component::dock::DockArea` + `DockSkin` center panes,
//! Dirty-Save Confirmation Dialog, Quick Open, Settings, Watcher & Session State.

mod actions;
mod context_menus;
mod dirty_guard;
mod dock_manager;
mod external_targets;
mod file_tree;
pub mod fs_dialog;
mod fs_ops;
mod overlays;
mod panels;
mod repo_overview;
mod save_prompt;
mod session;
mod statusbar;
mod titlebar;
mod workspace_rail;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use gitvein_config::{
    AppConfig, AppSessionState, ResolvedRoot, ThemeMode, WorkspaceConfig, WorkspacePanelPos,
};
use gitvein_git::{GitService, RepoSummary};
use gitvein_search::IndexedFile;
use gitvein_workspace::{
    resolve_repo_for_canonical_path, FileTreeNode, RepoId, WatchMode, WorkspaceDiscovery,
    WorkspaceWatcher,
};
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, AnyElement, App, AppContext as _, Context, Entity,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseMoveEvent,
    ParentElement as _, Render, Styled, Subscription, Task, UniformListScrollHandle, Window,
};
use gpui_component::dock::{DockEvent, PanelId};
use gpui_component::{h_resizable, resizable_panel, v_resizable};
use tracing::info;

use crate::context_menu::{ContextMenuHost, ContextMenuOwner};
use crate::git_graph::RepoOption;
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
        let canonical_config_path = config_path.clone();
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
                    let rid = resolve_repo_for_canonical_path(&rt.discovery.repos, &req.path)?;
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
        let config_path_for_bg = config_path.clone();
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

        // Resolve config.toml canonical path & symlink status off the UI thread (zero main-thread I/O).
        cx.spawn_in(window, async move |this, cx| {
            let (canonical_cfg, is_symlink) = cx
                .background_executor()
                .spawn(async move {
                    let is_symlink = std::fs::symlink_metadata(&config_path_for_bg)
                        .ok()
                        .is_some_and(|m| m.file_type().is_symlink());
                    let canonical =
                        std::fs::canonicalize(&config_path_for_bg).unwrap_or(config_path_for_bg);
                    (canonical, is_symlink)
                })
                .await;
            let _ = this.update(cx, |wb, cx| {
                wb.canonical_config_path = canonical_cfg;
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

    fn workspace_panel_on_right(&self) -> bool {
        self.config.ui.workspace_panel_pos == WorkspacePanelPos::Right
    }

    fn wrap_side_panel(&self, child: impl IntoElement, leading: bool) -> impl IntoElement {
        let c = self.colors;
        div()
            .size_full()
            .bg(rgb(c.sidebar))
            .when(leading, |d| d.border_r_1())
            .when(!leading, |d| d.border_l_1())
            .border_color(rgb(c.border))
            .overflow_hidden()
            .child(child)
    }

    fn render_left_explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.sidebar_mode {
            SidebarMode::Files => {
                if self.workspace_panel_on_right() {
                    self.render_file_tree_sidebar(cx).into_any_element()
                } else {
                    self.render_left_sidebar(cx).into_any_element()
                }
            }
            SidebarMode::ContentSearch => self.search_view.clone().into_any_element(),
        }
    }

    fn render_main_split(&self, center_dock: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let left_open = self.sidebar_open;
        let ws_right = self.workspace_panel_on_right();
        if !left_open && !ws_right {
            return center_dock;
        }

        let sidebar_width = px(self
            .session_state
            .sidebar_width
            .unwrap_or(self.config.ui.sidebar_width)
            .clamp(200.0, 520.0));
        let ws_width = px(self
            .session_state
            .sidebar_workspaces_width
            .unwrap_or(240.0)
            .clamp(180.0, 480.0));

        let split_id = match (left_open, ws_right) {
            (true, true) => "workbench-main-split-ws-right",
            (false, true) => "workbench-main-split-ws-right-only",
            _ => "workbench-main-split",
        };

        let wb_resize = cx.entity().clone();
        let mut group = h_resizable(split_id).on_resize(move |state, _, cx| {
            let sizes: Vec<f32> = state
                .read(cx)
                .sizes()
                .iter()
                .map(|s| f32::from(*s))
                .collect();
            wb_resize.update(cx, |wb, _| {
                if left_open {
                    if let Some(w) = sizes.first() {
                        wb.session_state.sidebar_width = Some((*w).clamp(200.0, 520.0));
                    }
                }
                if ws_right {
                    if let Some(w) = sizes.last() {
                        wb.session_state.sidebar_workspaces_width = Some((*w).clamp(180.0, 480.0));
                    }
                }
            });
        });

        if left_open {
            group = group.child(
                resizable_panel()
                    .size(sidebar_width)
                    .size_range(px(200.0)..px(520.0))
                    .child(self.wrap_side_panel(self.render_left_explorer(cx), true)),
            );
        }
        group = group.child(resizable_panel().child(center_dock));
        if ws_right {
            group = group.child(
                resizable_panel()
                    .size(ws_width)
                    .size_range(px(180.0)..px(480.0))
                    .child(self.wrap_side_panel(self.render_workspaces_section(cx), false)),
            );
        }
        group.into_any_element()
    }

    fn render_left_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let ws_collapsed = self.session_state.sidebar_workspaces_collapsed;
        let files_collapsed = self.session_state.sidebar_files_collapsed;
        let ws_height = px(self
            .session_state
            .sidebar_workspaces_height
            .unwrap_or(200.0)
            .clamp(96.0, 480.0));

        if !ws_collapsed && !files_collapsed {
            let wb_resize = cx.entity().clone();
            return v_resizable("workbench-sidebar-v-split")
                .on_resize(move |state, _, cx| {
                    if let Some(first_h) = state.read(cx).sizes().first() {
                        let h = f32::from(*first_h).clamp(96.0, 480.0);
                        wb_resize.update(cx, |wb, _| {
                            wb.session_state.sidebar_workspaces_height = Some(h);
                        });
                    }
                })
                .child(
                    resizable_panel()
                        .size(ws_height)
                        .size_range(px(96.0)..px(480.0))
                        .child(
                            div()
                                .size_full()
                                .border_b_1()
                                .border_color(rgb(c.border))
                                .overflow_hidden()
                                .child(self.render_workspaces_section(cx)),
                        ),
                )
                .child(resizable_panel().child(self.render_file_tree_sidebar(cx)))
                .into_any_element();
        }

        let ws_header_h = px(self.appearance.scale(30.0));
        let dir_header_h = px(self.appearance.scale(32.0));
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .when(ws_collapsed, |d| d.h(ws_header_h).flex_shrink_0())
                    .when(!ws_collapsed, |d| d.flex_1().min_h_0())
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .overflow_hidden()
                    .child(self.render_workspaces_section(cx)),
            )
            .child(
                div()
                    .w_full()
                    .when(files_collapsed, |d| d.h(dir_header_h).flex_shrink_0())
                    .when(!files_collapsed, |d| d.flex_1().min_h_0())
                    .overflow_hidden()
                    .child(self.render_file_tree_sidebar(cx)),
            )
            .into_any_element()
    }
}

impl Render for WorkbenchWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window_frame.update(window, cx);
        self.dock.sync_active_from_focus(window, cx);

        let c = self.colors;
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
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .overflow_hidden()
                            .child(self.render_main_split(center_dock, cx)),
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
