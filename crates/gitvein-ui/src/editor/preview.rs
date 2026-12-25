//! Read-only image preview, Markdown preview, and large-file truncated preview rendering for `DocumentView`.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use gitvein_git::decode_text_bytes;
use gpui::{
    canvas, div, fill, img, point, prelude::FluentBuilder as _, px, rgb, size, AnyElement, Bounds,
    Context, Image, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled, StyledImage as _,
    Window,
};
use gpui_component::text::TextView;

use super::{
    detect_image_format, format_file_size, DocLoadState, DocumentSource, DocumentView,
    MAX_EDITABLE_FILE_BYTES, MAX_IMAGE_FILE_BYTES, TRUNCATED_PREVIEW_BYTES,
};
use crate::i18n::{strings, UiLocale};
use crate::theme::GitVeinColors;

pub(super) struct ImagePreviewView<'a> {
    pub size_bytes: u64,
    pub format_label: &'a str,
    pub zoom_pct: u16,
    pub fit_mode: bool,
    pub image: &'a Arc<Image>,
}

impl DocumentView {
    fn load_truncated_preview(&mut self, cx: &mut Context<Self>) {
        if self.loading_preview
            || self.is_revision_snapshot()
            || detect_image_format(&self.path).is_some()
        {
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
        let size_label = format_file_size(size_bytes);
        let msg = match locale {
            UiLocale::ZhCn => {
                format!("检测到二进制文件（{size_label}），不支持在文本编辑器中打开。")
            }
            UiLocale::EnUs => {
                format!("Binary file detected ({size_label}); cannot be opened in the text editor.")
            }
        };
        let path_line = match &self.source {
            DocumentSource::WorkspaceFile(p) => match locale {
                UiLocale::ZhCn => format!("路径: {}", p.display()),
                UiLocale::EnUs => format!("Path: {}", p.display()),
            },
            DocumentSource::RevisionSnapshot {
                rel_path,
                short_hash,
                ..
            } => match locale {
                UiLocale::ZhCn => format!("快照: {rel_path} @{short_hash}"),
                UiLocale::EnUs => format!("Snapshot: {rel_path} @{short_hash}"),
            },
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
        let is_image_file = detect_image_format(&self.path).is_some();
        let can_load_truncated = !self.is_revision_snapshot() && !is_image_file;
        let limit_mib = if is_image_file {
            MAX_IMAGE_FILE_BYTES / (1024 * 1024)
        } else {
            MAX_EDITABLE_FILE_BYTES / (1024 * 1024)
        };
        let mib = size_bytes as f64 / (1024.0 * 1024.0);
        let banner_msg = match locale {
            UiLocale::ZhCn => {
                format!("超大文件保护：文件大小 {mib:.2} MiB 超过 {limit_mib} MiB 上限")
            }
            UiLocale::EnUs => {
                format!("Large file guard: {mib:.2} MiB exceeds the {limit_mib} MiB limit")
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
                    .when(can_load_truncated && preview_clone.is_none(), |d| {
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

    pub(super) fn render_image_preview(
        &self,
        view: ImagePreviewView<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ImagePreviewView {
            size_bytes,
            format_label,
            zoom_pct,
            fit_mode,
            image,
        } = view;
        let c = self.colors;
        let s = strings(self.appearance.locale);
        let tile_px = self.appearance.scale(12.0).max(8.0);
        let decode_failed_msg = s.editor.image_decode_failed;
        let error_color = c.error;

        let natural_dims = image.clone().get_render_image(window, cx).and_then(|ri| {
            let sz = ri.size(0);
            if sz.width.0 > 0 && sz.height.0 > 0 {
                Some((sz.width.0 as u32, sz.height.0 as u32))
            } else {
                None
            }
        });

        let checkerboard = canvas(
            |_, _, _| (),
            move |bounds, _, window, _cx| {
                let base_color = rgb(c.background);
                let alt_color =
                    GitVeinColors::with_alpha(c.foreground, if c.is_dark { 0.055 } else { 0.045 });
                window.paint_quad(fill(bounds, base_color));

                let step = tile_px.max(4.0);
                let width: f32 = bounds.size.width.into();
                let height: f32 = bounds.size.height.into();
                if width <= 0.0 || height <= 0.0 {
                    return;
                }
                let cols = ((width / step).ceil() as usize).min(256);
                let rows = ((height / step).ceil() as usize).min(256);
                let origin_x: f32 = bounds.origin.x.into();
                let origin_y: f32 = bounds.origin.y.into();

                for row in 0..rows {
                    let y = origin_y + (row as f32) * step;
                    let cell_h = (origin_y + height - y).min(step);
                    if cell_h <= 0.0 {
                        break;
                    }
                    for col in 0..cols {
                        if (row + col) % 2 == 0 {
                            continue;
                        }
                        let x = origin_x + (col as f32) * step;
                        let cell_w = (origin_x + width - x).min(step);
                        if cell_w <= 0.0 {
                            break;
                        }
                        let cell = Bounds {
                            origin: point(px(x), px(y)),
                            size: size(px(cell_w), px(cell_h)),
                        };
                        window.paint_quad(fill(cell, alt_color));
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        let fallback_view = move || {
            div()
                .p_4()
                .rounded(px(6.0))
                .bg(rgb(c.card))
                .border_1()
                .border_color(rgb(c.border))
                .text_xs()
                .text_color(rgb(error_color))
                .child(decode_failed_msg)
                .into_any_element()
        };

        let img_stage: AnyElement = if fit_mode {
            div()
                .size_full()
                .p_6()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::ScaleDown)
                        .with_fallback(fallback_view),
                )
                .into_any_element()
        } else {
            let scale = f32::from(zoom_pct) / 100.0;
            let scaled_img = if let Some((w, h)) = natural_dims {
                let target_w = ((w as f32) * scale).max(1.0);
                let target_h = ((h as f32) * scale).max(1.0);
                img(image.clone())
                    .w(px(target_w))
                    .h(px(target_h))
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(fallback_view)
            } else {
                img(image.clone())
                    .object_fit(ObjectFit::ScaleDown)
                    .with_fallback(fallback_view)
            };

            div()
                .id("image-preview-scroll")
                .track_scroll(&self.preview_scroll)
                .size_full()
                .overflow_scroll()
                .p_6()
                .child(
                    div()
                        .min_w_full()
                        .min_h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .border_1()
                                .border_color(GitVeinColors::with_alpha(c.border, 0.7))
                                .child(scaled_img),
                        ),
                )
                .into_any_element()
        };

        let zoom_footer_label = if fit_mode {
            s.editor.image_fit.to_string()
        } else {
            format!("{zoom_pct}%")
        };
        let size_label = format_file_size(size_bytes);
        let footer_path = match &self.source {
            DocumentSource::WorkspaceFile(p) => p.display().to_string(),
            DocumentSource::RevisionSnapshot {
                rel_path,
                short_hash,
                ..
            } => format!("{rel_path} @{short_hash}"),
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .overflow_hidden()
                    .child(checkerboard)
                    .child(img_stage),
            )
            .child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .bg(rgb(c.card))
                    .border_t_1()
                    .border_color(rgb(c.border))
                    .px_3()
                    .py_1()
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
                            .gap_2()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .text_color(rgb(c.foreground))
                                    .child(format_label.to_string()),
                            )
                            .when_some(natural_dims, |this, (w, h)| {
                                this.child(format!("{w} × {h} px"))
                            })
                            .child(size_label)
                            .child(zoom_footer_label),
                    )
                    .child(div().truncate().min_w_0().child(footer_path)),
            )
            .into_any_element()
    }

    pub(super) fn render_markdown_preview(
        &self,
        current_text: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let md_id = SharedString::from(format!("md-preview-{}", self.tab_element_key()));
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

#[cfg(test)]
mod tests {
    use super::super::{
        clamp_image_zoom, detect_image_format, format_file_size, is_supported_image_path,
        step_image_zoom_in, step_image_zoom_out, DEFAULT_IMAGE_ZOOM_PCT, MAX_IMAGE_ZOOM_PCT,
        MIN_IMAGE_ZOOM_PCT,
    };
    use gpui::ImageFormat;
    use std::path::Path;

    #[test]
    fn detect_image_format_supports_all_extensions_case_insensitively() {
        assert_eq!(
            detect_image_format(Path::new("logo.png")),
            Some((ImageFormat::Png, "PNG"))
        );
        assert_eq!(
            detect_image_format(Path::new("HERO.PNG")),
            Some((ImageFormat::Png, "PNG"))
        );
        assert_eq!(
            detect_image_format(Path::new("photo.jpg")),
            Some((ImageFormat::Jpeg, "JPEG"))
        );
        assert_eq!(
            detect_image_format(Path::new("photo.JPEG")),
            Some((ImageFormat::Jpeg, "JPEG"))
        );
        assert_eq!(
            detect_image_format(Path::new("banner.webp")),
            Some((ImageFormat::Webp, "WEBP"))
        );
        assert_eq!(
            detect_image_format(Path::new("anim.GiF")),
            Some((ImageFormat::Gif, "GIF"))
        );
        assert_eq!(
            detect_image_format(Path::new("bitmap.BMP")),
            Some((ImageFormat::Bmp, "BMP"))
        );
        assert_eq!(
            detect_image_format(Path::new("icons/diagram.Svg")),
            Some((ImageFormat::Svg, "SVG"))
        );
        assert!(is_supported_image_path(Path::new("a/b/c.webp")));
        assert!(!is_supported_image_path(Path::new("src/main.rs")));
        assert!(!is_supported_image_path(Path::new("archive.bin")));
        assert!(!is_supported_image_path(Path::new("no_extension")));
    }

    #[test]
    fn image_zoom_clamping_and_stepping() {
        assert_eq!(clamp_image_zoom(0), MIN_IMAGE_ZOOM_PCT);
        assert_eq!(clamp_image_zoom(10), MIN_IMAGE_ZOOM_PCT);
        assert_eq!(clamp_image_zoom(100), DEFAULT_IMAGE_ZOOM_PCT);
        assert_eq!(clamp_image_zoom(500), MAX_IMAGE_ZOOM_PCT);
        assert_eq!(clamp_image_zoom(u16::MAX), MAX_IMAGE_ZOOM_PCT);

        assert_eq!(step_image_zoom_in(100), 125);
        assert_eq!(step_image_zoom_in(375), 400);
        assert_eq!(step_image_zoom_in(400), MAX_IMAGE_ZOOM_PCT);
        assert_eq!(step_image_zoom_out(100), 75);
        assert_eq!(step_image_zoom_out(50), 25);
        assert_eq!(step_image_zoom_out(25), MIN_IMAGE_ZOOM_PCT);
        assert_eq!(step_image_zoom_out(0), MIN_IMAGE_ZOOM_PCT);
    }

    #[test]
    fn format_file_size_formats_bytes_kb_and_mb() {
        assert_eq!(format_file_size(0), "0 B");
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(2048), "2.0 KB");
        assert_eq!(format_file_size(3 * 1024 * 1024), "3.00 MB");
    }
}
