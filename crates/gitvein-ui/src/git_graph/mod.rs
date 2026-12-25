//! Complete read-only Git Graph panel (`git-graph-rs` style daily inspection).

mod context_menus;
pub mod diff_view;
pub mod graph_canvas;
pub mod inspector;
mod table;
mod toolbar;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use chrono::{Local, TimeZone};
use gitvein_config::{DiffMode, InspectorPos, Locale};
use gitvein_git::{
    CommitDetails, DiffDocument, DiffTarget, FileChangeItem, GitService, GraphPage, GraphQuery,
    RefBadgeKind, RepoSummary, UNCOMMITTED_HASH,
};
use gitvein_graph::GraphLayout;
use gitvein_workspace::{DiscoveredRepo, RepoId};
use gpui::{
    div, px, rgb, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, UniformListScrollHandle, Window,
};
use gpui_component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::PopupMenu;
use gpui_component::{h_resizable, resizable_panel, v_resizable};

use crate::context_menu::ContextTarget;
use crate::i18n::strings;
use crate::theme::{AppearanceSettings, GitVeinColors};
use diff_view::HighlightedDiff;
use inspector::render_inspector;
use table::RowEntry;

#[derive(Debug, Clone)]
pub struct RepoOption {
    pub repo: DiscoveredRepo,
    pub summary: Option<RepoSummary>,
}

#[derive(Debug, Clone)]
pub enum GitGraphEvent {
    SwitchRepo(RepoId),
    OpenFileForEdit { path: PathBuf },
    Toast(String),
}

/// Separate typed close request emitted from `Panel::title`'s custom close button so Dock tabs
/// route closure through workbench logic without breaking existing `GitGraphEvent` subscribers.
#[derive(Debug, Clone)]
pub struct GitGraphCloseRequest(pub RepoId);

/// Shared popup-menu builder closure carried by [`GitGraphContextMenuRequest`].
pub type GitGraphContextMenuBuilder =
    Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static>;

/// Window-level context menu request emitted by `GitGraphView` (commit rows, uncommitted row,
/// inspector files/metadata, diff rows) for `WorkbenchWindow`'s single-instance `ContextMenuHost`.
pub struct GitGraphContextMenuRequest {
    pub position: Point<Pixels>,
    pub target: ContextTarget,
    pub builder: GitGraphContextMenuBuilder,
}

/// Right-click request emitted from `GitGraphView::title` so `WorkbenchWindow` builds the
/// Dock Graph Tab menu without adding middle-click close.
#[derive(Debug, Clone)]
pub struct GitGraphTabContextMenuRequest {
    pub repo_id: RepoId,
    pub position: Point<Pixels>,
}

/// Request to open a working-tree file in the opposite Dock split pane, optionally jumping to a
/// 1-based line number.
#[derive(Debug, Clone)]
pub struct GitGraphOpenInOtherSplitRequest {
    pub path: PathBuf,
    pub line: Option<usize>,
}

/// Request to open a working-tree file in the primary editor pane and jump to a 1-based line
/// number (e.g., from Diff view "Jump to Line in Editor").
#[derive(Debug, Clone)]
pub struct GitGraphOpenFileAtLineRequest {
    pub path: PathBuf,
    pub line: Option<usize>,
}

/// Localized toast feedback emitted by Git Graph context menu actions (clipboard copies, etc.).
#[derive(Debug, Clone)]
pub struct GitGraphToastRequest(pub String);

pub struct GitGraphView {
    pub(super) repo: DiscoveredRepo,
    child_repo_roots: Vec<PathBuf>,
    available_repos: Vec<RepoOption>,
    git_service: Arc<GitService>,
    pub(super) appearance: AppearanceSettings,
    pub(super) colors: GitVeinColors,
    page_size: u32,

    pub(super) query: GraphQuery,
    page: Option<GraphPage>,
    layout: Arc<GraphLayout>,
    loading: bool,
    error: Option<String>,

    pub(super) selected_hash: Option<String>,
    pub(super) compare_hash: Option<String>,
    pub(super) details: Option<CommitDetails>,
    compare_files: Option<Vec<FileChangeItem>>,
    pub(super) existing_disk_files: HashSet<String>,
    pub(super) selected_file_idx: usize,
    pub(super) active_diff: Option<DiffDocument>,
    pub(super) highlighted_diff: Option<Arc<HighlightedDiff>>,
    pub(super) diff_loading: bool,

    pub(super) diff_mode: DiffMode,
    pub(super) inspector_pos: InspectorPos,
    inspector_open: bool,
    repo_dropdown_open: bool,
    branch_dropdown_open: bool,
    pub(super) context_highlight: Option<ContextTarget>,
    pub(super) context_diff_row_idx: Option<usize>,

    filter_input: Entity<InputState>,
    list_scroll: UniformListScrollHandle,
    pub(super) diff_scroll: UniformListScrollHandle,
    pub(super) files_scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,

    graph_gen: Arc<AtomicU64>,
    detail_gen: Arc<AtomicU64>,
    diff_gen: Arc<AtomicU64>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<GitGraphEvent> for GitGraphView {}
impl EventEmitter<GitGraphCloseRequest> for GitGraphView {}
impl EventEmitter<GitGraphContextMenuRequest> for GitGraphView {}
impl EventEmitter<GitGraphTabContextMenuRequest> for GitGraphView {}
impl EventEmitter<GitGraphOpenInOtherSplitRequest> for GitGraphView {}
impl EventEmitter<GitGraphOpenFileAtLineRequest> for GitGraphView {}
impl EventEmitter<GitGraphToastRequest> for GitGraphView {}
impl EventEmitter<PanelEvent> for GitGraphView {}

impl Focusable for GitGraphView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for GitGraphView {
    fn panel_name(&self) -> &'static str {
        "GitGraphView"
    }

    fn closable(&self, _cx: &App) -> bool {
        false
    }

    fn zoomable(&self, _cx: &App) -> bool {
        true
    }

    fn dump(&self, _cx: &App) -> PanelState {
        PanelState {
            panel_name: self.panel_name().into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({
                "repo_id": self.repo.id.0
            })),
        }
    }
}

impl Panel for GitGraphView {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        None
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    fn title_bar(&self, _cx: &App) -> bool {
        true
    }

    fn title(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let repo_id = self.repo.id.clone();
        let repo_id_for_menu = repo_id.clone();
        let label = format!("⎇ {} Graph", self.repo.name);
        div()
            .id(SharedString::from(format!("graph-tab-title-{}", repo_id.0)))
            .flex()
            .items_center()
            .gap_1p5()
            .min_w_0()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(GitGraphTabContextMenuRequest {
                        repo_id: repo_id_for_menu.clone(),
                        position: ev.position,
                    });
                }),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(c.foreground))
                    .child(label),
            )
            .child(
                div()
                    .id(SharedString::from(format!("graph-tab-close-{}", repo_id.0)))
                    .px_1()
                    .rounded(px(3.0))
                    .text_color(rgb(c.muted_foreground))
                    .hover(move |st| {
                        st.bg(GitVeinColors::with_alpha(c.foreground, 0.12))
                            .text_color(rgb(c.foreground))
                    })
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(GitGraphCloseRequest(repo_id.clone()));
                    }))
                    .child("×"),
            )
    }
}

impl GitGraphView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repo: DiscoveredRepo,
        child_repo_roots: Vec<PathBuf>,
        available_repos: Vec<RepoOption>,
        git_service: Arc<GitService>,
        appearance: AppearanceSettings,
        initial_batch: u32,
        page_size: u32,
        default_diff_mode: DiffMode,
        default_inspector_pos: InspectorPos,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let placeholder = strings(appearance.locale).git_graph.filter_placeholder;
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(&filter_input, window, |this, input, ev, window, cx| {
            if matches!(ev, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                if this.query.text_filter != text {
                    this.query.text_filter = text;
                    this.reload_graph(window, cx);
                }
            }
        });

        let query = GraphQuery {
            max_commits: initial_batch,
            ..Default::default()
        };

        let mut view = Self {
            repo,
            child_repo_roots,
            available_repos,
            git_service,
            appearance,
            colors,
            page_size,
            query,
            page: None,
            layout: Arc::new(GraphLayout::default()),
            loading: true,
            error: None,
            selected_hash: None,
            compare_hash: None,
            details: None,
            compare_files: None,
            existing_disk_files: HashSet::new(),
            selected_file_idx: 0,
            active_diff: None,
            highlighted_diff: None,
            diff_loading: false,
            diff_mode: default_diff_mode,
            inspector_pos: default_inspector_pos,
            inspector_open: true,
            repo_dropdown_open: false,
            branch_dropdown_open: false,
            context_highlight: None,
            context_diff_row_idx: None,
            filter_input,
            list_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
            files_scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            graph_gen: Arc::new(AtomicU64::new(0)),
            detail_gen: Arc::new(AtomicU64::new(0)),
            diff_gen: Arc::new(AtomicU64::new(0)),
            _subscriptions: vec![sub],
        };
        view.reload_graph(window, cx);
        view
    }

    pub fn repo_id(&self) -> &RepoId {
        &self.repo.id
    }

    pub fn repo_name(&self) -> &str {
        &self.repo.name
    }

    pub fn repo_root(&self) -> &Path {
        &self.repo.root_path
    }

    pub fn inspector_pos(&self) -> InspectorPos {
        self.inspector_pos
    }

    /// Updates the non-destructive right-click highlight target synced from `ContextMenuHost`
    /// without mutating left-click selection or dual-commit comparison state.
    pub fn set_context_highlight(&mut self, target: Option<ContextTarget>, cx: &mut Context<Self>) {
        if !matches!(target, Some(ContextTarget::GitDiffLine { .. })) {
            self.context_diff_row_idx = None;
        }
        if self.context_highlight != target {
            self.context_highlight = target;
            cx.notify();
        }
    }

    /// Refreshes the commit graph from disk (invoked by the Graph Tab context menu).
    pub fn refresh_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_graph(window, cx);
    }

    /// Toggles the commit inspector dock position between Bottom and Right.
    pub fn toggle_inspector_pos(&mut self, cx: &mut Context<Self>) {
        self.inspector_pos = match self.inspector_pos {
            InspectorPos::Bottom => InspectorPos::Right,
            InspectorPos::Right => InspectorPos::Bottom,
        };
        cx.notify();
    }

    /// Applies a repository-relative file path history filter and reloads the commit graph.
    pub fn filter_file_history(
        &mut self,
        rel_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.query.path_filter = Some(rel_path);
        self.reload_graph(window, cx);
    }

    pub(super) fn is_context_highlighted(&self, target: &ContextTarget) -> bool {
        self.context_highlight.as_ref() == Some(target)
    }

    pub(super) fn is_diff_row_highlighted(&self, row_idx: usize, target: &ContextTarget) -> bool {
        if self.context_highlight.as_ref() != Some(target) {
            return false;
        }
        self.context_diff_row_idx.is_none() || self.context_diff_row_idx == Some(row_idx)
    }

    pub(super) fn has_active_filters(&self) -> bool {
        self.query.branch.is_some()
            || self.query.path_filter.is_some()
            || !self.query.text_filter.trim().is_empty()
    }

    pub(super) fn clear_all_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.branch = None;
        self.query.path_filter = None;
        self.query.text_filter.clear();
        self.filter_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        self.reload_graph(window, cx);
    }

    pub(super) fn filter_by_text(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.query.text_filter = text.clone();
        self.filter_input
            .update(cx, |inp, cx| inp.set_value(text, window, cx));
        self.reload_graph(window, cx);
    }

    pub(super) fn filter_by_ref(
        &mut self,
        ref_name: String,
        kind: RefBadgeKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == RefBadgeKind::Stash {
            self.filter_by_text(ref_name, window, cx);
        } else {
            self.query.branch = Some(ref_name);
            self.reload_graph(window, cx);
        }
    }

    pub(super) fn clear_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compare_hash = None;
        self.compare_files = None;
        if let Some(h) = self.selected_hash.clone() {
            self.load_details(h, window, cx);
        }
        cx.notify();
    }

    pub(super) fn jump_to_commit(
        &mut self,
        hash: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll_to_commit_hash(&hash);
        self.select_commit(hash, false, window, cx);
    }

    pub(super) fn review_working_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select_commit(UNCOMMITTED_HASH.to_string(), false, window, cx);
        self.inspector_open = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn copy_text_with_toast(&self, text: String, toast: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(GitGraphToastRequest(toast));
    }

    pub(super) fn copy_full_commit_message(
        &mut self,
        hash: String,
        fallback_subject: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let toast = strings(self.appearance.locale)
            .context_menu
            .toast_copied
            .to_string();

        if let Some(details) = self
            .details
            .as_ref()
            .filter(|d| !d.is_uncommitted && d.hash == hash && !d.body.is_empty())
        {
            self.copy_text_with_toast(details.body.clone(), toast, cx);
            return;
        }

        let repo = self.repo.clone();
        let service = Arc::clone(&self.git_service);
        cx.spawn_in(window, async move |this, cx| {
            let full_message = cx
                .background_executor()
                .spawn(async move {
                    service
                        .commit_details(&repo, &hash)
                        .ok()
                        .map(|d| d.body)
                        .filter(|b| !b.is_empty())
                        .unwrap_or(fallback_subject)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.copy_text_with_toast(full_message, toast, cx);
            });
        })
        .detach();
    }

    pub(super) fn format_parent_menu_items(&self, parents: &[String]) -> Vec<(String, String)> {
        parents
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let short = short_label(p);
                let subject_hint = self
                    .page
                    .as_ref()
                    .and_then(|page| page.commits.iter().find(|c| c.hash == *p))
                    .map(|c| c.subject.trim())
                    .filter(|s| !s.is_empty());
                let label = match subject_hint {
                    Some(subj) => {
                        let truncated: String = subj.chars().take(48).collect();
                        if subj.chars().count() > 48 {
                            format!("#{} {short}  {truncated}…", i + 1)
                        } else {
                            format!("#{} {short}  {truncated}", i + 1)
                        }
                    }
                    None => format!("#{} {short}", i + 1),
                };
                (p.clone(), label)
            })
            .collect()
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        cx.notify();
    }

    /// Updates pagination and shared `GitService` handle (preserving warm engine caches when the
    /// same `Arc<GitService>` is passed after atomic `set_max_diff_file_bytes`).
    pub fn update_git_preferences(
        &mut self,
        git_service: Arc<GitService>,
        page_size: u32,
        cx: &mut Context<Self>,
    ) {
        if !Arc::ptr_eq(&self.git_service, &git_service) {
            self.git_service = git_service;
        }
        self.page_size = page_size;
        cx.notify();
    }

    pub fn update_available_repos(&mut self, repos: Vec<RepoOption>, cx: &mut Context<Self>) {
        self.available_repos = repos;
        cx.notify();
    }

    pub fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_input.update(cx, |input, cx| {
            input.focus(window, cx);
        });
    }

    pub fn dismiss_popups(&mut self, cx: &mut Context<Self>) -> bool {
        if self.repo_dropdown_open || self.branch_dropdown_open {
            self.repo_dropdown_open = false;
            self.branch_dropdown_open = false;
            cx.notify();
            return true;
        }
        false
    }

    /// Switches this tab in-place to a different repository (used by the toolbar repo dropdown).
    pub fn switch_to_repo(
        &mut self,
        repo: DiscoveredRepo,
        child_repo_roots: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.repo = repo;
        self.child_repo_roots = child_repo_roots;
        self.query.branch = None;
        self.query.path_filter = None;
        self.query.text_filter.clear();
        self.filter_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        self.selected_hash = None;
        self.compare_hash = None;
        self.details = None;
        self.compare_files = None;
        self.existing_disk_files.clear();
        self.active_diff = None;
        self.highlighted_diff = None;
        self.selected_file_idx = 0;
        self.repo_dropdown_open = false;
        self.branch_dropdown_open = false;
        self.context_highlight = None;
        self.context_diff_row_idx = None;
        self.reload_graph(window, cx);
    }

    pub fn reload_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gen = self.graph_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.loading = true;
        self.error = None;
        let repo = self.repo.clone();
        let query = self.query.clone();
        let compact = !query.text_filter.trim().is_empty();
        let children = self.child_repo_roots.clone();
        let service = Arc::clone(&self.git_service);
        let gen_counter = Arc::clone(&self.graph_gen);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let page = service.load_graph_page(&repo, &query, &children)?;
                    let layout = if compact {
                        let row_count =
                            page.commits.len() + usize::from(page.uncommitted.is_some());
                        Arc::new(GraphLayout::compact_list(
                            row_count,
                            page.uncommitted.is_some(),
                        ))
                    } else {
                        Arc::new(GraphLayout::from_page(&page))
                    };
                    Ok::<_, gitvein_git::GitError>((page, layout))
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update_in(cx, |view, window, cx| {
                view.loading = false;
                match result {
                    Ok((page, layout)) => {
                        let hash_in_page = |h: &str| {
                            (h == UNCOMMITTED_HASH && page.uncommitted.is_some())
                                || page.commits.iter().any(|c| c.hash == h)
                        };
                        let first_hash = if page.uncommitted.is_some() {
                            Some(UNCOMMITTED_HASH.to_string())
                        } else {
                            page.commits.first().map(|c| c.hash.clone())
                        };
                        let keep_selected = view.selected_hash.as_deref().is_some_and(hash_in_page);
                        let keep_compare =
                            keep_selected && view.compare_hash.as_deref().is_some_and(hash_in_page);
                        let target_hash = if keep_selected {
                            view.selected_hash.clone()
                        } else {
                            first_hash
                        };
                        view.page = Some(page);
                        view.layout = layout;
                        if keep_compare {
                            // Preserve active Compare(from, to) across background refresh;
                            // only refresh if either side is Working Tree (`*`).
                            let touches_worktree = view.selected_hash.as_deref()
                                == Some(UNCOMMITTED_HASH)
                                || view.compare_hash.as_deref() == Some(UNCOMMITTED_HASH);
                            if touches_worktree {
                                if let (Some(a), Some(b)) =
                                    (view.selected_hash.clone(), view.compare_hash.clone())
                                {
                                    view.load_compare(a, b, window, cx);
                                }
                            }
                        } else if keep_selected {
                            if let Some(h) = target_hash {
                                if h == UNCOMMITTED_HASH || view.details.is_none() {
                                    view.load_details(h, window, cx);
                                }
                            }
                        } else if let Some(h) = target_hash {
                            view.select_commit(h, false, window, cx);
                        } else {
                            view.selected_hash = None;
                            view.compare_hash = None;
                            view.compare_files = None;
                            view.existing_disk_files.clear();
                            view.details = None;
                            view.active_diff = None;
                            view.highlighted_diff = None;
                        }
                    }
                    Err(e) => {
                        view.error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Incrementally fetches the next commit batch via `GitService::load_graph_commits_slice`
    /// and extends the existing `GraphLayout` without recomputing prior rows.
    /// Falls back to a full `reload_graph` if no page is loaded yet or if `HEAD` shifted.
    fn load_more_commits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.max_commits = self.query.max_commits.saturating_add(self.page_size);
        let Some(skip) = self.page.as_ref().map(|p| p.commits.len()) else {
            self.reload_graph(window, cx);
            return;
        };

        let gen = self.graph_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.loading = true;
        let repo = self.repo.clone();
        let query = self.query.clone();
        let service = Arc::clone(&self.git_service);
        let gen_counter = Arc::clone(&self.graph_gen);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.load_graph_commits_slice(&repo, &query, skip) })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update_in(cx, |view, window, cx| {
                view.loading = false;
                match result {
                    Ok(slice) => {
                        let Some(page) = &mut view.page else {
                            view.reload_graph(window, cx);
                            return;
                        };
                        // If HEAD moved or commit history shifted externally, rebuild cleanly.
                        if page.head_hash != slice.head_hash || slice.total_loaded < skip {
                            view.reload_graph(window, cx);
                            return;
                        }
                        if !slice.commits.is_empty() {
                            Arc::make_mut(&mut view.layout).extend_commits(&slice.commits);
                            page.commits.extend(slice.commits);
                        }
                        page.more_available = slice.more_available;
                    }
                    Err(e) => {
                        let is_en = view.appearance.locale == Locale::EnUs;
                        let msg = if is_en {
                            format!("Failed to load more commits: {e}")
                        } else {
                            format!("加载更多提交失败: {e}")
                        };
                        cx.emit(GitGraphEvent::Toast(msg));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn select_commit(
        &mut self,
        hash: String,
        shift_compare: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if shift_compare {
            if let Some(base) = self.selected_hash.clone() {
                if base != hash {
                    self.compare_hash = Some(hash.clone());
                    self.inspector_open = true;
                    self.selected_file_idx = 0;
                    self.load_compare(base, hash, window, cx);
                    cx.notify();
                    return;
                }
            }
        }

        self.selected_hash = Some(hash.clone());
        self.compare_hash = None;
        self.compare_files = None;
        self.selected_file_idx = 0;
        self.inspector_open = true;
        self.load_details(hash, window, cx);
        cx.notify();
    }

    pub(super) fn scroll_to_commit_hash(&self, hash: &str) {
        let Some(page) = &self.page else {
            return;
        };
        let offset = usize::from(page.uncommitted.is_some());
        if hash == UNCOMMITTED_HASH && page.uncommitted.is_some() {
            self.list_scroll.scroll_to_item(0, ScrollStrategy::Center);
            return;
        }
        if let Some(pos) = page.commits.iter().position(|c| c.hash == hash) {
            self.list_scroll
                .scroll_to_item(pos + offset, ScrollStrategy::Center);
        }
    }

    fn load_details(&mut self, hash: String, window: &mut Window, cx: &mut Context<Self>) {
        let gen = self.detail_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let repo = self.repo.clone();
        let children = self.child_repo_roots.clone();
        let service = Arc::clone(&self.git_service);
        let gen_counter = Arc::clone(&self.detail_gen);

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let details = if hash == UNCOMMITTED_HASH {
                        service.uncommitted_details(&repo, &children)?
                    } else {
                        service.commit_details(&repo, &hash)?
                    };
                    let existing: HashSet<String> = details
                        .files
                        .iter()
                        .filter(|f| repo.root_path.join(&f.path).is_file())
                        .map(|f| f.path.clone())
                        .collect();
                    Ok::<_, gitvein_git::GitError>((details, existing))
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update_in(cx, |view, window, cx| {
                match res {
                    Ok((details, existing)) => {
                        let prev_path = view
                            .active_files()
                            .get(view.selected_file_idx)
                            .map(|f| f.path.clone());
                        let next_idx = prev_path
                            .as_deref()
                            .and_then(|p| details.files.iter().position(|f| f.path == p))
                            .unwrap_or(0);
                        let target_file = details.files.get(next_idx).cloned();
                        view.details = Some(details);
                        view.existing_disk_files = existing;
                        view.selected_file_idx = next_idx;
                        view.files_scroll
                            .scroll_to_item(next_idx, ScrollStrategy::Nearest);
                        if let Some(f) = target_file {
                            view.load_active_file_diff(f.path, Some(f.old_path), window, cx);
                        } else {
                            view.active_diff = None;
                            view.highlighted_diff = None;
                        }
                    }
                    Err(err) => {
                        view.details = None;
                        view.existing_disk_files.clear();
                        view.active_diff = None;
                        view.highlighted_diff = None;
                        let is_en = view.appearance.locale == Locale::EnUs;
                        let msg = if is_en {
                            format!("Failed to load commit details: {err}")
                        } else {
                            format!("加载提交详情失败: {err}")
                        };
                        cx.emit(GitGraphEvent::Toast(msg));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_compare(
        &mut self,
        from: String,
        to: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gen = self.detail_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let repo = self.repo.clone();
        let service = Arc::clone(&self.git_service);
        let gen_counter = Arc::clone(&self.detail_gen);

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let files = service.compare_commits(&repo, &from, &to)?;
                    let existing: HashSet<String> = files
                        .iter()
                        .filter(|f| repo.root_path.join(&f.path).is_file())
                        .map(|f| f.path.clone())
                        .collect();
                    Ok::<_, gitvein_git::GitError>((files, existing))
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update_in(cx, |view, window, cx| {
                match res {
                    Ok((files, existing)) => {
                        let prev_path = view
                            .active_files()
                            .get(view.selected_file_idx)
                            .map(|f| f.path.clone());
                        let next_idx = prev_path
                            .as_deref()
                            .and_then(|p| files.iter().position(|f| f.path == p))
                            .unwrap_or(0);
                        let target_file = files.get(next_idx).cloned();
                        view.compare_files = Some(files);
                        view.existing_disk_files = existing;
                        view.selected_file_idx = next_idx;
                        view.files_scroll
                            .scroll_to_item(next_idx, ScrollStrategy::Nearest);
                        if let Some(f) = target_file {
                            view.load_active_file_diff(f.path, Some(f.old_path), window, cx);
                        } else {
                            view.active_diff = None;
                            view.highlighted_diff = None;
                        }
                    }
                    Err(err) => {
                        view.compare_files = Some(Vec::new());
                        view.existing_disk_files.clear();
                        view.active_diff = None;
                        view.highlighted_diff = None;
                        let is_en = view.appearance.locale == Locale::EnUs;
                        let msg = if is_en {
                            format!("Failed to compare commits: {err}")
                        } else {
                            format!("对比提交失败: {err}")
                        };
                        cx.emit(GitGraphEvent::Toast(msg));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn load_active_file_diff(
        &mut self,
        file_path: String,
        old_path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(selected) = self.selected_hash.clone() else {
            return;
        };
        let target = if let Some(cmp) = self.compare_hash.clone() {
            DiffTarget::Compare {
                from: selected,
                to: cmp,
            }
        } else if selected == UNCOMMITTED_HASH {
            DiffTarget::Uncommitted
        } else {
            DiffTarget::Commit(selected)
        };

        let gen = self.diff_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.diff_loading = true;
        let repo = self.repo.clone();
        let service = Arc::clone(&self.git_service);
        let gen_counter = Arc::clone(&self.diff_gen);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let doc = service.file_diff_with_old_path(
                        &repo,
                        &target,
                        &file_path,
                        old_path.as_deref(),
                    )?;
                    let highlighted = Arc::new(HighlightedDiff::from_document(&doc));
                    Ok::<_, gitvein_git::GitError>((doc, highlighted))
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update(cx, |view, cx| {
                view.diff_loading = false;
                match res {
                    Ok((doc, highlighted)) => {
                        view.active_diff = Some(doc);
                        view.highlighted_diff = Some(highlighted);
                        view.context_diff_row_idx = None;
                        view.diff_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(err) => {
                        view.active_diff = None;
                        view.highlighted_diff = None;
                        let is_en = view.appearance.locale == Locale::EnUs;
                        let msg = if is_en {
                            format!("Failed to load diff: {err}")
                        } else {
                            format!("加载 Diff 失败: {err}")
                        };
                        cx.emit(GitGraphEvent::Toast(msg));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn total_rows(&self) -> usize {
        self.layout.rows.len()
    }

    fn row_commit_at(&self, index: usize) -> Option<RowEntry<'_>> {
        let page = self.page.as_ref()?;
        if let Some(uncommitted) = &page.uncommitted {
            if index == 0 {
                return Some(RowEntry::Uncommitted(uncommitted.dirty_count));
            }
            page.commits.get(index - 1).map(RowEntry::Commit)
        } else {
            page.commits.get(index).map(RowEntry::Commit)
        }
    }

    pub(super) fn active_files(&self) -> &[FileChangeItem] {
        if let Some(cmp_files) = &self.compare_files {
            cmp_files
        } else if let Some(details) = &self.details {
            &details.files
        } else {
            &[]
        }
    }
}

impl Render for GitGraphView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let is_right = self.inspector_pos == InspectorPos::Right;
        let show_inspector = self.inspector_open && self.selected_hash.is_some();

        let body = if show_inspector {
            if is_right {
                h_resizable(SharedString::from(format!(
                    "graph-insp-h-{}",
                    self.repo.id.0
                )))
                .child(resizable_panel().child(self.render_graph_table(cx)))
                .child(
                    resizable_panel()
                        .size(px(480.0))
                        .size_range(px(280.0)..px(960.0))
                        .child(render_inspector(self, cx)),
                )
                .into_any_element()
            } else {
                v_resizable(SharedString::from(format!(
                    "graph-insp-v-{}",
                    self.repo.id.0
                )))
                .child(resizable_panel().child(self.render_graph_table(cx)))
                .child(
                    resizable_panel()
                        .size(px(300.0))
                        .size_range(px(160.0)..px(680.0))
                        .child(render_inspector(self, cx)),
                )
                .into_any_element()
            }
        } else {
            self.render_graph_table(cx).into_any_element()
        };

        div()
            .id("git-graph-view-root")
            .key_context("GitGraph")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(rgb(c.background))
            .flex()
            .flex_col()
            .overflow_hidden()
            .capture_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && this.dismiss_popups(cx) {
                    cx.stop_propagation();
                }
            }))
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(body),
            )
    }
}

pub(super) fn short_label(hash: &str) -> String {
    if hash == UNCOMMITTED_HASH {
        "WORK".to_string()
    } else {
        hash.chars().take(7).collect()
    }
}

pub(super) fn format_timestamp(ts: i64, locale: Locale) -> String {
    if ts <= 0 {
        return String::new();
    }
    let now = Local::now().timestamp();
    let diff = now - ts;
    let is_en = locale == Locale::EnUs;
    if (0..60).contains(&diff) {
        return if is_en { "just now" } else { "刚刚" }.to_string();
    }
    if (60..3600).contains(&diff) {
        let mins = diff / 60;
        return if is_en {
            format!("{mins}m ago")
        } else {
            format!("{mins} 分钟前")
        };
    }
    if (3600..86400).contains(&diff) {
        let hrs = diff / 3600;
        return if is_en {
            format!("{hrs}h ago")
        } else {
            format!("{hrs} 小时前")
        };
    }
    if (86400..86400 * 7).contains(&diff) {
        let days = diff / 86400;
        return if is_en {
            format!("{days}d ago")
        } else {
            format!("{days} 天前")
        };
    }
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}
