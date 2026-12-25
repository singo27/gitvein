//! Workspace management settings section (list, add folder/.code-workspace, roots, excludes).

use std::collections::HashSet;
use std::path::PathBuf;

use gitvein_config::{shorten_home_path, WorkspaceConfig};
use gpui::{
    div, prelude::*, px, rems, rgb, Context, IntoElement, MouseButton, PathPromptOptions, Window,
};
use gpui_component::input::Input;
use gpui_component::Sizable as _;

use crate::i18n;
use crate::theme::GitVeinColors;

use super::{action_btn, chip_tag, primary_btn, section_block, stepper_btn, SettingsModal};

impl SettingsModal {
    pub(super) fn commit_selected_workspace_meta(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.selected_ws_idx else {
            return;
        };
        let name = self.ws_name_input.read(cx).value().trim().to_string();
        let short_raw = self.ws_short_input.read(cx).value().trim().to_string();
        let short = (!short_raw.is_empty()).then(|| short_raw.chars().take(2).collect());
        if let Some(ws) = self.config.workspaces.get_mut(idx) {
            let mut changed = false;
            if !name.is_empty() && ws.name != name {
                ws.name = name;
                changed = true;
            }
            if ws.short_label != short {
                ws.short_label = short;
                changed = true;
            }
            if changed {
                self.emit_change(false, None, cx);
            }
        }
    }

    pub(super) fn add_workspace_exclude_from_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(idx) = self.selected_ws_idx else {
            return;
        };
        let val = self.ws_exclude_input.read(cx).value().trim().to_string();
        if val.is_empty() {
            return;
        }
        self.ws_exclude_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        if let Some(ws) = self.config.workspaces.get_mut(idx) {
            if !ws.exclude_dirs.iter().any(|d| d == &val) {
                ws.exclude_dirs.push(val);
                self.emit_change(true, None, cx);
            }
        }
    }

    fn select_workspace(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx < self.config.workspaces.len() {
            self.selected_ws_idx = Some(idx);
            self.sync_workspace_inputs(window, cx);
            cx.notify();
        }
    }

    fn move_workspace(&mut self, idx: usize, delta: isize, cx: &mut Context<Self>) {
        let target = idx as isize + delta;
        if target < 0 || target as usize >= self.config.workspaces.len() {
            return;
        }
        let target = target as usize;
        self.config.workspaces.swap(idx, target);
        if self.selected_ws_idx == Some(idx) {
            self.selected_ws_idx = Some(target);
        } else if self.selected_ws_idx == Some(target) {
            self.selected_ws_idx = Some(idx);
        }
        self.emit_change(false, None, cx);
    }

    fn delete_workspace(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.config.workspaces.len() {
            return;
        }
        self.config.workspaces.remove(idx);
        if self.config.workspaces.is_empty() {
            self.selected_ws_idx = None;
        } else {
            self.selected_ws_idx = Some(idx.min(self.config.workspaces.len() - 1));
        }
        self.sync_workspace_inputs(window, cx);
        self.emit_change(true, None, cx);
    }

    fn prompt_add_folder_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = i18n::strings(self.appearance.locale)
            .settings
            .prompt_select_workspace_folder;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update_in(cx, |modal, window, cx| {
                    let mut last_id = None;
                    for path in paths {
                        let id = modal.push_folder_workspace(path);
                        last_id = Some(id);
                    }
                    if let Some(id) = last_id {
                        modal.selected_ws_idx = Some(modal.config.workspaces.len() - 1);
                        modal.sync_workspace_inputs(window, cx);
                        modal.emit_change(true, Some(id), cx);
                    }
                });
            }
        })
        .detach();
    }

    fn prompt_add_code_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = i18n::strings(self.appearance.locale)
            .settings
            .prompt_select_code_workspace;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |modal, window, cx| {
                        let id = modal.push_code_workspace(path);
                        modal.selected_ws_idx = Some(modal.config.workspaces.len() - 1);
                        modal.sync_workspace_inputs(window, cx);
                        modal.emit_change(true, Some(id), cx);
                    });
                }
            }
        })
        .detach();
    }

    fn prompt_append_root_to_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(idx) = self.selected_ws_idx else {
            return;
        };
        let prompt = i18n::strings(self.appearance.locale)
            .settings
            .prompt_append_root_folder;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |modal, cx| {
                    if let Some(ws) = modal.config.workspaces.get_mut(idx) {
                        for p in paths {
                            let s = shorten_home_path(&p);
                            if !ws.roots.contains(&s) {
                                ws.roots.push(s);
                            }
                        }
                        modal.emit_change(true, None, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn prompt_set_code_workspace_for_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(idx) = self.selected_ws_idx else {
            return;
        };
        let prompt = i18n::strings(self.appearance.locale)
            .settings
            .prompt_bind_code_workspace;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |modal, cx| {
                        if let Some(ws) = modal.config.workspaces.get_mut(idx) {
                            ws.code_workspace = Some(shorten_home_path(&p));
                            modal.emit_change(true, None, cx);
                        }
                    });
                }
            }
        })
        .detach();
    }

    fn push_folder_workspace(&mut self, path: PathBuf) -> String {
        let existing: HashSet<String> = self
            .config
            .workspaces
            .iter()
            .map(|w| w.id.clone())
            .collect();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Workspace".to_string());
        let id = WorkspaceConfig::unique_id(&name, &existing);
        self.config.workspaces.push(WorkspaceConfig {
            id: id.clone(),
            name,
            short_label: None,
            roots: vec![shorten_home_path(&path)],
            code_workspace: None,
            max_depth: None,
            exclude_dirs: Vec::new(),
            ephemeral: false,
        });
        id
    }

    fn push_code_workspace(&mut self, path: PathBuf) -> String {
        let existing: HashSet<String> = self
            .config
            .workspaces
            .iter()
            .map(|w| w.id.clone())
            .collect();
        let name = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Code Workspace".to_string());
        let id = WorkspaceConfig::unique_id(&name, &existing);
        self.config.workspaces.push(WorkspaceConfig {
            id: id.clone(),
            name,
            short_label: None,
            roots: Vec::new(),
            code_workspace: Some(shorten_home_path(&path)),
            max_depth: None,
            exclude_dirs: Vec::new(),
            ephemeral: false,
        });
        id
    }

    pub(super) fn render_workspaces_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
        let s = i18n::strings(self.appearance.locale).settings;
        let ws_count = self.config.workspaces.len();
        let selected_idx = self.selected_ws_idx;
        let selected_ws = selected_idx.and_then(|i| self.config.workspaces.get(i).cloned());

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(format!(
                                        "{} ({ws_count})",
                                        s.configured_workspaces_prefix
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(c.muted_foreground))
                                    .child(s.workspaces_shortcut_hint),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .child(primary_btn("ws-add-folder", s.add_folder, c).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.prompt_add_folder_workspace(window, cx);
                                }),
                            ))
                            .child(
                                action_btn("ws-add-codews", s.import_code_workspace, c).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.prompt_add_code_workspace(window, cx);
                                    }),
                                ),
                            ),
                    ),
            )
            // Workspace list
            .child(if self.config.workspaces.is_empty() {
                div()
                    .p_5()
                    .rounded(px(6.0))
                    .bg(rgb(c.background))
                    .border_1()
                    .border_color(rgb(c.border))
                    .text_xs()
                    .text_color(rgb(c.muted_foreground))
                    .child(s.workspaces_empty_hint)
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .children(self.config.workspaces.iter().enumerate().map(|(i, ws)| {
                        let is_sel = selected_idx == Some(i);
                        let short = ws.effective_short_label();
                        let path_preview = ws.display_path();
                        let shortcut_badge = if i < 9 {
                            format!(
                                "{}{}",
                                if cfg!(target_os = "macos") {
                                    "⌘"
                                } else {
                                    "^"
                                },
                                i + 1
                            )
                        } else {
                            format!("#{}", i + 1)
                        };

                        div()
                            .id(("ws-item", i))
                            .px_2p5()
                            .py_2()
                            .rounded(px(6.0))
                            .bg(if is_sel {
                                GitVeinColors::with_alpha(c.primary, 0.14)
                            } else {
                                rgb(c.background).into()
                            })
                            .border_1()
                            .border_color(if is_sel {
                                rgb(c.primary)
                            } else {
                                rgb(c.border)
                            })
                            .hover(move |s| s.border_color(rgb(c.primary)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_workspace(i, window, cx);
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .size(px(26.0))
                                            .rounded(px(6.0))
                                            .bg(if is_sel { rgb(c.primary) } else { rgb(c.card) })
                                            .text_color(if is_sel {
                                                rgb(c.primary_foreground)
                                            } else {
                                                rgb(c.foreground)
                                            })
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .child(short),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                                            .text_color(rgb(c.foreground))
                                                            .truncate()
                                                            .child(ws.name.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .px_1()
                                                            .rounded(px(3.0))
                                                            .bg(rgb(c.secondary))
                                                            .text_color(rgb(c.muted_foreground))
                                                            .text_size(rems(0.6875))
                                                            .child(shortcut_badge),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(rems(0.6875))
                                                    .text_color(rgb(c.muted_foreground))
                                                    .truncate()
                                                    .child(path_preview),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .flex_shrink_0()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(stepper_btn(("ws-up", i), "↑", c).on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.move_workspace(i, -1, cx);
                                        },
                                    )))
                                    .child(stepper_btn(("ws-dn", i), "↓", c).on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.move_workspace(i, 1, cx);
                                        },
                                    )))
                                    .child(
                                        div()
                                            .id(("ws-del", i))
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(rgb(c.border))
                                            .bg(rgb(c.card))
                                            .text_xs()
                                            .text_color(rgb(c.error))
                                            .hover(move |s| {
                                                s.bg(rgb(c.error)).text_color(rgb(0xffffff))
                                            })
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.delete_workspace(i, window, cx);
                                            }))
                                            .child(s.delete),
                                    ),
                            )
                    }))
                    .into_any_element()
            })
            // Selected workspace inline detail editor
            .when_some(selected_ws.zip(selected_idx), |this, (ws, idx)| {
                this.child(
                    section_block(s.edit_workspace_title, s.edit_workspace_desc, c)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(s.ws_display_name_label),
                                        )
                                        .child(Input::new(&self.ws_name_input).small()),
                                )
                                .child(
                                    div()
                                        .w(px(self.appearance.scale(148.0)))
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(s.ws_short_label),
                                        )
                                        .child(Input::new(&self.ws_short_input).small()),
                                )
                                .child(div().pt(px(18.0)).child(
                                    action_btn("ws-save-meta", s.apply, c).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.commit_selected_workspace_meta(cx);
                                        },
                                    )),
                                )),
                        )
                        // Roots list
                        .child(
                            div()
                                .mt_2()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(s.ws_roots_label),
                                        )
                                        .child(
                                            action_btn("ws-append-root", s.ws_append_root, c)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.prompt_append_root_to_selected(window, cx);
                                                })),
                                        ),
                                )
                                .children(ws.roots.iter().enumerate().map(|(ri, root)| {
                                    div()
                                        .id(("ws-root-row", ri))
                                        .px_2()
                                        .py_1()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .text_xs()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(rgb(c.foreground))
                                                .child(root.clone()),
                                        )
                                        .child(
                                            div()
                                                .id(("ws-root-rm", ri))
                                                .px_1()
                                                .text_color(rgb(c.muted_foreground))
                                                .hover(move |st| st.text_color(rgb(c.error)))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(w) =
                                                        this.config.workspaces.get_mut(idx)
                                                    {
                                                        if ri < w.roots.len() {
                                                            w.roots.remove(ri);
                                                            this.emit_change(true, None, cx);
                                                        }
                                                    }
                                                }))
                                                .child("×"),
                                        )
                                })),
                        )
                        // .code-workspace binding
                        .child(
                            div()
                                .mt_2()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(s.ws_code_workspace_label),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(c.foreground))
                                                .truncate()
                                                .child(
                                                    ws.code_workspace.clone().unwrap_or_else(
                                                        || s.ws_unbound.to_string(),
                                                    ),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(action_btn("ws-pick-cw", s.ws_choose, c).on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.prompt_set_code_workspace_for_selected(
                                                    window, cx,
                                                );
                                            }),
                                        ))
                                        .when(ws.code_workspace.is_some(), |d| {
                                            d.child(
                                                action_btn("ws-clear-cw", s.ws_clear, c).on_click(
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some(w) =
                                                            this.config.workspaces.get_mut(idx)
                                                        {
                                                            w.code_workspace = None;
                                                            this.emit_change(true, None, cx);
                                                        }
                                                    }),
                                                ),
                                            )
                                        }),
                                ),
                        )
                        // Per-workspace max_depth override & extra exclude dirs
                        .child(
                            div()
                                .mt_2()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(c.muted_foreground))
                                        .child(s.ws_max_depth_label),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(stepper_btn("ws-depth-dec", "−", c).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                let global_d = this.config.discovery.max_depth;
                                                if let Some(w) = this.config.workspaces.get_mut(idx)
                                                {
                                                    let cur = w.max_depth.unwrap_or(global_d);
                                                    w.max_depth =
                                                        Some(cur.saturating_sub(1).max(1));
                                                    this.emit_change(true, None, cx);
                                                }
                                            }),
                                        ))
                                        .child(
                                            div()
                                                .min_w(px(self.appearance.scale(84.0)))
                                                .px_1()
                                                .whitespace_nowrap()
                                                .text_center()
                                                .text_xs()
                                                .text_color(rgb(c.foreground))
                                                .child(
                                                    ws.max_depth
                                                        .map(|d| s.format_depth(d))
                                                        .unwrap_or_else(|| {
                                                            s.ws_follow_global.to_string()
                                                        }),
                                                ),
                                        )
                                        .child(stepper_btn("ws-depth-inc", "+", c).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                let global_d = this.config.discovery.max_depth;
                                                if let Some(w) = this.config.workspaces.get_mut(idx)
                                                {
                                                    let cur = w.max_depth.unwrap_or(global_d);
                                                    w.max_depth = Some((cur + 1).min(12));
                                                    this.emit_change(true, None, cx);
                                                }
                                            }),
                                        ))
                                        .when(ws.max_depth.is_some(), |d| {
                                            d.child(
                                                action_btn("ws-depth-reset", s.ws_follow_global, c)
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            if let Some(w) =
                                                                this.config.workspaces.get_mut(idx)
                                                            {
                                                                w.max_depth = None;
                                                                this.emit_change(true, None, cx);
                                                            }
                                                        },
                                                    )),
                                            )
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .mt_2()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(c.muted_foreground))
                                        .child(s.ws_extra_excludes_label),
                                )
                                .child(div().flex().flex_wrap().gap_1().children(
                                    ws.exclude_dirs.iter().enumerate().map(|(ei, dir)| {
                                        chip_tag(("ws-excl-chip", ei), dir.clone(), c).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(w) = this.config.workspaces.get_mut(idx)
                                                {
                                                    if ei < w.exclude_dirs.len() {
                                                        w.exclude_dirs.remove(ei);
                                                        this.emit_change(true, None, cx);
                                                    }
                                                }
                                            }),
                                        )
                                    }),
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .flex_1()
                                                .child(Input::new(&self.ws_exclude_input).small()),
                                        )
                                        .child(action_btn("ws-excl-add", s.add_btn, c).on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.add_workspace_exclude_from_input(window, cx);
                                            }),
                                        )),
                                ),
                        ),
                )
            })
    }
}
