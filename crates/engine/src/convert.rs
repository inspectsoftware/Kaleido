//! Scaling and colour conversion on the GPU, with the Direct3D 11 video processor.
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::*,
            Dxgi::Common::{
                DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020, DXGI_RATIONAL,
            },
        },
    },
    core::{Interface, Result},
};

/// Turns one fixed source texture into pictures of another size and format.
pub struct Converter {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input: ID3D11VideoProcessorInputView,
}

impl Converter {
    /// `to_yuv` is for encoder input: BT.709, limited range. Without it the
    /// output stays RGB, for the preview. `part` is the piece of the source to
    /// take, as left, top, width and height; `None` takes all of it.
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, source: &ID3D11Texture2D, from: (u32, u32), part: Option<[u32; 4]>, to: (u32, u32), fps: u32, to_yuv: bool) -> Result<Self> {
        Self::new_with_hdr(device, context, source, from, part, to, fps, to_yuv, false)
    }

    /// Same as `new`, optionally configuring BT.2020 ST.2084 PQ RGB -> P010 HDR10 conversion.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_hdr(device: &ID3D11Device, context: &ID3D11DeviceContext, source: &ID3D11Texture2D, from: (u32, u32), part: Option<[u32; 4]>, to: (u32, u32), fps: u32, to_yuv: bool, hdr10: bool) -> Result<Self> {
        unsafe {
            let video_device: ID3D11VideoDevice = device.cast()?;
            let video_context: ID3D11VideoContext = context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: from.0,
                InputHeight: from.1,
                OutputFrameRate: rate,
                OutputWidth: to.0,
                OutputHeight: to.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
            // No driver "enhancements": the recording should show what was on screen.
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video_context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            if let Some([left, top, width, height]) = part {
                let piece = RECT { left: left as i32, top: top as i32, right: (left + width) as i32, bottom: (top + height) as i32 };
                video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&piece));
            }
            if hdr10 && to_yuv {
                let vc1: ID3D11VideoContext1 = video_context.cast()?;
                vc1.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
                vc1.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020);
            } else {
                // The colour space is a bit field: bit 2 picks BT.709, bits 4-5 = 1 pick
                // the 16-235 range. All zero is full-range RGB.
                let rgb = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
                let yuv = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 2 | 1 << 4 };
                video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &rgb);
                video_context.VideoProcessorSetOutputColorSpace(&processor, if to_yuv { &yuv } else { &rgb });
            }

            let view = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { FourCC: 0, ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut input = None;
            video_device.CreateVideoProcessorInputView(source, &enumerator, &view, Some(&mut input))?;
            Ok(Self { video_device, video_context, enumerator, processor, input: input.unwrap() })
        }
    }

    /// A texture has to be wrapped in a view before the converter can draw into it.
    pub fn target(&self, texture: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView> {
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
        let mut view = None;
        unsafe { self.video_device.CreateVideoProcessorOutputView(texture, &self.enumerator, &desc, Some(&mut view))? };
        Ok(view.unwrap())
    }

    /// Draw the picture into `rect` of the output only, the rest black.
    pub fn place(&self, rect: RECT) {
        let black = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } } };
        unsafe {
            self.video_context.VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&rect));
            self.video_context.VideoProcessorSetOutputBackgroundColor(&self.processor, false, &black);
        }
    }

    /// Draw only inside `area` of the output: the picture into `rect`, the rest
    /// of `area` black, and everything outside `area` left as it is. That is
    /// how two converters share one output, each in its own half.
    pub fn place_in(&self, area: RECT, rect: RECT) {
        self.place(rect);
        unsafe { self.video_context.VideoProcessorSetOutputTargetRect(&self.processor, true, Some(&area)) };
    }

    pub fn convert(&self, target: &ID3D11VideoProcessorOutputView) -> Result<()> {
        // The stream struct borrows the input view: a copy of the pointer that is
        // never released, so the reference count stays right.
        let stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: unsafe { std::mem::transmute_copy(&self.input) }, ..Default::default() };
        let stream = ManuallyDrop::new(stream);
        unsafe { self.video_context.VideoProcessorBlt(&self.processor, target, 0, std::slice::from_ref(&*stream)) }
    }
}
