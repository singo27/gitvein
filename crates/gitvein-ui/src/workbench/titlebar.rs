//! Workbench titlebar, drag region, and CSD window controls (with dirty-save close guard).

use gitvein_config::WorkspaceConfig;
use gpui::{
    div, img, prelude::FluentBuilder as _, px, rgb, App, Context, Div, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled, Window,
    WindowButton, WindowButtonLayout,
};

use crate::i18n::{strings, UiLocale};
use crate::settings::SettingsSection;
use crate::theme::GitVeinColors;

use super::dock_manager::PanelEntry;
use super::WorkbenchWindow;

const CSD_BUTTON_SIZE: f32 = 22.0;
const CSD_BUTTON_GAP: f32 = 5.0;

impl WorkbenchWindow {
    pub(super) fn render_titlebar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_fullscreen = window.is_fullscreen();
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let ws_name = self
            .active_ws_config()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| match locale {
                UiLocale::ZhCn => "未配置工作区".to_string(),
                UiLocale::EnUs => "No Workspace".to_string(),
            });
        let ws_path = self
            .active_ws_config()
            .map(WorkspaceConfig::display_path)
            .unwrap_or_default();
        let active_is_graph = self
            .dock
            .active_entry(window, cx)
            .is_some_and(PanelEntry::is_graph);
        let is_split = self.dock.group_count(cx) > 1;
        let has_repos = self
            .active_runtime()
            .is_some_and(|rt| !rt.discovery.repos.is_empty());
        let repo_overview_open = self.repo_overview.is_some();

        let brand_icon_sz = px(self.appearance.scale(16.0).max(14.0));
        let drag_middle = self.window_frame.drag_region(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    img(crate::brand::app_icon_small())
                        .size(brand_icon_sz)
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(c.foreground))
                        .child(s.titlebar.app_name),
                )
                .child(div().text_color(rgb(c.muted_foreground)).child("/"))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(c.foreground))
                        .child(ws_name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(c.muted_foreground))
                        .pl_1()
                        .child(ws_path),
                ),
        );

        let titlebar_pl = if cfg!(target_os = "macos") && !is_fullscreen {
            px(78.0_f32.max(self.appearance.scale(78.0)))
        } else {
            px(self.appearance.scale(8.0))
        };
        let tb_btn = px(self.appearance.scale(24.0));
        let csd_controls = self.render_guarded_csd_controls(window, cx);

        div()
            .h(px(self.appearance.titlebar_height()))
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.sidebar))
            .border_b_1()
            .border_color(rgb(c.border))
            .pl(titlebar_pl)
            .pr_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("titlebar-toggle-sidebar")
                            .size(tb_btn)
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(if self.sidebar_open {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .hover(move |st| st.bg(rgb(c.card)).text_color(rgb(c.foreground)))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_open = !this.sidebar_open;
                                cx.notify();
                            }))
                            .child("◧"),
                    )
                    .child(drag_middle),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .when(has_repos, |this| {
                        this.child(
                            div()
                                .id("titlebar-repo-overview")
                                .size(tb_btn)
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(if repo_overview_open {
                                    rgb(c.primary)
                                } else {
                                    gpui::transparent_black().into()
                                })
                                .bg(if repo_overview_open {
                                    GitVeinColors::with_alpha(c.primary, 0.2)
                                } else {
                                    gpui::transparent_black()
                                })
                                .text_color(if repo_overview_open {
                                    rgb(c.foreground)
                                } else {
                                    rgb(c.muted_foreground)
                                })
                                .hover(move |st| st.bg(rgb(c.card)).text_color(rgb(c.foreground)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_repo_overview(window, cx);
                                }))
                                .child("⊞"),
                        )
                    })
                    .child(
                        div()
                            .id("titlebar-toggle-graph")
                            .size(tb_btn)
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if active_is_graph {
                                rgb(c.primary)
                            } else {
                                gpui::transparent_black().into()
                            })
                            .bg(if active_is_graph {
                                GitVeinColors::with_alpha(c.primary, 0.2)
                            } else {
                                gpui::transparent_black()
                            })
                            .text_color(if active_is_graph {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .hover(move |st| st.bg(rgb(c.card)).text_color(rgb(c.foreground)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_global_graph(window, cx);
                            }))
                            .child("⎇"),
                    )
                    .child(
                        div()
                            .id("titlebar-toggle-split")
                            .size(tb_btn)
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if is_split {
                                rgb(c.primary)
                            } else {
                                gpui::transparent_black().into()
                            })
                            .bg(if is_split {
                                GitVeinColors::with_alpha(c.primary, 0.2)
                            } else {
                                gpui::transparent_black()
                            })
                            .text_color(if is_split {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .hover(move |st| st.bg(rgb(c.card)).text_color(rgb(c.foreground)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_split(window, cx);
                            }))
                            .child("◫"),
                    )
                    .child(div().w(px(1.0)).h(px(14.0)).mx_0p5().bg(rgb(c.border)))
                    .child(
                        div()
                            .id("titlebar-toggle-theme")
                            .size(tb_btn)
                            .rounded(px(4.0))
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |st| st.bg(rgb(c.card)).text_color(rgb(c.foreground)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_theme(window, cx);
                            }))
                            .child("◐"),
                    )
                    .child(
                        div()
                            .id("titlebar-open-settings")
                            .size(tb_btn)
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(if self.settings_modal.is_some() {
                                rgb(c.primary)
                            } else {
                                gpui::transparent_black().into()
                            })
                            .bg(if self.settings_modal.is_some() {
                                GitVeinColors::with_alpha(c.primary, 0.2)
                            } else {
                                gpui::transparent_black()
                            })
                            .text_color(if self.settings_modal.is_some() {
                                rgb(c.foreground)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .hover(move |st| st.bg(rgb(c.card)).text_color(rgb(c.foreground)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(SettingsSection::Appearance, window, cx);
                            }))
                            .child("⚙"),
                    )
                    .when_some(csd_controls, |this, controls| this.child(controls)),
            )
    }

    /// Renders Linux/CSD window controls where the Close button routes through
    /// `request_close_window` so dirty documents trigger the save confirmation dialog.
    fn render_guarded_csd_controls(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.window_frame.has_client_decorations() || window.is_fullscreen() {
            return None;
        }
        let controls = window.window_controls();
        let mut layout = csd_button_layout(cx);
        for slot in layout.left.iter_mut().chain(&mut layout.right) {
            match slot {
                Some(WindowButton::Minimize) if !controls.minimize || !window.is_minimizable() => {
                    *slot = None;
                }
                Some(WindowButton::Maximize) if !controls.maximize || !window.is_resizable() => {
                    *slot = None;
                }
                _ => {}
            }
        }
        let side: Vec<WindowButton> = layout
            .right
            .into_iter()
            .flatten()
            .chain(layout.left.into_iter().flatten())
            .collect();
        if side.is_empty() {
            return None;
        }
        let maximized = window.is_maximized();
        let c = self.colors;
        let wb_entity = cx.entity().clone();

        Some(
            div()
                .flex()
                .items_center()
                .gap(px(CSD_BUTTON_GAP))
                .pl(px(6.0))
                .children(side.into_iter().map(move |btn| {
                    let (glyph, is_close) = match btn {
                        WindowButton::Minimize => ("─", false),
                        WindowButton::Maximize if maximized => ("❐", false),
                        WindowButton::Maximize => ("□", false),
                        WindowButton::Close => ("×", true),
                    };
                    let hover_bg = if is_close {
                        rgb(c.error)
                    } else {
                        rgb(c.accent)
                    };
                    let wb_close = wb_entity.clone();
                    div()
                        .id(btn.id())
                        .size(px(CSD_BUTTON_SIZE))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(rgb(c.muted_foreground))
                        .hover(move |s| {
                            s.bg(hover_bg).text_color(if is_close {
                                rgb(0xffffff)
                            } else {
                                rgb(c.foreground)
                            })
                        })
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| match btn {
                            WindowButton::Minimize => window.minimize_window(),
                            WindowButton::Maximize => window.zoom_window(),
                            WindowButton::Close => {
                                let should_close = wb_close
                                    .update(cx, |wb, cx| wb.request_close_window(window, cx));
                                if should_close {
                                    window.remove_window();
                                }
                            }
                        })
                        .child(glyph)
                })),
        )
    }
}

fn csd_button_layout(cx: &App) -> WindowButtonLayout {
    cx.button_layout().unwrap_or({
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            WindowButtonLayout::linux_default()
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            WindowButtonLayout {
                left: [None; 3],
                right: [
                    Some(WindowButton::Minimize),
                    Some(WindowButton::Maximize),
                    Some(WindowButton::Close),
                ],
            }
        }
    })
}
