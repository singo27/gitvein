//! Virtualized pure file tree sidebar with inline Git repository pills,
//! asynchronous directory expansion (zero UI-thread I/O), localized UI strings,
//! and SDD-08 §3.2 right-click context menus with non-destructive row highlighting.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;

use gitvein_config::ResolvedRoot;
use gitvein_workspace::{
    FileTreeNode, RepoId, resolve_repo_for_path,
    tree::{flatten_visible_nodes, load_children},
};
use gpui::{
    App, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Point, StatefulInteractiveElement as _, Styled,
    Window, div, prelude::FluentBuilder as _, px, rems, rgb, uniform_list,
};
use gpui_component::menu::PopupMenuItem;

use crate::context_menu::ContextTarget;
use crate::i18n::{UiLocale, fmt_shortcut, strings};
use crate::settings::SettingsSection;
use crate::theme::GitVeinColors;

use super::WorkbenchWindow;

#[derive(Debug, Clone)]
pub(super) struct FlatTreeRow {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
    pub repo_root: Option<RepoId>,
    pub is_truncation_placeholder: bool,
    pub expanded: bool,
}

pub(super) fn flatten_tree_rows(tree: &[FileTreeNode]) -> Vec<FlatTreeRow> {
    flatten_visible_nodes(tree)
        .into_iter()
        .map(|n| FlatTreeRow {
            path: n.path.clone(),
            name: n.name.clone(),
            is_dir: n.is_dir,
            depth: n.depth,
            repo_root: n.repo_root.clone(),
            is_truncation_placeholder: n.is_truncation_placeholder,
            expanded: n.expanded,
        })
        .collect()
}

/// Checks in-memory if `target_path` is already loaded; if so toggles its `expanded` flag
/// immediately without touching disk. Otherwise returns `Some(depth)` so the caller can load
/// its children asynchronously on `cx.background_executor()`.
pub(super) fn try_toggle_loaded_dir(nodes: &mut [FileTreeNode], target_path: &Path) -> Option<usize> {
    for node in nodes.iter_mut() {
        if !node.is_dir {
            continue;
        }
        if node.path == target_path {
            if node.children_loaded {
                node.expanded = !node.expanded;
                return None;
            }
            return Some(node.depth);
        }
        if node.expanded {
            if let Some(depth) = try_toggle_loaded_dir(&mut node.children, target_path) {
                return Some(depth);
            }
        }
    }
    None
}

/// Applies asynchronously loaded children to `target_path`, marks it loaded and expanded,
/// and returns `true` if the node was found.
pub(super) fn apply_loaded_dir_children(
    nodes: &mut [FileTreeNode],
    target_path: &Path,
    children: &mut Option<Vec<FileTreeNode>>,
) -> bool {
    for node in nodes.iter_mut() {
        if !node.is_dir {
            continue;
        }
        if node.path == target_path {
            if let Some(loaded) = children.take() {
                node.children = loaded;
                node.children_loaded = true;
                node.expanded = true;
                return true;
            }
            return false;
        }
        if node.expanded && apply_loaded_dir_children(&mut node.children, target_path, children) {
            return true;
        }
    }
    false
}

/// Merges a refreshed file tree (computed off the UI thread) with the live tree's current
/// `expanded` / `children_loaded` state so concurrent user directory toggles are preserved.
pub(super) fn merge_refreshed_tree_preserving_live_state(
    live: &[FileTreeNode],
    refreshed: &mut [FileTreeNode],
) {
    let live_map: HashMap<&Path, &FileTreeNode> = live
        .iter()
        .filter(|n| n.is_dir)
        .map(|n| (n.path.as_path(), n))
        .collect();
    for node in refreshed.iter_mut() {
        if !node.is_dir {
            continue;
        }
        if let Some(live_node) = live_map.get(node.path.as_path()) {
            node.expanded = live_node.expanded;
            if live_node.children_loaded && !node.children_loaded {
                node.children_loaded = true;
                node.children = live_node.children.clone();
            } else if live_node.children_loaded && node.children_loaded {
                merge_refreshed_tree_preserving_live_state(&live_node.children, &mut node.children);
            }
        }
    }
}

/// Collapses `target_path` and every descendant directory inside it.
pub(super) fn collapse_subtree_at(nodes: &mut [FileTreeNode], target_path: &Path) -> bool {
    for node in nodes.iter_mut() {
        if !node.is_dir {
            continue;
        }
        if node.path == target_path {
            collapse_node_recursive(node);
            return true;
        }
        if collapse_subtree_at(&mut node.children, target_path) {
            return true;
        }
    }
    false
}

fn collapse_node_recursive(node: &mut FileTreeNode) {
    if node.is_dir {
        node.expanded = false;
        for child in &mut node.children {
            collapse_node_recursive(child);
        }
    }
}

/// Collapses all directories in `nodes`.
pub(super) fn collapse_all_dirs(nodes: &mut [FileTreeNode]) {
    for node in nodes.iter_mut() {
        collapse_node_recursive(node);
    }
}

/// Marks `target_path` (and every ancestor dir on the way to it) as expanded in-memory.
pub(super) fn expand_dir_path_in_tree(nodes: &mut [FileTreeNode], target_path: &Path) -> bool {
    for node in nodes.iter_mut() {
        if !node.is_dir {
            continue;
        }
        if node.path == target_path {
            node.expanded = true;
            return true;
        }
        if target_path.starts_with(&node.path)
            && expand_dir_path_in_tree(&mut node.children, target_path)
        {
            node.expanded = true;
            return true;
        }
    }
    false
}

/// Finds the deepest workspace root owning `path` (pure in-memory prefix match).
pub(super) fn find_owning_root(roots: &[ResolvedRoot], path: &Path) -> Option<PathBuf> {
    roots
        .iter()
        .filter(|r| path.starts_with(&r.path))
        .max_by_key(|r| r.path.components().count())
        .or_else(|| roots.first())
        .map(|r| r.path.clone())
}

/// Returns `true` when `path` is one of the workspace roots.
pub(super) fn is_workspace_root_path(roots: &[ResolvedRoot], path: &Path) -> bool {
    roots.iter().any(|r| r.path == path)
}

/// Returns `true` when `path` is `.git` (case-insensitive) or lies inside `.git` relative to `root`.
pub(super) fn is_git_protected_entry(root: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components().any(|comp| {
        matches!(
            comp,
            Component::Normal(seg) if seg.to_string_lossy().eq_ignore_ascii_case(".git")
        )
    })
}

/// Returns a forward-slash relative path for `path` within `root`, falling back to `path`.
pub(super) fn relative_path_slash(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().replace('\\', "/"))
}

/// Returns `true` if `path` has a Markdown extension (`.md` / `.markdown`).
pub(super) fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

impl WorkbenchWindow {
    pub(super) fn toggle_file_tree_dir(
        &mut self,
        dir_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let needs_load_depth = if let Some(rt) = self.active_runtime_mut() {
            match try_toggle_loaded_dir(&mut rt.file_tree, &dir_path) {
                None => {
                    rt.rebuild_visible_rows();
                    cx.notify();
                    return;
                }
                Some(depth) => depth,
            }
        } else {
            return;
        };

        let Some(rt) = self.active_runtime() else {
            return;
        };
        let ws_id = self.active_workspace_id.clone();
        let gen = self.workspace_gen.load(Ordering::Relaxed);
        let gen_counter = std::sync::Arc::clone(&self.workspace_gen);
        let repo_map: HashMap<PathBuf, RepoId> = rt
            .discovery
            .repos
            .iter()
            .map(|r| (r.root_path.clone(), r.id.clone()))
            .collect();
        let excl: HashSet<String> = rt.exclude_dirs.iter().cloned().collect();
        let dir_for_bg = dir_path.clone();

        cx.spawn_in(window, async move |this, cx| {
            let children = cx
                .background_executor()
                .spawn(async move {
                    load_children(&dir_for_bg, needs_load_depth + 1, &repo_map, &excl)
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update(cx, |wb, cx| {
                if wb.active_workspace_id != ws_id {
                    return;
                }
                if let Some(rt) = wb.runtimes.get_mut(&ws_id) {
                    let mut loaded = Some(children);
                    if apply_loaded_dir_children(&mut rt.file_tree, &dir_path, &mut loaded) {
                        rt.rebuild_visible_rows();
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn collapse_file_tree_subtree(&mut self, dir_path: &Path, cx: &mut Context<Self>) {
        if let Some(rt) = self.active_runtime_mut() {
            if collapse_subtree_at(&mut rt.file_tree, dir_path) {
                rt.rebuild_visible_rows();
                cx.notify();
            }
        }
    }

    pub(super) fn collapse_all_file_tree_dirs(&mut self, cx: &mut Context<Self>) {
        if let Some(rt) = self.active_runtime_mut() {
            collapse_all_dirs(&mut rt.file_tree);
            rt.rebuild_visible_rows();
            cx.notify();
        }
    }

    pub(super) fn open_file_tree_file_menu(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = strings(self.appearance.locale).context_menu;
        let is_md = is_markdown_path(&path);
        let is_git_protected = is_git_protected_entry(&root, &path);
        let rel_path = relative_path_slash(&root, &path);
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_path.clone());
        let parent_dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root.clone());

        let (repo_id, repo_rel_path) = self
            .active_runtime()
            .and_then(|rt| {
                let rid = resolve_repo_for_path(&rt.discovery.repos, &path)?;
                let repo = rt.discovery.repo_by_id(&rid)?;
                let repo_rel = relative_path_slash(&repo.root_path, &path);
                Some((Some(rid), Some(repo_rel)))
            })
            .unwrap_or((None, None));

        let target = ContextTarget::FileTreeFile {
            root,
            path: path.clone(),
            repo_id: repo_id.clone(),
        };
        let wb = cx.entity().clone();

        self.open_context_menu(
            position,
            target,
            move |mut menu, _, _| {
                // 1. Open / Open in Other Split
                let p_open = path.clone();
                let wb_open = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.open).on_click(move |_, window, cx| {
                    let p = p_open.clone();
                    wb_open.update(cx, |this, cx| {
                        this.open_document(p, false, false, None, window, cx);
                    });
                }));

                let p_split = path.clone();
                let wb_split = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.open_in_split).on_click(move |_, window, cx| {
                        let p = p_split.clone();
                        wb_split.update(cx, |this, cx| {
                            this.open_document(p, true, false, None, window, cx);
                        });
                    }),
                );

                // 2. Markdown preview / source
                if is_md {
                    let p_prev = path.clone();
                    let wb_prev = wb.clone();
                    menu = menu.item(
                        PopupMenuItem::new(s.open_markdown_preview).on_click(
                            move |_, window, cx| {
                                let p = p_prev.clone();
                                wb_prev.update(cx, |this, cx| {
                                    this.open_document_markdown_mode(p, false, window, cx);
                                });
                            },
                        ),
                    );

                    let p_src = path.clone();
                    let wb_src = wb.clone();
                    menu = menu.item(
                        PopupMenuItem::new(s.open_markdown_source).on_click(
                            move |_, window, cx| {
                                let p = p_src.clone();
                                wb_src.update(cx, |this, cx| {
                                    this.open_document_markdown_mode(p, true, window, cx);
                                });
                            },
                        ),
                    );
                }

                // 3. View File Git History (if in Git repo)
                if let (Some(rid), Some(rrel)) = (repo_id.clone(), repo_rel_path.clone()) {
                    let wb_hist = wb.clone();
                    menu = menu.item(
                        PopupMenuItem::new(s.view_file_git_history).on_click(
                            move |_, window, cx| {
                                let rid_c = rid.clone();
                                let rel_c = rrel.clone();
                                wb_hist.update(cx, |this, cx| {
                                    this.open_file_git_history(rid_c, rel_c, window, cx);
                                });
                            },
                        ),
                    );
                }

                menu = menu.separator();

                // 5. New File / New Folder in parent dir
                let pd_file = parent_dir.clone();
                let wb_nf = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.new_file_in_dir)
                        .disabled(is_git_protected)
                        .on_click(move |_, window, cx| {
                            let dir = pd_file.clone();
                            wb_nf.update(cx, |this, cx| {
                                this.open_new_file_dialog(dir, window, cx);
                            });
                        }),
                );

                let pd_dir = parent_dir;
                let wb_nd = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.new_folder_in_dir)
                        .disabled(is_git_protected)
                        .on_click(move |_, window, cx| {
                            let dir = pd_dir.clone();
                            wb_nd.update(cx, |this, cx| {
                                this.open_new_folder_dialog(dir, window, cx);
                            });
                        }),
                );

                // 6. Rename...
                let p_ren = path.clone();
                let wb_ren = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.rename)
                        .disabled(is_git_protected)
                        .on_click(move |_, window, cx| {
                            let p = p_ren.clone();
                            wb_ren.update(cx, |this, cx| {
                                this.open_rename_dialog(p, window, cx);
                            });
                        }),
                );

                // 7. Delete... (danger)
                let p_del = path.clone();
                let wb_del = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.delete)
                        .danger()
                        .disabled(is_git_protected)
                        .on_click(move |_, window, cx| {
                            let p = p_del.clone();
                            wb_del.update(cx, |this, cx| {
                                this.open_delete_dialog(p, window, cx);
                            });
                        }),
                );

                menu = menu.separator();

                // 9. Copy Relative Path / Absolute Path / File Name
                let rel_copy = rel_path;
                let wb_rel = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.copy_relative_path).on_click(
                    move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(rel_copy.clone()));
                        wb_rel.update(cx, |this, cx| {
                            this.show_toast(s.toast_copied_path, window, cx);
                        });
                    },
                ));

                let abs_copy = path.display().to_string();
                let wb_abs = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.copy_absolute_path).on_click(
                    move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                        wb_abs.update(cx, |this, cx| {
                            this.show_toast(s.toast_copied_path, window, cx);
                        });
                    },
                ));

                let name_copy = file_name;
                let wb_name = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.copy_file_name).on_click(
                    move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(name_copy.clone()));
                        wb_name.update(cx, |this, cx| {
                            this.show_toast(s.toast_copied, window, cx);
                        });
                    },
                ));

                menu = menu.separator();

                // 11. Reveal in System / Open with System
                let p_rev = path.clone();
                menu = menu.item(PopupMenuItem::new(s.reveal_in_file_manager).on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&p_rev);
                    },
                ));

                let p_sys = path;
                menu = menu.item(PopupMenuItem::new(s.open_with_system).on_click(
                    move |_, _, cx| {
                        cx.open_with_system(&p_sys);
                    },
                ));

                menu
            },
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_file_tree_dir_menu(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        is_root: bool,
        expanded: bool,
        repo_root: Option<RepoId>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_root {
            let target = ContextTarget::FileTreeDir {
                root: root.clone(),
                path: path.clone(),
                is_root: true,
                repo_id: repo_root.clone(),
            };
            self.open_file_tree_root_menu(Some(path), repo_root, target, position, window, cx);
            return;
        }

        let s = strings(self.appearance.locale).context_menu;
        let is_git_protected = is_git_protected_entry(&root, &path);
        let rel_path = relative_path_slash(&root, &path);
        let target = ContextTarget::FileTreeDir {
            root,
            path: path.clone(),
            is_root: false,
            repo_id: repo_root.clone(),
        };
        let wb = cx.entity().clone();

        self.open_context_menu(
            position,
            target,
            move |mut menu, _, _| {
                // 1. Expand / Collapse / Collapse Subtree
                let toggle_label = if expanded { s.collapse } else { s.expand };
                let p_tog = path.clone();
                let wb_tog = wb.clone();
                menu = menu.item(PopupMenuItem::new(toggle_label).on_click(
                    move |_, window, cx| {
                        let p = p_tog.clone();
                        wb_tog.update(cx, |this, cx| {
                            this.toggle_file_tree_dir(p, window, cx);
                        });
                    },
                ));

                let p_sub = path.clone();
                let wb_sub = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.collapse_subtree)
                        .disabled(!expanded)
                        .on_click(move |_, _, cx| {
                            let p = p_sub.clone();
                            wb_sub.update(cx, |this, cx| {
                                this.collapse_file_tree_subtree(&p, cx);
                            });
                        }),
                );

                // 2. Search in This Directory
                let search_glob = format!("{}/", rel_path.trim_end_matches('/'));
                let wb_search = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.search_in_directory).on_click(
                    move |_, window, cx| {
                        let glob = search_glob.clone();
                        wb_search.update(cx, |this, cx| {
                            this.open_content_search_in_dir(glob, window, cx);
                        });
                    },
                ));

                // 3. Git repo actions (if repo root)
                if let Some(rid) = repo_root.clone() {
                    let rid_open = rid.clone();
                    let wb_graph = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.open_git_graph).on_click(
                        move |_, window, cx| {
                            let r = rid_open.clone();
                            wb_graph.update(cx, |this, cx| {
                                this.open_repo_graph(r, false, window, cx);
                            });
                        },
                    ));

                    let wb_ref = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.refresh_repo_status).on_click(
                        move |_, window, cx| {
                            let r = rid.clone();
                            wb_ref.update(cx, |this, cx| {
                                this.refresh_repo_summaries(vec![r], true, window, cx);
                            });
                        },
                    ));
                }

                menu = menu.separator();

                // 5. New File / New Folder
                let p_nf = path.clone();
                let wb_nf = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.new_file)
                        .disabled(is_git_protected)
                        .on_click(move |_, window, cx| {
                            let p = p_nf.clone();
                            wb_nf.update(cx, |this, cx| {
                                this.open_new_file_dialog(p, window, cx);
                            });
                        }),
                );

                let p_nd = path.clone();
                let wb_nd = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.new_folder)
                        .disabled(is_git_protected)
                        .on_click(move |_, window, cx| {
                            let p = p_nd.clone();
                            wb_nd.update(cx, |this, cx| {
                                this.open_new_folder_dialog(p, window, cx);
                            });
                        }),
                );

                // 6. Rename... (disabled for .git)
                let p_ren = path.clone();
                let wb_ren = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.rename)
                        .disabled(is_git_protected)
                        .on_click(move |_, window, cx| {
                            let p = p_ren.clone();
                            wb_ren.update(cx, |this, cx| {
                                this.open_rename_dialog(p, window, cx);
                            });
                        }),
                );

                // 7. Delete... (danger, disabled for .git)
                let p_del = path.clone();
                let wb_del = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.delete)
                        .danger()
                        .disabled(is_git_protected)
                        .on_click(move |_, window, cx| {
                            let p = p_del.clone();
                            wb_del.update(cx, |this, cx| {
                                this.open_delete_dialog(p, window, cx);
                            });
                        }),
                );

                menu = menu.separator();

                // 9. Copy Relative / Absolute Path
                let rel_copy = rel_path;
                let wb_rel = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.copy_relative_path).on_click(
                    move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(rel_copy.clone()));
                        wb_rel.update(cx, |this, cx| {
                            this.show_toast(s.toast_copied_path, window, cx);
                        });
                    },
                ));

                let abs_copy = path.display().to_string();
                let wb_abs = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.copy_absolute_path).on_click(
                    move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                        wb_abs.update(cx, |this, cx| {
                            this.show_toast(s.toast_copied_path, window, cx);
                        });
                    },
                ));

                // 10. Reveal in System
                let p_rev = path;
                menu = menu.item(PopupMenuItem::new(s.reveal_in_file_manager).on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&p_rev);
                    },
                ));

                menu
            },
            window,
            cx,
        );
    }

    pub(super) fn open_file_tree_root_menu(
        &mut self,
        root: Option<PathBuf>,
        root_repo_id: Option<RepoId>,
        target: ContextTarget,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = strings(self.appearance.locale).context_menu;
        let locale = self.appearance.locale;
        let active_ws_id = self.active_workspace_id.clone();
        let wb = cx.entity().clone();

        self.open_context_menu(
            position,
            target,
            move |mut menu, _, _| {
                if let Some(root_path) = root.clone() {
                    // 1. New File / New Folder in root
                    let r_nf = root_path.clone();
                    let wb_nf = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.new_file).on_click(
                        move |_, window, cx| {
                            let p = r_nf.clone();
                            wb_nf.update(cx, |this, cx| {
                                this.open_new_file_dialog(p, window, cx);
                            });
                        },
                    ));

                    let r_nd = root_path.clone();
                    let wb_nd = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.new_folder).on_click(
                        move |_, window, cx| {
                            let p = r_nd.clone();
                            wb_nd.update(cx, |this, cx| {
                                this.open_new_folder_dialog(p, window, cx);
                            });
                        },
                    ));

                    // 2. Search in Root
                    let wb_search = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.search_in_root).on_click(
                        move |_, window, cx| {
                            wb_search.update(cx, |this, cx| {
                                this.open_content_search_in_dir(String::new(), window, cx);
                            });
                        },
                    ));

                    // 3. Open Git Graph (if root is a Git repo)
                    if let Some(rid) = root_repo_id.clone() {
                        let wb_graph = wb.clone();
                        menu = menu.item(PopupMenuItem::new(s.open_git_graph).on_click(
                            move |_, window, cx| {
                                let r = rid.clone();
                                wb_graph.update(cx, |this, cx| {
                                    this.open_repo_graph(r, false, window, cx);
                                });
                            },
                        ));
                    }

                    menu = menu.separator();
                }

                // 5. Refresh File Tree / Collapse All
                let wb_ref = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.refresh_file_tree)
                        .disabled(active_ws_id.is_empty())
                        .on_click(move |_, window, cx| {
                            wb_ref.update(cx, |this, cx| {
                                let id = this.active_workspace_id.clone();
                                if !id.is_empty() {
                                    this.load_workspace(id, false, window, cx);
                                    let msg = match locale {
                                        UiLocale::ZhCn => "已重新扫描工作区与 Git 状态",
                                        UiLocale::EnUs => {
                                            "Rescanned workspace files & Git status"
                                        }
                                    };
                                    this.show_toast(msg, window, cx);
                                }
                            });
                        }),
                );

                let wb_col = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.collapse_all_folders).on_click(
                    move |_, _, cx| {
                        wb_col.update(cx, |this, cx| {
                            this.collapse_all_file_tree_dirs(cx);
                        });
                    },
                ));

                if let Some(root_path) = root {
                    // 6. Copy Root Path / Reveal in System
                    let abs_copy = root_path.display().to_string();
                    let wb_copy = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.copy_root_path).on_click(
                        move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                            wb_copy.update(cx, |this, cx| {
                                this.show_toast(s.toast_copied_path, window, cx);
                            });
                        },
                    ));

                    let rev_path = root_path;
                    menu = menu.item(PopupMenuItem::new(s.reveal_in_file_manager).on_click(
                        move |_, _, cx| {
                            cx.reveal_path(&rev_path);
                        },
                    ));
                }

                menu = menu.separator();

                // 7. Edit Workspace Settings
                let wb_settings = wb;
                let ws_for_settings = active_ws_id;
                menu = menu.item(PopupMenuItem::new(s.edit_workspace_settings).on_click(
                    move |_, window, cx| {
                        let id = ws_for_settings.clone();
                        wb_settings.update(cx, |this, cx| {
                            if id.is_empty() {
                                this.open_settings(SettingsSection::Workspaces, window, cx);
                            } else {
                                this.open_settings_for_workspace(id, window, cx);
                            }
                        });
                    },
                ));

                menu
            },
            window,
            cx,
        );
    }

    fn render_repo_pill(
        &self,
        id_prefix: &'static str,
        split_prefix: &'static str,
        idx: usize,
        repo_id: &RepoId,
        entity: Entity<WorkbenchWindow>,
        cx: &App,
    ) -> impl IntoElement {
        let c = self.colors;
        let summary = self
            .active_runtime()
            .and_then(|rt| rt.repo_summaries.get(repo_id));
        let branch = summary
            .map(|s| s.head_label.clone())
            .unwrap_or_else(|| "git".to_string());
        let dirty = summary.map_or(0, |s| s.dirty_count);
        let active = self.dock.is_repo_graph_visible(repo_id, cx);
        let rid_toggle = repo_id.clone();
        let rid_split = repo_id.clone();
        let ent_toggle = entity.clone();
        let ent_split = entity;
        let pill_h = px(self.appearance.scale(20.0));
        let branch_max_w = px(self.appearance.scale(66.0));

        div()
            .ml_auto()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .child(
                div()
                    .id((id_prefix, idx))
                    .h(pill_h)
                    .px_1p5()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(if active {
                        GitVeinColors::with_alpha(c.primary, 0.72)
                    } else {
                        rgb(c.border).into()
                    })
                    .bg(if active {
                        GitVeinColors::with_alpha(c.primary, 0.22)
                    } else {
                        rgb(c.card).into()
                    })
                    .text_color(if active {
                        rgb(c.foreground)
                    } else {
                        rgb(c.muted_foreground)
                    })
                    .hover(move |s| s.border_color(rgb(c.primary)).text_color(rgb(c.foreground)))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        let rid = rid_toggle.clone();
                        ent_toggle.update(cx, |this, cx| {
                            this.toggle_repo_graph(rid, window, cx);
                        });
                    })
                    .child("⎇")
                    .child(div().max_w(branch_max_w).truncate().child(branch))
                    .when(dirty > 0, |d| {
                        d.child(
                            div()
                                .text_color(rgb(c.warning))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(format!("~{dirty}")),
                        )
                    }),
            )
            .child(
                div()
                    .id((split_prefix, idx))
                    .h(pill_h)
                    .px_1()
                    .rounded(px(4.0))
                    .bg(rgb(c.background))
                    .border_1()
                    .border_color(rgb(c.border))
                    .text_color(rgb(c.muted_foreground))
                    .hover(move |s| s.border_color(rgb(c.primary)).text_color(rgb(c.foreground)))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        let rid = rid_split.clone();
                        ent_split.update(cx, |this, cx| {
                            this.open_repo_graph(rid, true, window, cx);
                        });
                    })
                    .child("◫"),
            )
    }

    pub(super) fn render_file_tree_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let primary_root = self
            .active_runtime()
            .and_then(|rt| rt.roots.first())
            .map(|r| r.path.clone());
        let ws_root_label = self
            .active_runtime()
            .and_then(|rt| rt.roots.first())
            .map(|r| format!("{}/", r.display_name))
            .or_else(|| self.active_ws_config().map(|w| w.name.clone()))
            .unwrap_or_else(|| s.sidebar.explorer.to_string());
        let root_repo_id = self
            .active_runtime()
            .and_then(|rt| rt.discovery.root_repo_id.clone());
        let repo_count = self
            .active_runtime()
            .map_or(0, |rt| rt.discovery.repos.len());
        let dirty_repos = self.active_runtime().map_or(0, |rt| {
            rt.repo_summaries
                .values()
                .filter(|sum| sum.dirty_count > 0)
                .count()
        });
        let excluded_count = self
            .active_runtime()
            .map_or(0, |rt| rt.exclude_dirs.len());
        let row_count = self
            .active_runtime()
            .map_or(0, |rt| rt.visible_rows.len());
        let wb_entity = cx.entity().clone();

        let header_root = primary_root.clone();
        let header_repo = root_repo_id.clone();
        let empty_root = primary_root.clone();
        let empty_repo = root_repo_id.clone();

        let footer_excluded = match locale {
            UiLocale::ZhCn => format!("已排除 {excluded_count} 类目录"),
            UiLocale::EnUs => format!("{excluded_count} excluded dirs"),
        };
        let footer_repos = match locale {
            UiLocale::ZhCn => {
                if dirty_repos > 0 {
                    format!("{repo_count} 仓 · {dirty_repos} 脏")
                } else {
                    format!("{repo_count} 仓")
                }
            }
            UiLocale::EnUs => {
                if dirty_repos > 0 {
                    format!("{repo_count} repos · {dirty_repos} dirty")
                } else {
                    format!("{repo_count} repos")
                }
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_xs()
            .child(
                // Tree Header (Workspace Root header right-click surface)
                div()
                    .id("file-tree-root-header")
                    .h(px(self.appearance.scale(36.0)))
                    .flex_shrink_0()
                    .px_2p5()
                    .bg(rgb(c.card))
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let target = match header_root.clone() {
                                Some(root) => ContextTarget::FileTreeDir {
                                    root: root.clone(),
                                    path: root,
                                    is_root: true,
                                    repo_id: header_repo.clone(),
                                },
                                None => ContextTarget::FileTreeEmpty { root: None },
                            };
                            this.open_file_tree_root_menu(
                                header_root.clone(),
                                header_repo.clone(),
                                target,
                                ev.position,
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .truncate()
                                    .child(ws_root_label),
                            )
                            .when(root_repo_id.is_none() && repo_count > 0, |d| {
                                d.child(
                                    div()
                                        .text_color(rgb(c.muted_foreground))
                                        .flex_shrink_0()
                                        .child(format!("({repo_count} git)")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .when_some(root_repo_id.as_ref(), |this, rid| {
                                this.child(self.render_repo_pill(
                                    "root-pill",
                                    "root-pill-split",
                                    0,
                                    rid,
                                    wb_entity.clone(),
                                    cx,
                                ))
                            })
                            .child(
                                div()
                                    .id("sidebar-open-search")
                                    .size(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |st| {
                                        st.bg(rgb(c.accent)).text_color(rgb(c.foreground))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_content_search(window, cx);
                                    }))
                                    .child("⌕"),
                            )
                            .child(
                                div()
                                    .id("sidebar-refresh-ws")
                                    .size(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |st| {
                                        st.bg(rgb(c.accent)).text_color(rgb(c.foreground))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let id = this.active_workspace_id.clone();
                                        if !id.is_empty() {
                                            this.load_workspace(id, false, window, cx);
                                            let msg = match this.appearance.locale {
                                                UiLocale::ZhCn => "已重新扫描工作区与 Git 状态",
                                                UiLocale::EnUs => {
                                                    "Rescanned workspace files & Git status"
                                                }
                                            };
                                            this.show_toast(msg, window, cx);
                                        }
                                    }))
                                    .child("↻"),
                            ),
                    ),
            )
            .child(if row_count == 0 {
                let no_rows_root = empty_root.clone();
                let no_rows_repo = empty_repo.clone();
                div()
                    .id("file-tree-empty-body")
                    .flex_1()
                    .p_4()
                    .text_color(rgb(c.muted_foreground))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let target = ContextTarget::FileTreeEmpty {
                                root: no_rows_root.clone(),
                            };
                            this.open_file_tree_root_menu(
                                no_rows_root.clone(),
                                no_rows_repo.clone(),
                                target,
                                ev.position,
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(s.sidebar.no_workspaces_hint)
                    .child(
                        div()
                            .id("empty-open-settings")
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(5.0))
                            .bg(rgb(c.primary))
                            .text_color(rgb(c.primary_foreground))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(SettingsSection::Workspaces, window, cx);
                            }))
                            .child(s.sidebar.open_settings_or_add),
                    )
                    .child(
                        div()
                            .id("empty-open-config")
                            .px_2()
                            .py_1()
                            .rounded(px(4.0))
                            .bg(rgb(c.card))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |st| st.text_color(rgb(c.foreground)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                let p = this.canonical_config_path.clone();
                                this.open_document(p, false, true, None, window, cx);
                            }))
                            .child(s.sidebar.edit_config_toml),
                    )
                    .into_any_element()
            } else {
                // Virtualized file tree body via `uniform_list`
                let ent_list = wb_entity.clone();
                div()
                    .id("file-tree-scroll-container")
                    .flex_1()
                    .min_h_0()
                    .px_1p5()
                    .py_1()
                    .flex()
                    .flex_col()
                    .on_scroll(cx.listener(|this, _, window, cx| {
                        this.dismiss_context_menu(window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let target = ContextTarget::FileTreeEmpty {
                                root: empty_root.clone(),
                            };
                            this.open_file_tree_root_menu(
                                empty_root.clone(),
                                empty_repo.clone(),
                                target,
                                ev.position,
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(
                        uniform_list("file-tree-list", row_count, move |range, _window, cx| {
                            let wb = ent_list.read(cx);
                            let c = wb.colors;
                            let locale = wb.appearance.locale;
                            let tree_row_h = wb.appearance.tree_row_height();
                            let indent_step = wb.appearance.scale(12.0);
                            let indent_base = wb.appearance.scale(6.0);
                            let chevron_w = wb.appearance.scale(12.0);
                            let file_pad = wb.appearance.scale(14.0);
                            let Some(rt) = wb.active_runtime() else {
                                return Vec::new();
                            };

                            range
                                .map(|idx| {
                                    let Some(node) = rt.visible_rows.get(idx) else {
                                        return div().h(px(tree_row_h)).into_any_element();
                                    };
                                    let indent = (node.depth as f32) * indent_step + indent_base;
                                    if node.is_truncation_placeholder {
                                        let quick_key = fmt_shortcut("P");
                                        let notice = match locale {
                                            UiLocale::ZhCn => {
                                                format!("目录包含过多文件，请按 {quick_key} 快速搜索")
                                            }
                                            UiLocale::EnUs => format!(
                                                "Too many files in directory — press {quick_key} to Quick Open"
                                            ),
                                        };
                                        return div()
                                            .h(px(tree_row_h))
                                            .pl(px(indent + chevron_w))
                                            .flex()
                                            .items_center()
                                            .text_color(rgb(c.warning))
                                            .child(notice)
                                            .into_any_element();
                                    }

                                    let owning_root = find_owning_root(&rt.roots, &node.path)
                                        .unwrap_or_else(|| node.path.clone());

                                    if node.is_dir {
                                        let dir_path = node.path.clone();
                                        let dir_path_ctx = node.path.clone();
                                        let is_root =
                                            is_workspace_root_path(&rt.roots, &node.path);
                                        let dir_expanded = node.expanded;
                                        let dir_repo = node.repo_root.clone();
                                        let ctx_target = ContextTarget::FileTreeDir {
                                            root: owning_root.clone(),
                                            path: node.path.clone(),
                                            is_root,
                                            repo_id: node.repo_root.clone(),
                                        };
                                        let is_ctx_target = wb.context_menu.is_target(&ctx_target);
                                        let repo_active = node
                                            .repo_root
                                            .as_ref()
                                            .is_some_and(|rid| wb.dock.is_repo_graph_visible(rid, cx));
                                        let ent_dir = ent_list.clone();
                                        let ent_ctx = ent_list.clone();
                                        div()
                                            .id(("tree-dir", idx))
                                            .h(px(tree_row_h))
                                            .w_full()
                                            .pl(px(indent))
                                            .pr_1p5()
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(if is_ctx_target {
                                                GitVeinColors::with_alpha(c.primary, 0.55)
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .text_size(rems(0.8125))
                                            .bg(if is_ctx_target {
                                                GitVeinColors::with_alpha(c.primary, 0.08)
                                            } else if repo_active {
                                                GitVeinColors::with_alpha(c.card, 0.8)
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .hover(move |st| {
                                                if !repo_active && !is_ctx_target {
                                                    st.bg(GitVeinColors::with_alpha(
                                                        c.foreground,
                                                        0.06,
                                                    ))
                                                } else {
                                                    st
                                                }
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                let p = dir_path.clone();
                                                ent_dir.update(cx, |this, cx| {
                                                    this.toggle_file_tree_dir(p, window, cx);
                                                });
                                            })
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                move |ev: &MouseDownEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    let root_c = owning_root.clone();
                                                    let path_c = dir_path_ctx.clone();
                                                    let repo_c = dir_repo.clone();
                                                    let pos = ev.position;
                                                    ent_ctx.update(cx, |this, cx| {
                                                        this.open_file_tree_dir_menu(
                                                            root_c,
                                                            path_c,
                                                            is_root,
                                                            dir_expanded,
                                                            repo_c,
                                                            pos,
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                },
                                            )
                                            .child(
                                                div()
                                                    .w(px(chevron_w))
                                                    .flex_shrink_0()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(if node.expanded { "▾" } else { "▸" }),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(c.foreground))
                                                    .child(node.name.clone()),
                                            )
                                            .when_some(node.repo_root.as_ref(), |d, rid| {
                                                d.child(wb.render_repo_pill(
                                                    "dir-pill",
                                                    "dir-pill-split",
                                                    idx + 1,
                                                    rid,
                                                    ent_list.clone(),
                                                    cx,
                                                ))
                                            })
                                            .into_any_element()
                                    } else {
                                        let is_open = wb.dock.is_doc_visible(&node.path, cx);
                                        let is_md = is_markdown_path(&node.path);
                                        let file_repo =
                                            resolve_repo_for_path(&rt.discovery.repos, &node.path);
                                        let ctx_target = ContextTarget::FileTreeFile {
                                            root: owning_root.clone(),
                                            path: node.path.clone(),
                                            repo_id: file_repo,
                                        };
                                        let is_ctx_target = wb.context_menu.is_target(&ctx_target);
                                        let open_path = node.path.clone();
                                        let split_path = node.path.clone();
                                        let ctx_path = node.path.clone();
                                        let ent_open = ent_list.clone();
                                        let ent_split = ent_list.clone();
                                        let ent_ctx = ent_list.clone();
                                        div()
                                            .id(("tree-file", idx))
                                            .h(px(tree_row_h))
                                            .w_full()
                                            .pl(px(indent + file_pad))
                                            .pr_1p5()
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(if is_ctx_target {
                                                GitVeinColors::with_alpha(c.primary, 0.55)
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .text_size(rems(0.8125))
                                            .bg(if is_ctx_target {
                                                GitVeinColors::with_alpha(c.primary, 0.08)
                                            } else if is_open {
                                                rgb(c.card).into()
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .text_color(if is_open || is_ctx_target {
                                                rgb(c.foreground)
                                            } else {
                                                rgb(c.muted_foreground)
                                            })
                                            .hover(move |st| {
                                                if is_ctx_target {
                                                    st
                                                } else {
                                                    st.bg(GitVeinColors::with_alpha(
                                                        c.foreground,
                                                        0.06,
                                                    ))
                                                    .text_color(rgb(c.foreground))
                                                }
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_1()
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                let p = open_path.clone();
                                                ent_open.update(cx, |this, cx| {
                                                    this.open_document(
                                                        p, false, false, None, window, cx,
                                                    );
                                                });
                                            })
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                move |ev: &MouseDownEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    let root_c = owning_root.clone();
                                                    let path_c = ctx_path.clone();
                                                    let pos = ev.position;
                                                    ent_ctx.update(cx, |this, cx| {
                                                        this.open_file_tree_file_menu(
                                                            root_c, path_c, pos, window, cx,
                                                        );
                                                    });
                                                },
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(format!(
                                                        "{} {}",
                                                        if is_md { "◈" } else { "◇" },
                                                        node.name
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id(("tree-file-split", idx))
                                                    .px_1()
                                                    .rounded(px(3.0))
                                                    .bg(rgb(c.background))
                                                    .border_1()
                                                    .border_color(rgb(c.border))
                                                    .text_color(rgb(c.muted_foreground))
                                                    .hover(move |st| {
                                                        st.border_color(rgb(c.primary))
                                                            .text_color(rgb(c.foreground))
                                                    })
                                                    .flex_shrink_0()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, _, cx| cx.stop_propagation(),
                                                    )
                                                    .on_click(move |_, window, cx| {
                                                        let p = split_path.clone();
                                                        ent_split.update(cx, |this, cx| {
                                                            this.open_document(
                                                                p, true, false, None, window, cx,
                                                            );
                                                        });
                                                    })
                                                    .child("◫"),
                                            )
                                            .into_any_element()
                                    }
                                })
                                .collect()
                        })
                        .track_scroll(&self.tree_scroll)
                        .flex_1()
                        .min_h_0(),
                    )
                    .into_any_element()
            })
            .child(
                // Footer
                div()
                    .h(px(self.appearance.scale(26.0)))
                    .flex_shrink_0()
                    .px_2p5()
                    .border_t_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_color(rgb(c.muted_foreground))
                    .child(footer_excluded)
                    .child(footer_repos),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_node(path: &str, expanded: bool, children: Vec<FileTreeNode>) -> FileTreeNode {
        FileTreeNode {
            path: PathBuf::from(path),
            name: Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            is_dir: true,
            depth: 0,
            repo_root: None,
            is_truncation_placeholder: false,
            expanded,
            children_loaded: true,
            children,
        }
    }

    #[test]
    fn collapse_subtree_and_collapse_all_work_recursively() {
        let mut tree = vec![
            dir_node(
                "/ws/src",
                true,
                vec![dir_node("/ws/src/ui", true, Vec::new())],
            ),
            dir_node("/ws/docs", true, Vec::new()),
        ];

        assert!(collapse_subtree_at(&mut tree, Path::new("/ws/src")));
        assert!(!tree[0].expanded);
        assert!(!tree[0].children[0].expanded);
        assert!(tree[1].expanded);

        assert!(expand_dir_path_in_tree(&mut tree, Path::new("/ws/src/ui")));
        assert!(tree[0].expanded);
        assert!(tree[0].children[0].expanded);

        collapse_all_dirs(&mut tree);
        assert!(!tree[0].expanded);
        assert!(!tree[0].children[0].expanded);
        assert!(!tree[1].expanded);
    }

    #[test]
    fn git_protected_and_relative_path_helpers() {
        let root = Path::new("/ws/project");
        assert!(is_git_protected_entry(root, Path::new("/ws/project/.git")));
        assert!(is_git_protected_entry(
            root,
            Path::new("/ws/project/.GIT/HEAD")
        ));
        assert!(is_git_protected_entry(
            root,
            Path::new("/ws/project/sub/.git/config")
        ));
        assert!(!is_git_protected_entry(
            root,
            Path::new("/ws/project/.gitignore")
        ));
        assert!(!is_git_protected_entry(
            root,
            Path::new("/ws/project/src/main.rs")
        ));

        assert_eq!(
            relative_path_slash(root, Path::new("/ws/project/src/main.rs")),
            "src/main.rs"
        );
        assert!(is_markdown_path(Path::new("README.md")));
        assert!(is_markdown_path(Path::new("Guide.MARKDOWN")));
        assert!(!is_markdown_path(Path::new("main.rs")));
    }
}
