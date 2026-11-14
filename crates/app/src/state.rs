//! What the window shows and what the user has set: plain data. The window draws
//! it and queues `Action`s; `main` carries those out on the engine.
use crate::settings;
use glassview_engine::{AppTrack, Codec, MICROPHONE, Quality, SYSTEM, Settings, Snapshot, Source};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Something the user asked for that needs more than a change of settings.
pub enum Action {
    Record,
    /// Hold the recording, or go on with it.
    Pause,
    Clip,
    /// Of the whole display, or of just the window in front.
    Screenshot { window: bool },
    PickFolder,
    /// Open a file with its usual program, or a folder in Explorer.
    Open(PathBuf),
    /// Show a file in its folder.
    Reveal(PathBuf),
}

/// A recording, clip or screenshot found in the output folder.
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    pub bytes: u64,
    pub modified: SystemTime,
}

pub struct State {
    /// The engine's state, refreshed every frame.
    pub snap: Snapshot,
    pub sources: Vec<Source>,
    /// The codecs this PC has a hardware encoder for.
    pub codecs: Vec<Codec>,
    /// Every setting on the settings pages, keyed by `settings::Item::key`.
    pub values: HashMap<&'static str, usize>,
    pub source: usize,
    pub folder: PathBuf,
    /// The two gain knobs, 0 to 1: `[SYSTEM, MICROPHONE]`.
    pub knob: [f32; 2],
    /// The programs that go on the voice chat track and on the music track when
    /// tracks are separate: names without ".exe". The settings file can change them.
    pub voice: Vec<String>,
    pub music: Vec<String>,
    pub tab: usize,
    pub side: usize,
    /// How much of the replay buffer a clip leaves out: 0 keeps all of it.
    pub scrub: f32,
    /// When the countdown ends and the recording starts, if one is running.
    pub countdown: Option<f64>,
    /// The newest message, when it appeared, and whether it is bad news.
    pub toast: Option<(String, f64, bool)>,
    /// Seconds since the window opened.
    pub t: f64,
    pub items: Vec<Item>,
    pub preview: Option<eframe::egui::TextureHandle>,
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
            source: 0,
            folder,
            knob: [0.0; 2].map(|_| knob_for(1.0)),
            voice: VOICE.iter().map(|app| app.to_string()).collect(),
            music: MUSIC.iter().map(|app| app.to_string()).collect(),
            tab: 0,
            side: 0,
            scrub: 0.0,
            countdown: None,
            toast: None,
            t: 0.0,
            items: Vec::new(),
            preview: None,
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
        let source = self.sources.get(self.source);
        let fits = |test: &dyn Fn(usize, &Source) -> bool, count: usize| (0..count).filter(|&i| source.is_none_or(|source| test(i, source))).collect();
        match key {
            // Never faster than the display, though 60 is always there.
            "video.rate" => Some(fits(&|i, source| RATES[i] <= source.refresh.max(60), RATES.len())),
            // Never larger than the display.
            "video.size" => Some(fits(&|i, source| SIZES[i].is_none_or(|height| height < source.height), SIZES.len())),
            "video.codec" => Some((0..CODECS.len()).filter(|&i| self.codecs.contains(&CODECS[i])).collect()),
            _ => None,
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

    /// The length the replay buffer is set to.
    pub fn replay_length(&self) -> Duration {
        Duration::from_secs([15, 30, 60, 120, 300, 600, 1200, 1800, 3600][self.get("replay.keep")])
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

    /// What the engine should be doing, from what the user has set.
    pub fn settings(&self) -> Settings {
        Settings {
            source: self.source,
            height: SIZES[self.chosen("video.size")],
            fps: RATES[self.chosen("video.rate")],
            codec: CODECS[self.chosen("video.codec")],
            quality: [Quality::Low, Quality::Medium, Quality::High][self.get("video.quality")],
            cursor: self.get("video.cursor") == 1,
            replay: (self.get("replay.on") == 1).then(|| self.replay_length()),
            folder: self.folder.clone(),
            per_app_folders: self.get("out.games") == 1,
            jpeg_screenshots: self.get("shot.format") == 1,
            system_audio: self.get("audio.system") == 1,
            microphone: self.get("audio.mic") == 1,
            separate_audio: self.get("audio.tracks") == 1,
            app_tracks: vec![AppTrack { name: "Voice chat".into(), apps: self.voice.clone() }, AppTrack { name: "Music".into(), apps: self.music.clone() }],
            gain: [gain(self.knob[SYSTEM]), gain(self.knob[MICROPHONE])],
            audio_kilobits: [128, 160, 192][self.get("audio.rate")],
        }
    }

    /// Lists the output folder and the per-program folders in it, newest first.
    pub fn scan(&mut self) {
        let inside = |folder: &Path| std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect::<Vec<_>>();
        let here = inside(&self.folder);
        // One level down and no deeper: that is where Glassview itself puts files.
        let below = here.iter().filter(|path| path.is_dir()).flat_map(|folder| inside(folder));
        let mut items: Vec<Item> = here
            .iter()
            .cloned()
            .chain(below)
            .filter_map(|path| {
                let meta = path.metadata().ok()?;
                let known = matches!(path.extension()?.to_str()?, "mp4" | "png" | "jpg");
                let name = path.file_stem()?.to_str()?.trim_start_matches("Glassview ").to_owned();
                (known && meta.is_file()).then(|| Item { path, name, bytes: meta.len(), modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) })
            })
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.modified));
        self.items = items;
    }

    /// The storage limit, in bytes, if one is set.
    pub fn limit(&self) -> Option<u64> {
        [None, Some(10), Some(25), Some(50), Some(100), Some(250)][self.get("out.limit")].map(|gigabytes: u64| gigabytes << 30)
    }

    /// Deletes Glassview's oldest files until what is left fits the limit, and
    /// returns how many went. Only files with Glassview's time stamp in the name
    /// are ever touched, and never one written in the last minute.
    pub fn clean_up(&mut self) -> usize {
        let Some(limit) = self.limit() else { return 0 };
        self.scan();
        let mut total: u64 = self.items.iter().map(|item| item.bytes).sum();
        let mut deleted = 0;
        // `items` is newest first: go from the far end.
        for item in self.items.iter().rev() {
            if total <= limit {
                break;
            }
            let settled = item.modified.elapsed().is_ok_and(|age| age > Duration::from_secs(60));
            if settled && stamped(&item.name) && std::fs::remove_file(&item.path).is_ok() {
                total -= item.bytes;
                deleted += 1;
            }
        }
        if deleted > 0 {
            self.scan();
        }
        deleted
    }
    /// The settings as text, one `key=value` a line.
    pub fn save(&self, file: &Path) {
        let mut lines: Vec<String> = self.values.iter().map(|(key, value)| format!("{key}={value}")).collect();
        lines.sort();
        lines.push(format!("source={}", self.source));
        lines.push(format!("folder={}", self.folder.display()));
        lines.push(format!("knob.system={}", self.knob[SYSTEM]));
        lines.push(format!("knob.microphone={}", self.knob[MICROPHONE]));
        lines.push(format!("apps.voice={}", self.voice.join(",")));
        lines.push(format!("apps.music={}", self.music.join(",")));
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(file, lines.join("\n"));
    }

    /// Reads what `save` wrote. Lines it does not understand are skipped, so a
    /// file from an older or newer version does no harm.
    pub fn load(&mut self, file: &Path) {
        for line in std::fs::read_to_string(file).unwrap_or_default().lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            match key {
                "source" => self.source = value.parse().unwrap_or(0),
                "folder" if !value.is_empty() => self.folder = PathBuf::from(value),
                "knob.system" => self.knob[SYSTEM] = value.parse().unwrap_or(self.knob[SYSTEM]).clamp(0.0, 1.0),
                "knob.microphone" => self.knob[MICROPHONE] = value.parse().unwrap_or(self.knob[MICROPHONE]).clamp(0.0, 1.0),
                "apps.voice" => self.voice = programs(value),
                "apps.music" => self.music = programs(value),
                _ => {
                    // Only known settings, and only values the control can show.
                    let known = settings::items().find(|item| item.key == key);
                    if let (Some(item), Ok(value)) = (known, value.parse::<usize>()) {
                        if value < item.choices() {
                            self.values.insert(item.key, value);
                        }
                    }
                }
            }
        }
    }
}

/// What the video settings' choices stand for, in the order the window lists them.
const RATES: [u32; 8] = [24, 30, 60, 90, 120, 144, 165, 240];
const SIZES: [Option<u32>; 5] = [None, Some(2160), Some(1440), Some(1080), Some(720)];
const CODECS: [Codec; 2] = [Codec::H264, Codec::Hevc];

/// Programs whose sound is voice chat, unless the settings file says otherwise.
const VOICE: [&str; 11] = ["discord", "discordptb", "discordcanary", "teamspeak", "ts3client_win64", "mumble", "skype", "ms-teams", "zoom", "slack", "telegram"];
/// Programs whose sound is music.
const MUSIC: [&str; 9] = ["spotify", "itunes", "applemusic", "foobar2000", "musicbee", "aimp", "tidal", "deezer", "winamp"];

/// A comma-separated list of program names, tidied.
fn programs(list: &str) -> Vec<String> {
    list.split(',').map(|name| name.trim().trim_end_matches(".exe").to_lowercase()).filter(|name| !name.is_empty()).collect()
}

/// Whether a file name carries the time stamp Glassview gives its files, as in
/// "Starfall Clip 2026-11-14 20-15-02". Only such files are ever cleaned up.
pub fn stamped(name: &str) -> bool {
    let shape = "dddd-dd-dd dd-dd-dd".as_bytes();
    name.as_bytes().windows(shape.len()).any(|part| part.iter().zip(shape).all(|(have, want)| if *want == b'd' { have.is_ascii_digit() } else { have == want }))
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_save_and_a_load() {
        let file = std::env::temp_dir().join(format!("glassview-settings-test-{}.txt", std::process::id()));
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.set("video.rate", 1);
        state.set("replay.on", 0);
        state.knob = [0.25, 0.5];
        state.source = 1;
        state.music = programs("Spotify.exe, VLC ");
        state.save(&file);

        let mut loaded = State::new(PathBuf::from("C:\\Elsewhere"));
        loaded.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(loaded.settings(), state.settings());
        assert_eq!(loaded.settings().fps, 30);
        assert_eq!(loaded.settings().replay, None);
    }

    #[test]
    fn a_damaged_settings_file_is_ignored() {
        let file = std::env::temp_dir().join(format!("glassview-settings-bad-{}.txt", std::process::id()));
        std::fs::write(&file, "video.rate=99\nnonsense\nunknown.key=1\nknob.system=abc\nvideo.quality=0").unwrap();
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.load(&file);
        let _ = std::fs::remove_file(&file);
        assert_eq!(state.settings().fps, 60, "an out-of-range value must not be taken");
        assert_eq!(state.settings().quality, Quality::Low, "a good line after bad ones is still read");
    }

    #[test]
    fn cleaning_up_deletes_the_oldest_stamped_files_and_nothing_else() {
        let folder = std::env::temp_dir().join(format!("glassview-cleanup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Starfall")).unwrap();
        // Four gigabyte-sized files (sparse, so they take no room), oldest first, and a stranger.
        let make = |name: &str, minutes_old: u64| {
            let file = std::fs::File::create(folder.join(name)).unwrap();
            file.set_len(4 << 30).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(minutes_old * 60)).unwrap();
        };
        make("Starfall\\Starfall Clip 2026-11-10 10-00-00.mp4", 400);
        make("Glassview 2026-11-11 10-00-00.mp4", 300);
        make("My holiday film.mp4", 200);
        make("Glassview Clip 2026-11-13 10-00-00.mp4", 100);
        make("Glassview Clip 2026-11-14 10-00-00.mp4", 0);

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
    fn only_what_the_display_and_gpu_can_do_is_offered() {
        let mut state = State::new(PathBuf::from("C:\\Clips"));
        state.sources = vec![Source { name: "A 1080p display".into(), width: 1920, height: 1080, refresh: 144 }];
        // 24 to 144 fps, not 165 or 240.
        assert_eq!(state.offered("video.rate").unwrap(), [0, 1, 2, 3, 4, 5]);
        // The display's own size and 720p; nothing as large as the display or larger.
        assert_eq!(state.offered("video.size").unwrap(), [0, 4]);
        // This PC, in the test, only has H.264.
        assert_eq!(state.offered("video.codec").unwrap(), [0]);

        // Settings saved on a faster, larger PC with HEVC fall back to what works here.
        state.set("video.rate", 7);
        state.set("video.size", 2);
        state.set("video.codec", 1);
        let settings = state.settings();
        assert_eq!((settings.fps, settings.height, settings.codec), (144, None, Codec::H264));
    }

    #[test]
    fn the_middle_of_the_knob_range_is_unity_gain() {
        assert!((gain(knob_for(1.0)) - 1.0).abs() < 1e-4);
        assert!((decibels(knob_for(1.0))).abs() < 1e-3);
    }
}
