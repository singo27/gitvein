//! Bounded BFS discovery of Git repositories (including root repos and nested repos).
//!
//! Adapted from GitHalo (`client/src/nested.rs`, Apache-2.0):
//! - Extended to check each workspace root itself for `.git`.
//! - Extended to continue descending into discovered repositories up to `max_depth`
//!   so nested repositories (e.g. `lib/proxy` inside `lib`) are also discovered and
//!   linked via `parent_repo`.

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use gitvein_config::{DiscoveryConfig, ResolvedRoot};

use crate::RepoId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoKind {
    /// `.git` is a regular directory.
    Normal,
    /// `.git` is a file whose `gitdir:` points under `.../worktrees/...`.
    Worktree,
    /// `.git` is a file whose `gitdir:` points under `.../modules/...` (or another linked gitdir).
    Submodule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredRepo {
    pub id: RepoId,
    /// Display name relative to the workspace root (e.g. "fusion-server", "lib", "lib/proxy").
    pub name: String,
    /// Canonical absolute path to the repository working tree root.
    pub root_path: PathBuf,
    /// Resolved real `.git` directory path (follows `gitdir:` pointer files).
    pub git_dir: PathBuf,
    pub kind: RepoKind,
    /// Enclosing parent repository when nested inside another Git repository.
    pub parent_repo: Option<RepoId>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceDiscovery {
    /// If the primary workspace root itself is a Git repository (e.g. `lib/`, `mirageo/`).
    pub root_repo_id: Option<RepoId>,
    pub repos: Vec<DiscoveredRepo>,
    pub truncated: bool,
}

impl WorkspaceDiscovery {
    pub fn repo_by_id(&self, id: &RepoId) -> Option<&DiscoveredRepo> {
        self.repos.iter().find(|r| &r.id == id)
    }

    pub fn repo_by_root(&self, root_path: &Path) -> Option<&DiscoveredRepo> {
        self.repos.iter().find(|r| r.root_path == root_path)
    }

    /// Returns direct or transitive child repo root paths strictly nested under `parent_id`.
    pub fn child_repo_roots(&self, parent_id: &RepoId) -> Vec<PathBuf> {
        let Some(parent) = self.repo_by_id(parent_id) else {
            return Vec::new();
        };
        self.repos
            .iter()
            .filter(|r| r.id != *parent_id && r.root_path.starts_with(&parent.root_path))
            .map(|r| r.root_path.clone())
            .collect()
    }
}

/// Inspects `dir/.git`. Returns `Some((git_dir, kind))` if `dir` is a valid Git repository root
/// (requires `HEAD` to exist inside the resolved git directory, matching Git/gix rules so
/// leftover/incomplete `.git` directories without `HEAD` are never misidentified as repos).
pub fn parse_git_pointer(dir: &Path) -> Option<(PathBuf, RepoKind)> {
    let dot_git = dir.join(".git");
    let meta = fs::symlink_metadata(&dot_git).ok()?;

    if meta.is_dir() {
        let canonical = fs::canonicalize(&dot_git).unwrap_or(dot_git);
        if !canonical.join("HEAD").is_file() {
            return None;
        }
        return Some((canonical, RepoKind::Normal));
    }

    if meta.is_file() {
        let raw = fs::read_to_string(&dot_git).ok()?;
        let first_line = raw.lines().next()?.trim();
        let target_str = first_line.strip_prefix("gitdir:")?.trim();
        if target_str.is_empty() {
            return None;
        }
        let target_path = PathBuf::from(target_str);
        let resolved = if target_path.is_absolute() {
            target_path
        } else {
            dir.join(target_path)
        };
        let canonical = fs::canonicalize(&resolved).unwrap_or(resolved);
        if !canonical.join("HEAD").is_file() {
            return None;
        }
        let normalized = canonical.to_string_lossy().replace('\\', "/");
        let kind = if normalized.contains("/worktrees/") {
            RepoKind::Worktree
        } else {
            RepoKind::Submodule
        };
        return Some((canonical, kind));
    }

    None
}

/// Runs bounded BFS discovery across all resolved workspace roots.
///
/// Always skips `.git` directories to avoid discovering internal metadata trees;
/// all other exclusions are governed strictly by `exclude_dirs` so users can
/// remove default exclusion patterns in configuration.
pub fn discover_workspace_repos(
    roots: &[ResolvedRoot],
    max_depth: usize,
    max_dirs: usize,
    follow_symlinks: bool,
    exclude_dirs: &[String],
) -> WorkspaceDiscovery {
    let skip_set: HashSet<&str> = exclude_dirs.iter().map(String::as_str).collect();

    let mut seen_repo_roots: BTreeSet<PathBuf> = BTreeSet::new();
    let mut seen_visited_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let mut repos: Vec<DiscoveredRepo> = Vec::new();
    let mut root_repo_id: Option<RepoId> = None;
    let mut visited_dirs: usize = 0;
    let mut truncated = false;

    for (root_idx, root) in roots.iter().enumerate() {
        let Ok(canonical_root) = fs::canonicalize(&root.path) else {
            continue;
        };
        if !canonical_root.is_dir() {
            continue;
        }

        let mut enclosing_root_repo: Option<RepoId> = None;
        if let Some((git_dir, kind)) = parse_git_pointer(&canonical_root) {
            if seen_repo_roots.insert(canonical_root.clone()) {
                let id = RepoId::from_canonical_path(&canonical_root);
                let name = if !root.display_name.is_empty() {
                    root.display_name.clone()
                } else {
                    canonical_root
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| canonical_root.to_string_lossy().into_owned())
                };
                if root_idx == 0 {
                    root_repo_id = Some(id.clone());
                }
                enclosing_root_repo = Some(id.clone());
                repos.push(DiscoveredRepo {
                    id,
                    name,
                    root_path: canonical_root.clone(),
                    git_dir,
                    kind,
                    parent_repo: None,
                });
            }
        }

        if max_depth == 0 || max_dirs == 0 {
            continue;
        }

        let mut queue: VecDeque<(PathBuf, usize, Option<RepoId>)> = VecDeque::new();
        seen_visited_dirs.insert(canonical_root.clone());
        queue.push_back((canonical_root.clone(), 0, enclosing_root_repo));

        while let Some((dir, depth, enclosing_repo)) = queue.pop_front() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };

            let mut children: Vec<(PathBuf, String)> = Vec::new();
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                let is_dir = if ft.is_dir() {
                    true
                } else if ft.is_symlink() && follow_symlinks {
                    entry.path().is_dir()
                } else {
                    false
                };
                if !is_dir {
                    continue;
                }

                let name_os = entry.file_name();
                let name = name_os.to_string_lossy();
                if should_skip_dir(&name, &skip_set) {
                    continue;
                }
                children.push((entry.path(), name.into_owned()));
            }
            children.sort_by(|a, b| a.0.cmp(&b.0));

            for (path, name) in children {
                visited_dirs += 1;
                if visited_dirs > max_dirs {
                    truncated = true;
                    break;
                }

                let canonical = if follow_symlinks {
                    match fs::canonicalize(&path) {
                        Ok(c) => c,
                        Err(_) => continue,
                    }
                } else {
                    path.clone()
                };

                if !seen_visited_dirs.insert(canonical.clone()) {
                    continue;
                }

                let next_depth = depth + 1;
                let mut next_enclosing = enclosing_repo.clone();

                if let Some((git_dir, kind)) = parse_git_pointer(&canonical) {
                    let canonical_repo = fs::canonicalize(&canonical).unwrap_or(canonical.clone());
                    if seen_repo_roots.insert(canonical_repo.clone()) {
                        let id = RepoId::from_canonical_path(&canonical_repo);
                        let rel = canonical_repo
                            .strip_prefix(&canonical_root)
                            .unwrap_or(&canonical_repo)
                            .to_string_lossy()
                            .replace('\\', "/");
                        let display_name = if enclosing_repo.is_some() {
                            let root_name = canonical_root
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            if root_name.is_empty() {
                                rel.clone()
                            } else {
                                format!("{root_name}/{rel}")
                            }
                        } else if rel.contains('/') {
                            rel.clone()
                        } else {
                            name.clone()
                        };
                        repos.push(DiscoveredRepo {
                            id: id.clone(),
                            name: display_name,
                            root_path: canonical_repo,
                            git_dir,
                            kind,
                            parent_repo: enclosing_repo.clone(),
                        });
                        next_enclosing = Some(id);
                    }
                }

                if next_depth < max_depth {
                    queue.push_back((canonical, next_depth, next_enclosing));
                }
            }

            if truncated {
                break;
            }
        }

        if truncated {
            break;
        }
    }

    // Sort: root repo first (if any), then alphabetically by name
    let root_id_clone = root_repo_id.clone();
    repos.sort_by(|a, b| {
        let a_is_root = root_id_clone.as_ref() == Some(&a.id);
        let b_is_root = root_id_clone.as_ref() == Some(&b.id);
        b_is_root
            .cmp(&a_is_root)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    WorkspaceDiscovery {
        root_repo_id,
        repos,
        truncated,
    }
}

/// Convenience helper using `DiscoveryConfig`.
pub fn discover_with_config(
    roots: &[ResolvedRoot],
    config: &DiscoveryConfig,
    workspace_max_depth: Option<usize>,
    workspace_excludes: &[String],
) -> WorkspaceDiscovery {
    let mut merged = config.exclude_dirs.clone();
    merged.extend(workspace_excludes.iter().cloned());
    discover_workspace_repos(
        roots,
        workspace_max_depth.unwrap_or(config.max_depth),
        config.max_dirs,
        config.follow_symlinks,
        &merged,
    )
}

fn should_skip_dir(name: &str, skip_set: &HashSet<&str>) -> bool {
    name == ".git" || skip_set.contains(name)
}

/// Pure in-memory longest-prefix repository resolution assuming `path` is already canonical
/// (or matched lexically without filesystem access). Safe to call on UI render hot paths.
pub fn resolve_repo_for_canonical_path(repos: &[DiscoveredRepo], path: &Path) -> Option<RepoId> {
    repos
        .iter()
        .filter(|repo| path == repo.root_path || path.starts_with(&repo.root_path))
        .max_by_key(|repo| repo.root_path.components().count())
        .map(|repo| repo.id.clone())
}

/// Resolves the innermost Git repository enclosing `path` using longest path prefix matching.
/// Canonicalizes `path` on disk before matching; returns `None` for non-Git shared workspace files.
pub fn resolve_repo_for_path(repos: &[DiscoveredRepo], path: &Path) -> Option<RepoId> {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    resolve_repo_for_canonical_path(repos, &canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn make_git_dir(path: &Path) {
        fs::create_dir_all(path.join(".git")).unwrap();
        fs::write(path.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    fn make_git_file(path: &Path, gitdir: &Path) {
        fs::create_dir_all(path).unwrap();
        fs::create_dir_all(gitdir).unwrap();
        fs::write(gitdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(path.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    }

    #[test]
    fn nested_repo_discovery_and_longest_prefix() {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();

        // Case 1: lib/.git + nested lib/proxy/.git
        let lib_dir = base.join("lib");
        let proxy_dir = lib_dir.join("proxy");
        make_git_dir(&lib_dir);
        make_git_dir(&proxy_dir);
        fs::write(lib_dir.join("DEBIAN.md"), "# Debian").unwrap();
        fs::write(proxy_dir.join("VPS.md"), "# VPS").unwrap();

        let lib_roots = vec![ResolvedRoot {
            path: lib_dir.clone(),
            display_name: "lib".into(),
        }];
        let disc_lib = discover_workspace_repos(&lib_roots, 4, 4000, false, &[]);
        assert!(!disc_lib.truncated);
        assert_eq!(disc_lib.repos.len(), 2);
        let lib_repo = disc_lib.repo_by_root(&lib_dir).unwrap();
        let proxy_repo = disc_lib.repo_by_root(&proxy_dir).unwrap();
        assert_eq!(disc_lib.root_repo_id.as_ref(), Some(&lib_repo.id));
        assert_eq!(lib_repo.parent_repo, None);
        assert_eq!(proxy_repo.parent_repo.as_ref(), Some(&lib_repo.id));
        assert_eq!(proxy_repo.name, "lib/proxy");

        // Longest prefix resolution (both canonicalizing and zero-I/O pure in-memory)
        assert_eq!(
            resolve_repo_for_path(&disc_lib.repos, &proxy_dir.join("VPS.md")),
            Some(proxy_repo.id.clone())
        );
        assert_eq!(
            resolve_repo_for_canonical_path(&disc_lib.repos, &proxy_dir.join("VPS.md")),
            Some(proxy_repo.id.clone())
        );
        assert_eq!(
            resolve_repo_for_path(&disc_lib.repos, &lib_dir.join("DEBIAN.md")),
            Some(lib_repo.id.clone())
        );
        assert_eq!(
            resolve_repo_for_canonical_path(&disc_lib.repos, &lib_dir.join("DEBIAN.md")),
            Some(lib_repo.id.clone())
        );

        // Case 2: fusion/{docs, a/.git, b/.git, node_modules/x/.git}
        let fusion = base.join("fusion");
        fs::create_dir_all(fusion.join("docs")).unwrap();
        fs::write(fusion.join("docs/arch.md"), "# Arch").unwrap();
        make_git_dir(&fusion.join("a"));
        make_git_dir(&fusion.join("b"));
        make_git_dir(&fusion.join("node_modules/x"));

        let fusion_roots = vec![ResolvedRoot {
            path: fusion.clone(),
            display_name: "fusion".into(),
        }];
        let default_excludes = DiscoveryConfig::default().exclude_dirs;
        let disc_fusion =
            discover_workspace_repos(&fusion_roots, 4, 4000, false, &default_excludes);
        assert_eq!(disc_fusion.root_repo_id, None);
        let names: Vec<&str> = disc_fusion.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b"]);
        assert_eq!(
            resolve_repo_for_path(&disc_fusion.repos, &fusion.join("docs/arch.md")),
            None
        );
        assert_eq!(
            resolve_repo_for_canonical_path(&disc_fusion.repos, &fusion.join("docs/arch.md")),
            None
        );
    }

    #[test]
    fn worktree_and_submodule_git_file_parsing() {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();

        let wt_gitdir = base.join("main/.git/worktrees/feature-x");
        let wt_dir = base.join("feature-x");
        make_git_file(&wt_dir, &wt_gitdir);
        let (parsed_wt, kind_wt) = parse_git_pointer(&wt_dir).unwrap();
        assert_eq!(parsed_wt, fs::canonicalize(&wt_gitdir).unwrap());
        assert_eq!(kind_wt, RepoKind::Worktree);

        let sub_gitdir = base.join("parent/.git/modules/sub");
        let sub_dir = base.join("parent/sub");
        make_git_file(&sub_dir, &sub_gitdir);
        let (parsed_sub, kind_sub) = parse_git_pointer(&sub_dir).unwrap();
        assert_eq!(parsed_sub, fs::canonicalize(&sub_gitdir).unwrap());
        assert_eq!(kind_sub, RepoKind::Submodule);

        // Relative gitdir pointer
        let rel_sub = base.join("rel-sub");
        fs::create_dir_all(&rel_sub).unwrap();
        fs::create_dir_all(base.join("git-store/modules/rel")).unwrap();
        fs::write(
            base.join("git-store/modules/rel/HEAD"),
            "ref: refs/heads/main\n",
        )
        .unwrap();
        fs::write(rel_sub.join(".git"), "gitdir: ../git-store/modules/rel\n").unwrap();
        let (parsed_rel, kind_rel) = parse_git_pointer(&rel_sub).unwrap();
        assert_eq!(
            parsed_rel,
            fs::canonicalize(base.join("git-store/modules/rel")).unwrap()
        );
        assert_eq!(kind_rel, RepoKind::Submodule);

        // Incomplete leftover .git directory without HEAD must NOT be mistaken for a repo
        let broken = base.join("broken-lib");
        fs::create_dir_all(broken.join(".git/logs")).unwrap();
        assert!(parse_git_pointer(&broken).is_none());
    }

    #[test]
    fn dot_prefixed_dirs_respect_skip_set_and_always_skip_dot_git() {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();

        let dotfiles = base.join(".dotfiles");
        let dotfiles_nvim = dotfiles.join("nvim");
        let custom_hidden = base.join(".custom-hidden");
        let vscode_nested = base.join(".vscode/plugin");
        let normal_repo = base.join("app");
        // Fake nested repo inside .git/modules/fake must still be skipped
        let fake_in_dot_git = normal_repo.join(".git/modules/fake");

        make_git_dir(&dotfiles);
        make_git_dir(&dotfiles_nvim);
        make_git_dir(&custom_hidden);
        make_git_dir(&vscode_nested);
        make_git_dir(&normal_repo);
        make_git_dir(&fake_in_dot_git);

        let roots = vec![ResolvedRoot {
            path: base.clone(),
            display_name: "ws".into(),
        }];

        // With default DiscoveryConfig excludes: .dotfiles, .dotfiles/nvim, .custom-hidden,
        // and app are found; .vscode (in default excludes) and .git internals are skipped.
        let default_excludes = DiscoveryConfig::default().exclude_dirs;
        let disc = discover_workspace_repos(&roots, 4, 4000, false, &default_excludes);
        let found_roots: HashSet<PathBuf> =
            disc.repos.iter().map(|r| r.root_path.clone()).collect();
        assert!(found_roots.contains(&dotfiles));
        assert!(found_roots.contains(&dotfiles_nvim));
        assert!(found_roots.contains(&custom_hidden));
        assert!(found_roots.contains(&normal_repo));
        assert!(!found_roots.contains(&vscode_nested));
        assert!(!found_roots.contains(&fake_in_dot_git));

        // With explicit exclude for ".custom-hidden", it is skipped while ".dotfiles" remains discovered
        let mut with_custom = default_excludes.clone();
        with_custom.push(".custom-hidden".into());
        let disc_excl = discover_workspace_repos(&roots, 4, 4000, false, &with_custom);
        let found_excl: HashSet<PathBuf> = disc_excl
            .repos
            .iter()
            .map(|r| r.root_path.clone())
            .collect();
        assert!(found_excl.contains(&dotfiles));
        assert!(found_excl.contains(&dotfiles_nvim));
        assert!(!found_excl.contains(&custom_hidden));

        // When user removes ".vscode" from excludes (or uses empty exclude_dirs),
        // ".vscode/plugin" IS discovered while ".git/modules/fake" is STILL skipped.
        let disc_no_excl = discover_workspace_repos(&roots, 4, 4000, false, &[]);
        let found_no_excl: HashSet<PathBuf> = disc_no_excl
            .repos
            .iter()
            .map(|r| r.root_path.clone())
            .collect();
        assert!(found_no_excl.contains(&vscode_nested));
        assert!(!found_no_excl.contains(&fake_in_dot_git));
    }

    #[test]
    fn removing_default_exclude_dirs_in_config_allows_repo_discovery() {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();

        let vendor_repo = base.join("vendor/my-pkg");
        let build_repo = base.join("build/tool-repo");
        make_git_dir(&vendor_repo);
        make_git_dir(&build_repo);

        let roots = vec![ResolvedRoot {
            path: base.clone(),
            display_name: "ws".into(),
        }];

        // Default config skips both "vendor" and "build"
        let mut cfg = DiscoveryConfig::default();
        let disc_default = discover_with_config(&roots, &cfg, None, &[]);
        assert!(disc_default.repo_by_root(&vendor_repo).is_none());
        assert!(disc_default.repo_by_root(&build_repo).is_none());

        // Removing "vendor" from config lets "vendor/my-pkg" be discovered while "build" stays skipped
        cfg.exclude_dirs.retain(|d| d != "vendor");
        let disc_unexcluded = discover_with_config(&roots, &cfg, None, &[]);
        assert!(disc_unexcluded.repo_by_root(&vendor_repo).is_some());
        assert!(disc_unexcluded.repo_by_root(&build_repo).is_none());
    }
}
