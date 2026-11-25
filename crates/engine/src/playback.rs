//! In-app video and audio playback for the Library and Trim view, with audio
//! track soloing so creators can verify multi-track recordings without leaving Kaleido.
use crate::{audio::RATE, probe::is_fragmented_file, reader::Viewer};
use std::{
    mem::ManuallyDrop,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Media::{
            Audio::*,
            MediaFoundation::*,
        },
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, StructuredStorage::PROPVARIANT},
            Variant::VT_I8,
        },
    },
    core::{GUID, HSTRING, Result},
};

/// Maps a logical MP4 audio track index (0 = Mix / first track) to Media
/// Foundation's `IMFSourceReader` audio stream index. Media Foundation lists
/// alternate-group audio tracks in fragmented MP4 files last-first.
pub(crate) fn mf_audio_index(logical: usize, count: usize, fragmented: bool) -> usize {
    if count == 0 {
        return 0;
    }
    let clamped = logical.min(count - 1);
    if fragmented && count > 1 { count - 1 - clamped } else { clamped }
}

/// Snapshot of live playback state read by the UI each frame.
#[derive(Clone)]
pub struct PlaybackState {
    pub playing: bool,
    pub position: Duration,
    pub duration: Duration,
    pub track: usize,
    pub track_names: Vec<String>,
    pub volume: f32,
    pub viewable: bool,
    pub frame: Option<(u64, usize, usize, Vec<u8>)>,
}

enum PlayerCmd {
    Play,
    Pause,
    Seek(Duration),
    SetTrack(usize),
    SetVolume(f32),
    Stop,
}

/// Plays a saved video with synchronized WASAPI audio and selectable audio tracks.
pub struct MediaPlayer {
    path: PathBuf,
    tx: Sender<PlayerCmd>,
    state: Arc<Mutex<PlaybackState>>,
    thread: Option<JoinHandle<()>>,
}

impl MediaPlayer {
    pub fn open(path: &Path, duration: Duration, track_names: Vec<String>) -> Self {
        let (tx, rx) = channel();
        let initial = PlaybackState {
            playing: false,
            position: Duration::ZERO,
            duration,
            track: 0,
            track_names: track_names.clone(),
            volume: 1.0,
            viewable: true,
            frame: None,
        };
        let state = Arc::new(Mutex::new(initial));
        let shared = state.clone();
        let file = path.to_path_buf();
        let thread = std::thread::Builder::new()
            .name("kaleido-play".into())
            .spawn(move || run_player(file, duration, track_names, rx, shared))
            .ok();
        Self { path: path.to_path_buf(), tx, state, thread }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn play(&self) {
        let _ = self.tx.send(PlayerCmd::Play);
    }

    pub fn pause(&self) {
        let _ = self.tx.send(PlayerCmd::Pause);
    }

    pub fn seek(&self, at: Duration) {
        let _ = self.tx.send(PlayerCmd::Seek(at));
    }

    pub fn set_track(&self, track: usize) {
        let _ = self.tx.send(PlayerCmd::SetTrack(track));
    }

    pub fn set_volume(&self, volume: f32) {
        let _ = self.tx.send(PlayerCmd::SetVolume(volume.clamp(0.0, 1.0)));
    }

    pub fn snapshot(&self) -> PlaybackState {
        let guard = self.state.lock().unwrap();
        PlaybackState {
            playing: guard.playing,
            position: guard.position,
            duration: guard.duration,
            track: guard.track,
            track_names: guard.track_names.clone(),
            volume: guard.volume,
            viewable: guard.viewable,
            frame: None,
        }
    }

    /// Takes the newest decoded RGBA video frame if its serial is newer than `last_serial`.
    pub fn take_frame(&self, last_serial: u64) -> Option<(u64, usize, usize, Vec<u8>)> {
        let guard = self.state.lock().unwrap();
        guard.frame.as_ref().filter(|(s, ..)| *s > last_serial).cloned()
    }
}

impl Drop for MediaPlayer {
    fn drop(&mut self) {
        let _ = self.tx.send(PlayerCmd::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct AudioStream {
    reader: IMFSourceReader,
    streams: Vec<u32>,
    active_stream: u32,
    fragmented: bool,
    pending: Vec<[f32; 2]>,
    pending_at: usize,
    eof: bool,
}

impl AudioStream {
    fn open(path: &Path, logical_track: usize) -> Option<Self> {
        crate::reader::media_foundation();
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).ok()?;
            let mut streams = Vec::new();
            for s in 0..64u32 {
                let Ok(mt) = reader.GetNativeMediaType(s, 0) else { break };
                if mt.GetGUID(&MF_MT_MAJOR_TYPE).is_ok_and(|g| g == MFMediaType_Audio) {
                    streams.push(s);
                }
            }
            if streams.is_empty() {
                return None;
            }
            let fragmented = is_fragmented_file(path);
            let mut this = Self { reader, streams, active_stream: 0, fragmented, pending: Vec::new(), pending_at: 0, eof: false };
            this.select(logical_track, Duration::ZERO).ok()?;
            Some(this)
        }
    }

    fn select(&mut self, logical_track: usize, pos: Duration) -> Result<()> {
        let idx = mf_audio_index(logical_track, self.streams.len(), self.fragmented);
        let stream = self.streams[idx];
        unsafe {
            self.reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            self.reader.SetStreamSelection(stream, true)?;
            let mt = MFCreateMediaType()?;
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            mt.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            mt.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
            mt.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 8)?;
            mt.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 8)?;
            self.reader.SetCurrentMediaType(stream, None, &mt)?;
        }
        self.active_stream = stream;
        self.seek(pos);
        Ok(())
    }

    fn seek(&mut self, pos: Duration) {
        self.pending.clear();
        self.pending_at = 0;
        self.eof = false;
        unsafe {
            let _ = self.reader.Flush(self.active_stream);
            let mut var = ManuallyDrop::new(PROPVARIANT::default());
            (*var.Anonymous.Anonymous).vt = VT_I8;
            (*var.Anonymous.Anonymous).Anonymous.hVal = (pos.as_nanos() / 100) as i64;
            let _ = self.reader.SetCurrentPosition(&GUID::zeroed(), &*var);
        }
    }

    fn fill(&mut self, wanted: usize) -> &[[f32; 2]] {
        if self.pending_at > 0 && self.pending_at >= self.pending.len() {
            self.pending.clear();
            self.pending_at = 0;
        }
        while !self.eof && self.pending.len().saturating_sub(self.pending_at) < wanted {
            unsafe {
                let (mut flags, mut sample) = (0u32, None);
                if self.reader.ReadSample(self.active_stream, 0, None, Some(&mut flags), None, Some(&mut sample)).is_err() {
                    self.eof = true;
                    break;
                }
                if let Some(sample) = sample {
                    if let Ok(bytes) = crate::encode::bytes(&sample) {
                        for frame in bytes.chunks_exact(8) {
                            let l = f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
                            let r = f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]);
                            self.pending.push([l, r]);
                        }
                    }
                }
                if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 | MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                    self.eof = true;
                    break;
                }
            }
        }
        let avail = self.pending.len().saturating_sub(self.pending_at).min(wanted);
        &self.pending[self.pending_at..self.pending_at + avail]
    }

    fn consume(&mut self, n: usize) {
        self.pending_at = (self.pending_at + n).min(self.pending.len());
        if self.pending_at > 48_000 {
            self.pending.drain(..self.pending_at);
            self.pending_at = 0;
        }
    }
}

struct AudioOut {
    client: IAudioClient,
    render: IAudioRenderClient,
    buf_frames: u32,
    started: bool,
}

impl AudioOut {
    fn open() -> Option<Self> {
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
            let fmt = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 1_000_000, 0, &fmt, None).ok()?;
            let render: IAudioRenderClient = client.GetService().ok()?;
            let buf_frames = client.GetBufferSize().ok()?;
            Some(Self { client, render, buf_frames, started: false })
        }
    }

    fn start(&mut self) {
        if !self.started {
            unsafe {
                let _ = self.client.Start();
            }
            self.started = true;
        }
    }

    fn stop(&mut self) {
        if self.started {
            unsafe {
                let _ = self.client.Stop();
                let _ = self.client.Reset();
            }
            self.started = false;
        }
    }

    fn pump(&mut self, audio: &mut AudioStream, volume: f32) {
        unsafe {
            let Ok(pad) = self.client.GetCurrentPadding() else { return };
            let free = self.buf_frames.saturating_sub(pad).min(RATE / 20) as usize;
            if free < 128 {
                return;
            }
            let slice = audio.fill(free);
            if slice.is_empty() {
                return;
            }
            let n = slice.len();
            if let Ok(ptr) = self.render.GetBuffer(n as u32) {
                let dst = ptr as *mut [f32; 2];
                for (i, &[l, r]) in slice.iter().enumerate() {
                    *dst.add(i) = [(l * volume).clamp(-1.0, 1.0), (r * volume).clamp(-1.0, 1.0)];
                }
                let _ = self.render.ReleaseBuffer(n as u32, 0);
                audio.consume(n);
            }
        }
    }
}

impl Drop for AudioOut {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_player(path: PathBuf, duration: Duration, mut track_names: Vec<String>, rx: Receiver<PlayerCmd>, shared: Arc<Mutex<PlaybackState>>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut viewer = Viewer::open(&path);
    let mut audio = AudioStream::open(&path, 0);
    let mut out = audio.as_ref().and_then(|_| AudioOut::open());
    if let Some(a) = &audio {
        while track_names.len() < a.streams.len() {
            track_names.push(format!("Track {}", track_names.len() + 1));
        }
    }
    let mut serial = 0u64;
    let first_frame = viewer.as_mut().and_then(|v| v.frame(Duration::ZERO));
    {
        let mut s = shared.lock().unwrap();
        s.track_names = track_names;
        s.viewable = viewer.is_some();
        if let Some((w, h, rgba)) = first_frame {
            serial += 1;
            s.frame = Some((serial, w, h, rgba));
        }
    }

    let mut playing = false;
    let mut pos = Duration::ZERO;
    let mut origin = Instant::now();
    let mut origin_pos = Duration::ZERO;
    let mut volume = 1.0f32;
    let mut track = 0usize;
    let mut last_video = Instant::now() - Duration::from_secs(1);

    loop {
        let mut need_frame = false;
        loop {
            match rx.try_recv() {
                Ok(PlayerCmd::Stop) | Err(TryRecvError::Disconnected) => return,
                Ok(PlayerCmd::Play) => {
                    if !playing {
                        if !duration.is_zero() && pos >= duration.saturating_sub(Duration::from_millis(80)) {
                            pos = Duration::ZERO;
                            if let Some(a) = &mut audio {
                                a.seek(pos);
                            }
                        }
                        playing = true;
                        origin = Instant::now();
                        origin_pos = pos;
                        if let Some(o) = &mut out {
                            o.start();
                        }
                    }
                }
                Ok(PlayerCmd::Pause) => {
                    if playing {
                        pos = origin_pos + origin.elapsed();
                        playing = false;
                        if let Some(o) = &mut out {
                            o.stop();
                        }
                    }
                }
                Ok(PlayerCmd::Seek(at)) => {
                    pos = if duration.is_zero() { at } else { at.min(duration) };
                    origin = Instant::now();
                    origin_pos = pos;
                    if let Some(o) = &mut out {
                        if playing {
                            o.stop();
                            o.start();
                        }
                    }
                    if let Some(a) = &mut audio {
                        a.seek(pos);
                    }
                    need_frame = true;
                }
                Ok(PlayerCmd::SetTrack(t)) => {
                    track = t;
                    if let Some(o) = &mut out {
                        if playing {
                            o.stop();
                            o.start();
                        }
                    }
                    if let Some(a) = &mut audio {
                        let cur = if playing { origin_pos + origin.elapsed() } else { pos };
                        let _ = a.select(t, cur);
                    }
                }
                Ok(PlayerCmd::SetVolume(v)) => volume = v,
                Err(TryRecvError::Empty) => break,
            }
        }

        if playing {
            pos = origin_pos + origin.elapsed();
            if !duration.is_zero() && pos >= duration {
                pos = duration;
                playing = false;
                if let Some(o) = &mut out {
                    o.stop();
                }
            } else {
                if let (Some(a), Some(o)) = (&mut audio, &mut out) {
                    o.pump(a, volume);
                }
                if last_video.elapsed() >= Duration::from_millis(16) {
                    need_frame = true;
                }
            }
        }

        if need_frame {
            last_video = Instant::now();
            if let Some(v) = &mut viewer {
                if let Some((w, h, rgba)) = v.frame_mode(pos, true) {
                    serial += 1;
                    let mut s = shared.lock().unwrap();
                    s.frame = Some((serial, w, h, rgba));
                }
            }
        }

        {
            let mut s = shared.lock().unwrap();
            s.playing = playing;
            s.position = pos;
            s.track = track;
            s.volume = volume;
        }

        if playing {
            std::thread::sleep(Duration::from_millis(6));
        } else {
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(PlayerCmd::Stop) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                Ok(PlayerCmd::Play) => {
                    if !duration.is_zero() && pos >= duration.saturating_sub(Duration::from_millis(80)) {
                        pos = Duration::ZERO;
                        if let Some(a) = &mut audio {
                            a.seek(pos);
                        }
                    }
                    playing = true;
                    origin = Instant::now();
                    origin_pos = pos;
                    if let Some(o) = &mut out {
                        o.start();
                    }
                }
                Ok(PlayerCmd::Pause) => {}
                Ok(PlayerCmd::Seek(at)) => {
                    pos = if duration.is_zero() { at } else { at.min(duration) };
                    origin = Instant::now();
                    origin_pos = pos;
                    if let Some(a) = &mut audio {
                        a.seek(pos);
                    }
                    if let Some(v) = &mut viewer {
                        if let Some((w, h, rgba)) = v.frame(pos) {
                            serial += 1;
                            let mut s = shared.lock().unwrap();
                            s.frame = Some((serial, w, h, rgba));
                            s.position = pos;
                        }
                    }
                }
                Ok(PlayerCmd::SetTrack(t)) => {
                    track = t;
                    if let Some(a) = &mut audio {
                        let _ = a.select(t, pos);
                    }
                }
                Ok(PlayerCmd::SetVolume(v)) => volume = v,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_mp4_maps_logical_tracks_in_reverse_for_mf() {
        assert_eq!(mf_audio_index(0, 5, true), 4, "Mix track 0 is last stream in MF for fmp4");
        assert_eq!(mf_audio_index(1, 5, true), 3);
        assert_eq!(mf_audio_index(4, 5, true), 0);
        assert_eq!(mf_audio_index(0, 5, false), 0, "standard MP4 keeps order");
        assert_eq!(mf_audio_index(0, 1, true), 0, "single track stays 0");
    }
}
