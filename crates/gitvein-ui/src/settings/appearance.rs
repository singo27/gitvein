//! Appearance & theme settings section (theme mode, presets, scale, fonts, density, layout).

use gitvein_config::{
    DiffMode, InspectorPos, Locale, ThemeMode, ThemePreset, UiDensity, DEFAULT_UI_SCALE,
    MAX_UI_SCALE, MIN_UI_SCALE, UI_SCALE_STEP,
};
use gpui::{div, prelude::*, px, rgb, Context, IntoElement};
use gpui_component::input::Input;
use gpui_component::Sizable as _;

use crate::theme::GitVeinColors;

use super::{action_btn, section_block, seg_button, setting_row, stepper_btn, SettingsModal};

impl SettingsModal {
    pub(super) fn commit_font_inputs(&mut self, cx: &mut Context<Self>) {
        let ui_val = self.ui_font_input.read(cx).value().trim().to_string();
        let mono_val = self.mono_font_input.read(cx).value().trim().to_string();
        let new_ui = (!ui_val.is_empty()).then_some(ui_val);
        let new_mono = (!mono_val.is_empty()).then_some(mono_val);
        if self.config.ui.ui_font_family != new_ui || self.config.ui.font_family != new_mono {
            self.config.ui.ui_font_family = new_ui;
            self.config.ui.font_family = new_mono;
            self.emit_change(false, None, cx);
        }
    }

    pub(super) fn render_appearance_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let app = &self.appearance;
        let c = app.colors;
        let is_dark_preview = c.is_dark;
        let current_mode = self.config.ui.theme;
        let current_locale = self.config.ui.locale;
        let current_preset = self.config.ui.theme_preset;
        let current_density = self.config.ui.density;
        let ui_scale_pct = (self.config.ui.ui_scale * 100.0).round() as i32;
        let font_size = self.config.ui.font_size;
        let effective_code_px = app.effective_code_px;
        let diff_mode = self.config.ui.default_diff_mode;
        let inspector_pos = self.config.ui.default_inspector_pos;
        let preset_card_w = app.scale(142.0);
        let zoom_hint = if cfg!(target_os = "macos") {
            "整窗等比缩放（快捷键 ⌘= / ⌘- / ⌘0）"
        } else {
            "整窗等比缩放（快捷键 Ctrl+= / Ctrl+- / Ctrl+0）"
        };
        let code_size_label = if ui_scale_pct == 100 {
            format!("{font_size:.0} px")
        } else {
            format!("{font_size:.0} px → {effective_code_px:.0} px")
        };

        div()
            .flex()
            .flex_col()
            .gap_5()
            // 1. Theme mode (Dark / Light / System)
            .child(
                section_block(
                    "外观模式",
                    "选择暗色、亮色或自动跟随操作系统外观实时切换",
                    c,
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .children(
                            [
                                (ThemeMode::Dark, "暗色 Dark"),
                                (ThemeMode::Light, "亮色 Light"),
                                (ThemeMode::System, "跟随系统 System"),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (mode, label))| {
                                let active = current_mode == mode;
                                seg_button(("set-theme-mode", i), label, active, c).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if this.config.ui.theme != mode {
                                            this.config.ui.theme = mode;
                                            this.emit_change(false, None, cx);
                                        }
                                    }),
                                )
                            }),
                        ),
                ),
            )
            // 1b. Interface language (Locale)
            .child(
                section_block(
                    "界面语言",
                    "切换界面显示语言（简体中文 / English）",
                    c,
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .children(Locale::ALL.into_iter().enumerate().map(|(i, locale)| {
                            let active = current_locale == locale;
                            seg_button(("set-ui-locale", i), locale.display_name(), active, c)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.config.ui.locale != locale {
                                        this.config.ui.locale = locale;
                                        this.emit_change(false, None, cx);
                                    }
                                }))
                        })),
                ),
            )
            // 2. Theme preset swatches (2x4 grid)
            .child(
                section_block(
                    "配色主题预设",
                    "每套主题均内置暗色与亮色两套高对比度调色板，同步驱动界面、编辑器与 Git Graph 泳道",
                    c,
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(ThemePreset::ALL.into_iter().enumerate().map(|(i, preset)| {
                            let pal = GitVeinColors::for_preset(preset, is_dark_preview);
                            let selected = current_preset == preset;
                            div()
                                .id(("theme-preset-card", i))
                                .w(px(preset_card_w))
                                .p_2()
                                .rounded(px(7.0))
                                .bg(rgb(pal.background))
                                .border_1()
                                .border_color(if selected {
                                    rgb(c.primary)
                                } else {
                                    rgb(pal.border)
                                })
                                .hover(move |s| s.border_color(rgb(c.primary)))
                                .cursor_pointer()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.config.ui.theme_preset != preset {
                                        this.config.ui.theme_preset = preset;
                                        this.emit_change(false, None, cx);
                                    }
                                }))
                                .child(
                                    // Mini window preview strip
                                    div()
                                        .w_full()
                                        .h(px(26.0))
                                        .rounded(px(4.0))
                                        .overflow_hidden()
                                        .border_1()
                                        .border_color(rgb(pal.border))
                                        .flex()
                                        .child(div().w(px(28.0)).h_full().bg(rgb(pal.sidebar)))
                                        .child(
                                            div()
                                                .flex_1()
                                                .h_full()
                                                .bg(rgb(pal.card))
                                                .px_1p5()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .children(pal.graph_colors.iter().take(4).map(
                                                    |&gc| {
                                                        div()
                                                            .size(px(7.0))
                                                            .rounded_full()
                                                            .bg(rgb(gc))
                                                    },
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .text_xs()
                                        .child(
                                            div()
                                                .font_weight(if selected {
                                                    gpui::FontWeight::SEMIBOLD
                                                } else {
                                                    gpui::FontWeight::MEDIUM
                                                })
                                                .text_color(rgb(pal.foreground))
                                                .child(preset.display_name()),
                                        )
                                        .when(selected, |d| {
                                            d.child(
                                                div()
                                                    .text_color(rgb(pal.primary))
                                                    .font_weight(gpui::FontWeight::BOLD)
                                                    .child("✓"),
                                            )
                                        }),
                                )
                        })),
                ),
            )
            // 3. UI Scale, Typography & Density
            .child(
                section_block(
                    "UI 缩放、字号与界面密度",
                    "UI 缩放等比缩放整窗界面与代码；代码字号独立控制编辑器、Diff 与 Markdown 基准大小",
                    c,
                )
                .child(
                    setting_row("全局 UI 缩放 (ui_scale)", zoom_hint, c).child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(stepper_btn("scale-dec", "−", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    let next = ((this.config.ui.ui_scale - UI_SCALE_STEP) * 100.0)
                                        .round()
                                        / 100.0;
                                    this.config.ui.ui_scale = next.clamp(MIN_UI_SCALE, MAX_UI_SCALE);
                                    this.emit_change(false, None, cx);
                                },
                            )))
                            .child(
                                div()
                                    .w(px(app.scale(54.0)))
                                    .text_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(format!("{ui_scale_pct}%")),
                            )
                            .child(stepper_btn("scale-inc", "+", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    let next = ((this.config.ui.ui_scale + UI_SCALE_STEP) * 100.0)
                                        .round()
                                        / 100.0;
                                    this.config.ui.ui_scale = next.clamp(MIN_UI_SCALE, MAX_UI_SCALE);
                                    this.emit_change(false, None, cx);
                                },
                            )))
                            .when(ui_scale_pct != 100, |d| {
                                d.child(action_btn("scale-reset", "重置 100%", c).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.config.ui.ui_scale = DEFAULT_UI_SCALE;
                                        this.emit_change(false, None, cx);
                                    }),
                                ))
                            }),
                    ),
                )
                .child(
                    setting_row(
                        "代码 / Diff 基准字号 (font_size)",
                        "基准 10–24 px，实际渲染按当前 UI 缩放比例联动",
                        c,
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(stepper_btn("font-dec", "−", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.ui.font_size =
                                        (this.config.ui.font_size - 1.0).clamp(10.0, 24.0);
                                    this.emit_change(false, None, cx);
                                },
                            )))
                            .child(
                                div()
                                    .min_w(px(app.scale(56.0)))
                                    .px_1()
                                    .text_center()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(code_size_label),
                            )
                            .child(stepper_btn("font-inc", "+", c).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.config.ui.font_size =
                                        (this.config.ui.font_size + 1.0).clamp(10.0, 24.0);
                                    this.emit_change(false, None, cx);
                                },
                            ))),
                    ),
                )
                .child(
                    setting_row("列表行高密度", "控制文件树与 Commit 图谱列表行距疏密", c)
                        .child(
                            div().flex().items_center().gap_1p5().children(
                                UiDensity::ALL.into_iter().enumerate().map(|(i, d)| {
                                    seg_button(
                                        ("set-density", i),
                                        d.display_name(),
                                        current_density == d,
                                        c,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if this.config.ui.density != d {
                                                this.config.ui.density = d;
                                                this.emit_change(false, None, cx);
                                            }
                                        },
                                    ))
                                }),
                            ),
                        ),
                )
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(96.0))
                                        .text_xs()
                                        .text_color(rgb(c.muted_foreground))
                                        .child("等宽字体"),
                                )
                                .child(div().flex_1().child(Input::new(&self.mono_font_input).small()))
                                .child(
                                    action_btn("apply-mono-font", "应用", c).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.commit_font_inputs(cx);
                                        },
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(96.0))
                                        .text_xs()
                                        .text_color(rgb(c.muted_foreground))
                                        .child("界面字体"),
                                )
                                .child(div().flex_1().child(Input::new(&self.ui_font_input).small()))
                                .child(
                                    action_btn("apply-ui-font", "应用", c).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.commit_font_inputs(cx);
                                        },
                                    )),
                                ),
                        ),
                ),
            )
            // 4. Default Diff & Inspector layout
            .child(
                section_block(
                    "Git Graph 默认布局",
                    "设置新打开仓库视图的默认 Diff 展示方式与提交详情面板停靠位置",
                    c,
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(c.muted_foreground))
                                        .child("Diff 模式"),
                                )
                                .child(
                                    seg_button(
                                        "diff-side",
                                        "并排 Side-by-Side",
                                        diff_mode == DiffMode::SideBySide,
                                        c,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.config.ui.default_diff_mode = DiffMode::SideBySide;
                                        this.emit_change(false, None, cx);
                                    })),
                                )
                                .child(
                                    seg_button(
                                        "diff-inline",
                                        "行内 Inline",
                                        diff_mode == DiffMode::Inline,
                                        c,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.config.ui.default_diff_mode = DiffMode::Inline;
                                        this.emit_change(false, None, cx);
                                    })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(c.muted_foreground))
                                        .child("详情位置"),
                                )
                                .child(
                                    seg_button(
                                        "insp-bottom",
                                        "底部",
                                        inspector_pos == InspectorPos::Bottom,
                                        c,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.config.ui.default_inspector_pos = InspectorPos::Bottom;
                                        this.emit_change(false, None, cx);
                                    })),
                                )
                                .child(
                                    seg_button(
                                        "insp-right",
                                        "右侧",
                                        inspector_pos == InspectorPos::Right,
                                        c,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.config.ui.default_inspector_pos = InspectorPos::Right;
                                        this.emit_change(false, None, cx);
                                    })),
                                ),
                        ),
                ),
            )
    }
}
