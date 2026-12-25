//! Git & performance settings section (batch size, pagination, debounce, diff file limit).

use gpui::{div, prelude::*, px, rgb, Context, IntoElement};

use crate::i18n;

use super::{section_block, setting_row, stepper_btn, SettingsModal};

impl SettingsModal {
    pub(super) fn render_git_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
        let s = i18n::strings(self.appearance.locale).settings;
        let g = &self.config.git;
        let init_batch = g.initial_commit_batch;
        let page_size = g.commit_page_size;
        let debounce = g.watch_debounce_ms;
        let max_diff_bytes = g.max_diff_file_bytes;
        let diff_label = if max_diff_bytes >= 1024 * 1024 {
            format!("{:.1} MiB", max_diff_bytes as f64 / (1024.0 * 1024.0))
        } else {
            format!("{} KiB", max_diff_bytes / 1024)
        };

        div().flex().flex_col().gap_5().child(
            section_block(s.git_perf_title, s.git_perf_desc, c)
                .child(
                    setting_row(s.initial_commit_batch_label, s.initial_commit_batch_desc, c)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(stepper_btn("git-init-dec", "−", c).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.config.git.initial_commit_batch = this
                                            .config
                                            .git
                                            .initial_commit_batch
                                            .saturating_sub(100)
                                            .max(100);
                                        this.emit_change(false, None, cx);
                                    },
                                )))
                                .child(
                                    div()
                                        .min_w(px(self.appearance.scale(62.0)))
                                        .px_1()
                                        .whitespace_nowrap()
                                        .text_center()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(c.foreground))
                                        .child(format!("{init_batch}")),
                                )
                                .child(stepper_btn("git-init-inc", "+", c).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.config.git.initial_commit_batch =
                                            (this.config.git.initial_commit_batch + 100).min(5_000);
                                        this.emit_change(false, None, cx);
                                    },
                                ))),
                        ),
                )
                .child(
                    setting_row(s.commit_page_size_label, s.commit_page_size_desc, c).child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(stepper_btn("git-page-dec", "−", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.git.commit_page_size = this
                                        .config
                                        .git
                                        .commit_page_size
                                        .saturating_sub(250)
                                        .max(100);
                                    this.emit_change(false, None, cx);
                                },
                            )))
                            .child(
                                div()
                                    .min_w(px(self.appearance.scale(62.0)))
                                    .px_1()
                                    .whitespace_nowrap()
                                    .text_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(format!("{page_size}")),
                            )
                            .child(stepper_btn("git-page-inc", "+", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.git.commit_page_size =
                                        (this.config.git.commit_page_size + 250).min(5_000);
                                    this.emit_change(false, None, cx);
                                },
                            ))),
                    ),
                )
                .child(
                    setting_row(s.watch_debounce_label, s.watch_debounce_desc, c).child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(stepper_btn("git-deb-dec", "−", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.git.watch_debounce_ms = this
                                        .config
                                        .git
                                        .watch_debounce_ms
                                        .saturating_sub(50)
                                        .max(50);
                                    this.emit_change(true, None, cx);
                                },
                            )))
                            .child(
                                div()
                                    .min_w(px(self.appearance.scale(68.0)))
                                    .px_1()
                                    .whitespace_nowrap()
                                    .text_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(format!("{debounce} ms")),
                            )
                            .child(stepper_btn("git-deb-inc", "+", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.git.watch_debounce_ms =
                                        (this.config.git.watch_debounce_ms + 50).min(5_000);
                                    this.emit_change(true, None, cx);
                                },
                            ))),
                    ),
                )
                .child(
                    setting_row(s.max_diff_file_bytes_label, s.max_diff_file_bytes_desc, c).child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(stepper_btn("git-diff-dec", "−", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    let step = 512 * 1024;
                                    this.config.git.max_diff_file_bytes = this
                                        .config
                                        .git
                                        .max_diff_file_bytes
                                        .saturating_sub(step)
                                        .max(256 * 1024);
                                    this.emit_change(false, None, cx);
                                },
                            )))
                            .child(
                                div()
                                    .min_w(px(self.appearance.scale(74.0)))
                                    .px_1()
                                    .whitespace_nowrap()
                                    .text_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(diff_label),
                            )
                            .child(stepper_btn("git-diff-inc", "+", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    let step = 512 * 1024;
                                    this.config.git.max_diff_file_bytes =
                                        (this.config.git.max_diff_file_bytes + step)
                                            .min(50 * 1024 * 1024);
                                    this.emit_change(false, None, cx);
                                },
                            ))),
                    ),
                ),
        )
    }
}
