//! Plain data model and non-destructive timeline editing operations for Kaleido Suite.
//! Supports multiple concurrent clip projects via `SuiteProject` tabs.
use eframe::egui::TextureHandle;
use kaleido_engine::{
    Codec, RateControl,
    suite_export::{AudioClipSpec, ExportConfig, ExportFormat, TextClipSpec, TimelineSpec, VideoClipSpec},
    suite_fx::{ColorGrade, Effects, TextOverlay},
};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MediaKind {
    Video,
    Photo,
    Audio,
}

impl MediaKind {
    pub fn from_path(path: &Path) -> Self {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" => MediaKind::Photo,
            "wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "wma" => MediaKind::Audio,
            _ => MediaKind::Video,
        }
    }
}

/// A video, photo, or audio file imported into a project's Media bin.
pub struct MediaAsset {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    pub kind: MediaKind,
    /// Video/audio length in seconds, or default 5.0 s for photos.
    pub duration: f32,
    pub size: (u32, u32),
    pub fps: f32,
    pub has_audio: bool,
    pub thumb: Option<TextureHandle>,
}

/// A video or photo clip placed on the V1 timeline track.
#[derive(Clone, Debug)]
pub struct VideoClip {
    pub id: u64,
    pub asset_id: u64,
    pub path: PathBuf,
    pub name: String,
    pub is_photo: bool,
    pub timeline_start: f32,
    pub source_start: f32,
    pub duration: f32,
    pub max_source_duration: f32,
    pub audio_linked: bool,
    pub volume: f32,
    pub muted: bool,
    pub grade: ColorGrade,
    pub effects: Effects,
}

/// An independent audio clip on the A1 timeline track (imported sound or detached audio).
#[derive(Clone, Debug)]
pub struct AudioClip {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    pub timeline_start: f32,
    pub source_start: f32,
    pub duration: f32,
    pub max_source_duration: f32,
    pub volume: f32,
    pub muted: bool,
    pub fade_in: f32,
    pub fade_out: f32,
}

/// A text overlay clip on the T1 timeline track.
#[derive(Clone, Debug)]
pub struct TextClip {
    pub id: u64,
    pub timeline_start: f32,
    pub duration: f32,
    pub overlay: TextOverlay,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Selection {
    Video(u64),
    Audio(u64),
    Text(u64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum InspectorTab {
    #[default]
    Color,
    Effects,
    Text,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum BitratePreset {
    Lower,
    #[default]
    Recommended,
    Higher,
    Custom,
}

impl BitratePreset {
    pub const ALL: [&'static str; 4] = ["Lower", "Recommended", "Higher", "Custom"];

    pub fn index(self) -> usize {
        match self {
            Self::Lower => 0,
            Self::Recommended => 1,
            Self::Higher => 2,
            Self::Custom => 3,
        }
    }

    pub fn from_index(i: usize) -> Self {
        match i {
            0 => Self::Lower,
            1 => Self::Recommended,
            2 => Self::Higher,
            _ => Self::Custom,
        }
    }

    pub fn kbps_for(self, height: u32, fps: u32) -> u32 {
        let base = match height {
            0..=540 => 4_000,
            541..=800 => 8_000,
            801..=1150 => 16_000,
            1151..=1600 => 28_000,
            _ => 50_000,
        };
        let fps_scale = if fps >= 60 { 1.45 } else { 1.0 };
        let mult = match self {
            Self::Lower => 0.6,
            Self::Recommended => 1.0,
            Self::Higher => 1.7,
            Self::Custom => 1.0,
        };
        ((base as f32) * fps_scale * mult).round() as u32
    }
}

pub const RESOLUTIONS: [(&str, u32, u32); 6] = [
    ("Source", 0, 0),
    ("4K", 3840, 2160),
    ("1440p", 2560, 1440),
    ("1080p", 1920, 1080),
    ("720p", 1280, 720),
    ("480p", 854, 480),
];

pub const FRAME_RATES: [(&str, u32); 6] = [
    ("24fps", 24),
    ("25fps", 25),
    ("30fps", 30),
    ("50fps", 50),
    ("60fps", 60),
    ("120fps", 120),
];

pub const FORMATS: [(&str, ExportFormat); 4] = [
    ("mp4", ExportFormat::Mp4),
    ("mov", ExportFormat::Mov),
    ("png", ExportFormat::Png),
    ("jpg", ExportFormat::Jpg),
];

/// State of the Export modal (matches all options in the requested export panel).
pub struct ExportUiState {
    pub timeline_name: String,
    pub name: String,
    pub folder: PathBuf,
    pub include_video: bool,
    pub video_expanded: bool,
    pub resolution: usize,
    pub bitrate_preset: BitratePreset,
    pub bitrate_kbps_text: String,
    pub rate_control: RateControl,
    pub codec: usize,
    pub format: usize,
    pub fps: usize,
}

impl ExportUiState {
    pub fn new(folder: PathBuf, project_name: &str) -> Self {
        Self {
            timeline_name: project_name.to_owned(),
            name: project_name.to_owned(),
            folder,
            include_video: true,
            video_expanded: true,
            resolution: 3, // 1080p
            bitrate_preset: BitratePreset::Recommended,
            bitrate_kbps_text: "16000".to_owned(),
            rate_control: RateControl::Vbr,
            codec: 0,
            format: 0, // mp4
            fps: 2,    // 30fps
        }
    }

    pub fn format(&self) -> ExportFormat {
        if !self.include_video {
            return ExportFormat::Wav;
        }
        FORMATS.get(self.format).map_or(ExportFormat::Mp4, |(_, f)| *f)
    }

    pub fn output_path(&self) -> PathBuf {
        let stem = self.name.trim();
        let stem = if stem.is_empty() { "Untitled" } else { stem };
        self.folder.join(format!("{stem}.{}", self.format().extension()))
    }

    pub fn resolved_size(&self, source_size: (u32, u32)) -> (u32, u32) {
        let (_, w, h) = RESOLUTIONS.get(self.resolution).copied().unwrap_or(RESOLUTIONS[3]);
        if w == 0 || h == 0 {
            if source_size.0 >= 2 && source_size.1 >= 2 {
                (source_size.0 & !1, source_size.1 & !1)
            } else {
                (1920, 1080)
            }
        } else {
            (w, h)
        }
    }

    pub fn fps_value(&self) -> u32 {
        FRAME_RATES.get(self.fps).map_or(30, |(_, f)| *f)
    }

    pub fn bitrate_kbps(&self, source_size: (u32, u32)) -> u32 {
        self.bitrate_kbps_text
            .trim()
            .parse::<u32>()
            .unwrap_or_else(|_| {
                let (_, h) = self.resolved_size(source_size);
                self.bitrate_preset.kbps_for(h, self.fps_value())
            })
            .clamp(200, 300_000)
    }

    pub fn sync_preset_bitrate(&mut self, source_size: (u32, u32)) {
        if self.bitrate_preset != BitratePreset::Custom {
            let (_, h) = self.resolved_size(source_size);
            self.bitrate_kbps_text = self.bitrate_preset.kbps_for(h, self.fps_value()).to_string();
        }
    }

    pub fn to_config(&self, codecs: &[Codec], source_size: (u32, u32)) -> ExportConfig {
        let (width, height) = self.resolved_size(source_size);
        let codec = codecs.get(self.codec).copied().unwrap_or(Codec::H264);
        ExportConfig {
            output_path: self.output_path(),
            include_video: self.include_video,
            width,
            height,
            bitrate_kbps: self.bitrate_kbps(source_size),
            rate_control: self.rate_control,
            codec,
            format: self.format(),
            fps: self.fps_value(),
        }
    }
}

/// One independent Suite clip project (its own Media bin, timeline tracks, playhead, and export settings).
pub struct SuiteProject {
    pub id: u64,
    pub name: String,
    next_id: u64,
    pub media: Vec<MediaAsset>,
    pub video_clips: Vec<VideoClip>,
    pub audio_clips: Vec<AudioClip>,
    pub text_clips: Vec<TextClip>,
    pub playhead: f32,
    /// Pixels per second on the timeline.
    pub zoom: f32,
    pub selected: Option<Selection>,
    pub inspector_tab: InspectorTab,
    pub export: ExportUiState,
}

impl SuiteProject {
    pub fn new(id: u64, name: String, export_folder: PathBuf) -> Self {
        let export = ExportUiState::new(export_folder, &name);
        Self {
            id,
            name,
            next_id: 1,
            media: Vec::new(),
            video_clips: Vec::new(),
            audio_clips: Vec::new(),
            text_clips: Vec::new(),
            playhead: 0.0,
            zoom: 60.0,
            selected: None,
            inspector_tab: InspectorTab::Color,
            export,
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Adds a media file to this project's Media bin (returns its asset ID; deduplicates by path).
    pub fn add_media(&mut self, path: PathBuf, duration: Option<f32>, size: (u32, u32), fps: f32, has_audio: bool) -> u64 {
        if let Some(existing) = self.media.iter().find(|m| m.path == path) {
            return existing.id;
        }
        let id = self.alloc_id();
        let kind = MediaKind::from_path(&path);
        let name = path.file_name().map_or_else(|| "Media".to_owned(), |n| n.to_string_lossy().into_owned());
        let dur = match kind {
            MediaKind::Photo => 5.0,
            MediaKind::Video => duration.unwrap_or(10.0).max(0.5),
            MediaKind::Audio => duration.unwrap_or(5.0).max(0.25),
        };
        let audio = match kind {
            MediaKind::Audio => true,
            MediaKind::Video => has_audio,
            MediaKind::Photo => false,
        };
        let asset_size = if kind == MediaKind::Audio { (0, 0) } else { size };
        self.media.push(MediaAsset {
            id,
            path,
            name,
            kind,
            duration: dur,
            size: asset_size,
            fps: if kind == MediaKind::Audio { 0.0 } else { fps },
            has_audio: audio,
            thumb: None,
        });
        id
    }

    /// Drops a Media bin asset onto the appropriate timeline track (V1 for Video/Photo, A1 for Audio).
    pub fn add_asset_to_timeline(&mut self, asset_id: u64, at_secs: Option<f32>) -> Option<u64> {
        let (path, name, kind, duration, has_audio) = {
            let asset = self.media.iter().find(|m| m.id == asset_id)?;
            (asset.path.clone(), asset.name.clone(), asset.kind, asset.duration, asset.has_audio)
        };
        let clip_id = self.alloc_id();
        match kind {
            MediaKind::Audio => {
                let start = at_secs.unwrap_or_else(|| self.audio_end()).max(0.0);
                self.audio_clips.push(AudioClip {
                    id: clip_id,
                    path,
                    name,
                    timeline_start: start,
                    source_start: 0.0,
                    duration,
                    max_source_duration: duration,
                    volume: 1.0,
                    muted: false,
                    fade_in: 0.0,
                    fade_out: 0.0,
                });
                self.selected = Some(Selection::Audio(clip_id));
            }
            MediaKind::Video | MediaKind::Photo => {
                let is_photo = kind == MediaKind::Photo;
                let start = at_secs.unwrap_or_else(|| self.video_end()).max(0.0);
                let max_src = if is_photo { 3600.0 } else { duration };
                self.video_clips.push(VideoClip {
                    id: clip_id,
                    asset_id,
                    path,
                    name,
                    is_photo,
                    timeline_start: start,
                    source_start: 0.0,
                    duration,
                    max_source_duration: max_src,
                    audio_linked: has_audio,
                    volume: 1.0,
                    muted: false,
                    grade: ColorGrade::default(),
                    effects: Effects::default(),
                });
                self.resolve_video_overlaps(clip_id);
                self.selected = Some(Selection::Video(clip_id));
            }
        }
        Some(clip_id)
    }

    /// Moves the given video clip to the end of `video_clips` so it renders on top while dragging.
    pub fn bring_video_to_front(&mut self, id: u64) {
        if let Some(pos) = self.video_clips.iter().position(|c| c.id == id) {
            if pos + 1 < self.video_clips.len() {
                let clip = self.video_clips.remove(pos);
                self.video_clips.push(clip);
            }
        }
    }

    /// Resolves any V1 overlaps with `active_id` using standard single-track overwrite behavior:
    /// overlapped portions of other video clips are trimmed, split, or removed so clips never
    /// play underneath each other or leave stale tail duration.
    pub fn resolve_video_overlaps(&mut self, active_id: u64) {
        let Some(active) = self.video_clips.iter().find(|c| c.id == active_id).cloned() else { return };
        let a0 = active.timeline_start;
        let a1 = active.timeline_start + active.duration;
        const MIN_PIECE: f32 = 0.05;

        let mut next = Vec::with_capacity(self.video_clips.len() + 1);
        let old = std::mem::take(&mut self.video_clips);
        for mut c in old {
            if c.id == active_id {
                next.push(c);
                continue;
            }
            let o0 = c.timeline_start;
            let o1 = c.timeline_start + c.duration;
            // Disjoint (or touching at boundary).
            if o1 <= a0 + 1e-4 || o0 >= a1 - 1e-4 {
                next.push(c);
                continue;
            }
            // Completely covered by active clip -> remove.
            if a0 <= o0 + 1e-4 && a1 >= o1 - 1e-4 {
                continue;
            }
            // Active clip sits strictly inside `c` -> split `c` into left and right pieces.
            if o0 < a0 && a1 < o1 {
                let left_dur = a0 - o0;
                let right_dur = o1 - a1;
                if left_dur >= MIN_PIECE {
                    let mut left = c.clone();
                    left.duration = left_dur;
                    next.push(left);
                }
                if right_dur >= MIN_PIECE {
                    let mut right = c;
                    right.id = self.alloc_id();
                    let shift = a1 - o0;
                    right.timeline_start = a1;
                    if !right.is_photo {
                        right.source_start += shift;
                    }
                    right.duration = right_dur;
                    next.push(right);
                }
                continue;
            }
            // Active clip overlaps the right tail of `c` -> trim `c`'s right edge.
            if o0 < a0 && a0 < o1 {
                let new_dur = a0 - o0;
                if new_dur >= MIN_PIECE {
                    c.duration = new_dur;
                    next.push(c);
                }
                continue;
            }
            // Active clip overlaps the left head of `c` -> trim `c`'s left edge.
            if o0 < a1 && a1 < o1 {
                let shift = a1 - o0;
                let new_dur = o1 - a1;
                if new_dur >= MIN_PIECE {
                    c.timeline_start = a1;
                    if !c.is_photo {
                        c.source_start += shift;
                    }
                    c.duration = new_dur;
                    next.push(c);
                }
            }
        }
        self.video_clips = next;
        let total = self.duration();
        if self.playhead > total {
            self.playhead = total;
        }
    }

    /// Adds a new text overlay clip on T1 at the current playhead.
    pub fn add_text_clip(&mut self) -> u64 {
        let id = self.alloc_id();
        let start = self.playhead.max(0.0);
        self.text_clips.push(TextClip { id, timeline_start: start, duration: 4.0, overlay: TextOverlay::default() });
        self.selected = Some(Selection::Text(id));
        self.inspector_tab = InspectorTab::Text;
        id
    }

    /// Splits the currently selected clip (or the clip under the playhead) at `self.playhead`.
    pub fn split_at_playhead(&mut self) -> bool {
        let t = self.playhead;
        let min_piece = 0.2;

        // Try selected clip first, then any video clip under playhead.
        let target = self.selected.or_else(|| {
            self.video_clips
                .iter()
                .rfind(|c| t > c.timeline_start + min_piece && t < c.timeline_start + c.duration - min_piece)
                .map(|c| Selection::Video(c.id))
        });

        match target {
            Some(Selection::Video(id)) => {
                let Some(idx) = self.video_clips.iter().position(|c| c.id == id) else { return false };
                let c = &self.video_clips[idx];
                if t <= c.timeline_start + min_piece || t >= c.timeline_start + c.duration - min_piece {
                    return false;
                }
                let left_dur = t - c.timeline_start;
                let right_dur = c.duration - left_dur;
                let mut right = c.clone();
                right.id = self.alloc_id();
                right.timeline_start = t;
                if !right.is_photo {
                    right.source_start += left_dur;
                }
                right.duration = right_dur;
                self.video_clips[idx].duration = left_dur;
                self.video_clips.insert(idx + 1, right);
                true
            }
            Some(Selection::Audio(id)) => {
                let Some(idx) = self.audio_clips.iter().position(|c| c.id == id) else { return false };
                let c = &self.audio_clips[idx];
                if t <= c.timeline_start + min_piece || t >= c.timeline_start + c.duration - min_piece {
                    return false;
                }
                let left_dur = t - c.timeline_start;
                let right_dur = c.duration - left_dur;
                let mut right = c.clone();
                right.id = self.alloc_id();
                right.timeline_start = t;
                right.source_start += left_dur;
                right.duration = right_dur;
                self.audio_clips[idx].duration = left_dur;
                self.audio_clips.insert(idx + 1, right);
                true
            }
            Some(Selection::Text(id)) => {
                let Some(idx) = self.text_clips.iter().position(|c| c.id == id) else { return false };
                let c = &self.text_clips[idx];
                if t <= c.timeline_start + min_piece || t >= c.timeline_start + c.duration - min_piece {
                    return false;
                }
                let left_dur = t - c.timeline_start;
                let right_dur = c.duration - left_dur;
                let mut right = c.clone();
                right.id = self.alloc_id();
                right.timeline_start = t;
                right.duration = right_dur;
                self.text_clips[idx].duration = left_dur;
                self.text_clips.insert(idx + 1, right);
                true
            }
            None => false,
        }
    }

    /// Detaches audio from the selected video clip onto the A1 audio track.
    pub fn detach_audio(&mut self) -> bool {
        let Some(Selection::Video(id)) = self.selected else { return false };
        let Some(idx) = self.video_clips.iter().position(|c| c.id == id) else { return false };
        let clip = self.video_clips[idx].clone();
        if clip.is_photo || !clip.audio_linked {
            return false;
        }
        let audio_id = self.alloc_id();
        let audio = AudioClip {
            id: audio_id,
            path: clip.path,
            name: format!("{} (Audio)", clip.name),
            timeline_start: clip.timeline_start,
            source_start: clip.source_start,
            duration: clip.duration,
            max_source_duration: clip.max_source_duration,
            volume: clip.volume,
            muted: clip.muted,
            fade_in: clip.effects.fade_in,
            fade_out: clip.effects.fade_out,
        };
        self.video_clips[idx].audio_linked = false;
        self.audio_clips.push(audio);
        self.selected = Some(Selection::Audio(audio_id));
        true
    }

    /// Deletes the currently selected clip.
    pub fn delete_selected(&mut self) -> bool {
        let Some(sel) = self.selected.take() else { return false };
        match sel {
            Selection::Video(id) => self.video_clips.retain(|c| c.id != id),
            Selection::Audio(id) => self.audio_clips.retain(|c| c.id != id),
            Selection::Text(id) => self.text_clips.retain(|c| c.id != id),
        }
        true
    }

    pub fn video_end(&self) -> f32 {
        self.video_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max)
    }

    pub fn audio_end(&self) -> f32 {
        self.audio_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max)
    }

    pub fn duration(&self) -> f32 {
        let v = self.video_end();
        let a = self.audio_end();
        let t = self.text_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max);
        v.max(a).max(t)
    }

    pub fn source_size(&self) -> (u32, u32) {
        for c in &self.video_clips {
            if let Some(asset) = self.media.iter().find(|m| m.id == c.asset_id) {
                if asset.size.0 >= 2 && asset.size.1 >= 2 {
                    return asset.size;
                }
            }
        }
        (1920, 1080)
    }

    /// Cheap content fingerprint of all audible clip settings so live playback
    /// immediately reflects volume, mute, fade, trim, or track changes.
    pub fn audio_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.duration().to_bits().hash(&mut h);
        for v in &self.video_clips {
            if !v.is_photo && v.audio_linked && !v.muted && v.volume > 1e-4 && v.duration > 0.0 {
                1u8.hash(&mut h);
                v.path.hash(&mut h);
                v.timeline_start.to_bits().hash(&mut h);
                v.source_start.to_bits().hash(&mut h);
                v.duration.to_bits().hash(&mut h);
                v.volume.to_bits().hash(&mut h);
                v.effects.fade_in.to_bits().hash(&mut h);
                v.effects.fade_out.to_bits().hash(&mut h);
            }
        }
        for a in &self.audio_clips {
            if !a.muted && a.volume > 1e-4 && a.duration > 0.0 {
                2u8.hash(&mut h);
                a.path.hash(&mut h);
                a.timeline_start.to_bits().hash(&mut h);
                a.source_start.to_bits().hash(&mut h);
                a.duration.to_bits().hash(&mut h);
                a.volume.to_bits().hash(&mut h);
                a.fade_in.to_bits().hash(&mut h);
                a.fade_out.to_bits().hash(&mut h);
            }
        }
        h.finish()
    }

    pub fn to_timeline_spec(&self) -> TimelineSpec {
        TimelineSpec {
            video_clips: self
                .video_clips
                .iter()
                .map(|c| VideoClipSpec {
                    path: c.path.clone(),
                    is_photo: c.is_photo,
                    timeline_start: c.timeline_start,
                    source_start: c.source_start,
                    duration: c.duration,
                    audio_linked: c.audio_linked,
                    volume: c.volume,
                    muted: c.muted,
                    grade: c.grade,
                    effects: c.effects,
                })
                .collect(),
            audio_clips: self
                .audio_clips
                .iter()
                .map(|c| AudioClipSpec {
                    path: c.path.clone(),
                    timeline_start: c.timeline_start,
                    source_start: c.source_start,
                    duration: c.duration,
                    volume: c.volume,
                    muted: c.muted,
                    fade_in: c.fade_in,
                    fade_out: c.fade_out,
                })
                .collect(),
            text_clips: self
                .text_clips
                .iter()
                .map(|c| TextClipSpec { timeline_start: c.timeline_start, duration: c.duration, overlay: c.overlay.clone() })
                .collect(),
        }
    }
}

pub struct SuiteState {
    next_project_id: u64,
    default_export_folder: PathBuf,
    pub projects: Vec<SuiteProject>,
    pub active_project: usize,
    pub playing: bool,
    pub play_gen: u64,
    pub playing_audio_fp: Option<u64>,
    pub last_tick: f64,
    /// Asset ID currently being dragged from the Media bin toward the Timeline.
    pub dragging_asset: Option<u64>,
    /// In-Suite modal for browsing and adding Library items.
    pub library_picker_open: bool,
    pub library_picker_search: String,
    /// Export modal open state.
    pub export_open: bool,
    /// Active background export progress (0.0..=1.0) if running.
    pub export_progress: Option<f32>,
    /// Last export error message, shown right inside the Export modal.
    pub export_error: Option<String>,
    /// Current rendered preview frame texture + generation counter to trigger re-render.
    pub preview: Option<TextureHandle>,
    pub preview_dirty: bool,
    pub preview_exact: bool,
    pub preview_undecodable: bool,
    pub scrubbing: bool,
    pub preview_revision: u64,
}

impl SuiteState {
    pub fn new(export_folder: PathBuf) -> Self {
        let first = SuiteProject::new(1, "Project 1".to_owned(), export_folder.clone());
        Self {
            next_project_id: 2,
            default_export_folder: export_folder,
            projects: vec![first],
            active_project: 0,
            playing: false,
            play_gen: 0,
            playing_audio_fp: None,
            last_tick: 0.0,
            dragging_asset: None,
            library_picker_open: false,
            library_picker_search: String::new(),
            export_open: false,
            export_progress: None,
            export_error: None,
            preview: None,
            preview_dirty: true,
            preview_exact: true,
            preview_undecodable: false,
            scrubbing: false,
            preview_revision: 0,
        }
    }

    pub fn project(&self) -> &SuiteProject {
        &self.projects[self.active_project.min(self.projects.len().saturating_sub(1))]
    }

    pub fn project_mut(&mut self) -> &mut SuiteProject {
        let idx = self.active_project.min(self.projects.len().saturating_sub(1));
        &mut self.projects[idx]
    }

    /// Creates a new empty project tab and switches to it. Returns its index.
    pub fn new_project(&mut self) -> usize {
        let id = self.next_project_id;
        self.next_project_id += 1;
        let name = format!("Project {id}");
        let proj = SuiteProject::new(id, name, self.default_export_folder.clone());
        self.projects.push(proj);
        self.active_project = self.projects.len() - 1;
        self.playing = false;
        self.dragging_asset = None;
        self.mark_dirty();
        self.active_project
    }

    /// Switches to another open project tab.
    pub fn switch_project(&mut self, idx: usize) {
        if idx < self.projects.len() && idx != self.active_project {
            self.active_project = idx;
            self.playing = false;
            self.dragging_asset = None;
            self.mark_dirty();
        }
    }

    /// Closes a project tab if more than one project is open.
    pub fn close_project(&mut self, idx: usize) -> bool {
        if self.projects.len() <= 1 || idx >= self.projects.len() {
            return false;
        }
        self.projects.remove(idx);
        if self.active_project >= self.projects.len() {
            self.active_project = self.projects.len() - 1;
        } else if idx < self.active_project {
            self.active_project -= 1;
        }
        self.playing = false;
        self.dragging_asset = None;
        self.mark_dirty();
        true
    }

    pub fn mark_dirty(&mut self) {
        self.preview_dirty = true;
        self.preview_exact = true;
        self.preview_revision = self.preview_revision.wrapping_add(1);
    }

    pub fn mark_scrub_dirty(&mut self) {
        self.preview_dirty = true;
        self.preview_exact = false;
        self.preview_revision = self.preview_revision.wrapping_add(1);
    }

    pub fn add_media(&mut self, path: PathBuf, duration: Option<f32>, size: (u32, u32), fps: f32, has_audio: bool) -> u64 {
        self.project_mut().add_media(path, duration, size, fps, has_audio)
    }

    pub fn add_asset_to_timeline(&mut self, asset_id: u64, at_secs: Option<f32>) -> Option<u64> {
        let id = self.project_mut().add_asset_to_timeline(asset_id, at_secs)?;
        self.mark_dirty();
        Some(id)
    }

    pub fn add_text_clip(&mut self) -> u64 {
        let id = self.project_mut().add_text_clip();
        self.mark_dirty();
        id
    }

    pub fn split_at_playhead(&mut self) -> bool {
        if self.project_mut().split_at_playhead() {
            self.mark_dirty();
            true
        } else {
            false
        }
    }

    pub fn detach_audio(&mut self) -> bool {
        if self.project_mut().detach_audio() {
            self.mark_dirty();
            true
        } else {
            false
        }
    }

    pub fn delete_selected(&mut self) -> bool {
        if self.project_mut().delete_selected() {
            self.mark_dirty();
            true
        } else {
            false
        }
    }

    pub fn video_end(&self) -> f32 {
        self.project().video_end()
    }

    pub fn audio_end(&self) -> f32 {
        self.project().audio_end()
    }

    pub fn duration(&self) -> f32 {
        self.project().duration()
    }

    pub fn source_size(&self) -> (u32, u32) {
        self.project().source_size()
    }

    pub fn to_timeline_spec(&self) -> TimelineSpec {
        self.project().to_timeline_spec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_detach_audio_work_cleanly() {
        let mut s = SuiteState::new(PathBuf::from("C:/Downloads"));
        let a = s.add_media(PathBuf::from("clip.mp4"), Some(10.0), (1920, 1080), 60.0, true);
        let c = s.add_asset_to_timeline(a, Some(0.0)).unwrap();
        assert_eq!(s.duration(), 10.0);

        s.project_mut().playhead = 4.0;
        s.project_mut().selected = Some(Selection::Video(c));
        assert!(s.split_at_playhead());
        assert_eq!(s.project().video_clips.len(), 2);
        assert!((s.project().video_clips[0].duration - 4.0).abs() < 1e-4);
        assert!((s.project().video_clips[1].timeline_start - 4.0).abs() < 1e-4);
        assert!((s.project().video_clips[1].source_start - 4.0).abs() < 1e-4);
        assert!((s.project().video_clips[1].duration - 6.0).abs() < 1e-4);

        let first_id = s.project().video_clips[0].id;
        s.project_mut().selected = Some(Selection::Video(first_id));
        assert!(s.detach_audio());
        assert!(!s.project().video_clips[0].audio_linked);
        assert_eq!(s.project().audio_clips.len(), 1);
        assert!((s.project().audio_clips[0].duration - 4.0).abs() < 1e-4);

        assert!(s.delete_selected());
        assert!(s.project().audio_clips.is_empty());
    }

    #[test]
    fn direct_audio_import_places_on_audio_track() {
        let mut s = SuiteState::new(PathBuf::from("C:/Downloads"));
        let a = s.add_media(PathBuf::from("boom.mp3"), Some(3.5), (0, 0), 0.0, true);
        assert_eq!(s.project().media[0].kind, MediaKind::Audio);
        let clip_id = s.add_asset_to_timeline(a, Some(1.0)).unwrap();
        assert!(s.project().video_clips.is_empty());
        assert_eq!(s.project().audio_clips.len(), 1);
        assert_eq!(s.project().audio_clips[0].id, clip_id);
        assert!((s.project().audio_clips[0].timeline_start - 1.0).abs() < 1e-4);
        assert!((s.project().audio_clips[0].duration - 3.5).abs() < 1e-4);
        assert_eq!(s.project().selected, Some(Selection::Audio(clip_id)));
    }

    #[test]
    fn overlapping_cut_clips_overwrite_underneath() {
        let mut s = SuiteState::new(PathBuf::from("C:/Downloads"));
        let a = s.add_media(PathBuf::from("clip.mp4"), Some(10.0), (1920, 1080), 60.0, true);
        let c = s.add_asset_to_timeline(a, Some(0.0)).unwrap();
        s.project_mut().playhead = 5.0;
        s.project_mut().selected = Some(Selection::Video(c));
        assert!(s.split_at_playhead());

        // Move right half [5..10] backwards onto [2..7], overlapping left half [0..5].
        let right_id = s.project().video_clips[1].id;
        s.project_mut().video_clips[1].timeline_start = 2.0;
        s.project_mut().resolve_video_overlaps(right_id);

        let clips = &s.project().video_clips;
        assert_eq!(clips.len(), 2);
        // Left half should be trimmed to [0..2] (source 0..2).
        assert!((clips[0].timeline_start - 0.0).abs() < 1e-4);
        assert!((clips[0].duration - 2.0).abs() < 1e-4);
        // Right half stays at [2..7] (source 5..10).
        assert!((clips[1].timeline_start - 2.0).abs() < 1e-4);
        assert!((clips[1].source_start - 5.0).abs() < 1e-4);
        assert!((clips[1].duration - 5.0).abs() < 1e-4);
        // Total duration shrank cleanly to 7.0 (no black tail).
        assert!((s.duration() - 7.0).abs() < 1e-4);
    }

    #[test]
    fn multiple_projects_keep_independent_timelines() {
        let mut s = SuiteState::new(PathBuf::from("C:/Downloads"));
        let a1 = s.add_media(PathBuf::from("one.mp4"), Some(8.0), (1920, 1080), 60.0, true);
        s.add_asset_to_timeline(a1, Some(0.0));
        assert_eq!(s.duration(), 8.0);

        let p2 = s.new_project();
        assert_eq!(p2, 1);
        assert_eq!(s.projects.len(), 2);
        assert_eq!(s.duration(), 0.0);
        let a2 = s.add_media(PathBuf::from("two.mp4"), Some(4.0), (1280, 720), 30.0, true);
        s.add_asset_to_timeline(a2, Some(0.0));
        assert_eq!(s.duration(), 4.0);

        s.switch_project(0);
        assert_eq!(s.duration(), 8.0);

        assert!(s.close_project(1));
        assert_eq!(s.projects.len(), 1);
        assert!(!s.close_project(0));
    }

    #[test]
    fn audio_fingerprint_tracks_volume_and_mute() {
        let mut s = SuiteState::new(PathBuf::from("C:/Downloads"));
        let a = s.add_media(PathBuf::from("clip.mp4"), Some(8.0), (1920, 1080), 60.0, true);
        s.add_asset_to_timeline(a, Some(0.0));
        let fp_default = s.project().audio_fingerprint();
        s.project_mut().video_clips[0].volume = 0.5;
        let fp_half = s.project().audio_fingerprint();
        assert_ne!(fp_default, fp_half);
        s.project_mut().video_clips[0].muted = true;
        let fp_muted = s.project().audio_fingerprint();
        assert_ne!(fp_half, fp_muted);
        assert_ne!(fp_default, fp_muted);
    }
}
