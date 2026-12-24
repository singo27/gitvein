//! Modal Settings Center (`SettingsModal`) for visual theme, appearance, workspace,
//! discovery, and Git preference management backed directly by `config.toml`.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use gitvein_config::{
    AppConfig, DEFAULT_EXCLUDE_DIRS, DEFAULT_UI_SCALE, DiffMode, InspectorPos, MAX_UI_SCALE,
    MIN_UI_SCALE, ThemeMode, ThemePreset, UI_SCALE_STEP, UiDensity, WorkspaceConfig,
    shorten_home_path,
};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    MouseButton, PathPromptOptions, Render, ScrollHandle, Subscription, Window, div, prelude::*,
    px, rems, rgb,
};
use gpui_component::Sizable as _;
use gpui_component::input::{Input, InputEvent, InputState};

use crate::theme::{AppearanceSettings, GitVeinColors};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Workspaces,
    Discovery,
    Git,
    Advanced,
}

impl SettingsSection {
    const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Workspaces,
        Self::Discovery,
        Self::Git,
        Self::Advanced,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "外观与主题",
            Self::Workspaces => "工作区管理",
            Self::Discovery => "扫描与排除",
            Self::Git => "Git 与性能",
            Self::Advanced => "高级与关于",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::Appearance => "◐",
            Self::Workspaces => "▤",
            Self::Discovery => "⌕",
            Self::Git => "⎇",
            Self::Advanced => "⚙",
        }
    }
}

#[derive(Debug, Clone)]
pub enum SettingsEvent {
    ConfigChanged {
        config: Box<AppConfig>,
        reload_active_workspace: bool,
        activate_workspace_id: Option<String>,
    },
    OpenRawConfig,
    ReloadFromDisk,
    Close,
}

pub struct SettingsModal {
    section: SettingsSection,
    config: AppConfig,
    config_path: PathBuf,
    state_path: PathBuf,
    appearance: AppearanceSettings,
    selected_ws_idx: Option<usize>,

    ui_font_input: Entity<InputState>,
    mono_font_input: Entity<InputState>,
    global_exclude_input: Entity<InputState>,
    ws_name_input: Entity<InputState>,
    ws_short_input: Entity<InputState>,
    ws_exclude_input: Entity<InputState>,

    scroll_handle: ScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsModal {}

impl Focusable for SettingsModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SettingsModal {
    pub fn new(
        initial_section: SettingsSection,
        config: AppConfig,
        config_path: PathBuf,
        state_path: PathBuf,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected_ws_idx = (!config.workspaces.is_empty()).then_some(0);

        let ui_font_init = config.ui.ui_font_family.clone().unwrap_or_default();
        let ui_font_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("系统默认 UI 字体（留空使用默认）");
            s.set_value(ui_font_init, window, cx);
            s
        });

        let mono_font_init = config.ui.font_family.clone().unwrap_or_default();
        let mono_font_input = cx.new(|cx| {
            let mut s =
                InputState::new(window, cx).placeholder("等宽字体，如 Menlo / JetBrains Mono");
            s.set_value(mono_font_init, window, cx);
            s
        });

        let global_exclude_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入目录名后回车追加（如 logs）...")
        });

        let (ws_name_init, ws_short_init) = config
            .workspaces
            .first()
            .map(|w| (w.name.clone(), w.short_label.clone().unwrap_or_default()))
            .unwrap_or_default();

        let ws_name_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("工作区名称");
            s.set_value(ws_name_init, window, cx);
            s
        });
        let ws_short_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("2字符缩写（可选）");
            s.set_value(ws_short_init, window, cx);
            s
        });
        let ws_exclude_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("该工作区额外排除目录（回车添加）...")
        });

        let sub_ui_font = cx.subscribe_in(&ui_font_input, window, |this, _, ev, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.commit_font_inputs(cx);
            }
        });
        let sub_mono_font = cx.subscribe_in(&mono_font_input, window, |this, _, ev, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.commit_font_inputs(cx);
            }
        });
        let sub_global_excl =
            cx.subscribe_in(&global_exclude_input, window, |this, _, ev, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_global_exclude_from_input(window, cx);
                }
            });
        let sub_ws_name = cx.subscribe_in(&ws_name_input, window, |this, _, ev, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.commit_selected_workspace_meta(cx);
            }
        });
        let sub_ws_short = cx.subscribe_in(&ws_short_input, window, |this, _, ev, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.commit_selected_workspace_meta(cx);
            }
        });
        let sub_ws_excl = cx.subscribe_in(&ws_exclude_input, window, |this, _, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.add_workspace_exclude_from_input(window, cx);
            }
        });

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        Self {
            section: initial_section,
            config,
            config_path,
            state_path,
            appearance,
            selected_ws_idx,
            ui_font_input,
            mono_font_input,
            global_exclude_input,
            ws_name_input,
            ws_short_input,
            ws_exclude_input,
            scroll_handle: ScrollHandle::new(),
            focus_handle,
            _subscriptions: vec![
                sub_ui_font,
                sub_mono_font,
                sub_global_excl,
                sub_ws_name,
                sub_ws_short,
                sub_ws_excl,
            ],
        }
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.appearance = appearance;
        cx.notify();
    }

    pub fn sync_config(
        &mut self,
        config: AppConfig,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config = config;
        self.appearance = appearance;
        if let Some(idx) = self.selected_ws_idx {
            if idx >= self.config.workspaces.len() {
                self.selected_ws_idx = (!self.config.workspaces.is_empty()).then_some(0);
            }
        } else if !self.config.workspaces.is_empty() {
            self.selected_ws_idx = Some(0);
        }
        self.sync_inputs_from_config(window, cx);
        cx.notify();
    }

    fn sync_inputs_from_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ui_f = self.config.ui.ui_font_family.clone().unwrap_or_default();
        self.ui_font_input
            .update(cx, |inp, cx| inp.set_value(ui_f, window, cx));
        let mono_f = self.config.ui.font_family.clone().unwrap_or_default();
        self.mono_font_input
            .update(cx, |inp, cx| inp.set_value(mono_f, window, cx));
        self.sync_workspace_inputs(window, cx);
    }

    fn sync_workspace_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (name, short) = self
            .selected_ws_idx
            .and_then(|i| self.config.workspaces.get(i))
            .map(|w| (w.name.clone(), w.short_label.clone().unwrap_or_default()))
            .unwrap_or_default();
        self.ws_name_input
            .update(cx, |inp, cx| inp.set_value(name, window, cx));
        self.ws_short_input
            .update(cx, |inp, cx| inp.set_value(short, window, cx));
        self.ws_exclude_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
    }

    fn emit_change(
        &mut self,
        reload_active_workspace: bool,
        activate_workspace_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.config.sanitize();
        cx.emit(SettingsEvent::ConfigChanged {
            config: Box::new(self.config.clone()),
            reload_active_workspace,
            activate_workspace_id,
        });
        cx.notify();
    }

    fn commit_font_inputs(&mut self, cx: &mut Context<Self>) {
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

    fn commit_selected_workspace_meta(&mut self, cx: &mut Context<Self>) {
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

    fn add_global_exclude_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn add_workspace_exclude_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("选择工作区文件夹".into()),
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
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 VS Code .code-workspace 文件".into()),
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
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("选择要追加的根目录".into()),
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
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("绑定 .code-workspace 文件".into()),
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
        });
        id
    }

    /* ---------- Section Renderers ---------- */

    fn render_appearance_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let app = &self.appearance;
        let c = app.colors;
        let is_dark_preview = c.is_dark;
        let current_mode = self.config.ui.theme;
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

    fn render_workspaces_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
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
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .child(format!("已配置工作区 ({ws_count})")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(c.muted_foreground))
                                    .child("排序直接对应 Cmd/Ctrl + 1..9 快速切换快捷键"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                primary_btn("ws-add-folder", "+ 添加文件夹", c).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.prompt_add_folder_workspace(window, cx);
                                    }),
                                ),
                            )
                            .child(
                                action_btn("ws-add-codews", "+ 导入 .code-workspace", c).on_click(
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
                    .child("暂无工作区。点击上方「+ 添加文件夹」或「+ 导入 .code-workspace」即可开始。")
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
                                if cfg!(target_os = "macos") { "⌘" } else { "^" },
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
                                            .bg(if is_sel {
                                                rgb(c.primary)
                                            } else {
                                                rgb(c.card)
                                            })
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
                                    .child(stepper_btn(("ws-up", i), "↑", c).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.move_workspace(i, -1, cx);
                                        }),
                                    ))
                                    .child(stepper_btn(("ws-dn", i), "↓", c).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.move_workspace(i, 1, cx);
                                        }),
                                    ))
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
                                            .child("删除"),
                                    ),
                            )
                    }))
                    .into_any_element()
            })
            // Selected workspace inline detail editor
            .when_some(selected_ws.zip(selected_idx), |this, (ws, idx)| {
                this.child(
                    section_block(
                        "编辑选中工作区",
                        "修改名称、2 字符徽标、多根目录、.code-workspace 绑定或专属扫描规则",
                        c,
                    )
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
                                            .child("显示名称"),
                                    )
                                    .child(Input::new(&self.ws_name_input).small()),
                            )
                            .child(
                                div()
                                    .w(px(140.0))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(c.muted_foreground))
                                            .child("左侧 2 字符缩写"),
                                    )
                                    .child(Input::new(&self.ws_short_input).small()),
                            )
                            .child(
                                div()
                                    .pt(px(18.0))
                                    .child(action_btn("ws-save-meta", "应用", c).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.commit_selected_workspace_meta(cx);
                                        }),
                                    )),
                            ),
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
                                            .child("根目录列表 (roots)"),
                                    )
                                    .child(
                                        action_btn("ws-append-root", "+ 追加目录", c).on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.prompt_append_root_to_selected(window, cx);
                                            }),
                                        ),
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
                                            .hover(move |s| s.text_color(rgb(c.error)))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(w) = this.config.workspaces.get_mut(idx)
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
                                            .child(".code-workspace 绑定"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(c.foreground))
                                            .truncate()
                                            .child(
                                                ws.code_workspace
                                                    .clone()
                                                    .unwrap_or_else(|| "（未绑定）".to_string()),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(action_btn("ws-pick-cw", "选择", c).on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.prompt_set_code_workspace_for_selected(window, cx);
                                        }),
                                    ))
                                    .when(ws.code_workspace.is_some(), |d| {
                                        d.child(action_btn("ws-clear-cw", "清除", c).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(w) = this.config.workspaces.get_mut(idx)
                                                {
                                                    w.code_workspace = None;
                                                    this.emit_change(true, None, cx);
                                                }
                                            }),
                                        ))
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
                                    .child("嵌套扫描深度覆盖 (max_depth)"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(stepper_btn("ws-depth-dec", "−", c).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let global_d = this.config.discovery.max_depth;
                                            if let Some(w) = this.config.workspaces.get_mut(idx) {
                                                let cur = w.max_depth.unwrap_or(global_d);
                                                w.max_depth = Some(cur.saturating_sub(1).max(1));
                                                this.emit_change(true, None, cx);
                                            }
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .min_w(px(64.0))
                                            .text_center()
                                            .text_xs()
                                            .text_color(rgb(c.foreground))
                                            .child(
                                                ws.max_depth
                                                    .map(|d| format!("{d} 层"))
                                                    .unwrap_or_else(|| "跟随全局".to_string()),
                                            ),
                                    )
                                    .child(stepper_btn("ws-depth-inc", "+", c).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let global_d = this.config.discovery.max_depth;
                                            if let Some(w) = this.config.workspaces.get_mut(idx) {
                                                let cur = w.max_depth.unwrap_or(global_d);
                                                w.max_depth = Some((cur + 1).min(12));
                                                this.emit_change(true, None, cx);
                                            }
                                        }),
                                    ))
                                    .when(ws.max_depth.is_some(), |d| {
                                        d.child(action_btn("ws-depth-reset", "跟随全局", c).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(w) = this.config.workspaces.get_mut(idx)
                                                {
                                                    w.max_depth = None;
                                                    this.emit_change(true, None, cx);
                                                }
                                            }),
                                        ))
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
                                    .child("工作区额外排除目录"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(ws.exclude_dirs.iter().enumerate().map(|(ei, dir)| {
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
                                    })),
                            )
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
                                    .child(action_btn("ws-excl-add", "+ 添加", c).on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.add_workspace_exclude_from_input(window, cx);
                                        }),
                                    )),
                            ),
                    ),
                )
            })
    }

    fn render_discovery_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                            if follow_symlinks { "已开启" } else { "已关闭" },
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
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1p5()
                        .children(excludes.into_iter().enumerate().map(|(i, dir)| {
                            chip_tag(("glob-excl", i), dir, c).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if i < this.config.discovery.exclude_dirs.len() {
                                        this.config.discovery.exclude_dirs.remove(i);
                                        this.emit_change(true, None, cx);
                                    }
                                },
                            ))
                        })),
                )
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
                        .child(action_btn("glob-excl-add", "+ 添加", c).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.add_global_exclude_from_input(window, cx);
                            },
                        )))
                        .child(action_btn("glob-excl-reset", "恢复默认", c).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.config.discovery.exclude_dirs = DEFAULT_EXCLUDE_DIRS
                                    .iter()
                                    .map(|s| (*s).to_string())
                                    .collect();
                                this.emit_change(true, None, cx);
                            },
                        ))),
                ),
            )
    }

    fn render_git_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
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
            section_block(
                "只读 Git 引擎与性能保护",
                "调节提交历史分页批次、文件系统防抖窗口与大文件 Diff 安全阈值",
                c,
            )
            .child(
                setting_row(
                    "首批加载提交数 (initial_commit_batch)",
                    "打开仓库 Git Graph 时首次读取的提交条数",
                    c,
                )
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
                                .w(px(60.0))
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
                setting_row(
                    "单次翻页加载数 (commit_page_size)",
                    "点击「加载更多」时追加读取的提交条数",
                    c,
                )
                .child(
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
                                .w(px(60.0))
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
                setting_row(
                    "文件监听防抖间隔 (watch_debounce_ms)",
                    "合并外部文件与 .git 变动的防抖毫秒数",
                    c,
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(stepper_btn("git-deb-dec", "−", c).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.config.git.watch_debounce_ms =
                                    this.config.git.watch_debounce_ms.saturating_sub(50).max(50);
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
                setting_row(
                    "Diff 大文件跳过上限 (max_diff_file_bytes)",
                    "超出阈值的单文件自动拦截，保护界面帧率",
                    c,
                )
                .child(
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
                                .w(px(68.0))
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

    fn render_advanced_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
        let cfg_display = self.config_path.display().to_string();
        let state_display = self.state_path.display().to_string();
        let symlink_target = fs::symlink_metadata(&self.config_path)
            .ok()
            .filter(|m| m.file_type().is_symlink())
            .and_then(|_| fs::read_link(&self.config_path).ok())
            .map(|p| p.display().to_string());

        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                section_block(
                    "配置文件与会话态（零仓库污染）",
                    "所有设置改动会以原子方式写回 config.toml，并在软链接场景下保留原软链结构",
                    c,
                )
                .child(
                    div()
                        .p_2p5()
                        .rounded(px(6.0))
                        .bg(rgb(c.background))
                        .border_1()
                        .border_color(rgb(c.border))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .text_xs()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(82.0))
                                        .text_color(rgb(c.muted_foreground))
                                        .child("config.toml"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(rgb(c.foreground))
                                        .child(cfg_display),
                                ),
                        )
                        .when_some(symlink_target, |d, target| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(82.0))
                                            .text_color(rgb(c.success))
                                            .child("软链接目标"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(rgb(c.success))
                                            .child(target),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(82.0))
                                        .text_color(rgb(c.muted_foreground))
                                        .child("state.json"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(rgb(c.foreground))
                                        .child(state_display),
                                ),
                        ),
                )
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            action_btn("adv-open-toml", "在编辑器中打开 config.toml", c).on_click(
                                cx.listener(|_, _, _, cx| {
                                    cx.emit(SettingsEvent::OpenRawConfig);
                                }),
                            ),
                        )
                        .child(
                            action_btn("adv-reload-disk", "从磁盘重新加载", c).on_click(
                                cx.listener(|_, _, _, cx| {
                                    cx.emit(SettingsEvent::ReloadFromDisk);
                                }),
                            ),
                        )
                        .child(
                            action_btn("adv-reset-prefs", "恢复默认偏好（保留工作区）", c)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.config.reset_preferences_keep_workspaces();
                                    this.sync_inputs_from_config(window, cx);
                                    this.emit_change(true, None, cx);
                                })),
                        ),
                ),
            )
            .child(
                section_block(
                    "关于 GitVein",
                    "纯 Rust 原生 GPU 加速多工作区 Git Graph 与轻量文档工作台",
                    c,
                )
                .child(
                    div()
                        .p_2p5()
                        .rounded(px(6.0))
                        .bg(rgb(c.background))
                        .border_1()
                        .border_color(rgb(c.border))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_xs()
                        .text_color(rgb(c.muted_foreground))
                        .child(format!(
                            "版本：v{}  ·  平台：{}/{}",
                            env!("CARGO_PKG_VERSION"),
                            std::env::consts::OS,
                            std::env::consts::ARCH
                        ))
                        .child("引擎：GPUI + gpui-component + git-graph-core (gix 只读)")
                        .child("协议：Dual-licensed under Apache-2.0 OR MIT"),
                ),
            )
    }
}

impl Render for SettingsModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
        let active_section = self.section;

        let body = match active_section {
            SettingsSection::Appearance => self.render_appearance_section(cx).into_any_element(),
            SettingsSection::Workspaces => self.render_workspaces_section(cx).into_any_element(),
            SettingsSection::Discovery => self.render_discovery_section(cx).into_any_element(),
            SettingsSection::Git => self.render_git_section(cx).into_any_element(),
            SettingsSection::Advanced => self.render_advanced_section(cx).into_any_element(),
        };

        div()
            .id("settings-modal-backdrop")
            .track_focus(&self.focus_handle)
            .absolute()
            .inset_0()
            .bg(GitVeinColors::with_alpha(c.background, 0.72))
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)),
            )
            .capture_key_down(cx.listener(|_, ev: &gpui::KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(SettingsEvent::Close);
                    cx.stop_propagation();
                    window.prevent_default();
                }
            }))
            .child(
                div()
                    .id("settings-modal-card")
                    .w(px(self.appearance.scale(820.0)))
                    .max_w(gpui::relative(0.94))
                    .h(px(self.appearance.scale(600.0)))
                    .max_h(gpui::relative(0.88))
                    .rounded(px(10.0))
                    .bg(rgb(c.card))
                    .border_1()
                    .border_color(rgb(c.border))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Header
                    .child(
                        div()
                            .h(px(self.appearance.scale(44.0)))
                            .flex_shrink_0()
                            .px_4()
                            .bg(rgb(c.sidebar))
                            .border_b_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(c.foreground))
                                            .child("设置中心"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(c.muted_foreground))
                                            .child("即时生效 · 自动保存"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        action_btn("hdr-open-toml", "编辑 config.toml", c)
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(SettingsEvent::OpenRawConfig);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("settings-close-x")
                                            .size(px(26.0))
                                            .rounded(px(5.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(rgb(c.muted_foreground))
                                            .hover(move |s| {
                                                s.bg(rgb(c.accent)).text_color(rgb(c.foreground))
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.emit(SettingsEvent::Close);
                                            }))
                                            .child("×"),
                                    ),
                            ),
                    )
                    // Main split: left category nav + right scrollable content
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .overflow_hidden()
                            .child(
                                div()
                                    .w(px(self.appearance.scale(176.0)))
                                    .flex_shrink_0()
                                    .h_full()
                                    .bg(rgb(c.sidebar))
                                    .border_r_1()
                                    .border_color(rgb(c.border))
                                    .p_2()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .children(SettingsSection::ALL.into_iter().enumerate().map(
                                        |(i, sec)| {
                                            let is_active = sec == active_section;
                                            let nav_h = self.appearance.scale(32.0);
                                            div()
                                                .id(("settings-nav", i))
                                                .h(px(nav_h))
                                                .px_2p5()
                                                .rounded(px(6.0))
                                                .bg(if is_active {
                                                    GitVeinColors::with_alpha(c.primary, 0.18)
                                                } else {
                                                    gpui::transparent_black()
                                                })
                                                .border_1()
                                                .border_color(if is_active {
                                                    GitVeinColors::with_alpha(c.primary, 0.55)
                                                } else {
                                                    gpui::transparent_black()
                                                })
                                                .text_color(if is_active {
                                                    rgb(c.foreground)
                                                } else {
                                                    rgb(c.muted_foreground)
                                                })
                                                .hover(move |s| {
                                                    if !is_active {
                                                        s.bg(rgb(c.card))
                                                            .text_color(rgb(c.foreground))
                                                    } else {
                                                        s
                                                    }
                                                })
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .text_xs()
                                                .font_weight(if is_active {
                                                    gpui::FontWeight::SEMIBOLD
                                                } else {
                                                    gpui::FontWeight::NORMAL
                                                })
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.section = sec;
                                                    cx.notify();
                                                }))
                                                .child(sec.glyph())
                                                .child(sec.label())
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("settings-content-scroll")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll_handle)
                                    .p_5()
                                    .child(body),
                            ),
                    )
                    // Footer
                    .child(
                        div()
                            .h(px(self.appearance.scale(40.0)))
                            .flex_shrink_0()
                            .px_4()
                            .bg(rgb(c.sidebar))
                            .border_t_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(rgb(c.muted_foreground))
                                    .truncate()
                                    .child(format!("配置文件：{}", self.config_path.display())),
                            )
                            .child(
                                primary_btn("settings-done-btn", "完成", c).on_click(cx.listener(
                                    |_, _, _, cx| {
                                        cx.emit(SettingsEvent::Close);
                                    },
                                )),
                            ),
                    ),
            )
    }
}

/* ---------- Reusable Mini UI Primitives ---------- */

fn section_block(title: &'static str, subtitle: &'static str, c: GitVeinColors) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .pb_3()
        .border_b_1()
        .border_color(GitVeinColors::with_alpha(c.border, 0.55))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(c.foreground))
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(c.muted_foreground))
                        .child(subtitle),
                ),
        )
}

fn setting_row(title: &'static str, desc: &'static str, c: GitVeinColors) -> gpui::Div {
    div()
        .py_1p5()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(rems(0.8125))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(c.foreground))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(rems(0.6875))
                        .text_color(rgb(c.muted_foreground))
                        .child(desc),
                ),
        )
}

fn seg_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    active: bool,
    c: GitVeinColors,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .py_1()
        .px_2p5()
        .rounded(px(5.0))
        .border_1()
        .border_color(if active {
            rgb(c.primary)
        } else {
            rgb(c.border)
        })
        .bg(if active {
            GitVeinColors::with_alpha(c.primary, 0.2)
        } else {
            rgb(c.background).into()
        })
        .text_color(if active {
            rgb(c.foreground)
        } else {
            rgb(c.muted_foreground)
        })
        .hover(move |s| s.border_color(rgb(c.primary)).text_color(rgb(c.foreground)))
        .text_xs()
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::NORMAL
        })
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(label)
}

fn stepper_btn(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    c: GitVeinColors,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .min_w(rems(1.5))
        .h(rems(1.5))
        .rounded(px(4.0))
        .border_1()
        .border_color(rgb(c.border))
        .bg(rgb(c.background))
        .text_xs()
        .text_color(rgb(c.foreground))
        .hover(move |s| s.border_color(rgb(c.primary)).bg(rgb(c.accent)))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(label)
}

fn action_btn(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    c: GitVeinColors,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .py_1()
        .px_2p5()
        .rounded(px(5.0))
        .border_1()
        .border_color(rgb(c.border))
        .bg(rgb(c.background))
        .text_xs()
        .text_color(rgb(c.foreground))
        .hover(move |s| s.border_color(rgb(c.primary)).bg(rgb(c.accent)))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(label)
}

fn primary_btn(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    c: GitVeinColors,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .py_1()
        .px_3()
        .rounded(px(5.0))
        .bg(rgb(c.primary))
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(c.primary_foreground))
        .hover(move |s| s.opacity(0.9))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(label)
}

fn chip_tag(
    id: impl Into<gpui::ElementId>,
    label: String,
    c: GitVeinColors,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .py_0p5()
        .px_2()
        .rounded_full()
        .bg(rgb(c.background))
        .border_1()
        .border_color(rgb(c.border))
        .text_xs()
        .text_color(rgb(c.foreground))
        .hover(move |s| s.border_color(rgb(c.error)))
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .child(label)
        .child(div().text_color(rgb(c.muted_foreground)).child("×"))
}
