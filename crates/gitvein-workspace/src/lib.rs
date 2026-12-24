//! Multi-workspace model, recursive & nested Git repository discovery,
//! lazy pure file tree, and debounced filesystem/.git watcher.

pub mod discovery;
pub mod tree;
pub mod watcher;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;

use serde::{Deserialize, Serialize};

pub use discovery::{
    discover_workspace_repos, parse_git_pointer, resolve_repo_for_path, DiscoveredRepo, RepoKind,
    WorkspaceDiscovery,
};
pub use tree::{
    build_workspace_tree, load_children, FileTreeNode, MAX_DIR_CHILDREN,
};
pub use watcher::{WatchMode, WatchSignal, WorkspaceWatcher, DEFAULT_MAX_WATCH_DIRS};

/// Stable identifier for a discovered Git repository (deterministic hash of its canonical root path).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RepoId(pub String);

impl RepoId {
    pub fn from_canonical_path(path: &Path) -> Self {
        let mut hasher = DefaultHasher::new();
        path.to_string_lossy().hash(&mut hasher);
        Self(format!("repo-{:016x}", hasher.finish()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RepoId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
