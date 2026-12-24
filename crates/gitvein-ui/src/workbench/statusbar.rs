//! Bottom workbench statusbar with engine badge, watcher fallback indicator,
//! platform-aware localized shortcuts, UI zoom pill, and active panel summary.

use gitvein_workspace::WatchMode;
use gpui::{
    App, IntoElement, ParentElement as _, Styled, Window, div, prelude::FluentBuilder as _, px,
    rgb,
};

use crate::i18n::{UiLocale, fmt_shortcut, strings};

use super::WorkbenchWindow;
use super::dock_manager::PanelEntry;

impl WorkbenchWindow {
    pub(super) fn render_statusbar(&self, window: &Window, cx: &App) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);

        let active_info = match self.dock.active_entry(window, cx) {
            Some(PanelEntry::GitGraph { title, .. }) => {
                format!("{} · {title}", s.statusbar.git_graph_readonly)
            }
            Some(PanelEntry::Document { title, .. }) => {
                format!("{title} · {}", s.statusbar.document_utf8)
            }
            None => s.statusbar.ready.to_string(),
        };

        let fallback_hint = matches!(self.watcher_mode, Some(WatchMode::GitOnlyFallback));
        let scale_pct = (self.appearance.ui_scale * 100.0).round() as i32;

        let shortcut_hint = match locale {
            UiLocale::ZhCn => format!(
                "{} 快开 · {} 搜索 · {} Graph · {} 分屏 · {} 设置 · {}±/0 缩放",
                fmt_shortcut("P"),
                fmt_shortcut("Shift+F"),
                fmt_shortcut("G"),
                fmt_shortcut("\\"),
                fmt_shortcut(","),
                crate::i18n::MOD_KEY,
            ),
            UiLocale::EnUs => format!(
                "{} Quick Open · {} Search · {} Graph · {} Split · {} Settings · {}±/0 Zoom",
                fmt_shortcut("P"),
                fmt_shortcut("Shift+F"),
                fmt_shortcut("G"),
                fmt_shortcut("\\"),
                fmt_shortcut(","),
                crate::i18n::MOD_KEY,
            ),
        };

        div()
            .h(px(self.appearance.statusbar_height()))
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.sidebar))
            .border_t_1()
            .border_color(rgb(c.border))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .text_xs()
            .text_color(rgb(c.muted_foreground))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .child(div().size(px(7.0)).rounded_full().bg(rgb(c.success)))
                            .child(s.statusbar.readonly_engine),
                    )
                    .when(fallback_hint, |d| {
                        d.child(
                            div()
                                .text_color(rgb(c.warning))
                                .flex_shrink_0()
                                .child(s.statusbar.watcher_degraded),
                        )
                    })
                    .child(div().truncate().child(shortcut_hint)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .when(scale_pct != 100, |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .rounded(px(3.0))
                                .bg(rgb(c.card))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.foreground))
                                .child(format!("{scale_pct}%")),
                        )
                    })
                    .child(active_info),
            )
    }
}
