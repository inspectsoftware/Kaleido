//! A source recorded beside the main one: another display, a window. Each runs
//! on a thread of its own, with its own capture on the graphics card that
//! drives it, its own hardware encoder, replay buffer and recording. Nothing is
//! drawn on it but the pointer: alerts, the output window, the stream, the
//! preview and screenshots are the main source's.
//!
//! Its sound is not captured again. The main source's sound packets are handed
//! to it as they are made, so every file of one recording or clip carries the
//! same tracks, timed on the one clock (decision 6), and each plays on its own.
//! A card runs only so many encoders: an extra source asks for its own only
//! once the main source has one, and gives it back if the main source cannot
//! get one.
use crate::{
    Event, ExtraSource, Settings, SourceState,
    audio::Layout,
    capture::{self, Capture},
    convert::Converter,
    encode::{Codec, Encoder},
    pipeline::{self, Formats, RING, REPLAY_MEMORY, Recording, Shared, Window},
    replay::{Packet, ReplayBuffer, SECOND, Track},
    Quality,
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering::Relaxed},
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Graphics::Direct3D11::{ID3D11Texture2D, ID3D11VideoProcessorOutputView},
        Media::MediaFoundation::IMFDXGIDeviceManager,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
    },
    core::{Error, Result},
};

/// What the engine loop tells an extra source.
pub(crate) enum ToExtra {
    Apply(Box<Settings>, ExtraSource),
    /// The main source's sound packets of one frame.
    Heard(Vec<Packet>),
    /// Recording's own sound, when recording has a profile of its own: for the recordings only.
    HeardRecord(Vec<Packet>),
    /// Record to this file, or stop recording.
    Record(Option<PathBuf>),
    Pause(bool),
    /// Save the replay buffer from this stream time on, to this file.
    Clip { from: i64, path: PathBuf },
    /// A bookmark at this stream time.
    Mark(i64),
}

/// How long an extra source that was refused an encoder waits before it asks again.
const ENCODER_RETRY: Duration = Duration::from_secs(10);

/// The engine loop's hold on an extra source's thread.
pub(crate) struct Extra {
    pub source: ExtraSource,
    to: Option<Sender<ToExtra>>,
    /// What it says about itself, for the snapshot.
    pub state: Arc<Mutex<SourceState>>,
    /// Where its replay buffer's newest picture ends, in stream time; `i64::MIN` while it holds none.
    end: Arc<AtomicI64>,
    thread: Option<JoinHandle<()>>,
}

impl Extra {
    pub fn start(settings: Settings, source: ExtraSource, shared: Arc<Shared>, epoch: Instant) -> Self {
        let (to, inbox) = channel();
        let (state, end) = (Arc::new(Mutex::new(SourceState::default())), Arc::new(AtomicI64::new(i64::MIN)));
        let (told, ends) = (state.clone(), end.clone());
        let thread = std::thread::Builder::new().name("kaleido-extra".into()).spawn(move || run(inbox, shared, told, ends, epoch, settings, source)).ok();
        Self { source, to: Some(to), state, end, thread }
    }

    pub fn apply(&mut self, settings: &Settings, source: ExtraSource) {
        self.source = source;
        self.send(ToExtra::Apply(Box::new(settings.clone()), source));
    }

    pub fn send(&self, message: ToExtra) {
        if let Some(to) = &self.to {
            let _ = to.send(message);
        }
    }

    /// What it captures, as its files are to be named.
    pub fn name(&self) -> String {
        self.state.lock().unwrap().name.clone()
    }

    /// It is being captured, and is not recording yet.
    pub fn can_record(&self) -> bool {
        let state = self.state.lock().unwrap();
        !state.name.is_empty() && !state.recording
    }

    /// Where its replay buffer ends, if it holds anything.
    pub fn end(&self) -> Option<i64> {
        Some(self.end.load(Relaxed)).filter(|&end| end != i64::MIN)
    }

    /// Ends it. Its thread completes its files before it ends: the handle is
    /// for joining it without holding up the engine loop meanwhile.
    pub fn stop(mut self) -> Option<JoinHandle<()>> {
        self.to = None;
        self.thread.take()
    }
}

/// The settings an extra source's capture and encoder are built for.
type Fixed = (ExtraSource, Codec, Quality, Option<u32>);

fn fixed(settings: &Settings, source: &ExtraSource) -> Fixed {
    (*source, settings.codec, settings.quality, settings.bitrate)
}

/// The extra source's thread: it opens its capture, and opens it again when
/// it is lost, until the engine loop lets go of it.
fn run(inbox: Receiver<ToExtra>, shared: Arc<Shared>, state: Arc<Mutex<SourceState>>, end: Arc<AtomicI64>, epoch: Instant, mut settings: Settings, mut source: ExtraSource) {
    crate::desktop::ahead_of_others();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut running: Option<Feed> = None;
    let mut writers: Vec<JoinHandle<()>> = Vec::new();
    let mut retry = Instant::now();
    // A recording asked for while capture was down, or cut short by capture
    // starting again: it goes on, in a new file, when capture is back.
    let mut resume = false;
    let say = |problem: String| *state.lock().unwrap() = SourceState { problem: Some(problem), ..Default::default() };
    'thread: loop {
        loop {
            match inbox.try_recv() {
                Ok(ToExtra::Apply(new, wanted)) => {
                    (settings, source) = (*new, wanted);
                    if let Some(feed) = &mut running {
                        pipeline::follow_replay(&mut feed.replay, &settings, feed.bitrate);
                    }
                }
                Ok(ToExtra::Heard(packets)) => {
                    if let Some(feed) = &mut running {
                        feed.hear(packets, &settings, &shared);
                    }
                }
                Ok(ToExtra::HeardRecord(packets)) => {
                    if let Some(feed) = &mut running {
                        for packet in packets {
                            feed.keep(packet, &settings, &shared, true, false);
                        }
                    }
                }
                Ok(ToExtra::Record(Some(path))) => match &mut running {
                    Some(feed) => feed.record(path, &settings, &shared, &mut writers),
                    None => resume = true,
                },
                Ok(ToExtra::Record(None)) => {
                    resume = false;
                    if let Some(feed) = &mut running {
                        feed.recording = None;
                    }
                }
                Ok(ToExtra::Pause(pause)) => {
                    if let Some(feed) = &mut running {
                        feed.pause(pause);
                    }
                }
                Ok(ToExtra::Clip { from, path }) => {
                    if let Some(feed) = &mut running {
                        feed.save_clip(from, path, &settings, &shared, &mut writers);
                    }
                }
                Ok(ToExtra::Mark(at)) => {
                    if let Some(feed) = &mut running {
                        feed.mark(at);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'thread,
            }
        }
        writers.retain(|writer| !writer.is_finished());

        // As with the main source: a change of what is captured, or of its
        // size, rate or codec, waits for the recording to end.
        if running.as_ref().is_some_and(|feed| feed.fixed != fixed(&settings, &source) && feed.recording.is_none()) {
            running = None;
            end.store(i64::MIN, Relaxed);
        }
        let Some(feed) = &mut running else {
            if Instant::now() < retry {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            retry = Instant::now() + Duration::from_secs(1);
            if source.target == settings.source {
                say("It is the main source already".into());
                continue;
            }
            match Feed::open(&settings, source, epoch) {
                Ok(mut opened) => {
                    if std::mem::take(&mut resume) {
                        match pipeline::files(&settings, "", "mp4", &[opened.name.clone()]) {
                            Ok(mut paths) => opened.record(paths.remove(1), &settings, &shared, &mut writers),
                            Err(e) => shared.fail(format!("{}: cannot record to {}: {e}", opened.name, settings.folder.display())),
                        }
                    }
                    running = Some(opened);
                }
                Err(e) => say(pipeline::explain(&e)),
            }
            continue;
        };
        if let Err(e) = feed.tick(&settings, &shared, &state, &end) {
            // The display changed, the window went, the GPU reset: start again.
            if feed.recording.is_some() {
                resume = true;
                shared.fail(format!("{}: capture had to start again, so its recording goes on in a new file", feed.name));
            }
            running = None;
            end.store(i64::MIN, Relaxed);
            say(pipeline::explain(&e));
            retry = Instant::now() + Duration::from_millis(500);
        }
    }
    // Dropping the feed closes its recording's channel; its thread completes the file.
    drop(running);
    for writer in writers {
        let _ = writer.join();
    }
}

/// An extra source while it is being captured.
struct Feed {
    fixed: Fixed,
    name: String,
    capture: Capture,
    manager: IMFDXGIDeviceManager,
    output: (u32, u32),
    fps: u32,
    /// The automatic bit rate for its size and rate. A rate the user set is
    /// the most it may use.
    bitrate: u32,
    to_encoder: Converter,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    encoder: Option<Encoder>,
    /// The encoder is new and has not put out its first picture yet.
    warming: bool,
    /// The graphics card would not give it an encoder: when to ask again, and what to say meanwhile.
    refused: Option<(Instant, String)>,
    replay: Option<ReplayBuffer>,
    /// The tracks of the sound its replay buffer holds.
    heard: Option<(Layout, u32)>,
    recording: Option<Recording>,
    /// The stream times of the bookmarks of the last hour.
    marks: Vec<i64>,
    epoch: Instant,
    tick: u64,
    packets: Vec<Packet>,
    window: Window,
    window_start: Instant,
    encoded_fps: f32,
    published: bool,
}

impl Feed {
    fn open(settings: &Settings, source: ExtraSource, epoch: Instant) -> Result<Self> {
        let (capture, name, _, part) = pipeline::open_capture(source.target)?;
        let (_, output) = pipeline::sizes(&capture, part, source.height);
        let fps = source.fps.clamp(1, 240);
        let manager = pipeline::device_manager(&capture.device)?;
        let to_encoder = Converter::new(&capture.device, &capture.context, &capture.frame, (capture.width, capture.height), part, output, fps, true)?;
        let ring = pipeline::encoder_ring(&capture.device, &to_encoder, output)?;
        let bitrate = pipeline::automatic_bitrate(output, fps, settings.quality);
        let mut feed = Self {
            fixed: fixed(settings, &source),
            name,
            capture,
            manager,
            output,
            fps,
            bitrate,
            to_encoder,
            ring,
            encoder: None,
            warming: false,
            refused: None,
            replay: None,
            heard: None,
            recording: None,
            marks: Vec::new(),
            epoch,
            tick: (epoch.elapsed().as_secs_f64() * fps as f64) as u64,
            packets: Vec::new(),
            window: Window::default(),
            window_start: Instant::now(),
            encoded_fps: 0.0,
            published: false,
        };
        pipeline::follow_replay(&mut feed.replay, settings, feed.bitrate);
        Ok(feed)
    }

    /// One frame: wait for its moment, then capture, convert, encode, keep.
    fn tick(&mut self, settings: &Settings, shared: &Shared, state: &Mutex<SourceState>, end: &AtomicI64) -> Result<()> {
        let period = Duration::from_secs_f64(1.0 / self.fps as f64);
        let deadline = self.epoch + period.mul_f64(self.tick as f64);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            self.capture.poll(left)?;
            if left < Duration::from_millis(1) {
                break;
            }
        }
        let work_started = Instant::now();
        self.capture.compose(settings.cursor, settings.clicks);
        self.encode(settings, shared)?;
        self.window.work += work_started.elapsed();

        for packet in std::mem::take(&mut self.packets) {
            // As in the main pipeline: a new encoder's lone first picture is
            // left out, and the one it goes on with is made a keyframe.
            if self.warming && packet.track == Track::Video {
                self.warming = false;
                if let Some(encoder) = &self.encoder {
                    encoder.force_keyframe();
                }
                continue;
            }
            self.window.frames += 1;
            self.window.bytes += packet.data.len();
            self.keep(packet, settings, shared, true, true);
        }
        end.store(self.replay.as_ref().and_then(ReplayBuffer::end).unwrap_or(i64::MIN), Relaxed);
        self.window.ticks += 1;
        self.publish(state);

        // If the loop fell behind, skip the missed frames instead of chasing them.
        let now = (self.epoch.elapsed().as_secs_f64() * self.fps as f64) as u64;
        self.tick = (self.tick + 1).max(now);
        Ok(())
    }

    /// Hands the frame to the encoder, starting one if something wants its
    /// packets and the graphics card can spare one.
    fn encode(&mut self, settings: &Settings, shared: &Shared) -> Result<()> {
        // The main source matters most: while it cannot get an encoder, this
        // one gives its own back.
        if shared.yield_encoders.load(Relaxed) && self.encoder.is_some() {
            self.encoder = None;
            if self.recording.take().is_some() {
                shared.fail(format!("{}: its recording stopped, to give its encoder to the main source", self.name));
            }
            // Its packets came from that encoder; the next one starts a buffer of its own.
            self.replay = None;
            pipeline::follow_replay(&mut self.replay, settings, self.bitrate);
            self.refused = Some((Instant::now() + ENCODER_RETRY, "Its encoder went to the main source, which could not get one".into()));
        }
        if self.replay.is_none() && self.recording.is_none() {
            self.encoder = None;
            return Ok(());
        }
        if self.encoder.is_none() {
            // Only once the main source has its encoder, so that a card that runs
            // only so many gives the main source one first.
            let main_has_one = (shared.sound.lock().unwrap().is_some() || shared.record_sound.lock().unwrap().is_some()) && !shared.yield_encoders.load(Relaxed);
            if !main_has_one || self.refused.as_ref().is_some_and(|(until, _)| Instant::now() < *until) {
                return Ok(());
            }
            // The bit rate was worked out for H.264; a thriftier codec needs less.
            let rate = |codec: Codec| {
                let thrifty = (self.bitrate as f64 * codec.thrift()) as u32;
                settings.bitrate.map_or(thrifty, |set| set.min(thrifty))
            };
            let started = match Encoder::new(&self.manager, settings.codec, self.output, self.fps, rate(settings.codec)) {
                // Every GPU that encodes at all has H.264.
                Err(_) if settings.codec != Codec::H264 => Encoder::new(&self.manager, Codec::H264, self.output, self.fps, rate(Codec::H264)),
                other => other,
            };
            match started {
                Ok(encoder) => (self.encoder, self.warming, self.refused) = (Some(encoder), true, None),
                Err(e) => {
                    self.refused = Some((Instant::now() + ENCODER_RETRY, refused(&e)));
                    return Ok(());
                }
            }
        }
        let encoder = self.encoder.as_mut().unwrap();
        let (texture, view) = &self.ring[self.tick as usize % RING];
        self.to_encoder.convert(view)?;
        // Sent to the GPU now, or the encoder would wait for it.
        unsafe { self.capture.context.Flush() };
        let pts = self.tick as i64 * SECOND / self.fps as i64;
        encoder.push(texture, pts, SECOND / self.fps as i64)?;
        encoder.poll(&mut self.packets)
    }

    /// Puts a packet into the recording and the replay buffer, as asked.
    fn keep(&mut self, packet: Packet, settings: &Settings, shared: &Shared, to_recording: bool, to_replay: bool) {
        if let (Some(recording), true) = (&mut self.recording, to_recording) {
            if !recording.pass(&packet, || Formats::new(self.encoder.as_ref()?, shared.record_sound.lock().unwrap().as_ref().or(shared.sound.lock().unwrap().as_ref()))) {
                self.recording = None;
            }
        }
        if let (Some(replay), true) = (&mut self.replay, to_replay) {
            if let Err(e) = replay.push(packet) {
                shared.fail(format!("{}: instant replay could not write its temporary files ({e}). It now keeps what fits in memory", self.name));
                self.replay = Some(ReplayBuffer::new(settings.replay.unwrap_or_default(), REPLAY_MEMORY as usize));
            }
        }
    }

    /// The main source's sound of one frame, for this source's files.
    fn hear(&mut self, packets: Vec<Packet>, settings: &Settings, shared: &Shared) {
        // Sound without pictures to go with it is of no use.
        if self.encoder.is_none() {
            return;
        }
        // Other tracks than the buffer holds: it starts afresh, so a clip
        // never mixes the two.
        let kind = shared.sound.lock().unwrap().as_ref().map(|sound| sound.kind.clone());
        if kind.is_some() && kind != self.heard {
            if self.heard.is_some() {
                self.replay = None;
                pipeline::follow_replay(&mut self.replay, settings, self.bitrate);
            }
            self.heard = kind;
        }
        // With recording's own sound running, instant replay's is for the replay buffer only.
        let own = shared.record_sound.lock().unwrap().is_some();
        for packet in packets {
            self.keep(packet, settings, shared, !own, true);
        }
    }

    /// The file is told the formats once the encoder's first keyframe is out:
    /// a clip's, with instant replay's sound.
    fn formats(&self, shared: &Shared) -> Option<Formats> {
        Formats::new(self.encoder.as_ref()?, shared.sound.lock().unwrap().as_ref())
    }

    /// A recording's, with recording's own sound when it has its own.
    fn record_formats(&self, shared: &Shared) -> Option<Formats> {
        Formats::new(self.encoder.as_ref()?, shared.record_sound.lock().unwrap().as_ref().or(shared.sound.lock().unwrap().as_ref()))
    }

    /// The picture as it is now, on its way from the GPU, for a file's
    /// thumbnail. `None` if the settings ask for none.
    fn thumbnail(&self, settings: &Settings) -> Option<capture::Grab> {
        settings.library_data.as_ref()?;
        capture::Grab::of(&self.capture.device, &self.capture.context, &self.capture.frame).ok()
    }

    fn record(&mut self, path: PathBuf, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        if self.recording.is_some() {
            return;
        }
        let mut recording = Recording::open(path, settings, shared, self.thumbnail(settings), Event::AlsoSaved, format!("{}: ", self.name), writers);
        // The replay buffer's sound is recording's only without recording's own.
        if shared.record_sound.lock().unwrap().is_none() {
            recording.lead(self.formats(shared), self.replay.as_ref());
        } else {
            let _ = self.record_formats(shared);
        }
        self.recording = Some(recording);
    }

    fn pause(&mut self, pause: bool) {
        if let (Some(true), Some(encoder)) = (self.recording.as_mut().map(|recording| recording.pause(pause)), &self.encoder) {
            encoder.force_keyframe();
        }
    }

    fn mark(&mut self, at: i64) {
        self.marks.retain(|mark| at - mark < 3600 * SECOND);
        self.marks.push(at);
        if let Some(recording) = &self.recording {
            recording.mark(at);
        }
    }

    fn save_clip(&mut self, from: i64, path: PathBuf, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        let Some(replay) = &self.replay else { return };
        let packets = replay.since(from);
        let (Some(formats), false) = (self.formats(shared), packets.is_empty()) else { return };
        writers.push(pipeline::write_clip(path, packets, formats, settings, shared, self.thumbnail(settings), &self.marks, Event::AlsoSaved, format!("{}: ", self.name)));
    }

    /// Tells the snapshot how it is doing, twice a second.
    fn publish(&mut self, state: &Mutex<SourceState>) {
        let elapsed = self.window_start.elapsed();
        if elapsed >= Duration::from_millis(500) {
            let window = std::mem::take(&mut self.window);
            self.encoded_fps = window.frames as f32 / elapsed.as_secs_f32();
            self.window_start = Instant::now();
        } else if self.published {
            return;
        }
        self.published = true;
        *state.lock().unwrap() = SourceState {
            name: self.name.clone(),
            output: self.output,
            fps: self.fps,
            encoded_fps: self.encoded_fps,
            encoder: self.encoder.as_ref().map_or(String::new(), |encoder| encoder.name.clone()),
            recording: self.recording.is_some(),
            replay: self.replay.as_ref().map(|replay| (replay.kept(), replay.bytes())),
            problem: self.refused.as_ref().map(|(_, why)| why.clone()),
        };
    }
}

/// What to say when the graphics card would not give a source an encoder.
fn refused(error: &Error) -> String {
    format!("The graphics card gave it no encoder ({}): it may run only so many at once. Asked again every 10 seconds", error.message().trim_end_matches(['.', '\r', '\n']))
}
