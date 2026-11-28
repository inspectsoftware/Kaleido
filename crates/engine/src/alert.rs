//! Pictures laid over the video at a hotkey: a PNG, a JPEG or an animated GIF,
//! for a few seconds, in a corner or the middle.
//!
//! They go into what is recorded, into instant replay and into the output window
//! for Discord, and never onto the user's own screen: they are drawn on the GPU
//! onto the captured frame, after the pointer, before anything takes the frame.
//! The file is read on a thread of its own, so a big GIF never holds up capture;
//! each GIF frame becomes a texture the first time it is shown.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::GENERIC_READ,
        Graphics::{
            Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, Fxc::D3DCompile, ID3DBlob},
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
            Imaging::*,
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, StructuredStorage::PROPVARIANT},
            Variant::{VT_UI1, VT_UI2, VT_UI4},
        },
    },
    core::{HSTRING, Interface, PCWSTR, Result, s, w},
};

/// Where on the video a picture goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Middle,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// A picture or short video stinger to show: which file, for how long, where,
/// how large, and whether to remove a green-screen background.
#[derive(Clone, PartialEq, Debug)]
pub struct Alert {
    /// A PNG, JPEG, BMP, GIF, or MP4/MOV/WebM video stinger. Animations loop.
    pub file: PathBuf,
    pub seconds: f32,
    pub place: Place,
    /// The picture's height as a share of the video's height: 0.3 is a third.
    pub size: f32,
    /// Remove bright green backgrounds with spill suppression.
    pub chroma_key: bool,
}

/// The longest side a picture is kept at. Larger ones are scaled down as they
/// are read: a long GIF or video stinger at full size would take hundreds of megabytes.
const LARGEST: u32 = 1080;
/// The most GIF frames kept.
const MOST_FRAMES: usize = 400;
/// The most video stinger frames kept (~10 seconds at 30 fps).
const MOST_VIDEO_FRAMES: usize = 300;
/// The gap between a picture and the edge, as a share of the video's height.
const MARGIN: f32 = 0.04;

/// A picture as read from its file: BGRA with the colour already multiplied by
/// the opacity, and how long each frame shows.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<(Vec<u8>, Duration)>,
}

/// The picture on show now, and since when.
pub struct Showing {
    id: u64,
    picture: Picture,
    alert: Alert,
    since: Instant,
}

/// What is on show, shared by everything that draws frames.
pub type Board = Arc<Mutex<Option<Arc<Showing>>>>;

static NEXT: AtomicU64 = AtomicU64::new(1);

/// Reads `alert`'s file and puts it on show, in place of whatever was. Trouble
/// reading it is said through `fail`.
pub fn show(board: &Board, alert: Alert, fail: impl Fn(String) + Send + 'static) {
    let board = board.clone();
    let _ = std::thread::Builder::new().name("kaleido-alert".into()).spawn(move || match read(&alert.file, alert.chroma_key) {
        Ok(picture) if !picture.frames.is_empty() => {
            *board.lock().unwrap() = Some(Arc::new(Showing { id: NEXT.fetch_add(1, Relaxed), picture, alert, since: Instant::now() }));
        }
        Ok(_) => fail(format!("{} has no picture in it", alert.file.display())),
        Err(e) => fail(format!("Kaleido could not read {}: {}", alert.file.display(), e.message())),
    });
}

/// For tests: a picture on show at once, without a file to read.
#[cfg(test)]
pub(crate) fn on_show(picture: Picture, alert: Alert) -> Board {
    Arc::new(Mutex::new(Some(Arc::new(Showing { id: NEXT.fetch_add(1, Relaxed), picture, alert, since: Instant::now() }))))
}

/// Which frame of an animation shows `elapsed` after it began, playing over and over.
fn frame_at(delays: &[Duration], elapsed: Duration) -> usize {
    let whole: Duration = delays.iter().sum();
    if whole.is_zero() {
        return 0;
    }
    let mut into = Duration::from_nanos((elapsed.as_nanos() % whole.as_nanos()) as u64);
    for (index, delay) in delays.iter().enumerate() {
        if into < *delay {
            return index;
        }
        into -= *delay;
    }
    delays.len() - 1
}

/// Where a picture goes on a frame: left, top, width and height in pixels.
fn placed(frame: (u32, u32), picture: (u32, u32), place: Place, size: f32) -> (i32, i32, u32, u32) {
    let height = (frame.1 as f32 * size.clamp(0.02, 1.0)).max(1.0);
    let width = height * picture.0 as f32 / picture.1.max(1) as f32;
    // Never wider than the frame.
    let shrink = (frame.0 as f32 / width).min(1.0);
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
    (x.round() as i32, y.round() as i32, width.round() as u32, height.round() as u32)
}

/// A GIF frame's delay as GIFs keep it, in hundredths of a second. Browsers
/// show the very short ones (0 and 1) at a tenth of a second, and so does this.
fn gif_delay(hundredths: u16) -> Duration {
    Duration::from_millis(if hundredths < 2 { 100 } else { hundredths as u64 * 10 })
}

/// Lays `part` (premultiplied BGRA, `size`) onto `canvas` at `at`: a GIF's pixels
/// are either fully there or not at all.
fn lay(canvas: &mut [u8], canvas_width: u32, canvas_height: u32, part: &[u8], size: (u32, u32), at: (u32, u32)) {
    for row in 0..size.1 {
        let y = at.1 + row;
        if y >= canvas_height {
            break;
        }
        for column in 0..size.0 {
            let x = at.0 + column;
            if x >= canvas_width {
                break;
            }
            let from = ((row * size.0 + column) * 4) as usize;
            if part[from + 3] > 0 {
                let to = ((y * canvas_width + x) * 4) as usize;
                canvas[to..to + 4].copy_from_slice(&part[from..from + 4]);
            }
        }
    }
}

/// Clears a rectangle of the canvas to see-through.
fn clear(canvas: &mut [u8], canvas_width: u32, canvas_height: u32, size: (u32, u32), at: (u32, u32)) {
    for y in at.1..(at.1 + size.1).min(canvas_height) {
        let (from, to) = (((y * canvas_width + at.0.min(canvas_width)) * 4) as usize, ((y * canvas_width + (at.0 + size.0).min(canvas_width)) * 4) as usize);
        canvas[from..to].fill(0);
    }
}

unsafe fn number(reader: &IWICMetadataQueryReader, name: PCWSTR) -> Option<u32> {
    unsafe {
        let mut value = PROPVARIANT::default();
        reader.GetMetadataByName(name, &mut value).ok()?;
        // GIF metadata are small whole numbers, kept in one of three sizes.
        let inner = &value.Anonymous.Anonymous;
        match inner.vt {
            VT_UI1 => Some(inner.Anonymous.bVal as u32),
            VT_UI2 => Some(inner.Anonymous.uiVal as u32),
            VT_UI4 => Some(inner.Anonymous.ulVal),
            _ => None,
        }
    }
}

/// Premultiplied BGRA pixels of a WIC bitmap source.
unsafe fn pixels(factory: &IWICImagingFactory, source: &IWICBitmapSource) -> Result<((u32, u32), Vec<u8>)> {
    unsafe {
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(source, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut width, mut height) = (0, 0);
        converter.GetSize(&mut width, &mut height)?;
        let mut bgra = vec![0u8; (width * height * 4) as usize];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut bgra)?;
        Ok(((width, height), bgra))
    }
}

/// Scales premultiplied BGRA pixels down to fit `LARGEST`, with Windows' scaler.
unsafe fn fitted(factory: &IWICImagingFactory, size: (u32, u32), bgra: Vec<u8>) -> Result<((u32, u32), Vec<u8>)> {
    unsafe {
        let scale = (LARGEST as f32 / size.0.max(size.1) as f32).min(1.0);
        if scale >= 1.0 {
            return Ok((size, bgra));
        }
        let to = (((size.0 as f32 * scale) as u32).max(1), ((size.1 as f32 * scale) as u32).max(1));
        let bitmap = factory.CreateBitmapFromMemory(size.0, size.1, &GUID_WICPixelFormat32bppPBGRA, size.0 * 4, &bgra)?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&bitmap, to.0, to.1, WICBitmapInterpolationModeFant)?;
        let mut out = vec![0u8; (to.0 * to.1 * 4) as usize];
        scaler.CopyPixels(std::ptr::null(), to.0 * 4, &mut out)?;
        Ok((to, out))
    }
}

/// Whether `file` is a video stinger format decoded via Media Foundation instead of WIC.
fn is_video_path(file: &Path) -> bool {
    file.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "mov" | "webm" | "mkv" | "wmv" | "avi"))
}

/// Removes bright green backgrounds from premultiplied BGRA pixels with smooth
/// edge feathering and green spill suppression.
fn apply_green_chroma_key(bgra: &mut [u8]) {
    for px in bgra.chunks_exact_mut(4) {
        let a = px[3] as f32 / 255.0;
        if a <= 0.001 {
            continue;
        }
        let inv = 1.0 / a;
        let b = (px[0] as f32 / 255.0 * inv).min(1.0);
        let g = (px[1] as f32 / 255.0 * inv).min(1.0);
        let r = (px[2] as f32 / 255.0 * inv).min(1.0);
        let rb_max = r.max(b);
        let excess = g - rb_max;
        if excess <= 0.06 || g < 0.25 {
            continue;
        }
        let key = ((excess - 0.08) / 0.20).clamp(0.0, 1.0);
        let new_a = a * (1.0 - key);
        let clean_g = g.min(rb_max + (g - rb_max) * (1.0 - key).min(0.5));
        px[0] = (b * new_a * 255.0).round().clamp(0.0, 255.0) as u8;
        px[1] = (clean_g * new_a * 255.0).round().clamp(0.0, 255.0) as u8;
        px[2] = (r * new_a * 255.0).round().clamp(0.0, 255.0) as u8;
        px[3] = (new_a * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

/// Decodes a short MP4/MOV/WebM video stinger into premultiplied BGRA frames via
/// Media Foundation's `IMFSourceReader`, capped at `LARGEST` px and `MOST_VIDEO_FRAMES`.
fn read_video(file: &Path, chroma_key: bool) -> Result<Picture> {
    use windows::Win32::Media::MediaFoundation::*;
    crate::reader::media_foundation();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.unwrap();
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), &attrs)?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let out_type = MFCreateMediaType()?;
        out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(stream, None, &out_type)?;
        let cur = reader.GetCurrentMediaType(stream)?;
        let packed = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (src_w, src_h) = ((packed >> 32) as u32, (packed & 0xFFFF_FFFF) as u32);
        if src_w == 0 || src_h == 0 {
            return Ok(Picture { width: 0, height: 0, frames: Vec::new() });
        }
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let mut kept = (src_w, src_h);
        let mut frames: Vec<(Vec<u8>, Duration)> = Vec::new();
        let mut prev_ts: Option<i64> = None;

        while frames.len() < MOST_VIDEO_FRAMES {
            let (mut flags, mut ts, mut sample) = (0u32, 0i64, None);
            reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            let Some(sample) = sample else { continue };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut ptr, mut len) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut ptr, None, Some(&mut len))?;
            let need = (src_w * src_h * 4) as usize;
            let raw = if (len as usize) >= need {
                std::slice::from_raw_parts(ptr as *const u8, need).to_vec()
            } else {
                Vec::new()
            };
            let _ = buffer.Unlock();
            if raw.len() != need {
                continue;
            }
            let mut bgra = raw;
            for px in bgra.chunks_exact_mut(4) {
                px[3] = 255;
            }
            let (size_kept, mut bgra) = fitted(&factory, (src_w, src_h), bgra)?;
            kept = size_kept;
            if chroma_key {
                apply_green_chroma_key(&mut bgra);
            }
            if let Some(prev) = prev_ts {
                let delta_ms = ((ts - prev).max(160_000) / 10_000).min(1000) as u64;
                if let Some(last) = frames.last_mut() {
                    last.1 = Duration::from_millis(delta_ms);
                }
            }
            prev_ts = Some(ts);
            frames.push((bgra, Duration::from_millis(33)));
        }
        Ok(Picture { width: kept.0, height: kept.1, frames })
    }
}

/// Reads a picture, GIF, or video stinger file, optionally applying green-screen chroma key.
fn read(file: &Path, chroma_key: bool) -> Result<Picture> {
    if is_video_path(file) {
        return read_video(file, chroma_key);
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(file.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnLoad)?;
        let count = decoder.GetFrameCount()? as usize;
        let gif = decoder.GetContainerFormat()? == GUID_ContainerFormatGif;
        if !gif || count <= 1 {
            let (size, bgra) = pixels(&factory, &decoder.GetFrame(0)?.cast()?)?;
            let (size, mut bgra) = fitted(&factory, size, bgra)?;
            if chroma_key {
                apply_green_chroma_key(&mut bgra);
            }
            return Ok(Picture { width: size.0, height: size.1, frames: vec![(bgra, Duration::from_secs(3600))] });
        }
        // A GIF's frames are pieces laid onto a canvas, each saying what becomes
        // of it before the next: stays, is cleared, or the canvas goes back.
        let first = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        first.GetSize(&mut width, &mut height)?;
        if let Ok(whole) = decoder.GetMetadataQueryReader() {
            width = number(&whole, w!("/logscrdesc/Width")).unwrap_or(width);
            height = number(&whole, w!("/logscrdesc/Height")).unwrap_or(height);
        }
        let mut canvas = vec![0u8; (width * height * 4) as usize];
        let mut frames: Vec<(Vec<u8>, Duration)> = Vec::new();
        // The size the frames are kept at, once scaled to fit.
        let mut kept = (width, height);
        let mut after: Option<(u32, (u32, u32), (u32, u32), Vec<u8>)> = None;
        for index in 0..count.min(MOST_FRAMES) {
            match after.take() {
                Some((2, size, at, _)) => clear(&mut canvas, width, height, size, at),
                Some((3, .., before)) => canvas = before,
                _ => {}
            }
            let frame = decoder.GetFrame(index as u32)?;
            let reader = frame.GetMetadataQueryReader()?;
            let at = (number(&reader, w!("/imgdesc/Left")).unwrap_or(0), number(&reader, w!("/imgdesc/Top")).unwrap_or(0));
            let delay = gif_delay(number(&reader, w!("/grctlext/Delay")).unwrap_or(0) as u16);
            let disposal = number(&reader, w!("/grctlext/Disposal")).unwrap_or(0);
            let before = if disposal == 3 { canvas.clone() } else { Vec::new() };
            let (size, part) = pixels(&factory, &frame.cast()?)?;
            lay(&mut canvas, width, height, &part, size, at);
            let (size_kept, mut bgra) = fitted(&factory, (width, height), canvas.clone())?;
            if chroma_key {
                apply_green_chroma_key(&mut bgra);
            }
            kept = size_kept;
            frames.push((bgra, delay));
            after = Some((disposal, size, at, before));
        }
        Ok(Picture { width: kept.0, height: kept.1, frames })
    }
}

/// A square covering whatever viewport is set, and the picture that goes on it.
const SHADERS: &str = "
struct V { float4 p : SV_Position; float2 t : TEXCOORD0; };
V vs(uint id : SV_VertexID) { V v; v.t = float2(id & 1, id >> 1); v.p = float4(v.t.x * 2 - 1, 1 - v.t.y * 2, 0, 1); return v; }
Texture2D picture; SamplerState how;
float4 ps(V v) : SV_Target { return picture.Sample(how, v.t); }
";

unsafe fn compiled(entry: PCSTR, kind: PCSTR) -> Result<ID3DBlob> {
    unsafe {
        let mut code = None;
        D3DCompile(SHADERS.as_ptr() as _, SHADERS.len(), None, None, None, entry, kind, 0, 0, &mut code, None)?;
        Ok(code.unwrap())
    }
}
use windows::core::PCSTR;

/// Draws what is on show onto frames of one device.
pub struct Drawer {
    device: ID3D11Device,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    how: ID3D11SamplerState,
    flat: ID3D11RasterizerState,
    over: ID3D11BlendState,
    /// The frame drawn onto, and the view that draws on it.
    target: Option<(usize, ID3D11RenderTargetView)>,
    /// The picture's frames as textures, made as each is first shown.
    made: Option<(u64, Vec<Option<ID3D11ShaderResourceView>>)>,
}

impl Drawer {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let (vs, ps) = (compiled(s!("vs"), s!("vs_4_0"))?, compiled(s!("ps"), s!("ps_4_0"))?);
            let code = |blob: &ID3DBlob| std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize());
            let (mut vertex, mut pixel, mut how, mut flat, mut over) = (None, None, None, None, None);
            device.CreateVertexShader(code(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(code(&ps), None, Some(&mut pixel))?;
            // Smooth, for pictures shown larger or smaller than they are.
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
            Ok(Self { device: device.clone(), vertex: vertex.unwrap(), pixel: pixel.unwrap(), how: how.unwrap(), flat: flat.unwrap(), over: over.unwrap(), target: None, made: None })
        }
    }

    /// Lets go of the frame last drawn onto. A swap chain cannot change the
    /// size of its buffers while anything still holds a view of one.
    pub fn let_go(&mut self) {
        self.target = None;
    }

    /// Whether an alert picture is on show right now.
    pub fn active(board: &Board) -> bool {
        board.lock().unwrap().as_ref().is_some_and(|showing| showing.since.elapsed().as_secs_f32() <= showing.alert.seconds)
    }

    /// Draws the picture on show, if there is one and its time is not up, onto
    /// `frame`, which is `size` large.
    pub fn draw(&mut self, context: &ID3D11DeviceContext, frame: &ID3D11Texture2D, size: (u32, u32), board: &Board) {
        let Some(showing) = board.lock().unwrap().clone() else { return };
        let elapsed = showing.since.elapsed();
        if elapsed.as_secs_f32() > showing.alert.seconds {
            self.made = None;
            return;
        }
        let picture = &showing.picture;
        let delays: Vec<Duration> = picture.frames.iter().map(|(_, delay)| *delay).collect();
        let index = frame_at(&delays, elapsed);
        unsafe {
            if self.target.as_ref().map(|(raw, _)| *raw) != Some(frame.as_raw() as usize) {
                let mut view = None;
                if self.device.CreateRenderTargetView(frame, None, Some(&mut view)).is_err() {
                    return;
                }
                self.target = view.map(|view| (frame.as_raw() as usize, view));
            }
            if self.made.as_ref().map(|(id, _)| *id) != Some(showing.id) {
                self.made = Some((showing.id, vec![None; picture.frames.len()]));
            }
            let Some((_, made)) = &mut self.made else { return };
            if made[index].is_none() {
                made[index] = texture(&self.device, picture.width, picture.height, &picture.frames[index].0).ok();
            }
            let (Some(view), Some((_, target))) = (&made[index], &self.target) else { return };
            let (x, y, width, height) = placed(size, (picture.width, picture.height), showing.alert.place, showing.alert.size);
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetSamplers(0, Some(&[Some(self.how.clone())]));
            context.RSSetState(&self.flat);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: x as f32, TopLeftY: y as f32, Width: width as f32, Height: height as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            context.PSSetShaderResources(0, Some(&[Some(view.clone())]));
            context.OMSetBlendState(&self.over, None, u32::MAX);
            context.Draw(4, 0);
            // Let go of the frame, so that it can be read from again.
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
    }
}

/// A texture from premultiplied BGRA pixels, as something a shader can read.
unsafe fn texture(device: &ID3D11Device, width: u32, height: u32, bgra: &[u8]) -> Result<ID3D11ShaderResourceView> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_animation_plays_over_and_over() {
        let delays = [Duration::from_millis(100), Duration::from_millis(200), Duration::from_millis(100)];
        assert_eq!(frame_at(&delays, Duration::ZERO), 0);
        assert_eq!(frame_at(&delays, Duration::from_millis(150)), 1);
        assert_eq!(frame_at(&delays, Duration::from_millis(350)), 2);
        assert_eq!(frame_at(&delays, Duration::from_millis(420)), 0, "after the last frame comes the first");
        assert_eq!(frame_at(&[Duration::from_secs(3600)], Duration::from_secs(5)), 0, "a still picture");
    }

    #[test]
    fn pictures_go_where_they_are_asked_to_keeping_their_shape() {
        // A square picture a third of a 1920×1080 frame high.
        assert_eq!(placed((1920, 1080), (500, 500), Place::Middle, 1.0 / 3.0), (780, 360, 360, 360));
        let (x, y, width, height) = placed((1920, 1080), (400, 200), Place::BottomRight, 0.25);
        assert_eq!((width, height), (540, 270));
        assert_eq!((x + width as i32, y + height as i32), (1877, 1037), "43 px from the edges: 4 % of the height");
        assert_eq!(placed((1920, 1080), (400, 200), Place::TopLeft, 0.25).0, 43);
        // A very wide picture is cut down to the frame's width.
        assert_eq!(placed((1000, 1000), (4000, 100), Place::Middle, 0.5).2, 1000);
    }

    #[test]
    fn very_short_gif_delays_are_shown_as_browsers_show_them() {
        assert_eq!(gif_delay(0), Duration::from_millis(100));
        assert_eq!(gif_delay(1), Duration::from_millis(100));
        assert_eq!(gif_delay(4), Duration::from_millis(40));
    }

    #[test]
    fn gif_pieces_cover_only_where_they_have_pixels() {
        let mut canvas = vec![9u8; 3 * 2 * 4];
        // A 2×1 piece at (1, 1): its first pixel see-through, its second red.
        lay(&mut canvas, 3, 2, &[0, 0, 0, 0, 0, 0, 255, 255], (2, 1), (1, 1));
        assert_eq!(&canvas[16..20], &[9, 9, 9, 9], "the see-through pixel leaves what was there");
        assert_eq!(&canvas[20..24], &[0, 0, 255, 255]);
        clear(&mut canvas, 3, 2, (2, 1), (1, 1));
        assert_eq!(&canvas[16..24], &[0; 8]);
        assert_eq!(&canvas[0..4], &[9, 9, 9, 9], "outside the piece nothing changed");
    }

    #[test]
    fn video_extensions_and_chroma_key_work() {
        assert!(is_video_path(Path::new("stinger.mp4")));
        assert!(is_video_path(Path::new("intro.WEBM")));
        assert!(is_video_path(Path::new("alert.mov")));
        assert!(!is_video_path(Path::new("logo.png")));
        assert!(!is_video_path(Path::new("anim.gif")));

        let mut px = vec![0, 255, 0, 255, 20, 30, 240, 255, 255, 255, 255, 255];
        apply_green_chroma_key(&mut px);
        assert_eq!(px[3], 0, "pure green screen pixel becomes transparent");
        assert_eq!(&px[4..8], &[20, 30, 240, 255], "red foreground stays opaque");
        assert_eq!(&px[8..12], &[255, 255, 255, 255], "white foreground stays untouched");
    }
}
