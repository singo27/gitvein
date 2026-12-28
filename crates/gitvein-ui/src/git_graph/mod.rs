//! Complete read-only Git Graph panel (`git-graph-rs` style daily inspection).

pub mod change_tree;
mod context_menus;
pub mod diff_view;
pub mod graph_canvas;
mod helpers;
pub mod inspector;
mod loaders;
mod table;
mod tag_popover;
mod toolbar;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gitvein_config::{DiffMode, InspectorPos};
use gitvein_git::{
    CommitDetails, DiffDocument, FileChangeItem, GitService, GraphPage, GraphQuery,
    HistorySearchHit, RefBadgeKind, RepoAuthor, RepoSummary, DEFAULT_CONTEXT_LINES,
    UNCOMMITTED_HASH,
};
use gitvein_graph::GraphLayout;
use gitvein_workspace::{DiscoveredRepo, RepoId};
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, App, AppContext as _, ClipboardItem, Context,
    Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeyDownEvent, ListAlignment, ListState, MouseButton, MouseDownEvent, ParentElement as _,
    Pixels, Point, Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled,
    Subscription, UniformListScrollHandle, Window,
};
use gpui_component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::PopupMenu;

use crate::context_menu::ContextTarget;
use crate::i18n::strings;
use crate::theme::{AppearanceSettings, GitVeinColors};
use diff_view::HighlightedDiff;
pub use helpers::FileCompareSides;
use helpers::{
    compute_nav_target_index, format_author_dropdown_label, format_full_timestamp,
    format_timestamp, resolve_file_compare_sides, resolve_open_revision, short_label,
    step_hunk_index,
};
use table::RowEntry;
use tag_popover::TagPopoverState;

const HISTORY_SEARCH_LIMIT: usize = 500;
const GRAPH_PAGE_NAV_STEP: usize = 15;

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

/// Request to open a file snapshot at a concrete Git commit revision in a read-only editor tab.
#[derive(Debug, Clone)]
pub struct GitGraphOpenRevisionFileRequest {
    pub repo_id: RepoId,
    pub revision: String,
    pub rel_path: String,
}

/// Request to open a changed file as a new-tab comparison (parent snapshot ↔ this revision,
/// or HEAD snapshot ↔ live working-tree file).
#[derive(Debug, Clone)]
pub struct GitGraphOpenFileCompareRequest {
    pub repo_id: RepoId,
    pub live_root: PathBuf,
    pub sides: FileCompareSides,
}

/// Localized toast feedback emitted by Git Graph context menu actions (clipboard copies, etc.).
#[derive(Debug, Clone)]
pub struct GitGraphToastRequest(pub String);

/// Pure keyboard navigation actions for the commit graph table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GraphNavAction {
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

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
    pub(super) collapsed_change_dirs: HashSet<String>,
    pub(super) change_tree_flat: bool,
    pub(super) active_diff: Option<DiffDocument>,
    pub(super) highlighted_diff: Option<Arc<HighlightedDiff>>,
    #[allow(dead_code)]
    pub(super) diff_loading: bool,
    pub(super) hunk_row_indices: Vec<usize>,
    pub(super) active_hunk_index: Option<usize>,
    pub(super) diff_context_lines: usize,
    pub(super) active_diff_file: Option<(String, Option<String>)>,

    #[allow(dead_code)]
    pub(super) diff_mode: DiffMode,
    pub(super) inspector_pos: InspectorPos,
    inspector_open: bool,
    repo_dropdown_open: bool,
    branch_dropdown_open: bool,
    pub(super) author_dropdown_open: bool,
    pub(super) repo_authors: Vec<RepoAuthor>,
    pub(super) authors_loaded: bool,
    pub(super) authors_loading: bool,
    pub(super) history_search_mode: bool,
    pub(super) history_search_loading: bool,
    pub(super) history_search_hits: Vec<HistorySearchHit>,
    pub(super) history_search_error: Option<String>,
    tag_popover: Option<TagPopoverState>,
    pub(super) context_highlight: Option<ContextTarget>,
    pub(super) context_diff_row_idx: Option<usize>,

    filter_input: Entity<InputState>,
    pub(super) list_state: ListState,
    pub(super) history_list_state: ListState,
    pub(super) diff_scroll: UniformListScrollHandle,
    pub(super) files_scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
    pub(super) table_focus_handle: FocusHandle,

    graph_gen: Arc<AtomicU64>,
    detail_gen: Arc<AtomicU64>,
    #[allow(dead_code)]
    diff_gen: Arc<AtomicU64>,
    history_search_gen: Arc<AtomicU64>,
    authors_gen: Arc<AtomicU64>,
    tag_gen: Arc<AtomicU64>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<GitGraphEvent> for GitGraphView {}
impl EventEmitter<GitGraphCloseRequest> for GitGraphView {}
impl EventEmitter<GitGraphContextMenuRequest> for GitGraphView {}
impl EventEmitter<GitGraphTabContextMenuRequest> for GitGraphView {}
impl EventEmitter<GitGraphOpenInOtherSplitRequest> for GitGraphView {}
impl EventEmitter<GitGraphOpenFileAtLineRequest> for GitGraphView {}
impl EventEmitter<GitGraphOpenRevisionFileRequest> for GitGraphView {}
impl EventEmitter<GitGraphOpenFileCompareRequest> for GitGraphView {}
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
                    if this.history_search_mode {
                        if this.query.text_filter.trim().is_empty() {
                            this.history_search_gen.fetch_add(1, Ordering::SeqCst);
                            this.history_search_loading = false;
                            this.history_search_hits.clear();
                            this.history_search_error = None;
                            cx.notify();
                        } else {
                            this.run_history_search(window, cx);
                        }
                    } else {
                        this.reload_graph(window, cx);
                    }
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
            collapsed_change_dirs: HashSet::new(),
            change_tree_flat: false,
            active_diff: None,
            highlighted_diff: None,
            diff_loading: false,
            hunk_row_indices: Vec::new(),
            active_hunk_index: None,
            diff_context_lines: DEFAULT_CONTEXT_LINES,
            active_diff_file: None,
            diff_mode: default_diff_mode,
            inspector_pos: default_inspector_pos,
            inspector_open: false,
            repo_dropdown_open: false,
            branch_dropdown_open: false,
            author_dropdown_open: false,
            repo_authors: Vec::new(),
            authors_loaded: false,
            authors_loading: false,
            history_search_mode: false,
            history_search_loading: false,
            history_search_hits: Vec::new(),
            history_search_error: None,
            tag_popover: None,
            context_highlight: None,
            context_diff_row_idx: None,
            filter_input,
            list_state: ListState::new(0, ListAlignment::Top, px(240.0)),
            history_list_state: ListState::new(0, ListAlignment::Top, px(240.0)),
            diff_scroll: UniformListScrollHandle::new(),
            files_scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            table_focus_handle: cx.focus_handle(),
            graph_gen: Arc::new(AtomicU64::new(0)),
            detail_gen: Arc::new(AtomicU64::new(0)),
            diff_gen: Arc::new(AtomicU64::new(0)),
            history_search_gen: Arc::new(AtomicU64::new(0)),
            authors_gen: Arc::new(AtomicU64::new(0)),
            tag_gen: Arc::new(AtomicU64::new(0)),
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

    #[allow(dead_code)]
    pub(super) fn is_diff_row_highlighted(&self, row_idx: usize, target: &ContextTarget) -> bool {
        if self.context_highlight.as_ref() != Some(target) {
            return false;
        }
        self.context_diff_row_idx.is_none() || self.context_diff_row_idx == Some(row_idx)
    }

    pub(super) fn has_active_filters(&self) -> bool {
        self.query.branch.is_some()
            || self.query.author.is_some()
            || self.query.path_filter.is_some()
            || !self.query.text_filter.trim().is_empty()
            || self.history_search_mode
    }

    pub(super) fn clear_all_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.branch = None;
        self.query.author = None;
        self.query.path_filter = None;
        self.query.text_filter.clear();
        self.history_search_mode = false;
        self.history_search_loading = false;
        self.history_search_hits.clear();
        self.history_search_error = None;
        self.history_search_gen.fetch_add(1, Ordering::SeqCst);
        let placeholder = strings(self.appearance.locale).git_graph.filter_placeholder;
        self.filter_input.update(cx, |inp, cx| {
            inp.set_placeholder(placeholder, window, cx);
            inp.set_value("", window, cx);
        });
        self.reload_graph(window, cx);
    }

    pub(super) fn filter_by_author(
        &mut self,
        author_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.query.author = Some(author_name);
        self.author_dropdown_open = false;
        if self.history_search_mode {
            self.history_search_mode = false;
            self.history_search_loading = false;
            self.history_search_hits.clear();
            self.history_search_error = None;
            self.history_search_gen.fetch_add(1, Ordering::SeqCst);
            let placeholder = strings(self.appearance.locale).git_graph.filter_placeholder;
            self.filter_input
                .update(cx, |inp, cx| inp.set_placeholder(placeholder, window, cx));
        }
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
        if self.history_search_mode {
            self.run_history_search(window, cx);
        } else {
            self.reload_graph(window, cx);
        }
    }

    /// Jumps to the previous diff hunk and centers it in the diff viewport.
    pub fn prev_hunk(&mut self, cx: &mut Context<Self>) {
        let Some(next) = step_hunk_index(self.active_hunk_index, self.hunk_row_indices.len(), -1)
        else {
            return;
        };
        self.active_hunk_index = Some(next);
        if let Some(&row_idx) = self.hunk_row_indices.get(next) {
            self.diff_scroll
                .scroll_to_item(row_idx, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// Jumps to the next diff hunk and centers it in the diff viewport.
    pub fn next_hunk(&mut self, cx: &mut Context<Self>) {
        let Some(next) = step_hunk_index(self.active_hunk_index, self.hunk_row_indices.len(), 1)
        else {
            return;
        };
        self.active_hunk_index = Some(next);
        if let Some(&row_idx) = self.hunk_row_indices.get(next) {
            self.diff_scroll
                .scroll_to_item(row_idx, ScrollStrategy::Center);
        }
        cx.notify();
    }

    #[allow(dead_code)]
    pub(super) fn set_diff_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        if self.diff_mode != mode {
            self.diff_mode = mode;
            self.context_diff_row_idx = None;
            self.sync_hunk_navigation(true);
            if let Some(hunk_idx) = self.active_hunk_index {
                if let Some(&row_idx) = self.hunk_row_indices.get(hunk_idx) {
                    self.diff_scroll
                        .scroll_to_item(row_idx, ScrollStrategy::Center);
                }
            }
            cx.notify();
        }
    }

    #[allow(dead_code)]
    pub(super) fn sync_hunk_navigation(&mut self, preserve_active: bool) {
        self.hunk_row_indices = self
            .highlighted_diff
            .as_ref()
            .map(|hl| hl.hunk_row_indices(self.diff_mode).to_vec())
            .unwrap_or_default();
        let total = self.hunk_row_indices.len();
        if total == 0 {
            self.active_hunk_index = None;
        } else if preserve_active {
            self.active_hunk_index = Some(
                self.active_hunk_index
                    .map_or(0, |idx| idx.min(total.saturating_sub(1))),
            );
        } else {
            self.active_hunk_index = Some(0);
        }
    }

    #[allow(dead_code)]
    pub(super) fn expand_diff_context(
        &mut self,
        extra_lines: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.diff_context_lines = self.diff_context_lines.saturating_add(extra_lines);
        self.reload_diff_with_context(window, cx);
    }

    #[allow(dead_code)]
    pub(super) fn expand_all_diff_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff_context_lines = usize::MAX;
        self.reload_diff_with_context(window, cx);
    }

    #[allow(dead_code)]
    pub(super) fn reset_diff_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff_context_lines = DEFAULT_CONTEXT_LINES;
        self.reload_diff_with_context(window, cx);
    }

    pub(super) fn concrete_revision_for_open(&self) -> Option<String> {
        resolve_open_revision(self.selected_hash.as_deref(), self.compare_hash.as_deref())
    }

    pub(super) fn toggle_change_dir(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.collapsed_change_dirs.remove(&path) {
            self.collapsed_change_dirs.insert(path);
        }
        cx.notify();
    }

    pub(super) fn select_changed_file(
        &mut self,
        file_idx: usize,
        open_compare: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.active_files().get(file_idx).cloned() else {
            return;
        };
        for dir in change_tree::ancestor_dir_paths(&file.path) {
            self.collapsed_change_dirs.remove(&dir);
        }
        self.selected_file_idx = file_idx;
        if open_compare {
            self.emit_file_compare(&file, cx);
        }
        cx.notify();
    }

    pub(super) fn expanded_preview_hash(&self) -> Option<&str> {
        if !self.inspector_open {
            return None;
        }
        self.compare_hash
            .as_deref()
            .or(self.selected_hash.as_deref())
    }

    pub(super) fn row_index_for_hash(&self, hash: &str) -> Option<usize> {
        if self.is_history_search_active() {
            return self.history_search_hits.iter().position(|h| h.hash == hash);
        }
        let page = self.page.as_ref()?;
        let offset = usize::from(page.uncommitted.is_some());
        if hash == UNCOMMITTED_HASH && page.uncommitted.is_some() {
            return Some(0);
        }
        page.commits
            .iter()
            .position(|c| c.hash == hash)
            .map(|pos| pos + offset)
    }

    pub(super) fn expanded_preview_row_index(&self) -> Option<usize> {
        let hash = self.expanded_preview_hash()?;
        self.row_index_for_hash(hash)
    }

    pub(super) fn remeasure_graph_row(&self, idx: Option<usize>) {
        let Some(idx) = idx else {
            return;
        };
        if self.is_history_search_active() {
            if idx < self.history_list_state.item_count() {
                self.history_list_state.remeasure_items(idx..idx + 1);
            }
        } else if idx < self.list_state.item_count() {
            self.list_state.remeasure_items(idx..idx + 1);
        }
    }

    pub(super) fn close_inline_preview(&mut self, cx: &mut Context<Self>) {
        let prev = self.expanded_preview_row_index();
        self.inspector_open = false;
        self.compare_hash = None;
        self.compare_files = None;
        self.remeasure_graph_row(prev);
        cx.notify();
    }

    pub(super) fn emit_file_compare(&self, file: &FileChangeItem, cx: &mut Context<Self>) {
        let parents = if self.compare_hash.is_some() {
            Vec::new()
        } else {
            self.details
                .as_ref()
                .map(|d| d.parents.clone())
                .unwrap_or_default()
        };
        let disk_exists = self.existing_disk_files.contains(&file.path);
        let sides = resolve_file_compare_sides(
            self.selected_hash.as_deref(),
            self.compare_hash.as_deref(),
            &parents,
            &file.path,
            &file.old_path,
            file.kind,
            disk_exists,
        );
        if sides.left_revision.is_none() && sides.right_revision.is_none() && !sides.open_live_right
        {
            return;
        }
        cx.emit(GitGraphOpenFileCompareRequest {
            repo_id: self.repo.id.clone(),
            live_root: self.repo.root_path.clone(),
            sides,
        });
    }

    pub(super) fn is_history_search_active(&self) -> bool {
        self.history_search_mode && !self.query.text_filter.trim().is_empty()
    }

    pub(super) fn toggle_history_search_mode(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.history_search_mode {
            self.exit_history_search(window, cx);
            return;
        }
        self.history_search_mode = true;
        self.history_search_error = None;
        let placeholder = strings(self.appearance.locale)
            .git_graph
            .full_history_placeholder;
        self.filter_input.update(cx, |inp, cx| {
            inp.set_placeholder(placeholder, window, cx);
            inp.focus(window, cx);
        });
        if !self.query.text_filter.trim().is_empty() {
            self.run_history_search(window, cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn exit_history_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history_search_mode = false;
        self.history_search_loading = false;
        self.history_search_hits.clear();
        self.history_search_error = None;
        self.history_search_gen.fetch_add(1, Ordering::SeqCst);
        let placeholder = strings(self.appearance.locale).git_graph.filter_placeholder;
        self.filter_input
            .update(cx, |inp, cx| inp.set_placeholder(placeholder, window, cx));
        self.reload_graph(window, cx);
    }

    pub(super) fn dismiss_tag_popover(&mut self, cx: &mut Context<Self>) {
        if self.tag_popover.is_some() {
            self.tag_gen.fetch_add(1, Ordering::SeqCst);
            self.tag_popover = None;
            cx.notify();
        }
    }

    pub(super) fn handle_graph_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = &ev.keystroke.modifiers;
        let key = ev.keystroke.key.as_str();

        // Alt+Up / Alt+Down or F7 / Shift+F7 navigate diff hunks when inspector is open
        if mods.alt && !mods.control && !mods.platform {
            match key {
                "up" => {
                    self.prev_hunk(cx);
                    cx.stop_propagation();
                    window.prevent_default();
                    return;
                }
                "down" => {
                    self.next_hunk(cx);
                    cx.stop_propagation();
                    window.prevent_default();
                    return;
                }
                _ => {}
            }
        }
        if key == "f7" && !mods.control && !mods.platform && !mods.alt {
            if mods.shift {
                self.prev_hunk(cx);
            } else {
                self.next_hunk(cx);
            }
            cx.stop_propagation();
            window.prevent_default();
            return;
        }

        if mods.control || mods.platform || mods.alt {
            return;
        }

        let action = match key {
            "up" | "k" => Some(GraphNavAction::Up),
            "down" | "j" => Some(GraphNavAction::Down),
            "home" => Some(GraphNavAction::Home),
            "end" => Some(GraphNavAction::End),
            "pageup" => Some(GraphNavAction::PageUp),
            "pagedown" => Some(GraphNavAction::PageDown),
            _ => None,
        };

        if let Some(action) = action {
            self.navigate_graph(action, window, cx);
            cx.stop_propagation();
            window.prevent_default();
        }
    }

    fn navigate_graph(
        &mut self,
        action: GraphNavAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let total = self.total_rows();
        if total == 0 {
            return;
        }
        let current = self.selected_row_index();
        let Some(target_idx) =
            compute_nav_target_index(current, total, action, GRAPH_PAGE_NAV_STEP)
        else {
            return;
        };

        // If already at the final row and pressing Down/End/PageDown when more commits exist, load next page.
        if !self.is_history_search_active()
            && !self.loading
            && current == Some(total - 1)
            && target_idx == total - 1
            && matches!(
                action,
                GraphNavAction::Down | GraphNavAction::End | GraphNavAction::PageDown
            )
            && self.page.as_ref().is_some_and(|p| p.more_available)
        {
            self.load_more_commits(window, cx);
            return;
        }

        let Some(hash) = self.row_hash_at(target_idx) else {
            return;
        };
        if self.is_history_search_active() {
            self.history_list_state.scroll_to_reveal_item(target_idx);
        } else {
            self.list_state.scroll_to_reveal_item(target_idx);
        }
        if self.selected_hash.as_deref() != Some(hash.as_str()) || self.compare_hash.is_some() {
            self.select_commit(hash, false, window, cx);
        }
    }

    fn selected_row_index(&self) -> Option<usize> {
        let sel = self.selected_hash.as_deref()?;
        if self.is_history_search_active() {
            return self.history_search_hits.iter().position(|h| h.hash == sel);
        }
        let page = self.page.as_ref()?;
        let offset = usize::from(page.uncommitted.is_some());
        if sel == UNCOMMITTED_HASH && page.uncommitted.is_some() {
            return Some(0);
        }
        page.commits
            .iter()
            .position(|c| c.hash == sel)
            .map(|pos| pos + offset)
    }

    fn row_hash_at(&self, index: usize) -> Option<String> {
        if self.is_history_search_active() {
            return self.history_search_hits.get(index).map(|h| h.hash.clone());
        }
        self.row_commit_at(index).map(|entry| match entry {
            RowEntry::Uncommitted(_) => UNCOMMITTED_HASH.to_string(),
            RowEntry::Commit(cm) => cm.hash.clone(),
        })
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
        let prev = self.expanded_preview_row_index();
        self.compare_hash = None;
        self.compare_files = None;
        let next = self.expanded_preview_row_index();
        self.remeasure_graph_row(prev);
        if next != prev {
            self.remeasure_graph_row(next);
        }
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
        if self.selected_hash.as_deref() == Some(hash.as_str())
            && self.inspector_open
            && self.compare_hash.is_none()
        {
            return;
        }
        self.select_commit(hash, false, window, cx);
    }

    pub(super) fn review_working_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_hash.as_deref() == Some(UNCOMMITTED_HASH)
            && self.inspector_open
            && self.compare_hash.is_none()
        {
            self.scroll_to_commit_hash(UNCOMMITTED_HASH);
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        self.select_commit(UNCOMMITTED_HASH.to_string(), false, window, cx);
        self.scroll_to_commit_hash(UNCOMMITTED_HASH);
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
        self.list_state.remeasure();
        self.history_list_state.remeasure();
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
        if self.repo_dropdown_open
            || self.branch_dropdown_open
            || self.author_dropdown_open
            || self.tag_popover.is_some()
        {
            self.repo_dropdown_open = false;
            self.branch_dropdown_open = false;
            self.author_dropdown_open = false;
            if self.tag_popover.is_some() {
                self.tag_gen.fetch_add(1, Ordering::SeqCst);
                self.tag_popover = None;
            }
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
        self.query.author = None;
        self.query.path_filter = None;
        self.query.text_filter.clear();
        self.history_search_mode = false;
        self.history_search_loading = false;
        self.history_search_hits.clear();
        self.history_search_error = None;
        self.history_search_gen.fetch_add(1, Ordering::SeqCst);
        let placeholder = strings(self.appearance.locale).git_graph.filter_placeholder;
        self.filter_input.update(cx, |inp, cx| {
            inp.set_placeholder(placeholder, window, cx);
            inp.set_value("", window, cx);
        });
        self.selected_hash = None;
        self.compare_hash = None;
        self.inspector_open = false;
        self.details = None;
        self.compare_files = None;
        self.list_state.reset(0);
        self.history_list_state.reset(0);
        self.existing_disk_files.clear();
        self.active_diff = None;
        self.highlighted_diff = None;
        self.hunk_row_indices.clear();
        self.active_hunk_index = None;
        self.diff_context_lines = DEFAULT_CONTEXT_LINES;
        self.active_diff_file = None;
        self.selected_file_idx = 0;
        self.repo_dropdown_open = false;
        self.branch_dropdown_open = false;
        self.author_dropdown_open = false;
        self.repo_authors.clear();
        self.authors_loaded = false;
        self.authors_loading = false;
        self.authors_gen.fetch_add(1, Ordering::SeqCst);
        self.tag_popover = None;
        self.tag_gen.fetch_add(1, Ordering::SeqCst);
        self.context_highlight = None;
        self.context_diff_row_idx = None;
        self.reload_graph(window, cx);
    }
}

impl Render for GitGraphView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let body = self.render_graph_table(cx);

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
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if this.dismiss_popups(cx) {
                        cx.stop_propagation();
                        window.prevent_default();
                    } else if this.inspector_open {
                        this.close_inline_preview(cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    } else if this.history_search_mode {
                        this.exit_history_search(window, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if !this
                    .filter_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                {
                    this.handle_graph_key_down(ev, window, cx);
                }
            }))
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(body),
            )
            .when_some(self.tag_popover.as_ref(), |this, popover| {
                this.child(self.render_tag_popover(popover, cx))
            })
    }
}
