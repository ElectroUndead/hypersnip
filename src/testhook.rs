//! A way to drive the overlay without a keyboard or a mouse, for the tests of a DEBUG build only (nothing of this exists in a release
//! build). The overlay never takes the foreground, so no key or click may be sent to it from outside: instead `HYPERSNIP_TEST` lists
//! steps the overlay carries out itself, one every 1.2 seconds after a first pause, through the same functions a key or a click calls:
//!
//! `point=X,Y` (the pointer moves there, virtual-screen pixels), `tab`, `full`, `take=L,T,R,B`, `cancel`, `wait` (nothing).
//! Steps are separated by `;`. `HYPERSNIP_TEST_NOCLIP=1` swaps the clipboard for one that takes everything and keeps nothing, so a test
//! run does not touch the user's own clipboard.

use std::time::Duration;

use crate::rect::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Point(i32, i32),
    Tab,
    Full,
    Take(Rect),
    Cancel,
    Wait,
}

pub fn parse(text: &str) -> Vec<Step> {
    let nums = |s: &str| -> Vec<i32> { s.split(',').filter_map(|n| n.trim().parse().ok()).collect() };
    text.split(';')
        .filter_map(|raw| {
            let raw = raw.trim();
            let (name, arg) = raw.split_once('=').unwrap_or((raw, ""));
            match (name, nums(arg).as_slice()) {
                ("point", [x, y]) => Some(Step::Point(*x, *y)),
                ("take", [l, t, r, b]) => Some(Step::Take(Rect::new(*l, *t, *r, *b))),
                ("tab", _) => Some(Step::Tab),
                ("full", _) => Some(Step::Full),
                ("cancel", _) => Some(Step::Cancel),
                ("wait", _) => Some(Step::Wait),
                _ => None,
            }
        })
        .collect()
}

/// Whether the clipboard is to be left alone.
pub fn no_clipboard() -> bool {
    std::env::var_os("HYPERSNIP_TEST_NOCLIP").is_some_and(|v| v == "1")
}

/// Starts the steps of `HYPERSNIP_TEST` for the overlay that has just come up (nothing without the variable).
pub fn run(cx: &mut gpui_kit::App) {
    let steps = std::env::var("HYPERSNIP_TEST").map(|t| parse(&t)).unwrap_or_default();
    if steps.is_empty() {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(1500)).await;
        for step in steps {
            cx.update(|cx| crate::shot::test_step(step, cx));
            cx.background_executor().timer(Duration::from_millis(1200)).await;
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_read_and_nonsense_is_skipped() {
        assert_eq!(
            parse("point=10,20; tab;full;take=1,2,30,40;cancel;wait;nope;point=1;take=1,2"),
            vec![Step::Point(10, 20), Step::Tab, Step::Full, Step::Take(Rect::new(1, 2, 30, 40)), Step::Cancel, Step::Wait]
        );
        assert!(parse("").is_empty());
    }
}
