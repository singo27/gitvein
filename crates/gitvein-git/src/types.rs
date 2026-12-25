//! Public domain types and errors for `gitvein-git`.

use git_graph_core::types::{GitFileChange, GitFileStatus};
use gitvein_workspace::RepoId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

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
    #[serde(default)]
    pub author: Option<String>,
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
            author: None,
            show_remote_branches: true,
            show_tags: true,
            text_filter: String::new(),
            path_filter: None,
            max_commits: 500,
        }
    }
}

/// One commit-message search hit returned by [`crate::GitService::search_history`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySearchHit {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub timestamp: i64,
    pub subject: String,
}

/// Decoded file content at a specific Git revision, returned by [`crate::GitService::file_at_revision`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RevisionFileContent {
    Text {
        content: String,
        encoding: String,
        line_count: usize,
    },
    Binary {
        bytes: Vec<u8>,
    },
    TooLarge {
        size_bytes: u64,
    },
}

/// Annotated or lightweight tag metadata returned by [`crate::GitService::tag_details`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagDetails {
    pub name: String,
    pub hash: String,
    pub short_hash: String,
    pub tagger_name: String,
    pub tagger_email: String,
    pub tagger_date: i64,
    pub message: String,
    pub is_annotated: bool,
    pub has_signature: bool,
}

/// Distinct repository author entry returned by [`crate::GitService::repo_authors`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoAuthor {
    pub name: String,
    pub email: String,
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

/// Delta slice returned by [`crate::GitService::load_graph_commits_slice`] for incremental pagination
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
