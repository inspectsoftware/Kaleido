//! What a saved file holds: its length, picture size, frame rate, codec and audio
//! tracks. For the library, which lists files it did not write itself.
use std::{path::Path, time::Duration};
use windows::{
    Win32::{
        Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory, WICDecodeMetadataCacheOnDemand},
        Foundation::GENERIC_READ,
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    },
    core::HSTRING,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    /// Zero for a picture, and for a recording that was cut off by a crash.
    pub length: Duration,
    pub size: (u32, u32),
    /// Zero for a picture.
    pub fps: f32,
    /// "H.264", "HEVC", "AV1", "PNG", "JPEG", or empty when unknown.
    pub codec: String,
    pub audio_tracks: u32,
}

/// Reads what `file` holds. `None` if it is not a video or picture Windows can open.
pub fn probe(file: &Path) -> Option<Info> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        match file.extension()?.to_str()?.to_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "gif" => picture(file),
            _ => video(file),
        }
    }
}

unsafe fn picture(file: &Path) -> Option<Info> {
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(file.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let (mut width, mut height) = (0, 0);
        decoder.GetFrame(0).ok()?.GetSize(&mut width, &mut height).ok()?;
        let codec = match file.extension()?.to_str()?.to_lowercase().as_str() {
            "png" => "PNG",
            "gif" => "GIF",
            _ => "JPEG",
        };
        Some(Info { size: (width, height), codec: codec.to_owned(), ..Default::default() })
    }
}

/// The size a video is shown at. An encoder may pad the picture (HEVC, to a
/// multiple of 16); the part meant to be shown is the true size.
pub(crate) unsafe fn shown_size(kind: &IMFMediaType) -> (u32, u32) {
    unsafe {
        for part in [&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE] {
            let mut shown = MFVideoArea::default();
            let bytes = std::slice::from_raw_parts_mut(&mut shown as *mut _ as *mut u8, size_of::<MFVideoArea>());
            if kind.GetBlob(part, bytes, None).is_ok() && shown.Area.cx > 0 && shown.Area.cy > 0 {
                return (shown.Area.cx as u32, shown.Area.cy as u32);
            }
        }
        let size = kind.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
        ((size >> 32) as u32, size as u32)
    }
}

unsafe fn video(file: &Path) -> Option<Info> {
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL).ok()?;
        let read = (|| {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), None).ok()?;
            let mut info = Info::default();
            // The length is kept in 100 ns units.
            if let Ok(length) = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION) {
                info.length = Duration::from_nanos(length.Anonymous.Anonymous.Anonymous.uhVal * 100);
            }
            for stream in 0.. {
                let Ok(kind) = reader.GetNativeMediaType(stream, 0) else { break };
                let major = kind.GetGUID(&MF_MT_MAJOR_TYPE).ok()?;
                if major == MFMediaType_Audio {
                    info.audio_tracks += 1;
                } else if major == MFMediaType_Video {
                    let rate = kind.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
                    info.size = shown_size(&kind);
                    info.fps = (rate >> 32) as f32 / (rate as u32).max(1) as f32;
                    let format = kind.GetGUID(&MF_MT_SUBTYPE).ok()?;
                    info.codec = if format == MFVideoFormat_HEVC { "HEVC" } else if format == MFVideoFormat_H264 { "H.264" } else if format == MFVideoFormat_AV1 { "AV1" } else { "" }.to_owned();
                }
            }
            Some(info)
        })();
        let _ = MFShutdown();
        read
    }
}
