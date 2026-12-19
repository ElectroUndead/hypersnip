#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("HyperSnip is a Windows screen snip tool");

mod annot;
mod args;
mod blocking;
mod glass;
mod hotkey;
mod i18n;
mod i18n_en;
mod look;
mod rect;
mod settings;
mod settings_view;
mod shot;
mod snip;
#[cfg(debug_assertions)]
mod testhook;
mod text;
mod win;

use std::time::Duration;

use futures::StreamExt as _;
use gpui_kit::*;

use win::single::{Claim, Signal};
use win::tray::{Cmd, Labels, Tray};

/// The tray thread, held so that its icon is taken away when the program ends.
struct TrayHost(Tray);

impl Global for TrayHost {}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args = args::parse(std::env::args().skip(1));
    i18n::init(args.lang.as_deref());
    let theme = args.theme.as_deref().map(look::rf_settings::ThemePref::from_setting);
    // `--snip` asks the resident HyperSnip to take a snip; a plain start (or `--settings`) asks it to show its settings. With none
    // resident, a snip is taken by this process alone, which ends after it; a plain start stays and is the resident one.
    let signal = if args.snip { Signal::Snip } else { Signal::Show };
    let signals = match win::single::claim(signal) {
        Claim::Shown => return,
        Claim::First(rx) => Some(rx),
        Claim::Alone => None,
    };
    let resident = !args.snip;
    let delay = Duration::from_secs(u64::from(args.delay));

    // No window is the normal state of this program (the resident one has none; a snip's overlay closes before its notice opens): on
    // Windows GPUI would end the program with the last window, so it is only ended on purpose (`Quit`, or `shot::ended`).
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).with_quit_mode(QuitMode::Explicit).run(move |cx| {
        gpui_kit::init(cx);
        cx.set_global(settings::load());
        look::install(cx, theme, resident);
        if let Some(mut signals) = signals {
            cx.spawn(async move |cx| {
                while let Some(signal) = signals.next().await {
                    cx.update(|cx| match signal {
                        Signal::Snip => shot::start(cx),
                        Signal::Show if resident => settings_view::open(cx),
                        Signal::Show => {}
                    });
                }
            })
            .detach();
        }
        if !resident {
            shot::run_standalone(delay, cx);
            return;
        }
        run_resident(args.settings, cx);
    });
}

/// The resident process: no window, a tray icon and the hotkey; the settings window comes up on request.
fn run_resident(open_settings: bool, cx: &mut App) {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Cmd>();
    let hotkey = hotkey::Hotkey::parse(&cx.global::<settings::Settings>().hotkey);
    let labels = Labels {
        tip: text::app_name().to_string(),
        snip: text::tray_snip().to_string(),
        delay: text::tray_delay().to_string(),
        delays: win::tray::DELAYS.iter().map(|n| text::tray_seconds(*n)).collect(),
        settings: text::settings().to_string(),
        quit: text::quit().to_string(),
    };
    match Tray::start(tx, labels, hotkey) {
        Some(tray) => cx.set_global(TrayHost(tray)),
        None => log::warn!("running without a tray icon or a hotkey"),
    }
    cx.spawn(async move |cx| {
        while let Some(cmd) = rx.next().await {
            cx.update(|cx| match cmd {
                Cmd::Snip => shot::start(cx),
                Cmd::SnipAfter(n) => shot::start_after(Duration::from_secs(u64::from(n)), cx),
                Cmd::Settings => settings_view::open(cx),
                Cmd::Quit => {
                    // (the icon goes first: a program that is only killed leaves it in the tray until the pointer passes over it)
                    cx.remove_global::<TrayHost>();
                    cx.quit();
                }
            });
        }
    })
    .detach();
    if open_settings {
        settings_view::open(cx);
    }
}

/// The settings window changed the hotkey.
pub fn hotkey_changed(cx: &mut App) {
    let hk = hotkey::Hotkey::parse(&cx.global::<settings::Settings>().hotkey);
    if let Some(host) = cx.try_global::<TrayHost>() {
        host.0.set_hotkey(hk);
    }
}

/// Whether the tray holds the wanted hotkey now (false when none is wanted).
pub fn hotkey_registered(cx: &App) -> bool {
    cx.try_global::<TrayHost>().is_some_and(|h| h.0.hotkey_registered())
}
