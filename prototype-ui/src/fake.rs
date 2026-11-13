//! Stand-in for the engine. What the variants read here is a first draft of
//! `engine::Snapshot`; the methods are a first draft of `engine::Command`.
use crate::{kit::mmss, settings};
use std::collections::HashMap;

pub const SOURCES: [&str; 3] = ["Display 1 · 2560×1440", "Game · Starfall", "Capture card · USB Video"];

pub struct Clip {
    pub title: String,
    pub secs: u32,
    pub when: String,
    pub mb: u32,
    pub seed: u32,
}

pub struct Fake {
    /// Seconds since start; drives the clocks and the wobble in the numbers.
    pub t: f64,
    pub source: usize,
    pub recording_since: Option<f64>,
    /// How much of the replay buffer a clip leaves out: 0 keeps all of it.
    pub scrub: f32,
    pub clips: Vec<Clip>,
    pub selected: usize,
    pub trim: [f32; 2],
    pub toast: Option<(String, f64)>,
    /// Every setting, keyed by `settings::Item::key`.
    pub values: HashMap<&'static str, usize>,
    pub tab: usize,
    pub side: usize,
    pub filter: usize,
    /// Microphone and system gain, 0 to 1 across the knob.
    pub gain: [f32; 2],
}

impl Fake {
    pub fn new() -> Self {
        let clips = [
            ("Starfall", 30, "2 min ago", 84),
            ("Starfall", 120, "18 min ago", 512),
            ("Ironvale", 45, "Today 19:02", 131),
            ("Desktop", 300, "Today 14:40", 610),
            ("Ironvale", 60, "Yesterday", 176),
            ("Starfall", 15, "Yesterday", 41),
            ("Northwind Rally", 90, "Monday", 262),
            ("Desktop", 20, "Monday", 38),
            ("Ironvale", 120, "Sunday", 498),
        ];
        Self {
            t: 0.0,
            source: 0,
            recording_since: None,
            scrub: 0.0,
            clips: (1..).zip(clips).map(|(seed, (title, secs, when, mb))| Clip { title: title.into(), secs, when: when.into(), mb, seed }).collect(),
            selected: 0,
            trim: [0.15, 0.8],
            toast: None,
            values: settings::items().map(|i| (i.key, i.default)).collect(),
            tab: 1,
            side: 0,
            filter: 0,
            gain: [0.75, 0.83],
        }
    }

    /// Encoded frame rate over the last minute, oldest first: steady, with the odd dip.
    pub fn fps_history(&self) -> Vec<f32> {
        let at = |x: f32| 60.0 - 2.5 * (x * 0.05 + 0.9).sin().max(0.0) * (0.5 + 0.5 * (x * 1.9).sin()) * (0.6 + 0.4 * (x * 0.7).sin());
        (0..120).map(|i| at(self.t as f32 - (119 - i) as f32 * 0.5)).collect()
    }

    pub fn get(&self, key: &str) -> usize {
        self.values[key]
    }
    pub fn set(&mut self, key: &'static str, value: usize) {
        self.values.insert(key, value);
    }
    pub fn replay_on(&self) -> bool {
        self.get("replay.on") == 1
    }
    pub fn buffer_secs(&self) -> u32 {
        [30, 60, 120, 300][self.get("replay.length")]
    }
    /// Length of the clip that "save clip" would write right now.
    pub fn clip_secs(&self) -> u32 {
        (((1.0 - self.scrub) * self.buffer_secs() as f32).round() as u32).max(1)
    }
    pub fn rec_secs(&self) -> Option<u32> {
        self.recording_since.map(|t0| (self.t - t0) as u32)
    }

    pub fn save_clip(&mut self) {
        if !self.replay_on() {
            return self.say("Instant replay is off");
        }
        let secs = self.clip_secs();
        let seed = self.clips.len() as u32 + 1;
        self.clips.insert(0, Clip { title: "Starfall".into(), secs, when: "Just now".into(), mb: secs * 3, seed });
        self.selected = 0;
        self.say(format!("Clip saved · {}", mmss(secs)));
    }
    pub fn toggle_record(&mut self) {
        match self.recording_since.take() {
            Some(t0) => self.say(format!("Recording saved · {}", mmss((self.t - t0) as u32))),
            None => self.recording_since = Some(self.t),
        }
    }
    pub fn screenshot(&mut self) {
        self.say("Screenshot saved");
    }
    fn say(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), self.t));
    }
}
