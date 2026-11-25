//! Target-size GPU re-encoding ("Shrink for Discord"): fits any clip or trim
//! selection cleanly under a 10 MB, 25 MB or 50 MB upload cap using the GPU encoder.
use crate::{
    audio::RATE,
    encode::{Codec, RateControl},
    fmp4::Container,
    offline::OfflineVideo,
    playback::mf_audio_index,
    probe::{is_fragmented_file, probe},
    reader::Viewer,
    sound::decode_full,
};
use std::{path::Path, time::Duration};

/// Computed resolution, frame rate and bitrates to fit a video under a byte budget.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ShrinkPlan {
    pub size: (u32, u32),
    pub fps: u32,
    pub video_kbps: u32,
    pub audio_kbps: u32,
}

/// Computes an H.264 + AAC encoding plan that stays safely under `target_bytes`
/// while preserving aspect ratio and visual sharpness.
pub fn shrink_plan(duration: Duration, target_bytes: u64, src_size: (u32, u32), src_fps: f32) -> ShrinkPlan {
    let secs = duration.as_secs_f64().max(0.5);
    // Reserve 6 % for MP4 framing, index boxes and CBR overshoot margin.
    let total_kbps = ((target_bytes as f64 * 8.0 * 0.94) / secs / 1000.0).max(264.0) as u32;
    let audio_kbps = if total_kbps >= 900 { 128 } else { 96 };
    let video_kbps = total_kbps.saturating_sub(audio_kbps).clamp(200, 25_000);

    let (max_h, max_fps) = if video_kbps >= 3500 {
        (1080u32, 60u32)
    } else if video_kbps >= 2200 {
        (720, 60)
    } else if video_kbps >= 650 {
        (720, 30)
    } else if video_kbps >= 350 {
        (480, 30)
    } else {
        (480, 24)
    };
    let fps = (src_fps.round() as u32).clamp(24, 60).min(max_fps);
    let (sw, sh) = (src_size.0.max(2), src_size.1.max(2));
    let scale = (max_h as f64 / sh as f64).min(1.0);
    let w = (((sw as f64 * scale) as u32) & !1).max(160);
    let h = (((sh as f64 * scale) as u32) & !1).max(90);
    ShrinkPlan { size: (w, h), fps, video_kbps, audio_kbps }
}

/// Re-encodes `[from..to]` of `source` into `into` (MP4 H.264 CBR + AAC) sized to
/// fit under `target_bytes` (e.g. 10 MB, 25 MB, 50 MB for Discord).
pub fn shrink_video(source: &Path, from: Duration, to: Duration, target_bytes: u64, into: &Path) -> Result<(), String> {
    let info = probe(source).ok_or_else(|| "Could not read video information.".to_owned())?;
    let end = if to > from { to } else { info.length };
    let dur = end.saturating_sub(from);
    if dur < Duration::from_millis(200) {
        return Err("Selection is too short to shrink.".to_owned());
    }
    let plan = shrink_plan(dur, target_bytes, info.size, if info.fps > 1.0 { info.fps } else { 60.0 });
    let mut viewer = Viewer::open_within(source, plan.size).ok_or_else(|| "Windows cannot decode this video on this PC (HEVC/AV1 requires the Windows video extension).".to_owned())?;
    let (vw, vh) = viewer.size();
    let size = (vw as u32, vh as u32);

    let sound = if info.audio_tracks > 0 {
        let idx = mf_audio_index(0, info.audio_tracks as usize, is_fragmented_file(source));
        let all = decode_full(source, idx).unwrap_or_default();
        let start_sample = (from.as_secs_f64() * RATE as f64) as usize;
        let end_sample = (end.as_secs_f64() * RATE as f64) as usize;
        if start_sample < all.len() {
            all[start_sample..end_sample.min(all.len())].to_vec()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    let mut out = OfflineVideo::create_with_audio_kbps(into, Container::Mp4, Codec::H264, size, plan.fps, plan.video_kbps, RateControl::Cbr, &sound, plan.audio_kbps)?;
    let frames = (dur.as_secs_f64() * plan.fps as f64).ceil().max(1.0) as u64;
    let mut last_rgba = vec![0u8; vw * vh * 4];
    for i in 0..frames {
        let at = from + Duration::from_secs_f64(i as f64 / plan.fps as f64);
        if let Some((_, _, rgba)) = viewer.frame(at) {
            if rgba.len() == last_rgba.len() {
                last_rgba = rgba;
            }
        }
        out.push(&last_rgba)?;
    }
    out.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrink_plans_fit_under_discord_targets_with_even_dimensions() {
        for mb in [10u64, 25, 50] {
            let target = mb << 20;
            for secs in [15u64, 60, 180] {
                let p = shrink_plan(Duration::from_secs(secs), target, (2560, 1440), 60.0);
                assert_eq!(p.size.0 % 2, 0);
                assert_eq!(p.size.1 % 2, 0);
                assert!(p.size.0 <= 1920 && p.size.1 <= 1080);
                let est_bytes = (p.video_kbps as u64 + p.audio_kbps as u64) * 1000 / 8 * secs;
                assert!(est_bytes < target, "{mb} MB / {secs} s plan estimated {est_bytes} >= {target}");
            }
        }
        // Short 15s clip for 10 MB keeps crisp 1080p60 (~5 Mb/s).
        let short = shrink_plan(Duration::from_secs(15), 10 << 20, (1920, 1080), 60.0);
        assert_eq!(short.size, (1920, 1080));
        assert_eq!(short.fps, 60);
        // Long 3-min clip for 10 MB scales down cleanly to 480p30.
        let long = shrink_plan(Duration::from_secs(180), 10 << 20, (1920, 1080), 60.0);
        assert!(long.size.1 <= 480 && long.fps <= 30);
    }
}
