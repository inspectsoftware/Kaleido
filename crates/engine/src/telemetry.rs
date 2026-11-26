//! Optional cursor & mouse-click telemetry sidecar (`.cursor.json`) saved beside
//! recordings and clips so automated zoom / tutorial editors know where the cursor
//! moved and clicked without guessing from pixels.
use crate::replay::SECOND;
use std::{collections::VecDeque, path::Path};
use windows::Win32::{
    Foundation::POINT,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON},
        WindowsAndMessaging::GetCursorPos,
    },
};

/// One normalized cursor sample on the engine's stream clock (100 ns units).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub pts: i64,
    pub x: f32,
    pub y: f32,
    /// Bitmask: 1 = left, 2 = right, 4 = middle.
    pub buttons: u8,
}

/// Captures deduplicated cursor positions and button states for both a sliding
/// replay window and an active recording.
#[derive(Default)]
pub struct Telemetry {
    ring: VecDeque<Sample>,
    recording: Vec<Sample>,
    last: Option<(f32, f32, u8)>,
}

impl Telemetry {
    /// Polls the Windows cursor relative to `origin` and `size` (or capture `part`)
    /// and pushes a sample if the pointer moved or a button changed.
    pub fn poll(&mut self, pts: i64, origin: (i32, i32), size: (u32, u32), part: Option<[u32; 4]>, keep_replay: bool, recording: bool) {
        if !keep_replay && !recording {
            self.ring.clear();
            self.recording.clear();
            self.last = None;
            return;
        }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        let (ox, oy, w, h) = match part {
            Some([l, t, pw, ph]) => (origin.0 + l as i32, origin.1 + t as i32, pw.max(1) as f32, ph.max(1) as f32),
            None => (origin.0, origin.1, size.0.max(1) as f32, size.1.max(1) as f32),
        };
        let x = ((pt.x - ox) as f32 / w).clamp(0.0, 1.0);
        let y = ((pt.y - oy) as f32 / h).clamp(0.0, 1.0);
        let buttons = unsafe {
            (u8::from(GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0))
                | (u8::from(GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0) << 1)
                | (u8::from(GetAsyncKeyState(VK_MBUTTON.0 as i32) < 0) << 2)
        };
        self.push(Sample { pts, x, y, buttons }, keep_replay, recording);
    }

    pub fn push(&mut self, sample: Sample, keep_replay: bool, recording: bool) {
        let same = self.last.is_some_and(|(lx, ly, lb)| lb == sample.buttons && (lx - sample.x).abs() < 0.001 && (ly - sample.y).abs() < 0.001);
        if same {
            return;
        }
        self.last = Some((sample.x, sample.y, sample.buttons));
        if keep_replay {
            self.ring.push_back(sample);
            let cutoff = sample.pts - 3600 * SECOND;
            while self.ring.front().is_some_and(|s| s.pts < cutoff) {
                self.ring.pop_front();
            }
        }
        if recording {
            self.recording.push(sample);
        }
    }

    pub fn start_recording(&mut self) {
        self.recording.clear();
        self.last = None;
    }

    /// Takes the samples collected during the finished recording, relative to `start_pts`.
    pub fn finish_recording(&mut self, start_pts: i64) -> Vec<Sample> {
        let out = slice_from(self.recording.iter().copied(), start_pts);
        self.recording.clear();
        out
    }

    /// Snapshots replay-buffer telemetry from stream time `from_pts` onward.
    pub fn slice_replay(&self, from_pts: i64) -> Vec<Sample> {
        slice_from(self.ring.iter().copied(), from_pts)
    }
}

fn slice_from(iter: impl Iterator<Item = Sample>, start_pts: i64) -> Vec<Sample> {
    iter.filter(|s| s.pts >= start_pts)
        .map(|s| Sample { pts: s.pts - start_pts, ..s })
        .collect()
}

/// Formats cursor telemetry as compact JSON: `{"width":W,"height":H,"samples":[[t_ms,x,y,buttons],...]}`.
pub fn format_json(size: (u32, u32), samples: &[Sample]) -> String {
    let mut out = format!("{{\"width\":{},\"height\":{},\"samples\":[", size.0, size.1);
    for (i, s) in samples.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let t_ms = (s.pts.max(0) / 10_000) as u64;
        out.push_str(&format!("[{t_ms},{:.4},{:.4},{}]", s.x, s.y, s.buttons));
    }
    out.push_str("]}\n");
    out
}

/// Writes `<video>.cursor.json` beside `video_path` when `samples` is non-empty.
pub fn write_sidecar(video_path: &Path, size: (u32, u32), samples: &[Sample]) -> std::io::Result<()> {
    if samples.is_empty() {
        return Ok(());
    }
    let mut name = video_path.file_name().unwrap_or_default().to_owned();
    name.push(".cursor.json");
    std::fs::write(video_path.with_file_name(name), format_json(size, samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_deduplicates_slices_and_formats_json() {
        let mut tel = Telemetry::default();
        tel.start_recording();
        tel.push(Sample { pts: 10 * SECOND, x: 0.25, y: 0.5, buttons: 0 }, true, true);
        // Stationary duplicate is skipped.
        tel.push(Sample { pts: 11 * SECOND, x: 0.2501, y: 0.5002, buttons: 0 }, true, true);
        // Click at same spot is kept.
        tel.push(Sample { pts: 12 * SECOND, x: 0.25, y: 0.5, buttons: 1 }, true, true);
        // Movement is kept.
        tel.push(Sample { pts: 15 * SECOND, x: 0.75, y: 0.25, buttons: 0 }, true, true);

        let clip = tel.slice_replay(11 * SECOND);
        assert_eq!(clip.len(), 2);
        assert_eq!(clip[0].pts, SECOND);
        assert_eq!(clip[0].buttons, 1);

        let rec = tel.finish_recording(10 * SECOND);
        assert_eq!(rec.len(), 3);
        let json = format_json((1920, 1080), &rec);
        assert!(json.starts_with("{\"width\":1920,\"height\":1080,\"samples\":["));
        assert!(json.contains("[0,0.2500,0.5000,0],[2000,0.2500,0.5000,1],[5000,0.7500,0.2500,0]"));
    }
}
