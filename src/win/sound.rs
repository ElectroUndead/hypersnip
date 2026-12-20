//! The snip sound (Settings › Play a sound when a snip is taken): the one rustyfiles' built-in snip plays (`rf_win::sound::shutter`,
//! MIT, the same author), so a snip sounds the same after rustyfiles hands Win+Shift+S to hypersnip. The sound is made here, not
//! a file: two short soft notes (1320 Hz, then 1760 Hz 70 ms later), 16 bit mono at 22 050 Hz, about a fifth of a second.

/// Plays the snip sound, asynchronously. Silent in a scripted test run (`HYPERSNIP_TEST`).
pub fn shutter() {
    #[cfg(debug_assertions)]
    if std::env::var_os("HYPERSNIP_TEST").is_some() {
        return;
    }
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    static WAV: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let wav = WAV.get_or_init(shutter_wav);
    // SAFETY: SND_MEMORY reads the bytes of the static for as long as the sound plays; the static is never freed.
    unsafe {
        let _ = PlaySoundW(windows::core::PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

/// The WAV file of [`shutter`]: a RIFF header and the samples. Pure.
fn shutter_wav() -> Vec<u8> {
    const RATE: u32 = 22_050;
    let len = (RATE as f32 * 0.22) as usize;
    let mut samples = Vec::with_capacity(len);
    for i in 0..len {
        let t = i as f32 / RATE as f32;
        let tau = std::f32::consts::TAU;
        let mut v = if t < 0.09 { (tau * 1320.0 * t).sin() * (-t / 0.03).exp() } else { 0.0 };
        let t2 = t - 0.07;
        if t2 >= 0.0 {
            v += (tau * 1760.0 * t2).sin() * (-t2 / 0.05).exp();
        }
        // (a 2.5 ms fade-in: no click at the start)
        v *= (t * 400.0).min(1.0);
        samples.push((v * 0.45 * i16::MAX as f32) as i16);
    }
    let data = samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

#[cfg(test)]
mod tests {
    use super::shutter_wav;

    #[test]
    fn the_sound_is_a_short_wav_whose_header_says_its_size() {
        let w = shutter_wav();
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        let riff = u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize;
        let data = u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize;
        assert_eq!(riff + 8, w.len());
        assert_eq!(data + 44, w.len());
        let secs = data as f32 / 2.0 / 22_050.0;
        assert!((0.2..0.25).contains(&secs), "{secs}");
        let loudest = w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs()).max().unwrap();
        assert!(loudest > 5_000 && loudest < i16::MAX as u16, "soft, not silent and not clipped: {loudest}");
    }
}
