//! How HyperSnip looks: rustyfiles' palette, its light/dark/black choice, accent, window material and theme folder (read, never
//! written: see `rf_settings`). Taken from HyperTask's `look/`, the same code.

pub mod accent;
pub mod kit;
pub mod palette;
pub mod resolve;
pub mod rf_settings;
pub mod theme_folder;
pub mod watch;

use futures::StreamExt as _;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{App, Global, Window, WindowAppearance};

pub use resolve::{Look, Sources, over_glass, resolve};

pub fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

/// What rustyfiles' settings and Windows' accent said last: the one place every window of HyperSnip reads its colours from.
#[derive(Clone, Default)]
pub struct Current(pub Sources);

impl Global for Current {}

/// The look now. Resolved at the time it is asked, so a switch of Windows' own dark mode (which no setting file records) is seen by
/// the next window.
pub fn current(cx: &App) -> Look {
    let sources = cx.try_global::<Current>().map(|c| c.0.clone()).unwrap_or_default();
    resolve(&sources, is_dark(cx.window_appearance()))
}

pub fn current_rf(cx: &App) -> rf_settings::RfLook {
    cx.try_global::<Current>().map(|c| c.0.rf.clone()).unwrap_or_default()
}

/// Reads the sources once, puts them in the global and applies them to gpui-kit's components. With `watching` a thread of its own keeps
/// them in step with rustyfiles (the resident process); a one-off `--snip` reads them once and is gone before they could change.
pub fn install(cx: &mut App, theme_arg: Option<rf_settings::ThemePref>, watching: bool) {
    set_sources(watch::snapshot(theme_arg), cx);
    if watching {
        let mut rx = watch::watch(theme_arg);
        cx.spawn(async move |cx| {
            while let Some(sources) = rx.next().await {
                cx.update(|cx| set_sources(sources, cx));
            }
        })
        .detach();
    }
}

fn set_sources(sources: Sources, cx: &mut App) {
    if cx.try_global::<Current>().is_some_and(|c| c.0 == sources) {
        return;
    }
    let look = resolve(&sources, is_dark(cx.window_appearance()));
    if look.glass {
        crate::glass::Glass::set_look(sources.rf.hg, sources.rf.hg_freeze_behind);
    }
    apply_globals(&look, &sources.rf, cx);
    cx.set_global(Current(sources));
    cx.refresh_windows();
}

/// Puts a look on gpui-kit's components (the global theme).
pub fn apply_globals(look: &Look, rf: &rf_settings::RfLook, cx: &mut App) {
    let mode = if look.palette.dark { ThemeMode::Dark } else { ThemeMode::Light };
    // switching the mode loads gpui-kit's registered theme for it, so the colours go on in a second step
    Theme::change(mode, None, cx);
    Theme::update(cx, |t| kit::apply_to_kit(look, &mut t.colors));
    // dialogs and menus float over other content: opaque
    Theme::update(cx, |t| t.tokens.popover = gpui_kit::Hsla { a: 1.0, ..look.palette.card_bg }.into());
    apply_font_family(rf, cx);
}

/// Puts a look on the window and on gpui-kit's components.
pub fn apply(look: &Look, rf: &rf_settings::RfLook, window: &mut Window, cx: &mut App) {
    apply_globals(look, rf, cx);
    window.set_rem_size(gpui_kit::px(rf.rem()));
    window.set_background_appearance(look.material);
}

/// rustyfiles' font and text size, so HyperSnip writes as the file manager next to it does (the font chosen in its Settings, else
/// Windows 11's Segoe UI Variable). Switching the theme's mode loads gpui-kit's theme again, so this goes on after it every time.
fn apply_font_family(rf: &rf_settings::RfLook, cx: &mut App) {
    static SEGOE_VARIABLE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let windir = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
        std::path::Path::new(&windir).join(r"Fonts\SegUIVar.ttf").exists()
    });
    let font = rf.ui_font(*SEGOE_VARIABLE);
    // rustyfiles' built-in Inal Sans: the same files are in HyperSnip's exe, loaded only when it is the chosen font
    if font.as_deref().is_some_and(|f| f.trim().eq_ignore_ascii_case(INAL_SANS)) {
        register_inal_sans(cx);
    }
    Theme::update(cx, |t| {
        if let Some(f) = font {
            t.font_family = f.into();
        }
        t.font_size = gpui_kit::px(rf.rem());
    });
}

/// The family rustyfiles' built-in interface font goes by (Cal Sans UI, renamed and hinted; assets/fonts).
const INAL_SANS: &str = "Inal Sans";

fn register_inal_sans(cx: &mut App) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    static FONTS: &[&[u8]] = &[
        include_bytes!("../../assets/fonts/InalSans-Regular.ttf"),
        include_bytes!("../../assets/fonts/InalSans-Medium.ttf"),
        include_bytes!("../../assets/fonts/InalSans-SemiBold.ttf"),
        include_bytes!("../../assets/fonts/InalSans-Bold.ttf"),
    ];
    let fonts = FONTS.iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        log::warn!("could not load the built-in font Inal Sans: {e:#}");
        DONE.store(false, Ordering::Relaxed);
    }
}
