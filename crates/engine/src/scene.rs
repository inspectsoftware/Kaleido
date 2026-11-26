//! Multi-layer GPU scene compositor and transitions (Cut, Fade, Slide, Wipe).
//!
//! Renders ordered layers (Main capture, solid Color, Image, Text, Web/Browser
//! overlay) directly onto the GPU capture frame, and smoothly transitions from
//! a snapshotted outgoing scene texture to the incoming scene when switching.
use crate::{browser::WebSource, desktop::read_picture_bgra};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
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
    },
    core::{Interface, Result, s, w},
};

/// Kind of visual source held by one scene layer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LayerKind {
    /// The primary capture source (display, window, region, or camera).
    MainCapture,
    /// Solid RGBA color background or tint (`[r, g, b, a]`).
    Color([u8; 4]),
    /// Static image file (PNG, JPEG, BMP) loaded once and cached on the GPU.
    Image(PathBuf),
    /// Styled text banner rendered on the GPU.
    Text(String),
    /// Headless Browser / Web overlay refreshed on a background thread.
    Web { url: String, refresh_secs: u32 },
}

/// One positioned, z-ordered layer inside a [`Scene`].
#[derive(Clone, PartialEq, Debug)]
pub struct SceneLayer {
    pub name: String,
    pub visible: bool,
    /// Normalized position and size `[x, y, width, height]` in `0.0..=1.0`.
    pub rect: [f32; 4],
    /// Layer opacity in `0.0..=1.0`.
    pub opacity: f32,
    pub kind: LayerKind,
}

impl SceneLayer {
    pub fn main_capture() -> Self {
        Self { name: "Main capture".into(), visible: true, rect: [0.0, 0.0, 1.0, 1.0], opacity: 1.0, kind: LayerKind::MainCapture }
    }
}

/// A named collection of ordered layers (bottom-to-top).
#[derive(Clone, PartialEq, Debug)]
pub struct Scene {
    pub name: String,
    pub layers: Vec<SceneLayer>,
}

impl Scene {
    pub fn default_main() -> Self {
        Self { name: "Main".into(), layers: vec![SceneLayer::main_capture()] }
    }

    /// True when this scene is just a single opaque full-frame `MainCapture` layer,
    /// allowing the GPU compositor to skip all extra passes with zero overhead.
    pub fn is_passthrough(&self) -> bool {
        let mut vis = self.layers.iter().filter(|l| l.visible && l.opacity > 0.001);
        match (vis.next(), vis.next()) {
            (Some(only), None) => {
                only.kind == LayerKind::MainCapture
                    && (only.opacity - 1.0).abs() < 0.001
                    && (only.rect[0]).abs() < 0.001
                    && (only.rect[1]).abs() < 0.001
                    && (only.rect[2] - 1.0).abs() < 0.001
                    && (only.rect[3] - 1.0).abs() < 0.001
            }
            _ => false,
        }
    }
}

/// Visual transition effect played when switching between scenes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TransitionKind {
    Cut,
    #[default]
    Fade,
    SlideLeft,
    Wipe,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration: Duration,
}

impl Default for Transition {
    fn default() -> Self {
        Self { kind: TransitionKind::Fade, duration: Duration::from_millis(350) }
    }
}

/// Computes eased transition progress `0.0..=1.0` (`None` once complete).
pub fn transition_progress(transition: Transition, elapsed: Duration) -> Option<f32> {
    if transition.kind == TransitionKind::Cut || transition.duration.is_zero() {
        return None;
    }
    let raw = (elapsed.as_secs_f32() / transition.duration.as_secs_f32()).clamp(0.0, 1.0);
    if raw >= 1.0 {
        return None;
    }
    // Smoothstep easing for clean motion.
    Some(raw * raw * (3.0 - 2.0 * raw))
}

const SCENE_HLSL: &str = "
cbuffer Params : register(b0) {
    float4 color_or_params;
};
struct V { float4 p : SV_Position; float2 t : TEXCOORD0; };
V vs(uint id : SV_VertexID) {
    V v;
    v.t = float2(id & 1, id >> 1);
    v.p = float4(v.t.x * 2 - 1, 1 - v.t.y * 2, 0, 1);
    return v;
}
Texture2D tex0 : register(t0);
Texture2D tex1 : register(t1);
SamplerState lin : register(s0);

float4 ps_blit(V v) : SV_Target {
    float4 c = tex0.Sample(lin, v.t);
    return c * color_or_params.x;
}
float4 ps_color(V v) : SV_Target {
    float a = color_or_params.a;
    return float4(color_or_params.rgb * a, a);
}
float4 ps_transition(V v) : SV_Target {
    float t = color_or_params.x;
    int mode = (int)(color_or_params.y + 0.5);
    if (mode == 1) {
        // Fade
        float4 a = tex0.Sample(lin, v.t);
        float4 b = tex1.Sample(lin, v.t);
        return lerp(a, b, t);
    } else if (mode == 2) {
        // SlideLeft: outgoing slides left, incoming enters from right
        if (v.t.x < (1.0 - t)) {
            return tex0.Sample(lin, float2(v.t.x + t, v.t.y));
        } else {
            return tex1.Sample(lin, float2(v.t.x - (1.0 - t), v.t.y));
        }
    } else {
        // Wipe with 2% feathered edge
        float edge = smoothstep(t - 0.02, t + 0.02, v.t.x);
        float4 a = tex0.Sample(lin, v.t);
        float4 b = tex1.Sample(lin, v.t);
        return lerp(b, a, edge);
    }
}
";

#[repr(C)]
struct Params {
    v: [f32; 4],
}

unsafe fn compile_shader(entry: windows::core::PCSTR, target: windows::core::PCSTR) -> Result<ID3DBlob> {
    unsafe {
        let mut blob = None;
        D3DCompile(SCENE_HLSL.as_ptr() as _, SCENE_HLSL.len(), None, None, None, entry, target, 0, 0, &mut blob, None)?;
        Ok(blob.unwrap())
    }
}

pub struct SceneCompositor {
    device: ID3D11Device,
    vs: ID3D11VertexShader,
    ps_blit: ID3D11PixelShader,
    ps_color: ID3D11PixelShader,
    ps_transition: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    blend_over: ID3D11BlendState,
    cbuf: ID3D11Buffer,
    // Internal scratch surfaces matching frame size.
    size: (u32, u32),
    main_copy: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    prev_snap: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    curr_snap: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    frame_rtv: Option<(usize, ID3D11RenderTargetView)>,
    // Cached layer resources.
    images: HashMap<PathBuf, Option<ID3D11ShaderResourceView>>,
    texts: HashMap<String, Option<ID3D11ShaderResourceView>>,
    webs: HashMap<(String, u32), (WebSource, u64, Option<ID3D11ShaderResourceView>)>,
    // Active transition state.
    transition: Option<(Transition, Instant)>,
}

impl SceneCompositor {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let (vs_b, blit_b, col_b, tr_b) = (
                compile_shader(s!("vs"), s!("vs_4_0"))?,
                compile_shader(s!("ps_blit"), s!("ps_4_0"))?,
                compile_shader(s!("ps_color"), s!("ps_4_0"))?,
                compile_shader(s!("ps_transition"), s!("ps_4_0"))?,
            );
            let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
            let (mut vs, mut ps_blit, mut ps_color, mut ps_transition) = (None, None, None, None);
            device.CreateVertexShader(bytes(&vs_b), None, Some(&mut vs))?;
            device.CreatePixelShader(bytes(&blit_b), None, Some(&mut ps_blit))?;
            device.CreatePixelShader(bytes(&col_b), None, Some(&mut ps_color))?;
            device.CreatePixelShader(bytes(&tr_b), None, Some(&mut ps_transition))?;

            let (mut sampler, mut raster, mut blend_over, mut cbuf) = (None, None, None, None);
            device.CreateSamplerState(&D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: D3D11_TEXTURE_ADDRESS_CLAMP, AddressV: D3D11_TEXTURE_ADDRESS_CLAMP, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, MaxLOD: f32::MAX, ..Default::default() }, Some(&mut sampler))?;
            device.CreateRasterizerState(&D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() }, Some(&mut raster))?;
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
            device.CreateBlendState(&blend, Some(&mut blend_over))?;
            device.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: size_of::<Params>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() }, None, Some(&mut cbuf))?;

            Ok(Self {
                device: device.clone(),
                vs: vs.unwrap(),
                ps_blit: ps_blit.unwrap(),
                ps_color: ps_color.unwrap(),
                ps_transition: ps_transition.unwrap(),
                sampler: sampler.unwrap(),
                raster: raster.unwrap(),
                blend_over: blend_over.unwrap(),
                cbuf: cbuf.unwrap(),
                size: (0, 0),
                main_copy: None,
                prev_snap: None,
                curr_snap: None,
                frame_rtv: None,
                images: HashMap::new(),
                texts: HashMap::new(),
                webs: HashMap::new(),
                transition: None,
            })
        }
    }

    pub fn let_go(&mut self) {
        self.frame_rtv = None;
        self.main_copy = None;
        self.prev_snap = None;
        self.curr_snap = None;
        self.size = (0, 0);
    }

    fn ensure_scratch(&mut self, size: (u32, u32)) -> bool {
        if self.size == size && self.main_copy.is_some() && self.prev_snap.is_some() && self.curr_snap.is_some() {
            return true;
        }
        let mk = || -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
            unsafe {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                };
                let (mut tex, mut srv) = (None, None);
                self.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
                let tex = tex.unwrap();
                self.device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
                Ok((tex, srv.unwrap()))
            }
        };
        if let (Ok(a), Ok(b), Ok(c)) = (mk(), mk(), mk()) {
            self.main_copy = Some(a);
            self.prev_snap = Some(b);
            self.curr_snap = Some(c);
            self.size = size;
            true
        } else {
            false
        }
    }

    /// Snapshots `current_frame` as the outgoing scene and begins `transition`.
    pub fn start_transition(&mut self, context: &ID3D11DeviceContext, current_frame: &ID3D11Texture2D, size: (u32, u32), transition: Transition) {
        if transition.kind == TransitionKind::Cut || transition.duration.is_zero() {
            self.transition = None;
            return;
        }
        if self.ensure_scratch(size) {
            if let Some((prev_tex, _)) = &self.prev_snap {
                unsafe { context.CopyResource(prev_tex, current_frame) };
                self.transition = Some((transition, Instant::now()));
            }
        }
    }

    /// True if a scene has non-passthrough layers or an active transition is running.
    pub fn needs_compose(&self, scene: Option<&Scene>) -> bool {
        self.transition.is_some() || scene.is_some_and(|s| !s.is_passthrough())
    }

    /// Composites `scene`'s layers onto `frame` and blends any active transition.
    pub fn compose(&mut self, context: &ID3D11DeviceContext, frame: &ID3D11Texture2D, size: (u32, u32), scene: Option<&Scene>) {
        if !self.needs_compose(scene) || size.0 == 0 || size.1 == 0 {
            return;
        }
        if !self.ensure_scratch(size) {
            return;
        }
        unsafe {
            if self.frame_rtv.as_ref().map(|(raw, _)| *raw) != Some(frame.as_raw() as usize) {
                let mut rtv = None;
                if self.device.CreateRenderTargetView(frame, None, Some(&mut rtv)).is_err() {
                    return;
                }
                self.frame_rtv = rtv.map(|v| (frame.as_raw() as usize, v));
            }
        }

        // Compose layers if scene is non-passthrough.
        if let Some(scene) = scene.filter(|s| !s.is_passthrough()) {
            if let Some((main_tex, _)) = &self.main_copy {
                unsafe { context.CopyResource(main_tex, frame) };
            }
            if let Some((_, rtv)) = &self.frame_rtv {
                unsafe {
                    context.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0]);
                }
            }
            for layer in &scene.layers {
                if !layer.visible || layer.opacity <= 0.001 {
                    continue;
                }
                let vx = (layer.rect[0] * size.0 as f32).clamp(0.0, size.0 as f32);
                let vy = (layer.rect[1] * size.1 as f32).clamp(0.0, size.1 as f32);
                let vw = (layer.rect[2] * size.0 as f32).max(1.0);
                let vh = (layer.rect[3] * size.1 as f32).max(1.0);
                let vp = D3D11_VIEWPORT { TopLeftX: vx, TopLeftY: vy, Width: vw, Height: vh, MinDepth: 0.0, MaxDepth: 1.0 };

                match &layer.kind {
                    LayerKind::MainCapture => {
                        if let Some((_, srv)) = &self.main_copy {
                            let srv = srv.clone();
                            self.draw_textured(context, vp, &srv, layer.opacity);
                        }
                    }
                    LayerKind::Color([r, g, b, a]) => {
                        let params = Params { v: [*r as f32 / 255.0, *g as f32 / 255.0, *b as f32 / 255.0, (*a as f32 / 255.0) * layer.opacity] };
                        self.draw_solid(context, vp, &params);
                    }
                    LayerKind::Image(path) => {
                        if !self.images.contains_key(path) {
                            let loaded = read_picture_bgra(path).and_then(|(w, h, mut bgra)| {
                                for px in bgra.chunks_exact_mut(4) {
                                    let a = px[3] as u16;
                                    px[0] = ((px[0] as u16 * a) / 255) as u8;
                                    px[1] = ((px[1] as u16 * a) / 255) as u8;
                                    px[2] = ((px[2] as u16 * a) / 255) as u8;
                                }
                                upload_bgra(&self.device, w, h, &bgra).ok()
                            });
                            self.images.insert(path.clone(), loaded);
                        }
                        if let Some(Some(srv)) = self.images.get(path) {
                            let srv = srv.clone();
                            self.draw_textured(context, vp, &srv, layer.opacity);
                        }
                    }
                    LayerKind::Text(text) => {
                        if !self.texts.contains_key(text) {
                            let loaded = rasterize_scene_text(text).and_then(|(w, h, bgra)| upload_bgra(&self.device, w, h, &bgra).ok());
                            self.texts.insert(text.clone(), loaded);
                        }
                        if let Some(Some(srv)) = self.texts.get(text) {
                            let srv = srv.clone();
                            self.draw_textured(context, vp, &srv, layer.opacity);
                        }
                    }
                    LayerKind::Web { url, refresh_secs } => {
                        let key = (url.clone(), *refresh_secs);
                        if !self.webs.contains_key(&key) {
                            let src = WebSource::start(url, vw.round() as u32, vh.round() as u32, *refresh_secs);
                            self.webs.insert(key.clone(), (src, 0, None));
                        }
                        let mut srv_out = None;
                        if let Some((src, seen_serial, cached)) = self.webs.get_mut(&key) {
                            if let Some(wf) = src.latest() {
                                if wf.serial != *seen_serial {
                                    *seen_serial = wf.serial;
                                    *cached = upload_bgra(&self.device, wf.width, wf.height, &wf.bgra).ok();
                                }
                            }
                            srv_out = cached.clone();
                        }
                        if let Some(srv) = srv_out {
                            self.draw_textured(context, vp, &srv, layer.opacity);
                        }
                    }
                }
            }
        }

        // Apply active GPU transition from prev_snap -> newly composed frame.
        if let Some((tr, since)) = self.transition {
            match transition_progress(tr, since.elapsed()) {
                Some(progress) => {
                    if let (Some((curr_tex, curr_srv)), Some((_, prev_srv)), Some((_, rtv))) = (&self.curr_snap, &self.prev_snap, &self.frame_rtv) {
                        unsafe {
                            context.CopyResource(curr_tex, frame);
                            let mode = match tr.kind {
                                TransitionKind::Cut => 0.0,
                                TransitionKind::Fade => 1.0,
                                TransitionKind::SlideLeft => 2.0,
                                TransitionKind::Wipe => 3.0,
                            };
                            let params = Params { v: [progress, mode, 0.0, 0.0] };
                            context.UpdateSubresource(&self.cbuf, 0, None, &params as *const Params as _, 0, 0);
                            context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
                            context.OMSetBlendState(None, None, u32::MAX);
                            context.IASetInputLayout(None);
                            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
                            context.VSSetShader(&self.vs, None);
                            context.PSSetShader(&self.ps_transition, None);
                            context.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
                            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
                            context.PSSetShaderResources(0, Some(&[Some(prev_srv.clone()), Some(curr_srv.clone())]));
                            context.RSSetState(&self.raster);
                            context.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: size.0 as f32, Height: size.1 as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
                            context.Draw(4, 0);
                            context.PSSetShaderResources(0, Some(&[None, None]));
                            context.OMSetRenderTargets(None, None);
                        }
                    }
                }
                None => self.transition = None,
            }
        }
    }

    fn draw_textured(&self, context: &ID3D11DeviceContext, vp: D3D11_VIEWPORT, srv: &ID3D11ShaderResourceView, opacity: f32) {
        let Some((_, rtv)) = &self.frame_rtv else { return };
        unsafe {
            let params = Params { v: [opacity.clamp(0.0, 1.0), 0.0, 0.0, 0.0] };
            context.UpdateSubresource(&self.cbuf, 0, None, &params as *const Params as _, 0, 0);
            context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            context.OMSetBlendState(&self.blend_over, None, u32::MAX);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.vs, None);
            context.PSSetShader(&self.ps_blit, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            context.RSSetState(&self.raster);
            context.RSSetViewports(Some(&[vp]));
            context.Draw(4, 0);
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
    }

    fn draw_solid(&self, context: &ID3D11DeviceContext, vp: D3D11_VIEWPORT, params: &Params) {
        let Some((_, rtv)) = &self.frame_rtv else { return };
        unsafe {
            context.UpdateSubresource(&self.cbuf, 0, None, params as *const Params as _, 0, 0);
            context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            context.OMSetBlendState(&self.blend_over, None, u32::MAX);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.vs, None);
            context.PSSetShader(&self.ps_color, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            context.RSSetState(&self.raster);
            context.RSSetViewports(Some(&[vp]));
            context.Draw(4, 0);
            context.OMSetRenderTargets(None, None);
        }
    }
}

fn upload_bgra(device: &ID3D11Device, width: u32, height: u32, bgra: &[u8]) -> Result<ID3D11ShaderResourceView> {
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
        let (mut tex, mut srv) = (None, None);
        device.CreateTexture2D(&desc, Some(&data), Some(&mut tex))?;
        device.CreateShaderResourceView(&tex.unwrap(), None, Some(&mut srv))?;
        Ok(srv.unwrap())
    }
}

/// Rasterizes a clean white-on-dark-pill text banner for a `LayerKind::Text` layer.
fn rasterize_scene_text(text: &str) -> Option<(u32, u32, Vec<u8>)> {
    let mut wide: Vec<u16> = text.trim().encode_utf16().collect();
    if wide.is_empty() {
        return None;
    }
    unsafe {
        let dc = CreateCompatibleDC(None);
        let font = CreateFontW(-34, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH.0 as u32, w!("Segoe UI"));
        let prev_f = SelectObject(dc, font.into());
        let mut rc = RECT::default();
        let _ = DrawTextW(dc, &mut wide, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        let w = (rc.right - rc.left + 32).clamp(64, 1600) as u32;
        let h = (rc.bottom - rc.top + 20).clamp(36, 240) as u32;

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = SelectObject(dc, prev_f);
            let _ = DeleteObject(font.into());
            let _ = DeleteDC(dc);
            return None;
        };
        let prev_b = SelectObject(dc, dib.into());
        let slice = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        slice.fill(0);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        let mut draw_rc = RECT { left: 16, top: 0, right: w as i32 - 16, bottom: h as i32 };
        let _ = DrawTextW(dc, &mut wide, &mut draw_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        let mut out = vec![0u8; (w * h * 4) as usize];
        for (dst, src) in out.chunks_exact_mut(4).zip(slice.chunks_exact(4)) {
            let luma = src[0].max(src[1]).max(src[2]);
            let bg_a = 185u16;
            let text_a = luma as u16;
            let a = (bg_a + (255 - bg_a) * text_a / 255).min(255) as u8;
            let c = ((14 * bg_a + text_a * 255) / 255).min(255) as u8;
            dst[0] = c;
            dst[1] = c;
            dst[2] = c;
            dst[3] = a;
        }
        let _ = SelectObject(dc, prev_b);
        let _ = SelectObject(dc, prev_f);
        let _ = DeleteObject(dib.into());
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        Some((w, h, out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_scene_is_passthrough_and_extra_layers_disable_it() {
        let mut scene = Scene::default_main();
        assert!(scene.is_passthrough());
        scene.layers.push(SceneLayer { name: "Banner".into(), visible: true, rect: [0.05, 0.85, 0.4, 0.1], opacity: 0.9, kind: LayerKind::Text("Live Now".into()) });
        assert!(!scene.is_passthrough());
        scene.layers[1].visible = false;
        assert!(scene.is_passthrough(), "hidden layers keep passthrough fast-path");
    }

    #[test]
    fn transition_progress_handles_cut_and_eased_ramps() {
        let cut = Transition { kind: TransitionKind::Cut, duration: Duration::from_millis(350) };
        assert_eq!(transition_progress(cut, Duration::from_millis(50)), None);

        let fade = Transition { kind: TransitionKind::Fade, duration: Duration::from_millis(400) };
        let p0 = transition_progress(fade, Duration::ZERO).unwrap();
        let p_mid = transition_progress(fade, Duration::from_millis(200)).unwrap();
        assert!((p0 - 0.0).abs() < 1e-4);
        assert!((p_mid - 0.5).abs() < 1e-4);
        assert_eq!(transition_progress(fade, Duration::from_millis(400)), None);
    }
}
