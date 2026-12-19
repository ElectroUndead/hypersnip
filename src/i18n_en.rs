//! English texts: (key, English). The key is what the code passes to `t!`. Keys are English for now: rustyfiles'
//! writes Turkish keys, and its maintainer, who writes the Turkish, will replace them. After a change here run
//! `cargo test write_the_source_list -- --ignored` to refresh `locales/_source.json`.

pub const EN: &[(&str, &str)] = &[
    // the tray menu
    ("Snip", "Snip"),
    ("Snip after a delay", "Snip after a delay"),
    ("{n} seconds", "{n} seconds"),
    ("Settings", "Settings"),
    ("Quit", "Quit"),
    // the toolbar
    ("Region", "Region"),
    ("Drag a region, or click a window. Tab turns snapping to windows off", "Drag a region, or click a window. Tab turns snapping to windows off"),
    ("Window", "Window"),
    ("Click a window", "Click a window"),
    ("Screen", "Screen"),
    ("Click a screen. F takes the screen under the pointer", "Click a screen. F takes the screen under the pointer"),
    ("Close", "Close"),
    // the notice
    ("Copied to the clipboard", "Copied to the clipboard"),
    ("Copied to the clipboard and saved", "Copied to the clipboard and saved"),
    ("Saved", "Saved"),
    ("Not copied to the clipboard", "Not copied to the clipboard"),
    ("The snip could not be taken", "The snip could not be taken"),
    ("Saving…", "Saving…"),
    ("Could not save the file", "Could not save the file"),
    ("Save", "Save"),
    ("Screen snip", "Screen snip"),
    // the settings window
    ("HyperSnip settings", "HyperSnip settings"),
    ("Save folder", "Save folder"),
    ("Empty: the Screenshots folder in Pictures", "Empty: the Screenshots folder in Pictures"),
    ("Save every snip automatically", "Save every snip automatically"),
    ("Off: a snip is only copied to the clipboard, and its notice offers Save", "Off: a snip is only copied to the clipboard, and its notice offers Save"),
    ("Picture format", "Picture format"),
    ("JPEG quality", "JPEG quality"),
    ("WebP is saved without loss, so the quality does not apply to it", "WebP is saved without loss, so the quality does not apply to it"),
    ("Hotkey", "Hotkey"),
    ("None", "None"),
    ("Press the keys…", "Press the keys…"),
    ("A global shortcut for a snip. rustyfiles starts one with Win+Shift+S by itself, so there is none here until you set one", "A global shortcut for a snip. rustyfiles starts one with Win+Shift+S by itself, so there is none here until you set one"),
    ("Another program has this shortcut", "Another program has this shortcut"),
    ("Clear", "Clear"),
    ("Start with Windows", "Start with Windows"),
    ("Keeps HyperSnip in the tray for its hotkey. Off by default", "Keeps HyperSnip in the tray for its hotkey. Off by default"),
];
