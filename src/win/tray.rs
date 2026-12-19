//! The tray icon, its menu and the global hotkey, on ONE thread of their own with a hidden window (the interface thread never waits
//! on a menu: `TrackPopupMenu` runs its own loop). What the user chose goes to the application as a [`Cmd`] over a channel.
//!
//! The menu is Windows' own popup menu: it needs no focus from HyperSnip's windows, closes on a click elsewhere, and follows the
//! system's theme. The icon is put back when Explorer restarts (`TaskbarCreated`).

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;

use futures::channel::mpsc::UnboundedSender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, HICON,
    IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON,
    SetForegroundWindow, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR};

use crate::hotkey::Hotkey;

/// What the tray (or the hotkey) asks the application to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// A snip now.
    Snip,
    /// A snip after this many seconds.
    SnipAfter(u32),
    Settings,
    Quit,
}

/// The delays the menu offers, seconds.
pub const DELAYS: [u32; 3] = [3, 5, 10];

/// The words of the menu, in the interface's language (the thread has no access to the translation tables' state beyond this).
pub struct Labels {
    pub tip: String,
    pub snip: String,
    pub delay: String,
    /// One per entry of [`DELAYS`].
    pub delays: Vec<String>,
    pub settings: String,
    pub quit: String,
}

const WM_TRAY: u32 = WM_APP + 1;
const WM_APPLY_HOTKEY: u32 = WM_APP + 2;
const ICON_ID: u32 = 1;
const HOTKEY_ID: i32 = 1;

const ID_SNIP: usize = 1;
const ID_SETTINGS: usize = 2;
const ID_QUIT: usize = 3;
/// The delay entries: this plus the index into [`DELAYS`].
const ID_DELAY: usize = 10;

static SENDER: OnceLock<UnboundedSender<Cmd>> = OnceLock::new();
static LABELS: OnceLock<Labels> = OnceLock::new();
static HWND_OF: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static WANTED: Mutex<Option<Hotkey>> = Mutex::new(None);
static REGISTERED: AtomicBool = AtomicBool::new(false);

fn send(cmd: Cmd) {
    if let Some(tx) = SENDER.get() {
        let _ = tx.unbounded_send(cmd);
    }
}

/// What a menu entry's id means.
pub fn cmd_of_id(id: usize) -> Option<Cmd> {
    match id {
        ID_SNIP => Some(Cmd::Snip),
        ID_SETTINGS => Some(Cmd::Settings),
        ID_QUIT => Some(Cmd::Quit),
        i if (ID_DELAY..ID_DELAY + DELAYS.len()).contains(&i) => Some(Cmd::SnipAfter(DELAYS[i - ID_DELAY])),
        _ => None,
    }
}

/// The thread. Dropping it takes the icon and the hotkey away.
pub struct Tray {
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    /// Starts the thread. `None` when it could not be started (HyperSnip then has no icon and no hotkey, and says so in the log).
    pub fn start(tx: UnboundedSender<Cmd>, labels: Labels, hotkey: Option<Hotkey>) -> Option<Tray> {
        let _ = SENDER.set(tx);
        let _ = LABELS.set(labels);
        *WANTED.lock().unwrap_or_else(|p| p.into_inner()) = hotkey;
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();
        let thread = std::thread::Builder::new()
            .name("hypersnip-tray".into())
            .spawn(move || run(ready_tx))
            .map_err(|e| log::warn!("the tray thread could not be started: {e}"))
            .ok()?;
        match ready_rx.recv_timeout(std::time::Duration::from_secs(3)) {
            Ok(true) => Some(Tray { thread: Some(thread) }),
            _ => {
                log::warn!("the tray icon could not be made");
                None
            }
        }
    }

    /// The hotkey changed in the settings: registered again (or taken off for `None`).
    pub fn set_hotkey(&self, hotkey: Option<Hotkey>) {
        *WANTED.lock().unwrap_or_else(|p| p.into_inner()) = hotkey;
        let hwnd = HWND_OF.load(Ordering::Acquire);
        if hwnd != 0 {
            // SAFETY: a message to our own window
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APPLY_HOTKEY, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Whether the wanted hotkey is registered now (false when none is wanted, and when another program has it).
    pub fn hotkey_registered(&self) -> bool {
        REGISTERED.load(Ordering::Acquire)
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let hwnd = HWND_OF.swap(0, Ordering::AcqRel);
        if hwnd != 0 {
            // SAFETY: a message to our own window; the thread takes the icon away and ends
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn module() -> windows::Win32::Foundation::HINSTANCE {
    // SAFETY: the module of this process
    let m = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    windows::Win32::Foundation::HINSTANCE(m.0)
}

// (a resource id is passed as a pointer value: MAKEINTRESOURCE)
#[allow(clippy::manual_dangling_ptr)]
fn tray_icon() -> HICON {
    // SAFETY: resource 1 is the program's icon (`hypersnip.rc`); a failure is no icon, which the shell draws as a blank
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON);
        LoadImageW(Some(module()), PCWSTR(1 as *const u16), IMAGE_ICON, size, size, LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_default()
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: tray_icon(),
        ..Default::default()
    };
    let tip = LABELS.get().map_or("HyperSnip", |l| l.tip.as_str());
    for (slot, unit) in nid.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *slot = unit;
    }
    nid
}

fn add_icon(hwnd: HWND) -> bool {
    let nid = icon_data(hwnd);
    // SAFETY: `nid` is filled in
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool()
}

fn apply_hotkey(hwnd: HWND) {
    // SAFETY: our own window and our own id
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
    }
    REGISTERED.store(false, Ordering::Release);
    let want = *WANTED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(h) = want {
        // (no auto-repeat: a held key is one snip, not a stream of them)
        let ok = unsafe { RegisterHotKey(Some(hwnd), HOTKEY_ID, HOT_KEY_MODIFIERS(h.mods) | MOD_NOREPEAT, h.vk) }.is_ok();
        if !ok {
            log::warn!("the hotkey {} is taken by another program", h.text());
        }
        REGISTERED.store(ok, Ordering::Release);
    }
}

fn show_menu(hwnd: HWND) {
    let Some(l) = LABELS.get() else { return };
    // SAFETY: a menu made, shown and destroyed here; the strings outlive the calls
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let Ok(delays) = CreatePopupMenu() else {
            let _ = DestroyMenu(menu);
            return;
        };
        let add = |m, flags, id: usize, text: &str| {
            let s = HSTRING::from(text);
            let _ = AppendMenuW(m, flags, id, PCWSTR(s.as_ptr()));
        };
        for (i, label) in l.delays.iter().enumerate() {
            add(delays, MF_STRING, ID_DELAY + i, label);
        }
        add(menu, MF_STRING, ID_SNIP, &l.snip);
        add(menu, MF_POPUP, delays.0 as usize, &l.delay);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add(menu, MF_STRING, ID_SETTINGS, &l.settings);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add(menu, MF_STRING, ID_QUIT, &l.quit);
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // (the documented way for a tray menu: the window is the foreground while the menu is up, or the menu would not close on a
        // click elsewhere; this is the user's own click on our own icon)
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, at.x, at.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if let Some(cmd) = cmd_of_id(chosen.0 as usize) {
            send(cmd);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            match (lp.0 as u32) & 0xFFFF {
                WM_LBUTTONUP => send(Cmd::Snip),
                WM_RBUTTONUP => show_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            send(Cmd::Snip);
            LRESULT(0)
        }
        WM_APPLY_HOTKEY => {
            apply_hotkey(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: our own window
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let nid = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: ICON_ID, ..Default::default() };
            // SAFETY: taking our own icon away, and the hotkey
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            // Explorer restarted: its tray is empty again
            add_icon(hwnd);
            LRESULT(0)
        }
        // SAFETY: the default procedure for what is not ours
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn run(ready: std::sync::mpsc::Sender<bool>) {
    let class = HSTRING::from("HyperSnipTray");
    // SAFETY: a window class and a hidden window of this thread, a message loop that ends at WM_QUIT
    unsafe {
        let hinst = module();
        let wc = WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: hinst, lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
        if RegisterClassW(&wc) == 0 {
            let _ = ready.send(false);
            return;
        }
        let hwnd = match CreateWindowExW(WS_EX_TOOLWINDOW, PCWSTR(class.as_ptr()), PCWSTR(class.as_ptr()), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst), None) {
            Ok(h) => h,
            Err(_) => {
                let _ = ready.send(false);
                return;
            }
        };
        TASKBAR_CREATED.store(RegisterWindowMessageW(&HSTRING::from("TaskbarCreated")), Ordering::Relaxed);
        let added = add_icon(hwnd);
        HWND_OF.store(hwnd.0 as isize, Ordering::Release);
        apply_hotkey(hwnd);
        let _ = ready.send(added);
        if !added {
            let _ = DestroyWindow(hwnd);
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_mean_what_the_menu_says() {
        assert_eq!(cmd_of_id(ID_SNIP), Some(Cmd::Snip));
        assert_eq!(cmd_of_id(ID_SETTINGS), Some(Cmd::Settings));
        assert_eq!(cmd_of_id(ID_QUIT), Some(Cmd::Quit));
        assert_eq!(cmd_of_id(ID_DELAY), Some(Cmd::SnipAfter(3)));
        assert_eq!(cmd_of_id(ID_DELAY + 1), Some(Cmd::SnipAfter(5)));
        assert_eq!(cmd_of_id(ID_DELAY + 2), Some(Cmd::SnipAfter(10)));
        // the menu returns 0 when it was dismissed
        assert_eq!(cmd_of_id(0), None);
        assert_eq!(cmd_of_id(ID_DELAY + 3), None);
    }
}
