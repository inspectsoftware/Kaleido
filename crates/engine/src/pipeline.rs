//! The engine thread: one loop that captures, converts, encodes and hands the
//! packets to the replay buffer and the recording.
use crate::{
    Command, Event, Preview, Quality, Settings, Snapshot,
    capture::{self, Capture},
    convert::Converter,
    encode::Encoder,
    mux::Mux,
    replay::{Packet, ReplayBuffer, SECOND, Track},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, TryRecvError},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::E_ACCESSDENIED,
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, DXGI_ERROR_UNSUPPORTED},
        },
        Media::{MediaFoundation::*, timeBeginPeriod, timeEndPeriod},
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx},
            SystemInformation::GetLocalTime,
        },
    },
    core::{Error, Result},
};

/// Textures the encoder may still be reading. With low-latency encoding it holds
/// one or two at a time; sixteen leaves a wide margin.
const RING: usize = 16;
/// The most memory instant replay may use. Past this it keeps less time.
const REPLAY_BUDGET: usize = 2 << 30;
/// The preview is at most this large, whatever the display is.
const PREVIEW: (u32, u32) = (1280, 720);

pub(crate) struct Shared {
    pub snapshot: Mutex<Snapshot>,
    pub events: Mutex<Vec<Event>>,
    pub preview: Mutex<Option<Arc<Preview>>>,
    pub preview_asked: Mutex<Instant>,
}

impl Shared {
    fn emit(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
    fn fail(&self, text: impl Into<String>) {
        self.emit(Event::Failed(text.into()));
    }
    fn problem(&self, text: Option<String>) {
        let mut snapshot = self.snapshot.lock().unwrap();
        // Nothing is running, so nothing else in the snapshot is true any more.
        *snapshot = Snapshot { problem: text, fps_history: std::mem::take(&mut snapshot.fps_history), ..Default::default() };
    }
}

pub(crate) enum Message {
    Command(Command),
    Quit,
}

/// The settings that cannot change while the pipeline runs.
type VideoKey = (usize, Option<u32>, u32, Quality);

fn video_key(settings: &Settings) -> VideoKey {
    (settings.source, settings.height, settings.fps, settings.quality)
}

pub(crate) fn run(inbox: Receiver<Message>, shared: Arc<Shared>, mut settings: Settings) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            return shared.problem(Some(format!("Media Foundation did not start: {}", e.message())));
        }
        // Without this, waits are rounded up to 15.6 ms and frames come unevenly.
        timeBeginPeriod(1);
    }
    let mut pipeline: Option<Pipeline> = None;
    // Threads still writing a file. They are joined before the engine ends.
    let mut writers: Vec<JoinHandle<()>> = Vec::new();
    let mut retry = Instant::now();
    'engine: loop {
        loop {
            match inbox.try_recv() {
                Ok(Message::Command(Command::Apply(new))) => {
                    settings = new;
                    if let Some(running) = &mut pipeline {
                        running.set_replay(&settings);
                    }
                }
                Ok(Message::Command(command)) => match &mut pipeline {
                    Some(running) => running.command(command, &settings, &shared, &mut writers),
                    None => shared.fail("Capture is not running yet"),
                },
                Ok(Message::Quit) | Err(TryRecvError::Disconnected) => break 'engine,
                Err(TryRecvError::Empty) => break,
            }
        }
        writers.retain(|writer| !writer.is_finished());

        // A change of source, size, rate or quality needs a new pipeline. It waits
        // for the recording to end, so one file never mixes two formats.
        if pipeline.as_ref().is_some_and(|p| p.key != video_key(&settings) && p.recording.is_none()) {
            pipeline = None;
        }
        let Some(running) = &mut pipeline else {
            if Instant::now() < retry {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            match Pipeline::open(&settings) {
                Ok(opened) => pipeline = Some(opened),
                Err(e) => {
                    shared.problem(Some(explain(&e)));
                    retry = Instant::now() + Duration::from_secs(1);
                }
            }
            continue;
        };
        if let Err(e) = running.tick(&settings, &shared) {
            // The display changed mode, the GPU reset, or the encoder gave up.
            // Save what was recorded, say why, and start again.
            running.stop_recording(&shared, &mut writers);
            pipeline = None;
            shared.problem(Some(explain(&e)));
            retry = Instant::now() + Duration::from_millis(500);
        }
    }
    if let Some(mut running) = pipeline {
        running.stop_recording(&shared, &mut writers);
    }
    for writer in writers {
        let _ = writer.join();
    }
    unsafe {
        timeEndPeriod(1);
        let _ = MFShutdown();
    }
}

struct Recording {
    /// Opened when the first keyframe arrives: the file must start with one.
    mux: Option<Mux>,
    path: PathBuf,
    since: Instant,
}

/// Half a second of measurements, turned into the numbers the snapshot shows.
#[derive(Default)]
struct Window {
    frames: u32,
    bytes: usize,
    ticks: u32,
    convert: Duration,
    write: Duration,
}

struct Pipeline {
    key: VideoKey,
    name: String,
    refresh: u32,
    capture: Capture,
    manager: IMFDXGIDeviceManager,
    output: (u32, u32),
    fps: u32,
    bitrate: u32,
    to_encoder: Converter,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    to_preview: Converter,
    preview: (ID3D11Texture2D, ID3D11VideoProcessorOutputView),
    preview_staging: ID3D11Texture2D,
    encoder: Option<Encoder>,
    /// The encoder has taken a frame: from here on a refused frame is a dropped one.
    feeding: bool,
    replay: Option<ReplayBuffer>,
    recording: Option<Recording>,
    epoch: Instant,
    tick: u64,
    packets: Vec<Packet>,
    window: Window,
    window_start: Instant,
    shown: Snapshot,
}

impl Pipeline {
    fn open(settings: &Settings) -> Result<Self> {
        let displays = capture::displays()?;
        let display = displays.get(settings.source).or(displays.first()).ok_or_else(|| Error::from(DXGI_ERROR_UNSUPPORTED))?;
        let capture = Capture::open(display)?;
        // Encoders want even sizes.
        let (width, height) = (capture.width & !1, capture.height & !1);
        let output = match settings.height {
            Some(target) if target < height => ((width as u64 * target as u64 / height as u64) as u32 & !1, target & !1),
            _ => (width, height),
        };
        let scale = (PREVIEW.0 as f64 / width as f64).min(PREVIEW.1 as f64 / height as f64).min(1.0);
        let small = ((width as f64 * scale) as u32 & !1, (height as f64 * scale) as u32 & !1);
        let fps = settings.fps.clamp(1, 240);
        // Bits per pixel per frame. At 1080p60 this gives about 9, 17 and 35 Mb/s.
        let density = match settings.quality {
            Quality::Low => 0.07,
            Quality::Medium => 0.14,
            Quality::High => 0.28,
        };
        let bitrate = (output.0 as f64 * output.1 as f64 * fps as f64 * density) as u32;

        let (device, context) = (&capture.device, &capture.context);
        let manager = unsafe {
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(device, token)?;
            manager
        };
        let from = (capture.width, capture.height);
        let to_encoder = Converter::new(device, context, &capture.frame, from, output, fps, true)?;
        let mut ring = Vec::new();
        for _ in 0..RING {
            let texture = capture::texture(device, output.0, output.1, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET, 0)?;
            let view = to_encoder.target(&texture)?;
            ring.push((texture, view));
        }
        let to_preview = Converter::new(device, context, &capture.frame, from, small, fps, false)?;
        let preview = capture::texture(device, small.0, small.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, 0)?;
        let preview_view = to_preview.target(&preview)?;
        let preview_staging = capture::staging_like(device, &preview)?;

        let mut pipeline = Self {
            key: video_key(settings),
            name: display.name.clone(),
            refresh: display.refresh,
            capture,
            manager,
            output,
            fps,
            bitrate,
            to_encoder,
            ring,
            to_preview,
            preview: (preview, preview_view),
            preview_staging,
            encoder: None,
            feeding: false,
            replay: None,
            recording: None,
            epoch: Instant::now(),
            tick: 0,
            packets: Vec::new(),
            window: Window::default(),
            window_start: Instant::now(),
            shown: Snapshot::default(),
        };
        pipeline.set_replay(settings);
        Ok(pipeline)
    }

    fn set_replay(&mut self, settings: &Settings) {
        match (settings.replay, &mut self.replay) {
            (Some(keep), Some(buffer)) => buffer.set_keep(keep),
            (Some(keep), None) => self.replay = Some(ReplayBuffer::new(keep, REPLAY_BUDGET)),
            (None, _) => self.replay = None,
        }
    }

    /// One frame: wait for its moment, then capture, convert, encode, route.
    fn tick(&mut self, settings: &Settings, shared: &Arc<Shared>) -> Result<()> {
        let period = Duration::from_secs_f64(1.0 / self.fps as f64);
        let deadline = self.epoch + period.mul_f64(self.tick as f64);
        // Waiting on the display paces the loop and keeps the newest image at hand.
        // The waits are short so the encoder is looked at every couple of
        // milliseconds: it only says "next frame, please" after its last output
        // was collected, and a late look means a refused frame.
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            self.capture.poll(left.min(Duration::from_millis(2)))?;
            if let Some(encoder) = &mut self.encoder {
                encoder.poll(&mut self.packets)?;
            }
            if left < Duration::from_millis(1) {
                break;
            }
        }

        let convert_started = Instant::now();
        self.capture.compose(settings.cursor);
        // Half rate is plenty for the preview, and only while a window shows it.
        let watched = shared.preview_asked.lock().unwrap().elapsed() < Duration::from_secs(1);
        if watched && (self.fps < 50 || self.tick % 2 == 0) {
            self.to_preview.convert(&self.preview.1)?;
            let (width, height, rgba) = capture::read_rgba(&self.capture.context, &self.preview_staging, &self.preview.0)?;
            *shared.preview.lock().unwrap() = Some(Arc::new(Preview { serial: self.tick, width, height, rgba }));
        }

        // The encoder runs only while something wants its packets.
        if self.replay.is_none() && self.recording.is_none() {
            self.encoder = None;
            self.feeding = false;
        } else {
            if self.encoder.is_none() {
                self.encoder = Some(Encoder::new(&self.manager, self.output, self.fps, self.bitrate)?);
            }
            let encoder = self.encoder.as_mut().unwrap();
            encoder.poll(&mut self.packets)?;
            let (texture, view) = &self.ring[self.tick as usize % RING];
            self.to_encoder.convert(view)?;
            let pts = self.tick as i64 * SECOND / self.fps as i64;
            if encoder.push(texture, pts, SECOND / self.fps as i64)? {
                self.feeding = true;
            } else if self.feeding {
                self.shown.dropped += 1;
            }
            encoder.poll(&mut self.packets)?;
        }
        self.window.convert += convert_started.elapsed();

        let write_started = Instant::now();
        for packet in std::mem::take(&mut self.packets) {
            self.window.frames += 1;
            self.window.bytes += packet.data.len();
            if let Some(recording) = &mut self.recording {
                if let Err(e) = Self::write(recording, &packet, self.encoder.as_ref()) {
                    // Most likely the disk: keep capturing, give up on this file.
                    shared.fail(format!("Recording stopped: {}", e.message()));
                    self.recording = None;
                }
            }
            if let Some(replay) = &mut self.replay {
                replay.push(packet);
            }
        }
        self.window.write += write_started.elapsed();
        self.window.ticks += 1;
        self.publish(shared);

        // If the loop fell behind, skip the missed frames instead of chasing them.
        let now = (self.epoch.elapsed().as_secs_f64() * self.fps as f64) as u64;
        if now > self.tick + 1 && self.feeding {
            self.shown.dropped += now - self.tick - 1;
        }
        self.tick = (self.tick + 1).max(now);
        Ok(())
    }

    fn write(recording: &mut Recording, packet: &Packet, encoder: Option<&Encoder>) -> Result<()> {
        if recording.mux.is_none() && packet.track == Track::Video && packet.key {
            if let Some(kind) = encoder.and_then(|e| e.stream_type()) {
                recording.mux = Some(Mux::create(&recording.path, &kind, None, true)?);
            }
        }
        match &mut recording.mux {
            Some(mux) => mux.write(packet),
            None => Ok(()),
        }
    }

    fn publish(&mut self, shared: &Shared) {
        let elapsed = self.window_start.elapsed();
        if elapsed >= Duration::from_millis(500) {
            let window = std::mem::take(&mut self.window);
            let ticks = window.ticks.max(1) as f32;
            self.shown.convert_ms = window.convert.as_secs_f32() * 1000.0 / ticks;
            self.shown.write_ms = window.write.as_secs_f32() * 1000.0 / ticks;
            self.shown.megabits = window.bytes as f32 * 8.0 / 1e6 / elapsed.as_secs_f32();
            self.shown.encoded_fps = window.frames as f32 / elapsed.as_secs_f32();
            self.shown.fps_history.push(self.shown.encoded_fps);
            let extra = self.shown.fps_history.len().saturating_sub(120);
            self.shown.fps_history.drain(..extra);
            self.window_start = Instant::now();
        }
        self.shown.source = self.name.clone();
        self.shown.input = (self.capture.width, self.capture.height);
        self.shown.refresh = self.refresh;
        self.shown.output = self.output;
        self.shown.fps = self.fps;
        self.shown.encoder = self.encoder.as_ref().map_or(String::new(), |e| e.name.clone());
        self.shown.encode_ms = self.encoder.as_ref().map_or(0.0, |e| e.latency * 1000.0);
        self.shown.recording = self.recording.as_ref().map(|r| r.since.elapsed());
        self.shown.replay = self.replay.as_ref().map(|r| (r.kept(), r.bytes()));
        *shared.snapshot.lock().unwrap() = self.shown.clone();
    }

    fn command(&mut self, command: Command, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        match command {
            Command::Record(true) if self.recording.is_none() => match file(&settings.folder, "", "mp4") {
                Ok(path) => {
                    self.recording = Some(Recording { mux: None, path, since: Instant::now() });
                    // Start the file now instead of at the next regular keyframe.
                    if let Some(encoder) = &self.encoder {
                        encoder.force_keyframe();
                    }
                }
                Err(e) => shared.fail(format!("Cannot record to {}: {e}", settings.folder.display())),
            },
            Command::Record(false) => self.stop_recording(shared, writers),
            Command::SaveClip { last } => self.save_clip(last, settings, shared, writers),
            Command::Screenshot => self.screenshot(settings, shared, writers),
            Command::Record(true) | Command::Apply(_) => {}
        }
    }

    fn stop_recording(&mut self, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        let Some(recording) = self.recording.take() else { return };
        let Some(mux) = recording.mux else {
            return shared.fail("The recording was too short to save");
        };
        let shared = shared.clone();
        // Completing a long file can take a moment; do not hold up the capture.
        writers.push(std::thread::spawn(move || match mux.finish() {
            Ok(()) => shared.emit(Event::RecordingSaved(recording.path)),
            Err(e) => shared.fail(format!("The recording could not be completed: {}", e.message())),
        }));
    }

    fn save_clip(&mut self, last: Duration, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        let Some(replay) = &self.replay else {
            return shared.fail("Instant replay is off");
        };
        let packets = replay.last(last);
        let kind = self.encoder.as_ref().and_then(|e| e.stream_type());
        let (Some(kind), false) = (kind, packets.is_empty()) else {
            return shared.fail("Instant replay has nothing to save yet");
        };
        let path = match file(&settings.folder, "Clip ", "mp4") {
            Ok(path) => path,
            Err(e) => return shared.fail(format!("Cannot save to {}: {e}", settings.folder.display())),
        };
        // The packets are shared with the buffer, not copied, so this is instant
        // and the file is written off the capture thread.
        let (shared, kind) = (shared.clone(), SendType(kind));
        writers.push(std::thread::spawn(move || {
            let kind = kind;
            let written = (|| {
                unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
                let mut mux = Mux::create(&path, &kind.0, None, false)?;
                for packet in &packets {
                    mux.write(packet)?;
                }
                mux.finish()
            })();
            match written {
                Ok(()) => shared.emit(Event::ClipSaved(path)),
                Err(e) => shared.fail(format!("The clip could not be saved: {}", e.message())),
            }
        }));
    }

    fn screenshot(&mut self, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        let picture = capture::staging_like(&self.capture.device, &self.capture.frame).and_then(|staging| capture::read_rgba(&self.capture.context, &staging, &self.capture.frame));
        let (width, height, rgba) = match picture {
            Ok(picture) => picture,
            Err(e) => return shared.fail(format!("The screenshot could not be taken: {}", e.message())),
        };
        let path = match file(&settings.folder, "Screenshot ", "png") {
            Ok(path) => path,
            Err(e) => return shared.fail(format!("Cannot save to {}: {e}", settings.folder.display())),
        };
        let shared = shared.clone();
        writers.push(std::thread::spawn(move || {
            let written = (|| -> std::result::Result<(), Box<dyn std::error::Error>> {
                let mut encoder = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path)?), width, height);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                encoder.write_header()?.write_image_data(&rgba)?;
                Ok(())
            })();
            match written {
                Ok(()) => shared.emit(Event::ScreenshotSaved(path)),
                Err(e) => shared.fail(format!("The screenshot could not be saved: {e}")),
            }
        }));
    }
}

/// Media types are thread-safe, but the bindings cannot know that.
struct SendType(IMFMediaType);
unsafe impl Send for SendType {}

/// A new file name in `folder` that does not exist yet, stamped with local time.
fn file(folder: &Path, kind: &str, extension: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let t = unsafe { GetLocalTime() };
    let stem = format!("Glassview {kind}{:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    let names = (1..).map(|n| if n == 1 { format!("{stem}.{extension}") } else { format!("{stem} ({n}).{extension}") });
    Ok(names.map(|name| folder.join(name)).find(|path| !path.exists()).unwrap())
}

/// Says in the user's terms why capture could not run.
fn explain(error: &Error) -> String {
    let code = error.code();
    if code == DXGI_ERROR_UNSUPPORTED {
        "This display cannot be captured: Windows does not offer Desktop Duplication for it here".to_owned()
    } else if code == E_ACCESSDENIED {
        "Windows is showing a protected screen. Capture resumes when it is gone".to_owned()
    } else if code == MF_E_TOPO_CODEC_NOT_FOUND {
        "No hardware H.264 encoder was found for this display's graphics card".to_owned()
    } else {
        format!("Capture stopped: {} ({code:?})", error.message())
    }
}
