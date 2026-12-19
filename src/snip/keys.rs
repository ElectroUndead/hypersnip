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
//! ANNOTATING (step 1b). Once a region is chosen the user draws on it and types text, and the overlay still has no keyboard: so the same
//! hook takes more while an annotation session is on ([`KeyGrab::begin_annotate`]): the keys that mean something there (letters, digits,
//! punctuation, Enter, Backspace, Delete, Tab, the arrows, Escape, and Ctrl+Z / Y / C / S) are swallowed and queued as events
//! ([`take_events`]); while a text is being typed ([`KeyGrab::set_typing`]) each also carries the characters it makes in the layout of
//! the program that has the foreground (`ToUnicodeEx` with the flag that leaves the layout's dead-key state alone). The rules that keep
//! it safe:
//! * Off unless a session asked for it, and gone with the [`KeyGrab`]: a key is never swallowed after the session ends.
//! * Fail-open: the hook swallows only while the interface thread keeps beating ([`beat`]); a thread that hangs for two seconds leaves
//!   the keyboard to the system again at once, without anyone doing anything.
//! * Modifier keys, Alt and Windows-key chords (Alt+Tab, Win+D), Ctrl chords other than the four, function keys and media keys always
//!   pass. AltGr counts as typing (it makes `@` and `\` on many layouts), not as Ctrl.
//! * A key that was already down when the session began is not ours (it passes, with its repeats) until seen up once, the same rule as
//!   the three keys above; and only a key whose press was taken has its release taken.
//! * The characters are made on the hook's own thread, from the keys' state at that moment, and nothing is recorded: the queue holds
//!   the keys of the session (at most 128 unread) and is emptied by the session's own timer.
//!
//! The decision is a small pure state machine ([`KeyState`]), tested here; the hook only feeds it. Taken from rustyfiles' built-in
//! snip (`rf-win/src/snip/escape.rs`, which grabbed Escape alone), the same code made to carry three keys.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, GetKeyboardLayout, ToUnicodeEx, VK_CAPITAL, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LWIN, VK_MENU, VK_RMENU, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::annot::input::KeyInput;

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


// ---------------------------------------------------------------------------------------------------- annotating

/// 0: not annotating; 1: annotating (keys are taken); 2: a text is being typed (and their characters are made).
static MODE: AtomicU8 = AtomicU8::new(0);
/// When the interface thread last said it is alive (`GetTickCount64`, ms).
static BEAT: AtomicU64 = AtomicU64::new(0);
/// How long the interface thread may be silent before the hook lets every key through again.
const BEAT_MAX_MS: u64 = 2_000;
const EVENTS_MAX: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    /// Alt without AltGr.
    pub alt: bool,
    pub win: bool,
    /// AltGr: Right Alt with the Left Ctrl Windows adds to it. It types; it is not a Ctrl chord.
    pub altgr: bool,
}

/// The session's keys, as the hook sees them.
#[derive(Debug, Default)]
pub struct AnnotKeys {
    /// Keys whose press was taken (one bit per virtual-key code): their release is taken too.
    taken: [u64; 4],
    /// Keys that were down when the session began: not ours until seen up.
    pre: [u64; 4],
    events: VecDeque<KeyInput>,
}

fn bit(set: &[u64; 4], vk: u32) -> bool {
    set[(vk as usize >> 6) & 3] & (1 << (vk & 63)) != 0
}
fn set_bit(set: &mut [u64; 4], vk: u32, on: bool) {
    let w = &mut set[(vk as usize >> 6) & 3];
    if on {
        *w |= 1 << (vk & 63);
    } else {
        *w &= !(1 << (vk & 63));
    }
}

/// Whether the key is one a session takes at all (before the modifiers are looked at).
fn annot_candidate(vk: u32) -> bool {
    matches!(vk, 0x08 | 0x09 | 0x0D | 0x1B | 0x20..=0x28 | 0x2E | 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
}

/// Whether the key, with these modifiers, is taken.
fn annot_wants(vk: u32, m: Mods) -> bool {
    if !annot_candidate(vk) || m.win || m.alt {
        return false;
    }
    if m.ctrl {
        // Ctrl+Z, Y, C, S: undo, redo, copy, save. Every other chord (Ctrl+V, Ctrl+W, Ctrl+Tab...) is the program underneath's
        return matches!(vk, 0x5A | 0x59 | 0x43 | 0x53);
    }
    true
}

impl AnnotKeys {
    /// `down_now`: whether a key is down at this moment.
    pub fn new(down_now: impl Fn(u32) -> bool) -> AnnotKeys {
        let mut k = AnnotKeys::default();
        for vk in 0..256u32 {
            if annot_candidate(vk) && down_now(vk) {
                set_bit(&mut k.pre, vk, true);
            }
        }
        k
    }

    /// One key event. Returns whether it is taken. `text` makes the characters of a press and is asked only while typing.
    pub fn on_key(&mut self, typing: bool, vk: u32, down: bool, m: Mods, text: impl FnOnce() -> String) -> bool {
        if !annot_candidate(vk) {
            return false;
        }
        if !down {
            set_bit(&mut self.pre, vk, false);
            // (only a key whose press was taken has its release taken: the program that has the key down must see it up)
            let ours = bit(&self.taken, vk);
            set_bit(&mut self.taken, vk, false);
            return ours;
        }
        if bit(&self.pre, vk) || !annot_wants(vk, m) {
            return false;
        }
        set_bit(&mut self.taken, vk, true);
        let text = if typing && !m.ctrl { text() } else { String::new() };
        if self.events.len() >= EVENTS_MAX {
            self.events.pop_front();
        }
        self.events.push_back(KeyInput { vk, ctrl: m.ctrl, shift: m.shift, text });
        true
    }
}

static ANNOT: Mutex<Option<AnnotKeys>> = Mutex::new(None);

/// The mode now, 0 when the interface thread has stopped beating (the hook then takes nothing).
fn live_mode() -> u8 {
    let mode = MODE.load(Ordering::Acquire);
    if mode == 0 {
        return 0;
    }
    let age = unsafe { GetTickCount64() }.saturating_sub(BEAT.load(Ordering::Acquire));
    if age > BEAT_MAX_MS { 0 } else { mode }
}

/// The interface thread says it is alive. The session's timer calls this every few milliseconds.
pub fn beat() {
    BEAT.store(unsafe { GetTickCount64() }, Ordering::Release);
}

/// The keys the session took since the last call, oldest first.
pub fn take_events() -> Vec<KeyInput> {
    ANNOT.lock().unwrap_or_else(|p| p.into_inner()).as_mut().map(|k| k.events.drain(..).collect()).unwrap_or_default()
}

fn key_down_now(vk: u32) -> bool {
    mod_down(vk as u16)
}

fn mods_now(flags: u32) -> Mods {
    let (rmenu, lctrl) = (mod_down(VK_RMENU.0), mod_down(VK_LCONTROL.0));
    let altgr = rmenu && lctrl;
    Mods {
        ctrl: mod_down(VK_CONTROL.0) && !altgr,
        shift: mod_down(VK_SHIFT.0),
        alt: flags & LLKHF_ALTDOWN.0 != 0 && !altgr,
        win: mod_down(VK_LWIN.0) || mod_down(VK_RWIN.0),
        altgr,
    }
}

/// The characters a key press makes in the layout of the program in front, without disturbing the layout's dead-key state.
fn typed_text(vk: u32, scan: u32, m: Mods) -> String {
    let mut state = [0u8; 256];
    if m.shift {
        state[usize::from(VK_SHIFT.0)] = 0x80;
    }
    if m.altgr {
        state[usize::from(VK_CONTROL.0)] = 0x80;
        state[usize::from(VK_MENU.0)] = 0x80;
    }
    if unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) } & 1 != 0 {
        state[usize::from(VK_CAPITAL.0)] = 1;
    }
    let layout = unsafe {
        let fg = GetForegroundWindow();
        let thread = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        GetKeyboardLayout(thread)
    };
    let mut buf = [0u16; 8];
    // flag 0x4: do not change the keyboard state (a dead key typed here must not turn into an accent in the program underneath)
    let n = unsafe { ToUnicodeEx(vk, scan, &state, &mut buf, 0x4, Some(layout)) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize]).chars().filter(|c| !c.is_control()).collect()
}

/// The hook's decision while a session annotates. `true`: the event is taken.
///
/// # Safety
/// `lp` points at a `KBDLLHOOKSTRUCT`.
unsafe fn annot_taken(mode: u8, wp: WPARAM, lp: LPARAM) -> bool {
    // SAFETY: by the contract above
    let kb = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
    if !annot_candidate(kb.vkCode) {
        return false;
    }
    let down = match wp.0 as u32 {
        WM_KEYDOWN | WM_SYSKEYDOWN => true,
        WM_KEYUP | WM_SYSKEYUP => false,
        _ => return false,
    };
    let m = mods_now(kb.flags.0);
    let mut g = ANNOT.lock().unwrap_or_else(|p| p.into_inner());
    match g.as_mut() {
        Some(k) => k.on_key(mode == 2, kb.vkCode, down, m, || typed_text(kb.vkCode, kb.scanCode, m)),
        None => false,
    }
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && lp.0 != 0 {
        let mode = live_mode();
        if mode != 0 {
            // SAFETY: `lp` is what the system gave a low-level keyboard hook
            if unsafe { annot_taken(mode, wp, lp) } {
                return LRESULT(1);
            }
            return unsafe { CallNextHookEx(None, code, wp, lp) };
        }
    }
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

impl KeyGrab {
    /// The session begins to annotate: the keys listed at the top of this file are taken from now on, until [`end_annotate`] or the
    /// grab's end.
    pub fn begin_annotate(&self) {
        *ANNOT.lock().unwrap_or_else(|p| p.into_inner()) = Some(AnnotKeys::new(key_down_now));
        PRESSED.store(0, Ordering::Release);
        beat();
        MODE.store(1, Ordering::Release);
    }

    /// A text starts or stops being typed (then each key also carries its characters).
    pub fn set_typing(&self, typing: bool) {
        let _ = MODE.compare_exchange(if typing { 1 } else { 2 }, if typing { 2 } else { 1 }, Ordering::AcqRel, Ordering::Acquire);
    }
}

/// Every key goes through to the system again (Drop does it too).
fn end_annotate() {
    MODE.store(0, Ordering::Release);
    *ANNOT.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

impl Drop for KeyGrab {
    fn drop(&mut self) {
        // the keys stop being taken first, then the thread ends
        end_annotate();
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

    fn plain() -> Mods {
        Mods::default()
    }
    fn ctrl() -> Mods {
        Mods { ctrl: true, ..Default::default() }
    }

    #[test]
    fn a_session_takes_letters_digits_and_the_editing_keys_and_queues_them() {
        let mut k = AnnotKeys::new(|_| false);
        // 'R' (a tool), '7', Enter, Backspace, Escape, Delete, an arrow, a space
        for vk in [0x52, 0x37, 0x0D, 0x08, 0x1B, 0x2E, 0x25, 0x20] {
            assert!(k.on_key(false, vk, true, plain(), String::new), "{vk:#x}");
        }
        assert_eq!(k.events.len(), 8);
        assert_eq!(k.events[0], KeyInput { vk: 0x52, ctrl: false, shift: false, text: String::new() });
        // their releases are taken too
        assert!(k.on_key(false, 0x52, false, plain(), String::new));
        assert!(!k.on_key(false, 0x52, false, plain(), String::new), "a second release is nobody's");
    }

    #[test]
    fn what_a_session_does_not_take_passes() {
        let mut k = AnnotKeys::new(|_| false);
        // modifiers, function keys, media keys, the Windows key
        for vk in [0x10, 0x11, 0x12, 0x70, 0x7B, 0xAF, 0x5B] {
            assert!(!k.on_key(false, vk, true, plain(), String::new), "{vk:#x}");
        }
        // Alt chords (Alt+Tab, Alt+F4) and Windows chords (Win+D)
        assert!(!k.on_key(false, 0x09, true, Mods { alt: true, ..Default::default() }, String::new));
        assert!(!k.on_key(false, 0x44, true, Mods { win: true, ..Default::default() }, String::new));
        // Ctrl chords other than Z, Y, C, S
        for vk in [0x56, 0x57, 0x41, 0x58, 0x09] {
            assert!(!k.on_key(false, vk, true, ctrl(), String::new), "Ctrl+{vk:#x}");
        }
        for vk in [0x5A, 0x59, 0x43, 0x53] {
            assert!(k.on_key(false, vk, true, ctrl(), String::new), "Ctrl+{vk:#x}");
        }
        assert!(k.events.len() == 4 && k.events.iter().all(|e| e.ctrl));
        // and an unseen release of a passed key passes
        assert!(!k.on_key(false, 0x56, false, plain(), String::new));
    }

    #[test]
    fn a_key_held_down_when_the_session_began_is_not_ours_until_seen_up() {
        let mut k = AnnotKeys::new(|vk| vk == 0x53);
        assert!(!k.on_key(false, 0x53, true, plain(), String::new), "the repeat of the older press goes through");
        assert!(!k.on_key(false, 0x53, false, plain(), String::new), "and so does its release");
        assert!(k.on_key(false, 0x53, true, plain(), String::new), "the next press is ours");
        assert_eq!(k.events.len(), 1);
    }

    #[test]
    fn text_is_made_only_while_typing_and_never_for_a_ctrl_chord() {
        let mut k = AnnotKeys::new(|_| false);
        assert!(k.on_key(false, 0x41, true, plain(), || panic!("not typing: no characters are made")));
        assert!(k.on_key(true, 0x41, true, plain(), || "a".to_string()));
        assert!(k.on_key(true, 0x5A, true, ctrl(), || panic!("a chord types nothing")));
        let texts: Vec<_> = k.events.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, vec!["", "a", ""]);
        // AltGr is typing, not a chord
        assert!(k.on_key(true, 0x51, true, Mods { altgr: true, ..Default::default() }, || "@".to_string()));
        assert_eq!(k.events.back().unwrap().text, "@");
    }

    #[test]
    fn the_queue_is_bounded() {
        let mut k = AnnotKeys::new(|_| false);
        for _ in 0..EVENTS_MAX + 40 {
            k.on_key(false, 0x41, true, plain(), String::new);
        }
        assert_eq!(k.events.len(), EVENTS_MAX);
    }

    #[test]
    fn a_session_that_is_not_beating_takes_nothing_and_one_that_ended_takes_nothing() {
        // (the hook's shared state is global: one test at a time)
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _g = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
        MODE.store(1, Ordering::SeqCst);
        BEAT.store(unsafe { GetTickCount64() }, Ordering::SeqCst);
        assert_eq!(live_mode(), 1);
        BEAT.store(unsafe { GetTickCount64() }.saturating_sub(BEAT_MAX_MS + 500), Ordering::SeqCst);
        assert_eq!(live_mode(), 0, "a silent interface thread: every key goes through again");
        beat();
        assert_eq!(live_mode(), 1);
        end_annotate();
        assert_eq!(live_mode(), 0);
        assert!(take_events().is_empty());
    }
}
