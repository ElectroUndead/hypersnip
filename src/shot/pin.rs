//! A pinned screenshot window: borderless, always-on-top, draggable, zoomable with the mouse wheel,
//! and closable via Escape, right-click, or the hover close button. Multiple pinned windows can stay
//! on screen at the same time.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::*;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, HWND_TOPMOST, HTCAPTION, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SendMessageW, SetWindowPos, WM_NCLBUTTONDOWN,
};

use crate::rect::Rect;

const MIN_SCALE: f32 = 0.25;
const MAX_SCALE: f32 = 4.0;
const MIN_SIDE_PX: i32 = 48;

/// Clamps and computes the new pixel size for a pinned window after a zoom step.
pub fn scaled_size(base_w: u32, base_h: u32, scale: f32) -> (i32, i32) {
    let s = scale.clamp(MIN_SCALE, MAX_SCALE);
    let w = ((base_w as f32) * s).round().max(MIN_SIDE_PX as f32) as i32;
    let h = ((base_h as f32) * s).round().max(MIN_SIDE_PX as f32) as i32;
    (w, h)
}

/// Positions a newly created pinned window at `rect` as an always-on-top borderless window.
pub fn place_pinned(hwnd: isize, rect: Rect) {
    if hwnd == 0 {
        return;
    }
    // SAFETY: our own window handle.
    unsafe {
        let _ = SetWindowPos(
            HWND(hwnd as *mut _),
            Some(HWND_TOPMOST),
            rect.left,
            rect.top,
            rect.width().max(MIN_SIDE_PX),
            rect.height().max(MIN_SIDE_PX),
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
    }
}

fn begin_native_drag(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    // SAFETY: standard Win32 caption-drag initiation on our own window.
    unsafe {
        let _ = ReleaseCapture();
        let _ = SendMessageW(HWND(hwnd as *mut _), WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
    }
}

fn resize_pinned(hwnd: isize, width: i32, height: i32) {
    if hwnd == 0 {
        return;
    }
    // SAFETY: our own window handle.
    unsafe {
        let h = HWND(hwnd as *mut _);
        let mut r = RECT::default();
        if GetWindowRect(h, &mut r).is_ok() {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), r.left, r.top, width, height, SWP_NOMOVE | SWP_NOACTIVATE);
        } else {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, width, height, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

pub struct PinView {
    image: Arc<RenderImage>,
    base_w: u32,
    base_h: u32,
    scale: f32,
    focus: FocusHandle,
}

impl PinView {
    pub fn new(image: Arc<RenderImage>, base_w: u32, base_h: u32, cx: &mut Context<Self>) -> Self {
        cx.on_release(|_, cx| {
            super::pin_closed(cx);
        })
        .detach();
        PinView { image, base_w, base_h, scale: 1.0, focus: cx.focus_handle() }
    }

    fn close(window: &mut Window, cx: &mut Context<Self>) {
        let _ = cx;
        window.remove_window();
    }

    fn zoom(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let dy = match ev.delta {
            ScrollDelta::Lines(p) => p.y,
            ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
        };
        if dy == 0.0 {
            return;
        }
        let factor = if dy > 0.0 { 1.1 } else { 1.0 / 1.1 };
        let next = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        if (next - self.scale).abs() < 0.001 {
            return;
        }
        self.scale = next;
        let (w, h) = scaled_size(self.base_w, self.base_h, self.scale);
        // resized from a task: inside this handler the app is held, and the window's new size would never reach the toolkit
        let hwnd = super::hwnd_of(window);
        cx.spawn(async move |_, _| resize_pinned(hwnd, w, h)).detach();
        cx.notify();
    }
}

impl Render for PinView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let image = self.image.clone();
        div()
            .id("pin-window")
            .group("pin")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .border_1()
            .border_color(hsla(0.0, 0.0, 1.0, 0.35))
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    begin_native_drag(super::hwnd_of(window));
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, _, window, cx| Self::close(window, cx)),
            )
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| this.zoom(ev, window, cx)))
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    Self::close(window, cx);
                }
            }))
            .child(img(image).size_full())
            .child(
                div()
                    .id("pin-close")
                    .absolute()
                    .top(px(6.))
                    .right(px(6.))
                    .size(px(24.))
                    .rounded_full()
                    .bg(hsla(0.0, 0.0, 0.08, 0.72))
                    .hover(|s| s.bg(hsla(0.0, 0.75, 0.45, 0.92)))
                    .text_color(gpui::white())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .opacity(0.0)
                    .group_hover("pin", |s| s.opacity(1.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|_, _, window, cx| Self::close(window, cx)))
                    .child(Icon::new(IconName::X).size(px(13.))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::scaled_size;

    #[test]
    fn scaled_size_clamps_bounds_and_keeps_ratio() {
        assert_eq!(scaled_size(400, 200, 1.0), (400, 200));
        assert_eq!(scaled_size(400, 200, 2.0), (800, 400));
        assert_eq!(scaled_size(400, 200, 10.0), (1600, 800));
        assert_eq!(scaled_size(400, 200, 0.01), (100, 50));
        assert_eq!(scaled_size(100, 100, 0.25), (48, 48));
    }
}
