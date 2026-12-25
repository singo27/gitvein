//! Read-only Markdown preview and large-file truncated preview rendering for `DocumentView`.

use std::fs;
use std::path::Path;

use gitvein_git::decode_text_bytes;
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, AnyElement, Context, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled,
};
use gpui_component::text::TextView;

use super::{DocLoadState, DocumentView, TRUNCATED_PREVIEW_BYTES};
use crate::i18n::{strings, UiLocale};

impl DocumentView {
    fn load_truncated_preview(&mut self, cx: &mut Context<Self>) {
        if self.loading_preview {
            return;
        }
        self.loading_preview = true;
        let path = self.path.clone();
        let gen = self.load_generation;
        let locale = self.appearance.locale;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let snippet = cx
                .background_executor()
                .spawn(async move { read_truncated_prefix(&path, TRUNCATED_PREVIEW_BYTES, locale) })
                .await;

            let _ = this.update(cx, |doc, cx| {
                doc.loading_preview = false;
                if doc.load_generation != gen {
                    return;
                }
                if let DocLoadState::TooLarge {
                    truncated_preview, ..
                } = &mut doc.load_state
                {
                    *truncated_preview = Some(snippet);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_loading_state(&self) -> AnyElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        div()
            .flex_1()
            .p_8()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(rgb(c.muted_foreground))
            .child(match locale {
                UiLocale::ZhCn => format!("正在读取 {}...", self.title),
                UiLocale::EnUs => format!("Loading {}...", self.title),
            })
            .into_any_element()
    }

    pub(super) fn render_binary_state(&self, size_bytes: u64) -> AnyElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let msg = match locale {
            UiLocale::ZhCn => format!(
                "检测到二进制文件（{} KB），不支持在文本编辑器中打开。",
                size_bytes / 1024
            ),
            UiLocale::EnUs => format!(
                "Binary file detected ({} KB); cannot be opened in the text editor.",
                size_bytes / 1024
            ),
        };
        let path_line = match locale {
            UiLocale::ZhCn => format!("路径: {}", self.path.display()),
            UiLocale::EnUs => format!("Path: {}", self.path.display()),
        };
        div()
            .flex_1()
            .p_8()
            .flex()
            .flex_col()
            .gap_2()
            .text_xs()
            .text_color(rgb(c.muted_foreground))
            .child(msg)
            .child(path_line)
            .into_any_element()
    }

    pub(super) fn render_too_large_preview(
        &self,
        size_bytes: u64,
        truncated_preview: &Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let preview_clone = truncated_preview.clone();
        let loading_preview = self.loading_preview;
        let mib = size_bytes as f64 / (1024.0 * 1024.0);
        let banner_msg = match locale {
            UiLocale::ZhCn => {
                format!("超大文件保护：文件大小 {mib:.2} MiB 超过 5 MiB 上限")
            }
            UiLocale::EnUs => {
                format!("Large file guard: {mib:.2} MiB exceeds the 5 MiB limit")
            }
        };
        let preview_btn_label = if loading_preview {
            match locale {
                UiLocale::ZhCn => "正在读取前 64KB...",
                UiLocale::EnUs => "Loading first 64KB...",
            }
        } else {
            s.editor.truncated_readonly_preview
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .p_4()
                    .bg(rgb(c.card))
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .child(div().text_color(rgb(c.warning)).child(banner_msg))
                    .when(preview_clone.is_none(), |d| {
                        d.child(
                            div()
                                .id("doc-load-truncated")
                                .px_2()
                                .py_1()
                                .rounded(px(4.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .hover(move |st| st.border_color(rgb(c.primary)))
                                .text_color(rgb(c.foreground))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.load_truncated_preview(cx);
                                }))
                                .child(preview_btn_label),
                        )
                    }),
            )
            .when_some(preview_clone, |this, snippet| {
                this.child(
                    div()
                        .id("doc-truncated-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .p_4()
                        .text_size(px(self.appearance.effective_code_px))
                        .line_height(px(self.appearance.code_line_height_px))
                        .when_some(self.appearance.mono_font_family.clone(), |d, f| {
                            d.font_family(f)
                        })
                        .text_color(rgb(c.foreground))
                        .child(SharedString::from(snippet)),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_error_state(&self, msg: &str) -> AnyElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let err_line = match locale {
            UiLocale::ZhCn => format!("无法打开文件: {msg}"),
            UiLocale::EnUs => format!("Unable to open file: {msg}"),
        };
        div()
            .flex_1()
            .p_6()
            .text_xs()
            .text_color(rgb(c.error))
            .child(err_line)
            .into_any_element()
    }

    pub(super) fn render_markdown_preview(
        &self,
        current_text: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let md_id = SharedString::from(format!("md-preview-{}", self.path.display()));
        div()
            .id("markdown-preview-scroll")
            .track_scroll(&self.preview_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_6()
            .text_size(px(self.appearance.effective_code_px))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_markdown_preview_context_menu(ev.position, window, cx);
                }),
            )
            .child(
                div()
                    .max_w(px(self.appearance.scale(820.0)))
                    .child(TextView::markdown(md_id, current_text).selectable(true)),
            )
            .into_any_element()
    }
}

pub(super) fn read_truncated_prefix(path: &Path, limit: usize, locale: UiLocale) -> String {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return match locale {
            UiLocale::ZhCn => "无法读取文件".to_string(),
            UiLocale::EnUs => "Unable to read file".to_string(),
        };
    };
    let mut buf = vec![0u8; limit];
    let n = file.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    // Align to even byte boundary if UTF-16 BOM is present before decoding.
    if (buf.starts_with(&[0xFF, 0xFE]) || buf.starts_with(&[0xFE, 0xFF]))
        && !buf.len().is_multiple_of(2)
    {
        buf.pop();
    }
    if let Some(decoded) = decode_text_bytes(&buf) {
        decoded
    } else {
        String::from_utf8_lossy(&buf).into_owned()
    }
}
