//! Suite image loading, color correction, visual effects, scaling, and text
//! compositing. Shared between live preview and final export so what you see
//! matches what is exported.
use std::path::Path;
use windows::{
    Win32::{
        Foundation::{GENERIC_READ, RECT},
        Graphics::{
            Gdi::{
                BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC,
                CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER,
                DT_EDITCONTROL, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW,
                FF_DONTCARE, FW_BOLD, FW_NORMAL, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor,
                TRANSPARENT,
            },
            Imaging::*,
        },
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    },
    core::{HSTRING, Interface, Result, w},
};

/// Non-destructive per-clip color correction parameters.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ColorGrade {
    /// -1.0 to 1.0 (0.0 = neutral).
    pub brightness: f32,
    /// -1.0 to 1.0 (0.0 = neutral).
    pub contrast: f32,
    /// -1.0 to 1.0 (0.0 = neutral, -1.0 = grayscale, +1.0 = double saturation).
    pub saturation: f32,
    /// -1.0 (cool/blue) to 1.0 (warm/amber).
    pub temperature: f32,
    /// -2.0 to 2.0 EV stops (0.0 = neutral).
    pub exposure: f32,
}

impl Default for ColorGrade {
    fn default() -> Self {
        Self { brightness: 0.0, contrast: 0.0, saturation: 0.0, temperature: 0.0, exposure: 0.0 }
    }
}

impl ColorGrade {
    pub fn is_neutral(&self) -> bool {
        self.brightness.abs() < 1e-4
            && self.contrast.abs() < 1e-4
            && self.saturation.abs() < 1e-4
            && self.temperature.abs() < 1e-4
            && self.exposure.abs() < 1e-4
    }
}

/// Non-destructive per-clip visual effects.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Effects {
    pub grayscale: bool,
    pub sepia: bool,
    /// 0.0 to 1.0.
    pub vignette: f32,
    /// 0.0 to 10.0 px box-blur radius.
    pub blur: f32,
    /// 0.0 to 1.0 unsharp mask strength.
    pub sharpen: f32,
    /// Fade-in duration in seconds from black.
    pub fade_in: f32,
    /// Fade-out duration in seconds to black.
    pub fade_out: f32,
}

impl Effects {
    pub fn is_neutral(&self) -> bool {
        !self.grayscale
            && !self.sepia
            && self.vignette < 1e-4
            && self.blur < 0.25
            && self.sharpen < 1e-4
            && self.fade_in < 1e-4
            && self.fade_out < 1e-4
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// A text overlay positioned in normalized canvas coordinates (0..1).
#[derive(Clone, PartialEq, Debug)]
pub struct TextOverlay {
    pub text: String,
    /// Font size in pixels at 1080p height (scaled proportionally for other resolutions).
    pub font_size: f32,
    pub bold: bool,
    pub color: [u8; 4],
    pub bg_color: Option<[u8; 4]>,
    /// Center X in 0.0..=1.0 of frame width.
    pub x: f32,
    /// Center Y in 0.0..=1.0 of frame height.
    pub y: f32,
    pub align: TextAlign,
    pub opacity: f32,
}

impl Default for TextOverlay {
    fn default() -> Self {
        Self {
            text: "Your text here".to_owned(),
            font_size: 56.0,
            bold: true,
            color: [255, 255, 255, 255],
            bg_color: Some([0, 0, 0, 150]),
            x: 0.5,
            y: 0.82,
            align: TextAlign::Center,
            opacity: 1.0,
        }
    }
}

/// Loads a photo (PNG, JPEG, BMP, GIF first frame) via WIC into tightly packed RGBA pixels.
/// If `max_size` is provided, scales down proportionally to fit within it.
pub fn load_photo(file: &Path, max_size: Option<(u32, u32)>) -> Result<(usize, usize, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(file.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnLoad)?;
        let frame = decoder.GetFrame(0)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(&frame, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut width, mut height) = (0, 0);
        converter.GetSize(&mut width, &mut height)?;
        let source: IWICBitmapSource = if let Some((max_w, max_h)) = max_size {
            let scale = (max_w as f64 / width.max(1) as f64).min(max_h as f64 / height.max(1) as f64).min(1.0);
            if scale < 1.0 {
                let tw = ((width as f64 * scale).round() as u32).max(1);
                let th = ((height as f64 * scale).round() as u32).max(1);
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(&converter, tw, th, WICBitmapInterpolationModeFant)?;
                width = tw;
                height = th;
                scaler.cast()?
            } else {
                converter.cast()?
            }
        } else {
            converter.cast()?
        };
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        source.CopyPixels(std::ptr::null(), width * 4, &mut rgba)?;
        Ok((width as usize, height as usize, rgba))
    }
}

/// Fits `src` (`sw`×`sh` RGBA) into a fresh `dw`×`dh` black RGBA canvas, preserving aspect ratio.
pub fn fit_rgba(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    if sw == dw && sh == dh && src.len() == dw * dh * 4 {
        return src.to_vec();
    }
    let mut dst = vec![0u8; dw * dh * 4];
    for p in dst.chunks_exact_mut(4) {
        p[3] = 255;
    }
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return dst;
    }
    let scale = (dw as f64 / sw as f64).min(dh as f64 / sh as f64);
    let rw = ((sw as f64 * scale).round() as usize).clamp(1, dw);
    let rh = ((sh as f64 * scale).round() as usize).clamp(1, dh);
    let ox = (dw - rw) / 2;
    let oy = (dh - rh) / 2;
    let x_step = sw as f64 / rw as f64;
    let y_step = sh as f64 / rh as f64;
    for y in 0..rh {
        let sy = ((y as f64 + 0.5) * y_step).min((sh - 1) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = (sy - y0 as f64) as f32;
        let row_dst = (oy + y) * dw;
        for x in 0..rw {
            let sx = ((x as f64 + 0.5) * x_step).min((sw - 1) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = (sx - x0 as f64) as f32;
            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;
            let o = (row_dst + ox + x) * 4;
            for c in 0..3 {
                let top = src[i00 + c] as f32 * (1.0 - fx) + src[i10 + c] as f32 * fx;
                let bot = src[i01 + c] as f32 * (1.0 - fx) + src[i11 + c] as f32 * fx;
                dst[o + c] = (top * (1.0 - fy) + bot * fy).clamp(0.0, 255.0) as u8;
            }
            dst[o + 3] = 255;
        }
    }
    dst
}

/// Applies color correction and visual effects in place to an RGBA buffer.
pub fn apply_grade_and_effects(
    rgba: &mut [u8],
    w: usize,
    h: usize,
    grade: &ColorGrade,
    fx: &Effects,
    clip_time: f32,
    clip_len: f32,
) {
    if rgba.len() < w * h * 4 || (grade.is_neutral() && fx.is_neutral()) {
        return;
    }

    // Fade multiplier from fade_in / fade_out.
    let mut fade = 1.0f32;
    if fx.fade_in > 1e-3 && clip_time < fx.fade_in {
        fade = fade.min((clip_time / fx.fade_in).clamp(0.0, 1.0));
    }
    if fx.fade_out > 1e-3 && clip_len > 0.0 && clip_time > clip_len - fx.fade_out {
        fade = fade.min(((clip_len - clip_time) / fx.fade_out).clamp(0.0, 1.0));
    }

    // Spatial blur / sharpen first if requested.
    if fx.blur >= 0.5 {
        let radius = (fx.blur.round() as usize).clamp(1, 12);
        box_blur_rgba(rgba, w, h, radius);
    } else if fx.sharpen > 1e-3 {
        let mut blurred = rgba.to_vec();
        box_blur_rgba(&mut blurred, w, h, 1);
        let amount = fx.sharpen * 1.6;
        for (p, b) in rgba.chunks_exact_mut(4).zip(blurred.chunks_exact(4)) {
            for c in 0..3 {
                let v = p[c] as f32 + (p[c] as f32 - b[c] as f32) * amount;
                p[c] = v.clamp(0.0, 255.0) as u8;
            }
        }
    }

    // Per-pixel color grade + grayscale + sepia + vignette + fade.
    let exp_mul = 2.0f32.powf(grade.exposure);
    let contrast_mul = 1.0 + grade.contrast;
    let bright_add = grade.brightness * 0.5;
    let sat_mul = (1.0 + grade.saturation).max(0.0);
    let temp_r = 1.0 + grade.temperature * 0.18;
    let temp_b = 1.0 - grade.temperature * 0.18;
    let has_vignette = fx.vignette > 1e-4;
    let inv_w = 1.0 / w.max(1) as f32;
    let inv_h = 1.0 / h.max(1) as f32;

    for y in 0..h {
        let ny = (y as f32 + 0.5) * inv_h * 2.0 - 1.0;
        let ny2 = ny * ny;
        let row = y * w * 4;
        for x in 0..w {
            let i = row + x * 4;
            let mut r = rgba[i] as f32 / 255.0;
            let mut g = rgba[i + 1] as f32 / 255.0;
            let mut b = rgba[i + 2] as f32 / 255.0;

            // Exposure, brightness, contrast.
            r = ((r * exp_mul - 0.5) * contrast_mul + 0.5 + bright_add) * temp_r;
            g = (g * exp_mul - 0.5) * contrast_mul + 0.5 + bright_add;
            b = ((b * exp_mul - 0.5) * contrast_mul + 0.5 + bright_add) * temp_b;

            // Saturation.
            if (sat_mul - 1.0).abs() > 1e-4 {
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                r = luma + (r - luma) * sat_mul;
                g = luma + (g - luma) * sat_mul;
                b = luma + (b - luma) * sat_mul;
            }

            if fx.grayscale {
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                (r, g, b) = (luma, luma, luma);
            }
            if fx.sepia {
                let sr = (r * 0.393 + g * 0.769 + b * 0.189).min(1.0);
                let sg = (r * 0.349 + g * 0.686 + b * 0.168).min(1.0);
                let sb = (r * 0.272 + g * 0.534 + b * 0.131).min(1.0);
                (r, g, b) = (sr, sg, sb);
            }
            if has_vignette {
                let nx = (x as f32 + 0.5) * inv_w * 2.0 - 1.0;
                let dist2 = (nx * nx + ny2) * 0.5;
                let vig = (1.0 - dist2 * fx.vignette * 1.15).clamp(0.0, 1.0);
                r *= vig;
                g *= vig;
                b *= vig;
            }
            if fade < 1.0 {
                r *= fade;
                g *= fade;
                b *= fade;
            }

            rgba[i] = (r.clamp(0.0, 1.0) * 255.0) as u8;
            rgba[i + 1] = (g.clamp(0.0, 1.0) * 255.0) as u8;
            rgba[i + 2] = (b.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
}

/// Separable horizontal + vertical box blur on RGBA pixels.
fn box_blur_rgba(rgba: &mut [u8], w: usize, h: usize, radius: usize) {
    if w == 0 || h == 0 || radius == 0 {
        return;
    }
    let mut temp = vec![0u8; w * h * 4];
    let diam = (radius * 2 + 1) as u32;
    // Horizontal pass.
    for y in 0..h {
        let row = y * w;
        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
        for dx in -(radius as isize)..=(radius as isize) {
            let sx = dx.clamp(0, (w - 1) as isize) as usize;
            let i = (row + sx) * 4;
            sr += rgba[i] as u32;
            sg += rgba[i + 1] as u32;
            sb += rgba[i + 2] as u32;
        }
        for x in 0..w {
            let o = (row + x) * 4;
            temp[o] = (sr / diam) as u8;
            temp[o + 1] = (sg / diam) as u8;
            temp[o + 2] = (sb / diam) as u8;
            temp[o + 3] = 255;
            let add_x = (x + radius + 1).min(w - 1);
            let sub_x = x.saturating_sub(radius);
            let ia = (row + add_x) * 4;
            let is = (row + sub_x) * 4;
            sr = sr + rgba[ia] as u32 - rgba[is] as u32;
            sg = sg + rgba[ia + 1] as u32 - rgba[is + 1] as u32;
            sb = sb + rgba[ia + 2] as u32 - rgba[is + 2] as u32;
        }
    }
    // Vertical pass.
    for x in 0..w {
        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
        for dy in -(radius as isize)..=(radius as isize) {
            let sy = dy.clamp(0, (h - 1) as isize) as usize;
            let i = (sy * w + x) * 4;
            sr += temp[i] as u32;
            sg += temp[i + 1] as u32;
            sb += temp[i + 2] as u32;
        }
        for y in 0..h {
            let o = (y * w + x) * 4;
            rgba[o] = (sr / diam) as u8;
            rgba[o + 1] = (sg / diam) as u8;
            rgba[o + 2] = (sb / diam) as u8;
            let add_y = (y + radius + 1).min(h - 1);
            let sub_y = y.saturating_sub(radius);
            let ia = (add_y * w + x) * 4;
            let is = (sub_y * w + x) * 4;
            sr = sr + temp[ia] as u32 - temp[is] as u32;
            sg = sg + temp[ia + 1] as u32 - temp[is + 1] as u32;
            sb = sb + temp[ia + 2] as u32 - temp[is + 2] as u32;
        }
    }
}

/// Renders a `TextOverlay` onto an RGBA canvas using GDI Segoe UI.
pub fn composite_text(rgba: &mut [u8], w: usize, h: usize, overlay: &TextOverlay) {
    if overlay.text.trim().is_empty() || overlay.opacity <= 1e-3 || w == 0 || h == 0 {
        return;
    }
    let scale = (h as f32 / 1080.0).max(0.2);
    let px_height = (overlay.font_size * scale).round().clamp(10.0, 400.0) as i32;
    let box_w = ((w as f32 * 0.72) as i32).max(32);
    let box_h = ((h as f32 * 0.7) as i32).max(px_height * 2);

    let wide: Vec<u16> = overlay.text.encode_utf16().collect();
    let align = match overlay.align {
        TextAlign::Left => DT_LEFT,
        TextAlign::Center => DT_CENTER,
        TextAlign::Right => DT_RIGHT,
    };

    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: box_w,
                biHeight: -box_h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return;
        };
        let old_bmp = SelectObject(dc, bmp.into());
        let font = CreateFontW(
            -px_height,
            0,
            0,
            0,
            if overlay.bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        // Draw white text onto a black DIB so luminance gives exact glyph coverage.
        SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        let mut rect = RECT { left: 0, top: 0, right: box_w, bottom: box_h };
        let mut text_buf = wide;
        let _ = DrawTextW(dc, &mut text_buf, &mut rect, align | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX);

        let pixels = std::slice::from_raw_parts(bits as *const u8, (box_w * box_h * 4) as usize);
        // Find tight bounding box of non-black glyph pixels.
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (box_w as usize, box_h as usize, 0usize, 0usize);
        for y in 0..box_h as usize {
            for x in 0..box_w as usize {
                let i = (y * box_w as usize + x) * 4;
                if pixels[i] | pixels[i + 1] | pixels[i + 2] != 0 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }

        if min_x <= max_x && min_y <= max_y {
            let tw = max_x - min_x + 1;
            let th = max_y - min_y + 1;
            let cx = (overlay.x.clamp(0.0, 1.0) * w as f32).round() as isize;
            let cy = (overlay.y.clamp(0.0, 1.0) * h as f32).round() as isize;
            let ox = cx - (tw as isize) / 2;
            let oy = cy - (th as isize) / 2;

            // Optional background box behind text.
            if let Some([br, bg, bb, ba]) = overlay.bg_color {
                let pad_x = (px_height as f32 * 0.35).round() as isize;
                let pad_y = (px_height as f32 * 0.22).round() as isize;
                let bx0 = (ox - pad_x).max(0) as usize;
                let by0 = (oy - pad_y).max(0) as usize;
                let bx1 = (ox + tw as isize + pad_x).min(w as isize).max(0) as usize;
                let by1 = (oy + th as isize + pad_y).min(h as isize).max(0) as usize;
                let alpha = (ba as f32 / 255.0) * overlay.opacity;
                let inv = 1.0 - alpha;
                for y in by0..by1 {
                    for x in bx0..bx1 {
                        let o = (y * w + x) * 4;
                        rgba[o] = (rgba[o] as f32 * inv + br as f32 * alpha) as u8;
                        rgba[o + 1] = (rgba[o + 1] as f32 * inv + bg as f32 * alpha) as u8;
                        rgba[o + 2] = (rgba[o + 2] as f32 * inv + bb as f32 * alpha) as u8;
                    }
                }
            }

            // Composite text glyphs using luminance coverage.
            let [tr, tg, tb, ta] = overlay.color;
            let base_alpha = (ta as f32 / 255.0) * overlay.opacity;
            for gy in 0..th {
                let dy = oy + gy as isize;
                if dy < 0 || dy >= h as isize {
                    continue;
                }
                for gx in 0..tw {
                    let dx = ox + gx as isize;
                    if dx < 0 || dx >= w as isize {
                        continue;
                    }
                    let si = ((min_y + gy) * box_w as usize + (min_x + gx)) * 4;
                    let cov = (pixels[si] as u32 + pixels[si + 1] as u32 + pixels[si + 2] as u32) as f32 / (3.0 * 255.0);
                    let a = cov * base_alpha;
                    if a > 0.002 {
                        let o = (dy as usize * w + dx as usize) * 4;
                        let inv = 1.0 - a;
                        rgba[o] = (rgba[o] as f32 * inv + tr as f32 * a) as u8;
                        rgba[o + 1] = (rgba[o + 1] as f32 * inv + tg as f32 * a) as u8;
                        rgba[o + 2] = (rgba[o + 2] as f32 * inv + tb as f32 * a) as u8;
                    }
                }
            }
        }

        SelectObject(dc, old_font);
        SelectObject(dc, old_bmp);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_grade_and_effects_modify_pixels() {
        let mut buf = vec![100, 150, 200, 255, 100, 150, 200, 255, 100, 150, 200, 255, 100, 150, 200, 255];
        let mut gray = buf.clone();
        apply_grade_and_effects(&mut gray, 2, 2, &ColorGrade::default(), &Effects { grayscale: true, ..Default::default() }, 1.0, 5.0);
        assert_eq!(gray[0], gray[1]);
        assert_eq!(gray[1], gray[2]);

        let mut bright = buf.clone();
        apply_grade_and_effects(&mut bright, 2, 2, &ColorGrade { brightness: 0.5, ..Default::default() }, &Effects::default(), 1.0, 5.0);
        assert!(bright[0] > buf[0]);

        apply_grade_and_effects(&mut buf, 2, 2, &ColorGrade::default(), &Effects { fade_in: 2.0, ..Default::default() }, 0.0, 5.0);
        assert_eq!(&buf[0..3], &[0, 0, 0]);
    }

    #[test]
    fn composite_text_draws_non_zero_pixels() {
        let mut canvas = vec![0u8; 320 * 180 * 4];
        for p in canvas.chunks_exact_mut(4) {
            p[3] = 255;
        }
        let overlay = TextOverlay { text: "Kaleido".into(), bg_color: None, ..Default::default() };
        composite_text(&mut canvas, 320, 180, &overlay);
        let lit = canvas.chunks_exact(4).filter(|p| p[0] > 30 || p[1] > 30 || p[2] > 30).count();
        assert!(lit > 20, "expected rendered text pixels, found {lit}");
    }
}
