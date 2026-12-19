# HyperSnip

A screen snip tool for Windows, written in Rust with GPUI: a [rustyfiles](https://github.com/gelenmedya/rustyfiles) add-on.
Work in progress; the first step is rustyfiles' built-in snip as a program of its own.

* `hypersnip.exe` stays in the tray (Snip, Snip after a delay, Settings, Quit) and holds an optional global hotkey.
* `hypersnip.exe --snip` takes a snip: it asks the running HyperSnip, or does one snip and ends when none runs.
* Region, window under the pointer (snapping, Tab turns it off), whole screen (F), over every monitor; copy to the clipboard,
  save to a folder as PNG, JPEG or WebP.

Settings live in `%APPDATA%\hypersnip\settings.toml` (`HYPERSNIP_CONFIG_DIR` for a test copy; `HYPERSNIP_MULTI_INSTANCE=1`
lets a second copy run beside the first). Licence: MIT.
