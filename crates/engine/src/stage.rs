//! The stage: a window of Glassview's own that shows what is being captured, for
//! Discord's screen share (or any program that shares one window) to pick up.
//!
//! Windows only hands out the picture of a window that has been drawn, so the
//! stage is a real window on a display. It may sit behind other windows or on
//! another display: window capture takes its picture whatever covers it. A
//! minimised window gives nothing, so the stage has no minimise button, and no
//! close button either: the setting turns it off.
//!
//! The window outlives the pipeline, so a share that has picked it goes on when
//! capture starts again. Each pipeline draws into it through a swap chain of its
//! own, on the GPU the capture runs on: the picture never leaves the GPU.
use crate::convert::Converter;
use std::thread::JoinHandle;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::CreateSolidBrush,
        },
        UI::WindowsAndMessaging::*,
    },
    core::{Interface, Result, w},
};

/// The window's title, which is what Discord lists it by.
pub const TITLE: &str = "Glassview Output";
/// The size of the picture area when the window first opens.
const FIRST: (i32, i32) = (1280, 720);
/// Asks the window's own thread to close it.
const CLOSE: u32 = WM_APP + 1;

/// The stage window and the thread that answers Windows for it.
pub struct StageWindow {
    pub handle: isize,
    thread: Option<JoinHandle<()>>,
}

impl StageWindow {
    pub fn open() -> Option<Self> {
        unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            unsafe {
                match message {
                    CLOSE => {
                        let _ = DestroyWindow(window);
                        LRESULT(0)
                    }
                    // Not the user's to close: the setting is.
                    WM_CLOSE => LRESULT(0),
                    WM_DESTROY => {
                        PostQuitMessage(0);
                        LRESULT(0)
                    }
                    WM_GETMINMAXINFO => {
                        let info = &mut *(lparam.0 as *mut MINMAXINFO);
                        info.ptMinTrackSize = POINT { x: 320, y: 200 };
                        LRESULT(0)
                    }
                    _ => DefWindowProcW(window, message, wparam, lparam),
                }
            }
        }
        let (tell, told) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("glassview-stage".into())
            .spawn(move || unsafe {
                let class = WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: w!("GlassviewStage"), hbrBackground: CreateSolidBrush(COLORREF(0)), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
                RegisterClassW(&class);
                // A caption and a frame to size it by; no system menu, so no
                // minimise and no close button.
                let style = WS_OVERLAPPED | WS_CAPTION | WS_THICKFRAME;
                let mut frame = RECT { left: 0, top: 0, right: FIRST.0, bottom: FIRST.1 };
                let _ = AdjustWindowRect(&mut frame, style, false);
                let title: Vec<u16> = TITLE.encode_utf16().chain([0]).collect();
                let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("GlassviewStage"), windows::core::PCWSTR(title.as_ptr()), style, CW_USEDEFAULT, CW_USEDEFAULT, frame.right - frame.left, frame.bottom - frame.top, None, None, None, None);
                let Ok(window) = window else {
                    let _ = tell.send(None);
                    return;
                };
                // Shown without taking the focus from whatever the user is doing.
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                let _ = tell.send(Some(window.0 as isize));
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&message);
                }
            })
            .ok()?;
        match told.recv() {
            Ok(Some(handle)) => Some(Self { handle, thread: Some(thread) }),
            _ => {
                let _ = thread.join();
                None
            }
        }
    }
}

impl Drop for StageWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.handle as _)), CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Size of a window's picture area.
fn client_size(handle: isize) -> (u32, u32) {
    let mut rect = RECT::default();
    let _ = unsafe { GetClientRect(HWND(handle as _), &mut rect) };
    ((rect.right - rect.left).max(0) as u32, (rect.bottom - rect.top).max(0) as u32)
}

/// Where a picture of size `from` goes in `to`: as large as fits, in the middle,
/// with black bars on the sides that are left over.
fn fit(from: (u32, u32), to: (u32, u32)) -> RECT {
    let scale = (to.0 as f64 / from.0.max(1) as f64).min(to.1 as f64 / from.1.max(1) as f64);
    let (width, height) = ((from.0 as f64 * scale).round() as i32, (from.1 as f64 * scale).round() as i32);
    let (left, top) = ((to.0 as i32 - width) / 2, (to.1 as i32 - height) / 2);
    RECT { left, top, right: left + width, bottom: top + height }
}

/// One pipeline's drawing into the stage window.
pub struct Stage {
    pub handle: isize,
    swap: IDXGISwapChain1,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    source: ID3D11Texture2D,
    from: (u32, u32),
    part: Option<[u32; 4]>,
    fps: u32,
    size: (u32, u32),
    /// Rebuilt with the size: the converter and the view of the back buffer.
    drawing: Option<(Converter, ID3D11VideoProcessorOutputView)>,
}

impl Stage {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, source: &ID3D11Texture2D, from: (u32, u32), part: Option<[u32; 4]>, fps: u32, handle: isize) -> Result<Self> {
        let size = client_size(handle);
        let size = (size.0.max(2), size.1.max(2));
        let swap = unsafe {
            let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(device, HWND(handle as _), &desc, None, None)?;
            let _ = factory.MakeWindowAssociation(HWND(handle as _), DXGI_MWA_NO_ALT_ENTER);
            swap
        };
        Ok(Self { handle, swap, device: device.clone(), context: context.clone(), source: source.clone(), from, part, fps, size, drawing: None })
    }

    /// Draws the newest captured picture into the window. Never waits: if the
    /// window still has a picture to show, this one is left out.
    pub fn show(&mut self) -> Result<()> {
        let size = client_size(self.handle);
        if size.0 < 2 || size.1 < 2 {
            return Ok(());
        }
        if size != self.size {
            // Every view of the old buffers has to go before they can change size.
            self.drawing = None;
            unsafe { self.swap.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))? };
            self.size = size;
        }
        if self.drawing.is_none() {
            let converter = Converter::new(&self.device, &self.context, &self.source, self.from, self.part, self.size, self.fps, false)?;
            let picture = self.part.map_or(self.from, |[.., width, height]| (width, height));
            converter.place(fit(picture, self.size));
            let buffer: ID3D11Texture2D = unsafe { self.swap.GetBuffer(0)? };
            let view = converter.target(&buffer)?;
            self.drawing = Some((converter, view));
        }
        let (converter, view) = self.drawing.as_ref().unwrap();
        converter.convert(view)?;
        let presented = unsafe { self.swap.Present(0, DXGI_PRESENT_DO_NOT_WAIT) };
        if presented == DXGI_ERROR_WAS_STILL_DRAWING {
            return Ok(());
        }
        presented.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_picture_gets_bars_above_and_below() {
        let rect = fit((1920, 1080), (1280, 1024));
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), (0, 152, 1280, 872));
    }

    #[test]
    fn a_four_by_three_picture_gets_bars_at_the_sides() {
        let rect = fit((1440, 1080), (1920, 1080));
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), (240, 0, 1680, 1080));
    }
}
