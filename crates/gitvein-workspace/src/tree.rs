//! Lazy-loaded pure file tree model with inline repository root bindings.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use gitvein_config::ResolvedRoot;

use crate::{DiscoveredRepo, RepoId};

/// Safety limit on direct children rendered per directory.
pub const MAX_DIR_CHILDREN: usize = 5_000;

#[derive(Debug, Clone)]
pub struct FileTreeNode {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
    /// When this directory is the root of a discovered Git repository, binds `[⎇ branch ~N]`.
    pub repo_root: Option<RepoId>,
    /// True if this is a synthetic truncation notice node.
    pub is_truncation_placeholder: bool,
    pub expanded: bool,
    pub children_loaded: bool,
    pub children: Vec<FileTreeNode>,
}

/// Builds the top-level file tree nodes for a workspace.
/// When a workspace has a single root, returns its immediate children directly (depth 0)
/// so the header shows the root folder name and the tree starts cleanly at its contents.
/// When a workspace has multiple disjoint roots, returns each root as an expanded top-level node.
pub fn build_workspace_tree(
    roots: &[ResolvedRoot],
    repos: &[DiscoveredRepo],
    exclude_dirs: &[String],
) -> Vec<FileTreeNode> {
    let repo_map: HashMap<PathBuf, RepoId> = repos
        .iter()
        .map(|r| (r.root_path.clone(), r.id.clone()))
        .collect();
    let exclude_set: HashSet<String> = exclude_dirs.iter().cloned().collect();

    if roots.len() == 1 {
        let root_path = fs::canonicalize(&roots[0].path).unwrap_or_else(|_| roots[0].path.clone());
        return load_children(&root_path, 0, &repo_map, &exclude_set);
    }

    let mut top = Vec::with_capacity(roots.len());
    for root in roots {
        let canonical = fs::canonicalize(&root.path).unwrap_or_else(|_| root.path.clone());
        let repo_root = repo_map.get(&canonical).cloned();
        let children = load_children(&canonical, 1, &repo_map, &exclude_set);
        top.push(FileTreeNode {
            path: canonical,
            name: root.display_name.clone(),
            is_dir: true,
            depth: 0,
            repo_root,
            is_truncation_placeholder: false,
            expanded: true,
            children_loaded: true,
            children,
        });
    }
    top
}

/// Lazily loads direct children of `dir_path`, sorted directories-first then case-insensitive name.
pub fn load_children(
    dir_path: &Path,
    depth: usize,
    repo_map: &HashMap<PathBuf, RepoId>,
    exclude_dirs: &HashSet<String>,
) -> Vec<FileTreeNode> {
    let Ok(read_dir) = fs::read_dir(dir_path) else {
        return Vec::new();
    };

    let mut dirs: Vec<FileTreeNode> = Vec::new();
    let mut files: Vec<FileTreeNode> = Vec::new();
    let mut total_seen = 0usize;
    let mut truncated = false;

    for entry in read_dir.flatten() {
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        let is_dir = entry
            .file_type()
            .map(|ft| ft.is_dir() || (ft.is_symlink() && path.is_dir()))
            .unwrap_or(false);

        if is_dir && exclude_dirs.contains(&name) {
            continue;
        }

        total_seen += 1;
        if total_seen > MAX_DIR_CHILDREN {
            truncated = true;
            break;
        }

        let canonical_or_raw = if is_dir {
            fs::canonicalize(&path).unwrap_or(path)
        } else {
            path
        };
        let repo_root = if is_dir {
            repo_map.get(&canonical_or_raw).cloned()
        } else {
            None
        };

        let node = FileTreeNode {
            path: canonical_or_raw,
            name,
            is_dir,
            depth,
            repo_root,
            is_truncation_placeholder: false,
            expanded: false,
            children_loaded: !is_dir,
            children: Vec::new(),
        };

        if is_dir {
            dirs.push(node);
        } else {
            files.push(node);
        }
    }

    dirs.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    files.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });

    dirs.extend(files);
    if truncated {
        dirs.push(FileTreeNode {
            path: dir_path.join("__gitvein_truncated__"),
            name: "目录包含过多文件，请使用 Ctrl+P 搜索".to_string(),
            is_dir: false,
            depth,
            repo_root: None,
            is_truncation_placeholder: true,
            expanded: false,
            children_loaded: true,
            children: Vec::new(),
        });
    }

    dirs
}

/// Flattens visible tree nodes (respecting `expanded`) for virtualized or direct list rendering.
pub fn flatten_visible_nodes(nodes: &[FileTreeNode]) -> Vec<&FileTreeNode> {
    let mut out = Vec::new();
    fn walk<'a>(nodes: &'a [FileTreeNode], out: &mut Vec<&'a FileTreeNode>) {
        for n in nodes {
            out.push(n);
            if n.is_dir && n.expanded {
                walk(&n.children, out);
            }
        }
    }
    walk(nodes, &mut out);
    out
}

/// Toggles expansion of the directory node matching `target_path`, lazily loading children if needed.
pub fn toggle_dir_node(
    nodes: &mut [FileTreeNode],
    target_path: &Path,
    repo_map: &HashMap<PathBuf, RepoId>,
    exclude_dirs: &HashSet<String>,
) -> bool {
    for node in nodes.iter_mut() {
        if node.is_dir && node.path == target_path {
            node.expanded = !node.expanded;
            if node.expanded && !node.children_loaded {
                node.children = load_children(&node.path, node.depth + 1, repo_map, exclude_dirs);
                node.children_loaded = true;
            }
            return true;
        }
        if node.is_dir
            && node.expanded
            && toggle_dir_node(&mut node.children, target_path, repo_map, exclude_dirs)
        {
            return true;
        }
    }
    false
}

/// Refreshes already-loaded children of `parent_dir` in-place while preserving expanded subtrees.
pub fn refresh_dir_node(
    nodes: &mut Vec<FileTreeNode>,
    workspace_root: Option<&Path>,
    parent_dir: &Path,
    repo_map: &HashMap<PathBuf, RepoId>,
    exclude_dirs: &HashSet<String>,
) -> bool {
    if workspace_root == Some(parent_dir) {
        let fresh = load_children(parent_dir, 0, repo_map, exclude_dirs);
        *nodes = merge_preserving_expansion(std::mem::take(nodes), fresh);
        return true;
    }

    for node in nodes.iter_mut() {
        if node.is_dir && node.path == parent_dir {
            if node.children_loaded {
                let fresh = load_children(&node.path, node.depth + 1, repo_map, exclude_dirs);
                node.children =
                    merge_preserving_expansion(std::mem::take(&mut node.children), fresh);
            }
            return true;
        }
        if node.is_dir
            && node.children_loaded
            && refresh_dir_node(&mut node.children, None, parent_dir, repo_map, exclude_dirs)
        {
            return true;
        }
    }
    false
}

fn merge_preserving_expansion(
    old: Vec<FileTreeNode>,
    mut fresh: Vec<FileTreeNode>,
) -> Vec<FileTreeNode> {
    let mut old_map: HashMap<PathBuf, FileTreeNode> =
        old.into_iter().map(|n| (n.path.clone(), n)).collect();
    for node in &mut fresh {
        if node.is_dir {
            if let Some(prev) = old_map.remove(&node.path) {
                node.expanded = prev.expanded;
                node.children_loaded = prev.children_loaded;
                node.children = prev.children;
            }
        }
    }
    fresh
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn lazy_file_tree_sorting_and_exclusions() {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join("zeta")).unwrap();
        fs::create_dir_all(root.join("Alpha")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".env.example"), "FOO=1").unwrap();
        fs::write(root.join("b.txt"), "b").unwrap();
        fs::write(root.join("A.md"), "a").unwrap();
        fs::write(root.join("Alpha/inner.rs"), "fn main() {}").unwrap();

        let resolved = vec![ResolvedRoot {
            path: root.clone(),
            display_name: "ws".into(),
        }];
        let excludes = vec!["node_modules".to_string()];
        let mut tree = build_workspace_tree(&resolved, &[], &excludes);
        let names: Vec<&str> = tree.iter().map(|n| n.name.as_str()).collect();
        // Directories first (case-insensitive), then files (including hidden .env.example, excluding .git and node_modules)
        assert_eq!(names, vec!["Alpha", "zeta", ".env.example", "A.md", "b.txt"]);
        assert!(!tree[0].children_loaded);

        let exclude_set: HashSet<String> = excludes.into_iter().collect();
        let toggled = toggle_dir_node(&mut tree, &root.join("Alpha"), &HashMap::new(), &exclude_set);
        assert!(toggled);
        assert!(tree[0].expanded);
        assert!(tree[0].children_loaded);
        assert_eq!(tree[0].children.len(), 1);
        assert_eq!(tree[0].children[0].name, "inner.rs");
    }
}
