//! `hypersnip.exe --copy <address>`: puts a snip or a GIF on the clipboard again, without a window. rustyfiles' HyperIsland starts it
//! for the Copy button of hypersnip's notice (`win::island`). The addresses:
//!
//! * `hypersnip:snip/<id>`: a kept snip (`kept`), the picture as the snip itself puts it on the clipboard (PNG, `CF_DIBV5`, `CF_DIB`);
//! * `hypersnip:file/<path>`: a GIF recording, the path percent-encoded; the file goes on the clipboard as a file (`CF_HDROP`), the
//!   way the recording itself does. Only an absolute path to an existing `.gif` is taken: the address comes from outside the process.

use std::path::{Path, PathBuf};

const FILE_PREFIX: &str = "hypersnip:file/";

/// What an address names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Snip(u64),
    Gif(PathBuf),
}

/// The address of a GIF file for the Copy button.
pub fn file_uri(path: &Path) -> String {
    let mut out = String::from(FILE_PREFIX);
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The snip or GIF an address names; anything else is `None` (the shape only: whether the file exists is [`run`]'s question).
pub fn parse(address: &str) -> Option<Target> {
    if let Some(id) = super::kept::parse_uri(address) {
        return Some(Target::Snip(id));
    }
    let rest = address.get(..FILE_PREFIX.len()).filter(|p| p.eq_ignore_ascii_case(FILE_PREFIX)).map(|_| &address[FILE_PREFIX.len()..])?;
    let bytes = rest.as_bytes();
    let mut raw = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            raw.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            raw.push(bytes[i]);
            i += 1;
        }
    }
    let path = PathBuf::from(String::from_utf8(raw).ok()?);
    let gif = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    (path.is_absolute() && gif).then_some(Target::Gif(path))
}

/// Copies what `address` names. The reason when it could not, for the log.
pub fn run(address: &str) -> Result<(), String> {
    let target = parse(address).ok_or_else(|| format!("not an address hypersnip copies: {address}"))?;
    let mut clip = super::clip::SystemClipboard::new()?;
    match target {
        Target::Snip(id) => {
            let path = super::kept::find(id).ok_or("that snip is no longer kept")?;
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?.to_rgba8();
            let (width, height) = img.dimensions();
            let mut bgra = img.into_raw();
            for p in bgra.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            let frame = super::frame::Frame { width, height, bgra };
            super::clip::write(&mut clip, &super::encode::Formats::of(&frame)).map(|_| ())
        }
        Target::Gif(path) => {
            if !path.is_file() {
                return Err(format!("{}: no such file", path.display()));
            }
            super::clip::copy_file(&mut clip, &path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gif_s_address_goes_there_and_back() {
        let p = Path::new(r"C:\Users\a b\Pictures\Screenshots\Screen recording 2026-12-23 034349.gif");
        let a = file_uri(p);
        assert!(a.starts_with(FILE_PREFIX) && !a.contains(' ') && !a.contains('\\'), "{a}");
        assert_eq!(parse(&a), Some(Target::Gif(p.to_path_buf())));
    }

    #[test]
    fn only_a_snip_number_or_an_absolute_gif_is_taken() {
        assert_eq!(parse("hypersnip:snip/42"), Some(Target::Snip(42)));
        for bad in [
            "hypersnip:file/x.gif",
            "hypersnip:file/C%3A%5Ca.exe",
            "hypersnip:file/C%3A%5Ca.gif%",
            "hypersnip:file/%ZZ",
            "hypersnip:other/1",
            "C:\\a.gif",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse("hypersnip:file/C%3A%5Ca.GIF"), Some(Target::Gif(PathBuf::from(r"C:\a.GIF"))));
    }
}
