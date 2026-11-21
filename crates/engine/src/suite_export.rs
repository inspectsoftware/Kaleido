//! Offline timeline rendering and export for Kaleido Suite.
//! Composites video/photo clips, color grades, effects, text overlays, and mixed
//! audio tracks into MP4, MOV, PNG, JPG, or WAV.
use crate::{
    audio::{RATE, aac_encoder},
    convert::Converter,
    desktop::save_picture,
    encode::{Codec, Encoder, RateControl, bytes},
    fmp4::{Container, Fmp4},
    reader::{Viewer, media_foundation},
    replay::{Packet, SECOND, Track},
    sound::decode_full,
    suite_fx::{ColorGrade, Effects, TextOverlay, apply_grade_and_effects, composite_text, fit_rgba, load_photo},
};
use std::{
    collections::HashMap,
    fs::File,
    io::Write,
    mem::ManuallyDrop,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};
use windows::{
    Win32::{
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0},
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
        },
        Media::MediaFoundation::*,
    },
    core::{Interface, Result},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ExportFormat {
    #[default]
    Mp4,
    Mov,
    Png,
    Jpg,
    Wav,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Mp4 => "mp4",
            ExportFormat::Mov => "mov",
            ExportFormat::Png => "png",
            ExportFormat::Jpg => "jpg",
            ExportFormat::Wav => "wav",
        }
    }

    pub fn is_image(self) -> bool {
        matches!(self, ExportFormat::Png | ExportFormat::Jpg)
    }
}

#[derive(Clone, Debug)]
pub struct ExportConfig {
    pub output_path: PathBuf,
    pub include_video: bool,
    pub width: u32,
    pub height: u32,
    pub bitrate_kbps: u32,
    pub rate_control: RateControl,
    pub codec: Codec,
    pub format: ExportFormat,
    pub fps: u32,
}

#[derive(Clone, Debug)]
pub struct VideoClipSpec {
    pub path: PathBuf,
    pub is_photo: bool,
    pub timeline_start: f32,
    pub source_start: f32,
    pub duration: f32,
    pub audio_linked: bool,
    pub volume: f32,
    pub muted: bool,
    pub grade: ColorGrade,
    pub effects: Effects,
}

#[derive(Clone, Debug)]
pub struct AudioClipSpec {
    pub path: PathBuf,
    pub timeline_start: f32,
    pub source_start: f32,
    pub duration: f32,
    pub volume: f32,
    pub muted: bool,
    pub fade_in: f32,
    pub fade_out: f32,
}

#[derive(Clone, Debug)]
pub struct TextClipSpec {
    pub timeline_start: f32,
    pub duration: f32,
    pub overlay: TextOverlay,
}

#[derive(Clone, Debug, Default)]
pub struct TimelineSpec {
    pub video_clips: Vec<VideoClipSpec>,
    pub audio_clips: Vec<AudioClipSpec>,
    pub text_clips: Vec<TextClipSpec>,
}

impl TimelineSpec {
    pub fn duration(&self) -> f32 {
        let v = self.video_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max);
        let a = self.audio_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max);
        let t = self.text_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max);
        v.max(a).max(t)
    }

    /// Returns a content fingerprint of all audible tracks & clip timings so the
    /// audio playback worker can reuse an already-mixed timeline buffer on Play/Pause.
    pub fn audio_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.duration().to_bits().hash(&mut h);
        for v in &self.video_clips {
            if !v.is_photo && v.audio_linked && !v.muted && v.volume > 1e-4 && v.duration > 0.0 {
                1u8.hash(&mut h);
                v.path.hash(&mut h);
                v.timeline_start.to_bits().hash(&mut h);
                v.source_start.to_bits().hash(&mut h);
                v.duration.to_bits().hash(&mut h);
                v.volume.to_bits().hash(&mut h);
                v.effects.fade_in.to_bits().hash(&mut h);
                v.effects.fade_out.to_bits().hash(&mut h);
            }
        }
        for a in &self.audio_clips {
            if !a.muted && a.volume > 1e-4 && a.duration > 0.0 {
                2u8.hash(&mut h);
                a.path.hash(&mut h);
                a.timeline_start.to_bits().hash(&mut h);
                a.source_start.to_bits().hash(&mut h);
                a.duration.to_bits().hash(&mut h);
                a.volume.to_bits().hash(&mut h);
                a.fade_in.to_bits().hash(&mut h);
                a.fade_out.to_bits().hash(&mut h);
            }
        }
        h.finish()
    }
}

/// Mixes all audible clips in `timeline` into a 48 kHz stereo `f32` buffer.
pub fn mix_timeline_audio(timeline: &TimelineSpec) -> Vec<[f32; 2]> {
    let mut cache: HashMap<PathBuf, Vec<[f32; 2]>> = HashMap::new();
    mix_timeline_audio_cached(timeline, &mut cache)
}

/// Mixes all audible clips in `timeline` into a 48 kHz stereo `f32` buffer,
/// reusing previously decoded audio tracks in `cache` so repeated playback starts instantly.
pub fn mix_timeline_audio_cached(
    timeline: &TimelineSpec,
    cache: &mut HashMap<PathBuf, Vec<[f32; 2]>>,
) -> Vec<[f32; 2]> {
    let total_secs = timeline.duration();
    if total_secs <= 0.0 {
        return Vec::new();
    }
    let has_any = timeline.video_clips.iter().any(|v| !v.is_photo && v.audio_linked && !v.muted && v.volume > 1e-4 && v.duration > 0.0)
        || timeline.audio_clips.iter().any(|a| !a.muted && a.volume > 1e-4 && a.duration > 0.0);
    if !has_any {
        return Vec::new();
    }
    let total_frames = ((total_secs as f64) * RATE as f64).ceil() as usize;
    let mut mix = vec![[0.0f32; 2]; total_frames];

    let mut add_clip = |path: &Path, tl_start: f32, src_start: f32, dur: f32, vol: f32, fade_in: f32, fade_out: f32| {
        if vol <= 1e-4 || dur <= 0.0 {
            return;
        }
        let decoded = cache.entry(path.to_path_buf()).or_insert_with(|| decode_full(path, 0).unwrap_or_default());
        if decoded.is_empty() {
            return;
        }
        let dst_start = ((tl_start.max(0.0) as f64) * RATE as f64).round() as usize;
        let s_start = ((src_start.max(0.0) as f64) * RATE as f64).round() as usize;
        let frames = ((dur as f64) * RATE as f64).round() as usize;
        let fi_frames = ((fade_in.max(0.0) as f64) * RATE as f64).round() as usize;
        let fo_frames = ((fade_out.max(0.0) as f64) * RATE as f64).round() as usize;
        for i in 0..frames {
            let di = dst_start + i;
            let si = s_start + i;
            if di >= mix.len() || si >= decoded.len() {
                break;
            }
            let mut g = vol;
            if fi_frames > 0 && i < fi_frames {
                g *= i as f32 / fi_frames as f32;
            }
            if fo_frames > 0 && i + fo_frames > frames {
                g *= (frames - i) as f32 / fo_frames as f32;
            }
            mix[di][0] += decoded[si][0] * g;
            mix[di][1] += decoded[si][1] * g;
        }
    };

    for v in &timeline.video_clips {
        if !v.is_photo && v.audio_linked && !v.muted {
            add_clip(&v.path, v.timeline_start, v.source_start, v.duration, v.volume, v.effects.fade_in, v.effects.fade_out);
        }
    }
    for a in &timeline.audio_clips {
        if !a.muted {
            add_clip(&a.path, a.timeline_start, a.source_start, a.duration, a.volume, a.fade_in, a.fade_out);
        }
    }
    mix
}

/// Composites a single frame of `timeline` at timestamp `t` (seconds) at `(width, height)`.
pub fn render_frame(
    timeline: &TimelineSpec,
    t: f32,
    width: usize,
    height: usize,
    viewers: &mut HashMap<PathBuf, Option<Viewer>>,
    photos: &mut HashMap<PathBuf, Option<(usize, usize, Vec<u8>)>>,
) -> Vec<u8> {
    render_frame_ex(timeline, t, width, height, true, viewers, photos).0
}

/// Same as `render_frame`, with `exact` scrub mode and a flag reporting whether
/// the active video clip could not be decoded by Windows (e.g. missing HEVC/AV1 codec).
pub fn render_frame_ex(
    timeline: &TimelineSpec,
    t: f32,
    width: usize,
    height: usize,
    exact: bool,
    viewers: &mut HashMap<PathBuf, Option<Viewer>>,
    photos: &mut HashMap<PathBuf, Option<(usize, usize, Vec<u8>)>>,
) -> (Vec<u8>, bool) {
    let mut canvas = vec![0u8; width * height * 4];
    for p in canvas.chunks_exact_mut(4) {
        p[3] = 255;
    }
    let mut undecodable = false;

    // Active video/photo clip at timestamp `t` (topmost/last clip wins if overlapping during drag).
    if let Some(clip) = timeline
        .video_clips
        .iter()
        .rfind(|c| t >= c.timeline_start && t < c.timeline_start + c.duration)
        .or_else(|| timeline.video_clips.iter().rfind(|c| t >= c.timeline_start && t <= c.timeline_start + c.duration + 1e-3))
    {
        let local_t = (t - clip.timeline_start).max(0.0);
        let raw = if clip.is_photo {
            photos
                .entry(clip.path.clone())
                .or_insert_with(|| load_photo(&clip.path, Some((width as u32, height as u32))).ok())
                .as_ref()
                .map(|(pw, ph, data)| fit_rgba(data, *pw, *ph, width, height))
        } else {
            let viewer = viewers.entry(clip.path.clone()).or_insert_with(|| Viewer::open_within(&clip.path, (width as u32, height as u32)));
            if viewer.is_none() {
                undecodable = true;
            }
            viewer
                .as_mut()
                .and_then(|v| v.frame_mode(Duration::from_secs_f32((clip.source_start + local_t).max(0.0)), exact))
                .map(|(vw, vh, data)| fit_rgba(&data, vw, vh, width, height))
        };
        if let Some(mut frame) = raw {
            apply_grade_and_effects(&mut frame, width, height, &clip.grade, &clip.effects, local_t, clip.duration);
            canvas = frame;
        }
    }

    // Active text overlays at timestamp `t`.
    for tc in &timeline.text_clips {
        if t >= tc.timeline_start && t < tc.timeline_start + tc.duration {
            composite_text(&mut canvas, width, height, &tc.overlay);
        }
    }
    (canvas, undecodable)
}

/// Exports a single composited frame at `at_secs` to PNG or JPG.
pub fn export_still_frame(timeline: &TimelineSpec, at_secs: f32, width: u32, height: u32, output: &Path, jpeg: bool) -> std::result::Result<PathBuf, String> {
    let mut viewers = HashMap::new();
    let mut photos = HashMap::new();
    let rgba = render_frame(timeline, at_secs, width as usize, height as usize, &mut viewers, &mut photos);
    if let Some(parent) = output.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    save_picture(output, width, height, &rgba, jpeg).map_err(|e| format!("Could not save image: {}", e.message()))?;
    Ok(output.to_path_buf())
}

/// Exports the full timeline according to `config`.
pub fn export_timeline(
    timeline: &TimelineSpec,
    config: &ExportConfig,
    at_secs: f32,
    progress: impl Fn(f32),
    cancel: Arc<AtomicBool>,
) -> std::result::Result<PathBuf, String> {
    if let Some(parent) = config.output_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Ensure even dimensions for video encoders.
    let width = (config.width & !1).max(2);
    let height = (config.height & !1).max(2);

    if config.format.is_image() {
        progress(0.2);
        let out = export_still_frame(timeline, at_secs, width, height, &config.output_path, config.format == ExportFormat::Jpg)?;
        progress(1.0);
        return Ok(out);
    }

    let duration = timeline.duration();
    if duration <= 0.01 {
        return Err("Timeline is empty — add at least one clip before exporting.".to_owned());
    }

    // Audio-only WAV export (when Video is unchecked or Format == Wav).
    if !config.include_video || config.format == ExportFormat::Wav {
        progress(0.1);
        let mixed = mix_timeline_audio(timeline);
        write_wav(&config.output_path, &mixed).map_err(|e| format!("Could not write audio file: {e}"))?;
        progress(1.0);
        return Ok(config.output_path.clone());
    }

    // Video + Audio export via D3D11 + Media Foundation hardware encoder + AAC + Fmp4 (MP4/MOV).
    media_foundation();
    let fps = config.fps.clamp(1, 240);
    let total_frames = ((duration as f64) * fps as f64).ceil().max(1.0) as u64;
    let frame_dur = SECOND / fps as i64;
    let bitrate_bps = config.bitrate_kbps.max(200) * 1000;

    // 1. Pre-mix and encode audio to AAC packets.
    let mixed_audio = mix_timeline_audio(timeline);
    let has_audio = mixed_audio.iter().any(|s| s[0].abs() > 1e-6 || s[1].abs() > 1e-6);
    let audio_packets = if has_audio {
        encode_aac_offline(&mixed_audio, 192).map_err(|e| format!("Audio encode failed: {}", e.message()))?
    } else {
        Vec::new()
    };

    // 2. Spin up offscreen D3D11 device + Converter + Hardware Encoder (trying all GPU adapters).
    let (device, context, mut encoder) = create_encoder_on_any_gpu(config.codec, (width, height), fps, bitrate_bps, config.rate_control)?;
    let bgra_tex = create_texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET.0 as u32)
        .map_err(|e| format!("Texture creation failed: {}", e.message()))?;
    let converter = Converter::new(&device, &context, &bgra_tex, (width, height), None, (width, height), fps, true)
        .map_err(|e| format!("Video converter init failed: {}", e.message()))?;
    let mut ring = Vec::with_capacity(4);
    for _ in 0..4 {
        let tex = create_texture(&device, width, height, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET.0 as u32)
            .map_err(|e| format!("NV12 texture creation failed: {}", e.message()))?;
        let view = converter.target(&tex).map_err(|e| format!("Converter target failed: {}", e.message()))?;
        ring.push((tex, view));
    }

    let mut viewers = HashMap::new();
    let mut photos = HashMap::new();
    let mut video_packets: Vec<Packet> = Vec::new();
    let mut bgra_buf = vec![0u8; (width * height * 4) as usize];

    for frame_idx in 0..total_frames {
        if cancel.load(Relaxed) {
            let _ = std::fs::remove_file(&config.output_path);
            return Err("Export cancelled.".to_owned());
        }
        let t = frame_idx as f32 / fps as f32;
        let rgba = render_frame(timeline, t, width as usize, height as usize, &mut viewers, &mut photos);
        // Convert RGBA -> BGRA for D3D11.
        for (src, dst) in rgba.chunks_exact(4).zip(bgra_buf.chunks_exact_mut(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }
        unsafe {
            context.UpdateSubresource(&bgra_tex, 0, None, bgra_buf.as_ptr() as _, width * 4, 0);
        }
        let (nv12_tex, target_view) = &ring[(frame_idx as usize) % ring.len()];
        converter.convert(target_view).map_err(|e| format!("Frame convert failed: {}", e.message()))?;
        let pts = frame_idx as i64 * frame_dur;
        encoder.push_sync(nv12_tex, pts, frame_dur).map_err(|e| format!("Encode failed: {}", e.message()))?;
        encoder.poll(&mut video_packets).map_err(|e| format!("Encode poll failed: {}", e.message()))?;
        progress(((frame_idx + 1) as f32 / total_frames as f32) * 0.92);
    }

    encoder.drain(&mut video_packets).map_err(|e| format!("Encode drain failed: {}", e.message()))?;
    let video_fmt = encoder.format().ok_or_else(|| "Encoder produced no frames.".to_owned())?;

    // 3. Mux video + audio packets in timestamp order into MP4 or MOV.
    let container = if config.format == ExportFormat::Mov { Container::Mov } else { Container::Mp4 };
    let audio_names: Vec<String> = if has_audio { vec!["Audio".to_owned()] } else { Vec::new() };
    let mut writer = Fmp4::create_container(&config.output_path, container, &video_fmt, &audio_names)
        .map_err(|e| format!("Could not create output file: {e}"))?;

    let (mut vi, mut ai) = (0usize, 0usize);
    while vi < video_packets.len() || ai < audio_packets.len() {
        let take_video = match (video_packets.get(vi), audio_packets.get(ai)) {
            (Some(v), Some(a)) => v.pts <= a.pts,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let pkt = if take_video {
            let p = &video_packets[vi];
            vi += 1;
            p
        } else {
            let p = &audio_packets[ai];
            ai += 1;
            p
        };
        writer.write(pkt).map_err(|e| format!("Write error: {e}"))?;
    }
    writer.finish().map_err(|e| format!("Finalize error: {e}"))?;
    progress(1.0);
    Ok(config.output_path.clone())
}

fn create_encoder_on_any_gpu(
    codec: Codec,
    size: (u32, u32),
    fps: u32,
    bitrate_bps: u32,
    rate_control: RateControl,
) -> std::result::Result<(ID3D11Device, ID3D11DeviceContext, Encoder), String> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    let mut last_err = String::from("No GPU with a hardware encoder was found.");
    unsafe {
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            let mut idx = 0u32;
            while let Ok(adapter) = factory.EnumAdapters1(idx) {
                idx += 1;
                let mut device = None;
                let mut context = None;
                let res = D3D11CreateDevice(
                    &adapter,
                    windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&[D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                );
                let (Ok(()), Some(device), Some(context)) = (res, device, context) else { continue };
                if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                    let _ = mt.SetMultithreadProtected(true);
                }
                let mut token = 0;
                let mut manager = None;
                if MFCreateDXGIDeviceManager(&mut token, &mut manager).is_err() {
                    continue;
                }
                let Some(manager) = manager else { continue };
                if manager.ResetDevice(&device, token).is_err() {
                    continue;
                }
                match Encoder::new_with_mode(&manager, codec, size, fps, bitrate_bps, rate_control) {
                    Ok(enc) => return Ok((device, context, enc)),
                    Err(e) => last_err = format!("Hardware encoder unavailable for {:?}: {}", codec, e.message()),
                }
            }
        }
    }
    // Fallback to default adapter.
    let (device, context, manager) = create_d3d11_device().map_err(|e| format!("GPU init failed: {}", e.message()))?;
    let enc = Encoder::new_with_mode(&manager, codec, size, fps, bitrate_bps, rate_control).map_err(|e| format!("{last_err} ({})", e.message()))?;
    Ok((device, context, enc))
}

fn create_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext, IMFDXGIDeviceManager)> {
    unsafe {
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            windows::Win32::Foundation::HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device = device.unwrap();
        let context = context.unwrap();
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }
        let mut token = 0;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(&device, token)?;
        Ok((device, context, manager))
    }
}

fn create_texture(device: &ID3D11Device, width: u32, height: u32, format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT, bind: u32) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind,
        ..Default::default()
    };
    let mut tex = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex))? };
    Ok(tex.unwrap())
}

fn encode_aac_offline(samples: &[[f32; 2]], kbps: u32) -> Result<Vec<Packet>> {
    let (encoder, _, out_size) = aac_encoder(kbps)?;
    let mut packets = Vec::new();
    let chunk_frames = 1024usize;
    let mut pts = 0i64;
    let chunk_dur = (chunk_frames as i64) * SECOND / RATE as i64;

    unsafe {
        for chunk in samples.chunks(chunk_frames) {
            let mut pcm = Vec::with_capacity(chunk_frames * 2);
            for frame in chunk {
                pcm.push((frame[0].clamp(-1.0, 1.0) * 32767.0) as i16);
                pcm.push((frame[1].clamp(-1.0, 1.0) * 32767.0) as i16);
            }
            while pcm.len() < chunk_frames * 2 {
                pcm.push(0);
            }
            let byte_len = (pcm.len() * 2) as u32;
            let buffer = MFCreateMemoryBuffer(byte_len)?;
            let mut dst = std::ptr::null_mut();
            buffer.Lock(&mut dst, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, dst, byte_len as usize);
            buffer.Unlock()?;
            buffer.SetCurrentLength(byte_len)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(chunk_dur)?;
            pts += chunk_dur;
            encoder.ProcessInput(0, &sample, 0)?;
            drain_aac(&encoder, out_size, &mut packets)?;
        }
        let _ = encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
        let _ = encoder.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        drain_aac(&encoder, out_size, &mut packets)?;
    }
    Ok(packets)
}

unsafe fn drain_aac(encoder: &IMFTransform, out_size: u32, packets: &mut Vec<Packet>) -> Result<()> {
    unsafe {
        loop {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(out_size.max(4096))?)?;
            let mut out = MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(Some(sample)), dwStatus: 0, pEvents: ManuallyDrop::new(None) };
            let mut status = 0;
            let res = encoder.ProcessOutput(0, std::slice::from_mut(&mut out), &mut status);
            let sample = ManuallyDrop::take(&mut out.pSample);
            ManuallyDrop::drop(&mut out.pEvents);
            match res {
                Ok(()) => {
                    if let Some(sample) = sample {
                        let data = bytes(&sample)?;
                        let pts = sample.GetSampleTime().unwrap_or(0);
                        let duration = sample.GetSampleDuration().unwrap_or(1024 * SECOND / RATE as i64);
                        packets.push(Packet { track: Track::Audio(0), pts, duration, key: true, data: data.into() });
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                Err(_) => break,
            }
        }
        Ok(())
    }
}

fn write_wav(path: &Path, samples: &[[f32; 2]]) -> std::io::Result<()> {
    let mut f = File::create(path)?;
    let data_bytes = (samples.len() * 4) as u32;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_bytes).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&2u16.to_le_bytes())?; // stereo
    f.write_all(&RATE.to_le_bytes())?;
    f.write_all(&(RATE * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;
    for s in samples {
        let l = (s[0].clamp(-1.0, 1.0) * 32767.0) as i16;
        let r = (s[1].clamp(-1.0, 1.0) * 32767.0) as i16;
        f.write_all(&l.to_le_bytes())?;
        f.write_all(&r.to_le_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite_fx::TextOverlay;

    #[test]
    fn export_synthetic_mp4_succeeds() {
        let dir = std::env::temp_dir().join(format!("kaleido-suite-export-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let out = dir.join("test_export.mp4");
        let timeline = TimelineSpec {
            video_clips: Vec::new(),
            audio_clips: Vec::new(),
            text_clips: vec![TextClipSpec { timeline_start: 0.0, duration: 1.0, overlay: TextOverlay::default() }],
        };
        let cfg = ExportConfig {
            output_path: out.clone(),
            include_video: true,
            width: 640,
            height: 360,
            bitrate_kbps: 4000,
            rate_control: RateControl::Vbr,
            codec: Codec::H264,
            format: ExportFormat::Mp4,
            fps: 30,
        };
        let res = export_timeline(&timeline, &cfg, 0.0, |_| {}, Arc::new(AtomicBool::new(false)));
        assert!(res.is_ok(), "export failed: {:?}", res.err());
        let meta = std::fs::metadata(&out).expect("output file missing");
        assert!(meta.len() > 1000, "output file too small: {} bytes", meta.len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
