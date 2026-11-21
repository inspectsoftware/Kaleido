//! Lightweight WASAPI shared-mode audio playback for Suite timeline preview.
//! Keeps a persistent low-latency WASAPI render stream alive while active so
//! pressing Play outputs audio immediately without Windows stream-start fade-in.
use crate::audio::RATE;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
};
use windows::Win32::{
    Media::Audio::*,
    System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
};

struct PlayCmd {
    samples: Arc<[[f32; 2]]>,
    start_frame: usize,
}

enum StreamState {
    Paused,
    Playing { samples: Arc<[[f32; 2]]>, pos: f64 },
}

/// Persistent WASAPI audio output stream for instant-start Suite playback.
pub struct AudioPlayer {
    stop: Arc<AtomicBool>,
    pending: Arc<Mutex<Option<Option<PlayCmd>>>>,
    thread: Option<JoinHandle<()>>,
}

impl AudioPlayer {
    /// Starts the persistent WASAPI output thread and immediately begins playing
    /// `samples` from `start_frame` (pre-filling the first buffer before `Start()`).
    pub fn start(samples: Arc<[[f32; 2]]>, start_frame: usize) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(Mutex::new(None));
        let stop_flag = stop.clone();
        let pending_bg = pending.clone();
        let initial = PlayCmd { samples, start_frame };
        let thread = std::thread::Builder::new()
            .name("kaleido-suite-play".into())
            .spawn(move || {
                let _ = run_playback(initial, &pending_bg, &stop_flag);
            })
            .ok();
        Self { stop, pending, thread }
    }

    /// Immediately switches playback to `samples` at `start_frame` on the already-open stream.
    pub fn play(&self, samples: Arc<[[f32; 2]]>, start_frame: usize) {
        if let Ok(mut guard) = self.pending.lock() {
            *guard = Some(Some(PlayCmd { samples, start_frame }));
        }
    }

    /// Immediately silences playback without tearing down the WASAPI stream.
    pub fn pause(&self) {
        if let Ok(mut guard) = self.pending.lock() {
            *guard = Some(None);
        }
    }

    /// Returns true if the background WASAPI thread is still running.
    pub fn is_alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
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

unsafe fn write_frames(
    ptr: *mut u8,
    frames: usize,
    out_channels: usize,
    bytes_per_sample: usize,
    is_float: bool,
    step: f64,
    state: &mut StreamState,
) {
    unsafe {
        for i in 0..frames {
            let frame = match state {
                StreamState::Paused => [0.0f32, 0.0f32],
                StreamState::Playing { samples, pos } => {
                    let idx = *pos as usize;
                    if idx < samples.len() {
                        let s = samples[idx];
                        *pos += step;
                        s
                    } else {
                        *state = StreamState::Paused;
                        [0.0, 0.0]
                    }
                }
            };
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
        }
    }
}

fn run_playback(
    initial: PlayCmd,
    pending: &Mutex<Option<Option<PlayCmd>>>,
    stop: &AtomicBool,
) -> windows::core::Result<()> {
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

        // Request a low-latency buffer (30 ms) so Play/Pause responds instantaneously.
        let mut default_period = 0i64;
        let mut min_period = 0i64;
        let _ = client.GetDevicePeriod(Some(&mut default_period), Some(&mut min_period));
        let buf_hns = (default_period * 3).clamp(250_000, 400_000);
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, buf_hns, 0, mix_ptr, None);
        CoTaskMemFree(Some(mix_ptr as _));
        init?;

        let buffer_frames = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        let step = RATE as f64 / out_rate as f64;
        let mut state = StreamState::Playing {
            samples: initial.samples,
            pos: initial.start_frame as f64,
        };

        // Pre-fill the buffer BEFORE Start() so Windows Audio Engine outputs audio
        // immediately from frame 0 without ramping out of an empty buffer.
        if buffer_frames > 0 {
            let ptr = render.GetBuffer(buffer_frames)?;
            write_frames(ptr, buffer_frames as usize, out_channels, bytes_per_sample, is_float, step, &mut state);
            render.ReleaseBuffer(buffer_frames, 0)?;
        }
        client.Start()?;

        while !stop.load(Relaxed) {
            if let Ok(mut guard) = pending.lock() {
                if let Some(cmd) = guard.take() {
                    state = match cmd {
                        Some(play) => StreamState::Playing {
                            samples: play.samples,
                            pos: play.start_frame as f64,
                        },
                        None => StreamState::Paused,
                    };
                }
            }
            let padding = client.GetCurrentPadding()?;
            let avail = buffer_frames.saturating_sub(padding) as usize;
            if avail == 0 {
                std::thread::sleep(std::time::Duration::from_millis(3));
                continue;
            }
            let ptr = render.GetBuffer(avail as u32)?;
            write_frames(ptr, avail, out_channels, bytes_per_sample, is_float, step, &mut state);
            render.ReleaseBuffer(avail as u32, 0)?;
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        let _ = client.Stop();
        Ok(())
    }
}
