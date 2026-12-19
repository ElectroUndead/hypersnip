//! Text for the file, drawn by Windows' own GDI into a coverage mask (grey anti-aliasing, no ClearType: the mask is laid over any
//! colour, so it must not carry sub-pixel colour fringes). The picture is written by `raster.rs`, which is pure Rust; the only thing it
//! asks the system for is this mask. Why GDI and not a font crate: the machine already has the font the overlay writes in (the overlay
//! asks GPUI for the same family), a font crate would need a font file shipped with the program and a shaping engine for the scripts
//! the interface speaks, and the program is Windows-only anyway.
//!
//! Nothing here keeps a handle: every call makes its device context, font and bitmap and deletes them again.

use std::ffi::c_void;

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetTextExtentPoint32W, GetTextMetricsW, HGDIOBJ, OUT_TT_PRECIS, SelectObject, SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT, TextOutW,
};
use windows::core::w;

use super::model::LINE_HEIGHT;

/// The family both the overlay and the file write annotations in.
pub const FAMILY: &str = "Segoe UI";
/// The weight of the text (semi-bold reads on any picture).
const WEIGHT: i32 = 600;

/// Coverage of a text: `a[y * w + x]` is how much of the pixel the glyphs cover, 0 to 255.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    pub w: u32,
    pub h: u32,
    pub a: Vec<u8>,
}

struct Dc {
    dc: windows::Win32::Graphics::Gdi::HDC,
}

impl Dc {
    fn new() -> Option<Dc> {
        let dc = unsafe { CreateCompatibleDC(None) };
        (!dc.is_invalid()).then_some(Dc { dc })
    }
}

impl Drop for Dc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
        }
    }
}

fn font_for(em: f32) -> windows::Win32::Graphics::Gdi::HFONT {
    let h = -(em.round().max(1.0) as i32);
    // (pitch and family 0: any; the face name decides)
    unsafe { CreateFontW(h, 0, 0, 0, WEIGHT, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI")) }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The width of the widest line of `text` at `em` pixels, or `None` when GDI could not be set up.
pub fn measure(text: &str, em: f32) -> Option<f32> {
    let dc = Dc::new()?;
    let font = font_for(em);
    if font.is_invalid() {
        return None;
    }
    let old = unsafe { SelectObject(dc.dc, HGDIOBJ(font.0)) };
    let mut widest = 0i32;
    for line in text.split('\n') {
        let u = wide(line);
        if u.is_empty() {
            continue;
        }
        let mut size = SIZE::default();
        if unsafe { GetTextExtentPoint32W(dc.dc, &u, &mut size) }.as_bool() {
            widest = widest.max(size.cx);
        }
    }
    unsafe {
        SelectObject(dc.dc, old);
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
    Some(widest as f32)
}

/// The coverage mask of `text` at `em` pixels: lines split at `\n`, each `em * LINE_HEIGHT` tall, the glyphs centred in their line the
/// way the overlay's text is. `None` for an empty text or when GDI failed (the caller then leaves the text out).
pub fn render(text: &str, em: f32) -> Option<Mask> {
    if text.trim().is_empty() {
        return None;
    }
    let (wf, hf) = (measure(text, em)?, text.split('\n').count() as f32 * em * LINE_HEIGHT);
    // (a little room right and below: italic-ish overhang of a glyph is not cut)
    let (w, h) = ((wf.ceil() as i32 + 4).max(1), (hf.ceil() as i32 + 2).max(1));
    let dc = Dc::new()?;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bmp = unsafe { CreateDIBSection(Some(dc.dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
    if bits.is_null() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bmp.0));
        }
        return None;
    }
    let font = font_for(em);
    let old_bmp = unsafe { SelectObject(dc.dc, HGDIOBJ(bmp.0)) };
    let old_font = unsafe { SelectObject(dc.dc, HGDIOBJ(font.0)) };
    let mut tm = TEXTMETRICW::default();
    unsafe {
        let _ = GetTextMetricsW(dc.dc, &mut tm);
        SetBkMode(dc.dc, TRANSPARENT);
        SetTextColor(dc.dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
    }
    let line_h = em * LINE_HEIGHT;
    for (i, line) in text.split('\n').enumerate() {
        let u = wide(line);
        if u.is_empty() {
            continue;
        }
        let y = (i as f32 * line_h + (line_h - tm.tmHeight as f32) / 2.0).round() as i32;
        unsafe {
            let _ = TextOutW(dc.dc, 0, y, &u);
        }
    }
    // (the DIB is B G R x, zeroed by the system: white text on black, so any channel is the coverage)
    let n = w as usize * h as usize;
    let px = unsafe { std::slice::from_raw_parts(bits as *const u8, n * 4) };
    let a: Vec<u8> = px.chunks_exact(4).map(|p| p[1]).collect();
    unsafe {
        SelectObject(dc.dc, old_font);
        SelectObject(dc.dc, old_bmp);
        let _ = DeleteObject(HGDIOBJ(font.0));
        let _ = DeleteObject(HGDIOBJ(bmp.0));
    }
    Some(Mask { w: w as u32, h: h as u32, a })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_has_a_width_that_grows_with_its_length_and_its_size() {
        let a = measure("Hi", 20.0).unwrap();
        let b = measure("Hi there", 20.0).unwrap();
        let c = measure("Hi", 40.0).unwrap();
        assert!(b > a && c > a, "{a} {b} {c}");
        assert_eq!(measure("", 20.0), Some(0.0));
        assert_eq!(measure("one\ntwo is longer", 20.0), measure("two is longer", 20.0), "the widest line");
    }

    #[test]
    fn the_mask_has_ink_inside_its_box_and_none_for_empty_text() {
        let m = render("Hello", 24.0).unwrap();
        assert!(m.w > 20 && m.h >= 30, "{}x{}", m.w, m.h);
        assert_eq!(m.a.len(), (m.w * m.h) as usize);
        let ink = m.a.iter().filter(|&&v| v > 128).count();
        assert!(ink > 30, "glyphs covered {ink} pixels fully");
        assert!(m.a.iter().any(|&v| v > 0 && v < 255), "the edges are anti-aliased");
        assert!(render("   ", 24.0).is_none());
        assert!(render("", 24.0).is_none());
    }

    #[test]
    fn two_lines_make_a_taller_mask() {
        let one = render("ab", 20.0).unwrap();
        let two = render("ab\ncd", 20.0).unwrap();
        assert!(two.h as f32 >= one.h as f32 + 20.0 * LINE_HEIGHT - 1.0);
    }
}
