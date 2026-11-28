//! Reads saved videos back: a picture at a time for the trim view, and the
//! packets themselves for a trimmed copy.
use crate::{
    encode::{Codec, bytes, parameter_sets},
    fmp4::{Fmp4, VideoFormat},
    mux::Mux,
    probe::shown_size,
    replay::{Packet, SECOND, Track},
};
use std::{mem::ManuallyDrop, path::Path, sync::Once, time::Duration};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, StructuredStorage::PROPVARIANT},
            Variant::VT_I8,
        },
    },
    core::{Error, GUID, HSTRING, Interface, Result},
};

/// A moment in a file, in the 100 ns steps Media Foundation counts in.
fn ticks(time: Duration) -> i64 {
    (time.as_nanos() / 100) as i64
}

/// Media Foundation, started once for whoever reads files, and left running: the
/// readers below may outlive any one caller.
pub(crate) fn media_foundation() {
    static STARTED: Once = Once::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        STARTED.call_once(|| drop(MFStartup(MF_VERSION, MFSTARTUP_FULL)));
    }
}

/// Moves a reader to a moment. Video goes to the keyframe at or before it.
unsafe fn seek(reader: &IMFSourceReader, to: i64) -> Result<()> {
    unsafe {
        let mut position = ManuallyDrop::new(PROPVARIANT::default());
        (*position.Anonymous.Anonymous).vt = VT_I8;
        (*position.Anonymous.Anonymous).Anonymous.hVal = to;
        reader.SetCurrentPosition(&GUID::zeroed(), &*position)
    }
}

struct SharedGpu(IMFDXGIDeviceManager);
// The DXGI device manager locks its multithread-protected device for each user, so readers on any thread may share it.
unsafe impl Send for SharedGpu {}
unsafe impl Sync for SharedGpu {}

/// A saved video, opened for looking at single pictures.
pub struct Viewer {
    reader: IMFSourceReader,
    _gpu: Option<IMFDXGIDeviceManager>,
    size: (usize, usize),
    /// The picture last decoded, and the stretch of time it is shown for.
    last: Option<(IMFSample, i64, i64)>,
}

impl Viewer {
    /// `None` if Windows cannot decode the video. H.264 always works; HEVC needs
    /// a decoder that Windows does not ship. Pictures are no larger than 1280 by 720.
    pub fn open(file: &Path) -> Option<Self> {
        Self::open_within(file, (1280, 720))
    }

    /// The size of the pictures `frame` gives.
    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    /// The same, with pictures no larger than `most`, in the video's own shape.
    pub fn open_within(file: &Path, most: (u32, u32)) -> Option<Self> {
        media_foundation();
        static GPU: std::sync::OnceLock<Option<SharedGpu>> = std::sync::OnceLock::new();
        let gpu = GPU.get_or_init(|| crate::offline::create_d3d11_device().ok().map(|(.., manager)| SharedGpu(manager)));
        gpu.as_ref().and_then(|gpu| Self::open_on(file, most, Some(gpu.0.clone()))).or_else(|| Self::open_on(file, most, None))
    }

    /// Decoding and scaling on the graphics card of `gpu`, or on the processor.
    fn open_on(file: &Path, most: (u32, u32), gpu: Option<IMFDXGIDeviceManager>) -> Option<Self> {
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3).ok()?;
            let attributes = attributes?;
            // Lets the reader scale and convert the picture, not only decode it.
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).ok()?;
            if let Some(gpu) = &gpu {
                attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, gpu).ok()?;
                attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1).ok()?;
            }
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), &attributes).ok()?;
            let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).ok()?;
            reader.SetStreamSelection(video, true).ok()?;
            let (width, height) = shown_size(&reader.GetNativeMediaType(video, 0).ok()?);
            if width == 0 || height == 0 {
                return None;
            }
            // In the video's own shape, in even numbers.
            let scale = (most.0 as f64 / width as f64).min(most.1 as f64 / height as f64).min(1.0);
            let size = (((width as f64 * scale) as u32 & !1).max(2), ((height as f64 * scale) as u32 & !1).max(2));
            let wanted = MFCreateMediaType().ok()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ok()?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).ok()?;
            wanted.SetUINT64(&MF_MT_FRAME_SIZE, (size.0 as u64) << 32 | size.1 as u64).ok()?;
            reader.SetCurrentMediaType(video, None, &wanted).ok()?;
            Some(Self { reader, _gpu: gpu, size: (size.0 as usize, size.1 as usize), last: None })
        }
    }

    /// The picture the video shows at `at`: width, height and RGBA pixels. Going
    /// back, or far ahead, costs a jump to a keyframe and decoding on from there,
    /// which is up to two seconds of pictures.
    pub fn frame(&mut self, at: Duration) -> Option<(usize, usize, Vec<u8>)> {
        self.frame_mode(at, true)
    }

    /// Fast scrub variant: when `exact` is false and a seek is required, returns
    /// the first decoded frame right after the keyframe seek instead of decoding
    /// up to 2 seconds of intermediate frames on the CPU.
    pub fn frame_mode(&mut self, at: Duration, exact: bool) -> Option<(usize, usize, Vec<u8>)> {
        let (target, video) = (ticks(at), MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32);
        unsafe {
            let near = self.last.as_ref().is_some_and(|(_, from, to)| target >= *from && target < to + if exact { 2 * SECOND } else { SECOND / 2 });
            if !near {
                // Media Foundation's fragmented-MP4 source reader frequently answers
                // `SetCurrentPosition` with immediate `ENDOFSTREAM` when the seek lands
                // inside a fragment without a keyframe (or near the end of the file).
                // Step progressively further back until a seekable keyframe is found,
                // falling all the way back to 0 if needed.
                let mut tried_zero = false;
                let backs = [0, SECOND, 2 * SECOND, 3 * SECOND, 5 * SECOND, 8 * SECOND, 15 * SECOND, target];
                for back in backs {
                    let seek_to = (target - back).max(0);
                    if seek_to == 0 {
                        if tried_zero {
                            continue;
                        }
                        tried_zero = true;
                    }
                    let _ = self.reader.Flush(video);
                    if seek(&self.reader, seek_to).is_err() {
                        continue;
                    }
                    let mut found: Option<(IMFSample, i64, i64)> = None;
                    let mut tries = 0;
                    while found.as_ref().is_none_or(|(_, _, to)| *to <= target) && tries < 5000 {
                        tries += 1;
                        let (mut flags, mut time, mut sample) = (0, 0, None);
                        if self.reader.ReadSample(video, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample)).is_err() {
                            break;
                        }
                        if let Some(sample) = sample {
                            let length = sample.GetSampleDuration().unwrap_or(0).max(1);
                            found = Some((sample, time, time + length));
                            // During live scrubbing, return the first frame after a seek immediately.
                            if !exact {
                                break;
                            }
                        } else if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                            break;
                        }
                    }
                    if found.is_some() {
                        self.last = found;
                        break;
                    }
                }
            } else {
                // Already near `target`: decode forward without seeking.
                let mut tries = 0;
                while self.last.as_ref().is_none_or(|(_, _, to)| *to <= target) && tries < 5000 {
                    tries += 1;
                    let (mut flags, mut time, mut sample) = (0, 0, None);
                    if self.reader.ReadSample(video, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample)).is_err() {
                        break;
                    }
                    if let Some(sample) = sample {
                        let length = sample.GetSampleDuration().unwrap_or(0).max(1);
                        self.last = Some((sample, time, time + length));
                    } else if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        break;
                    }
                }
            }
            let (sample, ..) = self.last.as_ref()?;
            let buffer = sample.ConvertToContiguousBuffer().ok()?;
            let (width, height) = self.size;
            let mut rgba = Vec::with_capacity(width * height * 4);
            // Windows puts blue first and leaves the fourth byte unset.
            let mut take = |row: &[u8]| rgba.extend(row.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]));
            match buffer.cast::<IMF2DBuffer>() {
                // Rows may be padded, and may run bottom to top: the pitch says.
                Ok(rows) => {
                    let (mut first, mut pitch) = (std::ptr::null_mut(), 0);
                    rows.Lock2D(&mut first, &mut pitch).ok()?;
                    for y in 0..height as isize {
                        take(std::slice::from_raw_parts(first.offset(y * pitch as isize), width * 4));
                    }
                    let _ = rows.Unlock2D();
                }
                Err(_) => {
                    let (mut data, mut length) = (std::ptr::null_mut(), 0);
                    buffer.Lock(&mut data, None, Some(&mut length)).ok()?;
                    if length as usize >= width * height * 4 {
                        std::slice::from_raw_parts(data, width * height * 4).chunks_exact(width * 4).for_each(&mut take);
                    }
                    let _ = buffer.Unlock();
                }
            }
            (rgba.len() == width * height * 4).then_some((width, height, rgba))
        }
    }
}

/// Shifts bookmarks that fall within `[from, to]` so they are relative to `from`.
pub fn offset_marks(marks: &[Duration], from: Duration, to: Duration) -> Vec<Duration> {
    marks.iter().copied().filter(|&m| m >= from && m <= to).map(|m| m.saturating_sub(from)).collect()
}

/// Copies the part of a video between two moments into a new file, with every
/// audio track, without encoding anything again: no loss, and fast. A copy can
/// only start on a keyframe, so it starts on the one at or before `from`, which
/// is up to two seconds earlier in Kaleido's own files.
pub fn trim(source: &Path, from: Duration, to: Duration, into: &Path) -> Result<()> {
    trim_with_marks(source, from, to, into, &[]).map(|_| ())
}

/// Like [`trim`], preserving and offsetting any bookmarks that fall inside the
/// trimmed range. Returns the bookmarks relative to the output file's actual start.
pub fn trim_with_marks(source: &Path, from: Duration, to: Duration, into: &Path, marks: &[Duration]) -> Result<Vec<Duration>> {
    media_foundation();
    let copied = unsafe { copy(source, ticks(from), ticks(to), into, marks) };
    if copied.is_err() {
        let _ = std::fs::remove_file(into);
    }
    copied
}

unsafe fn copy(source: &Path, from: i64, to: i64, into: &Path, marks: &[Duration]) -> Result<Vec<Duration>> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(source.as_os_str()), None)?;
        // The first video stream and every audio stream, each with its format.
        let (mut video, mut audio, mut streams) = (None, Vec::new(), Vec::new());
        for stream in 0.. {
            let Ok(kind) = reader.GetNativeMediaType(stream, 0) else { break };
            let major = kind.GetGUID(&MF_MT_MAJOR_TYPE)?;
            // Of several audio tracks a reader picks only the first by itself.
            reader.SetStreamSelection(stream, true)?;
            if major == MFMediaType_Video && video.is_none() {
                streams.push((stream, Track::Video));
                video = Some(kind);
            } else if major == MFMediaType_Audio {
                streams.push((stream, Track::Audio(audio.len() as u8)));
                audio.push(kind);
            } else {
                reader.SetStreamSelection(stream, false)?;
            }
        }
        let video = video.ok_or_else(|| Error::from(MF_E_INVALIDMEDIATYPE))?;
        let picture = streams.iter().find(|(_, track)| *track == Track::Video).map_or(0, |(stream, _)| *stream);

        // Find the keyframe the copy starts on, then start every track there, so
        // that sound and picture begin together.
        seek(&reader, from)?;
        let (mut flags, mut start, mut first) = (0, 0, None);
        reader.ReadSample(picture, 0, None, Some(&mut flags), Some(&mut start), Some(&mut first))?;
        if first.is_none() || start >= to {
            return Err(Error::from(MF_E_END_OF_STREAM));
        }
        let start_dur = Duration::from_nanos(start.max(0) as u64 * 100);
        let to_dur = Duration::from_nanos(to.max(0) as u64 * 100);
        let shifted = offset_marks(marks, start_dur, to_dur);
        let shifted_ticks: Vec<i64> = shifted.iter().copied().map(ticks).collect();
        // Go back to that keyframe. Asked for its own time, a reader may round down
        // to the keyframe before, so a millisecond past it is tried first (what
        // comes too early is skipped below). But in a file written in pieces, a
        // millisecond past the very first picture is answered with "the end": then
        // the keyframe's own time, and last the beginning of the file.
        let mut found = false;
        for target in [start + SECOND / 1000, start, 0] {
            seek(&reader, target)?;
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(picture, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if sample.is_some() && time <= start {
                seek(&reader, target)?;
                found = true;
                break;
            }
        }
        if !found {
            return Err(Error::from(MF_E_END_OF_STREAM));
        }

        // H.264 without embedded chapters goes through Windows' writer. AV1, HEVC,
        // and files carrying chapter markers use our own Fmp4 writer.
        let kind = video.GetGUID(&MF_MT_SUBTYPE)?;
        let codec = if kind == MFVideoFormat_AV1 {
            Some(Codec::Av1)
        } else if kind == MFVideoFormat_HEVC {
            Some(Codec::Hevc)
        } else if kind == MFVideoFormat_H264 && !shifted_ticks.is_empty() {
            Some(Codec::H264)
        } else {
            None
        };
        let (mut windows, mut own) = (None, None);
        let mut track_names = crate::probe::probe(source).map(|i| i.audio_track_names).unwrap_or_default();
        while track_names.len() < audio.len() {
            track_names.push(format!("Sound {}", track_names.len() + 1));
        }
        track_names.truncate(audio.len());
        match codec {
            Some(codec) => {
                let mut described = vec![0u8; video.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).unwrap_or(0) as usize];
                let described = (codec != Codec::Av1 && !described.is_empty() && video.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut described, None).is_ok()).then_some(described);
                let header = described.map(|described| parameter_sets(&described, codec)).filter(|sets| !sets.is_empty()).map_or_else(|| bytes(first.as_ref().unwrap()).map(|keyframe| parameter_sets(&keyframe, codec)), Ok)?;
                if header.is_empty() {
                    if codec == Codec::H264 {
                        windows = Some(Mux::create(into, &video, &audio)?);
                    } else {
                        return Err(Error::from(MF_E_INVALIDMEDIATYPE));
                    }
                } else {
                    own = Some(Fmp4::create(into, &VideoFormat { codec, size: shown_size(&video), header, hdr: false }, &track_names)?);
                }
            }
            None => windows = Some(Mux::create(into, &video, &audio)?),
        }
        // Always read on in the track that is furthest behind, so the tracks
        // reach the new file side by side. `None`: that track is done.
        let mut reached: Vec<Option<i64>> = vec![Some(i64::MIN); streams.len()];
        while let Some(next) = (0..streams.len()).filter(|&i| reached[i].is_some()).min_by_key(|&i| reached[i]) {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(streams[next].0, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            match sample {
                Some(_) if time < start => reached[next] = Some(time),
                Some(sample) if time < to => {
                    let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
                    let packet = Packet { track: streams[next].1, pts: time, duration: sample.GetSampleDuration().unwrap_or(0), key, data: bytes(&sample)?.into() };
                    match (&mut windows, &mut own) {
                        (Some(mux), _) => mux.write(&packet)?,
                        (None, Some(file)) => file.write(&packet)?,
                        (None, None) => {}
                    }
                    reached[next] = Some(time);
                }
                // A gap in the stream, not its end.
                None if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 == 0 => {}
                _ => reached[next] = None,
            }
        }
        match (windows, own) {
            (Some(mux), _) => mux.finish()?,
            (None, Some(mut file)) => {
                file.set_marks(&shifted_ticks);
                file.finish()?;
            }
            (None, None) => {}
        }
        Ok(shifted)
    }
}

/// Reads a video from its first packet to its last, every track, without
/// decoding. `Ok` with the number of pictures and the time of the last one if it
/// reads through; `Err` with the time reached if it stops being readable.
pub fn verify(file: &Path) -> std::result::Result<(u64, Duration), Duration> {
    media_foundation();
    let time = |ticks: i64| Duration::from_nanos(ticks.max(0) as u64 * 100);
    unsafe {
        let Ok(reader) = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), None) else { return Err(Duration::ZERO) };
        // Every track, not only the first of each kind.
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, true);
        let (mut pictures, mut reached) = (0, 0);
        loop {
            let (mut stream, mut flags, mut at, mut sample) = (0, 0, 0, None);
            if reader.ReadSample(MF_SOURCE_READER_ANY_STREAM.0 as u32, 0, Some(&mut stream), Some(&mut flags), Some(&mut at), Some(&mut sample)).is_err() || flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(time(reached));
            }
            if let Some(sample) = sample {
                // A packet with nothing in it is damage too.
                if sample.GetTotalLength().unwrap_or(0) == 0 {
                    return Err(time(reached));
                }
                let video = reader.GetNativeMediaType(stream, 0).and_then(|kind| kind.GetGUID(&MF_MT_MAJOR_TYPE)).is_ok_and(|major| major == MFMediaType_Video);
                if video {
                    (pictures, reached) = (pictures + 1, at);
                }
            } else if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                // A file written in pieces reads cleanly up to wherever it was cut
                // off. If it says how long it is, the last picture must be near
                // that; one that never got to say (a recording a crash ended) is
                // whole as far as it goes.
                let says = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).map_or(0, |length| length.Anonymous.Anonymous.Anonymous.uhVal as i64);
                return if pictures > 0 && reached + 15 * SECOND / 10 >= says { Ok((pictures, time(reached))) } else { Err(time(reached)) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_marks_filters_and_shifts_into_trim_range() {
        let marks = [Duration::from_secs(2), Duration::from_secs(10), Duration::from_millis(15_500), Duration::from_secs(30)];
        let got = offset_marks(&marks, Duration::from_secs(5), Duration::from_secs(20));
        assert_eq!(got, [Duration::from_secs(5), Duration::from_millis(10_500)]);
    }
}