//! On-device optical character recognition (OCR) using Windows' built-in WinRT
//! `OcrEngine` with zero external runtime dependencies.
use std::path::Path;
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
};

/// Joins recognized OCR text lines cleanly, stripping empty lines and outer whitespace.
pub fn format_ocr_lines<S: AsRef<str>>(lines: &[S]) -> String {
    lines.iter().map(|s| s.as_ref().trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Recognizes text from tightly packed RGBA8 pixels using Windows' built-in OCR engine.
pub fn recognize_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<String, String> {
    let needed = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)).unwrap_or(usize::MAX);
    if width == 0 || height == 0 || rgba.len() < needed {
        return Err("Invalid image dimensions for OCR".to_owned());
    }
    let mut bgra = vec![0u8; needed];
    for (dst, src) in bgra.chunks_exact_mut(4).zip(rgba[..needed].chunks_exact(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    recognize_bgra(width, height, &bgra)
}

/// Recognizes text from tightly packed BGRA8 pixels using Windows' built-in OCR engine.
pub fn recognize_bgra(width: u32, height: u32, bgra: &[u8]) -> Result<String, String> {
    let needed = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)).unwrap_or(usize::MAX);
    if width == 0 || height == 0 || bgra.len() < needed {
        return Err("Invalid image dimensions for OCR".to_owned());
    }
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| "Windows OCR is unavailable (install a Windows language pack with OCR)".to_owned())?;
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(4096);
    if width > max_dim || height > max_dim {
        return Err(format!("Region is larger than Windows OCR's {max_dim}px limit"));
    }
    let writer = DataWriter::new().map_err(|e| format!("OCR buffer failed: {}", e.message()))?;
    writer.WriteBytes(&bgra[..needed]).map_err(|e| format!("OCR write failed: {}", e.message()))?;
    let buffer = writer.DetachBuffer().map_err(|e| format!("OCR buffer detach failed: {}", e.message()))?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, width as i32, height as i32)
        .map_err(|e| format!("OCR bitmap failed: {}", e.message()))?;
    let result = engine.RecognizeAsync(&bitmap).map_err(|e| format!("OCR failed to start: {}", e.message()))?.join().map_err(|e| format!("OCR failed: {}", e.message()))?;
    let lines = result.Lines().map_err(|e| format!("OCR lines failed: {}", e.message()))?;
    let mut out = Vec::new();
    for line in lines {
        if let Ok(text) = line.Text() {
            out.push(text.to_string());
        }
    }
    Ok(format_ocr_lines(&out))
}

/// Recognizes text from a saved screenshot file (PNG, JPEG, BMP) using Windows OCR.
pub fn recognize_file(path: &Path) -> Result<String, String> {
    let (w, h, bgra) = crate::desktop::read_picture_bgra(path).ok_or_else(|| "Could not open image for OCR".to_owned())?;
    recognize_bgra(w, h, &bgra)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_line_formatter_strips_blanks_and_preserves_order() {
        assert_eq!(format_ocr_lines(&["  Hello world  ", "", "   ", "Line 2\t"]), "Hello world\nLine 2");
        assert_eq!(format_ocr_lines(&["", "  "]), "");
    }

    #[test]
    fn ocr_rejects_empty_or_short_buffers() {
        assert!(recognize_bgra(0, 10, &[]).is_err());
        assert!(recognize_bgra(4, 4, &[0u8; 8]).is_err());
        assert!(recognize_rgba(4, 4, &[0u8; 8]).is_err());
    }
}
