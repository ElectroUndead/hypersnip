# For AI coding agents working on HyperSnip

HyperSnip is a rustyfiles add-on: a screen snip tool in Rust with GPUI (rustyfiles' fork, `rf-gpui`, patched in `Cargo.toml`).

- **Never run `cargo fmt`**, and do not reformat lines you did not change. Comments say why, in plain English.
- **Licence.** HyperSnip is MIT and our own code. macshot (GPL-3.0) is a feature reference only: its source is never read or copied.
  The snip code here comes from rustyfiles' built-in snip (also ours, MIT); `src/snip` is its Windows half, `src/shot` its interface.
- **Nothing waits on the interface thread**: disk, shell, registry and clipboard calls run on a thread of their own.
- **Nothing of the snip takes the foreground** (`WS_EX_NOACTIVATE`, see `src/shot/mod.rs`). Read the module docs before changing the
  overlay, the keys hook or the session watch: they hold hard-won rules.
- **Interface texts** are `t!("English key")` in `src/text.rs` only, listed in `src/i18n_en.rs`; then run
  `cargo test write_the_source_list -- --ignored` to refresh `locales/_source.json`. Do not edit `locales/*.json`.
- **A new setting is off by default** and has its own switch in the settings window.
- **Trying it**: `HYPERSNIP_CONFIG_DIR=<empty folder>` and `HYPERSNIP_MULTI_INSTANCE=1`; never send keys or clicks to a window that is
  not yours. A debug build can drive the overlay itself: see `src/testhook.rs` (`HYPERSNIP_TEST`, `HYPERSNIP_TEST_NOCLIP=1`).
- Before a pull request: `cargo clippy --all-targets -- -D warnings` and `cargo test`.
- Commit titles are short plain English (under 72 characters) and say what changed for the person using the program.
