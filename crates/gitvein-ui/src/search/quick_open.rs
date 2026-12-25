//! `nucleo`-powered fuzzy file quick-open modal (`Ctrl+P` / `⌘P`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gitvein_search::{fuzzy_search_files, IndexedFile, QuickOpenMatch};
use gpui::{
    div, px, rems, rgb, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::Sizable;

use crate::i18n::{fmt_shortcut, strings, UiLocale};
use crate::theme::{AppearanceSettings, GitVeinColors};

#[derive(Debug, Clone)]
pub enum QuickOpenEvent {
    Close,
    SelectFile { path: PathBuf, split_right: bool },
}

pub struct QuickOpenModal {
    files: Arc<Vec<IndexedFile>>,
    matches: Vec<QuickOpenMatch>,
    selected_idx: usize,
    input: Entity<InputState>,
    appearance: AppearanceSettings,
    colors: GitVeinColors,
    generation: Arc<AtomicU64>,
    scroll_handle: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<QuickOpenEvent> for QuickOpenModal {}

impl QuickOpenModal {
    pub fn new(
        files: Arc<Vec<IndexedFile>>,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = appearance.colors;
        let s = strings(appearance.locale);
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(s.search.quick_open_placeholder));
        input.update(cx, |inp, cx| inp.focus(window, cx));

        let matches = fuzzy_search_files(&files, "", 50);
        let generation = Arc::new(AtomicU64::new(0));
        let sub = cx.subscribe_in(&input, window, |this, inp, ev, window, cx| match ev {
            InputEvent::Change => {
                let q = inp.read(cx).value().to_string();
                let gen = this.generation.fetch_add(1, Ordering::SeqCst) + 1;
                let files = Arc::clone(&this.files);
                cx.spawn_in(window, async move |this, cx| {
                    let next_matches = cx
                        .background_executor()
                        .spawn(async move { fuzzy_search_files(&files, &q, 50) })
                        .await;
                    let _ = this.update(cx, |modal, cx| {
                        if modal.generation.load(Ordering::Relaxed) != gen {
                            return;
                        }
                        modal.matches = next_matches;
                        modal.selected_idx = 0;
                        cx.notify();
                    });
                })
                .detach();
            }
            InputEvent::PressEnter { secondary, .. } => {
                if let Some(hit) = this.matches.get(this.selected_idx) {
                    cx.emit(QuickOpenEvent::SelectFile {
                        path: hit.file.path.clone(),
                        split_right: *secondary,
                    });
                }
            }
            _ => {}
        });

        Self {
            files,
            matches,
            selected_idx: 0,
            input,
            appearance,
            colors,
            generation,
            scroll_handle: ScrollHandle::new(),
            _subscriptions: vec![sub],
        }
    }

    pub fn set_appearance(&mut self, appearance: AppearanceSettings, cx: &mut Context<Self>) {
        self.colors = appearance.colors;
        self.appearance = appearance;
        cx.notify();
    }

    pub fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let len = self.matches.len() as isize;
        self.selected_idx = (self.selected_idx as isize + delta).rem_euclid(len) as usize;
        self.scroll_handle.scroll_to_item(self.selected_idx);
        cx.notify();
    }
}

impl Render for QuickOpenModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let count = self.matches.len();
        let selected_idx = self.selected_idx;
        let quick_open_badge = fmt_shortcut("P");
        let split_shortcut = fmt_shortcut("Enter");
        let footer_hint = match locale {
            UiLocale::ZhCn => format!("Enter 打开 · {split_shortcut} / ◫ 右侧分屏打开"),
            UiLocale::EnUs => format!("Enter open · {split_shortcut} / ◫ open in split pane"),
        };
        let count_label = if count == 0 {
            s.search.no_results.to_string()
        } else {
            match locale {
                UiLocale::ZhCn => format!("{count} 项"),
                UiLocale::EnUs => format!("{count} items"),
            }
        };

        div()
            .id("quick-open-backdrop")
            .absolute()
            .inset_0()
            .bg(GitVeinColors::with_alpha(c.background, 0.72))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(56.0))
            .px_4()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(QuickOpenEvent::Close)),
            )
            .capture_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "down" => {
                        this.move_selection(1, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    "up" => {
                        this.move_selection(-1, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    "escape" => {
                        cx.emit(QuickOpenEvent::Close);
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .id("quick-open-card")
                    .w(px(self.appearance.scale(620.0)))
                    .max_w(gpui::relative(0.92))
                    .max_h(gpui::relative(0.80))
                    .rounded(px(8.0))
                    .bg(rgb(c.card))
                    .border_1()
                    .border_color(rgb(c.border))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .p_2p5()
                            .border_b_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .bg(rgb(c.primary))
                                    .text_color(rgb(c.primary_foreground))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .flex_shrink_0()
                                    .child(quick_open_badge),
                            )
                            .child(div().flex_1().child(Input::new(&self.input).small()))
                            .child(
                                div()
                                    .id("quick-open-esc")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(rgb(c.border))
                                    .text_xs()
                                    .text_color(rgb(c.muted_foreground))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(QuickOpenEvent::Close);
                                    }))
                                    .child("ESC"),
                            ),
                    )
                    .child(
                        div()
                            .id("quick-open-list")
                            .track_scroll(&self.scroll_handle)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_1p5()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .children(self.matches.iter().enumerate().map(|(i, m)| {
                                let is_sel = i == selected_idx;
                                let p_open = m.file.path.clone();
                                let p_split = m.file.path.clone();
                                let is_md = m.file.file_name.ends_with(".md");
                                div()
                                    .id(("qo-item", i))
                                    .px_2()
                                    .py_1p5()
                                    .text_size(rems(0.8125))
                                    .rounded(px(4.0))
                                    .bg(if is_sel {
                                        GitVeinColors::with_alpha(c.primary, 0.18)
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .hover(move |st| {
                                        if !is_sel {
                                            st.bg(GitVeinColors::with_alpha(c.foreground, 0.06))
                                        } else {
                                            st
                                        }
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(QuickOpenEvent::SelectFile {
                                            path: p_open.clone(),
                                            split_right: false,
                                        });
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(if is_md { "◈" } else { "◇" }),
                                            )
                                            .child(
                                                div()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(c.foreground))
                                                    .flex_shrink_0()
                                                    .child(m.file.file_name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(m.file.rel_path.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(("qo-split", i))
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded(px(3.0))
                                            .bg(rgb(c.background))
                                            .border_1()
                                            .border_color(rgb(c.border))
                                            .hover(move |st| st.border_color(rgb(c.primary)))
                                            .text_color(rgb(c.muted_foreground))
                                            .flex_shrink_0()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(QuickOpenEvent::SelectFile {
                                                    path: p_split.clone(),
                                                    split_right: true,
                                                });
                                            }))
                                            .child("◫"),
                                    )
                            })),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_1p5()
                            .bg(rgb(c.sidebar))
                            .border_t_1()
                            .border_color(rgb(c.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(rgb(c.muted_foreground))
                            .child(footer_hint)
                            .child(count_label),
                    ),
            )
    }
}
