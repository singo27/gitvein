//! Modal Settings Center (`SettingsModal`) for visual theme, appearance, workspace,
//! discovery, and Git preference management backed directly by `config.toml`.

mod advanced;
mod appearance;
mod discovery;
mod git;
mod workspaces;

use std::path::PathBuf;

use gitvein_config::AppConfig;
use gpui::{
    div, prelude::*, px, rems, rgb, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, MouseButton, Pixels, Point, Render, ScrollHandle, Subscription, Window,
};
use gpui_component::input::{InputEvent, InputState};

use crate::i18n::{self, SettingsStrings};
use crate::theme::{AppearanceSettings, GitVeinColors};

pub use advanced::DiagnosticsSnapshot;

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

    fn label(self, s: &SettingsStrings) -> &'static str {
        match self {
            Self::Appearance => s.section_appearance,
            Self::Workspaces => s.section_workspaces,
            Self::Discovery => s.section_discovery,
            Self::Git => s.section_git,
            Self::Advanced => s.section_advanced,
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

/// Separate typed context menu request emitted by Settings Advanced path cards
/// (`config.toml`, `state.json`, symlink target) for `WorkbenchWindow`'s unified `ContextMenuHost`.
#[derive(Debug, Clone)]
pub struct SettingsPathContextMenuRequest {
    pub path: PathBuf,
    pub position: Point<Pixels>,
    pub is_symlink_target: bool,
}

pub struct SettingsModal {
    section: SettingsSection,
    config: AppConfig,
    config_path: PathBuf,
    state_path: PathBuf,
    cached_symlink_target: Option<PathBuf>,
    diagnostics: DiagnosticsSnapshot,
    diagnostics_feedback: Option<advanced::DiagnosticsFeedback>,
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
impl EventEmitter<SettingsPathContextMenuRequest> for SettingsModal {}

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
        let s = i18n::strings(appearance.locale).settings;

        let ui_font_init = config.ui.ui_font_family.clone().unwrap_or_default();
        let ui_font_input = cx.new(|cx| {
            let mut inp = InputState::new(window, cx).placeholder(s.ui_font_placeholder);
            inp.set_value(ui_font_init, window, cx);
            inp
        });

        let mono_font_init = config.ui.font_family.clone().unwrap_or_default();
        let mono_font_input = cx.new(|cx| {
            let mut inp = InputState::new(window, cx).placeholder(s.mono_font_placeholder);
            inp.set_value(mono_font_init, window, cx);
            inp
        });

        let global_exclude_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(s.global_exclude_placeholder));

        let (ws_name_init, ws_short_init) = config
            .workspaces
            .first()
            .map(|w| (w.name.clone(), w.short_label.clone().unwrap_or_default()))
            .unwrap_or_default();

        let ws_name_input = cx.new(|cx| {
            let mut inp = InputState::new(window, cx).placeholder(s.ws_name_placeholder);
            inp.set_value(ws_name_init, window, cx);
            inp
        });
        let ws_short_input = cx.new(|cx| {
            let mut inp = InputState::new(window, cx).placeholder(s.ws_short_placeholder);
            inp.set_value(ws_short_init, window, cx);
            inp
        });
        let ws_exclude_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(s.ws_exclude_placeholder));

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

        let diagnostics = DiagnosticsSnapshot::from_config(&config);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let modal = Self {
            section: initial_section,
            config,
            config_path,
            state_path,
            cached_symlink_target: None,
            diagnostics,
            diagnostics_feedback: None,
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
        };
        modal.refresh_symlink_target(window, cx);
        modal
    }

    pub fn set_appearance(
        &mut self,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let locale_changed = self.appearance.locale != appearance.locale;
        self.appearance = appearance;
        if locale_changed {
            self.sync_input_placeholders(window, cx);
        }
        cx.notify();
    }

    /// Injects live runtime telemetry (watcher mode, discovered repo count, cached Git engines)
    /// into the modal's privacy-safe diagnostics snapshot.
    pub fn set_diagnostics(&mut self, mut snapshot: DiagnosticsSnapshot, cx: &mut Context<Self>) {
        if self.cached_symlink_target.is_some() {
            snapshot.config_is_symlink = true;
        }
        self.diagnostics = snapshot;
        cx.notify();
    }

    /// Selects the workspace matching `workspace_id` in the Workspaces section and syncs inputs.
    pub fn select_workspace_by_id(
        &mut self,
        workspace_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(idx) = self
            .config
            .workspaces
            .iter()
            .position(|w| w.id == workspace_id)
        {
            self.section = SettingsSection::Workspaces;
            self.selected_ws_idx = Some(idx);
            self.sync_workspace_inputs(window, cx);
            cx.notify();
        }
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
        self.diagnostics.refresh_from_config(&self.config);
        if let Some(idx) = self.selected_ws_idx {
            if idx >= self.config.workspaces.len() {
                self.selected_ws_idx = (!self.config.workspaces.is_empty()).then_some(0);
            }
        } else if !self.config.workspaces.is_empty() {
            self.selected_ws_idx = Some(0);
        }
        self.sync_inputs_from_config(window, cx);
        self.sync_input_placeholders(window, cx);
        self.refresh_symlink_target(window, cx);
        cx.notify();
    }

    pub(super) fn sync_input_placeholders(&self, window: &mut Window, cx: &mut Context<Self>) {
        let s = i18n::strings(self.appearance.locale).settings;
        self.ui_font_input.update(cx, |inp, cx| {
            inp.set_placeholder(s.ui_font_placeholder, window, cx)
        });
        self.mono_font_input.update(cx, |inp, cx| {
            inp.set_placeholder(s.mono_font_placeholder, window, cx)
        });
        self.global_exclude_input.update(cx, |inp, cx| {
            inp.set_placeholder(s.global_exclude_placeholder, window, cx);
        });
        self.ws_name_input.update(cx, |inp, cx| {
            inp.set_placeholder(s.ws_name_placeholder, window, cx)
        });
        self.ws_short_input.update(cx, |inp, cx| {
            inp.set_placeholder(s.ws_short_placeholder, window, cx)
        });
        self.ws_exclude_input.update(cx, |inp, cx| {
            inp.set_placeholder(s.ws_exclude_placeholder, window, cx)
        });
    }

    fn refresh_symlink_target(&self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.config_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let target = cx
                .background_executor()
                .spawn(async move { advanced::read_symlink_target(&path) })
                .await;
            let _ = this.update(cx, |modal, cx| {
                let is_symlink = target.is_some();
                if modal.cached_symlink_target != target
                    || modal.diagnostics.config_is_symlink != is_symlink
                {
                    modal.cached_symlink_target = target;
                    modal.diagnostics.config_is_symlink = is_symlink;
                    cx.notify();
                }
            });
        })
        .detach();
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
        self.diagnostics.refresh_from_config(&self.config);
        cx.emit(SettingsEvent::ConfigChanged {
            config: Box::new(self.config.clone()),
            reload_active_workspace,
            activate_workspace_id,
        });
        cx.notify();
    }
}

impl Render for SettingsModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
        let s = i18n::strings(self.appearance.locale).settings;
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
                                            .child(s.title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(c.muted_foreground))
                                            .child(s.live_autosave_hint),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        action_btn("hdr-open-toml", s.edit_config_toml, c)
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
                                                .child(sec.label(&s))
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
                            .child(div().text_color(rgb(c.muted_foreground)).truncate().child(
                                format!("{}{}", s.config_file_prefix, self.config_path.display()),
                            ))
                            .child(primary_btn("settings-done-btn", s.done, c).on_click(
                                cx.listener(|_, _, _, cx| {
                                    cx.emit(SettingsEvent::Close);
                                }),
                            )),
                    ),
            )
    }
}

/* ---------- Reusable Mini UI Primitives ---------- */

pub(super) fn section_block(
    title: &'static str,
    subtitle: &'static str,
    c: GitVeinColors,
) -> gpui::Div {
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

pub(super) fn setting_row(title: &'static str, desc: &'static str, c: GitVeinColors) -> gpui::Div {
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

pub(super) fn seg_button(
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

pub(super) fn stepper_btn(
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

pub(super) fn action_btn(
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

pub(super) fn primary_btn(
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

pub(super) fn chip_tag(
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
