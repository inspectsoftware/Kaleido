//! What is done to the microphone before it is mixed and recorded: a talk key, a
//! delay, a noise gate, a compressor and a limiter. Plain arithmetic on samples,
//! so it is tested without a microphone.
use std::{collections::VecDeque, time::Duration};

/// Samples a second. All sound in the engine runs at this rate.
const RATE: f32 = 48_000.0;

/// How the microphone is treated. The default leaves it alone.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Voice {
    /// Silence the microphone while it is quieter than this, in dB below full
    /// scale (-40 is typical). `None`: no gate.
    pub gate: Option<f32>,
    /// Even out loud and quiet: above -18 dB the level rises a third as fast,
    /// and everything is lifted by 5 dB.
    pub compressor: bool,
    /// Never let a peak past -1 dB, so a shout does not distort.
    pub limiter: bool,
    /// Hold the microphone back by this long, to line it up with the picture.
    pub delay: Duration,
    /// A key that must be held to talk, or, with `true`, that mutes while held.
    /// A Windows virtual-key code. `None`: the microphone is always open.
    pub key: Option<(u32, bool)>,
}

fn db(level: f32) -> f32 {
    20.0 * level.max(1e-9).log10()
}

fn level(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// The share of the remaining way to go each sample, to get there in about `ms`.
fn step(ms: f32) -> f32 {
    1.0 - (-1.0 / (ms * 0.001 * RATE)).exp()
}

/// The state the treatment carries from one piece of sound to the next.
pub struct Processor {
    /// The recent peak level: up at once, down over about 50 ms.
    loudness: f32,
    /// How open each stage is, 0 to 1 (the compressor's can pass 1: its lift).
    gate: f32,
    squeeze: f32,
    limit: f32,
    talk: f32,
    /// Samples since the level was last above the gate.
    quiet_for: u32,
    /// The sound being held back by the delay.
    held: VecDeque<[f32; 2]>,
}

impl Default for Processor {
    fn default() -> Self {
        // The gate starts shut: the first thing recorded should not be a burst of room noise.
        Self { loudness: 0.0, gate: 0.0, squeeze: 1.0, limit: 1.0, talk: 1.0, quiet_for: u32::MAX / 2, held: VecDeque::new() }
    }
}

impl Processor {
    /// Treats the next frames of the microphone in place. `open` is what the
    /// talk key says right now.
    pub fn run(&mut self, voice: &Voice, open: bool, frames: &mut [[f32; 2]]) {
        let delay = (voice.delay.as_secs_f32() * RATE) as usize;
        for frame in frames {
            if delay > 0 || !self.held.is_empty() {
                self.held.push_back(*frame);
                // A delay made shorter drops what was held for the longer one.
                while self.held.len() > delay + 1 {
                    self.held.pop_front();
                }
                *frame = if self.held.len() > delay { self.held.pop_front().unwrap_or_default() } else { [0.0; 2] };
            }
            let peak = frame[0].abs().max(frame[1].abs());
            self.loudness = peak.max(self.loudness * (1.0 - step(50.0)));
            let heard = db(self.loudness);

            // The talk key fades over a few milliseconds: a hard cut clicks.
            self.talk += (open as u8 as f32 - self.talk) * step(5.0);
            let mut gain = self.talk;
            if let Some(threshold) = voice.gate {
                // Opens at the threshold; shuts once the level has stayed 6 dB under it for 200 ms.
                if heard > threshold {
                    self.quiet_for = 0;
                } else if heard < threshold - 6.0 {
                    self.quiet_for = self.quiet_for.saturating_add(1);
                }
                let wanted = if self.quiet_for < (0.2 * RATE) as u32 { 1.0 } else { 0.0 };
                self.gate += (wanted - self.gate) * step(if wanted > self.gate { 3.0 } else { 120.0 });
                gain *= self.gate;
            }
            if voice.compressor {
                let over = (heard + 18.0).max(0.0);
                let wanted = level(5.0 - over * (2.0 / 3.0));
                self.squeeze += (wanted - self.squeeze) * step(if wanted < self.squeeze { 8.0 } else { 150.0 });
                gain *= self.squeeze;
            }
            let mut out = [frame[0] * gain, frame[1] * gain];
            if voice.limiter {
                // Down at once, to exactly what this sample needs; back up over 100 ms.
                let (ceiling, peak) = (level(-1.0), out[0].abs().max(out[1].abs()));
                let needed = if peak > ceiling { ceiling / peak } else { 1.0 };
                self.limit = needed.min(self.limit + (1.0 - self.limit) * step(100.0));
                out = [out[0] * self.limit, out[1] * self.limit];
            }
            *frame = out;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `seconds` of a steady tone at `level`, treated; returns the treated frames.
    fn treated(processor: &mut Processor, voice: &Voice, open: bool, level: f32, seconds: f32) -> Vec<[f32; 2]> {
        let mut frames: Vec<[f32; 2]> = (0..(seconds * RATE) as usize).map(|i| [level * (i as f32 * 0.13).sin(); 2]).collect();
        // In pieces of 10 ms, as the capture thread delivers them.
        frames.chunks_mut(480).for_each(|piece| processor.run(voice, open, piece));
        frames
    }
    fn peak(frames: &[[f32; 2]]) -> f32 {
        frames.iter().fold(0.0, |peak, frame| peak.max(frame[0].abs()))
    }

    #[test]
    fn untouched_by_default() {
        let frames = treated(&mut Processor::default(), &Voice::default(), true, 0.5, 0.1);
        assert!((peak(&frames) - 0.5).abs() < 0.01);
    }

    #[test]
    fn the_gate_shuts_out_room_noise_and_lets_speech_through() {
        let voice = Voice { gate: Some(-40.0), ..Default::default() };
        let mut processor = Processor::default();
        // Room noise at -54 dB never opens it.
        assert!(peak(&treated(&mut processor, &voice, true, 0.002, 0.5)) < 0.0001);
        // Speech at -10 dB opens it within a few milliseconds.
        let speech = treated(&mut processor, &voice, true, 0.3, 0.5);
        assert!(peak(&speech[..480]) > 0.25, "the start of a word must not be cut off");
        // It stays open through a short pause, then shuts.
        let pause = treated(&mut processor, &voice, true, 0.002, 1.0);
        assert!(peak(&pause[..4800]) > 0.0015, "shut too soon: {}", peak(&pause[..4800]));
        assert!(peak(&pause[40_000..]) < 0.0001, "still open after a second of quiet");
    }

    #[test]
    fn the_compressor_brings_loud_and_quiet_closer() {
        let voice = Voice { compressor: true, ..Default::default() };
        let loud = peak(&treated(&mut Processor::default(), &voice, true, 0.9, 1.0)[24_000..]);
        let quiet = peak(&treated(&mut Processor::default(), &voice, true, 0.05, 1.0)[24_000..]);
        assert!(quiet > 0.05 * 1.6, "quiet speech should be lifted: {quiet}");
        assert!(loud < 0.6, "loud speech should be held down: {loud}");
        assert!(loud / quiet < 8.0, "18 times apart going in, {} coming out", loud / quiet);
    }

    #[test]
    fn the_limiter_lets_nothing_past_its_ceiling() {
        let voice = Voice { limiter: true, ..Default::default() };
        let mut processor = Processor::default();
        let shout = treated(&mut processor, &voice, true, 1.6, 0.3);
        assert!(peak(&shout) <= level(-1.0) + 1e-4, "{}", peak(&shout));
        // Ordinary speech afterwards comes back to its own level.
        let after = treated(&mut processor, &voice, true, 0.3, 1.0);
        assert!((peak(&after[24_000..]) - 0.3).abs() < 0.01);
    }

    #[test]
    fn the_delay_holds_sound_back_by_exactly_its_length() {
        let voice = Voice { delay: Duration::from_millis(100), ..Default::default() };
        let mut frames = vec![[0f32; 2]; 9600];
        frames[7] = [0.8; 2];
        let mut processor = Processor::default();
        frames.chunks_mut(480).for_each(|piece| processor.run(&voice, true, piece));
        let at = frames.iter().position(|frame| frame[0] != 0.0);
        assert_eq!(at, Some(7 + 4800));
    }

    #[test]
    fn the_talk_key_closes_the_microphone() {
        let mut processor = Processor::default();
        let voice = Voice::default();
        let closed = treated(&mut processor, &voice, false, 0.5, 0.2);
        assert!(peak(&closed[4800..]) < 0.001);
        let open = treated(&mut processor, &voice, true, 0.5, 0.2);
        assert!(peak(&open[4800..]) > 0.49);
    }
}
