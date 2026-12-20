//! One HyperSnip per user. The first instance owns a named pipe; a second start sends it "show" and exits, so
//! the Dock (or anything else) can start the add-on again to bring it forward (gelenmedya/rustyfiles#1156).
//!
//! The pipe accepts only this user and SYSTEM, never remote clients, and carries a medium integrity label so an
//! unelevated start can still reach an instance that runs as administrator. Anything that goes wrong here starts a
//! window of its own instead: a broken pipe must never stop HyperSnip from opening.

use std::io::{Read as _, Write as _};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::thread;

use futures::channel::mpsc;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, HLOCAL,
    INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId, PIPE_READMODE_MESSAGE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows::core::{HSTRING, PWSTR};

/// What a later start asks the resident instance to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// A plain start again: HyperSnip has no window of its own, so the settings come up.
    Show,
    /// `--snip`: take a snip now.
    Snip,
    /// `--resident` (the sign-in start): nothing to do. It is sent only so that a start which finds one running ends quietly instead of
    /// popping the settings window up at every sign-in.
    Nothing,
    /// `--open hypersnip:snip/<id>` (a click on the Windows notification): open that kept snip again.
    Open(u64),
}

impl Signal {
    fn bytes(self) -> Vec<u8> {
        match self {
            Signal::Show => b"show".to_vec(),
            Signal::Snip => b"snip".to_vec(),
            Signal::Nothing => b"none".to_vec(),
            Signal::Open(id) => format!("open:{id}").into_bytes(),
        }
    }

    fn parse(raw: &[u8]) -> Option<Signal> {
        if let Some(id) = raw.strip_prefix(b"open:") {
            let id = std::str::from_utf8(id).ok().filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))?;
            return id.parse().ok().map(Signal::Open);
        }
        [Signal::Show, Signal::Snip, Signal::Nothing].into_iter().find(|s| s.bytes() == raw)
    }
}

pub enum Claim {
    /// This is the first instance: the receiver yields once per later start.
    First(mpsc::UnboundedReceiver<Signal>),
    /// An older version of HyperSnip held the pipe and was ended (see [`replace_older`]): this one is the first instance now, and
    /// takes over what the old one was there for.
    Replaced(mpsc::UnboundedReceiver<Signal>),
    /// Another instance was told to show itself; this one should exit.
    Shown,
    /// The pipe could not be set up or reached: run without it.
    Alone,
}

/// Claims the pipe, or hands the start over to the instance that has it.
pub fn claim(signal: Signal) -> Claim {
    // a test copy beside the user's own window, as rustyfiles' RUSTYFILES_MULTI_INSTANCE: without it a second start
    // only brings the running HyperSnip forward
    if std::env::var_os("HYPERSNIP_MULTI_INSTANCE").is_some_and(|v| v == "1") {
        return Claim::Alone;
    }
    let Some(sid) = user_sid() else {
        return Claim::Alone;
    };
    let name = pipe_name(&sid);
    match create(&name, &sid) {
        Ok(pipe) => Claim::First(serve(pipe)),
        Err(e) if e == ERROR_ACCESS_DENIED || e == ERROR_PIPE_BUSY => {
            if replace_older(&name) {
                // (the old one's pipe goes with its process; a moment may pass before the name is free)
                for _ in 0..20 {
                    if let Ok(pipe) = create(&name, &sid) {
                        return Claim::Replaced(serve(pipe));
                    }
                    thread::sleep(std::time::Duration::from_millis(50));
                }
                log::warn!("single-instance pipe: still taken after the older HyperSnip ended");
            }
            if notify(&name, signal) {
                Claim::Shown
            } else {
                Claim::Alone
            }
        }
        Err(e) => {
            log::warn!("single-instance pipe: {e:?}");
            Claim::Alone
        }
    }
}

/// Per user, so two people signed in at once each get their own HyperSnip.
fn pipe_name(sid: &str) -> String {
    // HYPERSNIP_PIPE_TAG: a test copy with a resident of its own beside the user's, so the hand-over between two starts can be
    // watched without touching theirs
    let tag = std::env::var("HYPERSNIP_PIPE_TAG").ok().filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric()));
    match tag {
        Some(tag) => format!(r"\\.\pipe\hypersnip-{sid}-{tag}"),
        None => format!(r"\\.\pipe\hypersnip-{sid}"),
    }
}

/// Only this user and SYSTEM; `NW` for medium integrity lets an unelevated start write to an elevated instance's pipe.
fn sddl(sid: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})S:(ML;;NW;;;ME)")
}

fn create(name: &str, sid: &str) -> Result<OwnedHandle, windows::Win32::Foundation::WIN32_ERROR> {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl(sid)), SDDL_REVISION_1, &mut sd, None)
    }
    .map_err(|_| unsafe { GetLastError() })?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let h = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(name),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            64,
            0,
            Some(&sa),
        )
    };
    let err = unsafe { GetLastError() };
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }
    if h == INVALID_HANDLE_VALUE {
        return Err(err);
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(h.0) })
}

/// Waits for later starts on a thread of its own and passes each "show" on.
fn serve(pipe: OwnedHandle) -> mpsc::UnboundedReceiver<Signal> {
    let (tx, rx) = mpsc::unbounded();
    let spawned = thread::Builder::new()
        .name("hypersnip-single".into())
        .spawn(move || {
            let h = HANDLE(pipe.as_raw_handle());
            loop {
                // A client that connected before this call shows as PIPE_CONNECTED, or as NO_DATA when it already
                // wrote and closed its end; what it wrote is still there to read in both cases.
                if let Err(e) = unsafe { ConnectNamedPipe(h, None) } {
                    let c = e.code();
                    if c != ERROR_PIPE_CONNECTED.to_hresult() && c != ERROR_NO_DATA.to_hresult() {
                        log::warn!("single-instance pipe stopped accepting: {e}");
                        return;
                    }
                }
                // At most a few bytes ("open:" and a number at the longest): anything longer or different is ignored.
                let mut buf = [0u8; 32];
                let mut file = unsafe { std::fs::File::from_raw_handle(h.0) };
                let n = file.read(&mut buf).unwrap_or(0);
                std::mem::forget(file); // the handle stays the pipe's
                unsafe {
                    let _ = DisconnectNamedPipe(h);
                }
                if let Some(signal) = Signal::parse(&buf[..n])
                    && tx.unbounded_send(signal).is_err()
                {
                    return; // the program is ending
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("single-instance thread: {e}");
    }
    rx
}

/// An update of the add-on unpacks the new version beside the old one (`rustyfiles-addons\hypersnip\<version>\`) and starts the new
/// one from then on, but an old one that is running keeps the pipe: every later start handed its snip to it, and the old toolbar
/// came up after the update (2026-12-20, a 0.1.0 still resident under 0.1.6). So a start that finds an OLDER version of itself, from
/// a sibling version folder, holding the pipe ends it and takes its place. Nothing else is ever ended: another copy (a build, a test
/// copy), a newer version, or one that runs as administrator (it cannot be ended from here) is handed the start as before.
fn replace_older(name: &str) -> bool {
    let Ok(ours) = std::env::current_exe() else { return false };
    let Some(pid) = server_pid(name).filter(|p| *p != std::process::id()) else { return false };
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let theirs = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            .ok()
            .map(|_| std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])));
        let ended = match theirs {
            Some(theirs) if replaces(&ours, &theirs) => {
                log::warn!("an older HyperSnip ({}) held the pipe: it is ended, this one takes over", theirs.display());
                TerminateProcess(h, 0).is_ok() && WaitForSingleObject(h, 3000) == WAIT_OBJECT_0
            }
            _ => false,
        };
        let _ = CloseHandle(h);
        ended
    }
}

/// The process that owns the pipe. The connection is closed without a word: the owner reads nothing and waits for the next one.
fn server_pid(name: &str) -> Option<u32> {
    let pipe = std::fs::OpenOptions::new().write(true).open(name).ok()?;
    let mut server = 0u32;
    unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut server) }.ok()?;
    Some(server)
}

/// Whether `ours` is a newer version of the add-on than `theirs`: the same program, in two version folders side by side
/// (`...\hypersnip\0.1.7\hypersnip.exe` over `...\hypersnip\0.1.0\hypersnip.exe`).
fn replaces(ours: &std::path::Path, theirs: &std::path::Path) -> bool {
    let same = |a: Option<&std::path::Path>, b: Option<&std::path::Path>| match (a, b) {
        (Some(a), Some(b)) => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
        _ => false,
    };
    let (Some(od), Some(td)) = (ours.parent(), theirs.parent()) else { return false };
    if !same(ours.file_name().map(std::path::Path::new), theirs.file_name().map(std::path::Path::new)) || !same(od.parent(), td.parent()) {
        return false;
    }
    let version = |d: &std::path::Path| -> Option<Vec<u64>> {
        d.file_name()?.to_str()?.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u64>>>().filter(|v| !v.is_empty())
    };
    matches!((version(od), version(td)), (Some(o), Some(t)) if o > t)
}

/// Tells the running instance to show itself. Lets it take the foreground first: Windows gives that right to the
/// process the user just started (this one), not to a background one.
fn notify(name: &str, signal: Signal) -> bool {
    let Ok(mut pipe) = std::fs::OpenOptions::new().write(true).open(name) else {
        return false;
    };
    let mut server = 0u32;
    if unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut server) }.is_ok() {
        unsafe {
            let _ = AllowSetForegroundWindow(server);
        }
    }
    pipe.write_all(&signal.bytes()).is_ok()
}

/// The current user's SID as text ("S-1-5-21-..."), the same elevated or not.
fn user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        let ok = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len).is_ok();
        let _ = CloseHandle(token);
        if !ok {
            return None;
        }
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s).ok()?;
        let text = s.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(s.0.cast())));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_descriptor_parses_and_names_only_the_user_and_system() {
        let sid = user_sid().expect("own SID");
        assert!(sid.starts_with("S-1-"), "{sid}");
        let text = sddl(&sid);
        assert!(text.contains(&sid) && text.contains("SY") && !text.contains("WD"));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(text), SDDL_REVISION_1, &mut sd, None) }
            .unwrap();
        unsafe {
            let _ = LocalFree(Some(HLOCAL(sd.0)));
        }
    }

    #[test]
    fn a_second_claim_is_handed_to_the_first() {
        // a name of the test's own, so a running HyperSnip is not disturbed
        let sid = user_sid().unwrap();
        let name = format!(r"\\.\pipe\hypersnip-test-{}", std::process::id());
        let mut rx = serve(create(&name, &sid).unwrap());
        assert!(create(&name, &sid).is_err(), "only one instance may own the pipe");
        assert!(notify(&name, Signal::Snip));
        let got = futures::executor::block_on(futures::StreamExt::next(&mut rx));
        assert_eq!(got, Some(Signal::Snip));
        assert!(notify(&name, Signal::Show));
        assert_eq!(futures::executor::block_on(futures::StreamExt::next(&mut rx)), Some(Signal::Show));
    }
}

#[cfg(test)]
mod signal_tests {
    use super::*;

    #[test]
    fn signals_round_trip_and_unknown_bytes_are_nothing() {
        for s in [Signal::Show, Signal::Snip, Signal::Open(1766234567890), Signal::Open(u64::MAX)] {
            assert_eq!(Signal::parse(&s.bytes()), Some(s));
            assert!(s.bytes().len() <= 32);
        }
        assert_eq!(Signal::parse(b"open:"), None);
    }

    #[test]
    fn only_an_older_version_beside_this_one_is_replaced() {
        use std::path::Path;
        let p = Path::new;
        let new = p(r"C:\Users\a\AppData\Local\rustyfiles-addons\hypersnip\0.1.7\hypersnip.exe");
        assert!(replaces(new, p(r"C:\Users\a\AppData\Local\rustyfiles-addons\hypersnip\0.1.0\hypersnip.exe")));
        assert!(replaces(new, p(r"c:\users\a\appdata\local\RUSTYFILES-ADDONS\hypersnip\0.1.6\HyperSnip.exe")), "case does not matter");
        assert!(replaces(p(r"D:\x\hypersnip\0.1.10\hypersnip.exe"), p(r"D:\x\hypersnip\0.1.9\hypersnip.exe")), "numbers, not text");
        assert!(!replaces(new, p(r"C:\Users\a\AppData\Local\rustyfiles-addons\hypersnip\0.1.8\hypersnip.exe")), "a newer one stays");
        assert!(!replaces(new, new), "itself");
        assert!(!replaces(new, p(r"C:\code\hypersnip\target\debug\hypersnip.exe")), "a build elsewhere stays");
        assert!(!replaces(new, p(r"C:\Users\a\AppData\Local\rustyfiles-addons\hypersnip\old\hypersnip.exe")), "no version");
        assert!(!replaces(new, p(r"C:\Users\a\AppData\Local\rustyfiles-addons\hypersnip\0.1.0\other.exe")));
        assert_eq!(Signal::parse(b"open:-1"), None);
        assert_eq!(Signal::parse(b"quit"), None);
        assert_eq!(Signal::parse(b""), None);
    }
}
