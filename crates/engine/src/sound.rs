//! Sounds at a hotkey: a WAV, MP3 or M4A file mixed into what is recorded, and
//! never played on the user's speakers.
//!
//! The file is decoded on a thread of its own by Windows (Media Foundation's
//! source reader) to the mixer's format, 48 kHz stereo. The sound thread then
//! adds it to the tracks it sends to the encoder, so it is in recordings,
//! instant replay and a live stream. Nothing here opens an output device: the
//! only way out of Kaleido for these samples is the encoder.
//!
//! One sound plays at a time. A new one, or the same one again, takes the place
//! of the one playing: pressing hotkeys in a hurry then never piles several
//! loud sounds onto the mix, and the way to cut a long sound short is another.
use crate::audio::RATE;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{
    Win32::Media::MediaFoundation::*,
    core::{HSTRING, Result},
};

/// A sound to play into the recording.
#[derive(Clone, PartialEq, Debug)]
pub struct Sound {
    /// A WAV, MP3, M4A (AAC) or WMA file: what Windows can decode.
    pub file: PathBuf,
    /// As a multiplier: 1.0 is as loud as the file.
    pub volume: f32,
}

/// The longest stretch of a file that is played. A sound is held in memory
/// whole, a minute of it is 23 MB, and alerts are short.
const LONGEST: Duration = Duration::from_secs(60);

/// A decoded sound, and the moment it was asked for.
pub(crate) struct Cue {
    samples: Arc<[[f32; 2]]>,
    volume: f32,
    asked: Instant,
}

/// The sound asked for last and not yet taken up by the sound thread. It
/// outlives the sound thread, which starts again with every pipeline.
pub(crate) type Deck = Arc<Mutex<Option<Cue>>>;

/// Decodes `sound` and hands it to the sound thread. Trouble reading it is
/// said through `fail`.
pub(crate) fn play(deck: &Deck, sound: Sound, fail: impl Fn(String) + Send + 'static) {
    let (deck, asked) = (deck.clone(), Instant::now());
    let _ = std::thread::Builder::new().name("kaleido-sound".into()).spawn(move || match decode(&sound.file) {
        Ok(samples) if !samples.is_empty() => *deck.lock().unwrap() = Some(Cue { samples: samples.into(), volume: sound.volume.clamp(0.0, 1.0), asked }),
        Ok(_) => fail(format!("{} has no sound in it", sound.file.display())),
        Err(e) => fail(format!("Kaleido could not read {}: {}", sound.file.display(), e.message())),
    });
}

/// The sound playing on one sound thread, laid on that thread's timeline:
/// frame `n` is the sound of `n / RATE` seconds after the thread started.
#[derive(Default)]
pub(crate) struct Player {
    /// The samples, their volume, and the frame the first one goes at.
    playing: Option<(Arc<[[f32; 2]]>, f32, u64)>,
}

impl Player {
    /// Takes up the sound asked for last, if there is a new one. `started` is
    /// the moment of frame 0, and `next` the first frame not mixed yet. The
    /// sound goes where it was asked for, so a quickly decoded one is in step
    /// with the picture; one that took longer to decode starts at `next`. A
    /// sound asked for before this thread started is for nobody: it is dropped.
    pub(crate) fn follow(&mut self, deck: &Deck, started: Instant, next: u64) {
        let Some(cue) = deck.lock().unwrap().take() else { return };
        let Some(after) = cue.asked.checked_duration_since(started) else { return };
        let at = (after.as_nanos() * RATE as u128 / 1_000_000_000) as u64;
        self.playing = Some((cue.samples, cue.volume, at.max(next)));
    }

    /// Adds the sound to `into`, a piece of a track that begins at frame `first`.
    pub(crate) fn mix(&self, into: &mut [[f32; 2]], first: u64) {
        let Some((samples, volume, start)) = &self.playing else { return };
        for (n, frame) in (first..).zip(into.iter_mut()) {
            let Some(sound) = n.checked_sub(*start).and_then(|at| samples.get(at as usize)) else { continue };
            *frame = [frame[0] + sound[0] * volume, frame[1] + sound[1] * volume];
        }
    }

    /// Lets go of a sound that has played to its end by frame `next`.
    pub(crate) fn done(&mut self, next: u64) {
        if self.playing.as_ref().is_some_and(|(samples, _, start)| start + samples.len() as u64 <= next) {
            self.playing = None;
        }
    }

    pub(crate) fn is_playing(&self) -> bool {
        self.playing.is_some()
    }
}

/// The first sound track of a file as 48 kHz stereo, at most `LONGEST` of it.
pub(crate) fn decode(file: &Path) -> Result<Vec<[f32; 2]>> {
    decode_track(file, 0)
}

/// Sound track `track` of a file as 48 kHz stereo, in Windows' numbering of
/// the file's sound tracks. In a file with several that is not the file's own
/// order: Windows lists a Kaleido recording's tracks last first. The hardware
/// tests read recordings back with it.
pub fn decode_track(file: &Path, track: usize) -> Result<Vec<[f32; 2]>> {
    decode_limited(file, track, LONGEST)
}

/// Decodes a full audio track (up to 2 hours) as 48 kHz stereo for editing and offline export.
pub fn decode_full(file: &Path, track: usize) -> Result<Vec<[f32; 2]>> {
    decode_limited(file, track, Duration::from_secs(7200))
}

fn decode_limited(file: &Path, track: usize, limit: Duration) -> Result<Vec<[f32; 2]>> {
    crate::reader::media_foundation();
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), None)?;
        // Streams are numbered from 0 until Windows says there are no more.
        let kinds = (0..64).map_while(|stream| reader.GetNativeMediaType(stream, 0).ok().map(|kind| (stream, kind)));
        let mut sounds = kinds.filter(|(_, kind)| kind.GetGUID(&MF_MT_MAJOR_TYPE).is_ok_and(|major| major == MFMediaType_Audio));
        let audio = sounds.nth(track).map(|(stream, _)| stream).ok_or_else(|| windows::core::Error::from(MF_E_INVALIDSTREAMNUMBER))?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(audio, true)?;
        // Windows resamples and mixes down itself when asked to. Where it will
        // not, it is asked for floats as the file has them, and they are fitted here.
        if reader.SetCurrentMediaType(audio, None, &float(RATE, 2)?).is_err() {
            let native = reader.GetNativeMediaType(audio, 0)?;
            let (rate, channels) = (native.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, native.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?);
            reader.SetCurrentMediaType(audio, None, &float(rate, channels)?)?;
        }
        let given = reader.GetCurrentMediaType(audio)?;
        let (rate, channels) = (given.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, given.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize);
        let most = (limit.as_secs() * rate as u64) as usize * channels;
        let mut samples: Vec<f32> = Vec::new();
        while samples.len() < most {
            let (mut flags, mut sample) = (0u32, None);
            reader.ReadSample(audio, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if let Some(sample) = sample {
                let bytes = crate::encode::bytes(&sample)?;
                samples.extend(bytes.chunks_exact(4).map(|four| f32::from_le_bytes([four[0], four[1], four[2], four[3]])));
            }
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 | MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                break;
            }
        }
        samples.truncate(most - most % channels);
        Ok(fit(&samples, channels, rate))
    }
}

/// The media type of 32-bit float sound.
fn float(rate: u32, channels: u32) -> Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
        kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
        kind.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels * 4)?;
        kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * channels * 4)?;
        Ok(kind)
    }
}

/// Interleaved samples with `channels` channels at `rate` brought to 48 kHz
/// stereo. One channel goes to both sides; past two, the first two are kept
/// (left and right in every Windows layout). Another rate is resampled by
/// straight-line interpolation, as the sound thread does with devices.
fn fit(samples: &[f32], channels: usize, rate: u32) -> Vec<[f32; 2]> {
    let frames: Vec<[f32; 2]> = samples.chunks_exact(channels).map(|frame| [frame[0], frame[channels.min(2) - 1]]).collect();
    if rate == RATE || frames.is_empty() {
        return frames;
    }
    let out = frames.len() as u64 * RATE as u64 / rate.max(1) as u64;
    (0..out)
        .map(|n| {
            let at = n as f64 * rate as f64 / RATE as f64;
            let (whole, part) = (at as usize, (at - at.floor()) as f32);
            let (a, b) = (frames[whole.min(frames.len() - 1)], frames[(whole + 1).min(frames.len() - 1)]);
            [a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part]
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Puts a cue of `samples`, asked for at `asked`, on `deck`.
    pub(crate) fn cue_into(deck: &Deck, samples: &[[f32; 2]], volume: f32, asked: Instant) {
        *deck.lock().unwrap() = Some(Cue { samples: samples.into(), volume, asked });
    }

    /// A cue of `samples`, asked for `after` the moment `started`.
    fn cue(samples: &[[f32; 2]], volume: f32, started: Instant, after: Duration) -> Deck {
        let deck = Deck::default();
        cue_into(&deck, samples, volume, started + after);
        deck
    }

    #[test]
    fn a_sound_is_mixed_in_at_the_frame_it_was_asked_for_and_nowhere_else() {
        let started = Instant::now();
        let sound = [[0.5, -0.5], [0.25, 0.125], [1.0, -1.0], [-0.75, 0.75], [0.0625, 0.5]];
        // 2 ms in is frame 96; frames up to 80 are already mixed.
        let deck = cue(&sound, 0.5, started, Duration::from_millis(2));
        let mut player = Player::default();
        player.follow(&deck, started, 80);
        assert!(deck.lock().unwrap().is_none(), "the cue is taken up");
        // Two pieces of track that meet in the middle of the sound, over something already there.
        let base = |n: u64| [n as f32 / 1000.0, -(n as f32) / 1000.0];
        let mut track: Vec<[f32; 2]> = (80..110).map(base).collect();
        let (early, late) = track.split_at_mut(18);
        player.mix(early, 80);
        player.done(98);
        assert!(player.is_playing());
        player.mix(late, 98);
        player.done(110);
        assert!(!player.is_playing(), "let go once played to its end");
        for (n, frame) in (80u64..110).zip(&track) {
            let want = match n.checked_sub(96).and_then(|at| sound.get(at as usize)) {
                Some(s) => [base(n)[0] + s[0] * 0.5, base(n)[1] + s[1] * 0.5],
                None => base(n),
            };
            assert_eq!(*frame, want, "frame {n}");
        }
    }

    #[test]
    fn a_late_or_stale_sound_and_a_new_one() {
        let started = Instant::now();
        let mut player = Player::default();
        // Decoded after its moment was mixed: it starts at the first frame not mixed, from its beginning.
        player.follow(&cue(&[[1.0, 1.0], [0.5, 0.5]], 1.0, started, Duration::ZERO), started, 500);
        let mut piece = [[0.0; 2]; 3];
        player.mix(&mut piece, 500);
        assert_eq!(piece, [[1.0, 1.0], [0.5, 0.5], [0.0, 0.0]]);
        // A new one takes the place of the one playing.
        player.follow(&cue(&[[0.25, 0.25]; 4], 1.0, started, Duration::ZERO), started, 501);
        let mut piece = [[0.0; 2]; 2];
        player.mix(&mut piece, 501);
        assert_eq!(piece, [[0.25, 0.25]; 2]);
        // One asked for before this sound thread started is not played by it.
        let later = started + Duration::from_secs(1);
        let mut fresh = Player::default();
        fresh.follow(&cue(&[[1.0, 1.0]], 1.0, started, Duration::ZERO), later, 0);
        assert!(!fresh.is_playing());
    }

    #[test]
    fn mono_and_other_rates_become_48_khz_stereo() {
        assert_eq!(fit(&[0.5, -0.5], 1, RATE), [[0.5, 0.5], [-0.5, -0.5]]);
        // Six channels: the first two are left and right.
        assert_eq!(fit(&[0.1, 0.2, 0.3, 0.4, 0.5, 0.6], 6, RATE), [[0.1, 0.2]]);
        // 24 kHz: every other frame lies halfway between two.
        assert_eq!(fit(&[0.0, 1.0, 0.0, -1.0], 1, 24_000), [[0.0; 2], [0.5; 2], [1.0; 2], [0.5; 2], [0.0; 2], [-0.5; 2], [-1.0; 2], [-1.0; 2]]);
        assert_eq!(fit(&vec![0.0; 44_100 * 2], 2, 44_100).len(), 48_000, "a second stays a second");
    }

    /// A 16-bit PCM WAV file of interleaved samples.
    fn wav(file: &Path, rate: u32, channels: u16, samples: &[i16]) {
        let data = samples.len() as u32 * 2;
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend((36 + data).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(channels.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * channels as u32 * 2).to_le_bytes());
        bytes.extend((channels * 2).to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(data.to_le_bytes());
        bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        std::fs::write(file, bytes).unwrap();
    }

    #[test]
    fn a_wav_is_decoded_sample_for_sample() {
        let file = std::env::temp_dir().join(format!("kaleido-sound-test-{}.wav", std::process::id()));
        // Half a second of stereo at 48 kHz: a different number in every sample.
        let samples: Vec<i16> = (0..48_000).map(|i| ((i * 37) % 65_536 - 32_768) as i16).collect();
        wav(&file, 48_000, 2, &samples);
        let decoded = decode(&file);
        let _ = std::fs::remove_file(&file);
        let decoded = decoded.unwrap();
        assert_eq!(decoded.len(), 24_000);
        for (at, frame) in decoded.iter().enumerate() {
            assert_eq!(*frame, [samples[at * 2] as f32 / 32768.0, samples[at * 2 + 1] as f32 / 32768.0], "frame {at}");
        }
    }

    #[test]
    fn a_mono_wav_at_another_rate_is_brought_to_48_khz_stereo() {
        let file = std::env::temp_dir().join(format!("kaleido-sound-test-mono-{}.wav", std::process::id()));
        // One second of a 1 kHz tone at half of full scale, at 44.1 kHz.
        let samples: Vec<i16> = (0..44_100).map(|i| ((i as f32 * 1000.0 / 44_100.0 * std::f32::consts::TAU).sin() * 16_384.0) as i16).collect();
        wav(&file, 44_100, 1, &samples);
        let decoded = decode(&file);
        let _ = std::fs::remove_file(&file);
        let decoded = decoded.unwrap();
        // Windows' resampler may hold a few samples back at the ends.
        assert!(decoded.len().abs_diff(48_000) < 100, "{} frames for a second", decoded.len());
        assert!(decoded.iter().all(|frame| frame[0] == frame[1]), "both sides are the one channel");
        let middle = &decoded[4_800..43_200];
        let loudest = middle.iter().fold(0f32, |most, frame| most.max(frame[0].abs()));
        assert!((0.45..0.55).contains(&loudest), "the tone peaks at {loudest}");
        // A 1 kHz tone crosses zero going up once a millisecond: 800 times in these 0.8 s.
        let rises = middle.windows(2).filter(|pair| pair[0][0] < 0.0 && pair[1][0] >= 0.0).count();
        assert!(rises.abs_diff(800) <= 2, "{rises} rises");
    }
}
