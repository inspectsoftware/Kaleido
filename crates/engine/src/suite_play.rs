//! Lightweight WASAPI shared-mode audio playback for Suite timeline preview.
use crate::audio::RATE;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
};
use windows::Win32::{
    Media::Audio::*,
    System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
};

/// Plays a 48 kHz stereo `f32` buffer on the default audio output device.
pub struct AudioPlayer {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AudioPlayer {
    pub fn start(samples: Arc<[[f32; 2]]>, start_frame: usize) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("kaleido-suite-play".into())
            .spawn(move || {
                let _ = run_playback(samples, start_frame, &stop_flag);
            })
            .ok();
        Self { stop, thread }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_playback(samples: Arc<[[f32; 2]]>, mut cursor: usize, stop: &AtomicBool) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let mix_ptr = client.GetMixFormat()?;
        let mix = *mix_ptr;
        let out_rate = mix.nSamplesPerSec.max(1);
        let out_channels = mix.nChannels.max(1) as usize;
        let is_float = if mix.wFormatTag == 0xFFFE {
            (*(mix_ptr as *const WAVEFORMATEXTENSIBLE)).SubFormat.data1 == 3
        } else {
            mix.wFormatTag == 3
        };
        let bytes_per_sample = (mix.wBitsPerSample / 8).max(1) as usize;
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, mix_ptr, None);
        CoTaskMemFree(Some(mix_ptr as _));
        init?;

        let buffer_frames = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        client.Start()?;

        let step = RATE as f64 / out_rate as f64;
        let mut pos = cursor as f64;
        while !stop.load(Relaxed) && (pos as usize) < samples.len() {
            let padding = client.GetCurrentPadding()?;
            let avail = buffer_frames.saturating_sub(padding) as usize;
            if avail == 0 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            let ptr = render.GetBuffer(avail as u32)?;
            let mut written = 0usize;
            for i in 0..avail {
                let idx = pos as usize;
                let frame = if idx < samples.len() { samples[idx] } else { [0.0, 0.0] };
                pos += step;
                let base = ptr.add(i * out_channels * bytes_per_sample);
                if is_float && bytes_per_sample == 4 {
                    let out = std::slice::from_raw_parts_mut(base as *mut f32, out_channels);
                    out[0] = frame[0].clamp(-1.0, 1.0);
                    if out_channels > 1 {
                        out[1] = frame[1].clamp(-1.0, 1.0);
                    }
                    for ch in 2..out_channels {
                        out[ch] = 0.0;
                    }
                } else if !is_float && bytes_per_sample == 2 {
                    let out = std::slice::from_raw_parts_mut(base as *mut i16, out_channels);
                    out[0] = (frame[0].clamp(-1.0, 1.0) * 32767.0) as i16;
                    if out_channels > 1 {
                        out[1] = (frame[1].clamp(-1.0, 1.0) * 32767.0) as i16;
                    }
                    for ch in 2..out_channels {
                        out[ch] = 0;
                    }
                }
                written += 1;
                if (pos as usize) >= samples.len() {
                    break;
                }
            }
            cursor = pos as usize;
            let _ = cursor;
            render.ReleaseBuffer(written as u32, 0)?;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = client.Stop();
        Ok(())
    }
}
