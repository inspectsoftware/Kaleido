//! What the window shows and what the user has set: plain data. The window draws
//! it and queues `Action`s; `main` carries those out on the engine.
use crate::{settings, updater::{UpdateInfo, UpdateState}, win};
use eframe::egui::TextureHandle;
use kaleido_engine::{AppTrack, Codec, Info, MICROPHONE, Quality, SYSTEM, Settings, Snapshot, Source, StreamTo, Target, Voice};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// The pages of the main window, in the order the top of the window lists them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Page {
    Home,
    Studio,
    Live,
    Library,
    Settings,
}

impl Page {
    pub const ALL: [Page; 5] = [Page::Home, Page::Studio, Page::Live, Page::Library, Page::Settings];

    pub fn name(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Studio => "Studio",
            Page::Live => "Live",
            Page::Library => "Library",
            Page::Settings => "Settings",
        }
    }

    /// A view as the overlay and the tray menu ask for it (`Shared::show_view` - 1).
    pub fn of_view(view: usize) -> Page {
        match view {
            1 => Page::Library,
            2 => Page::Settings,
            _ => Page::Studio,
        }
    }

    /// The page draws the live preview, so it is worth taking.
    pub fn shows_picture(self) -> bool {
        matches!(self, Page::Studio | Page::Live)
    }
}

/// Something the user asked for that needs more than a change of settings.
pub enum Action {
    Record,
    /// Hold the recording, or go on with it.
    Pause,
    Clip,
    /// Peek a decoded frame `back` seconds ago inside the live instant-replay buffer.
    PreviewReplay(Duration),
    /// Of the whole display, or of just the window in front.
    Screenshot { window: bool },
    /// Drag a one-off rectangle on screen to save a region screenshot.
    SnipRegion,
    /// Drag a rectangle over text on screen to copy it to the clipboard via Windows OCR.
    OcrRegion,
    /// Open a saved screenshot in the quick annotation editor.
    Annotate(PathBuf),
    /// Save an annotated screenshot copy beside `source`.
    SaveAnnotated { source: PathBuf, width: u32, height: u32, rgba: Vec<u8> },
    /// Copy an annotated screenshot directly to the clipboard.
    CopyAnnotated { width: u32, height: u32, rgba: Vec<u8> },
    /// Copy file(s) or a single screenshot image to the Windows clipboard.
    CopyClipboard(Vec<PathBuf>),
    /// In-app media player controls for the Library / Trim view.
    PlayToggle,
    PlaySeek(Duration),
    PlayTrack(usize),
    PlayMute,
    PickFolder,
    /// Pick the picture or the sound for an alert, by its setting's key.
    PickFile(&'static str, settings::Media),
    /// Show an alert's picture in the video now, by its setting's key.
    TryAlert(&'static str),
    /// Play an alert's sound into the video now, by its setting's key.
    TrySound(&'static str),
    /// Open a file with its usual program, or a folder in Explorer.
    Open(PathBuf),
    /// Show a file in its folder.
    Reveal(PathBuf),
    /// Move a file to the Recycle Bin.
    Delete(PathBuf),
    /// Move several files to the Recycle Bin, or copy them to a folder the user picks.
    DeleteMany(Vec<PathBuf>),
    CopyOut(Vec<PathBuf>),
    /// Mark this moment in the recording and in instant replay.
    Bookmark,
    /// Open the overlay, or put it away.
    Overlay,
    /// Open the switcher, to choose what the output window shows Discord.
    ChooseShown,
    /// Export a file's bookmarks as a CMX 3600 `.edl` file beside it.
    ExportEdl(PathBuf, f32, Vec<f32>),
    /// Go live, or end the stream.
    Stream,
    /// Mark a part of this display on the display itself, for a mode: 0 instant replay, 1 recording.
    MarkPart(usize, usize),
    /// Work for the thread that reads saved files.
    Ask(Ask),
    /// Save, load or delete a named capture/encoding profile.
    SaveProfile(String),
    LoadProfile(String),
    DeleteProfile(String),
    /// Download and install a newer Kaleido release, then restart cleanly.
    InstallUpdate(UpdateInfo),
    /// Look for a newer Kaleido now, and say what was found.
    CheckUpdate,
    /// Switch active multi-layer scene with GPU transition.
    SwitchScene(usize),
    /// Pick an image file to append as a layer to scene `usize`.
    PickLayerImage(usize),
}

/// What the thread that reads saved files can be asked.
pub enum Ask {
    /// What the file holds, and its bookmarks.
    Info(PathBuf),
    Thumbnail(PathBuf),
    /// The picture a video shows at a moment, for the trim view.
    Frame(PathBuf, Duration),
    /// Fast low-res scrub preview frame while hovering a video card in the library.
    HoverFrame(PathBuf, Duration),
    /// Save the part of a video between two moments as a new file beside it, preserving bookmarks.
    Trim(PathBuf, Duration, Duration, Vec<Duration>),
    /// Read a video through, to see that it is whole.
    Verify(PathBuf),
    /// Save the part of a video between two moments as a GIF beside it.
    Gif(PathBuf, Duration, Duration),
    /// Save the part of a video between two moments as an AV1 WebM beside it.
    Webm(PathBuf, Duration, Duration),
    /// Re-encode the part of a video to fit under a Discord target size in bytes.
    Shrink(PathBuf, Duration, Duration, u64),
    /// Extract text from a saved screenshot via Windows OCR and copy it to the clipboard.
    Ocr(PathBuf),
    /// A large picture of the file for the library's view and, for a screenshot, the words in it.
    Still(PathBuf),
    /// The trim view has closed: let go of its file.
    Close,
}

/// A part of a display being marked out on the preview.
pub struct Pick {
    pub display: usize,
    /// Where on screen the drag began.
    pub from: Option<eframe::egui::Pos2>,
    /// What is marked so far: left, top, width and height in the display's pixels.
    pub part: Option<[u32; 4]>,
}

/// A source recorded beside the main one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Extra {
    pub target: Target,
    /// Its video's height and frame rate, as places in `SIZES` and `RATES`.
    pub size: usize,
    pub rate: usize,
    /// In instant replay (`REPLAY`), recording (`RECORD`), or both.
    pub roles: u8,
}

/// The modes a source can be in, as bits of `Extra::roles`.
pub const REPLAY: u8 = 1;
pub const RECORD: u8 = 2;

/// How many sources can be recorded beside the main one: enough for instant
/// replay of three displays and a recording of two windows at once.
pub const EXTRAS: usize = 4;

/// A video open in the trim view. Times are seconds into the video.
pub struct Trim {
    pub path: PathBuf,
    pub length: f32,
    /// The part picked.
    pub from: f32,
    pub to: f32,
    /// The moment the picture shows, and the one last asked for.
    pub at: f32,
    pub asked: f32,
    pub frame: Option<TextureHandle>,
    /// False once it is known that Windows cannot decode this video.
    pub viewable: bool,
    pub marks: Vec<f32>,
    /// The copy is being written.
    pub saving: bool,
    /// In-app playback state (synced from `MediaPlayer`).
    pub playing: bool,
    pub track: usize,
    pub track_names: Vec<String>,
    pub muted: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FileKind {
    Recording,
    Clip,
    Screenshot,
}

/// A recording, clip or screenshot found in the output folder.
#[derive(Clone)]
pub struct Item {
    pub path: PathBuf,
    /// The file's name without its ending, and without a leading "Kaleido".
    pub name: String,
    /// The game or program it was made in: the folder it lies in. Empty for a
    /// file in the output folder itself.
    pub app: String,
    pub kind: FileKind,
    pub bytes: u64,
    pub modified: SystemTime,
}

impl Item {
    /// The name without Kaleido's time stamp: "Starfall Clip", or "Recording"
    /// for a recording of the desktop, whose name is nothing but the stamp.
    pub fn title(&self) -> String {
        let Some(at) = stamp(&self.name) else { return self.name.clone() };
        let front = self.name[..at].trim();
        // What follows the stamp says which of several it is: "(2)", "trim".
        format!("{} {}", if front.is_empty() { "Recording" } else { front }, self.name[at + STAMP.len()..].trim()).trim().to_owned()
    }

    /// Everything the search box looks through, in small letters: the name, the
    /// program, the day, the kind, what the file holds ("1080p", "60 fps", "hevc")
    /// and the tags the user gave it.
    fn words(&self, info: Option<&Info>, tags: &str) -> String {
        let (year, month, day, ..) = win::local(self.modified);
        let kind = match self.kind {
            FileKind::Clip => "clip",
            FileKind::Recording => "recording",
            FileKind::Screenshot => "screenshot",
        };
        let held = info.map_or(String::new(), |info| {
            let rate = if info.fps > 0.0 { format!("{0:.0} fps {0:.0}fps", info.fps) } else { String::new() };
            format!("{}p {}x{} {rate} {} {}", info.size.1, info.size.0, info.size.1, info.codec, info.codec.replace('.', ""))
        });
        format!("{} {} {year:04}-{month:02}-{day:02} {kind} {held} {tags}", self.name, self.app).to_lowercase()
    }
}

/// What the library has read from a file so far.
pub struct Detail {
    /// The file's time and size when it was read. One that has changed since is read again.
    pub stamp: (SystemTime, u64),
    /// `None` until it is read, and for a file Windows cannot open.
    pub info: Option<Info>,
    /// The bookmarks set while it was made, in seconds into the file.
    pub marks: Vec<f32>,
    pub thumb: Option<TextureHandle>,
    pub thumb_asked: bool,
    /// When the window last showed its thumbnail, in `State::t` seconds.
    pub seen: f64,
}

pub struct State {
    /// The engine's state, refreshed every frame.
    pub snap: Snapshot,
    /// What can be captured: the displays, then the open windows.
    pub sources: Vec<Source>,
    /// The codecs this PC has a hardware encoder for.
    pub codecs: Vec<Codec>,
    /// Every setting on the settings pages, keyed by `settings::Item::key`.
    pub values: HashMap<&'static str, usize>,
    /// The one being captured.
    pub target: Target,
    /// The sources recorded beside it, each to files of its own.
    pub extras: [Option<Extra>; EXTRAS],
    /// The user is marking out a part of a display to capture.
    pub pick: Option<Pick>,
    pub folder: PathBuf,
    /// The two gain knobs, 0 to 1: `[SYSTEM, MICROPHONE]`.
    pub knob: [f32; 2],
    /// Lists of programs, each as the user types it, with commas between:
    /// `apps.voice` and `apps.music` (whose sound goes on the voice chat and
    /// music tracks), `apps.leave` (recorded nowhere) and `apps.record`
    /// (recorded by themselves).
    pub words: HashMap<&'static str, String>,
    /// Each hotkey as its text, such as "Alt + C", by its setting's key.
    pub keys: HashMap<&'static str, String>,
    /// The hotkey setting that is waiting for the user to press its new keys.
    pub binding: Option<&'static str>,
    /// The pairs the output window showed side by side, the one used last
    /// first, as `switcher::pair_text` writes them.
    pub pairs: Vec<String>,
    pub tab: usize,
    /// The page the main window shows.
    pub page: Page,
    /// The control bar is popped out of the main window into a small window of its own.
    pub popped: bool,
    /// That window stays on top of other windows, a game's included.
    pub pinned: bool,
    /// Where that window's top left corner was last, in screen pixels.
    pub popped_at: Option<[i32; 2]>,
    /// That window's size, in points, once it is resized.
    pub popped_size: Option<[f32; 2]>,
    /// What the output window was last told to show, by the switcher, a hotkey or the overlay.
    pub on_show: Option<String>,
    /// How busy the processor and the graphics card are, in percent.
    pub load: (Option<f32>, Option<f32>),
    /// The step of the microphone's chain whose controls Studio shows; `None` shows the EQ's.
    pub open: Option<crate::wall::Step>,
    /// What recording captures, when it is not what instant replay captures.
    pub rec_target: Option<Target>,
    /// Where the sound for Discord is played, by the output's id; `None` picks a quiet one.
    pub stage_output: Option<String>,
    /// The sound outputs there are, looked at now and then.
    pub outputs: Vec<kaleido_engine::SoundOutput>,
    /// The sound inputs (microphones, line-in) there are, looked at now and then.
    pub inputs: Vec<kaleido_engine::SoundOutput>,
    /// Connected cameras and UVC capture cards, refreshed in the background.
    pub cameras: Vec<kaleido_engine::CameraInfo>,
    /// Installed 64-bit VST3 audio plugins discovered on this PC.
    pub vst3_plugins: Vec<kaleido_engine::Vst3Plugin>,
    /// Chosen system output, microphone and optional second audio input device ids.
    pub system_device: Option<String>,
    pub mic_device: Option<String>,
    pub extra_input: Option<String>,
    /// Selected VST3 plugin binary path for the microphone chain, `None` for off.
    pub vst3_plugin: Option<PathBuf>,
    /// Selected webcam overlay camera (symbolic link or name), `None` for off.
    pub pip_camera: Option<String>,
    /// Per-application volume multipliers (lowercase program name -> gain 0.0..=2.0).
    pub app_gains: HashMap<String, f32>,
    /// How much of the replay buffer a clip leaves out: 0 keeps all of it.
    pub scrub: f32,
    /// Decoded live replay-buffer preview frame `(texture, seconds_back, received_at)` and last request time.
    pub replay_preview: Option<(TextureHandle, Duration, f64)>,
    pub replay_preview_asked: f64,
    /// When the countdown ends and the recording starts, if one is running.
    pub countdown: Option<f64>,
    /// The newest message, when it appeared, and whether it is bad news.
    pub toast: Option<(String, f64, bool)>,
    /// Seconds since the window opened.
    pub t: f64,
    pub items: Vec<Item>,
    /// What the library's search box holds, and its filters: the kind of file
    /// (all, clips, recordings, screenshots, favorites, with bookmarks), length, format/resolution/codec,
    /// active collection tag, and duplicate-file mode.
    pub search: String,
    pub filter: usize,
    pub length: usize,
    pub format_filter: usize,
    pub collection: Option<String>,
    pub duplicates_only: bool,
    /// Cached duplicate groups `(file_paths)` updated whenever the library rescans.
    pub duplicate_groups: Vec<Vec<PathBuf>>,
    /// The file whose details the library shows.
    pub selected: Option<PathBuf>,
    /// More files picked with it (Ctrl and a click), to act on together.
    pub also: BTreeSet<PathBuf>,
    pub favorites: BTreeSet<PathBuf>,
    /// The user's own words for a file, as typed. Searching finds them, so a tag
    /// shared by several files is a collection.
    pub tags: HashMap<PathBuf, String>,
    pub details: HashMap<PathBuf, Detail>,
    /// Active hover-scrub preview on a library video card: `(path, last_asked_t, frac, texture)`.
    pub hover_scrub: Option<(PathBuf, f64, f32, Option<TextureHandle>)>,
    pub trim: Option<Trim>,
    /// The large picture of the file the library shows, once read.
    pub still: Option<crate::library::Still>,
    /// Quick screenshot annotation modal when open.
    pub annotate: Option<crate::annotate::Editor>,
    /// Where the engine keeps each file's thumbnail and bookmarks. `None`, as in tests: it keeps none.
    pub thumbs: Option<PathBuf>,
    /// Bytes free on the drive the output folder is on.
    pub free: Option<u64>,
    pub preview: Option<eframe::egui::TextureHandle>,
    pub active_profile: Option<String>,
    pub profiles: Vec<String>,
    pub profile_draft: String,
    pub scenes: Vec<kaleido_engine::Scene>,
    pub active_scene: usize,
    pub scene_draft: String,
    pub layer_draft: String,
    pub update: UpdateState,
    pub actions: Vec<Action>,
    /// A setting changed this frame: tell the engine and save.
    pub changed: bool,
}

impl State {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            snap: Snapshot::default(),
            sources: Vec::new(),
            codecs: vec![Codec::H264],
            values: settings::items().map(|i| (i.key, i.default)).collect(),
            target: Target::Display(0),
            extras: [None; EXTRAS],
            pick: None,
            folder,
            knob: [0.0; 2].map(|_| knob_for(1.0)),
            words: settings::items()
                .filter_map(|item| match item.ctl {
                    settings::Ctl::Words(default) => Some((item.key, default.to_owned())),
                    settings::Ctl::Text(_) | settings::Ctl::Secret(_) | settings::Ctl::File(_) => Some((item.key, String::new())),
                    _ => None,
                })
                .collect(),
            keys: settings::items().filter_map(|item| if let settings::Ctl::Key(default) | settings::Ctl::Letter(default) = item.ctl { Some((item.key, default.to_owned())) } else { None }).collect(),
            pairs: Vec::new(),
            binding: None,
            tab: 0,
            page: Page::Home,
            popped: false,
            pinned: true,
            popped_at: None,
            popped_size: None,
            on_show: None,
            load: (None, None),
            open: None,
            rec_target: None,
            stage_output: None,
            outputs: Vec::new(),
            inputs: Vec::new(),
            cameras: Vec::new(),
            vst3_plugins: Vec::new(),
            system_device: None,
            mic_device: None,
            extra_input: None,
            vst3_plugin: None,
            pip_camera: None,
            app_gains: HashMap::new(),
            scrub: 0.0,
            replay_preview: None,
            replay_preview_asked: -10.0,
            countdown: None,
            toast: None,
            t: 0.0,
            items: Vec::new(),
            search: String::new(),
            filter: 0,
            length: 0,
            format_filter: 0,
            collection: None,
            duplicates_only: false,
            duplicate_groups: Vec::new(),
            selected: None,
            also: BTreeSet::new(),
            favorites: BTreeSet::new(),
            tags: HashMap::new(),
            details: HashMap::new(),
            hover_scrub: None,
            trim: None,
            still: None,
            annotate: None,
            thumbs: None,
            free: None,
            preview: None,
            active_profile: None,
            profiles: Vec::new(),
            profile_draft: String::new(),
            scenes: vec![kaleido_engine::Scene::default_main()],
            active_scene: 0,
            scene_draft: String::new(),
            layer_draft: String::new(),
            update: UpdateState::default(),
            actions: Vec::new(),
            changed: false,
        }
    }

    pub fn get(&self, key: &str) -> usize {
        self.values[key]
    }
    pub fn set(&mut self, key: &'static str, value: usize) {
        self.values.insert(key, value);
        self.changed = true;
    }
    /// The choices of a setting that this PC can really do, by number; the rest
    /// are not offered. `None` for a setting that does not depend on the PC.
    pub fn offered(&self, key: &str) -> Option<Vec<usize>> {
        let source = if key.starts_with("rec.") { self.picked_for(self.recorded()) } else { self.picked() };
        let source = source.as_ref();
        let fits = |test: &dyn Fn(usize, &Source) -> bool, count: usize| (0..count).filter(|&i| source.is_none_or(|source| test(i, source))).collect();
        match key {
            // Every rate, on any display. Above the display's own rate the extra
            // frames are repeats, which the setting says; the owner asked for 240
            // to be there whatever the display.
            "video.rate" | "rec.rate" => Some((0..RATES.len()).collect()),
            // Never larger than the display.
            "video.size" | "rec.size" => Some(fits(&|i, source| SIZES[i].is_none_or(|height| height < source.height), SIZES.len())),
            "video.codec" | "rec.codec" => Some((0..CODECS.len()).filter(|&i| self.codecs.contains(&CODECS[i])).collect()),
            _ => None,
        }
    }

    /// The source being captured, if it is still there. A part of a display has
    /// the part's size and the display's refresh rate.
    pub fn picked(&self) -> Option<Source> {
        self.picked_for(self.target)
    }

    /// What recording captures: its own source, or instant replay's.
    pub fn recorded(&self) -> Target {
        self.rec_target.unwrap_or(self.target)
    }

    /// A source, if it is still there, as `picked` gives instant replay's.
    pub fn picked_for(&self, target: Target) -> Option<Source> {
        match target {
            Target::Region(display, [.., width, height]) => {
                let whole = self.sources.iter().find(|source| source.target == Target::Display(display))?;
                Some(Source { name: format!("Part of {}", whole.name.split(" · ").next().unwrap_or_default()), width, height, refresh: whole.refresh, target })
            }
            target => self.sources.iter().find(|source| source.target == target).cloned(),
        }
    }

    /// For when the list of sources has been read again. A display that has been
    /// unplugged gives way to the first one. A window that has closed or been
    /// minimised stays the choice: the user asked for that window, not for
    /// everything on the display behind it, and the preview says what became of it.
    pub fn settle_source(&mut self) {
        if !matches!(self.target, Target::Window(_)) && self.picked().is_none() && !self.sources.is_empty() {
            self.target = Target::Display(0);
            self.changed = true;
        }
        // An extra display or camera that has been unplugged is dropped; a window stays, as above.
        for slot in &mut self.extras {
            if slot.is_some_and(|also| matches!(also.target, Target::Display(_) | Target::Camera(_)) && !self.sources.iter().any(|source| source.target == also.target)) && !self.sources.is_empty() {
                *slot = None;
                self.changed = true;
            }
        }
    }

    /// What can be recorded beside the main source in a slot: the displays and
    /// the open windows, but not the main source, nor the display a part of
    /// which it is, nor what the other slot has.
    pub fn extra_choices(&self, slot: usize) -> Vec<Source> {
        let main = match self.target {
            Target::Region(display, _) => Target::Display(display),
            target => target,
        };
        let other = |target: Target| self.extras.iter().enumerate().any(|(at, also)| at != slot && also.is_some_and(|also| also.target == target));
        self.sources.iter().filter(|source| !matches!(source.target, Target::Region(..)) && source.target != main && !other(source.target)).cloned().collect()
    }

    /// The sizes and frame rates offered for the source in a slot, as places in
    /// `SIZES` and `RATES`: sizes below its own, and rates up to its display's
    /// own. Unlike the main source's, no rate above that: it would only repeat
    /// pictures, and spend an encoder the card shares between the sources.
    pub fn extra_offered(&self, slot: usize) -> (Vec<usize>, Vec<usize>) {
        let source = self.extras[slot].and_then(|also| self.sources.iter().find(|source| source.target == also.target));
        let sizes = (0..SIZES.len()).filter(|&i| source.is_none_or(|source| SIZES[i].is_none_or(|height| height < source.height))).collect();
        let rates = (0..RATES.len()).filter(|&i| source.is_none_or(|source| RATES[i] <= source.refresh.max(30))).collect();
        (sizes, rates)
    }

    /// The sources to record beside the main one, as the engine takes them,
    /// with the slot each is in.
    pub fn extra_sources(&self) -> Vec<(usize, kaleido_engine::ExtraSource)> {
        let nearest = |offered: &[usize], value: usize| offered.iter().copied().filter(|&i| i <= value).next_back().or(offered.first().copied()).unwrap_or(0);
        // One that has since become the main source waits in its slot until it is not.
        let main = match self.target {
            Target::Region(display, _) => Target::Display(display),
            target => target,
        };
        (0..EXTRAS)
            .filter_map(|slot| {
                let also = self.extras[slot].filter(|also| also.target != main)?;
                let (sizes, rates) = self.extra_offered(slot);
                Some((slot, kaleido_engine::ExtraSource { target: also.target, height: SIZES[nearest(&sizes, also.size)], fps: RATES[nearest(&rates, also.rate)], roles: kaleido_engine::Roles { replay: also.roles & REPLAY != 0, record: also.roles & RECORD != 0 } }))
            })
            .collect()
    }

    /// What the engine says of the source in a slot, once it has said anything.
    pub fn extra_state(&self, slot: usize) -> Option<&kaleido_engine::SourceState> {
        let at = self.extra_sources().iter().position(|(of, _)| *of == slot)?;
        self.snap.extras.get(at)
    }

    /// Puts a source in a slot, or with `None` empties it. A new one is
    /// recorded at its own size and 60 fps, or its display's rate if lower.
    pub fn set_extra(&mut self, slot: usize, target: Option<Target>) {
        let roles = self.extras[slot].map_or(REPLAY | RECORD, |was| was.roles);
        self.extras[slot] = target.map(|target| Extra { target, size: 0, rate: 2, roles });
        self.changed = true;
    }

    /// Adds a source to one mode: into a free slot, or into the slot that has
    /// it already, which is then in both. False when every slot is taken.
    pub fn add_to(&mut self, target: Target, role: u8) -> bool {
        if let Some(also) = self.extras.iter_mut().flatten().find(|also| also.target == target) {
            also.roles |= role;
            self.changed = true;
            return true;
        }
        let Some(slot) = self.extras.iter().position(Option::is_none) else { return false };
        self.extras[slot] = Some(Extra { target, size: 0, rate: 2, roles: role });
        self.changed = true;
        true
    }

    /// Takes a source out of one mode; out of both, its slot is free again.
    pub fn remove_from(&mut self, slot: usize, role: u8) {
        if let Some(also) = &mut self.extras[slot] {
            also.roles &= !role;
            if also.roles == 0 {
                self.extras[slot] = None;
            }
            self.changed = true;
        }
    }

    /// A setting's value, moved to the nearest offered choice at or below it when
    /// the saved one is not offered on this PC (another display, another GPU).
    pub fn chosen(&self, key: &str) -> usize {
        let value = self.get(key);
        match self.offered(key) {
            Some(offered) if !offered.contains(&value) => offered.iter().copied().filter(|&i| i <= value).next_back().or(offered.first().copied()).unwrap_or(0),
            _ => value,
        }
    }

    pub fn say(&mut self, text: impl Into<String>, bad: bool) {
        self.toast = Some((text.into(), self.t, bad));
    }

    /// Takes the engine's newest state, and says what has just begun that the
    /// user should know: once when it starts, not on every frame.
    pub fn follow(&mut self, snap: Snapshot) {
        if let (None, Some(by)) = (&self.snap.protected, &snap.protected) {
            // Said because a black patch in a clip would otherwise look like
            // Kaleido's fault, and so it is clear nothing has stopped.
            let words = format!("{} is black in the recording. Recording and replay go on", protected_video(by));
            self.say(words, true);
        }
        self.snap = snap;
    }

    /// One of the lists of programs, tidied: names in small letters, without ".exe".
    pub fn programs(&self, list: &str) -> Vec<String> {
        programs(self.words.get(list).map_or("", String::as_str))
    }

    /// Where and how a live stream goes out: service address (or custom RTMP/RTMPS/SRT URL),
    /// extra multistream destinations, adaptive bitrate, independent resolution/fps/CBR bitrate,
    /// broadcast delay and VOD-safe muted apps. `None` while there is no stream key (except SRT).
    pub fn stream_to(&self) -> Option<StreamTo> {
        let typed = |key: &str| self.words.get(key).map_or("", |text| text.trim()).to_owned();
        let url = match self.get("stream.to") {
            0 => "rtmp://live.twitch.tv/app".to_owned(),
            1 => "rtmps://a.rtmps.youtube.com/live2".to_owned(),
            2 => "rtmps://fa723fc1b171.global-contribute.live-video.net/app".to_owned(),
            _ => typed("stream.url"),
        };
        let key = typed("stream.key");
        let is_srt = url.starts_with("srt://");
        if url.is_empty() || (!is_srt && key.is_empty()) {
            return None;
        }
        let extra_destinations = parse_extra_destinations(&typed("stream.extra"));
        let adaptive_bitrate = self.get("stream.adapt") == 1;
        let height = [None, Some(1080), Some(720)][self.get("stream.size")];
        let fps = [30, 60][self.get("stream.rate")];
        let bitrate = [4, 6, 8, 12, 20][self.get("stream.bitrate")] * 1_000_000;
        let delay = Duration::from_secs([0, 5, 15, 30, 60][self.get("stream.delay")]);
        let mute_apps = self.programs("apps.stream.mute");
        Some(StreamTo { url, key, extra_destinations, adaptive_bitrate, height, fps, bitrate, delay, mute_apps })
    }

    /// The hotkeys in the order of what they set off (clip, record, screenshot,
    /// pause, screenshot of the window in front, bookmark, the output window's
    /// five, the overlay, the four alert pictures, the four alert sounds): each
    /// as its text, and as Windows needs it.
    pub fn hotkeys(&self) -> Vec<(String, Option<(u32, u32)>)> {
        let text = |key: &str| self.keys.get(key).cloned().unwrap_or_default();
        ["key.clip", "key.record", "key.shot", "key.pause", "key.window", "key.mark", "key.stage1", "key.stage2", "key.stage3", "key.stage4", "key.stage0", "key.overlay", "key.alert1", "key.alert2", "key.alert3", "key.alert4", "key.sound1", "key.sound2", "key.sound3", "key.sound4", "key.snip", "key.ocr"].map(|key| (text(key), crate::hotkey::parse(&text(key)).filter(|_| self.get("keys.off") == 0))).to_vec()
    }

    /// The length the replay buffer is set to.
    pub fn replay_length(&self) -> Duration {
        Duration::from_secs(REPLAY_STOPS[self.get("replay.length").min(REPLAY_STOPS.len() - 1)])
    }
    /// How much the clip hotkey saves. An hour stands for "everything kept": the
    /// engine gives what it has when asked for more.
    pub fn hotkey_clip(&self) -> Duration {
        Duration::from_secs([3600, 15, 30, 60, 120, 300][self.get("replay.hotkey")])
    }
    /// How much instant replay holds right now, in seconds.
    pub fn kept(&self) -> u64 {
        self.snap.replay.map_or(0, |(kept, _)| kept.as_secs().min(self.replay_length().as_secs()))
    }
    /// The length of the clip the Clip button would save right now.
    pub fn clip(&self) -> Duration {
        Duration::from_secs(((1.0 - self.scrub) * self.kept() as f32).round().max(1.0) as u64)
    }

    /// The four alert pictures/videos, as the engine takes them; `None` where no file is picked.
    pub fn alerts(&self) -> Vec<Option<kaleido_engine::Alert>> {
        use kaleido_engine::{Alert, Place};
        let seconds = [3.0, 5.0, 10.0][self.get("alert.time")];
        let place = [Place::Middle, Place::TopLeft, Place::TopRight, Place::BottomLeft, Place::BottomRight][self.get("alert.place")];
        let size = [0.2, 0.34, 0.6][self.get("alert.size")];
        let chroma_key = self.get("alert.chroma") == 1;
        ALERTS.map(|key| self.words.get(key).map(|file| file.trim()).filter(|file| !file.is_empty()).map(|file| Alert { file: PathBuf::from(file), seconds, place, size, chroma_key })).to_vec()
    }

    /// The four alert sounds, as the engine takes them; `None` where no file is picked.
    pub fn sounds(&self) -> Vec<Option<kaleido_engine::Sound>> {
        let volume = [0.25, 0.5, 0.75, 1.0][self.get("sound.volume")];
        SOUNDS.map(|key| self.words.get(key).map(|file| file.trim()).filter(|file| !file.is_empty()).map(|file| kaleido_engine::Sound { file: PathBuf::from(file), volume })).to_vec()
    }

    /// The programs the output window's hotkeys pick, in order. An empty field
    /// picks nothing.
    pub fn stage_programs(&self) -> Vec<String> {
        ["stage.p1", "stage.p2", "stage.p3", "stage.p4"].map(|key| programs(self.words.get(key).map_or("", String::as_str)).into_iter().next().unwrap_or_default()).to_vec()
    }

    /// The switcher's keys, as the hook takes them. `None` when the two keys
    /// are the same, or one cannot be read.
    pub fn switch_keys(&self) -> Option<crate::hook::Keys> {
        let code = |key: &str| self.keys.get(key).and_then(|text| crate::hotkey::single(text));
        let (left, right) = (code("key.switch.left")?, code("key.switch.right")?);
        (left != right && self.get("keys.off") == 0).then_some(crate::hook::Keys { hold: self.get("switch.hold"), left, right })
    }

    /// The same as the user reads them: the modifier, and the two keys.
    pub fn switch_text(&self) -> [String; 3] {
        let text = |key: &str| self.keys.get(key).cloned().unwrap_or_default();
        [crate::hook::HOLDS[self.get("switch.hold")].to_owned(), text("key.switch.left"), text("key.switch.right")]
    }

    /// What the output window for Discord shows, if it is on.
    pub fn stage_mode(&self) -> kaleido_engine::StageMode {
        use kaleido_engine::StageMode;
        match (self.get("stage.on"), self.get("stage.show")) {
            (0, _) => StageMode::Off,
            (_, 0) => StageMode::Recorded,
            _ => StageMode::Programs(self.programs("apps.stage")),
        }
    }

    /// Resolved GPU webcam picture-in-picture overlay config, if enabled and connected.
    pub fn webcam_pip(&self) -> Option<kaleido_engine::WebcamPip> {
        let wanted = self.pip_camera.as_deref().filter(|s| !s.is_empty())?;
        let cam = self.cameras.iter().find(|c| c.link == wanted || c.name == wanted)?;
        let place = [kaleido_engine::Place::TopLeft, kaleido_engine::Place::TopRight, kaleido_engine::Place::BottomLeft, kaleido_engine::Place::BottomRight][self.get("pip.place")];
        let size = [0.16, 0.22, 0.30][self.get("pip.size")];
        let shape = [kaleido_engine::PipShape::Rounded, kaleido_engine::PipShape::Rect, kaleido_engine::PipShape::Circle][self.get("pip.shape")];
        Some(kaleido_engine::WebcamPip {
            camera: cam.index,
            place,
            size,
            shape,
            mirror: self.get("pip.mirror") == 1,
            chroma_key: self.get("pip.chroma") == 1,
        })
    }

    /// Configured GPU scene transition effect and duration.
    pub fn transition(&self) -> kaleido_engine::Transition {
        use kaleido_engine::{Transition, TransitionKind};
        let kind = [TransitionKind::Cut, TransitionKind::Fade, TransitionKind::SlideLeft, TransitionKind::Wipe][self.get("scene.transition")];
        let duration = Duration::from_millis([150, 350, 600, 1000][self.get("scene.duration")]);
        Transition { kind, duration }
    }

    /// What the engine should be doing, from what the user has set.
    pub fn settings(&self) -> Settings {
        Settings {
            source: self.target,
            height: SIZES[self.chosen("video.size")],
            fps: RATES[self.chosen("video.rate")],
            codec: CODECS[self.chosen("video.codec")],
            quality: [Quality::Low, Quality::Medium, Quality::High, Quality::Lossless][self.get("video.quality")],
            cursor: self.get("video.cursor") == 1,
            clicks: self.get("video.clicks") == 1,
            replay: (self.get("replay.on") == 1).then(|| self.replay_length()),
            folder: self.folder.clone(),
            per_app_folders: self.get("out.games") == 1,
            jpeg_screenshots: self.get("shot.format") == 1,
            hdr_screenshots: self.get("shot.hdr") == 1,
            window_backdrop: [kaleido_engine::WindowBackdrop::Preserve, kaleido_engine::WindowBackdrop::Black, kaleido_engine::WindowBackdrop::ChromaGreen][self.get("video.backdrop")],
            library_data: self.thumbs.clone(),
            system_audio: self.get("audio.system") == 1,
            microphone: self.get("audio.mic") == 1,
            separate_audio: self.get("audio.tracks") != 0,
            app_tracks: vec![AppTrack { name: "Voice chat".into(), apps: self.programs("apps.voice") }, AppTrack { name: "Music".into(), apps: self.programs("apps.music") }],
            program_tracks: if self.get("audio.tracks") == 2 { PROGRAM_TRACKS } else { 0 },
            left_out: self.programs("apps.leave"),
            gain: [gain(self.knob[SYSTEM]), gain(self.knob[MICROPHONE])],
            audio_kilobits: [128, 160, 192, 192][self.get("audio.rate")],
            pcm_audio: self.get("audio.rate") == 3,
            voice: Voice {
                gate: [None, Some(-50.0), Some(-40.0), Some(-30.0)][self.get("mic.gate")],
                suppress: [None, Some(9.0), Some(18.0), None][self.get("mic.clean")],
                neural_suppress: self.get("mic.clean") == 3,
                tone: ["mic.bass", "mic.mid", "mic.treble"].map(|band| [-6.0, -3.0, 0.0, 3.0, 6.0][self.get(band)]),
                compressor: self.get("mic.even") == 1,
                limiter: self.get("mic.limit") == 1,
                delay: Duration::from_millis([0, 50, 100, 150, 200, 300, 500][self.get("mic.delay")]),
                key: match self.get("mic.talk") {
                    0 => None,
                    mode => Some((TALK_KEYS[self.get("mic.key")], mode == 2)),
                },
            },
            ducking_db: [None, Some(-6.0), Some(-12.0)][self.get("mic.duck")],
            vst3_plugin: self.vst3_plugin.clone(),
            bitrate: [None, Some(6), Some(10), Some(16), Some(25), Some(40), Some(60), Some(100)][self.get("video.bitrate")].map(|megabits: u32| megabits * 1_000_000),
            rate_control: rate_control(self.get("video.rc"), [Quality::Low, Quality::Medium, Quality::High, Quality::Lossless][self.get("video.quality")]),
            cfr: self.get("video.cfr") == 0,
            hdr: self.get("video.hdr") == 1,
            container: [kaleido_engine::Container::Mp4, kaleido_engine::Container::Mkv, kaleido_engine::Container::Mov][self.get("video.container")],
            scale_filter: [kaleido_engine::ScaleFilter::Bilinear, kaleido_engine::ScaleFilter::Bicubic, kaleido_engine::ScaleFilter::Lanczos][self.get("video.scale")],
            segment_duration: [None, Some(300), Some(900), Some(1800), Some(3600)][self.get("rec.split")].map(Duration::from_secs),
            resize: [kaleido_engine::Resize::Fit, kaleido_engine::Resize::Stretch, kaleido_engine::Resize::NewFile][self.get("video.resize")],
            extra_sources: self.engine_extras(),
            main_roles: kaleido_engine::Roles { replay: true, record: self.records_main() },
            record: self.record_profile(),
            stage_sound: (self.get("stage.sound") == 1).then(|| kaleido_engine::StageSound { shown: self.get("stage.sound.shown") == 1, always: self.programs("apps.stage.sound"), never: self.programs("apps.stage.mute"), output: self.stage_output.clone() }),
            system_device: self.system_device.clone(),
            mic_device: self.mic_device.clone(),
            extra_input: self.extra_input.clone(),
            mic_monitor: self.get("mic.monitor") == 1,
            app_gains: {
                let mut gains: Vec<(String, f32)> = self.app_gains.iter().filter(|(_, g)| (**g - 1.0).abs() > 1e-3).map(|(k, v)| (k.clone(), *v)).collect();
                gains.sort_by(|a, b| a.0.cmp(&b.0));
                gains
            },
            webcam_pip: self.webcam_pip(),
            auto_bookmark_db: [None, Some(-18.0), Some(-12.0), Some(-6.0)][self.get("mic.automark")],
            filename_template: self.words.get("out.template").cloned().unwrap_or_default(),
            privacy_apps: if self.get("privacy.on") == 1 { self.programs("privacy.apps") } else { Vec::new() },
            keystroke_overlay: self.get("video.keys") == 1,
            text_overlay: self.words.get("overlay.text").map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).map(|t| {
                let place = [kaleido_engine::Place::TopLeft, kaleido_engine::Place::TopRight, kaleido_engine::Place::BottomLeft, kaleido_engine::Place::BottomRight][self.get("overlay.text.place")];
                (t, place)
            }),
            virtual_camera: self.get("video.vcam") == 1,
            cursor_telemetry: self.get("video.telemetry") == 1,
            scenes: self.scenes.clone(),
            active_scene: self.active_scene.min(self.scenes.len().saturating_sub(1)),
            transition: self.transition(),
        }
    }

    /// The display a source is on, for a display or a part of one.
    fn display_of(target: Target) -> Option<usize> {
        match target {
            Target::Display(display) | Target::Region(display, _) => Some(display),
            Target::Window(_) | Target::Camera(_) => None,
        }
    }

    /// Recording records what instant replay captures, the same display at
    /// least (a part of it, or all of it): one capture serves both.
    pub fn records_main(&self) -> bool {
        let rec = self.recorded();
        rec == self.target || (Self::display_of(rec).is_some() && Self::display_of(rec) == Self::display_of(self.target))
    }

    /// The extra sources, with recording's own source among them when it is
    /// another than instant replay's.
    fn engine_extras(&self) -> Vec<kaleido_engine::ExtraSource> {
        let mut out: Vec<kaleido_engine::ExtraSource> = self.extra_sources().into_iter().map(|(_, source)| source).collect();
        if !self.records_main() {
            let rec = self.recorded();
            match out.iter_mut().find(|source| source.target == rec) {
                Some(there) => there.roles.record = true,
                None => out.push(kaleido_engine::ExtraSource { target: rec, height: SIZES[self.chosen("rec.size")], fps: RATES[self.chosen("rec.rate")], roles: kaleido_engine::Roles { replay: false, record: true } }),
            }
        }
        out
    }

    /// Recording's own picture and sound, when they are not instant replay's.
    fn record_profile(&self) -> Option<kaleido_engine::RecordProfile> {
        let own_part = self.records_main() && self.recorded() != self.target;
        let part = match self.recorded() {
            Target::Region(_, part) => Some(part),
            _ => None,
        };
        let profile = kaleido_engine::RecordProfile {
            part,
            whole_or_part: own_part,
            height: SIZES[self.chosen("rec.size")],
            fps: RATES[self.chosen("rec.rate")],
            codec: CODECS[self.chosen("rec.codec")],
            quality: [Quality::Low, Quality::Medium, Quality::High, Quality::Lossless][self.get("rec.quality")],
            bitrate: [None, Some(6), Some(10), Some(16), Some(25), Some(40), Some(60), Some(100)][self.get("rec.bitrate")].map(|megabits: u32| megabits * 1_000_000),
            rate_control: rate_control(self.get("rec.rc"), [Quality::Low, Quality::Medium, Quality::High, Quality::Lossless][self.get("rec.quality")]),
            cfr: self.get("rec.cfr") == 0,
            hdr: self.get("rec.hdr") == 1,
            container: [kaleido_engine::Container::Mp4, kaleido_engine::Container::Mkv, kaleido_engine::Container::Mov][self.get("rec.container")],
            system_audio: self.get("rec.system") == 1,
            microphone: self.get("rec.mic") == 1,
            separate_audio: self.get("rec.tracks") != 0,
            program_tracks: if self.get("rec.tracks") == 2 { PROGRAM_TRACKS } else { 0 },
            audio_kilobits: [128, 160, 192, 192][self.get("rec.arate")],
            pcm_audio: self.get("rec.arate") == 3,
        };
        // The same as instant replay's: one encoder serves both, and the card keeps one free.
        let same = ["size", "rate", "codec", "container", "quality", "rc", "bitrate", "cfr", "hdr"].iter().all(|k| self.get(&format!("rec.{k}")) == self.get(&format!("video.{k}")))
            && [("rec.system", "audio.system"), ("rec.mic", "audio.mic"), ("rec.tracks", "audio.tracks"), ("rec.arate", "audio.rate")].iter().all(|(a, b)| self.get(a) == self.get(b));
        (!same || own_part).then_some(profile)
    }

    /// Lists the output folder and the per-program folders in it, newest first.
    pub fn scan(&mut self) {
        self.apply_scan(scan_folder(&self.folder));
    }

    pub fn apply_scan(&mut self, items: Vec<Item>) {
        // What was read from a file that has since changed or gone is dropped; the
        // file is read again when the library next shows it.
        let stamps: HashMap<&Path, (SystemTime, u64)> = items.iter().map(|item| (item.path.as_path(), (item.modified, item.bytes))).collect();
        self.details.retain(|path, detail| stamps.get(path.as_path()) == Some(&detail.stamp));
        if self.selected.as_ref().is_some_and(|path| !stamps.contains_key(path.as_path())) {
            self.selected = None;
        }
        self.also.retain(|path| stamps.contains_key(path.as_path()));
        // The video in the trim view changed or went: what the view shows is stale.
        if self.trim.as_ref().is_some_and(|trim| !self.details.contains_key(&trim.path)) {
            self.end_trim();
        }
        // Thumbnails are kept only while they are on screen.
        let now = self.t;
        self.details.values_mut().filter(|detail| now - detail.seen > 10.0).for_each(|detail| (detail.thumb, detail.thumb_asked) = (None, false));
        self.items = items;
        self.duplicate_groups = crate::library::find_duplicates(&self.items);
        if self.duplicate_groups.is_empty() {
            self.duplicates_only = false;
        }
    }

    /// Asks for what each file holds, once per file. One still being written is
    /// left until it has been quiet for a few seconds.
    pub fn read_new(&mut self) {
        for item in &self.items {
            let settled = item.modified.elapsed().is_ok_and(|age| age > Duration::from_secs(3));
            if settled && !self.details.contains_key(&item.path) {
                self.details.insert(item.path.clone(), Detail { stamp: (item.modified, item.bytes), info: None, marks: Vec::new(), thumb: None, thumb_asked: false, seen: 0.0 });
                self.actions.push(Action::Ask(Ask::Info(item.path.clone())));
            }
        }
    }

    /// A file's thumbnail, if Windows has given one. Asks for it otherwise, and
    /// notes that it is on screen.
    pub fn thumbnail(&mut self, path: &Path) -> Option<TextureHandle> {
        let detail = self.details.get_mut(path)?;
        detail.seen = self.t;
        if detail.thumb.is_none() && !std::mem::replace(&mut detail.thumb_asked, true) {
            self.actions.push(Action::Ask(Ask::Thumbnail(path.to_owned())));
        }
        detail.thumb.clone()
    }

    /// Drops what Kaleido keeps about a file that has been deleted: its
    /// favorite mark and its thumbnail.
    pub fn forget(&mut self, path: &Path) {
        self.changed |= self.favorites.remove(path) | self.tags.remove(path).is_some();
        if let Some(thumbs) = &self.thumbs {
            kaleido_engine::forget(thumbs, path);
        }
    }

    /// Opens a video in the trim view, with the whole of it picked. Its length
    /// must be known, and worth cutting.
    pub fn start_trim(&mut self, path: &Path) {
        let Some(detail) = self.details.get(path) else { return };
        let Some(info) = detail.info.as_ref().filter(|info| info.length.as_secs_f32() >= 1.0) else { return };
        let length = info.length.as_secs_f32();
        let mut track_names = info.audio_track_names.clone();
        while track_names.len() < info.audio_tracks as usize {
            track_names.push(format!("Track {}", track_names.len() + 1));
        }
        self.trim = Some(Trim { path: path.to_owned(), length, from: 0.0, to: length, at: 0.0, asked: -1.0, frame: None, viewable: true, marks: detail.marks.clone(), saving: false, playing: false, track: 0, track_names, muted: false });
    }

    pub fn end_trim(&mut self) {
        if self.trim.take().is_some() {
            self.actions.push(Action::Ask(Ask::Close));
        }
    }

    /// Deletes the thumbnails and bookmarks of files that are no longer in the
    /// library: the ones deleted in Explorer. Does nothing while the library is
    /// empty, which may only mean its drive is not plugged in.
    pub fn prune_thumbnails(&self) {
        let Some(thumbs) = self.thumbs.as_ref().filter(|_| !self.items.is_empty()) else { return };
        let wanted: std::collections::HashSet<&std::ffi::OsStr> = self.items.iter().filter_map(|item| item.path.file_name()).collect();
        for kept in std::fs::read_dir(thumbs).into_iter().flatten().flatten().map(|entry| entry.path()) {
            // "name.mp4.jpg" and "name.mp4.marks" belong to "name.mp4".
            if kept.file_stem().is_some_and(|of| !wanted.contains(of)) {
                let _ = std::fs::remove_file(kept);
            }
        }
    }

    /// A click on a file in the library. Alone it picks that file; with Ctrl held
    /// it adds the file to those picked, or takes it out again.
    pub fn pick(&mut self, path: &Path, with_ctrl: bool) {
        if !with_ctrl {
            self.also.clear();
            self.selected = Some(path.to_owned());
        } else if self.selected.as_deref() == Some(path) {
            // The one whose details show steps down: another of the picked takes its place.
            self.selected = self.also.pop_first();
        } else if !self.also.remove(path) {
            match &self.selected {
                Some(_) => drop(self.also.insert(path.to_owned())),
                None => self.selected = Some(path.to_owned()),
            }
        }
    }

    /// Every file picked: the one whose details show, and those picked with it.
    pub fn picked_files(&self) -> Vec<PathBuf> {
        self.selected.iter().chain(&self.also).cloned().collect()
    }

    /// Makes a file a favorite, or no longer one.
    pub fn favor(&mut self, path: &Path) {
        if !self.favorites.remove(path) {
            self.favorites.insert(path.to_owned());
        }
        self.changed = true;
    }

    /// Distinct collection tags across library files, sorted by count descending then name.
    pub fn collections(&self) -> Vec<(String, usize)> {
        let mut counts: HashMap<String, (String, usize)> = HashMap::new();
        for item in &self.items {
            let Some(raw) = self.tags.get(&item.path) else { continue };
            let mut seen_in_item = std::collections::HashSet::new();
            for token in raw.split([',', ';']).map(str::trim).filter(|t| !t.is_empty()) {
                let low = token.to_lowercase();
                if seen_in_item.insert(low.clone()) {
                    counts.entry(low).and_modify(|(_, c)| *c += 1).or_insert((token.to_owned(), 1));
                }
            }
        }
        let mut out: Vec<(String, usize)> = counts.into_values().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        out
    }

    /// The files that pass the search box, kind, length, format, collection and duplicate filters.
    pub fn shown(&self) -> Vec<usize> {
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let dup_paths: std::collections::HashSet<&Path> = if self.duplicates_only {
            self.duplicate_groups.iter().flat_map(|g| g.iter().map(PathBuf::as_path)).collect()
        } else {
            Default::default()
        };
        let col_low = self.collection.as_ref().map(|c| c.to_lowercase());
        let passes = |item: &Item| {
            let info = self.details.get(&item.path).and_then(|detail| detail.info.as_ref());
            let kind = match self.filter {
                0 => true,
                1 => item.kind == FileKind::Clip,
                2 => item.kind == FileKind::Recording,
                3 => item.kind == FileKind::Screenshot,
                4 => self.favorites.contains(&item.path),
                _ => self.details.get(&item.path).is_some_and(|detail| !detail.marks.is_empty()),
            };
            // A length filter leaves out pictures, and videos not read yet.
            let seconds = info.map(|info| info.length.as_secs_f32()).filter(|&seconds| seconds > 0.0);
            let length = match self.length {
                0 => true,
                1 => seconds.is_some_and(|s| s < 30.0),
                2 => seconds.is_some_and(|s| (30.0..300.0).contains(&s)),
                _ => seconds.is_some_and(|s| s >= 300.0),
            };
            let format_ok = match self.format_filter {
                0 => true,
                1 => info.is_some_and(|i| i.size.1 >= 2160),
                2 => info.is_some_and(|i| i.size.1 == 1440),
                3 => info.is_some_and(|i| i.size.1 == 1080),
                4 => info.is_some_and(|i| i.size.1 <= 720 && i.size.1 > 0),
                5 => info.is_some_and(|i| i.fps >= 59.0),
                6 => info.is_some_and(|i| i.codec.eq_ignore_ascii_case("H.264") || i.codec.eq_ignore_ascii_case("H264")),
                7 => info.is_some_and(|i| i.codec.eq_ignore_ascii_case("HEVC")),
                _ => info.is_some_and(|i| i.codec.eq_ignore_ascii_case("AV1")),
            };
            let col_ok = match &col_low {
                None => true,
                Some(want) => self.tags.get(&item.path).is_some_and(|raw| raw.split([',', ';']).any(|t| t.trim().eq_ignore_ascii_case(want))),
            };
            let dup_ok = !self.duplicates_only || dup_paths.contains(item.path.as_path());
            kind && length && format_ok && col_ok && dup_ok && (words.is_empty() || {
                let text = item.words(info, self.tags.get(&item.path).map_or("", String::as_str));
                words.iter().all(|word| text.contains(word))
            })
        };
        (0..self.items.len()).filter(|&i| passes(&self.items[i])).collect()
    }

    /// The storage limit, in bytes, if one is set.
    pub fn limit(&self) -> Option<u64> {
        [None, Some(10), Some(25), Some(50), Some(100), Some(250)][self.get("out.limit")].map(|gigabytes: u64| gigabytes << 30)
    }

    /// Deletes Kaleido's oldest files until what is left fits the limit, and
    /// returns how many went. Only files with Kaleido's time stamp in the name
    /// are ever touched, and never one written in the last minute.
    pub fn clean_up(&mut self) -> usize {
        let Some(limit) = self.limit() else { return 0 };
        self.scan();
        let mut total: u64 = self.items.iter().map(|item| item.bytes).sum();
        let mut deleted = Vec::new();
        // `items` is newest first: go from the far end.
        for item in self.items.iter().rev() {
            if total <= limit {
                break;
            }
            let settled = item.modified.elapsed().is_ok_and(|age| age > Duration::from_secs(60));
            if settled && stamped(&item.name) && std::fs::remove_file(&item.path).is_ok() {
                total -= item.bytes;
                deleted.push(item.path.clone());
            }
        }
        if !deleted.is_empty() {
            deleted.iter().for_each(|path| self.forget(path));
            self.scan();
        }
        deleted.len()
    }
    /// The settings as text, one `key=value` a line.
    pub fn save(&self, file: &Path) {
        let mut lines: Vec<String> = self.values.iter().map(|(key, value)| format!("{key}={value}")).collect();
        lines.sort();
        // A window is only there for this run; the display or camera last used is what is kept.
        match self.target {
            Target::Display(display) => lines.push(format!("source={display}")),
            Target::Region(display, [left, top, width, height]) => lines.push(format!("source=part:{display}:{left},{top},{width},{height}")),
            Target::Camera(index) => lines.push(format!("source=cam:{index}")),
            Target::Window(_) => {}
        }
        // The same for recording's own source.
        match self.rec_target {
            Some(Target::Display(display)) => lines.push(format!("rec.source={display}")),
            Some(Target::Region(display, [left, top, width, height])) => lines.push(format!("rec.source=part:{display}:{left},{top},{width},{height}")),
            Some(Target::Camera(index)) => lines.push(format!("rec.source=cam:{index}")),
            _ => {}
        }
        // The same for the sources recorded beside it: a display or camera, its size, its rate and its modes.
        for (slot, also) in self.extras.iter().enumerate() {
            match also {
                Some(Extra { target: Target::Display(display), size, rate, roles }) => lines.push(format!("also{}={display}:{size}:{rate}:{roles}", slot + 1)),
                Some(Extra { target: Target::Camera(index), size, rate, roles }) => lines.push(format!("also{}=cam:{index}:{size}:{rate}:{roles}", slot + 1)),
                _ => {}
            }
        }
        if let Some(output) = &self.stage_output {
            lines.push(format!("stage.sound.output={output}"));
        }
        if let Some(id) = &self.system_device {
            lines.push(format!("audio.system.device={id}"));
        }
        if let Some(id) = &self.mic_device {
            lines.push(format!("audio.mic.device={id}"));
        }
        if let Some(id) = &self.extra_input {
            lines.push(format!("audio.extra.input={id}"));
        }
        if let Some(cam) = &self.pip_camera {
            lines.push(format!("pip.camera={cam}"));
        }
        if let Some(vst) = &self.vst3_plugin {
            lines.push(format!("vst3.plugin={}", vst.display()));
        }
        let mut gains: Vec<(&String, &f32)> = self.app_gains.iter().filter(|(_, g)| (**g - 1.0).abs() > 1e-3).collect();
        gains.sort_by(|a, b| a.0.cmp(b.0));
        lines.extend(gains.into_iter().map(|(name, gain)| format!("app.gain={name}|{gain:.4}")));
        lines.push(format!("folder={}", self.folder.display()));
        lines.push(format!("knob.system={}", self.knob[SYSTEM]));
        lines.push(format!("knob.microphone={}", self.knob[MICROPHONE]));
        lines.push(format!("controls.popped={}", u8::from(self.popped)));
        lines.push(format!("controls.pinned={}", u8::from(self.pinned)));
        if let Some([x, y]) = self.popped_at {
            lines.push(format!("controls.at={x},{y}"));
        }
        if let Some([w, h]) = self.popped_size {
            lines.push(format!("controls.size={w:.0},{h:.0}"));
        }
        // After the numbers, so that these are the lines that count for their keys.
        lines.extend(self.words.iter().chain(&self.keys).map(|(key, text)| format!("{key}={text}")));
        lines.extend(self.favorites.iter().map(|path| format!("favorite={}", path.display())));
        // In their order, the one used last first.
        lines.extend(self.pairs.iter().map(|pair| format!("stage.pair={pair}")));
        lines.extend(self.scenes.iter().map(|sc| format!("scene={}", encode_scene(sc))));
        lines.push(format!("scene.active={}", self.active_scene));
        // A path cannot hold a "|", so it parts the path from its tags.
        lines.extend(self.tags.iter().filter(|(_, tags)| !tags.trim().is_empty()).map(|(path, tags)| format!("tags={}|{}", path.display(), tags.trim())));
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(file, lines.join("\n"));
    }

    /// Reads what `save` wrote. Lines it does not understand are skipped, so a
    /// file from an older or newer version does no harm.
    pub fn load(&mut self, file: &Path) {
        let read = |value: &str| {
            if let Some(cam) = value.strip_prefix("cam:") {
                return cam.parse().map(Target::Camera).unwrap_or(Target::Display(0));
            }
            let part = value.strip_prefix("part:").and_then(|rest| rest.split_once(':')).map(|(display, part)| (display.parse(), part.split(',').filter_map(|number| number.parse().ok()).collect::<Vec<u32>>()));
            match part {
                Some((Ok(display), numbers)) if numbers.len() == 4 => Target::Region(display, [numbers[0], numbers[1], numbers[2], numbers[3]]),
                Some(_) => Target::Display(0),
                None => Target::Display(value.parse().unwrap_or(0)),
            }
        };
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let mut loaded_scenes: Vec<kaleido_engine::Scene> = Vec::new();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            match key {
                "source" => self.target = read(value),
                "rec.source" => self.rec_target = Some(read(value)),
                "stage.sound.output" if !value.is_empty() => self.stage_output = Some(value.to_owned()),
                "audio.system.device" if !value.is_empty() => self.system_device = Some(value.to_owned()),
                "audio.mic.device" if !value.is_empty() => self.mic_device = Some(value.to_owned()),
                "audio.extra.input" if !value.is_empty() => self.extra_input = Some(value.to_owned()),
                "pip.camera" if !value.is_empty() => self.pip_camera = Some(value.to_owned()),
                "vst3.plugin" if !value.is_empty() => self.vst3_plugin = Some(PathBuf::from(value)),
                "app.gain" => {
                    if let Some((name, val)) = value.split_once('|') {
                        if let Ok(gain) = val.parse::<f32>() {
                            let name = name.trim().to_lowercase();
                            if !name.is_empty() && gain.is_finite() {
                                self.app_gains.insert(name, gain.clamp(0.0, 2.0));
                            }
                        }
                    }
                }
                "also1" | "also2" | "also3" | "also4" => {
                    let (is_cam, rest) = match value.strip_prefix("cam:") {
                        Some(rest) => (true, rest),
                        None => (false, value),
                    };
                    let numbers: Vec<usize> = rest.split(':').filter_map(|number| number.parse().ok()).collect();
                    let slot = key[4..].parse::<usize>().unwrap_or(1) - 1;
                    // Before 0.29 an extra source was in both modes.
                    let (index, size, rate, roles) = match numbers[..] {
                        [index, size, rate] => (index, size, rate, (REPLAY | RECORD) as usize),
                        [index, size, rate, roles] => (index, size, rate, roles),
                        _ => continue,
                    };
                    let target = if is_cam { Target::Camera(index) } else { Target::Display(index) };
                    self.extras[slot] = Some(Extra { target, size: size.min(SIZES.len() - 1), rate: rate.min(RATES.len() - 1), roles: (roles as u8 & (REPLAY | RECORD)).max(1) });
                }
                "folder" if !value.is_empty() => self.folder = PathBuf::from(value),
                "knob.system" => self.knob[SYSTEM] = value.parse().unwrap_or(self.knob[SYSTEM]).clamp(0.0, 1.0),
                "knob.microphone" => self.knob[MICROPHONE] = value.parse().unwrap_or(self.knob[MICROPHONE]).clamp(0.0, 1.0),

                // Before 0.26 the length was one of nine: it becomes the same length among today's.
                "replay.keep" => {
                    let old = [15, 30, 60, 120, 300, 600, 1200, 1800, 3600];
                    if let Some(at) = value.parse::<usize>().ok().and_then(|i| old.get(i)).and_then(|secs| REPLAY_STOPS.iter().position(|stop| stop == secs)) {
                        self.values.insert("replay.length", at);
                    }
                }
                "controls.popped" => self.popped = value == "1",
                "controls.pinned" => self.pinned = value != "0",
                "controls.at" => {
                    if let Some((x, y)) = value.split_once(',') {
                        if let (Ok(x), Ok(y)) = (x.parse(), y.parse()) {
                            self.popped_at = Some([x, y]);
                        }
                    }
                }
                "controls.size" => {
                    if let Some((w, h)) = value.split_once(',') {
                        if let (Ok(w), Ok(h)) = (w.parse::<f32>(), h.parse::<f32>()) {
                            self.popped_size = Some([w, h]);
                        }
                    }
                }
                "favorite" if !value.is_empty() => drop(self.favorites.insert(PathBuf::from(value))),
                "stage.pair" if crate::switcher::pair_from(value).is_some() && self.pairs.len() < crate::switcher::PAIRS => self.pairs.push(value.to_owned()),
                "scene" => {
                    if let Some(sc) = decode_scene(value) {
                        loaded_scenes.push(sc);
                    }
                }
                "scene.active" => {
                    if let Ok(idx) = value.parse::<usize>() {
                        self.active_scene = idx;
                    }
                }
                "tags" => {
                    if let Some((path, tags)) = value.split_once('|') {
                        self.tags.insert(PathBuf::from(path), tags.to_owned());
                    }
                }
                _ => {
                    // Only known settings, and only values the control can show.
                    let known = settings::items().find(|item| item.key == key);
                    match (known.map(|item| (item.key, &item.ctl)), value.parse::<usize>()) {
                        // The list Kaleido itself wrote before 0.15 gives way to today's, which knows more programs.
                        (Some(("apps.voice", settings::Ctl::Words(_))), _) if value == "discord,discordptb,discordcanary,teamspeak,ts3client_win64,mumble,skype,ms-teams,zoom,slack,telegram" => {}
                        (Some((key, settings::Ctl::Words(_) | settings::Ctl::Text(_) | settings::Ctl::Secret(_) | settings::Ctl::File(_))), _) => drop(self.words.insert(key, value.to_owned())),
                        // An F-key default from before 0.26, never changed, gives way to today's.
                        (Some((key, settings::Ctl::Key(_))), _) if settings::OLD_KEYS.contains(&(key, value)) => {}
                        // A hotkey that cannot be read (an older file held a number here) keeps its default.
                        (Some((key, settings::Ctl::Key(_))), _) => {
                            if crate::hotkey::parse(value).is_some() {
                                self.keys.insert(key, value.to_owned());
                            }
                        }
                        (Some((key, settings::Ctl::Letter(_))), _) => {
                            if crate::hotkey::single(value).is_some() {
                                self.keys.insert(key, value.to_owned());
                            }
                        }
                        (Some((key, _)), Ok(value)) if value < known.map_or(0, |item| item.choices()) => drop(self.values.insert(key, value)),
                        _ => {}
                    }
                }
            }
        }
        if !text.contains("rec.size=") {
            for (own, shared) in [("rec.size", "video.size"), ("rec.rate", "video.rate"), ("rec.codec", "video.codec"), ("rec.container", "video.container"), ("rec.quality", "video.quality"), ("rec.rc", "video.rc"), ("rec.bitrate", "video.bitrate"), ("rec.cfr", "video.cfr"), ("rec.hdr", "video.hdr"), ("rec.system", "audio.system"), ("rec.mic", "audio.mic"), ("rec.tracks", "audio.tracks"), ("rec.arate", "audio.rate")] {
                self.values.insert(own, self.values[shared]);
            }
        }
        if !loaded_scenes.is_empty() {
            self.scenes = loaded_scenes;
            self.active_scene = self.active_scene.min(self.scenes.len().saturating_sub(1));
        }
        if self.rec_target == Some(self.target) {
            self.rec_target = None;
        }
    }

    /// Per-game automatic profile rules parsed from `profiles.rules` (`program=ProfileName`).
    pub fn profile_rules(&self) -> Vec<(String, String)> {
        parse_profile_rules(self.words.get("profiles.rules").map_or("", String::as_str))
    }

    /// Saves capture, encoding, replay and audio settings as a named profile under `dir`,
    /// excluding favorites, tags, hotkeys, output folder, stream keys and per-game rules.
    pub fn save_profile(&self, dir: &Path, name: &str) -> std::io::Result<String> {
        let clean = clean_profile_name(name);
        if clean.is_empty() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "Profile name is empty"));
        }
        std::fs::create_dir_all(dir)?;
        let mut lines: Vec<String> = self.values.iter().map(|(k, v)| format!("{k}={v}")).collect();
        lines.sort();
        match self.target {
            Target::Display(d) => lines.push(format!("source={d}")),
            Target::Region(d, [l, t, w, h]) => lines.push(format!("source=part:{d}:{l},{t},{w},{h}")),
            Target::Camera(i) => lines.push(format!("source=cam:{i}")),
            Target::Window(_) => {}
        }
        match self.rec_target {
            Some(Target::Display(d)) => lines.push(format!("rec.source={d}")),
            Some(Target::Region(d, [l, t, w, h])) => lines.push(format!("rec.source=part:{d}:{l},{t},{w},{h}")),
            Some(Target::Camera(i)) => lines.push(format!("rec.source=cam:{i}")),
            _ => {}
        }
        for (slot, also) in self.extras.iter().enumerate() {
            match also {
                Some(Extra { target: Target::Display(d), size, rate, roles }) => lines.push(format!("also{}={d}:{size}:{rate}:{roles}", slot + 1)),
                Some(Extra { target: Target::Camera(i), size, rate, roles }) => lines.push(format!("also{}=cam:{i}:{size}:{rate}:{roles}", slot + 1)),
                _ => {}
            }
        }
        for (k, v) in [("audio.system.device", &self.system_device), ("audio.mic.device", &self.mic_device), ("audio.extra.input", &self.extra_input), ("pip.camera", &self.pip_camera)] {
            if let Some(val) = v {
                lines.push(format!("{k}={val}"));
            }
        }
        if let Some(vst) = &self.vst3_plugin {
            lines.push(format!("vst3.plugin={}", vst.display()));
        }
        let mut gains: Vec<(&String, &f32)> = self.app_gains.iter().filter(|(_, g)| (**g - 1.0).abs() > 1e-3).collect();
        gains.sort_by(|a, b| a.0.cmp(b.0));
        lines.extend(gains.into_iter().map(|(n, g)| format!("app.gain={n}|{g:.4}")));
        lines.push(format!("knob.system={}", self.knob[SYSTEM]));
        lines.push(format!("knob.microphone={}", self.knob[MICROPHONE]));
        for (k, v) in &self.words {
            if !matches!(*k, "profiles.rules" | "stream.key" | "stream.extra" | "api.token") {
                lines.push(format!("{k}={v}"));
            }
        }
        std::fs::write(dir.join(format!("{clean}.profile")), lines.join("\n"))?;
        Ok(clean)
    }

    /// Loads a named profile from `dir` without modifying library favorites, tags, hotkeys or rules.
    pub fn load_profile(&mut self, dir: &Path, name: &str) -> bool {
        let clean = clean_profile_name(name);
        let path = dir.join(format!("{clean}.profile"));
        if !path.is_file() {
            return false;
        }
        let keep_folder = self.folder.clone();
        let keep_keys = self.keys.clone();
        let keep_favs = self.favorites.clone();
        let keep_tags = self.tags.clone();
        let keep_pairs = self.pairs.clone();
        let keep_rules = self.words.get("profiles.rules").cloned().unwrap_or_default();
        let keep_stream_key = self.words.get("stream.key").cloned().unwrap_or_default();
        let keep_stream_extra = self.words.get("stream.extra").cloned().unwrap_or_default();
        let keep_api_token = self.words.get("api.token").cloned().unwrap_or_default();
        self.app_gains.clear();
        self.rec_target = None;
        self.extras = [None; EXTRAS];
        self.system_device = None;
        self.mic_device = None;
        self.extra_input = None;
        self.pip_camera = None;
        self.vst3_plugin = None;
        self.load(&path);
        self.folder = keep_folder;
        self.keys = keep_keys;
        self.favorites = keep_favs;
        self.tags = keep_tags;
        self.pairs = keep_pairs;
        self.words.insert("profiles.rules", keep_rules);
        self.words.insert("stream.key", keep_stream_key);
        self.words.insert("stream.extra", keep_stream_extra);
        self.words.insert("api.token", keep_api_token);
        self.active_profile = Some(clean);
        self.changed = true;
        true
    }
}

pub fn clean_profile_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(['.', ' ']).chars().take(48).collect()
}

pub fn list_profiles(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().and_then(|ext| ext.to_str()) == Some("profile")).then(|| p.file_stem()?.to_str().map(str::to_owned)).flatten()
        })
        .collect();
    out.sort_by_key(|s| s.to_lowercase());
    out
}

pub fn delete_profile(dir: &Path, name: &str) -> bool {
    let clean = clean_profile_name(name);
    !clean.is_empty() && std::fs::remove_file(dir.join(format!("{clean}.profile"))).is_ok()
}

/// Serializes one `Scene` into a single-line pipe/semicolon settings record.
pub fn encode_scene(scene: &kaleido_engine::Scene) -> String {
    use kaleido_engine::LayerKind;
    let esc = |s: &str| s.replace('%', "%25").replace('|', "%7C").replace(';', "%3B").replace('\n', " ");
    let mut parts = vec![esc(&scene.name)];
    for l in &scene.layers {
        let (kind_tag, payload) = match &l.kind {
            LayerKind::MainCapture => ("cap", String::new()),
            LayerKind::Color([r, g, b, a]) => ("col", format!("{r},{g},{b},{a}")),
            LayerKind::Image(p) => ("img", esc(&p.display().to_string())),
            LayerKind::Text(t) => ("txt", esc(t)),
            LayerKind::Web { url, refresh_secs } => ("web", format!("{refresh_secs},{}", esc(url))),
        };
        parts.push(format!(
            "{};{};{:.4},{:.4},{:.4},{:.4};{:.3};{};{}",
            esc(&l.name),
            l.visible as u8,
            l.rect[0], l.rect[1], l.rect[2], l.rect[3],
            l.opacity,
            kind_tag,
            payload
        ));
    }
    parts.join("|")
}

/// Parses a `scene=...` settings record written by [`encode_scene`].
pub fn decode_scene(line: &str) -> Option<kaleido_engine::Scene> {
    use kaleido_engine::{LayerKind, Scene, SceneLayer};
    let unesc = |s: &str| s.replace("%3B", ";").replace("%7C", "|").replace("%25", "%");
    let mut parts = line.split('|');
    let name = unesc(parts.next()?.trim());
    if name.is_empty() {
        return None;
    }
    let mut layers = Vec::new();
    for raw in parts {
        let fields: Vec<&str> = raw.splitn(6, ';').collect();
        if fields.len() < 6 {
            continue;
        }
        let lname = unesc(fields[0]);
        let visible = fields[1] != "0";
        let r: Vec<f32> = fields[2].split(',').filter_map(|v| v.parse().ok()).collect();
        if r.len() != 4 {
            continue;
        }
        let opacity = fields[3].parse::<f32>().unwrap_or(1.0).clamp(0.0, 1.0);
        let kind = match fields[4] {
            "cap" => LayerKind::MainCapture,
            "col" => {
                let c: Vec<u8> = fields[5].split(',').filter_map(|v| v.parse().ok()).collect();
                if c.len() != 4 { continue; }
                LayerKind::Color([c[0], c[1], c[2], c[3]])
            }
            "img" => LayerKind::Image(PathBuf::from(unesc(fields[5]))),
            "txt" => LayerKind::Text(unesc(fields[5])),
            "web" => {
                let (secs, url) = fields[5].split_once(',')?;
                LayerKind::Web { url: unesc(url), refresh_secs: secs.parse().unwrap_or(5).clamp(2, 60) }
            }
            _ => continue,
        };
        layers.push(SceneLayer { name: lname, visible, rect: [r[0], r[1], r[2], r[3]], opacity, kind });
    }
    Some(Scene { name, layers })
}

/// Parses comma/newline-separated extra multistream destinations (`url|key` or `srt://host:port?...`).
/// One that starts with `#` is turned off, and left out.
pub fn parse_extra_destinations(text: &str) -> Vec<(String, String)> {
    text.split([',', '\n'])
        .filter_map(|entry| {
            let entry = entry.trim();
            if entry.is_empty() || entry.starts_with('#') {
                return None;
            }
            if let Some((url, key)) = entry.split_once('|') {
                let (u, k) = (url.trim(), key.trim());
                (!u.is_empty() && (!k.is_empty() || u.starts_with("srt://"))).then(|| (u.to_owned(), k.to_owned()))
            } else if entry.starts_with("srt://") {
                Some((entry.to_owned(), String::new()))
            } else {
                None
            }
        })
        .collect()
}

/// Parses `"cs2=FPS, blender=4K"` into normalized `(program, profile_name)` rules.
pub fn parse_profile_rules(text: &str) -> Vec<(String, String)> {
    text.split(',')
        .filter_map(|entry| {
            let (prog, prof) = entry.split_once('=')?;
            let prog = prog.trim().trim_end_matches(".exe").to_lowercase();
            let prof = clean_profile_name(prof);
            (!prog.is_empty() && !prof.is_empty()).then_some((prog, prof))
        })
        .collect()
}

/// Returns the first profile name whose program rule matches `program` (case-insensitive).
pub fn match_profile_rule<'a>(rules: &'a [(String, String)], program: &str) -> Option<&'a str> {
    let low = program.trim().trim_end_matches(".exe").to_lowercase();
    if low.is_empty() {
        return None;
    }
    rules.iter().find(|(p, _)| low == *p || low.starts_with(p.as_str())).map(|(_, prof)| prof.as_str())
}

/// The lengths instant replay can keep, in seconds, as the owner asked for them
/// (2026-11-21): every 15 seconds to 2:30, every 30 to 10 minutes, every minute
/// to 20, then every 5 to the hour.
pub const REPLAY_STOPS: [u64; 43] = [15, 30, 45, 60, 75, 90, 105, 120, 135, 150, 180, 210, 240, 270, 300, 330, 360, 390, 420, 450, 480, 510, 540, 570, 600, 660, 720, 780, 840, 900, 960, 1020, 1080, 1140, 1200, 1500, 1800, 2100, 2400, 2700, 3000, 3300, 3600];
pub const REPLAY_WORDS: [&str; 43] = ["15 s", "30 s", "45 s", "1:00", "1:15", "1:30", "1:45", "2:00", "2:15", "2:30", "3:00", "3:30", "4:00", "4:30", "5:00", "5:30", "6:00", "6:30", "7:00", "7:30", "8:00", "8:30", "9:00", "9:30", "10:00", "11 min", "12 min", "13 min", "14 min", "15 min", "16 min", "17 min", "18 min", "19 min", "20 min", "25 min", "30 min", "35 min", "40 min", "45 min", "50 min", "55 min", "60 min"];

/// How many tracks "Per program" keeps for programs: a game, voice chat, music
/// and one more. A free one is written all the same, as silence.
pub const PROGRAM_TRACKS: usize = 4;

/// What the video settings' choices stand for, in the order the window lists them.
const RATES: [u32; 8] = [24, 30, 60, 90, 120, 144, 165, 240];
const SIZES: [Option<u32>; 5] = [None, Some(2160), Some(1440), Some(1080), Some(720)];
const CODECS: [Codec; 3] = [Codec::H264, Codec::Hevc, Codec::Av1];

fn rate_control(mode: usize, quality: Quality) -> kaleido_engine::RateControl {
    match mode {
        1 => kaleido_engine::RateControl::Quality(match quality {
            Quality::Low => 55,
            Quality::Medium => 72,
            Quality::High => 85,
            Quality::Lossless => 96,
        }),
        2 => kaleido_engine::RateControl::Cbr,
        _ => kaleido_engine::RateControl::Vbr,
    }
}

/// The keys offered for push to talk, as Windows numbers them: the two side
/// buttons of a mouse, right Ctrl, right Alt, Caps Lock, V, and the key left of 1.
const TALK_KEYS: [u32; 7] = [0x05, 0x06, 0xA3, 0xA5, 0x14, 0x56, 0xC0];


/// A comma-separated list of program names, tidied.
/// The settings that hold the four alert pictures, in the order of their hotkeys.
pub const ALERTS: [&str; 4] = ["alert.p1", "alert.p2", "alert.p3", "alert.p4"];
/// The settings that hold the four alert sounds, in the order of their hotkeys.
pub const SOUNDS: [&str; 4] = ["sound.p1", "sound.p2", "sound.p3", "sound.p4"];

fn programs(list: &str) -> Vec<String> {
    list.split(',').map(|name| name.trim().trim_end_matches(".exe").to_lowercase()).filter(|name| !name.is_empty()).collect()
}

/// Scans `folder` and one level of subfolders for Kaleido media files, newest first.
pub fn scan_folder(folder: &Path) -> Vec<Item> {
    let inside = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect::<Vec<_>>();
    let here = inside(folder);
    let below = here.iter().filter(|path| path.is_dir()).flat_map(|dir| inside(dir));
    let mut items: Vec<Item> = here
        .iter()
        .cloned()
        .chain(below)
        .filter_map(|path| {
            let meta = path.metadata().ok()?;
            let ending = path.extension()?.to_str()?.to_ascii_lowercase();
            let video = matches!(ending.as_str(), "mp4" | "mkv" | "mov" | "webm");
            let known = video || matches!(ending.as_str(), "png" | "jpg" | "gif");
            let stem = path.file_stem()?.to_str()?;
            // Files made before 0.25, when Kaleido was called Glassview, carry the old name.
            let name = stem.strip_prefix("Kaleido ").or(stem.strip_prefix("Glassview ")).unwrap_or(stem).to_owned();
            let app = path.parent().filter(|dir| *dir != folder).and_then(|dir| dir.file_name()).map_or(String::new(), |dir| dir.to_string_lossy().into_owned());
            let kind = match stamp(&name) {
                _ if !video => FileKind::Screenshot,
                Some(at) if name[..at].trim_end().ends_with("Clip") => FileKind::Clip,
                _ => FileKind::Recording,
            };
            (known && meta.is_file()).then(|| Item { path, name, app, kind, bytes: meta.len(), modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) })
        })
        .collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.modified));
    items
}

/// Whether a file name carries the time stamp Kaleido gives its files, as in
/// "Starfall Clip 2026-11-14 20-15-02". Only such files are ever cleaned up.
pub fn stamped(name: &str) -> bool {
    stamp(name).is_some()
}
/// The shape of the time stamp in a file name: a digit for each `d`.
const STAMP: &str = "dddd-dd-dd dd-dd-dd";

/// Where in a name the time stamp starts.
pub(crate) fn stamp(name: &str) -> Option<usize> {
    let shape = STAMP.as_bytes();
    name.as_bytes().windows(shape.len()).position(|part| part.iter().zip(shape).all(|(have, want)| if *want == b'd' { have.is_ascii_digit() } else { have == want }))
}

/// The length of Kaleido's file timestamp (`YYYY-MM-DD HH-MM-SS`).
pub(crate) const STAMP_LEN: usize = STAMP.len();

/// A gain knob covers -30 dB to +6 dB.
pub fn decibels(knob: f32) -> f32 {
    -30.0 + 36.0 * knob
}
fn gain(knob: f32) -> f32 {
    10f32.powf(decibels(knob) / 20.0)
}
fn knob_for(gain: f32) -> f32 {
    (20.0 * gain.log10() + 30.0) / 36.0
}

/// "Protected video in Opera", or without a name when none could be told.
pub fn protected_video(by: &str) -> String {
    if by.is_empty() { "Protected video".to_owned() } else { format!("Protected video in {by}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_save_load_preserve_favorites_and_match_game_rules() {
        let dir = std::env::temp_dir().join(format!("kaleido-profiles-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = State::new(PathBuf::from("C:\\Clips"));
        s.set("video.rate", 4); // 120 fps
        s.set("video.quality", 2); // High
        s.words.insert("out.template", "{date}_{app}_{fps}fps".into());
        s.words.insert("profiles.rules", "cs2.exe=FPS 120, blender=4K".into());
        let saved = s.save_profile(&dir, "FPS 120").unwrap();
        assert_eq!(saved, "FPS 120");
        assert_eq!(list_profiles(&dir), ["FPS 120"]);

        let mut other = State::new(PathBuf::from("D:\\MyVideos"));
        other.favor(Path::new("D:\\MyVideos\\keep.mp4"));
        other.keys.insert("key.clip", "Ctrl + Alt + F9".into());
        other.words.insert("profiles.rules", "cs2=FPS 120, blender=4K".into());
        assert!(other.load_profile(&dir, "FPS 120"));
        assert_eq!(other.active_profile.as_deref(), Some("FPS 120"));
        assert_eq!(other.settings().fps, 120);
        assert_eq!(other.settings().filename_template, "{date}_{app}_{fps}fps");
        assert_eq!(other.folder, PathBuf::from("D:\\MyVideos"), "folder is preserved");
        assert!(other.favorites.contains(Path::new("D:\\MyVideos\\keep.mp4")), "favorites are preserved");
        assert_eq!(other.keys["key.clip"], "Ctrl + Alt + F9", "hotkeys are preserved");

        let rules = other.profile_rules();
        assert_eq!(match_profile_rule(&rules, "CS2"), Some("FPS 120"));
        assert_eq!(match_profile_rule(&rules, "blender.exe"), Some("4K"));
        assert_eq!(match_profile_rule(&rules, "notepad"), None);

        assert!(delete_profile(&dir, "FPS 120"));
        assert!(list_profiles(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_pro_pcm_ducking_and_vst3_survive_save_and_load() {
        let file = std::env::temp_dir().join(format!("kaleido-audiopro-test-{}.txt", std::process::id()));
        let mut s = State::new(PathBuf::from("C:\\Clips"));
        s.set("audio.rate", 3); // Lossless PCM
        s.set("rec.arate", 3);
        s.set("mic.duck", 2); // -12 dB
        s.vst3_plugin = Some(PathBuf::from(r"C:\Program Files\Common Files\VST3\Nova.vst3"));
        s.save(&file);

        let mut loaded = State::new(PathBuf::from("C:\\Elsewhere"));
        loaded.load(&file);
        let _ = std::fs::remove_file(&file);
        let cfg = loaded.settings();
        assert!(cfg.pcm_audio);
        assert_eq!(cfg.ducking_db, Some(-12.0));
        assert_eq!(cfg.vst3_plugin, Some(PathBuf::from(r"C:\Program Files\Common Files\VST3\Nova.vst3")));
    }

    #[test]
    fn protected_video_is_told_once_when_it_starts() {
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        let masked = |by: Option<&str>| Snapshot { protected: by.map(str::to_owned), ..Default::default() };
        state.follow(masked(None));
        assert!(state.toast.is_none());
        state.follow(masked(Some("Opera")));
        let (text, _, bad) = state.toast.clone().expect("nothing was said");
        assert_eq!(text, "Protected video in Opera is black in the recording. Recording and replay go on");
        assert!(bad, "it stays up as long as bad news does");
        state.toast = None;
        state.follow(masked(Some("Opera")));
        assert!(state.toast.is_none(), "not said again while it lasts");
        state.follow(masked(None));
        state.follow(masked(Some("")));
        assert_eq!(state.toast.as_ref().map(|(text, ..)| text.as_str()), Some("Protected video is black in the recording. Recording and replay go on"), "said again when it comes back");
    }

    #[test]
    fn the_popped_controls_come_back_where_they_were() {
        let file = std::env::temp_dir().join(format!("kaleido-popped-test-{}.txt", std::process::id()));
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        (state.popped, state.pinned, state.popped_at, state.popped_size) = (true, false, Some([-1910, 640]), Some([1100.0, 48.0]));
        state.save(&file);
        let mut loaded = State::new(PathBuf::from("C:\\Clips"));
        loaded.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!((loaded.popped, loaded.pinned, loaded.popped_at, loaded.popped_size), (true, false, Some([-1910, 640]), Some([1100.0, 48.0])));
    }

    #[test]
    fn settings_survive_a_save_and_a_load() {
        let file = std::env::temp_dir().join(format!("kaleido-settings-test-{}.txt", std::process::id()));
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.set("video.rate", 1);
        state.set("replay.on", 0);
        state.knob = [0.25, 0.5];
        state.target = Target::Display(1);
        state.words.insert("apps.music", "Spotify.exe, VLC ".into());
        state.words.insert("apps.leave", " Spotify, ".into());
        state.set("audio.tracks", 2);
        state.keys.insert("key.clip", "Ctrl + Shift + F10".into());
        state.favor(Path::new("C:\\Clips\\Best = ever.mp4"));
        state.tags.insert(PathBuf::from("C:\\Clips\\Best = ever.mp4"), "ace, final round".into());
        state.tags.insert(PathBuf::from("C:\\Clips\\Untagged.mp4"), "  ".into());
        state.pairs = vec!["spotify + discord".into(), "screen:1 + screen:2".into(), "discord + fortnite".into()];
        state.set("switch.hold", 1);
        state.keys.insert("key.switch.left", "F7".into());
        state.save(&file);

        let mut loaded = State::new(PathBuf::from("C:\\Elsewhere"));
        loaded.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(loaded.settings(), state.settings());
        assert_eq!(loaded.pairs, state.pairs, "the pairs in their order, the one used last first");
        assert_eq!((loaded.popped, loaded.pinned, loaded.popped_at), (false, true, None), "docked and pinned until changed");
        assert_eq!(loaded.switch_keys(), Some(crate::hook::Keys { hold: 1, left: 0x76, right: 0x50 }));
        assert_eq!(loaded.settings().fps, 30);
        assert_eq!(loaded.settings().replay, None);
        // The microphone is left alone but for the limiter, and the bit rate is automatic, until set.
        assert_eq!(loaded.settings().voice, Voice { limiter: true, ..Default::default() });
        loaded.set("mic.talk", 2);
        loaded.set("mic.key", 4);
        loaded.set("video.bitrate", 3);
        assert_eq!(loaded.settings().voice.key, Some((0x14, true)), "Caps Lock mutes while held");
        assert_eq!(loaded.settings().bitrate, Some(16_000_000));
        loaded.set("mic.clean", 2);
        loaded.set("mic.treble", 0);
        assert_eq!((loaded.settings().voice.suppress, loaded.settings().voice.tone), (Some(18.0), [0.0, 0.0, -6.0]));
        assert_eq!(loaded.favorites, state.favorites);
        assert_eq!(loaded.tags, HashMap::from([(PathBuf::from("C:\\Clips\\Best = ever.mp4"), "ace, final round".to_owned())]), "empty tags are not kept");
        assert_eq!(loaded.settings().app_tracks[1].apps, ["spotify", "vlc"]);
        assert_eq!(loaded.settings().left_out, ["spotify"]);
        assert!(loaded.settings().separate_audio && loaded.settings().program_tracks == PROGRAM_TRACKS);
        // The two older choices are as they were.
        loaded.set("audio.tracks", 1);
        assert!(loaded.settings().separate_audio && loaded.settings().program_tracks == 0);
        loaded.set("audio.tracks", 0);
        assert!(!loaded.settings().separate_audio && loaded.settings().program_tracks == 0);
        assert_eq!(loaded.settings().left_out, ["spotify"], "left out whatever the tracks");
        assert_eq!(loaded.hotkeys()[0], ("Ctrl + Shift + F10".to_owned(), Some((2 | 4, 0x79))));
        assert_eq!(loaded.hotkeys()[1].0, "Alt + R", "a hotkey that was not changed keeps its default");
        loaded.set("keys.off", 1);
        assert!(loaded.hotkeys().iter().all(|(_, key)| key.is_none()), "none is registered while they are turned off");
        assert_eq!(loaded.switch_keys(), None);
        loaded.set("keys.off", 0);
        // No stream key, no stream. With one: the service's own address (including Kick RTMPS), or the user's.
        assert_eq!(loaded.stream_to(), None);
        loaded.words.insert("stream.key", " live_123 ".into());
        let twitch = loaded.stream_to().unwrap();
        assert_eq!((twitch.url.as_str(), twitch.key.as_str(), twitch.height, twitch.fps, twitch.bitrate, twitch.delay), ("rtmp://live.twitch.tv/app", "live_123", Some(1080), 60, 6_000_000, Duration::ZERO));
        assert_eq!(twitch.mute_apps, ["spotify"]);
        loaded.set("stream.to", 2);
        loaded.set("stream.delay", 3);
        let kick = loaded.stream_to().unwrap();
        assert!(kick.url.starts_with("rtmps://") && kick.delay == Duration::from_secs(30));
        loaded.set("stream.to", 3);
        loaded.words.insert("stream.url", "rtmps://10.0.0.2/live".into());
        loaded.words.insert("stream.extra", "rtmps://yt.example/live2|yt_key, srt://10.0.0.3:9000?latency=150".into());
        let custom = loaded.stream_to().unwrap();
        assert_eq!(custom.url, "rtmps://10.0.0.2/live");
        assert!(custom.adaptive_bitrate);
        assert_eq!(custom.extra_destinations, vec![("rtmps://yt.example/live2".into(), "yt_key".into()), ("srt://10.0.0.3:9000?latency=150".into(), String::new())]);
        // SRT works as primary destination without a separate RTMP stream key.
        loaded.words.insert("stream.key", String::new());
        loaded.words.insert("stream.url", "srt://127.0.0.1:9000?streamid=live".into());
        assert_eq!(loaded.stream_to().unwrap().url, "srt://127.0.0.1:9000?streamid=live");
        loaded.words.insert("overlay.text", " @kaleido ".into());
        assert_eq!(loaded.settings().text_overlay, Some(("@kaleido".into(), kaleido_engine::Place::TopRight)));
    }

    #[test]
    fn alert_sounds_go_to_the_engine_with_their_volume_and_have_hotkeys_17_to_20() {
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        assert_eq!(state.sounds(), [None, None, None, None]);
        state.words.insert("sound.p2", " C:\\Sounds\\horn.mp3 ".into());
        state.set("sound.volume", 1);
        assert_eq!(state.sounds()[1], Some(kaleido_engine::Sound { file: PathBuf::from("C:\\Sounds\\horn.mp3"), volume: 0.5 }));
        // Hotkey numbers count from 1: the sounds' four come after the pictures' four, then region snip and OCR.
        let keys = state.hotkeys();
        assert_eq!(keys.len(), 22);
        assert_eq!(keys[16..20].iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["Ctrl + Alt + 5", "Ctrl + Alt + 6", "Ctrl + Alt + 7", "Ctrl + Alt + 8"]);
        assert_eq!(keys[20].0, "Alt + A");
        assert_eq!(keys[21].0, "Alt + O");
        assert!(keys.iter().all(|(_, key)| key.is_some()));
        let distinct: std::collections::HashSet<&String> = keys.iter().map(|(text, _)| text).collect();
        assert_eq!(distinct.len(), keys.len(), "no two hotkeys share their keys by default");
    }

    #[test]
    fn a_damaged_settings_file_is_ignored() {
        let file = std::env::temp_dir().join(format!("kaleido-settings-bad-{}.txt", std::process::id()));
        std::fs::write(&file, "video.rate=99\nnonsense\nunknown.key=1\nknob.system=abc\nkey.clip=0\nkey.record=Q\nvideo.quality=0").unwrap();
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(state.settings().fps, 60, "an out-of-range value must not be taken");
        assert_eq!(state.settings().quality, Quality::Low, "a good line after bad ones is still read");
        assert_eq!((state.keys["key.clip"].as_str(), state.keys["key.record"].as_str()), ("Alt + C", "Alt + R"), "a hotkey that cannot be registered is not taken");
    }

    #[test]
    fn the_old_f_key_defaults_give_way_to_alt_keys_but_a_changed_hotkey_stays() {
        let file = std::env::temp_dir().join(format!("kaleido-settings-old-keys-{}.txt", std::process::id()));
        std::fs::write(&file, "key.clip=Alt + F10\nkey.record=Alt + F9\nkey.stage1=Ctrl + Alt + 1\nkey.sound4=Ctrl + Shift + 8\nkey.shot=Ctrl + Shift + F1\n").unwrap();
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.load(&file);
        let _ = std::fs::remove_file(&file);
        let key = |k: &str| state.keys[k].clone();
        assert_eq!([key("key.clip"), key("key.record"), key("key.stage1"), key("key.sound4")], ["Alt + C", "Alt + R", "Alt + 1", "Ctrl + Alt + 8"]);
        assert_eq!(key("key.shot"), "Ctrl + Shift + F1", "one the user set is theirs");
        let fresh = State::new(PathBuf::from("C:\\Clips"));
        assert!(fresh.hotkeys().iter().all(|(text, _)| !text.contains("+ F") && !text.contains("Shift")), "no default needs an F-key, or Shift (Alt + Shift switches the keyboard language)");
    }

    /// A replay length saved as one of the nine of before 0.26 is the same
    /// length among today's steps, and today's survive a save.
    #[test]
    fn an_old_replay_length_keeps_its_length() {
        let file = std::env::temp_dir().join(format!("kaleido-settings-replay-{}.txt", std::process::id()));
        for (old, secs) in [(0, 15), (3, 120), (4, 300), (6, 1200), (8, 3600)] {
            std::fs::write(&file, format!("replay.keep={old}\n")).unwrap();
            let mut state = State::new(PathBuf::from("C:\\Clips"));
            state.load(&file);
            assert_eq!(state.replay_length(), Duration::from_secs(secs));
        }
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        assert_eq!(state.replay_length(), Duration::from_secs(120), "two minutes by default");
        state.set("replay.length", REPLAY_STOPS.iter().position(|&stop| stop == 165 + 15).unwrap());
        state.save(&file);
        let mut again = State::new(PathBuf::from("C:\\Clips"));
        again.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(again.replay_length(), Duration::from_secs(180));
        assert_eq!(REPLAY_STOPS.len(), REPLAY_WORDS.len());
        assert!(REPLAY_STOPS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn cleaning_up_deletes_the_oldest_stamped_files_and_nothing_else() {
        let folder = std::env::temp_dir().join(format!("kaleido-cleanup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Starfall")).unwrap();
        // Four gigabyte-sized files (sparse, so they take no room), oldest first, and a stranger.
        let make = |name: &str, minutes_old: u64| {
            let file = std::fs::File::create(folder.join(name)).unwrap();
            file.set_len(4 << 30).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(minutes_old * 60)).unwrap();
        };
        make("Starfall\\Starfall Clip 2026-11-10 10-00-00.mp4", 400);
        make("Kaleido 2026-11-11 10-00-00.mp4", 300);
        make("My holiday film.mp4", 200);
        make("Kaleido Clip 2026-11-13 10-00-00.mp4", 100);
        make("Kaleido Clip 2026-11-14 10-00-00.mp4", 0);

        let mut state = State::new(folder.clone());
        assert_eq!(state.clean_up(), 0, "with no limit nothing is deleted");
        state.set("out.limit", 1);
        // 20 GB against a 10 GB limit. The two oldest stamped files go (8 GB). The
        // stranger stays although it is old, and so does the file still being written.
        assert_eq!(state.clean_up(), 3);
        let left: Vec<&str> = state.items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(left, ["Clip 2026-11-14 10-00-00", "My holiday film"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_library_finds_files_by_word_kind_length_and_favorite() {
        let folder = std::env::temp_dir().join(format!("kaleido-library-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Starfall")).unwrap();
        // The screenshot was made when Kaleido was called Glassview.
        for name in ["Starfall\\Starfall Clip 2026-11-10 10-00-00.mp4", "Starfall\\Starfall 2026-11-10 11-00-00.mp4", "Glassview Screenshot 2026-11-12 09-00-00.png", "My holiday film.mp4"] {
            std::fs::write(folder.join(name), b"x").unwrap();
        }
        let mut state = State::new(folder.clone());
        state.scan();
        let titles = |state: &State| {
            let mut titles: Vec<String> = state.shown().iter().map(|&i| state.items[i].title()).collect();
            titles.sort();
            titles
        };
        assert_eq!(titles(&state), ["My holiday film", "Screenshot", "Starfall", "Starfall Clip"]);
        let named = |name: &str| Item { name: name.into(), ..state.items[0].clone() }.title();
        assert_eq!(named("2026-11-14 15-00-10"), "Recording");
        assert_eq!(named("Starfall Clip 2026-11-14 15-00-10 trim (2)"), "Starfall Clip trim (2)");

        // Words: every one must be found, in the name, the program, the day or the kind.
        state.search = "STARFALL clip".into();
        assert_eq!(titles(&state), ["Starfall Clip"]);
        state.search = "2026-11-10".into();
        assert_eq!(titles(&state), ["Starfall", "Starfall Clip"], "the stamp in a name is searched");
        state.search = "holiday screenshot".into();
        assert!(titles(&state).is_empty());

        // What a file holds is searched once it has been read.
        state.search = "hevc 1440p".into();
        assert!(titles(&state).is_empty());
        state.read_new(); // nothing asked for: the files are seconds old, perhaps still being written
        assert!(state.actions.is_empty());
        let clip = state.items.iter().find(|item| item.kind == FileKind::Clip).unwrap().clone();
        let read = Info { length: Duration::from_secs(20), size: (2560, 1440), fps: 60.0, codec: "HEVC".into(), audio_tracks: 1, audio_track_names: vec!["Everything".into()] };
        state.details.insert(clip.path.clone(), Detail { stamp: (clip.modified, clip.bytes), info: Some(read), marks: vec![4.0], thumb: None, thumb_asked: false, seen: 0.0 });
        assert_eq!(titles(&state), ["Starfall Clip"]);
        state.search = "60 fps".into();
        assert_eq!(titles(&state), ["Starfall Clip"]);

        // The user's own tags are searched too: files that share one are a collection.
        state.tags.insert(clip.path.clone(), "Ace, tournament".into());
        state.search = "tournament".into();
        assert_eq!(titles(&state), ["Starfall Clip"]);

        // The filters.
        state.search.clear();
        state.filter = 2;
        assert_eq!(titles(&state), ["My holiday film", "Starfall"], "recordings are the videos that are not clips");
        state.filter = 4;
        assert!(titles(&state).is_empty());
        state.favor(&clip.path);
        assert_eq!(titles(&state), ["Starfall Clip"]);
        (state.filter, state.length) = (0, 1);
        assert_eq!(titles(&state), ["Starfall Clip"], "only the clip is known to be under 30 seconds");
        state.length = 3;
        assert!(titles(&state).is_empty());

        // Picking: a click picks one file, Ctrl and a click adds or removes others.
        let (first, second) = (state.items[0].path.clone(), state.items[1].path.clone());
        state.pick(&first, false);
        state.pick(&second, true);
        state.pick(&clip.path, true);
        assert_eq!(state.picked_files().len(), 3);
        state.pick(&second, true);
        assert_eq!(state.picked_files().len(), 2, "Ctrl and a click on a picked file lets it go");
        state.pick(&first, true);
        assert_eq!(state.picked_files(), [clip.path.clone()], "the one that showed its details went; the other took its place");
        state.pick(&second, true);
        state.pick(&first, false);
        assert_eq!(state.picked_files(), [first.clone()], "a plain click picks one file alone");
        state.selected = None;

        // The trim view opens on a video whose length is known, all of it picked.
        state.start_trim(&state.items[0].path.clone());
        assert!(state.trim.is_none(), "a file not read yet cannot be trimmed");
        state.start_trim(&clip.path);
        let trim = state.trim.as_ref().unwrap();
        assert_eq!((trim.from, trim.to, trim.marks.as_slice()), (0.0, 20.0, [4.0].as_slice()));

        // A file that changes is read again; one that goes is forgotten.
        std::fs::write(&clip.path, b"longer now").unwrap();
        state.actions.clear();
        state.scan();
        assert!(state.details.is_empty());
        assert!(state.trim.is_none() && matches!(state.actions[..], [Action::Ask(Ask::Close)]), "the trim view closes when its file changes");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn only_what_the_display_and_gpu_can_do_is_offered() {
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.sources = vec![
            Source { name: "A 1080p display".into(), width: 1920, height: 1080, refresh: 144, target: Target::Display(0) },
            Source { name: "A small window".into(), width: 800, height: 600, refresh: 144, target: Target::Window(7) },
        ];
        // Every frame rate, up to 240 fps, whatever the display's own rate.
        assert_eq!(state.offered("video.rate").unwrap(), [0, 1, 2, 3, 4, 5, 6, 7]);
        // The display's own size and 720p; nothing as large as the display or larger.
        assert_eq!(state.offered("video.size").unwrap(), [0, 4]);
        // This PC, in the test, only has H.264.
        assert_eq!(state.offered("video.codec").unwrap(), [0]);

        // Settings saved on a faster, larger PC with HEVC fall back to what works here.
        state.set("video.rate", 7);
        state.set("video.size", 2);
        state.set("video.codec", 1);
        let settings = state.settings();
        assert_eq!((settings.fps, settings.height, settings.codec), (240, None, Codec::H264));

        // A window is offered no size as large as itself, and is not kept for the next run.
        state.target = Target::Window(7);
        assert_eq!(state.offered("video.size").unwrap(), [0]);
        assert_eq!(state.settings().source, Target::Window(7));
        let file = std::env::temp_dir().join(format!("kaleido-settings-window-{}.txt", std::process::id()));
        state.save(&file);
        let mut next = State::new(PathBuf::from("C:\\Clips"));
        next.target = Target::Display(1);
        next.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(next.target, Target::Display(1), "a window must not be read back as a display");

        // A window that is no longer among the open ones (closed, or only minimised)
        // is never swapped for the display behind it. An unplugged display is.
        state.target = Target::Window(99);
        state.settle_source();
        assert_eq!(state.target, Target::Window(99));
        state.target = Target::Display(5);
        state.settle_source();
        assert_eq!(state.target, Target::Display(0));

        // A part of a display is kept, has its own size, and is offered sizes below that.
        state.target = Target::Region(0, [100, 200, 1280, 720]);
        assert_eq!(state.picked().map(|part| (part.name, part.width, part.height, part.refresh)), Some(("Part of A 1080p display".to_owned(), 1280, 720, 144)));
        assert_eq!(state.offered("video.size").unwrap(), [0], "720p is not smaller than a part that is 720 high");
        let file = std::env::temp_dir().join(format!("kaleido-settings-part-{}.txt", std::process::id()));
        state.save(&file);
        std::fs::write(file.with_extension("bad"), "source=part:x:1,2").unwrap();
        next.load(&file);
        assert_eq!(next.target, Target::Region(0, [100, 200, 1280, 720]));
        next.load(&file.with_extension("bad"));
        assert_eq!(next.target, Target::Display(0), "a part that cannot be read falls back to the display");
        let _ = (std::fs::remove_file(&file), std::fs::remove_file(file.with_extension("bad")));
    }

    #[test]
    fn extra_sources_are_offered_what_they_can_do_and_kept() {
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.sources = vec![
            Source { name: "Display 1 · 2560×1440".into(), width: 2560, height: 1440, refresh: 165, target: Target::Display(0) },
            Source { name: "Display 2 · 1920×1080".into(), width: 1920, height: 1080, refresh: 60, target: Target::Display(1) },
            Source { name: "Discord".into(), width: 1280, height: 720, refresh: 165, target: Target::Window(7) },
        ];
        // Not the main source, nor what the other slot has.
        let names = |state: &State, slot| state.extra_choices(slot).into_iter().map(|source| source.name).collect::<Vec<_>>();
        assert_eq!(names(&state, 0), ["Display 2 · 1920×1080", "Discord"]);
        state.set_extra(0, Some(Target::Display(1)));
        state.set_extra(1, Some(Target::Window(7)));
        assert_eq!(names(&state, 1), ["Discord"]);
        // A 60 Hz display is offered no rate above 60; sizes below its own.
        let (sizes, rates) = state.extra_offered(0);
        assert_eq!((sizes, rates), (vec![0, 4], vec![0, 1, 2]));
        state.extras[0] = Some(Extra { rate: 7, size: 2, ..state.extras[0].unwrap() });
        let extra = state.settings().extra_sources;
        assert_eq!(extra.len(), 2);
        assert_eq!((extra[0].fps, extra[0].height), (60, None), "a saved 240 fps and 1440p fall back to what the display can do");
        assert_eq!((extra[1].target, extra[1].fps), (Target::Window(7), 60));

        // What the engine says of each slot follows the slots.
        state.snap.extras = vec![Default::default(), kaleido_engine::SourceState { name: "Discord".into(), ..Default::default() }];
        assert_eq!(state.extra_state(1).map(|extra| extra.name.as_str()), Some("Discord"));

        // A display is kept for the next run, a window is not.
        let file = std::env::temp_dir().join(format!("kaleido-settings-extras-{}.txt", std::process::id()));
        state.save(&file);
        let mut next = State::new(PathBuf::from("C:\\Clips"));
        next.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(next.extras, [state.extras[0], None, None, None]);

        // One that has become the main source is not recorded twice, nor a display a part of which is the main source.
        state.target = Target::Window(7);
        assert_eq!(state.settings().extra_sources.iter().map(|extra| extra.target).collect::<Vec<_>>(), [Target::Display(1)]);
        assert_eq!(state.extra_state(0).map(|extra| extra.name.as_str()), Some(""), "the first the engine reports is now slot 0's");
        state.target = Target::Region(1, [0, 0, 640, 360]);
        assert_eq!(state.settings().extra_sources.iter().map(|extra| extra.target).collect::<Vec<_>>(), [Target::Window(7)]);
        // An unplugged display leaves its slot; a closed window stays.
        state.target = Target::Display(0);
        state.sources.truncate(1);
        state.settle_source();
        assert_eq!(state.extras, [None, Some(Extra { target: Target::Window(7), size: 0, rate: 2, roles: REPLAY | RECORD }), None, None]);
    }

    #[test]
    fn the_middle_of_the_knob_range_is_unity_gain() {
        assert!((gain(knob_for(1.0)) - 1.0).abs() < 1e-4);
        assert!((decibels(knob_for(1.0))).abs() < 1e-3);
    }

    #[test]
    fn audio_devices_neural_suppress_monitor_and_app_gains_survive_save_and_load() {
        let file = std::env::temp_dir().join(format!("kaleido-audio-settings-{}.txt", std::process::id()));
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.system_device = Some("{0.0.0.00000000}.{sys-id}".into());
        state.mic_device = Some("{0.0.1.00000000}.{mic-id}".into());
        state.extra_input = Some("{0.0.1.00000000}.{aux-id}".into());
        state.set("mic.clean", 3);
        state.set("mic.monitor", 1);
        state.app_gains.insert("discord".into(), 0.65);
        state.app_gains.insert("spotify".into(), 1.0);
        state.save(&file);

        let mut loaded = State::new(PathBuf::from("C:\\Elsewhere"));
        loaded.load(&file);
        let _ = std::fs::remove_file(&file);
        let s = loaded.settings();
        assert_eq!(s.system_device.as_deref(), Some("{0.0.0.00000000}.{sys-id}"));
        assert_eq!(s.mic_device.as_deref(), Some("{0.0.1.00000000}.{mic-id}"));
        assert_eq!(s.extra_input.as_deref(), Some("{0.0.1.00000000}.{aux-id}"));
        assert!(s.voice.neural_suppress && s.voice.suppress.is_none());
        assert!(s.mic_monitor);
        assert_eq!(s.app_gains.len(), 1);
        assert_eq!(s.app_gains[0].0, "discord");
        assert!((s.app_gains[0].1 - 0.65).abs() < 1e-3);
    }

    #[test]
    fn camera_source_and_webcam_pip_survive_save_and_load() {
        let file = std::env::temp_dir().join(format!("kaleido-cam-settings-{}.txt", std::process::id()));
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.cameras = vec![kaleido_engine::CameraInfo { index: 0, name: "Cam Link 4K".into(), link: "\\\\?\\usb#cam0".into() }];
        state.sources = vec![
            Source { name: "Display 1 · 1920×1080".into(), width: 1920, height: 1080, refresh: 60, target: Target::Display(0) },
            Source { name: "Cam Link 4K".into(), width: 1920, height: 1080, refresh: 60, target: Target::Camera(0) },
        ];
        state.set_extra(0, Some(Target::Camera(0)));
        state.pip_camera = Some("\\\\?\\usb#cam0".into());
        state.set("pip.place", 0);
        state.set("pip.shape", 2);
        state.set("pip.chroma", 1);
        state.save(&file);

        let mut loaded = State::new(PathBuf::from("C:\\Elsewhere"));
        loaded.cameras = state.cameras.clone();
        loaded.sources = state.sources.clone();
        loaded.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(loaded.extras[0].map(|e| e.target), Some(Target::Camera(0)));
        let pip = loaded.settings().webcam_pip.expect("webcam pip resolved");
        assert_eq!(pip.camera, 0);
        assert_eq!(pip.place, kaleido_engine::Place::TopLeft);
        assert_eq!(pip.shape, kaleido_engine::PipShape::Circle);
        assert!(pip.chroma_key);
    }

    #[test]
    fn containers_lossless_scaling_split_and_library_formats_work() {
        let file = std::env::temp_dir().join(format!("kaleido-m42-settings-{}.txt", std::process::id()));
        let mut s = State::new(PathBuf::from("C:\\Clips"));
        s.set("video.container", 1); // MKV
        s.set("rec.container", 2); // MOV
        s.set("video.quality", 3); // Lossless
        s.set("video.rc", 1); // CQP
        s.set("video.scale", 2); // Lanczos
        s.set("rec.split", 2); // 15 min
        s.save(&file);

        let mut loaded = State::new(PathBuf::from("C:\\Elsewhere"));
        loaded.load(&file);
        let _ = std::fs::remove_file(&file);
        let cfg = loaded.settings();
        assert_eq!(cfg.container, kaleido_engine::Container::Mkv);
        assert_eq!(cfg.quality, Quality::Lossless);
        assert_eq!(cfg.rate_control, kaleido_engine::RateControl::Quality(96));
        assert_eq!(cfg.scale_filter, kaleido_engine::ScaleFilter::Lanczos);
        assert_eq!(cfg.segment_duration, Some(Duration::from_secs(900)));
        assert_eq!(cfg.record.as_ref().map(|r| r.container), Some(kaleido_engine::Container::Mov));

        let dir = std::env::temp_dir().join(format!("kaleido-m42-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["Game Clip 2026-11-20 10-00-00.mkv", "Game 2026-11-20 11-00-00.mov", "Clip 2026-11-20 12-00-00.webm", "Shot 2026-11-20 12-00-01.png"] {
            std::fs::write(dir.join(name), b"test").unwrap();
        }
        let items = scan_folder(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(items.len(), 4);
        assert!(items.iter().any(|i| i.path.extension().and_then(|e| e.to_str()) == Some("mkv") && i.kind == FileKind::Clip));
        assert!(items.iter().any(|i| i.path.extension().and_then(|e| e.to_str()) == Some("mov") && i.kind == FileKind::Recording));
        assert!(items.iter().any(|i| i.path.extension().and_then(|e| e.to_str()) == Some("webm") && i.kind == FileKind::Clip));
        assert!(items.iter().any(|i| i.path.extension().and_then(|e| e.to_str()) == Some("png") && i.kind == FileKind::Screenshot));
    }

    #[test]
    fn scenes_layers_and_transitions_roundtrip_in_settings() {
        use kaleido_engine::{LayerKind, Scene, SceneLayer, TransitionKind};
        let file = std::env::temp_dir().join(format!("kaleido-scenes-test-{}.txt", std::process::id()));
        let mut s = State::new(PathBuf::from("C:\\Clips"));
        s.set("scene.transition", 2); // Slide
        s.set("scene.duration", 2); // 600 ms
        s.scenes = vec![
            Scene::default_main(),
            Scene {
                name: "BRB".into(),
                layers: vec![
                    SceneLayer { name: "Bg".into(), visible: true, rect: [0.0, 0.0, 1.0, 1.0], opacity: 0.9, kind: LayerKind::Color([12, 14, 20, 255]) },
                    SceneLayer { name: "Title".into(), visible: true, rect: [0.2, 0.4, 0.6, 0.15], opacity: 1.0, kind: LayerKind::Text("Be Right Back".into()) },
                    SceneLayer { name: "Chat".into(), visible: true, rect: [0.7, 0.1, 0.25, 0.6], opacity: 1.0, kind: LayerKind::Web { url: "https://chat.example/box".into(), refresh_secs: 5 } },
                ],
            },
        ];
        s.active_scene = 1;
        s.save(&file);

        let mut loaded = State::new(PathBuf::from("C:\\Elsewhere"));
        loaded.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(loaded.scenes.len(), 2);
        assert_eq!(loaded.active_scene, 1);
        assert_eq!(loaded.scenes[1].name, "BRB");
        assert_eq!(loaded.scenes[1].layers.len(), 3);
        assert_eq!(loaded.scenes[1].layers[2].kind, LayerKind::Web { url: "https://chat.example/box".into(), refresh_secs: 5 });
        let cfg = loaded.settings();
        assert_eq!(cfg.transition.kind, TransitionKind::SlideLeft);
        assert_eq!(cfg.transition.duration, Duration::from_millis(600));
    }
}
