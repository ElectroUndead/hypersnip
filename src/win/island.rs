//! rustyfiles' HyperIsland as the place for hypersnip's notice (asked for on 2026-12-23: "when HyperIsland is on, use it for the
//! notice at the bottom"). rustyfiles' Dock, while it runs with HyperIsland on, opens a door for add-ons: the named pipe
//! `\\.\pipe\rustyfiles-hyperisland-<session id>` (the current user and SYSTEM only, no remote clients). An add-on writes one UTF-8
//! JSON line (at most 4 KB) and reads one answer line: `shown`, `off` (the Dock runs but cannot show it now) or `bad`.
//!
//! hypersnip offers its notice there first; anything but `shown` (no pipe, no answer within [`WAIT`], `off`, `bad`) means it shows its
//! own notice as before, so nothing changes for anyone without rustyfiles' Dock. A click on the island's notice opens `open`: a file
//! path is shown selected in rustyfiles, a `hypersnip:` address starts `hypersnip.exe --open <address>` (the same address the Windows
//! notification opens).

use std::time::Duration;

/// How long the island is waited for; the Dock answers within 100 ms.
pub const WAIT: Duration = Duration::from_millis(300);

/// One notice for the island.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub subtitle: String,
    /// One of the island's icons: check, copy, image, video, download, info, warning, error.
    pub icon: &'static str,
    /// What a click opens: an absolute path, or a `hypersnip:` address.
    pub open: Option<String>,
    /// How long it stays, ms (the island holds it to 1500..8000).
    pub ms: u32,
    /// Up to two buttons (contract v2). An island that knows only v1 answers `bad` to them, and the notice is sent again without.
    pub actions: Vec<Action>,
}

/// A button on the island's notice: `Show` shows an absolute path selected in rustyfiles, `Run` starts `hypersnip.exe --<verb>
/// <address>` (verb `open` or `copy`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Show { label: String, path: String },
    Run { label: String, verb: &'static str, address: String },
}

/// The island's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Shown,
    Off,
    Bad,
    /// No island, no answer in time, or an answer this version does not know.
    None,
}

/// The JSON line (with its `\n`).
pub fn line(n: &Notice) -> String {
    let version = if n.actions.is_empty() { 1 } else { 2 };
    let mut v = serde_json::json!({ "v": version, "app": "hypersnip", "title": n.title, "subtitle": n.subtitle, "icon": n.icon, "ms": n.ms });
    if let Some(o) = &n.open {
        v["open"] = serde_json::Value::String(o.clone());
    }
    if !n.actions.is_empty() {
        let actions: Vec<serde_json::Value> = n
            .actions
            .iter()
            .take(2)
            .map(|a| match a {
                Action::Show { label, path } => serde_json::json!({ "label": label, "kind": "show", "target": path }),
                Action::Run { label, verb, address } => serde_json::json!({ "label": label, "kind": "run", "verb": verb, "target": address }),
            })
            .collect();
        v["actions"] = serde_json::Value::Array(actions);
    }
    let mut s = v.to_string();
    s.push('\n');
    s
}

pub fn parse_answer(s: &str) -> Answer {
    match s.trim() {
        "shown" => Answer::Shown,
        "off" => Answer::Off,
        "bad" => Answer::Bad,
        _ => Answer::None,
    }
}

/// The door's name in this Windows session.
pub fn pipe_name(session: u32) -> String {
    format!(r"\\.\pipe\rustyfiles-hyperisland-{session}")
}

/// Offers `n` to the island; true when the island showed it. Waits at most about [`WAIT`] (the exchange runs on a thread of its own
/// that is left behind if the island does not answer). Blocking: call it from a worker thread.
pub fn offer(n: &Notice) -> bool {
    // (a scripted test run or a test copy must not put its notices on the user's own island)
    if std::env::var_os("HYPERSNIP_NO_ISLAND").is_some_and(|v| v == "1") {
        return false;
    }
    #[cfg(debug_assertions)]
    if std::env::var_os("HYPERSNIP_TEST").is_some() {
        return false;
    }
    let Some(session) = session_id() else { return false };
    let name = pipe_name(session);
    match ask(&name, line(n)) {
        // (an island from before the buttons: the same notice without them)
        Answer::Bad if !n.actions.is_empty() => ask(&name, line(&Notice { actions: Vec::new(), ..n.clone() })) == Answer::Shown,
        a => a == Answer::Shown,
    }
}

/// One exchange with the island, waited for at most [`WAIT`].
fn ask(name: &str, text: String) -> Answer {
    let name = name.to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("hypersnip-island".into()).spawn(move || {
        let _ = tx.send(exchange(&name, text.as_bytes()));
    });
    if spawned.is_err() {
        return Answer::None;
    }
    match rx.recv_timeout(WAIT) {
        Ok(Ok(answer)) => {
            let a = parse_answer(&answer);
            if a != Answer::Shown {
                log::info!("island: {a:?}");
            }
            a
        }
        // (no pipe is the usual case without rustyfiles' Dock: nothing to log)
        Ok(Err(_)) => Answer::None,
        Err(_) => {
            log::info!("island: no answer in time; hypersnip's own notice");
            Answer::None
        }
    }
}

fn session_id() -> Option<u32> {
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::Threading::GetCurrentProcessId;
    let mut id = 0u32;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id) }.ok()?;
    Some(id)
}

/// Writes the line and reads the answer line.
fn exchange(name: &str, bytes: &[u8]) -> Result<String, String> {
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING, ReadFile, WriteFile};
    use windows::core::HSTRING;
    unsafe {
        let h = CreateFileW(&HSTRING::from(name), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_NONE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            let mut written = 0u32;
            WriteFile(h, Some(bytes), Some(&mut written), None).map_err(|e| e.to_string())?;
            let mut answer = Vec::new();
            let mut buf = [0u8; 64];
            while answer.len() < 256 && !answer.contains(&b'\n') {
                let mut read = 0u32;
                if ReadFile(h, Some(&mut buf), Some(&mut read), None).is_err() || read == 0 {
                    break;
                }
                answer.extend_from_slice(&buf[..read as usize]);
            }
            Ok(String::from_utf8_lossy(&answer).into_owned())
        })();
        let _ = CloseHandle(h);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_is_one_json_object_with_the_contract_fields() {
        let n = Notice { title: "Copied \"x\"".into(), subtitle: "800 × 600".into(), icon: "copy", open: Some("hypersnip:snip/7".into()), ms: 4000, actions: Vec::new() };
        let l = line(&n);
        assert!(l.ends_with('\n') && !l[..l.len() - 1].contains('\n'), "one line");
        let v: serde_json::Value = serde_json::from_str(l.trim()).unwrap();
        assert_eq!(v["v"], 1);
        assert_eq!(v["app"], "hypersnip");
        assert_eq!(v["title"], "Copied \"x\"");
        assert_eq!(v["icon"], "copy");
        assert_eq!(v["open"], "hypersnip:snip/7");
        assert_eq!(v["ms"], 4000);
        let none = line(&Notice { open: None, ..n.clone() });
        assert!(serde_json::from_str::<serde_json::Value>(none.trim()).unwrap().get("open").is_none());
        // with buttons: version 2, at most two, each as the contract has it
        let acts = Notice {
            actions: vec![
                Action::Run { label: "Copy".into(), verb: "copy", address: "hypersnip:snip/7".into() },
                Action::Show { label: "Show in folder".into(), path: r"C:\a.png".into() },
                Action::Show { label: "third".into(), path: r"C:\b.png".into() },
            ],
            ..n
        };
        let v: serde_json::Value = serde_json::from_str(line(&acts).trim()).unwrap();
        assert_eq!(v["v"], 2);
        assert_eq!(v["actions"].as_array().unwrap().len(), 2);
        assert_eq!(v["actions"][0], serde_json::json!({"label": "Copy", "kind": "run", "verb": "copy", "target": "hypersnip:snip/7"}));
        assert_eq!(v["actions"][1], serde_json::json!({"label": "Show in folder", "kind": "show", "target": r"C:\a.png"}));
    }

    #[test]
    fn only_shown_keeps_hypersnip_s_own_notice_away() {
        assert_eq!(parse_answer("shown\n"), Answer::Shown);
        assert_eq!(parse_answer("off\r\n"), Answer::Off);
        assert_eq!(parse_answer("bad"), Answer::Bad);
        assert_eq!(parse_answer(""), Answer::None);
        assert_eq!(parse_answer("later"), Answer::None);
    }

    #[test]
    fn the_door_is_per_session() {
        assert_eq!(pipe_name(1), r"\\.\pipe\rustyfiles-hyperisland-1");
    }

    #[test]
    fn a_line_goes_through_a_real_pipe_and_the_answer_comes_back() {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Storage::FileSystem::{PIPE_ACCESS_DUPLEX, ReadFile, WriteFile};
        use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};
        use windows::core::HSTRING;
        let name = format!(r"\\.\pipe\hypersnip-island-test-{}", std::process::id());
        let server = unsafe { CreateNamedPipeW(&HSTRING::from(name.as_str()), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 4096, 4096, 0, None) };
        assert!(!server.is_invalid());
        let srv = server.0 as usize;
        let t = std::thread::spawn(move || {
            let h = windows::Win32::Foundation::HANDLE(srv as *mut _);
            unsafe {
                let _ = ConnectNamedPipe(h, None);
                let mut got = Vec::new();
                let mut buf = [0u8; 256];
                while !got.contains(&b'\n') {
                    let mut n = 0u32;
                    if ReadFile(h, Some(&mut buf), Some(&mut n), None).is_err() || n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n as usize]);
                }
                let _ = WriteFile(h, Some(b"shown\n"), None, None);
                let _ = windows::Win32::Storage::FileSystem::FlushFileBuffers(h);
                let _ = CloseHandle(h);
                String::from_utf8(got).unwrap()
            }
        });
        let n = Notice { title: "GIF saved".into(), subtitle: "a.gif".into(), icon: "video", open: Some(r"C:\a.gif".into()), ms: 4000, actions: Vec::new() };
        let answer = exchange(&name, line(&n).as_bytes()).unwrap();
        assert_eq!(parse_answer(&answer), Answer::Shown);
        let sent = t.join().unwrap();
        assert_eq!(sent, line(&n), "the island gets the line as written");
    }

    /// Shows a notice on the real island of this PC (rustyfiles' Dock with HyperIsland on). Run by hand: `cargo test real_island -- --ignored`.
    #[test]
    #[ignore = "shows a notice on the running Dock"]
    fn real_island_shows_a_notice() {
        let n = Notice { title: "GIF copied and saved".into(), subtitle: "a test from hypersnip".into(), icon: "video", open: None, ms: 4000, actions: vec![Action::Show { label: "Show in folder".into(), path: std::env::temp_dir().display().to_string() }] };
        assert!(offer(&n), "the island did not show it");
    }
}
