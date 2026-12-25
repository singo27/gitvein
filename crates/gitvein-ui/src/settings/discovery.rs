//! Discovery & exclusion settings section (`max_depth`, `max_dirs`, `follow_symlinks`, global excludes).

use gitvein_config::DEFAULT_EXCLUDE_DIRS;
use gpui::{div, prelude::*, px, rgb, Context, IntoElement, Window};
use gpui_component::input::Input;
use gpui_component::Sizable as _;

use super::{
    action_btn, chip_tag, section_block, seg_button, setting_row, stepper_btn, SettingsModal,
};

impl SettingsModal {
    pub(super) fn add_global_exclude_from_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let val = self
            .global_exclude_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if val.is_empty() {
            return;
        }
        self.global_exclude_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        if !self.config.discovery.exclude_dirs.iter().any(|d| d == &val) {
            self.config.discovery.exclude_dirs.push(val);
            self.emit_change(true, None, cx);
        }
    }

    pub(super) fn render_discovery_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
        let d = &self.config.discovery;
        let max_depth = d.max_depth;
        let max_dirs = d.max_dirs;
        let follow_symlinks = d.follow_symlinks;
        let excludes = d.exclude_dirs.clone();

        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                section_block(
                    "递归多仓发现策略",
                    "控制有界 BFS 扫描嵌套 Git 仓库的深度、上限与符号链接策略",
                    c,
                )
                .child(
                    setting_row(
                        "最大扫描深度 (max_depth)",
                        "发现 .git 后继续下探的最大层级（1–12）",
                        c,
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(stepper_btn("disc-depth-dec", "−", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.discovery.max_depth =
                                        this.config.discovery.max_depth.saturating_sub(1).max(1);
                                    this.emit_change(true, None, cx);
                                },
                            )))
                            .child(
                                div()
                                    .w(px(48.0))
                                    .text_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(format!("{max_depth} 层")),
                            )
                            .child(stepper_btn("disc-depth-inc", "+", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.discovery.max_depth =
                                        (this.config.discovery.max_depth + 1).min(12);
                                    this.emit_change(true, None, cx);
                                },
                            ))),
                    ),
                )
                .child(
                    setting_row(
                        "最大遍历目录数 (max_dirs)",
                        "单次扫描超过上限时提前截断保护性能",
                        c,
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(stepper_btn("disc-dirs-dec", "−", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.discovery.max_dirs =
                                        this.config.discovery.max_dirs.saturating_sub(500).max(500);
                                    this.emit_change(true, None, cx);
                                },
                            )))
                            .child(
                                div()
                                    .w(px(64.0))
                                    .text_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(format!("{max_dirs}")),
                            )
                            .child(stepper_btn("disc-dirs-inc", "+", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.discovery.max_dirs =
                                        (this.config.discovery.max_dirs + 500).min(100_000);
                                    this.emit_change(true, None, cx);
                                },
                            ))),
                    ),
                )
                .child(
                    setting_row(
                        "跟随符号链接 (follow_symlinks)",
                        "默认关闭以防止循环软链导致扫描膨胀",
                        c,
                    )
                    .child(
                        seg_button(
                            "disc-symlinks",
                            if follow_symlinks {
                                "已开启"
                            } else {
                                "已关闭"
                            },
                            follow_symlinks,
                            c,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.config.discovery.follow_symlinks =
                                !this.config.discovery.follow_symlinks;
                            this.emit_change(true, None, cx);
                        })),
                    ),
                ),
            )
            .child(
                section_block(
                    "全局排除目录 (exclude_dirs)",
                    "命中目录将跳过文件树、仓库发现与文件监听（点击标签即可移除）",
                    c,
                )
                .child(div().flex().flex_wrap().gap_1p5().children(
                    excludes.into_iter().enumerate().map(|(i, dir)| {
                        chip_tag(("glob-excl", i), dir, c).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if i < this.config.discovery.exclude_dirs.len() {
                                    this.config.discovery.exclude_dirs.remove(i);
                                    this.emit_change(true, None, cx);
                                }
                            },
                        ))
                    }),
                ))
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.global_exclude_input).small()),
                        )
                        .child(
                            action_btn("glob-excl-add", "+ 添加", c).on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.add_global_exclude_from_input(window, cx);
                                },
                            )),
                        )
                        .child(
                            action_btn("glob-excl-reset", "恢复默认", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.discovery.exclude_dirs = DEFAULT_EXCLUDE_DIRS
                                        .iter()
                                        .map(|s| (*s).to_string())
                                        .collect();
                                    this.emit_change(true, None, cx);
                                },
                            )),
                        ),
                ),
            )
    }
}
