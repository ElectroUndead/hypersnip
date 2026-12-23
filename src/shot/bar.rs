//! What the snip's small windows (the toolbar and the notice) share: the glass behind them and the fill they paint. With rustyfiles'
//! backdrop on HyperGlass the engine is attached to the window and the fill is a veil over it; until the glass runs (or when it cannot,
//! or when rustyfiles is not on glass at all) the window paints a plain panel in the palette's card colour, so it is never see-through
//! with nothing behind it.

use std::time::Duration;

use gpui_kit::*;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};

use crate::glass::{Glass, Poll};
use crate::look::{self, Look};

pub struct PopupGlass {
    glass: Glass,
}

impl PopupGlass {
    /// No glass: the plain fill.
    pub fn none() -> PopupGlass {
        PopupGlass { glass: Glass::default() }
    }

    /// Attaches the glass when the look asks for it. A window that cannot get glass is not an error: it keeps the plain fill.
    pub fn start(hwnd: isize, look: &Look) -> PopupGlass {
        let mut p = PopupGlass::none();
        if look.glass && Glass::AVAILABLE && hwnd != 0 {
            // (with glass the window stays out of capture, or the glass would show a bent copy of this very window behind it)
            keep_out_of_capture(hwnd);
            if !p.glass.start(hwnd, look.palette.dark) {
                log::warn!("HyperGlass did not start on a snip window: {}", p.glass.failure().unwrap_or_default());
            }
        }
        p
    }

    /// Whether the glass is drawn now.
    pub fn shown(&self) -> bool {
        self.glass.shown()
    }

    /// The panel's fill: the card colour, opaque, or over a running glass the same colour as a veil (rustyfiles' surface setting
    /// decides how strong).
    pub fn fill(&self, look: &Look, surface: u8) -> Hsla {
        let card = look.palette.card_bg;
        if self.shown() { Hsla { a: veil_alpha(surface), ..card } } else { Hsla { a: 1.0, ..card } }
    }

    /// The glass goes (the window is going).
    pub fn release(&mut self) {
        self.glass.stop();
    }
}

/// The veil's strength over a running glass, from rustyfiles' surface setting 0-100 (the same range `look::over_glass` gives its bars).
pub fn veil_alpha(surface: u8) -> f32 {
    0.40 + 0.30 * f32::from(surface.min(100)) / 100.0
}

/// Keeps the window out of screen capture (and so out of the glass' own picture, and out of a GIF recording).
pub(super) fn keep_out_of_capture(hwnd: isize) -> bool {
    // SAFETY: a window of this process
    match unsafe { SetWindowDisplayAffinity(HWND(hwnd as *mut _), WDA_EXCLUDEFROMCAPTURE) } {
        Ok(()) => true,
        Err(e) => {
            log::warn!("a window could not be kept out of capture: {e}");
            false
        }
    }
}

/// Looks at the engine until it has drawn or given up, and redraws the view then. The task ends with the view.
pub fn watch<V: 'static>(cx: &mut Context<V>, pick: fn(&mut V) -> &mut PopupGlass) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(60)).await;
            let Ok(go_on) = this.update(cx, |v, cx| {
                let g = &mut pick(v).glass;
                let generation = g.generation();
                match g.poll(generation) {
                    Poll::Stop => false,
                    Poll::Starting => true,
                    Poll::Running { first } => {
                        if first {
                            cx.notify();
                        }
                        true
                    }
                    Poll::Failed => {
                        cx.notify();
                        false
                    }
                }
            }) else {
                break;
            };
            if !go_on {
                break;
            }
        }
    })
}

/// The colours the small windows paint with, from the look.
pub struct Colors {
    pub text: Hsla,
    pub secondary: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub separator: Hsla,
    pub field: Hsla,
}

impl Colors {
    pub fn of(look: &Look) -> Colors {
        let p = &look.palette;
        Colors { text: p.text, secondary: p.text_secondary, accent: p.accent, on_accent: p.accent_text, hover: p.hover, pressed: p.pressed, separator: p.divider, field: p.tile_bg }
    }
}

/// The glass look for a view's window: what to read in `render`.
pub fn look_of(cx: &App) -> (Look, u8) {
    (look::current(cx), look::current_rf(cx).hg[4])
}

#[cfg(test)]
mod tests {
    // (explicit names: a glob would bring in the toolkit's `test` attribute)
    use super::veil_alpha;

    #[test]
    fn the_veil_is_between_forty_and_seventy_percent() {
        assert_eq!(veil_alpha(0), 0.40);
        assert!((veil_alpha(100) - 0.70).abs() < 1e-6);
        assert_eq!(veil_alpha(250), veil_alpha(100), "held to the range");
    }
}
