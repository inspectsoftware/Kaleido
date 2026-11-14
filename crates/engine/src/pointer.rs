//! Draws the mouse pointer, and the ring round a click, onto a frame on the GPU.
//!
//! The pointer's picture is taken from Windows once per shape (two small GDI
//! drawings, on black and on white, from which colour, transparency and the
//! "invert what is underneath" pixels of an I-beam are worked out). After that a
//! frame costs two tiny draw calls. Drawing the pointer through GDI onto the
//! frame itself cost about 2 ms a frame, which is half of a frame at 240 fps.
use std::f32::consts::SQRT_2;
use windows::{
    Win32::{
        Foundation::POINT,
        Graphics::{
            Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, Fxc::D3DCompile, ID3DBlob},
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
            Gdi::{BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetObjectW, SelectObject},
        },
        UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, GetIconInfo, HCURSOR, HICON, ICONINFO},
    },
    core::{Result, s},
};

/// A square covering whatever viewport is set, and the picture that goes on it.
const SHADERS: &str = "
struct V { float4 p : SV_Position; float2 t : TEXCOORD0; };
V vs(uint id : SV_VertexID) { V v; v.t = float2(id & 1, id >> 1); v.p = float4(v.t.x * 2 - 1, 1 - v.t.y * 2, 0, 1); return v; }
Texture2D picture; SamplerState how;
float4 ps(V v) : SV_Target { return picture.Sample(how, v.t); }
";

/// One pointer shape, ready to draw.
struct Shape {
    of: HCURSOR,
    size: (u32, u32),
    /// The point of the picture that sits on the pointer's position.
    hotspot: POINT,
    /// Colour laid over the frame, and where the shape inverts what is under it.
    over: ID3D11ShaderResourceView,
    inverts: Option<ID3D11ShaderResourceView>,
}

pub struct Pointer {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    how: ID3D11SamplerState,
    flat: ID3D11RasterizerState,
    /// Lays a picture over the frame by its transparency, and inverts the frame where a picture is white.
    over: ID3D11BlendState,
    invert: ID3D11BlendState,
    shape: Option<Shape>,
    /// The ring for a click with the left button, and with the right.
    rings: [ID3D11ShaderResourceView; 2],
}

/// The side of the ring's picture, and the ring's radius and thickness in it.
const RING: (u32, f32, f32) = (52, 22.0, 4.0);

unsafe fn compiled(entry: windows::core::PCSTR, kind: windows::core::PCSTR) -> Result<ID3DBlob> {
    unsafe {
        let mut code = None;
        D3DCompile(SHADERS.as_ptr() as _, SHADERS.len(), None, None, None, entry, kind, 0, 0, &mut code, None)?;
        Ok(code.unwrap())
    }
}

/// A small texture from BGRA pixels, as something a shader can read.
unsafe fn picture(device: &ID3D11Device, width: u32, height: u32, bgra: &[u8]) -> Result<ID3D11ShaderResourceView> {
    unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: bgra.as_ptr() as _, SysMemPitch: width * 4, SysMemSlicePitch: 0 };
        let (mut texture, mut view) = (None, None);
        device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
        device.CreateShaderResourceView(&texture.unwrap(), None, Some(&mut view))?;
        Ok(view.unwrap())
    }
}

/// A pointer drawn by Windows on one flat colour: BGRA pixels, top row first.
unsafe fn drawn_on(cursor: HCURSOR, width: i32, height: i32, background: u32) -> Option<Vec<u8>> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let header = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let canvas = CreateDIBSection(Some(dc), &header, DIB_RGB_COLORS, &mut bits, None, 0).ok().filter(|_| !bits.is_null());
        let drawn = canvas.map(|canvas| {
            let old = SelectObject(dc, canvas.into());
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (width * height) as usize);
            pixels.fill(background);
            let _ = DrawIconEx(dc, 0, 0, HICON(cursor.0), width, height, 0, None, DI_NORMAL);
            let copy = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize).to_vec();
            SelectObject(dc, old);
            let _ = DeleteObject(canvas.into());
            copy
        });
        let _ = DeleteDC(dc);
        drawn
    }
}

/// From a pointer drawn on black and on white: the picture to lay over a frame
/// (colour already multiplied by its opacity, then the opacity), and the pixels
/// that invert what is under them, if there are any. A pixel that comes out
/// darker on white than on black can only be an inverting one.
pub(crate) fn layers(on_black: &[u8], on_white: &[u8]) -> (Vec<u8>, Option<Vec<u8>>) {
    let (mut over, mut inverts, mut any) = (Vec::with_capacity(on_black.len()), Vec::with_capacity(on_black.len()), false);
    for (black, white) in on_black.chunks_exact(4).zip(on_white.chunks_exact(4)) {
        if (0..3).any(|c| white[c] as i32 + 40 < black[c] as i32) {
            over.extend_from_slice(&[0; 4]);
            inverts.extend_from_slice(&[255; 4]);
            any = true;
        } else {
            // What the white background adds is what shows through.
            let through = (0..3).map(|c| white[c].saturating_sub(black[c])).max().unwrap_or(0);
            over.extend_from_slice(&[black[0], black[1], black[2], 255 - through]);
            inverts.extend_from_slice(&[0; 4]);
        }
    }
    (over, any.then_some(inverts))
}

impl Pointer {
    /// Fails where Windows' shader compiler is missing; the caller then draws
    /// the pointer the slow way.
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let (vs, ps) = (compiled(s!("vs"), s!("vs_4_0"))?, compiled(s!("ps"), s!("ps_4_0"))?);
            let code = |blob: &ID3DBlob| std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize());
            let (mut vertex, mut pixel, mut how, mut flat) = (None, None, None, None);
            device.CreateVertexShader(code(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(code(&ps), None, Some(&mut pixel))?;
            let sampler = D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_POINT, AddressU: D3D11_TEXTURE_ADDRESS_CLAMP, AddressV: D3D11_TEXTURE_ADDRESS_CLAMP, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, MaxLOD: f32::MAX, ..Default::default() };
            device.CreateSamplerState(&sampler, Some(&mut how))?;
            device.CreateRasterizerState(&D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() }, Some(&mut flat))?;
            let blend = |source: D3D11_BLEND| {
                let mut desc = D3D11_BLEND_DESC::default();
                desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: true.into(),
                    SrcBlend: source,
                    DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: D3D11_BLEND_ONE,
                    BlendOpAlpha: D3D11_BLEND_OP_MAX,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                };
                let mut state = None;
                device.CreateBlendState(&desc, Some(&mut state)).map(|()| state.unwrap())
            };
            // A ring: opaque where the distance from the middle is the radius, give or take.
            let (side, radius, thick) = RING;
            let ring = |colour: [u8; 4]| {
                let middle = (side as f32 - 1.0) / 2.0;
                let pixels: Vec<u8> = (0..side * side).flat_map(|i| if (((i % side) as f32 - middle).hypot((i / side) as f32 - middle) - radius).abs() <= thick / 2.0 { colour } else { [0; 4] }).collect();
                picture(device, side, side, &pixels)
            };
            // Blue, green, red: yellow for the left button, red for the right.
            let rings = [ring([0, 220, 255, 255])?, ring([12, 58, 237, 255])?];
            Ok(Self { vertex: vertex.unwrap(), pixel: pixel.unwrap(), how: how.unwrap(), flat: flat.unwrap(), over: blend(D3D11_BLEND_ONE)?, invert: blend(D3D11_BLEND_INV_DEST_COLOR)?, shape: None, rings })
        }
    }

    /// Reads a pointer shape from Windows, unless it is the one already held.
    unsafe fn learn(&mut self, device: &ID3D11Device, cursor: HCURSOR) {
        unsafe {
            if self.shape.as_ref().is_some_and(|shape| shape.of == cursor) {
                return;
            }
            self.shape = (|| {
                let mut info = ICONINFO::default();
                GetIconInfo(HICON(cursor.0), &mut info).ok()?;
                // A pointer without colour keeps its two masks in one bitmap, one above the other.
                let plain = info.hbmColor.is_invalid();
                let mut bitmap = BITMAP::default();
                GetObjectW(if plain { info.hbmMask } else { info.hbmColor }.into(), size_of::<BITMAP>() as i32, Some(&mut bitmap as *mut _ as _));
                let _ = (DeleteObject(info.hbmMask.into()), DeleteObject(info.hbmColor.into()));
                let (width, height) = (bitmap.bmWidth, if plain { bitmap.bmHeight / 2 } else { bitmap.bmHeight });
                if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
                    return None;
                }
                let (over, inverts) = layers(&drawn_on(cursor, width, height, 0)?, &drawn_on(cursor, width, height, 0x00FF_FFFF)?);
                let (width, height) = (width as u32, height as u32);
                let inverts = inverts.and_then(|inverts| picture(device, width, height, &inverts).ok());
                Some(Shape { of: cursor, size: (width, height), hotspot: POINT { x: info.xHotspot as i32, y: info.yHotspot as i32 }, over: picture(device, width, height, &over).ok()?, inverts })
            })();
        }
    }

    /// Draws onto `frame`: the pointer `cursor` at `at` (its position in the
    /// frame), if one is given, and a ring round `at` for a click (`true` for
    /// the right button).
    pub fn draw(&mut self, device: &ID3D11Device, context: &ID3D11DeviceContext, frame: &ID3D11RenderTargetView, cursor: Option<HCURSOR>, at: POINT, ring: Option<bool>) {
        unsafe {
            if let Some(cursor) = cursor {
                self.learn(device, cursor);
            }
            context.OMSetRenderTargets(Some(&[Some(frame.clone())]), None);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetSamplers(0, Some(&[Some(self.how.clone())]));
            context.RSSetState(&self.flat);
            let square = |picture: &ID3D11ShaderResourceView, blend: &ID3D11BlendState, x: i32, y: i32, size: (u32, u32)| {
                context.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: x as f32, TopLeftY: y as f32, Width: size.0 as f32, Height: size.1 as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
                context.PSSetShaderResources(0, Some(&[Some(picture.clone())]));
                context.OMSetBlendState(blend, None, u32::MAX);
                context.Draw(4, 0);
            };
            if let Some(right) = ring {
                let half = (RING.0 / 2) as i32;
                square(&self.rings[right as usize], &self.over, at.x - half, at.y - half, (RING.0, RING.0));
            }
            if let (Some(_), Some(shape)) = (cursor, &self.shape) {
                let (x, y) = (at.x - shape.hotspot.x, at.y - shape.hotspot.y);
                square(&shape.over, &self.over, x, y, shape.size);
                if let Some(inverts) = &shape.inverts {
                    square(inverts, &self.invert, x, y, shape.size);
                }
            }
            // Let go of the frame, so that it can be read from again.
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
    }
}

// Kept honest: a ring this thick must fit its picture.
const _: () = assert!(RING.1 * 2.0 + RING.2 + SQRT_2 < RING.0 as f32);

#[cfg(test)]
mod tests {
    #[test]
    fn colour_opacity_and_inverting_pixels_are_told_apart() {
        // Four pixels drawn on black, then on white: a solid red one, a
        // see-through one, a half-see-through green one, and an inverting one
        // (white on black, black on white).
        let on_black = [[0, 0, 255, 0], [0, 0, 0, 0], [0, 128, 0, 0], [255, 255, 255, 0]].concat();
        let on_white = [[0, 0, 255, 0], [255, 255, 255, 0], [127, 255, 127, 0], [0, 0, 0, 0]].concat();
        let (over, inverts) = super::layers(&on_black, &on_white);
        assert_eq!(over.chunks_exact(4).collect::<Vec<_>>(), [[0, 0, 255, 255], [0, 0, 0, 0], [0, 128, 0, 128], [0, 0, 0, 0]]);
        assert_eq!(inverts.unwrap().chunks_exact(4).collect::<Vec<_>>(), [[0; 4], [0; 4], [0; 4], [255; 4]]);
        // An ordinary arrow has no inverting pixels at all.
        assert!(super::layers(&on_black[..12], &on_white[..12]).1.is_none());
    }
}
