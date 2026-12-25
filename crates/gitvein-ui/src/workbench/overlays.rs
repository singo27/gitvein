//! Toast notifications and empty-workbench center overlay helpers.

use std::time::Duration;

use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled, Window,
};

use super::WorkbenchWindow;
use crate::i18n::strings;

impl WorkbenchWindow {
    pub(super) fn show_toast(
        &mut self,
        msg: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toast_message = Some(msg.into());
        cx.notify();
        self._toast_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2600))
                .await;
            let _ = this.update(cx, |wb, cx| {
                wb.toast_message = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn render_empty_center_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let s = strings(self.appearance.locale);
        let has_repos = self
            .active_runtime()
            .is_some_and(|rt| !rt.discovery.repos.is_empty());

        let brand_sz = px(self.appearance.scale(52.0));

        div()
            .absolute()
            .inset_0()
            .bg(rgb(c.background))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .text_xs()
            .text_color(rgb(c.muted_foreground))
            .child(gpui::img(crate::brand::app_icon_large()).size(brand_sz))
            .child(s.sidebar.empty_workbench_hint)
            .when(has_repos, |this| {
                this.child(
                    div()
                        .id("empty-center-open-graph")
                        .px_3()
                        .py_1p5()
                        .rounded(px(6.0))
                        .bg(rgb(c.primary))
                        .text_color(rgb(c.primary_foreground))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_global_graph(window, cx);
                        }))
                        .child(format!("⎇ {}", s.sidebar.open_git_graph)),
                )
            })
    }

    pub(super) fn render_toast_overlay(&self) -> Option<impl IntoElement> {
        let msg = self.toast_message.clone()?;
        let c = self.colors;
        Some(
            div()
                .absolute()
                .bottom(px(32.0))
                .right(px(16.0))
                .px_3()
                .py_1p5()
                .rounded(px(6.0))
                .bg(rgb(c.card))
                .border_1()
                .border_color(rgb(c.primary))
                .shadow_lg()
                .text_xs()
                .text_color(rgb(c.foreground))
                .child(msg),
        )
    }
}
