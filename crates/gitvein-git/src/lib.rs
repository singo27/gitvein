//! High-level read-only multi-repository Git service built on vendored `git-graph-core`.

pub mod diff;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_graph_core::api::{Engine, GraphOptions, WORKING_TREE};
use git_graph_core::types::{CommitOrdering, GitCommit, GitFileChange, GitFileStatus};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use thiserror::Error;
pub use gitvein_workspace::{DiscoveredRepo, RepoId};

pub use diff::{
    build_split_rows, compute_text_diff, diff_bytes_structured, is_binary_bytes,
    parse_unified_diff, DiffCell, DiffDocument, DiffHunk, DiffLine, DiffLineKind, DiffTarget,
    SplitDiffRow, DEFAULT_MAX_DIFF_FILE_BYTES,
};

pub const UNCOMMITTED_HASH: &str = "*";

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

/// Multi-repository thread-safe read-only Git service.
pub struct GitService {
    engines: RwLock<HashMap<RepoId, Arc<Engine>>>,
    max_diff_file_bytes: usize,
}

impl Default for GitService {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_DIFF_FILE_BYTES)
    }
}

impl GitService {
    pub fn new(max_diff_file_bytes: usize) -> Self {
        Self {
            engines: RwLock::new(HashMap::new()),
            max_diff_file_bytes,
        }
    }

    pub fn max_diff_file_bytes(&self) -> usize {
        self.max_diff_file_bytes
    }

    pub fn set_max_diff_file_bytes(&mut self, limit: usize) {
        self.max_diff_file_bytes = limit;
    }

    /// Opens or returns a cached warm `Engine` handle for `repo`.
    pub fn engine_for(&self, repo: &DiscoveredRepo) -> Result<Arc<Engine>, GitError> {
        if let Some(existing) = self.engines.read().get(&repo.id) {
            return Ok(Arc::clone(existing));
        }
        let engine = Arc::new(Engine::open(&repo.root_path)?);
        let mut guard = self.engines.write();
        let entry = guard
            .entry(repo.id.clone())
            .or_insert_with(|| Arc::clone(&engine));
        Ok(Arc::clone(entry))
    }

    pub fn evict_repo(&self, repo_id: &RepoId) {
        if let Some(engine) = self.engines.write().remove(repo_id) {
            if let Ok(owned) = Arc::try_unwrap(engine) {
                owned.close();
            }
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
        let opts = GraphOptions {
            branches: query.branch.clone().map(|b| vec![b]),
            authors: None,
            max_commits: query.max_commits.max(50),
            show_tags: query.show_tags,
            show_remote_branches: query.show_remote_branches,
            first_parent_only: false,
            ordering: CommitOrdering::Date,
            hide_remotes: Vec::new(),
            paths: query.path_filter.clone().into_iter().collect(),
        };

        let info = engine.info(&opts)?;
        let commit_data = engine.graph(&opts)?;
        let head_hash = commit_data.head.clone().or_else(|| engine.head_oid_hex());
        let head_branch = info.head.clone();

        // Filter out git-graph-core's synthetic "*" row and construct our own accurate
        // UncommittedRow (with nested-repo filtering applied).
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
            branches: info.branches,
            head_branch,
            head_hash,
            uncommitted,
            commits,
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
        let limit = self.max_diff_file_bytes;
        let base_path = old_path.filter(|s| !s.is_empty()).unwrap_or(path);

        match target {
            DiffTarget::Commit(hash) => {
                // Check size/binary on BOTH new blob and parent blob (important for deleted huge/binary files).
                let new_bytes =
                    git_graph_core::blob::commit_file_bytes(engine.repo(), hash, path)
                        .ok()
                        .flatten();
                if let Some(ref b) = new_bytes {
                    if b.len() > limit {
                        return Ok(DiffDocument::TooLarge {
                            path: path.to_string(),
                            size_bytes: b.len() as u64,
                            limit_bytes: limit,
                        });
                    }
                    if is_binary_bytes(b) {
                        return Ok(DiffDocument::Binary {
                            path: path.to_string(),
                            size_bytes: Some(b.len() as u64),
                        });
                    }
                }
                if let Ok(details) = engine.commit(hash) {
                    if let Some(parent_hash) = details.parents.first() {
                        let old_bytes = git_graph_core::blob::commit_file_bytes(
                            engine.repo(),
                            parent_hash,
                            base_path,
                        )
                        .ok()
                        .flatten();
                        if let Some(ref b) = old_bytes {
                            if b.len() > limit {
                                return Ok(DiffDocument::TooLarge {
                                    path: path.to_string(),
                                    size_bytes: b.len() as u64,
                                    limit_bytes: limit,
                                });
                            }
                            if is_binary_bytes(b) {
                                return Ok(DiffDocument::Binary {
                                    path: path.to_string(),
                                    size_bytes: Some(b.len() as u64),
                                });
                            }
                        }
                    }
                }
                let unified = engine.file_diff(hash, path)?;
                Ok(parse_unified_diff(path, &unified))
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
