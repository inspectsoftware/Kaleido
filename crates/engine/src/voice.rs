//! What is done to the microphone before it is mixed and recorded: a talk key, a
//! delay, noise suppression, an equalizer, a noise gate, a compressor and a
//! limiter. Plain arithmetic on samples, so it is tested without a microphone.
use std::{collections::VecDeque, sync::OnceLock, time::Duration};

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
    /// Take steady noise (a fan, hiss, hum) out of the microphone while speech
    /// goes on: by how many dB at most. 9 is light, 18 strong. `None`: off.
    /// It delays the microphone by 11 ms.
    pub suppress: Option<f32>,
    /// Neural noise suppression (RNNoise): removes both steady noise and
    /// transients such as keyboard clicks and mouse taps. Delays by 10 ms.
    pub neural_suppress: bool,
    /// Tone: dB added to the bass (under about 200 Hz), to the voice's middle
    /// (around 1.5 kHz) and to the treble (over about 6 kHz).
    pub tone: [f32; 3],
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
    cleaner: Cleaner,
    neural: Option<NeuralCleaner>,
    tone: Tone,
}

impl Default for Processor {
    fn default() -> Self {
        // The gate starts shut: the first thing recorded should not be a burst of room noise.
        Self { loudness: 0.0, gate: 0.0, squeeze: 1.0, limit: 1.0, talk: 1.0, quiet_for: u32::MAX / 2, held: VecDeque::new(), cleaner: Cleaner::default(), neural: None, tone: Tone::default() }
    }
}

impl Processor {
    /// Treats the next frames of the microphone in place. `open` is what the
    /// talk key says right now.
    pub fn run(&mut self, voice: &Voice, open: bool, frames: &mut [[f32; 2]]) {
        let delay = (voice.delay.as_secs_f32() * RATE) as usize;
        if voice.neural_suppress {
            self.neural.get_or_insert_with(NeuralCleaner::new).run(frames);
        } else if let Some(most) = voice.suppress {
            self.cleaner.run(most, frames);
        }
        self.tone.run(voice.tone, frames);
        if voice.gate.is_none() && !voice.compressor && !voice.limiter && delay == 0 && self.held.is_empty() && open && (self.talk - 1.0).abs() < 1e-6 {
            return;
        }
        let need_db = voice.gate.is_some() || voice.compressor;
        let (s50, s5, s3, s120, s8, s150, s100) = (step(50.0), step(5.0), step(3.0), step(120.0), step(8.0), step(150.0), step(100.0));
        let (decay50, ceiling, hold) = (1.0 - s50, level(-1.0), (0.2 * RATE) as u32);
        let open_target = open as u8 as f32;
        for frame in frames {
            if delay > 0 || !self.held.is_empty() {
                self.held.push_back(*frame);
                while self.held.len() > delay + 1 {
                    self.held.pop_front();
                }
                *frame = if self.held.len() > delay { self.held.pop_front().unwrap_or_default() } else { [0.0; 2] };
            }
            let heard = if need_db {
                let peak = frame[0].abs().max(frame[1].abs());
                self.loudness = peak.max(self.loudness * decay50);
                db(self.loudness)
            } else {
                0.0
            };

            self.talk += (open_target - self.talk) * s5;
            let mut gain = self.talk;
            if let Some(threshold) = voice.gate {
                if heard > threshold {
                    self.quiet_for = 0;
                } else if heard < threshold - 6.0 {
                    self.quiet_for = self.quiet_for.saturating_add(1);
                }
                let wanted = if self.quiet_for < hold { 1.0 } else { 0.0 };
                self.gate += (wanted - self.gate) * if wanted > self.gate { s3 } else { s120 };
                gain *= self.gate;
            }
            if voice.compressor {
                let over = (heard + 18.0).max(0.0);
                let wanted = level(5.0 - over * (2.0 / 3.0));
                self.squeeze += (wanted - self.squeeze) * if wanted < self.squeeze { s8 } else { s150 };
                gain *= self.squeeze;
            }
            let mut out = [frame[0] * gain, frame[1] * gain];
            if voice.limiter {
                let peak = out[0].abs().max(out[1].abs());
                let needed = if peak > ceiling { ceiling / peak } else { 1.0 };
                self.limit = needed.min(self.limit + (1.0 - self.limit) * s100);
                out = [out[0] * self.limit, out[1] * self.limit];
            }
            *frame = out;
        }
    }
}

/// How many samples the noise suppressor looks at together, and how far it
/// moves on each time: half, so that every sample is seen twice.
const BLOCK: usize = 512;
const HOP: usize = BLOCK / 2;

struct FftTables {
    window: [f32; BLOCK],
    bitrev: [usize; BLOCK],
    twiddles: Vec<(f32, f32)>,
}

fn fft_tables() -> &'static FftTables {
    static TABLES: OnceLock<FftTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut window = [0.0f32; BLOCK];
        for (i, slot) in window.iter_mut().enumerate() {
            *slot = (std::f32::consts::PI * (i as f32 + 0.5) / BLOCK as f32).sin();
        }
        let mut bitrev = [0usize; BLOCK];
        let mut j = 0;
        for slot in &mut bitrev {
            *slot = j;
            let mut bit = BLOCK >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
        }
        let mut twiddles = Vec::with_capacity(BLOCK);
        let mut size = 2;
        while size <= BLOCK {
            let turn = -std::f32::consts::TAU / size as f32;
            for k in 0..size / 2 {
                let angle = turn * k as f32;
                twiddles.push((angle.cos(), angle.sin()));
            }
            size *= 2;
        }
        FftTables { window, bitrev, twiddles }
    })
}

/// Takes steady noise out of a signal. It splits the sound into 257 narrow
/// bands, keeps for each band a running idea of how loud the noise alone is
/// (its usual loudness while nothing stands out), and turns each band down by
/// as much as the noise makes up of it. Speech, which comes and goes, stands
/// well above that floor and passes; a fan, which is always there, is the
/// floor. So is any other sound that never changes, such as a held note.
///
/// This is the classic method ("spectral subtraction"), not a learned denoiser:
/// it does nothing against noise that changes, such as a keyboard.
struct Cleaner {
    /// Sound that has come in and not been worked on yet, and worked-on sound waiting to go out.
    coming: Vec<[f32; 2]>,
    going: VecDeque<[f32; 2]>,
    /// The second half of the last block's result, which overlaps the next one's first half.
    tail: [[f32; HOP]; 2],
    /// For each band: its smoothed loudness, the noise floor, and how far it is turned down.
    loud: [f32; BLOCK / 2 + 1],
    floor: [f32; BLOCK / 2 + 1],
    turned: [f32; BLOCK / 2 + 1],
    scratch: [[(f32, f32); BLOCK]; 2],
    blocks: u32,
}

impl Default for Cleaner {
    fn default() -> Self {
        Self {
            coming: Vec::with_capacity(BLOCK * 2),
            going: vec![[0.0; 2]; BLOCK].into(),
            tail: [[0.0; HOP]; 2],
            loud: [0.0; BLOCK / 2 + 1],
            floor: [0.0; BLOCK / 2 + 1],
            turned: [1.0; BLOCK / 2 + 1],
            scratch: [[(0.0, 0.0); BLOCK]; 2],
            blocks: 0,
        }
    }
}

impl Cleaner {
    fn run(&mut self, most: f32, frames: &mut [[f32; 2]]) {
        self.coming.extend_from_slice(frames);
        let least = level(-most.abs());
        while self.coming.len() >= BLOCK {
            self.block(least);
            self.coming.drain(..HOP);
        }
        for frame in frames {
            *frame = self.going.pop_front().unwrap_or_default();
        }
    }

    fn block(&mut self, least: f32) {
        let tables = fft_tables();
        for channel in 0..2 {
            for i in 0..BLOCK {
                self.scratch[channel][i] = (self.coming[i][channel] * tables.window[i], 0.0);
            }
            transform(&mut self.scratch[channel], false);
        }
        self.blocks += 1;
        for band in 0..=BLOCK / 2 {
            let l = self.scratch[0][band];
            let r = self.scratch[1][band];
            let power = (l.0 * l.0 + l.1 * l.1 + r.0 * r.0 + r.1 * r.1) * 0.5;
            self.loud[band] = if self.blocks == 1 { power } else { 0.8 * self.loud[band] + 0.2 * power };
            let floor = self.floor[band];
            self.floor[band] = if self.blocks == 1 {
                power
            } else if self.loud[band] < floor * 4.0 {
                0.97 * floor + 0.03 * power
            } else {
                floor * 1.0005
            };
            let wanted = (1.0 - 3.0 * self.floor[band] / self.loud[band].max(1e-12)).max(0.0).sqrt().max(least);
            self.turned[band] = 0.5 * self.turned[band] + 0.5 * wanted;
        }
        for channel in 0..2 {
            let bands = &mut self.scratch[channel];
            for band in 0..BLOCK {
                let gain = self.turned[band.min(BLOCK - band)];
                bands[band] = (bands[band].0 * gain, bands[band].1 * gain);
            }
            transform(bands, true);
            for i in 0..HOP {
                let sample = bands[i].0 * tables.window[i] + self.tail[channel][i];
                if channel == 0 {
                    self.going.push_back([sample, 0.0]);
                } else {
                    let at = self.going.len() - HOP + i;
                    self.going[at][1] = sample;
                }
                self.tail[channel][i] = bands[i + HOP].0 * tables.window[i + HOP];
            }
        }
    }
}

fn transform(data: &mut [(f32, f32)], back: bool) {
    debug_assert_eq!(data.len(), BLOCK);
    let tables = fft_tables();
    for i in 0..BLOCK {
        let j = tables.bitrev[i];
        if i < j {
            data.swap(i, j);
        }
    }
    let sign = if back { -1.0 } else { 1.0 };
    let mut size = 2;
    let mut tw_offset = 0;
    while size <= BLOCK {
        let half = size / 2;
        let tw = &tables.twiddles[tw_offset..tw_offset + half];
        for start in (0..BLOCK).step_by(size) {
            for k in 0..half {
                let (cos, sin) = (tw[k].0, tw[k].1 * sign);
                let (a, b) = (data[start + k], data[start + k + half]);
                let b = (b.0 * cos - b.1 * sin, b.0 * sin + b.1 * cos);
                data[start + k] = (a.0 + b.0, a.1 + b.1);
                data[start + k + half] = (a.0 - b.0, a.1 - b.1);
            }
        }
        tw_offset += half;
        size *= 2;
    }
    if back {
        let inv = 1.0 / BLOCK as f32;
        data.iter_mut().for_each(|value| *value = (value.0 * inv, value.1 * inv));
    }
}

/// A three-band tone control: bass, the middle of the voice, treble.
#[derive(Default)]
struct Tone {
    set: [f32; 3],
    /// For each band, the filter's five numbers; and for each band and channel, what it remembers.
    filters: [[f32; 5]; 3],
    memory: [[[f32; 2]; 2]; 3],
}

impl Tone {
    fn run(&mut self, gains: [f32; 3], frames: &mut [[f32; 2]]) {
        if gains != self.set {
            self.set = gains;
            self.filters = [filter(0, 200.0, gains[0]), filter(1, 1500.0, gains[1]), filter(2, 6000.0, gains[2])];
        }
        for (band, &[b0, b1, b2, a1, a2]) in self.filters.iter().enumerate().filter(|(band, _)| gains[*band] != 0.0) {
            for frame in frames.iter_mut() {
                for (channel, sample) in frame.iter_mut().enumerate() {
                    let memory = &mut self.memory[band][channel];
                    let out = b0 * *sample + memory[0];
                    memory[0] = b1 * *sample - a1 * out + memory[1];
                    memory[1] = b2 * *sample - a2 * out;
                    *sample = out;
                }
            }
        }
    }
}

/// The five numbers of a second-order filter (the "Audio EQ Cookbook" ones): a
/// shelf under `hertz` for kind 0, a bell round it for kind 1, a shelf over it
/// for kind 2, each lifting or lowering by `db`.
fn filter(kind: usize, hertz: f32, db: f32) -> [f32; 5] {
    let a = 10f32.powf(db / 40.0);
    let w = std::f32::consts::TAU * hertz / RATE;
    let (sin, cos) = (w.sin(), w.cos());
    // A gentle slope for the shelves, a broad bell for the middle.
    let alpha = sin / 2.0 / if kind == 1 { 0.9 } else { std::f32::consts::FRAC_1_SQRT_2 };
    let root = 2.0 * a.sqrt() * alpha;
    let (b, a) = match kind {
        0 => ([a * ((a + 1.0) - (a - 1.0) * cos + root), 2.0 * a * ((a - 1.0) - (a + 1.0) * cos), a * ((a + 1.0) - (a - 1.0) * cos - root)], [(a + 1.0) + (a - 1.0) * cos + root, -2.0 * ((a - 1.0) + (a + 1.0) * cos), (a + 1.0) + (a - 1.0) * cos - root]),
        1 => ([1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a], [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a]),
        _ => ([a * ((a + 1.0) + (a - 1.0) * cos + root), -2.0 * a * ((a - 1.0) + (a + 1.0) * cos), a * ((a + 1.0) + (a - 1.0) * cos - root)], [(a + 1.0) - (a - 1.0) * cos + root, 2.0 * ((a - 1.0) - (a + 1.0) * cos), (a + 1.0) - (a - 1.0) * cos - root]),
    };
    [b[0] / a[0], b[1] / a[0], b[2] / a[0], a[1] / a[0], a[2] / a[0]]
}

struct NeuralCleaner {
    states: [Box<nnnoiseless::DenoiseState<'static>>; 2],
    coming: Vec<[f32; 2]>,
    going: VecDeque<[f32; 2]>,
}

impl NeuralCleaner {
    fn new() -> Self {
        let frame = nnnoiseless::DenoiseState::FRAME_SIZE;
        Self {
            states: [nnnoiseless::DenoiseState::new(), nnnoiseless::DenoiseState::new()],
            coming: Vec::with_capacity(frame * 2),
            going: vec![[0.0; 2]; frame].into(),
        }
    }

    fn run(&mut self, frames: &mut [[f32; 2]]) {
        let size = nnnoiseless::DenoiseState::FRAME_SIZE;
        self.coming.extend_from_slice(frames);
        while self.coming.len() >= size {
            let (mut in_l, mut in_r) = ([0f32; nnnoiseless::DenoiseState::FRAME_SIZE], [0f32; nnnoiseless::DenoiseState::FRAME_SIZE]);
            let (mut out_l, mut out_r) = ([0f32; nnnoiseless::DenoiseState::FRAME_SIZE], [0f32; nnnoiseless::DenoiseState::FRAME_SIZE]);
            for i in 0..size {
                // RNNoise operates on 16-bit PCM scale floats (-32768..32767).
                in_l[i] = self.coming[i][0] * 32767.0;
                in_r[i] = self.coming[i][1] * 32767.0;
            }
            self.states[0].process_frame(&mut out_l, &in_l);
            self.states[1].process_frame(&mut out_r, &in_r);
            for i in 0..size {
                self.going.push_back([(out_l[i] / 32767.0).clamp(-1.0, 1.0), (out_r[i] / 32767.0).clamp(-1.0, 1.0)]);
            }
            self.coming.drain(..size);
        }
        for frame in frames {
            *frame = self.going.pop_front().unwrap_or_default();
        }
    }
}

/// Detects sustained microphone loudness spikes (shouts, laughter, hype moments)
/// to trigger automatic bookmarks while ignoring short transients like coughs or
/// keyboard taps.
pub struct SpikeDetector {
    held: usize,
    cooldown: usize,
}

impl Default for SpikeDetector {
    fn default() -> Self {
        Self { held: 0, cooldown: 0 }
    }
}

impl SpikeDetector {
    /// Feeds processed stereo 48 kHz frames and returns `true` when loudness stays
    /// at or above `threshold_db` for at least 350 ms outside the 15 s cooldown.
    pub fn feed(&mut self, threshold_db: Option<f32>, frames: &[[f32; 2]]) -> bool {
        let Some(threshold) = threshold_db else {
            self.held = 0;
            self.cooldown = self.cooldown.saturating_sub(frames.len());
            return false;
        };
        const HOLD_SAMPLES: usize = (0.35 * RATE) as usize;
        const COOLDOWN_SAMPLES: usize = (15.0 * RATE) as usize;
        let mut triggered = false;
        for chunk in frames.chunks(480) {
            let n = chunk.len();
            if self.cooldown > 0 {
                self.cooldown = self.cooldown.saturating_sub(n);
                self.held = 0;
                continue;
            }
            let sum_sq: f32 = chunk.iter().map(|f| f[0] * f[0] + f[1] * f[1]).sum();
            let rms = (sum_sq / (2 * n) as f32).sqrt();
            if db(rms) >= threshold {
                self.held += n;
                if self.held >= HOLD_SAMPLES {
                    self.held = 0;
                    self.cooldown = COOLDOWN_SAMPLES;
                    triggered = true;
                }
            } else {
                self.held = self.held.saturating_sub(n * 2);
            }
        }
        triggered
    }
}

/// Smoothly attenuates system/game/music audio while speech is active on the
/// microphone, then restores full gain after a short hold.
pub struct Ducker {
    env: f32,
    gain: f32,
    hold: u32,
}

impl Default for Ducker {
    fn default() -> Self {
        Self { env: 0.0, gain: 1.0, hold: 0 }
    }
}

impl Ducker {
    /// Applies smooth sidechain attenuation driven by processed microphone `mic`
    /// frames to every buffer in `targets`. `duck_db` is negative dB (`-6.0`, `-12.0`);
    /// `None` disables ducking and smoothly releases back to unity.
    pub fn apply(&mut self, duck_db: Option<f32>, mic: &[[f32; 2]], targets: &mut [&mut [[f32; 2]]]) {
        let Some(reduction) = duck_db.filter(|d| d.is_finite() && *d < -0.1) else {
            self.hold = 0;
            self.env = 0.0;
            if (self.gain - 1.0).abs() < 1e-4 {
                self.gain = 1.0;
                return;
            }
            let s_rel = step(150.0);
            for i in 0..mic.len() {
                self.gain += (1.0 - self.gain) * s_rel;
                for buf in targets.iter_mut() {
                    if let Some(f) = buf.get_mut(i) {
                        f[0] *= self.gain;
                        f[1] *= self.gain;
                    }
                }
            }
            return;
        };
        let threshold = level(-32.0);
        let floor = level(reduction.clamp(-24.0, 0.0));
        let (s_env, s_att, s_rel) = (step(30.0), step(25.0), step(400.0));
        let hold_samples = (0.25 * RATE) as u32;
        for (i, frame) in mic.iter().enumerate() {
            let peak = frame[0].abs().max(frame[1].abs());
            self.env = peak.max(self.env * (1.0 - s_env));
            if self.env >= threshold {
                self.hold = hold_samples;
            } else {
                self.hold = self.hold.saturating_sub(1);
            }
            let wanted = if self.hold > 0 { floor } else { 1.0 };
            self.gain += (wanted - self.gain) * if wanted < self.gain { s_att } else { s_rel };
            for buf in targets.iter_mut() {
                if let Some(f) = buf.get_mut(i) {
                    f[0] *= self.gain;
                    f[1] *= self.gain;
                }
            }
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

    /// The loudness (root mean square) of the left channel.
    fn rms(frames: &[[f32; 2]]) -> f32 {
        (frames.iter().map(|frame| frame[0] * frame[0]).sum::<f32>() / frames.len() as f32).sqrt()
    }
    /// Hiss: the same made-up random numbers every time, about -34 dB.
    fn hiss(seconds: f32) -> Vec<[f32; 2]> {
        let mut seed = 12345u32;
        (0..(seconds * RATE) as usize)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [((seed >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.07; 2]
            })
            .collect()
    }

    #[test]
    fn a_transform_and_back_gives_the_block_again() {
        let block: Vec<(f32, f32)> = (0..BLOCK).map(|i| ((i as f32 * 0.37).sin() + (i as f32 * 0.011).cos(), 0.0)).collect();
        let mut there = block.clone();
        transform(&mut there, false);
        // A pure tone that fits the block 16 times lands in band 16 alone.
        let mut tone: Vec<(f32, f32)> = (0..BLOCK).map(|i| ((std::f32::consts::TAU * 16.0 * i as f32 / BLOCK as f32).cos(), 0.0)).collect();
        transform(&mut tone, false);
        assert!((tone[16].0 - BLOCK as f32 / 2.0).abs() < 0.01 && tone[15].0.abs() < 0.01 && tone[17].0.abs() < 0.01);
        transform(&mut there, true);
        assert!(block.iter().zip(&there).all(|(a, b)| (a.0 - b.0).abs() < 1e-3 && b.1.abs() < 1e-3));
    }

    #[test]
    fn noise_suppression_takes_out_hiss_and_keeps_the_voice() {
        let voice = Voice { suppress: Some(18.0), ..Default::default() };
        let mut processor = Processor::default();
        // Two seconds of hiss alone: once it has been heard, most of it is gone.
        let mut alone = hiss(2.0);
        let before = rms(&alone[48_000..]);
        alone.chunks_mut(480).for_each(|piece| processor.run(&voice, true, piece));
        let after = rms(&alone[48_000..]);
        assert!(db(after) < db(before) - 12.0, "hiss went from {:.1} to {:.1} dB", db(before), db(after));
        // Then a 1 kHz tone at -10 dB in the same hiss: the tone comes through whole.
        let mut spoken: Vec<[f32; 2]> = hiss(1.0).iter().enumerate().map(|(i, noise)| [noise[0] + 0.3 * (std::f32::consts::TAU * 1000.0 * i as f32 / RATE).sin(); 2]).collect();
        spoken.chunks_mut(480).for_each(|piece| processor.run(&voice, true, piece));
        let tone = db(rms(&spoken[24_000..])) - db(0.3 / std::f32::consts::SQRT_2);
        assert!(tone.abs() < 1.0, "the tone changed by {tone:.2} dB");

        // Asked to take out nothing, it hands the sound on unchanged but for the wait:
        // taking the sound apart into bands and putting it together again loses nothing.
        let mut clean: Vec<[f32; 2]> = (0..48_000).map(|i| [0.3 * (std::f32::consts::TAU * 440.0 * i as f32 / RATE).sin(); 2]).collect();
        let original = clean.clone();
        let mut processor = Processor::default();
        clean.chunks_mut(480).for_each(|piece| processor.run(&Voice { suppress: Some(0.0), ..Default::default() }, true, piece));
        assert!(clean[..BLOCK].iter().all(|frame| frame[0] == 0.0), "the first 512 samples out are the wait");
        let worst = (4800..40_000).map(|i| (clean[i + BLOCK][0] - original[i][0]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.001, "the sound was changed by up to {worst}");
    }

    #[test]
    fn the_tone_control_lifts_and_lowers_its_own_band_only() {
        let level_of = |hertz: f32, tone: [f32; 3]| {
            let mut frames: Vec<[f32; 2]> = (0..48_000).map(|i| [0.1 * (std::f32::consts::TAU * hertz * i as f32 / RATE).sin(); 2]).collect();
            Processor::default().run(&Voice { tone, ..Default::default() }, true, &mut frames);
            db(rms(&frames[24_000..])) - db(0.1 / std::f32::consts::SQRT_2)
        };
        // Bass up 6 dB: 60 Hz rises by about that, 5 kHz does not move.
        assert!((level_of(60.0, [6.0, 0.0, 0.0]) - 6.0).abs() < 0.7);
        assert!(level_of(5000.0, [6.0, 0.0, 0.0]).abs() < 0.3);
        // Treble down 6 dB: 12 kHz falls, 300 Hz does not move.
        assert!((level_of(12_000.0, [0.0, 0.0, -6.0]) + 6.0).abs() < 0.7);
        assert!(level_of(300.0, [0.0, 0.0, -6.0]).abs() < 0.3);
        // The middle of the voice up 3 dB: 1.5 kHz rises, 100 Hz and 12 kHz stay.
        assert!((level_of(1500.0, [0.0, 3.0, 0.0]) - 3.0).abs() < 0.4);
        assert!(level_of(100.0, [0.0, 3.0, 0.0]).abs() < 0.3 && level_of(12_000.0, [0.0, 3.0, 0.0]).abs() < 0.3);
        assert!(level_of(1000.0, [0.0; 3]).abs() < 0.01, "with nothing set, nothing is touched");
    }

    #[test]
    fn neural_suppression_removes_broadband_noise_and_keeps_finite() {
        let voice = Voice { neural_suppress: true, ..Default::default() };
        let mut processor = Processor::default();
        let mut noisy = hiss(2.0);
        let before = rms(&noisy[48_000..]);
        noisy.chunks_mut(480).for_each(|piece| processor.run(&voice, true, piece));
        let after = rms(&noisy[48_000..]);
        assert!(noisy.iter().all(|f| f[0].is_finite() && f[1].is_finite()));
        assert!(db(after) < db(before) - 10.0, "noise went from {:.1} to {:.1} dB", db(before), db(after));
    }

    #[test]
    fn spike_detector_ignores_brief_pops_triggers_on_sustained_shout_and_cools_down() {
        let mut det = SpikeDetector::default();
        let tone = |amp: f32, ms: usize| -> Vec<[f32; 2]> {
            let n = (RATE as usize * ms) / 1000;
            (0..n).map(|i| [amp * (i as f32 * 0.13).sin(); 2]).collect()
        };
        // Quiet speech (-30 dB) never triggers at -12 dB.
        assert!(!det.feed(Some(-12.0), &tone(0.03, 1000)));
        // Brief loud pop (120 ms at -3 dB) is ignored.
        assert!(!det.feed(Some(-12.0), &tone(0.7, 120)));
        assert!(!det.feed(Some(-12.0), &tone(0.0, 500)));
        // Sustained loud shout (450 ms) triggers once.
        assert!(det.feed(Some(-12.0), &tone(0.7, 450)));
        // Inside 15 s cooldown: does not re-trigger.
        assert!(!det.feed(Some(-12.0), &tone(0.7, 500)));
        // Advance 15.5 s of silence, then shout again: triggers again.
        assert!(!det.feed(Some(-12.0), &tone(0.0, 15_500)));
        assert!(det.feed(Some(-12.0), &tone(0.7, 450)));
    }

    #[test]
    fn ducker_attenuates_during_speech_and_releases_after_pause() {
        let mut ducker = Ducker::default();
        let mut game = vec![[0.5f32; 2]; 48_000];
        let silent = vec![[0.0f32; 2]; 48_000];
        ducker.apply(Some(-12.0), &silent, &mut [&mut game[..]]);
        assert!((peak(&game) - 0.5).abs() < 0.01, "silence must not duck game audio");

        let speech: Vec<[f32; 2]> = (0..48_000).map(|i| [0.3 * (i as f32 * 0.13).sin(); 2]).collect();
        let mut game = vec![[0.5f32; 2]; 48_000];
        for (m, g) in speech.chunks(480).zip(game.chunks_mut(480)) {
            ducker.apply(Some(-12.0), m, &mut [g]);
        }
        let ducked_db = db(peak(&game[24_000..]) / 0.5);
        assert!((ducked_db + 12.0).abs() < 0.6, "expected ~-12 dB ducking, got {ducked_db:.2} dB");

        let mut after = vec![[0.5f32; 2]; 96_000];
        let pause = vec![[0.0f32; 2]; 96_000];
        for (m, g) in pause.chunks(480).zip(after.chunks_mut(480)) {
            ducker.apply(Some(-12.0), m, &mut [g]);
        }
        assert!(peak(&after[..4800]) < 0.25, "hold should prevent instant pumping");
        assert!(peak(&after[80_000..]) > 0.46, "should release back near unity");
    }
}