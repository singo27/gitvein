//! Async background loaders, commit selection, pagination, history search, and diff fetching
//! for `GitGraphView`.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use gitvein_config::Locale;
use gitvein_git::{DiffTarget, FileChangeItem, DEFAULT_CONTEXT_LINES, UNCOMMITTED_HASH};
use gitvein_graph::GraphLayout;
use gpui::{px, Context, ScrollStrategy, Window};

use super::diff_view::HighlightedDiff;
use super::helpers::dedupe_repo_authors;
use super::table::RowEntry;
use super::tag_popover::TagPopoverState;
use super::{GitGraphEvent, GitGraphView, HISTORY_SEARCH_LIMIT};

impl GitGraphView {
    pub(super) fn run_history_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query_text = self.query.text_filter.trim().to_string();
        if query_text.is_empty() {
            self.history_search_gen.fetch_add(1, Ordering::SeqCst);
            self.history_search_loading = false;
            self.history_search_hits.clear();
            self.history_search_error = None;
            cx.notify();
            return;
        }

        let gen = self.history_search_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.history_search_loading = true;
        self.history_search_error = None;
        let repo = self.repo.clone();
        let service = Arc::clone(&self.git_service);
        let gen_counter = Arc::clone(&self.history_search_gen);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(
                    async move { service.search_history(&repo, &query_text, HISTORY_SEARCH_LIMIT) },
                )
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update_in(cx, |view, window, cx| {
                view.history_search_loading = false;
                match result {
                    Ok(hits) => {
                        let keep_selected = view
                            .selected_hash
                            .as_deref()
                            .is_some_and(|sel| hits.iter().any(|h| h.hash == sel));
                        let row_h = view.appearance.graph_row_height();
                        let hit_count = hits.len();
                        view.history_search_hits = hits;
                        view.history_search_error = None;
                        view.history_list_state
                            .reset_with_uniform_height(hit_count, px(row_h));
                        if !keep_selected {
                            view.inspector_open = false;
                            view.selected_hash = None;
                            view.compare_hash = None;
                            view.compare_files = None;
                            view.details = None;
                        } else if view.inspector_open {
                            if let Some(h) = view.selected_hash.clone() {
                                view.load_details(h, window, cx);
                            }
                        }
                    }
                    Err(e) => {
                        view.history_search_hits.clear();
                        view.history_list_state.reset(0);
                        view.history_search_error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn load_repo_authors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gen = self.authors_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.authors_loading = true;
        let repo = self.repo.clone();
        let service = Arc::clone(&self.git_service);
        let gen_counter = Arc::clone(&self.authors_gen);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.repo_authors(&repo) })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update(cx, |view, cx| {
                view.authors_loading = false;
                view.authors_loaded = true;
                if let Ok(authors) = result {
                    view.repo_authors = dedupe_repo_authors(authors);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_tag_details(
        &mut self,
        tag_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.repo_dropdown_open = false;
        self.branch_dropdown_open = false;
        self.author_dropdown_open = false;

        let gen = self.tag_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.tag_popover = Some(TagPopoverState {
            tag_name: tag_name.clone(),
            loading: true,
            details: None,
            error: None,
        });
        let repo = self.repo.clone();
        let service = Arc::clone(&self.git_service);
        let gen_counter = Arc::clone(&self.tag_gen);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.tag_details(&repo, &tag_name) })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update(cx, |view, cx| {
                if let Some(popover) = &mut view.tag_popover {
                    popover.loading = false;
                    match result {
                        Ok(details) => {
                            popover.details = Some(details);
                            popover.error = None;
                        }
                        Err(err) => {
                            popover.details = None;
                            popover.error = Some(err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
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
                        let keep_selected = view.selected_hash.as_deref().is_some_and(hash_in_page);
                        let keep_compare =
                            keep_selected && view.compare_hash.as_deref().is_some_and(hash_in_page);
                        let row_count = layout.rows.len();
                        let row_h = view.appearance.graph_row_height();
                        view.page = Some(page);
                        view.layout = layout;
                        view.list_state
                            .reset_with_uniform_height(row_count, px(row_h));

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
                        } else if keep_selected && view.inspector_open {
                            if let Some(h) = view.selected_hash.clone() {
                                if h == UNCOMMITTED_HASH || view.details.is_none() {
                                    view.load_details(h, window, cx);
                                }
                            }
                        } else if !keep_selected {
                            view.selected_hash = None;
                            view.compare_hash = None;
                            view.compare_files = None;
                            view.inspector_open = false;
                            view.existing_disk_files.clear();
                            view.details = None;
                            view.active_diff = None;
                            view.highlighted_diff = None;
                            view.hunk_row_indices.clear();
                            view.active_hunk_index = None;
                            view.active_diff_file = None;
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
    pub(super) fn load_more_commits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                            let old_count = view.layout.rows.len();
                            let added = slice.commits.len();
                            Arc::make_mut(&mut view.layout).extend_commits(&slice.commits);
                            page.commits.extend(slice.commits);
                            view.list_state.splice(old_count..old_count, added);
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
        let prev_expanded = self.expanded_preview_row_index();

        if shift_compare {
            if let Some(base) = self.selected_hash.clone() {
                if base != hash {
                    self.compare_hash = Some(hash.clone());
                    self.inspector_open = true;
                    self.selected_file_idx = 0;
                    self.collapsed_change_dirs.clear();
                    let next_expanded = self.expanded_preview_row_index();
                    self.remeasure_graph_row(prev_expanded);
                    if next_expanded != prev_expanded {
                        self.remeasure_graph_row(next_expanded);
                    }
                    self.load_compare(base, hash, window, cx);
                    cx.notify();
                    return;
                }
            }
        }

        // Clicking the already-expanded commit row toggles its inline preview closed.
        if !shift_compare
            && self.inspector_open
            && self.compare_hash.is_none()
            && self.selected_hash.as_deref() == Some(hash.as_str())
        {
            self.inspector_open = false;
            self.remeasure_graph_row(prev_expanded);
            cx.notify();
            return;
        }

        self.selected_hash = Some(hash.clone());
        self.compare_hash = None;
        self.compare_files = None;
        self.details = None;
        self.selected_file_idx = 0;
        self.collapsed_change_dirs.clear();
        self.inspector_open = true;
        let next_expanded = self.expanded_preview_row_index();
        self.remeasure_graph_row(prev_expanded);
        if next_expanded != prev_expanded {
            self.remeasure_graph_row(next_expanded);
        }
        self.load_details(hash, window, cx);
        cx.notify();
    }

    pub(super) fn scroll_to_commit_hash(&self, hash: &str) {
        if let Some(idx) = self.row_index_for_hash(hash) {
            if self.is_history_search_active() {
                self.history_list_state.scroll_to_reveal_item(idx);
            } else {
                self.list_state.scroll_to_reveal_item(idx);
            }
        }
    }

    pub(super) fn load_details(
        &mut self,
        hash: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

            let _ = this.update(cx, |view, cx| {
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
                        if let Some(file) = &target_file {
                            for dir in super::change_tree::ancestor_dir_paths(&file.path) {
                                view.collapsed_change_dirs.remove(&dir);
                            }
                        }
                        let tree_rows = super::change_tree::flatten_changed_files(
                            view.active_files(),
                            &view.collapsed_change_dirs,
                        );
                        if let Some(row_idx) =
                            super::change_tree::row_index_for_file(&tree_rows, next_idx)
                        {
                            view.files_scroll
                                .scroll_to_item(row_idx, ScrollStrategy::Nearest);
                        }
                    }
                    Err(err) => {
                        view.details = None;
                        view.existing_disk_files.clear();
                        view.active_diff = None;
                        view.highlighted_diff = None;
                        view.hunk_row_indices.clear();
                        view.active_hunk_index = None;
                        view.active_diff_file = None;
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

    pub(super) fn load_compare(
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

            let _ = this.update(cx, |view, cx| {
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
                        if let Some(file) = &target_file {
                            for dir in super::change_tree::ancestor_dir_paths(&file.path) {
                                view.collapsed_change_dirs.remove(&dir);
                            }
                        }
                        let tree_rows = super::change_tree::flatten_changed_files(
                            view.active_files(),
                            &view.collapsed_change_dirs,
                        );
                        if let Some(row_idx) =
                            super::change_tree::row_index_for_file(&tree_rows, next_idx)
                        {
                            view.files_scroll
                                .scroll_to_item(row_idx, ScrollStrategy::Nearest);
                        }
                    }
                    Err(err) => {
                        view.compare_files = Some(Vec::new());
                        view.existing_disk_files.clear();
                        view.active_diff = None;
                        view.highlighted_diff = None;
                        view.hunk_row_indices.clear();
                        view.active_hunk_index = None;
                        view.active_diff_file = None;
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

    #[allow(dead_code)]
    pub(super) fn load_active_file_diff(
        &mut self,
        file_path: String,
        old_path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_diff_file = Some((file_path, old_path));
        self.diff_context_lines = DEFAULT_CONTEXT_LINES;
        self.spawn_file_diff_load(false, window, cx);
    }

    #[allow(dead_code)]
    pub(super) fn reload_diff_with_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.spawn_file_diff_load(true, window, cx);
    }

    #[allow(dead_code)]
    fn spawn_file_diff_load(
        &mut self,
        preserve_hunk: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((file_path, old_path)) = self.active_diff_file.clone() else {
            return;
        };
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

        let context_lines = self.diff_context_lines;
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
                    let doc = service.file_diff_with_context(
                        &repo,
                        &target,
                        &file_path,
                        old_path.as_deref(),
                        context_lines,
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
                        view.sync_hunk_navigation(preserve_hunk);
                        if preserve_hunk {
                            if let Some(hunk_idx) = view.active_hunk_index {
                                if let Some(&row_idx) = view.hunk_row_indices.get(hunk_idx) {
                                    view.diff_scroll
                                        .scroll_to_item(row_idx, ScrollStrategy::Center);
                                }
                            }
                        } else {
                            view.diff_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        }
                    }
                    Err(err) => {
                        view.active_diff = None;
                        view.highlighted_diff = None;
                        view.hunk_row_indices.clear();
                        view.active_hunk_index = None;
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

    pub(super) fn total_rows(&self) -> usize {
        if self.is_history_search_active() {
            self.history_search_hits.len()
        } else {
            self.layout.rows.len()
        }
    }

    pub(super) fn row_commit_at(&self, index: usize) -> Option<RowEntry<'_>> {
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
