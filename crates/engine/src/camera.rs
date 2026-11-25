//! Video capture devices (webcams and UVC capture cards) via Media Foundation,
//! and an optional GPU picture-in-picture overlay with shape masking and chroma key.
use crate::alert::Place;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{E_HANDLE, E_INVALIDARG},
        Graphics::{
            Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, Fxc::D3DCompile, ID3DBlob},
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
        },
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree},
    },
    core::{Error, Interface, PCSTR, PWSTR, Result, s},
};

/// A connected camera or UVC capture card.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CameraInfo {
    pub index: usize,
    pub name: String,
    pub link: String,
}

/// Shape of the webcam picture-in-picture overlay.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PipShape {
    #[default]
    Rounded,
    Rect,
    Circle,
}

/// Settings for the optional GPU webcam overlay drawn over the main capture.
#[derive(Clone, PartialEq, Debug)]
pub struct WebcamPip {
    pub camera: usize,
    pub place: Place,
    /// Height as a fraction of the video height (clamped to 0.10..=0.50).
    pub size: f32,
    pub shape: PipShape,
    pub mirror: bool,
    pub chroma_key: bool,
}

const MARGIN: f32 = 0.035;

/// Lists connected cameras and capture cards without activating them, so webcam
/// indicator LEDs never flash during background refreshes.
pub fn cameras() -> Vec<CameraInfo> {
    crate::reader::media_foundation();
    unsafe { enum_devices().unwrap_or_default().into_iter().enumerate().map(|(index, (_, name, link))| CameraInfo { index, name, link }).collect() }
}

unsafe fn enum_devices() -> Result<Vec<(IMFActivate, String, String)>> {
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.unwrap();
        attrs.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        MFEnumDeviceSources(&attrs, &mut list, &mut count)?;
        let mut found = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            if let Some(activate) = std::ptr::read(list.add(i)) {
                let name = alloc_string(&activate, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME).unwrap_or_else(|| format!("Camera {}", i + 1));
                let link = alloc_string(&activate, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK).unwrap_or_default();
                found.push((activate, name, link));
            }
        }
        CoTaskMemFree(Some(list as _));
        Ok(found)
    }
}

unsafe fn alloc_string(attrs: &IMFActivate, key: &windows::core::GUID) -> Option<String> {
    unsafe {
        let (mut text, mut len) = (PWSTR::null(), 0);
        attrs.GetAllocatedString(key, &mut text, &mut len).ok()?;
        let out = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as _));
        out.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
    }
}

struct SharedFrame {
    serial: u64,
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

struct SourceHandle(IMFMediaSource);
// IMFMediaSource::Shutdown is thread-safe in Media Foundation and unblocks ReadSample.
unsafe impl Send for SourceHandle {}

/// A live BGRA32 feed from a webcam or capture card on a reader thread.
pub struct CameraFeed {
    pub index: usize,
    pub name: String,
    pub width: u32,
    pub height: u32,
    alive: Arc<AtomicBool>,
    latest: Arc<Mutex<SharedFrame>>,
    source: SourceHandle,
    thread: Option<JoinHandle<()>>,
}

impl Drop for CameraFeed {
    fn drop(&mut self) {
        self.alive.store(false, Relaxed);
        unsafe {
            let _ = self.source.0.Shutdown();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Picks the best native mode index from `(width, height, fps)` tuples: favors at
/// least 30 fps, then largest resolution up to 4K, then highest fps up to 60.
fn pick_mode(modes: &[(u32, u32, f32)]) -> Option<usize> {
    modes
        .iter()
        .enumerate()
        .filter(|(_, (w, h, _))| *w >= 160 && *h >= 120)
        .max_by(|(_, a), (_, b)| {
            let score = |&(w, h, fps): &(u32, u32, f32)| {
                let smooth = fps >= 29.0;
                let pixels = (w as u64 * h as u64).min(3840 * 2160);
                let rate = (fps.min(60.0) * 10.0) as u32;
                (smooth, pixels, rate)
            };
            score(a).cmp(&score(b))
        })
        .map(|(i, _)| i)
}

impl CameraFeed {
    pub fn open(index: usize) -> Result<Self> {
        crate::reader::media_foundation();
        unsafe {
            let devices = enum_devices()?;
            let (activate, name, _) = devices.get(index).ok_or_else(|| Error::from(E_HANDLE))?;
            let name = name.clone();
            let source: IMFMediaSource = activate.ActivateObject()?;
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.unwrap();
            let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
            let reader = MFCreateSourceReaderFromMediaSource(&source, Some(&attrs))?;
            let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            let _ = reader.SetStreamSelection(stream, true);

            let mut native_modes = Vec::new();
            let mut native_types = Vec::new();
            for i in 0..128u32 {
                let Ok(mt) = reader.GetNativeMediaType(stream, i) else { break };
                let packed = mt.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
                let (w, h) = ((packed >> 32) as u32, packed as u32);
                let rate = mt.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or((30u64 << 32) | 1);
                let (num, den) = ((rate >> 32) as f32, (rate as u32).max(1) as f32);
                native_modes.push((w, h, num / den));
                native_types.push(mt);
            }
            if let Some(best) = pick_mode(&native_modes) {
                let _ = reader.SetCurrentMediaType(stream, None, &native_types[best]);
            }

            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(stream, None, &wanted)?;

            let current = reader.GetCurrentMediaType(stream)?;
            let packed = current.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or((1280u64 << 32) | 720);
            let (width, height) = (((packed >> 32) as u32).max(2), (packed as u32).max(2));
            let stride = current.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or((width * 4) as i32);

            let alive = Arc::new(AtomicBool::new(true));
            let latest = Arc::new(Mutex::new(SharedFrame { serial: 0, width, height, bgra: vec![0u8; (width * height * 4) as usize] }));
            let (keep, shared) = (alive.clone(), latest.clone());
            let reader_wrap = ReaderHandle(reader);
            let thread = std::thread::Builder::new().name("kaleido-camera".into()).spawn(move || {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let reader = reader_wrap;
                let mut scratch = vec![0u8; (width * height * 4) as usize];
                let mut serial = 0u64;
                while keep.load(Relaxed) {
                    let (mut flags, mut sample) = (0u32, None);
                    if reader.0.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample)).is_err() {
                        if !keep.load(Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        break;
                    }
                    let Some(sample) = sample else { continue };
                    if copy_bgra(&sample, width as usize, height as usize, stride, &mut scratch) {
                        serial += 1;
                        let mut guard = shared.lock().unwrap();
                        std::mem::swap(&mut guard.bgra, &mut scratch);
                        guard.serial = serial;
                        guard.width = width;
                        guard.height = height;
                    }
                }
            }).map_err(|_| Error::from(E_INVALIDARG))?;
            Ok(Self { index, name, width, height, alive, latest, source: SourceHandle(source), thread: Some(thread) })
        }
    }

    /// Calls `f` with the newest BGRA32 frame if its serial exceeds `seen`, returning the new serial.
    pub fn take_if_newer(&self, seen: u64, f: impl FnOnce(u32, u32, &[u8])) -> Option<u64> {
        let guard = self.latest.lock().unwrap();
        if guard.serial > seen && guard.bgra.len() == (guard.width * guard.height * 4) as usize {
            f(guard.width, guard.height, &guard.bgra);
            Some(guard.serial)
        } else {
            None
        }
    }
}

struct ReaderHandle(IMFSourceReader);
unsafe impl Send for ReaderHandle {}

/// Extracts tightly packed top-down BGRA32 rows (with opaque alpha) from an MF sample.
unsafe fn copy_bgra(sample: &IMFSample, width: usize, height: usize, default_stride: i32, out: &mut Vec<u8>) -> bool {
    unsafe {
        let Ok(buffer) = sample.ConvertToContiguousBuffer() else { return false };
        out.resize(width * height * 4, 0);
        let row_bytes = width * 4;
        let copy_rows = |base: *const u8, pitch: isize, out: &mut [u8]| {
            for y in 0..height {
                let src = std::slice::from_raw_parts(base.offset(y as isize * pitch), row_bytes);
                let dst = &mut out[y * row_bytes..(y + 1) * row_bytes];
                dst.copy_from_slice(src);
                for px in dst.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        };
        if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>() {
            let (mut ptr, mut pitch) = (std::ptr::null_mut(), 0);
            if buf2d.Lock2D(&mut ptr, &mut pitch).is_ok() {
                copy_rows(ptr, pitch as isize, out);
                let _ = buf2d.Unlock2D();
                return true;
            }
        }
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
        if buffer.Lock(&mut ptr, None, Some(&mut len)).is_err() {
            return false;
        }
        let pitch = if default_stride != 0 { default_stride as isize } else { row_bytes as isize };
        let abs_pitch = pitch.unsigned_abs();
        let ok = (len as usize) >= abs_pitch * height;
        if ok {
            let start = if pitch < 0 { ptr.add((height - 1) * abs_pitch) } else { ptr };
            copy_rows(start, pitch, out);
        }
        let _ = buffer.Unlock();
        ok
    }
}

/// Where the webcam overlay sits on a `frame`: `(left, top, width, height)` in pixels.
pub fn placed_pip(frame: (u32, u32), cam: (u32, u32), place: Place, size: f32, shape: PipShape) -> (i32, i32, u32, u32) {
    let height = (frame.1 as f32 * size.clamp(0.10, 0.50)).max(32.0);
    let aspect = match shape {
        PipShape::Circle => 1.0,
        PipShape::Rect | PipShape::Rounded => cam.0.max(1) as f32 / cam.1.max(1) as f32,
    };
    let width = height * aspect;
    let shrink = ((frame.0 as f32 * 0.85) / width).min(1.0);
    let (width, height) = (width * shrink, height * shrink);
    let gap = frame.1 as f32 * MARGIN;
    let (right, bottom) = (frame.0 as f32 - width - gap, frame.1 as f32 - height - gap);
    let (x, y) = match place {
        Place::Middle => ((frame.0 as f32 - width) / 2.0, (frame.1 as f32 - height) / 2.0),
        Place::TopLeft => (gap, gap),
        Place::TopRight => (right, gap),
        Place::BottomLeft => (gap, bottom),
        Place::BottomRight => (right, bottom),
    };
    (x.round() as i32, y.round() as i32, (width.round() as u32).max(2), (height.round() as u32).max(2))
}

/// Green-screen chroma-key opacity (0 = transparent green, 1 = opaque foreground)
/// matching the HLSL pixel shader.
#[cfg(test)]
pub fn chroma_alpha(r: f32, g: f32, b: f32) -> f32 {
    let cb = -0.168736 * r - 0.331264 * g + 0.5 * b;
    let cr = 0.5 * r - 0.418688 * g - 0.081312 * b;
    let (key_cb, key_cr) = (-0.331264, -0.418688);
    let dist = ((cb - key_cb).powi(2) + (cr - key_cr).powi(2)).sqrt();
    let green_excess = (g - r.max(b)).max(0.0);
    if green_excess < 0.06 {
        return 1.0;
    }
    smoothstep(0.14, 0.32, dist)
}

#[cfg(test)]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Mask opacity in `[0, 1]` at normalized `[0, 1]` coordinates for a given PiP shape.
#[cfg(test)]
pub fn shape_alpha(u: f32, v: f32, view_aspect: f32, shape: PipShape) -> f32 {
    match shape {
        PipShape::Rect => 1.0,
        PipShape::Circle => {
            let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
            1.0 - smoothstep(0.49, 0.50, d)
        }
        PipShape::Rounded => {
            let p = ((u - 0.5).abs() * view_aspect, (v - 0.5).abs());
            let b = (0.5 * view_aspect - 0.08, 0.5 - 0.08);
            let q = ((p.0 - b.0).max(0.0), (p.1 - b.1).max(0.0));
            let d = (q.0 * q.0 + q.1 * q.1).sqrt() - 0.08;
            1.0 - smoothstep(-0.008, 0.004, d)
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PipParams {
    view_aspect: f32,
    cam_aspect: f32,
    shape: f32,
    flags: f32,
}

const PIP_SHADERS: &str = "
cbuffer Params : register(b0) {
    float view_aspect;
    float cam_aspect;
    float shape;
    float flags;
};
struct V { float4 p : SV_Position; float2 t : TEXCOORD0; };
V vs(uint id : SV_VertexID) {
    V v;
    v.t = float2(id & 1, id >> 1);
    v.p = float4(v.t.x * 2 - 1, 1 - v.t.y * 2, 0, 1);
    return v;
}
Texture2D cam : register(t0);
SamplerState how : register(s0);
float4 ps(V v) : SV_Target {
    float2 uv = v.t;
    bool mirror = fmod(flags, 2.0) >= 0.5;
    bool chroma = flags >= 1.5;
    if (mirror) uv.x = 1.0 - uv.x;
    if (shape > 1.5) {
        if (cam_aspect > 1.0) {
            uv.x = (uv.x - 0.5) / cam_aspect + 0.5;
        } else if (cam_aspect > 0.01) {
            uv.y = (uv.y - 0.5) * cam_aspect + 0.5;
        }
    }
    float4 c = cam.Sample(how, uv);
    float mask = 1.0;
    float rim = 0.0;
    if (shape > 1.5) {
        float d = length(v.t - 0.5);
        mask = 1.0 - smoothstep(0.490, 0.500, d);
        rim = smoothstep(0.478, 0.490, d) * mask;
    } else if (shape > 0.5) {
        float2 p = abs(v.t - 0.5) * float2(view_aspect, 1.0);
        float2 b = float2(0.5 * view_aspect - 0.08, 0.5 - 0.08);
        float d = length(max(p - b, 0.0)) - 0.08;
        mask = 1.0 - smoothstep(-0.008, 0.004, d);
        rim = smoothstep(-0.020, -0.008, d) * mask;
    }
    float alpha = mask;
    if (chroma) {
        float cb = -0.168736 * c.r - 0.331264 * c.g + 0.5 * c.b;
        float cr = 0.5 * c.r - 0.418688 * c.g - 0.081312 * c.b;
        float dist = length(float2(cb + 0.331264, cr + 0.418688));
        float excess = max(c.g - max(c.r, c.b), 0.0);
        float key = excess < 0.06 ? 1.0 : smoothstep(0.14, 0.32, dist);
        alpha *= key;
        if (key < 0.99) {
            c.g = min(c.g, (c.r + c.b) * 0.55);
        }
        rim = 0.0;
    }
    float3 rgb = lerp(c.rgb, float3(1.0, 1.0, 1.0), rim * 0.28);
    return float4(rgb * alpha, alpha);
}
";

unsafe fn compile_pip(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    unsafe {
        let mut code = None;
        D3DCompile(PIP_SHADERS.as_ptr() as _, PIP_SHADERS.len(), None, None, None, entry, target, 0, 0, &mut code, None)?;
        Ok(code.unwrap())
    }
}

/// Draws a live webcam picture-in-picture overlay onto D3D11 BGRA frames.
pub struct PipDrawer {
    device: ID3D11Device,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    params: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    blend: ID3D11BlendState,
    target: Option<(usize, ID3D11RenderTargetView)>,
    cam_tex: Option<((u32, u32), ID3D11Texture2D, ID3D11ShaderResourceView)>,
    seen: u64,
}

impl PipDrawer {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let (vs, ps) = (compile_pip(s!("vs"), s!("vs_4_0"))?, compile_pip(s!("ps"), s!("ps_4_0"))?);
            let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
            let (mut vertex, mut pixel, mut params, mut sampler, mut raster, mut blend) = (None, None, None, None, None, None);
            device.CreateVertexShader(bytes(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(bytes(&ps), None, Some(&mut pixel))?;
            device.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: size_of::<PipParams>() as u32, Usage: D3D11_USAGE_DYNAMIC, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32, ..Default::default() }, None, Some(&mut params))?;
            device.CreateSamplerState(&D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: D3D11_TEXTURE_ADDRESS_CLAMP, AddressV: D3D11_TEXTURE_ADDRESS_CLAMP, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, MaxLOD: f32::MAX, ..Default::default() }, Some(&mut sampler))?;
            device.CreateRasterizerState(&D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() }, Some(&mut raster))?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_MAX,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            device.CreateBlendState(&bd, Some(&mut blend))?;
            Ok(Self { device: device.clone(), vertex: vertex.unwrap(), pixel: pixel.unwrap(), params: params.unwrap(), sampler: sampler.unwrap(), raster: raster.unwrap(), blend: blend.unwrap(), target: None, cam_tex: None, seen: 0 })
        }
    }

    pub fn let_go(&mut self) {
        self.target = None;
    }

    pub fn reset_feed(&mut self) {
        self.seen = 0;
        self.cam_tex = None;
    }

    /// Uploads the latest frame from `feed` if newer and draws it onto `frame`.
    pub fn draw(&mut self, context: &ID3D11DeviceContext, frame: &ID3D11Texture2D, size: (u32, u32), feed: &CameraFeed, cfg: &WebcamPip) {
        let mut uploaded: Option<u64> = None;
        if let Some(serial) = feed.take_if_newer(self.seen, |w, h, bgra| {
            let need_new = self.cam_tex.as_ref().is_none_or(|(dim, ..)| *dim != (w, h));
            if need_new {
                self.cam_tex = unsafe { dynamic_texture(&self.device, w, h).ok().map(|(t, v)| ((w, h), t, v)) };
            }
            if let Some((_, tex, _)) = &self.cam_tex {
                unsafe {
                    let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                    if context.Map(tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map)).is_ok() {
                        let row = w as usize * 4;
                        for y in 0..h as usize {
                            let dst = std::slice::from_raw_parts_mut((map.pData as *mut u8).add(y * map.RowPitch as usize), row);
                            dst.copy_from_slice(&bgra[y * row..(y + 1) * row]);
                        }
                        context.Unmap(tex, 0);
                    }
                }
            }
        }) {
            uploaded = Some(serial);
        }
        if let Some(serial) = uploaded {
            self.seen = serial;
        }
        let Some((cam_size, _, srv)) = &self.cam_tex else { return };
        unsafe {
            if self.target.as_ref().map(|(raw, _)| *raw) != Some(frame.as_raw() as usize) {
                let mut view = None;
                if self.device.CreateRenderTargetView(frame, None, Some(&mut view)).is_err() {
                    return;
                }
                self.target = view.map(|v| (frame.as_raw() as usize, v));
            }
            let Some((_, target)) = &self.target else { return };
            let (x, y, w, h) = placed_pip(size, *cam_size, cfg.place, cfg.size, cfg.shape);
            let p = PipParams {
                view_aspect: w as f32 / h.max(1) as f32,
                cam_aspect: cam_size.0 as f32 / cam_size.1.max(1) as f32,
                shape: match cfg.shape {
                    PipShape::Rect => 0.0,
                    PipShape::Rounded => 1.0,
                    PipShape::Circle => 2.0,
                },
                flags: (cfg.mirror as u32 as f32) + if cfg.chroma_key { 2.0 } else { 0.0 },
            };
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            if context.Map(&self.params, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map)).is_ok() {
                *(map.pData as *mut PipParams) = p;
                context.Unmap(&self.params, 0);
            }
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            context.RSSetState(&self.raster);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: x as f32, TopLeftY: y as f32, Width: w as f32, Height: h as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            context.OMSetBlendState(&self.blend, None, u32::MAX);
            context.Draw(4, 0);
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
    }
}

unsafe fn dynamic_texture(device: &ID3D11Device, width: u32, height: u32) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let (mut tex, mut view) = (None, None);
        device.CreateTexture2D(&desc, None, Some(&mut tex))?;
        let tex = tex.unwrap();
        device.CreateShaderResourceView(&tex, None, Some(&mut view))?;
        Ok((tex, view.unwrap()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pip_placement_respects_corner_aspect_and_circle_shape() {
        let (x, y, w, h) = placed_pip((1920, 1080), (1280, 720), Place::BottomRight, 0.25, PipShape::Rounded);
        assert_eq!((w, h), (480, 270));
        assert!(x > 1300 && y > 700 && x + w as i32 <= 1920 && y + h as i32 <= 1080);
        let (_, _, cw, ch) = placed_pip((1920, 1080), (1920, 1080), Place::TopLeft, 0.20, PipShape::Circle);
        assert_eq!(cw, ch, "circle PiP must be square");
        assert_eq!(ch, 216);
    }

    #[test]
    fn shape_mask_and_chroma_key_behave_cleanly() {
        assert_eq!(shape_alpha(0.5, 0.5, 1.0, PipShape::Circle), 1.0);
        assert_eq!(shape_alpha(0.01, 0.01, 1.0, PipShape::Circle), 0.0);
        assert_eq!(shape_alpha(0.5, 0.5, 16.0 / 9.0, PipShape::Rounded), 1.0);
        assert_eq!(shape_alpha(0.0, 0.0, 16.0 / 9.0, PipShape::Rounded), 0.0);
        assert!(chroma_alpha(0.05, 0.90, 0.08) < 0.05, "bright green screen becomes transparent");
        assert!(chroma_alpha(0.75, 0.58, 0.48) > 0.99, "skin tone stays opaque");
        assert!(chroma_alpha(0.8, 0.8, 0.8) > 0.99, "neutral gray stays opaque");
    }

    #[test]
    fn mode_picker_prefers_smooth_high_res() {
        let modes = [(3840, 2160, 15.0), (1920, 1080, 30.0), (1920, 1080, 60.0), (1280, 720, 60.0)];
        assert_eq!(pick_mode(&modes), Some(2));
    }
}
