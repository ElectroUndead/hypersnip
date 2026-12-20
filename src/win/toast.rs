//! The Windows notification after a snip (Settings › After a snip › Windows notification), in place of HyperSnip's own notice.
//!
//! Windows shows a toast only for an AppUserModelID it knows. HyperSnip has no Start menu shortcut to carry one, so the ID is
//! registered under `HKCU\Software\Classes\AppUserModelId` with the name and the icon the toast shows (the way an unpackaged
//! program registers itself for notifications). That is written the first time a notification is asked for, not at start.
//!
//! [`show`] fails when Windows refuses (notifications off for HyperSnip or altogether, Focus does not count), and the caller then
//! shows its own notice: a snip never ends in silence because of this setting. There is no button and no click action: a toast
//! is clicked after this process may have ended, and nothing would be there to answer it.

use std::path::{Path, PathBuf};

use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW};
use windows::core::{HSTRING, PCWSTR};

/// The ID the notifications go out under (and the name Settings › Notifications lists them by).
pub const APP_ID: &str = "HyperSnip";

const ICON: &[u8] = include_bytes!("../../assets/hypersnip-256.png");

/// Shows the notification: `title`, `line` under it, and `image` (a PNG or JPEG file) as a picture in it. Blocking (the
/// notification service): call it from a thread of its own.
pub fn show(title: &str, line: &str, image: Option<&Path>) -> Result<(), String> {
    // (a thread of ours, in the multithreaded apartment: nothing here waits by handing out window messages)
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    register()?;
    let xml = toast_xml(title, line, image.map(file_uri).as_deref());
    let doc = XmlDocument::new().map_err(|e| e.to_string())?;
    doc.LoadXml(&HSTRING::from(xml)).map_err(|e| e.to_string())?;
    let toast = ToastNotification::CreateToastNotification(&doc).map_err(|e| e.to_string())?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID)).map_err(|e| e.to_string())?;
    // (an ID that Windows has not listed yet has no setting to read: "element not found" then, and the toast is shown anyway)
    match notifier.Setting() {
        Ok(NotificationSetting::Enabled) | Err(_) => {}
        Ok(other) => return Err(format!("Windows does not show HyperSnip's notifications ({other:?})")),
    }
    notifier.Show(&toast).map_err(|e| format!("show: {e}"))
}

/// The toast: two lines and the picture, quiet like the notice it stands for.
fn toast_xml(title: &str, line: &str, image_uri: Option<&str>) -> String {
    let mut body = format!("<text>{}</text>", escape(title));
    if !line.is_empty() {
        body.push_str(&format!("<text>{}</text>", escape(line)));
    }
    if let Some(uri) = image_uri {
        body.push_str(&format!("<image src=\"{}\"/>", escape(uri)));
    }
    format!("<toast><visual><binding template=\"ToastGeneric\">{body}</binding></visual><audio silent=\"true\"/></toast>")
}

/// A file as the toast's `file:///` address.
fn file_uri(path: &Path) -> String {
    format!("file:///{}", path.to_string_lossy().replace('\\', "/"))
}

/// Texts and file names go in as text, never as XML.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The icon file the registration names: written next to the settings (once, and again if it is gone or changed).
fn icon_file() -> Option<PathBuf> {
    let dir = crate::settings::config_dir()?;
    let path = dir.join("notification-icon.png");
    if std::fs::metadata(&path).map(|m| m.len() as usize).ok() != Some(ICON.len()) {
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&path, ICON).ok()?;
    }
    Some(path)
}

/// `HKCU\Software\Classes\AppUserModelId\HyperSnip`: the name and the icon Windows shows for the notifications.
fn register() -> Result<(), String> {
    let key_path = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{APP_ID}"));
    let mut key = HKEY::default();
    // SAFETY: the strings outlive the calls; the key is closed below.
    let r = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, &key_path, None, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None) };
    if r != ERROR_SUCCESS {
        return Err(format!("the notification ID could not be registered ({r:?})"));
    }
    let mut ok = set(key, "DisplayName", "HyperSnip");
    if let Some(icon) = icon_file() {
        ok &= set(key, "IconUri", &icon.to_string_lossy());
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
    if ok { Ok(()) } else { Err("the notification ID could not be written".into()) }
}

fn set(key: HKEY, name: &str, value: &str) -> bool {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    // SAFETY: both buffers live through the call; the data is the string's UTF-16 bytes with its terminating zero.
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), data.len() * 2) };
    unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes)) == ERROR_SUCCESS }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_and_paths_never_become_xml() {
        let x = toast_xml("Copied <b>", "a&b \"c\".png", Some("file:///C:/x'y.png"));
        assert!(x.contains("<text>Copied &lt;b&gt;</text>"));
        assert!(x.contains("<text>a&amp;b &quot;c&quot;.png</text>"));
        assert!(x.contains("src=\"file:///C:/x&apos;y.png\""));
    }

    #[test]
    fn an_empty_second_line_and_no_picture_are_left_out() {
        let x = toast_xml("Copied", "", None);
        assert_eq!(x.matches("<text>").count(), 1);
        assert!(!x.contains("<image"));
    }

    #[test]
    fn a_windows_path_becomes_a_file_address() {
        assert_eq!(file_uri(Path::new(r"C:\Users\a\Pictures\Snip 1.png")), "file:///C:/Users/a/Pictures/Snip 1.png");
    }
}
