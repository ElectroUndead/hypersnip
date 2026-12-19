//! Every string the interface shows, in one place. Each goes through `t!` (see `i18n.rs`); the keys are English and are listed in
//! `i18n_en.rs` and `locales/_source.json` (a test checks the three agree).

use crate::i18n::{fill, t};

pub fn app_name() -> &'static str {
    "HyperSnip"
}

// The tray menu
pub fn tray_snip() -> &'static str {
    t!("Snip")
}
pub fn tray_delay() -> &'static str {
    t!("Snip after a delay")
}
pub fn tray_seconds(n: u32) -> String {
    fill(t!("{n} seconds"), &[("n", &n.to_string())])
}
pub fn settings() -> &'static str {
    t!("Settings")
}
pub fn quit() -> &'static str {
    t!("Quit")
}

// The toolbar
pub fn mode_region() -> &'static str {
    t!("Region")
}
pub fn mode_region_tip() -> &'static str {
    t!("Drag a region, or click a window. Tab turns snapping to windows off")
}
pub fn mode_window() -> &'static str {
    t!("Window")
}
pub fn mode_window_tip() -> &'static str {
    t!("Click a window")
}
pub fn mode_screen() -> &'static str {
    t!("Screen")
}
pub fn mode_screen_tip() -> &'static str {
    t!("Click a screen. F takes the screen under the pointer")
}
pub fn close() -> &'static str {
    t!("Close")
}

// The notice
pub fn copied() -> &'static str {
    t!("Copied to the clipboard")
}
pub fn copied_and_saved() -> &'static str {
    t!("Copied to the clipboard and saved")
}
pub fn saved() -> &'static str {
    t!("Saved")
}
pub fn not_copied() -> &'static str {
    t!("Not copied to the clipboard")
}
pub fn not_taken() -> &'static str {
    t!("The snip could not be taken")
}
pub fn saving() -> &'static str {
    t!("Saving…")
}
pub fn save_failed() -> &'static str {
    t!("Could not save the file")
}
pub fn save() -> &'static str {
    t!("Save")
}
/// The start of a saved snip's name, in the interface's language.
pub fn snip_name() -> &'static str {
    t!("Screen snip")
}

// The settings window
pub fn settings_title() -> &'static str {
    t!("HyperSnip settings")
}
pub fn save_folder() -> &'static str {
    t!("Save folder")
}
pub fn save_folder_hint() -> &'static str {
    t!("Empty: the Screenshots folder in Pictures")
}
pub fn autosave() -> &'static str {
    t!("Save every snip automatically")
}
pub fn autosave_hint() -> &'static str {
    t!("Off: a snip is only copied to the clipboard, and its notice offers Save")
}
pub fn picture_format() -> &'static str {
    t!("Picture format")
}
pub fn jpeg_quality() -> &'static str {
    t!("JPEG quality")
}
pub fn webp_note() -> &'static str {
    t!("WebP is saved without loss, so the quality does not apply to it")
}
pub fn hotkey() -> &'static str {
    t!("Hotkey")
}
pub fn hotkey_none() -> &'static str {
    t!("None")
}
pub fn hotkey_prompt() -> &'static str {
    t!("Press the keys…")
}
pub fn hotkey_hint() -> &'static str {
    t!("A global shortcut for a snip. rustyfiles starts one with Win+Shift+S by itself, so there is none here until you set one")
}
pub fn hotkey_taken() -> &'static str {
    t!("Another program has this shortcut")
}
pub fn clear() -> &'static str {
    t!("Clear")
}
pub fn autostart() -> &'static str {
    t!("Start with Windows")
}
pub fn autostart_hint() -> &'static str {
    t!("Keeps HyperSnip in the tray for its hotkey. Off by default")
}
