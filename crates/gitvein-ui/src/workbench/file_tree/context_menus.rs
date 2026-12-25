//! Context menus for files, directories, and workspace roots in the file tree sidebar.

use std::path::{Path, PathBuf};

use gitvein_workspace::{resolve_repo_for_canonical_path, RepoId};
use gpui::{ClipboardItem, Context, Pixels, Point, Window};
use gpui_component::menu::PopupMenuItem;

use super::{is_git_protected_entry, is_markdown_path, relative_path_slash};
use crate::context_menu::ContextTarget;
use crate::i18n::{strings, UiLocale};
use crate::settings::SettingsSection;
use crate::workbench::WorkbenchWindow;

impl WorkbenchWindow {
    pub(in crate::workbench) fn open_file_tree_file_menu(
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
                let rid = resolve_repo_for_canonical_path(&rt.discovery.repos, &path)?;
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
                menu = menu.item(PopupMenuItem::new(s.open_in_split).on_click(
                    move |_, window, cx| {
                        let p = p_split.clone();
                        wb_split.update(cx, |this, cx| {
                            this.open_document(p, true, false, None, window, cx);
                        });
                    },
                ));

                // 2. Markdown preview / source
                if is_md {
                    let p_prev = path.clone();
                    let wb_prev = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.open_markdown_preview).on_click(
                        move |_, window, cx| {
                            let p = p_prev.clone();
                            wb_prev.update(cx, |this, cx| {
                                this.open_document_markdown_mode(p, false, window, cx);
                            });
                        },
                    ));

                    let p_src = path.clone();
                    let wb_src = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.open_markdown_source).on_click(
                        move |_, window, cx| {
                            let p = p_src.clone();
                            wb_src.update(cx, |this, cx| {
                                this.open_document_markdown_mode(p, true, window, cx);
                            });
                        },
                    ));
                }

                // 3. View File Git History (if in Git repo)
                if let (Some(rid), Some(rrel)) = (repo_id.clone(), repo_rel_path.clone()) {
                    let wb_hist = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.view_file_git_history).on_click(
                        move |_, window, cx| {
                            let rid_c = rid.clone();
                            let rel_c = rrel.clone();
                            wb_hist.update(cx, |this, cx| {
                                this.open_file_git_history(rid_c, rel_c, window, cx);
                            });
                        },
                    ));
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
    pub(in crate::workbench) fn open_file_tree_dir_menu(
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

    pub(in crate::workbench) fn open_file_tree_root_menu(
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
                                        UiLocale::EnUs => "Rescanned workspace files & Git status",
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
}
