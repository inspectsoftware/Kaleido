//! The replay buffer: the newest encoded packets, kept in memory so a clip can be
//! cut from them without encoding anything again. Plain logic, no hardware.
use std::{collections::VecDeque, sync::Arc, time::Duration};

/// Times are in 100 ns units, the unit Media Foundation uses.
pub const SECOND: i64 = 10_000_000;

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

pub struct ReplayBuffer {
    keep: i64,
    budget: usize,
    packets: VecDeque<Packet>,
    bytes: usize,
}

impl ReplayBuffer {
    /// Keeps at least `keep` of the newest packets, unless that would take more
    /// than `budget_bytes`: then it keeps less, and `kept` says how much.
    pub fn new(keep: Duration, budget_bytes: usize) -> Self {
        Self { keep: to_ticks(keep), budget: budget_bytes, packets: VecDeque::new(), bytes: 0 }
    }

    pub fn set_keep(&mut self, keep: Duration) {
        self.keep = to_ticks(keep);
        self.evict();
    }

    pub fn push(&mut self, packet: Packet) {
        // The buffer must start on a keyframe, or nothing in it can be decoded.
        if self.packets.is_empty() && !(packet.track == Track::Video && packet.key) {
            return;
        }
        self.bytes += packet.data.len();
        self.packets.push_back(packet);
        self.evict();
    }

    /// The packets for a clip of the last `span`. It starts on the keyframe at or
    /// before that point, so it can be a little longer than asked, never shorter.
    /// Audio from before that keyframe is left out.
    pub fn last(&self, span: Duration) -> Vec<Packet> {
        let Some(end) = self.end() else { return Vec::new() };
        let cut = end - to_ticks(span);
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
    fn end(&self) -> Option<i64> {
        self.packets.iter().rev().find(|p| p.track == Track::Video).map(|p| p.pts + p.duration)
    }

    /// Drops whole groups of pictures from the front while what is left still
    /// covers `keep`, or while the buffer is over its memory budget.
    fn evict(&mut self) {
        while let Some(end) = self.end() {
            let next_key = self.packets.iter().enumerate().skip(1).find(|(_, p)| p.track == Track::Video && p.key);
            let Some((index, key_pts)) = next_key.map(|(i, p)| (i, p.pts)) else { return };
            if end - key_pts < self.keep && self.bytes <= self.budget {
                return;
            }
            for packet in self.packets.drain(..index) {
                self.bytes -= packet.data.len();
            }
        }
    }
}

fn to_ticks(d: Duration) -> i64 {
    (d.as_nanos() / 100) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 fps video with a keyframe every second, 100 bytes per frame, and one
    /// audio packet per frame that arrives just after it.
    fn fill(buffer: &mut ReplayBuffer, seconds: i64) {
        for frame in 0..seconds * 10 {
            let pts = frame * SECOND / 10;
            buffer.push(Packet { track: Track::Video, pts, duration: SECOND / 10, key: frame % 10 == 0, data: vec![0; 100].into() });
            buffer.push(Packet { track: Track::Audio(0), pts, duration: SECOND / 10, key: true, data: vec![0; 10].into() });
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
    fn asking_for_more_than_there_is_gives_everything() {
        let mut buffer = ReplayBuffer::new(Duration::from_secs(30), usize::MAX);
        fill(&mut buffer, 3);
        assert_eq!(buffer.last(Duration::from_secs(300)).len(), 60);
    }

    #[test]
    fn the_memory_budget_wins_over_the_length() {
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
        buffer.push(Packet { track: Track::Audio(0), pts: 0, duration: 1, key: true, data: vec![0; 10].into() });
        buffer.push(Packet { track: Track::Video, pts: 0, duration: 1, key: false, data: vec![0; 10].into() });
        assert_eq!(buffer.bytes(), 0);
    }
}
