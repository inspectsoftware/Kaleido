//! What a saved file holds: its length, picture size, frame rate, codec and audio
//! tracks. For the library, which lists files it did not write itself.
use std::{io::Read, path::Path, time::Duration};
use windows::{
    Win32::{
        Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory, WICDecodeMetadataCacheOnDemand},
        Foundation::GENERIC_READ,
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    },
    core::HSTRING,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    /// Zero for a picture, and for a recording that was cut off by a crash.
    pub length: Duration,
    pub size: (u32, u32),
    /// Zero for a picture.
    pub fps: f32,
    /// "H.264", "HEVC", "AV1", "PNG", "JPEG", or empty when unknown.
    pub codec: String,
    pub audio_tracks: u32,
    /// Names of audio tracks read from MP4 `hdlr` boxes, in track order.
    pub audio_track_names: Vec<String>,
}

/// Reads what `file` holds. `None` if it is not a video or picture Windows can open.
pub fn probe(file: &Path) -> Option<Info> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        match file.extension()?.to_str()?.to_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "gif" => picture(file),
            "mkv" | "webm" => read_mkv_meta(file).or_else(|| video(file)),
            _ => video(file),
        }
    }
}

unsafe fn picture(file: &Path) -> Option<Info> {
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(file.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let (mut width, mut height) = (0, 0);
        decoder.GetFrame(0).ok()?.GetSize(&mut width, &mut height).ok()?;
        let codec = match file.extension()?.to_str()?.to_lowercase().as_str() {
            "png" => "PNG",
            "gif" => "GIF",
            _ => "JPEG",
        };
        Some(Info { size: (width, height), codec: codec.to_owned(), ..Default::default() })
    }
}

/// The size a video is shown at. An encoder may pad the picture (HEVC, to a
/// multiple of 16); the part meant to be shown is the true size.
pub(crate) unsafe fn shown_size(kind: &IMFMediaType) -> (u32, u32) {
    unsafe {
        for part in [&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE] {
            let mut shown = MFVideoArea::default();
            let bytes = std::slice::from_raw_parts_mut(&mut shown as *mut _ as *mut u8, size_of::<MFVideoArea>());
            if kind.GetBlob(part, bytes, None).is_ok() && shown.Area.cx > 0 && shown.Area.cy > 0 {
                return (shown.Area.cx as u32, shown.Area.cy as u32);
            }
        }
        let size = kind.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
        ((size >> 32) as u32, size as u32)
    }
}

unsafe fn video(file: &Path) -> Option<Info> {
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL).ok()?;
        let read = (|| {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), None).ok()?;
            let mut info = Info::default();
            // The length is kept in 100 ns units.
            if let Ok(length) = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION) {
                info.length = Duration::from_nanos(length.Anonymous.Anonymous.Anonymous.uhVal * 100);
            }
            for stream in 0.. {
                let Ok(kind) = reader.GetNativeMediaType(stream, 0) else { break };
                let major = kind.GetGUID(&MF_MT_MAJOR_TYPE).ok()?;
                if major == MFMediaType_Audio {
                    info.audio_tracks += 1;
                } else if major == MFMediaType_Video {
                    let rate = kind.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
                    info.size = shown_size(&kind);
                    info.fps = (rate >> 32) as f32 / (rate as u32).max(1) as f32;
                    let format = kind.GetGUID(&MF_MT_SUBTYPE).ok()?;
                    info.codec = if format == MFVideoFormat_HEVC { "HEVC" } else if format == MFVideoFormat_H264 { "H.264" } else if format == MFVideoFormat_AV1 { "AV1" } else { "" }.to_owned();
                }
            }
            let (names, _) = read_mp4_meta(file);
            info.audio_track_names = names;
            Some(info)
        })();
        let _ = MFShutdown();
        read
    }
}

/// Returns true if an MP4 file is fragmented (contains an `mvex` box inside `moov`).
pub(crate) fn is_fragmented_file(file: &Path) -> bool {
    read_mp4_meta(file).1
}

/// Reads embedded Nero `udta/chpl` chapter timestamps from an MP4 file's `moov` box.
pub fn read_mp4_chapters(file: &Path) -> Vec<Duration> {
    let Ok(mut f) = std::fs::File::open(file) else { return Vec::new() };
    let mut head = vec![0u8; 512 * 1024];
    let n = f.read(&mut head).unwrap_or(0);
    head.truncate(n);
    parse_mp4_chapters(&head)
}

/// Parses Nero `moov/udta/chpl` chapter timestamps (100 ns ticks) from MP4 header bytes.
pub(crate) fn parse_mp4_chapters(data: &[u8]) -> Vec<Duration> {
    let Some(moov) = find_box(data, b"moov") else { return Vec::new() };
    let Some(udta) = find_box(moov, b"udta") else { return Vec::new() };
    let Some(chpl) = find_box(udta, b"chpl") else { return Vec::new() };
    if chpl.len() < 5 {
        return Vec::new();
    }
    let version = chpl[0];
    let mut at = if version == 1 { 8 } else { 4 };
    if at >= chpl.len() {
        return Vec::new();
    }
    let count = chpl[at] as usize;
    at += 1;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if at + 9 > chpl.len() {
            break;
        }
        let ticks = u64::from_be_bytes(chpl[at..at + 8].try_into().unwrap());
        let name_len = chpl[at + 8] as usize;
        at += 9 + name_len;
        if at > chpl.len() {
            break;
        }
        out.push(Duration::from_nanos(ticks.saturating_mul(100)));
    }
    out
}

fn read_mp4_meta(file: &Path) -> (Vec<String>, bool) {
    let Ok(mut f) = std::fs::File::open(file) else { return (Vec::new(), false) };
    let mut head = vec![0u8; 512 * 1024];
    let n = f.read(&mut head).unwrap_or(0);
    head.truncate(n);
    parse_mp4_meta(&head)
}

/// Extracts audio track names (`hdlr` handler names of `soun` tracks) and whether
/// `moov` contains `mvex` (fragmented MP4) from MP4 header bytes.
pub(crate) fn parse_mp4_meta(data: &[u8]) -> (Vec<String>, bool) {
    let mut names = Vec::new();
    let mut fragmented = false;
    let Some(moov) = find_box(data, b"moov") else { return (names, false) };
    let mut at = 0;
    while let Some((kind, body, next)) = next_box(moov, at) {
        if kind == b"mvex" {
            fragmented = true;
        } else if kind == b"trak" {
            if let Some(mdia) = find_box(body, b"mdia") {
                if let Some(hdlr) = find_box(mdia, b"hdlr") {
                    if hdlr.len() >= 24 && &hdlr[8..12] == b"soun" {
                        let raw = &hdlr[24..];
                        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                        let mut name = String::from_utf8_lossy(&raw[..end]).trim().to_owned();
                        // QuickTime writers sometimes prefix with a 1-byte Pascal length.
                        if name.as_bytes().first().is_some_and(|&c| c < 0x20) {
                            name = name[1..].trim().to_owned();
                        }
                        if name.is_empty() {
                            name = format!("Track {}", names.len() + 1);
                        }
                        names.push(name);
                    }
                }
            }
        }
        at = next;
    }
    (names, fragmented)
}

fn next_box(data: &[u8], at: usize) -> Option<(&[u8], &[u8], usize)> {
    if at + 8 > data.len() {
        return None;
    }
    let size32 = u32::from_be_bytes(data[at..at + 4].try_into().ok()?) as usize;
    let kind = &data[at + 4..at + 8];
    let (hdr, size) = if size32 == 1 {
        if at + 16 > data.len() {
            return None;
        }
        (16, u64::from_be_bytes(data[at + 8..at + 16].try_into().ok()?) as usize)
    } else if size32 == 0 {
        (8, data.len() - at)
    } else {
        (8, size32)
    };
    if size < hdr || at + size > data.len() {
        return None;
    }
    Some((kind, &data[at + hdr..at + size], at + size))
}

fn find_box<'a>(data: &'a [u8], want: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 0;
    while let Some((kind, body, next)) = next_box(data, at) {
        if kind == want {
            return Some(body);
        }
        at = next;
    }
    None
}

fn read_mkv_meta(file: &Path) -> Option<Info> {
    let mut f = std::fs::File::open(file).ok()?;
    let mut head = vec![0u8; 256 * 1024];
    let n = f.read(&mut head).ok()?;
    head.truncate(n);
    parse_mkv_meta(&head)
}

/// Reads an EBML element ID and its byte length (1..=4 bytes).
fn read_ebml_id(data: &[u8], at: usize) -> Option<(u32, usize)> {
    let first = *data.get(at)?;
    if first == 0 {
        return None;
    }
    let width = first.leading_zeros() as usize + 1;
    if width > 4 || at + width > data.len() {
        return None;
    }
    let mut id = 0u32;
    for i in 0..width {
        id = (id << 8) | data[at + i] as u32;
    }
    Some((id, width))
}

/// Reads an EBML VINT data size (`None` payload length = unknown/streaming size).
fn read_ebml_size(data: &[u8], at: usize) -> Option<(Option<usize>, usize)> {
    let first = *data.get(at)?;
    if first == 0 {
        return None;
    }
    let width = first.leading_zeros() as usize + 1;
    if width > 8 || at + width > data.len() {
        return None;
    }
    let mask = if width == 8 { 0 } else { 0xFFu8 >> width };
    let mut val = (first & mask) as u64;
    let all_ones = (1u64 << (7 * width)) - 1;
    for i in 1..width {
        val = (val << 8) | data[at + i] as u64;
    }
    if val == all_ones {
        Some((None, width))
    } else {
        Some((Some(val as usize), width))
    }
}

fn ebml_uint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, &b| (acc << 8) | b as u64)
}

fn ebml_float(bytes: &[u8]) -> f64 {
    match bytes.len() {
        4 => f32::from_be_bytes(bytes.try_into().unwrap()) as f64,
        8 => f64::from_be_bytes(bytes.try_into().unwrap()),
        _ => 0.0,
    }
}

/// Iterates immediate EBML children inside `data`, stopping at unknown-size elements or end.
fn ebml_children(data: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let Some((id, id_len)) = read_ebml_id(data, at) else { break };
        let Some((size, sz_len)) = read_ebml_size(data, at + id_len) else { break };
        let body_start = at + id_len + sz_len;
        match size {
            Some(len) if body_start + len <= data.len() => {
                out.push((id, &data[body_start..body_start + len]));
                at = body_start + len;
            }
            None => {
                out.push((id, &data[body_start..]));
                break;
            }
            _ => break,
        }
    }
    out
}

/// Extracts metadata (duration, dimensions, codec, audio track count & names) from MKV/WebM bytes.
pub(crate) fn parse_mkv_meta(data: &[u8]) -> Option<Info> {
    if data.len() < 12 || &data[..4] != &[0x1A, 0x45, 0xDF, 0xA3] {
        return None;
    }
    let mut info = Info::default();
    let mut ts_scale = 1_000_000u64;
    let mut raw_dur = 0.0f64;
    for (top_id, top_body) in ebml_children(data) {
        if top_id != 0x1853_8067 {
            continue;
        }
        for (seg_id, seg_body) in ebml_children(top_body) {
            if seg_id == 0x1549_A966 {
                for (id, body) in ebml_children(seg_body) {
                    match id {
                        0x2AD7_B1 => ts_scale = ebml_uint(body).max(1),
                        0x4489 => raw_dur = ebml_float(body),
                        _ => {}
                    }
                }
            } else if seg_id == 0x1654_AE6B {
                for (tid, tbody) in ebml_children(seg_body) {
                    if tid != 0xAE {
                        continue;
                    }
                    let (mut ttype, mut codec_id, mut name, mut w, mut h) = (0u64, String::new(), String::new(), 0u32, 0u32);
                    for (id, body) in ebml_children(tbody) {
                        match id {
                            0x83 => ttype = ebml_uint(body),
                            0x86 => codec_id = String::from_utf8_lossy(body).into_owned(),
                            0x536E => name = String::from_utf8_lossy(body).trim().to_owned(),
                            0xE0 => {
                                for (vid, vbody) in ebml_children(body) {
                                    match vid {
                                        0xB0 => w = ebml_uint(vbody) as u32,
                                        0xBA => h = ebml_uint(vbody) as u32,
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    if ttype == 1 {
                        info.size = (w, h);
                        info.codec = match codec_id.as_str() {
                            "V_MPEG4/ISO/AVC" => "H.264",
                            "V_MPEGH/ISO/HEVC" => "HEVC",
                            "V_AV1" => "AV1",
                            "V_VP9" => "VP9",
                            "V_VP8" => "VP8",
                            _ => "",
                        }
                        .to_owned();
                    } else if ttype == 2 {
                        info.audio_tracks += 1;
                        info.audio_track_names.push(if name.is_empty() { format!("Track {}", info.audio_tracks) } else { name });
                    }
                }
            }
        }
    }
    if raw_dur > 0.0 {
        let nanos = (raw_dur * ts_scale as f64) as u64;
        info.length = Duration::from_nanos(nanos);
    }
    (info.size.0 > 0 || !info.codec.is_empty()).then_some(info)
}

/// Reads Matroska `Chapters` (`0x1043A770`) timestamps from the tail of an `.mkv` file.
pub fn read_mkv_chapters(file: &Path) -> Vec<Duration> {
    use std::io::{Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(file) else { return Vec::new() };
    let Ok(len) = f.metadata().map(|m| m.len()) else { return Vec::new() };
    let tail_len = len.min(256 * 1024);
    let _ = f.seek(SeekFrom::Start(len - tail_len));
    let mut buf = vec![0u8; tail_len as usize];
    let n = f.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    parse_mkv_chapters(&buf)
}

pub(crate) fn parse_mkv_chapters(data: &[u8]) -> Vec<Duration> {
    let Some(pos) = data.windows(4).position(|w| w == [0x10, 0x43, 0xA7, 0x70]) else { return Vec::new() };
    let mut out = Vec::new();
    for (id, body) in ebml_children(&data[pos..]) {
        if id != 0x1043_A770 {
            continue;
        }
        for (eid, ebody) in ebml_children(body) {
            if eid != 0x45B9 {
                continue;
            }
            for (aid, abody) in ebml_children(ebody) {
                if aid != 0xB6 {
                    continue;
                }
                for (fid, fbody) in ebml_children(abody) {
                    if fid == 0x91 {
                        out.push(Duration::from_nanos(ebml_uint(fbody)));
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        encode::Codec,
        fmp4::{Fmp4, VideoFormat},
        replay::{Packet, SECOND, Track},
    };

    #[test]
    fn mp4_meta_reads_audio_track_names_and_fragmented_flag() {
        let path = std::env::temp_dir().join(format!("kaleido-probe-meta-{}.mp4", std::process::id()));
        let video = VideoFormat { codec: Codec::H264, size: (640, 360), header: vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0, 0, 0, 1, 0x68, 0xEE], hdr: false };
        let mut f = Fmp4::create(&path, &video, &["Everything".into(), "Microphone".into(), "Discord".into()]).unwrap();
        f.write(&Packet { track: Track::Video, pts: 0, duration: SECOND / 30, key: true, data: vec![0, 0, 0, 1, 0x65, 1].into() }).unwrap();
        f.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let (names, frag) = parse_mp4_meta(&bytes);
        assert!(frag);
        assert_eq!(names, ["Everything", "Microphone", "Discord"]);
    }

    #[test]
    fn mkv_meta_and_chapters_roundtrip_cleanly() {
        let path = std::env::temp_dir().join(format!("kaleido-probe-mkv-{}.mkv", std::process::id()));
        let video = VideoFormat { codec: Codec::Av1, size: (2560, 1440), header: vec![0x0A, 0x04, 0, 0, 0, 0], hdr: false };
        let mut mkv = crate::mkv::Mkv::create(&path, &video, &["Everything".into(), "Voice chat".into()], false).unwrap();
        mkv.write(&Packet { track: Track::Video, pts: 0, duration: SECOND, key: true, data: vec![0x32, 1, 2].into() }).unwrap();
        mkv.write(&Packet { track: Track::Video, pts: SECOND, duration: SECOND, key: false, data: vec![0x32, 3, 4].into() }).unwrap();
        mkv.set_marks(&[5_000_000, 15_000_000]);
        mkv.finish().unwrap();
        let info = probe(&path).expect("MKV probed");
        let chaps = read_mkv_chapters(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(info.size, (2560, 1440));
        assert_eq!(info.codec, "AV1");
        assert_eq!(info.audio_tracks, 2);
        assert_eq!(info.audio_track_names, ["Everything", "Voice chat"]);
        assert_eq!(info.length, Duration::from_secs(2));
        assert_eq!(chaps, [Duration::from_millis(500), Duration::from_millis(1500)]);
    }
}
