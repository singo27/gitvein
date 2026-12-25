//! Linux Wayland/CSD window frame helpers (titlebar move, resize handles, CSD controls).
//!
//! Adapted from GitHalo (`client/src/ui/linux_window.rs`, Apache-2.0) to fit GitVein's
//! 32px minimal titlebar while respecting compositor-managed decorations when present.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    div, prelude::*, px, rgb, App, CursorStyle, Decorations, Div, MouseButton, MouseMoveEvent,
    Pixels, Point, ResizeEdge, Stateful, Tiling, Window, WindowButton, WindowButtonLayout,
};

use crate::theme::GitVeinColors;

const BUTTON_SIZE: f32 = 22.0;
const BUTTON_GAP: f32 = 5.0;

#[derive(Default)]
pub struct WindowFrame {
    buttons: Option<WindowButtonLayout>,
    maximized: bool,
    resize: Option<Tiling>,
    drag_origin: Rc<Cell<Option<Point<Pixels>>>>,
}

impl WindowFrame {
    pub fn update(&mut self, window: &Window, cx: &App) {
        self.buttons = None;
        self.resize = None;
        let Decorations::Client { tiling } = window.window_decorations() else {
            return;
        };
        if window.is_fullscreen() {
            return;
        }
        self.maximized = window.is_maximized();
        let controls = window.window_controls();
        let mut buttons = cx.button_layout().unwrap_or_else(fallback_button_layout);
        for slot in buttons.left.iter_mut().chain(&mut buttons.right) {
            match slot {
                Some(WindowButton::Minimize) if !controls.minimize || !window.is_minimizable() => {
                    *slot = None;
                }
                Some(WindowButton::Maximize) if !controls.maximize || !window.is_resizable() => {
                    *slot = None;
                }
                _ => {}
            }
        }
        self.buttons = Some(buttons);
        if !self.maximized && window.is_resizable() {
            self.resize = Some(tiling);
        }
    }

    pub fn has_client_decorations(&self) -> bool {
        self.buttons.is_some()
    }

    pub fn render_csd_controls(
        &self,
        colors: GitVeinColors,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Option<Div> {
        let buttons = self.buttons?;
        let side: Vec<WindowButton> = buttons
            .right
            .into_iter()
            .flatten()
            .chain(buttons.left.into_iter().flatten())
            .collect();
        if side.is_empty() {
            return None;
        }
        let maximized = self.maximized;
        let on_close = Rc::new(on_close);
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(BUTTON_GAP))
                .pl(px(6.0))
                .children(side.into_iter().map(move |btn| {
                    let (glyph, is_close) = match btn {
                        WindowButton::Minimize => ("─", false),
                        WindowButton::Maximize if maximized => ("❐", false),
                        WindowButton::Maximize => ("□", false),
                        WindowButton::Close => ("×", true),
                    };
                    let hover_bg = if is_close {
                        rgb(colors.error)
                    } else {
                        rgb(colors.accent)
                    };
                    let on_close = Rc::clone(&on_close);
                    div()
                        .id(btn.id())
                        .size(px(BUTTON_SIZE))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(rgb(colors.muted_foreground))
                        .hover(move |s| {
                            s.bg(hover_bg).text_color(if is_close {
                                rgb(0xffffff)
                            } else {
                                rgb(colors.foreground)
                            })
                        })
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| match btn {
                            WindowButton::Minimize => window.minimize_window(),
                            WindowButton::Maximize => window.zoom_window(),
                            WindowButton::Close => {
                                on_close(window, cx);
                                window.remove_window();
                            }
                        })
                        .child(glyph)
                })),
        )
    }

    pub fn drag_region(&self, area: Div) -> Div {
        if self.buttons.is_none() {
            return area;
        }
        let press = self.drag_origin.clone();
        let release = press.clone();
        let outside = press.clone();
        area.min_w(px(64.0))
            .on_mouse_down(MouseButton::Left, move |event, window, _| {
                if event.click_count == 2 {
                    press.set(None);
                    if window.window_controls().maximize && window.is_resizable() {
                        window.zoom_window();
                    }
                } else {
                    press.set(Some(event.position));
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, _, _| release.set(None))
            .on_mouse_down_out(move |_, _, _| outside.set(None))
            .on_mouse_down(MouseButton::Right, |event, window, _| {
                if window.window_controls().window_menu {
                    window.show_window_menu(event.position);
                }
            })
    }

    pub fn handle_drag(&self, event: &MouseMoveEvent, window: &Window) {
        let Some(origin) = self.drag_origin.get() else {
            return;
        };
        if self.buttons.is_none() || event.pressed_button != Some(MouseButton::Left) {
            self.drag_origin.set(None);
        } else if moved_past_threshold(origin, event.position) {
            self.drag_origin.set(None);
            window.start_window_move();
        }
    }

    pub fn with_resize_handles(&self, root: Stateful<Div>) -> Stateful<Div> {
        let Some(tiling) = self.resize else {
            return root;
        };
        root.children(resize_edges(tiling).map(resize_handle))
    }
}

fn fallback_button_layout() -> WindowButtonLayout {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        WindowButtonLayout::linux_default()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        WindowButtonLayout {
            left: [None; 3],
            right: [
                Some(WindowButton::Minimize),
                Some(WindowButton::Maximize),
                Some(WindowButton::Close),
            ],
        }
    }
}

fn moved_past_threshold(origin: Point<Pixels>, position: Point<Pixels>) -> bool {
    (position.x - origin.x)
        .abs()
        .max((position.y - origin.y).abs())
        >= px(3.0)
}

fn resize_edges(t: Tiling) -> impl Iterator<Item = ResizeEdge> {
    use ResizeEdge::*;
    [
        (Top, t.top),
        (Right, t.right),
        (Bottom, t.bottom),
        (Left, t.left),
        (TopLeft, t.top || t.left),
        (TopRight, t.top || t.right),
        (BottomLeft, t.bottom || t.left),
        (BottomRight, t.bottom || t.right),
    ]
    .into_iter()
    .filter_map(|(edge, tiled)| (!tiled).then_some(edge))
}

fn resize_handle(edge: ResizeEdge) -> Div {
    use ResizeEdge::*;
    let handle =
        div()
            .absolute()
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            });
    let border = px(4.0);
    let corner = px(10.0);
    match edge {
        Top => handle
            .top_0()
            .left_0()
            .w_full()
            .h(border)
            .cursor(CursorStyle::ResizeUpDown),
        Bottom => handle
            .bottom_0()
            .left_0()
            .w_full()
            .h(border)
            .cursor(CursorStyle::ResizeUpDown),
        Left => handle
            .top_0()
            .left_0()
            .h_full()
            .w(border)
            .cursor(CursorStyle::ResizeLeftRight),
        Right => handle
            .top_0()
            .right_0()
            .h_full()
            .w(border)
            .cursor(CursorStyle::ResizeLeftRight),
        TopLeft => handle
            .top_0()
            .left_0()
            .size(corner)
            .cursor(CursorStyle::ResizeUpLeftDownRight),
        BottomRight => handle
            .bottom_0()
            .right_0()
            .size(corner)
            .cursor(CursorStyle::ResizeUpLeftDownRight),
        TopRight => handle
            .top_0()
            .right_0()
            .size(corner)
            .cursor(CursorStyle::ResizeUpRightDownLeft),
        BottomLeft => handle
            .bottom_0()
            .left_0()
            .size(corner)
            .cursor(CursorStyle::ResizeUpRightDownLeft),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titlebar_drag_threshold_and_tiled_edges() {
        let origin = gpui::point(px(50.0), px(16.0));
        assert!(!moved_past_threshold(
            origin,
            gpui::point(px(52.0), px(14.0))
        ));
        assert!(moved_past_threshold(
            origin,
            gpui::point(px(47.0), px(16.0))
        ));
        assert_eq!(resize_edges(Tiling::default()).count(), 8);
        assert_eq!(resize_edges(Tiling::tiled()).count(), 0);
    }
}
