//! Everything live in Kaleido: capture, encode, the replay buffer, writing files.
//!
//! The engine runs on its own thread. A caller sends it commands and reads back
//! state; neither call ever waits for the engine.
//!
//! - A command cannot fail at the call. What it did arrives later as an [`Event`].
//! - Changing the source, size, frame rate, quality or audio bit rate while a
//!   recording runs takes effect when that recording stops.
//! - Dropping the [`Engine`] finishes the open recording before it returns.
//! - Protected video (DRM) is black where Windows blacks it out, and
//!   [`Snapshot::protected`] says so; nothing else stops or starts again.
//! - When Windows takes the desktop away for a moment, everything keeps running
//!   on the last picture. When capture has to start again (the display changed
//!   its size), a running recording is completed and goes on in a new file.
//! - The engine puts its process one priority step above ordinary programs, and
//!   its capture, encoder and sound threads ahead within it, so that a game or
//!   a build using every core does not cost frames.
//! - Frames stay on the GPU from capture to encoder. Video is encoded once: the
//!   recording and the replay buffer get the same packets.
//! - Sources in [`Settings::extra_sources`] are recorded beside the main one,
//!   each with its own capture, encoder and replay buffer, each to files of its
//!   own that carry the main source's sound. A recording or a clip makes a file
//!   for every source.
mod alert;
mod audio;
mod browser;
mod camera;
mod capture;
mod convert;
mod desktop;
mod encode;
mod extra;
mod fmp4;
mod gif;
mod hdr;
mod mkv;
mod mux;
mod ocr;
mod offline;
mod overlay_gfx;
mod pipeline;
mod playback;
mod pointer;
mod probe;
mod reader;
pub mod replay;
mod rtmp;
mod scaler;
mod scene;
mod shrink;
mod sound;
mod srt;
mod stage;
mod stage_sound;
mod telemetry;
mod tls;
mod ts;
mod vcam;
mod voice;
mod vst3;
mod webm;

pub use alert::{Alert, Place};
pub use audio::{AppTrack, Heard, MICROPHONE, SYSTEM};
pub use camera::{CameraInfo, PipShape, WebcamPip, cameras};
#[doc(hidden)]
pub use capture::{lose_desktop, pretend_click};
pub use encode::{Codec, RateControl, codecs};
#[doc(hidden)]
pub use encode::limit_encoders;
pub use gif::gif;
pub use ocr::{recognize_bgra, recognize_file, recognize_rgba};
pub use desktop::{Foreground, OpenWindow, export_edl, foreground, forget, format_edl, keep_marks, marks, open_windows, read_picture_bgra, running, save_picture, save_picture_hdr16, thumbnail_file};
pub use playback::{MediaPlayer, PlaybackState};
pub use probe::{Info, probe};
pub use reader::{Viewer, offset_marks, trim, trim_with_marks, verify};
pub use scene::{LayerKind, Scene, SceneLayer, Transition, TransitionKind};
pub use shrink::{ShrinkPlan, shrink_plan, shrink_video};
pub use sound::Sound;
#[doc(hidden)]
pub use sound::decode_track as decode_sound;
pub use stage::{StageMode, StagePick, StageSource, TITLE as STAGE_TITLE, window as stage_window};
pub use stage_sound::{Output as SoundOutput, StageSound, inputs as sound_inputs, outputs as sound_outputs, quiet_output};
pub use vcam::virtual_camera_supported;
pub use voice::Voice;
pub use vst3::{Vst3Plugin, vst3_plugins};
pub use webm::webm;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Which thing to capture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    /// A display, by its place among the displays: 0 is the primary one.
    Display(usize),
    /// One window, by its handle: what it shows, wherever it is and whatever
    /// covers it. Windows 10 draws a yellow border round a captured window.
    Window(isize),
    /// A part of a display: the display, then left, top, width and height in
    /// its pixels. A part that reaches past the display is cut to fit.
    Region(usize, [u32; 4]),
    /// A webcam or UVC capture card, by its place in [`cameras`].
    Camera(usize),
}

/// Something that can be captured.
#[derive(Clone, Debug)]
pub struct Source {
    /// A display's number and size, or a window's title.
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Refresh rate in Hz. For a window, the primary display's.
    pub refresh: u32,
    pub target: Target,
}

/// What can be captured right now: the displays (primary first), connected
/// cameras and capture cards, then the open windows of other programs.
pub fn sources() -> Vec<Source> {
    let displays = capture::displays().unwrap_or_default();
    let refresh = displays.first().map_or(60, |display| display.refresh);
    let displays = displays.iter().enumerate().map(|(i, d)| Source { name: d.name.clone(), width: d.width, height: d.height, refresh: d.refresh, target: Target::Display(i) });
    let cams = camera::cameras().into_iter().map(|c| Source { name: c.name, width: 1920, height: 1080, refresh: 60, target: Target::Camera(c.index) });
    let windows = desktop::windows().into_iter().map(|(handle, name, width, height)| Source { name, width, height, refresh, target: Target::Window(handle) });
    displays.chain(cams).chain(windows).collect()
}

/// The programs with a window on display `at` (counted as `Target::Display`
/// counts them), in small letters, each once: whose sound goes with it.
pub fn programs_on_display(at: usize) -> Vec<String> {
    desktop::programs_of(Target::Display(at))
}

/// Where each display is on the desktop, in pixels (left, top, right, bottom),
/// in the order `Target::Display` counts them: the primary one first.
pub fn display_areas() -> Vec<[i32; 4]> {
    capture::displays().unwrap_or_default().iter().map(|display| display.area).collect()
}

/// What happens when the captured picture changes size while it is being
/// recorded: a game switching from 2560×1440 to a stretched 1280×960, a window
/// dragged to another size.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Resize {
    /// The recording goes on in a new file, at the new size.
    NewFile,
    /// The file goes on at its size; the new picture is fitted in, with black
    /// bars where its shape differs.
    #[default]
    Fit,
    /// The file goes on at its size; the new picture is stretched to fill it.
    Stretch,
}

/// How transparent pixels in a captured window are composited.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WindowBackdrop {
    /// Keep the window surface as Windows delivers it.
    #[default]
    Preserve,
    /// Composite transparent areas over solid black.
    Black,
    /// Composite transparent areas over chroma-key green (#00FF00).
    ChromaGreen,
}

/// Output file container format for recordings and clips.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Container {
    #[default]
    Mp4,
    Mkv,
    Mov,
}

impl Container {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Mov => "mov",
        }
    }
}

/// GPU downscaling filter when output resolution is smaller than source resolution.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ScaleFilter {
    #[default]
    Bilinear,
    Bicubic,
    Lanczos,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quality {
    Low,
    Medium,
    High,
    Lossless,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    /// One of [`sources`]. A display that is not there falls back to the
    /// primary one; a window that is not there is a problem the snapshot reports.
    pub source: Target,
    /// Height of the video in pixels. `None`, or a height above the source's,
    /// keeps the source size. The width follows the source's shape.
    pub height: Option<u32>,
    pub fps: u32,
    /// The video format. If this display's graphics card has no encoder for it,
    /// the engine says so in an event and uses H.264.
    pub codec: Codec,
    pub quality: Quality,
    /// Output container format for clips and recordings (MP4, MKV, or MOV).
    pub container: Container,
    /// GPU downscaling filter (Bilinear, Bicubic, or Lanczos-3) when output is smaller than source.
    pub scale_filter: ScaleFilter,
    /// Optional automatic recording split duration (e.g. 5, 15, 30, 60 min); `None` records one file.
    pub segment_duration: Option<Duration>,
    /// Draw the mouse pointer into the video.
    pub cursor: bool,
    /// Draw a ring round the pointer at each mouse click. Displays only: in a
    /// captured window the pointer is Windows' to draw.
    pub clicks: bool,
    /// How much instant replay keeps. `None` turns it off.
    pub replay: Option<Duration>,
    /// Where recordings, clips and screenshots go. Created when needed.
    pub folder: PathBuf,
    /// Give each game or program its own folder inside `folder`, and name its
    /// files after it. What counts is the program in front when the file starts.
    pub per_app_folders: bool,
    /// Save screenshots as JPEG instead of PNG.
    pub jpeg_screenshots: bool,
    /// On an HDR display, save 16-bit HDR10 PQ PNG screenshots instead of tone-mapped SDR.
    pub hdr_screenshots: bool,
    /// How transparent areas of a captured window are filled.
    pub window_backdrop: WindowBackdrop,
    /// Where to keep what a library shows beside each clip and recording: a
    /// small picture taken as the file is made (`thumbnail_file` names it; it
    /// serves where Windows has no thumbnail to give, such as HEVC without
    /// Windows' HEVC decoder) and its bookmarks (`marks` reads them). `None`:
    /// neither is kept.
    pub library_data: Option<PathBuf>,
    /// Record what the PC plays, and the microphone.
    pub system_audio: bool,
    pub microphone: bool,
    /// Write several audio tracks instead of one. The first is always everything
    /// mixed, which is what a player plays; editors see them all. With no
    /// `app_tracks` the others are system sound alone and the microphone alone.
    pub separate_audio: bool,
    /// With `separate_audio`: programs that get a track of their own. The tracks
    /// are then the mix, every other program, the microphone, and one per entry.
    pub app_tracks: Vec<AppTrack>,
    /// With `separate_audio`, when above 0, `app_tracks` is not used: the tracks
    /// are the mix, the microphone, and this many tracks that programs take as
    /// they start making sound. Each is named after its program and keeps it
    /// while the engine's sound runs. A program that comes when all are taken
    /// is in the mix only.
    pub program_tracks: usize,
    /// Programs recorded nowhere, not even in the mix, in any layout: names
    /// without ".exe". Case does not matter. Changing it takes effect at once.
    pub left_out: Vec<String>,
    /// Volume of each as a multiplier, 1.0 for unchanged: `[SYSTEM, MICROPHONE]`.
    pub gain: [f32; 2],
    /// AAC bit rate. The encoder offers 96, 128, 160 and 192; others go to the nearest.
    pub audio_kilobits: u32,
    /// Write uncompressed 16-bit 48 kHz stereo PCM (`sowt`) instead of AAC for local recordings and clips.
    pub pcm_audio: bool,
    /// What is done to the microphone before it is mixed and recorded.
    pub voice: Voice,
    /// Optional sidechain voice auto-ducking in negative dB (e.g. `-6.0`, `-12.0`), lowering system audio while speaking.
    pub ducking_db: Option<f32>,
    /// Optional VST3 plugin binary path run on the microphone chain after built-in treatment.
    pub vst3_plugin: Option<PathBuf>,
    /// The video bit rate, in bits a second. `None` works it out from the
    /// picture size, the frame rate and `quality`.
    pub bitrate: Option<u32>,
    /// Rate control mode for live capture and replay (VBR, constant quality or CBR).
    pub rate_control: RateControl,
    /// Enforce constant frame rate timestamps by repeating missed frame slots.
    pub cfr: bool,
    /// Record 10-bit HDR10 (BT.2020 PQ) on HDR displays when codec is HEVC or AV1.
    /// When false, HDR displays are automatically tone-mapped to SDR.
    pub hdr: bool,
    /// What a change of the captured picture's size does to what is recorded.
    pub resize: Resize,
    /// Sources recorded beside `source`, each to files of its own: another
    /// display, a window. Each keeps its own instant replay; a clip saves the
    /// same moments of every source, and a recording records them all. They
    /// take the codec, quality, pointer and replay settings above. Nothing is
    /// drawn on them (alerts, the output window, the stream and screenshots are
    /// `source`'s alone), and each needs a hardware encoder of its own: one the
    /// graphics card will not give is a problem in [`Snapshot::extras`], and
    /// the others go on.
    pub extra_sources: Vec<ExtraSource>,
    /// Which of instant replay and recording `source` is in. It is captured
    /// either way: its sound, preview, screenshots and the output window are
    /// the engine's whatever it records.
    pub main_roles: Roles,
    /// Recording's own picture and sound. The fields above (`height`, `fps`,
    /// `codec`, `quality`, `bitrate` and the sound's) are then instant replay's,
    /// and a recording of `source` gets an encoder and a sound capture of its
    /// own while it runs. `None`: a recording is made from instant replay's.
    pub record: Option<RecordProfile>,
    /// The output window's sound, for Discord: `None` for none.
    pub stage_sound: Option<StageSound>,
    /// System audio output device id (`None` follows Windows default).
    pub system_device: Option<String>,
    /// Microphone capture device id (`None` follows Windows default).
    pub mic_device: Option<String>,
    /// Optional second audio capture device id mixed alongside the microphone.
    pub extra_input: Option<String>,
    /// Play the treated microphone onto the default output so the user can hear it.
    pub mic_monitor: bool,
    /// Per-application gain multipliers (lowercase name without ".exe", gain 0.0..=2.0).
    pub app_gains: Vec<(String, f32)>,
    /// Optional GPU webcam picture-in-picture overlay drawn over the main capture.
    pub webcam_pip: Option<WebcamPip>,
    /// Automatic voice-spike bookmarking threshold in dBFS (e.g. -18, -12, -6), or `None` when off.
    pub auto_bookmark_db: Option<f32>,
    /// Custom file name stem template supporting `{app}`, `{kind}`, `{date}`, `{time}`, `{res}`, `{fps}`. Empty uses Kaleido's default naming.
    pub filename_template: String,
    /// Freeze display capture and hide keystroke overlay while any listed program is in front (lowercase names without `.exe`).
    pub privacy_apps: Vec<String>,
    /// Draw pressed keys and mouse buttons in the bottom-left corner of the video.
    pub keystroke_overlay: bool,
    /// Optional persistent GPU text/watermark overlay (`(text, corner)`).
    pub text_overlay: Option<(String, Place)>,
    /// Publish capture to Windows 11 Virtual Camera when supported and registered.
    pub virtual_camera: bool,
    /// Save normalized cursor & click telemetry (`<video>.cursor.json`) beside recordings and clips.
    pub cursor_telemetry: bool,
    /// Multi-layer scenes composited on the GPU (empty = direct passthrough of main capture).
    pub scenes: Vec<Scene>,
    /// Index of the active scene in `scenes`.
    pub active_scene: usize,
    /// Default GPU transition played when switching scenes.
    pub transition: Transition,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: Target::Display(0),
            height: None,
            fps: 60,
            codec: Codec::H264,
            quality: Quality::Medium,
            container: Container::Mp4,
            scale_filter: ScaleFilter::Bilinear,
            segment_duration: None,
            cursor: true,
            clicks: false,
            replay: None,
            folder: std::env::temp_dir(),
            per_app_folders: false,
            jpeg_screenshots: false,
            hdr_screenshots: false,
            window_backdrop: WindowBackdrop::Preserve,
            library_data: None,
            system_audio: true,
            microphone: false,
            separate_audio: false,
            app_tracks: Vec::new(),
            program_tracks: 0,
            left_out: Vec::new(),
            gain: [1.0, 1.0],
            audio_kilobits: 192,
            pcm_audio: false,
            voice: Voice::default(),
            ducking_db: None,
            vst3_plugin: None,
            bitrate: None,
            rate_control: RateControl::Vbr,
            cfr: true,
            hdr: false,
            resize: Resize::Fit,
            extra_sources: Vec::new(),
            main_roles: Roles::default(),
            record: None,
            stage_sound: None,
            system_device: None,
            mic_device: None,
            extra_input: None,
            mic_monitor: false,
            app_gains: Vec::new(),
            webcam_pip: None,
            auto_bookmark_db: None,
            filename_template: String::new(),
            privacy_apps: Vec::new(),
            keystroke_overlay: false,
            text_overlay: None,
            virtual_camera: false,
            cursor_telemetry: false,
            scenes: Vec::new(),
            active_scene: 0,
            transition: Transition::default(),
        }
    }
}

/// Which of instant replay and recording a source is in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Roles {
    pub replay: bool,
    pub record: bool,
}

impl Default for Roles {
    fn default() -> Self {
        Self { replay: true, record: true }
    }
}

/// Recording's own picture and sound, apart from instant replay's.
#[derive(Clone, PartialEq, Debug)]
pub struct RecordProfile {
    /// The part of the main source's display that is recorded (left, top,
    /// width, height), when it is another than instant replay's: the display
    /// is captured once, and each takes its own part. `None`: the whole of it.
    /// Unused unless `whole_or_part` is set.
    pub part: Option<[u32; 4]>,
    /// Recording takes `part` of the main source's display, not replay's part.
    pub whole_or_part: bool,
    /// As [`Settings::height`], [`Settings::fps`] and the rest.
    pub height: Option<u32>,
    pub fps: u32,
    pub codec: Codec,
    pub quality: Quality,
    pub container: Container,
    pub bitrate: Option<u32>,
    pub rate_control: RateControl,
    pub cfr: bool,
    pub hdr: bool,
    pub system_audio: bool,
    pub microphone: bool,
    pub separate_audio: bool,
    pub program_tracks: usize,
    pub audio_kilobits: u32,
    pub pcm_audio: bool,
}

impl Settings {
    /// The settings a recording is made with: these, with recording's own
    /// picture and sound in place of instant replay's, if it has its own.
    pub fn for_recording(&self) -> Settings {
        let Some(record) = &self.record else { return self.clone() };
        Settings {
            height: record.height,
            fps: record.fps,
            codec: record.codec,
            quality: record.quality,
            container: record.container,
            bitrate: record.bitrate,
            rate_control: record.rate_control,
            cfr: record.cfr,
            hdr: record.hdr,
            system_audio: record.system_audio,
            microphone: record.microphone,
            separate_audio: record.separate_audio,
            program_tracks: record.program_tracks,
            app_tracks: if record.program_tracks > 0 { Vec::new() } else { self.app_tracks.clone() },
            audio_kilobits: record.audio_kilobits,
            pcm_audio: record.pcm_audio,
            record: None,
            ..self.clone()
        }
    }
}

/// A source recorded beside the main one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ExtraSource {
    pub target: Target,
    /// As [`Settings::height`].
    pub height: Option<u32>,
    pub fps: u32,
    /// Instant replay, recording, or both.
    pub roles: Roles,
}

#[derive(Clone, Debug)]
pub enum Command {
    Apply(Settings),
    Record(bool),
    /// Hold a recording, or go on with it. What happens in between is left out of
    /// the file. Instant replay is not affected.
    Pause(bool),
    /// Save the newest `last` of the replay buffer as a clip.
    SaveClip { last: Duration },
    /// Decode one preview frame from the live replay buffer at `back` before the newest moment.
    PreviewReplay { back: Duration },
    /// Of the whole source, or of just the window in front.
    Screenshot { window: bool },
    /// One-off cropped screenshot of `part` (`[left, top, width, height]`) on `display`
    /// without changing the active capture source or region.
    ScreenshotRegion { display: usize, part: [u32; 4] },
    /// Extract text from `part` (`[left, top, width, height]`) on `display` using Windows OCR.
    OcrRegion { display: usize, part: [u32; 4] },
    /// Mark this moment. The mark is kept with the recording that is running,
    /// and with every clip saved later that reaches back to it.
    Bookmark,
    /// Go live to a streaming service, or with `None` end the stream. What is
    /// sent is what is being encoded anyway: the same picture, size and bit rate
    /// as a recording, and the first sound track. It has to be H.264.
    Stream(Option<StreamTo>),
    /// Open or close the stage, or change what it shows: a window named
    /// [`STAGE_TITLE`] for Discord's screen share to pick up. It stays open while
    /// capture starts again and while what it shows changes, so a share that
    /// picked it goes on.
    Stage(StageMode),
    /// With the stage showing listed programs: show this now, whatever is in
    /// front: a program (listed or not), a window, a display, or two of them
    /// side by side. [`StagePick::Front`] goes back to following the program
    /// in front. In another mode nothing changes and an event says so: the
    /// caller turns the stage to listed programs first.
    StageShow(StagePick),
    /// Lay a picture over the video for a while: into what is recorded, instant
    /// replay and the output window, never onto the user's screen. It takes the
    /// place of one already on show.
    Alert(Alert),
    /// Play a sound into the video: into what is recorded, instant replay and
    /// a live stream, never on the user's speakers. It takes the place of one
    /// playing. With nothing being encoded there is nothing to play it into,
    /// and an event says so.
    Sound(Sound),
    /// Switch active scene with a GPU transition (Cut, Fade, SlideLeft, Wipe).
    SwitchScene { index: usize, transition: Transition },
}

/// Where and how a live stream goes out.
#[derive(Clone, PartialEq)]
pub struct StreamTo {
    /// Primary service address: `rtmp://...`, `rtmps://...`, or `srt://host:port[?streamid=...]`.
    pub url: String,
    /// The key the service gave the user (empty for SRT). It is a secret.
    pub key: String,
    /// Optional additional simultaneous destinations `(url, key)` for multistreaming.
    pub extra_destinations: Vec<(String, String)>,
    /// Automatically step bitrate down on network frame drops and recover when stable.
    pub adaptive_bitrate: bool,
    /// Stream output height (`None` keeps the source size).
    pub height: Option<u32>,
    /// Stream frame rate (30 or 60 fps).
    pub fps: u32,
    /// Constant video bit rate in bits a second (e.g. `6_000_000`).
    pub bitrate: u32,
    /// Optional broadcast delay (0 to 60 s).
    pub delay: Duration,
    /// Programs muted on the live stream while still kept in local recordings (VOD-safe audio).
    pub mute_apps: Vec<String>,
}

/// Never prints the key.
impl std::fmt::Debug for StreamTo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StreamTo({})", self.url)
    }
}

/// What just happened. Read with [`Engine::events`].
#[derive(Clone, Debug)]
pub enum Event {
    RecordingSaved(PathBuf),
    ClipSaved(PathBuf),
    /// The file of an extra source made with the recording or clip of the main
    /// one, under the same time stamp. Not news of its own: the main one's
    /// event says it.
    AlsoSaved(PathBuf),
    ScreenshotSaved(PathBuf),
    /// Recognized text extracted from an OCR region snip.
    OcrText(String),
    /// Decoded preview picture from the live replay buffer at `back` before the newest moment.
    ReplayPreview { width: usize, height: usize, rgba: Vec<u8>, back: Duration },
    Bookmarked,
    /// A command, or the engine itself, hit a problem. The text is for the user.
    Failed(String),
}

/// The state a UI draws. Cheap to read every frame.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Name of the source being captured; empty while capture is not running.
    pub source: String,
    pub input: (u32, u32),
    pub refresh: u32,
    pub output: (u32, u32),
    pub fps: u32,
    /// Which hardware encoder is running; empty while nothing is being encoded.
    pub encoder: String,
    /// How much the current recording holds so far. It stands still while paused.
    pub recording: Option<Duration>,
    pub paused: bool,
    /// How long the live stream has been going, if one is.
    pub streaming: Option<Duration>,
    /// The streaming service is taking the stream right now. False while the
    /// connection is being made, or made again.
    pub stream_live: bool,
    /// What the stream sent over the last half second, and how many pictures it
    /// has had to skip because the network could not keep up.
    pub stream_megabits: f32,
    pub stream_skipped: u64,
    /// How much the replay buffer holds: time and bytes.
    pub replay: Option<(Duration, usize)>,
    /// The replay buffer is in temporary files, not in memory: it is a long one.
    pub replay_on_disk: bool,
    /// Milliseconds of the engine's own work per frame, averaged over half a second.
    pub work_ms: f32,
    /// Milliseconds from a frame going into the encoder to its packet coming out.
    pub encode_ms: f32,
    /// Video bit rate over the last half second.
    pub megabits: f32,
    /// Loudest recent sample of each input after gain, 0 to 1: `[SYSTEM, MICROPHONE]`.
    pub levels: [f32; 2],
    /// Loudest recent sample of each active audio track in track order, 0 to 1.
    pub track_levels: Vec<f32>,
    /// Where each program's sound goes: the programs whose sound is being
    /// captured on their own (with tracks for programs, or some left out), and
    /// the programs that hold a program track while they are not playing.
    pub audio_apps: Vec<(String, Heard)>,
    pub encoded_fps: f32,
    /// `encoded_fps` over the last minute, oldest first, two values a second.
    pub fps_history: Vec<f32>,
    /// Frames the encoder was too busy to take.
    pub dropped: u64,
    /// Windows has taken the desktop away for now (a protected screen, a game
    /// changing the display): the picture stands still until it is back, and
    /// recording goes on.
    pub frozen: bool,
    /// How many times that has happened, and passed, since capture started.
    pub recovered: u32,
    /// Windows is blacking out protected video (DRM: a film or music service
    /// in a browser with hardware-protected playback) in the captured display,
    /// with the program most likely showing it, or "" when that cannot be told.
    /// Only that video is black: capture, recording and instant replay go on.
    /// Kaleido never tries to get round it. Always `None` for a captured
    /// window, where Windows does not say.
    pub protected: Option<String>,
    /// A window is being captured and Windows is drawing a yellow border round
    /// it on screen (not in the recording). Only Windows 11 lets a program
    /// turn that off.
    pub bordered: bool,
    /// The captured display is in Windows HDR mode.
    pub hdr_display: bool,
    /// Active encoding is 10-bit HDR10 (BT.2020 PQ).
    pub hdr: bool,
    /// Privacy shield is actively freezing display capture because a sensitive app is in front.
    pub privacy_active: bool,
    /// Windows 11 Virtual Camera output is actively publishing frames.
    pub virtual_camera: bool,
    /// Currently active scene index.
    pub active_scene: usize,
    /// Why capture is not running, when it is not.
    pub problem: Option<String>,
    /// Each of [`Settings::extra_sources`], in that order.
    pub extras: Vec<SourceState>,
}

/// How an extra source is doing.
#[derive(Clone, Debug, Default)]
pub struct SourceState {
    /// As [`Snapshot::source`]; empty until it is captured.
    pub name: String,
    pub output: (u32, u32),
    pub fps: u32,
    pub encoded_fps: f32,
    /// Which hardware encoder it has; empty while it has none.
    pub encoder: String,
    pub recording: bool,
    pub replay: Option<(Duration, usize)>,
    /// Why it is not being captured or encoded, when it is not: the window is
    /// gone, the graphics card would not give it an encoder.
    pub problem: Option<String>,
}

/// A small copy of the newest frame, for showing on screen.
pub struct Preview {
    /// Goes up with every new picture.
    pub serial: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub struct Engine {
    messages: mpsc::Sender<pipeline::Message>,
    shared: Arc<pipeline::Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start(settings: Settings) -> Engine {
        let (messages, inbox) = mpsc::channel();
        let shared = Arc::new(pipeline::Shared {
            snapshot: Mutex::new(Snapshot::default()),
            events: Mutex::new(Vec::new()),
            preview: Mutex::new(None),
            preview_asked: Mutex::new(Instant::now()),
            preview_fps: std::sync::atomic::AtomicU32::new(30),
            sound: Mutex::new(None),
            extras: Mutex::new(Vec::new()),
            yield_encoders: Default::default(),
            record_sound: Default::default(),
        });
        let for_thread = shared.clone();
        let thread = std::thread::Builder::new().name("kaleido-engine".into()).spawn(move || pipeline::run(inbox, for_thread, settings));
        Engine { messages, shared, thread: thread.ok() }
    }

    pub fn send(&self, command: Command) {
        let _ = self.messages.send(pipeline::Message::Command(command));
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut snapshot = self.shared.snapshot.lock().unwrap().clone();
        snapshot.extras = self.shared.extras.lock().unwrap().iter().map(|state| state.lock().unwrap().clone()).collect();
        snapshot
    }

    /// Everything that happened since the last call.
    pub fn events(&self) -> Vec<Event> {
        std::mem::take(&mut *self.shared.events.lock().unwrap())
    }

    /// The newest preview picture. The engine only makes them while someone
    /// keeps asking, so a hidden window costs nothing.
    pub fn preview(&self) -> Option<Arc<Preview>> {
        self.preview_at(30)
    }

    /// The newest preview picture, asking the engine for at most `max_fps`
    /// preview frames per second, and never more than it captures.
    pub fn preview_at(&self, max_fps: u32) -> Option<Arc<Preview>> {
        self.shared.preview_fps.store(max_fps.max(1), std::sync::atomic::Ordering::Relaxed);
        *self.shared.preview_asked.lock().unwrap() = Instant::now();
        self.shared.preview.lock().unwrap().clone()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.messages.send(pipeline::Message::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
