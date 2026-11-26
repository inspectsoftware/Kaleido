//! Reusable GPU text-pill overlay renderer (D3D11 + GDI rasterized on text change),
//! Privacy Shield matcher, and non-intrusive keystroke overlay poller.
use crate::alert::Place;
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, Fxc::D3DCompile, ID3DBlob},
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
            Gdi::{
                BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DEFAULT_CHARSET, DEFAULT_PITCH,
                DeleteDC, DeleteObject, DrawTextW, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FW_SEMIBOLD, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor,
                TRANSPARENT,
            },
        },
        UI::Input::KeyboardAndMouse::GetAsyncKeyState,
    },
    core::{Interface, Result, s, w},
};

const SHADERS: &str = "
struct V { float4 p : SV_Position; float2 t : TEXCOORD0; };
V vs(uint id : SV_VertexID) { V v; v.t = float2(id & 1, id >> 1); v.p = float4(v.t.x * 2 - 1, 1 - v.t.y * 2, 0, 1); return v; }
Texture2D picture; SamplerState how;
float4 ps(V v) : SV_Target { return picture.Sample(how, v.t); }
";

/// Returns true if `program` matches any entry in `privacy_apps` (case-insensitive, `.exe` stripped).
pub fn is_private_app(privacy_apps: &[String], program: &str) -> bool {
    let cur = program.trim().trim_end_matches(".exe").to_lowercase();
    if cur.is_empty() {
        return false;
    }
    privacy_apps.iter().any(|entry| {
        let e = entry.trim().trim_end_matches(".exe").to_lowercase();
        !e.is_empty() && (cur == e || cur.starts_with(&e))
    })
}

/// Polls currently pressed keys and mouse buttons without installing a keyboard hook.
/// Returns a readable combo string (e.g. `"Ctrl + C"`, `"W + A + LMB"`), holding
/// the last non-empty combo briefly so quick taps stay readable on video.
pub struct KeystrokeTracker {
    last: String,
    since: Instant,
}

impl Default for KeystrokeTracker {
    fn default() -> Self {
        Self { last: String::new(), since: Instant::now() - Duration::from_secs(10) }
    }
}

impl KeystrokeTracker {
    pub fn clear(&mut self) {
        self.last.clear();
    }

    pub fn poll(&mut self) -> Option<&str> {
        let keys = pressed_key_names();
        let combo = format_key_combo(&keys);
        if !combo.is_empty() {
            self.last = combo;
            self.since = Instant::now();
        }
        (!self.last.is_empty() && self.since.elapsed() <= Duration::from_millis(650)).then_some(self.last.as_str())
    }
}

/// Formats active key labels in a consistent order (modifiers, letters/keys, mouse buttons).
pub fn format_key_combo(keys: &[&str]) -> String {
    keys.join(" + ")
}

fn pressed_key_names() -> Vec<&'static str> {
    const CHECK: &[(i32, &str)] = &[
        (0x11, "Ctrl"),
        (0x12, "Alt"),
        (0x10, "Shift"),
        (0x5B, "Win"),
        (0x20, "Space"),
        (0x0D, "Enter"),
        (0x1B, "Esc"),
        (0x09, "Tab"),
        (0x08, "Bksp"),
        (0x25, "Left"),
        (0x26, "Up"),
        (0x27, "Right"),
        (0x28, "Down"),
        (0x41, "A"), (0x42, "B"), (0x43, "C"), (0x44, "D"), (0x45, "E"), (0x46, "F"),
        (0x47, "G"), (0x48, "H"), (0x49, "I"), (0x4A, "J"), (0x4B, "K"), (0x4C, "L"),
        (0x4D, "M"), (0x4E, "N"), (0x4F, "O"), (0x50, "P"), (0x51, "Q"), (0x52, "R"),
        (0x53, "S"), (0x54, "T"), (0x55, "U"), (0x56, "V"), (0x57, "W"), (0x58, "X"),
        (0x59, "Y"), (0x5A, "Z"),
        (0x30, "0"), (0x31, "1"), (0x32, "2"), (0x33, "3"), (0x34, "4"),
        (0x35, "5"), (0x36, "6"), (0x37, "7"), (0x38, "8"), (0x39, "9"),
        (0x70, "F1"), (0x71, "F2"), (0x72, "F3"), (0x73, "F4"), (0x74, "F5"), (0x75, "F6"),
        (0x76, "F7"), (0x77, "F8"), (0x78, "F9"), (0x79, "F10"), (0x7A, "F11"), (0x7B, "F12"),
        (0x01, "LMB"),
        (0x02, "RMB"),
        (0x04, "MMB"),
    ];
    let mut out = Vec::new();
    for &(vk, name) in CHECK {
        if unsafe { GetAsyncKeyState(vk) } < 0 {
            out.push(name);
            if out.len() >= 6 {
                break;
            }
        }
    }
    out
}

/// Renders a rounded dark pill with white Segoe UI text to premultiplied BGRA pixels.
fn rasterize_pill(text: &str, font_px: i32) -> Option<(u32, u32, Vec<u8>)> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return None;
    }
    unsafe {
        let dc = CreateCompatibleDC(None);
        let font = CreateFontW(-font_px, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH.0 as u32, w!("Segoe UI"));
        let old_font = SelectObject(dc, font.into());
        let mut rc = RECT::default();
        let mut copy = wide.clone();
        DrawTextW(dc, &mut copy, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        let pad_x = (font_px / 2).max(12);
        let pad_y = (font_px / 3).max(8);
        let w = (rc.right - rc.left + pad_x * 2).clamp(32, 1280);
        let h = (rc.bottom - rc.top + pad_y * 2).clamp(24, 240);

        let header = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(dc), &header, DIB_RGB_COLORS, &mut bits, None, 0).ok().filter(|_| !bits.is_null());
        let out = dib.map(|dib| {
            let old_bmp = SelectObject(dc, dib.into());
            let total = (w * h * 4) as usize;
            let raw = std::slice::from_raw_parts_mut(bits as *mut u8, total);
            raw.fill(0);
            let _ = SetBkMode(dc, TRANSPARENT);
            let _ = SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
            let mut draw_rc = RECT { left: pad_x, top: 0, right: w - pad_x, bottom: h };
            let mut txt = wide;
            DrawTextW(dc, &mut txt, &mut draw_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);

            // Composite white antialiased text glyph coverage over a rounded dark pill (premultiplied BGRA).
            let r = (h as f32 * 0.34).min(12.0);
            let mut bgra = vec![0u8; total];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let dx = if (x as f32 + 0.5) < r {
                        r - (x as f32 + 0.5)
                    } else if (x as f32 + 0.5) > w as f32 - r {
                        (x as f32 + 0.5) - (w as f32 - r)
                    } else {
                        0.0
                    };
                    let dy = if (y as f32 + 0.5) < r {
                        r - (y as f32 + 0.5)
                    } else if (y as f32 + 0.5) > h as f32 - r {
                        (y as f32 + 0.5) - (h as f32 - r)
                    } else {
                        0.0
                    };
                    let dist = (dx * dx + dy * dy).sqrt() - r;
                    let pill_a = (0.5 - dist).clamp(0.0, 1.0);
                    let idx = (y * w as usize + x) * 4;
                    if pill_a <= 0.001 {
                        continue;
                    }
                    // GDI drew white text on black, so the max RGB channel gives glyph coverage.
                    let glyph = raw[idx].max(raw[idx + 1]).max(raw[idx + 2]) as f32 / 255.0;
                    let border = if dist > -1.4 { 0.22 } else { 0.0 };
                    let bg_alpha = (0.78 * pill_a).clamp(0.0, 1.0);
                    let out_a = (bg_alpha + glyph * pill_a * (1.0 - bg_alpha)).clamp(0.0, 1.0);
                    let base = 18.0 + border * 180.0;
                    let c = ((base * bg_alpha * (1.0 - glyph) + 245.0 * glyph * pill_a).clamp(0.0, 255.0)) as u8;
                    bgra[idx] = c;
                    bgra[idx + 1] = c;
                    bgra[idx + 2] = c;
                    bgra[idx + 3] = (out_a * 255.0) as u8;
                }
            }
            let _ = SelectObject(dc, old_bmp);
            let _ = DeleteObject(dib.into());
            (w as u32, h as u32, bgra)
        });
        let _ = SelectObject(dc, old_font);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        out
    }
}

/// GPU drawer for cached text-pill overlays (keystrokes, privacy badge, custom watermark/text).
pub struct BannerDrawer {
    device: ID3D11Device,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    how: ID3D11SamplerState,
    flat: ID3D11RasterizerState,
    over: ID3D11BlendState,
    target: Option<(usize, ID3D11RenderTargetView)>,
    cached: Option<(String, i32, u32, u32, ID3D11ShaderResourceView)>,
}

unsafe fn compile(entry: windows::core::PCSTR, target: windows::core::PCSTR) -> Result<ID3DBlob> {
    unsafe {
        let mut blob = None;
        D3DCompile(SHADERS.as_ptr() as _, SHADERS.len(), None, None, None, entry, target, 0, 0, &mut blob, None)?;
        Ok(blob.unwrap())
    }
}

impl BannerDrawer {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let (vs, ps) = (compile(s!("vs"), s!("vs_4_0"))?, compile(s!("ps"), s!("ps_4_0"))?);
            let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
            let (mut vertex, mut pixel, mut how, mut flat, mut over) = (None, None, None, None, None);
            device.CreateVertexShader(bytes(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(bytes(&ps), None, Some(&mut pixel))?;
            let sampler = D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: D3D11_TEXTURE_ADDRESS_CLAMP, AddressV: D3D11_TEXTURE_ADDRESS_CLAMP, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, MaxLOD: f32::MAX, ..Default::default() };
            device.CreateSamplerState(&sampler, Some(&mut how))?;
            device.CreateRasterizerState(&D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() }, Some(&mut flat))?;
            let mut blend = D3D11_BLEND_DESC::default();
            blend.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_MAX,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            device.CreateBlendState(&blend, Some(&mut over))?;
            Ok(Self { device: device.clone(), vertex: vertex.unwrap(), pixel: pixel.unwrap(), how: how.unwrap(), flat: flat.unwrap(), over: over.unwrap(), target: None, cached: None })
        }
    }

    pub fn let_go(&mut self) {
        self.target = None;
    }

    pub fn draw(&mut self, context: &ID3D11DeviceContext, frame: &ID3D11Texture2D, size: (u32, u32), text: &str, place: Place) {
        let text = text.trim();
        if text.is_empty() || size.0 < 64 || size.1 < 64 {
            return;
        }
        let font_px = ((size.1 as f32 * 0.026).round() as i32).clamp(18, 56);
        let stale = self.cached.as_ref().is_none_or(|(s, fp, ..)| s != text || *fp != font_px);
        if stale {
            let Some((w, h, bgra)) = rasterize_pill(text, font_px) else { return };
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let data = D3D11_SUBRESOURCE_DATA { pSysMem: bgra.as_ptr() as _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
            let (mut tex, mut srv) = (None, None);
            unsafe {
                if self.device.CreateTexture2D(&desc, Some(&data), Some(&mut tex)).is_err() {
                    return;
                }
                if self.device.CreateShaderResourceView(&tex.unwrap(), None, Some(&mut srv)).is_err() {
                    return;
                }
            }
            self.cached = Some((text.to_owned(), font_px, w, h, srv.unwrap()));
        }
        let Some((_, _, w, h, srv)) = &self.cached else { return };
        let (w, h) = (*w as f32, *h as f32);
        let gap = (size.1 as f32 * 0.035).max(16.0);
        let (x, y) = match place {
            Place::TopLeft => (gap, gap),
            Place::TopRight => ((size.0 as f32 - w - gap).max(gap), gap),
            Place::BottomLeft => (gap, (size.1 as f32 - h - gap).max(gap)),
            Place::BottomRight => ((size.0 as f32 - w - gap).max(gap), (size.1 as f32 - h - gap).max(gap)),
            Place::Middle => (((size.0 as f32 - w) * 0.5).max(0.0), ((size.1 as f32 - h) * 0.5).max(0.0)),
        };
        unsafe {
            if self.target.as_ref().map(|(raw, _)| *raw) != Some(frame.as_raw() as usize) {
                let mut view = None;
                if self.device.CreateRenderTargetView(frame, None, Some(&mut view)).is_err() {
                    return;
                }
                self.target = view.map(|v| (frame.as_raw() as usize, v));
            }
            let Some((_, target)) = &self.target else { return };
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetSamplers(0, Some(&[Some(self.how.clone())]));
            context.RSSetState(&self.flat);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: x, TopLeftY: y, Width: w.min(size.0 as f32), Height: h.min(size.1 as f32), MinDepth: 0.0, MaxDepth: 1.0 }]));
            context.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            context.OMSetBlendState(&self.over, None, u32::MAX);
            context.Draw(4, 0);
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_shield_matches_listed_apps_case_insensitively() {
        let apps = vec!["1password".into(), "Bitwarden.exe".into(), "signal".into()];
        assert!(is_private_app(&apps, "1Password"));
        assert!(is_private_app(&apps, "bitwarden.exe"));
        assert!(is_private_app(&apps, "Signal"));
        assert!(!is_private_app(&apps, "cs2"));
        assert!(!is_private_app(&apps, ""));
        assert!(!is_private_app(&[], "1password"));
    }

    #[test]
    fn key_combo_formats_cleanly() {
        assert_eq!(format_key_combo(&[]), "");
        assert_eq!(format_key_combo(&["Ctrl", "Shift", "S"]), "Ctrl + Shift + S");
        assert_eq!(format_key_combo(&["W", "Space", "LMB"]), "W + Space + LMB");
    }
}
