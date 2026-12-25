//! Unified context menu host helpers, dock tab context menus, settings path menu,
//! and keyboard `Shift+F10` / `Menu` context menu dispatch.

use gitvein_config::InspectorPos;
use gitvein_workspace::RepoId;
use gpui::{point, px, ClipboardItem, Context, Entity, Pixels, Point, Window};
use gpui_component::dock::PanelId;
use gpui_component::menu::{PopupMenu, PopupMenuItem};

use super::dock_manager::PanelEntry;
use super::file_tree::{find_owning_root, is_markdown_path, relative_path_slash};
use super::{SidebarMode, WorkbenchWindow};
use crate::context_menu::{plan_tab_batch_close, ContextTarget, TabCloseScope};
use crate::git_graph::GitGraphView;
use crate::i18n::strings;
use crate::settings::SettingsPathContextMenuRequest;

impl WorkbenchWindow {
    pub(super) fn sync_context_highlights(&self, cx: &mut Context<Self>) {
        let active_target = self.context_menu.active_target().cloned();

        let search_target = match &active_target {
            Some(ContextTarget::SearchFileGroup { .. })
            | Some(ContextTarget::SearchMatchRow { .. }) => active_target.clone(),
            _ => None,
        };
        self.search_view
            .update(cx, |sv, cx| sv.set_context_highlight(search_target, cx));

        let graphs: Vec<(RepoId, Entity<GitGraphView>)> = self
            .dock
            .entries()
            .filter_map(|(_, entry)| match entry {
                PanelEntry::GitGraph { repo_id, view, .. } => Some((repo_id.clone(), view.clone())),
                _ => None,
            })
            .collect();

        for (repo_id, view) in graphs {
            let graph_target = match &active_target {
                Some(ContextTarget::GitGraphCommit { repo_id: rid, .. })
                | Some(ContextTarget::GitGraphUncommitted { repo_id: rid })
                | Some(ContextTarget::GitInspectorFile { repo_id: rid, .. })
                | Some(ContextTarget::GitDiffLine { repo_id: rid, .. })
                    if *rid == repo_id =>
                {
                    active_target.clone()
                }
                _ => None,
            };
            view.update(cx, |gv, cx| gv.set_context_highlight(graph_target, cx));
        }
    }

    pub(super) fn dismiss_context_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let was_open = self.context_menu.dismiss_in(window, cx);
        self.sync_context_highlights(cx);
        was_open
    }

    pub(super) fn open_context_menu<F>(
        &mut self,
        position: Point<Pixels>,
        target: ContextTarget,
        builder: F,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu,
    {
        self.context_menu
            .open_at(position, target, builder, window, cx);
        self.sync_context_highlights(cx);
    }

    pub(super) fn open_doc_tab_context_menu(
        &mut self,
        pid: PanelId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (canonical_path, is_dirty, is_markdown, doc_repo_id, is_snapshot) =
            match self.dock.entry(pid) {
                Some(PanelEntry::Document {
                    canonical_path,
                    view,
                    ..
                }) => {
                    let doc = view.read(cx);
                    (
                        canonical_path.clone(),
                        doc.is_dirty(),
                        doc.is_markdown() || is_markdown_path(canonical_path),
                        doc.repo_id().cloned(),
                        false,
                    )
                }
                Some(PanelEntry::RevisionSnapshot {
                    live_path, view, ..
                }) => {
                    let doc = view.read(cx);
                    (
                        live_path.clone(),
                        false,
                        doc.is_markdown() || is_markdown_path(live_path),
                        doc.repo_id().cloned(),
                        true,
                    )
                }
                _ => return,
            };

        let items = self.dock.tab_items_in_group_containing(pid, cx);
        let has_others = !plan_tab_batch_close(&items, &pid, TabCloseScope::Others).is_empty();
        let has_right = !plan_tab_batch_close(&items, &pid, TabCloseScope::ToRight).is_empty();
        let has_all = !plan_tab_batch_close(&items, &pid, TabCloseScope::All).is_empty();
        let can_move_split = self
            .dock
            .panel_group_info(pid, cx)
            .is_some_and(|(_, tabs_in_group, total_groups)| total_groups > 1 || tabs_in_group >= 2);

        let rel_path = self
            .active_runtime()
            .and_then(|rt| find_owning_root(&rt.roots, &canonical_path))
            .map(|root| relative_path_slash(&root, &canonical_path))
            .unwrap_or_else(|| canonical_path.to_string_lossy().replace('\\', "/"));
        let file_name = canonical_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_path.clone());
        let repo_rel = doc_repo_id.as_ref().and_then(|rid| {
            let repo = self.active_runtime()?.discovery.repo_by_id(rid)?;
            Some(relative_path_slash(&repo.root_path, &canonical_path))
        });

        let s = strings(self.appearance.locale).context_menu;
        let open_live_label = strings(self.appearance.locale).editor.open_live_file;
        let wb = cx.entity().clone();
        let target = ContextTarget::DockDocTab {
            path: canonical_path.clone(),
        };

        self.open_context_menu(
            position,
            target,
            move |mut menu, _, _| {
                // 1. Close / Close Others / Close to Right / Close All
                let wb_close = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_tab).on_click(move |_, window, cx| {
                        wb_close.update(cx, |this, cx| {
                            this.request_close_panel_by_id(pid, window, cx);
                        });
                    }),
                );

                let wb_others = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_other_tabs)
                        .disabled(!has_others)
                        .on_click(move |_, window, cx| {
                            wb_others.update(cx, |this, cx| {
                                this.request_batch_close_tabs(
                                    pid,
                                    TabCloseScope::Others,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );

                let wb_right = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_tabs_to_right)
                        .disabled(!has_right)
                        .on_click(move |_, window, cx| {
                            wb_right.update(cx, |this, cx| {
                                this.request_batch_close_tabs(
                                    pid,
                                    TabCloseScope::ToRight,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );

                let wb_all = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_all_tabs)
                        .disabled(!has_all)
                        .on_click(move |_, window, cx| {
                            wb_all.update(cx, |this, cx| {
                                this.request_batch_close_tabs(pid, TabCloseScope::All, window, cx);
                            });
                        }),
                );

                menu = menu.separator();

                // 2. Move to Other Split / Save / Toggle Markdown / File Git History
                let wb_split = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.move_to_split)
                        .disabled(!can_move_split)
                        .on_click(move |_, window, cx| {
                            wb_split.update(cx, |this, cx| {
                                if this.dock.move_panel_to_other_split(pid, window, cx) {
                                    cx.notify();
                                }
                            });
                        }),
                );

                if is_snapshot {
                    let wb_live = wb.clone();
                    let live_target = canonical_path.clone();
                    menu = menu.item(PopupMenuItem::new(open_live_label).on_click(
                        move |_, window, cx| {
                            let p = live_target.clone();
                            wb_live.update(cx, |this, cx| {
                                this.open_live_workspace_file(p, window, cx);
                            });
                        },
                    ));
                }

                if is_dirty {
                    let wb_save = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.save).on_click(move |_, _, cx| {
                        wb_save.update(cx, |this, cx| {
                            if let Some(PanelEntry::Document { view, .. }) = this.dock.entry(pid) {
                                let v = view.clone();
                                v.update(cx, |doc, cx| doc.save(cx));
                            }
                        });
                    }));
                }

                if is_markdown {
                    let wb_md = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.toggle_markdown_preview).on_click(
                        move |_, _, cx| {
                            wb_md.update(cx, |this, cx| {
                                if let Some(
                                    PanelEntry::Document { view, .. }
                                    | PanelEntry::RevisionSnapshot { view, .. },
                                ) = this.dock.entry(pid)
                                {
                                    let v = view.clone();
                                    v.update(cx, |doc, cx| doc.toggle_markdown_mode(cx));
                                }
                            });
                        },
                    ));
                }

                if let (Some(rid), Some(rrel)) = (doc_repo_id.clone(), repo_rel.clone()) {
                    let wb_hist = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.view_file_git_history).on_click(
                        move |_, window, cx| {
                            let r = rid.clone();
                            let rp = rrel.clone();
                            wb_hist.update(cx, |this, cx| {
                                this.open_file_git_history(r, rp, window, cx);
                            });
                        },
                    ));
                }

                menu = menu.separator();

                // 3. Copy Relative / Absolute / File Name / Reveal in System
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

                let abs_copy = canonical_path.display().to_string();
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

                let rev_path = canonical_path;
                menu = menu.item(PopupMenuItem::new(s.reveal_in_file_manager).on_click(
                    move |_, _, cx| {
                        cx.reveal_path(&rev_path);
                    },
                ));

                menu
            },
            window,
            cx,
        );
    }

    pub(super) fn open_graph_tab_context_menu(
        &mut self,
        repo_id: RepoId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pid) = self.dock.panel_id_for_repo(&repo_id) else {
            return;
        };
        let repo_root = self
            .active_runtime()
            .and_then(|rt| rt.discovery.repo_by_id(&repo_id))
            .map(|r| r.root_path.clone());

        let items = self.dock.tab_items_in_group_containing(pid, cx);
        let has_others = !plan_tab_batch_close(&items, &pid, TabCloseScope::Others).is_empty();
        let has_right = !plan_tab_batch_close(&items, &pid, TabCloseScope::ToRight).is_empty();
        let has_all = !plan_tab_batch_close(&items, &pid, TabCloseScope::All).is_empty();

        let s = strings(self.appearance.locale).context_menu;
        let current_insp_pos = match self.dock.entry(pid) {
            Some(PanelEntry::GitGraph { view, .. }) => view.read(cx).inspector_pos(),
            _ => self.config.ui.default_inspector_pos,
        };
        let insp_toggle_label = match current_insp_pos {
            InspectorPos::Bottom => s.inspector_position_right,
            InspectorPos::Right => s.inspector_position_bottom,
        };
        let wb = cx.entity().clone();
        let target = ContextTarget::DockGraphTab {
            repo_id: repo_id.clone(),
        };

        self.open_context_menu(
            position,
            target,
            move |mut menu, _, _| {
                // 1. Close / Close Others / Close to Right / Close All
                let rid_close = repo_id.clone();
                let wb_close = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_tab).on_click(move |_, window, cx| {
                        let r = rid_close.clone();
                        wb_close.update(cx, |this, cx| {
                            this.close_graph_by_repo(&r, window, cx);
                        });
                    }),
                );

                let wb_others = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_other_tabs)
                        .disabled(!has_others)
                        .on_click(move |_, window, cx| {
                            wb_others.update(cx, |this, cx| {
                                this.request_batch_close_tabs(
                                    pid,
                                    TabCloseScope::Others,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );

                let wb_right = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_tabs_to_right)
                        .disabled(!has_right)
                        .on_click(move |_, window, cx| {
                            wb_right.update(cx, |this, cx| {
                                this.request_batch_close_tabs(
                                    pid,
                                    TabCloseScope::ToRight,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );

                let wb_all = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.close_all_tabs)
                        .disabled(!has_all)
                        .on_click(move |_, window, cx| {
                            wb_all.update(cx, |this, cx| {
                                this.request_batch_close_tabs(pid, TabCloseScope::All, window, cx);
                            });
                        }),
                );

                menu = menu.separator();

                // 2. Refresh Commit Graph / Toggle Inspector Position
                let rid_refresh = repo_id.clone();
                let wb_refresh = wb.clone();
                menu = menu.item(PopupMenuItem::new(s.refresh_commit_graph).on_click(
                    move |_, window, cx| {
                        let r = rid_refresh.clone();
                        wb_refresh.update(cx, |this, cx| {
                            if let Some(PanelEntry::GitGraph { view, .. }) = this.dock.entry(pid) {
                                let gv = view.clone();
                                gv.update(cx, |v, cx| v.refresh_graph(window, cx));
                            }
                            this.refresh_repo_summaries(vec![r], false, window, cx);
                        });
                    },
                ));

                let wb_insp = wb.clone();
                menu = menu.item(PopupMenuItem::new(insp_toggle_label).on_click(
                    move |_, _, cx| {
                        wb_insp.update(cx, |this, cx| {
                            if let Some(PanelEntry::GitGraph { view, .. }) = this.dock.entry(pid) {
                                let gv = view.clone();
                                gv.update(cx, |v, cx| v.toggle_inspector_pos(cx));
                            }
                        });
                    },
                ));

                menu = menu.separator();

                // 3. Copy Repo Path / Reveal Repo Root
                if let Some(root) = repo_root {
                    let abs_copy = root.display().to_string();
                    let wb_copy = wb.clone();
                    menu = menu.item(PopupMenuItem::new(s.copy_repo_path).on_click(
                        move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(abs_copy.clone()));
                            wb_copy.update(cx, |this, cx| {
                                this.show_toast(s.toast_copied_path, window, cx);
                            });
                        },
                    ));

                    let rev_path = root;
                    menu = menu.item(PopupMenuItem::new(s.reveal_repo_in_file_manager).on_click(
                        move |_, _, cx| {
                            cx.reveal_path(&rev_path);
                        },
                    ));
                } else {
                    menu = menu
                        .item(PopupMenuItem::new(s.copy_repo_path).disabled(true))
                        .item(PopupMenuItem::new(s.reveal_repo_in_file_manager).disabled(true));
                }

                menu
            },
            window,
            cx,
        );
    }

    pub(super) fn open_settings_path_context_menu(
        &mut self,
        req: SettingsPathContextMenuRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = strings(self.appearance.locale).context_menu;
        let copy_label = if req.is_symlink_target {
            s.copy_symlink_target
        } else {
            s.copy_path
        };
        let path_for_copy = req.path.display().to_string();
        let path_for_reveal = req.path.clone();
        let wb = cx.entity().clone();
        let target = ContextTarget::SettingsPathCard { path: req.path };

        self.open_context_menu(
            req.position,
            target,
            move |menu, _, _| {
                menu.item(
                    PopupMenuItem::new(copy_label).on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(path_for_copy.clone()));
                        wb.update(cx, |this, cx| {
                            this.show_toast(s.toast_copied_path, window, cx);
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(s.reveal_in_file_manager).on_click(move |_, _, cx| {
                        cx.reveal_path(&path_for_reveal);
                    }),
                )
            },
            window,
            cx,
        );
    }

    pub(super) fn handle_show_context_menu_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fs_dialog.is_some()
            || self.save_prompt.is_some()
            || self.command_palette.is_some()
            || self.repo_overview.is_some()
            || self.settings_modal.is_some()
            || self.quick_open.is_some()
        {
            return;
        }

        let vp = window.viewport_size();
        let center_pos = point(
            (vp.width * 0.5).max(px(120.0)),
            (vp.height * 0.25).max(px(80.0)),
        );

        if let Some(active_id) = self.dock.resolve_active_panel(window, cx) {
            if let Some(entry) = self.dock.entry(active_id) {
                match entry {
                    PanelEntry::Document { view, .. }
                    | PanelEntry::RevisionSnapshot { view, .. } => {
                        let doc_view = view.clone();
                        if doc_view.read(cx).is_loaded() {
                            doc_view.update(cx, |doc, cx| {
                                doc.open_context_menu(center_pos, window, cx);
                            });
                        } else {
                            self.open_doc_tab_context_menu(active_id, center_pos, window, cx);
                        }
                        return;
                    }
                    PanelEntry::GitGraph { repo_id, .. } => {
                        let rid = repo_id.clone();
                        self.open_graph_tab_context_menu(rid, center_pos, window, cx);
                        return;
                    }
                }
            }
        }

        if self.sidebar_open && self.sidebar_mode == SidebarMode::Files {
            let root = self
                .active_runtime()
                .and_then(|rt| rt.roots.first())
                .map(|r| r.path.clone());
            let root_repo = self
                .active_runtime()
                .and_then(|rt| rt.discovery.root_repo_id.clone());
            let target = ContextTarget::FileTreeEmpty { root: root.clone() };
            let sidebar_pos = point(px(self.appearance.rail_width() + 24.0), px(72.0));
            self.open_file_tree_root_menu(root, root_repo, target, sidebar_pos, window, cx);
            return;
        }

        if !self.active_workspace_id.is_empty() {
            let ws_id = self.active_workspace_id.clone();
            let rail_pos = point(px(self.appearance.rail_width() + 8.0), px(56.0));
            self.open_workspace_rail_item_menu(ws_id, rail_pos, window, cx);
        }
    }

    /* ---------- File Tree Safe File Management (`FsDialogView` + `fs_ops`) ---------- */
}
