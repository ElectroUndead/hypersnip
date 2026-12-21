//! Built-in optical character recognition using `Windows.Media.Ocr`, with no external binaries or downloaded models.
//! Everything here blocks on WinRT or shell calls: always run it from a worker thread.

use std::path::PathBuf;

use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::core::HSTRING;

/// An OCR language pack installed on this Windows machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcrLanguage {
    pub tag: String,
    pub display_name: String,
}

/// Normalises a configured language tag (empty or whitespace means system default).
pub fn normalize_lang(tag: Option<&str>) -> Option<&str> {
    tag.map(str::trim).filter(|t| !t.is_empty())
}

/// Joins recognised lines with Windows CRLF line endings.
pub fn join_lines(lines: &[String]) -> String {
    lines.iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("\r\n").trim().to_string()
}

/// Lists OCR language packs installed in Windows.
pub fn available_languages() -> Vec<OcrLanguage> {
    let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() else {
        return Vec::new();
    };
    let Ok(count) = langs.Size() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        if let Ok(lang) = langs.GetAt(i) {
            let tag = lang.LanguageTag().map(|s| s.to_string()).unwrap_or_default();
            let display_name = lang.DisplayName().map(|s| s.to_string()).unwrap_or_else(|_| tag.clone());
            if !tag.is_empty() {
                out.push(OcrLanguage { tag, display_name });
            }
        }
    }
    out
}

/// Recognises text inside a top-down opaque BGRA frame (`width * height * 4` bytes).
/// Pass `lang_tag = None` (or empty) to use the user's Windows profile languages.
pub fn recognize_bgra(bgra: &[u8], width: u32, height: u32, lang_tag: Option<&str>) -> Result<String, String> {
    let expected = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)).ok_or("image dimensions overflow")?;
    if width == 0 || height == 0 || bgra.len() < expected {
        return Err("invalid image buffer".to_string());
    }
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(u32::MAX);
    if width > max_dim || height > max_dim {
        return Err(format!("image exceeds Windows OCR limit ({max_dim} px)"));
    }

    let engine = match normalize_lang(lang_tag) {
        Some(tag) => {
            let lang = Language::CreateLanguage(&HSTRING::from(tag)).map_err(|e| format!("invalid OCR language '{tag}': {e}"))?;
            if !OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
                return Err(format!("OCR language '{tag}' is not installed"));
            }
            OcrEngine::TryCreateFromLanguage(&lang).map_err(|e| format!("could not create OCR engine for '{tag}': {e}"))?
        }
        None => OcrEngine::TryCreateFromUserProfileLanguages().map_err(|e| format!("could not create OCR engine: {e}"))?,
    };

    let writer = DataWriter::new().map_err(|e| format!("DataWriter failed: {e}"))?;
    writer.WriteBytes(&bgra[..expected]).map_err(|e| format!("WriteBytes failed: {e}"))?;
    let buffer = writer.DetachBuffer().map_err(|e| format!("DetachBuffer failed: {e}"))?;

    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, width as i32, height as i32)
        .map_err(|e| format!("SoftwareBitmap failed: {e}"))?;

    let op = engine.RecognizeAsync(&bitmap).map_err(|e| format!("RecognizeAsync failed: {e}"))?;
    let result = op.join().map_err(|e| format!("OCR failed: {e}"))?;

    let lines = result.Lines().map_err(|e| format!("reading OCR lines failed: {e}"))?;
    let count = lines.Size().unwrap_or(0);
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        if let Ok(line) = lines.GetAt(i)
            && let Ok(text) = line.Text()
        {
            out.push(text.to_string());
        }
    }
    Ok(join_lines(&out))
}

/// Opens the native Save dialog for exporting recognised text as UTF-8 `.txt`.
/// Returns `Ok(None)` when the user cancels.
pub fn save_text_dialog(suggested_name: &str) -> Result<Option<PathBuf>, String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileSaveDialog, IFileSaveDialog, SIGDN_FILESYSPATH};
    use windows::core::w;

    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let needs_uninit = init.is_ok();
        let res = (|| -> Result<Option<PathBuf>, String> {
            let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
            let filters = [
                COMDLG_FILTERSPEC { pszName: w!("Text files (*.txt)"), pszSpec: w!("*.txt") },
                COMDLG_FILTERSPEC { pszName: w!("All files (*.*)"), pszSpec: w!("*.*") },
            ];
            let _ = dlg.SetFileTypes(&filters);
            let _ = dlg.SetDefaultExtension(w!("txt"));
            let _ = dlg.SetFileName(&HSTRING::from(suggested_name));
            let _ = dlg.SetOptions(FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM);
            if let Err(e) = dlg.Show(None) {
                // ERROR_CANCELLED = 0x800704C7
                if e.code().0 as u32 == 0x800704C7 {
                    return Ok(None);
                }
                return Err(e.to_string());
            }
            let item = dlg.GetResult().map_err(|e| e.to_string())?;
            let path_ptr = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(|e| e.to_string())?;
            let path_str = path_ptr.to_string().map_err(|e| e.to_string());
            CoTaskMemFree(Some(path_ptr.0 as *const _));
            Ok(Some(PathBuf::from(path_str?)))
        })();
        if needs_uninit {
            CoUninitialize();
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_lang_treats_blank_as_default() {
        assert_eq!(normalize_lang(None), None);
        assert_eq!(normalize_lang(Some("")), None);
        assert_eq!(normalize_lang(Some("   ")), None);
        assert_eq!(normalize_lang(Some(" en-US ")), Some("en-US"));
    }

    #[test]
    fn join_lines_uses_crlf_and_trims() {
        let lines = vec!["First line  ".into(), "Second line".into()];
        assert_eq!(join_lines(&lines), "First line\r\nSecond line");
        assert_eq!(join_lines(&[]), "");
    }

    #[test]
    fn invalid_buffer_is_rejected() {
        assert!(recognize_bgra(&[0; 12], 10, 10, None).is_err());
        assert!(recognize_bgra(&[], 0, 10, None).is_err());
    }

    #[test]
    fn available_languages_does_not_panic() {
        let _ = available_languages();
    }
}
