//! Advanced & about settings section (config/state paths, symlink status, reload, reset,
//! privacy-safe diagnostics export, and about info).

use std::fs;
use std::path::{Path, PathBuf};

use gitvein_config::{
    expand_tilde, write_file_atomic_preserving_symlink, AppConfig, ThemeMode, ThemePreset,
    UiDensity, DEFAULT_UI_SCALE,
};
use gpui::{
    div, img, prelude::*, px, rems, rgb, ClipboardItem, Context, IntoElement, MouseButton,
    MouseDownEvent, Window,
};
use jiff::Timestamp;

use crate::i18n::{self, SettingsStrings};
use crate::theme::GitVeinColors;

use super::{
    action_btn, primary_btn, section_block, SettingsEvent, SettingsModal,
    SettingsPathContextMenuRequest,
};

const DEFAULT_DIAGNOSTICS_FILENAME: &str = "gitvein-diagnostics.json";

/// Privacy-safe diagnostics snapshot for troubleshooting and support exports.
///
/// Hard privacy invariant: this snapshot intentionally excludes repository paths,
/// workspace names, file contents, commit messages, author emails, and environment
/// variables.
#[derive(Debug, Clone, PartialEq)]
pub struct DiagnosticsSnapshot {
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub theme_mode: String,
    pub theme_preset: String,
    pub locale: String,
    pub ui_scale_pct: u32,
    pub font_size: f32,
    pub density: String,
    pub configured_workspace_count: usize,
    pub discovered_repo_count: usize,
    pub watcher_mode: String,
    pub cached_git_engines: usize,
    pub config_is_symlink: bool,
    pub generated_at_utc: String,
}

impl DiagnosticsSnapshot {
    /// Builds an initial privacy-safe snapshot from `AppConfig`.
    ///
    /// Live runtime telemetry (`discovered_repo_count`, `watcher_mode`,
    /// `cached_git_engines`, `config_is_symlink`) defaults to safe placeholders
    /// until updated via [`SettingsModal::set_diagnostics`].
    pub fn from_config(config: &AppConfig) -> Self {
        let mut snapshot = Self {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            theme_mode: String::new(),
            theme_preset: String::new(),
            locale: String::new(),
            ui_scale_pct: 100,
            font_size: 13.0,
            density: String::new(),
            configured_workspace_count: 0,
            discovered_repo_count: 0,
            watcher_mode: "Inactive".to_string(),
            cached_git_engines: 0,
            config_is_symlink: false,
            generated_at_utc: Self::now_utc(),
        };
        snapshot.refresh_from_config(config);
        snapshot
    }

    /// Updates config-derived fields while preserving injected live runtime telemetry.
    pub fn refresh_from_config(&mut self, config: &AppConfig) {
        self.theme_mode = theme_mode_key(config.ui.theme).to_string();
        self.theme_preset = theme_preset_key(config.ui.theme_preset).to_string();
        self.locale = config.ui.locale.code().to_string();
        let raw_scale = if config.ui.ui_scale.is_finite() {
            config.ui.ui_scale
        } else {
            DEFAULT_UI_SCALE
        };
        self.ui_scale_pct = (raw_scale * 100.0).round().clamp(0.0, u32::MAX as f32) as u32;
        self.font_size = if config.ui.font_size.is_finite() {
            config.ui.font_size
        } else {
            13.0
        };
        self.density = density_key(config.ui.density).to_string();
        self.configured_workspace_count = config.workspaces.iter().filter(|w| !w.ephemeral).count();
    }

    /// Updates `generated_at_utc` to the current ISO-8601 UTC timestamp.
    pub fn refresh_timestamp(&mut self) {
        self.generated_at_utc = Self::now_utc();
    }

    /// Serializes the snapshot as pretty-printed, privacy-safe JSON.
    pub fn to_sanitized_json(&self) -> Result<String, serde_json::Error> {
        let font_size = if self.font_size.is_finite() {
            self.font_size
        } else {
            13.0
        };
        let payload = serde_json::json!({
            "app_version": self.app_version,
            "os": self.os,
            "arch": self.arch,
            "theme_mode": self.theme_mode,
            "theme_preset": self.theme_preset,
            "locale": self.locale,
            "ui_scale_pct": self.ui_scale_pct,
            "font_size": font_size,
            "density": self.density,
            "configured_workspace_count": self.configured_workspace_count,
            "discovered_repo_count": self.discovered_repo_count,
            "watcher_mode": self.watcher_mode,
            "cached_git_engines": self.cached_git_engines,
            "config_is_symlink": self.config_is_symlink,
            "generated_at_utc": self.generated_at_utc,
        });
        serde_json::to_string_pretty(&payload)
    }

    /// Formats a clean, privacy-safe Markdown summary suitable for bug reports.
    pub fn to_markdown_summary(&self) -> String {
        let font_size = if self.font_size.is_finite() {
            self.font_size
        } else {
            13.0
        };
        let font_size_str = if font_size.fract().abs() < f32::EPSILON {
            format!("{font_size:.0}px")
        } else {
            format!("{font_size:.1}px")
        };
        format!(
            "### GitVein Diagnostics Summary\n\n\
             - **Version**: `v{version}` (`{os}`/`{arch}`)\n\
             - **Appearance**: mode=`{theme_mode}`, preset=`{theme_preset}`, locale=`{locale}`, scale=`{scale}%`, font=`{font}`, density=`{density}`\n\
             - **Workspaces & Repos**: configured_workspaces=`{workspaces}`, discovered_repos=`{repos}`\n\
             - **Runtime**: watcher_mode=`{watcher}`, cached_git_engines=`{engines}`, config_is_symlink=`{symlink}`\n\
             - **Generated (UTC)**: `{generated}`\n\n\
             > Privacy note: Excludes repository paths, workspace names, file contents, commit messages, author emails, and environment variables.\n",
            version = self.app_version,
            os = self.os,
            arch = self.arch,
            theme_mode = self.theme_mode,
            theme_preset = self.theme_preset,
            locale = self.locale,
            scale = self.ui_scale_pct,
            font = font_size_str,
            density = self.density,
            workspaces = self.configured_workspace_count,
            repos = self.discovered_repo_count,
            watcher = self.watcher_mode,
            engines = self.cached_git_engines,
            symlink = self.config_is_symlink,
            generated = self.generated_at_utc,
        )
    }

    fn now_utc() -> String {
        let now = Timestamp::now();
        Timestamp::from_second(now.as_second())
            .unwrap_or(now)
            .to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DiagnosticsFeedback {
    Copied,
    Exported(String),
    ExportFailed(String),
}

fn theme_mode_key(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => "dark",
        ThemeMode::Light => "light",
        ThemeMode::System => "system",
    }
}

fn theme_preset_key(preset: ThemePreset) -> &'static str {
    match preset {
        ThemePreset::Gitvein => "gitvein",
        ThemePreset::TokyoNight => "tokyo_night",
        ThemePreset::Catppuccin => "catppuccin",
        ThemePreset::Nord => "nord",
        ThemePreset::OneDark => "one_dark",
        ThemePreset::Gruvbox => "gruvbox",
        ThemePreset::Github => "github",
        ThemePreset::RosePine => "rose_pine",
    }
}

fn density_key(density: UiDensity) -> &'static str {
    match density {
        UiDensity::Compact => "compact",
        UiDensity::Comfortable => "comfortable",
        UiDensity::Spacious => "spacious",
    }
}

fn localized_watcher_mode(mode: &str, s: &SettingsStrings) -> String {
    match mode {
        "Normal" => s.diagnostics_watcher_normal.to_string(),
        "GitOnlyFallback" => s.diagnostics_watcher_git_fallback.to_string(),
        "Inactive" => s.diagnostics_watcher_inactive.to_string(),
        other => other.to_string(),
    }
}

fn watcher_mode_color(mode: &str, c: GitVeinColors) -> u32 {
    match mode {
        "Normal" => c.success,
        "GitOnlyFallback" => c.warning,
        _ => c.muted_foreground,
    }
}

fn default_export_directory(config_path: &Path) -> PathBuf {
    let home = expand_tilde("~");
    if home != Path::new("~") {
        return home;
    }
    config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn telemetry_pill(
    label: &'static str,
    value: String,
    value_color: u32,
    c: GitVeinColors,
) -> gpui::Div {
    div()
        .px_2p5()
        .py_1()
        .rounded(px(5.0))
        .bg(rgb(c.card))
        .border_1()
        .border_color(rgb(c.border))
        .flex()
        .items_center()
        .gap_1p5()
        .text_xs()
        .child(div().text_color(rgb(c.muted_foreground)).child(label))
        .child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(value_color))
                .child(value),
        )
}

/// Reads the symlink target for `path` off the UI thread.
pub(super) fn read_symlink_target(path: &Path) -> Option<PathBuf> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.file_type().is_symlink())
        .and_then(|_| fs::read_link(path).ok())
}

impl SettingsModal {
    fn current_diagnostics_snapshot(&self) -> DiagnosticsSnapshot {
        let mut snapshot = self.diagnostics.clone();
        snapshot.refresh_from_config(&self.config);
        if self.cached_symlink_target.is_some() {
            snapshot.config_is_symlink = true;
        }
        snapshot.refresh_timestamp();
        snapshot
    }

    /// Copies the sanitized Markdown diagnostics summary to the system clipboard.
    pub fn copy_diagnostics_summary(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.current_diagnostics_snapshot();
        let summary = snapshot.to_markdown_summary();
        cx.write_to_clipboard(ClipboardItem::new_string(summary));
        self.diagnostics_feedback = Some(DiagnosticsFeedback::Copied);
        cx.notify();
    }

    /// Opens a native save dialog and writes the sanitized JSON diagnostics report off the UI thread.
    pub fn export_diagnostics_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_dir = default_export_directory(&self.config_path);
        let rx = cx.prompt_for_new_path(&default_dir, Some(DEFAULT_DIAGNOSTICS_FILENAME));
        let snapshot = self.current_diagnostics_snapshot();

        cx.spawn_in(window, async move |this, cx| {
            let selected = match rx.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => {
                    let _ = this.update(cx, |modal, cx| {
                        modal.diagnostics_feedback =
                            Some(DiagnosticsFeedback::ExportFailed(err.to_string()));
                        cx.notify();
                    });
                    return;
                }
            };

            let payload = match snapshot.to_sanitized_json() {
                Ok(json) => json,
                Err(err) => {
                    let _ = this.update(cx, |modal, cx| {
                        modal.diagnostics_feedback =
                            Some(DiagnosticsFeedback::ExportFailed(err.to_string()));
                        cx.notify();
                    });
                    return;
                }
            };

            let path_for_write = selected.clone();
            let write_res = cx
                .background_executor()
                .spawn(async move {
                    write_file_atomic_preserving_symlink(&path_for_write, payload.as_bytes())
                })
                .await;

            let _ = this.update(cx, |modal, cx| {
                match write_res {
                    Ok(()) => {
                        let file_name = selected
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| selected.display().to_string());
                        modal.diagnostics_feedback = Some(DiagnosticsFeedback::Exported(file_name));
                    }
                    Err(err) => {
                        modal.diagnostics_feedback =
                            Some(DiagnosticsFeedback::ExportFailed(err.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_advanced_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
        let s = i18n::strings(self.appearance.locale).settings;
        let cfg_path = self.config_path.clone();
        let state_path = self.state_path.clone();
        let cfg_display = cfg_path.display().to_string();
        let state_display = state_path.display().to_string();
        let symlink_target_path = self.cached_symlink_target.clone();
        let symlink_target = symlink_target_path
            .as_ref()
            .map(|p| (p.clone(), p.display().to_string()));

        let watcher_display = localized_watcher_mode(&self.diagnostics.watcher_mode, &s);
        let watcher_color = watcher_mode_color(&self.diagnostics.watcher_mode, c);
        let discovered_repos_text = self.diagnostics.discovered_repo_count.to_string();
        let cached_engines_text = self.diagnostics.cached_git_engines.to_string();
        let feedback_banner = self.diagnostics_feedback.as_ref().map(|fb| match fb {
            DiagnosticsFeedback::Copied => (c.success, s.diagnostics_copied_notice.to_string()),
            DiagnosticsFeedback::Exported(file_name) => (
                c.success,
                format!("{}{file_name}", s.diagnostics_exported_prefix),
            ),
            DiagnosticsFeedback::ExportFailed(err) => (
                c.error,
                format!("{}{err}", s.diagnostics_export_failed_prefix),
            ),
        });

        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                section_block(s.config_paths_title, s.config_paths_desc, c)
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
                                    .id("adv-path-config-toml")
                                    .px_1p5()
                                    .py_1()
                                    .rounded(px(4.0))
                                    .hover(move |st| {
                                        st.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                                    })
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(SettingsPathContextMenuRequest {
                                                path: cfg_path.clone(),
                                                position: ev.position,
                                                is_symlink_target: false,
                                            });
                                        }),
                                    )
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
                            .when_some(symlink_target, |d, (target_path, target)| {
                                d.child(
                                    div()
                                        .id("adv-path-symlink-target")
                                        .px_1p5()
                                        .py_1()
                                        .rounded(px(4.0))
                                        .hover(move |st| {
                                            st.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                                        })
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                cx.emit(SettingsPathContextMenuRequest {
                                                    path: target_path.clone(),
                                                    position: ev.position,
                                                    is_symlink_target: true,
                                                });
                                            }),
                                        )
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(82.0))
                                                .text_color(rgb(c.success))
                                                .child(s.symlink_target),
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
                                    .id("adv-path-state-json")
                                    .px_1p5()
                                    .py_1()
                                    .rounded(px(4.0))
                                    .hover(move |st| {
                                        st.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                                    })
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(SettingsPathContextMenuRequest {
                                                path: state_path.clone(),
                                                position: ev.position,
                                                is_symlink_target: false,
                                            });
                                        }),
                                    )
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
                            .child(action_btn("adv-open-toml", s.open_in_editor, c).on_click(
                                cx.listener(|_, _, _, cx| {
                                    cx.emit(SettingsEvent::OpenRawConfig);
                                }),
                            ))
                            .child(
                                action_btn("adv-reload-disk", s.reload_from_disk, c).on_click(
                                    cx.listener(|_, _, _, cx| {
                                        cx.emit(SettingsEvent::ReloadFromDisk);
                                    }),
                                ),
                            )
                            .child(
                                action_btn("adv-reset-prefs", s.reset_preferences, c).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.config.reset_preferences_keep_workspaces();
                                        this.sync_inputs_from_config(window, cx);
                                        this.emit_change(true, None, cx);
                                    }),
                                ),
                            ),
                    ),
            )
            .child(
                section_block(s.diagnostics_title, s.diagnostics_desc, c).child(
                    div()
                        .p_3()
                        .rounded(px(6.0))
                        .bg(rgb(c.background))
                        .border_1()
                        .border_color(rgb(c.border))
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(telemetry_pill(
                                    s.diagnostics_watcher_mode,
                                    watcher_display,
                                    watcher_color,
                                    c,
                                ))
                                .child(telemetry_pill(
                                    s.diagnostics_discovered_repos,
                                    discovered_repos_text,
                                    c.foreground,
                                    c,
                                ))
                                .child(telemetry_pill(
                                    s.diagnostics_cached_engines,
                                    cached_engines_text,
                                    c.foreground,
                                    c,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    action_btn(
                                        "adv-copy-diagnostics",
                                        s.diagnostics_copy_summary,
                                        c,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.copy_diagnostics_summary(cx);
                                        },
                                    )),
                                )
                                .child(
                                    primary_btn(
                                        "adv-export-diagnostics",
                                        s.diagnostics_export_report,
                                        c,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.export_diagnostics_report(window, cx);
                                        },
                                    )),
                                ),
                        )
                        .when_some(feedback_banner, |d, (accent, msg)| {
                            d.child(
                                div()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(5.0))
                                    .bg(GitVeinColors::with_alpha(accent, 0.12))
                                    .border_1()
                                    .border_color(GitVeinColors::with_alpha(accent, 0.55))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(rgb(accent))
                                    .child(div().flex_1().min_w_0().child(msg))
                                    .child(
                                        div()
                                            .id("adv-dismiss-diagnostics-feedback")
                                            .px_1()
                                            .cursor_pointer()
                                            .hover(move |st| st.text_color(rgb(c.foreground)))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.diagnostics_feedback = None;
                                                cx.notify();
                                            }))
                                            .child("×"),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .text_size(rems(0.6875))
                                .text_color(rgb(c.muted_foreground))
                                .child(s.diagnostics_privacy_note),
                        ),
                ),
            )
            .child(
                section_block(s.about_title, s.about_desc, c).child(
                    div()
                        .p_3()
                        .rounded(px(6.0))
                        .bg(rgb(c.background))
                        .border_1()
                        .border_color(rgb(c.border))
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            img(crate::brand::app_icon_large())
                                .size(px(48.0))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .text_xs()
                                .text_color(rgb(c.muted_foreground))
                                .child(format!(
                                    "{}v{}  ·  {}{}/{}",
                                    s.about_version_label,
                                    env!("CARGO_PKG_VERSION"),
                                    s.about_platform_label,
                                    std::env::consts::OS,
                                    std::env::consts::ARCH
                                ))
                                .child(s.about_engine_line)
                                .child(s.about_license_line),
                        ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitvein_config::{Locale, WorkspaceConfig};

    #[test]
    fn read_symlink_target_handles_regular_missing_and_symlink() {
        let base = std::env::temp_dir().join(format!(
            "gitvein-ui-settings-adv-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let missing = base.join("does-not-exist.toml");
        assert_eq!(read_symlink_target(&missing), None);

        let real = base.join("real.toml");
        fs::write(&real, "# config").unwrap();
        assert_eq!(read_symlink_target(&real), None);

        #[cfg(unix)]
        {
            let link = base.join("config.toml");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert_eq!(read_symlink_target(&link), Some(real.clone()));
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn diagnostics_snapshot_sanitized_json_has_expected_fields_and_no_sensitive_data() {
        let mut cfg = AppConfig::default();
        cfg.ui.theme = ThemeMode::Light;
        cfg.ui.theme_preset = ThemePreset::TokyoNight;
        cfg.ui.locale = Locale::EnUs;
        cfg.ui.ui_scale = 1.15;
        cfg.ui.font_size = 14.0;
        cfg.ui.density = UiDensity::Compact;
        cfg.workspaces.push(WorkspaceConfig {
            id: "secret-ws-id".to_string(),
            name: "TopSecretClientWorkspace".to_string(),
            short_label: Some("TS".to_string()),
            roots: vec!["/home/alice/private/super-secret-repo".to_string()],
            code_workspace: Some("/home/alice/private/client.code-workspace".to_string()),
            max_depth: Some(3),
            exclude_dirs: vec!["proprietary-secrets".to_string()],
            ephemeral: false,
        });
        cfg.workspaces.push(WorkspaceConfig {
            id: "ephemeral-cli".to_string(),
            name: "TemporaryCliFolder".to_string(),
            short_label: None,
            roots: vec!["/tmp/ephemeral-repo".to_string()],
            code_workspace: None,
            max_depth: None,
            exclude_dirs: Vec::new(),
            ephemeral: true,
        });

        let mut snapshot = DiagnosticsSnapshot::from_config(&cfg);
        snapshot.discovered_repo_count = 7;
        snapshot.watcher_mode = "Normal".to_string();
        snapshot.cached_git_engines = 4;
        snapshot.config_is_symlink = true;

        let json_str = snapshot.to_sanitized_json().expect("serialize diagnostics");
        let parsed: serde_json::Value =
            serde_json::from_str(&json_str).expect("parse diagnostics json");
        let obj = parsed.as_object().expect("diagnostics json object");

        // Exactly the 15 documented privacy-safe fields — no extra/sensitive keys.
        let expected_keys = [
            "app_version",
            "os",
            "arch",
            "theme_mode",
            "theme_preset",
            "locale",
            "ui_scale_pct",
            "font_size",
            "density",
            "configured_workspace_count",
            "discovered_repo_count",
            "watcher_mode",
            "cached_git_engines",
            "config_is_symlink",
            "generated_at_utc",
        ];
        assert_eq!(obj.len(), expected_keys.len());
        for key in expected_keys {
            assert!(obj.contains_key(key), "missing expected field {key}");
        }

        assert_eq!(obj["app_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(obj["os"], std::env::consts::OS);
        assert_eq!(obj["arch"], std::env::consts::ARCH);
        assert_eq!(obj["theme_mode"], "light");
        assert_eq!(obj["theme_preset"], "tokyo_night");
        assert_eq!(obj["locale"], "en-US");
        assert_eq!(obj["ui_scale_pct"], 115);
        assert_eq!(obj["font_size"], 14.0);
        assert_eq!(obj["density"], "compact");
        assert_eq!(obj["configured_workspace_count"], 1);
        assert_eq!(obj["discovered_repo_count"], 7);
        assert_eq!(obj["watcher_mode"], "Normal");
        assert_eq!(obj["cached_git_engines"], 4);
        assert_eq!(obj["config_is_symlink"], true);

        let ts = obj["generated_at_utc"]
            .as_str()
            .expect("generated_at_utc string");
        assert!(
            ts.parse::<jiff::Timestamp>().is_ok(),
            "generated_at_utc should be valid ISO-8601/RFC3339, got: {ts}"
        );
        assert!(
            ts.ends_with('Z') && !ts.contains('.'),
            "generated_at_utc should be second-precision UTC RFC3339, got: {ts}"
        );

        // Strict privacy assertion: zero sensitive workspace names, IDs, or paths leak.
        for forbidden in [
            "TopSecretClientWorkspace",
            "secret-ws-id",
            "super-secret-repo",
            "client.code-workspace",
            "proprietary-secrets",
            "TemporaryCliFolder",
            "/home/alice",
            "/tmp/ephemeral-repo",
        ] {
            assert!(
                !json_str.contains(forbidden),
                "sanitized JSON must not contain sensitive token: {forbidden}"
            );
        }
    }

    #[test]
    fn diagnostics_snapshot_markdown_summary_formats_cleanly_and_hides_paths() {
        let mut cfg = AppConfig::default();
        cfg.workspaces.push(WorkspaceConfig {
            id: "ws-priv".to_string(),
            name: "PrivateCorpMonorepo".to_string(),
            short_label: None,
            roots: vec!["/Users/bob/work/private-corp".to_string()],
            code_workspace: None,
            max_depth: None,
            exclude_dirs: Vec::new(),
            ephemeral: false,
        });

        let mut snapshot = DiagnosticsSnapshot::from_config(&cfg);
        snapshot.discovered_repo_count = 12;
        snapshot.watcher_mode = "GitOnlyFallback".to_string();
        snapshot.cached_git_engines = 6;
        snapshot.config_is_symlink = false;

        let md = snapshot.to_markdown_summary();
        assert!(md.starts_with("### GitVein Diagnostics Summary"));
        assert!(md.contains(&format!("`v{}`", env!("CARGO_PKG_VERSION"))));
        assert!(md.contains(&format!(
            "`{}`/`{}`",
            std::env::consts::OS,
            std::env::consts::ARCH
        )));
        assert!(md.contains("mode=`dark`"));
        assert!(md.contains("preset=`gitvein`"));
        assert!(md.contains("locale=`zh-CN`"));
        assert!(md.contains("scale=`100%`"));
        assert!(md.contains("font=`13px`"));
        assert!(md.contains("density=`comfortable`"));
        assert!(md.contains("configured_workspaces=`1`"));
        assert!(md.contains("discovered_repos=`12`"));
        assert!(md.contains("watcher_mode=`GitOnlyFallback`"));
        assert!(md.contains("cached_git_engines=`6`"));
        assert!(md.contains("config_is_symlink=`false`"));

        for forbidden in [
            "PrivateCorpMonorepo",
            "ws-priv",
            "/Users/bob",
            "private-corp",
        ] {
            assert!(
                !md.contains(forbidden),
                "markdown summary must not contain sensitive token: {forbidden}"
            );
        }
    }

    #[test]
    fn diagnostics_snapshot_refresh_from_config_preserves_runtime_telemetry() {
        let mut cfg = AppConfig::default();
        let mut snapshot = DiagnosticsSnapshot::from_config(&cfg);
        snapshot.discovered_repo_count = 9;
        snapshot.watcher_mode = "Normal".to_string();
        snapshot.cached_git_engines = 5;
        snapshot.config_is_symlink = true;

        cfg.ui.theme = ThemeMode::System;
        cfg.ui.theme_preset = ThemePreset::Nord;
        cfg.ui.ui_scale = 1.25;
        cfg.ui.font_size = 15.5;
        cfg.ui.density = UiDensity::Spacious;
        snapshot.refresh_from_config(&cfg);

        assert_eq!(snapshot.theme_mode, "system");
        assert_eq!(snapshot.theme_preset, "nord");
        assert_eq!(snapshot.ui_scale_pct, 125);
        assert_eq!(snapshot.font_size, 15.5);
        assert_eq!(snapshot.density, "spacious");
        // Runtime telemetry preserved intact.
        assert_eq!(snapshot.discovered_repo_count, 9);
        assert_eq!(snapshot.watcher_mode, "Normal");
        assert_eq!(snapshot.cached_git_engines, 5);
        assert!(snapshot.config_is_symlink);

        let md = snapshot.to_markdown_summary();
        assert!(md.contains("font=`15.5px`"));
    }
}
