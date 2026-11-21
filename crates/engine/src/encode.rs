//! H.264, HEVC and AV1 on the GPU, through the hardware encoders Media Foundation exposes
//! (NVIDIA NVENC, AMD VCN, Intel Quick Sync all come as "transforms" from the driver).
use crate::replay::{Packet, Track};
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::E_OUTOFMEMORY,
        Graphics::Direct3D11::ID3D11Texture2D,
        Media::MediaFoundation::*,
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree},
            Variant::{VARIANT, VT_BOOL, VT_UI4},
        },
    },
    core::{Error, GUID, Interface, PWSTR, Result},
};

/// A video format the engine can encode to, given a hardware encoder for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Codec {
    H264,
    Hevc,
    /// The thriftiest of the three. Only recent graphics cards encode it, and
    /// Windows itself cannot play it without an extra codec.
    Av1,
}

impl Codec {
    fn format(self) -> GUID {
        match self {
            Codec::H264 => MFVideoFormat_H264,
            Codec::Hevc => MFVideoFormat_HEVC,
            Codec::Av1 => MFVideoFormat_AV1,
        }
    }

    /// The share of H.264's bit rate this codec needs for the same picture.
    pub fn thrift(self) -> f64 {
        match self {
            Codec::H264 => 1.0,
            Codec::Hevc => 0.65,
            Codec::Av1 => 0.55,
        }
    }
}

/// The hardware encoders Windows offers for a codec, on any GPU.
unsafe fn candidates(codec: Codec) -> Result<Vec<IMFActivate>> {
    let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
    let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: codec.format() };
    unsafe {
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, Some(&input), Some(&output), &mut list, &mut count)?;
        let found = (0..count as usize).filter_map(|i| std::ptr::read(list.add(i))).collect();
        CoTaskMemFree(Some(list as _));
        Ok(found)
    }
}

/// The codecs this PC has a hardware encoder for. One of them may still be
/// refused for a display driven by a GPU that lacks it.
pub fn codecs() -> Vec<Codec> {
    unsafe {
        // Media Foundation must be running to list its encoders.
        if MFStartup(MF_VERSION, MFSTARTUP_FULL).is_err() {
            return vec![Codec::H264];
        }
        let found = [Codec::H264, Codec::Hevc, Codec::Av1].into_iter().filter(|codec| candidates(*codec).is_ok_and(|list| !list.is_empty())).collect();
        let _ = MFShutdown();
        found
    }
}

/// How many frames may wait for the encoder. On a busy GPU a frame takes the
/// encoder about as long as the next takes to arrive, and the two drift past each
/// other: with room for one, every wobble cost a frame (measured: 10 to 30 lost
/// in 20 s beside a game and a build). A few in line cost nothing but a moment.
const WAITING: usize = 3;

/// What the encoder's own thread and the engine's thread both touch.
struct State {
    /// How many frames the encoder has asked for and not yet been given.
    wanted: u32,
    /// Frames that arrived before the encoder asked for one, oldest first.
    waiting: VecDeque<(IMFSample, i64)>,
    /// When each frame still inside the encoder went in, to time the encode.
    sent: VecDeque<(i64, Instant)>,
    /// Seconds from frame in to packet out, for the newest packet.
    latency: f32,
    /// Packets produced so far. Zero means the encoder is still warming up.
    produced: u64,
    /// What a player needs before the first frame (SPS and PPS, and VPS for
    /// HEVC). `None` until the first keyframe has shown it.
    header: Option<Vec<u8>>,
    /// Why the encoder stopped, if it did.
    failed: Option<Error>,
}

/// The encoder and the state around it. Every call into the encoder is made
/// with `state` locked, so the two threads never talk to it at once.
struct Core {
    transform: IMFTransform,
    state: Mutex<State>,
    provides_samples: bool,
    output_size: u32,
    codec: Codec,
    fps: u32,
}

// Media Foundation's objects may be used from any thread; the bindings cannot know that.
unsafe impl Send for Core {}
unsafe impl Sync for Core {}

/// The encoder's event queue, on its way to the thread that listens to it.
struct Events(IMFMediaEventGenerator);
unsafe impl Send for Events {}

/// Encoders running in this process, and for tests the most there may be.
static RUNNING: AtomicUsize = AtomicUsize::new(0);
static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);

/// For tests: refuse a new encoder while `most` are running, as a graphics card
/// does that runs only so many at once (NVIDIA's consumer cards). `None` lifts
/// the limit. A real card's limit cannot be reached without taking encoders
/// from whatever else on the PC uses them.
#[doc(hidden)]
pub fn limit_encoders(most: Option<usize>) {
    LIMIT.store(most.unwrap_or(usize::MAX), Relaxed);
}

pub struct Encoder {
    core: Arc<Core>,
    packets: Receiver<Packet>,
    thread: Option<JoinHandle<()>>,
    /// Shown to the user: which encoder is in use.
    pub name: String,
    pub codec: Codec,
    size: (u32, u32),
    fps: u32,
    bitrate: u32,
}

/// Rate control mode for video encoding.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum RateControl {
    #[default]
    Cbr,
    Vbr,
}

impl Encoder {
    /// Finds a hardware encoder that works with the capture device. Each one only
    /// accepts a device on its own GPU, so on a two-GPU laptop the first few can fail.
    pub fn new(manager: &IMFDXGIDeviceManager, codec: Codec, size: (u32, u32), fps: u32, bitrate: u32) -> Result<Self> {
        Self::new_with_mode(manager, codec, size, fps, bitrate, RateControl::Cbr)
    }

    /// Same as `new`, with explicit CBR or VBR rate control (used by Suite export).
    pub fn new_with_mode(manager: &IMFDXGIDeviceManager, codec: Codec, size: (u32, u32), fps: u32, bitrate: u32, rate_control: RateControl) -> Result<Self> {
        let mut last_error = Error::from(MF_E_TOPO_CODEC_NOT_FOUND);
        if RUNNING.load(Relaxed) >= LIMIT.load(Relaxed) {
            return Err(E_OUTOFMEMORY.into());
        }
        unsafe {
            for candidate in candidates(codec)? {
                match Self::start(&candidate, manager, codec, size, fps, bitrate, rate_control) {
                    Ok(encoder) => return Ok(encoder),
                    Err(e) => {
                        last_error = e;
                        let _ = candidate.ShutdownObject();
                    }
                }
            }
        }
        Err(last_error)
    }

    unsafe fn start(candidate: &IMFActivate, manager: &IMFDXGIDeviceManager, codec: Codec, size: (u32, u32), fps: u32, bitrate: u32, rate_control: RateControl) -> Result<Self> {
        unsafe {
            let (mut text, mut length) = (PWSTR::null(), 0);
            candidate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut text, &mut length)?;
            let name = text.to_string().unwrap_or_default();
            CoTaskMemFree(Some(text.0 as _));

            let transform: IMFTransform = candidate.ActivateObject()?;
            // Hardware encoders are asynchronous and stay locked until asked.
            transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            // Encoder options are best effort: not every driver knows every one.
            if let Ok(options) = transform.cast::<ICodecAPI>() {
                let mode = match rate_control {
                    RateControl::Cbr => eAVEncCommonRateControlMode_CBR.0 as u32,
                    RateControl::Vbr => eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32,
                };
                let _ = options.SetValue(&CODECAPI_AVEncCommonRateControlMode, &number(mode));
                let _ = options.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &number(bitrate));
                // A keyframe every two seconds: the grain at which a clip can start.
                let _ = options.SetValue(&CODECAPI_AVEncMPVGOPSize, &number(fps * 2));
                // No B-frames, so packets leave in the order they are shown.
                let _ = options.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &number(0));
                let _ = options.SetValue(&CODECAPI_AVLowLatencyMode, &flag(true));
                // Above 120 fps there are under 8 ms for a frame: ask for the
                // encoder's fastest work (0 on a scale to 100) rather than its finest.
                if fps > 120 {
                    let _ = options.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &number(0));
                }
            }

            let output = video_type(codec.format(), size, fps)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            match codec {
                Codec::H264 => output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?,
                Codec::Hevc => output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH265VProfile_Main_420_8.0 as u32)?,
                // Its one 8-bit profile is what an encoder gives unasked.
                Codec::Av1 => {}
            }
            transform.SetOutputType(0, &output, 0)?;
            transform.SetInputType(0, &video_type(MFVideoFormat_NV12, size, fps)?, 0)?;

            let info = transform.GetOutputStreamInfo(0)?;
            let provides = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
            let events = Events(transform.cast()?);
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let state = State { wanted: 0, waiting: VecDeque::new(), sent: VecDeque::new(), latency: 0.0, produced: 0, header: None, failed: None };
            let core = Arc::new(Core { transform, state: Mutex::new(state), provides_samples: info.dwFlags & provides != 0, output_size: info.cbSize, codec, fps });
            let (sender, packets) = channel();
            let for_thread = core.clone();
            let thread = std::thread::Builder::new().name("kaleido-encoder".into()).spawn(move || listen(for_thread, events, sender)).ok();
            RUNNING.fetch_add(1, Relaxed);
            Ok(Self { core, packets, thread, name, codec, size, fps, bitrate })
        }
    }

    /// Hands a frame to the encoder. If the encoder has not asked for one yet,
    /// the frame waits and goes in the moment it does. Only a few can wait:
    /// returns false when this one pushed the oldest out, which is a dropped
    /// frame for the caller to count.
    pub fn push(&mut self, frame: &ID3D11Texture2D, pts: i64, duration: i64) -> Result<bool> {
        let sample = unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, frame, 0, false)?;
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(duration)?;
            sample
        };
        let mut state = self.core.state.lock().unwrap();
        if let Some(why) = state.failed.take() {
            return Err(why);
        }
        let displaced = state.waiting.len() >= WAITING;
        if displaced {
            state.waiting.pop_front();
        }
        state.waiting.push_back((sample, pts));
        self.core.feed(&mut state)?;
        Ok(!displaced)
    }

    /// Hands a frame to the encoder for offline export, waiting if the queue is
    /// full so no frame is ever dropped.
    pub fn push_sync(&mut self, frame: &ID3D11Texture2D, pts: i64, duration: i64) -> Result<()> {
        let sample = unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, frame, 0, false)?;
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(duration)?;
            sample
        };
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            {
                let mut state = self.core.state.lock().unwrap();
                if let Some(why) = state.failed.take() {
                    return Err(why);
                }
                if state.waiting.len() < WAITING {
                    state.waiting.push_back((sample, pts));
                    self.core.feed(&mut state)?;
                    return Ok(());
                }
            }
            if Instant::now() >= deadline {
                return Err(Error::from(E_OUTOFMEMORY));
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Drains remaining packets after all offline frames have been pushed.
    pub fn drain(&mut self, packets: &mut Vec<Packet>) -> Result<()> {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while !self.core.state.lock().unwrap().waiting.is_empty() && Instant::now() < deadline {
            packets.extend(self.packets.try_iter());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        unsafe {
            let _ = self.core.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.core.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
        let mut quiet = Instant::now();
        while quiet.elapsed() < std::time::Duration::from_millis(120) && Instant::now() < deadline {
            let before = packets.len();
            packets.extend(self.packets.try_iter());
            if packets.len() > before {
                quiet = Instant::now();
            } else {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        self.core.state.lock().unwrap().failed.take().map_or(Ok(()), Err)
    }

    /// Asks for a keyframe soon, so that a paused recording can go on without
    /// waiting up to two seconds for the next regular one. Best effort.
    pub fn force_keyframe(&self) {
        if let Ok(options) = self.core.transform.cast::<ICodecAPI>() {
            let _state = self.core.state.lock().unwrap();
            unsafe {
                let _ = options.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &number(1));
            }
        }
    }

    /// Collects the packets finished since the last call. Never waits.
    pub fn poll(&mut self, packets: &mut Vec<Packet>) -> Result<()> {
        packets.extend(self.packets.try_iter());
        self.core.state.lock().unwrap().failed.take().map_or(Ok(()), Err)
    }

    /// Seconds from frame in to packet out, for the newest packet.
    pub fn latency(&self) -> f32 {
        self.core.state.lock().unwrap().latency
    }

    /// Packets produced so far. Zero means the encoder is still warming up.
    pub fn produced(&self) -> u64 {
        self.core.state.lock().unwrap().produced
    }

    /// The video as our own file writer needs it described. `None` until the
    /// first keyframe has come out, because the header is only known then.
    pub fn format(&self) -> Option<crate::fmp4::VideoFormat> {
        let header = self.core.state.lock().unwrap().header.clone()?;
        Some(crate::fmp4::VideoFormat { codec: self.codec, size: self.size, header })
    }

    /// The same for Windows' file writer.
    pub fn stream_type(&self) -> Option<IMFMediaType> {
        let header = self.core.state.lock().unwrap().header.clone()?;
        unsafe {
            let kind = video_type(self.codec.format(), self.size, self.fps).ok()?;
            kind.SetUINT32(&MF_MT_AVG_BITRATE, self.bitrate).ok()?;
            if !header.is_empty() {
                kind.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &header).ok()?;
            }
            Some(kind)
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.core.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.core.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            // Shutting down ends the listening thread's wait.
            if let Ok(shutdown) = self.core.transform.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        RUNNING.fetch_sub(1, Relaxed);
    }
}

impl Core {
    /// Gives the encoder as many waiting frames as it has asked for.
    fn feed(&self, state: &mut State) -> Result<()> {
        while state.wanted > 0 {
            let Some((sample, pts)) = state.waiting.pop_front() else { break };
            unsafe { self.transform.ProcessInput(0, &sample, 0)? };
            state.wanted -= 1;
            state.sent.push_back((pts, Instant::now()));
        }
        Ok(())
    }

    /// Takes one finished packet out of the encoder.
    fn output(&self, state: &mut State) -> Result<Option<Packet>> {
        unsafe {
            let mut own = None;
            if !self.provides_samples {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(self.output_size.max(1 << 20))?)?;
                own = Some(sample);
            }
            let mut buffer = MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(own), dwStatus: 0, pEvents: ManuallyDrop::new(None) };
            let mut status = 0;
            let result = self.transform.ProcessOutput(0, std::slice::from_mut(&mut buffer), &mut status);
            let sample = ManuallyDrop::take(&mut buffer.pSample);
            ManuallyDrop::drop(&mut buffer.pEvents);
            match result {
                Ok(()) => {}
                // The encoder settled on its real output format: accept it and go on.
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.transform.SetOutputType(0, &self.transform.GetOutputAvailableType(0, 0)?, 0)?;
                    return Ok(None);
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) => return Err(e),
            }
            let Some(sample) = sample else { return Ok(None) };
            let pts = sample.GetSampleTime()?;
            let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let data = bytes(&sample)?;
            while let Some(&(sent_pts, at)) = state.sent.front() {
                if sent_pts > pts {
                    break;
                }
                state.latency = at.elapsed().as_secs_f32();
                state.sent.pop_front();
            }
            if state.header.is_none() && key {
                state.header = Some(self.find_header(&data));
            }
            let duration = sample.GetSampleDuration().unwrap_or(crate::replay::SECOND / self.fps as i64);
            state.produced += 1;
            Ok(Some(Packet { track: Track::Video, pts, duration, key, data: data.into() }))
        }
    }

    /// The parameter sets, from the encoder if it says, else cut out of a keyframe.
    fn find_header(&self, keyframe: &[u8]) -> Vec<u8> {
        // For AV1 the keyframe itself is the one place every encoder puts it.
        if self.codec == Codec::Av1 {
            return parameter_sets(keyframe, self.codec);
        }
        unsafe {
            if let Ok(kind) = self.transform.GetOutputCurrentType(0) {
                if let Ok(size) = kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                    let mut blob = vec![0u8; size as usize];
                    if size > 0 && kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None).is_ok() {
                        return blob;
                    }
                }
            }
        }
        parameter_sets(keyframe, self.codec)
    }
}

/// The encoder's own thread. It answers the encoder at once: "I want a frame"
/// gets the waiting frame, "I have a packet" gets the packet taken. Asking only
/// once per frame instead, from the capture loop, caps the frame rate well
/// under what the hardware can do.
fn listen(core: Arc<Core>, events: Events, packets: Sender<Packet>) {
    crate::desktop::ahead_of_others();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    loop {
        // Waits until the encoder has something to say. Shutting it down ends the wait.
        let Ok(event) = (unsafe { events.0.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) }) else { return };
        let kind = unsafe { event.GetType() }.unwrap_or(0);
        let mut state = core.state.lock().unwrap();
        let step = if kind == METransformNeedInput.0 as u32 {
            state.wanted += 1;
            core.feed(&mut state)
        } else if kind == METransformHaveOutput.0 as u32 {
            core.output(&mut state).map(|packet| drop(packet.map(|packet| packets.send(packet))))
        } else {
            Ok(())
        };
        if let Err(why) = step {
            state.failed = Some(why);
            return;
        }
    }
}
/// The pieces (OBUs) of an AV1 picture, each with its type: 1 is the sequence
/// header, 2 the "temporal delimiter" that starts every picture, 6 a frame.
pub fn obus(mut data: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let first = *data.first()?;
        let (kind, extended, sized) = (first >> 3 & 0xF, first >> 2 & 1, first >> 1 & 1);
        let mut at = 1 + extended as usize;
        // Without a size of its own, an OBU runs to the end.
        let mut length = data.len().saturating_sub(at);
        if sized == 1 {
            // The size is written seven bits to a byte, lowest first.
            let (mut value, mut shift) = (0usize, 0);
            loop {
                let byte = *data.get(at)?;
                at += 1;
                value |= ((byte & 0x7F) as usize) << shift;
                shift += 7;
                if byte & 0x80 == 0 || shift > 28 {
                    break;
                }
            }
            length = value;
        }
        let (whole, rest) = data.split_at((at + length).min(data.len()));
        data = rest;
        Some((kind, whole))
    })
}
/// The parameter sets of an Annex B stream, start codes kept: SPS and PPS (types
/// 7 and 8) for H.264; VPS, SPS and PPS (32 to 34) for HEVC.
///
/// AV1 has no start codes: its one parameter set is the "sequence header", an
/// OBU of type 1, returned whole.
pub fn parameter_sets(stream: &[u8], codec: Codec) -> Vec<u8> {
    if codec == Codec::Av1 {
        return obus(stream).find(|(kind, _)| *kind == 1).map_or(Vec::new(), |(_, header)| header.to_vec());
    }
    let wanted = |first: u8| match codec {
        Codec::H264 => matches!(first & 0x1F, 7 | 8),
        Codec::Hevc => matches!(first >> 1 & 0x3F, 32..=34),
        Codec::Av1 => false,
    };
    let starts: Vec<usize> = stream.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| i).collect();
    let mut found = Vec::new();
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map_or(stream.len(), |&next| if stream[next - 1] == 0 { next - 1 } else { next });
        if stream.get(start + 3).is_some_and(|first| wanted(*first)) {
            found.extend_from_slice(&[0, 0, 0, 1]);
            found.extend_from_slice(&stream[start + 3..end]);
        }
    }
    found
}

/// A progressive, square-pixel, BT.709 video format.
pub fn video_type(subtype: GUID, size: (u32, u32), fps: u32) -> Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, (size.0 as u64) << 32 | size.1 as u64)?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, (fps as u64) << 32 | 1)?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(kind)
    }
}

/// The contents of a sample as one block of bytes.
pub fn bytes(sample: &IMFSample) -> Result<Vec<u8>> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        let copy = std::slice::from_raw_parts(data, length as usize).to_vec();
        buffer.Unlock()?;
        Ok(copy)
    }
}

fn number(value: u32) -> VARIANT {
    let mut variant = VARIANT::default();
    unsafe {
        (*variant.Anonymous.Anonymous).vt = VT_UI4;
        (*variant.Anonymous.Anonymous).Anonymous.ulVal = value;
    }
    variant
}

fn flag(value: bool) -> VARIANT {
    let mut variant = VARIANT::default();
    unsafe {
        (*variant.Anonymous.Anonymous).vt = VT_BOOL;
        (*variant.Anonymous.Anonymous).Anonymous.boolVal = windows::Win32::Foundation::VARIANT_BOOL(if value { -1 } else { 0 });
    }
    variant
}

#[cfg(test)]
mod tests {
    #[test]
    fn parameter_sets_are_cut_out_of_a_keyframe() {
        // AUD (9), SPS (7), PPS (8), IDR slice (5), with both start code lengths.
        let stream = [0, 0, 0, 1, 9, 0xF0, 0, 0, 0, 1, 0x67, 1, 2, 3, 0, 0, 1, 0x68, 4, 5, 0, 0, 0, 1, 0x65, 9, 9, 9];
        assert_eq!(super::parameter_sets(&stream, super::Codec::H264), [0, 0, 0, 1, 0x67, 1, 2, 3, 0, 0, 0, 1, 0x68, 4, 5]);
        // HEVC: VPS (32), SPS (33), PPS (34), then an IDR slice (19). The type is in bits 1 to 6.
        let stream = [0, 0, 0, 1, 32 << 1, 1, 0, 0, 0, 1, 33 << 1, 2, 0, 0, 1, 34 << 1, 3, 0, 0, 1, 19 << 1, 9];
        assert_eq!(super::parameter_sets(&stream, super::Codec::Hevc), [0, 0, 0, 1, 64, 1, 0, 0, 0, 1, 66, 2, 0, 0, 0, 1, 68, 3]);
    }
}
