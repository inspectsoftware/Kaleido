//! Writes already-encoded packets into an MP4 file. Nothing is encoded here.
use crate::replay::{Packet, Track};
use std::path::Path;
use windows::{
    Win32::Media::MediaFoundation::*,
    core::{HSTRING, Result},
};

pub struct Mux {
    writer: IMFSinkWriter,
    video: u32,
    audio: Option<u32>,
    /// The time of the first packet: the file starts at zero.
    start: Option<i64>,
}

// The sink writer is free-threaded; a finished clip is written on its own thread.
unsafe impl Send for Mux {}

impl Mux {
    /// `fragmented` writes the file in self-contained pieces, so a crash or power
    /// cut leaves everything up to the last piece playable. Use it for recordings.
    pub fn create(path: &Path, video: &IMFMediaType, audio: Option<&IMFMediaType>, fragmented: bool) -> Result<Self> {
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 2)?;
            let attributes = attributes.unwrap();
            // Never make the capture loop wait for the disk.
            attributes.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            if fragmented {
                attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_FMPEG4)?;
            }
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &attributes)?;
            // Input type equal to stream type means "copy the packets as they are".
            let video_stream = writer.AddStream(video)?;
            writer.SetInputMediaType(video_stream, video, None)?;
            let mut audio_stream = None;
            if let Some(audio) = audio {
                let stream = writer.AddStream(audio)?;
                writer.SetInputMediaType(stream, audio, None)?;
                audio_stream = Some(stream);
            }
            writer.BeginWriting()?;
            Ok(Self { writer, video: video_stream, audio: audio_stream, start: None })
        }
    }

    /// Packets before the first video keyframe are skipped: a file cannot start
    /// with anything else.
    pub fn write(&mut self, packet: &Packet) -> Result<()> {
        let stream = match packet.track {
            Track::Video => self.video,
            Track::Audio => match self.audio {
                Some(stream) => stream,
                None => return Ok(()),
            },
        };
        if self.start.is_none() && packet.track == Track::Video && packet.key {
            self.start = Some(packet.pts);
        }
        let Some(start) = self.start.filter(|start| packet.pts >= *start) else { return Ok(()) };
        unsafe {
            let buffer = MFCreateMemoryBuffer(packet.data.len() as u32)?;
            let mut target = std::ptr::null_mut();
            buffer.Lock(&mut target, None, None)?;
            std::ptr::copy_nonoverlapping(packet.data.as_ptr(), target, packet.data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(packet.data.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(packet.pts - start)?;
            sample.SetSampleDuration(packet.duration)?;
            if packet.key {
                sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            self.writer.WriteSample(stream, &sample)
        }
    }

    /// Completes the file. Until this returns, the file may not play.
    pub fn finish(self) -> Result<()> {
        unsafe { self.writer.Finalize() }
    }
}
