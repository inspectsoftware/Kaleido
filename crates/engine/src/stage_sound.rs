//! Sound for the output window: what Discord hears when it shares Kaleido's
//! window "with sound".
//!
//! Discord takes a shared window's sound from the program the window belongs
//! to, Kaleido, through Windows' process loopback. So Kaleido plays the sound
//! it wants Discord to hear: the program on show in the output window, and the
//! programs the user lists ("spotify", to be heard over a game), each captured
//! on its own. Nothing else of the PC is in it: a program on another screen is
//! not heard.
//!
//! It is played on an output the user does not listen to (a virtual cable,
//! Steam's streaming speakers, a monitor's speakers turned down), so the user
//! does not hear it twice. Process loopback hears a program's sound on every
//! output, but after the program's own volume: muting Kaleido would silence it
//! for Discord too (both checked on this PC, `audio::muted`).
use crate::audio::{Input, RATE, playing, program};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STGM_READ},
    },
    core::{HSTRING, PCWSTR},
};

/// What the output window's sound holds, and where it is played.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct StageSound {
    /// The sound of the program on show in the output window.
    pub shown: bool,
    /// Programs always heard, whatever is on show: file names without ".exe",
    /// or the start of them, in any case.
    pub always: Vec<String>,
    /// Programs never heard, whatever is on show: muted for the stream. Voice
    /// chat above all, or whoever is talking hears themselves.
    pub never: Vec<String>,
    /// The output it is played on, by its id ([`outputs`]). `None`: the first
    /// one that is plainly not for listening (a virtual cable, streaming speakers).
    pub output: Option<String>,
}

/// A sound output: its id, its name, and whether it is the default one.
#[derive(Clone, PartialEq, Debug)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// `PKEY_Device_FriendlyName`.
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };

/// Every sound output that is working now.
pub fn outputs() -> Vec<Output> {
    endpoints(eRender)
}

/// Every sound input (microphone, line-in) that is working now.
pub fn inputs() -> Vec<Output> {
    endpoints(eCapture)
}

fn endpoints(flow: EDataFlow) -> Vec<Output> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(devices) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return Vec::new() };
        let default = devices.GetDefaultAudioEndpoint(flow, eConsole).ok().and_then(|device| device.GetId().ok()).and_then(|id| id.to_string().ok()).unwrap_or_default();
        let Ok(all) = devices.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else { return Vec::new() };
        (0..all.GetCount().unwrap_or(0))
            .filter_map(|at| {
                let device = all.Item(at).ok()?;
                let id = device.GetId().ok()?.to_string().ok()?;
                let name = device.OpenPropertyStore(STGM_READ).ok().and_then(|store| store.GetValue(&FRIENDLY_NAME).ok()).map(|value| value.to_string()).unwrap_or_default();
                Some(Output { default: id == default, id, name })
            })
            .collect()
    }
}

/// The output to play on when none is chosen: one plainly not for listening.
pub fn quiet_output(all: &[Output]) -> Option<&Output> {
    let quiet = ["CABLE Input", "Steam Streaming Speakers", "VB-Audio", "Virtual"];
    quiet.iter().find_map(|word| all.iter().find(|output| !output.default && output.name.contains(word)))
}

/// The sound for the output window, on a thread of its own while it runs.
pub(crate) struct Player {
    wanted: Arc<Mutex<StageSound>>,
    /// The programs on show in the output window, as the stage's feed found them.
    pub on_show: Arc<Mutex<Vec<String>>>,
    quit: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    pub fn start(wanted: StageSound, tell: impl Fn(String) + Send + 'static) -> Self {
        let (wanted, on_show, quit) = (Arc::new(Mutex::new(wanted)), Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        let (w, s, q) = (wanted.clone(), on_show.clone(), quit.clone());
        let thread = std::thread::Builder::new().name("kaleido-stage-sound".into()).spawn(move || run(&w, &s, &q, &tell)).ok();
        Self { wanted, on_show, quit, thread }
    }

    pub fn set(&self, wanted: StageSound) {
        *self.wanted.lock().unwrap() = wanted;
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.quit.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Where the sound is played: a stream on an output, in the 48 kHz stereo floats it is mixed in.
struct Out {
    id: String,
    client: IAudioClient,
    writer: IAudioRenderClient,
    size: u32,
}

impl Out {
    fn open(devices: &IMMDeviceEnumerator, id: &str) -> windows::core::Result<Self> {
        unsafe {
            let device = devices.GetDevice(PCWSTR(HSTRING::from(id).as_ptr()))?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 2_000_000, 0, &format, None)?;
            let writer = client.GetService()?;
            let size = client.GetBufferSize()?;
            client.Start()?;
            Ok(Self { id: id.to_owned(), client, writer, size })
        }
    }

    /// Plays as much of `mix` as there is room for, keeping a little ahead with silence
    /// so the stream never runs dry. Returns how much of `mix` it took.
    fn play(&self, mix: &[[f32; 2]]) -> windows::core::Result<usize> {
        unsafe {
            let free = self.size - self.client.GetCurrentPadding()?;
            // About 40 ms ahead at most: Discord should hear it when it happens.
            let room = free.min(RATE / 25).min(self.size) as usize;
            if room == 0 {
                return Ok(0);
            }
            let take = mix.len().min(room);
            let buffer = self.writer.GetBuffer(room as u32)? as *mut [f32; 2];
            for at in 0..room {
                *buffer.add(at) = if at < take { mix[at] } else { [0.0; 2] };
            }
            self.writer.ReleaseBuffer(room as u32, 0)?;
            Ok(take)
        }
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn run(wanted: &Mutex<StageSound>, on_show: &Mutex<Vec<String>>, quit: &AtomicBool, tell: &dyn Fn(String)) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(devices) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }) else { return };
    let mut out: Option<Out> = None;
    let mut heard: HashMap<u32, (Input, VecDeque<[f32; 2]>)> = HashMap::new();
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut looked = Instant::now() - Duration::from_secs(1);
    let mut said = false;
    while !quit.load(Relaxed) {
        if looked.elapsed() >= Duration::from_millis(500) {
            looked = Instant::now();
            let now = wanted.lock().unwrap().clone();
            // Where it plays: the chosen output, or a quiet one.
            let all = outputs();
            let id = now.output.clone().filter(|id| all.iter().any(|output| &output.id == id)).or_else(|| quiet_output(&all).map(|output| output.id.clone()));
            match id {
                Some(id) if out.as_ref().is_none_or(|out| out.id != id) => match Out::open(&devices, &id) {
                    Ok(opened) => (out, said) = (Some(opened), false),
                    Err(e) => {
                        out = None;
                        if !said {
                            tell(format!("Discord's sound could not be played on its output: {}", e.message()));
                            said = true;
                        }
                    }
                },
                None if !said => {
                    out = None;
                    tell("Discord's sound needs an output you do not listen to, such as VB-Audio Virtual Cable: pick one on the Output page".into());
                    said = true;
                }
                _ => {}
            }
            // Whose sound: the programs on show and the ones always heard, playing now.
            let shown = if now.shown { on_show.lock().unwrap().clone() } else { Vec::new() };
            let wants = |name: &str| {
                let name = name.to_lowercase();
                let is = |wanted: &String| !wanted.is_empty() && name.starts_with(&wanted.to_lowercase());
                !name.is_empty() && shown.iter().chain(&now.always).any(is) && !now.never.iter().any(is)
            };
            let pids: Vec<u32> = playing(&devices).into_iter().filter(|pid| wants(names.entry(*pid).or_insert_with(|| program(*pid)))).collect();
            heard.retain(|pid, _| pids.contains(pid));
            for pid in pids {
                if let std::collections::hash_map::Entry::Vacant(slot) = heard.entry(pid) {
                    if let Ok(input) = Input::open_process(pid) {
                        slot.insert((input, VecDeque::new()));
                    }
                }
            }
        }
        // Mix what came, frame by frame, and play it.
        for (input, queue) in heard.values_mut() {
            let _ = input.read(queue);
            // A program whose clock runs ahead piles sound up: past a fifth of a second, the oldest goes.
            let most = RATE as usize / 5;
            if queue.len() > most {
                queue.drain(..queue.len() - most / 2);
            }
        }
        let ready = heard.values().map(|(_, queue)| queue.len()).max().unwrap_or(0);
        let mut mix = vec![[0.0f32; 2]; ready];
        for (_, queue) in heard.values() {
            for (at, frame) in queue.iter().enumerate() {
                mix[at][0] += frame[0];
                mix[at][1] += frame[1];
            }
        }
        for frame in &mut mix {
            *frame = [frame[0].clamp(-1.0, 1.0), frame[1].clamp(-1.0, 1.0)];
        }
        let took = match &out {
            Some(out) => out.play(&mix).unwrap_or(mix.len()),
            None => mix.len(),
        };
        for (_, queue) in heard.values_mut() {
            queue.drain(..took.min(queue.len()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Discord would hear of the output window: another program's sound,
    /// captured on its own and played by Kaleido on a quiet output, is in
    /// Kaleido's own process loopback.
    /// cargo test -p kaleido-engine stage_sound -- --ignored --nocapture
    #[test]
    #[ignore = "needs sound outputs, and plays a quiet tone on the default one"]
    fn a_listed_programs_sound_is_in_kaleidos_own_sound() {
        let all = outputs();
        for output in &all {
            println!("output: {}{}", output.name, if output.default { " (default)" } else { "" });
        }
        let quiet = quiet_output(&all).expect("a quiet output, such as VB-Audio Virtual Cable");
        println!("plays on {}", quiet.name);
        // A quiet tone, three seconds long, played by PowerShell.
        let wav = std::env::temp_dir().join(format!("kaleido-stage-sound-{}.wav", std::process::id()));
        let frames = RATE as usize * 3;
        let mut bytes = Vec::with_capacity(44 + frames * 4);
        for (tag, value) in [(b"RIFF", 36 + frames as u32 * 4)] {
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&RATE.to_le_bytes());
        bytes.extend_from_slice(&(RATE * 4).to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(frames as u32 * 4).to_le_bytes());
        for at in 0..frames {
            let v = ((at as f32 * 440.0 / RATE as f32 * std::f32::consts::TAU).sin() * 0.05 * 32767.0) as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(&wav, bytes).unwrap();
        let mut player_process = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("(New-Object Media.SoundPlayer '{}').PlaySync()", wav.display())]).spawn().unwrap();
        let player = Player::start(StageSound { shown: false, always: vec!["powershell".into()], never: Vec::new(), output: None }, |why| println!("said: {why}"));
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut listen = Input::open_process(std::process::id()).unwrap();
        let (mut queue, mut peak) = (VecDeque::new(), 0.0f32);
        let until = Instant::now() + Duration::from_millis(3500);
        while Instant::now() < until {
            listen.read(&mut queue).unwrap();
            peak = queue.drain(..).fold(peak, |peak, [l, r]| peak.max(l.abs()).max(r.abs()));
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(player);
        let _ = player_process.wait();
        let _ = std::fs::remove_file(&wav);
        println!("Kaleido's own sound peaked at {peak:.4}");
        assert!(peak > 0.02, "the listed program's sound did not reach Kaleido's own sound");
    }
}

#[cfg(test)]
mod on_screens {
    /// Which programs' sound goes with each display, as the output window would hear it.
    /// cargo test -p kaleido-engine on_screens -- --ignored --nocapture
    #[test]
    #[ignore = "needs this PC's displays"]
    fn every_display_has_the_programs_on_it() {
        let count = crate::capture::displays().unwrap().len();
        let mut any = false;
        for at in 0..count {
            let programs = crate::desktop::programs_of(crate::Target::Display(at));
            println!("display {}: {programs:?}", at + 1);
            any |= !programs.is_empty();
        }
        assert!(any, "no program on any display");
    }
}
