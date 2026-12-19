//! The snip's toolbar: a small bar at the top centre of the monitor the pointer was on, with the three modes (Region, Window, Screen)
//! and a close button. It is its own window, above the overlays, on HyperGlass when rustyfiles is; until the glass runs (or when it
//! cannot) it paints a plain panel in the palette's card colour, so it is never see-through with nothing behind it.
//!
//! It never takes the foreground (see `mod.rs`): a click on a button is a click, and nothing changes hands.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::State;
use super::bar::{self, Colors, PopupGlass};
use crate::snip::model::Mode;
use crate::text;

/// The buttons, in order: the mode, its icon, its name, what it does.
fn modes() -> [(Mode, IconName, &'static str, &'static str); 3] {
    [
        (Mode::Region, IconName::Crop, text::mode_region(), text::mode_region_tip()),
        (Mode::Window, IconName::AppWindow, text::mode_window(), text::mode_window_tip()),
        (Mode::Screen, IconName::Monitor, text::mode_screen(), text::mode_screen_tip()),
    ]
}

pub struct ToolbarView {
    state: Entity<State>,
    hwnd: isize,
    popup: PopupGlass,
    _watch: Option<Task<()>>,
    _sub: Subscription,
}

impl ToolbarView {
    pub fn new(state: Entity<State>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&state, |_, _, cx| cx.notify());
        let hwnd = super::hwnd_of(window);
        ToolbarView { state, hwnd, popup: PopupGlass::none(), _watch: None, _sub: sub }
    }

    /// The window has its place and is shown: the glass goes behind it. A window that cannot get glass keeps the plain fill.
    pub fn start_glass(&mut self, cx: &mut Context<Self>) {
        if self.popup.shown() || self._watch.is_some() {
            return;
        }
        self.popup = PopupGlass::start(self.hwnd, &crate::look::current(cx));
        self._watch = Some(bar::watch(cx, |t: &mut ToolbarView| &mut t.popup));
    }

    /// The window is going.
    pub fn release_glass(&mut self) {
        self._watch = None;
        self.popup.release();
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.model.set_mode(mode);
            cx.notify();
        });
    }
}

impl Render for ToolbarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (look, surface) = bar::look_of(cx);
        let c = Colors::of(&look);
        let fill = self.popup.fill(&look, surface);
        let current = self.state.read(cx).model.mode();
        let (hover, pressed) = (c.hover, c.pressed);
        let mut row = h_flex()
            .id("snip-toolbar")
            .size_full()
            .font_family(super::ui_font(cx))
            .bg(fill)
            .px(px(8.))
            .gap(px(4.))
            .items_center()
            .text_color(c.text)
            .text_size(px(13.));
        for (i, (mode, icon, label, tip)) in modes().into_iter().enumerate() {
            let on = mode == current;
            let (accent, on_accent) = (c.accent, c.on_accent);
            row = row.child(
                h_flex()
                    .id(("snip-mode", i))
                    .h(px(36.))
                    .px(px(12.))
                    .gap(px(7.))
                    .items_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(on, move |d| d.bg(accent).text_color(on_accent))
                    .when(!on, move |d| d.hover(move |s| s.bg(hover)).active(move |s| s.bg(pressed)))
                    .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(w, cx))
                    .child(Icon::new(icon).size(px(16.)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx))),
            );
        }
        row.child(div().w(px(1.)).h(px(22.)).mx(px(4.)).flex_shrink_0().bg(c.separator)).child(
            h_flex()
                .id("snip-close")
                .size(px(36.))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(pressed))
                .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(text::close()).build(w, cx))
                .child(Icon::new(IconName::X).size(px(16.)))
                .on_click(cx.listener(|_, _, _, cx| cx.defer(super::cancel))),
        )
    }
}

#[cfg(test)]
mod tests {
    // (explicit names: a glob would bring in the toolkit's `test` attribute)
    use super::{Mode, modes};

    #[test]
    fn the_buttons_are_the_three_modes_and_the_region_one_is_the_default() {
        let m = modes();
        assert_eq!(m.map(|(mode, ..)| mode), [Mode::Region, Mode::Window, Mode::Screen]);
        assert_eq!(Mode::default(), Mode::Region);
        assert_eq!(m.map(|(.., label, _)| label), ["Region", "Window", "Screen"]);
    }
}
