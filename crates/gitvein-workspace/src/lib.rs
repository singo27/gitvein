//! Multi-workspace model, recursive & nested Git repository discovery,
//! lazy pure file tree, and debounced filesystem/.git watcher.

pub mod discovery;
pub mod fs_ops;
pub mod tree;
pub mod watcher;

use std::path::Path;

use serde::{Deserialize, Serialize};

pub use discovery::{
    discover_with_config, discover_workspace_repos, parse_git_pointer,
    resolve_repo_for_canonical_path, resolve_repo_for_path, DiscoveredRepo, RepoKind,
    WorkspaceDiscovery,
};
pub use fs_ops::{
    create_dir_safe, create_file_safe, delete_entry_safe, ensure_within_roots, rename_entry_safe,
    validate_entry_name, DeleteMode, FsOpError,
};
pub use tree::{build_workspace_tree, load_children, FileTreeNode, MAX_DIR_CHILDREN};
pub use watcher::{WatchMode, WatchSignal, WorkspaceWatcher, DEFAULT_MAX_WATCH_DIRS};

const FNV1A_64_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV1A_64_PRIME: u64 = 0x00000100000001b3;

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = FNV1A_64_OFFSET_BASIS;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV1A_64_PRIME);
    }
    hash
}

/// Stable identifier for a discovered Git repository (deterministic FNV-1a 64-bit hash of its canonical root path).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RepoId(pub String);

impl RepoId {
    pub fn from_canonical_path(path: &Path) -> Self {
        let hash = fnv1a_64(path.to_string_lossy().as_bytes());
        Self(format!("repo-{hash:016x}"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_id_fnv1a_64_is_deterministic() {
        // Standard FNV-1a 64-bit test vectors
        assert_eq!(fnv1a_64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a_64(b"foobar"), 0x85944171f73967e8);

        assert_eq!(
            RepoId::from_canonical_path(Path::new("foobar")).as_str(),
            "repo-85944171f73967e8"
        );
        // Fixed realistic path determinism
        let fixed = Path::new("/workspace/demo/repo");
        assert_eq!(
            RepoId::from_canonical_path(fixed).as_str(),
            "repo-7f693c97011a4c64"
        );
    }
}
