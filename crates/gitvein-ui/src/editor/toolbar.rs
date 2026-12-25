//! Toolbar and external-conflict banner rendering for `DocumentView`.

use gitvein_git::TextEncoding;
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled,
};

use super::{
    DocLoadState, DocViewMode, DocumentEvent, DocumentOpenWorkspaceFileRequest, DocumentSource,
    DocumentView, DEFAULT_IMAGE_ZOOM_PCT, MAX_IMAGE_ZOOM_PCT, MIN_IMAGE_ZOOM_PCT,
};
use crate::i18n::{fmt_shortcut, strings, UiLocale};
use crate::theme::GitVeinColors;

impl DocumentView {
    pub(super) fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let is_snapshot = self.is_revision_snapshot();
        let is_dirty = self.is_dirty();
        let is_saving = self.saving;
        let is_edit = self.view_mode == DocViewMode::Edit;
        let repo_badge = self.repo_id.clone().zip(self.repo_name.clone());
        let save_shortcut = fmt_shortcut("S");
        let snapshot_short_hash = match &self.source {
            DocumentSource::RevisionSnapshot { short_hash, .. } => Some(short_hash.clone()),
            DocumentSource::WorkspaceFile(_) => None,
        };
        let image_controls = match &self.load_state {
            DocLoadState::Image {
                format_label,
                zoom_pct,
                fit_mode,
                ..
            } => Some((format_label.clone(), *zoom_pct, *fit_mode)),
            _ => None,
        };

        let type_badge_label = image_controls
            .as_ref()
            .map(|(fmt, _, _)| fmt.clone())
            .unwrap_or_else(|| self.language.clone());

        let encoding_badge = (matches!(self.load_state, DocLoadState::Loaded)
            && self.encoding != TextEncoding::Utf8)
            .then_some(self.encoding.name());

        let status_label = if matches!(self.load_state, DocLoadState::Loading) {
            match locale {
                UiLocale::ZhCn => "加载中...".to_string(),
                UiLocale::EnUs => "Loading...".to_string(),
            }
        } else if is_snapshot {
            s.editor.readonly_badge.to_string()
        } else if image_controls.is_some() {
            s.editor.image_preview_badge.to_string()
        } else if is_saving {
            match locale {
                UiLocale::ZhCn => "保存中...".to_string(),
                UiLocale::EnUs => "Saving...".to_string(),
            }
        } else if is_dirty {
            format!("● {}", s.editor.unsaved_indicator)
        } else {
            match locale {
                UiLocale::ZhCn => "已保存".to_string(),
                UiLocale::EnUs => "Saved".to_string(),
            }
        };

        let save_btn_label = if is_saving {
            match locale {
                UiLocale::ZhCn => "保存中...".to_string(),
                UiLocale::EnUs => "Saving...".to_string(),
            }
        } else {
            format!("{} {save_shortcut}", s.editor.save)
        };
        let live_path = self.path.clone();

        div()
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.card))
            .border_b_1()
            .border_color(rgb(c.border))
            .px_2p5()
            .py_1()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_color(rgb(c.muted_foreground))
                            .child(self.rel_path.clone()),
                    )
                    .when_some(snapshot_short_hash, |this, sh| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.primary, 0.16))
                                .border_1()
                                .border_color(GitVeinColors::with_alpha(c.primary, 0.4))
                                .text_color(rgb(c.foreground))
                                .flex_shrink_0()
                                .child(format!("@{sh}")),
                        )
                    })
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .flex_shrink_0()
                            .child(type_badge_label),
                    )
                    .when_some(encoding_badge, |this, enc_name| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.muted_foreground))
                                .flex_shrink_0()
                                .child(enc_name),
                        )
                    })
                    .when_some(repo_badge, |this, (rid, rname)| {
                        this.child(
                            div()
                                .id("doc-open-repo-graph")
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.muted_foreground))
                                .hover(move |st| {
                                    st.border_color(rgb(c.primary))
                                        .text_color(rgb(c.foreground))
                                })
                                .flex_shrink_0()
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(DocumentEvent::OpenRepoGraph(rid.clone()));
                                }))
                                .child(format!("⎇ {rname}")),
                        )
                    })
                    .when_some(self.highlight_line, |this, ln| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .bg(GitVeinColors::with_alpha(c.primary, 0.16))
                                .text_color(rgb(c.foreground))
                                .flex_shrink_0()
                                .child(format!("Ln {ln}")),
                        )
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(if is_dirty {
                                rgb(c.warning)
                            } else {
                                rgb(c.muted_foreground)
                            })
                            .child(status_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .when(is_snapshot, |this| {
                        let open_path = live_path.clone();
                        this.child(
                            div()
                                .id("doc-open-live-file")
                                .h(px(self.appearance.scale(24.0)))
                                .px_2()
                                .rounded(px(4.0))
                                .bg(rgb(c.background))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.foreground))
                                .hover(move |st| st.border_color(rgb(c.primary)))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(DocumentOpenWorkspaceFileRequest(open_path.clone()));
                                }))
                                .child(s.editor.open_live_file),
                        )
                    })
                    .when_some(image_controls, |this, (_fmt, zoom_pct, fit_mode)| {
                        let is_actual = !fit_mode && zoom_pct == DEFAULT_IMAGE_ZOOM_PCT;
                        let zoom_readout = if fit_mode {
                            s.editor.image_fit.to_string()
                        } else {
                            format!("{zoom_pct}%")
                        };
                        let can_zoom_out = fit_mode || zoom_pct > MIN_IMAGE_ZOOM_PCT;
                        let can_zoom_in = fit_mode || zoom_pct < MAX_IMAGE_ZOOM_PCT;
                        let btn_h = px(self.appearance.scale(24.0));
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .id("doc-img-fit")
                                        .h(btn_h)
                                        .px_2()
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if fit_mode {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.border)
                                        })
                                        .bg(if fit_mode {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.background)
                                        })
                                        .text_color(if fit_mode {
                                            rgb(c.primary_foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.image_zoom_fit(cx);
                                        }))
                                        .child(s.editor.image_fit),
                                )
                                .child(
                                    div()
                                        .id("doc-img-actual")
                                        .h(btn_h)
                                        .px_2()
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if is_actual {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.border)
                                        })
                                        .bg(if is_actual {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.background)
                                        })
                                        .text_color(if is_actual {
                                            rgb(c.primary_foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.image_zoom_actual(cx);
                                        }))
                                        .child(s.editor.image_actual_size),
                                )
                                .child(
                                    div()
                                        .id("doc-img-zoom-out")
                                        .h(btn_h)
                                        .px_2()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(if can_zoom_out {
                                            rgb(c.foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .hover(move |st| st.border_color(rgb(c.primary)))
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.image_zoom_out(cx);
                                        }))
                                        .child(format!("− {}", s.editor.image_zoom_out)),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .text_color(rgb(c.muted_foreground))
                                        .child(zoom_readout),
                                )
                                .child(
                                    div()
                                        .id("doc-img-zoom-in")
                                        .h(btn_h)
                                        .px_2()
                                        .rounded(px(4.0))
                                        .bg(rgb(c.background))
                                        .border_1()
                                        .border_color(rgb(c.border))
                                        .text_color(if can_zoom_in {
                                            rgb(c.foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .hover(move |st| st.border_color(rgb(c.primary)))
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.image_zoom_in(cx);
                                        }))
                                        .child(format!("+ {}", s.editor.image_zoom_in)),
                                ),
                        )
                    })
                    .when(
                        self.is_markdown && matches!(self.load_state, DocLoadState::Loaded),
                        |this| {
                            let is_prev = self.view_mode == DocViewMode::Preview;
                            this.child(
                                div()
                                    .flex()
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id("doc-mode-preview")
                                            .px_2()
                                            .py_0p5()
                                            .bg(if is_prev {
                                                rgb(c.primary)
                                            } else {
                                                rgb(c.background)
                                            })
                                            .text_color(if is_prev {
                                                rgb(c.primary_foreground)
                                            } else {
                                                rgb(c.muted_foreground)
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.view_mode = DocViewMode::Preview;
                                                cx.notify();
                                            }))
                                            .child(s.editor.basic_preview),
                                    )
                                    .child(
                                        div()
                                            .id("doc-mode-edit")
                                            .px_2()
                                            .py_0p5()
                                            .bg(if !is_prev {
                                                rgb(c.primary)
                                            } else {
                                                rgb(c.background)
                                            })
                                            .text_color(if !is_prev {
                                                rgb(c.primary_foreground)
                                            } else {
                                                rgb(c.muted_foreground)
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.view_mode = DocViewMode::Edit;
                                                cx.notify();
                                            }))
                                            .child(s.editor.source_edit),
                                    ),
                            )
                        },
                    )
                    .when(
                        is_edit && matches!(self.load_state, DocLoadState::Loaded),
                        |this| {
                            let wrap = self.soft_wrap;
                            this.child(
                                div()
                                    .id("doc-toggle-wrap")
                                    .h(px(24.0))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .bg(if wrap {
                                        GitVeinColors::with_alpha(c.primary, 0.16)
                                    } else {
                                        rgb(c.background).into()
                                    })
                                    .border_1()
                                    .border_color(if wrap { rgb(c.primary) } else { rgb(c.border) })
                                    .text_color(if wrap {
                                        rgb(c.foreground)
                                    } else {
                                        rgb(c.muted_foreground)
                                    })
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.soft_wrap = !this.soft_wrap;
                                        let wrap = this.soft_wrap;
                                        this.editor_state.update(cx, |st, cx| {
                                            st.set_soft_wrap(wrap, window, cx);
                                        });
                                        cx.notify();
                                    }))
                                    .child(s.editor.word_wrap),
                            )
                            .child({
                                let search_open = self.editor_state.read(cx).search_session().open;
                                let find_label = if is_snapshot {
                                    s.editor.find_only
                                } else {
                                    s.editor.find_replace
                                };
                                div()
                                    .id("doc-toggle-find")
                                    .h(px(24.0))
                                    .px_2()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.background))
                                    .border_1()
                                    .border_color(if search_open {
                                        rgb(c.primary)
                                    } else {
                                        rgb(c.border)
                                    })
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |st| {
                                        st.border_color(rgb(c.primary))
                                            .text_color(rgb(c.foreground))
                                    })
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if this.editor_state.read(cx).search_session().open {
                                            this.close_find_bar(cx);
                                        } else {
                                            this.open_find_bar(!is_snapshot, window, cx);
                                        }
                                    }))
                                    .child(find_label)
                            })
                            .when(!is_snapshot, |d| {
                                d.child(
                                    div()
                                        .id("doc-save-btn")
                                        .h(px(self.appearance.scale(24.0)))
                                        .px_2()
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if is_dirty {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.border)
                                        })
                                        .bg(if is_dirty {
                                            rgb(c.primary)
                                        } else {
                                            rgb(c.background)
                                        })
                                        .text_color(if is_dirty {
                                            rgb(c.primary_foreground)
                                        } else {
                                            rgb(c.muted_foreground)
                                        })
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                                        .child(save_btn_label),
                                )
                            })
                        },
                    ),
            )
    }

    pub(super) fn render_conflict_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let s = strings(self.appearance.locale);
        div()
            .w_full()
            .flex_shrink_0()
            .px_3()
            .py_1p5()
            .bg(GitVeinColors::with_alpha(c.warning, 0.16))
            .border_b_1()
            .border_color(GitVeinColors::with_alpha(c.warning, 0.55))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .text_color(rgb(c.foreground))
                    .child(s.editor.external_conflict_banner),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("doc-conflict-reload")
                            .px_2()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(rgb(c.warning))
                            .text_color(rgb(c.primary_foreground))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_from_disk(window, cx);
                            }))
                            .child(s.editor.reload_discard_local),
                    )
                    .child(
                        div()
                            .id("doc-conflict-keep")
                            .px_2()
                            .py_0p5()
                            .rounded(px(4.0))
                            .bg(rgb(c.background))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.foreground))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.external_conflict = false;
                                cx.notify();
                            }))
                            .child(s.editor.ignore_keep_local),
                    ),
            )
    }
}
