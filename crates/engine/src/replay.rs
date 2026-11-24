//! The replay buffer: the newest encoded packets, kept so a clip can be cut from
//! them without encoding anything again. Short buffers live in memory; long ones
//! spill to files in a temporary folder. Plain logic, no hardware.
use std::{
    collections::VecDeque,
    fs::File,
    io,
    os::windows::fs::{FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}},
        mpsc::{RecvTimeoutError, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Times are in 100 ns units, the unit Media Foundation uses.
pub const SECOND: i64 = 10_000_000;
/// A file of the on-disk buffer holds about this much time.
const SEGMENT: i64 = 10 * SECOND;
const WRITE_BUFFER: usize = 512 * 1024;
const READ_BUFFER: usize = 512 * 1024;
const FLUSH_DELAY: Duration = Duration::from_millis(25);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Track {
    Video,
    /// An audio track, by its number in the file, from 0.
    Audio(u8),
}

/// One piece of encoded video or audio.
#[derive(Clone, Debug)]
pub struct Packet {
    pub track: Track,
    /// When it is shown or heard.
    pub pts: i64,
    pub duration: i64,
    /// A video packet a decoder can start from. Always true for audio.
    pub key: bool,
    pub data: Arc<[u8]>,
}

/// A packet held by the buffer. Its bytes are in memory or in a file; `load`
/// fetches them. Cloning one is cheap, and a clone keeps its file alive, so a
/// clip can be written while the buffer moves on.
#[derive(Clone)]
pub struct Stored {
    pub track: Track,
    pub pts: i64,
    pub duration: i64,
    pub key: bool,
    data: Data,
}

#[derive(Clone)]
enum Data {
    Memory(Arc<[u8]>),
    Disk { segment: Arc<Segment>, offset: u64, length: usize },
}

impl Stored {
    pub fn load(&self) -> io::Result<Packet> {
        let data = match &self.data {
            Data::Memory(bytes) => bytes.clone(),
            Data::Disk { segment, offset, length } => {
                let file = segment.wait_until(*offset + *length as u64)?;
                let (mut bytes, mut read) = (vec![0u8; *length], 0);
                while read < *length {
                    match file.seek_read(&mut bytes[read..], offset + read as u64)? {
                        0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                        n => read += n,
                    }
                }
                bytes.into()
            }
        };
        Ok(Packet { track: self.track, pts: self.pts, duration: self.duration, key: self.key, data })
    }

    fn len(&self) -> usize {
        match &self.data {
            Data::Memory(bytes) => bytes.len(),
            Data::Disk { length, .. } => *length,
        }
    }
}

/// Buffered reader for sequentially loading packets from on-disk replay segments.
#[derive(Default)]
pub struct Reader {
    cached: Option<CachedSegment>,
}

struct CachedSegment {
    file: File,
    segment: Arc<Segment>,
    offset: u64,
    data: Vec<u8>,
}

impl Reader {
    pub fn load(&mut self, stored: &Stored) -> io::Result<Packet> {
        let data = match &stored.data {
            Data::Memory(bytes) => bytes.clone(),
            Data::Disk { segment, offset, length } => {
                let end = *offset + *length as u64;
                let same_segment = self.cached.as_ref().is_some_and(|c| Arc::ptr_eq(&c.segment, segment));
                if !same_segment {
                    self.cached = None;
                }
                let hit = self.cached.as_ref().is_some_and(|c| *offset >= c.offset && end <= c.offset + c.data.len() as u64);
                if !hit {
                    let available = segment.wait_available(end)?;
                    let file = match self.cached.take() {
                        Some(c) => c.file,
                        None => segment.clone_file()?,
                    };
                    let want = ((*length).max(READ_BUFFER) as u64).min(available.saturating_sub(*offset)) as usize;
                    let mut buf = vec![0u8; want];
                    let mut read = 0;
                    while read < want {
                        match file.seek_read(&mut buf[read..], *offset + read as u64)? {
                            0 => break,
                            n => read += n,
                        }
                    }
                    if read < *length {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    buf.truncate(read);
                    self.cached = Some(CachedSegment { file, segment: segment.clone(), offset: *offset, data: buf });
                }
                let cached = self.cached.as_ref().unwrap();
                let rel = (*offset - cached.offset) as usize;
                Arc::<[u8]>::from(&cached.data[rel..rel + *length])
            }
        };
        Ok(Packet { track: stored.track, pts: stored.pts, duration: stored.duration, key: stored.key, data })
    }
}

struct Segment {
    path: PathBuf,
    file: Mutex<Option<File>>,
    written: AtomicU64,
    failed: AtomicBool,
    ready: Condvar,
}

impl Segment {
    fn new(path: PathBuf) -> Self {
        Self { path, file: Mutex::new(None), written: AtomicU64::new(0), failed: AtomicBool::new(false), ready: Condvar::new() }
    }

    fn wait_available(&self, need: u64) -> io::Result<u64> {
        let have = self.written.load(Acquire);
        if have >= need {
            return Ok(have);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut guard = self.file.lock().unwrap();
        loop {
            let have = self.written.load(Acquire);
            if have >= need {
                return Ok(have);
            }
            if self.failed.load(Acquire) {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let (next, _) = self.ready.wait_timeout(guard, left).unwrap();
            guard = next;
        }
    }

    fn clone_file(&self) -> io::Result<File> {
        self.file.lock().unwrap().as_ref().ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?.try_clone()
    }

    fn wait_until(&self, need: u64) -> io::Result<File> {
        self.wait_available(need)?;
        self.clone_file()
    }
}

impl Drop for Segment {
    fn drop(&mut self) {
        // Windows will not delete a file that is still open.
        if let Ok(mut guard) = self.file.lock() {
            drop(guard.take());
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

enum Job {
    Write(Arc<Segment>, u64, Arc<[u8]>),
    Flush,
    Release(Vec<Arc<Segment>>),
}

struct Spill {
    folder: PathBuf,
    current: Option<(Arc<Segment>, u64, i64)>,
    made: u64,
    jobs: Option<Sender<Job>>,
    writer: Option<JoinHandle<()>>,
}

struct Pending {
    file: Option<File>,
    segment: Arc<Segment>,
    start: u64,
    bytes: Vec<u8>,
}

fn flush_pending(pending: &mut Option<Pending>) {
    let Some(p) = pending.as_mut() else { return };
    if p.bytes.is_empty() {
        return;
    }
    if !p.segment.failed.load(Relaxed) {
        if p.file.is_none() {
            // Shared for reading only: nothing else may delete it under us.
            match File::options().read(true).write(true).create_new(true).share_mode(1).open(&p.segment.path) {
                Ok(file) => match file.try_clone() {
                    Ok(shared) => {
                        *p.segment.file.lock().unwrap() = Some(shared);
                        p.file = Some(file);
                    }
                    Err(_) => {
                        p.segment.failed.store(true, Release);
                        let _guard = p.segment.file.lock().unwrap();
                        p.segment.ready.notify_all();
                    }
                },
                Err(_) => {
                    p.segment.failed.store(true, Release);
                    let _guard = p.segment.file.lock().unwrap();
                    p.segment.ready.notify_all();
                }
            }
        }
        if let Some(file) = &p.file {
            let mut done = 0;
            while done < p.bytes.len() && !p.segment.failed.load(Relaxed) {
                match file.seek_write(&p.bytes[done..], p.start + done as u64) {
                    Ok(wrote) if wrote > 0 => done += wrote,
                    _ => p.segment.failed.store(true, Release),
                }
            }
            p.start += done as u64;
            p.segment.written.store(p.start, Release);
            let _guard = p.segment.file.lock().unwrap();
            p.segment.ready.notify_all();
        }
    }
    p.bytes.clear();
}

fn write_files(jobs: std::sync::mpsc::Receiver<Job>) {
    let mut pending: Option<Pending> = None;
    loop {
        let has_buffered = pending.as_ref().is_some_and(|p| !p.bytes.is_empty());
        let job = if has_buffered {
            match jobs.recv_timeout(FLUSH_DELAY) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => {
                    flush_pending(&mut pending);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match jobs.recv() {
                Ok(job) => job,
                Err(_) => break,
            }
        };
        match job {
            Job::Write(segment, offset, data) => {
                let same = pending.as_ref().is_some_and(|p| Arc::ptr_eq(&p.segment, &segment) && p.start + p.bytes.len() as u64 == offset);
                if !same {
                    flush_pending(&mut pending);
                    let reuse = pending.as_mut().filter(|p| Arc::ptr_eq(&p.segment, &segment));
                    if let Some(p) = reuse {
                        p.start = offset;
                    } else {
                        pending = Some(Pending { file: None, segment, start: offset, bytes: Vec::with_capacity(WRITE_BUFFER) });
                    }
                }
                let p = pending.as_mut().unwrap();
                p.bytes.extend_from_slice(&data);
                if p.bytes.len() >= WRITE_BUFFER {
                    flush_pending(&mut pending);
                }
            }
            Job::Flush => flush_pending(&mut pending),
            Job::Release(segments) => drop(segments),
        }
    }
    flush_pending(&mut pending);
}

pub struct ReplayBuffer {
    keep: i64,
    budget: usize,
    packets: VecDeque<Stored>,
    bytes: usize,
    spill: Option<Spill>,
}

impl ReplayBuffer {
    /// Keeps at least `keep` of the newest packets in memory, unless that would
    /// take more than `budget_bytes`: then it keeps less, and `kept` says how much.
    pub fn new(keep: Duration, budget_bytes: usize) -> Self {
        Self { keep: to_ticks(keep), budget: budget_bytes, packets: VecDeque::new(), bytes: 0, spill: None }
    }

    /// The same, with the packets' bytes in files under `folder` instead of in
    /// memory: for buffers too long to hold in RAM. The folder is created, and
    /// the files delete themselves as the buffer moves on.
    pub fn on_disk(keep: Duration, budget_bytes: usize, folder: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(folder)?;
        let mut buffer = Self::new(keep, budget_bytes);
        let (jobs, inbox) = channel();
        let writer = std::thread::Builder::new().name("kaleido-replay-files".into()).spawn(move || write_files(inbox))?;
        buffer.spill = Some(Spill { folder: folder.to_owned(), current: None, made: 0, jobs: Some(jobs), writer: Some(writer) });
        Ok(buffer)
    }

    pub fn is_on_disk(&self) -> bool {
        self.spill.is_some()
    }

    pub fn set_keep(&mut self, keep: Duration) {
        self.keep = to_ticks(keep);
        self.evict();
    }

    /// Adds a packet. An error means the disk refused it (full, or gone): the
    /// buffer is then unreliable and should be replaced.
    pub fn push(&mut self, packet: Packet) -> io::Result<()> {
        // The buffer must start on a keyframe, or nothing in it can be decoded.
        let key = packet.track == Track::Video && packet.key;
        if self.packets.is_empty() && !key {
            return Ok(());
        }
        let data = match &mut self.spill {
            None => Data::Memory(packet.data),
            Some(spill) => {
                if spill.current.as_ref().is_some_and(|(segment, ..)| segment.failed.load(Acquire)) {
                    return Err(io::Error::other("a temporary file could not be written"));
                }
                if key && spill.current.as_ref().is_none_or(|(_, _, first)| packet.pts - first >= SEGMENT) {
                    spill.made += 1;
                    let path = spill.folder.join(format!("{:06}.replay", spill.made));
                    let segment = Arc::new(Segment::new(path));
                    if let (Some((old, ..)), Some(jobs)) = (spill.current.replace((segment, 0, packet.pts)), &spill.jobs) {
                        let _ = jobs.send(Job::Release(vec![old]));
                    }
                }
                let (segment, written, _) = spill.current.as_mut().expect("the first packet is a keyframe, which opens a file");
                let offset = *written;
                *written += packet.data.len() as u64;
                if let Some(jobs) = &spill.jobs {
                    let _ = jobs.send(Job::Write(segment.clone(), offset, packet.data.clone()));
                }
                Data::Disk { segment: segment.clone(), offset, length: packet.data.len() }
            }
        };
        let stored = Stored { track: packet.track, pts: packet.pts, duration: packet.duration, key: packet.key, data };
        self.bytes += stored.len();
        self.packets.push_back(stored);
        self.evict();
        Ok(())
    }

    /// The packets for a clip of the last `span`. It starts on the keyframe at or
    /// before that point, so it can be a little longer than asked, never shorter.
    /// Audio from before that keyframe is left out.
    pub fn last(&self, span: Duration) -> Vec<Stored> {
        let Some(end) = self.end() else { return Vec::new() };
        self.since(end - to_ticks(span))
    }

    /// The packets for a clip from stream time `cut` on: from the keyframe at or
    /// before it, or from the oldest one kept if `cut` is further back. Audio
    /// from before that keyframe is left out.
    pub fn since(&self, cut: i64) -> Vec<Stored> {
        if let Some(jobs) = self.spill.as_ref().and_then(|spill| spill.jobs.as_ref()) {
            let _ = jobs.send(Job::Flush);
        }
        let keys = self.packets.iter().enumerate().filter(|(_, p)| p.track == Track::Video && p.key);
        let (start, from) = keys.take_while(|(i, p)| *i == 0 || p.pts <= cut).last().map_or((0, 0), |(i, p)| (i, p.pts));
        self.packets.iter().skip(start).filter(|p| p.track == Track::Video || p.pts >= from).cloned().collect()
    }

    /// How much time the buffer holds right now.
    pub fn kept(&self) -> Duration {
        let ticks = self.end().zip(self.packets.front()).map_or(0, |(end, first)| end - first.pts);
        Duration::from_nanos(ticks.max(0) as u64 * 100)
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The end of the newest video packet.
    pub fn end(&self) -> Option<i64> {
        self.packets.iter().rev().find(|p| p.track == Track::Video).map(|p| p.pts + p.duration)
    }

    fn evict(&mut self) {
        let mut release: Vec<Arc<Segment>> = Vec::new();
        while let Some(end) = self.end() {
            let next_key = self.packets.iter().enumerate().skip(1).find(|(_, p)| p.track == Track::Video && p.key);
            let Some((index, key_pts)) = next_key.map(|(i, p)| (i, p.pts)) else { break };
            if end - key_pts < self.keep && self.bytes <= self.budget {
                break;
            }
            for packet in self.packets.drain(..index) {
                self.bytes -= packet.len();
                if let Data::Disk { segment, .. } = packet.data {
                    if release.last().is_none_or(|last| !Arc::ptr_eq(last, &segment)) {
                        release.push(segment);
                    }
                }
            }
        }
        if !release.is_empty() {
            if let Some(jobs) = self.spill.as_ref().and_then(|spill| spill.jobs.as_ref()) {
                let _ = jobs.send(Job::Release(release));
            }
        }
    }
}

impl Drop for ReplayBuffer {
    fn drop(&mut self) {
        if let Some(mut spill) = self.spill.take() {
            // Let the writing thread finish what it was sent, then let go of the
            // files: each goes with its last packet. The folder goes too, unless a
            // clip still being written holds a file in it.
            spill.jobs = None;
            if let Some(writer) = spill.writer.take() {
                let _ = writer.join();
            }
            spill.current = None;
            self.packets.clear();
            let _ = std::fs::remove_dir(&spill.folder);
        }
    }
}

fn to_ticks(d: Duration) -> i64 {
    (d.as_nanos() / 100) as i64
}

/// Where a clip of the newest `span` starts when several buffers on one clock
/// are saved together, one file each: `span` back from the end of the buffer
/// that is furthest behind, so that no file is shorter than asked. Each file
/// then starts on its own keyframe at or before that moment. `ends` are the
/// buffers' `end`s; an empty buffer has none and is left out.
pub fn clip_from(ends: &[Option<i64>], span: Duration) -> Option<i64> {
    ends.iter().flatten().min().map(|end| end - to_ticks(span))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 fps video with a keyframe every second, 100 bytes per frame, and one
    /// audio packet per frame that arrives just after it.
    fn fill(buffer: &mut ReplayBuffer, seconds: i64) {
        for frame in 0..seconds * 10 {
            let pts = frame * SECOND / 10;
            let picture = vec![frame as u8; 100];
            buffer.push(Packet { track: Track::Video, pts, duration: SECOND / 10, key: frame % 10 == 0, data: picture.into() }).unwrap();
            buffer.push(Packet { track: Track::Audio(0), pts, duration: SECOND / 10, key: true, data: vec![0; 10].into() }).unwrap();
        }
    }

    #[test]
    fn keeps_what_was_asked_and_starts_on_a_keyframe() {
        let mut buffer = ReplayBuffer::new(Duration::from_secs(5), usize::MAX);
        fill(&mut buffer, 60);
        let kept = buffer.kept();
        assert!(kept >= Duration::from_secs(5) && kept < Duration::from_secs(6), "kept {kept:?}");
        let first = buffer.last(Duration::from_secs(60)).into_iter().next().unwrap();
        assert!(first.track == Track::Video && first.key);
    }

    #[test]
    fn a_clip_is_never_shorter_than_asked_and_drops_early_audio() {
        let mut buffer = ReplayBuffer::new(Duration::from_secs(30), usize::MAX);
        fill(&mut buffer, 20);
        // 2.5 s back from the end (20.0 s) is 17.5 s: the keyframe before it is at 17 s.
        let clip = buffer.last(Duration::from_millis(2500));
        assert_eq!(clip[0].pts, 17 * SECOND);
        assert!(clip[0].key && clip[0].track == Track::Video);
        assert!(clip.iter().all(|p| p.pts >= 17 * SECOND));
        assert_eq!(clip.iter().filter(|p| p.track == Track::Video).count(), 30);
    }

    #[test]
    fn buffers_saved_together_cover_the_same_moments() {
        // Two sources on one clock. The second's encoder is a frame behind,
        // and its keyframes fall half a second after the first's.
        let (mut first, mut second) = (ReplayBuffer::new(Duration::from_secs(30), usize::MAX), ReplayBuffer::new(Duration::from_secs(30), usize::MAX));
        fill(&mut first, 20);
        for frame in 5..199 {
            let pts = frame * SECOND / 10;
            second.push(Packet { track: Track::Video, pts, duration: SECOND / 10, key: frame % 10 == 5, data: vec![0; 100].into() }).unwrap();
        }
        let ends = [first.end(), second.end(), ReplayBuffer::new(Duration::from_secs(1), 1).end()];
        assert_eq!(ends, [Some(20 * SECOND), Some(199 * SECOND / 10), None]);
        // Ten seconds back from the one behind: 9.9 s, whatever the empty buffer says.
        let cut = clip_from(&ends, Duration::from_secs(10)).unwrap();
        assert_eq!(cut, 99 * SECOND / 10);
        let (one, two) = (first.since(cut), second.since(cut));
        // Each starts on its own keyframe at or before the cut: 9 s and 9.5 s.
        assert_eq!((one[0].pts, two[0].pts), (9 * SECOND, 95 * SECOND / 10));
        assert!(one[0].key && two[0].key);
        // So each is at least ten seconds long.
        let length = |clip: &[Stored]| clip.last().unwrap().pts + SECOND / 10 - clip[0].pts;
        assert!(length(&one) >= 10 * SECOND && length(&two) >= 10 * SECOND);
        // And a cut further back than a buffer reaches gives all of it.
        assert_eq!(second.since(0)[0].pts, SECOND / 2);
        assert_eq!(clip_from(&[None], Duration::from_secs(5)), None);
    }

    #[test]
    fn asking_for_more_than_there_is_gives_everything() {
        let mut buffer = ReplayBuffer::new(Duration::from_secs(30), usize::MAX);
        fill(&mut buffer, 3);
        assert_eq!(buffer.last(Duration::from_secs(300)).len(), 60);
    }

    #[test]
    fn the_budget_wins_over_the_length() {
        // 110 bytes per frame pair, 1100 per second: 3000 bytes holds under three seconds.
        let mut buffer = ReplayBuffer::new(Duration::from_secs(30), 3000);
        fill(&mut buffer, 20);
        assert!(buffer.bytes() <= 3000 + 1100, "bytes {}", buffer.bytes());
        assert!(buffer.kept() < Duration::from_secs(4));
        assert!(buffer.last(Duration::from_secs(30))[0].key);
    }

    #[test]
    fn nothing_is_kept_before_the_first_keyframe() {
        let mut buffer = ReplayBuffer::new(Duration::from_secs(5), usize::MAX);
        buffer.push(Packet { track: Track::Audio(0), pts: 0, duration: 1, key: true, data: vec![0; 10].into() }).unwrap();
        buffer.push(Packet { track: Track::Video, pts: 0, duration: 1, key: false, data: vec![0; 10].into() }).unwrap();
        assert_eq!(buffer.bytes(), 0);
    }

    #[test]
    fn a_buffer_on_disk_gives_back_what_went_in_and_cleans_up_after_itself() {
        let folder = std::env::temp_dir().join(format!("kaleido-replay-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let files = || std::fs::read_dir(&folder).map_or(0, |entries| entries.count());

        let mut buffer = ReplayBuffer::on_disk(Duration::from_secs(25), usize::MAX, &folder).unwrap();
        fill(&mut buffer, 60);
        // 25 s kept in 10 s files: three or four files, not the six that were written.
        // The writing thread lets go of a dropped file once it has caught up.
        let patience = Instant::now() + Duration::from_secs(2);
        while !(3..=4).contains(&files()) && Instant::now() < patience {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!((3..=4).contains(&files()), "{} files on disk", files());
        let clip = buffer.last(Duration::from_secs(5));
        assert_eq!(clip[0].pts, 55 * SECOND);
        assert_eq!(clip[0].load().unwrap().data.as_ref(), &[(550 % 256) as u8; 100][..]);
        let mut reader = Reader::default();
        for (idx, stored) in clip.iter().enumerate() {
            assert_eq!(reader.load(stored).unwrap().data.as_ref(), stored.load().unwrap().data.as_ref(), "packet {idx}");
        }
        drop(reader);

        // A clip that is still being written keeps its files after the buffer is gone.
        drop(buffer);
        assert_eq!(clip.last().unwrap().load().unwrap().data.len(), 10);
        drop(clip);
        assert!(!folder.exists() || files() == 0, "files were left behind");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
