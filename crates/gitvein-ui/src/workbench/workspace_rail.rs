//! Leftmost Workspace Rail with dirty repository indicator dots, quick-add, theme toggle,
//! and Settings launcher.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px, rgb,
};

use crate::settings::SettingsSection;

use super::WorkbenchWindow;

impl WorkbenchWindow {
    pub(super) fn render_workspace_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let rail_w = px(self.appearance.rail_width());
        let btn_sz = px(self.appearance.scale(34.0));

        div()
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
                                rgb(c.primary)
                            } else {
                                rgb(c.border)
                            })
                            .bg(if is_active {
                                rgb(c.primary)
                            } else {
                                rgb(c.card)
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
