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
    INVALID_HANDLE_VALUE, LocalFree,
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
    GetCurrentProcess, OpenProcessToken,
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
        assert_eq!(Signal::parse(b"open:-1"), None);
        assert_eq!(Signal::parse(b"quit"), None);
        assert_eq!(Signal::parse(b""), None);
    }
}
