//! Sound: what the PC plays and the microphone, mixed into one stereo track and
//! encoded to AAC. Capture runs on its own thread; `Audio::poll` turns what it
//! has gathered into packets.
use crate::replay::{Packet, SECOND, Track};
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Media::{Audio::*, MediaFoundation::*},
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
    },
    core::Result,
};

/// Everything is brought to this rate and to stereo before mixing.
const RATE: u32 = 48_000;
/// How long to wait for sound before calling it silence. Sound arrives in pieces
/// of about 10 ms; this is well clear of that.
const PATIENCE: Duration = Duration::from_millis(60);

/// The two inputs, in this order everywhere: system sound, microphone.
pub const SYSTEM: usize = 0;
pub const MICROPHONE: usize = 1;

/// Live controls and meters, shared with the capture thread.
pub struct Mixer {
    pub enabled: [AtomicBool; 2],
    /// Gain as a multiplier, stored as the bits of an `f32`.
    pub gain: [AtomicU32; 2],
    /// Loudest sample of the last moment, after gain, as the bits of an `f32`.
    pub level: [AtomicU32; 2],
    stop: AtomicBool,
}

pub struct Audio {
    pub mixer: Arc<Mixer>,
    thread: Option<JoinHandle<()>>,
    /// A time and, for each track, the sound from then on.
    chunks: Receiver<(i64, Vec<Vec<i16>>)>,
    /// One encoder per track, with the size of its output buffer.
    encoders: Vec<(IMFTransform, u32)>,
    kind: IMFMediaType,
}

impl Audio {
    /// `epoch` is the moment video time zero refers to, so sound and picture share
    /// a clock. With `separate`, there are three tracks instead of one: everything
    /// mixed (what a player plays), then system sound alone, then the microphone
    /// alone, so an editor can rebalance or drop either.
    pub fn start(epoch: Instant, kilobits: u32, separate: bool) -> Result<Self> {
        let mut encoders = Vec::new();
        let mut kind = None;
        for _ in 0..if separate { 3 } else { 1 } {
            let (encoder, format, size) = aac_encoder(kilobits)?;
            encoders.push((encoder, size));
            kind = Some(format);
        }
        let mixer = Arc::new(Mixer {
            enabled: [AtomicBool::new(true), AtomicBool::new(true)],
            gain: [AtomicU32::new(1f32.to_bits()), AtomicU32::new(1f32.to_bits())],
            level: [AtomicU32::new(0), AtomicU32::new(0)],
            stop: AtomicBool::new(false),
        });
        let (sender, chunks) = channel();
        let for_thread = mixer.clone();
        let thread = std::thread::Builder::new().name("glassview-audio".into()).spawn(move || capture(epoch, for_thread, sender, separate)).ok();
        Ok(Self { mixer, thread, chunks, encoders, kind: kind.unwrap() })
    }

    /// The format of each audio track, in track order, for the file writer.
    pub fn stream_types(&self) -> Vec<IMFMediaType> {
        vec![self.kind.clone(); self.encoders.len()]
    }

    /// Encodes the sound gathered since the last call.
    pub fn poll(&mut self, packets: &mut Vec<Packet>) -> Result<()> {
        while let Ok((pts, tracks)) = self.chunks.try_recv() {
            for (track, (pcm, (encoder, output_size))) in tracks.iter().zip(&self.encoders).enumerate() {
                unsafe {
                    let bytes = std::slice::from_raw_parts(pcm.as_ptr() as *const u8, pcm.len() * 2);
                    let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
                    let mut target = std::ptr::null_mut();
                    buffer.Lock(&mut target, None, None)?;
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
                    buffer.Unlock()?;
                    buffer.SetCurrentLength(bytes.len() as u32)?;
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&buffer)?;
                    sample.SetSampleTime(pts)?;
                    sample.SetSampleDuration(pcm.len() as i64 / 2 * SECOND / RATE as i64)?;
                    encoder.ProcessInput(0, &sample, 0)?;
                    drain(encoder, *output_size, track as u8, packets)?;
                }
            }
        }
        Ok(())
    }
}

/// Takes every finished packet out of one track's encoder.
unsafe fn drain(encoder: &IMFTransform, output_size: u32, track: u8, packets: &mut Vec<Packet>) -> Result<()> {
    unsafe {
        loop {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(output_size.max(8192))?)?;
            let mut buffer = MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(Some(sample)), dwStatus: 0, pEvents: ManuallyDrop::new(None) };
            let mut status = 0;
            let result = encoder.ProcessOutput(0, std::slice::from_mut(&mut buffer), &mut status);
            let sample = ManuallyDrop::take(&mut buffer.pSample);
            ManuallyDrop::drop(&mut buffer.pEvents);
            match result {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) => return Err(e),
            }
            let Some(sample) = sample else { return Ok(()) };
            let data = crate::encode::bytes(&sample)?;
            // One AAC packet is always 1024 samples.
            let duration = sample.GetSampleDuration().unwrap_or(1024 * SECOND / RATE as i64);
            packets.push(Packet { track: Track::Audio(track), pts: sample.GetSampleTime()?, duration, key: true, data: data.into() });
        }
    }
}
impl Drop for Audio {
    fn drop(&mut self) {
        self.mixer.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Microsoft's AAC encoder, set up for 48 kHz stereo. It offers 96, 128, 160 and
/// 192 kb/s; anything else is moved to the nearest of those.
fn aac_encoder(kilobits: u32) -> Result<(IMFTransform, IMFMediaType, u32)> {
    let bytes_per_second = [12_000u32, 16_000, 20_000, 24_000].into_iter().min_by_key(|b| b.abs_diff(kilobits * 125)).unwrap();
    unsafe {
        let encoder: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_ALL)?;
        let pcm = MFCreateMediaType()?;
        pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        pcm.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        pcm.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4)?;
        encoder.SetInputType(0, &pcm, 0)?;
        let aac = MFCreateMediaType()?;
        aac.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        aac.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        aac.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        aac.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        aac.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        aac.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second)?;
        aac.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        aac.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
        encoder.SetOutputType(0, &aac, 0)?;
        // The encoder's own copy of the type carries the decoder setup bytes a file needs.
        let kind = encoder.GetOutputCurrentType(0)?;
        let size = encoder.GetOutputStreamInfo(0)?.cbSize;
        encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        Ok((encoder, kind, size))
    }
}

/// One device being listened to.
struct Input {
    client: IAudioClient,
    reader: IAudioCaptureClient,
    channels: usize,
    float: bool,
    bytes_per_sample: usize,
    /// Source frames per output frame, and where between two source frames we are.
    step: f64,
    phase: f64,
    previous: [f32; 2],
}

impl Input {
    fn open(devices: &IMMDeviceEnumerator, which: usize) -> Result<Self> {
        unsafe {
            let (flow, flags) = if which == SYSTEM { (eRender, AUDCLNT_STREAMFLAGS_LOOPBACK) } else { (eCapture, 0) };
            let client: IAudioClient = devices.GetDefaultAudioEndpoint(flow, eConsole)?.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let opened = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, format, None);
            let f = *format;
            // 0xFFFE means "see the extension", whose first field repeats the tag: 3 is float, 1 is integer.
            let tag = if f.wFormatTag == 0xFFFE { (*(format as *const WAVEFORMATEXTENSIBLE)).SubFormat.data1 } else { f.wFormatTag as u32 };
            CoTaskMemFree(Some(format as _));
            opened?;
            let reader = client.GetService()?;
            client.Start()?;
            Ok(Self {
                client,
                reader,
                channels: f.nChannels as usize,
                float: tag == 3,
                bytes_per_sample: f.wBitsPerSample as usize / 8,
                step: f.nSamplesPerSec as f64 / RATE as f64,
                phase: 0.0,
                previous: [0.0; 2],
            })
        }
    }

    /// Moves what the device has into `queue` as 48 kHz stereo.
    // shortcut: rates other than 48 kHz are converted by straight-line
    // interpolation. Good enough for speech and game sound; use a filtered
    // resampler if a 44.1 kHz or 96 kHz device sounds dull or harsh.
    fn read(&mut self, queue: &mut VecDeque<[f32; 2]>) -> Result<()> {
        unsafe {
            while self.reader.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.reader.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let frame_bytes = self.channels * self.bytes_per_sample;
                let bytes = std::slice::from_raw_parts(data, frames as usize * frame_bytes);
                for frame in bytes.chunks_exact(frame_bytes) {
                    let sample = |channel: usize| -> f32 {
                        let at = &frame[channel.min(self.channels - 1) * self.bytes_per_sample..];
                        match (silent, self.float, self.bytes_per_sample) {
                            (true, ..) => 0.0,
                            (_, true, 4) => f32::from_le_bytes([at[0], at[1], at[2], at[3]]),
                            (_, false, 2) => i16::from_le_bytes([at[0], at[1]]) as f32 / 32768.0,
                            (_, false, 3) => i32::from_le_bytes([0, at[0], at[1], at[2]]) as f32 / 2147483648.0,
                            (_, false, 4) => i32::from_le_bytes([at[0], at[1], at[2], at[3]]) as f32 / 2147483648.0,
                            _ => 0.0,
                        }
                    };
                    let now = [sample(0), sample(1)];
                    while self.phase < 1.0 {
                        let t = self.phase as f32;
                        queue.push_back([self.previous[0] + (now[0] - self.previous[0]) * t, self.previous[1] + (now[1] - self.previous[1]) * t]);
                        self.phase += self.step;
                    }
                    self.phase -= 1.0;
                    self.previous = now;
                }
                self.reader.ReleaseBuffer(frames)?;
            }
            Ok(())
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// One input's sound, laid out on the track's timeline. Frame number `n` of the
/// track is the sound from `n / RATE` seconds after capture started.
#[derive(Default)]
struct Line {
    input: Option<Input>,
    queue: VecDeque<[f32; 2]>,
    /// The frame number just past the newest sound in `queue`.
    end: u64,
}

impl Line {
    /// Adds sound that has just arrived, at frame number `now`. Devices deliver
    /// nothing while nothing plays, so a gap before it is real silence: the new
    /// sound goes where it happened, not straight after the old.
    fn take(&mut self, fresh: &mut VecDeque<[f32; 2]>, now: u64) {
        if fresh.is_empty() {
            return;
        }
        let begins = now.saturating_sub(fresh.len() as u64);
        if begins > self.end + RATE as u64 / 50 {
            if self.queue.is_empty() {
                self.end = begins;
            } else {
                let gap = (begins - self.end).min(RATE as u64);
                self.queue.extend(std::iter::repeat_n([0.0; 2], gap as usize));
                self.end += gap;
            }
        }
        self.end += fresh.len() as u64;
        self.queue.append(fresh);
        // A device whose clock runs fast slowly piles sound up. Past a quarter of
        // a second, cut out the oldest eighth and close the hole.
        if self.queue.len() > RATE as usize / 4 {
            self.queue.drain(..RATE as usize / 8);
            self.end -= RATE as u64 / 8;
        }
    }

    /// The sound at frame `number`: silence if none arrived for it.
    fn at(&mut self, number: u64) -> [f32; 2] {
        let mut first = self.end - self.queue.len() as u64;
        // Sound that came too late for its moment is left out.
        while first < number && self.queue.pop_front().is_some() {
            first += 1;
        }
        if first == number { self.queue.pop_front().unwrap_or_default() } else { [0.0; 2] }
    }
}

/// The capture thread. Every 10 ms it sends the next piece of the mixed track,
/// stamped on the video's clock. The track never has holes: where a device gave
/// nothing in time (nothing was playing, or it was unplugged) there is silence.
fn capture(epoch: Instant, mixer: Arc<Mixer>, chunks: Sender<(i64, Vec<Vec<i16>>)>, separate: bool) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let devices: Option<IMMDeviceEnumerator> = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };
    let mut lines = [Line::default(), Line::default()];
    let mut fresh = VecDeque::new();
    let mut retry = Instant::now();
    let started = Instant::now();
    let offset = (started - epoch).as_nanos() as i64 / 100;
    let mut sent: u64 = 0;
    while !mixer.stop.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        // A device that is missing or was unplugged is tried again once a second.
        if let (Some(devices), true) = (&devices, Instant::now() >= retry) {
            for (which, line) in lines.iter_mut().enumerate() {
                if line.input.is_none() {
                    line.input = Input::open(devices, which).ok();
                }
            }
            retry = Instant::now() + Duration::from_secs(1);
        }
        let now = (started.elapsed().as_secs_f64() * RATE as f64) as u64;
        for line in &mut lines {
            if line.input.as_mut().is_some_and(|input| input.read(&mut fresh).is_err()) {
                line.input = None;
            }
            line.take(&mut fresh, now);
        }

        let due = (started.elapsed().saturating_sub(PATIENCE).as_secs_f64() * RATE as f64) as u64;
        let frames = due.saturating_sub(sent) as usize;
        if frames == 0 {
            continue;
        }
        // Each input after its switch and gain; an input that is off is silence.
        let mut heard = [vec![[0f32; 2]; frames], vec![[0f32; 2]; frames]];
        for (which, line) in lines.iter_mut().enumerate() {
            let on = mixer.enabled[which].load(Relaxed);
            let gain = f32::from_bits(mixer.gain[which].load(Relaxed));
            let mut peak = 0f32;
            for (i, slot) in heard[which].iter_mut().enumerate() {
                let frame = line.at(sent + i as u64);
                if on {
                    *slot = [frame[0] * gain, frame[1] * gain];
                    peak = peak.max(slot[0].abs().max(slot[1].abs()));
                }
            }
            mixer.level[which].store(peak.to_bits(), Relaxed);
        }
        let pcm = |frames: &mut dyn Iterator<Item = [f32; 2]>| -> Vec<i16> { frames.flatten().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect() };
        let mut tracks = vec![pcm(&mut heard[SYSTEM].iter().zip(&heard[MICROPHONE]).map(|(a, b)| [a[0] + b[0], a[1] + b[1]]))];
        if separate {
            tracks.push(pcm(&mut heard[SYSTEM].iter().copied()));
            tracks.push(pcm(&mut heard[MICROPHONE].iter().copied()));
        }
        let pts = offset + (sent as i64) * SECOND / RATE as i64;
        sent += frames as u64;
        if chunks.send((pts, tracks)).is_err() {
            return;
        }
    }
}
