//! The snip's toolbar: a small bar at the top centre of the monitor the pointer was on, with the three modes (Region, Window, Screen)
//! and a close button. It is its own window, above the overlays, on HyperGlass when rustyfiles is; until the glass runs (or when it
//! cannot) it paints a plain panel in the palette's card colour, so it is never see-through with nothing behind it.
//!
//! It never takes the foreground (see `mod.rs`): a click on a button is a click, and nothing changes hands.
//!
//! The look follows inalterm's controls: the logo, then the modes as one segmented track whose chosen part is outlined and written in
//! the accent (a tint, not a block of colour), then the close button. Hover and press tint every part, so a press always shows.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use std::sync::Arc;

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

/// The logo's mark the bar starts with (scissors in four screen corners, without its tile: it reads on the glass).
const LOGO: &[u8] = include_bytes!("../../assets/hypersnip-mark.png");

pub struct ToolbarView {
    state: Entity<State>,
    logo: Arc<Image>,
    hwnd: isize,
    popup: PopupGlass,
    _watch: Option<Task<()>>,
    _sub: Subscription,
}

impl ToolbarView {
    pub fn new(state: Entity<State>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&state, |_, _, cx| cx.notify());
        let hwnd = super::hwnd_of(window);
        ToolbarView { state, logo: Arc::new(Image::from_bytes(ImageFormat::PNG, LOGO.to_vec())), hwnd, popup: PopupGlass::none(), _watch: None, _sub: sub }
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
        let (hover, pressed, accent) = (c.hover, c.pressed, c.accent);
        let tint = |a: f32| Hsla { a, ..accent };
        let mut track = h_flex()
            .h(px(38.))
            .p(px(3.))
            .gap(px(2.))
            .items_center()
            .rounded(px(10.))
            .bg(Hsla { a: c.field.a * 0.7, ..c.field })
            .border_1()
            .border_color(c.separator);
        for (i, (mode, icon, label, tip)) in modes().into_iter().enumerate() {
            let on = mode == current;
            track = track.child(
                h_flex()
                    .id(("snip-mode", i))
                    .h_full()
                    .px(px(12.))
                    .gap(px(7.))
                    .items_center()
                    .rounded(px(7.))
                    .border_1()
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .when(on, move |d| d.bg(tint(0.16)).border_color(tint(0.85)).text_color(accent).hover(move |s| s.bg(tint(0.22))).active(move |s| s.bg(tint(0.30))))
                    .when(!on, move |d| d.border_color(transparent_black()).text_color(c.secondary).hover(move |s| s.bg(hover).text_color(c.text)).active(move |s| s.bg(pressed)))
                    .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(w, cx))
                    .child(Icon::new(icon).size(px(16.)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx))),
            );
        }
        h_flex()
            .id("snip-toolbar")
            .size_full()
            .font_family(super::ui_font(cx))
            .bg(fill)
            .pl(px(10.))
            .pr(px(7.))
            .gap(px(8.))
            .items_center()
            .text_color(c.text)
            .text_size(px(13.))
            .child(img(self.logo.clone()).size(px(24.)).flex_shrink_0())
            .child(track)
            .child(div().flex_1())
            .child(
                h_flex()
                    .id("snip-close")
                    .size(px(36.))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_color(c.secondary)
                    .hover(move |s| s.bg(hover).text_color(c.text))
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
