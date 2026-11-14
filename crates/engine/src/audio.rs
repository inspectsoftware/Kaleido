//! Sound: what the PC plays and the microphone, mixed into one stereo track and
//! encoded to AAC. Capture runs on its own thread; `Audio::poll` turns what it
//! has gathered into packets.
use crate::replay::{Packet, SECOND, Track};
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::{
    Win32::{
        Foundation::E_FAIL,
        Media::{Audio::*, MediaFoundation::*},
        System::{
            Com::{BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, StructuredStorage::PROPVARIANT},
            Variant::VT_BLOB,
        },
    },
    core::{Interface, Result, implement},
};

/// Everything is brought to this rate and to stereo before mixing.
const RATE: u32 = 48_000;
/// How long to wait for sound before calling it silence. Sound arrives in pieces
/// of about 10 ms; this is well clear of that.
const PATIENCE: Duration = Duration::from_millis(60);

/// The two inputs, in this order everywhere: system sound, microphone.
pub const SYSTEM: usize = 0;
pub const MICROPHONE: usize = 1;

/// A track that holds the sound of some programs and nothing else.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AppTrack {
    /// What the track is for, such as "Voice chat".
    pub name: String,
    /// Program names without ".exe", such as "discord". Case does not matter.
    pub apps: Vec<String>,
}

/// Which audio tracks a file gets.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Layout {
    /// One track: everything.
    Mixed,
    /// Three: everything, system sound alone, the microphone alone.
    Separate,
    /// Everything, then the programs with no track of their own, then the
    /// microphone, then one track for each `AppTrack`.
    Apps(Vec<AppTrack>),
}

impl Layout {
    /// What each track holds, for players and editors that show track names.
    pub(crate) fn names(&self) -> Vec<String> {
        let fixed: &[&str] = match self {
            Layout::Mixed => &["Everything"],
            Layout::Separate => &["Everything", "System sound", "Microphone"],
            Layout::Apps(_) => &["Everything", "Games and other programs", "Microphone"],
        };
        let named = if let Layout::Apps(named) = self { named.iter().map(|track| track.name.clone()).collect() } else { Vec::new() };
        fixed.iter().map(|name| name.to_string()).chain(named).collect()
    }

    pub(crate) fn tracks(&self) -> usize {
        match self {
            Layout::Mixed => 1,
            Layout::Separate => 3,
            Layout::Apps(named) => 3 + named.len(),
        }
    }
}

/// Live controls and meters, shared with the capture thread.
pub struct Mixer {
    pub enabled: [AtomicBool; 2],
    /// Gain as a multiplier, stored as the bits of an `f32`.
    pub gain: [AtomicU32; 2],
    /// Loudest sample of the last moment, after gain, as the bits of an `f32`.
    pub level: [AtomicU32; 2],
    /// The programs being captured on their own, and the app track each is in.
    pub apps: Mutex<Vec<(String, Option<usize>)>>,
    /// How the microphone is treated.
    pub voice: Mutex<crate::voice::Voice>,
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
    /// What each track holds, in track order.
    pub names: Vec<String>,
}

impl Audio {
    /// `epoch` is the moment video time zero refers to, so sound and picture share
    /// a clock. The first track is always everything mixed: what a player plays.
    pub fn start(epoch: Instant, kilobits: u32, layout: Layout) -> Result<Self> {
        let mut encoders = Vec::new();
        let mut kind = None;
        for _ in 0..layout.tracks() {
            let (encoder, format, size) = aac_encoder(kilobits)?;
            encoders.push((encoder, size));
            kind = Some(format);
        }
        let mixer = Arc::new(Mixer {
            enabled: [AtomicBool::new(true), AtomicBool::new(true)],
            gain: [AtomicU32::new(1f32.to_bits()), AtomicU32::new(1f32.to_bits())],
            level: [AtomicU32::new(0), AtomicU32::new(0)],
            apps: Mutex::new(Vec::new()),
            voice: Mutex::new(Default::default()),
            stop: AtomicBool::new(false),
        });
        let names = layout.names();
        let (sender, chunks) = channel();
        let for_thread = mixer.clone();
        let thread = std::thread::Builder::new().name("glassview-audio".into()).spawn(move || capture(epoch, for_thread, sender, layout)).ok();
        Ok(Self { mixer, thread, chunks, encoders, kind: kind.unwrap(), names })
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

    /// Opens the sound of one process and the processes it started, with Windows'
    /// process loopback (Windows 10 version 2004 and later).
    fn open_process(pid: u32) -> Result<Self> {
        unsafe {
            let mut target = AUDIOCLIENT_ACTIVATION_PARAMS {
                ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
                Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                    ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE },
                },
            };
            // The parameters travel as a blob that points at `target`. Never let
            // the variant free it: it is not the variant's to free.
            let mut variant = ManuallyDrop::new(PROPVARIANT::default());
            (*variant.Anonymous.Anonymous).vt = VT_BLOB;
            (*variant.Anonymous.Anonymous).Anonymous.blob = BLOB { cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, pBlobData: &mut target as *mut _ as *mut u8 };
            let (opened, wait) = channel();
            let handler: IActivateAudioInterfaceCompletionHandler = Opened(opened).into();
            let operation = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*variant), &handler)?;
            wait.recv_timeout(Duration::from_secs(2)).map_err(|_| windows::core::Error::from(E_FAIL))?;
            let (mut status, mut made) = (windows::core::HRESULT(0), None);
            operation.GetActivateResult(&mut status, &mut made)?;
            status.ok()?;
            let client: IAudioClient = made.ok_or_else(|| windows::core::Error::from(E_FAIL))?.cast()?;
            // This kind of client has no format of its own: it gives what is asked for.
            let format = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 2_000_000, 0, &format, None)?;
            let reader = client.GetService()?;
            client.Start()?;
            Ok(Self { client, reader, channels: 2, float: true, bytes_per_sample: 4, step: 1.0, phase: 0.0, previous: [0.0; 2] })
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

/// One program's sound, captured on its own.
struct App {
    pid: u32,
    /// The program's file name without ".exe", in lower case.
    name: String,
    /// Which of the layout's app tracks it belongs to; `None` is "the others".
    track: Option<usize>,
    line: Line,
}

/// Tells `open_process` that Windows has finished opening a program's sound.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Opened(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Opened_Impl {
    fn ActivateCompleted(&self, _operation: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// The processes that have a sound stream on the default output right now,
/// playing or paused. Glassview itself is left out.
fn playing(devices: &IMMDeviceEnumerator) -> Vec<u32> {
    let mut found = Vec::new();
    unsafe {
        let sessions = (|| devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator())();
        let Ok(sessions) = sessions else { return found };
        for index in 0..sessions.GetCount().unwrap_or(0) {
            let Ok(session) = sessions.GetSession(index).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
            let pid = session.GetProcessId().unwrap_or(0);
            let live = session.GetState().is_ok_and(|state| state != AudioSessionStateExpired);
            if live && pid != 0 && pid != std::process::id() && !found.contains(&pid) {
                found.push(pid);
            }
        }
    }
    found
}

/// A process's program name: its file name without ".exe", in lower case.
fn program(pid: u32) -> String {
    let path = crate::desktop::program_path(pid);
    path.and_then(|path| Some(path.file_stem()?.to_string_lossy().to_lowercase())).unwrap_or_default()
}

/// The capture thread. Every 10 ms it sends the next piece of every track,
/// stamped on the video's clock. A track never has holes: where a device or a
/// program gave nothing in time (nothing was playing, it was unplugged, it
/// closed) there is silence.
fn capture(epoch: Instant, mixer: Arc<Mixer>, chunks: Sender<(i64, Vec<Vec<i16>>)>, layout: Layout) {
    crate::desktop::ahead_of_others();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let devices: Option<IMMDeviceEnumerator> = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };
    let mut lines = [Line::default(), Line::default()];
    let mut apps: Vec<App> = Vec::new();
    // Programs whose sound Windows would not hand over. Not asked again.
    let mut refused: Vec<u32> = Vec::new();
    let mut fresh = VecDeque::new();
    let mut retry = Instant::now();
    let started = Instant::now();
    let offset = (started - epoch).as_nanos() as i64 / 100;
    let mut sent: u64 = 0;
    let mut treatment = crate::voice::Processor::default();
    while !mixer.stop.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        // Once a second: retry a device that is missing or was unplugged, and
        // see which programs have started or stopped making sound.
        if let (Some(devices), true) = (&devices, Instant::now() >= retry) {
            for (which, line) in lines.iter_mut().enumerate() {
                if line.input.is_none() {
                    line.input = Input::open(devices, which).ok();
                }
            }
            if let Layout::Apps(tracks) = &layout {
                let playing = playing(devices);
                apps.retain(|app| playing.contains(&app.pid));
                refused.retain(|pid| playing.contains(pid));
                for pid in playing {
                    if apps.iter().any(|app| app.pid == pid) || refused.contains(&pid) {
                        continue;
                    }
                    match Input::open_process(pid) {
                        Ok(input) => {
                            let name = program(pid);
                            let track = tracks.iter().position(|track| track.apps.iter().any(|app| app.eq_ignore_ascii_case(&name)));
                            apps.push(App { pid, name, track, line: Line { input: Some(input), ..Default::default() } });
                        }
                        Err(_) => refused.push(pid),
                    }
                }
                *mixer.apps.lock().unwrap() = apps.iter().map(|app| (app.name.clone(), app.track)).collect();
            }
            retry = Instant::now() + Duration::from_secs(1);
        }
        let now = (started.elapsed().as_secs_f64() * RATE as f64) as u64;
        for line in lines.iter_mut().chain(apps.iter_mut().map(|app| &mut app.line)) {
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
        // The microphone's treatment, and the meter shows what comes out of it.
        let voice = *mixer.voice.lock().unwrap();
        let open = voice.key.is_none_or(|(key, mutes)| (unsafe { GetAsyncKeyState(key as i32) } < 0) != mutes);
        treatment.run(&voice, open, &mut heard[MICROPHONE]);
        let peak = heard[MICROPHONE].iter().fold(0f32, |peak, frame| peak.max(frame[0].abs().max(frame[1].abs())));
        mixer.level[MICROPHONE].store(peak.to_bits(), Relaxed);
        let pcm = |frames: &mut dyn Iterator<Item = [f32; 2]>| -> Vec<i16> { frames.flatten().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect() };
        let mut tracks = vec![pcm(&mut heard[SYSTEM].iter().zip(&heard[MICROPHONE]).map(|(a, b)| [a[0] + b[0], a[1] + b[1]]))];
        match &layout {
            Layout::Mixed => {}
            Layout::Separate => {
                tracks.push(pcm(&mut heard[SYSTEM].iter().copied()));
                tracks.push(pcm(&mut heard[MICROPHONE].iter().copied()));
            }
            Layout::Apps(named) => {
                // Group 0 is every program without a track of its own.
                let on = mixer.enabled[SYSTEM].load(Relaxed);
                let gain = f32::from_bits(mixer.gain[SYSTEM].load(Relaxed));
                let mut groups = vec![vec![[0f32; 2]; frames]; named.len() + 1];
                for app in &mut apps {
                    for (i, slot) in groups[app.track.map_or(0, |track| track + 1)].iter_mut().enumerate() {
                        let frame = app.line.at(sent + i as u64);
                        if on {
                            *slot = [slot[0] + frame[0] * gain, slot[1] + frame[1] * gain];
                        }
                    }
                }
                // With no program captured on its own (none is playing, or this
                // Windows cannot do it), "the others" is simply all system sound.
                let others = if apps.is_empty() { &heard[SYSTEM] } else { &groups[0] };
                tracks.push(pcm(&mut others.iter().copied()));
                tracks.push(pcm(&mut heard[MICROPHONE].iter().copied()));
                for group in &groups[1..] {
                    tracks.push(pcm(&mut group.iter().copied()));
                }
            }
        }
        let pts = offset + (sent as i64) * SECOND / RATE as i64;
        sent += frames as u64;
        if chunks.send((pts, tracks)).is_err() {
            return;
        }
    }
}