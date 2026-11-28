//! The engine thread: one loop that captures, converts, encodes and hands the
//! packets to the replay buffer and the recording.
use crate::{
    alert::{self, Board},
    Command, Event, Preview, Quality, Resize, Settings, Snapshot, StreamTo, Target,
    audio::{Audio, Layout},
    camera::{CameraFeed, PipDrawer},
    capture::{self, Capture},
    desktop,
    convert::Converter,
    encode::{Codec, Encoder},
    extra::{Extra, ToExtra},
    fmp4::{Fmp4, VideoFormat},
    mux::Mux,
    replay::{self, Packet, ReplayBuffer, SECOND, Track},
    rtmp::{BitrateAdapter, LiveOut},
    sound::{self, Deck},
    stage::{Stage, StageFeed, StageMode, StageWindow},
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, E_HANDLE},
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, DXGI_ERROR_MODE_CHANGE_IN_PROGRESS, DXGI_ERROR_UNSUPPORTED},
        },
        Media::{MediaFoundation::*, timeBeginPeriod, timeEndPeriod},
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx},
            SystemInformation::GetLocalTime,
        },
    },
    core::{Error, HSTRING, Result},
};

/// Textures the encoder may still be reading. With low-latency encoding it holds
/// one or two at a time, and three more may be waiting for it; sixteen leaves a
/// wide margin.
pub(crate) const RING: usize = 16;
/// A replay buffer that would weigh more than this is kept in temporary files
/// instead of in memory.
pub(crate) const REPLAY_MEMORY: u64 = 1 << 30;
/// The disk space a buffer in files must leave free.
const DISK_RESERVE: u64 = 4 << 30;
/// The preview is at most this large, whatever the display is.
const PREVIEW: (u32, u32) = (1280, 720);

pub(crate) struct Shared {
    pub snapshot: Mutex<Snapshot>,
    pub events: Mutex<Vec<Event>>,
    pub preview: Mutex<Option<Arc<Preview>>>,
    pub preview_asked: Mutex<Instant>,
    pub preview_fps: AtomicU32,
    /// The sound every source's files carry, while it runs. There is one sound
    /// capture, the main source's; the extra sources are handed its packets.
    pub sound: Mutex<Option<Sound>>,
    /// What each extra source says about itself, in the order of the settings.
    pub extras: Mutex<Vec<Arc<Mutex<crate::SourceState>>>>,
    /// The main source could not get an encoder: the extra sources give theirs
    /// back, since a graphics card runs only so many at once and the main
    /// source matters most. Cleared when it has one.
    pub yield_encoders: AtomicBool,
    /// Recording's own sound, while it runs: when recording has a profile of
    /// its own, its files carry this instead of `sound`.
    pub record_sound: Mutex<Option<Sound>>,
}

/// The sound tracks as a file writer needs them described.
#[derive(Clone)]
pub(crate) struct Sound {
    pub types: Vec<IMFMediaType>,
    pub names: Vec<String>,
    pub pcm: bool,
    /// Which tracks at which bit rate/format: a buffer that holds packets of other
    /// tracks must start afresh.
    pub kind: (Layout, u32, bool),
}
// Media types are thread-safe, but the bindings cannot know that.
unsafe impl Send for Sound {}

impl Shared {
    pub(crate) fn emit(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
    pub(crate) fn fail(&self, text: impl Into<String>) {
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

/// Which audio tracks the settings ask for.
pub(crate) fn layout(settings: &Settings) -> Layout {
    match (settings.separate_audio, settings.program_tracks, settings.app_tracks.is_empty()) {
        (false, ..) => Layout::Mixed,
        (true, 0, true) => Layout::Separate,
        (true, 0, false) => Layout::Apps(settings.app_tracks.clone()),
        (true, count, _) => Layout::Programs(count),
    }
}

fn apply_audio(mixer: &crate::audio::Mixer, settings: &Settings, enabled: [bool; 2]) {
    for (which, on) in enabled.into_iter().enumerate() {
        mixer.enabled[which].store(on, Relaxed);
        mixer.gain[which].store(settings.gain[which].to_bits(), Relaxed);
    }
    *mixer.voice.lock().unwrap() = settings.voice;
    mixer.auto_bookmark_db.store(settings.auto_bookmark_db.unwrap_or(f32::NAN).to_bits(), Relaxed);
    mixer.ducking_db.store(settings.ducking_db.unwrap_or(f32::NAN).to_bits(), Relaxed);
    *mixer.left_out.lock().unwrap() = settings.left_out.clone();
    *mixer.app_gains.lock().unwrap() = settings.app_gains.clone();
    let mut dirty = false;
    {
        let mut guard = mixer.vst3_plugin.lock().unwrap();
        if *guard != settings.vst3_plugin {
            *guard = settings.vst3_plugin.clone();
            dirty = true;
        }
    }
    let update = |slot: &Mutex<Option<String>>, wanted: &Option<String>, dirty: &mut bool| {
        let mut guard = slot.lock().unwrap();
        if *guard != *wanted {
            *guard = wanted.clone();
            *dirty = true;
        }
    };
    update(&mixer.system_device, &settings.system_device, &mut dirty);
    update(&mixer.mic_device, &settings.mic_device, &mut dirty);
    update(&mixer.extra_input, &settings.extra_input, &mut dirty);
    if mixer.monitor.swap(settings.mic_monitor, Relaxed) != settings.mic_monitor {
        dirty = true;
    }
    if dirty {
        mixer.dirty.store(true, Relaxed);
    }
}

/// A display's name with its new size, after it changed; a window keeps its name.
fn desktop_name(capture: &Capture, was: &str) -> String {
    match was.split_once(" · ") {
        Some((display, _)) if !capture.is_window() && display.starts_with("Display") => format!("{display} · {}×{}", capture.width, capture.height),
        _ => was.to_owned(),
    }
}

/// The video bit rate for a picture size, a frame rate and a quality, in bits a
/// second. At 1080p60 it is about 9, 17 and 35 Mb/s. Up to 60 fps it grows with
/// the frame rate; above that more slowly, because frames that close together
/// differ less: four times the frames (240 fps) get about two and a half times
/// the bits, not four.
pub(crate) fn automatic_bitrate(size: (u32, u32), fps: u32, quality: Quality) -> u32 {
    // Bits per pixel per frame at 60 fps.
    let density = match quality {
        Quality::Low => 0.07,
        Quality::Medium => 0.14,
        Quality::High => 0.28,
        Quality::Lossless => 0.65,
    };
    let frames = if fps <= 60 { fps as f64 } else { 60.0 * (fps as f64 / 60.0).powf(0.65) };
    (size.0 as f64 * size.1 as f64 * frames * density) as u32
}

/// The settings that cannot change while the pipeline runs.
#[derive(PartialEq)]
struct Fixed {
    source: Target,
    height: Option<u32>,
    fps: u32,
    codec: Codec,
    quality: Quality,
    scale_filter: crate::ScaleFilter,
    audio_kilobits: u32,
    pcm_audio: bool,
    layout: Layout,
    bitrate: Option<u32>,
    rate_control: crate::RateControl,
    cfr: bool,
    hdr: bool,
    record: Option<crate::RecordProfile>,
}

fn fixed(settings: &Settings) -> Fixed {
    Fixed {
        source: settings.source,
        height: settings.height,
        fps: settings.fps,
        codec: settings.codec,
        quality: settings.quality,
        scale_filter: settings.scale_filter,
        audio_kilobits: settings.audio_kilobits,
        pcm_audio: settings.pcm_audio,
        layout: layout(settings),
        bitrate: settings.bitrate,
        rate_control: settings.rate_control,
        cfr: settings.cfr,
        hdr: settings.hdr,
        record: settings.record.clone(),
    }
}

/// Frame indices to push for constant frame rate enforcement when advancing from
/// `prev` to `current`. Capped to `max_fill` duplicates on long stalls.
pub(crate) fn cfr_frames(prev: Option<u64>, current: u64, cfr: bool, max_fill: u64) -> Vec<u64> {
    if !cfr {
        return if prev == Some(current) { Vec::new() } else { vec![current] };
    }
    match prev {
        None => vec![current],
        Some(p) if current <= p => Vec::new(),
        Some(p) => {
            let start = (p + 1).max(current.saturating_sub(max_fill.max(1) - 1));
            (start..=current).collect()
        }
    }
}

fn apply_stream_audio(mixer: &crate::audio::Mixer, settings: &Settings, mute_apps: &[String]) {
    apply_audio(mixer, settings, [settings.system_audio, settings.microphone]);
    let mut left_out = settings.left_out.clone();
    for app in mute_apps {
        if !app.is_empty() && !left_out.iter().any(|existing| existing.eq_ignore_ascii_case(app)) {
            left_out.push(app.clone());
        }
    }
    *mixer.left_out.lock().unwrap() = left_out;
}

/// Independent H.264 CBR video + AAC audio encoder for live streaming when local
/// recording/replay uses HEVC/AV1, HDR10, lossless PCM, another resolution/fps/bitrate,
/// or stream-muted apps (VOD-safe audio).
struct StreamOut {
    output: (u32, u32),
    fps: u32,
    bitrate: u32,
    mute_apps: Vec<String>,
    to_encoder: Converter,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    encoder: Encoder,
    audio: Audio,
    warming: bool,
    frame: Option<u64>,
}

/// Returns true when an active recording should rotate to a fresh segment file
/// on this keyframe (zero dropped frames, exact GOP boundary).
pub(crate) fn should_split_segment(first_pts: Option<i64>, packet_pts: i64, key: bool, limit: Option<Duration>) -> bool {
    let (Some(start), Some(limit)) = (first_pts, limit) else { return false };
    let limit_ticks = (limit.as_nanos() / 100) as i64;
    key && limit_ticks > 0 && packet_pts - start >= limit_ticks
}

/// Recording's own encoder, when recording has a profile of its own: the
/// conversion to its size, and while it runs, its encoder and sound.
struct RecordOut {
    output: (u32, u32),
    fps: u32,
    bitrate: u32,
    codec: Codec,
    hdr: bool,
    /// Its sound's tracks, bit rate and PCM flag, for the file's formats.
    kind: (Layout, u32, bool),
    scaler: Option<crate::scaler::GpuScaler>,
    to_encoder: Converter,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    encoder: Option<Encoder>,
    audio: Option<Audio>,
    warming: bool,
    /// The last of its own frames handed to the encoder.
    frame: Option<u64>,
}

impl RecordOut {
    fn formats(&self) -> Option<Formats> {
        Formats::new(self.encoder.as_ref()?, Some(&Sound::of(self.audio.as_ref()?, self.kind.clone())))
    }
}

/// The frame of a `fps` stream that loop tick `tick` of a loop at `loop_fps` falls in.
fn frame_at(tick: u64, fps: u32, loop_fps: u32) -> u64 {
    tick * fps as u64 / loop_fps.max(1) as u64
}

pub(crate) fn run(inbox: Receiver<Message>, shared: Arc<Shared>, mut settings: Settings) {
    desktop::ahead_of_others();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            return shared.problem(Some(format!("Media Foundation did not start: {}", e.message())));
        }
        // Without this, waits are rounded up to 15.6 ms and frames come unevenly.
        timeBeginPeriod(1);
    }
    // The one clock (decision 6): every source's pictures and the sound are
    // timed from this moment, whichever pipeline makes them. So the extra
    // sources' files line up with the main one's, and sound handed from one
    // pipeline to the next goes on where it was.
    let epoch = Instant::now();
    let mut pipeline: Option<Pipeline> = None;
    let mut wanted = fixed(&settings);
    // Threads still writing a file. They are joined before the engine ends.
    let mut writers: Vec<JoinHandle<()>> = Vec::new();
    let mut extras: Vec<Extra> = Vec::new();
    follow_extras(&mut extras, &settings, &shared, epoch, &mut writers);
    let mut retry = Instant::now();
    // A recording that capture's restart cut short: it goes on when capture is back.
    // So does a live stream.
    let mut resume = false;
    let mut resume_stream: Option<StreamTo> = None;
    // Some source is recording: recording's sound runs for its files.
    let mut recording_any = false;
    // The stage window, when it is wanted. It outlives pipelines. What it shows
    // is the pipeline's picture, or the feed's.
    let mut stage: Option<StageWindow> = None;
    let mut stage_mode = StageMode::Off;
    let mut feed: Option<StageFeed> = None;
    // The output window's sound, while it has a window and sound is wanted.
    let mut stage_sound: Option<crate::stage_sound::Player> = None;
    let mut sound_looked = Instant::now();
    // The alert picture on show, for the pipeline and the stage feed to draw.
    let alerts: Board = Board::default();
    // The sound asked for at a hotkey, for the sound thread to mix in.
    let sounds: Deck = Deck::default();
    'engine: loop {
        loop {
            match inbox.try_recv() {
                Ok(Message::Command(Command::Apply(new))) => {
                    settings = new;
                    wanted = fixed(&settings);
                    if let Some(running) = &mut pipeline {
                        running.apply(&settings);
                    }
                    follow_extras(&mut extras, &settings, &shared, epoch, &mut writers);
                }
                Ok(Message::Command(Command::Stage(mode))) => {
                    match (&stage_mode, &mode, &feed) {
                        (old, new, _) if old == new => {}
                        (StageMode::Programs(_), StageMode::Programs(list), Some(running)) => running.set_programs(list.clone()),
                        _ => {
                            // Whatever drew into the window goes before anything else does.
                            if let Some(running) = &mut pipeline {
                                running.stage = None;
                                running.stage_failed = false;
                            }
                            feed = None;
                            if mode == StageMode::Off {
                                stage = None;
                            } else if stage.is_none() {
                                stage = StageWindow::open();
                                if stage.is_none() {
                                    shared.fail("The output window could not be opened");
                                }
                            }
                            if let (StageMode::Programs(list), Some(window)) = (&mode, &stage) {
                                let told = shared.clone();
                                feed = Some(StageFeed::start(window.handle, list.clone(), alerts.clone(), move |why| told.fail(why)));
                            }
                        }
                    }
                    stage_mode = mode;
                }
                Ok(Message::Command(Command::Alert(picture))) => {
                    let told = shared.clone();
                    alert::show(&alerts, picture, move |why| told.fail(why));
                }
                Ok(Message::Command(Command::Sound(played))) => match &pipeline {
                    Some(running) if running.encoder.is_some() => {
                        let told = shared.clone();
                        sound::play(&sounds, played, move |why| told.fail(why));
                    }
                    _ => shared.fail("Nothing is being recorded to play the sound into: turn on instant replay, or record"),
                },
                Ok(Message::Command(Command::StageShow(pick))) => match &feed {
                    Some(running) => running.pin(pick),
                    None => shared.fail("To pick what the output window shows, set it to show listed programs"),
                },
                // Every source records, each to a file of its own under one time stamp.
                Ok(Message::Command(Command::Record(true))) => {
                    let main = settings.main_roles.record && pipeline.as_ref().is_none_or(|running| running.recording.is_none());
                    let joining: Vec<&Extra> = extras.iter().filter(|extra| extra.source.roles.record && extra.can_record()).collect();
                    recording_any |= main || !joining.is_empty();
                    if !main && joining.is_empty() {
                        continue;
                    }
                    let names: Vec<String> = joining.iter().map(|extra| extra.name()).collect();
                    let ext = settings.for_recording().container.extension();
                    let paths = match files(&settings, "", ext, &names) {
                        Ok(paths) => paths,
                        Err(e) => {
                            shared.fail(format!("Cannot record to {}: {e}", settings.folder.display()));
                            continue;
                        }
                    };
                    match &mut pipeline {
                        Some(running) if main => running.record(paths[0].clone(), &settings, &shared, &mut writers),
                        Some(_) => {}
                        // Capture is on its way back: a recording asked for now starts with it.
                        None => resume = true,
                    }
                    for (extra, path) in joining.into_iter().zip(&paths[1..]) {
                        extra.send(ToExtra::Record(Some(path.clone())));
                    }
                }
                Ok(Message::Command(Command::Record(false))) => {
                    resume = false;
                    recording_any = false;
                    if let Some(running) = &mut pipeline {
                        running.command(Command::Record(false), &settings, &shared, &mut writers);
                    }
                    extras.iter().for_each(|extra| extra.send(ToExtra::Record(None)));
                }
                // The same moments of every source, each as a file of its own.
                Ok(Message::Command(Command::SaveClip { last })) => {
                    if settings.replay.is_none() {
                        shared.fail("Instant replay is off");
                        continue;
                    }
                    let main = pipeline.as_ref().and_then(|running| running.replay.as_ref()).and_then(ReplayBuffer::end);
                    let saving: Vec<&Extra> = extras.iter().filter(|extra| extra.end().is_some()).collect();
                    let ends: Vec<Option<i64>> = std::iter::once(main).chain(saving.iter().map(|extra| extra.end())).collect();
                    let Some(from) = replay::clip_from(&ends, last) else {
                        shared.fail("Instant replay has nothing to save yet");
                        continue;
                    };
                    let names: Vec<String> = saving.iter().map(|extra| extra.name()).collect();
                    let paths = match files(&settings, "Clip ", settings.container.extension(), &names) {
                        Ok(paths) => paths,
                        Err(e) => {
                            shared.fail(format!("Cannot save to {}: {e}", settings.folder.display()));
                            continue;
                        }
                    };
                    match &mut pipeline {
                        Some(running) => running.save_clip(from, paths[0].clone(), &settings, &shared, &mut writers),
                        None => shared.fail("Capture is not running yet"),
                    }
                    for (extra, path) in saving.into_iter().zip(&paths[1..]) {
                        extra.send(ToExtra::Clip { from, path: path.clone() });
                    }
                }
                Ok(Message::Command(command)) => {
                    // What is done to a recording is done to every source's.
                    match &command {
                        Command::Pause(pause) => extras.iter().for_each(|extra| extra.send(ToExtra::Pause(*pause))),
                        Command::Bookmark => {
                            let now = (epoch.elapsed().as_nanos() / 100) as i64;
                            extras.iter().for_each(|extra| extra.send(ToExtra::Mark(now)));
                        }
                        _ => {}
                    }
                    match &mut pipeline {
                        Some(running) => running.command(command, &settings, &shared, &mut writers),
                        None => shared.fail("Capture is not running yet"),
                    }
                }
                Ok(Message::Quit) | Err(TryRecvError::Disconnected) => break 'engine,
                Err(TryRecvError::Empty) => break,
            }
        }
        writers.retain(|writer| !writer.is_finished());
        match (&settings.stage_sound, stage_mode != StageMode::Off, &stage_sound) {
            (Some(wanted), true, None) => {
                let told = shared.clone();
                stage_sound = Some(crate::stage_sound::Player::start(wanted.clone(), move |why| told.fail(why)));
            }
            (Some(wanted), true, Some(player)) => player.set(wanted.clone()),
            (_, _, Some(_)) => stage_sound = None,
            _ => {}
        }
        if let (Some(player), Some(running)) = (&stage_sound, &feed) {
            let shown = running.on_show.lock().unwrap().clone();
            *player.on_show.lock().unwrap() = shown;
        }
        // Showing what is recorded: the sound of what the main source captures, once a second.
        if let (Some(player), None, StageMode::Recorded) = (&stage_sound, &feed, &stage_mode) {
            if sound_looked.elapsed() >= Duration::from_secs(1) {
                sound_looked = Instant::now();
                *player.on_show.lock().unwrap() = desktop::programs_of(settings.source);
            }
        }

        // A change of source, size, rate or quality needs a new pipeline. It waits
        // for the recording to end, so one file never mixes two formats.
        if pipeline.as_ref().is_some_and(|p| p.fixed != wanted && p.recording.is_none() && p.stream.is_none()) {
            pipeline = None;
        }
        let Some(running) = &mut pipeline else {
            if Instant::now() < retry {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            match Pipeline::open(&settings, alerts.clone(), sounds.clone(), epoch, shared.clone()) {
                Ok(mut opened) => {
                    if std::mem::take(&mut resume) {
                        match files(&settings, "", settings.for_recording().container.extension(), &[]) {
                            Ok(paths) => opened.record(paths[0].clone(), &settings, &shared, &mut writers),
                            Err(e) => shared.fail(format!("Cannot record to {}: {e}", settings.folder.display())),
                        }
                    }
                    if let Some(to) = resume_stream.take() {
                        opened.command(Command::Stream(Some(to)), &settings, &shared, &mut writers);
                    }
                    pipeline = Some(opened);
                }
                Err(e) => {
                    shared.problem(Some(explain(&e)));
                    retry = Instant::now() + Duration::from_secs(1);
                }
            }
            continue;
        };
        running.share_sound = !extras.is_empty();
        running.recording_elsewhere = recording_any && extras.iter().any(|extra| extra.source.roles.record);
        let ticked = running.tick(&settings, &shared, stage.as_ref().filter(|_| stage_mode == StageMode::Recorded), &mut writers);
        // The sound heard this frame goes into every extra source's files too:
        // instant replay's, and recording's own when it has its own.
        if !running.heard.is_empty() {
            let heard = std::mem::take(&mut running.heard);
            extras.iter().for_each(|extra| extra.send(ToExtra::Heard(heard.clone())));
        }
        if !running.heard_record.is_empty() {
            let heard = std::mem::take(&mut running.heard_record);
            extras.iter().filter(|extra| extra.source.roles.record).for_each(|extra| extra.send(ToExtra::HeardRecord(heard.clone())));
        }
        if let Some(mark_at) = running.auto_marked.take() {
            extras.iter().for_each(|extra| extra.send(ToExtra::Mark(mark_at)));
        }
        // The picture changed size: unless the user wants a new file for that,
        // capture starts again and everything after it goes on as it was.
        let ticked = match ticked {
            Err(e) if e.code() == DXGI_ERROR_MODE_CHANGE_IN_PROGRESS && settings.resize != Resize::NewFile => running.resize(&settings),
            other => other,
        };
        if let Err(e) = ticked {
            // The display changed size, the GPU reset, or the encoder gave up.
            // Dropping the pipeline completes the recording; say why, start again,
            // and go on recording in a new file.
            resume_stream = running.stream.as_ref().map(|(_, to, _)| to.clone());
            if running.recording.is_some() {
                resume = true;
                shared.fail("Capture had to start again, so the recording goes on in a new file");
            }
            pipeline = None;
            shared.problem(Some(explain(&e)));
            retry = Instant::now() + Duration::from_millis(500);
        }
    }
    // Dropping the pipeline closes the recording's channel; its thread then
    // completes the file, and the join below waits for that. An extra source's
    // thread does the same for its own files before it ends.
    drop(pipeline);
    writers.extend(extras.drain(..).filter_map(Extra::stop));
    drop(stage_sound);
    drop(feed);
    drop(stage);
    for writer in writers {
        let _ = writer.join();
    }
    unsafe {
        timeEndPeriod(1);
        let _ = MFShutdown();
    }
}

/// Starts, ends and updates the extra sources to match the settings, keeping
/// each one that is still asked for: it goes on with its recording and its
/// replay buffer. One that is no longer asked for completes its files.
fn follow_extras(extras: &mut Vec<Extra>, settings: &Settings, shared: &Arc<Shared>, epoch: Instant, writers: &mut Vec<JoinHandle<()>>) {
    let mut old = std::mem::take(extras);
    for source in &settings.extra_sources {
        // One in recording alone takes recording's codec and quality, and keeps no replay.
        let own = match (source.roles.replay, source.roles.record) {
            (true, _) => settings.clone(),
            (false, _) => Settings { replay: None, ..settings.for_recording() },
        };
        match old.iter().position(|extra| extra.source.target == source.target) {
            Some(at) => {
                let mut extra = old.remove(at);
                extra.apply(&own, *source);
                extras.push(extra);
            }
            None => extras.push(Extra::start(own, *source, shared.clone(), epoch)),
        }
    }
    writers.extend(old.into_iter().filter_map(Extra::stop));
    *shared.extras.lock().unwrap() = extras.iter().map(|extra| extra.state.clone()).collect();
}

/// What the thread that owns a recording's file is sent.
pub(crate) enum ToFile {
    Formats(Formats),
    Lead(Vec<replay::Stored>),
    Packet(Packet),
    Mark(i64),
}

/// The format of the video and of each audio track. Media types are thread-safe,
/// but the bindings cannot know that.
pub(crate) struct Formats {
    /// For Windows' writer, which makes video-only clips: the video, then each audio track.
    sink: (IMFMediaType, Vec<IMFMediaType>),
    /// For our own writer, which makes recordings and named/PCM/HDR/AV1 clips.
    video: VideoFormat,
    /// What each audio track holds.
    names: Vec<String>,
    /// Uncompressed 16-bit 48 kHz stereo PCM audio (`sowt`) instead of AAC.
    pcm_audio: bool,
}
unsafe impl Send for Formats {}

impl Formats {
    /// `None` until the encoder has put out its first keyframe.
    pub(crate) fn new(video: &Encoder, sound: Option<&Sound>) -> Option<Self> {
        let (types, names, pcm_audio) = sound.map_or((Vec::new(), Vec::new(), false), |sound| (sound.types.clone(), sound.names.clone(), sound.pcm));
        Some(Self { sink: (video.stream_type()?, types), video: video.format()?, names, pcm_audio })
    }
}

impl Sound {
    fn of(audio: &Audio, kind: (Layout, u32, bool)) -> Self {
        Self { types: audio.stream_types(), names: audio.names(), pcm: audio.pcm(), kind }
    }
}

pub(crate) struct Recording {
    /// Dropping this completes the file.
    to_file: Sender<ToFile>,
    /// The formats have been sent: the first keyframe has arrived.
    started: bool,
    since: Instant,
    /// Since when it is paused, if it is.
    paused: Option<Instant>,
    /// How long it has been paused in all, and the same in stream time: what
    /// later packets' times are moved back by, so the file has no hole.
    paused_total: Duration,
    shift: i64,
    /// Resumed, and waiting for a keyframe to go on with.
    resuming: bool,
    /// Where the last video packet sent to the file ended, in stream time.
    last_end: i64,
    /// Sound from before this stream time was already written or was paused out.
    sound_from: i64,
    /// The stream time the file starts at: its first picture's.
    first: Option<i64>,
    /// Waiting briefly for trailing audio packets up to the last video timestamp before closing.
    draining: Option<(i64, Instant)>,
}

impl Recording {
    /// Starts the thread that writes the file at `path`. `saved` is the event
    /// that tells of the finished file; `who` names the source in what goes wrong.
    pub(crate) fn open(path: PathBuf, settings: &Settings, shared: &Arc<Shared>, thumbnail: Option<capture::Grab>, saved: fn(PathBuf) -> Event, who: String, writers: &mut Vec<JoinHandle<()>>) -> Self {
        let (to_file, inbox) = channel();
        let (shared, beside, container) = (shared.clone(), settings.library_data.clone(), settings.for_recording().container);
        writers.push(std::thread::spawn(move || record(path, container, inbox, shared, beside, thumbnail, saved, &who)));
        Recording { to_file, started: false, since: Instant::now(), paused: None, paused_total: Duration::ZERO, shift: 0, resuming: false, last_end: 0, sound_from: i64::MIN, first: None, draining: None }
    }

    pub(crate) fn stop(&mut self) {
        if self.draining.is_none() {
            self.draining = Some((self.last_end, Instant::now()));
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.draining.is_none()
    }

    pub(crate) fn drain_done(&self) -> bool {
        self.draining.is_some_and(|(end, since)| !self.started || end == 0 || since.elapsed() >= Duration::from_millis(120))
    }

    /// A file must start on a keyframe. With instant replay on, the newest one
    /// is already in the buffer, at most two seconds back: the file starts
    /// from it instead of waiting for the next.
    pub(crate) fn lead(&mut self, formats: Option<Formats>, replay: Option<&ReplayBuffer>) {
        let lead = replay.map_or(Vec::new(), |replay| replay.last(Duration::ZERO));
        if let (Some(formats), false) = (formats, lead.is_empty()) {
            self.started = self.to_file.send(ToFile::Formats(formats)).is_ok();
            if self.started {
                for stored in &lead {
                    if stored.track == Track::Video {
                        self.first.get_or_insert(stored.pts);
                        self.last_end = stored.pts + stored.duration;
                    }
                }
                self.started = self.to_file.send(ToFile::Lead(lead)).is_ok();
            }
        }
    }

    /// Hands a packet on. The file is told its formats at the first keyframe;
    /// nothing goes before it. False when the file's thread has gone.
    pub(crate) fn pass(&mut self, packet: &Packet, formats: impl FnOnce() -> Option<Formats>) -> bool {
        if !self.started && packet.track == Track::Video && packet.key {
            if let Some(formats) = formats() {
                self.started = self.to_file.send(ToFile::Formats(formats)).is_ok();
            }
        }
        !self.started || self.take(packet)
    }

    /// Holds the recording or goes on with it. True when it goes on: the
    /// encoder should then make a keyframe, which the file goes on from.
    pub(crate) fn pause(&mut self, pause: bool) -> bool {
        match (pause, self.paused.take()) {
            (true, since) => self.paused = since.or(Some(Instant::now())),
            (false, Some(since)) => {
                self.paused_total += since.elapsed();
                self.resuming = true;
                return true;
            }
            (false, None) => {}
        }
        false
    }

    /// How much it holds so far, standing still while paused.
    pub(crate) fn length(&self) -> Duration {
        self.since.elapsed().saturating_sub(self.paused_total + self.paused.map_or(Duration::ZERO, |since| since.elapsed()))
    }

    /// Sends a packet to the file, unless a pause says not to. False when the
    /// file's thread has gone, which means it failed and has said so.
    fn take(&mut self, packet: &Packet) -> bool {
        let video = packet.track == Track::Video;
        if let Some((stop_end, _)) = self.draining {
            if video || packet.pts > stop_end {
                return true;
            }
            return self.to_file.send(ToFile::Packet(Packet { pts: packet.pts - self.shift, ..packet.clone() })).is_ok();
        }
        if self.paused.is_some() {
            return true;
        }
        // Going on after a pause starts at a keyframe, and closes the gap in time.
        if self.resuming && video && packet.key {
            self.shift += packet.pts - self.last_end;
            self.sound_from = packet.pts;
            self.resuming = false;
        }
        if self.resuming || (!video && packet.pts < self.sound_from) {
            return true;
        }
        if video {
            self.first.get_or_insert(packet.pts - self.shift);
            self.last_end = packet.pts + packet.duration;
        }
        self.to_file.send(ToFile::Packet(Packet { pts: packet.pts - self.shift, ..packet.clone() })).is_ok()
    }
}

impl Recording {
    /// Passes a bookmark set at stream time `at` on to the file. One set during
    /// a pause marks nothing that is in the file, and is left out.
    pub(crate) fn mark(&self, at: i64) {
        if let (Some(first), None, false) = (self.first, self.paused, self.resuming) {
            let _ = self.to_file.send(ToFile::Mark((at - self.shift - first).max(0)));
        }
    }
}

/// Half a second of measurements, turned into the numbers the snapshot shows.
#[derive(Default)]
pub(crate) struct Window {
    pub frames: u32,
    pub bytes: usize,
    pub ticks: u32,
    pub work: Duration,
}

struct Pipeline {
    fixed: Fixed,
    name: String,
    refresh: u32,
    capture: Capture,
    /// The part of the captured picture that is recorded: left, top, width, height.
    part: Option<[u32; 4]>,
    manager: IMFDXGIDeviceManager,
    output: (u32, u32),
    fps: u32,
    bitrate: u32,
    hdr: bool,
    scaler: Option<crate::scaler::GpuScaler>,
    to_encoder: Converter,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    to_preview: Converter,
    preview: (ID3D11Texture2D, ID3D11VideoProcessorOutputView),
    preview_size: (u32, u32),
    preview_reader: capture::Readback,
    thumb_pool: capture::GrabPool,
    /// Drawing into the stage window, while there is one.
    stage: Option<Stage>,
    /// Drawing into it failed; not tried again until it is turned off and on.
    stage_failed: bool,
    /// The alert picture on show, and what lays it over the frame.
    alerts: Board,
    alert_drawer: Option<alert::Drawer>,
    /// Cached GPU text-pill overlay drawer for keystrokes and privacy badge.
    banner_drawer: Option<crate::overlay_gfx::BannerDrawer>,
    /// Dedicated GPU text-pill drawer for persistent custom watermark / text overlay.
    text_drawer: Option<crate::overlay_gfx::BannerDrawer>,
    /// Multi-layer GPU scene compositor and transition renderer.
    scene_compositor: Option<crate::scene::SceneCompositor>,
    active_scene: usize,
    keys_tracker: crate::overlay_gfx::KeystrokeTracker,
    /// Optional Windows 11 Virtual Camera output handle.
    vcam: Option<crate::vcam::VirtualCamera>,
    vcam_failed: bool,
    /// Optional cursor & click telemetry sidecar collector.
    telemetry: crate::telemetry::Telemetry,
    rec_telemetry_path: Option<PathBuf>,
    /// Privacy shield state (checked at 4 Hz on display capture).
    privacy_checked: Instant,
    privacy_active: bool,
    /// Optional live webcam picture-in-picture feed and GPU drawer.
    pip_feed: Option<(usize, CameraFeed)>,
    pip_drawer: Option<PipDrawer>,
    /// The sound asked for at a hotkey, handed to each sound thread.
    sounds: Deck,
    /// The encoder and the sound that goes with it. They run only while
    /// something wants their packets.
    encoder: Option<(Encoder, Audio)>,
    /// The encoder is new and has not put out its first picture yet.
    warming: bool,
    replay: Option<ReplayBuffer>,
    recording: Option<Recording>,
    /// Live stream targets (`(output, format_sent)`), their config (for restart),
    /// and optional adaptive bitrate controller.
    stream: Option<(Vec<(LiveOut, bool)>, StreamTo, Option<BitrateAdapter>)>,
    /// Independent H.264 CBR + AAC stream encoder when local settings differ from the stream's.
    stream_out: Option<StreamOut>,
    /// What the stream had sent when the snapshot's numbers were last worked out.
    stream_sent: u64,
    /// The stream times of the bookmarks of the last hour.
    marks: Vec<i64>,
    auto_marked: Option<i64>,
    epoch: Instant,
    tick: u64,
    packets: Vec<Packet>,
    window: Window,
    window_start: Instant,
    last_publish: Instant,
    last_flags: (bool, bool, bool, bool, bool),
    published: bool,
    shown: Snapshot,
    /// There are extra sources: the sound packets of each frame are kept in
    /// `heard` for the engine loop to hand on.
    share_sound: bool,
    heard: Vec<Packet>,
    /// The same of recording's own sound.
    heard_record: Vec<Packet>,
    /// Recording's own encoder, if recording has a profile of its own.
    rec: Option<RecordOut>,
    /// Another source is recording: recording's sound must run for its files.
    recording_elsewhere: bool,
    /// The frame rate instant replay's encoder takes; the loop runs at `fps`,
    /// which is higher when recording's own is.
    enc_fps: u32,
    /// The last of instant replay's frames handed to its encoder.
    enc_frame: Option<u64>,
    shared: Arc<Shared>,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        // Its sound goes with it; the extra sources wait for the next one's.
        *self.shared.sound.lock().unwrap() = None;
    }
}

/// Capture of `target` on the graphics card that drives it, with the source's
/// name and refresh rate and, for a part of a display, the part: cut to what
/// the display has, and never tiny.
pub(crate) fn open_capture(target: Target) -> Result<(Capture, String, u32, Option<[u32; 4]>)> {
    let displays = capture::displays()?;
    let first = displays.first().ok_or_else(|| Error::from(DXGI_ERROR_UNSUPPORTED))?;
    let (capture, name, refresh) = match target {
        Target::Display(index) | Target::Region(index, _) => {
            let display = displays.get(index).unwrap_or(first);
            (Capture::open(display)?, display.name.clone(), display.refresh)
        }
        // A window is drawn by whichever graphics card; the primary display's does the work.
        Target::Window(handle) => (Capture::open_window(handle, first)?, desktop::window_title(handle), first.refresh),
        Target::Camera(index) => {
            let (capture, name) = Capture::open_camera(index, first)?;
            (capture, name, 60)
        }
    };
    let part = match target {
        Target::Region(_, [left, top, width, height]) => {
            let (left, top) = (left.min(capture.width.saturating_sub(64)), top.min(capture.height.saturating_sub(64)));
            Some([left, top, width.clamp(64, capture.width - left) & !1, height.clamp(64, capture.height - top) & !1])
        }
        _ => None,
    };
    let name = part.map_or(name.clone(), |[.., width, height]| format!("{} · part {width}×{height}", name.split(" · ").next().unwrap_or_default()));
    Ok((capture, name, refresh, part))
}

/// The size of what is captured, and of the video made from it at `height`.
/// Encoders want even sizes.
pub(crate) fn sizes(capture: &Capture, part: Option<[u32; 4]>, height: Option<u32>) -> ((u32, u32), (u32, u32)) {
    let (width, high) = part.map_or((capture.width & !1, capture.height & !1), |[.., width, height]| (width, height));
    let output = match height {
        Some(target) if target < high => ((width as u64 * target as u64 / high as u64) as u32 & !1, target & !1),
        _ => (width, high),
    };
    ((width, high), output)
}

/// What hands the capture device to Media Foundation's encoders.
pub(crate) fn device_manager(device: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
    unsafe {
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(device, token)?;
        Ok(manager)
    }
}

pub(crate) fn encoder_ring(device: &ID3D11Device, to_encoder: &Converter, output: (u32, u32)) -> Result<Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>> {
    encoder_ring_format(device, to_encoder, output, DXGI_FORMAT_NV12)
}

fn encoder_ring_format(device: &ID3D11Device, to_encoder: &Converter, output: (u32, u32), format: DXGI_FORMAT) -> Result<Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>> {
    (0..RING)
        .map(|_| {
            let texture = capture::texture(device, output.0, output.1, format, D3D11_BIND_RENDER_TARGET, 0)?;
            let view = to_encoder.target(&texture)?;
            Ok((texture, view))
        })
        .collect()
}

pub(crate) fn wait_until(deadline: Instant) {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left <= Duration::from_millis(1) {
            break;
        }
        std::thread::sleep(left - Duration::from_millis(1));
    }
}

impl Pipeline {
    fn open(settings: &Settings, alerts: Board, sounds: Deck, epoch: Instant, shared: Arc<Shared>) -> Result<Self> {
        let (mut capture, name, refresh, part) = open_capture(settings.source)?;
        let ((width, height), output) = sizes(&capture, part, settings.height);
        let scale = (PREVIEW.0 as f64 / width as f64).min(PREVIEW.1 as f64 / height as f64).min(1.0);
        let small = ((width as f64 * scale) as u32 & !1, (height as f64 * scale) as u32 & !1);
        let enc_fps = settings.fps.clamp(1, 240);
        let recorded = settings.record.as_ref().map(|_| settings.for_recording());
        // The loop runs as fast as the faster of the two encoders wants.
        let fps = recorded.as_ref().map_or(enc_fps, |own| own.fps.clamp(1, 240).max(enc_fps));
        let bitrate = settings.bitrate.unwrap_or(automatic_bitrate(output, enc_fps, settings.quality));

        let want_hdr = settings.hdr && capture.is_hdr() && matches!(settings.codec, Codec::Hevc | Codec::Av1);
        let rec_want_hdr = recorded.as_ref().is_some_and(|own| own.hdr && capture.is_hdr() && matches!(own.codec, Codec::Hevc | Codec::Av1));
        if want_hdr || rec_want_hdr || settings.hdr_screenshots {
            capture.enable_hdr_output(true);
        }

        let (device, context) = (&capture.device, &capture.context);
        let manager = device_manager(device)?;
        let from = (capture.width, capture.height);
        let make_conv = |src: &ID3D11Texture2D, part: Option<[u32; 4]>, out: (u32, u32), fps_val: u32, is_hdr: bool| -> Result<(Option<crate::scaler::GpuScaler>, Converter, Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>)> {
            let src_w = part.map_or(from.0 & !1, |[.., w, _]| w);
            let src_h = part.map_or(from.1 & !1, |[.., h]| h);
            let fmt = if is_hdr { DXGI_FORMAT_R10G10B10A2_UNORM } else { DXGI_FORMAT_B8G8R8A8_UNORM };
            let scaler = (settings.scale_filter != crate::ScaleFilter::Bilinear && (src_w, src_h) != out)
                .then(|| crate::scaler::GpuScaler::new(device, from, part, out, fmt, settings.scale_filter).ok())
                .flatten();
            let (conv_src, conv_from, conv_part) = match &scaler {
                Some(sc) => (&sc.output, out, None),
                None => (src, from, part),
            };
            let conv = Converter::new_with_hdr(device, context, conv_src, conv_from, conv_part, out, fps_val, true, is_hdr)?;
            let ring = encoder_ring_format(device, &conv, out, if is_hdr { DXGI_FORMAT_P010 } else { DXGI_FORMAT_NV12 })?;
            Ok((scaler, conv, ring))
        };
        let (scaler, to_encoder, ring, hdr) = match (want_hdr, capture.hdr_frame.as_ref()) {
            (true, Some(hdr_src)) => match make_conv(hdr_src, part, output, enc_fps, true) {
                Ok((sc, conv, ring)) => (sc, conv, ring, true),
                Err(_) => {
                    let (sc, conv, ring) = make_conv(&capture.frame, part, output, enc_fps, false)?;
                    (sc, conv, ring, false)
                }
            },
            _ => {
                let (sc, conv, ring) = make_conv(&capture.frame, part, output, enc_fps, false)?;
                (sc, conv, ring, false)
            }
        };
        let rec = match &recorded {
            Some(own) => {
                // Its own part of the display, or replay's.
                let own_part = match &settings.record {
                    Some(profile) if profile.whole_or_part && !capture.is_window() => profile.part.map(|[left, top, width, height]| {
                        let (left, top) = (left.min(capture.width.saturating_sub(64)), top.min(capture.height.saturating_sub(64)));
                        [left, top, width.clamp(64, capture.width - left) & !1, height.clamp(64, capture.height - top) & !1]
                    }),
                    _ => part,
                };
                let (_, out) = sizes(&capture, own_part, own.height);
                let rec_fps = own.fps.clamp(1, 240);
                let (rec_scaler, converter, ring, rec_hdr) = match (rec_want_hdr, capture.hdr_frame.as_ref()) {
                    (true, Some(hdr_src)) => match make_conv(hdr_src, own_part, out, rec_fps, true) {
                        Ok((sc, conv, ring)) => (sc, conv, ring, true),
                        Err(_) => {
                            let (sc, conv, ring) = make_conv(&capture.frame, own_part, out, rec_fps, false)?;
                            (sc, conv, ring, false)
                        }
                    },
                    _ => {
                        let (sc, conv, ring) = make_conv(&capture.frame, own_part, out, rec_fps, false)?;
                        (sc, conv, ring, false)
                    }
                };
                Some(RecordOut { output: out, fps: rec_fps, bitrate: own.bitrate.unwrap_or(automatic_bitrate(out, rec_fps, own.quality)), codec: own.codec, hdr: rec_hdr, kind: (layout(own), own.audio_kilobits, own.pcm_audio), scaler: rec_scaler, to_encoder: converter, ring, encoder: None, audio: None, warming: false, frame: None })
            }
            None => None,
        };
        let to_preview = Converter::new(device, context, &capture.frame, from, part, small, fps, false)?;
        let preview = capture::texture(device, small.0, small.1, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, 0)?;
        let preview_view = to_preview.target(&preview)?;
        let preview_reader = capture::Readback::new(device, &preview)?;

        let alert_drawer = alert::Drawer::new(&capture.device).ok();
        let banner_drawer = crate::overlay_gfx::BannerDrawer::new(&capture.device).ok();
        let text_drawer = crate::overlay_gfx::BannerDrawer::new(&capture.device).ok();
        let scene_compositor = crate::scene::SceneCompositor::new(&capture.device).ok();
        let pip_drawer = PipDrawer::new(&capture.device).ok();
        let mut pipeline = Self {
            fixed: fixed(settings),
            name,
            refresh,
            capture,
            part,
            manager,
            output,
            fps,
            bitrate,
            hdr,
            scaler,
            to_encoder,
            ring,
            to_preview,
            preview: (preview, preview_view),
            preview_size: small,
            preview_reader,
            thumb_pool: capture::GrabPool::default(),
            stage: None,
            stage_failed: false,
            alert_drawer,
            banner_drawer,
            text_drawer,
            scene_compositor,
            active_scene: settings.active_scene,
            keys_tracker: Default::default(),
            vcam: None,
            vcam_failed: false,
            telemetry: Default::default(),
            rec_telemetry_path: None,
            privacy_checked: Instant::now() - Duration::from_secs(1),
            privacy_active: false,
            alerts,
            pip_feed: None,
            pip_drawer,
            sounds,
            encoder: None,
            warming: false,
            replay: None,
            recording: None,
            stream: None,
            stream_out: None,
            stream_sent: 0,
            marks: Vec::new(),
            auto_marked: None,
            epoch,
            // The frame the shared clock is at.
            tick: (epoch.elapsed().as_secs_f64() * fps as f64) as u64,
            packets: Vec::new(),
            window: Window::default(),
            window_start: Instant::now(),
            last_publish: Instant::now(),
            last_flags: (false, false, false, false, false),
            published: false,
            shown: Snapshot::default(),
            share_sound: false,
            heard: Vec::new(),
            heard_record: Vec::new(),
            rec,
            recording_elsewhere: false,
            enc_fps,
            enc_frame: None,
            shared,
        };
        pipeline.apply(settings);
        Ok(pipeline)
    }

    /// Takes over the settings that can change while running.
    fn apply(&mut self, settings: &Settings) {
        self.capture.set_window_backdrop(settings.window_backdrop);
        if !settings.scenes.is_empty() && settings.active_scene < settings.scenes.len() && settings.active_scene != self.active_scene {
            if let Some(comp) = &mut self.scene_compositor {
                comp.start_transition(&self.capture.context, &self.capture.frame, (self.capture.width, self.capture.height), settings.transition);
            }
            self.active_scene = settings.active_scene;
        }
        if self.hdr || self.rec.as_ref().is_some_and(|r| r.hdr) || settings.hdr_screenshots {
            self.capture.enable_hdr_output(true);
        }
        if settings.main_roles.replay {
            follow_replay(&mut self.replay, settings, self.bitrate);
        } else {
            self.replay = None;
        }
        if let Some((_, audio)) = &self.encoder {
            apply_audio(&audio.mixer, settings, [settings.system_audio, settings.microphone]);
        }
        if let Some(rec) = &self.rec {
            if let Some(audio) = &rec.audio {
                let own = settings.for_recording();
                apply_audio(&audio.mixer, settings, [own.system_audio, own.microphone]);
            }
        }
        if let Some(out) = &self.stream_out {
            apply_stream_audio(&out.audio.mixer, settings, &out.mute_apps);
        }
        if settings.virtual_camera {
            if self.vcam.is_none() && !self.vcam_failed {
                match crate::vcam::VirtualCamera::start() {
                    Ok(vc) => self.vcam = Some(vc),
                    Err(why) => {
                        self.vcam_failed = true;
                        self.shared.fail(why);
                    }
                }
            }
        } else {
            self.vcam = None;
            self.vcam_failed = false;
        }
        let wanted_cam = settings.webcam_pip.as_ref().map(|p| p.camera).filter(|&idx| settings.source != Target::Camera(idx));
        match (wanted_cam, self.pip_feed.as_ref().map(|(idx, _)| *idx)) {
            (Some(want), Some(have)) if want == have => {}
            (Some(want), _) => {
                self.pip_feed = None;
                if let Some(drawer) = &mut self.pip_drawer {
                    drawer.reset_feed();
                }
                if let Ok(feed) = CameraFeed::open(want) {
                    self.pip_feed = Some((want, feed));
                }
            }
            (None, Some(_)) => {
                self.pip_feed = None;
                if let Some(drawer) = &mut self.pip_drawer {
                    drawer.reset_feed();
                }
            }
            (None, None) => {}
        }
    }

    fn tick(&mut self, settings: &Settings, shared: &Arc<Shared>, stage: Option<&StageWindow>, writers: &mut Vec<JoinHandle<()>>) -> Result<()> {
        let period = Duration::from_secs_f64(1.0 / self.fps as f64);
        let deadline = self.epoch + period.mul_f64(self.tick as f64);
        wait_until(deadline);
        if !settings.privacy_apps.is_empty() && self.capture.is_display() {
            if self.privacy_checked.elapsed() >= Duration::from_millis(250) {
                self.privacy_checked = Instant::now();
                self.privacy_active = desktop::foreground().is_some_and(|fg| crate::overlay_gfx::is_private_app(&settings.privacy_apps, &fg.program));
                if self.privacy_active {
                    self.keys_tracker.clear();
                }
            }
        } else {
            self.privacy_active = false;
        }
        self.capture.poll_with_freeze(deadline.saturating_duration_since(Instant::now()), self.privacy_active)?;

        let work_started = Instant::now();
        if !self.privacy_active {
            self.capture.compose(settings.cursor, settings.clicks);
        }
        if settings.cursor_telemetry && !self.privacy_active {
            let now_pts = (self.epoch.elapsed().as_nanos() / 100) as i64;
            let orig = (self.capture.origin.x, self.capture.origin.y);
            self.telemetry.poll(now_pts, orig, (self.capture.width, self.capture.height), self.part, self.replay.is_some(), self.recording.is_some());
        }
        if let (Some(cfg), Some((_, feed)), Some(drawer)) = (&settings.webcam_pip, &self.pip_feed, &mut self.pip_drawer) {
            self.capture.before_overlay();
            drawer.draw(&self.capture.context, &self.capture.frame, (self.capture.width, self.capture.height), feed, cfg);
        }
        if let Some(drawer) = &mut self.alert_drawer {
            if alert::Drawer::active(&self.alerts) {
                self.capture.before_overlay();
                drawer.draw(&self.capture.context, &self.capture.frame, (self.capture.width, self.capture.height), &self.alerts);
            }
        }
        if let Some(drawer) = &mut self.banner_drawer {
            if self.privacy_active {
                self.capture.before_overlay();
                drawer.draw(&self.capture.context, &self.capture.frame, (self.capture.width, self.capture.height), "Privacy shield active", crate::alert::Place::TopLeft);
            } else if settings.keystroke_overlay {
                if let Some(combo) = self.keys_tracker.poll() {
                    self.capture.before_overlay();
                    drawer.draw(&self.capture.context, &self.capture.frame, (self.capture.width, self.capture.height), combo, crate::alert::Place::BottomLeft);
                }
            }
        }
        if !self.privacy_active {
            if let (Some((text, place)), Some(drawer)) = (&settings.text_overlay, &mut self.text_drawer) {
                if !text.trim().is_empty() {
                    self.capture.before_overlay();
                    drawer.draw(&self.capture.context, &self.capture.frame, (self.capture.width, self.capture.height), text, *place);
                }
            }
        }
        if let Some(comp) = &mut self.scene_compositor {
            let active = settings.scenes.get(self.active_scene).or_else(|| settings.scenes.first());
            if comp.needs_compose(active) {
                self.capture.before_overlay();
                comp.compose(&self.capture.context, &self.capture.frame, (self.capture.width, self.capture.height), active);
            }
        }
        self.show_stage(stage, shared);
        let watched = shared.preview_asked.lock().unwrap().elapsed() < Duration::from_millis(500);
        let want_fps = shared.preview_fps.load(Relaxed).clamp(1, self.fps.max(1));
        if let Some((width, height, rgba)) = self.preview_reader.collect(&self.capture.context)? {
            *shared.preview.lock().unwrap() = Some(Arc::new(Preview { serial: self.tick, width, height, rgba }));
        }
        if watched && self.tick % (self.fps / want_fps).max(1) as u64 == 0 {
            self.to_preview.convert(&self.preview.1)?;
            self.preview_reader.request(&self.capture.context, &self.preview.0);
        }

        // Drop any multistream target that gave up; end the stream once none remain.
        if let Some((targets, ..)) = &mut self.stream {
            targets.retain(|(out, _)| !out.health().gave_up.load(Relaxed));
            if targets.is_empty() {
                self.stream = None;
                self.stream_out = None;
            }
        }
        // Recording's own encoder and sound, while recording wants them.
        self.encode_record(settings, shared, writers)?;
        // Dedicated stream encoder when local settings differ from the live stream's.
        self.encode_stream(settings)?;
        // Instant replay's encoder feeds the recording too when recording has no profile of its own.
        let feeds_recording = self.rec.is_none() && (self.recording.is_some() || self.recording_elsewhere);
        let main_feeds_stream = self.stream.is_some() && self.stream_out.is_none();
        if self.replay.is_none() && !feeds_recording && !main_feeds_stream {
            if self.encoder.take().is_some() {
                *shared.sound.lock().unwrap() = None;
            }
        } else {
            if self.encoder.is_none() {
                // The bit rate was worked out for H.264; a thriftier codec needs less.
                // One the user set is taken as it is.
                let rate = |codec: Codec| if settings.bitrate.is_some() { self.bitrate } else { (self.bitrate as f64 * codec.thrift()) as u32 };
                // A graphics card runs only so many encoders: if the extra
                // sources hold them, they give theirs up for this one.
                let given_up = |e: Error| {
                    shared.yield_encoders.store(true, Relaxed);
                    e
                };
                let encoder = if self.hdr {
                    match Encoder::new_with_hdr(&self.manager, settings.codec, self.output, self.enc_fps, rate(settings.codec), settings.rate_control, true) {
                        Ok(encoder) => encoder,
                        Err(_) => {
                            self.hdr = false;
                            self.scaler = None;
                            let from = (self.capture.width, self.capture.height);
                            self.to_encoder = Converter::new(&self.capture.device, &self.capture.context, &self.capture.frame, from, self.part, self.output, self.enc_fps, true)?;
                            self.ring = encoder_ring(&self.capture.device, &self.to_encoder, self.output)?;
                            shared.fail(format!("This GPU could not encode 10-bit HDR10 {:?}; using tone-mapped SDR", settings.codec));
                            match Encoder::new_with_mode(&self.manager, settings.codec, self.output, self.enc_fps, rate(settings.codec), settings.rate_control) {
                                Ok(encoder) => encoder,
                                Err(_) if settings.codec != Codec::H264 => Encoder::new_with_mode(&self.manager, Codec::H264, self.output, self.enc_fps, self.bitrate, settings.rate_control).map_err(given_up)?,
                                Err(e) => return Err(given_up(e)),
                            }
                        }
                    }
                } else {
                    match Encoder::new_with_mode(&self.manager, settings.codec, self.output, self.enc_fps, rate(settings.codec), settings.rate_control) {
                        Ok(encoder) => encoder,
                        // Every GPU that encodes at all has H.264.
                        Err(_) if settings.codec != Codec::H264 => {
                            shared.fail(format!("This display's graphics card cannot encode {:?}. Using H.264", settings.codec));
                            Encoder::new_with_mode(&self.manager, Codec::H264, self.output, self.enc_fps, self.bitrate, settings.rate_control).map_err(given_up)?
                        }
                        Err(e) => return Err(given_up(e)),
                    }
                };
                shared.yield_encoders.store(false, Relaxed);
                let audio = Audio::start(self.epoch, settings.audio_kilobits, settings.pcm_audio, layout(settings), self.sounds.clone())?;
                *shared.sound.lock().unwrap() = Some(Sound::of(&audio, (self.fixed.layout.clone(), self.fixed.audio_kilobits, self.fixed.pcm_audio)));
                self.encoder = Some((encoder, audio));
                self.warming = true;
                self.apply(settings);
            }
            let (encoder, audio) = self.encoder.as_mut().unwrap();
            // With the loop faster than this encoder, only the ticks that start one of its frames.
            let frame = frame_at(self.tick, self.enc_fps, self.fps);
            let slots = cfr_frames(self.enc_frame, frame, settings.cfr, self.enc_fps as u64);
            if !slots.is_empty() {
                self.enc_frame = Some(frame);
                if let Some(scaler) = &self.scaler {
                    let src = if self.hdr { self.capture.hdr_frame.as_ref().unwrap_or(&self.capture.frame) } else { &self.capture.frame };
                    scaler.run(&self.capture.context, src);
                }
                let (texture, view) = &self.ring[frame as usize % RING];
                self.to_encoder.convert(view)?;
                // Send the conversion to the GPU now. Left in Direct3D's queue it would
                // only start when something else flushed, and the encoder would wait.
                unsafe { self.capture.context.Flush() };
                for slot in slots {
                    let pts = slot as i64 * SECOND / self.enc_fps as i64;
                    if !encoder.push(texture, pts, SECOND / self.enc_fps as i64)? && encoder.produced() > 0 {
                        self.shown.dropped += 1;
                    }
                }
            }
            encoder.poll(&mut self.packets)?;
            audio.poll(&mut self.packets)?;
        }
        self.window.work += work_started.elapsed();

        for packet in std::mem::take(&mut self.packets) {
            // A new hardware encoder puts out one picture and then takes a third
            // of a second (seconds, on a busy PC) to get going. That lone picture
            // is left out, and the one the encoder goes on with is made a
            // keyframe, so that no file starts with a freeze.
            if self.warming && packet.track == Track::Video {
                self.warming = false;
                if let Some((encoder, _)) = &self.encoder {
                    encoder.force_keyframe();
                }
                continue;
            }
            if packet.track == Track::Video {
                self.window.frames += 1;
                self.window.bytes += packet.data.len();
            } else if self.share_sound {
                self.heard.push(packet.clone());
            }
            if self.rec.is_none() {
                let split = self.recording.as_ref().is_some_and(|r| packet.track == Track::Video && r.is_active() && r.paused.is_none() && should_split_segment(r.first, packet.pts - r.shift, packet.key, settings.segment_duration));
                if split {
                    if let Ok(paths) = files(settings, "", settings.for_recording().container.extension(), &[]) {
                        let thumb = self.thumbnail(settings);
                        let mut next = Recording::open(paths[0].clone(), settings, shared, thumb, Event::RecordingSaved, String::new(), writers);
                        let ok = next.pass(&packet, || formats(&self.encoder, &self.fixed));
                        self.recording = ok.then_some(next);
                        if self.stream_out.is_none() {
                            if let (Some((targets, ..)), Some((encoder, _))) = (&mut self.stream, &self.encoder) {
                                for (out, told) in targets.iter_mut() {
                                    if !*told {
                                        if let Some(video) = encoder.format() {
                                            out.format(&video, self.enc_fps, self.bitrate);
                                            *told = true;
                                        }
                                    }
                                    if *told {
                                        out.send(&packet);
                                    }
                                }
                            }
                        }
                        if let Some(replay) = &mut self.replay {
                            if let Err(e) = replay.push(packet) {
                                shared.fail(format!("Instant replay could not write its temporary files ({e}). It now keeps what fits in memory"));
                                self.replay = Some(ReplayBuffer::new(settings.replay.unwrap_or_default(), REPLAY_MEMORY as usize));
                            }
                        }
                        continue;
                    }
                }
                if let Some(recording) = &mut self.recording {
                    if !recording.pass(&packet, || formats(&self.encoder, &self.fixed)) {
                        self.recording = None;
                    }
                }
            }
            if self.stream_out.is_none() {
                if let (Some((targets, ..)), Some((encoder, _))) = (&mut self.stream, &self.encoder) {
                    // Each stream target needs to know the video format before taking packets.
                    for (out, told) in targets.iter_mut() {
                        if !*told {
                            if let Some(video) = encoder.format() {
                                out.format(&video, self.enc_fps, self.bitrate);
                                *told = true;
                            }
                        }
                        if *told {
                            out.send(&packet);
                        }
                    }
                }
            }
            if let Some(replay) = &mut self.replay {
                if let Err(e) = replay.push(packet) {
                    shared.fail(format!("Instant replay could not write its temporary files ({e}). It now keeps what fits in memory"));
                    self.replay = Some(ReplayBuffer::new(settings.replay.unwrap_or_default(), REPLAY_MEMORY as usize));
                }
            }
        }
        if self.recording.as_ref().is_some_and(Recording::drain_done) {
            if let (Some(rec), Some(path)) = (self.recording.take(), self.rec_telemetry_path.take()) {
                if settings.cursor_telemetry {
                    let samples = self.telemetry.finish_recording(rec.first.unwrap_or(0));
                    let _ = crate::telemetry::write_sidecar(&path, self.output, &samples);
                }
            }
        }
        let spiked = self.encoder.as_ref().is_some_and(|(_, a)| a.mixer.auto_bookmark.swap(false, Relaxed))
            || self.rec.as_ref().and_then(|r| r.audio.as_ref()).is_some_and(|a| a.mixer.auto_bookmark.swap(false, Relaxed));
        if spiked && (self.recording.is_some() || self.replay.is_some()) {
            let now = (self.epoch.elapsed().as_nanos() / 100) as i64;
            self.marks.retain(|mark| now - mark < 3600 * SECOND);
            self.marks.push(now);
            if let Some(recording) = &self.recording {
                recording.mark(now);
            }
            self.auto_marked = Some(now);
            shared.emit(Event::Bookmarked);
        }
        self.window.ticks += 1;
        self.publish(shared);

        // If the loop fell behind, skip the missed frames instead of chasing them.
        let now = (self.epoch.elapsed().as_secs_f64() * self.fps as f64) as u64;
        let producing = self.encoder.as_ref().is_some_and(|(encoder, _)| encoder.produced() > 0) || self.rec.as_ref().and_then(|rec| rec.encoder.as_ref()).is_some_and(|encoder| encoder.produced() > 0);
        if now > self.tick + 1 && producing {
            self.shown.dropped += now - self.tick - 1;
        }
        self.tick = (self.tick + 1).max(now);
        Ok(())
    }

    /// Recording's own encoder and sound, when recording has a profile of its
    /// own: the sound runs while any source records, the encoder while this
    /// one does. Their packets go to this recording, and the sound's to the
    /// extra sources' recordings.
    fn encode_record(&mut self, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) -> Result<()> {
        let Some(rec) = &mut self.rec else { return Ok(()) };
        let sound_wanted = self.recording.is_some() || self.recording_elsewhere;
        if !sound_wanted {
            if rec.audio.take().is_some() {
                *shared.record_sound.lock().unwrap() = None;
            }
            rec.encoder = None;
            rec.frame = None;
            return Ok(());
        }
        let own = settings.for_recording();
        if rec.audio.is_none() {
            let audio = Audio::start(self.epoch, own.audio_kilobits, own.pcm_audio, layout(&own), self.sounds.clone())?;
            apply_audio(&audio.mixer, settings, [own.system_audio, own.microphone]);
            *shared.record_sound.lock().unwrap() = Some(Sound::of(&audio, rec.kind.clone()));
            rec.audio = Some(audio);
        }
        let mut packets = Vec::new();
        if self.recording.is_some() {
            if rec.encoder.is_none() {
                let rate = |codec: Codec| if own.bitrate.is_some() { rec.bitrate } else { (rec.bitrate as f64 * codec.thrift()) as u32 };
                let encoder = if rec.hdr {
                    match Encoder::new_with_hdr(&self.manager, rec.codec, rec.output, rec.fps, rate(rec.codec), own.rate_control, true) {
                        Ok(encoder) => encoder,
                        Err(_) => {
                            rec.hdr = false;
                            rec.scaler = None;
                            let from = (self.capture.width, self.capture.height);
                            rec.to_encoder = Converter::new(&self.capture.device, &self.capture.context, &self.capture.frame, from, self.part, rec.output, rec.fps, true)?;
                            rec.ring = encoder_ring(&self.capture.device, &rec.to_encoder, rec.output)?;
                            shared.fail(format!("This GPU could not encode 10-bit HDR10 {:?} for recording; using tone-mapped SDR", rec.codec));
                            match Encoder::new_with_mode(&self.manager, rec.codec, rec.output, rec.fps, rate(rec.codec), own.rate_control) {
                                Err(_) if rec.codec != Codec::H264 => Encoder::new_with_mode(&self.manager, Codec::H264, rec.output, rec.fps, rate(Codec::H264), own.rate_control)?,
                                other => other?,
                            }
                        }
                    }
                } else {
                    match Encoder::new_with_mode(&self.manager, rec.codec, rec.output, rec.fps, rate(rec.codec), own.rate_control) {
                        Err(_) if rec.codec != Codec::H264 => {
                            shared.fail(format!("This display's graphics card cannot encode {:?} for recording. Using H.264", rec.codec));
                            Encoder::new_with_mode(&self.manager, Codec::H264, rec.output, rec.fps, rate(Codec::H264), own.rate_control)?
                        }
                        other => other?,
                    }
                };
                (rec.encoder, rec.warming, rec.frame) = (Some(encoder), true, None);
            }
            let encoder = rec.encoder.as_mut().unwrap();
            let frame = frame_at(self.tick, rec.fps, self.fps);
            let slots = cfr_frames(rec.frame, frame, own.cfr, rec.fps as u64);
            if !slots.is_empty() {
                rec.frame = Some(frame);
                if let Some(scaler) = &rec.scaler {
                    let src = if rec.hdr { self.capture.hdr_frame.as_ref().unwrap_or(&self.capture.frame) } else { &self.capture.frame };
                    scaler.run(&self.capture.context, src);
                }
                let (texture, view) = &rec.ring[frame as usize % RING];
                rec.to_encoder.convert(view)?;
                unsafe { self.capture.context.Flush() };
                for slot in slots {
                    encoder.push(texture, slot as i64 * SECOND / rec.fps as i64, SECOND / rec.fps as i64)?;
                }
            }
            encoder.poll(&mut packets)?;
        } else {
            rec.encoder = None;
        }
        if let Some(audio) = &mut rec.audio {
            audio.poll(&mut packets)?;
        }
        for packet in packets {
            if packet.track == Track::Video {
                // As with instant replay's: the lone first picture is left out.
                if rec.warming {
                    rec.warming = false;
                    rec.encoder.iter().for_each(Encoder::force_keyframe);
                    continue;
                }
            } else if self.recording_elsewhere {
                self.heard_record.push(packet.clone());
            }
            let split = self.recording.as_ref().is_some_and(|r| packet.track == Track::Video && r.is_active() && r.paused.is_none() && should_split_segment(r.first, packet.pts - r.shift, packet.key, settings.segment_duration));
            if split {
                if let Ok(paths) = files(settings, "", settings.for_recording().container.extension(), &[]) {
                    let rec_ref = &*rec;
                    let mut next = Recording::open(paths[0].clone(), settings, shared, None, Event::RecordingSaved, String::new(), writers);
                    let ok = next.pass(&packet, || rec_ref.formats());
                    self.recording = ok.then_some(next);
                    continue;
                }
            }
            if let Some(recording) = &mut self.recording {
                let rec_ref = &*rec;
                if !recording.pass(&packet, || rec_ref.formats()) {
                    self.recording = None;
                }
            }
        }
        Ok(())
    }

    /// Independent H.264 CBR + AAC stream encoder when local settings differ from the stream's.
    fn encode_stream(&mut self, settings: &Settings) -> Result<()> {
        let (Some(out), Some((targets, ..))) = (&mut self.stream_out, &mut self.stream) else { return Ok(()) };
        let frame = frame_at(self.tick, out.fps, self.fps);
        let slots = cfr_frames(out.frame, frame, settings.cfr, out.fps as u64);
        if !slots.is_empty() {
            out.frame = Some(frame);
            let (texture, view) = &out.ring[frame as usize % RING];
            out.to_encoder.convert(view)?;
            unsafe { self.capture.context.Flush() };
            for slot in slots {
                out.encoder.push(texture, slot as i64 * SECOND / out.fps as i64, SECOND / out.fps as i64)?;
            }
        }
        let mut packets = Vec::new();
        out.encoder.poll(&mut packets)?;
        out.audio.poll(&mut packets)?;
        for packet in packets {
            if packet.track == Track::Video && out.warming {
                out.warming = false;
                out.encoder.force_keyframe();
                continue;
            }
            for (target, told) in targets.iter_mut() {
                if !*told {
                    if let Some(video) = out.encoder.format() {
                        target.format(&video, out.fps, out.bitrate);
                        *told = true;
                    }
                }
                if *told {
                    target.send(&packet);
                }
            }
        }
        Ok(())
    }

    /// Captures again after the source changed size, keeping the encoder, the
    /// recording, instant replay and the stream as they are: the new picture is
    /// fitted into the old size, or stretched to it. A part of a display is
    /// not followed: the part means nothing at another size.
    fn resize(&mut self, settings: &Settings) -> Result<()> {
        if self.part.is_some() {
            return Err(DXGI_ERROR_MODE_CHANGE_IN_PROGRESS.into());
        }
        self.stage = None;
        if let Some(drawer) = &mut self.alert_drawer {
            drawer.let_go();
        }
        if let Some(drawer) = &mut self.banner_drawer {
            drawer.let_go();
        }
        if let Some(drawer) = &mut self.text_drawer {
            drawer.let_go();
        }
        if let Some(comp) = &mut self.scene_compositor {
            comp.let_go();
        }
        if let Some(drawer) = &mut self.pip_drawer {
            drawer.let_go();
        }
        self.capture.reopen()?;
        if self.hdr && !self.capture.enable_hdr_output(true) {
            return Err(DXGI_ERROR_MODE_CHANGE_IN_PROGRESS.into());
        }
        let (device, context) = (&self.capture.device, &self.capture.context);
        let from = (self.capture.width, self.capture.height);
        self.scaler = None;
        let enc_src = if self.hdr { self.capture.hdr_frame.as_ref().unwrap_or(&self.capture.frame) } else { &self.capture.frame };
        self.to_encoder = Converter::new_with_hdr(device, context, enc_src, from, None, self.output, self.fps, true, self.hdr)?;
        let small = self.preview_size;
        self.to_preview = Converter::new(device, context, &self.capture.frame, from, None, small, self.fps, false)?;
        if settings.resize == Resize::Fit {
            self.to_encoder.place(crate::stage::fit(from, self.output));
        }
        self.to_preview.place(crate::stage::fit(from, small));
        for (texture, view) in &mut self.ring {
            *view = self.to_encoder.target(texture)?;
        }
        if let Some(out) = &mut self.stream_out {
            out.to_encoder = Converter::new(device, context, &self.capture.frame, from, None, out.output, out.fps, true)?;
            if settings.resize == Resize::Fit {
                out.to_encoder.place(crate::stage::fit(from, out.output));
            }
            for (texture, view) in &mut out.ring {
                *view = out.to_encoder.target(texture)?;
            }
        }
        self.preview.1 = self.to_preview.target(&self.preview.0)?;
        self.name = desktop_name(&self.capture, &self.name);
        Ok(())
    }

    /// Draws the picture into the stage window, if there is one. Trouble there is
    /// said once and leaves the recording alone.
    fn show_stage(&mut self, window: Option<&StageWindow>, shared: &Shared) {
        let Some(window) = window else {
            self.stage = None;
            return;
        };
        if self.stage_failed {
            return;
        }
        if self.stage.as_ref().map(|stage| stage.handle) != Some(window.handle) {
            let from = (self.capture.width, self.capture.height);
            match Stage::new(&self.capture.device, &self.capture.context, &self.capture.frame, from, self.part, self.fps, window.handle) {
                Ok(opened) => self.stage = Some(opened),
                Err(e) => {
                    self.stage_failed = true;
                    return shared.fail(format!("Kaleido could not draw into the output window: {}", e.message()));
                }
            }
        }
        if let Err(e) = self.stage.as_mut().unwrap().show() {
            self.stage = None;
            self.stage_failed = true;
            shared.fail(format!("The output window stopped showing the picture: {}", e.message()));
        }
    }

    fn publish(&mut self, shared: &Shared) {
        let elapsed = self.window_start.elapsed();
        let rolled = elapsed >= Duration::from_millis(500);
        if rolled {
            let window = std::mem::take(&mut self.window);
            self.shown.work_ms = window.work.as_secs_f32() * 1000.0 / window.ticks.max(1) as f32;
            self.shown.megabits = window.bytes as f32 * 8.0 / 1e6 / elapsed.as_secs_f32();
            self.shown.encoded_fps = window.frames as f32 / elapsed.as_secs_f32();
            self.shown.fps_history.push(self.shown.encoded_fps);
            let extra = self.shown.fps_history.len().saturating_sub(120);
            self.shown.fps_history.drain(..extra);
            let sent: u64 = self.stream.as_ref().map_or(0, |(targets, ..)| targets.iter().map(|(s, _)| s.health().bytes.load(Relaxed)).sum());
            self.shown.stream_megabits = sent.saturating_sub(self.stream_sent) as f32 * 8.0 / 1e6 / elapsed.as_secs_f32();
            self.stream_sent = sent;
            // Adaptive bitrate adjustment when congestion skips frames or after clean recovery.
            let next_bitrate = self.stream.as_mut().and_then(|(targets, _, adapter)| {
                let skipped: u64 = targets.iter().map(|(s, _)| s.health().skipped.load(Relaxed)).sum();
                adapter.as_mut()?.update(skipped, Instant::now())
            });
            if let Some(new_bps) = next_bitrate {
                if let Some(out) = &mut self.stream_out {
                    if out.encoder.set_bitrate(new_bps) {
                        out.bitrate = new_bps;
                    }
                } else if let Some((enc, _)) = &mut self.encoder {
                    let _ = enc.set_bitrate(new_bps);
                }
            }
            self.window_start = Instant::now();
            if let (Some((_, audio)), Some(sound)) = (&self.encoder, shared.sound.lock().unwrap().as_mut()) {
                sound.names = audio.names();
            }
        }
        let flags = (
            self.recording.is_some(),
            self.recording.as_ref().is_some_and(|r| r.paused.is_some()),
            self.stream.is_some(),
            self.encoder.is_some(),
            self.replay.is_some(),
        );
        if self.published && !rolled && flags == self.last_flags && self.last_publish.elapsed() < Duration::from_millis(50) {
            return;
        }
        self.published = true;
        self.last_flags = flags;
        self.last_publish = Instant::now();
        self.shown.source = self.name.clone();
        self.shown.input = self.part.map_or((self.capture.width, self.capture.height), |[.., width, height]| (width, height));
        self.shown.refresh = self.refresh;
        self.shown.output = self.output;
        self.shown.fps = self.fps;
        let running = self.encoder.as_ref();
        self.shown.encoder = running.map_or(String::new(), |(encoder, _)| encoder.name.clone());
        self.shown.encode_ms = running.map_or(0.0, |(encoder, _)| encoder.latency() * 1000.0);
        self.shown.levels = running.map_or([0.0; 2], |(_, audio)| [0, 1].map(|i| f32::from_bits(audio.mixer.level[i].load(Relaxed))));
        self.shown.track_levels = running.map_or(Vec::new(), |(_, audio)| audio.mixer.track_levels.lock().unwrap().clone());
        if rolled || self.shown.audio_apps.is_empty() {
            self.shown.audio_apps = running.map_or(Vec::new(), |(_, audio)| audio.mixer.apps.lock().unwrap().clone());
        }
        self.shown.recording = self.recording.as_ref().filter(|r| r.is_active()).map(Recording::length);
        self.shown.paused = flags.1;
        self.shown.streaming = self.stream.as_ref().and_then(|(targets, ..)| targets.first().map(|(s, _)| s.since().elapsed()));
        self.shown.stream_live = self.stream.as_ref().is_some_and(|(targets, ..)| targets.iter().any(|(s, _)| s.health().live.load(Relaxed)));
        self.shown.stream_skipped = self.stream.as_ref().map_or(0, |(targets, ..)| targets.iter().map(|(s, _)| s.health().skipped.load(Relaxed)).sum());
        self.shown.replay = self.replay.as_ref().map(|r| (r.kept(), r.bytes()));
        self.shown.replay_on_disk = self.replay.as_ref().is_some_and(|r| r.is_on_disk());
        (self.shown.frozen, self.shown.recovered, self.shown.bordered) = (self.capture.lost(), self.capture.recovered, self.capture.bordered());
        self.shown.hdr_display = self.capture.is_hdr();
        self.shown.hdr = self.hdr;
        self.shown.privacy_active = self.privacy_active;
        self.shown.virtual_camera = self.vcam.is_some();
        self.shown.active_scene = self.active_scene;
        self.shown.protected = self.capture.protected();
        *shared.snapshot.lock().unwrap() = self.shown.clone();
    }

    /// Starts recording to `path`, unless a recording is running.
    fn record(&mut self, path: PathBuf, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        if self.recording.as_ref().is_some_and(|r| !r.is_active()) {
            self.recording = None;
        }
        if self.recording.is_some() {
            return;
        }
        let thumbnail = self.thumbnail(settings);
        self.telemetry.start_recording();
        self.rec_telemetry_path = settings.cursor_telemetry.then(|| path.clone());
        let mut recording = Recording::open(path, settings, shared, thumbnail, Event::RecordingSaved, String::new(), writers);
        // With its own encoder the file starts at that encoder's first keyframe.
        if self.rec.is_none() {
            recording.lead(formats(&self.encoder, &self.fixed), self.replay.as_ref());
        }
        self.recording = Some(recording);
    }

    fn command(&mut self, command: Command, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        match command {
            // Brief audio-tail drain lets in-flight WASAPI/AAC samples reach the file's end.
            Command::Record(false) => {
                if let Some(recording) = &mut self.recording {
                    recording.stop();
                }
            }
            Command::Pause(pause) => {
                let Some(recording) = &mut self.recording else { return };
                if recording.pause(pause) {
                    match (&self.rec, &self.encoder) {
                        (Some(rec), _) => rec.encoder.iter().for_each(Encoder::force_keyframe),
                        (None, Some((encoder, _))) => encoder.force_keyframe(),
                        (None, None) => {}
                    }
                }
            }
            Command::Bookmark => {
                if self.encoder.is_none() && self.rec.as_ref().is_none_or(|rec| rec.encoder.is_none()) {
                    return shared.fail("Nothing is being recorded to bookmark: instant replay is off");
                }
                let now = (self.epoch.elapsed().as_nanos() / 100) as i64;
                // Kept for as long as instant replay could still reach back to it.
                self.marks.retain(|mark| now - mark < 3600 * SECOND);
                self.marks.push(now);
                if let Some(recording) = &self.recording {
                    recording.mark(now);
                }
                shared.emit(Event::Bookmarked);
            }
            Command::Stream(Some(to)) => {
                let share_main = settings.codec == Codec::H264
                    && !settings.pcm_audio
                    && !self.hdr
                    && to.mute_apps.is_empty()
                    && to.height == settings.height
                    && to.fps == self.enc_fps
                    && to.bitrate == self.bitrate;
                let dedicated = if share_main {
                    None
                } else {
                    let from = (self.capture.width, self.capture.height);
                    let (_, out) = sizes(&self.capture, self.part, to.height);
                    let fps = to.fps.clamp(1, 60);
                    let made = (|| -> Result<StreamOut> {
                        let to_encoder = Converter::new(&self.capture.device, &self.capture.context, &self.capture.frame, from, self.part, out, fps, true)?;
                        let ring = encoder_ring(&self.capture.device, &to_encoder, out)?;
                        let encoder = Encoder::new_with_mode(&self.manager, Codec::H264, out, fps, to.bitrate, crate::RateControl::Cbr)?;
                        let audio = Audio::start(self.epoch, 160, false, Layout::Mixed, self.sounds.clone())?;
                        apply_stream_audio(&audio.mixer, settings, &to.mute_apps);
                        Ok(StreamOut { output: out, fps, bitrate: to.bitrate, mute_apps: to.mute_apps.clone(), to_encoder, ring, encoder, audio, warming: true, frame: None })
                    })();
                    match made {
                        Ok(out) => Some(out),
                        Err(e) => return shared.fail(format!("Could not start dedicated stream encoder: {}", e.message())),
                    }
                };
                let mut targets = Vec::new();
                match LiveOut::start(&to.url, &to.key, to.delay, shared.clone()) {
                    Ok(primary) => targets.push((primary, false)),
                    Err(why) => return shared.fail(why),
                }
                for (extra_url, extra_key) in &to.extra_destinations {
                    match LiveOut::start(extra_url, extra_key, to.delay, shared.clone()) {
                        Ok(extra) => targets.push((extra, false)),
                        Err(why) => shared.fail(format!("Extra destination skipped ({extra_url}): {why}")),
                    }
                }
                if dedicated.is_none() {
                    if let Some((encoder, _)) = &self.encoder {
                        encoder.force_keyframe();
                    }
                }
                let adapter = to.adaptive_bitrate.then(|| BitrateAdapter::new(to.bitrate, Instant::now()));
                self.stream_out = dedicated;
                (self.stream, self.stream_sent) = (Some((targets, to, adapter)), 0);
            }
            Command::Stream(None) => {
                self.stream = None;
                self.stream_out = None;
            }
            Command::Screenshot { window } => self.screenshot(window, settings, shared, writers),
            Command::ScreenshotRegion { display, part } => self.screenshot_region(display, part, settings, shared, writers),
            Command::OcrRegion { display, part } => self.ocr_region(display, part, settings, shared, writers),
            Command::PreviewReplay { back } => self.preview_replay(back, shared, writers),
            Command::SwitchScene { index, transition } => {
                if index < settings.scenes.len() && index != self.active_scene {
                    if let Some(comp) = &mut self.scene_compositor {
                        comp.start_transition(&self.capture.context, &self.capture.frame, (self.capture.width, self.capture.height), transition);
                    }
                    self.active_scene = index;
                }
            }
            // The engine loop handles these itself.
            Command::Record(true) | Command::SaveClip { .. } | Command::Apply(_) | Command::Stage(_) | Command::StageShow(_) | Command::Alert(_) | Command::Sound(_) => {}
        }
    }

    /// Saves the replay buffer from stream time `from` on to `path`.
    fn save_clip(&mut self, from: i64, path: PathBuf, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        let Some(replay) = &self.replay else {
            return shared.fail("Instant replay is off");
        };
        let packets = replay.since(from);
        let (Some(formats), false) = (formats(&self.encoder, &self.fixed), packets.is_empty()) else {
            return shared.fail("Instant replay has nothing to save yet");
        };
        let thumbnail = self.thumbnail(settings);
        if settings.cursor_telemetry {
            let start = packets.iter().find(|stored| stored.track == Track::Video && stored.key).map_or(from, |stored| stored.pts);
            let samples = self.telemetry.slice_replay(start);
            let _ = crate::telemetry::write_sidecar(&path, self.output, &samples);
        }
        writers.push(write_clip(path, packets, formats, settings, shared, thumbnail, &self.marks, Event::ClipSaved, String::new()));
    }

    /// What is on screen now, on its way from the GPU: the thumbnail of a clip
    /// saved now or a recording started now, for the thread that writes the
    /// file to collect (`small`). `None` if the settings ask for none.
    fn thumbnail(&mut self, settings: &Settings) -> Option<capture::Grab> {
        settings.library_data.as_ref()?;
        self.to_preview.convert(&self.preview.1).ok()?;
        capture::Grab::of_pooled(&self.thumb_pool, &self.capture.device, &self.capture.context, &self.preview.0).ok()
    }

    fn screenshot(&mut self, window: bool, settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        let hdr16 = settings.hdr_screenshots && !settings.jpeg_screenshots && self.capture.is_hdr() && self.capture.hdr_frame.is_some();
        let src_tex = if hdr16 { self.capture.hdr_frame.as_ref().unwrap() } else { &self.capture.frame };
        let grab = match capture::Grab::of(&self.capture.device, &self.capture.context, src_tex) {
            Ok(grab) => grab,
            Err(e) => return shared.fail(format!("The screenshot could not be taken: {}", e.message())),
        };
        // Just the window in front: cut its rectangle out of the picture of the display.
        // or, when a part of the display is being captured, just that part.
        let front = window.then(desktop::foreground_area).flatten().filter(|_| !self.capture.is_window() && !self.capture.is_camera() && self.part.is_none());
        let cut = match (front, self.part) {
            (Some((_, area)), _) => {
                let origin = self.capture.origin;
                Some((area.left - origin.x, area.top - origin.y, area.right - origin.x, area.bottom - origin.y))
            }
            (None, Some([left, top, width, height])) => Some((left as i32, top as i32, (left + width) as i32, (top + height) as i32)),
            (None, None) => None,
        };
        let jpeg = settings.jpeg_screenshots && !hdr16;
        let path = match file(settings, "Screenshot ", if jpeg { "jpg" } else { "png" }) {
            Ok(path) => path,
            Err(e) => return shared.fail(format!("Cannot save to {}: {e}", settings.folder.display())),
        };
        let shared = shared.clone();
        // Waiting for the picture, cutting it and writing it all happen off the capture thread.
        writers.push(std::thread::spawn(move || {
            let written = (|| {
                unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
                if hdr16 {
                    let (mut width, mut height, mut rgba16) = grab.wait_hdr16()?;
                    if let Some((left, top, right, bottom)) = cut {
                        let (left, top) = (left.clamp(0, width as i32) as usize, top.clamp(0, height as i32) as usize);
                        let (right, bottom) = (right.clamp(0, width as i32) as usize, bottom.clamp(0, height as i32) as usize);
                        if right > left && bottom > top {
                            let rows = rgba16.chunks_exact(width as usize * 4).skip(top).take(bottom - top);
                            rgba16 = rows.flat_map(|row| row[left * 4..right * 4].iter().copied()).collect();
                            (width, height) = ((right - left) as u32, (bottom - top) as u32);
                        }
                    }
                    return desktop::save_picture_hdr16(&path, width, height, &rgba16);
                }
                let (mut width, mut height, mut rgba) = grab.wait()?;
                if let Some((left, top, right, bottom)) = cut {
                    let (left, top) = (left.clamp(0, width as i32) as usize, top.clamp(0, height as i32) as usize);
                    let (right, bottom) = (right.clamp(0, width as i32) as usize, bottom.clamp(0, height as i32) as usize);
                    if right > left && bottom > top {
                        let rows = rgba.chunks_exact(width as usize * 4).skip(top).take(bottom - top);
                        rgba = rows.flat_map(|row| row[left * 4..right * 4].iter().copied()).collect();
                        (width, height) = ((right - left) as u32, (bottom - top) as u32);
                    }
                }
                desktop::save_picture(&path, width, height, &rgba, jpeg)
            })();
            match written {
                Ok(()) => shared.emit(Event::ScreenshotSaved(path)),
                Err(e) => shared.fail(format!("The screenshot could not be saved: {}", e.message())),
            }
        }));
    }

    fn screenshot_region(&mut self, display: usize, part: [u32; 4], settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        let same_display = matches!(settings.source, Target::Display(d) | Target::Region(d, _) if d == display);
        let hdr16 = same_display && settings.hdr_screenshots && !settings.jpeg_screenshots && self.capture.is_hdr() && self.capture.hdr_frame.is_some();
        let grab = if same_display {
            let src_tex = if hdr16 { self.capture.hdr_frame.as_ref().unwrap() } else { &self.capture.frame };
            match capture::Grab::of(&self.capture.device, &self.capture.context, src_tex) {
                Ok(grab) => Some(grab),
                Err(e) => return shared.fail(format!("The screenshot could not be taken: {}", e.message())),
            }
        } else {
            None
        };
        let jpeg = settings.jpeg_screenshots && !hdr16;
        let path = match file(settings, "Screenshot ", if jpeg { "jpg" } else { "png" }) {
            Ok(path) => path,
            Err(e) => return shared.fail(format!("Cannot save to {}: {e}", settings.folder.display())),
        };
        let shared = shared.clone();
        writers.push(std::thread::spawn(move || {
            let written = (|| -> Result<()> {
                unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
                if hdr16 {
                    let (mut width, mut height, mut rgba16) = grab.unwrap().wait_hdr16()?;
                    let [l, t, w, h] = part;
                    let (left, top) = ((l as usize).min(width as usize), (t as usize).min(height as usize));
                    let (right, bottom) = (((l + w) as usize).min(width as usize), ((t + h) as usize).min(height as usize));
                    if right > left && bottom > top {
                        let rows = rgba16.chunks_exact(width as usize * 4).skip(top).take(bottom - top);
                        rgba16 = rows.flat_map(|row| row[left * 4..right * 4].iter().copied()).collect();
                        (width, height) = ((right - left) as u32, (bottom - top) as u32);
                    }
                    return desktop::save_picture_hdr16(&path, width, height, &rgba16);
                }
                let (mut width, mut height, mut rgba) = match grab {
                    Some(grab) => grab.wait()?,
                    None => {
                        let displays = capture::displays()?;
                        let disp = displays.get(display).or_else(|| displays.first()).ok_or_else(|| Error::from(DXGI_ERROR_UNSUPPORTED))?;
                        let cap = Capture::open(disp)?;
                        capture::Grab::of(&cap.device, &cap.context, &cap.frame)?.wait()?
                    }
                };
                let [l, t, w, h] = part;
                let (left, top) = ((l as usize).min(width as usize), (t as usize).min(height as usize));
                let (right, bottom) = (((l + w) as usize).min(width as usize), ((t + h) as usize).min(height as usize));
                if right > left && bottom > top {
                    let rows = rgba.chunks_exact(width as usize * 4).skip(top).take(bottom - top);
                    rgba = rows.flat_map(|row| row[left * 4..right * 4].iter().copied()).collect();
                    (width, height) = ((right - left) as u32, (bottom - top) as u32);
                }
                desktop::save_picture(&path, width, height, &rgba, jpeg)
            })();
            match written {
                Ok(()) => shared.emit(Event::ScreenshotSaved(path)),
                Err(e) => shared.fail(format!("The screenshot could not be saved: {}", e.message())),
            }
        }));
    }

    fn ocr_region(&mut self, display: usize, part: [u32; 4], settings: &Settings, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        let same_display = matches!(settings.source, Target::Display(d) | Target::Region(d, _) if d == display);
        let grab = if same_display {
            match capture::Grab::of(&self.capture.device, &self.capture.context, &self.capture.frame) {
                Ok(grab) => Some(grab),
                Err(e) => return shared.fail(format!("OCR capture failed: {}", e.message())),
            }
        } else {
            None
        };
        let shared = shared.clone();
        writers.push(std::thread::spawn(move || {
            let pixels = (|| -> Result<(u32, u32, Vec<u8>)> {
                unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
                let (mut width, mut height, mut rgba) = match grab {
                    Some(grab) => grab.wait()?,
                    None => {
                        let displays = capture::displays()?;
                        let disp = displays.get(display).or_else(|| displays.first()).ok_or_else(|| Error::from(DXGI_ERROR_UNSUPPORTED))?;
                        let cap = Capture::open(disp)?;
                        capture::Grab::of(&cap.device, &cap.context, &cap.frame)?.wait()?
                    }
                };
                let [l, t, w, h] = part;
                let (left, top) = ((l as usize).min(width as usize), (t as usize).min(height as usize));
                let (right, bottom) = (((l + w) as usize).min(width as usize), ((t + h) as usize).min(height as usize));
                if right > left && bottom > top {
                    let rows = rgba.chunks_exact(width as usize * 4).skip(top).take(bottom - top);
                    rgba = rows.flat_map(|row| row[left * 4..right * 4].iter().copied()).collect();
                    (width, height) = ((right - left) as u32, (bottom - top) as u32);
                }
                Ok((width, height, rgba))
            })();
            match pixels {
                Ok((w, h, rgba)) => match crate::ocr::recognize_rgba(w, h, &rgba) {
                    Ok(text) if text.is_empty() => shared.fail("No text was recognized in that region"),
                    Ok(text) => shared.emit(Event::OcrText(text)),
                    Err(why) => shared.fail(why),
                },
                Err(e) => shared.fail(format!("OCR capture failed: {}", e.message())),
            }
        }));
    }

    fn preview_replay(&mut self, back: Duration, shared: &Arc<Shared>, writers: &mut Vec<JoinHandle<()>>) {
        let Some(replay) = &self.replay else {
            return shared.fail("Instant replay is off");
        };
        let Some(end) = replay.end() else {
            return shared.fail("Instant replay has nothing to preview yet");
        };
        let Some(video) = self.encoder.as_ref().and_then(|(enc, _)| enc.format()) else {
            return shared.fail("Instant replay has nothing to preview yet");
        };
        let target = end - (back.as_nanos() / 100) as i64;
        let all = replay.since(target);
        let mut gop: Vec<replay::Stored> = Vec::new();
        for stored in all {
            if stored.track != Track::Video {
                continue;
            }
            if !gop.is_empty() && stored.key && stored.pts > target {
                break;
            }
            gop.push(stored);
            if gop.len() >= 150 {
                break;
            }
        }
        if gop.is_empty() {
            return shared.fail("Instant replay has nothing to preview yet");
        }
        let first_pts = gop[0].pts;
        let offset = Duration::from_nanos((target - first_pts).max(0) as u64 * 100);
        let shared = shared.clone();
        static SEQ: AtomicU32 = AtomicU32::new(1);
        let seq = SEQ.fetch_add(1, Relaxed);
        writers.push(std::thread::spawn(move || {
            let dir = std::env::temp_dir().join("Kaleido");
            let _ = std::fs::create_dir_all(&dir);
            let tmp = dir.join(format!("replay-preview-{}-{seq}.mp4", std::process::id()));
            let ok = (|| -> std::io::Result<()> {
                let mut reader = replay::Reader::default();
                let mut f = Fmp4::create(&tmp, &video, &[])?;
                for stored in &gop {
                    f.write(&reader.load(stored)?)?;
                }
                f.finish()
            })();
            let frame = ok.ok().and_then(|()| {
                let mut viewer = crate::reader::Viewer::open_within(&tmp, (960, 540))?;
                viewer.frame_mode(offset, true).or_else(|| viewer.frame_mode(Duration::ZERO, false))
            });
            let _ = std::fs::remove_file(&tmp);
            match frame {
                Some((width, height, rgba)) => shared.emit(Event::ReplayPreview { width, height, rgba, back }),
                None => shared.fail("Could not decode replay preview frame on this PC"),
            }
        }));
    }
}

//// The main source's formats: its video, and its own sound.
fn formats(encoder: &Option<(Encoder, Audio)>, fixed: &Fixed) -> Option<Formats> {
    let (video, audio) = encoder.as_ref()?;
    Formats::new(video, Some(&Sound::of(audio, (fixed.layout.clone(), fixed.audio_kilobits, fixed.pcm_audio))))
}

/// Writes a clip on a thread of its own, from packets shared with the replay
/// buffer: taking them is instant, and the file is written off the capture
/// thread. `marks` are the source's bookmarks in stream time; the ones the clip
/// reaches back to are kept with it. `saved` is the event that tells of it;
/// `who` names the source in what goes wrong.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_clip(path: PathBuf, packets: Vec<replay::Stored>, formats: Formats, settings: &Settings, shared: &Arc<Shared>, thumbnail: Option<capture::Grab>, marks: &[i64], saved: fn(PathBuf) -> Event, who: String) -> JoinHandle<()> {
    let (shared, beside, container) = (shared.clone(), settings.library_data.clone(), settings.container);
    // The bookmarks the clip reaches back to, as times in the clip.
    let start = packets.iter().find(|stored| stored.track == Track::Video && stored.key).map_or(0, |stored| stored.pts);
    let marks: Vec<i64> = marks.iter().filter(|&&mark| mark >= start).map(|mark| mark - start).collect();
    std::thread::spawn(move || {
        let formats = formats;
        let written = (|| {
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
            let mut reader = replay::Reader::default();
            // Our own MP4/MOV/MKV writer preserves audio track names, lossless PCM, AV1, HDR10, and embedded chapters.
            if container != crate::Container::Mp4 || !formats.names.is_empty() || formats.pcm_audio || formats.video.codec == Codec::Av1 || formats.video.hdr || !marks.is_empty() {
                let mut file = crate::mkv::Writer::create(container, &path, &formats.video, &formats.names, formats.pcm_audio)?;
                for stored in &packets {
                    file.write(&reader.load(stored)?)?;
                }
                file.set_marks(&marks);
                return Ok(file.finish()?);
            }
            let mut mux = Mux::create(&path, &formats.sink.0, &formats.sink.1)?;
            for stored in &packets {
                mux.write(&reader.load(stored)?)?;
            }
            mux.finish()
        })();
        if let (Ok(()), Some(folder)) = (&written, &beside) {
            if let Some(grab) = thumbnail {
                keep_small(folder, &path, grab);
            }
            desktop::keep_marks(folder, &path, &marks);
        }
        match written {
            Ok(()) => shared.emit(saved(path)),
            Err(e) => shared.fail(format!("{who}The clip could not be saved: {}", e.message())),
        }
    })
}

/// Collects a thumbnail from the GPU and thins it out: every second or third
/// pixel, since about 480 across is plenty for a card. Then keeps it beside `of`.
fn keep_small(folder: &std::path::Path, of: &std::path::Path, grab: capture::Grab) {
    let Ok((width, height, rgba)) = grab.wait() else { return };
    let step = width.div_ceil(480).max(1) as usize;
    let rows = rgba.chunks_exact(width as usize * 4).step_by(step);
    let small: Vec<u8> = rows.flat_map(|row| row.chunks_exact(4).step_by(step).flatten().copied()).collect();
    desktop::keep_thumbnail(folder, of, &(width.div_ceil(step as u32), height.div_ceil(step as u32), small));
}
/// Makes a source's replay buffer what the settings ask for, for video at
/// `bitrate`: the buffer goes on as it is where it can.
pub(crate) fn follow_replay(replay: &mut Option<ReplayBuffer>, settings: &Settings, bitrate: u32) {
    let Some(keep) = settings.replay else {
        *replay = None;
        return;
    };
    // What the buffer will weigh: the video at its bit rate, plus every audio track.
    let audio_bytes = if settings.pcm_audio { 192_000 } else { settings.audio_kilobits as u64 * 125 };
    let per_second = bitrate as u64 / 8 + layout(settings).tracks() as u64 * audio_bytes;
    let weight = per_second * keep.as_secs().max(1);
    let on_disk = weight > REPLAY_MEMORY;
    match replay {
        Some(buffer) if buffer.is_on_disk() == on_disk => buffer.set_keep(keep),
        // A change between memory and files starts the buffer afresh.
        _ => *replay = Some(new_replay(keep, weight)),
    }
}

/// A replay buffer for `keep` that is expected to weigh `weight` bytes: in memory
/// if that is modest, else in temporary files, as far as the disk has room.
/// Each source's buffer has a folder of its own.
pub(crate) fn new_replay(keep: Duration, weight: u64) -> ReplayBuffer {
    static MADE: AtomicU32 = AtomicU32::new(0);
    if weight <= REPLAY_MEMORY {
        return ReplayBuffer::new(keep, REPLAY_MEMORY as usize);
    }
    let home = std::env::temp_dir().join("Kaleido");
    let ours = format!("replay-{}-", std::process::id());
    let folder = home.join(format!("{ours}{}", MADE.fetch_add(1, Relaxed)));
    // What a crashed Kaleido left behind. A running one keeps its files open,
    // and those cannot be deleted from here. This one's own are left alone: a
    // folder another source made a moment ago may not have a file in it yet.
    for stale in std::fs::read_dir(&home).into_iter().flatten().flatten() {
        if !stale.file_name().to_string_lossy().starts_with(&ours) {
            let _ = std::fs::remove_dir_all(stale.path());
        }
    }
    let _ = std::fs::create_dir_all(&home);
    let mut free = 0u64;
    unsafe {
        let _ = GetDiskFreeSpaceExW(&HSTRING::from(home.as_os_str()), Some(&mut free), None, None);
    }
    // A quarter over the estimate, for busy scenes; never the disk's last gigabytes.
    let budget = (weight + weight / 4).min(free.saturating_sub(DISK_RESERVE));
    match ReplayBuffer::on_disk(keep, budget as usize, &folder) {
        Ok(buffer) if budget > REPLAY_MEMORY => buffer,
        _ => ReplayBuffer::new(keep, REPLAY_MEMORY as usize),
    }
}

/// The thread that owns one recording's file. It ends, and completes the file,
/// when the engine drops its end of the channel. `saved` is the event that
/// tells of the finished file; `who` starts what is said when it goes wrong.
fn record(path: PathBuf, container: crate::Container, inbox: Receiver<ToFile>, shared: Arc<Shared>, beside: Option<PathBuf>, mut thumbnail: Option<capture::Grab>, saved: fn(PathBuf) -> Event, who: &str) {
    let mut marks = Vec::new();
    let written = (|| -> std::io::Result<bool> {
        let mut file = None;
        for message in inbox {
            match (message, &mut file) {
                (ToFile::Formats(formats), _) => {
                    file = Some(crate::mkv::Writer::create(container, &path, &formats.video, &formats.names, formats.pcm_audio)?);
                    if let (Some(folder), Some(grab)) = (&beside, thumbnail.take()) {
                        keep_small(folder, &path, grab);
                    }
                }
                (ToFile::Lead(lead), Some(file)) => {
                    let mut reader = replay::Reader::default();
                    for stored in &lead {
                        if let Ok(packet) = reader.load(stored) {
                            file.write(&packet)?;
                        }
                    }
                }
                (ToFile::Lead(_), None) => {}
                (ToFile::Mark(at), _) => marks.push(at),
                (ToFile::Packet(packet), Some(file)) => file.write(&packet)?,
                (ToFile::Packet(_), None) => {}
            }
        }
        match file {
            Some(mut file) => {
                file.set_marks(&marks);
                file.finish().map(|()| true)
            }
            None => Ok(false),
        }
    })();
    if let (Ok(true), Some(folder)) = (&written, &beside) {
        desktop::keep_marks(folder, &path, &marks);
    }
    match written {
        Ok(true) => shared.emit(saved(path)),
        Ok(false) => shared.fail(format!("{who}The recording was too short to save")),
        Err(e) => shared.fail(format!("{who}Recording stopped: {e}")),
    }
}

/// A new file name that does not exist yet, stamped with local time. With a
/// folder per program, it goes into a folder named after the program in front
/// and carries its name: "Starfall\Starfall Clip 2026-11-14 20-15-02.mp4".
fn file(settings: &Settings, kind: &str, extension: &str) -> std::io::Result<PathBuf> {
    Ok(files(settings, kind, extension, &[])?.remove(0))
}

/// Formats a filename stem from an optional user template (`{app}`, `{kind}`, `{date}`, `{time}`, `{res}`, `{fps}`).
/// An empty template keeps Kaleido's default `"{app} {kind}{date} {time}"` format.
pub(crate) fn format_filename(template: &str, app: &str, kind: &str, date: &str, time: &str, res: &str, fps: u32) -> String {
    let tpl = template.trim();
    if tpl.is_empty() {
        return format!("{app} {kind}{date} {time}");
    }
    let kind_word = match kind.trim() {
        "" => "Recording",
        other => other,
    };
    let raw = tpl
        .replace("{app}", app)
        .replace("{kind}", kind_word)
        .replace("{date}", date)
        .replace("{time}", time)
        .replace("{res}", res)
        .replace("{fps}", &fps.to_string());
    let clean: String = raw.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
    let short: String = clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    let trimmed = short.trim_end_matches(['.', ' ']).to_owned();
    if trimmed.is_empty() { format!("{app} {kind}{date} {time}") } else { trimmed }
}

/// The files of one recording or clip: the main source's, as `file` names
/// it, then one for each of the `others`, the extra sources, by their names.
/// All in one folder, under one time stamp, none there yet.
pub(crate) fn files(settings: &Settings, kind: &str, extension: &str, others: &[String]) -> std::io::Result<Vec<PathBuf>> {
    let front = settings.per_app_folders.then(desktop::foreground).flatten().map(|front| front.name);
    let folder = front.as_ref().map_or(settings.folder.clone(), |name| settings.folder.join(name));
    std::fs::create_dir_all(&folder)?;
    let t = unsafe { GetLocalTime() };
    let date = format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay);
    let time = format!("{:02}-{:02}-{:02}", t.wHour, t.wMinute, t.wSecond);
    let res = settings.height.map_or_else(|| "Source".to_owned(), |h| format!("{h}p"));
    let stem = format_filename(&settings.filename_template, front.as_deref().unwrap_or("Kaleido"), kind, &date, &time, &res, settings.fps);
    Ok(group(&stem, extension, others, |name| folder.join(name).exists()).into_iter().map(|name| folder.join(name)).collect())
}

/// The names of the files of one save, one for each source: `stem` for the
/// main source, then `stem` and each other source's name, so that they sort
/// together and say which is which: "Starfall Clip 2026-11-14 20-15-02.mp4",
/// "Starfall Clip 2026-11-14 20-15-02 · Display 2.mp4". If any is `taken`,
/// all of them get the next number, so that they keep one stem.
fn group(stem: &str, extension: &str, others: &[String], taken: impl Fn(&str) -> bool) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for other in others {
        // A display is its number; its size is in the file. Two sources of one name are told apart.
        let short = match other.split_once(" · ") {
            Some((display, _)) if display.starts_with("Display") => display,
            _ => other,
        };
        let label = desktop::file_name(short);
        let label = match labels.iter().filter(|seen| seen.starts_with(&label)).count() {
            0 => label,
            n => format!("{label} {}", n + 1),
        };
        labels.push(label);
    }
    (1..)
        .map(|n| {
            let stem = if n == 1 { stem.to_owned() } else { format!("{stem} ({n})") };
            std::iter::once(format!("{stem}.{extension}")).chain(labels.iter().map(|label| format!("{stem} · {label}.{extension}"))).collect::<Vec<String>>()
        })
        .find(|names| !names.iter().any(|name| taken(name)))
        .unwrap()
}

/// Says in the user's terms why capture could not run.
pub(crate) fn explain(error: &Error) -> String {
    let code = error.code();
    if code == DXGI_ERROR_UNSUPPORTED {
        "This display cannot be captured: Windows does not offer Desktop Duplication for it here".to_owned()
    } else if code == DXGI_ERROR_MODE_CHANGE_IN_PROGRESS {
        "The display changed. Capture is starting again".to_owned()
    } else if code == E_HANDLE {
        "The window being captured is gone. Pick another source".to_owned()
    } else if code == E_ACCESSDENIED {
        "Windows is showing a protected screen. Capture resumes when it is gone".to_owned()
    } else if code == MF_E_TOPO_CODEC_NOT_FOUND {
        "No hardware H.264 encoder was found for this display's graphics card".to_owned()
    } else {
        format!("Capture stopped: {} ({code:?})", error.message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_automatic_bit_rate_grows_slower_than_the_frame_rate_above_60() {
        let megabits = |fps| automatic_bitrate((1920, 1080), fps, Quality::High) as f64 / 1e6;
        assert!((megabits(60) - 34.8).abs() < 0.2);
        assert!((megabits(30) - 17.4).abs() < 0.1, "half the frames, half the bits");
        assert!((megabits(120) - 54.7).abs() < 0.5);
        assert!((megabits(240) - 85.8).abs() < 0.5, "not the 139 Mb/s that four times 60 fps would be");
        assert!((automatic_bitrate((1280, 720), 60, Quality::Low) as f64 / 1e6 - 3.9).abs() < 0.1);
        assert!(automatic_bitrate((1920, 1080), 60, Quality::Lossless) > automatic_bitrate((1920, 1080), 60, Quality::High) * 2);
    }

    #[test]
    fn segment_splitting_triggers_only_on_keyframes_past_duration_limit() {
        let limit = Some(Duration::from_secs(300));
        assert!(!should_split_segment(None, 400 * SECOND, true, limit));
        assert!(!should_split_segment(Some(0), 400 * SECOND, true, None));
        assert!(!should_split_segment(Some(0), 299 * SECOND, true, limit));
        assert!(!should_split_segment(Some(0), 305 * SECOND, false, limit), "must wait for keyframe");
        assert!(should_split_segment(Some(0), 300 * SECOND, true, limit));
        assert!(should_split_segment(Some(10 * SECOND), 310 * SECOND, true, limit));
    }

    #[test]
    fn the_files_of_one_save_share_a_stamp_and_sort_together() {
        let stem = "Starfall Clip 2026-11-14 20-15-02";
        let others = ["Display 2 · 2560×1440".to_owned(), "#general | Friends - Discord".to_owned(), "Display 2 · 1920×1080".to_owned()];
        let names = group(stem, "mp4", &others, |_| false);
        assert_eq!(names, [
            "Starfall Clip 2026-11-14 20-15-02.mp4",
            "Starfall Clip 2026-11-14 20-15-02 · Display 2.mp4",
            "Starfall Clip 2026-11-14 20-15-02 · #general Friends - Discord.mp4",
            "Starfall Clip 2026-11-14 20-15-02 · Display 2 2.mp4",
        ]);
        // One of them is there already: every one takes the next number, so they still match.
        let names = group(stem, "mp4", &others[..1], |name| name == "Starfall Clip 2026-11-14 20-15-02 · Display 2.mp4");
        assert_eq!(names, ["Starfall Clip 2026-11-14 20-15-02 (2).mp4", "Starfall Clip 2026-11-14 20-15-02 (2) · Display 2.mp4"]);
        // Alone, the main source's file is named as it always was.
        assert_eq!(group(stem, "mp4", &[], |name| !name.contains("(3)")), ["Starfall Clip 2026-11-14 20-15-02 (3).mp4"]);
        // Sorted by name, a save's files stand together between the saves before and after it.
        let mut sorted = vec!["Starfall Clip 2026-11-14 20-15-03.mp4".to_owned(), "Starfall Clip 2026-11-14 20-15-01.mp4".to_owned()];
        let mut save = group(stem, "mp4", &others[..2], |_| false);
        sorted.extend(save.clone());
        sorted.sort();
        save.sort();
        assert_eq!(&sorted[1..4], &save[..]);
    }

    #[test]
    fn cfr_frames_fills_gaps_and_caps_long_stalls() {
        assert_eq!(cfr_frames(None, 10, true, 60), [10]);
        assert_eq!(cfr_frames(Some(10), 10, true, 60), Vec::<u64>::new());
        assert_eq!(cfr_frames(Some(10), 11, true, 60), [11]);
        assert_eq!(cfr_frames(Some(10), 14, true, 60), [11, 12, 13, 14]);
        assert_eq!(cfr_frames(Some(10), 200, true, 5), [196, 197, 198, 199, 200]);
        assert_eq!(cfr_frames(Some(10), 14, false, 60), [14]);
    }

    #[test]
    fn filename_template_substitutes_tokens_and_falls_back_cleanly() {
        assert_eq!(format_filename("", "Starfall", "Clip ", "2026-11-14", "20-15-02", "1080p", 60), "Starfall Clip 2026-11-14 20-15-02");
        assert_eq!(
            format_filename("{date}_{app}_{kind}_{res}_{fps}fps_{time}", "Starfall", "", "2026-11-14", "20-15-02", "1440p", 120),
            "2026-11-14_Starfall_Recording_1440p_120fps_20-15-02"
        );
        assert_eq!(
            format_filename("{app}:{kind}? {date}", "Half-Life", "Clip ", "2026-11-14", "20-15-02", "1080p", 60),
            "Half-Life Clip 2026-11-14"
        );
        assert_eq!(format_filename("<>|", "Starfall", "Clip ", "2026-11-14", "20-15-02", "1080p", 60), "Starfall Clip 2026-11-14 20-15-02");
    }
}