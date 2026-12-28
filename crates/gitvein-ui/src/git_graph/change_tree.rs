//! Directory tree over a commit / working-tree / compare changed-file list (git-graph-rs style).

use gitvein_git::FileChangeItem;
use std::collections::HashSet;

/// One visible row in the inspector changed-files tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatChangeRow {
    pub depth: usize,
    pub name: String,
    /// Directory prefix (`crates/gitvein-ui`) or the file's repo-relative path.
    pub path: String,
    pub kind: FlatChangeRowKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlatChangeRowKind {
    Dir {
        expanded: bool,
        file_count: usize,
        additions: u32,
        deletions: u32,
    },
    File {
        file_idx: usize,
    },
}

#[derive(Debug, Clone)]
struct DirNode {
    name: String,
    path: String,
    dirs: Vec<DirNode>,
    files: Vec<FileNode>,
    file_count: usize,
    additions: u32,
    deletions: u32,
}

#[derive(Debug, Clone)]
struct FileNode {
    name: String,
    file_idx: usize,
}

/// Builds a nested directory tree from changed-file paths, then flattens the visible rows.
///
/// Directories and files at the same level are sorted together by case-insensitive name so a
/// root `Cargo.toml` appears above `crates/`, matching git-graph-rs commit file trees.
pub fn flatten_changed_files(
    files: &[FileChangeItem],
    collapsed: &HashSet<String>,
) -> Vec<FlatChangeRow> {
    let root = build_dir_tree(files);
    let mut out = Vec::with_capacity(files.len().saturating_mul(2));
    flatten_dir_children(&root, 0, collapsed, &mut out);
    out
}

/// Ancestor directory prefixes of `rel_path` (`crates/ui/src/lib.rs` → `crates`, `crates/ui`, …).
pub fn ancestor_dir_paths(rel_path: &str) -> Vec<String> {
    let parts = split_rel_path(rel_path);
    if parts.len() < 2 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(parts.len() - 1);
    let mut acc = String::new();
    for part in &parts[..parts.len() - 1] {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(part);
        out.push(acc.clone());
    }
    out
}

/// Index of the flattened row that displays `file_idx`, if that file is currently visible.
pub fn row_index_for_file(rows: &[FlatChangeRow], file_idx: usize) -> Option<usize> {
    rows.iter().position(|row| {
        matches!(
            row.kind,
            FlatChangeRowKind::File {
                file_idx: idx
            } if idx == file_idx
        )
    })
}

fn build_dir_tree(files: &[FileChangeItem]) -> DirNode {
    let mut root = DirNode {
        name: String::new(),
        path: String::new(),
        dirs: Vec::new(),
        files: Vec::new(),
        file_count: 0,
        additions: 0,
        deletions: 0,
    };
    for (file_idx, file) in files.iter().enumerate() {
        let parts = split_rel_path(&file.path);
        if parts.is_empty() {
            continue;
        }
        insert_file(
            &mut root,
            &parts,
            0,
            file_idx,
            file.additions.unwrap_or(0),
            file.deletions.unwrap_or(0),
        );
    }
    sort_dir(&mut root);
    root
}

fn insert_file(
    dir: &mut DirNode,
    parts: &[String],
    at: usize,
    file_idx: usize,
    additions: u32,
    deletions: u32,
) {
    dir.file_count = dir.file_count.saturating_add(1);
    dir.additions = dir.additions.saturating_add(additions);
    dir.deletions = dir.deletions.saturating_add(deletions);
    if at + 1 == parts.len() {
        dir.files.push(FileNode {
            name: parts[at].clone(),
            file_idx,
        });
        return;
    }
    let name = &parts[at];
    let child_path = if dir.path.is_empty() {
        name.clone()
    } else {
        format!("{}/{name}", dir.path)
    };
    let child_idx = dir.dirs.iter().position(|c| c.name == *name);
    let child = if let Some(idx) = child_idx {
        &mut dir.dirs[idx]
    } else {
        dir.dirs.push(DirNode {
            name: name.clone(),
            path: child_path,
            dirs: Vec::new(),
            files: Vec::new(),
            file_count: 0,
            additions: 0,
            deletions: 0,
        });
        dir.dirs.last_mut().expect("just pushed")
    };
    insert_file(child, parts, at + 1, file_idx, additions, deletions);
}

fn sort_dir(dir: &mut DirNode) {
    dir.dirs.sort_by_key(|a| a.name.to_lowercase());
    dir.files.sort_by_key(|a| a.name.to_lowercase());
    for child in &mut dir.dirs {
        sort_dir(child);
    }
}

fn flatten_dir_children(
    dir: &DirNode,
    depth: usize,
    collapsed: &HashSet<String>,
    out: &mut Vec<FlatChangeRow>,
) {
    let mut mixed: Vec<(String, bool, usize)> = Vec::new();
    for (idx, child) in dir.dirs.iter().enumerate() {
        mixed.push((child.name.to_lowercase(), true, idx));
    }
    for (idx, child) in dir.files.iter().enumerate() {
        mixed.push((child.name.to_lowercase(), false, idx));
    }
    mixed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));

    for (_, is_dir, idx) in mixed {
        if is_dir {
            let child = &dir.dirs[idx];
            let expanded = !collapsed.contains(&child.path);
            out.push(FlatChangeRow {
                depth,
                name: child.name.clone(),
                path: child.path.clone(),
                kind: FlatChangeRowKind::Dir {
                    expanded,
                    file_count: child.file_count,
                    additions: child.additions,
                    deletions: child.deletions,
                },
            });
            if expanded {
                flatten_dir_children(child, depth + 1, collapsed, out);
            }
        } else {
            let child = &dir.files[idx];
            let path = if dir.path.is_empty() {
                child.name.clone()
            } else {
                format!("{}/{}", dir.path, child.name)
            };
            out.push(FlatChangeRow {
                depth,
                name: child.name.clone(),
                path,
                kind: FlatChangeRowKind::File {
                    file_idx: child.file_idx,
                },
            });
        }
    }
}

fn split_rel_path(rel_path: &str) -> Vec<String> {
    rel_path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .map(ToOwned::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitvein_git::FileChangeKind;

    fn item(path: &str, additions: u32, deletions: u32) -> FileChangeItem {
        FileChangeItem {
            path: path.to_string(),
            old_path: path.to_string(),
            kind: FileChangeKind::Modified,
            additions: Some(additions),
            deletions: Some(deletions),
        }
    }

    #[test]
    fn nests_crate_paths_like_git_graph_rs_and_mixes_root_files() {
        let files = vec![
            item("crates/gitvein-ui/Cargo.toml", 1, 0),
            item("Cargo.toml", 1, 0),
            item("crates/gitvein-git/Cargo.toml", 1, 0),
            item("src/main.rs", 2, 1),
        ];
        let rows = flatten_changed_files(&files, &HashSet::new());
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Cargo.toml",
                "crates",
                "gitvein-git",
                "Cargo.toml",
                "gitvein-ui",
                "Cargo.toml",
                "src",
                "main.rs"
            ]
        );
        assert!(matches!(
            rows[0].kind,
            FlatChangeRowKind::File { file_idx: 1 }
        ));
        assert_eq!(rows[1].depth, 0);
        assert_eq!(rows[2].depth, 1);
        assert_eq!(rows[3].depth, 2);
        match &rows[1].kind {
            FlatChangeRowKind::Dir {
                expanded,
                file_count,
                additions,
                ..
            } => {
                assert!(*expanded);
                assert_eq!(*file_count, 2);
                assert_eq!(*additions, 2);
            }
            other => panic!("expected dir, got {other:?}"),
        }
    }

    #[test]
    fn collapsing_hides_descendants_and_row_lookup_skips_them() {
        let files = vec![item("crates/gitvein-ui/src/lib.rs", 3, 1)];
        let mut collapsed = HashSet::new();
        collapsed.insert("crates".to_string());
        let rows = flatten_changed_files(&files, &collapsed);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "crates");
        assert!(matches!(
            rows[0].kind,
            FlatChangeRowKind::Dir {
                expanded: false,
                ..
            }
        ));
        assert_eq!(row_index_for_file(&rows, 0), None);

        collapsed.clear();
        collapsed.insert("crates/gitvein-ui".to_string());
        let rows = flatten_changed_files(&files, &collapsed);
        assert_eq!(row_index_for_file(&rows, 0), None);
        assert_eq!(rows.last().map(|r| r.name.as_str()), Some("gitvein-ui"));
    }

    #[test]
    fn ancestor_dirs_skip_files_and_handle_windows_separators() {
        assert_eq!(
            ancestor_dir_paths("crates/gitvein-ui/src/lib.rs"),
            vec!["crates", "crates/gitvein-ui", "crates/gitvein-ui/src"]
        );
        assert_eq!(ancestor_dir_paths("Cargo.toml"), Vec::<String>::new());
        assert_eq!(split_rel_path("a\\b\\c.rs"), vec!["a", "b", "c.rs"]);
    }
}
