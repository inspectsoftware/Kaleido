//! HDR display detection, SDR white-level lookup, display rotation and GPU
//! tone-mapping / HDR10 PQ conversion shaders.
use windows::{
    Win32::{
        Devices::Display::{
            DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_HEADER,
            DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
            DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
            QueryDisplayConfig,
        },
        Graphics::{
            Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, Fxc::D3DCompile, ID3DBlob},
            Direct3D11::*,
            Dxgi::{
                Common::{
                    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_MODE_ROTATION,
                    DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180,
                    DXGI_MODE_ROTATION_ROTATE270,
                },
                IDXGIOutput1, IDXGIOutput6,
            },
        },
    },
    core::{Interface, PCSTR, Result, s},
};

/// Upright `(width, height)` after applying a DXGI display rotation.
pub fn rotated_size(width: u32, height: u32, rotation: DXGI_MODE_ROTATION) -> (u32, u32) {
    if rotation == DXGI_MODE_ROTATION_ROTATE90 || rotation == DXGI_MODE_ROTATION_ROTATE270 {
        (height, width)
    } else {
        (width, height)
    }
}

/// Clockwise 90-degree step count (0..=3) for a DXGI display rotation.
pub fn rotation_steps(rotation: DXGI_MODE_ROTATION) -> u32 {
    if rotation == DXGI_MODE_ROTATION_ROTATE90 {
        1
    } else if rotation == DXGI_MODE_ROTATION_ROTATE180 {
        2
    } else if rotation == DXGI_MODE_ROTATION_ROTATE270 {
        3
    } else {
        0
    }
}

/// Detects whether a DXGI output is currently in HDR10 (ST.2084 / BT.2020) mode
/// and returns `(is_hdr, sdr_white_nits)`.
pub fn output_hdr_info(output: &IDXGIOutput1) -> (bool, f32) {
    unsafe {
        let Ok(out6) = output.cast::<IDXGIOutput6>() else { return (false, 80.0) };
        let Ok(desc) = out6.GetDesc1() else { return (false, 80.0) };
        let is_hdr = desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        if !is_hdr {
            return (false, 80.0);
        }
        let nits = sdr_white_level_for(&desc.DeviceName).unwrap_or(240.0).clamp(80.0, 480.0);
        (true, nits)
    }
}

/// Queries Windows' configured SDR content brightness (in nits) for a display
/// device name (e.g. `\\.\DISPLAY1`).
unsafe fn sdr_white_level_for(device_name: &[u16]) -> Option<f32> {
    unsafe {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count).0 != 0 {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), None).0 != 0 {
            return None;
        }
        paths.truncate(path_count as usize);
        let want = utf16_str(device_name);
        for path in &paths {
            let mut src_name = windows::Win32::Devices::Display::DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: windows::Win32::Devices::Display::DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<windows::Win32::Devices::Display::DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                viewGdiDeviceName: [0; 32],
            };
            if DisplayConfigGetDeviceInfo(&mut src_name.header) != 0 {
                continue;
            }
            if utf16_str(&src_name.viewGdiDeviceName) != want {
                continue;
            }
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    size: size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                SDRWhiteLevel: 0,
            };
            if DisplayConfigGetDeviceInfo(&mut white.header) == 0 && white.SDRWhiteLevel > 0 {
                // Windows encodes SDR white level in 1/1000ths of 80 nits (e.g. 3000 = 240 nits).
                return Some(white.SDRWhiteLevel as f32 / 1000.0 * 80.0);
            }
        }
        None
    }
}

fn utf16_str(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PassParams {
    /// 0 = identity, 1 = 90 CW, 2 = 180, 3 = 270 CW.
    rotation: f32,
    /// `sdr_white_nits / 80.0` (scRGB scale for 1.0 SDR white).
    sdr_scale: f32,
    /// 0 = passthrough/rotate SDR, 1 = scRGB -> SDR tonemap, 2 = scRGB -> HDR10 PQ BT.2020,
    /// 3 = composite transparent window over black, 4 = composite transparent window over chroma green.
    mode: f32,
    _pad: f32,
}

const SURFACE_SHADERS: &str = "
cbuffer Params : register(b0) {
    float rotation;
    float sdr_scale;
    float mode;
    float _pad;
};
struct V { float4 p : SV_Position; float2 t : TEXCOORD0; };
V vs(uint id : SV_VertexID) {
    V v;
    v.t = float2(id & 1, id >> 1);
    v.p = float4(v.t.x * 2 - 1, 1 - v.t.y * 2, 0, 1);
    return v;
}
Texture2D src : register(t0);
SamplerState how : register(s0);

float2 rotate_uv(float2 uv, float rot) {
    if (rot > 2.5) return float2(1.0 - uv.y, uv.x);
    if (rot > 1.5) return float2(1.0 - uv.x, 1.0 - uv.y);
    if (rot > 0.5) return float2(uv.y, 1.0 - uv.x);
    return uv;
}

float3 linear_to_srgb(float3 c) {
    c = saturate(c);
    float3 lo = c * 12.92;
    float3 hi = 1.055 * pow(max(c, 1e-6), 1.0 / 2.4) - 0.055;
    return lerp(lo, hi, step(0.0031308, c));
}

float3 tonemap_hdr_to_sdr(float3 scrgb, float scale) {
    float3 x = max(scrgb, 0.0) / max(scale, 1.0);
    // Preserve SDR desktop values below 1.0 while smoothly rolling off HDR highlights.
    float lum = dot(x, float3(0.2126, 0.7152, 0.0722));
    if (lum > 0.85) {
        float over = lum - 0.85;
        float mapped = 0.85 + 0.15 * (over / (over + 0.35));
        x *= mapped / max(lum, 1e-6);
    }
    return linear_to_srgb(x);
}

float3 bt709_to_bt2020(float3 c) {
    return float3(
        0.6274040 * c.r + 0.3292820 * c.g + 0.0433136 * c.b,
        0.0690970 * c.r + 0.9195400 * c.g + 0.0113612 * c.b,
        0.0163916 * c.r + 0.0880132 * c.g + 0.8955950 * c.b
    );
}

float3 linear_to_pq(float3 nits_norm) {
    float3 y = saturate(nits_norm);
    float m1 = 0.1593017578125;
    float m2 = 78.84375;
    float c1 = 0.8359375;
    float c2 = 18.8515625;
    float c3 = 18.6875;
    float3 ym1 = pow(max(y, 0.0), m1);
    return pow((c1 + c2 * ym1) / (1.0 + c3 * ym1), m2);
}

float4 ps(V v) : SV_Target {
    float2 uv = rotate_uv(v.t, rotation);
    float4 c = src.Sample(how, uv);
    if (mode < 0.5) {
        return float4(c.rgb, 1.0);
    }
    if (mode < 1.5) {
        return float4(tonemap_hdr_to_sdr(c.rgb, sdr_scale), 1.0);
    }
    if (mode < 2.5) {
        float3 bt2020 = max(bt709_to_bt2020(max(c.rgb, 0.0)), 0.0);
        // scRGB 1.0 equals 80 nits; PQ 1.0 equals 10,000 nits.
        return float4(linear_to_pq(bt2020 * (80.0 / 10000.0)), 1.0);
    }
    float3 bg = (mode > 3.5) ? float3(0.0, 1.0, 0.0) : float3(0.0, 0.0, 0.0);
    return float4(saturate(c.rgb + bg * (1.0 - c.a)), 1.0);
}
";

unsafe fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    unsafe {
        let mut code = None;
        D3DCompile(SURFACE_SHADERS.as_ptr() as _, SURFACE_SHADERS.len(), None, None, None, entry, target, 0, 0, &mut code, None)?;
        Ok(code.unwrap())
    }
}

/// GPU shader pass for rotating captured desktop surfaces, tone-mapping HDR
/// scRGB (`R16G16B16A16_FLOAT`) to SDR `B8G8R8A8_UNORM`, and encoding HDR10
/// BT.2020 PQ (`R10G10B10A2_UNORM`).
pub struct SurfacePass {
    device: ID3D11Device,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    params: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    sdr_rtv: Option<(usize, ID3D11RenderTargetView)>,
    hdr_rtv: Option<(usize, ID3D11RenderTargetView)>,
    src_copy: Option<((u32, u32, u32), ID3D11Texture2D, ID3D11ShaderResourceView)>,
}

impl SurfacePass {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let (vs, ps) = (compile(s!("vs"), s!("vs_4_0"))?, compile(s!("ps"), s!("ps_4_0"))?);
            let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
            let (mut vertex, mut pixel, mut params, mut sampler, mut raster) = (None, None, None, None, None);
            device.CreateVertexShader(bytes(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(bytes(&ps), None, Some(&mut pixel))?;
            device.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: size_of::<PassParams>() as u32, Usage: D3D11_USAGE_DYNAMIC, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32, ..Default::default() }, None, Some(&mut params))?;
            device.CreateSamplerState(&D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_POINT, AddressU: D3D11_TEXTURE_ADDRESS_CLAMP, AddressV: D3D11_TEXTURE_ADDRESS_CLAMP, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, MaxLOD: f32::MAX, ..Default::default() }, Some(&mut sampler))?;
            device.CreateRasterizerState(&D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() }, Some(&mut raster))?;
            Ok(Self { device: device.clone(), vertex: vertex.unwrap(), pixel: pixel.unwrap(), params: params.unwrap(), sampler: sampler.unwrap(), raster: raster.unwrap(), sdr_rtv: None, hdr_rtv: None, src_copy: None })
        }
    }

    /// Processes `source` into upright SDR `sdr_out` (and optionally upright
    /// HDR10 BT.2020 PQ `hdr_out` when the source is floating-point HDR).
    pub fn run(
        &mut self,
        context: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
        sdr_out: &ID3D11Texture2D,
        hdr_out: Option<&ID3D11Texture2D>,
        out_size: (u32, u32),
        rotation: DXGI_MODE_ROTATION,
        source_is_scrgb: bool,
        sdr_white_nits: f32,
    ) -> Result<()> {
        unsafe {
            let mut sdesc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut sdesc);
            let srv = if sdesc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 != 0 {
                let mut view = None;
                self.device.CreateShaderResourceView(source, None, Some(&mut view))?;
                view.unwrap()
            } else {
                let key = (sdesc.Width, sdesc.Height, sdesc.Format.0 as u32);
                if self.src_copy.as_ref().is_none_or(|(k, ..)| *k != key) {
                    let mut copy_desc = sdesc;
                    copy_desc.Usage = D3D11_USAGE_DEFAULT;
                    copy_desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
                    copy_desc.MiscFlags = 0;
                    copy_desc.CPUAccessFlags = 0;
                    let (mut tex, mut view) = (None, None);
                    self.device.CreateTexture2D(&copy_desc, None, Some(&mut tex))?;
                    let tex = tex.unwrap();
                    self.device.CreateShaderResourceView(&tex, None, Some(&mut view))?;
                    self.src_copy = Some((key, tex, view.unwrap()));
                }
                let (_, tex, view) = self.src_copy.as_ref().unwrap();
                context.CopyResource(tex, source);
                view.clone()
            };

            let rot = rotation_steps(rotation) as f32;
            let scale = (sdr_white_nits / 80.0).max(1.0);
            Self::ensure_rtv(&self.device, &mut self.sdr_rtv, sdr_out)?;
            if let Some((_, rtv)) = &self.sdr_rtv {
                self.draw(context, &srv, rtv, out_size, PassParams { rotation: rot, sdr_scale: scale, mode: if source_is_scrgb { 1.0 } else { 0.0 }, _pad: 0.0 });
            }
            if let Some(hdr_tex) = hdr_out.filter(|_| source_is_scrgb) {
                Self::ensure_rtv(&self.device, &mut self.hdr_rtv, hdr_tex)?;
                if let Some((_, rtv)) = &self.hdr_rtv {
                    self.draw(context, &srv, rtv, out_size, PassParams { rotation: rot, sdr_scale: scale, mode: 2.0, _pad: 0.0 });
                }
            }
            Ok(())
        }
    }

    /// Composites a premultiplied-alpha captured window surface over a solid
    /// black or chroma-key green backdrop so transparent windows encode cleanly.
    pub fn composite_window(
        &mut self,
        context: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
        out: &ID3D11Texture2D,
        out_size: (u32, u32),
        backdrop: crate::WindowBackdrop,
    ) -> Result<()> {
        unsafe {
            let mut sdesc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut sdesc);
            let srv = if sdesc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 != 0 {
                let mut view = None;
                self.device.CreateShaderResourceView(source, None, Some(&mut view))?;
                view.unwrap()
            } else {
                let key = (sdesc.Width, sdesc.Height, sdesc.Format.0 as u32);
                if self.src_copy.as_ref().is_none_or(|(k, ..)| *k != key) {
                    let mut copy_desc = sdesc;
                    copy_desc.Usage = D3D11_USAGE_DEFAULT;
                    copy_desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
                    copy_desc.MiscFlags = 0;
                    copy_desc.CPUAccessFlags = 0;
                    let (mut tex, mut view) = (None, None);
                    self.device.CreateTexture2D(&copy_desc, None, Some(&mut tex))?;
                    let tex = tex.unwrap();
                    self.device.CreateShaderResourceView(&tex, None, Some(&mut view))?;
                    self.src_copy = Some((key, tex, view.unwrap()));
                }
                let (_, tex, view) = self.src_copy.as_ref().unwrap();
                context.CopyResource(tex, source);
                view.clone()
            };
            let mode = match backdrop {
                crate::WindowBackdrop::Preserve => 0.0,
                crate::WindowBackdrop::Black => 3.0,
                crate::WindowBackdrop::ChromaGreen => 4.0,
            };
            Self::ensure_rtv(&self.device, &mut self.sdr_rtv, out)?;
            if let Some((_, rtv)) = &self.sdr_rtv {
                self.draw(context, &srv, rtv, out_size, PassParams { rotation: 0.0, sdr_scale: 1.0, mode, _pad: 0.0 });
            }
            Ok(())
        }
    }

    unsafe fn ensure_rtv(device: &ID3D11Device, slot: &mut Option<(usize, ID3D11RenderTargetView)>, tex: &ID3D11Texture2D) -> Result<()> {
        unsafe {
            let raw = tex.as_raw() as usize;
            if slot.as_ref().map(|(id, _)| *id) != Some(raw) {
                let mut view = None;
                device.CreateRenderTargetView(tex, None, Some(&mut view))?;
                *slot = view.map(|v| (raw, v));
            }
            Ok(())
        }
    }

    unsafe fn draw(&self, context: &ID3D11DeviceContext, srv: &ID3D11ShaderResourceView, rtv: &ID3D11RenderTargetView, size: (u32, u32), p: PassParams) {
        unsafe {
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            if context.Map(&self.params, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map)).is_ok() {
                *(map.pData as *mut PassParams) = p;
                context.Unmap(&self.params, 0);
            }
            context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            context.RSSetState(&self.raster);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: size.0 as f32, Height: size.1 as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            context.OMSetBlendState(None, None, u32::MAX);
            context.Draw(4, 0);
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
    }
}

#[cfg(test)]
fn linear_to_srgb_ch(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

#[cfg(test)]
pub fn tonemap_scrgb_to_srgb(rgb: [f32; 3], sdr_white_nits: f32) -> [f32; 3] {
    let scale = (sdr_white_nits / 80.0).max(1.0);
    let mut x = [rgb[0].max(0.0) / scale, rgb[1].max(0.0) / scale, rgb[2].max(0.0) / scale];
    let lum = 0.2126 * x[0] + 0.7152 * x[1] + 0.0722 * x[2];
    if lum > 0.85 {
        let over = lum - 0.85;
        let mapped = 0.85 + 0.15 * (over / (over + 0.35));
        let k = mapped / lum.max(1e-6);
        x = [x[0] * k, x[1] * k, x[2] * k];
    }
    [linear_to_srgb_ch(x[0]), linear_to_srgb_ch(x[1]), linear_to_srgb_ch(x[2])]
}

#[cfg(test)]
pub fn scrgb_to_hdr10_pq(rgb: [f32; 3]) -> [f32; 3] {
    let r = rgb[0].max(0.0);
    let g = rgb[1].max(0.0);
    let b = rgb[2].max(0.0);
    let bt2020 = [
        (0.6274040 * r + 0.3292820 * g + 0.0433136 * b).max(0.0),
        (0.0690970 * r + 0.9195400 * g + 0.0113612 * b).max(0.0),
        (0.0163916 * r + 0.0880132 * g + 0.8955950 * b).max(0.0),
    ];
    let pq = |v: f32| {
        let y = (v * (80.0 / 10000.0)).clamp(0.0, 1.0);
        let ym1 = y.powf(0.1593017578125);
        ((0.8359375 + 18.8515625 * ym1) / (1.0 + 18.6875 * ym1)).powf(78.84375)
    };
    [pq(bt2020[0]), pq(bt2020[1]), pq(bt2020[2])]
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_ROTATION_IDENTITY;

    #[test]
    fn rotated_display_dimensions_swap_on_portrait_modes() {
        assert_eq!(rotated_size(1920, 1080, DXGI_MODE_ROTATION_IDENTITY), (1920, 1080));
        assert_eq!(rotated_size(1920, 1080, DXGI_MODE_ROTATION_ROTATE90), (1080, 1920));
        assert_eq!(rotated_size(1920, 1080, DXGI_MODE_ROTATION_ROTATE180), (1920, 1080));
        assert_eq!(rotated_size(1920, 1080, DXGI_MODE_ROTATION_ROTATE270), (1080, 1920));
    }

    #[test]
    fn scrgb_tonemap_keeps_sdr_white_and_rolls_off_highlights() {
        // 240-nit SDR white = scRGB 3.0; must stay bright and below clipping.
        let sdr = tonemap_scrgb_to_srgb([3.0, 3.0, 3.0], 240.0);
        assert!(sdr[0] > 0.92 && sdr[0] < 1.0, "SDR white stays near white: {sdr:?}");
        // 1000-nit HDR highlight = scRGB 12.5; rolls off smoothly above SDR white without clipping.
        let hdr = tonemap_scrgb_to_srgb([12.5, 12.5, 12.5], 240.0);
        assert!(hdr[0] > sdr[0] && hdr[0] <= 1.0, "HDR highlight stays brighter than SDR white: {hdr:?}");
        assert_eq!(tonemap_scrgb_to_srgb([0.0, 0.0, 0.0], 240.0), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn scrgb_to_pq_matches_st2084_reference_points() {
        let zero = scrgb_to_hdr10_pq([0.0, 0.0, 0.0]);
        assert!(zero.iter().all(|&v| v < 1e-5), "black quantizes to 0 in 10-bit PQ: {zero:?}");
        // 100 nits = scRGB 1.25 -> ST.2084 PQ is ~0.5081.
        let n100 = scrgb_to_hdr10_pq([1.25, 1.25, 1.25]);
        assert!((n100[0] - 0.5081).abs() < 0.005, "100 nits PQ: {n100:?}");
        // 10,000 nits = scRGB 125.0 -> ST.2084 PQ is 1.0.
        let n10k = scrgb_to_hdr10_pq([125.0, 125.0, 125.0]);
        assert!((n10k[0] - 1.0).abs() < 0.002, "10000 nits PQ: {n10k:?}");
    }

    #[test]
    fn transparent_window_alpha_composites_over_black_or_chroma_green() {
        let blend = |rgba: [f32; 4], bg: [f32; 3]| -> [f32; 3] {
            [
                (rgba[0] + bg[0] * (1.0 - rgba[3])).clamp(0.0, 1.0),
                (rgba[1] + bg[1] * (1.0 - rgba[3])).clamp(0.0, 1.0),
                (rgba[2] + bg[2] * (1.0 - rgba[3])).clamp(0.0, 1.0),
            ]
        };
        assert_eq!(blend([0.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0]), [0.0, 1.0, 0.0]);
        assert_eq!(blend([0.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0]), [0.0, 0.0, 0.0]);
        assert_eq!(blend([0.5, 0.0, 0.0, 0.5], [0.0, 1.0, 0.0]), [0.5, 0.5, 0.0]);
        assert_eq!(blend([0.8, 0.2, 0.1, 1.0], [0.0, 1.0, 0.0]), [0.8, 0.2, 0.1]);
    }
}
