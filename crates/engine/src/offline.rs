use crate::{
    audio::{RATE, aac_encoder},
    convert::Converter,
    encode::{Codec, Encoder, RateControl, bytes},
    fmp4::{Container, Fmp4, VideoFormat},
    reader::media_foundation,
    replay::{Packet, SECOND, Track},
};
use std::{
    collections::VecDeque,
    fs::File,
    mem::ManuallyDrop,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0},
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
        },
        Media::MediaFoundation::*,
    },
    core::{Interface, Result},
};

/// Writes a video from pictures made in memory, with a hardware encoder on any
/// GPU that has one, into an MP4 or MOV file.
///
/// The file is written as the pictures come, so memory stays the same however
/// long the video is. Only [`OfflineVideo::finish`] completes it: dropping an
/// `OfflineVideo` unfinished deletes the file it created.
pub struct OfflineVideo {
    _device: ID3D11Device,
    context: ID3D11DeviceContext,
    encoder: Encoder,
    converter: Converter,
    bgra: ID3D11Texture2D,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    bgra_buf: Vec<u8>,
    size: (u32, u32),
    frames: i64,
    frame_dur: i64,
    video: Vec<Packet>,
    output: Output,
}

impl OfflineVideo {
    /// Creates the file at `path` and gets ready to write it. Err if a file is
    /// already there: it is never replaced. `size` must be even and not zero in
    /// both directions. `fps` is held to 1..=240 and the bit rate to at least
    /// 200 kb/s. `sound` is 48 kHz stereo ([`crate::SAMPLE_RATE`]); the file has
    /// an AAC track only when it is not silent.
    #[allow(clippy::too_many_arguments)]
    pub fn create(path: &Path, container: Container, codec: Codec, size: (u32, u32), fps: u32, bitrate_kbps: u32, rate_control: RateControl, sound: &[[f32; 2]]) -> std::result::Result<Self, String> {
        Self::create_with_audio_kbps(path, container, codec, size, fps, bitrate_kbps, rate_control, sound, 192)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_with_audio_kbps(path: &Path, container: Container, codec: Codec, size: (u32, u32), fps: u32, bitrate_kbps: u32, rate_control: RateControl, sound: &[[f32; 2]], audio_kbps: u32) -> std::result::Result<Self, String> {
        let (width, height) = size;
        if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 {
            return Err(format!("The video size {width}×{height} must be even and not zero."));
        }
        let mut output = Output::claim(path, container)?;
        media_foundation();
        let fps = fps.clamp(1, 240);
        let bitrate_bps = bitrate_kbps.max(200) * 1000;

        let has_sound = sound.iter().any(|s| s[0].abs() > 1e-6 || s[1].abs() > 1e-6);
        if has_sound {
            output.audio = encode_aac_offline(sound, audio_kbps).map_err(|e| format!("Audio encode failed: {}", e.message()))?.into();
        }

        let (device, context, encoder) = create_encoder_on_any_gpu(codec, size, fps, bitrate_bps, rate_control)?;
        let bgra = create_texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET.0 as u32)
            .map_err(|e| format!("Texture creation failed: {}", e.message()))?;
        let converter = Converter::new(&device, &context, &bgra, size, None, size, fps, true).map_err(|e| format!("Video converter init failed: {}", e.message()))?;
        let mut ring = Vec::with_capacity(4);
        for _ in 0..4 {
            let tex = create_texture(&device, width, height, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET.0 as u32)
                .map_err(|e| format!("NV12 texture creation failed: {}", e.message()))?;
            let view = converter.target(&tex).map_err(|e| format!("Converter target failed: {}", e.message()))?;
            ring.push((tex, view));
        }
        Ok(Self {
            _device: device,
            context,
            encoder,
            converter,
            bgra,
            ring,
            bgra_buf: vec![0; (width * height * 4) as usize],
            size,
            frames: 0,
            frame_dur: SECOND / fps as i64,
            video: Vec::new(),
            output,
        })
    }

    /// Adds the next picture: `size` RGBA, top row first. Its alpha is ignored.
    pub fn push(&mut self, rgba: &[u8]) -> std::result::Result<(), String> {
        if rgba.len() != self.bgra_buf.len() {
            return Err(format!("A picture of {} bytes does not fit {}×{}.", rgba.len(), self.size.0, self.size.1));
        }
        for (src, dst) in rgba.chunks_exact(4).zip(self.bgra_buf.chunks_exact_mut(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }
        unsafe {
            self.context.UpdateSubresource(&self.bgra, 0, None, self.bgra_buf.as_ptr() as _, self.size.0 * 4, 0);
        }
        let (nv12, view) = &self.ring[self.frames as usize % self.ring.len()];
        self.converter.convert(view).map_err(|e| format!("Frame convert failed: {}", e.message()))?;
        self.encoder.push_sync(nv12, self.frames * self.frame_dur, self.frame_dur).map_err(|e| format!("Encode failed: {}", e.message()))?;
        self.encoder.poll(&mut self.video).map_err(|e| format!("Encode poll failed: {}", e.message()))?;
        self.frames += 1;
        self.output.write(&mut self.video, || self.encoder.format())
    }

    /// Encodes the pictures still in the encoder, writes the rest of the sound
    /// and completes the file. On Err the file is deleted.
    pub fn finish(mut self) -> std::result::Result<(), String> {
        self.encoder.drain(&mut self.video).map_err(|e| format!("Encode drain failed: {}", e.message()))?;
        self.output.write(&mut self.video, || self.encoder.format())?;
        self.output.finish()
    }
}

enum Stage {
    Opened(File),
    Writing(Fmp4),
    Broken,
    Finished,
}

struct Output {
    path: PathBuf,
    container: Container,
    stage: Stage,
    audio: VecDeque<Packet>,
}

impl Output {
    fn claim(path: &Path, container: Container) -> std::result::Result<Self, String> {
        let file = File::options().write(true).create_new(true).open(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!("{} already exists.", path.display()),
            _ => format!("Could not create output file: {e}"),
        })?;
        Ok(Self { path: path.to_path_buf(), container, stage: Stage::Opened(file), audio: VecDeque::new() })
    }

    fn write(&mut self, video: &mut Vec<Packet>, format: impl FnOnce() -> Option<VideoFormat>) -> std::result::Result<(), String> {
        if let Stage::Opened(_) = self.stage {
            let Some(format) = format() else { return Ok(()) };
            let Stage::Opened(file) = std::mem::replace(&mut self.stage, Stage::Broken) else { unreachable!() };
            let names: Vec<String> = if self.audio.is_empty() { Vec::new() } else { vec!["Audio".to_owned()] };
            self.stage = Stage::Writing(Fmp4::start(file, self.container, &format, &names).map_err(|e| format!("Could not write output file: {e}"))?);
        }
        let Stage::Writing(writer) = &mut self.stage else { return Err("The output file is no longer being written.".to_owned()) };
        for picture in video.drain(..) {
            while let Some(sound) = self.audio.front().filter(|sound| sound.pts < picture.pts) {
                writer.write(sound).map_err(|e| format!("Write error: {e}"))?;
                self.audio.pop_front();
            }
            writer.write(&picture).map_err(|e| format!("Write error: {e}"))?;
        }
        Ok(())
    }

    fn finish(&mut self) -> std::result::Result<(), String> {
        let Stage::Writing(mut writer) = std::mem::replace(&mut self.stage, Stage::Broken) else { return Err("Encoder produced no frames.".to_owned()) };
        for sound in self.audio.drain(..) {
            writer.write(&sound).map_err(|e| format!("Write error: {e}"))?;
        }
        writer.finish().map_err(|e| format!("Finalize error: {e}"))?;
        self.stage = Stage::Finished;
        Ok(())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if !matches!(self.stage, Stage::Finished) {
            self.stage = Stage::Broken;
            let _ = std::fs::remove_file(&self.path);
        }
    }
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

fn create_texture(device: &ID3D11Device, width: u32, height: u32, format: DXGI_FORMAT, bind: u32) -> Result<ID3D11Texture2D> {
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
