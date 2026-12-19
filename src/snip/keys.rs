//! The keys of the snip overlay (Escape, Tab, F), taken away from the program under it.
//!
//! The overlay's windows never take the keyboard (see `place.rs`), so the program the user was in still has it. Reading a key from the
//! keyboard's state only OBSERVES it: the same Escape would also cancel the dialog, abandon the rename or leave the full-screen video
//! underneath, and a Tab would move that program's focus. So while an overlay is up this holds a low-level keyboard hook that does two
//! things with THREE keys: it reports a fresh press of a plain Escape (cancel), Tab (snap to windows on or off) or F (the whole
//! screen) to the snip, and it swallows that press (and its repeats and its release) so that nobody else sees it. Every other key, and
//! these keys with Ctrl, Alt or a Windows key down (Alt+Tab is the system's), pass untouched; nothing is recorded.
//!
//! The hook has a thread of its own (a hook is called on the thread that installed it, and a busy interface thread would hold up the
//! keyboard of the whole system), exists only while a [`KeyGrab`] is alive, and goes with it. A key that is already down when the
//! overlay appears (the key that started something else, still held) is not the snip's: it passes, with its repeats, until it has been
//! seen up once.
//!
//! The decision is a small pure state machine ([`KeyState`]), tested here; the hook only feeds it. Taken from rustyfiles' built-in
//! snip (`rf-win/src/snip/escape.rs`, which grabbed Escape alone), the same code made to carry three keys.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_RWIN};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

/// The keys the overlay takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Cancel.
    Escape,
    /// Snap to windows on or off.
    Tab,
    /// The whole screen (F).
    Full,
}

impl Key {
    pub const ALL: [Key; 3] = [Key::Escape, Key::Tab, Key::Full];

    fn vk(self) -> u32 {
        match self {
            Key::Escape => u32::from(VK_ESCAPE.0),
            Key::Tab => 0x09,
            Key::Full => 0x46,
        }
    }

    fn of_vk(vk: u32) -> Option<Key> {
        Key::ALL.into_iter().find(|k| k.vk() == vk)
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// What the hook does with one key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// The event is taken: no other program sees it.
    pub swallow: bool,
    /// A fresh press the snip should act on (reported once per press, not for repeats).
    pub press: bool,
}

const PASS: Verdict = Verdict { swallow: false, press: false };

/// One key as the hook sees it, pure.
#[derive(Clone, Copy, Debug)]
pub struct KeyState {
    /// The key has been seen up since the grab began (or was up when it began).
    seen_up: bool,
    /// The press now down was taken by us, so its release is ours too.
    down_taken: bool,
}

impl KeyState {
    /// `down_now`: whether the key is down at the moment the grab begins.
    pub fn new(down_now: bool) -> KeyState {
        KeyState { seen_up: !down_now, down_taken: false }
    }

    /// One event. `plain`: no Ctrl, Alt or Windows key is down (the key with one of them is the system's: Ctrl+Esc, Alt+Tab).
    pub fn on_key(&mut self, down: bool, plain: bool) -> Verdict {
        if !plain {
            return PASS;
        }
        if down {
            if !self.seen_up {
                // the continuation of a press that began before the overlay: not ours
                return PASS;
            }
            let first = !self.down_taken;
            self.down_taken = true;
            Verdict { swallow: true, press: first }
        } else {
            self.seen_up = true;
            // (a release whose press we did not take goes through, or the program that has the key down would never see it up)
            let ours = std::mem::take(&mut self.down_taken);
            Verdict { swallow: ours, press: false }
        }
    }
}

type States = [KeyState; 3];

static STATE: Mutex<Option<States>> = Mutex::new(None);
/// One bit per key (by [`Key::index`]) pressed since the last [`take_pressed`].
static PRESSED: AtomicU32 = AtomicU32::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether the hook is installed and running (when it is not, the snip falls back to looking at the keyboard's state for Escape).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// The keys pressed afresh since the last call, in the order of [`Key::ALL`] (and forgets them).
pub fn take_pressed() -> Vec<Key> {
    let bits = PRESSED.swap(0, Ordering::AcqRel);
    Key::ALL.into_iter().filter(|k| bits & (1 << k.index()) != 0).collect()
}

/// What a hook call does, from the message and the key's data, over `states`. Split from the system call so that a test can feed it.
fn handle(states: &mut States, msg: u32, vk: u32, flags: u32, plain_mods: bool) -> (Option<Key>, Verdict) {
    let Some(key) = Key::of_vk(vk) else { return (None, PASS) };
    let down = match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => true,
        WM_KEYUP | WM_SYSKEYUP => false,
        _ => return (None, PASS),
    };
    let plain = plain_mods && flags & LLKHF_ALTDOWN.0 == 0;
    (Some(key), states[key.index()].on_key(down, plain))
}

fn mod_down(vk: u16) -> bool {
    let state = unsafe { GetAsyncKeyState(i32::from(vk)) };
    state < 0
}

/// What the hook procedure decides for one call, from the system's arguments: `true` when the event is taken. Split from the call out
/// to the next hook so that a test can drive it without a hook, a key or a call into the system's chain.
///
/// # Safety
/// `lp` is zero or points at a `KBDLLHOOKSTRUCT` (what a low-level keyboard hook is given).
unsafe fn taken(code: i32, wp: WPARAM, lp: LPARAM, plain_mods: impl FnOnce() -> bool) -> bool {
    if code < 0 || lp.0 == 0 {
        return false;
    }
    // SAFETY: by the contract above
    let kb = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
    if Key::of_vk(kb.vkCode).is_none() {
        return false;
    }
    let plain_mods = plain_mods();
    // (the lock is held for the decision only; a poisoned lock is used as it is, so that a panic elsewhere cannot stop the keyboard)
    let verdict = {
        let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
        g.as_mut().map(|s| handle(s, wp.0 as u32, kb.vkCode, kb.flags.0, plain_mods))
    };
    match verdict {
        Some((key, v)) => {
            if let (Some(key), true) = (key, v.press) {
                PRESSED.fetch_or(1 << key.index(), Ordering::AcqRel);
            }
            v.swallow
        }
        None => false,
    }
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: `lp` is what the system gave a low-level keyboard hook
    if unsafe { taken(code, wp, lp, || !(mod_down(VK_CONTROL.0) || mod_down(VK_LWIN.0) || mod_down(VK_RWIN.0))) } {
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// The hook's thread. Dropping it takes the hook off.
pub struct KeyGrab {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl KeyGrab {
    /// INSTALLS A SYSTEM-WIDE KEYBOARD HOOK for the three keys. `None` when it could not be installed (the snip then looks at the
    /// keyboard's state for Escape, which also reaches the program underneath, and has no Tab or F) or when one is already running.
    pub fn start() -> Option<KeyGrab> {
        if ACTIVE.swap(true, Ordering::AcqRel) {
            return None;
        }
        *STATE.lock().unwrap_or_else(|p| p.into_inner()) = Some(Key::ALL.map(|k| KeyState::new(mod_down(k.vk() as u16))));
        PRESSED.store(0, Ordering::Release);
        let (tx, rx) = std::sync::mpsc::channel::<Option<u32>>();
        let spawned = std::thread::Builder::new().name("hypersnip-keys".into()).spawn(move || {
            // (a hook that answers late holds up the keys of every hook after it in the chain)
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            }
            let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) };
            let Ok(hook) = hook else {
                let _ = tx.send(None);
                return;
            };
            // the thread's queue exists before its id is handed out: a WM_QUIT posted at once is not lost
            let mut probe = MSG::default();
            unsafe {
                let _ = PeekMessageW(&mut probe, None, 0, 0, PM_NOREMOVE);
            }
            let _ = tx.send(Some(unsafe { GetCurrentThreadId() }));
            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
        });
        let reset = || {
            *STATE.lock().unwrap_or_else(|p| p.into_inner()) = None;
            ACTIVE.store(false, Ordering::Release);
        };
        let Ok(thread) = spawned else {
            reset();
            return None;
        };
        match rx.recv_timeout(std::time::Duration::from_secs(2)) {
            Ok(Some(thread_id)) => Some(KeyGrab { thread_id, thread: Some(thread) }),
            _ => {
                // (a thread that comes up late finds nobody to talk to and ends with its hook when the queue is told to quit)
                reset();
                None
            }
        }
    }
}

impl Drop for KeyGrab {
    fn drop(&mut self) {
        // the keys stop being taken first, then the thread ends
        *STATE.lock().unwrap_or_else(|p| p.into_inner()) = None;
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        PRESSED.store(0, Ordering::Release);
        ACTIVE.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_key_is_reported_once_and_taken_with_its_repeats_and_its_release() {
        let mut s = KeyState::new(false);
        assert_eq!(s.on_key(true, true), Verdict { swallow: true, press: true }, "taken: the program underneath must not see it");
        assert_eq!(s.on_key(true, true), Verdict { swallow: true, press: false }, "a repeat is taken and is not another press");
        assert_eq!(s.on_key(false, true), Verdict { swallow: true, press: false }, "its release is taken too, or the program sees a key up with no down");
        assert_eq!(s.on_key(true, true), Verdict { swallow: true, press: true }, "and the next press counts again");
    }

    #[test]
    fn a_key_already_down_when_the_grab_begins_is_not_the_snips_and_goes_through() {
        let mut s = KeyState::new(true);
        assert_eq!(s.on_key(true, true), PASS, "the repeats of the older press go to the program that has it down");
        assert_eq!(s.on_key(false, true), PASS, "its release goes through, or that program would never see it up");
        assert_eq!(s.on_key(true, true), Verdict { swallow: true, press: true }, "a press after that is ours");
    }

    #[test]
    fn a_key_with_ctrl_alt_or_a_windows_key_is_the_systems() {
        let mut s = KeyState::new(false);
        assert_eq!(s.on_key(true, false), PASS);
        assert_eq!(s.on_key(false, false), PASS);
        // and it leaves the state alone: the next plain press is still fresh
        assert_eq!(s.on_key(true, true), Verdict { swallow: true, press: true });
    }

    #[test]
    fn a_release_whose_press_was_not_taken_is_not_taken() {
        let mut s = KeyState::new(false);
        // Ctrl+Esc went down (passed), Ctrl was let go, then Escape came up plain
        assert_eq!(s.on_key(true, false), PASS);
        assert_eq!(s.on_key(false, true), PASS);
    }

    fn fresh() -> States {
        [KeyState::new(false); 3]
    }

    #[test]
    fn the_hook_decides_only_for_its_three_keys_and_only_for_key_messages() {
        let mut s = fresh();
        // other keys, in every message: untouched
        for vk in [0x41u32, 0x0D, 0x2E, 0x1B + 1, 0x45, 0x47] {
            assert_eq!(handle(&mut s, WM_KEYDOWN, vk, 0, true), (None, PASS), "vk {vk:#x}");
            assert_eq!(handle(&mut s, WM_KEYUP, vk, 0, true), (None, PASS));
        }
        for key in Key::ALL {
            // a message that is not a key message
            assert_eq!(handle(&mut s, 0x0200, key.vk(), 0, true), (None, PASS));
            // the key: taken, and named
            assert_eq!(handle(&mut s, WM_KEYDOWN, key.vk(), 0, true), (Some(key), Verdict { swallow: true, press: true }));
            assert!(handle(&mut s, WM_KEYUP, key.vk(), 0, true).1.swallow);
            // Alt+key arrives as a system key with the Alt flag: the system's (Alt+Tab, Alt+Esc)
            assert_eq!(handle(&mut s, WM_SYSKEYDOWN, key.vk(), LLKHF_ALTDOWN.0, true).1, PASS);
            // a Ctrl or Windows key down
            assert_eq!(handle(&mut s, WM_KEYDOWN, key.vk(), 0, false).1, PASS);
        }
    }

    #[test]
    fn each_key_has_a_state_of_its_own() {
        let mut s = fresh();
        assert!(handle(&mut s, WM_KEYDOWN, Key::Tab.vk(), 0, true).1.press);
        // Tab is held down: F is still a fresh press, and Tab's repeat is not another
        assert!(handle(&mut s, WM_KEYDOWN, Key::Full.vk(), 0, true).1.press);
        assert!(!handle(&mut s, WM_KEYDOWN, Key::Tab.vk(), 0, true).1.press);
    }

    #[test]
    fn the_hook_decision_takes_through_the_shared_state_and_lets_everything_pass_without_a_grab() {
        // Drives the decision with a KBDLLHOOKSTRUCT of our own. No hook is installed, no key is sent and nothing is passed on to the
        // system's chain. (The shared state is global, so tests that touch it run one at a time.)
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
        let kb = |vk: u32| KBDLLHOOKSTRUCT { vkCode: vk, ..Default::default() };
        let esc = kb(Key::Escape.vk());
        let lp = |k: &KBDLLHOOKSTRUCT| LPARAM(k as *const KBDLLHOOKSTRUCT as isize);
        let down = WPARAM(WM_KEYDOWN as usize);
        let up = WPARAM(WM_KEYUP as usize);
        // no grab: nothing is taken
        *STATE.lock().unwrap() = None;
        assert!(!unsafe { taken(0, down, lp(&esc), || true) });
        // a grab that began with the keys up: the press is taken and reported once, and so is its release
        *STATE.lock().unwrap() = Some(fresh());
        PRESSED.store(0, Ordering::SeqCst);
        assert!(unsafe { taken(0, down, lp(&esc), || true) }, "swallowed");
        assert_eq!(take_pressed(), vec![Key::Escape]);
        assert!(take_pressed().is_empty(), "reported once");
        assert!(unsafe { taken(0, up, lp(&esc), || true) });
        // two keys before the snip looks: both are reported, in order
        let (tab, f) = (kb(Key::Tab.vk()), kb(Key::Full.vk()));
        assert!(unsafe { taken(0, down, lp(&f), || true) });
        assert!(unsafe { taken(0, down, lp(&tab), || true) });
        assert_eq!(take_pressed(), vec![Key::Tab, Key::Full]);
        // a code below zero is the system saying "do not process"; a null pointer is nothing
        assert!(!unsafe { taken(-1, down, lp(&esc), || true) });
        assert!(!unsafe { taken(0, down, LPARAM(0), || true) });
        // another key is never taken, grab or no grab
        assert!(!unsafe { taken(0, down, lp(&kb(0x41)), || true) });
        // a Ctrl or Windows key down: the system's key
        assert!(!unsafe { taken(0, down, lp(&esc), || false) });
        *STATE.lock().unwrap() = None;
    }
}
