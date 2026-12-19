//! "Start with Windows": a value under the user's `Run` key (no administrator rights, no scheduled task). Off by default; the settings
//! window is the only thing that writes it.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{HSTRING, PCWSTR};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "HyperSnip";

/// The command Windows runs at sign-in: the exe, quoted, with `--resident` so that no settings window pops up at every sign-in (a
/// plain start opens it); the process stays only to hold the hotkey.
pub fn command_for(exe: &std::path::Path) -> String {
    format!("\"{}\" --resident", exe.display())
}

fn open(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<HKEY> {
    let mut key = HKEY::default();
    // SAFETY: the key name outlives the call
    let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(RUN_KEY), None, access, &mut key) };
    (r == ERROR_SUCCESS).then_some(key)
}

/// Whether the value is there (whatever it points at).
pub fn is_on() -> bool {
    let Some(key) = open(KEY_READ) else { return false };
    let mut len = 0u32;
    // SAFETY: only the length is asked for
    let r = unsafe { RegQueryValueExW(key, &HSTRING::from(VALUE), None, None, None, Some(&mut len)) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    r == ERROR_SUCCESS
}

/// Turns it on (pointing at `exe`) or off. Returns whether the registry says what was asked afterwards.
pub fn set(on: bool, exe: &std::path::Path) -> bool {
    let Some(key) = open(KEY_SET_VALUE) else { return false };
    let name = HSTRING::from(VALUE);
    let ok = if on {
        let wide: Vec<u16> = command_for(exe).encode_utf16().chain(Some(0)).collect();
        // SAFETY: the bytes are the UTF-16 string with its terminator
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
        unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes)) == ERROR_SUCCESS }
    } else {
        // (a value that is not there is already off)
        let r = unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) };
        r == ERROR_SUCCESS || r == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_quotes_the_path() {
        assert_eq!(command_for(std::path::Path::new(r"C:\Program Files\HyperSnip\hypersnip.exe")), r#""C:\Program Files\HyperSnip\hypersnip.exe" --resident"#);
    }
}
