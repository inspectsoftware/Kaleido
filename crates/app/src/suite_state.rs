//! Plain data model and non-destructive timeline editing operations for Kaleido Suite.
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
}

impl MediaKind {
    pub fn from_path(path: &Path) -> Self {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" => MediaKind::Photo,
            _ => MediaKind::Video,
        }
    }
}

/// A video or photo imported into Suite's Media bin.
pub struct MediaAsset {
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    pub kind: MediaKind,
    /// Video length in seconds, or default 5.0 s for photos.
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

/// An independent audio clip on the A1 timeline track (created by Detach Audio).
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
    pub fn new(folder: PathBuf) -> Self {
        Self {
            timeline_name: "Timeline 01".to_owned(),
            name: "Timeline 01".to_owned(),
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
        self.bitrate_kbps_text.trim().parse::<u32>().unwrap_or_else(|_| {
            let (_, h) = self.resolved_size(source_size);
            self.bitrate_preset.kbps_for(h, self.fps_value())
        }).clamp(200, 300_000)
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

pub struct SuiteState {
    next_id: u64,
    pub media: Vec<MediaAsset>,
    pub video_clips: Vec<VideoClip>,
    pub audio_clips: Vec<AudioClip>,
    pub text_clips: Vec<TextClip>,
    pub playhead: f32,
    pub playing: bool,
    pub last_tick: f64,
    /// Pixels per second on the timeline.
    pub zoom: f32,
    pub selected: Option<Selection>,
    pub inspector_tab: InspectorTab,
    /// Asset ID currently being dragged from the Media bin toward the Timeline.
    pub dragging_asset: Option<u64>,
    /// In-Suite modal for browsing and adding Library items.
    pub library_picker_open: bool,
    pub library_picker_search: String,
    /// Export modal open state and settings.
    pub export_open: bool,
    pub export: ExportUiState,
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
        Self {
            next_id: 1,
            media: Vec::new(),
            video_clips: Vec::new(),
            audio_clips: Vec::new(),
            text_clips: Vec::new(),
            playhead: 0.0,
            playing: false,
            last_tick: 0.0,
            zoom: 60.0,
            selected: None,
            inspector_tab: InspectorTab::Color,
            dragging_asset: None,
            library_picker_open: false,
            library_picker_search: String::new(),
            export_open: false,
            export: ExportUiState::new(export_folder),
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

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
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

    /// Adds a media file to the Suite Media bin (returns its asset ID; deduplicates by path).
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
        };
        self.media.push(MediaAsset { id, path, name, kind, duration: dur, size, fps, has_audio: kind == MediaKind::Video && has_audio, thumb: None });
        id
    }

    /// Drops a Media bin asset onto the V1 timeline at `at_secs` (or appends after the last clip if `None`).
    pub fn add_asset_to_timeline(&mut self, asset_id: u64, at_secs: Option<f32>) -> Option<u64> {
        let (path, name, is_photo, duration, has_audio) = {
            let asset = self.media.iter().find(|m| m.id == asset_id)?;
            (asset.path.clone(), asset.name.clone(), asset.kind == MediaKind::Photo, asset.duration, asset.has_audio)
        };
        let start = at_secs.unwrap_or_else(|| self.video_end()).max(0.0);
        let max_src = if is_photo { 3600.0 } else { duration };
        let clip_id = self.alloc_id();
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
        self.selected = Some(Selection::Video(clip_id));
        self.mark_dirty();
        Some(clip_id)
    }

    /// Adds a new text overlay clip on T1 at the current playhead.
    pub fn add_text_clip(&mut self) -> u64 {
        let id = self.alloc_id();
        let start = self.playhead.max(0.0);
        self.text_clips.push(TextClip { id, timeline_start: start, duration: 4.0, overlay: TextOverlay::default() });
        self.selected = Some(Selection::Text(id));
        self.inspector_tab = InspectorTab::Text;
        self.mark_dirty();
        id
    }

    /// Splits the currently selected clip (or the clip under the playhead) at `self.playhead`.
    pub fn split_at_playhead(&mut self) -> bool {
        let t = self.playhead;
        let min_piece = 0.2;

        // Try selected clip first, then any video clip under playhead.
        let target = self.selected.or_else(|| {
            self.video_clips.iter().find(|c| t > c.timeline_start + min_piece && t < c.timeline_start + c.duration - min_piece).map(|c| Selection::Video(c.id))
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
                self.mark_dirty();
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
                self.mark_dirty();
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
                self.mark_dirty();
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
        self.mark_dirty();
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
        self.mark_dirty();
        true
    }

    pub fn video_end(&self) -> f32 {
        self.video_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max)
    }

    pub fn duration(&self) -> f32 {
        let v = self.video_end();
        let a = self.audio_clips.iter().map(|c| c.timeline_start + c.duration).fold(0.0f32, f32::max);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_detach_audio_work_cleanly() {
        let mut s = SuiteState::new(PathBuf::from("C:/Downloads"));
        let a = s.add_media(PathBuf::from("clip.mp4"), Some(10.0), (1920, 1080), 60.0, true);
        let c = s.add_asset_to_timeline(a, Some(0.0)).unwrap();
        assert_eq!(s.duration(), 10.0);

        s.playhead = 4.0;
        s.selected = Some(Selection::Video(c));
        assert!(s.split_at_playhead());
        assert_eq!(s.video_clips.len(), 2);
        assert!((s.video_clips[0].duration - 4.0).abs() < 1e-4);
        assert!((s.video_clips[1].timeline_start - 4.0).abs() < 1e-4);
        assert!((s.video_clips[1].source_start - 4.0).abs() < 1e-4);
        assert!((s.video_clips[1].duration - 6.0).abs() < 1e-4);

        s.selected = Some(Selection::Video(s.video_clips[0].id));
        assert!(s.detach_audio());
        assert!(!s.video_clips[0].audio_linked);
        assert_eq!(s.audio_clips.len(), 1);
        assert!((s.audio_clips[0].duration - 4.0).abs() < 1e-4);

        assert!(s.delete_selected());
        assert!(s.audio_clips.is_empty());
    }
}
