//! Complete read-only Git Graph panel (`git-graph-rs` style daily inspection).

pub mod graph_canvas;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use chrono::{Local, TimeZone};
use gpui::{
    Anchor, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, ScrollHandle,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled, Subscription,
    UniformListScrollHandle, Window, anchored, deferred, div, point, prelude::FluentBuilder as _,
    px, rems, rgb, uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Sizable, h_resizable, resizable_panel, v_resizable};
use gitvein_config::{DiffMode, InspectorPos};
use gitvein_git::{
    CommitDetails, CommitRow, DiffDocument, DiffLineKind, DiffTarget, FileChangeItem,
    FileChangeKind, GitService, GraphPage, GraphQuery, RefBadgeKind, RepoSummary, UNCOMMITTED_HASH,
};
use gitvein_graph::GraphLayout;
use gitvein_workspace::{DiscoveredRepo, RepoId};

use crate::theme::{AppearanceSettings, GitVeinColors};
use graph_canvas::{graph_column_width_scaled, render_graph_cell};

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

pub struct GitGraphView {
    repo: DiscoveredRepo,
    child_repo_roots: Vec<PathBuf>,
    available_repos: Vec<RepoOption>,
    git_service: Arc<GitService>,
    appearance: AppearanceSettings,
    colors: GitVeinColors,
    page_size: u32,

    query: GraphQuery,
    page: Option<GraphPage>,
    layout: Arc<GraphLayout>,
    loading: bool,
    error: Option<String>,

    selected_hash: Option<String>,
    compare_hash: Option<String>,
    details: Option<CommitDetails>,
    compare_files: Option<Vec<FileChangeItem>>,
    existing_disk_files: HashSet<String>,
    selected_file_idx: usize,
    active_diff: Option<DiffDocument>,
    diff_loading: bool,

    diff_mode: DiffMode,
    inspector_pos: InspectorPos,
    inspector_open: bool,
    repo_dropdown_open: bool,
    branch_dropdown_open: bool,

    filter_input: Entity<InputState>,
    list_scroll: UniformListScrollHandle,
    diff_scroll: ScrollHandle,
    files_scroll: ScrollHandle,
    focus_handle: FocusHandle,

    graph_gen: Arc<AtomicU64>,
    detail_gen: Arc<AtomicU64>,
    diff_gen: Arc<AtomicU64>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<GitGraphEvent> for GitGraphView {}

impl Focusable for GitGraphView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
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
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("过滤本仓提交..."));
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
            diff_loading: false,
            diff_mode: default_diff_mode,
            inspector_pos: default_inspector_pos,
            inspector_open: true,
            repo_dropdown_open: false,
            branch_dropdown_open: false,
            filter_input,
            list_scroll: UniformListScrollHandle::new(),
            diff_scroll: ScrollHandle::new(),
            files_scroll: ScrollHandle::new(),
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

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        cx.notify();
    }

    pub fn update_git_preferences(
        &mut self,
        git_service: Arc<GitService>,
        page_size: u32,
        cx: &mut Context<Self>,
    ) {
        self.git_service = git_service;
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
        self.selected_file_idx = 0;
        self.repo_dropdown_open = false;
        self.branch_dropdown_open = false;
        self.reload_graph(window, cx);
    }

    pub fn reload_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gen = self.graph_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.loading = true;
        self.error = None;
        let repo = self.repo.clone();
        let query = self.query.clone();
        let children = self.child_repo_roots.clone();
        let service = Arc::clone(&self.git_service);
        let gen_counter = Arc::clone(&self.graph_gen);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let page = service.load_graph_page(&repo, &query, &children)?;
                    let layout = Arc::new(GraphLayout::from_page(&page));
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
                        let keep_selected =
                            view.selected_hash.as_deref().is_some_and(&hash_in_page);
                        let keep_compare = keep_selected
                            && view.compare_hash.as_deref().is_some_and(&hash_in_page);
                        let target_hash = if keep_selected {
                            view.selected_hash.clone()
                        } else {
                            first_hash
                        };
                        view.page = Some(page);
                        view.layout = layout;
                        if keep_compare {
                            // Preserve active Compare(from, to) across background refresh / load_more;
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
                                // Only reload details if it's Working Tree or we haven't loaded details yet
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

    fn load_more_commits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.max_commits = self.query.max_commits.saturating_add(self.page_size);
        self.reload_graph(window, cx);
    }

    fn select_commit(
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

    fn scroll_to_commit_hash(&self, hash: &str) {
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
                        if let Some(f) = target_file {
                            view.load_active_file_diff(f.path, Some(f.old_path), window, cx);
                        } else {
                            view.active_diff = None;
                        }
                    }
                    Err(err) => {
                        view.details = None;
                        view.existing_disk_files.clear();
                        view.active_diff = None;
                        cx.emit(GitGraphEvent::Toast(format!("加载提交详情失败: {err}")));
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
                        if let Some(f) = target_file {
                            view.load_active_file_diff(f.path, Some(f.old_path), window, cx);
                        } else {
                            view.active_diff = None;
                        }
                    }
                    Err(err) => {
                        view.compare_files = Some(Vec::new());
                        view.existing_disk_files.clear();
                        view.active_diff = None;
                        cx.emit(GitGraphEvent::Toast(format!("对比提交失败: {err}")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_active_file_diff(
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
                    service.file_diff_with_old_path(&repo, &target, &file_path, old_path.as_deref())
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update(cx, |view, cx| {
                view.diff_loading = false;
                match res {
                    Ok(doc) => view.active_diff = Some(doc),
                    Err(err) => {
                        view.active_diff = None;
                        cx.emit(GitGraphEvent::Toast(format!("加载 Diff 失败: {err}")));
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

    fn active_files(&self) -> &[FileChangeItem] {
        if let Some(cmp_files) = &self.compare_files {
            cmp_files
        } else if let Some(details) = &self.details {
            &details.files
        } else {
            &[]
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let cur_summary = self
            .available_repos
            .iter()
            .find(|r| r.repo.id == self.repo.id)
            .and_then(|r| r.summary.as_ref());
        let repo_label = match cur_summary {
            Some(s) if s.dirty_count > 0 => {
                format!("{} · {} (~{})", self.repo.name, s.head_label, s.dirty_count)
            }
            Some(s) => format!("{} · {}", self.repo.name, s.head_label),
            None => self.repo.name.clone(),
        };
        let branch_label = self
            .query
            .branch
            .as_deref()
            .unwrap_or("全部")
            .to_string();
        let repo_was_open = self.repo_dropdown_open;
        let branch_was_open = self.branch_dropdown_open;
        let show_remotes = self.query.show_remote_branches;
        let path_filter = self.query.path_filter.clone();
        let compare_badge = match (&self.selected_hash, &self.compare_hash) {
            (Some(a), Some(b)) => Some(format!(
                "对比 {} ↔ {} ×",
                short_label(a),
                short_label(b)
            )),
            _ => None,
        };
        let pos_label = match self.inspector_pos {
            InspectorPos::Bottom => "详情: 底部",
            InspectorPos::Right => "详情: 右侧",
        };
        let insp_label = if self.inspector_open {
            "收起详情"
        } else {
            "显示详情"
        };

        div()
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.card))
            .border_b_1()
            .border_color(rgb(c.border))
            .px_2()
            .py_1()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("graph-repo-switcher")
                                    .h(px(24.0))
                                    .max_w(px(220.0))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(if self.repo_dropdown_open {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.border)
                                    })
                                    .text_color(rgb(c.foreground))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            if this.repo_dropdown_open == repo_was_open {
                                                this.repo_dropdown_open = !repo_was_open;
                                                this.branch_dropdown_open = false;
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child(div().min_w_0().truncate().child(repo_label))
                                    .child(div().flex_shrink_0().child("▾")),
                            )
                            .when(self.repo_dropdown_open, |this| {
                                this.child(
                                    div().absolute().top_full().left_0().child(
                                        deferred(
                                            anchored()
                                                .anchor(Anchor::TopLeft)
                                                .offset(point(px(0.0), px(4.0)))
                                                .snap_to_window_with_margin(px(8.0))
                                                .child(self.render_repo_dropdown_menu(cx)),
                                        )
                                        .with_priority(1),
                                    ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("graph-branch-switcher")
                                    .h(px(24.0))
                                    .max_w(px(160.0))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(if self.branch_dropdown_open {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.border)
                                    })
                                    .text_color(rgb(c.foreground))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            if this.branch_dropdown_open == branch_was_open {
                                                this.branch_dropdown_open = !branch_was_open;
                                                this.repo_dropdown_open = false;
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(format!("分支: {branch_label}")),
                                    )
                                    .child(div().flex_shrink_0().child("▾")),
                            )
                            .when(self.branch_dropdown_open, |this| {
                                this.child(
                                    div().absolute().top_full().left_0().child(
                                        deferred(
                                            anchored()
                                                .anchor(Anchor::TopLeft)
                                                .offset(point(px(0.0), px(4.0)))
                                                .snap_to_window_with_margin(px(8.0))
                                                .child(self.render_branch_dropdown_menu(cx)),
                                        )
                                        .with_priority(1),
                                    ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("graph-toggle-remotes")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if show_remotes {
                                GitVeinColors::with_alpha(c.primary, 0.55)
                            } else {
                                rgb(c.border).into()
                            })
                            .bg(if show_remotes {
                                GitVeinColors::with_alpha(c.primary, 0.14)
                            } else {
                                rgb(c.background).into()
                            })
                            .text_color(if show_remotes {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.query.show_remote_branches = !this.query.show_remote_branches;
                                this.reload_graph(window, cx);
                            }))
                            .child(if show_remotes { "☑ 远端" } else { "☐ 远端" }),
                    )
                    .child(
                        div()
                            .w(px(176.0))
                            .child(Input::new(&self.filter_input).xsmall().cleanable(true)),
                    )
                    .when_some(path_filter, |this, path| {
                        this.child(
                            div()
                                .id("graph-clear-path-filter")
                                .h(px(24.0))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.primary, 0.16))
                                .border_1()
                                .border_color(GitVeinColors::with_alpha(c.primary, 0.55))
                                .text_color(rgb(c.foreground))
                                .flex()
                                .items_center()
                                .gap_1()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.query.path_filter = None;
                                    this.reload_graph(window, cx);
                                }))
                                .child(format!("文件历史: {path} ×")),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .when_some(compare_badge, |this, label| {
                        this.child(
                            div()
                                .id("graph-clear-compare")
                                .h(px(24.0))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.warning, 0.2))
                                .border_1()
                                .border_color(GitVeinColors::with_alpha(c.warning, 0.6))
                                .text_color(rgb(c.foreground))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.compare_hash = None;
                                    this.compare_files = None;
                                    if let Some(h) = this.selected_hash.clone() {
                                        this.load_details(h, window, cx);
                                    }
                                    cx.notify();
                                }))
                                .child(label),
                        )
                    })
                    .child(
                        div()
                            .id("graph-toggle-pos")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |s| s.text_color(rgb(c.foreground)).border_color(rgb(c.primary)))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_pos = match this.inspector_pos {
                                    InspectorPos::Bottom => InspectorPos::Right,
                                    InspectorPos::Right => InspectorPos::Bottom,
                                };
                                cx.notify();
                            }))
                            .child(pos_label),
                    )
                    .child(
                        div()
                            .id("graph-toggle-inspector")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |s| s.text_color(rgb(c.foreground)).border_color(rgb(c.primary)))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = !this.inspector_open;
                                cx.notify();
                            }))
                            .child(insp_label),
                    ),
            )
    }

    fn render_repo_dropdown_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        div()
            .id("repo-dropdown-menu")
            .occlude()
            .w(px(280.0))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .bg(rgb(c.card))
            .border_1()
            .border_color(rgb(c.border))
            .rounded(px(6.0))
            .shadow_lg()
            .p_1()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.repo_dropdown_open {
                    this.repo_dropdown_open = false;
                    cx.notify();
                }
            }))
            .children(self.available_repos.iter().enumerate().map(|(i, opt)| {
                let is_cur = opt.repo.id == self.repo.id;
                let target_id = opt.repo.id.clone();
                let label = match &opt.summary {
                    Some(s) if s.dirty_count > 0 => {
                        format!("{} · {} (~{})", opt.repo.name, s.head_label, s.dirty_count)
                    }
                    Some(s) => format!("{} · {}", opt.repo.name, s.head_label),
                    None => opt.repo.name.clone(),
                };
                div()
                    .id(("repo-opt", i))
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .text_xs()
                    .truncate()
                    .bg(if is_cur {
                        GitVeinColors::with_alpha(c.primary, 0.2)
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(rgb(c.foreground))
                    .hover(move |s| s.bg(rgb(c.accent)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.repo_dropdown_open = false;
                        cx.emit(GitGraphEvent::SwitchRepo(target_id.clone()));
                        cx.notify();
                    }))
                    .child(label)
            }))
    }

    fn render_branch_dropdown_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let branches: Vec<String> = self
            .page
            .as_ref()
            .map(|p| p.branches.clone())
            .unwrap_or_default();
        div()
            .id("branch-dropdown-menu")
            .occlude()
            .w(px(240.0))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .bg(rgb(c.card))
            .border_1()
            .border_color(rgb(c.border))
            .rounded(px(6.0))
            .shadow_lg()
            .p_1()
            .flex()
            .flex_col()
            .gap_0p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.branch_dropdown_open {
                    this.branch_dropdown_open = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("branch-opt-all")
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .text_xs()
                    .truncate()
                    .bg(if self.query.branch.is_none() {
                        GitVeinColors::with_alpha(c.primary, 0.2)
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(rgb(c.foreground))
                    .hover(move |s| s.bg(rgb(c.accent)))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.branch_dropdown_open = false;
                        this.query.branch = None;
                        this.reload_graph(window, cx);
                    }))
                    .child("全部分支"),
            )
            .children(branches.into_iter().enumerate().map(|(i, b)| {
                let is_cur = self.query.branch.as_deref() == Some(b.as_str());
                let branch_name = b.clone();
                div()
                    .id(("branch-opt", i))
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .text_xs()
                    .truncate()
                    .bg(if is_cur {
                        GitVeinColors::with_alpha(c.primary, 0.2)
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(rgb(c.foreground))
                    .hover(move |s| s.bg(rgb(c.accent)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.branch_dropdown_open = false;
                        this.query.branch = Some(branch_name.clone());
                        this.reload_graph(window, cx);
                    }))
                    .child(b)
            }))
    }

    fn render_graph_table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let app = &self.appearance;
        let graph_w = graph_column_width_scaled(&self.layout, app.ui_scale);
        let date_w = app.scale(96.0);
        let author_w = app.scale(86.0);
        let sha_w = app.scale(64.0);
        let row_count = self.total_rows();
        let more_available = self.page.as_ref().is_some_and(|p| p.more_available);

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Table header
                div()
                    .h(px(app.scale(26.0)))
                    .flex_shrink_0()
                    .bg(rgb(c.sidebar))
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .px_2()
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(rgb(c.muted_foreground))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(div().w(px(graph_w)).flex_shrink_0().child("Graph"))
                    .child(div().flex_1().min_w_0().px_2().child("Description"))
                    .child(div().w(px(date_w)).flex_shrink_0().child("Date"))
                    .child(div().w(px(author_w)).flex_shrink_0().child("Author"))
                    .child(div().w(px(sha_w)).flex_shrink_0().text_right().child("Commit")),
            )
            .child(if let Some(err) = &self.error {
                div()
                    .flex_1()
                    .p_6()
                    .text_xs()
                    .text_color(rgb(c.error))
                    .child(format!("无法读取仓库历史: {err}"))
                    .into_any_element()
            } else if self.loading && row_count == 0 {
                div()
                    .flex_1()
                    .p_6()
                    .text_xs()
                    .text_color(rgb(c.muted_foreground))
                    .child("正在读取 Git 提交图谱...")
                    .into_any_element()
            } else if row_count == 0 {
                div()
                    .flex_1()
                    .p_6()
                    .text_xs()
                    .text_color(rgb(c.muted_foreground))
                    .child("没有匹配当前筛选条件的提交记录")
                    .into_any_element()
            } else {
                let entity = cx.entity().clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        uniform_list("git-graph-rows", row_count, move |range, _window, cx| {
                            let view = entity.read(cx);
                            let c = view.colors;
                            let ui_scale = view.appearance.ui_scale;
                            let row_h = view.appearance.graph_row_height();
                            let badge_h = view.appearance.scale(18.0);
                            let date_w = view.appearance.scale(96.0);
                            let author_w = view.appearance.scale(86.0);
                            let sha_w = view.appearance.scale(64.0);
                            let layout = Arc::clone(&view.layout);
                            let gw = graph_column_width_scaled(&layout, ui_scale);
                            let show_remotes = view.query.show_remote_branches;
                            let sel_hash = view.selected_hash.as_deref();
                            let cmp_hash = view.compare_hash.as_deref();

                            range
                                .map(|idx| {
                                    let Some(entry) = view.row_commit_at(idx) else {
                                        return div().h(px(row_h)).into_any_element();
                                    };
                                    let (hash_owned, subject, date_str, author, short, is_uncommitted, refs) =
                                        match entry {
                                            RowEntry::Uncommitted(cnt) => (
                                                UNCOMMITTED_HASH.to_string(),
                                                format!("Uncommitted Changes ({cnt})"),
                                                "工作区".to_string(),
                                                "Working Tree".to_string(),
                                                "WORK".to_string(),
                                                true,
                                                Vec::new(),
                                            ),
                                            RowEntry::Commit(cm) => (
                                                cm.hash.clone(),
                                                cm.subject.clone(),
                                                format_timestamp(cm.timestamp),
                                                cm.author.clone(),
                                                cm.short_hash.clone(),
                                                false,
                                                cm.refs
                                                    .iter()
                                                    .filter(|r| {
                                                        show_remotes || r.kind != RefBadgeKind::RemoteBranch
                                                    })
                                                    .cloned()
                                                    .collect(),
                                            ),
                                        };
                                    let is_sel = sel_hash == Some(hash_owned.as_str());
                                    let is_cmp = cmp_hash == Some(hash_owned.as_str());
                                    let row_bg = if is_sel {
                                        GitVeinColors::with_alpha(c.primary, 0.16)
                                    } else if is_cmp {
                                        GitVeinColors::with_alpha(c.warning, 0.18)
                                    } else {
                                        gpui::transparent_black()
                                    };
                                    let ent_click = entity.clone();
                                    let click_hash = hash_owned.clone();

                                    div()
                                        .id(("commit-row", idx))
                                        .h(px(row_h))
                                        .w_full()
                                        .px_2()
                                        .flex()
                                        .items_center()
                                        .bg(row_bg)
                                        .border_b_1()
                                        .border_color(GitVeinColors::with_alpha(c.border, 0.35))
                                        .hover(move |s| {
                                            if !is_sel && !is_cmp {
                                                s.bg(GitVeinColors::with_alpha(c.foreground, 0.05))
                                            } else {
                                                s
                                            }
                                        })
                                        .text_xs()
                                        .cursor_pointer()
                                        .on_click(move |ev, window, cx| {
                                            let shift = ev.modifiers().shift;
                                            let h = click_hash.clone();
                                            ent_click.update(cx, |this, cx| {
                                                this.select_commit(h, shift, window, cx);
                                            });
                                        })
                                        .child(render_graph_cell(Arc::clone(&layout), idx, gw, ui_scale, c))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .px_2()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .overflow_hidden()
                                                .children(refs.into_iter().map(|badge| {
                                                    render_ref_badge(&badge.name, badge.kind, badge_h, c)
                                                }))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(rems(0.8125))
                                                        .text_color(if is_uncommitted {
                                                            rgb(c.warning)
                                                        } else {
                                                            rgb(c.foreground)
                                                        })
                                                        .when(is_uncommitted, |d| {
                                                            d.font_weight(gpui::FontWeight::MEDIUM)
                                                        })
                                                        .child(subject),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(date_w))
                                                .flex_shrink_0()
                                                .truncate()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(date_str),
                                        )
                                        .child(
                                            div()
                                                .w(px(author_w))
                                                .flex_shrink_0()
                                                .truncate()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(author),
                                        )
                                        .child(
                                            div()
                                                .w(px(sha_w))
                                                .flex_shrink_0()
                                                .text_right()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(short),
                                        )
                                        .into_any_element()
                                })
                                .collect()
                        })
                        .track_scroll(&self.list_scroll)
                        .flex_1()
                        .min_h_0(),
                    )
                    .when(more_available, |this| {
                        let page_size = self.page_size;
                        this.child(
                            div()
                                .id("graph-load-more")
                                .h(px(self.appearance.scale(28.0)))
                                .flex_shrink_0()
                                .bg(rgb(c.sidebar))
                                .border_t_1()
                                .border_color(rgb(c.border))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(rgb(c.link))
                                .hover(move |s| s.bg(rgb(c.accent)))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.load_more_commits(window, cx);
                                }))
                                .child(format!("加载更多提交 (+{page_size})")),
                        )
                    })
                    .into_any_element()
            })
    }

    fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let is_right = self.inspector_pos == InspectorPos::Right;
        let files = self.active_files();
        let active_file = files.get(self.selected_file_idx);

        let header_title = match (&self.selected_hash, &self.compare_hash, &self.details) {
            (Some(a), Some(b), _) => format!("Compare {} ↔ {}", short_label(a), short_label(b)),
            (_, None, Some(d)) if d.is_uncommitted => "Working Tree · Uncommitted Changes".to_string(),
            (_, None, Some(d)) => format!("{}  {}", d.short_hash, d.body.lines().next().unwrap_or("")),
            _ => "未选择提交".to_string(),
        };

        let container = div()
            .size_full()
            .bg(rgb(c.sidebar))
            .border_color(rgb(c.border))
            .flex()
            .flex_col()
            .overflow_hidden();

        let container = if is_right {
            container.border_l_1()
        } else {
            container.border_t_1()
        };

        container
            .child(
                // Inspector top bar
                div()
                    .h(px(30.0))
                    .flex_shrink_0()
                    .bg(rgb(c.card))
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(c.foreground))
                            .child(header_title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .child(self.render_diff_mode_btn("Inline", DiffMode::Inline, cx))
                            .child(self.render_diff_mode_btn("并排", DiffMode::SideBySide, cx)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(is_right, |d| d.flex_col())
                    .when(!is_right, |d| d.flex_row())
                    .overflow_hidden()
                    .child(self.render_inspector_left(is_right, cx))
                    .child(self.render_diff_pane(active_file, cx)),
            )
    }

    fn render_diff_mode_btn(
        &self,
        label: &'static str,
        mode: DiffMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = self.colors;
        let active = self.diff_mode == mode;
        div()
            .id(SharedString::from(format!("diff-mode-{label}")))
            .px_2()
            .py_0p5()
            .rounded(px(4.0))
            .border_1()
            .border_color(if active { rgb(c.primary) } else { rgb(c.border) })
            .bg(if active {
                rgb(c.primary)
            } else {
                rgb(c.background)
            })
            .text_color(if active {
                rgb(c.primary_foreground)
            } else {
                rgb(c.muted_foreground)
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.diff_mode = mode;
                cx.notify();
            }))
            .child(label)
    }

    fn render_inspector_left(&self, is_right: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let files = self.active_files().to_vec();
        let selected_idx = self.selected_file_idx;
        let repo_root = self.repo.root_path.clone();

        let pane = div()
            .flex_shrink_0()
            .border_color(rgb(c.border))
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_hidden();
        let pane = if is_right {
            pane.h(px(190.0)).w_full().border_b_1()
        } else {
            pane.w(px(290.0)).h_full().border_r_1()
        };

        pane.when(self.compare_hash.is_none(), |this| {
            this.when_some(self.details.as_ref(), |this, details| {
                let parents = details.parents.clone();
                let author_line = if details.author_email.is_empty() {
                    details.author.clone()
                } else {
                    format!("{} <{}>", details.author, details.author_email)
                };
                let date_line = if details.author_date > 0 {
                    format_timestamp(details.author_date)
                } else {
                    String::new()
                };
                this.child(
                    div()
                        .p_2()
                        .border_b_1()
                        .border_color(rgb(c.border))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_xs()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .text_color(rgb(c.muted_foreground))
                                .child(div().truncate().child(author_line))
                                .child(div().flex_shrink_0().child(date_line)),
                        )
                        .child(
                            div()
                                .text_color(rgb(c.foreground))
                                .max_h(px(54.0))
                                .overflow_hidden()
                                .child(details.body.clone()),
                        )
                        .when(!parents.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .flex_wrap()
                                    .text_color(rgb(c.muted_foreground))
                                    .child("Parents:")
                                    .children(parents.into_iter().enumerate().map(|(pi, p)| {
                                        let short = short_label(&p);
                                        let jump_hash = p.clone();
                                        div()
                                            .id(("parent-sha", pi))
                                            .px_1()
                                            .rounded(px(3.0))
                                            .bg(rgb(c.card))
                                            .border_1()
                                            .border_color(rgb(c.border))
                                            .text_color(rgb(c.link))
                                            .hover(move |s| s.border_color(rgb(c.primary)))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.scroll_to_commit_hash(&jump_hash);
                                                this.select_commit(
                                                    jump_hash.clone(),
                                                    false,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(short)
                                    })),
                            )
                        }),
                )
            })
        })
        .child(
            div()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(GitVeinColors::with_alpha(c.border, 0.6))
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .text_color(rgb(c.muted_foreground))
                .child(format!("变动文件 ({})", files.len()))
                .child("只读审阅"),
        )
        .child(
            div()
                .id("inspector-files-list")
                .track_scroll(&self.files_scroll)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_1()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(files.into_iter().enumerate().map(|(idx, file)| {
                    let is_sel = idx == selected_idx;
                    let status_color = match file.kind {
                        FileChangeKind::Added | FileChangeKind::Untracked => c.success,
                        FileChangeKind::Deleted => c.error,
                        FileChangeKind::Modified => c.warning,
                        FileChangeKind::Renamed => c.primary,
                    };
                    let path_for_select = file.path.clone();
                    let old_path_for_select = file.old_path.clone();
                    let path_for_history = file.path.clone();
                    let full_disk_path = repo_root.join(&file.path);
                    let disk_exists = self.existing_disk_files.contains(&file.path);

                    div()
                        .id(("changed-file", idx))
                        .px_1p5()
                        .py_1()
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .bg(if is_sel {
                            GitVeinColors::with_alpha(c.primary, 0.16)
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(move |s| {
                            if !is_sel {
                                s.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                            } else {
                                s
                            }
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.selected_file_idx = idx;
                            this.load_active_file_diff(
                                path_for_select.clone(),
                                Some(old_path_for_select.clone()),
                                window,
                                cx,
                            );
                            cx.notify();
                        }))
                        .child(
                            div()
                                .w(px(14.0))
                                .flex_shrink_0()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(rgb(status_color))
                                .child(file.kind.short_code()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(c.foreground))
                                .child(file.path.clone()),
                        )
                        .when_some(file.additions, |d, a| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(rgb(c.success))
                                    .child(format!("+{a}")),
                            )
                        })
                        .when_some(file.deletions, |d, del| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(rgb(c.error))
                                    .child(format!("-{del}")),
                            )
                        })
                        .child(
                            div()
                                .id(("file-hist-btn", idx))
                                .px_1()
                                .rounded(px(3.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.muted_foreground))
                                .hover(move |s| {
                                    s.border_color(rgb(c.primary)).text_color(rgb(c.foreground))
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.query.path_filter = Some(path_for_history.clone());
                                    this.reload_graph(window, cx);
                                }))
                                .child("史"),
                        )
                        .when(disk_exists, |d| {
                            let edit_path = full_disk_path.clone();
                            d.child(
                                div()
                                    .id(("file-edit-btn", idx))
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
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(GitGraphEvent::OpenFileForEdit {
                                            path: edit_path.clone(),
                                        });
                                    }))
                                    .child("编"),
                            )
                        })
                })),
        )
    }

    fn render_diff_pane(
        &self,
        active_file: Option<&FileChangeItem>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = self.colors;
        let repo_root = self.repo.root_path.clone();

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(c.background))
            .flex()
            .flex_col()
            .overflow_hidden()
            .when_some(active_file, |this, file| {
                let hist_path = file.path.clone();
                let disk_path = repo_root.join(&file.path);
                let exists = self.existing_disk_files.contains(&file.path);
                this.child(
                    div()
                        .h(px(28.0))
                        .flex_shrink_0()
                        .px_2p5()
                        .bg(rgb(c.card))
                        .border_b_1()
                        .border_color(rgb(c.border))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(c.foreground))
                                .child(file.path.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .id("diff-hdr-history")
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(rgb(c.muted_foreground))
                                        .hover(move |s| {
                                            s.border_color(rgb(c.primary))
                                                .text_color(rgb(c.foreground))
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.query.path_filter = Some(hist_path.clone());
                                            this.reload_graph(window, cx);
                                        }))
                                        .child("文件历史"),
                                )
                                .when(exists, |d| {
                                    let p = disk_path.clone();
                                    d.child(
                                        div()
                                            .id("diff-hdr-edit")
                                            .px_2()
                                            .py_0p5()
                                            .rounded(px(4.0))
                                            .bg(rgb(c.background))
                                            .border_1()
                                            .border_color(rgb(c.border))
                                            .text_color(rgb(c.foreground))
                                            .hover(move |s| s.border_color(rgb(c.primary)))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(GitGraphEvent::OpenFileForEdit {
                                                    path: p.clone(),
                                                });
                                            }))
                                            .child("打开编辑"),
                                    )
                                }),
                        ),
                )
            })
            .child(
                div()
                    .id("diff-body-scroll")
                    .track_scroll(&self.diff_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .text_size(px(self.appearance.effective_code_px))
                    .when_some(self.appearance.mono_font_family.clone(), |d, f| {
                        d.font_family(f)
                    })
                    .child(if self.diff_loading {
                        div()
                            .p_4()
                            .text_color(rgb(c.muted_foreground))
                            .child("正在计算结构化 Diff...")
                            .into_any_element()
                    } else if let Some(doc) = &self.active_diff {
                        render_diff_document(doc, self.diff_mode, &self.appearance).into_any_element()
                    } else {
                        div()
                            .p_4()
                            .text_color(rgb(c.muted_foreground))
                            .child("选择变动文件查看 Diff")
                            .into_any_element()
                    }),
            )
    }
}

impl Render for GitGraphView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let is_right = self.inspector_pos == InspectorPos::Right;
        let show_inspector = self.inspector_open && self.selected_hash.is_some();

        let body = if show_inspector {
            if is_right {
                h_resizable(SharedString::from(format!("graph-insp-h-{}", self.repo.id.0)))
                    .child(resizable_panel().child(self.render_graph_table(cx)))
                    .child(
                        resizable_panel()
                            .size(px(480.0))
                            .size_range(px(280.0)..px(960.0))
                            .child(self.render_inspector(cx)),
                    )
                    .into_any_element()
            } else {
                v_resizable(SharedString::from(format!("graph-insp-v-{}", self.repo.id.0)))
                    .child(resizable_panel().child(self.render_graph_table(cx)))
                    .child(
                        resizable_panel()
                            .size(px(300.0))
                            .size_range(px(160.0)..px(680.0))
                            .child(self.render_inspector(cx)),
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

enum RowEntry<'a> {
    Uncommitted(usize),
    Commit(&'a CommitRow),
}

fn render_ref_badge(
    name: &str,
    kind: RefBadgeKind,
    height_px: f32,
    c: GitVeinColors,
) -> impl IntoElement {
    let (bg, border, fg, prefix) = match kind {
        RefBadgeKind::Head => (
            GitVeinColors::with_alpha(c.primary, 0.22),
            GitVeinColors::with_alpha(c.primary, 0.65),
            c.foreground,
            "● ",
        ),
        RefBadgeKind::LocalBranch => (
            GitVeinColors::with_alpha(c.success, 0.16),
            GitVeinColors::with_alpha(c.success, 0.55),
            c.foreground,
            "",
        ),
        RefBadgeKind::RemoteBranch => (
            GitVeinColors::with_alpha(c.graph_colors[2], 0.14),
            GitVeinColors::with_alpha(c.graph_colors[2], 0.48),
            c.muted_foreground,
            "",
        ),
        RefBadgeKind::Tag => (
            GitVeinColors::with_alpha(c.warning, 0.16),
            GitVeinColors::with_alpha(c.warning, 0.55),
            c.foreground,
            "🏷 ",
        ),
        RefBadgeKind::Stash => (
            GitVeinColors::with_alpha(c.graph_colors[4], 0.16),
            GitVeinColors::with_alpha(c.graph_colors[4], 0.55),
            c.foreground,
            "▤ ",
        ),
    };
    div()
        .px_1p5()
        .h(px(height_px))
        .rounded(px(4.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(rgb(fg))
        .flex()
        .items_center()
        .flex_shrink_0()
        .child(format!("{prefix}{name}"))
}

fn render_diff_document(
    doc: &DiffDocument,
    mode: DiffMode,
    appearance: &AppearanceSettings,
) -> impl IntoElement {
    let c = appearance.colors;
    let line_h = appearance.code_line_height_px;
    let gutter_w = (appearance.effective_code_px * 3.1).round().max(36.0);
    let split_gutter_w = (appearance.effective_code_px * 2.8).round().max(34.0);
    let sign_w = (appearance.effective_code_px * 1.4).round().max(16.0);
    match doc {
        DiffDocument::Binary { path, size_bytes } => {
            let sz = size_bytes
                .map(|b| format!(" ({} KB)", b / 1024))
                .unwrap_or_default();
            div()
                .p_6()
                .text_color(rgb(c.muted_foreground))
                .child(format!("二进制文件，跳过文本 Diff：{path}{sz}"))
                .into_any_element()
        }
        DiffDocument::TooLarge {
            path,
            size_bytes,
            limit_bytes,
        } => div()
            .p_6()
            .text_color(rgb(c.warning))
            .child(format!(
                "文件过大（{} KB > 上限 {} KB），已拦截以保护 UI 流畅度：{path}",
                size_bytes / 1024,
                limit_bytes / 1024
            ))
            .into_any_element(),
        DiffDocument::Text { hunks, .. } if hunks.is_empty() => div()
            .p_4()
            .text_color(rgb(c.muted_foreground))
            .child("（文件内容无文本行变更）")
            .into_any_element(),
        DiffDocument::Text { hunks, .. } => {
            let mut container = div().w_full().flex().flex_col();
            for hunk in hunks {
                container = container.child(
                    div()
                        .w_full()
                        .px_2()
                        .py_0p5()
                        .bg(GitVeinColors::with_alpha(c.primary, 0.1))
                        .text_color(rgb(c.muted_foreground))
                        .child(hunk.header.clone()),
                );
                match mode {
                    DiffMode::Inline => {
                        for line in &hunk.lines {
                            let (bg, sign, sign_color) = match line.kind {
                                DiffLineKind::Added => {
                                    (GitVeinColors::with_alpha(c.success, 0.14), "+", c.success)
                                }
                                DiffLineKind::Deleted => {
                                    (GitVeinColors::with_alpha(c.error, 0.14), "-", c.error)
                                }
                                DiffLineKind::Context => {
                                    (gpui::transparent_black(), " ", c.muted_foreground)
                                }
                            };
                            container = container.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_start()
                                    .bg(bg)
                                    .line_height(px(line_h))
                                    .child(
                                        div()
                                            .w(px(gutter_w))
                                            .flex_shrink_0()
                                            .pr_1p5()
                                            .text_right()
                                            .text_color(rgb(c.muted_foreground))
                                            .border_r_1()
                                            .border_color(GitVeinColors::with_alpha(c.border, 0.4))
                                            .child(
                                                line.old_lineno
                                                    .map(|n| n.to_string())
                                                    .unwrap_or_default(),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(gutter_w))
                                            .flex_shrink_0()
                                            .pr_1p5()
                                            .text_right()
                                            .text_color(rgb(c.muted_foreground))
                                            .border_r_1()
                                            .border_color(GitVeinColors::with_alpha(c.border, 0.4))
                                            .child(
                                                line.new_lineno
                                                    .map(|n| n.to_string())
                                                    .unwrap_or_default(),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(sign_w))
                                            .flex_shrink_0()
                                            .text_center()
                                            .text_color(rgb(sign_color))
                                            .child(sign),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .pr_2()
                                            .text_color(rgb(c.foreground))
                                            .child(SharedString::from(line.content.clone())),
                                    ),
                            );
                        }
                    }
                    DiffMode::SideBySide => {
                        for row in &hunk.split_rows {
                            let left_bg = row.left.as_ref().map_or(
                                GitVeinColors::with_alpha(c.sidebar, 0.35),
                                |cell| match cell.kind {
                                    DiffLineKind::Deleted => GitVeinColors::with_alpha(c.error, 0.14),
                                    _ => gpui::transparent_black(),
                                },
                            );
                            let right_bg = row.right.as_ref().map_or(
                                GitVeinColors::with_alpha(c.sidebar, 0.35),
                                |cell| match cell.kind {
                                    DiffLineKind::Added => GitVeinColors::with_alpha(c.success, 0.14),
                                    _ => gpui::transparent_black(),
                                },
                            );
                            container = container.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .line_height(px(line_h))
                                    .border_b_1()
                                    .border_color(GitVeinColors::with_alpha(c.border, 0.18))
                                    .child(
                                        div()
                                            .w_1_2()
                                            .min_w_0()
                                            .flex()
                                            .bg(left_bg)
                                            .border_r_1()
                                            .border_color(GitVeinColors::with_alpha(c.border, 0.6))
                                            .child(
                                                div()
                                                    .w(px(split_gutter_w))
                                                    .flex_shrink_0()
                                                    .pr_1p5()
                                                    .text_right()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(
                                                        row.left
                                                            .as_ref()
                                                            .map(|cell| cell.lineno.to_string())
                                                            .unwrap_or_default(),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .px_1p5()
                                                    .truncate()
                                                    .text_color(rgb(c.foreground))
                                                    .child(
                                                        row.left
                                                            .as_ref()
                                                            .map(|cell| cell.content.clone())
                                                            .unwrap_or_default(),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_1_2()
                                            .min_w_0()
                                            .flex()
                                            .bg(right_bg)
                                            .child(
                                                div()
                                                    .w(px(split_gutter_w))
                                                    .flex_shrink_0()
                                                    .pr_1p5()
                                                    .text_right()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(
                                                        row.right
                                                            .as_ref()
                                                            .map(|cell| cell.lineno.to_string())
                                                            .unwrap_or_default(),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .px_1p5()
                                                    .truncate()
                                                    .text_color(rgb(c.foreground))
                                                    .child(
                                                        row.right
                                                            .as_ref()
                                                            .map(|cell| cell.content.clone())
                                                            .unwrap_or_default(),
                                                    ),
                                            ),
                                    ),
                            );
                        }
                    }
                }
            }
            container.into_any_element()
        }
    }
}

fn short_label(hash: &str) -> String {
    if hash == UNCOMMITTED_HASH {
        "WORK".to_string()
    } else {
        hash.chars().take(7).collect()
    }
}

fn format_timestamp(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let now = Local::now().timestamp();
    let diff = now - ts;
    if (0..60).contains(&diff) {
        return "刚刚".to_string();
    }
    if (60..3600).contains(&diff) {
        return format!("{} 分钟前", diff / 60);
    }
    if (3600..86400).contains(&diff) {
        return format!("{} 小时前", diff / 3600);
    }
    if (86400..86400 * 7).contains(&diff) {
        return format!("{} 天前", diff / 86400);
    }
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}
