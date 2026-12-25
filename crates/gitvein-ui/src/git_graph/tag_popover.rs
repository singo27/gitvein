//! Themed Tag Details popover showing annotated/lightweight tag metadata, target commit,
//! tagger info, message, copy actions, and jump-to-commit navigation.

use gitvein_config::Locale;
use gitvein_git::TagDetails;
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, Context, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled,
};
use jiff::{tz::TimeZone, Timestamp};

use super::GitGraphView;
use crate::i18n::strings;
use crate::theme::GitVeinColors;

/// Transient popover state while loading or displaying details for a clicked Tag badge.
#[derive(Debug, Clone)]
pub(super) struct TagPopoverState {
    pub tag_name: String,
    pub loading: bool,
    pub details: Option<TagDetails>,
    pub error: Option<String>,
}

/// Formats a tagger Unix timestamp into a readable local date-time string (`YYYY-MM-DD HH:MM`),
/// returning an empty string for non-positive timestamps (e.g. lightweight tags).
pub(super) fn format_tag_timestamp(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    Timestamp::from_second(ts)
        .ok()
        .map(|t| {
            t.to_zoned_datetime(TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// Formats tagger display text (`Name <email>`, `Name`, or `<email>`).
pub(super) fn format_tagger_line(name: &str, email: &str) -> String {
    let n = name.trim();
    let e = email.trim();
    match (n.is_empty(), e.is_empty()) {
        (false, false) => format!("{n} <{e}>"),
        (false, true) => n.to_string(),
        (true, false) => format!("<{e}>"),
        (true, true) => String::new(),
    }
}

impl GitGraphView {
    pub(super) fn render_tag_popover(
        &self,
        popover: &TagPopoverState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let all_s = strings(locale);
        let s = all_s.git_graph;
        let cm = all_s.context_menu;
        let is_en = locale == Locale::EnUs;

        let tag_name = popover.tag_name.clone();
        let copy_tag_name = tag_name.clone();
        let toast_copied = cm.toast_copied.to_string();
        let toast_copied_hash = cm.toast_copied_full_hash.to_string();

        let (kind_badge_label, kind_badge_color, is_signed) = match &popover.details {
            Some(d) if d.is_annotated => (s.tag_annotated, c.primary, d.has_signature),
            Some(d) => (s.tag_lightweight, c.warning, d.has_signature),
            None => (s.tag_details_title, c.muted_foreground, false),
        };

        div()
            .id("tag-details-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(GitVeinColors::with_alpha(c.background, 0.35))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(52.0))
            .px_4()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.dismiss_tag_popover(cx);
                }),
            )
            .child(
                div()
                    .id("tag-details-card")
                    .occlude()
                    .w(px(self.appearance.scale(440.0)))
                    .max_w(gpui::relative(0.92))
                    .rounded(px(8.0))
                    .bg(rgb(c.card))
                    .border_1()
                    .border_color(rgb(c.border))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .text_xs()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        // Header
                        div()
                            .px_3()
                            .py_2()
                            .bg(rgb(c.sidebar))
                            .border_b_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(c.foreground))
                                            .truncate()
                                            .child(format!("🏷 {tag_name}")),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded(px(4.0))
                                            .bg(GitVeinColors::with_alpha(kind_badge_color, 0.16))
                                            .border_1()
                                            .border_color(GitVeinColors::with_alpha(
                                                kind_badge_color,
                                                0.5,
                                            ))
                                            .text_color(rgb(c.foreground))
                                            .flex_shrink_0()
                                            .child(kind_badge_label),
                                    )
                                    .when(is_signed, |d| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded(px(4.0))
                                                .bg(GitVeinColors::with_alpha(c.success, 0.16))
                                                .border_1()
                                                .border_color(GitVeinColors::with_alpha(
                                                    c.success, 0.5,
                                                ))
                                                .text_color(rgb(c.success))
                                                .flex_shrink_0()
                                                .child(s.tag_signed),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("tag-popover-close")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |st| {
                                        st.bg(GitVeinColors::with_alpha(c.foreground, 0.1))
                                            .text_color(rgb(c.foreground))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_tag_popover(cx);
                                    }))
                                    .child("×"),
                            ),
                    )
                    .child(
                        // Body
                        div()
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when(popover.loading, |d| {
                                d.child(
                                    div()
                                        .text_color(rgb(c.muted_foreground))
                                        .child(s.tag_loading),
                                )
                            })
                            .when_some(popover.error.as_ref(), |d, err| {
                                let msg = if is_en {
                                    format!("Failed to load tag details: {err}")
                                } else {
                                    format!("读取 Tag 详情失败: {err}")
                                };
                                d.child(div().text_color(rgb(c.error)).child(msg))
                            })
                            .when_some(popover.details.as_ref(), |d, details| {
                                let tagger =
                                    format_tagger_line(&details.tagger_name, &details.tagger_email);
                                let date_str = format_tag_timestamp(details.tagger_date);
                                let msg_trimmed = details.message.trim().to_string();
                                let target_hash_jump = details.hash.clone();
                                let full_hash_display = details.hash.clone();
                                let short_hash = details.short_hash.clone();

                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(76.0))
                                                .flex_shrink_0()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(s.tag_target_commit),
                                        )
                                        .child(
                                            div()
                                                .id("tag-popover-target-link")
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded(px(4.0))
                                                .bg(rgb(c.background))
                                                .border_1()
                                                .border_color(rgb(c.border))
                                                .text_color(rgb(c.link))
                                                .hover(move |st| st.border_color(rgb(c.primary)))
                                                .cursor_pointer()
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        let h = target_hash_jump.clone();
                                                        this.dismiss_tag_popover(cx);
                                                        this.jump_to_commit(h, window, cx);
                                                    },
                                                ))
                                                .child(short_hash),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(rgb(c.muted_foreground))
                                                .child(full_hash_display),
                                        ),
                                )
                                .when(!tagger.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .w(px(76.0))
                                                    .flex_shrink_0()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(s.tag_tagger),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_color(rgb(c.foreground))
                                                    .child(tagger),
                                            ),
                                    )
                                })
                                .when(!date_str.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .w(px(76.0))
                                                    .flex_shrink_0()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(s.tag_date),
                                            )
                                            .child(
                                                div().text_color(rgb(c.foreground)).child(date_str),
                                            ),
                                    )
                                })
                                .when(
                                    !msg_trimmed.is_empty(),
                                    |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_color(rgb(c.muted_foreground))
                                                        .child(s.tag_message),
                                                )
                                                .child(
                                                    div()
                                                        .id("tag-popover-message")
                                                        .p_2()
                                                        .max_h(px(160.0))
                                                        .overflow_y_scroll()
                                                        .rounded(px(4.0))
                                                        .bg(rgb(c.background))
                                                        .border_1()
                                                        .border_color(rgb(c.border))
                                                        .text_color(rgb(c.foreground))
                                                        .child(msg_trimmed),
                                                ),
                                        )
                                    },
                                )
                            }),
                    )
                    .child(
                        // Footer buttons
                        div()
                            .px_3()
                            .py_2()
                            .bg(rgb(c.sidebar))
                            .border_t_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .id("tag-popover-copy-name")
                                            .px_2()
                                            .py_1()
                                            .rounded(px(4.0))
                                            .bg(rgb(c.background))
                                            .border_1()
                                            .border_color(rgb(c.border))
                                            .text_color(rgb(c.foreground))
                                            .hover(move |st| st.border_color(rgb(c.primary)))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_text_with_toast(
                                                    copy_tag_name.clone(),
                                                    toast_copied.clone(),
                                                    cx,
                                                );
                                            }))
                                            .child(s.tag_copy_name),
                                    )
                                    .when_some(popover.details.as_ref(), |d, details| {
                                        let hash_copy = details.hash.clone();
                                        let hash_jump = details.hash.clone();
                                        let toast_h = toast_copied_hash.clone();
                                        d.child(
                                            div()
                                                .id("tag-popover-copy-hash")
                                                .px_2()
                                                .py_1()
                                                .rounded(px(4.0))
                                                .bg(rgb(c.background))
                                                .border_1()
                                                .border_color(rgb(c.border))
                                                .text_color(rgb(c.foreground))
                                                .hover(move |st| st.border_color(rgb(c.primary)))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.copy_text_with_toast(
                                                        hash_copy.clone(),
                                                        toast_h.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child(s.tag_copy_hash),
                                        )
                                        .child(
                                            div()
                                                .id("tag-popover-jump")
                                                .px_2()
                                                .py_1()
                                                .rounded(px(4.0))
                                                .bg(GitVeinColors::with_alpha(c.primary, 0.16))
                                                .border_1()
                                                .border_color(GitVeinColors::with_alpha(
                                                    c.primary, 0.5,
                                                ))
                                                .text_color(rgb(c.foreground))
                                                .hover(move |st| st.border_color(rgb(c.primary)))
                                                .cursor_pointer()
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        let h = hash_jump.clone();
                                                        this.dismiss_tag_popover(cx);
                                                        this.jump_to_commit(h, window, cx);
                                                    },
                                                ))
                                                .child(s.tag_jump_commit),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("tag-popover-close-btn")
                                    .px_2()
                                    .py_1()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |st| {
                                        st.border_color(rgb(c.primary))
                                            .text_color(rgb(c.foreground))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_tag_popover(cx);
                                    }))
                                    .child(s.close),
                            ),
                    ),
            )
    }
}
