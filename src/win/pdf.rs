//! Minimal searchable PDF 1.4 writer: embeds the captured image as a JPEG XObject and places an invisible OCR text layer
//! (`3 Tr`) using the word bounding boxes reported by `Windows.Media.Ocr`. Zero extra dependencies.
//!
//! Text is encoded with standard Type1 Helvetica + `WinAnsiEncoding` (covers ASCII and Western European diacritics).
//! Non-Latin characters that cannot be represented in WinAnsi are replaced with `?` in the hidden layer.

use std::fmt::Write as _;

use crate::settings::Format;
use crate::snip::encode::file_bytes;
use crate::snip::frame::Frame;
use crate::win::ocr::OcrWordBox;

/// Encodes a string into PDF literal bytes using WinAnsi (Latin-1 + ASCII) escaping.
fn escape_win_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let b = match ch {
            '\\' => {
                out.push_str("\\\\");
                continue;
            }
            '(' => {
                out.push_str("\\(");
                continue;
            }
            ')' => {
                out.push_str("\\)");
                continue;
            }
            '\r' | '\n' | '\t' => b' ',
            c if (c as u32) >= 0x20 && (c as u32) <= 0x7E => c as u8,
            c if (c as u32) >= 0xA0 && (c as u32) <= 0xFF => c as u8,
            _ => b'?',
        };
        if (0x20..=0x7E).contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "\\{b:03o}");
        }
    }
    out
}

/// Builds a single-page searchable PDF containing `frame` and an invisible text layer for `words`.
pub fn build_searchable_pdf(frame: &Frame, words: &[OcrWordBox]) -> Result<Vec<u8>, String> {
    if frame.width == 0 || frame.height == 0 {
        return Err("cannot export an empty image to PDF".to_string());
    }
    let jpeg = file_bytes(frame, Format::Jpeg, 90);
    if jpeg.is_empty() {
        return Err("JPEG encoding failed for PDF export".to_string());
    }

    let w = frame.width as f32;
    let h = frame.height as f32;

    // Content stream: draw image full-bleed, then draw invisible OCR words aligned to their boxes.
    let mut content = String::new();
    let _ = writeln!(content, "q {w:.2} 0 0 {h:.2} 0 0 cm /Im0 Do Q");
    if !words.is_empty() {
        content.push_str("BT\n3 Tr\n");
        for word in words {
            if word.text.trim().is_empty() || word.height <= 0.0 || word.width <= 0.0 {
                continue;
            }
            let font_size = (word.height * 0.92).max(4.0);
            let pdf_x = word.x;
            // PDF origin is bottom-left; OCR origin is top-left.
            let pdf_y = (h - word.y - word.height * 0.85).max(0.0);
            let esc = escape_win_ansi(word.text.trim());
            let _ = writeln!(content, "/F1 {font_size:.2} Tf 1 0 0 1 {pdf_x:.2} {pdf_y:.2} Tm ({esc}) Tj");
        }
        content.push_str("ET\n");
    }

    let mut pdf = Vec::with_capacity(jpeg.len() + content.len() + 1024);
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let mut offsets = vec![0usize]; // object 0 (free)
    let write_obj = |buf: &mut Vec<u8>, offsets: &mut Vec<usize>, id: usize, body: &[u8]| {
        offsets.push(buf.len());
        buf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        buf.extend_from_slice(body);
        buf.extend_from_slice(b"\nendobj\n");
    };

    // 1: Catalog
    write_obj(&mut pdf, &mut offsets, 1, b"<< /Type /Catalog /Pages 2 0 R >>");
    // 2: Pages
    write_obj(&mut pdf, &mut offsets, 2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    // 3: Page
    let page_dict = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.2} {h:.2}] /Resources << /XObject << /Im0 4 0 R >> /Font << /F1 6 0 R >> >> /Contents 5 0 R >>"
    );
    write_obj(&mut pdf, &mut offsets, 3, page_dict.as_bytes());

    // 4: Image XObject (JPEG)
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!(
            "4 0 obj\n<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            frame.width,
            frame.height,
            jpeg.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(&jpeg);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");

    // 5: Content stream
    offsets.push(pdf.len());
    let content_bytes = content.as_bytes();
    pdf.extend_from_slice(format!("5 0 obj\n<< /Length {} >>\nstream\n", content_bytes.len()).as_bytes());
    pdf.extend_from_slice(content_bytes);
    pdf.extend_from_slice(b"endstream\nendobj\n");

    // 6: Font (Type1 Helvetica with WinAnsiEncoding)
    write_obj(&mut pdf, &mut offsets, 6, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>");

    // xref table
    let xref_pos = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
    for off in offsets.iter().skip(1) {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n", offsets.len()).as_bytes(),
    );

    Ok(pdf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_pdf_with_invisible_text_layer() {
        let frame = Frame::filled(120, 60, [255, 255, 255, 255]);
        let words = vec![
            OcrWordBox { text: "Hello".into(), x: 10.0, y: 12.0, width: 40.0, height: 14.0 },
            OcrWordBox { text: "(OCR)".into(), x: 55.0, y: 12.0, width: 35.0, height: 14.0 },
        ];
        let bytes = build_searchable_pdf(&frame, &words).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.4"), "missing PDF header");
        assert!(text.contains("/Subtype /Image"), "missing image XObject");
        assert!(text.contains("3 Tr"), "missing invisible text render mode");
        assert!(text.contains("(Hello) Tj"), "missing word Hello");
        assert!(text.contains("(\\(OCR\\)) Tj"), "missing escaped parens");
        assert!(text.trim_end().ends_with("%%EOF"), "missing EOF marker");
    }

    #[test]
    fn empty_frame_is_rejected() {
        let frame = Frame { width: 0, height: 10, bgra: Vec::new() };
        assert!(build_searchable_pdf(&frame, &[]).is_err());
    }
}
