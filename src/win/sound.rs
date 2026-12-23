//! The snip sound (Settings › Play a sound when a snip is done): a short chime once a snip is copied or a GIF is saved (the user chose
//! it on 2026-12-23, in place of the shutter that played when the snip was taken: one sound per snip, at the end). `assets/
//! hypersnip-done.wav`, a soft two-note synth pluck made for hypersnip (mono 48 kHz, 1.15 s). Silent while Windows' sound scheme is
//! "No Sounds", as Windows' own sounds are.

/// Plays the chime, asynchronously. Silent in a scripted test run (`HYPERSNIP_TEST`) and under Windows' "No Sounds" scheme.
pub fn done() {
    #[cfg(debug_assertions)]
    if std::env::var_os("HYPERSNIP_TEST").is_some() {
        return;
    }
    if no_sounds_scheme() {
        return;
    }
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    static WAV: &[u8] = include_bytes!("../../assets/hypersnip-done.wav");
    // SAFETY: SND_MEMORY reads the bytes of the static for as long as the sound plays; the static is never freed.
    unsafe {
        let _ = PlaySoundW(windows::core::PCWSTR(WAV.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

/// Whether Control Panel › Sound › Sounds is set to the "No Sounds" scheme (`HKCU\AppEvents\Schemes`, default value `.None`).
fn no_sounds_scheme() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;
    let mut buf = [0u16; 64];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: the buffer and its length in bytes are handed over together.
    let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!("AppEvents\\Schemes"), None, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) }.is_ok();
    ok && is_none_scheme(&String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
}

/// The scheme name that means silence. Pure.
fn is_none_scheme(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case(".None")
}

#[cfg(test)]
mod tests {
    use super::is_none_scheme;

    #[test]
    fn only_the_no_sounds_scheme_is_silent() {
        assert!(is_none_scheme(".None"));
        assert!(is_none_scheme(" .none "));
        assert!(!is_none_scheme(".Default"));
        assert!(!is_none_scheme(""));
    }

    #[test]
    fn the_chime_is_a_wav_file() {
        let wav = include_bytes!("../../assets/hypersnip-done.wav");
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
    }
}
