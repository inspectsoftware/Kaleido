//! WebM export: re-encodes a saved video selection into a standards-compliant
//! WebM (`DocType = "webm"`) container using the GPU hardware AV1 encoder and
//! our pure-Rust EBML/Matroska muxer (`mkv::Mkv::create_webm`).
use crate::{
    convert::Converter,
    encode::{Codec, RateControl},
    mkv::Mkv,
    offline::{create_encoder_on_any_gpu, create_texture},
    probe::probe,
    reader::{Viewer, media_foundation},
    replay::SECOND,
};
use std::{path::Path, time::Duration};
use windows::Win32::Graphics::{
    Direct3D11::D3D11_BIND_RENDER_TARGET,
    Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12},
};

/// Exports `[from..to]` of `source` to `into` as an AV1 WebM video (up to 720p,
/// 30 or 60 fps). Requires a hardware AV1 encoder on this PC.
pub fn webm(source: &Path, from: Duration, to: Duration, into: &Path) -> Result<(), String> {
    let info = probe(source).ok_or_else(|| "Could not read video information.".to_owned())?;
    let end = if to > from { to } else { info.length };
    let dur = end.saturating_sub(from);
    if dur < Duration::from_millis(200) {
        return Err("Selection is too short to export as WebM.".to_owned());
    }
    let mut viewer = Viewer::open_within(source, (1280, 720))
        .ok_or_else(|| "Windows cannot decode this video on this PC (HEVC/AV1 requires the Windows video extension).".to_owned())?;
    let (vw, vh) = viewer.size();
    let (w, h) = (((vw as u32) & !1).max(160), ((vh as u32) & !1).max(90));
    let src_fps = if info.fps > 1.0 { info.fps.round() as u32 } else { 30 };
    let fps = if dur <= Duration::from_secs(30) { src_fps.clamp(24, 60) } else { src_fps.clamp(24, 30) };
    let bitrate_bps = if fps >= 50 { 4_500_000 } else { 2_800_000 };

    media_foundation();
    let (device, context, mut encoder) = create_encoder_on_any_gpu(Codec::Av1, (w, h), fps, bitrate_bps, RateControl::Vbr)
        .map_err(|_| "WebM export requires a hardware AV1 encoder on this PC (RTX 40+, RX 7000+, or Intel Arc).".to_owned())?;

    let bgra = create_texture(&device, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET.0 as u32)
        .map_err(|e| format!("Texture creation failed: {}", e.message()))?;
    let converter = Converter::new(&device, &context, &bgra, (w, h), None, (w, h), fps, true)
        .map_err(|e| format!("Converter init failed: {}", e.message()))?;
    let mut ring = Vec::with_capacity(4);
    for _ in 0..4 {
        let tex = create_texture(&device, w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET.0 as u32)
            .map_err(|e| format!("NV12 texture creation failed: {}", e.message()))?;
        let view = converter.target(&tex).map_err(|e| format!("Converter target failed: {}", e.message()))?;
        ring.push((tex, view));
    }

    let frame_dur = SECOND / fps as i64;
    let total_frames = (dur.as_secs_f64() * fps as f64).ceil().max(1.0) as u64;
    let mut last_rgba = vec![0u8; vw * vh * 4];
    let mut bgra_buf = vec![0u8; (w * h * 4) as usize];
    let mut packets = Vec::new();
    let mut writer: Option<Mkv> = None;

    let result: Result<(), String> = (|| {
        for i in 0..total_frames {
            let at = from + Duration::from_secs_f64(i as f64 / fps as f64);
            if let Some((_, _, rgba)) = viewer.frame(at) {
                if rgba.len() == last_rgba.len() {
                    last_rgba = rgba;
                }
            }
            for y in 0..h as usize {
                let sy = y.min(vh.saturating_sub(1));
                for x in 0..w as usize {
                    let sx = x.min(vw.saturating_sub(1));
                    let si = (sy * vw + sx) * 4;
                    let di = (y * w as usize + x) * 4;
                    bgra_buf[di] = last_rgba[si + 2];
                    bgra_buf[di + 1] = last_rgba[si + 1];
                    bgra_buf[di + 2] = last_rgba[si];
                    bgra_buf[di + 3] = 255;
                }
            }
            unsafe {
                context.UpdateSubresource(&bgra, 0, None, bgra_buf.as_ptr() as _, w * 4, 0);
            }
            let (nv12, view) = &ring[i as usize % ring.len()];
            converter.convert(view).map_err(|e| format!("Frame convert failed: {}", e.message()))?;
            encoder.push_sync(nv12, i as i64 * frame_dur, frame_dur).map_err(|e| format!("AV1 encode failed: {}", e.message()))?;
            encoder.poll(&mut packets).map_err(|e| format!("AV1 poll failed: {}", e.message()))?;
            if writer.is_none() {
                if let Some(fmt) = encoder.format() {
                    writer = Some(Mkv::create_webm(into, &fmt, &[]).map_err(|e| format!("Could not create WebM file: {e}"))?);
                }
            }
            if let Some(w) = &mut writer {
                for pkt in packets.drain(..) {
                    w.write(&pkt).map_err(|e| format!("WebM write error: {e}"))?;
                }
            }
        }
        encoder.drain(&mut packets).map_err(|e| format!("AV1 drain failed: {}", e.message()))?;
        if writer.is_none() {
            if let Some(fmt) = encoder.format() {
                writer = Some(Mkv::create_webm(into, &fmt, &[]).map_err(|e| format!("Could not create WebM file: {e}"))?);
            }
        }
        let mut w = writer.ok_or_else(|| "AV1 encoder produced no frames.".to_owned())?;
        for pkt in packets.drain(..) {
            w.write(&pkt).map_err(|e| format!("WebM write error: {e}"))?;
        }
        w.finish().map_err(|e| format!("WebM finalize error: {e}"))
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(into);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fmp4::VideoFormat,
        probe::parse_mkv_meta,
        replay::{Packet, Track},
    };

    #[test]
    fn webm_writer_emits_webm_doctype_and_av1_track() {
        let path = std::env::temp_dir().join(format!("kaleido-webm-test-{}.webm", std::process::id()));
        let video = VideoFormat {
            codec: Codec::Av1,
            size: (1280, 720),
            header: vec![0x0A, 0x0B, 0x00, 0x00, 0x00, 0x42, 0xAB, 0xBF, 0xC3, 0x77, 0x6B, 0xE4, 0x01],
            hdr: false,
        };
        let mut w = Mkv::create_webm(&path, &video, &[]).unwrap();
        for i in 0..30i64 {
            let pts = i * (SECOND / 30);
            w.write(&Packet { track: Track::Video, pts, duration: SECOND / 30, key: i == 0, data: vec![0x12, 0x00, 0x32, 0x01, 0xAA].into() }).unwrap();
        }
        w.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(bytes.windows(4).any(|w| w == b"webm"), "WebM DocType header must be written");
        assert!(bytes.windows(5).any(|w| w == b"V_AV1"), "AV1 track codec id must be written");
        let meta = parse_mkv_meta(&bytes).expect("WebM metadata must probe cleanly");
        assert_eq!(meta.size, (1280, 720));
        assert_eq!(meta.codec, "AV1");
        assert!(meta.length >= Duration::from_millis(900));
    }
}
