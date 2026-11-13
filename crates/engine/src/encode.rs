//! H.264 on the GPU, through the hardware encoders Media Foundation exposes
//! (NVIDIA NVENC, AMD VCN, Intel Quick Sync all come as "transforms" from the driver).
use crate::replay::{Packet, Track};
use std::{collections::VecDeque, mem::ManuallyDrop, time::Instant};
use windows::{
    Win32::{
        Graphics::Direct3D11::ID3D11Texture2D,
        Media::MediaFoundation::*,
        System::{
            Com::CoTaskMemFree,
            Variant::{VARIANT, VT_BOOL, VT_UI4},
        },
    },
    core::{Error, GUID, Interface, PWSTR, Result},
};

pub struct Encoder {
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    /// Shown to the user: which encoder is in use.
    pub name: String,
    /// How many frames the encoder has asked for and not yet been given.
    wanted: u32,
    /// A frame that arrived before the encoder asked for one.
    waiting: Option<(IMFSample, i64)>,
    /// Packets produced so far. Zero means the encoder is still warming up.
    pub produced: u64,
    provides_samples: bool,
    output_size: u32,
    /// SPS and PPS: what a player needs before the first frame.
    header: Vec<u8>,
    size: (u32, u32),
    fps: u32,
    bitrate: u32,
    /// When each frame still inside the encoder went in, to time the encode.
    sent: VecDeque<(i64, Instant)>,
    /// Seconds from frame in to packet out, for the newest packet.
    pub latency: f32,
}

impl Encoder {
    /// Finds a hardware encoder that works with the capture device. Each one only
    /// accepts a device on its own GPU, so on a two-GPU laptop the first few can fail.
    pub fn new(manager: &IMFDXGIDeviceManager, size: (u32, u32), fps: u32, bitrate: u32) -> Result<Self> {
        let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
        let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
        let mut last_error = Error::from(MF_E_TOPO_CODEC_NOT_FOUND);
        unsafe {
            let (mut list, mut count) = (std::ptr::null_mut(), 0);
            MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, Some(&input), Some(&output), &mut list, &mut count)?;
            let candidates: Vec<IMFActivate> = (0..count as usize).filter_map(|i| std::ptr::read(list.add(i))).collect();
            CoTaskMemFree(Some(list as _));
            for candidate in candidates {
                match Self::start(&candidate, manager, size, fps, bitrate) {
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

    unsafe fn start(candidate: &IMFActivate, manager: &IMFDXGIDeviceManager, size: (u32, u32), fps: u32, bitrate: u32) -> Result<Self> {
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
            if let Ok(codec) = transform.cast::<ICodecAPI>() {
                let _ = codec.SetValue(&CODECAPI_AVEncCommonRateControlMode, &number(eAVEncCommonRateControlMode_CBR.0 as u32));
                let _ = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &number(bitrate));
                // A keyframe every two seconds: the grain at which a clip can start.
                let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &number(fps * 2));
                // No B-frames, so packets leave in the order they are shown.
                let _ = codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &number(0));
                let _ = codec.SetValue(&CODECAPI_AVLowLatencyMode, &flag(true));
            }

            let output = video_type(MFVideoFormat_H264, size, fps)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            transform.SetOutputType(0, &output, 0)?;
            transform.SetInputType(0, &video_type(MFVideoFormat_NV12, size, fps)?, 0)?;

            let info = transform.GetOutputStreamInfo(0)?;
            let provides = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
            let events = transform.cast()?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                transform,
                events,
                name,
                wanted: 0,
                waiting: None,
                produced: 0,
                provides_samples: info.dwFlags & provides != 0,
                output_size: info.cbSize,
                header: Vec::new(),
                size,
                fps,
                bitrate,
                sent: VecDeque::new(),
                latency: 0.0,
            })
        }
    }

    /// Hands a frame to the encoder. If the encoder is not ready, the frame waits
    /// and goes in at the next `poll` that finds it ready. Only one frame can
    /// wait: returns false when this one pushed an older one out, which is a
    /// dropped frame for the caller to count.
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
        let displaced = self.waiting.replace((sample, pts)).is_some();
        self.feed()?;
        Ok(!displaced)
    }

    fn feed(&mut self) -> Result<()> {
        if self.wanted > 0 {
            if let Some((sample, pts)) = self.waiting.take() {
                unsafe { self.transform.ProcessInput(0, &sample, 0)? };
                self.wanted -= 1;
                self.sent.push_back((pts, Instant::now()));
            }
        }
        Ok(())
    }

    /// Collects what the encoder has finished since the last call. Never waits.
    pub fn poll(&mut self, packets: &mut Vec<Packet>) -> Result<()> {
        loop {
            let event = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => event,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(e),
            };
            let kind = unsafe { event.GetType()? };
            if kind == METransformNeedInput.0 as u32 {
                self.wanted += 1;
                self.feed()?;
            } else if kind == METransformHaveOutput.0 as u32 {
                if let Some(packet) = self.output()? {
                    packets.push(packet);
                }
            }
        }
    }

    fn output(&mut self) -> Result<Option<Packet>> {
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
            while let Some(&(sent_pts, at)) = self.sent.front() {
                if sent_pts > pts {
                    break;
                }
                self.latency = at.elapsed().as_secs_f32();
                self.sent.pop_front();
            }
            if self.header.is_empty() && key {
                self.header = self.find_header(&data);
            }
            let duration = sample.GetSampleDuration().unwrap_or(crate::replay::SECOND / self.fps as i64);
            self.produced += 1;
            Ok(Some(Packet { track: Track::Video, pts, duration, key, data: data.into() }))
        }
    }

    /// SPS and PPS, from the encoder if it says, else cut out of a keyframe.
    fn find_header(&self, keyframe: &[u8]) -> Vec<u8> {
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
        parameter_sets(keyframe)
    }

    /// The format of the packets, for the file writer. `None` until the first
    /// keyframe has come out, because the header is only known then.
    pub fn stream_type(&self) -> Option<IMFMediaType> {
        if self.header.is_empty() {
            return None;
        }
        unsafe {
            let kind = video_type(MFVideoFormat_H264, self.size, self.fps).ok()?;
            kind.SetUINT32(&MF_MT_AVG_BITRATE, self.bitrate).ok()?;
            kind.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &self.header).ok()?;
            Some(kind)
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

/// The SPS (type 7) and PPS (type 8) units of an Annex B stream, start codes kept.
pub fn parameter_sets(stream: &[u8]) -> Vec<u8> {
    let starts: Vec<usize> = stream.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(i, _)| i).collect();
    let mut found = Vec::new();
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map_or(stream.len(), |&next| if stream[next - 1] == 0 { next - 1 } else { next });
        if matches!(stream.get(start + 3).map(|b| b & 0x1F), Some(7 | 8)) {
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
        assert_eq!(super::parameter_sets(&stream), [0, 0, 0, 1, 0x67, 1, 2, 3, 0, 0, 0, 1, 0x68, 4, 5]);
    }
}
