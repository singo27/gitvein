//! High-level read-only multi-repository Git service built on vendored `git-graph-core`.

pub mod diff;
mod types;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use git_graph_core::api::{Engine, GraphOptions, INDEX, WORKING_TREE};
use git_graph_core::types::{CommitOrdering, GitCommit};
pub use gitvein_workspace::{DiscoveredRepo, RepoId};
use parking_lot::RwLock;

pub use diff::{
    build_split_rows, compute_intraline_ranges, compute_text_diff, compute_text_diff_with_context,
    decode_text_bytes, decode_text_bytes_typed, decode_text_bytes_with_encoding,
    diff_bytes_structured, diff_bytes_structured_with_context, encode_text_bytes,
    extract_context_lines, is_binary_bytes, parse_unified_diff, try_encode_text_bytes, DiffCell,
    DiffDocument, DiffHunk, DiffLine, DiffLineKind, DiffTarget, EncodedTextBytes, SplitDiffCell,
    SplitDiffRow, TextEncoding, DEFAULT_CONTEXT_LINES, DEFAULT_MAX_DIFF_FILE_BYTES,
    MAX_INTRALINE_DIFF_BYTES,
};
pub use git_graph_core::api::{INDEX as INDEX_REVISION, WORKING_TREE as WORKING_TREE_REVISION};
pub use types::{
    CommitDetails, CommitRow, FileChangeItem, FileChangeKind, GitError, GraphCommitsSlice,
    GraphPage, GraphQuery, HistorySearchHit, RefBadge, RefBadgeKind, RepoAuthor, RepoSummary,
    RevisionFileContent, TagDetails, UncommittedRow, MAX_CACHED_ENGINES, UNCOMMITTED_HASH,
};

struct EngineLruCache {
    entries: HashMap<RepoId, (Arc<Engine>, AtomicU64)>,
    max_entries: usize,
}

impl EngineLruCache {
    fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(1),
        }
    }

    fn evict_if_full(&mut self) -> Vec<Arc<Engine>> {
        let mut evicted = Vec::new();
        while self.entries.len() >= self.max_entries {
            let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, last_used))| last_used.load(Ordering::Relaxed))
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some((engine, _)) = self.entries.remove(&oldest_key) {
                evicted.push(engine);
            }
        }
        evicted
    }
}

fn close_if_last_ref(engine: Arc<Engine>) {
    if let Ok(owned) = Arc::try_unwrap(engine) {
        owned.close();
    }
}

/// Multi-repository thread-safe read-only Git service.
pub struct GitService {
    engines: RwLock<EngineLruCache>,
    lru_tick: AtomicU64,
    max_diff_file_bytes: AtomicUsize,
}

impl Default for GitService {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_DIFF_FILE_BYTES)
    }
}

impl GitService {
    pub fn new(max_diff_file_bytes: usize) -> Self {
        Self::with_max_cached_engines(max_diff_file_bytes, MAX_CACHED_ENGINES)
    }

    pub fn with_max_cached_engines(max_diff_file_bytes: usize, max_cached_engines: usize) -> Self {
        Self {
            engines: RwLock::new(EngineLruCache::new(max_cached_engines)),
            lru_tick: AtomicU64::new(0),
            max_diff_file_bytes: AtomicUsize::new(max_diff_file_bytes),
        }
    }

    pub fn cached_engine_count(&self) -> usize {
        self.engines.read().entries.len()
    }

    pub fn max_diff_file_bytes(&self) -> usize {
        self.max_diff_file_bytes.load(Ordering::Relaxed)
    }

    pub fn set_max_diff_file_bytes(&self, limit: usize) {
        self.max_diff_file_bytes.store(limit, Ordering::Relaxed);
    }

    fn next_lru_tick(&self) -> u64 {
        self.lru_tick
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1)
    }

    /// Opens or returns a cached warm `Engine` handle for `repo`, bounded by LRU eviction
    /// (`MAX_CACHED_ENGINES`).
    pub fn engine_for(&self, repo: &DiscoveredRepo) -> Result<Arc<Engine>, GitError> {
        {
            let guard = self.engines.read();
            if let Some((existing, last_used)) = guard.entries.get(&repo.id) {
                last_used.store(self.next_lru_tick(), Ordering::Relaxed);
                return Ok(Arc::clone(existing));
            }
        }
        let opened =
            Engine::open_exact(&repo.root_path).or_else(|_| Engine::open(&repo.root_path))?;
        let engine = Arc::new(opened);

        let evicted = {
            let mut guard = self.engines.write();
            let tick = self.next_lru_tick();
            if let Some((existing, last_used)) = guard.entries.get(&repo.id) {
                last_used.store(tick, Ordering::Relaxed);
                return Ok(Arc::clone(existing));
            }
            let evicted = guard.evict_if_full();
            guard
                .entries
                .insert(repo.id.clone(), (Arc::clone(&engine), AtomicU64::new(tick)));
            evicted
        };

        for stale in evicted {
            close_if_last_ref(stale);
        }
        Ok(engine)
    }

    pub fn evict_repo(&self, repo_id: &RepoId) {
        let removed = self.engines.write().entries.remove(repo_id).map(|(e, _)| e);
        if let Some(engine) = removed {
            close_if_last_ref(engine);
        }
    }

    /// Drops cached engine handles for every repository not present in `active_ids`,
    /// closing each underlying handle when it is the last strong reference.
    pub fn retain_repos(&self, active_ids: &HashSet<RepoId>) {
        let stale: Vec<Arc<Engine>> = {
            let mut guard = self.engines.write();
            let to_remove: Vec<RepoId> = guard
                .entries
                .keys()
                .filter(|id| !active_ids.contains(*id))
                .cloned()
                .collect();
            let mut removed = Vec::with_capacity(to_remove.len());
            for id in to_remove {
                if let Some((engine, _)) = guard.entries.remove(&id) {
                    removed.push(engine);
                }
            }
            removed
        };

        for engine in stale {
            close_if_last_ref(engine);
        }
    }

    /// Reads branch / detached HEAD, ahead/behind, conflict indicator, and dirty file count.
    /// Filters out entries belonging to nested child repositories (`child_repo_roots`) so
    /// a parent repo (like `lib`) is never polluted by a nested repo (like `lib/proxy`).
    pub fn repo_summary(
        &self,
        repo: &DiscoveredRepo,
        child_repo_roots: &[PathBuf],
    ) -> Result<RepoSummary, GitError> {
        let engine = self.engine_for(repo)?;
        let current_branch = engine.current_branch().unwrap_or(None);
        let (head_label, is_detached) = match current_branch {
            Some(branch) => (branch, false),
            None => {
                let short = engine
                    .head_oid_hex()
                    .map(|h| short_sha(&h))
                    .unwrap_or_else(|| "HEAD".to_string());
                (short, true)
            }
        };

        let (ahead, behind) = if !is_detached {
            engine.ahead_behind_upstream().unwrap_or((0, 0))
        } else {
            (0, 0)
        };

        let child_prefixes = compute_child_prefixes(&repo.root_path, child_repo_roots);
        let changes = engine.status().unwrap_or_default();
        let dirty_count = changes
            .iter()
            .filter(|c| !is_under_child_prefix(&c.path, &child_prefixes))
            .count();

        let git_dir = engine.git_dir();
        let is_in_conflict_state = git_dir.join("MERGE_HEAD").exists()
            || git_dir.join("REBASE_HEAD").exists()
            || git_dir.join("CHERRY_PICK_HEAD").exists();

        Ok(RepoSummary {
            repo_id: repo.id.clone(),
            head_label,
            is_detached,
            ahead,
            behind,
            dirty_count,
            is_in_conflict_state,
        })
    }

    /// Loads one graph page (commits, refs, branches, optional `UncommittedRow`).
    pub fn load_graph_page(
        &self,
        repo: &DiscoveredRepo,
        query: &GraphQuery,
        child_repo_roots: &[PathBuf],
    ) -> Result<GraphPage, GitError> {
        let engine = self.engine_for(repo)?;
        let opts = graph_options_for_query(query);

        let commit_data = engine.graph(&opts)?;
        let head_hash = commit_data.head.clone().or_else(|| engine.head_oid_hex());
        let head_branch = engine.current_branch().ok().flatten();
        let branches = commit_data.branches.unwrap_or_default();

        let text_q = query.text_filter.trim().to_lowercase();
        let mut commits: Vec<CommitRow> = Vec::with_capacity(commit_data.commits.len());
        for raw in commit_data.commits {
            if raw.hash == UNCOMMITTED_HASH {
                continue;
            }
            let row = convert_commit(raw, head_hash.as_deref(), head_branch.as_deref());
            if !text_q.is_empty() && !commit_matches_filter(&row, &text_q) {
                continue;
            }
            commits.push(row);
        }

        let show_uncommitted = query.branch.is_none()
            && query
                .author
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            && query.path_filter.is_none()
            && text_q.is_empty();
        let uncommitted = if show_uncommitted {
            let child_prefixes = compute_child_prefixes(&repo.root_path, child_repo_roots);
            let dirty_count = engine
                .status()
                .unwrap_or_default()
                .into_iter()
                .filter(|c| !is_under_child_prefix(&c.path, &child_prefixes))
                .count();
            if dirty_count > 0 {
                Some(UncommittedRow {
                    dirty_count,
                    head_hash: head_hash.clone(),
                })
            } else {
                None
            }
        } else {
            None
        };

        Ok(GraphPage {
            repo_id: repo.id.clone(),
            branches,
            head_branch,
            head_hash,
            uncommitted,
            commits,
            more_available: commit_data.more_commits_available,
        })
    }

    /// Loads only the newly fetched commit tail after `skip` for incremental pagination,
    /// avoiding redundant working-tree status scans. The returned `commits` slice can be
    /// passed directly to `GraphLayout::extend_commits`.
    pub fn load_graph_commits_slice(
        &self,
        repo: &DiscoveredRepo,
        query: &GraphQuery,
        skip: usize,
    ) -> Result<GraphCommitsSlice, GitError> {
        let engine = self.engine_for(repo)?;
        let opts = graph_options_for_query(query);

        let commit_data = engine.graph(&opts)?;
        let head_hash = commit_data.head.clone().or_else(|| engine.head_oid_hex());
        let head_branch = engine.current_branch().ok().flatten();

        let text_q = query.text_filter.trim().to_lowercase();
        let mut all_matching: Vec<CommitRow> = Vec::with_capacity(commit_data.commits.len());
        for raw in commit_data.commits {
            if raw.hash == UNCOMMITTED_HASH {
                continue;
            }
            let row = convert_commit(raw, head_hash.as_deref(), head_branch.as_deref());
            if !text_q.is_empty() && !commit_matches_filter(&row, &text_q) {
                continue;
            }
            all_matching.push(row);
        }

        let total_loaded = all_matching.len();
        let commits = if skip >= total_loaded {
            Vec::new()
        } else {
            all_matching.split_off(skip)
        };

        Ok(GraphCommitsSlice {
            repo_id: repo.id.clone(),
            head_hash,
            commits,
            total_loaded,
            more_available: commit_data.more_commits_available,
        })
    }

    /// Loads full metadata and changed file list for a commit.
    pub fn commit_details(
        &self,
        repo: &DiscoveredRepo,
        hash: &str,
    ) -> Result<CommitDetails, GitError> {
        let engine = self.engine_for(repo)?;
        let details = engine.commit(hash)?;
        let files = if details.file_changes.is_empty() {
            engine
                .commit_files(hash)
                .unwrap_or_default()
                .into_iter()
                .map(FileChangeItem::from)
                .collect()
        } else {
            details
                .file_changes
                .into_iter()
                .map(FileChangeItem::from)
                .collect()
        };

        Ok(CommitDetails {
            short_hash: short_sha(&details.hash),
            hash: details.hash,
            parents: details.parents,
            author: details.author,
            author_email: details.author_email,
            author_date: details.author_date,
            committer: details.committer,
            committer_email: details.committer_email,
            committer_date: details.committer_date,
            body: details.body,
            files,
            is_uncommitted: false,
        })
    }

    /// Returns read-only uncommitted working tree details (filtered against nested child repos).
    pub fn uncommitted_details(
        &self,
        repo: &DiscoveredRepo,
        child_repo_roots: &[PathBuf],
    ) -> Result<CommitDetails, GitError> {
        let engine = self.engine_for(repo)?;
        let child_prefixes = compute_child_prefixes(&repo.root_path, child_repo_roots);
        let raw_changes = git_graph_core::status::uncommitted_changes(engine.repo())?;
        let head_hash = engine.head_oid_hex();

        let files: Vec<FileChangeItem> = raw_changes
            .into_iter()
            .filter(|c| !is_under_child_prefix(&c.new_file_path, &child_prefixes))
            .map(FileChangeItem::from)
            .collect();

        let file_noun = if files.len() == 1 { "file" } else { "files" };
        let body = format!(
            "{} uncommitted changed {file_noun} in the working tree (read-only review; select a file to inspect its diff or open to edit).",
            files.len()
        );

        Ok(CommitDetails {
            hash: UNCOMMITTED_HASH.to_string(),
            short_hash: "WORK".to_string(),
            parents: head_hash.into_iter().collect(),
            author: "Working Tree".to_string(),
            author_email: String::new(),
            author_date: 0,
            committer: String::new(),
            committer_email: String::new(),
            committer_date: 0,
            body,
            files,
            is_uncommitted: true,
        })
    }

    /// Compares two commits (`Shift+Click` compare mode).
    pub fn compare_commits(
        &self,
        repo: &DiscoveredRepo,
        from: &str,
        to: &str,
    ) -> Result<Vec<FileChangeItem>, GitError> {
        let engine = self.engine_for(repo)?;
        let changes = engine.diff(from, to)?;
        Ok(changes.into_iter().map(FileChangeItem::from).collect())
    }

    /// Produces a structured `DiffDocument` (Inline + Side-by-Side ready) for a file
    /// under `Commit`, `Uncommitted`, or `Compare`.
    pub fn file_diff(
        &self,
        repo: &DiscoveredRepo,
        target: &DiffTarget,
        path: &str,
    ) -> Result<DiffDocument, GitError> {
        self.file_diff_with_old_path(repo, target, path, None)
    }

    /// Produces a structured `DiffDocument`, optionally using `old_path` for the base side
    /// when a file was renamed, with default context ([`DEFAULT_CONTEXT_LINES`]).
    pub fn file_diff_with_old_path(
        &self,
        repo: &DiscoveredRepo,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
    ) -> Result<DiffDocument, GitError> {
        self.file_diff_with_context(repo, target, path, old_path, DEFAULT_CONTEXT_LINES)
    }

    /// Produces a structured `DiffDocument` with a configurable number of `context_lines`
    /// around each change hunk (pass `usize::MAX` to expand the full file context).
    pub fn file_diff_with_context(
        &self,
        repo: &DiscoveredRepo,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
        context_lines: usize,
    ) -> Result<DiffDocument, GitError> {
        let limit = self.max_diff_file_bytes();
        match self.resolve_diff_bytes(repo, target, path, old_path, limit)? {
            ResolvedDiffBytes::TooLarge(size_bytes) => Ok(DiffDocument::TooLarge {
                path: path.to_string(),
                size_bytes,
                limit_bytes: limit,
            }),
            ResolvedDiffBytes::Pair { old, new } => Ok(diff_bytes_structured_with_context(
                path,
                old.as_deref(),
                new.as_deref(),
                limit,
                context_lines,
            )),
        }
    }

    /// Reads up to `count` unchanged context [`DiffLine`]s starting at 1-based line numbers
    /// `old_start_line` and `new_start_line` for a diff target, enabling on-demand expansion
    /// of collapsed context gaps before, between, or after diff hunks.
    ///
    /// Returns an empty `Vec` if the file is binary, exceeds `max_diff_file_bytes`, is missing
    /// on either side, or if the requested line range is out of bounds.
    #[allow(clippy::too_many_arguments)]
    pub fn diff_context_lines(
        &self,
        repo: &DiscoveredRepo,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
        old_start_line: u32,
        new_start_line: u32,
        count: u32,
    ) -> Result<Vec<DiffLine>, GitError> {
        if count == 0 || old_start_line == 0 || new_start_line == 0 {
            return Ok(Vec::new());
        }
        let limit = self.max_diff_file_bytes();
        let ResolvedDiffBytes::Pair { old, new } =
            self.resolve_diff_bytes(repo, target, path, old_path, limit)?
        else {
            return Ok(Vec::new());
        };
        let (Some(old_bytes), Some(new_bytes)) = (old, new) else {
            return Ok(Vec::new());
        };
        if old_bytes.len() > limit || new_bytes.len() > limit {
            return Ok(Vec::new());
        }
        let (Some(old_text), Some(new_text)) =
            (decode_text_bytes(&old_bytes), decode_text_bytes(&new_bytes))
        else {
            return Ok(Vec::new());
        };
        Ok(extract_context_lines(
            &old_text,
            &new_text,
            old_start_line,
            new_start_line,
            count,
        ))
    }

    /// Searches commit messages across all refs (newest first, case-insensitive regex),
    /// returning at most `limit` hits. Empty/whitespace queries or `limit == 0` return `Vec::new()`.
    pub fn search_history(
        &self,
        repo: &DiscoveredRepo,
        query: &str,
        limit: usize,
    ) -> Result<Vec<HistorySearchHit>, GitError> {
        let trimmed = query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let engine = self.engine_for(repo)?;
        let matches = engine.search_history(trimmed)?;
        Ok(matches
            .into_iter()
            .take(limit)
            .map(|m| HistorySearchHit {
                short_hash: short_sha(&m.hash),
                hash: m.hash,
                author: m.author,
                timestamp: m.date,
                subject: m.message,
            })
            .collect())
    }

    /// Reads a file's contents at `revision` (commit-ish, [`INDEX_REVISION`], or
    /// [`WORKING_TREE_REVISION`]), decoding text with UTF-8 / UTF-16 / GB18030 / Windows-1252
    /// fallback and enforcing the service's `max_diff_file_bytes` size guard.
    pub fn file_at_revision(
        &self,
        repo: &DiscoveredRepo,
        revision: &str,
        rel_path: &str,
    ) -> Result<RevisionFileContent, GitError> {
        let engine = self.engine_for(repo)?;
        let limit = self.max_diff_file_bytes();

        let bytes = if revision == WORKING_TREE {
            let full_path = resolve_working_tree_path(&repo.root_path, rel_path)?;
            match read_disk_file_bounded(&full_path, limit)? {
                BoundedRead::TooLarge(size_bytes) => {
                    return Ok(RevisionFileContent::TooLarge { size_bytes });
                }
                BoundedRead::Missing => {
                    return Err(GitError::Engine(git_graph_core::Error::not_found(format!(
                        "'{rel_path}' was not found in the working tree"
                    ))));
                }
                BoundedRead::Bytes(bytes) => bytes,
            }
        } else if revision == INDEX {
            match git_graph_core::blob::index_file_bytes(engine.repo(), rel_path)? {
                Some(bytes) => bytes,
                None => {
                    return Err(GitError::Engine(git_graph_core::Error::not_found(format!(
                        "'{rel_path}' is not in the index"
                    ))));
                }
            }
        } else {
            match git_graph_core::blob::commit_file_bytes(engine.repo(), revision, rel_path)? {
                Some(bytes) => bytes,
                None => {
                    return Err(GitError::Engine(git_graph_core::Error::not_found(format!(
                        "'{rel_path}' is not in revision {revision}"
                    ))));
                }
            }
        };

        if bytes.len() > limit {
            return Ok(RevisionFileContent::TooLarge {
                size_bytes: bytes.len() as u64,
            });
        }

        match decode_text_bytes_with_encoding(&bytes) {
            Some((content, encoding)) => {
                let line_count = content.lines().count();
                Ok(RevisionFileContent::Text {
                    content,
                    encoding: encoding.to_string(),
                    line_count,
                })
            }
            None => Ok(RevisionFileContent::Binary { bytes }),
        }
    }

    /// Reads annotated or lightweight tag details for `tag_name` (without the `refs/tags/` prefix).
    pub fn tag_details(
        &self,
        repo: &DiscoveredRepo,
        tag_name: &str,
    ) -> Result<TagDetails, GitError> {
        let engine = self.engine_for(repo)?;
        let raw = engine.tag(tag_name)?;
        let is_annotated = !raw.tagger_name.is_empty()
            || !raw.tagger_email.is_empty()
            || raw.tagger_date != 0
            || raw.signature.is_some();
        Ok(TagDetails {
            name: tag_name.to_string(),
            short_hash: short_sha(&raw.hash),
            hash: raw.hash,
            tagger_name: raw.tagger_name,
            tagger_email: raw.tagger_email,
            tagger_date: raw.tagger_date,
            message: raw.message,
            is_annotated,
            has_signature: raw.signature.is_some(),
        })
    }

    /// Returns distinct commit authors on the current branch, sorted by name.
    /// Returns an empty list for unborn repositories with no commits.
    pub fn repo_authors(&self, repo: &DiscoveredRepo) -> Result<Vec<RepoAuthor>, GitError> {
        let engine = self.engine_for(repo)?;
        match engine.authors() {
            Ok(authors) => Ok(authors
                .into_iter()
                .map(|a| RepoAuthor {
                    name: a.name,
                    email: a.email,
                })
                .collect()),
            Err(err) if err.kind == git_graph_core::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(GitError::Engine(err)),
        }
    }

    fn resolve_diff_bytes(
        &self,
        repo: &DiscoveredRepo,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
        limit: usize,
    ) -> Result<ResolvedDiffBytes, GitError> {
        let engine = self.engine_for(repo)?;
        let base_path = old_path.filter(|s| !s.is_empty()).unwrap_or(path);

        match target {
            DiffTarget::Commit(hash) => {
                let new_bytes = git_graph_core::blob::commit_file_bytes(engine.repo(), hash, path)?;
                if let Some(ref b) = new_bytes {
                    if b.len() > limit {
                        return Ok(ResolvedDiffBytes::TooLarge(b.len() as u64));
                    }
                }
                let parents = engine.commit_parents(hash)?;
                let old_bytes = match parents.first() {
                    Some(parent_hash) => git_graph_core::blob::commit_file_bytes(
                        engine.repo(),
                        parent_hash,
                        base_path,
                    )?,
                    None => None,
                };
                if let Some(ref b) = old_bytes {
                    if b.len() > limit {
                        return Ok(ResolvedDiffBytes::TooLarge(b.len() as u64));
                    }
                }
                Ok(ResolvedDiffBytes::Pair {
                    old: old_bytes,
                    new: new_bytes,
                })
            }
            DiffTarget::Uncommitted => {
                let old_bytes = match engine.head_oid_hex() {
                    Some(head) => {
                        git_graph_core::blob::commit_file_bytes(engine.repo(), &head, base_path)
                            .ok()
                            .flatten()
                    }
                    None => None,
                };
                if let Some(ref b) = old_bytes {
                    if b.len() > limit {
                        return Ok(ResolvedDiffBytes::TooLarge(b.len() as u64));
                    }
                }
                let full_path = resolve_working_tree_path(&repo.root_path, path)?;
                match read_disk_file_bounded(&full_path, limit)? {
                    BoundedRead::TooLarge(size_bytes) => {
                        Ok(ResolvedDiffBytes::TooLarge(size_bytes))
                    }
                    BoundedRead::Missing => Ok(ResolvedDiffBytes::Pair {
                        old: old_bytes,
                        new: None,
                    }),
                    BoundedRead::Bytes(bytes) => Ok(ResolvedDiffBytes::Pair {
                        old: old_bytes,
                        new: Some(bytes),
                    }),
                }
            }
            DiffTarget::Compare { from, to } => {
                let old_bytes = if from == WORKING_TREE {
                    let full_path = resolve_working_tree_path(&repo.root_path, base_path)?;
                    match read_disk_file_bounded(&full_path, limit)? {
                        BoundedRead::TooLarge(size_bytes) => {
                            return Ok(ResolvedDiffBytes::TooLarge(size_bytes));
                        }
                        BoundedRead::Missing => None,
                        BoundedRead::Bytes(b) => Some(b),
                    }
                } else {
                    let b = git_graph_core::blob::commit_file_bytes(engine.repo(), from, base_path)
                        .ok()
                        .flatten();
                    if let Some(ref bytes) = b {
                        if bytes.len() > limit {
                            return Ok(ResolvedDiffBytes::TooLarge(bytes.len() as u64));
                        }
                    }
                    b
                };

                let new_bytes = if to == WORKING_TREE {
                    let full_path = resolve_working_tree_path(&repo.root_path, path)?;
                    match read_disk_file_bounded(&full_path, limit)? {
                        BoundedRead::TooLarge(size_bytes) => {
                            return Ok(ResolvedDiffBytes::TooLarge(size_bytes));
                        }
                        BoundedRead::Missing => None,
                        BoundedRead::Bytes(b) => Some(b),
                    }
                } else {
                    let b = git_graph_core::blob::commit_file_bytes(engine.repo(), to, path)
                        .ok()
                        .flatten();
                    if let Some(ref bytes) = b {
                        if bytes.len() > limit {
                            return Ok(ResolvedDiffBytes::TooLarge(bytes.len() as u64));
                        }
                    }
                    b
                };

                Ok(ResolvedDiffBytes::Pair {
                    old: old_bytes,
                    new: new_bytes,
                })
            }
        }
    }
}

enum ResolvedDiffBytes {
    TooLarge(u64),
    Pair {
        old: Option<Vec<u8>>,
        new: Option<Vec<u8>>,
    },
}

fn resolve_working_tree_path(repo_root: &Path, rel_path: &str) -> Result<PathBuf, GitError> {
    let rel = Path::new(rel_path);
    let has_unsafe_component = rel.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    });
    let joined = repo_root.join(rel);
    if has_unsafe_component || !joined.starts_with(repo_root) {
        return Err(GitError::Engine(git_graph_core::Error::invalid_argument(
            format!("'{rel_path}' escapes the working tree"),
        )));
    }
    Ok(joined)
}

fn graph_options_for_query(query: &GraphQuery) -> GraphOptions {
    let authors = query
        .author
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(|a| vec![a.to_string()]);
    GraphOptions {
        branches: query.branch.clone().map(|b| vec![b]),
        authors,
        max_commits: query.max_commits.max(50),
        show_tags: query.show_tags,
        show_remote_branches: query.show_remote_branches,
        first_parent_only: false,
        ordering: CommitOrdering::Date,
        hide_remotes: Vec::new(),
        paths: query.path_filter.clone().into_iter().collect(),
        include_uncommitted: false,
    }
}

enum BoundedRead {
    Missing,
    TooLarge(u64),
    Bytes(Vec<u8>),
}

fn read_disk_file_bounded(path: &Path, max_bytes: usize) -> Result<BoundedRead, GitError> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BoundedRead::Missing),
        Err(e) => return Err(GitError::Io(e)),
    };
    if !meta.is_file() {
        return Ok(BoundedRead::Missing);
    }
    if meta.len() > max_bytes as u64 {
        return Ok(BoundedRead::TooLarge(meta.len()));
    }
    Ok(BoundedRead::Bytes(fs::read(path)?))
}

fn convert_commit(raw: GitCommit, head_hash: Option<&str>, head_branch: Option<&str>) -> CommitRow {
    let is_head = head_hash == Some(raw.hash.as_str());
    let mut refs = Vec::new();

    for h in raw.heads {
        let kind = if is_head && head_branch == Some(h.as_str()) {
            RefBadgeKind::Head
        } else {
            RefBadgeKind::LocalBranch
        };
        refs.push(RefBadge { kind, name: h });
    }
    if is_head && !refs.iter().any(|r| r.kind == RefBadgeKind::Head) {
        refs.insert(
            0,
            RefBadge {
                kind: RefBadgeKind::Head,
                name: "HEAD".to_string(),
            },
        );
    }
    for r in raw.remotes {
        refs.push(RefBadge {
            kind: RefBadgeKind::RemoteBranch,
            name: r.name,
        });
    }
    for t in raw.tags {
        refs.push(RefBadge {
            kind: RefBadgeKind::Tag,
            name: t.name,
        });
    }
    let is_stash = raw.stash.is_some();
    if let Some(stash) = raw.stash {
        refs.push(RefBadge {
            kind: RefBadgeKind::Stash,
            name: stash.selector,
        });
    }

    CommitRow {
        short_hash: short_sha(&raw.hash),
        hash: raw.hash,
        parents: raw.parents,
        author: raw.author,
        email: raw.email,
        timestamp: raw.date,
        subject: raw.message,
        refs,
        is_head,
        is_stash,
    }
}

fn commit_matches_filter(row: &CommitRow, lower_query: &str) -> bool {
    row.hash.to_lowercase().contains(lower_query)
        || row.subject.to_lowercase().contains(lower_query)
        || row.author.to_lowercase().contains(lower_query)
        || row
            .refs
            .iter()
            .any(|r| r.name.to_lowercase().contains(lower_query))
}

fn short_sha(hash: &str) -> String {
    hash.chars().take(7).collect()
}

fn compute_child_prefixes(parent_root: &Path, child_repo_roots: &[PathBuf]) -> Vec<String> {
    child_repo_roots
        .iter()
        .filter_map(|child| child.strip_prefix(parent_root).ok())
        .map(|rel| {
            rel.to_string_lossy()
                .replace('\\', "/")
                .trim_matches('/')
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_under_child_prefix(rel_path: &str, child_prefixes: &[String]) -> bool {
    let normalized = rel_path.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    child_prefixes.iter().any(|prefix| {
        trimmed == prefix.as_str()
            || trimmed
                .strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}
