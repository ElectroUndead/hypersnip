//! The snip's interface: one borderless window per monitor that shows the frozen screen dimmed, the small toolbar, and the notice that
//! follows. The Windows half is `crate::snip` (capture, geometry, the pictures' bytes, the clipboard, the file). Taken from rustyfiles'
//! built-in snip (`rf-app/src/snip/`, MIT, the same author) and adapted: its own look and settings, snapping to windows on by default,
//! Tab and F, a delay.
//!
//! HOW TO START IT
//! * the tray icon (a click, or Snip / Snip after a delay in its menu) and the global hotkey of the settings, in the resident process;
//! * `hypersnip.exe --snip`: asks the resident one over the single-instance pipe (`win::single`); when none runs, a process of its own
//!   does one snip and ends when it is over ([`run_standalone`]). rustyfiles' Win+Shift+S starts it this way.
//!
//! WHAT RUNS WHEN. Nothing exists until a snip is asked for: no thread, no hook, no window, no memory. A snip is: one thread takes the
//! picture of every monitor (`BitBlt`, tens of milliseconds) and ends; the pictures live inside the textures the overlays draw (once:
//! the cut reads the same bytes); a timer of 30 ms looks at the keys while the overlay is up; on release the windows close and a thread
//! cuts, encodes, copies and (with the setting) saves; the notice stays six seconds. Then nothing is left.
//!
//! NOTHING TAKES THE FOREGROUND. Every window here is `WS_EX_NOACTIVATE` and answers a click's activation with `MA_NOACTIVATE` itself
//! (the toolkit answers `MA_ACTIVATE`): the program the user was in keeps the keyboard, a click does not raise an overlay over its own
//! toolbar, and there is nothing to give back. So the keys are not read from a focused window. While the overlay is up a hook for
//! Escape, Tab and F (`snip::keys`) reports them AND swallows them, so the same Escape does not also cancel the dialog or leave the
//! full-screen video underneath; if the hook cannot be installed Escape's state is looked at instead (`place::escape_down`) and the key
//! does reach the other program. Every other key still goes to the program underneath.
//!
//! NOTHING STAYS UP BY ITSELF. An overlay that is up is taken away when another program comes to the front (Alt+Tab, a call, a lock
//! screen), when a monitor is plugged or unplugged, and after two minutes (`plan::SessionWatch`); a picture that has not come in ten
//! seconds is given up. Every failure before the overlay stands ends in the notice "The snip could not be taken", never in silence. A
//! second start while an overlay is up closes it and begins again.
//!
//! THE FILES
//! | file | what |
//! |---|---|
//! | `plan.rs` | pure: where the toolbar and the notice go, what is dimmed, the notice's words and rules, the Escape edge |
//! | `finish.rs` | the cut, the formats, the clipboard and the file, over a clipboard trait |
//! | `overlay.rs` | the window of one monitor |
//! | `toolbar.rs` | Region / Window / Screen and the close button |
//! | `notice.rs` | "Copied to the clipboard" and Save |
//! | `bar.rs` | the glass and the fill the toolbar and the notice share |

mod bar;
mod finish;
mod notice;
mod overlay;
pub mod plan;
mod toolbar;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::rect::Rect;
use crate::settings::Settings;
use crate::snip::capture::Captured;
use crate::snip::geom::Monitor;
use crate::snip::keys::{Key, KeyGrab};
use crate::snip::model::{Model, Outcome};
use crate::win::monitors::MonitorInfo;
use finish::{Output, Source};
use notice::NoticeView;
use overlay::OverlayView;
use toolbar::ToolbarView;


/// A picture is being taken (between the key and the overlay).
static CAPTURING: AtomicBool = AtomicBool::new(false);
/// Threads that are cutting and copying (between the release and the notice).
static WORKING: AtomicUsize = AtomicUsize::new(0);
/// This process is `--snip`: it ends when the snip is over.
static STANDALONE: AtomicBool = AtomicBool::new(false);

/// What the overlay's windows share: the model (the mode, the drag, the highlight) and the pictures.
pub struct State {
    pub model: Model,
    /// One per monitor, in the model's order.
    pub sources: Vec<Source>,
}

/// The overlay that is up.
struct Session {
    state: Entity<State>,
    overlays: Vec<WindowHandle<OverlayView>>,
    toolbar: Option<WindowHandle<ToolbarView>>,
    // (kept alive: dropping them stops them)
    _tasks: Vec<Task<()>>,
    /// The hook that takes the keys from the program underneath; it goes off with the session.
    _keys: Option<KeyGrab>,
}

impl Global for Session {}

/// The notice that is up.
struct NoticeHost {
    handle: WindowHandle<NoticeView>,
}

impl Global for NoticeHost {}

/// The window's own handle (0 when it has none).
pub(crate) fn hwnd_of(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// A snip is over; a `--snip` process has nothing more to do when nothing of it is left.
fn ended(cx: &mut App) {
    if STANDALONE.load(Ordering::Relaxed)
        && plan::nothing_left(CAPTURING.load(Ordering::Relaxed), WORKING.load(Ordering::Relaxed), cx.has_global::<Session>(), cx.has_global::<NoticeHost>())
    {
        cx.quit();
    }
}

/// Work that has to finish whatever becomes of the windows (a write to the disk) is counted from here...
fn work_begin() {
    WORKING.fetch_add(1, Ordering::Relaxed);
}

/// ... to here.
fn work_end(cx: &mut App) {
    WORKING.fetch_sub(1, Ordering::Relaxed);
    ended(cx);
}

/// `--snip` with no resident HyperSnip: the process is only this. Called once the application runs.
pub fn run_standalone(delay: Duration, cx: &mut App) {
    STANDALONE.store(true, Ordering::Relaxed);
    if delay.is_zero() {
        start(cx);
    } else {
        start_after(delay, cx);
    }
    // (nothing started yet: a delay is a start that has not happened, and the process must outlive it)
    if delay.is_zero() {
        ended(cx);
    }
}

/// Starts a snip after `wait` (the tray's delay entries: the user arranges the screen first, menus and tooltips included).
pub fn start_after(wait: Duration, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(start);
    })
    .detach();
}

/// Starts a snip: the screen is captured on a thread, then the overlay opens. An overlay that is already up is closed and the snip
/// begins again; nothing is done while a picture is being taken or a copy is being made.
pub fn start(cx: &mut App) {
    let had_session = close_session(cx).is_some();
    if busy_for_start(cx) {
        log::info!("snip: one is already going on");
        return;
    }
    // the last snip's notice (or overlay) is put away first; the screen needs a moment to show the desktop without it
    let settle = cx.has_global::<NoticeHost>() || had_session;
    close_notice_window(cx);
    CAPTURING.store(true, Ordering::Relaxed);
    let (tx, rx) = futures::channel::oneshot::channel();
    let spawned = std::thread::Builder::new().name("hypersnip-capture".into()).spawn(move || {
        if settle {
            std::thread::sleep(Duration::from_millis(90));
        }
        let _ = tx.send(crate::snip::capture::capture_all());
    });
    if let Err(e) = spawned {
        CAPTURING.store(false, Ordering::Relaxed);
        return fail(&format!("the capture thread could not be started: {e}"), &[], cx);
    }
    cx.spawn(async move |cx| {
        // (a picture that never comes must not hold every later snip back: after the ceiling the wait is given up, and the thread, if
        // it ever answers, finds nobody)
        let timer = cx.background_executor().timer(Duration::from_millis(plan::CAPTURE_MAX_MS));
        let res = match futures::future::select(rx, timer).await {
            futures::future::Either::Left((r, _)) => Some(r),
            futures::future::Either::Right(_) => None,
        };
        cx.update(|cx| {
            CAPTURING.store(false, Ordering::Relaxed);
            match res {
                Some(Ok(Ok(captured))) => begin(captured, cx),
                Some(Ok(Err(e))) => fail(&format!("the screen could not be captured: {e}"), &[], cx),
                Some(Err(_)) => fail("the capture thread ended without a picture", &[], cx),
                None => fail("the capture did not finish in time", &[], cx),
            }
        });
    })
    .detach();
}

/// Something went wrong before the overlay could stand. The user pressed a key (or a button) and must hear that nothing came of it:
/// the notice says so on the monitor under the pointer. `monitors` may be empty (the capture did not get far enough to know them);
/// they are read then.
fn fail(why: &str, monitors: &[Monitor], cx: &mut App) {
    log::warn!("snip: {why}");
    let owned;
    let monitors = if monitors.is_empty() {
        owned = crate::snip::capture::monitors();
        &owned[..]
    } else {
        monitors
    };
    if monitors.is_empty() {
        return ended(cx);
    }
    let on = plan::toolbar_monitor(crate::snip::place::cursor(), monitors);
    open_notice(finish::Made::failed(why), on, monitors, cx);
}

/// Whether a capture or an interactive snip overlay is currently active.
#[allow(dead_code)]
pub fn active(cx: &App) -> bool {
    CAPTURING.load(Ordering::Relaxed) || cx.has_global::<Session>()
}

/// A snip may start unless a picture is being taken, an overlay is up or a copy is being made (a notice does not hold one back).
fn busy_for_start(cx: &App) -> bool {
    CAPTURING.load(Ordering::Relaxed) || WORKING.load(Ordering::Relaxed) > 0 || cx.has_global::<Session>()
}

fn display_of(m: &Monitor, infos: &[MonitorInfo], cx: &App) -> Option<DisplayId> {
    let info = infos.iter().find(|i| i.rect == m.rect)?;
    cx.displays()
        .into_iter()
        .find(|d| {
            let b = d.bounds();
            crate::win::monitors::is_same_display((f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)), info)
        })
        .map(|d| d.id())
}

/// A pop-up of the toolkit made hidden: it is shown by `snip::place` once it has its place, so it does not flash in the wrong one.
fn hidden_popup(x: f32, y: f32, w: f32, h: f32, display: Option<DisplayId>, background: WindowBackgroundAppearance) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(x), px(y)), size(px(w), px(h))))),
        display_id: display,
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: background,
        ..Default::default()
    }
}

fn begin(captured: Captured, cx: &mut App) {
    let Captured { shot, monitors, windows, took } = captured;
    log::info!("snip: {} monitor(s) captured in {} ms, {} window(s) listed", monitors.len(), took.as_millis(), windows.len());
    let mut sources = Vec::with_capacity(shot.parts.len());
    for (rect, f) in shot.parts {
        // (the bytes move into the picture: no second copy of a screen)
        let Some(source) = Source::from_frame(rect, f) else {
            return fail("a captured picture is not the size it says", &monitors, cx);
        };
        sources.push(source);
    }
    if sources.len() != monitors.len() {
        return fail(&format!("{} pictures for {} monitors", sources.len(), monitors.len()), &monitors, cx);
    }
    let infos = crate::win::monitors::list();
    let pointer = crate::snip::place::cursor();
    let on = plan::toolbar_monitor(pointer, &monitors);
    let mut model = Model::new(monitors.clone(), windows);
    // (the window under the pointer is outlined from the first frame, before the pointer has moved)
    if let Some(p) = pointer {
        model.pointer_moved(p);
    }
    let state = cx.new(|_| State { model, sources: sources.clone() });

    let mut overlays = Vec::new();
    let mut placed: Vec<(isize, Rect)> = Vec::new();
    for (i, m) in monitors.iter().enumerate() {
        let (x, y, w, h) = crate::win::monitors::logical_bounds(m.rect, m.scale);
        let opts = hidden_popup(x, y, w, h, display_of(m, &infos, cx), WindowBackgroundAppearance::Opaque);
        let (st, image) = (state.clone(), sources[i].image.clone());
        match cx.open_window_sync(opts, move |_, cx| cx.new(|cx| OverlayView::new(i, st, image, cx))) {
            Ok(h) => {
                if let Ok(hwnd) = h.update(cx, |_, window, _| hwnd_of(window)) {
                    placed.push((hwnd, m.rect));
                    overlays.push(h);
                }
            }
            Err(e) => log::warn!("snip: a window for a monitor could not be made: {e:#}"),
        }
    }
    if overlays.is_empty() {
        return fail("no overlay window could be made", &monitors, cx);
    }
    // the sources are held by the state and the views; this local copy is not needed any more
    drop(sources);

    let bar = plan::toolbar_rect(&monitors[on]);
    let (bx, by, bw, bh) = crate::win::monitors::logical_bounds(bar, monitors[on].scale);
    let toolbar_hwnd_and_handle = {
        let opts = hidden_popup(bx, by, bw, bh, display_of(&monitors[on], &infos, cx), WindowBackgroundAppearance::Transparent);
        let st = state.clone();
        match cx.open_window_sync(opts, move |window, cx| cx.new(|cx| ToolbarView::new(st, window, cx))) {
            Ok(h) => h.update(cx, |_, window, _| hwnd_of(window)).ok().map(|hwnd| (hwnd, h)),
            Err(e) => {
                log::warn!("snip: the toolbar could not be made: {e:#}");
                None
            }
        }
    };
    let toolbar = toolbar_hwnd_and_handle.as_ref().map(|(_, h)| *h);
    let toolbar_hwnd = toolbar_hwnd_and_handle.map(|(hwnd, _)| hwnd);

    // The keys: taken away from the program underneath by a hook for those keys while the overlay is up. If the hook cannot be
    // installed Escape's state is looked at instead (and the key then also reaches the other program).
    let grab = KeyGrab::start();
    if grab.is_none() {
        log::warn!("snip: the key hook could not be installed; Escape cancels but also reaches the program underneath, and Tab and F do nothing");
    }
    let started = Instant::now();
    let fg0 = crate::snip::place::foreground();
    let fg0_ours = fg0 != 0 && crate::snip::place::is_ours(fg0);
    let mut guard = plan::SessionWatch::new_with_ours(fg0, fg0_ours, crate::snip::place::screen_signature());
    let keys = cx.spawn(async move |cx| {
        let mut watch = plan::EscWatch::default();
        loop {
            cx.background_executor().timer(Duration::from_millis(30)).await;
            let keep_going = cx.update(|cx| {
                if !cx.has_global::<Session>() {
                    return false;
                }
                let pressed = if crate::snip::keys::active() {
                    crate::snip::keys::take_pressed()
                } else if watch.feed(crate::snip::place::escape_down()) {
                    vec![Key::Escape]
                } else {
                    Vec::new()
                };
                for key in pressed {
                    match key {
                        Key::Escape => {
                            cancel(cx);
                            return false;
                        }
                        Key::Tab => toggle_snap(cx),
                        Key::Full => {
                            if full_screen(cx) {
                                return false;
                            }
                        }
                    }
                }
                // nothing else ends an overlay nobody is looking at
                let fg = crate::snip::place::foreground();
                let ours = fg != 0 && crate::snip::place::is_ours(fg);
                let dragging = cx.try_global::<Session>().is_some_and(|s| s.state.read(cx).model.dragging());
                if let Some(why) = guard.check_drag(started.elapsed().as_millis() as u64, fg, ours, dragging, crate::snip::place::screen_signature()) {
                    log::info!("snip: ended by the watch: {why:?}");
                    cancel(cx);
                    return false;
                }
                true
            });
            if !keep_going {
                break;
            }
        }
    });
    cx.set_global(Session { state, overlays, toolbar, _tasks: vec![keys], _keys: grab });
    #[cfg(debug_assertions)]
    crate::testhook::run(cx);

    // the style, the procedure, the place and the show: from the message loop, the overlays first and the toolbar above them
    let bar_handle = toolbar;
    cx.spawn(async move |cx| {
        let mut shown = 0usize;
        for (hwnd, rect) in placed {
            if let Err(e) = crate::snip::place::prepare(hwnd) {
                log::warn!("snip: {e:#}");
                continue;
            }
            if crate::snip::place::place(hwnd, rect) {
                shown += 1;
            } else {
                log::warn!("snip: Windows refused to place an overlay");
            }
        }
        if shown == 0 {
            // nothing the user can see stands: the session is not kept (it would be invisible and hold every later snip back)
            cx.update(|cx| {
                close_session(cx);
                fail("no overlay window could be shown", &monitors, cx);
            });
            return;
        }
        if let (Some(hwnd), Some(h)) = (toolbar_hwnd, bar_handle) {
            crate::snip::place::prepare_small(hwnd);
            crate::snip::place::place_small(hwnd, bar);
            cx.update(|cx| {
                let _ = h.update(cx, |v, _, cx| v.start_glass(cx));
            });
        }
    })
    .detach();
}

/// Tab: snapping to windows on or off.
fn toggle_snap(cx: &mut App) {
    if let Some(state) = cx.try_global::<Session>().map(|s| s.state.clone()) {
        state.update(cx, |s, cx| {
            s.model.toggle_snap();
            cx.notify();
        });
    }
}

/// One step of the debug build's test script (`testhook`), through the functions a key or a click calls.
#[cfg(debug_assertions)]
pub(crate) fn test_step(step: crate::testhook::Step, cx: &mut App) {
    use crate::testhook::Step;
    let Some(state) = cx.try_global::<Session>().map(|s| s.state.clone()) else { return };
    match step {
        Step::Point(x, y) => state.update(cx, |s, cx| {
            s.model.pointer_moved((x, y));
            cx.notify();
        }),
        Step::Tab => toggle_snap(cx),
        Step::Full => {
            full_screen(cx);
        }
        Step::Take(region) => take(region, cx),
        Step::Cancel => cancel(cx),
        Step::Wait => {}
    }
}

/// F: the screen under the pointer is taken. True when the snip went on to its end (the session is closed).
fn full_screen(cx: &mut App) -> bool {
    let Some(state) = cx.try_global::<Session>().map(|s| s.state.clone()) else { return false };
    match state.update(cx, |s, _| s.model.full_screen()) {
        Outcome::Take(region) => {
            take(region, cx);
            true
        }
        _ => false,
    }
}

/// The overlay's windows close and the session ends. Returns what it held, so that the caller can still use its state.
fn close_session(cx: &mut App) -> Option<Session> {
    if !cx.has_global::<Session>() {
        return None;
    }
    let s = cx.remove_global::<Session>();
    for h in &s.overlays {
        let _ = h.update(cx, |v, window, _| {
            v.release_picture(window);
            window.remove_window();
        });
    }
    if let Some(h) = &s.toolbar {
        let _ = h.update(cx, |v, window, _| {
            v.release_glass();
            window.remove_window();
        });
    }
    Some(s)
}

/// Escape, a right click or the close button.
pub fn cancel(cx: &mut App) {
    if close_session(cx).is_some() {
        log::info!("snip: cancelled");
        ended(cx);
    }
}

/// The typeface the snip's windows write in: the one rustyfiles' look chose (applied to the component theme).
pub(crate) fn ui_font(cx: &App) -> gpui::SharedString {
    gpui_kit::component::theme::Theme::global(cx).font_family.clone()
}

/// The user took `region` (device px of the virtual screen): the overlay goes away at once and the rest happens on a thread.
fn take(region: Rect, cx: &mut App) {
    let Some(session) = close_session(cx) else { return };
    let (sources, monitors) = {
        let st = session.state.read(cx);
        (st.sources.clone(), st.model.monitors().to_vec())
    };
    drop(session);
    let on = plan::notice_monitor(&region, &monitors);
    let settings = cx.try_global::<Settings>().cloned().unwrap_or_default();
    let out = Output::of(&settings);
    work_begin();
    let (tx, rx) = futures::channel::oneshot::channel();
    let spawned = std::thread::Builder::new().name("hypersnip-copy".into()).spawn(move || {
        let made = finish::run(&sources, region, &settings, &out);
        // (the pictures go with this thread: the memory is back before the notice has been read)
        drop(sources);
        let _ = tx.send(made);
    });
    if let Err(e) = spawned {
        // (the failure notice first: a `--snip` process ends when nothing is left, and the notice is what is left)
        fail(&format!("the copy thread could not be started: {e}"), &monitors, cx);
        return work_end(cx);
    }
    cx.spawn(async move |cx| {
        let made = rx.await;
        cx.update(|cx| {
            WORKING.fetch_sub(1, Ordering::Relaxed);
            match made {
                Ok(m) => open_notice(m, on, &monitors, cx),
                Err(_) => ended(cx),
            }
        });
    })
    .detach();
}

fn open_notice(made: finish::Made, on: usize, monitors: &[Monitor], cx: &mut App) {
    let Some(m) = monitors.get(on) else { return ended(cx) };
    let o: &plan::Outcome = &made.outcome;
    log::info!("snip: copied {}, saved {}", o.copied.is_ok(), matches!(o.saved, Some(Ok(_))));
    let infos = crate::win::monitors::list();
    let work = infos.iter().find(|i| i.rect == m.rect).map_or(m.rect, |i| i.work);
    let rect = plan::notice_rect(m, &work);
    let (x, y, w, h) = crate::win::monitors::logical_bounds(rect, m.scale);
    let opts = hidden_popup(x, y, w, h, display_of(m, &infos, cx), WindowBackgroundAppearance::Transparent);
    let handle = match cx.open_window_sync(opts, move |window, cx| cx.new(|cx| NoticeView::new(made, window, cx))) {
        Ok(h) => h,
        Err(e) => {
            log::warn!("snip: the notice could not be made: {e:#}");
            return ended(cx);
        }
    };
    let Ok(hwnd) = handle.update(cx, |_, window, _| hwnd_of(window)) else { return ended(cx) };
    cx.set_global(NoticeHost { handle });
    cx.spawn(async move |cx| {
        crate::snip::place::prepare_small(hwnd);
        crate::snip::place::place_small(hwnd, rect);
        cx.update(|cx| {
            if let Some(h) = cx.try_global::<NoticeHost>().map(|n| n.handle) {
                let _ = h.update(cx, |v, _, cx| v.begin(cx));
            }
        });
    })
    .detach();
}

/// Puts the notice's window away (if there is one) without looking at what ends.
fn close_notice_window(cx: &mut App) {
    if !cx.has_global::<NoticeHost>() {
        return;
    }
    let host = cx.remove_global::<NoticeHost>();
    let _ = host.handle.update(cx, |v, window, _| {
        v.release_glass();
        window.remove_window();
    });
}

/// The notice goes (its time is over, or its close button).
fn close_notice(cx: &mut App) {
    close_notice_window(cx);
    ended(cx);
}

#[cfg(test)]
mod tests {
    // (explicit names: a glob would bring in the toolkit's `test` attribute)
    use super::{WindowBackgroundAppearance, hidden_popup};

    #[test]
    fn the_overlay_windows_are_made_hidden_and_never_take_the_focus() {
        let o = hidden_popup(1.0, 2.0, 300.0, 200.0, None, WindowBackgroundAppearance::Opaque);
        assert!(!o.show && !o.focus, "shown by `place` once placed, never focused");
        assert!(o.titlebar.is_none() && !o.is_movable && !o.is_resizable && !o.is_minimizable);
    }
}
