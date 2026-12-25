//! Advanced & about settings section (config/state paths, symlink status, reload, reset, about).

use std::fs;
use std::path::{Path, PathBuf};

use gpui::{Context, IntoElement, MouseButton, MouseDownEvent, div, img, prelude::*, px, rgb};

use crate::theme::GitVeinColors;

use super::{SettingsEvent, SettingsModal, SettingsPathContextMenuRequest, action_btn, section_block};

/// Reads the symlink target for `path` off the UI thread.
pub(super) fn read_symlink_target(path: &Path) -> Option<PathBuf> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.file_type().is_symlink())
        .and_then(|_| fs::read_link(path).ok())
}

impl SettingsModal {
    pub(super) fn render_advanced_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.appearance.colors;
        let cfg_path = self.config_path.clone();
        let state_path = self.state_path.clone();
        let cfg_display = cfg_path.display().to_string();
        let state_display = state_path.display().to_string();
        let symlink_target_path = self.cached_symlink_target.clone();
        let symlink_target = symlink_target_path
            .as_ref()
            .map(|p| (p.clone(), p.display().to_string()));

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
                                    "版本：v{}  ·  平台：{}/{}",
                                    env!("CARGO_PKG_VERSION"),
                                    std::env::consts::OS,
                                    std::env::consts::ARCH
                                ))
                                .child("引擎：GPUI + gpui-component + git-graph-core (gix 只读)")
                                .child("协议：Dual-licensed under Apache-2.0 OR MIT"),
                        ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
