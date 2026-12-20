//! The snips a Windows notification leads back to (Settings › After a snip › Windows notification). Snipping Tool's notification
//! opens the snip again for drawing and saving when it is clicked, and that is what people expect of ours (Discord, 2026-12-20).
//!
//! A toast is clicked after the snip's process may have ended, so the picture has to be on the disk: a copy goes to
//! `%TEMP%\HyperSnip\snips\<id>.<ext>`, the last [`KEEP`] of them are kept, and the toast opens `hypersnip:snip/<id>`. The address
//! carries only a number, never a path: a web page that opens a `hypersnip:` link can show one of these snips again, nothing else.

use std::path::{Path, PathBuf};

/// How many snips are kept for their notifications (the older ones' notifications then say the snip is gone).
pub const KEEP: usize = 20;

/// The formats a snip is written in, as their file extensions.
const EXTS: [&str; 3] = ["png", "jpg", "webp"];

const PREFIX: &str = "hypersnip:snip/";

pub fn dir() -> PathBuf {
    std::env::temp_dir().join("HyperSnip").join("snips")
}

/// Keeps a copy of a snip's file bytes: its id and its path, or `None` when it could not be written.
pub fn keep(bytes: &[u8], ext: &str) -> Option<(u64, PathBuf)> {
    keep_in(&dir(), bytes, ext, now_ms())
}

fn keep_in(dir: &Path, bytes: &[u8], ext: &str, now: u64) -> Option<(u64, PathBuf)> {
    if !EXTS.contains(&ext) {
        return None;
    }
    std::fs::create_dir_all(dir).ok()?;
    // (two snips in the same millisecond: the next number)
    let mut id = now;
    while find_in(dir, id).is_some() {
        id += 1;
    }
    let path = dir.join(format!("{id}.{ext}"));
    std::fs::write(&path, bytes).ok()?;
    prune(dir, KEEP);
    Some((id, path))
}

/// The kept snip with this id, if it is still there.
pub fn find(id: u64) -> Option<PathBuf> {
    find_in(&dir(), id)
}

fn find_in(dir: &Path, id: u64) -> Option<PathBuf> {
    EXTS.iter().map(|e| dir.join(format!("{id}.{e}"))).find(|p| p.is_file())
}

/// Only the newest `keep` snips stay; anything else in the folder is left alone.
fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut ids: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let ext = path.extension()?.to_str()?;
            let id = path.file_stem()?.to_str()?.parse::<u64>().ok()?;
            EXTS.contains(&ext).then_some((id, path))
        })
        .collect();
    ids.sort_by_key(|e| std::cmp::Reverse(e.0));
    for (_, path) in ids.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

/// The address a notification opens for the snip `id`.
pub fn uri(id: u64) -> String {
    format!("{PREFIX}{id}")
}

/// The id in an address [`uri`] made (a slash a browser may add at the end is allowed); anything else is `None`.
pub fn parse_uri(s: &str) -> Option<u64> {
    let rest = s.get(..PREFIX.len()).filter(|p| p.eq_ignore_ascii_case(PREFIX)).map(|_| &s[PREFIX.len()..])?;
    let digits = rest.strip_suffix('/').unwrap_or(rest);
    if digits.is_empty() || digits.len() > 19 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_carries_a_number_and_nothing_else() {
        assert_eq!(parse_uri(&uri(1766234567890)), Some(1766234567890));
        assert_eq!(parse_uri("HyperSnip:snip/12/"), Some(12));
        for bad in ["hypersnip:snip/", "hypersnip:snip/../x", "hypersnip:snip/C:\\x.png", "hypersnip:snip/1 2", "hypersnip:other/1", "snip/1", "hypersnip:snip/99999999999999999999"] {
            assert_eq!(parse_uri(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_newest_snips_are_kept_and_found_again() {
        let dir = std::env::temp_dir().join(format!("hypersnip-kept-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        let mut ids = Vec::new();
        for i in 0..(KEEP as u64 + 3) {
            // (the first two in the same millisecond, then the clock moves on)
            let now = if i < 2 { 1000 } else { 1000 + i * 10 };
            let (id, path) = keep_in(&dir, b"pic", if i % 2 == 0 { "png" } else { "jpg" }, now).unwrap();
            assert!(path.is_file());
            ids.push(id);
        }
        assert_eq!(ids[1], 1001, "the same millisecond takes the next number");
        assert!(find_in(&dir, ids[0]).is_none() && find_in(&dir, ids[2]).is_none(), "the oldest went");
        assert!(find_in(&dir, ids[3]).is_some() && find_in(&dir, *ids.last().unwrap()).is_some());
        assert!(dir.join("notes.txt").is_file(), "other files are left alone");
        assert!(keep_in(&dir, b"x", "exe", 5).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
