//! High-level read-only multi-repository Git service built on vendored `git-graph-core`.

pub mod diff;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use git_graph_core::api::{Engine, GraphOptions, WORKING_TREE};
use git_graph_core::types::{CommitOrdering, GitCommit, GitFileChange, GitFileStatus};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use thiserror::Error;
pub use gitvein_workspace::{DiscoveredRepo, RepoId};

pub use diff::{
    build_split_rows, compute_text_diff, decode_text_bytes, diff_bytes_structured, is_binary_bytes,
    parse_unified_diff, DiffCell, DiffDocument, DiffHunk, DiffLine, DiffLineKind, DiffTarget,
    SplitDiffRow, DEFAULT_MAX_DIFF_FILE_BYTES,
};

pub const UNCOMMITTED_HASH: &str = "*";
pub const MAX_CACHED_ENGINES: usize = 24;

#[derive(Debug, Error)]
pub enum GitError {
    #[error("git engine error: {0}")]
    Engine(#[from] git_graph_core::Error),
    #[error("repository not registered: {0}")]
    UnknownRepo(RepoId),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoSummary {
    pub repo_id: RepoId,
    pub head_label: String,
    pub is_detached: bool,
    pub ahead: u32,
    pub behind: u32,
    pub dirty_count: usize,
    pub is_in_conflict_state: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphQuery {
    pub branch: Option<String>,
    pub show_remote_branches: bool,
    pub show_tags: bool,
    pub text_filter: String,
    pub path_filter: Option<String>,
    pub max_commits: u32,
}

impl Default for GraphQuery {
    fn default() -> Self {
        Self {
            branch: None,
            show_remote_branches: true,
            show_tags: true,
            text_filter: String::new(),
            path_filter: None,
            max_commits: 500,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefBadgeKind {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
    Stash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefBadge {
    pub kind: RefBadgeKind,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRow {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub timestamp: i64,
    pub subject: String,
    pub refs: Vec<RefBadge>,
    pub is_head: bool,
    pub is_stash: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UncommittedRow {
    pub dirty_count: usize,
    pub head_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphPage {
    pub repo_id: RepoId,
    pub branches: Vec<String>,
    pub head_branch: Option<String>,
    pub head_hash: Option<String>,
    pub uncommitted: Option<UncommittedRow>,
    pub commits: Vec<CommitRow>,
    pub more_available: bool,
}

/// Delta slice returned by [`GitService::load_graph_commits_slice`] for incremental pagination
/// (directly consumable by `GraphLayout::extend_commits`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphCommitsSlice {
    pub repo_id: RepoId,
    pub head_hash: Option<String>,
    pub commits: Vec<CommitRow>,
    pub total_loaded: usize,
    pub more_available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
}

impl FileChangeKind {
    pub fn short_code(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "U",
        }
    }
}

impl From<GitFileStatus> for FileChangeKind {
    fn from(value: GitFileStatus) -> Self {
        match value {
            GitFileStatus::Added => Self::Added,
            GitFileStatus::Modified => Self::Modified,
            GitFileStatus::Deleted => Self::Deleted,
            GitFileStatus::Renamed => Self::Renamed,
            GitFileStatus::Untracked => Self::Untracked,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChangeItem {
    pub path: String,
    pub old_path: String,
    pub kind: FileChangeKind,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
}

impl From<GitFileChange> for FileChangeItem {
    fn from(c: GitFileChange) -> Self {
        Self {
            path: c.new_file_path,
            old_path: c.old_file_path,
            kind: c.kind.into(),
            additions: c.additions,
            deletions: c.deletions,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitDetails {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    pub author_date: i64,
    pub committer: String,
    pub committer_email: String,
    pub committer_date: i64,
    pub body: String,
    pub files: Vec<FileChangeItem>,
    pub is_uncommitted: bool,
}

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
        self.lru_tick.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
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
        let opened = Engine::open_exact(&repo.root_path)
            .or_else(|_| Engine::open(&repo.root_path))?;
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

        let body = format!(
            "当前工作区存在 {} 个未提交改动文件（只读审阅，点击右侧文件查看 Diff 或跳转编辑）。",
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
    /// when a file was renamed.
    pub fn file_diff_with_old_path(
        &self,
        repo: &DiscoveredRepo,
        target: &DiffTarget,
        path: &str,
        old_path: Option<&str>,
    ) -> Result<DiffDocument, GitError> {
        let engine = self.engine_for(repo)?;
        let limit = self.max_diff_file_bytes();
        let base_path = old_path.filter(|s| !s.is_empty()).unwrap_or(path);

        match target {
            DiffTarget::Commit(hash) => {
                let new_bytes =
                    git_graph_core::blob::commit_file_bytes(engine.repo(), hash, path)?;
                if let Some(ref b) = new_bytes {
                    if b.len() > limit {
                        return Ok(DiffDocument::TooLarge {
                            path: path.to_string(),
                            size_bytes: b.len() as u64,
                            limit_bytes: limit,
                        });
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
                Ok(diff_bytes_structured(
                    path,
                    old_bytes.as_deref(),
                    new_bytes.as_deref(),
                    limit,
                ))
            }
            DiffTarget::Uncommitted => {
                let old_bytes = match engine.head_oid_hex() {
                    Some(head) => git_graph_core::blob::commit_file_bytes(
                        engine.repo(),
                        &head,
                        base_path,
                    )
                    .ok()
                    .flatten(),
                    None => None,
                };
                let full_path = repo.root_path.join(path);
                let new_bytes = read_disk_file_bounded(&full_path, limit)?;
                match new_bytes {
                    BoundedRead::TooLarge(size_bytes) => Ok(DiffDocument::TooLarge {
                        path: path.to_string(),
                        size_bytes,
                        limit_bytes: limit,
                    }),
                    BoundedRead::Missing => Ok(diff_bytes_structured(
                        path,
                        old_bytes.as_deref(),
                        None,
                        limit,
                    )),
                    BoundedRead::Bytes(bytes) => Ok(diff_bytes_structured(
                        path,
                        old_bytes.as_deref(),
                        Some(&bytes),
                        limit,
                    )),
                }
            }
            DiffTarget::Compare { from, to } => {
                let old_bytes = if from == WORKING_TREE {
                    match read_disk_file_bounded(&repo.root_path.join(base_path), limit)? {
                        BoundedRead::TooLarge(size_bytes) => {
                            return Ok(DiffDocument::TooLarge {
                                path: path.to_string(),
                                size_bytes,
                                limit_bytes: limit,
                            });
                        }
                        BoundedRead::Missing => None,
                        BoundedRead::Bytes(b) => Some(b),
                    }
                } else {
                    git_graph_core::blob::commit_file_bytes(engine.repo(), from, base_path)
                        .ok()
                        .flatten()
                };

                let new_bytes = if to == WORKING_TREE {
                    match read_disk_file_bounded(&repo.root_path.join(path), limit)? {
                        BoundedRead::TooLarge(size_bytes) => {
                            return Ok(DiffDocument::TooLarge {
                                path: path.to_string(),
                                size_bytes,
                                limit_bytes: limit,
                            });
                        }
                        BoundedRead::Missing => None,
                        BoundedRead::Bytes(b) => Some(b),
                    }
                } else {
                    git_graph_core::blob::commit_file_bytes(engine.repo(), to, path)
                        .ok()
                        .flatten()
                };

                Ok(diff_bytes_structured(
                    path,
                    old_bytes.as_deref(),
                    new_bytes.as_deref(),
                    limit,
                ))
            }
        }
    }
}

fn graph_options_for_query(query: &GraphQuery) -> GraphOptions {
    GraphOptions {
        branches: query.branch.clone().map(|b| vec![b]),
        authors: None,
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

fn convert_commit(
    raw: GitCommit,
    head_hash: Option<&str>,
    head_branch: Option<&str>,
) -> CommitRow {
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
        .map(|rel| rel.to_string_lossy().replace('\\', "/").trim_matches('/').to_string())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::Instant;
    use tempfile::tempdir;
    use gitvein_config::ResolvedRoot;
    use gitvein_workspace::discover_workspace_repos;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .output()
            .expect("git must run");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn nested_repo_dirty_files_do_not_pollute_parent_summary() {
        let dir = tempdir().unwrap();
        let parent = fs::canonicalize(dir.path()).unwrap().join("lib");
        let child = parent.join("proxy");
        fs::create_dir_all(&child).unwrap();

        git(&parent, &["init", "-b", "main"]);
        fs::write(parent.join("README.md"), "# lib\n").unwrap();
        git(&parent, &["add", "README.md"]);
        git(&parent, &["commit", "-m", "init lib"]);

        git(&child, &["init", "-b", "main"]);
        fs::write(child.join("VPS.md"), "# vps\n").unwrap();
        git(&child, &["add", "VPS.md"]);
        git(&child, &["commit", "-m", "init proxy"]);
        // Dirty nested child repo
        fs::write(child.join("VPS.md"), "# vps modified\n").unwrap();
        fs::write(child.join("NEW.md"), "untracked\n").unwrap();

        let disc = discover_workspace_repos(
            &[ResolvedRoot {
                path: parent.clone(),
                display_name: "lib".into(),
            }],
            4,
            4000,
            false,
            &[],
        );
        let parent_repo = disc.repo_by_root(&parent).unwrap();
        let child_repo = disc.repo_by_root(&child).unwrap();
        let service = GitService::default();

        let parent_children = disc.child_repo_roots(&parent_repo.id);
        let parent_summary = service.repo_summary(parent_repo, &parent_children).unwrap();
        let child_summary = service.repo_summary(child_repo, &[]).unwrap();

        assert_eq!(parent_summary.head_label, "main");
        assert_eq!(
            parent_summary.dirty_count, 0,
            "parent repo must not be polluted by nested child repo"
        );
        assert_eq!(child_summary.dirty_count, 2);

        // Verify commit details & uncommitted diff work end-to-end
        let page = service
            .load_graph_page(child_repo, &GraphQuery::default(), &[])
            .unwrap();
        assert_eq!(page.commits.len(), 1);
        assert!(page.uncommitted.is_some());
        let diff = service
            .file_diff(child_repo, &DiffTarget::Uncommitted, "VPS.md")
            .unwrap();
        match diff {
            DiffDocument::Text {
                total_additions,
                total_deletions,
                ..
            } => {
                assert_eq!(total_additions, 1);
                assert_eq!(total_deletions, 1);
            }
            other => panic!("expected text diff, got {other:?}"),
        }
    }

    #[test]
    fn deleted_large_commit_file_and_renamed_compare_diff() {
        let dir = tempdir().unwrap();
        let repo_dir = fs::canonicalize(dir.path()).unwrap().join("repo");
        fs::create_dir_all(&repo_dir).unwrap();

        git(&repo_dir, &["init", "-b", "main"]);
        fs::write(repo_dir.join("big.txt"), "x".repeat(2048)).unwrap();
        fs::write(repo_dir.join("old_name.rs"), "fn a() {}\nfn b() {}\n").unwrap();
        git(&repo_dir, &["add", "."]);
        git(&repo_dir, &["commit", "-m", "initial"]);

        // Delete big.txt and rename old_name.rs -> new_name.rs with a small edit
        fs::remove_file(repo_dir.join("big.txt")).unwrap();
        fs::remove_file(repo_dir.join("old_name.rs")).unwrap();
        fs::write(repo_dir.join("new_name.rs"), "fn a() {}\nfn b_v2() {}\n").unwrap();
        git(&repo_dir, &["add", "-A"]);
        git(&repo_dir, &["commit", "-m", "delete big and rename"]);

        let disc = discover_workspace_repos(
            &[ResolvedRoot {
                path: repo_dir.clone(),
                display_name: "repo".into(),
            }],
            4,
            4000,
            false,
            &[],
        );
        let repo = disc.repo_by_root(&repo_dir).unwrap();
        let service = GitService::new(1024); // 1 KiB limit
        let page = service
            .load_graph_page(repo, &GraphQuery::default(), &[])
            .unwrap();
        assert_eq!(page.commits.len(), 2);
        let head = &page.commits[0].hash;
        let base = &page.commits[1].hash;

        // Deleted file > 1 KiB must be guarded as TooLarge rather than diffing full content
        let del_diff = service
            .file_diff(repo, &DiffTarget::Commit(head.clone()), "big.txt")
            .unwrap();
        assert!(matches!(
            del_diff,
            DiffDocument::TooLarge {
                size_bytes: 2048,
                limit_bytes: 1024,
                ..
            }
        ));

        // Compare diff with old_path diffs old_name.rs against new_name.rs (only 1 line changed)
        let ren_diff = service
            .file_diff_with_old_path(
                repo,
                &DiffTarget::Compare {
                    from: base.clone(),
                    to: head.clone(),
                },
                "new_name.rs",
                Some("old_name.rs"),
            )
            .unwrap();
        match ren_diff {
            DiffDocument::Text {
                total_additions,
                total_deletions,
                ..
            } => {
                assert_eq!(total_additions, 1);
                assert_eq!(total_deletions, 1);
            }
            other => panic!("expected text diff for rename, got {other:?}"),
        }
    }

    fn make_repo(base: &Path, name: &str) -> DiscoveredRepo {
        let dir = base.join(name);
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-b", "main"]);
        fs::write(dir.join("README.md"), format!("# {name}\n")).unwrap();
        git(&dir, &["add", "README.md"]);
        git(&dir, &["commit", "-m", "init"]);
        let canonical = fs::canonicalize(&dir).unwrap();
        let disc = discover_workspace_repos(
            &[ResolvedRoot {
                path: canonical.clone(),
                display_name: name.into(),
            }],
            2,
            1000,
            false,
            &[],
        );
        disc.repo_by_root(&canonical).unwrap().clone()
    }

    #[test]
    fn lru_eviction_and_retain_repos_bound_cached_engines() {
        let dir = tempdir().unwrap();
        let r1 = make_repo(dir.path(), "r1");
        let r2 = make_repo(dir.path(), "r2");
        let r3 = make_repo(dir.path(), "r3");

        let service = GitService::with_max_cached_engines(DEFAULT_MAX_DIFF_FILE_BYTES, 2);
        let e1 = service.engine_for(&r1).unwrap();
        let _e2 = service.engine_for(&r2).unwrap();
        assert_eq!(service.cached_engine_count(), 2);

        // Touch r1 so r2 is the LRU entry, then open r3 -> r2 gets evicted.
        let e1_again = service.engine_for(&r1).unwrap();
        assert!(Arc::ptr_eq(&e1, &e1_again));
        let e3 = service.engine_for(&r3).unwrap();
        assert_eq!(service.cached_engine_count(), 2);

        // r1 and r3 remain cached; drop external refs so retain_repos can close evicted handles.
        drop(e1);
        drop(e1_again);
        drop(e3);
        let mut active = HashSet::new();
        active.insert(r3.id.clone());
        service.retain_repos(&active);
        assert_eq!(service.cached_engine_count(), 1);

        // Retaining an empty set clears all cached engines.
        service.retain_repos(&HashSet::new());
        assert_eq!(service.cached_engine_count(), 0);
    }

    #[test]
    fn atomic_max_diff_file_bytes_updates_without_mut_ref() {
        let dir = tempdir().unwrap();
        let repo = make_repo(dir.path(), "atomic_limit");
        fs::write(repo.root_path.join("data.txt"), "a".repeat(200)).unwrap();
        git(&repo.root_path, &["add", "data.txt"]);
        git(&repo.root_path, &["commit", "-m", "add data"]);

        let service = Arc::new(GitService::new(100));
        assert_eq!(service.max_diff_file_bytes(), 100);
        let page = service
            .load_graph_page(&repo, &GraphQuery::default(), &[])
            .unwrap();
        let head = &page.commits[0].hash;

        // With 100-byte limit -> TooLarge
        let diff_small = service
            .file_diff(&repo, &DiffTarget::Commit(head.clone()), "data.txt")
            .unwrap();
        assert!(matches!(
            diff_small,
            DiffDocument::TooLarge {
                size_bytes: 200,
                limit_bytes: 100,
                ..
            }
        ));

        // Hot-update via &self on Arc<GitService> -> now renders as Text
        service.set_max_diff_file_bytes(1024);
        assert_eq!(service.max_diff_file_bytes(), 1024);
        let diff_raised = service
            .file_diff(&repo, &DiffTarget::Commit(head.clone()), "data.txt")
            .unwrap();
        assert!(matches!(
            diff_raised,
            DiffDocument::Text {
                total_additions: 1,
                total_deletions: 0,
                ..
            }
        ));
    }

    #[test]
    fn unified_commit_diff_handles_root_edit_delete_rename_and_legacy_encodings() {
        let dir = tempdir().unwrap();
        let repo_dir = fs::canonicalize(dir.path()).unwrap().join("unified");
        fs::create_dir_all(&repo_dir).unwrap();
        git(&repo_dir, &["init", "-b", "main"]);

        // Commit 1 (root): UTF-8, GBK, UTF-16LE BOM, and a file to delete later
        fs::write(repo_dir.join("main.rs"), "fn main() {\n    println!(\"v1\");\n}\n").unwrap();
        fs::write(repo_dir.join("obsolete.txt"), "bye1\nbye2\n").unwrap();
        let (gbk_v1, _, _) = encoding_rs::GB18030.encode("标题\n旧内容\n");
        fs::write(repo_dir.join("gbk.txt"), &*gbk_v1).unwrap();
        let mut u16_v1 = vec![0xFF, 0xFE];
        for unit in "header\nold_val\n".encode_utf16() {
            u16_v1.extend_from_slice(&unit.to_le_bytes());
        }
        fs::write(repo_dir.join("utf16.txt"), &u16_v1).unwrap();
        git(&repo_dir, &["add", "."]);
        git(&repo_dir, &["commit", "-m", "root commit"]);

        // Commit 2: normal edit, delete, rename+edit, GBK edit, UTF-16LE edit
        fs::write(repo_dir.join("main.rs"), "fn main() {\n    println!(\"v2\");\n}\n").unwrap();
        fs::remove_file(repo_dir.join("obsolete.txt")).unwrap();
        fs::write(repo_dir.join("renamed.rs"), "fn main() {\n    println!(\"v1\");\n    println!(\"extra\");\n}\n").unwrap();
        let (gbk_v2, _, _) = encoding_rs::GB18030.encode("标题\n新内容\n");
        fs::write(repo_dir.join("gbk.txt"), &*gbk_v2).unwrap();
        let mut u16_v2 = vec![0xFF, 0xFE];
        for unit in "header\nnew_val\n".encode_utf16() {
            u16_v2.extend_from_slice(&unit.to_le_bytes());
        }
        fs::write(repo_dir.join("utf16.txt"), &u16_v2).unwrap();
        git(&repo_dir, &["add", "-A"]);
        git(&repo_dir, &["commit", "-m", "second commit"]);

        let disc = discover_workspace_repos(
            &[ResolvedRoot {
                path: repo_dir.clone(),
                display_name: "unified".into(),
            }],
            2,
            1000,
            false,
            &[],
        );
        let repo = disc.repo_by_root(&repo_dir).unwrap();
        let service = GitService::default();
        let page = service
            .load_graph_page(repo, &GraphQuery::default(), &[])
            .unwrap();
        assert_eq!(page.commits.len(), 2);
        let head = &page.commits[0].hash;
        let root = &page.commits[1].hash;

        // 1. Root commit diff: all lines added, 0 deletions
        let root_diff = service
            .file_diff(repo, &DiffTarget::Commit(root.clone()), "main.rs")
            .unwrap();
        assert!(matches!(
            root_diff,
            DiffDocument::Text {
                total_additions: 3,
                total_deletions: 0,
                ..
            }
        ));

        // 2. Normal edit on commit 2: 1 addition, 1 deletion
        let edit_diff = service
            .file_diff(repo, &DiffTarget::Commit(head.clone()), "main.rs")
            .unwrap();
        assert!(matches!(
            edit_diff,
            DiffDocument::Text {
                total_additions: 1,
                total_deletions: 1,
                ..
            }
        ));

        // 3. Deleted file on commit 2: 0 additions, 2 deletions
        let del_diff = service
            .file_diff(repo, &DiffTarget::Commit(head.clone()), "obsolete.txt")
            .unwrap();
        assert!(matches!(
            del_diff,
            DiffDocument::Text {
                total_additions: 0,
                total_deletions: 2,
                ..
            }
        ));

        // 4. Renamed file diff with old_path: diffs parent's main.rs against head's renamed.rs (+1/-0)
        let ren_diff = service
            .file_diff_with_old_path(
                repo,
                &DiffTarget::Commit(head.clone()),
                "renamed.rs",
                Some("main.rs"),
            )
            .unwrap();
        assert!(matches!(
            ren_diff,
            DiffDocument::Text {
                total_additions: 1,
                total_deletions: 0,
                ..
            }
        ));

        // 5. GBK commit diff decodes cleanly as Text (not Binary)
        let gbk_diff = service
            .file_diff(repo, &DiffTarget::Commit(head.clone()), "gbk.txt")
            .unwrap();
        match gbk_diff {
            DiffDocument::Text {
                hunks,
                total_additions,
                total_deletions,
                ..
            } => {
                assert_eq!(total_additions, 1);
                assert_eq!(total_deletions, 1);
                assert!(hunks[0].lines.iter().any(|l| l.content == "新内容"));
            }
            other => panic!("expected text diff for GBK commit file, got {other:?}"),
        }

        // 6. UTF-16LE BOM commit diff decodes cleanly as Text (not Binary)
        let u16_diff = service
            .file_diff(repo, &DiffTarget::Commit(head.clone()), "utf16.txt")
            .unwrap();
        match u16_diff {
            DiffDocument::Text {
                hunks,
                total_additions,
                total_deletions,
                ..
            } => {
                assert_eq!(total_additions, 1);
                assert_eq!(total_deletions, 1);
                assert!(hunks[0].lines.iter().any(|l| l.content == "new_val"));
            }
            other => panic!("expected text diff for UTF-16LE commit file, got {other:?}"),
        }

        // 7. Incremental pagination slice returns tail commits cleanly
        let slice = service
            .load_graph_commits_slice(repo, &GraphQuery::default(), 1)
            .unwrap();
        assert_eq!(slice.total_loaded, 2);
        assert_eq!(slice.commits.len(), 1);
        assert_eq!(slice.commits[0].hash, *root);
    }

    #[test]
    #[ignore = "local benchmark against ~/Share workspaces (run with --ignored --nocapture)"]
    fn real_repo_benchmark_on_share() {
        let home = std::env::var("HOME").unwrap();
        let fusion = PathBuf::from(&home).join("Share/repo/e-commerce/fusion");
        if fusion.exists() {
            let t0 = Instant::now();
            let disc = discover_workspace_repos(
                &[ResolvedRoot {
                    path: fusion.clone(),
                    display_name: "fusion".into(),
                }],
                4,
                4000,
                false,
                &["dev-data".into(), "logs".into(), "temp".into()],
            );
            let disc_ms = t0.elapsed().as_millis();
            let service = Arc::new(GitService::default());

            let t1 = Instant::now();
            std::thread::scope(|s| {
                let handles: Vec<_> = disc
                    .repos
                    .iter()
                    .map(|repo| {
                        let svc = Arc::clone(&service);
                        let children = disc.child_repo_roots(&repo.id);
                        s.spawn(move || svc.repo_summary(repo, &children))
                    })
                    .collect();
                for h in handles {
                    let summary = h.join().unwrap().unwrap();
                    eprintln!(
                        "  repo={} branch={} dirty={}",
                        summary.repo_id, summary.head_label, summary.dirty_count
                    );
                }
            });
            let summary_ms = t1.elapsed().as_millis();
            eprintln!(
                "fusion discovery={}ms ({} repos), concurrent summary={}ms",
                disc_ms,
                disc.repos.len(),
                summary_ms
            );

            if let Some(first) = disc.repos.first() {
                let t2 = Instant::now();
                let page = service
                    .load_graph_page(first, &GraphQuery::default(), &[])
                    .unwrap();
                eprintln!(
                    "first repo '{}' load_graph_page ({} commits) = {}ms",
                    first.name,
                    page.commits.len(),
                    t2.elapsed().as_millis()
                );
            }
        }

        let lib = PathBuf::from(&home).join("Share/lib");
        if lib.exists() {
            let disc = discover_workspace_repos(
                &[ResolvedRoot {
                    path: lib.clone(),
                    display_name: "lib".into(),
                }],
                4,
                4000,
                false,
                &[],
            );
            eprintln!(
                "lib discovered {} repos: {:?}",
                disc.repos.len(),
                disc.repos.iter().map(|r| &r.name).collect::<Vec<_>>()
            );
            let service = GitService::default();
            for repo in &disc.repos {
                let children = disc.child_repo_roots(&repo.id);
                let summary = service.repo_summary(repo, &children).unwrap();
                eprintln!(
                    "  lib repo={} branch={} dirty={} parent={:?}",
                    repo.name, summary.head_label, summary.dirty_count, repo.parent_repo
                );
            }
        }
    }
}
