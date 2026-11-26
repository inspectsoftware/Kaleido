//! Sound: what the PC plays and the microphone, mixed into one stereo track (and
//! with separate tracks, laid out on several) and encoded to AAC. Capture runs on its own thread; `Audio::poll` turns what it
//! has gathered into packets.
use crate::{
    replay::{Packet, SECOND, Track},
    sound::{Deck, Player},
};
use std::{
    collections::{HashMap, VecDeque},
    mem::ManuallyDrop,
    path::PathBuf,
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
        Foundation::{CloseHandle, E_FAIL, FILETIME},
        Media::{Audio::*, MediaFoundation::*},
        System::{
            Com::{BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, StructuredStorage::PROPVARIANT},
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
            Variant::VT_BLOB,
        },
    },
    core::{HSTRING, Interface, PCWSTR, Result, implement},
};

/// Everything is brought to this rate and to stereo before mixing.
pub(crate) const RATE: u32 = 48_000;
/// How long to wait for sound before calling it silence. Sound arrives in pieces
/// of about 10 ms; 30 ms leaves three full packets of headroom while keeping end-of-file lag tight.
const PATIENCE: Duration = Duration::from_millis(30);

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
    /// Everything, the microphone, then this many tracks that programs take
    /// for themselves as they start making sound (see `Slots`). A program that
    /// finds them all taken is in the mix only.
    Programs(usize),
}

/// In `Layout::Programs`, the track the first program track is.
const FIRST_PROGRAM_TRACK: usize = 2;

impl Layout {
    /// What each track holds, for players and editors that show track names. A
    /// program track is named after the program that took it.
    pub(crate) fn names(&self, slots: &Slots) -> Vec<String> {
        let fixed: &[&str] = match self {
            Layout::Mixed => &["Everything"],
            Layout::Separate => &["Everything", "System sound", "Microphone"],
            Layout::Apps(_) => &["Everything", "Games and other programs", "Microphone"],
            Layout::Programs(_) => &["Everything", "Microphone"],
        };
        let named = match self {
            Layout::Apps(named) => named.iter().map(|track| track.name.clone()).collect(),
            Layout::Programs(count) => (0..*count).map(|slot| slots.holder(slot).map_or_else(|| format!("Program {}", slot + 1), str::to_owned)).collect(),
            _ => Vec::new(),
        };
        fixed.iter().map(|name| name.to_string()).chain(named).collect()
    }

    pub(crate) fn tracks(&self) -> usize {
        match self {
            Layout::Mixed => 1,
            Layout::Separate => 3,
            Layout::Apps(named) => 3 + named.len(),
            Layout::Programs(count) => FIRST_PROGRAM_TRACK + count,
        }
    }
}

/// Where a program's sound goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Heard {
    /// Onto this audio track of the file, counted from 0, and into the mix.
    Track(usize),
    /// Into the mix only.
    Mix,
    /// Nowhere: the user left the program out.
    LeftOut,
}

/// Which program each program track holds. A free track goes to the first
/// program heard making sound, and stays its for as long as sound is captured:
/// a file's set of tracks is fixed when the file starts, and the replay buffer
/// and its clips span many minutes, so a track must never change hands.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(crate) struct Slots(Vec<Option<String>>);

impl Slots {
    pub(crate) fn new(count: usize) -> Self {
        Self(vec![None; count])
    }

    /// The program that holds a track, if one does.
    fn holder(&self, slot: usize) -> Option<&str> {
        self.0.get(slot)?.as_deref()
    }

    /// The track a program holds. Case does not matter.
    fn of(&self, program: &str) -> Option<usize> {
        self.0.iter().position(|held| held.as_deref().is_some_and(|held| held.eq_ignore_ascii_case(program)))
    }

    /// The track of a program that is making sound: its own, or the first free
    /// one. `None` when the others are all taken, or the program has no name
    /// to give a track (Windows would not say what it is).
    fn take(&mut self, program: &str) -> Option<usize> {
        if let Some(slot) = self.of(program) {
            return Some(slot);
        }
        let free = self.0.iter().position(Option::is_none).filter(|_| !program.is_empty())?;
        self.0[free] = Some(program.to_owned());
        Some(free)
    }
}

/// Where a program's sound goes in a layout. `loud` says it is making sound
/// right now, which is what takes it a program track.
fn route(layout: &Layout, slots: &mut Slots, program: &str, left_out: &[String], loud: bool) -> Heard {
    if left_out.iter().any(|out| out.eq_ignore_ascii_case(program)) {
        return Heard::LeftOut;
    }
    match layout {
        Layout::Mixed | Layout::Separate => Heard::Mix,
        // Track 1 is every program without a track of its own.
        Layout::Apps(tracks) => Heard::Track(tracks.iter().position(|track| track.apps.iter().any(|app| app.eq_ignore_ascii_case(program))).map_or(1, |named| 3 + named)),
        Layout::Programs(_) => {
            let slot = if loud { slots.take(program) } else { slots.of(program) };
            slot.map_or(Heard::Mix, |slot| Heard::Track(FIRST_PROGRAM_TRACK + slot))
        }
    }
}

/// For each process, whether another in the list descends from it. Process
/// loopback takes a program together with every program it started, so such a
/// capture holds the other's sound as well. `parent` walks up the tree; a walk
/// stops after 64 steps in case the tree Windows reports has a loop.
fn covering(pids: &[u32], mut parent: impl FnMut(u32) -> Option<u32>) -> Vec<bool> {
    let mut covers = vec![false; pids.len()];
    for &pid in pids {
        let mut at = pid;
        for _ in 0..64 {
            match parent(at) {
                Some(up) if up != pid => {
                    if let Some(found) = pids.iter().position(|&other| other == up) {
                        covers[found] = true;
                    }
                    at = up;
                }
                _ => break,
            }
        }
    }
    covers
}

/// Which process started which, as Windows has it right now.
struct Tree(HashMap<u32, u32>);

impl Tree {
    fn now() -> Self {
        let mut parents = HashMap::new();
        unsafe {
            if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
                let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
                let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
                while more {
                    parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
                    more = Process32NextW(snapshot, &mut entry).is_ok();
                }
                let _ = CloseHandle(snapshot);
            }
        }
        Self(parents)
    }

    fn covering(&self, pids: &[u32]) -> Vec<bool> {
        let mut times: HashMap<u32, Option<u64>> = HashMap::new();
        covering(pids, |pid| self.parent(pid, &mut times))
    }

    fn parent(&self, pid: u32, times: &mut HashMap<u32, Option<u64>>) -> Option<u32> {
        let up = *self.0.get(&pid)?;
        if up == 0 {
            return None;
        }
        let up_start = *times.entry(up).or_insert_with(|| started(up));
        let pid_start = *times.entry(pid).or_insert_with(|| started(pid));
        (up_start? <= pid_start?).then_some(up)
    }
}

/// When a process started, in Windows' 100 ns units.
fn started(pid: u32) -> Option<u64> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut created, mut ended, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let read = GetProcessTimes(process, &mut created, &mut ended, &mut kernel, &mut user);
        let _ = CloseHandle(process);
        read.ok()?;
        Some((created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64)
    }
}

/// Live controls and meters, shared with the capture thread.
pub struct Mixer {
    pub enabled: [AtomicBool; 2],
    /// Gain as a multiplier, stored as the bits of an `f32`.
    pub gain: [AtomicU32; 2],
    /// Loudest sample of the last moment, after gain, as the bits of an `f32`.
    pub level: [AtomicU32; 2],
    /// Loudest recent sample of each active track, in track order.
    pub track_levels: Mutex<Vec<f32>>,
    /// The programs being captured on their own and where each one's sound
    /// goes, and the programs that hold a track but are not playing now.
    pub apps: Mutex<Vec<(String, Heard)>>,
    /// Programs recorded on no track, not even the mix. Case does not matter.
    pub left_out: Mutex<Vec<String>>,
    /// Per-application gain multipliers (lowercase name without ".exe", multiplier).
    pub app_gains: Mutex<Vec<(String, f32)>>,
    /// Chosen device ids: `None` follows Windows' default endpoint.
    pub system_device: Mutex<Option<String>>,
    pub mic_device: Mutex<Option<String>>,
    pub extra_input: Mutex<Option<String>>,
    /// Play the treated microphone onto the default output for live monitoring.
    pub monitor: AtomicBool,
    /// Signals the audio thread to recheck device selection right away.
    pub dirty: AtomicBool,
    /// With `Layout::Programs`: which program holds each program track.
    slots: Mutex<Slots>,
    /// How the microphone is treated.
    pub voice: Mutex<crate::voice::Voice>,
    /// Voice-spike auto-bookmarking threshold in dB (stored as `f32::to_bits()`; NaN = off).
    pub auto_bookmark_db: AtomicU32,
    /// Set by the audio thread when a sustained microphone loudness spike triggers a bookmark.
    pub auto_bookmark: AtomicBool,
    /// Voice auto-ducking attenuation in negative dB (stored as `f32::to_bits()`; NaN = off).
    pub ducking_db: AtomicU32,
    /// Optional VST3 plugin binary path inserted after built-in microphone treatment.
    pub vst3_plugin: Mutex<Option<PathBuf>>,
    stop: AtomicBool,
}

enum Encoders {
    Aac(Vec<(IMFTransform, u32)>),
    Pcm,
}
// Media Foundation transforms created in the multithreaded COM apartment may be used on another MTA thread.
unsafe impl Send for Encoders {}

pub struct Audio {
    pub mixer: Arc<Mixer>,
    thread: Option<JoinHandle<()>>,
    packets: Receiver<Result<Packet>>,
    track_count: usize,
    kind: IMFMediaType,
    layout: Layout,
    pcm: bool,
}

impl Audio {
    /// `epoch` is the moment video time zero refers to, so sound and picture share
    /// a clock. The first track is always everything mixed: what a player plays.
    /// `sounds` are the sounds asked for at a hotkey, to be mixed in.
    pub fn start(epoch: Instant, kilobits: u32, pcm: bool, layout: Layout, sounds: Deck) -> Result<Self> {
        let track_count = layout.tracks();
        let (encoders, kind) = if pcm {
            (Encoders::Pcm, pcm_media_type()?)
        } else {
            let mut list = Vec::with_capacity(track_count);
            let mut kind = None;
            for _ in 0..track_count {
                let (encoder, format, size) = aac_encoder(kilobits)?;
                list.push((encoder, size));
                kind = Some(format);
            }
            (Encoders::Aac(list), kind.unwrap())
        };
        let mixer = Arc::new(Mixer {
            enabled: [AtomicBool::new(true), AtomicBool::new(true)],
            gain: [AtomicU32::new(1f32.to_bits()), AtomicU32::new(1f32.to_bits())],
            level: [AtomicU32::new(0), AtomicU32::new(0)],
            track_levels: Mutex::new(vec![0.0; track_count]),
            apps: Mutex::new(Vec::new()),
            left_out: Mutex::new(Vec::new()),
            app_gains: Mutex::new(Vec::new()),
            system_device: Mutex::new(None),
            mic_device: Mutex::new(None),
            extra_input: Mutex::new(None),
            monitor: AtomicBool::new(false),
            dirty: AtomicBool::new(true),
            slots: Mutex::new(Slots::new(if let Layout::Programs(count) = layout { count } else { 0 })),
            voice: Mutex::new(Default::default()),
            auto_bookmark_db: AtomicU32::new(f32::NAN.to_bits()),
            auto_bookmark: AtomicBool::new(false),
            ducking_db: AtomicU32::new(f32::NAN.to_bits()),
            vst3_plugin: Mutex::new(None),
            stop: AtomicBool::new(false),
        });
        let (sender, packets) = channel();
        let for_thread = (mixer.clone(), layout.clone(), encoders);
        let thread = std::thread::Builder::new().name("kaleido-audio".into()).spawn(move || capture(epoch, for_thread.0, sender, for_thread.1, sounds, for_thread.2)).ok();
        Ok(Self { mixer, thread, packets, track_count, kind, layout, pcm })
    }

    pub fn pcm(&self) -> bool {
        self.pcm
    }

    /// What each track holds, in track order, as of now: a file takes the
    /// names when it starts.
    pub fn names(&self) -> Vec<String> {
        self.layout.names(&self.mixer.slots.lock().unwrap())
    }

    /// The format of each audio track, in track order, for the file writer.
    pub fn stream_types(&self) -> Vec<IMFMediaType> {
        vec![self.kind.clone(); self.track_count]
    }

    /// Collects the encoded audio packets gathered since the last call.
    pub fn poll(&mut self, packets: &mut Vec<Packet>) -> Result<()> {
        for item in self.packets.try_iter() {
            packets.push(item?);
        }
        Ok(())
    }
}

struct AacTrack {
    encoder: IMFTransform,
    out_sample: IMFSample,
    out_buffer: IMFMediaBuffer,
}

struct AacPool {
    tracks: Vec<AacTrack>,
}

impl AacPool {
    fn new(encoders: Vec<(IMFTransform, u32)>) -> Result<Self> {
        let mut tracks = Vec::with_capacity(encoders.len());
        unsafe {
            for (encoder, output_size) in encoders {
                let out_buffer = MFCreateMemoryBuffer(output_size.max(8192))?;
                let out_sample = MFCreateSample()?;
                out_sample.AddBuffer(&out_buffer)?;
                tracks.push(AacTrack { encoder, out_sample, out_buffer });
            }
        }
        Ok(Self { tracks })
    }

    fn encode(&mut self, track: usize, pts: i64, pcm: &[i16], sender: &Sender<Result<Packet>>) -> Result<bool> {
        unsafe {
            let bytes = std::slice::from_raw_parts(pcm.as_ptr() as *const u8, pcm.len() * 2);
            let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
            let mut target = std::ptr::null_mut();
            buffer.Lock(&mut target, None, None)?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes.len() as u32)?;
            // The encoder keeps the input sample until it has a whole AAC frame, so each call needs its own.
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(pcm.len() as i64 / 2 * SECOND / RATE as i64)?;
            let slot = &self.tracks[track];
            slot.encoder.ProcessInput(0, &sample, 0)?;
            drain(slot, track as u8, sender)
        }
    }

    fn drain_all(&mut self, sender: &Sender<Result<Packet>>) {
        unsafe {
            for (track, slot) in self.tracks.iter().enumerate() {
                let _ = slot.encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                let _ = slot.encoder.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
                let _ = drain(slot, track as u8, sender);
            }
        }
    }
}

unsafe fn drain(slot: &AacTrack, track: u8, sender: &Sender<Result<Packet>>) -> Result<bool> {
    unsafe {
        loop {
            slot.out_buffer.SetCurrentLength(0)?;
            let mut buffer = MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(Some(slot.out_sample.clone())), dwStatus: 0, pEvents: ManuallyDrop::new(None) };
            let mut status = 0;
            let result = slot.encoder.ProcessOutput(0, std::slice::from_mut(&mut buffer), &mut status);
            let sample = ManuallyDrop::take(&mut buffer.pSample);
            ManuallyDrop::drop(&mut buffer.pEvents);
            match result {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(true),
                Err(e) => return Err(e),
            }
            let Some(sample) = sample else { return Ok(true) };
            let data = crate::encode::bytes(&sample)?;
            // One AAC packet is always 1024 samples.
            let duration = sample.GetSampleDuration().unwrap_or(1024 * SECOND / RATE as i64);
            let packet = Packet { track: Track::Audio(track), pts: sample.GetSampleTime()?, duration, key: true, data: data.into() };
            if sender.send(Ok(packet)).is_err() {
                return Ok(false);
            }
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

enum AudioOut {
    Aac(AacPool),
    Pcm,
}

impl AudioOut {
    fn new(encoders: Encoders) -> Result<Self> {
        match encoders {
            Encoders::Aac(list) => Ok(Self::Aac(AacPool::new(list)?)),
            Encoders::Pcm => Ok(Self::Pcm),
        }
    }

    fn encode(&mut self, track: usize, pts: i64, pcm: &[i16], sender: &Sender<Result<Packet>>) -> Result<bool> {
        match self {
            Self::Aac(pool) => pool.encode(track, pts, pcm, sender),
            Self::Pcm => {
                let mut bytes = Vec::with_capacity(pcm.len() * 2);
                for &sample in pcm {
                    bytes.extend_from_slice(&sample.to_le_bytes());
                }
                let duration = pcm.len() as i64 / 2 * SECOND / RATE as i64;
                let packet = Packet { track: Track::Audio(track as u8), pts, duration, key: true, data: bytes.into() };
                Ok(sender.send(Ok(packet)).is_ok())
            }
        }
    }

    fn drain_all(&mut self, sender: &Sender<Result<Packet>>) {
        if let Self::Aac(pool) = self {
            pool.drain_all(sender);
        }
    }
}

fn pcm_media_type() -> Result<IMFMediaType> {
    unsafe {
        let pcm = MFCreateMediaType()?;
        pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        pcm.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        pcm.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4)?;
        Ok(pcm)
    }
}

/// Microsoft's AAC encoder, set up for 48 kHz stereo. It offers 96, 128, 160 and
/// 192 kb/s; anything else is moved to the nearest of those.
pub(crate) fn aac_encoder(kilobits: u32) -> Result<(IMFTransform, IMFMediaType, u32)> {
    let bytes_per_second = [12_000u32, 16_000, 20_000, 24_000].into_iter().min_by_key(|b| b.abs_diff(kilobits * 125)).unwrap();
    unsafe {
        let encoder: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_ALL)?;
        let pcm = pcm_media_type()?;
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
pub(crate) struct Input {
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

fn default_device_id(devices: &IMMDeviceEnumerator, flow: EDataFlow) -> Option<String> {
    unsafe { devices.GetDefaultAudioEndpoint(flow, eConsole).ok()?.GetId().ok()?.to_string().ok() }
}

fn app_gain(gains: &[(String, f32)], program: &str) -> f32 {
    if program.is_empty() {
        return 1.0;
    }
    gains.iter().find(|(name, _)| !name.is_empty() && name.eq_ignore_ascii_case(program)).map_or(1.0, |(_, g)| g.clamp(0.0, 2.0))
}

struct MonitorOut {
    id: String,
    client: IAudioClient,
    writer: IAudioRenderClient,
    size: u32,
}

impl MonitorOut {
    fn open(devices: &IMMDeviceEnumerator, id: &str) -> Result<Self> {
        unsafe {
            let device = devices.GetDevice(PCWSTR(HSTRING::from(id).as_ptr()))?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 1_000_000, 0, &format, None)?;
            let writer = client.GetService()?;
            let size = client.GetBufferSize()?;
            client.Start()?;
            Ok(Self { id: id.to_owned(), client, writer, size })
        }
    }

    fn play(&self, frames: &[[f32; 2]]) -> Result<()> {
        unsafe {
            let free = self.size.saturating_sub(self.client.GetCurrentPadding()?);
            let room = free.min(RATE / 25).min(frames.len() as u32) as usize;
            if room == 0 {
                return Ok(());
            }
            let start = frames.len() - room;
            let buffer = self.writer.GetBuffer(room as u32)? as *mut [f32; 2];
            for (at, &frame) in frames[start..].iter().enumerate() {
                *buffer.add(at) = [frame[0].clamp(-1.0, 1.0), frame[1].clamp(-1.0, 1.0)];
            }
            self.writer.ReleaseBuffer(room as u32, 0)
        }
    }
}

impl Drop for MonitorOut {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

impl Input {
    fn open_device(devices: &IMMDeviceEnumerator, flow: EDataFlow, flags: u32, id: Option<&str>) -> Result<(Self, String)> {
        unsafe {
            let device = match id {
                Some(id) => devices.GetDevice(PCWSTR(HSTRING::from(id).as_ptr()))?,
                None => devices.GetDefaultAudioEndpoint(flow, eConsole)?,
            };
            let resolved = device.GetId()?.to_string().unwrap_or_default();
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let opened = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, format, None);
            let f = *format;
            // 0xFFFE means "see the extension", whose first field repeats the tag: 3 is float, 1 is integer.
            let tag = if f.wFormatTag == 0xFFFE { (*(format as *const WAVEFORMATEXTENSIBLE)).SubFormat.data1 } else { f.wFormatTag as u32 };
            CoTaskMemFree(Some(format as _));
            opened?;
            let reader = client.GetService()?;
            client.Start()?;
            Ok((Self {
                client,
                reader,
                channels: f.nChannels as usize,
                float: tag == 3,
                bytes_per_sample: f.wBitsPerSample as usize / 8,
                step: f.nSamplesPerSec as f64 / RATE as f64,
                phase: 0.0,
                previous: [0.0; 2],
            }, resolved))
        }
    }

    fn open_excluding_self() -> Result<Self> {
        Self::open_process_mode(std::process::id(), PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE)
    }

    /// Opens the sound of one process and the processes it started, with Windows'
    /// process loopback (Windows 10 version 2004 and later).
    pub(crate) fn open_process(pid: u32) -> Result<Self> {
        Self::open_process_mode(pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE)
    }

    fn open_process_mode(pid: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<Self> {
        unsafe {
            let mut target = AUDIOCLIENT_ACTIVATION_PARAMS {
                ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
                Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                    ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: mode },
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
    pub(crate) fn read(&mut self, queue: &mut VecDeque<[f32; 2]>) -> Result<()> {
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
    /// The program's file name without ".exe".
    name: String,
    /// Another program being captured was started by this one, so this
    /// capture holds that one's sound too. It is then used for nothing, so no
    /// sound is heard twice; its own sound is lost meanwhile.
    covers: bool,
    heard: Heard,
    line: Line,
}

/// Sound louder than this, -60 dB, is a program making sound. Programs that
/// keep their sound open while quiet send exact zeros or close to it.
const AUDIBLE: f32 = 0.001;

/// What the window is told: each program heard, once, and where its sound
/// goes; then the programs that hold a track and are not playing now.
fn routing(apps: &[App], slots: &Slots) -> Vec<(String, Heard)> {
    let mut list: Vec<(String, Heard)> = Vec::new();
    let held = slots.0.iter().enumerate().filter_map(|(slot, held)| Some((held.as_deref()?, Heard::Track(FIRST_PROGRAM_TRACK + slot))));
    // A program Windows will not name is left off the list: there is nothing to show for it.
    for (name, to) in apps.iter().filter(|app| !app.covers && !app.name.is_empty()).map(|app| (app.name.as_str(), app.heard)).chain(held) {
        if !list.iter().any(|(seen, _)| seen.eq_ignore_ascii_case(name)) {
            list.push((name.to_owned(), to));
        }
    }
    list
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
/// playing or paused. Kaleido itself is left out.
pub(crate) fn playing(devices: &IMMDeviceEnumerator) -> Vec<u32> {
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

/// A process's program name: its file name without ".exe", as Task Manager
/// shows it. A track is named after it.
pub(crate) fn program(pid: u32) -> String {
    let path = crate::desktop::program_path(pid);
    path.and_then(|path| Some(path.file_stem()?.to_string_lossy().into_owned())).unwrap_or_default()
}

/// The capture thread. Every 10 ms it sends the next piece of every track,
/// stamped on the video's clock. A track never has holes: where a device or a
/// program gave nothing in time (nothing was playing, it was unplugged, it
/// closed) there is silence.
fn capture(epoch: Instant, mixer: Arc<Mixer>, packets: Sender<Result<Packet>>, layout: Layout, sounds: Deck, encoders: Encoders) {
    crate::desktop::ahead_of_others();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut aac = match AudioOut::new(encoders) {
        Ok(pool) => pool,
        Err(e) => {
            let _ = packets.send(Err(e));
            return;
        }
    };
    let devices: Option<IMMDeviceEnumerator> = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };
    let mut lines = [Line::default(), Line::default()];
    let mut device_ids = [String::new(), String::new()];
    let mut system_excludes_self = false;
    let mut extra_line = Line::default();
    let mut extra_id = String::new();
    let mut monitor_out: Option<MonitorOut> = None;
    let mut apps: Vec<App> = Vec::new();
    let mut refused: Vec<u32> = Vec::new();
    let mut left_out: Vec<String> = Vec::new();
    let mut app_gains: Vec<(String, f32)> = Vec::new();
    let mut fresh = VecDeque::new();
    let mut retry = Instant::now();
    let started = Instant::now();
    let offset = (started - epoch).as_nanos() as i64 / 100;
    let mut sent: u64 = 0;
    let mut treatment = crate::voice::Processor::default();
    let mut spike = crate::voice::SpikeDetector::default();
    let mut ducker = crate::voice::Ducker::default();
    let mut vst3_path: Option<PathBuf> = None;
    let mut vst3: Option<crate::vst3::Vst3Host> = None;
    let mut player = Player::default();
    let mut heard: [Vec<[f32; 2]>; 2] = [Vec::new(), Vec::new()];
    let mut rest: Vec<[f32; 2]> = Vec::new();
    let mut tracks: Vec<Vec<[f32; 2]>> = vec![Vec::new(); layout.tracks()];
    let mut pcm_buf: Vec<i16> = Vec::new();
    let mut own: Vec<Vec<[f32; 2]>> = Vec::new();
    while !mixer.stop.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        let dirty = mixer.dirty.swap(false, Relaxed);
        if let (Some(devices), true) = (&devices, dirty || Instant::now() >= retry) {
            let wanted_sys = mixer.system_device.lock().unwrap().clone();
            let wanted_mic = mixer.mic_device.lock().unwrap().clone();
            let wanted_extra = mixer.extra_input.lock().unwrap().clone();
            let want_monitor = mixer.monitor.load(Relaxed);

            let want_exclude = want_monitor && wanted_sys.is_none();
            let default_render = default_device_id(devices, eRender).unwrap_or_default();
            let target_sys = wanted_sys.as_deref().unwrap_or(&default_render);
            if lines[SYSTEM].input.is_none() || system_excludes_self != want_exclude || (!want_exclude && device_ids[SYSTEM] != target_sys) {
                lines[SYSTEM].input = None;
                system_excludes_self = false;
                if want_exclude {
                    if let Ok(input) = Input::open_excluding_self() {
                        lines[SYSTEM].input = Some(input);
                        device_ids[SYSTEM].clear();
                        system_excludes_self = true;
                    }
                }
                if lines[SYSTEM].input.is_none() {
                    if let Ok((input, id)) = Input::open_device(devices, eRender, AUDCLNT_STREAMFLAGS_LOOPBACK, wanted_sys.as_deref()) {
                        lines[SYSTEM].input = Some(input);
                        device_ids[SYSTEM] = id;
                    }
                }
            }

            let default_capture = default_device_id(devices, eCapture).unwrap_or_default();
            let target_mic = wanted_mic.as_deref().unwrap_or(&default_capture);
            if lines[MICROPHONE].input.is_none() || device_ids[MICROPHONE] != target_mic {
                lines[MICROPHONE].input = None;
                if let Ok((input, id)) = Input::open_device(devices, eCapture, 0, wanted_mic.as_deref()) {
                    lines[MICROPHONE].input = Some(input);
                    device_ids[MICROPHONE] = id;
                }
            }

            match wanted_extra.as_deref() {
                Some(id) if !id.is_empty() => {
                    if extra_line.input.is_none() || extra_id != id {
                        extra_line.input = None;
                        if let Ok((input, resolved)) = Input::open_device(devices, eCapture, 0, Some(id)) {
                            extra_line.input = Some(input);
                            extra_id = resolved;
                        }
                    }
                }
                _ => {
                    extra_line.input = None;
                    extra_id.clear();
                }
            }

            if want_monitor && !default_render.is_empty() {
                if monitor_out.as_ref().is_none_or(|out| out.id != default_render) {
                    monitor_out = MonitorOut::open(devices, &default_render).ok();
                }
            } else {
                monitor_out = None;
            }

            left_out = mixer.left_out.lock().unwrap().clone();
            app_gains = mixer.app_gains.lock().unwrap().clone();
            let wanted_vst3 = mixer.vst3_plugin.lock().unwrap().clone();
            if wanted_vst3 != vst3_path {
                vst3 = None;
                vst3_path = wanted_vst3;
                if let Some(path) = &vst3_path {
                    vst3 = crate::vst3::Vst3Host::load(path);
                }
            }
            let custom_gains = app_gains.iter().any(|(_, g)| (*g - 1.0).abs() > 1e-3);
            if matches!(layout, Layout::Mixed | Layout::Separate) && left_out.is_empty() && !custom_gains {
                apps.clear();
            } else {
                let playing = playing(devices);
                apps.retain(|app| playing.contains(&app.pid));
                refused.retain(|pid| playing.contains(pid));
                for pid in playing {
                    if apps.iter().any(|app| app.pid == pid) || refused.contains(&pid) {
                        continue;
                    }
                    match Input::open_process(pid) {
                        Ok(input) => apps.push(App { pid, name: program(pid), covers: false, heard: Heard::Mix, line: Line { input: Some(input), ..Default::default() } }),
                        Err(_) => refused.push(pid),
                    }
                }
                let pids: Vec<u32> = apps.iter().map(|app| app.pid).collect();
                let covers = if pids.len() > 1 { Tree::now().covering(&pids) } else { vec![false; pids.len()] };
                for (app, covers) in apps.iter_mut().zip(covers) {
                    app.covers = covers;
                }
            }
            let mut slots = mixer.slots.lock().unwrap();
            for app in &mut apps {
                app.heard = route(&layout, &mut slots, &app.name, &left_out, false);
            }
            *mixer.apps.lock().unwrap() = routing(&apps, &slots);
            retry = Instant::now() + Duration::from_secs(1);
        }
        let now = (started.elapsed().as_secs_f64() * RATE as f64) as u64;
        for line in lines.iter_mut().chain(std::iter::once(&mut extra_line)).chain(apps.iter_mut().map(|app| &mut app.line)) {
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
        for (which, line) in lines.iter_mut().enumerate() {
            heard[which].clear();
            heard[which].resize(frames, [0f32; 2]);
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
        if mixer.enabled[MICROPHONE].load(Relaxed) {
            let voice = *mixer.voice.lock().unwrap();
            let open = voice.key.is_none_or(|(key, mutes)| (unsafe { GetAsyncKeyState(key as i32) } < 0) != mutes);
            treatment.run(&voice, open, &mut heard[MICROPHONE]);
            if let Some(plugin) = &mut vst3 {
                plugin.process(&mut heard[MICROPHONE]);
            }
        }
        if extra_line.input.is_some() {
            let on = mixer.enabled[MICROPHONE].load(Relaxed);
            let gain = f32::from_bits(mixer.gain[MICROPHONE].load(Relaxed));
            for (i, slot) in heard[MICROPHONE].iter_mut().enumerate() {
                let frame = extra_line.at(sent + i as u64);
                if on {
                    slot[0] = (slot[0] + frame[0] * gain).clamp(-1.0, 1.0);
                    slot[1] = (slot[1] + frame[1] * gain).clamp(-1.0, 1.0);
                }
            }
        }
        if mixer.enabled[MICROPHONE].load(Relaxed) {
            let peak = heard[MICROPHONE].iter().fold(0f32, |peak, frame| peak.max(frame[0].abs().max(frame[1].abs())));
            mixer.level[MICROPHONE].store(peak.to_bits(), Relaxed);
            let thresh = f32::from_bits(mixer.auto_bookmark_db.load(Relaxed));
            if spike.feed(thresh.is_finite().then_some(thresh), &heard[MICROPHONE]) {
                mixer.auto_bookmark.store(true, Relaxed);
            }
            if let Some(out) = &monitor_out {
                if out.play(&heard[MICROPHONE]).is_err() {
                    monitor_out = None;
                }
            }
        } else {
            mixer.level[MICROPHONE].store(0, Relaxed);
        }
        let on = mixer.enabled[SYSTEM].load(Relaxed);
        let gain = f32::from_bits(mixer.gain[SYSTEM].load(Relaxed));
        own.resize_with(apps.len(), Vec::new);
        own.truncate(apps.len());
        let mut slots = mixer.slots.lock().unwrap();
        let mut adjusted_any = false;
        for (app, sound) in apps.iter_mut().zip(&mut own) {
            sound.clear();
            sound.reserve(frames);
            let mult = app_gain(&app_gains, &app.name);
            adjusted_any |= (mult - 1.0).abs() > 1e-3;
            let app_scale = gain * mult;
            let mut loud = false;
            for i in 0..frames as u64 {
                let frame = app.line.at(sent + i);
                loud |= frame[0].abs().max(frame[1].abs()) > AUDIBLE;
                sound.push(if on && !app.covers { [frame[0] * app_scale, frame[1] * app_scale] } else { [0.0; 2] });
            }
            app.heard = route(&layout, &mut slots, &app.name, &left_out, loud && !app.covers);
        }
        drop(slots);
        let add = |into: &mut [[f32; 2]], sound: &[[f32; 2]]| into.iter_mut().zip(sound).for_each(|(into, frame)| *into = [into[0] + frame[0], into[1] + frame[1]]);
        if apps.iter().any(|app| app.heard == Heard::LeftOut) || adjusted_any {
            rest.clear();
            rest.resize(frames, [0f32; 2]);
            for (_, sound) in apps.iter().zip(&own).filter(|(app, _)| app.heard != Heard::LeftOut) {
                add(&mut rest, sound);
            }
            let peak = rest.iter().fold(0f32, |peak, frame| peak.max(frame[0].abs().max(frame[1].abs())));
            mixer.level[SYSTEM].store(peak.to_bits(), Relaxed);
            std::mem::swap(&mut heard[SYSTEM], &mut rest);
        }
        let duck_db = if mixer.enabled[MICROPHONE].load(Relaxed) {
            let v = f32::from_bits(mixer.ducking_db.load(Relaxed));
            v.is_finite().then_some(v)
        } else {
            None
        };
        {
            let [sys, mic] = &mut heard;
            let mut targets: Vec<&mut [[f32; 2]]> = Vec::with_capacity(1 + own.len());
            targets.push(sys.as_mut_slice());
            for (app, buf) in apps.iter().zip(own.iter_mut()) {
                if app.heard != Heard::LeftOut {
                    targets.push(buf.as_mut_slice());
                }
            }
            ducker.apply(duck_db, mic, &mut targets);
        }
        if duck_db.is_some() {
            let peak = heard[SYSTEM].iter().fold(0f32, |peak, frame| peak.max(frame[0].abs().max(frame[1].abs())));
            mixer.level[SYSTEM].store(peak.to_bits(), Relaxed);
        }
        for track in &mut tracks {
            track.clear();
            track.resize(frames, [0f32; 2]);
        }
        for (app, sound) in apps.iter().zip(&own) {
            if let Heard::Track(track) = app.heard {
                add(&mut tracks[track], sound);
            }
        }
        add(&mut tracks[0], &heard[SYSTEM]);
        add(&mut tracks[0], &heard[MICROPHONE]);
        match &layout {
            Layout::Mixed => {}
            Layout::Separate => {
                tracks[1].copy_from_slice(&heard[SYSTEM]);
                tracks[2].copy_from_slice(&heard[MICROPHONE]);
            }
            Layout::Apps(_) => {
                if apps.is_empty() {
                    tracks[1].copy_from_slice(&heard[SYSTEM]);
                }
                tracks[2].copy_from_slice(&heard[MICROPHONE]);
            }
            Layout::Programs(_) => tracks[1].copy_from_slice(&heard[MICROPHONE]),
        }
        player.follow(&sounds, started, sent);
        if player.is_playing() {
            player.mix(&mut tracks[0], sent);
            if matches!(layout, Layout::Separate | Layout::Apps(_)) {
                player.mix(&mut tracks[1], sent);
            }
            player.done(sent + frames as u64);
        }
        {
            let mut levels = mixer.track_levels.lock().unwrap();
            levels.resize(tracks.len(), 0.0);
            for (slot, samples) in levels.iter_mut().zip(&tracks) {
                *slot = samples.iter().fold(0f32, |peak, frame| peak.max(frame[0].abs().max(frame[1].abs())));
            }
        }
        let pts = offset + (sent as i64) * SECOND / RATE as i64;
        sent += frames as u64;
        for (track, samples) in tracks.iter().enumerate() {
            pcm_into(samples, &mut pcm_buf);
            match aac.encode(track, pts, &pcm_buf, &packets) {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => {
                    let _ = packets.send(Err(e));
                    return;
                }
            }
        }
    }
    aac.drain_all(&packets);
}

fn pcm_into(track: &[[f32; 2]], out: &mut Vec<i16>) {
    out.clear();
    out.reserve(track.len() * 2);
    for &[l, r] in track {
        out.push((l.clamp(-1.0, 1.0) * 32767.0) as i16);
        out.push((r.clamp(-1.0, 1.0) * 32767.0) as i16);
    }
}

#[cfg(test)]
fn pcm(track: &[[f32; 2]]) -> Vec<i16> {
    let mut out = Vec::new();
    pcm_into(track, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_past_full_scale_is_held_there() {
        let mut track = vec![[0.75f32, -0.75]; 4];
        // A full-scale sound over sound that is already loud.
        let deck: Deck = Default::default();
        let started = Instant::now();
        let mut player = Player::default();
        crate::sound::tests::cue_into(&deck, &[[1.0, -1.0], [0.25, -0.25]], 1.0, started);
        player.follow(&deck, started, 0);
        player.mix(&mut track, 0);
        assert_eq!(pcm(&track), [32767, -32767, 32767, -32767, 24575, -24575, 24575, -24575]);
        assert_eq!(pcm(&[[f32::NAN, 2.0]]), [0, 32767], "nothing a source sends can wrap round");
    }

    #[test]
    fn programs_take_free_tracks_in_the_order_they_make_sound_and_keep_them() {
        let (layout, mut slots, none) = (Layout::Programs(2), Slots::new(2), Vec::new());
        // A program that keeps its sound open but quiet takes nothing.
        assert_eq!(route(&layout, &mut slots, "Discord", &none, false), Heard::Mix);
        assert_eq!(route(&layout, &mut slots, "cs2", &none, true), Heard::Track(2));
        assert_eq!(route(&layout, &mut slots, "Discord", &none, true), Heard::Track(3));
        // Both tracks are taken: a third program is in the mix only.
        assert_eq!(route(&layout, &mut slots, "chrome", &none, true), Heard::Mix);
        // Gone quiet, or closed and started again, a program still has its track.
        assert_eq!(route(&layout, &mut slots, "cs2", &none, false), Heard::Track(2));
        assert_eq!(route(&layout, &mut slots, "DISCORD", &none, true), Heard::Track(3));
        assert_eq!(layout.names(&slots), ["Everything", "Microphone", "cs2", "Discord"]);
    }

    #[test]
    fn a_free_track_is_named_by_its_number_and_needs_a_named_program() {
        let (layout, mut slots) = (Layout::Programs(3), Slots::new(3));
        assert_eq!(route(&layout, &mut slots, "", &[], true), Heard::Mix);
        assert_eq!(route(&layout, &mut slots, "Spotify", &[], true), Heard::Track(2));
        assert_eq!(layout.names(&slots), ["Everything", "Microphone", "Spotify", "Program 2", "Program 3"]);
        assert_eq!(layout.tracks(), 5);
    }

    #[test]
    fn a_program_left_out_goes_nowhere_in_any_layout_and_takes_no_track() {
        let left_out = vec!["spotify".to_owned()];
        let mut slots = Slots::new(1);
        let music = Layout::Apps(vec![AppTrack { name: "Music".into(), apps: vec!["spotify".into()] }]);
        for layout in [Layout::Mixed, Layout::Separate, music, Layout::Programs(1)] {
            assert_eq!(route(&layout, &mut slots, "Spotify", &left_out, true), Heard::LeftOut, "{layout:?}");
        }
        assert_eq!(slots, Slots::new(1));
        assert_eq!(route(&Layout::Programs(1), &mut slots, "cs2", &left_out, true), Heard::Track(2));
    }

    #[test]
    fn named_tracks_still_sort_programs_by_name() {
        let layout = Layout::Apps(vec![AppTrack { name: "Voice chat".into(), apps: vec!["discord".into()] }, AppTrack { name: "Music".into(), apps: vec!["spotify".into()] }]);
        let mut slots = Slots::default();
        assert_eq!(route(&layout, &mut slots, "Spotify", &[], false), Heard::Track(4));
        assert_eq!(route(&layout, &mut slots, "Discord", &[], false), Heard::Track(3));
        assert_eq!(route(&layout, &mut slots, "cs2", &[], true), Heard::Track(1));
        assert_eq!(layout.names(&slots), ["Everything", "Games and other programs", "Microphone", "Voice chat", "Music"]);
    }

    #[test]
    fn a_capture_that_holds_another_programs_sound_is_found() {
        // 1 started 2 and 3; 3 started 4. 9 is on its own. 5 and 6 claim each
        // other as parent, which a stale tree can do.
        let parents = HashMap::from([(2, 1), (3, 1), (4, 3), (9, 8), (5, 6), (6, 5)]);
        let parent = |pid| parents.get(&pid).copied();
        assert_eq!(covering(&[1, 2, 4, 9], parent), [true, false, false, false]);
        // 3 is not captured, but 1 still holds 4 through it.
        assert_eq!(covering(&[4, 1], parent), [false, true]);
        assert_eq!(covering(&[2, 4], parent), [false, false]);
        assert_eq!(covering(&[5, 6], parent), [true, true]);
    }

    #[test]
    fn the_window_hears_each_program_once_and_the_tracks_held() {
        let app = |pid, name: &str, covers, heard| App { pid, name: name.into(), covers, heard, line: Line::default() };
        let mut slots = Slots::new(3);
        slots.take("cs2");
        slots.take("Discord");
        let apps = [app(1, "chrome", false, Heard::Mix), app(2, "Chrome", false, Heard::Mix), app(6, "", false, Heard::Mix), app(3, "cs2", false, Heard::Track(2)), app(4, "steam", true, Heard::Mix), app(5, "Spotify", false, Heard::LeftOut)];
        let list = routing(&apps, &slots);
        let list: Vec<(&str, Heard)> = list.iter().map(|(name, to)| (name.as_str(), *to)).collect();
        // Discord holds a track but is not playing; steam's capture is used for nothing.
        assert_eq!(list, [("chrome", Heard::Mix), ("cs2", Heard::Track(2)), ("Spotify", Heard::LeftOut), ("Discord", Heard::Track(3))]);
    }

    #[test]
    fn app_gain_matches_case_insensitively_and_clamps() {
        let gains = vec![("discord".to_owned(), 0.5), ("spotify".to_owned(), 3.0), ("muted".to_owned(), -1.0)];
        assert!((app_gain(&gains, "Discord") - 0.5).abs() < 1e-6);
        assert!((app_gain(&gains, "SPOTIFY") - 2.0).abs() < 1e-6);
        assert!((app_gain(&gains, "muted") - 0.0).abs() < 1e-6);
        assert!((app_gain(&gains, "cs2") - 1.0).abs() < 1e-6);
        assert!((app_gain(&gains, "") - 1.0).abs() < 1e-6);
    }
}
#[cfg(test)]
mod muted {
    use super::*;

    /// What Discord would hear of a window of Kaleido's: the sound of Kaleido's
    /// own process, through process loopback. Played with the process's own
    /// session muted, so the user does not hear it: loopback does not get it either.
    /// With KALEIDO_MUTE=0, quietly and unmuted, it does; with KALEIDO_ELSEWHERE
    /// set too, on another output than the default, it still does.
    /// cargo test -p kaleido-engine muted -- --ignored --nocapture
    #[test]
    #[ignore = "needs a sound device"]
    fn process_loopback_hears_a_program_after_its_volume_on_any_output() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            // With KALEIDO_ELSEWHERE set: on another output than the default one, which the user does not hear.
            let default = devices.GetDefaultAudioEndpoint(eRender, eConsole).unwrap();
            let device = match std::env::var("KALEIDO_ELSEWHERE") {
                Ok(_) => {
                    let all = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap();
                    let mine = default.GetId().unwrap().to_string().unwrap();
                    (0..all.GetCount().unwrap()).map(|i| all.Item(i).unwrap()).find(|d| d.GetId().unwrap().to_string().unwrap() != mine).expect("another output")
                }
                Err(_) => default,
            };
            println!("playing on {}", device.GetId().unwrap().to_string().unwrap());
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
            let format = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: 48_000, nAvgBytesPerSec: 48_000 * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 2_000_000, 0, &format, None).unwrap();
            let volume: ISimpleAudioVolume = client.GetService().unwrap();
            let muted = std::env::var("KALEIDO_MUTE").map_or(true, |v| v != "0");
            volume.SetMute(muted, std::ptr::null()).unwrap();
            let render: IAudioRenderClient = client.GetService().unwrap();
            let size = client.GetBufferSize().unwrap();
            client.Start().unwrap();
            let mut listen = Input::open_process(std::process::id()).unwrap();
            let (mut queue, mut phase, mut peak) = (VecDeque::new(), 0.0f32, 0.0f32);
            let until = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < until {
                let free = size - client.GetCurrentPadding().unwrap();
                if free > 0 {
                    let data = render.GetBuffer(free).unwrap() as *mut f32;
                    for i in 0..free as usize {
                        let v = (phase * std::f32::consts::TAU).sin() * if muted { 0.3 } else { 0.05 };
                        phase = (phase + 440.0 / 48_000.0) % 1.0;
                        *data.add(2 * i) = v;
                        *data.add(2 * i + 1) = v;
                    }
                    render.ReleaseBuffer(free, 0).unwrap();
                }
                listen.read(&mut queue).unwrap();
                peak = queue.drain(..).fold(peak, |peak, [l, r]| peak.max(l.abs()).max(r.abs()));
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = client.Stop();
            println!("muted {muted}, process loopback heard a peak of {peak:.4}");
            // Found on this PC: process loopback hears a program after its own
            // volume, so a muted Kaleido would be silent for Discord as well; it
            // hears every output, so playing on one the user does not hear works.
            if muted {
                assert!(peak < 0.01, "a muted session was heard");
            } else {
                assert!(peak > 0.01, "process loopback hears nothing");
            }
        }
    }
}
