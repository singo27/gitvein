//! Leftmost Workspace Rail with dirty repository indicator dots, quick-add, theme toggle,
//! Settings launcher, and SDD-08 §3.1 right-click context menus.

use std::path::PathBuf;

use gitvein_config::expand_tilde;
use gpui::{
    ClipboardItem, Context, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::menu::PopupMenuItem;

use crate::context_menu::ContextTarget;
use crate::i18n::{UiLocale, strings};
use crate::settings::SettingsSection;
use crate::theme::GitVeinColors;

use super::WorkbenchWindow;

impl WorkbenchWindow {
    fn workspace_root_entries(&self, workspace_id: &str) -> Vec<(String, PathBuf)> {
        if let Some(rt) = self.runtimes.get(workspace_id) {
            if !rt.roots.is_empty() {
                return rt
                    .roots
                    .iter()
                    .map(|r| (r.display_name.clone(), r.path.clone()))
                    .collect();
            }
        }
        let Some(ws) = self.config.workspaces.iter().find(|w| w.id == workspace_id) else {
            return Vec::new();
        };
        ws.roots
            .iter()
            .map(|raw| {
                let expanded = expand_tilde(raw);
                let label = expanded
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| raw.clone());
                (label, expanded)
            })
            .collect()
    }

    pub(super) fn open_workspace_rail_item_menu(
        &mut self,
        workspace_id: String,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_idx) = self
            .config
            .workspaces
            .iter()
            .position(|w| w.id == workspace_id)
        else {
            return;
        };
        let total_ws = self.config.workspaces.len();
        let is_active = workspace_id == self.active_workspace_id;
        let roots = self.workspace_root_entries(&workspace_id);
        let locale = self.appearance.locale;
        let s = strings(locale).context_menu;
        let wb = cx.entity().clone();
        let target = ContextTarget::WorkspaceRailItem {
            workspace_id: workspace_id.clone(),
        };

        self.open_context_menu(
            position,
            target,
            move |mut menu, window, cx| {
                // 1. Switch workspace (disabled if already active)
                let ws_switch = workspace_id.clone();
                let wb_switch = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.switch_workspace)
                        .disabled(is_active)
                        .on_click(move |_, window, cx| {
                            let id = ws_switch.clone();
                            wb_switch.update(cx, |this, cx| {
                                this.request_switch_workspace(id, window, cx);
                            });
                        }),
                );

                // 2. Rescan workspace & repos
                let ws_rescan = workspace_id.clone();
                let wb_rescan = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.rescan_workspace).on_click(move |_, window, cx| {
                        let id = ws_rescan.clone();
                        wb_rescan.update(cx, |this, cx| {
                            this.rescan_workspace_by_id(id, window, cx);
                        });
                    }),
                );

                menu = menu.separator();

                // 4. Copy root path (submenu for multi-root)
                match roots.len() {
                    0 => {
                        menu = menu.item(PopupMenuItem::new(s.copy_root_path).disabled(true));
                    }
                    1 => {
                        let root_path = roots[0].1.clone();
                        let wb_copy = wb.clone();
                        menu = menu.item(PopupMenuItem::new(s.copy_root_path).on_click(
                            move |_, window, cx| {
                                let text = root_path.display().to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                wb_copy.update(cx, |this, cx| {
                                    this.show_toast(s.toast_copied_path, window, cx);
                                });
                            },
                        ));
                    }
                    _ => {
                        let roots_copy = roots.clone();
                        let wb_copy = wb.clone();
                        menu = menu.submenu(s.copy_root_path, window, cx, move |mut sub, _, _| {
                            for (label, path) in &roots_copy {
                                let p = path.clone();
                                let wb_item = wb_copy.clone();
                                let item_label = format!("{label} — {}", path.display());
                                sub = sub.item(PopupMenuItem::new(item_label).on_click(
                                    move |_, window, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            p.display().to_string(),
                                        ));
                                        wb_item.update(cx, |this, cx| {
                                            this.show_toast(s.toast_copied_path, window, cx);
                                        });
                                    },
                                ));
                            }
                            sub
                        });
                    }
                }

                // 5. Reveal root in system file manager (submenu for multi-root)
                match roots.len() {
                    0 => {
                        menu = menu.item(
                            PopupMenuItem::new(s.reveal_root_in_file_manager).disabled(true),
                        );
                    }
                    1 => {
                        let root_path = roots[0].1.clone();
                        menu = menu.item(
                            PopupMenuItem::new(s.reveal_root_in_file_manager).on_click(
                                move |_, _, cx| {
                                    cx.reveal_path(&root_path);
                                },
                            ),
                        );
                    }
                    _ => {
                        let roots_reveal = roots.clone();
                        menu = menu.submenu(
                            s.reveal_root_in_file_manager,
                            window,
                            cx,
                            move |mut sub, _, _| {
                                for (label, path) in &roots_reveal {
                                    let p = path.clone();
                                    let item_label = format!("{label} — {}", path.display());
                                    sub = sub.item(PopupMenuItem::new(item_label).on_click(
                                        move |_, _, cx| {
                                            cx.reveal_path(&p);
                                        },
                                    ));
                                }
                                sub
                            },
                        );
                    }
                }

                menu = menu.separator();

                // 7. Edit in Settings (pre-selecting this workspace)
                let ws_edit = workspace_id.clone();
                let wb_edit = wb.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.edit_workspace_in_settings).on_click(
                        move |_, window, cx| {
                            let id = ws_edit.clone();
                            wb_edit.update(cx, |this, cx| {
                                this.open_settings_for_workspace(id, window, cx);
                            });
                        },
                    ),
                );

                // 8. Move Up / Move Down
                let wb_up = wb.clone();
                let ws_up = workspace_id.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.move_workspace_up)
                        .disabled(ws_idx == 0)
                        .on_click(move |_, window, cx| {
                            let id = ws_up.clone();
                            wb_up.update(cx, |this, cx| {
                                this.move_workspace_order(&id, -1, window, cx);
                            });
                        }),
                );

                let wb_down = wb.clone();
                let ws_down = workspace_id.clone();
                menu = menu.item(
                    PopupMenuItem::new(s.move_workspace_down)
                        .disabled(ws_idx + 1 >= total_ws)
                        .on_click(move |_, window, cx| {
                            let id = ws_down.clone();
                            wb_down.update(cx, |this, cx| {
                                this.move_workspace_order(&id, 1, window, cx);
                            });
                        }),
                );

                // 9. Remove Workspace (danger; config-only, respects dirty-save guard if active)
                let wb_rm = wb.clone();
                let ws_rm = workspace_id;
                menu = menu.item(
                    PopupMenuItem::new(s.remove_workspace)
                        .danger()
                        .on_click(move |_, window, cx| {
                            let id = ws_rm.clone();
                            wb_rm.update(cx, |this, cx| {
                                this.remove_workspace_from_config(&id, window, cx);
                            });
                        }),
                );

                menu
            },
            window,
            cx,
        );
    }

    pub(super) fn open_workspace_rail_empty_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = strings(self.appearance.locale).context_menu;
        let wb = cx.entity().clone();

        self.open_context_menu(
            position,
            ContextTarget::WorkspaceRailEmpty,
            move |menu, _, _| {
                let wb_add = wb.clone();
                let wb_import = wb.clone();
                let wb_settings = wb;

                menu.item(PopupMenuItem::new(s.add_folder_workspace).on_click(
                    move |_, window, cx| {
                        wb_add.update(cx, |this, cx| {
                            this.prompt_quick_add_workspace(window, cx);
                        });
                    },
                ))
                .item(PopupMenuItem::new(s.import_code_workspace).on_click(
                    move |_, window, cx| {
                        wb_import.update(cx, |this, cx| {
                            this.prompt_import_code_workspace(window, cx);
                        });
                    },
                ))
                .separator()
                .item(PopupMenuItem::new(s.open_settings).on_click(
                    move |_, window, cx| {
                        wb_settings.update(cx, |this, cx| {
                            this.open_settings(SettingsSection::Appearance, window, cx);
                        });
                    },
                ))
            },
            window,
            cx,
        );
    }

    fn rescan_workspace_by_id(
        &mut self,
        ws_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ws_id == self.active_workspace_id {
            self.load_workspace(ws_id, false, window, cx);
        } else {
            // Evict cached runtime for the inactive workspace and re-run background scan
            self.runtimes.remove(&ws_id);
            self.preload_rail_dirty_dots(window, cx);
        }
        let msg = match self.appearance.locale {
            UiLocale::ZhCn => "已重新扫描工作区与仓库",
            UiLocale::EnUs => "Rescanned workspace & repositories",
        };
        self.show_toast(msg, window, cx);
    }

    fn move_workspace_order(
        &mut self,
        ws_id: &str,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(idx) = self.config.workspaces.iter().position(|w| w.id == ws_id) else {
            return;
        };
        let target = idx as isize + delta;
        if target < 0 || target as usize >= self.config.workspaces.len() {
            return;
        }
        let mut new_cfg = self.config.clone();
        new_cfg.workspaces.swap(idx, target as usize);
        self.apply_and_save_config(new_cfg, false, None, window, cx);
    }

    fn remove_workspace_from_config(
        &mut self,
        ws_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.config.workspaces.iter().any(|w| w.id == ws_id) {
            return;
        }
        let mut new_cfg = self.config.clone();
        new_cfg.workspaces.retain(|w| w.id != ws_id);
        // Routes through dirty-save guard if removing the active workspace; config-only (never deletes disk).
        self.request_apply_config_from_settings(new_cfg, true, None, window, cx);
    }

    pub(super) fn render_workspace_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let rail_w = px(self.appearance.rail_width());
        let btn_sz = px(self.appearance.scale(34.0));

        div()
            .id("workspace-rail")
            .w(rail_w)
            .flex_shrink_0()
            .h_full()
            .bg(rgb(c.sidebar))
            .border_r_1()
            .border_color(rgb(c.border))
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_workspace_rail_empty_menu(ev.position, window, cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .children(self.config.workspaces.iter().enumerate().map(|(i, ws)| {
                        let is_active = ws.id == self.active_workspace_id;
                        let short = ws.effective_short_label();
                        let ws_id = ws.id.clone();
                        let ws_id_ctx = ws.id.clone();
                        let is_ctx_target = self.context_menu.is_target(
                            &ContextTarget::WorkspaceRailItem {
                                workspace_id: ws.id.clone(),
                            },
                        );
                        let has_dirty = self
                            .runtimes
                            .get(&ws.id)
                            .is_some_and(|rt| rt.repo_summaries.values().any(|s| s.dirty_count > 0));
                        div()
                            .id(("ws-rail", i))
                            .relative()
                            .size(btn_sz)
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(if is_active {
                                rgb(c.primary).into()
                            } else if is_ctx_target {
                                GitVeinColors::with_alpha(c.primary, 0.72)
                            } else {
                                rgb(c.border).into()
                            })
                            .bg(if is_active {
                                rgb(c.primary).into()
                            } else if is_ctx_target {
                                GitVeinColors::with_alpha(c.primary, 0.14)
                            } else {
                                rgb(c.card).into()
                            })
                            .text_color(if is_active {
                                rgb(c.primary_foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .hover(move |s| {
                                if !is_active {
                                    s.border_color(rgb(c.primary)).text_color(rgb(c.foreground))
                                } else {
                                    s
                                }
                            })
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.request_switch_workspace(ws_id.clone(), window, cx);
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.open_workspace_rail_item_menu(
                                        ws_id_ctx.clone(),
                                        ev.position,
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .child(short)
                            .when(has_dirty, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(-2.0))
                                        .right(px(-2.0))
                                        .size(px(8.0))
                                        .rounded_full()
                                        .bg(rgb(c.warning))
                                        .border_1()
                                        .border_color(rgb(c.sidebar)),
                                )
                            })
                    }))
                    .child(
                        div()
                            .id("rail-add-workspace")
                            .size(btn_sz)
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(rgb(c.border))
                            .bg(gpui::transparent_black())
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |s| {
                                s.border_color(rgb(c.primary))
                                    .bg(rgb(c.card))
                                    .text_color(rgb(c.foreground))
                            })
                            .text_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.prompt_quick_add_workspace(window, cx);
                            }))
                            .child("+"),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("rail-toggle-theme")
                            .size(btn_sz)
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .hover(move |s| {
                                s.border_color(rgb(c.border))
                                    .bg(rgb(c.card))
                                    .text_color(rgb(c.foreground))
                            })
                            .text_color(rgb(c.muted_foreground))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_theme(window, cx);
                            }))
                            .child("◐"),
                    )
                    .child(
                        div()
                            .id("rail-open-config")
                            .size(btn_sz)
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .hover(move |s| {
                                s.border_color(rgb(c.border))
                                    .bg(rgb(c.card))
                                    .text_color(rgb(c.foreground))
                            })
                            .text_color(rgb(c.muted_foreground))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(SettingsSection::Appearance, window, cx);
                            }))
                            .child("⚙"),
                    ),
            )
    }
}
