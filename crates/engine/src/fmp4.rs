//! Kaleido's own writer for recordings: fragmented MP4. The file starts with a
//! header, then grows by self-contained pieces of about a second. If the process
//! dies, everything up to the last piece still plays, for any codec. (Windows'
//! own fragmented writer takes H.264 only.)
//!
//! Box layouts follow ISO/IEC 14496-12 (the container) and 14496-15 (how H.264
//! and HEVC sit in it).
use crate::{
    encode::Codec,
    replay::{Packet, SECOND, Track},
};
use std::{
    fs::File,
    io::{self, Write},
    os::windows::fs::FileExt,
    path::Path,
};

/// A piece is closed once it holds this much video.
const PIECE: i64 = SECOND;
/// Video time is counted in 1/90000 s, audio in samples.
const VIDEO_SCALE: u64 = 90_000;
const AUDIO_SCALE: u64 = 48_000;
/// Space reserved as a `free` box inside `moov` so `finish` can patch in
/// `udta/chpl` chapter markers in place without rewriting the file.
const CHPL_RESERVE: usize = 4096;

/// What the writer must know about the video before the first packet.
#[derive(Clone)]
pub struct VideoFormat {
    pub codec: Codec,
    pub size: (u32, u32),
    /// The parameter sets in Annex B form, as `Encoder` finds them.
    pub header: Vec<u8>,
    /// 10-bit HDR10 (BT.2020 primaries, SMPTE ST.2084 PQ transfer).
    pub hdr: bool,
}

struct Sample {
    pts: i64,
    duration: i64,
    key: bool,
    data: Vec<u8>,
}

pub struct Fmp4 {
    file: File,
    /// Samples waiting for the current piece: video first, then each audio track.
    waiting: Vec<Vec<Sample>>,
    /// The time of the first packet: the file starts at zero.
    start: Option<i64>,
    /// When the current piece began.
    piece_start: i64,
    pieces: u32,
    written: u64,
    /// Where each piece's video starts in time and in the file, for seeking.
    index: Vec<(u64, u64)>,
    /// Where in the file its length is to be written at the end, and how far
    /// the video has got.
    length_at: u64,
    /// Where the reserved `free` box inside `moov` begins, for patching in `udta/chpl` chapters.
    chpl_at: u64,
    /// File-relative bookmark timestamps in 100 ns units to embed as MP4 chapters on `finish`.
    marks: Vec<i64>,
    end: i64,
    codec: Codec,
    pcm: bool,
}

impl Fmp4 {
    /// Creates the file and writes its header. Audio is AAC, 48 kHz stereo: one
    /// track for each name in `audio`, which players and editors show.
    pub fn create(path: &Path, video: &VideoFormat, audio: &[String]) -> io::Result<Self> {
        Self::start_with_pcm(File::create(path)?, video, audio, false)
    }

    /// Creates an MP4 (`mov == false`) or QuickTime MOV (`mov == true`) file.
    pub fn create_with_options(path: &Path, video: &VideoFormat, audio: &[String], pcm: bool, mov: bool) -> io::Result<Self> {
        Self::start_with_options(File::create(path)?, video, audio, pcm, mov)
    }

    /// Writes the header into `file`, which must be open for writing and empty,
    /// and goes on writing pieces into it.
    pub fn start(file: File, video: &VideoFormat, audio: &[String]) -> io::Result<Self> {
        Self::start_with_options(file, video, audio, false, false)
    }

    pub fn start_with_pcm(file: File, video: &VideoFormat, audio: &[String], pcm: bool) -> io::Result<Self> {
        Self::start_with_options(file, video, audio, pcm, false)
    }

    pub fn start_with_options(mut file: File, video: &VideoFormat, audio: &[String], pcm: bool, mov: bool) -> io::Result<Self> {
        let audio_tracks = audio.len();
        let mut head = Vec::new();
        let mut length_at = 0;
        let mut chpl_at = 0;
        let brand: &[u8] = if mov { b"qt  \0\0\0\0qt  iso5" } else { b"iso5\0\0\0\x01iso5iso6mp41" };
        boxed(&mut head, b"ftyp", |b| b.extend_from_slice(brand));
        boxed(&mut head, b"moov", |b| {
            full(b, b"mvhd", 0, 0, |b| {
                put(b, &[0u32, 0, 1000, 0, 0x0001_0000]);
                b.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
                put(b, &MATRIX);
                put(b, &[0u32; 6]);
                put(b, &[audio_tracks as u32 + 2]);
            });
            track(b, 1, VIDEO_SCALE as u32, Some(video), "Picture", false);
            for (n, name) in audio.iter().enumerate() {
                track(b, n as u32 + 2, AUDIO_SCALE as u32, None, name, pcm);
            }
            boxed(b, b"mvex", |b| {
                // The length of the whole film, in milliseconds. Unknown now: a
                // place is kept for it, and `finish` fills it in. A recording
                // cut off by a crash keeps the zero, and still plays.
                full(b, b"mehd", 1, 0, |b| {
                    length_at = b.len() as u64;
                    b.extend_from_slice(&[0; 8]);
                });
                for id in 1..=audio_tracks as u32 + 1 {
                    full(b, b"trex", 0, 0, |b| put(b, &[id, 1, 0, 0, 0]));
                }
            });
            chpl_at = b.len() as u64;
            boxed(b, b"free", |b| b.resize(b.len() + CHPL_RESERVE - 8, 0));
        });
        file.write_all(&head)?;
        Ok(Self { file, waiting: (0..=audio_tracks).map(|_| Vec::new()).collect(), start: None, piece_start: 0, pieces: 0, written: head.len() as u64, index: Vec::new(), length_at, chpl_at, marks: Vec::new(), end: 0, codec: video.codec, pcm })
    }

    /// Sets file-relative bookmark timestamps (100 ns units) to embed as MP4
    /// `udta/chpl` chapter markers when `finish` is called.
    pub fn set_marks(&mut self, marks: &[i64]) {
        self.marks = marks.iter().copied().filter(|&m| m >= 0).collect();
        self.marks.sort_unstable();
        self.marks.dedup();
    }

    /// Adds a packet. Packets before the first video keyframe are skipped: a file
    /// cannot start with anything else.
    pub fn write(&mut self, packet: &Packet) -> io::Result<()> {
        let video = packet.track == Track::Video;
        if self.start.is_none() && video && packet.key {
            self.start = Some(packet.pts);
        }
        let Some(start) = self.start.filter(|start| packet.pts >= *start) else { return Ok(()) };
        let pts = packet.pts - start;
        if video {
            self.end = self.end.max(pts + packet.duration);
        }
        if video && pts - self.piece_start >= PIECE {
            self.close_piece()?;
            self.piece_start = pts;
        }
        let (slot, data) = match packet.track {
            // An AV1 picture goes in as it is, less the delimiter that only a bare stream needs.
            Track::Video if self.codec == Codec::Av1 => (0, crate::encode::obus(&packet.data).filter(|(kind, _)| *kind != 2).flat_map(|(_, obu)| obu.iter().copied()).collect()),
            Track::Video => {
                // In MP4 each unit carries its length instead of a start code.
                (0, annex_b_to_avcc(&packet.data).unwrap_or_else(|| packet.data.to_vec()))
            }
            Track::Audio(track) => (track as usize + 1, packet.data.to_vec()),
        };
        if let Some(waiting) = self.waiting.get_mut(slot) {
            waiting.push(Sample { pts, duration: packet.duration, key: packet.key, data });
        }
        Ok(())
    }

    /// Writes what is waiting as one self-contained piece.
    fn close_piece(&mut self) -> io::Result<()> {
        if self.waiting.iter().all(|track| track.is_empty()) {
            return Ok(());
        }
        self.pieces += 1;
        let mut moof = Vec::with_capacity(4096);
        // Where in `moof` each track's "my data starts at" number must go.
        let mut offsets = Vec::new();
        boxed(&mut moof, b"moof", |b| {
            full(b, b"mfhd", 0, 0, |b| put(b, &[self.pieces]));
            for (slot, samples) in self.waiting.iter().enumerate().filter(|(_, samples)| !samples.is_empty()) {
                let scale = if slot == 0 { VIDEO_SCALE } else { AUDIO_SCALE };
                let ticks = |time: i64| (time.max(0) as u64 * scale + SECOND as u64 / 2) / SECOND as u64;
                boxed(b, b"traf", |b| {
                    if slot > 0 && self.pcm {
                        // Uncompressed 16-bit stereo PCM (`sowt`): 1 MP4 sample = 1 stereo frame (4 bytes, 1 tick at 48 kHz).
                        // Using `tfhd` default sample duration/size/flags keeps `trun` to 20 bytes instead of per-frame entries.
                        let total_frames: usize = samples.iter().map(|s| s.data.len() / 4).sum();
                        full(b, b"tfhd", 0, 0x02_0038, |b| put(b, &[slot as u32 + 1, 1, 4, 0x0200_0000]));
                        full(b, b"tfdt", 1, 0, |b| b.extend_from_slice(&ticks(samples[0].pts).to_be_bytes()));
                        full(b, b"trun", 0, 0x0001, |b| {
                            put(b, &[total_frames as u32]);
                            offsets.push((b.len(), slot));
                            put(b, &[0u32]);
                        });
                    } else {
                        // 0x020000: offsets are counted from the start of this moof.
                        full(b, b"tfhd", 0, 0x02_0000, |b| put(b, &[slot as u32 + 1]));
                        full(b, b"tfdt", 1, 0, |b| b.extend_from_slice(&ticks(samples[0].pts).to_be_bytes()));
                        // Flags: data offset, and for each sample its duration, size and flags.
                        full(b, b"trun", 0, 0x0701, |b| {
                            put(b, &[samples.len() as u32]);
                            offsets.push((b.len(), slot));
                            put(b, &[0u32]);
                            for (n, sample) in samples.iter().enumerate() {
                                // A sample lasts until the next one starts; the last, as long as it says.
                                let ends = samples.get(n + 1).map_or(sample.pts + sample.duration, |next| next.pts);
                                let depends = if sample.key { 0x0200_0000u32 } else { 0x0101_0000 };
                                put(b, &[(ticks(ends) - ticks(sample.pts)) as u32, sample.data.len() as u32, depends]);
                            }
                        });
                    }
                });
            }
        });
        let mut data_at = moof.len() + 8;
        for (position, slot) in offsets {
            moof[position..position + 4].copy_from_slice(&(data_at as u32).to_be_bytes());
            data_at += self.waiting[slot].iter().map(|sample| sample.data.len()).sum::<usize>();
        }
        let payload = data_at - moof.len() - 8;
        if let Some(first) = self.waiting[0].first() {
            self.index.push(((first.pts.max(0) as u64 * VIDEO_SCALE) / SECOND as u64, self.written));
        }
        // One write for the whole piece: either all of it reaches the file or none.
        let mut piece = moof;
        piece.reserve(8 + payload);
        piece.extend_from_slice(&(payload as u32 + 8).to_be_bytes());
        piece.extend_from_slice(b"mdat");
        for samples in &mut self.waiting {
            for sample in samples.drain(..) {
                piece.extend_from_slice(&sample.data);
            }
        }
        self.file.write_all(&piece)?;
        self.written += piece.len() as u64;
        Ok(())
    }

    /// Writes the last piece and an index that lets players seek quickly. The
    /// file plays without it; that is the point of the format.
    pub fn finish(mut self) -> io::Result<()> {
        self.close_piece()?;
        let mut tail = Vec::new();
        boxed(&mut tail, b"mfra", |b| {
            full(b, b"tfra", 1, 0, |b| {
                put(b, &[1u32, 0, self.index.len() as u32]);
                for (time, offset) in &self.index {
                    b.extend_from_slice(&time.to_be_bytes());
                    b.extend_from_slice(&offset.to_be_bytes());
                    b.extend_from_slice(&[1, 1, 1]);
                }
            });
            // The last number in the file is the size of this whole index, which
            // is how a player finds it from the end: what is written so far plus
            // the 16 bytes of this last box.
            let size = b.len() as u32 + 16;
            full(b, b"mfro", 0, 0, |b| put(b, &[size]));
        });
        self.file.write_all(&tail)?;
        let milliseconds = (self.end.max(0) as u64 * 1000) / SECOND as u64;
        self.file.seek_write(&milliseconds.to_be_bytes(), self.length_at)?;
        if !self.marks.is_empty() {
            let mut udta = Vec::new();
            let mut entries = Vec::new();
            // Overhead: udta(8) + chpl(8) + ver/flags(4) + reserved(4) + count(1) = 25 bytes.
            // Leave either 0 or >= 8 bytes for the trailing `free` padding box.
            let mut used = 25usize;
            for (i, &pts) in self.marks.iter().take(255).enumerate() {
                let label = format!("Bookmark {}", i + 1);
                let need = 9 + label.len();
                if used + need > CHPL_RESERVE || (CHPL_RESERVE - (used + need) > 0 && CHPL_RESERVE - (used + need) < 8) {
                    break;
                }
                used += need;
                entries.push((pts.max(0) as u64, label));
            }
            if !entries.is_empty() {
                boxed(&mut udta, b"udta", |b| {
                    full(b, b"chpl", 1, 0, |b| {
                        put(b, &[0u32]);
                        b.push(entries.len() as u8);
                        for (ticks, label) in &entries {
                            b.extend_from_slice(&ticks.to_be_bytes());
                            b.push(label.len() as u8);
                            b.extend_from_slice(label.as_bytes());
                        }
                    });
                });
                let rem = CHPL_RESERVE - udta.len();
                if rem >= 8 {
                    boxed(&mut udta, b"free", |b| b.resize(b.len() + rem - 8, 0));
                }
                debug_assert_eq!(udta.len(), CHPL_RESERVE);
                self.file.seek_write(&udta, self.chpl_at)?;
            }
        }
        self.file.sync_all()
    }
}

/// The identity transform every track uses.
const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

/// Appends big-endian 32-bit numbers.
fn put(b: &mut Vec<u8>, numbers: &[u32]) {
    for number in numbers {
        b.extend_from_slice(&number.to_be_bytes());
    }
}

/// Appends a box: its size, its four-letter name, and whatever `body` writes.
fn boxed(b: &mut Vec<u8>, name: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let start = b.len();
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(name);
    body(b);
    let size = (b.len() - start) as u32;
    b[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

/// A box that begins with a version and flags.
fn full(b: &mut Vec<u8>, name: &[u8; 4], version: u8, flags: u32, body: impl FnOnce(&mut Vec<u8>)) {
    boxed(b, name, |b| {
        put(b, &[(version as u32) << 24 | flags]);
        body(b);
    });
}

/// One track's description. `video` is `None` for an audio track.
fn track(b: &mut Vec<u8>, id: u32, scale: u32, video: Option<&VideoFormat>, name: &str, pcm: bool) {
    boxed(b, b"trak", |b| {
        // Flags 7: enabled, in the movie, in the preview.
        full(b, b"tkhd", 0, 7, |b| {
            put(b, &[0, 0, id, 0, 0, 0, 0]);
            // Audio tracks share an "alternate group", so a player plays one of
            // them, the first, instead of all at once.
            let (group, volume): (u16, u16) = if video.is_some() { (0, 0) } else { (1, 0x0100) };
            b.extend_from_slice(&[0, 0, (group >> 8) as u8, group as u8, (volume >> 8) as u8, volume as u8, 0, 0]);
            put(b, &MATRIX);
            let (width, height) = video.map_or((0, 0), |v| v.size);
            put(b, &[width << 16, height << 16]);
        });
        boxed(b, b"mdia", |b| {
            // 0x55C4 is the language "undetermined".
            full(b, b"mdhd", 0, 0, |b| put(b, &[0, 0, scale, 0, 0x55C4_0000]));
            full(b, b"hdlr", 0, 0, |b| {
                put(b, &[0]);
                b.extend_from_slice(if video.is_some() { b"vide" } else { b"soun" });
                put(b, &[0, 0, 0]);
                // The "handler name" is where players look for what a track is.
                b.extend_from_slice(name.as_bytes());
                b.push(0);
            });
            boxed(b, b"minf", |b| {
                match video {
                    Some(_) => full(b, b"vmhd", 0, 1, |b| b.extend_from_slice(&[0; 8])),
                    None => full(b, b"smhd", 0, 0, |b| b.extend_from_slice(&[0; 4])),
                }
                boxed(b, b"dinf", |b| {
                    full(b, b"dref", 0, 0, |b| {
                        put(b, &[1]);
                        // Flag 1: the media is in this file.
                        full(b, b"url ", 0, 1, |_| {});
                    });
                });
                boxed(b, b"stbl", |b| {
                    full(b, b"stsd", 0, 0, |b| {
                        put(b, &[1]);
                        match video {
                            Some(video) => picture_entry(b, video),
                            None if pcm => pcm_sound_entry(b),
                            None => sound_entry(b),
                        }
                    });
                    // The sample tables stay empty: the samples are in the pieces.
                    full(b, b"stts", 0, 0, |b| put(b, &[0]));
                    full(b, b"stsc", 0, 0, |b| put(b, &[0]));
                    full(b, b"stsz", 0, 0, |b| put(b, &[0, 0]));
                    full(b, b"stco", 0, 0, |b| put(b, &[0]));
                });
            });
        });
    });
}

fn picture_entry(b: &mut Vec<u8>, video: &VideoFormat) {
    let name = match video.codec {
        Codec::H264 => b"avc1",
        Codec::Hevc => b"hvc1",
        Codec::Av1 => b"av01",
    };
    boxed(b, name, |b| {
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        b.extend_from_slice(&[0; 16]);
        b.extend_from_slice(&(video.size.0 as u16).to_be_bytes());
        b.extend_from_slice(&(video.size.1 as u16).to_be_bytes());
        // 72 dpi twice, one frame per sample, no compressor name, 24-bit colour.
        put(b, &[0x0048_0000, 0x0048_0000, 0]);
        b.extend_from_slice(&[0, 1]);
        b.extend_from_slice(&[0; 32]);
        b.extend_from_slice(&[0, 0x18, 0xFF, 0xFF]);
        match video.codec {
            Codec::H264 => boxed(b, b"avcC", |b| b.extend_from_slice(&avc_config(&video.header))),
            Codec::Av1 => boxed(b, b"av1C", |b| b.extend_from_slice(&av1_config(&video.header, video.hdr))),
            Codec::Hevc => boxed(b, b"hvcC", |b| b.extend_from_slice(&hevc_config(&video.header, video.hdr))),
        }
        if video.hdr {
            // ISO/IEC 14496-12 `colr` (nclx): BT.2020 primaries (9), ST.2084 PQ (16), BT.2020 NCL matrix (9), studio range.
            boxed(b, b"colr", |b| {
                b.extend_from_slice(b"nclx");
                b.extend_from_slice(&9u16.to_be_bytes());
                b.extend_from_slice(&16u16.to_be_bytes());
                b.extend_from_slice(&9u16.to_be_bytes());
                b.push(0);
            });
        }
    });
}

fn sound_entry(b: &mut Vec<u8>) {
    boxed(b, b"mp4a", |b| {
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        // Two channels, 16 bits, 48 kHz.
        put(b, &[0, 0]);
        b.extend_from_slice(&[0, 2, 0, 16, 0, 0, 0, 0]);
        put(b, &[(AUDIO_SCALE as u32) << 16]);
        full(b, b"esds", 0, 0, |b| {
            // An MPEG-4 "elementary stream descriptor": this is AAC (0x40), audio
            // (0x15), and the two setup bytes mean AAC-LC, 48 kHz, stereo.
            b.extend_from_slice(&[0x03, 25, 0, 0, 0]);
            b.extend_from_slice(&[0x04, 17, 0x40, 0x15, 0, 0, 0]);
            put(b, &[192_000, 192_000]);
            b.extend_from_slice(&[0x05, 2, 0x11, 0x90]);
            b.extend_from_slice(&[0x06, 1, 2]);
        });
    });
}

fn pcm_sound_entry(b: &mut Vec<u8>) {
    boxed(b, b"sowt", |b| {
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        put(b, &[0, 0]);
        b.extend_from_slice(&[0, 2, 0, 16, 0, 0, 0, 0]);
        put(b, &[(AUDIO_SCALE as u32) << 16]);
    });
}

/// How to decode an H.264 stream, from its parameter sets: what MP4 keeps in its
/// "avcC" box, and what a live stream sends before its first picture.
pub(crate) fn avc_config(header: &[u8]) -> Vec<u8> {
    let sets = |kind: u8| units(header).filter(move |unit| unit_kind(unit, Codec::H264) == kind).collect::<Vec<_>>();
    let (sps, pps) = (sets(7), sets(8));
    // Version 1, then profile, compatibility and level copied from the SPS, then
    // "lengths are 4 bytes".
    let profile = sps.first().map_or([0x64, 0, 0x28], |s| [s[1], s[2], s[3]]);
    let mut b = vec![1, profile[0], profile[1], profile[2], 0xFF, 0xE0 | sps.len() as u8];
    for unit in &sps {
        b.extend_from_slice(&(unit.len() as u16).to_be_bytes());
        b.extend_from_slice(unit);
    }
    b.push(pps.len() as u8);
    for unit in &pps {
        b.extend_from_slice(&(unit.len() as u16).to_be_bytes());
        b.extend_from_slice(unit);
    }
    b
}

/// Builds the ISO/IEC 14496-15 `hvcC` configuration payload from Annex B VPS/SPS/PPS units.
pub(crate) fn hevc_config(header: &[u8], hdr: bool) -> Vec<u8> {
    let sets = |kind: u8| units(header).filter(move |unit| unit_kind(unit, Codec::Hevc) == kind).collect::<Vec<_>>();
    let level = sets(33).first().map(|sps| unescaped(&sps[2..])).filter(|sps| sps.len() >= 13).map_or(vec![1; 12], |sps| sps[1..13].to_vec());
    let mut b = Vec::with_capacity(64 + header.len());
    b.push(1);
    b.extend_from_slice(&level);
    let depth = if hdr { 0xFA } else { 0xF8 };
    b.extend_from_slice(&[0xF0, 0, 0xFC, 0xFD, depth, depth, 0, 0, 0x0F, 3]);
    for kind in [32, 33, 34] {
        let found = sets(kind);
        b.push(0x80 | kind);
        b.extend_from_slice(&(found.len() as u16).to_be_bytes());
        for unit in found {
            b.extend_from_slice(&(unit.len() as u16).to_be_bytes());
            b.extend_from_slice(unit);
        }
    }
    b
}

/// Builds the AV1 `av1C` configuration record from the sequence header OBU.
pub(crate) fn av1_config(header: &[u8], hdr: bool) -> Vec<u8> {
    let mut summary = av1_summary(header);
    if hdr {
        summary[2] |= 0x40;
    }
    let mut b = Vec::with_capacity(4 + header.len());
    b.extend_from_slice(&summary);
    b.extend_from_slice(header);
    b
}

/// The four bytes that open an `av1C` box, read from the sequence header: a
/// marker and version, the profile and level, then tier, bit depth and chroma
/// layout. What Kaleido encodes is always 8 bits and 4:2:0.
fn av1_summary(sequence_header: &[u8]) -> [u8; 4] {
    // The header's own first byte or two, then its size, come before its bits.
    let skip = sequence_header.first().map_or(0, |first| 1 + (first >> 2 & 1) as usize + if first >> 1 & 1 == 1 { sequence_header.iter().skip(1 + (first >> 2 & 1) as usize).take_while(|byte| *byte & 0x80 != 0).count() + 1 } else { 0 });
    let bits = sequence_header.get(skip..).unwrap_or_default();
    let mut at = 0;
    let mut take = |count: usize| {
        let mut value = 0u32;
        for _ in 0..count {
            let bit = bits.get(at / 8).map_or(0, |byte| byte >> (7 - at % 8) & 1);
            value = value << 1 | bit as u32;
            at += 1;
        }
        value
    };
    let profile = take(3);
    let (_still, reduced) = (take(1), take(1));
    let (level, tier) = if reduced == 1 {
        (take(5), 0)
    } else {
        // Timing, if the encoder wrote any, sits before the level and has to be stepped over.
        if take(1) == 1 {
            take(32);
            take(32);
            if take(1) == 1 {
                // A number written as that many zeros, a one, then that many bits.
                let mut zeros = 0;
                while zeros < 32 && take(1) == 0 {
                    zeros += 1;
                }
                take(zeros);
            }
            if take(1) == 1 {
                take(5);
                take(32);
                take(10);
            }
        }
        // "Display delay given", how many operating points, the first one's layers.
        take(1);
        take(5);
        take(12);
        let level = take(5);
        (level, if level > 7 { take(1) } else { 0 })
    };
    [0x81, (profile << 5 | level) as u8, (tier << 7) as u8 | 0x0C, 0]
}

pub(crate) fn annex_b_to_avcc(stream: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut unit_start: Option<usize> = None;
    let len = stream.len();
    while i + 2 < len {
        if stream[i] == 0 && stream[i + 1] == 0 && stream[i + 2] == 1 {
            if let Some(start) = unit_start {
                let end = if i > 0 && stream[i - 1] == 0 { i - 1 } else { i };
                if end > start {
                    out.extend_from_slice(&((end - start) as u32).to_be_bytes());
                    out.extend_from_slice(&stream[start..end]);
                }
            } else {
                out.reserve(len + 32);
            }
            unit_start = Some(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    if let Some(start) = unit_start {
        if len > start {
            out.extend_from_slice(&((len - start) as u32).to_be_bytes());
            out.extend_from_slice(&stream[start..len]);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The units of an Annex B stream, without their start codes.
pub(crate) fn units(stream: &[u8]) -> impl Iterator<Item = &[u8]> {
    let starts: Vec<usize> = stream.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| i).collect();
    (0..starts.len()).filter_map(move |n| {
        let end = starts.get(n + 1).map_or(stream.len(), |&next| if next > 0 && stream[next - 1] == 0 { next - 1 } else { next });
        let unit = &stream[starts[n] + 3..end];
        (!unit.is_empty()).then_some(unit)
    })
}

/// What kind of unit this is: the type number of its codec.
fn unit_kind(unit: &[u8], codec: Codec) -> u8 {
    if codec == Codec::H264 { unit[0] & 0x1F } else { unit[0] >> 1 & 0x3F }
}

/// A unit's bytes with the escape bytes taken out. Inside a unit, 00 00 03
/// stands for 00 00, so that a start code can never appear by accident.
fn unescaped(unit: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(unit.len());
    for (i, &byte) in unit.iter().enumerate() {
        if !(byte == 3 && i >= 2 && unit[i - 1] == 0 && unit[i - 2] == 0) {
            plain.push(byte);
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names and sizes of the top-level boxes of a file.
    fn boxes(file: &[u8]) -> Vec<(String, usize)> {
        let (mut at, mut found) = (0, Vec::new());
        while at + 8 <= file.len() {
            let size = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
            found.push((String::from_utf8_lossy(&file[at + 4..at + 8]).into_owned(), size));
            at += size.max(8);
        }
        assert_eq!(at, file.len(), "the boxes do not add up to the file");
        found
    }

    #[test]
    fn a_recording_is_a_header_then_pieces_then_an_index() {
        let path = std::env::temp_dir().join(format!("kaleido-fmp4-test-{}.mp4", std::process::id()));
        // A made-up H.264 header: one SPS (type 7), one PPS (type 8).
        let video = VideoFormat { codec: Codec::H264, size: (1280, 720), header: vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0, 0, 0, 1, 0x68, 0xEE], hdr: false };
        let mut file = Fmp4::create(&path, &video, &["Everything".to_owned(), "Microphone".to_owned()]).unwrap();
        // Three and a half seconds at 10 fps, a keyframe each second, with sound on both tracks.
        for frame in 0..35i64 {
            let pts = 5 * SECOND + frame * SECOND / 10;
            let picture: Vec<u8> = [0, 0, 0, 1, if frame % 10 == 0 { 0x65 } else { 0x41 }, frame as u8].to_vec();
            file.write(&Packet { track: Track::Video, pts, duration: SECOND / 10, key: frame % 10 == 0, data: picture.into() }).unwrap();
            for track in 0..2 {
                file.write(&Packet { track: Track::Audio(track), pts, duration: SECOND / 10, key: true, data: vec![track; 20].into() }).unwrap();
            }
        }
        file.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        let names: Vec<String> = boxes(&bytes).into_iter().map(|(name, _)| name).collect();
        // Pieces close after a second of video: 0-1 s, 1-2 s, 2-3 s, and the rest.
        assert_eq!(names, ["ftyp", "moov", "moof", "mdat", "moof", "mdat", "moof", "mdat", "moof", "mdat", "mfra"]);
        // A picture went in as "start code, 2 bytes" and is stored as "length 2, 2 bytes".
        let first_mdat = bytes.windows(4).position(|w| w == b"mdat").unwrap();
        assert_eq!(&bytes[first_mdat + 4..first_mdat + 10], &[0, 0, 0, 2, 0x65, 0]);
        // The file's time starts at zero even though the packets started at 5 s.
        let tfdt = bytes.windows(4).position(|w| w == b"tfdt").unwrap();
        assert_eq!(&bytes[tfdt + 8..tfdt + 16], &[0; 8]);
        // Each sound track says what it is.
        for name in [&b"Everything\0"[..], b"Microphone\0"] {
            assert!(bytes.windows(name.len()).any(|w| w == name));
        }
        // The header says how long the film is: 35 frames of a tenth of a second.
        let mehd = bytes.windows(4).position(|w| w == b"mehd").unwrap();
        assert_eq!(u64::from_be_bytes(bytes[mehd + 8..mehd + 16].try_into().unwrap()), 3500);
    }

    #[test]
    fn an_av1_picture_is_stored_without_its_delimiter_and_described_from_its_header() {
        // A delimiter (type 2, no content), a sequence header (type 1, 4 bytes:
        // profile 0, one operating point, level 8) and a frame (type 6, 3 bytes).
        let header = [0x0A, 4, 0, 0, 0, 0x40];
        let picture: Vec<u8> = [&[0x12, 0][..], &header, &[0x32, 3, 7, 8, 9]].concat();
        let kinds: Vec<(u8, usize)> = crate::encode::obus(&picture).map(|(kind, whole)| (kind, whole.len())).collect();
        assert_eq!(kinds, [(2, 2), (1, 6), (6, 5)]);
        assert_eq!(crate::encode::parameter_sets(&picture, Codec::Av1), header);
        assert_eq!(av1_summary(&header), [0x81, 0x08, 0x0C, 0]);

        let path = std::env::temp_dir().join(format!("kaleido-av1-test-{}.mp4", std::process::id()));
        let video = VideoFormat { codec: Codec::Av1, size: (1280, 720), header: header.to_vec(), hdr: false };
        let mut file = Fmp4::create(&path, &video, &[]).unwrap();
        file.write(&Packet { track: Track::Video, pts: 0, duration: SECOND / 10, key: true, data: picture.into() }).unwrap();
        file.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        // The description: "av01", then "av1C" with the summary and the header itself.
        let config = bytes.windows(4).position(|w| w == b"av1C").unwrap();
        assert!(bytes.windows(4).any(|w| w == b"av01"));
        assert_eq!(&bytes[config + 4..config + 14], &[0x81, 0x08, 0x0C, 0, 0x0A, 4, 0, 0, 0, 0x40]);
        // The sample: the header and the frame, and no delimiter.
        let data = bytes.windows(4).position(|w| w == b"mdat").unwrap();
        assert_eq!(&bytes[data + 4..data + 15], &[0x0A, 4, 0, 0, 0, 0x40, 0x32, 3, 7, 8, 9]);
    }

    #[test]
    fn units_are_found_behind_both_kinds_of_start_code() {
        let stream = [0, 0, 0, 1, 9, 0xF0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x65];
        assert_eq!(units(&stream).collect::<Vec<_>>(), [&[9, 0xF0][..], &[0x67, 1, 2], &[0x65]]);
        assert_eq!(annex_b_to_avcc(&stream).unwrap(), [0, 0, 0, 2, 9, 0xF0, 0, 0, 0, 3, 0x67, 1, 2, 0, 0, 0, 1, 0x65]);
        assert_eq!(annex_b_to_avcc(&[0, 0, 0, 2, 0x65, 1]), None);
        assert_eq!(unescaped(&[1, 0, 0, 3, 0, 0, 3, 1]), [1, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn hdr10_video_writes_colr_nclx_and_10bit_hvcc() {
        let path = std::env::temp_dir().join(format!("kaleido-hdr10-test-{}.mp4", std::process::id()));
        let video = VideoFormat { codec: Codec::Hevc, size: (1920, 1080), header: vec![0, 0, 0, 1, 64, 1, 0, 0, 0, 1, 66, 1, 0, 0, 0, 1, 68, 1], hdr: true };
        let mut file = Fmp4::create(&path, &video, &[]).unwrap();
        file.write(&Packet { track: Track::Video, pts: 0, duration: SECOND / 60, key: true, data: vec![0, 0, 0, 1, 38, 1, 9].into() }).unwrap();
        file.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let colr = bytes.windows(8).position(|w| w == b"colrnclx").expect("HDR10 colr nclx box");
        assert_eq!(&bytes[colr + 8..colr + 15], &[0, 9, 0, 16, 0, 9, 0]);
        let hvcc = bytes.windows(4).position(|w| w == b"hvcC").expect("hvcC box");
        assert_eq!(&bytes[hvcc + 21..hvcc + 23], &[0xFA, 0xFA], "10-bit luma/chroma flags");
    }

    #[test]
    fn chapters_are_embedded_in_moov_udta_chpl_and_read_back() {
        let path = std::env::temp_dir().join(format!("kaleido-chpl-test-{}.mp4", std::process::id()));
        let video = VideoFormat { codec: Codec::H264, size: (1280, 720), header: vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0, 0, 0, 1, 0x68, 0xEE], hdr: false };
        let mut file = Fmp4::create(&path, &video, &[]).unwrap();
        file.write(&Packet { track: Track::Video, pts: 0, duration: SECOND, key: true, data: vec![0, 0, 0, 1, 0x65, 1].into() }).unwrap();
        file.set_marks(&[25_000_000, 120_000_000]);
        file.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        // Box boundaries must still sum exactly to the file size.
        let names: Vec<String> = boxes(&bytes).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["ftyp", "moov", "moof", "mdat", "mfra"]);
        let chapters = crate::probe::parse_mp4_chapters(&bytes);
        assert_eq!(chapters, [std::time::Duration::from_millis(2500), std::time::Duration::from_secs(12)]);
    }

    #[test]
    fn pcm_lossless_audio_writes_sowt_and_compact_trun() {
        let path = std::env::temp_dir().join(format!("kaleido-pcm-test-{}.mp4", std::process::id()));
        let video = VideoFormat { codec: Codec::H264, size: (1280, 720), header: vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0, 0, 0, 1, 0x68, 0xEE], hdr: false };
        let mut file = Fmp4::create_with_options(&path, &video, &["Everything".to_owned(), "Microphone".to_owned()], true, false).unwrap();
        file.write(&Packet { track: Track::Video, pts: 0, duration: SECOND / 10, key: true, data: vec![0, 0, 0, 1, 0x65, 1].into() }).unwrap();
        // 480 stereo 16-bit frames = 1920 bytes (10 ms at 48 kHz).
        file.write(&Packet { track: Track::Audio(0), pts: 0, duration: SECOND / 100, key: true, data: vec![0x12u8; 1920].into() }).unwrap();
        file.write(&Packet { track: Track::Audio(1), pts: 0, duration: SECOND / 100, key: true, data: vec![0x34u8; 1920].into() }).unwrap();
        file.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(boxes(&bytes).into_iter().map(|(n, _)| n).collect::<Vec<_>>(), ["ftyp", "moov", "moof", "mdat", "mfra"]);
        assert!(bytes.windows(4).any(|w| w == b"sowt"), "PCM sample entry must use sowt");
        assert!(!bytes.windows(4).any(|w| w == b"mp4a"), "PCM file must not write mp4a");
        // Audio track tfhd sets default duration=1, size=4, flags=0x02000000 (tfhd flags 0x020038).
        let audio_tfhd = bytes.windows(16).position(|w| &w[0..4] == b"tfhd" && u32::from_be_bytes(w[4..8].try_into().unwrap()) == 0x02_0038).expect("PCM tfhd");
        assert_eq!(u32::from_be_bytes(bytes[audio_tfhd + 12..audio_tfhd + 16].try_into().unwrap()), 1);
        assert_eq!(u32::from_be_bytes(bytes[audio_tfhd + 16..audio_tfhd + 20].try_into().unwrap()), 4);
    }
}
