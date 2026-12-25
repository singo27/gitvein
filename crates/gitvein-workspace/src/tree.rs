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
        let mut ancestors = HashSet::new();
        ancestors.insert(root_path.clone());
        return load_children_with_ancestors(&root_path, 0, &repo_map, &exclude_set, &ancestors);
    }

    let mut top = Vec::with_capacity(roots.len());
    for root in roots {
        let canonical = fs::canonicalize(&root.path).unwrap_or_else(|_| root.path.clone());
        let repo_root = repo_map.get(&canonical).cloned();
        let mut ancestors = HashSet::new();
        ancestors.insert(canonical.clone());
        let children =
            load_children_with_ancestors(&canonical, 1, &repo_map, &exclude_set, &ancestors);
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
    let mut ancestors = HashSet::new();
    let canonical_dir = fs::canonicalize(dir_path).unwrap_or_else(|_| dir_path.to_path_buf());
    ancestors.insert(canonical_dir);
    load_children_with_ancestors(dir_path, depth, repo_map, exclude_dirs, &ancestors)
}

fn load_children_with_ancestors(
    dir_path: &Path,
    depth: usize,
    repo_map: &HashMap<PathBuf, RepoId>,
    exclude_dirs: &HashSet<String>,
    ancestors: &HashSet<PathBuf>,
) -> Vec<FileTreeNode> {
    let Ok(read_dir) = fs::read_dir(dir_path) else {
        return Vec::new();
    };

    let canonical_dir = fs::canonicalize(dir_path).unwrap_or_else(|_| dir_path.to_path_buf());
    let mut active_ancestors = ancestors.clone();
    active_ancestors.insert(canonical_dir.clone());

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
        let file_type = entry.file_type().ok();
        let is_symlink = file_type.as_ref().is_some_and(|ft| ft.is_symlink());
        let is_dir = file_type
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

        let canonical_target = if is_dir {
            fs::canonicalize(&path).ok()
        } else {
            None
        };

        let is_symlink_cycle = if is_dir && is_symlink {
            match &canonical_target {
                Some(target) => {
                    active_ancestors.contains(target) || canonical_dir.starts_with(target)
                }
                None => true,
            }
        } else {
            false
        };

        let node_path = if is_dir && !is_symlink {
            canonical_target.clone().unwrap_or(path)
        } else {
            path
        };
        let repo_root = if is_dir {
            canonical_target
                .as_ref()
                .and_then(|c| repo_map.get(c).cloned())
        } else {
            None
        };

        let node = FileTreeNode {
            path: node_path,
            name,
            is_dir,
            depth,
            repo_root,
            is_truncation_placeholder: false,
            expanded: false,
            children_loaded: !is_dir || is_symlink_cycle,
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
            name: "Directory contains too many files; use Quick Open to search".to_string(),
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
/// Tracks ancestor canonical paths along the tree to prevent circular symlinks from expanding infinitely.
pub fn toggle_dir_node(
    nodes: &mut [FileTreeNode],
    target_path: &Path,
    repo_map: &HashMap<PathBuf, RepoId>,
    exclude_dirs: &HashSet<String>,
) -> bool {
    let mut ancestors = HashSet::new();
    // Seed with the enclosing workspace root when top-level nodes are depth 0 children of a single root.
    if let Some(first) = nodes.first() {
        if first.depth == 0 {
            if let Some(parent) = first.path.parent() {
                if let Ok(canonical_parent) = fs::canonicalize(parent) {
                    ancestors.insert(canonical_parent);
                }
            }
        }
    }
    toggle_dir_node_with_ancestors(nodes, target_path, repo_map, exclude_dirs, &ancestors)
}

fn toggle_dir_node_with_ancestors(
    nodes: &mut [FileTreeNode],
    target_path: &Path,
    repo_map: &HashMap<PathBuf, RepoId>,
    exclude_dirs: &HashSet<String>,
    ancestors: &HashSet<PathBuf>,
) -> bool {
    for node in nodes.iter_mut() {
        if !node.is_dir {
            continue;
        }
        let canonical_node = fs::canonicalize(&node.path).unwrap_or_else(|_| node.path.clone());
        let is_symlink = fs::symlink_metadata(&node.path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);

        if node.path == target_path {
            node.expanded = !node.expanded;
            if node.expanded && !node.children_loaded {
                if is_symlink && ancestors.contains(&canonical_node) {
                    node.children.clear();
                    node.children_loaded = true;
                } else {
                    let mut next_ancestors = ancestors.clone();
                    next_ancestors.insert(canonical_node);
                    node.children = load_children_with_ancestors(
                        &node.path,
                        node.depth + 1,
                        repo_map,
                        exclude_dirs,
                        &next_ancestors,
                    );
                    node.children_loaded = true;
                }
            }
            return true;
        }
        if node.expanded {
            let mut next_ancestors = ancestors.clone();
            next_ancestors.insert(canonical_node);
            if toggle_dir_node_with_ancestors(
                &mut node.children,
                target_path,
                repo_map,
                exclude_dirs,
                &next_ancestors,
            ) {
                return true;
            }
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
    let mut ancestors = HashSet::new();
    if let Some(ws_root) = workspace_root {
        let canonical_root = fs::canonicalize(ws_root).unwrap_or_else(|_| ws_root.to_path_buf());
        ancestors.insert(canonical_root);
    } else if let Some(first) = nodes.first() {
        if first.depth == 0 {
            if let Some(parent) = first.path.parent() {
                if let Ok(canonical_parent) = fs::canonicalize(parent) {
                    ancestors.insert(canonical_parent);
                }
            }
        }
    }
    refresh_dir_node_with_ancestors(
        nodes,
        workspace_root,
        parent_dir,
        repo_map,
        exclude_dirs,
        &ancestors,
    )
}

fn refresh_dir_node_with_ancestors(
    nodes: &mut Vec<FileTreeNode>,
    workspace_root: Option<&Path>,
    parent_dir: &Path,
    repo_map: &HashMap<PathBuf, RepoId>,
    exclude_dirs: &HashSet<String>,
    ancestors: &HashSet<PathBuf>,
) -> bool {
    if workspace_root == Some(parent_dir) {
        let fresh = load_children_with_ancestors(parent_dir, 0, repo_map, exclude_dirs, ancestors);
        *nodes = merge_preserving_expansion(std::mem::take(nodes), fresh);
        return true;
    }

    for node in nodes.iter_mut() {
        if !node.is_dir {
            continue;
        }
        let canonical_node = fs::canonicalize(&node.path).unwrap_or_else(|_| node.path.clone());
        let is_symlink = fs::symlink_metadata(&node.path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);

        if node.path == parent_dir {
            if node.children_loaded {
                if is_symlink && ancestors.contains(&canonical_node) {
                    node.children.clear();
                } else {
                    let mut next_ancestors = ancestors.clone();
                    next_ancestors.insert(canonical_node);
                    let fresh = load_children_with_ancestors(
                        &node.path,
                        node.depth + 1,
                        repo_map,
                        exclude_dirs,
                        &next_ancestors,
                    );
                    node.children =
                        merge_preserving_expansion(std::mem::take(&mut node.children), fresh);
                }
            }
            return true;
        }
        if node.children_loaded {
            let mut next_ancestors = ancestors.clone();
            next_ancestors.insert(canonical_node);
            if refresh_dir_node_with_ancestors(
                &mut node.children,
                None,
                parent_dir,
                repo_map,
                exclude_dirs,
                &next_ancestors,
            ) {
                return true;
            }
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
        assert_eq!(
            names,
            vec!["Alpha", "zeta", ".env.example", "A.md", "b.txt"]
        );
        assert!(!tree[0].children_loaded);

        let exclude_set: HashSet<String> = excludes.into_iter().collect();
        let toggled = toggle_dir_node(
            &mut tree,
            &root.join("Alpha"),
            &HashMap::new(),
            &exclude_set,
        );
        assert!(toggled);
        assert!(tree[0].expanded);
        assert!(tree[0].children_loaded);
        assert_eq!(tree[0].children.len(), 1);
        assert_eq!(tree[0].children[0].name, "inner.rs");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cycle_protection_prevents_infinite_expansion() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join("a")).unwrap();
        fs::create_dir_all(root.join("b")).unwrap();
        fs::write(root.join("b/file_in_b.txt"), "hello").unwrap();

        // Direct ancestor cycle: root/a/loop_to_root -> root
        symlink(&root, root.join("a/loop_to_root")).unwrap();
        // Mutual sibling cycle: root/a/to_b -> root/b and root/b/to_a -> root/a
        symlink(root.join("b"), root.join("a/to_b")).unwrap();
        symlink(root.join("a"), root.join("b/to_a")).unwrap();

        let resolved = vec![ResolvedRoot {
            path: root.clone(),
            display_name: "ws".into(),
        }];
        let mut tree = build_workspace_tree(&resolved, &[], &[]);
        let repo_map = HashMap::new();
        let exclude_set = HashSet::new();

        // Expand `a`
        assert!(toggle_dir_node(
            &mut tree,
            &root.join("a"),
            &repo_map,
            &exclude_set
        ));
        let a_node = tree.iter().find(|n| n.name == "a").unwrap();
        let loop_node = a_node
            .children
            .iter()
            .find(|n| n.name == "loop_to_root")
            .unwrap();
        // Direct cycle is detected immediately and cannot expand infinitely
        assert!(loop_node.children_loaded);
        assert!(loop_node.children.is_empty());
        let loop_path = loop_node.path.clone();

        // Non-cyclic sibling symlink `to_b` is expandable once
        let to_b_path = a_node
            .children
            .iter()
            .find(|n| n.name == "to_b")
            .unwrap()
            .path
            .clone();
        assert!(toggle_dir_node(
            &mut tree,
            &loop_path,
            &repo_map,
            &exclude_set
        ));
        assert!(toggle_dir_node(
            &mut tree,
            &to_b_path,
            &repo_map,
            &exclude_set
        ));

        // Inside `a/to_b`, `file_in_b.txt` is visible, while `to_a` (pointing back to ancestor `a`) is cycle-stopped
        let a_node = tree.iter().find(|n| n.name == "a").unwrap();
        let loop_node = a_node
            .children
            .iter()
            .find(|n| n.name == "loop_to_root")
            .unwrap();
        assert!(loop_node.children.is_empty());

        let to_b_node = a_node.children.iter().find(|n| n.name == "to_b").unwrap();
        assert!(to_b_node.children.iter().any(|n| n.name == "file_in_b.txt"));
        let to_a_node = to_b_node
            .children
            .iter()
            .find(|n| n.name == "to_a")
            .unwrap();
        assert!(to_a_node.children_loaded);
        assert!(to_a_node.children.is_empty());
        let to_a_path = to_a_node.path.clone();

        // Toggling `a/to_b/to_a` does NOT load any children
        assert!(toggle_dir_node(
            &mut tree,
            &to_a_path,
            &repo_map,
            &exclude_set
        ));
        let visible = flatten_visible_nodes(&tree);
        assert!(visible.len() < 20);
        let a_node = tree.iter().find(|n| n.name == "a").unwrap();
        let to_b_node = a_node.children.iter().find(|n| n.name == "to_b").unwrap();
        let to_a_node = to_b_node
            .children
            .iter()
            .find(|n| n.name == "to_a")
            .unwrap();
        assert!(to_a_node.children.is_empty());
    }
}
