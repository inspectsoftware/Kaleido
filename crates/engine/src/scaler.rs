//! Separable 2-pass D3D11 GPU downscaler supporting Catmull-Rom Bicubic (4-tap)
//! and Lanczos-3 (6-tap) resampling before NV12/P010 conversion.
use crate::ScaleFilter;
use windows::{
    Win32::Graphics::{
        Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, Fxc::D3DCompile, ID3DBlob},
        Direct3D11::*,
        Dxgi::Common::DXGI_FORMAT,
    },
    core::{PCSTR, Result, s},
};

#[repr(C)]
#[derive(Clone, Copy)]
struct ScaleParams {
    texel: [f32; 2],
    /// Source crop in normalized UV (`min_u, min_v, span_u, span_v`).
    uv_rect: [f32; 4],
    /// `(1, 0)` for horizontal pass, `(0, 1)` for vertical pass.
    axis: [f32; 2],
    /// `0` = Bicubic Catmull-Rom (radius 2), `1` = Lanczos-3 (radius 3).
    filter: f32,
    _pad: [f32; 3],
}

const SCALER_SHADERS: &str = "
cbuffer Params : register(b0) {
    float2 texel;
    float4 uv_rect;
    float2 axis;
    float filter_mode;
    float3 _pad;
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

float catmull_rom(float x) {
    x = abs(x);
    if (x < 1.0) return (1.5 * x - 2.5) * x * x + 1.0;
    if (x < 2.0) return ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0;
    return 0.0;
}

float sinc(float x) {
    if (abs(x) < 1e-5) return 1.0;
    float px = 3.14159265 * x;
    return sin(px) / px;
}

float lanczos3(float x) {
    x = abs(x);
    if (x >= 3.0) return 0.0;
    return sinc(x) * sinc(x / 3.0);
}

float4 ps(V v) : SV_Target {
    float2 uv = uv_rect.xy + v.t * uv_rect.zw;
    float2 src_pos = uv / texel - 0.5;
    float2 base = floor(src_pos);
    float f = dot(src_pos - base, axis);
    int radius = (filter_mode > 0.5) ? 3 : 2;
    float4 sum = 0.0;
    float wsum = 0.0;
    [unroll(6)]
    for (int i = -2; i <= 3; i++) {
        if (i < 1 - radius || i > radius) continue;
        float w = (filter_mode > 0.5) ? lanczos3(float(i) - f) : catmull_rom(float(i) - f);
        float2 sample_uv = uv + axis * ((float(i) - f) * texel);
        sample_uv = clamp(sample_uv, uv_rect.xy + texel * 0.5, uv_rect.xy + uv_rect.zw - texel * 0.5);
        sum += src.SampleLevel(how, sample_uv, 0) * w;
        wsum += w;
    }
    return saturate(sum / max(wsum, 1e-5));
}
";

unsafe fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    unsafe {
        let mut blob = None;
        D3DCompile(SCALER_SHADERS.as_ptr() as _, SCALER_SHADERS.len(), None, None, None, entry, target, 0, 0, &mut blob, None)?;
        Ok(blob.unwrap())
    }
}

/// Separable GPU Bicubic / Lanczos-3 resampler producing an output texture of
/// exact `dst_size` ready for 1:1 NV12/P010 conversion.
pub struct GpuScaler {
    filter: ScaleFilter,
    src_size: (u32, u32),
    part: Option<[u32; 4]>,
    dst_size: (u32, u32),
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    params: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    src_copy: ID3D11Texture2D,
    src_srv: ID3D11ShaderResourceView,
    mid_tex: ID3D11Texture2D,
    mid_rtv: ID3D11RenderTargetView,
    mid_srv: ID3D11ShaderResourceView,
    pub output: ID3D11Texture2D,
    out_rtv: ID3D11RenderTargetView,
}

impl GpuScaler {
    pub fn new(device: &ID3D11Device, src_size: (u32, u32), part: Option<[u32; 4]>, dst_size: (u32, u32), format: DXGI_FORMAT, filter: ScaleFilter) -> Result<Self> {
        unsafe {
            let (vs, ps) = (compile(s!("vs"), s!("vs_4_0"))?, compile(s!("ps"), s!("ps_4_0"))?);
            let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
            let (mut vertex, mut pixel, mut params, mut sampler, mut raster) = (None, None, None, None, None);
            device.CreateVertexShader(bytes(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(bytes(&ps), None, Some(&mut pixel))?;
            device.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: size_of::<ScaleParams>() as u32, Usage: D3D11_USAGE_DYNAMIC, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32, ..Default::default() }, None, Some(&mut params))?;
            device.CreateSamplerState(&D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_POINT, AddressU: D3D11_TEXTURE_ADDRESS_CLAMP, AddressV: D3D11_TEXTURE_ADDRESS_CLAMP, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, MaxLOD: f32::MAX, ..Default::default() }, Some(&mut sampler))?;
            device.CreateRasterizerState(&D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() }, Some(&mut raster))?;

            let bind_sr = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
            let src_copy = crate::capture::texture(device, src_size.0, src_size.1, format, D3D11_BIND_SHADER_RESOURCE, 0)?;
            let mut src_srv = None;
            device.CreateShaderResourceView(&src_copy, None, Some(&mut src_srv))?;

            let crop_h = part.map_or(src_size.1, |[.., h]| h).max(2);
            let mid_tex = crate::capture::texture(device, dst_size.0, crop_h, format, bind_sr, 0)?;
            let (mut mid_rtv, mut mid_srv) = (None, None);
            device.CreateRenderTargetView(&mid_tex, None, Some(&mut mid_rtv))?;
            device.CreateShaderResourceView(&mid_tex, None, Some(&mut mid_srv))?;

            let output = crate::capture::texture(device, dst_size.0, dst_size.1, format, bind_sr, 0)?;
            let mut out_rtv = None;
            device.CreateRenderTargetView(&output, None, Some(&mut out_rtv))?;

            Ok(Self {
                filter,
                src_size,
                part,
                dst_size,
                vertex: vertex.unwrap(),
                pixel: pixel.unwrap(),
                params: params.unwrap(),
                sampler: sampler.unwrap(),
                raster: raster.unwrap(),
                src_copy,
                src_srv: src_srv.unwrap(),
                mid_tex,
                mid_rtv: mid_rtv.unwrap(),
                mid_srv: mid_srv.unwrap(),
                output,
                out_rtv: out_rtv.unwrap(),
            })
        }
    }

    /// Runs horizontal + vertical resampling from `source` into `self.output`.
    pub fn run(&self, context: &ID3D11DeviceContext, source: &ID3D11Texture2D) {
        unsafe {
            context.CopyResource(&self.src_copy, source);
            let [l, t, cw, ch] = self.part.unwrap_or([0, 0, self.src_size.0, self.src_size.1]);
            let mode = if self.filter == ScaleFilter::Lanczos { 1.0 } else { 0.0 };
            let h_params = ScaleParams {
                texel: [1.0 / self.src_size.0.max(1) as f32, 1.0 / self.src_size.1.max(1) as f32],
                uv_rect: [
                    l as f32 / self.src_size.0.max(1) as f32,
                    t as f32 / self.src_size.1.max(1) as f32,
                    cw as f32 / self.src_size.0.max(1) as f32,
                    ch as f32 / self.src_size.1.max(1) as f32,
                ],
                axis: [1.0, 0.0],
                filter: mode,
                _pad: [0.0; 3],
            };
            self.pass(context, &self.src_srv, &self.mid_rtv, (self.dst_size.0, ch.max(2)), h_params);

            let v_params = ScaleParams {
                texel: [1.0 / self.dst_size.0.max(1) as f32, 1.0 / ch.max(2) as f32],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                axis: [0.0, 1.0],
                filter: mode,
                _pad: [0.0; 3],
            };
            let _ = &self.mid_tex;
            self.pass(context, &self.mid_srv, &self.out_rtv, self.dst_size, v_params);
        }
    }

    unsafe fn pass(&self, context: &ID3D11DeviceContext, srv: &ID3D11ShaderResourceView, rtv: &ID3D11RenderTargetView, size: (u32, u32), p: ScaleParams) {
        unsafe {
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            if context.Map(&self.params, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map)).is_ok() {
                *(map.pData as *mut ScaleParams) = p;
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

/// Catmull-Rom cubic kernel weight at offset `x`.
#[cfg(test)]
fn catmull_rom(x: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}

/// Lanczos-3 sinc kernel weight at offset `x`.
#[cfg(test)]
fn lanczos3(x: f32) -> f32 {
    let x = x.abs();
    if x >= 3.0 {
        return 0.0;
    }
    let sinc = |t: f32| if t.abs() < 1e-5 { 1.0 } else { let p = std::f32::consts::PI * t; p.sin() / p };
    sinc(x) * sinc(x / 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bicubic_and_lanczos_kernels_are_symmetric_and_preserve_unity() {
        assert!((catmull_rom(0.0) - 1.0).abs() < 1e-6);
        assert!((lanczos3(0.0) - 1.0).abs() < 1e-6);
        for f in [0.0f32, 0.25, 0.5, 0.75] {
            let bicubic_sum: f32 = (-1..=2).map(|i| catmull_rom(i as f32 - f)).sum();
            assert!((bicubic_sum - 1.0).abs() < 1e-5, "bicubic sum at {f}: {bicubic_sum}");
            let lanczos_sum: f32 = (-2..=3).map(|i| lanczos3(i as f32 - f)).sum();
            assert!((lanczos_sum - 1.0).abs() < 0.03, "lanczos3 sum at {f}: {lanczos_sum}");
        }
        assert!((catmull_rom(0.6) - catmull_rom(-0.6)).abs() < 1e-6);
        assert!((lanczos3(1.4) - lanczos3(-1.4)).abs() < 1e-6);
    }
}
