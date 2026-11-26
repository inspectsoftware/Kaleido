//! Pure-Rust Matroska (MKV) and WebM EBML container writer.
//!
//! Writes a crash-safe streaming `Segment` (unknown size) followed by `Info`,
//! `Tracks` (H.264 / HEVC / AV1 + named AAC / 16-bit PCM audio + HDR10 colour),
//! 1-second `Cluster`s of `SimpleBlock`s, and `Chapters` for bookmarks.
//! If the process dies mid-recording, everything up to the last flushed cluster
//! still plays.
use crate::{
    encode::Codec,
    fmp4::{VideoFormat, annex_b_to_avcc, av1_config, avc_config, hevc_config},
    replay::{Packet, Track},
};
use std::{
    fs::File,
    io::{self, Write},
    os::windows::fs::FileExt,
    path::Path,
};

/// Unknown EBML element size (8-byte all-ones VINT), allowing crash-safe streaming segments.
const UNKNOWN_SIZE: [u8; 8] = [0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
/// Cluster length target (1 second in milliseconds).
const CLUSTER_MS: i64 = 1000;

/// Encodes an EBML variable-size unsigned integer (VINT) for element data sizes.
pub(crate) fn ebml_size(val: u64) -> Vec<u8> {
    for width in 1..=8u32 {
        let max = (1u64 << (7 * width)) - 2;
        if val <= max {
            let mut out = vec![0u8; width as usize];
            for i in 0..width as usize {
                out[width as usize - 1 - i] = ((val >> (i * 8)) & 0xFF) as u8;
            }
            out[0] |= 1u8 << (8 - width);
            return out;
        }
    }
    UNKNOWN_SIZE.to_vec()
}

pub(crate) fn elem(out: &mut Vec<u8>, id: &[u8], body: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&ebml_size(body.len() as u64));
    out.extend_from_slice(body);
}

pub(crate) fn elem_with(out: &mut Vec<u8>, id: &[u8], f: impl FnOnce(&mut Vec<u8>)) {
    let mut body = Vec::new();
    f(&mut body);
    elem(out, id, &body);
}

pub(crate) fn uint_elem(out: &mut Vec<u8>, id: &[u8], val: u64) {
    let bytes = val.to_be_bytes();
    let first = bytes.iter().position(|&b| b != 0).unwrap_or(7);
    elem(out, id, &bytes[first..]);
}

pub(crate) fn str_elem(out: &mut Vec<u8>, id: &[u8], text: &str) {
    elem(out, id, text.as_bytes());
}

pub(crate) fn float_elem(out: &mut Vec<u8>, id: &[u8], val: f64) {
    elem(out, id, &val.to_be_bytes());
}

struct Block {
    track_num: u8,
    pts_ms: i64,
    key: bool,
    data: Vec<u8>,
}

pub struct Mkv {
    file: File,
    codec: Codec,
    start: Option<i64>,
    end_ms: i64,
    cluster_start_ms: i64,
    waiting: Vec<Block>,
    marks: Vec<i64>,
    duration_at: u64,
}

impl Mkv {
    /// Creates a Matroska (`.mkv`) file supporting H.264/HEVC/AV1, HDR10 colour,
    /// named AAC or lossless 16-bit PCM audio tracks, and chapters.
    pub fn create(path: &Path, video: &VideoFormat, audio: &[String], pcm: bool) -> io::Result<Self> {
        Self::start_doc(File::create(path)?, "matroska", video, audio, pcm)
    }

    /// Creates a WebM (`.webm`) file (`DocType = "webm"`), typically for AV1 video.
    #[allow(dead_code)]
    pub fn create_webm(path: &Path, video: &VideoFormat, audio: &[String]) -> io::Result<Self> {
        Self::start_doc(File::create(path)?, "webm", video, audio, false)
    }

    pub(crate) fn start_doc(mut file: File, doc_type: &str, video: &VideoFormat, audio: &[String], pcm: bool) -> io::Result<Self> {
        let mut head = Vec::with_capacity(1024);
        // EBML Header (0x1A45DFA3)
        elem_with(&mut head, &[0x1A, 0x45, 0xDF, 0xA3], |b| {
            uint_elem(b, &[0x42, 0x86], 1); // EBMLVersion
            uint_elem(b, &[0x42, 0xF7], 1); // EBMLReadVersion
            uint_elem(b, &[0x42, 0xF2], 4); // EBMLMaxIDLength
            uint_elem(b, &[0x42, 0xF3], 8); // EBMLMaxSizeLength
            str_elem(b, &[0x42, 0x82], doc_type); // DocType
            uint_elem(b, &[0x42, 0x87], 4); // DocTypeVersion
            uint_elem(b, &[0x42, 0x85], 2); // DocTypeReadVersion
        });
        // Segment (0x18538067) with unknown size for crash-safe streaming
        head.extend_from_slice(&[0x18, 0x53, 0x80, 0x67]);
        head.extend_from_slice(&UNKNOWN_SIZE);

        // Info (0x1549A966) with reserved 8-byte float64 Duration slot patched on finish()
        let mut info = Vec::new();
        uint_elem(&mut info, &[0x2A, 0xD7, 0xB1], 1_000_000); // TimestampScale = 1 ms
        str_elem(&mut info, &[0x4D, 0x80], "Kaleido"); // MuxingApp
        str_elem(&mut info, &[0x57, 0x41], "Kaleido"); // WritingApp
        let dur_rel = info.len() + 3; // 2-byte ID (0x4489) + 1-byte VINT size (0x88)
        float_elem(&mut info, &[0x44, 0x89], 0.0); // Duration (ms)
        let info_hdr_len = 4 + ebml_size(info.len() as u64).len();
        let duration_at = (head.len() + info_hdr_len + dur_rel) as u64;
        elem(&mut head, &[0x15, 0x49, 0xA9, 0x66], &info);

        // Tracks (0x1654AE6B)
        elem_with(&mut head, &[0x16, 0x54, 0xAE, 0x6B], |tracks| {
            // Video TrackEntry (0xAE)
            elem_with(tracks, &[0xAE], |t| {
                uint_elem(t, &[0xD7], 1); // TrackNumber
                uint_elem(t, &[0x73, 0xC5], 1); // TrackUID
                uint_elem(t, &[0x83], 1); // TrackType = video
                str_elem(t, &[0x53, 0x6E], "Picture"); // Name
                let (codec_id, priv_data) = match video.codec {
                    Codec::H264 => ("V_MPEG4/ISO/AVC", avc_config(&video.header)),
                    Codec::Hevc => ("V_MPEGH/ISO/HEVC", hevc_config(&video.header, video.hdr)),
                    Codec::Av1 => ("V_AV1", av1_config(&video.header, video.hdr)),
                };
                str_elem(t, &[0x86], codec_id);
                if !priv_data.is_empty() {
                    elem(t, &[0x63, 0xA2], &priv_data); // CodecPrivate
                }
                elem_with(t, &[0xE0], |v| {
                    uint_elem(v, &[0xB0], video.size.0 as u64); // PixelWidth
                    uint_elem(v, &[0xBA], video.size.1 as u64); // PixelHeight
                    if video.hdr {
                        // Matroska Colour (0x55B0): BT.2020 NCL, 10-bit, studio range, ST.2084 PQ
                        elem_with(v, &[0x55, 0xB0], |c| {
                            uint_elem(c, &[0x55, 0xB1], 9);  // MatrixCoefficients = BT.2020 NCL
                            uint_elem(c, &[0x55, 0xB2], 10); // BitsPerChannel = 10
                            uint_elem(c, &[0x55, 0xB9], 1);  // Range = broadcast
                            uint_elem(c, &[0x55, 0xBA], 16); // TransferCharacteristics = SMPTE ST 2084
                            uint_elem(c, &[0x55, 0xBB], 9);  // Primaries = BT.2020
                        });
                    }
                });
            });
            // Audio TrackEntries (2..=N+1)
            for (idx, name) in audio.iter().enumerate() {
                let num = idx as u64 + 2;
                elem_with(tracks, &[0xAE], |t| {
                    uint_elem(t, &[0xD7], num);
                    uint_elem(t, &[0x73, 0xC5], num);
                    uint_elem(t, &[0x83], 2); // TrackType = audio
                    if !name.is_empty() {
                        str_elem(t, &[0x53, 0x6E], name);
                    }
                    if pcm {
                        str_elem(t, &[0x86], "A_PCM/INT/LIT");
                    } else {
                        str_elem(t, &[0x86], "A_AAC");
                        // AudioSpecificConfig: AAC-LC, 48 kHz, stereo
                        elem(t, &[0x63, 0xA2], &[0x11, 0x90]);
                    }
                    elem_with(t, &[0xE1], |a| {
                        float_elem(a, &[0xB5], 48_000.0); // SamplingFrequency
                        uint_elem(a, &[0x9F], 2);         // Channels
                        if pcm {
                            uint_elem(a, &[0x62, 0x64], 16); // BitDepth
                        }
                    });
                });
            }
        });

        file.write_all(&head)?;
        Ok(Self { file, codec: video.codec, start: None, end_ms: 0, cluster_start_ms: 0, waiting: Vec::new(), marks: Vec::new(), duration_at })
    }

    pub fn set_marks(&mut self, marks: &[i64]) {
        self.marks = marks.iter().copied().filter(|&m| m >= 0).collect();
        self.marks.sort_unstable();
        self.marks.dedup();
    }

    pub fn write(&mut self, packet: &Packet) -> io::Result<()> {
        let video = packet.track == Track::Video;
        if self.start.is_none() && video && packet.key {
            self.start = Some(packet.pts);
        }
        let Some(start) = self.start.filter(|start| packet.pts >= *start) else { return Ok(()) };
        let pts_ms = (packet.pts - start) / 10_000;
        if video {
            let end_ms = ((packet.pts - start) + packet.duration) / 10_000;
            self.end_ms = self.end_ms.max(end_ms);
        }
        if video && !self.waiting.is_empty() && (pts_ms - self.cluster_start_ms >= CLUSTER_MS || (packet.key && pts_ms > self.cluster_start_ms)) {
            self.flush_cluster()?;
            self.cluster_start_ms = pts_ms;
        }
        let (track_num, data) = match packet.track {
            Track::Video if self.codec == Codec::Av1 => (1, crate::encode::obus(&packet.data).filter(|(kind, _)| *kind != 2).flat_map(|(_, obu)| obu.iter().copied()).collect()),
            Track::Video => (1, annex_b_to_avcc(&packet.data).unwrap_or_else(|| packet.data.to_vec())),
            Track::Audio(t) => (t + 2, packet.data.to_vec()),
        };
        if self.waiting.is_empty() {
            self.cluster_start_ms = pts_ms;
        }
        self.waiting.push(Block { track_num, pts_ms, key: packet.key, data });
        Ok(())
    }

    fn flush_cluster(&mut self) -> io::Result<()> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        let mut cluster = Vec::with_capacity(64 * 1024);
        let base = self.cluster_start_ms.max(0);
        elem_with(&mut cluster, &[0x1F, 0x43, 0xB6, 0x75], |c| {
            uint_elem(c, &[0xE7], base as u64); // Cluster Timestamp (ms)
            for block in self.waiting.drain(..) {
                let rel = (block.pts_ms - base).clamp(i16::MIN as i64, i16::MAX as i64) as i16;
                let mut sb = Vec::with_capacity(4 + block.data.len());
                sb.push(0x80 | (block.track_num & 0x7F));
                sb.extend_from_slice(&rel.to_be_bytes());
                sb.push(if block.key { 0x80 } else { 0x00 });
                sb.extend_from_slice(&block.data);
                elem(c, &[0xA3], &sb); // SimpleBlock
            }
        });
        self.file.write_all(&cluster)
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.flush_cluster()?;
        if !self.marks.is_empty() {
            let mut chapters = Vec::new();
            elem_with(&mut chapters, &[0x10, 0x43, 0xA7, 0x70], |ch| {
                elem_with(ch, &[0x45, 0xB9], |ed| {
                    for (i, &ticks) in self.marks.iter().enumerate() {
                        let ns = ticks.max(0) as u64 * 100;
                        elem_with(ed, &[0xB6], |atom| {
                            uint_elem(atom, &[0x73, 0xC4], i as u64 + 1); // ChapterUID
                            uint_elem(atom, &[0x91], ns); // ChapterTimeStart (ns)
                            elem_with(atom, &[0x80], |disp| {
                                str_elem(disp, &[0x85], &format!("Bookmark {}", i + 1)); // ChapString
                            });
                        });
                    }
                });
            });
            self.file.write_all(&chapters)?;
        }
        if self.end_ms > 0 {
            let dur_bytes = (self.end_ms as f64).to_be_bytes();
            let _ = self.file.seek_write(&dur_bytes, self.duration_at);
        }
        self.file.sync_all()
    }
}

/// Unified container writer supporting MP4, QuickTime MOV, and Matroska MKV.
pub(crate) enum Writer {
    Fmp4(crate::fmp4::Fmp4),
    Mkv(Mkv),
}

impl Writer {
    pub fn create(container: crate::Container, path: &Path, video: &VideoFormat, audio: &[String], pcm: bool) -> io::Result<Self> {
        match container {
            crate::Container::Mp4 => Ok(Self::Fmp4(crate::fmp4::Fmp4::create_with_options(path, video, audio, pcm, false)?)),
            crate::Container::Mov => Ok(Self::Fmp4(crate::fmp4::Fmp4::create_with_options(path, video, audio, pcm, true)?)),
            crate::Container::Mkv => Ok(Self::Mkv(Mkv::create(path, video, audio, pcm)?)),
        }
    }

    pub fn set_marks(&mut self, marks: &[i64]) {
        match self {
            Self::Fmp4(w) => w.set_marks(marks),
            Self::Mkv(w) => w.set_marks(marks),
        }
    }

    pub fn write(&mut self, packet: &Packet) -> io::Result<()> {
        match self {
            Self::Fmp4(w) => w.write(packet),
            Self::Mkv(w) => w.write(packet),
        }
    }

    pub fn finish(self) -> io::Result<()> {
        match self {
            Self::Fmp4(w) => w.finish(),
            Self::Mkv(w) => w.finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::SECOND;

    #[test]
    fn ebml_vint_size_encodes_one_two_and_three_byte_lengths() {
        assert_eq!(ebml_size(0), vec![0x80]);
        assert_eq!(ebml_size(126), vec![0xFE]);
        assert_eq!(ebml_size(127), vec![0x40, 0x7F]);
        assert_eq!(ebml_size(16382), vec![0x7F, 0xFE]);
        assert_eq!(ebml_size(16383), vec![0x20, 0x3F, 0xFF]);
    }

    #[test]
    fn mkv_writes_valid_ebml_tracks_clusters_hdr_and_chapters() {
        let path = std::env::temp_dir().join(format!("kaleido-mkv-test-{}.mkv", std::process::id()));
        let video = VideoFormat { codec: Codec::Hevc, size: (1920, 1080), header: vec![0, 0, 0, 1, 0x40, 1, 0, 0, 0, 1, 0x42, 1, 0x01, 0x60, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x99], hdr: true };
        let mut mkv = Mkv::create(&path, &video, &["Everything".into(), "Microphone".into()], true).unwrap();
        for f in 0..40 {
            mkv.write(&Packet { track: Track::Video, pts: f * SECOND / 30, duration: SECOND / 30, key: f % 30 == 0, data: vec![0, 0, 0, 1, 0x26, 1, 2, 3].into() }).unwrap();
            mkv.write(&Packet { track: Track::Audio(0), pts: f * SECOND / 30, duration: SECOND / 30, key: true, data: vec![0u8; 640].into() }).unwrap();
        }
        mkv.set_marks(&[5_000_000, 10_000_000]);
        mkv.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&bytes[0..4], &[0x1A, 0x45, 0xDF, 0xA3], "EBML magic header");
        assert!(bytes.windows(8).any(|w| w == b"matroska"), "DocType matroska");
        assert!(bytes.windows(16).any(|w| w == b"V_MPEGH/ISO/HEVC"), "HEVC codec ID");
        assert!(bytes.windows(13).any(|w| w == b"A_PCM/INT/LIT"), "PCM audio codec ID");
        assert!(bytes.windows(10).any(|w| w == b"Everything"), "named track 1");
        assert!(bytes.windows(10).any(|w| w == b"Microphone"), "named track 2");
        assert!(bytes.windows(4).any(|w| w == [0x1F, 0x43, 0xB6, 0x75]), "Cluster element");
        assert!(bytes.windows(4).any(|w| w == [0x10, 0x43, 0xA7, 0x70]), "Chapters element");
        assert!(bytes.windows(10).any(|w| w == b"Bookmark 1"), "chapter display label");
    }

    #[test]
    fn mov_writer_uses_quicktime_ftyp_brand() {
        let path = std::env::temp_dir().join(format!("kaleido-mov-test-{}.mov", std::process::id()));
        let video = VideoFormat { codec: Codec::H264, size: (640, 360), header: vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0, 0, 0, 1, 0x68, 0xEE], hdr: false };
        let mut w = Writer::create(crate::Container::Mov, &path, &video, &["Mix".into()], false).unwrap();
        w.write(&Packet { track: Track::Video, pts: 0, duration: SECOND / 30, key: true, data: vec![0, 0, 0, 1, 0x65, 1].into() }).unwrap();
        w.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&bytes[4..12], b"ftypqt  ", "MOV container carries QuickTime qt brand");
    }
}
