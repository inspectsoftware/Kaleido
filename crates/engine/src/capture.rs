//! Capture of a display (Desktop Duplication) or of one window (Windows Graphics
//! Capture). Frames stay on the GPU: `Capture::frame` is a texture holding the
//! newest image with the cursor drawn on it.
use std::{
    sync::{Arc, Mutex, atomic::{AtomicU8, Ordering::Relaxed}},
    time::{Duration, Instant},
};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{COLORREF, CloseHandle, E_ACCESSDENIED, E_HANDLE, HANDLE, HMODULE, HWND, POINT, RECT},
        UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
        System::{
            Threading::{CreateEventW, SetEvent, WaitForSingleObject},
            WinRT::{
                Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
                Graphics::Capture::IGraphicsCaptureItemInterop,
            },
        },
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1},
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::{CreatePen, DEVMODEW, DeleteObject, ENUM_CURRENT_SETTINGS, Ellipse, EnumDisplaySettingsW, GetStockObject, HMONITOR, NULL_BRUSH, PS_SOLID, SelectObject},
        },
        UI::WindowsAndMessaging::{CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, GetWindowRect, HCURSOR, HICON, ICONINFO, IsWindow},
    },
    core::{Error, Interface, PCWSTR, Result},
};

/// A display that can be captured.
pub struct Display {
    adapter: IDXGIAdapter1,
    output: IDXGIOutput1,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
    /// True when Windows has HDR enabled on this display.
    pub hdr: bool,
    /// Where it is on the desktop, in pixels: left, top, right, bottom.
    pub area: [i32; 4],
}

impl Display {
    /// A new device on the graphics card that drives this display.
    pub(crate) fn device(&self) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
        unsafe { device_on(&self.adapter) }
    }
}

/// Every display attached to the desktop, the primary one first.
pub fn displays() -> Result<Vec<Display>> {
    let mut found = Vec::new();
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for adapter in (0..).map_while(|i| factory.EnumAdapters1(i).ok()) {
            for output in (0..).map_while(|i| adapter.EnumOutputs(i).ok()) {
                let desc = output.GetDesc()?;
                if !desc.AttachedToDesktop.as_bool() {
                    continue;
                }
                let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
                let _ = EnumDisplaySettingsW(PCWSTR(desc.DeviceName.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode);
                let area = desc.DesktopCoordinates;
                let output1: IDXGIOutput1 = output.cast()?;
                let (hdr, _) = crate::hdr::output_hdr_info(&output1);
                found.push((area.left != 0 || area.top != 0, Display {
                    adapter: adapter.clone(),
                    output: output1,
                    name: String::new(),
                    // The mode's own size: the desktop rectangle is scaled for
                    // programs that are not DPI aware.
                    width: if mode.dmPelsWidth > 0 { mode.dmPelsWidth } else { (area.right - area.left) as u32 },
                    height: if mode.dmPelsHeight > 0 { mode.dmPelsHeight } else { (area.bottom - area.top) as u32 },
                    refresh: mode.dmDisplayFrequency,
                    hdr,
                    area: [area.left, area.top, area.right, area.bottom],
                }));
            }
        }
    }
    // The primary display is the one whose desktop rectangle starts at 0,0.
    found.sort_by_key(|(secondary, _)| *secondary);
    Ok(found
        .into_iter()
        .enumerate()
        .map(|(i, (_, mut d))| {
            d.name = if d.hdr { format!("Display {} · {}×{} · HDR", i + 1, d.width, d.height) } else { format!("Display {} · {}×{}", i + 1, d.width, d.height) };
            d
        })
        .collect())
}

/// For tests: pretend the left mouse button is held, so the ring round a click can
/// be looked for without touching the user's mouse.
pub(crate) static PRETEND_CLICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[doc(hidden)]
pub fn pretend_click(held: bool) {
    PRETEND_CLICK.store(held, Relaxed);
}

/// For tests: 1 makes each capture lose its desktop once, the way Windows takes
/// it away when a game goes fullscreen; 2 makes it fail as a change of display
/// size does. Neither can be asked of Windows without disturbing the display.
static LOSE: AtomicU8 = AtomicU8::new(0);

#[doc(hidden)]
pub fn lose_desktop(for_good: bool) {
    LOSE.store(if for_good { 2 } else { 1 }, Relaxed);
}

struct EventHandle(HANDLE);
unsafe impl Send for EventHandle {}
unsafe impl Sync for EventHandle {}

impl Drop for EventHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct WindowFeed {
    handle: Option<HWND>,
    monitor: Option<HMONITOR>,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    arrived: Option<(Arc<EventHandle>, i64)>,
    cursor: bool,
    resized: Option<((i32, i32), Instant)>,
    border: bool,
}

impl Drop for WindowFeed {
    fn drop(&mut self) {
        if let Some((_, token)) = self.arrived.take() {
            let _ = self.pool.RemoveFrameArrived(token);
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// A Direct3D device on one graphics card, set up for video work from several threads.
unsafe fn device_on(adapter: &IDXGIAdapter1) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    unsafe {
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (device, context) = (device.unwrap(), context.unwrap());
        // Media Foundation's encoder uses the device from its own threads.
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        Ok((device, context))
    }
}

pub struct Capture {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// The display, kept to ask for its picture again. `None` when a window or camera is captured.
    output: Option<IDXGIOutput1>,
    /// The window captured instead of a display.
    window: Option<WindowFeed>,
    /// The camera or capture card captured instead of a display, plus last uploaded serial.
    camera: Option<(crate::camera::CameraFeed, u64)>,
    /// `None` while Windows has taken the desktop away.
    duplication: Option<IDXGIOutputDuplication>,
    /// Since when the desktop is gone, and when to ask for it next.
    lost: Option<(Instant, Instant)>,
    /// How many times the desktop was taken away and got back.
    pub recovered: u32,
    pub width: u32,
    pub height: u32,
    /// Where the display's top left corner is on the desktop.
    pub origin: POINT,
    /// The newest desktop image, untouched.
    clean: ID3D11Texture2D,
    /// `clean` plus the cursor: what gets encoded (SDR), previewed and saved.
    pub frame: ID3D11Texture2D,
    /// Upright 10-bit BT.2020 PQ RGB texture populated on HDR displays when HDR10 encoding is requested.
    pub hdr_frame: Option<ID3D11Texture2D>,
    rotation: DXGI_MODE_ROTATION,
    is_hdr: bool,
    sdr_white_nits: f32,
    backdrop: crate::WindowBackdrop,
    surface_pass: Option<crate::hdr::SurfacePass>,
    clean_synced: bool,
    frame_dirty: bool,
    last_cursor: Option<(bool, isize, i32, i32, Option<bool>)>,
    cursor: (HCURSOR, POINT),
    /// The newest mouse click: when, and whether it was the right button.
    clicked: Option<(Instant, bool)>,
    /// Draws the pointer and click rings on the GPU, onto `frame` through
    /// `target`. `None` where that could not be set up: GDI draws them then.
    pointer: Option<crate::pointer::Pointer>,
    target: Option<ID3D11RenderTargetView>,
    /// A desktop image has arrived.
    seen: bool,
    /// Whether Windows blacked out protected video (DRM) in the newest desktop
    /// image, and when it last said so. Displays only: Windows Graphics Capture
    /// does not say.
    masked: (bool, Option<Instant>),
    /// Which program is showing that video, looked up once it starts.
    masker: crate::desktop::Masker,
}

impl Capture {
    pub fn open(display: &Display) -> Result<Self> {
        // The device must live on the adapter that drives this display, or
        // Desktop Duplication refuses it. On a laptop that is often the
        // integrated GPU, not the fast one.
        let (device, context) = unsafe { device_on(&display.adapter)? };
        Self::display_on(&display.output, device, context)
    }

    /// Captures again what this captures, on the same device, so that an
    /// encoder fed from it can go on: after the display or the window has
    /// changed its size. The old capture is let go first, as Windows wants
    /// one duplication of a display at a time.
    pub fn reopen(&mut self) -> Result<()> {
        let (device, context, backdrop) = (self.device.clone(), self.context.clone(), self.backdrop);
        let feed = self.window.take().map(|feed| (feed.handle, feed.monitor));
        let cam = self.camera.take().map(|(feed, _)| feed.index);
        self.duplication = None;
        *self = match (feed, cam, self.output.clone()) {
            (Some((Some(handle), _)), _, _) => Self::window_with(handle.0 as isize, device, context)?,
            (Some((None, Some(monitor))), _, _) => Self::graphics_on(None, Some(monitor), device, context)?,
            (None, Some(index), _) => Self::camera_with(index, device, context)?.0,
            (None, None, Some(output)) => Self::display_on(&output, device, context)?,
            _ => return Err(E_HANDLE.into()),
        };
        self.backdrop = backdrop;
        Ok(())
    }

    fn display_on(output: &IDXGIOutput1, device: ID3D11Device, context: ID3D11DeviceContext) -> Result<Self> {
        unsafe {
            let (is_hdr, sdr_white_nits) = crate::hdr::output_hdr_info(output);
            let duplication = duplicate(output, &device, is_hdr)?;
            let desc = duplication.GetDesc();
            let rotation = desc.Rotation;
            let (width, height) = crate::hdr::rotated_size(desc.ModeDesc.Width, desc.ModeDesc.Height, rotation);
            let area = output.GetDesc()?.DesktopCoordinates;
            let clean = texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, 0)?;
            let pointer = crate::pointer::Pointer::new(&device).ok();
            // GDI-compatible disables GPU texture compression (DCC), so only request it for the GDI cursor fallback.
            let frame_misc = if pointer.is_some() { 0 } else { D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32 };
            let frame = texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, frame_misc)?;
            let mut target = None;
            let _ = device.CreateRenderTargetView(&frame, None, Some(&mut target));
            let mut capture = Self { pointer, target, device, context, output: Some(output.clone()), window: None, camera: None, duplication: Some(duplication), lost: None, recovered: 0, width, height, origin: POINT { x: area.left, y: area.top }, clean, frame, hdr_frame: None, rotation, is_hdr, sdr_white_nits, backdrop: crate::WindowBackdrop::Preserve, surface_pass: None, clean_synced: true, frame_dirty: false, last_cursor: None, cursor: (HCURSOR::default(), POINT::default()), clicked: None, seen: false, masked: (false, None), masker: Default::default() };
            // A new duplication hands out one empty frame, then the desktop.
            // Wait for the desktop, or the first pictures made would be black.
            let patience = std::time::Instant::now() + Duration::from_secs(1);
            while !capture.seen && std::time::Instant::now() < patience {
                capture.poll(Duration::from_millis(100))?;
            }
            Ok(capture)
        }
    }

    /// Captures one window: what it shows, wherever it is and whatever covers it.
    /// `display` lends its graphics card. On Windows 10, Windows draws a yellow
    /// border round a window that is being captured; only Windows 11 lets a
    /// program turn that off.
    pub fn open_window(handle: isize, display: &Display) -> Result<Self> {
        if !unsafe { IsWindow(Some(HWND(handle as _))) }.as_bool() {
            return Err(E_HANDLE.into());
        }
        let (device, context) = unsafe { device_on(&display.adapter)? };
        Self::window_with(handle, device, context)
    }

    /// Captures one window on a device of the caller's, so that two captures
    /// can share it (the output window's side by side pictures).
    pub(crate) fn window_with(handle: isize, device: ID3D11Device, context: ID3D11DeviceContext) -> Result<Self> {
        let window = HWND(handle as _);
        if !unsafe { IsWindow(Some(window)) }.as_bool() {
            return Err(E_HANDLE.into());
        }
        Self::graphics_on(Some(window), None, device, context)
    }

    /// Captures a display on a device of the caller's: with Desktop
    /// Duplication where Windows allows it, else with Windows Graphics Capture.
    /// Duplication takes only a device on the graphics card that drives the
    /// display, and only one duplication of a display per process: the one the
    /// main source may already have. Graphics Capture takes any device, and
    /// draws a yellow border round the display on Windows 10.
    pub(crate) fn display_with(display: &Display, device: ID3D11Device, context: ID3D11DeviceContext) -> Result<Self> {
        match Self::display_on(&display.output, device.clone(), context.clone()) {
            Ok(capture) => Ok(capture),
            Err(_) => {
                let monitor = unsafe { display.output.GetDesc()?.Monitor };
                Self::graphics_on(None, Some(monitor), device, context)
            }
        }
    }

    /// Windows Graphics Capture of a window or of a display.
    fn graphics_on(handle: Option<HWND>, monitor: Option<HMONITOR>, device: ID3D11Device, context: ID3D11DeviceContext) -> Result<Self> {
        unsafe {
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = match (handle, monitor) {
                (Some(window), _) => interop.CreateForWindow(window)?,
                (None, Some(monitor)) => interop.CreateForMonitor(monitor)?,
                (None, None) => return Err(E_HANDLE.into()),
            };
            let size = item.Size()?;
            let (width, height) = (size.Width.max(2) as u32, size.Height.max(2) as u32);
            let shared: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&shared, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
            let arrived = CreateEventW(None, false, false, None).ok().and_then(|raw| {
                let event = Arc::new(EventHandle(raw));
                let signal = event.clone();
                let handler = TypedEventHandler::new(move |_: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
                    let _ = SetEvent(signal.0);
                    Ok(())
                });
                pool.FrameArrived(&handler).ok().map(|token| (event, token))
            });
            let session = pool.CreateCaptureSession(&item)?;
            let border = session.SetIsBorderRequired(false).is_err();
            session.StartCapture()?;
            let mut area = RECT::default();
            if let Some(window) = handle {
                let _ = GetWindowRect(window, &mut area);
            }
            let clean = texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, 0)?;
            let frame = texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, 0)?;
            let feed = WindowFeed { handle, monitor, pool, session, arrived, cursor: true, resized: None, border };
            let mut capture = Self { pointer: None, target: None, device, context, output: None, window: Some(feed), camera: None, duplication: None, lost: None, recovered: 0, width, height, origin: POINT { x: area.left, y: area.top }, clean, frame, hdr_frame: None, rotation: DXGI_MODE_ROTATION_IDENTITY, is_hdr: false, sdr_white_nits: 80.0, backdrop: crate::WindowBackdrop::Preserve, surface_pass: None, clean_synced: true, frame_dirty: false, last_cursor: None, cursor: (HCURSOR::default(), POINT::default()), clicked: None, seen: false, masked: (false, None), masker: Default::default() };
            let patience = Instant::now() + Duration::from_secs(1);
            while !capture.seen && Instant::now() < patience {
                capture.poll(Duration::from_millis(100))?;
            }
            Ok(capture)
        }
    }

    /// Captures a webcam or UVC capture card on `display`'s graphics card.
    pub fn open_camera(index: usize, display: &Display) -> Result<(Self, String)> {
        let (device, context) = unsafe { device_on(&display.adapter)? };
        Self::camera_with(index, device, context)
    }

    fn camera_with(index: usize, device: ID3D11Device, context: ID3D11DeviceContext) -> Result<(Self, String)> {
        let feed = crate::camera::CameraFeed::open(index)?;
        let (width, height, name) = (feed.width, feed.height, feed.name.clone());
        let clean = texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, 0)?;
        let frame = texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, 0)?;
        let mut capture = Self { pointer: None, target: None, device, context, output: None, window: None, camera: Some((feed, 0)), duplication: None, lost: None, recovered: 0, width, height, origin: POINT::default(), clean, frame, hdr_frame: None, rotation: DXGI_MODE_ROTATION_IDENTITY, is_hdr: false, sdr_white_nits: 80.0, backdrop: crate::WindowBackdrop::Preserve, surface_pass: None, clean_synced: true, frame_dirty: false, last_cursor: None, cursor: (HCURSOR::default(), POINT::default()), clicked: None, seen: false, masked: (false, None), masker: Default::default() };
        let patience = Instant::now() + Duration::from_secs(2);
        while !capture.seen && Instant::now() < patience {
            capture.poll(Duration::from_millis(50))?;
        }
        Ok((capture, name))
    }

    /// True when the captured display is currently running in Windows HDR mode.
    pub fn is_hdr(&self) -> bool {
        self.is_hdr
    }

    /// Allocates or releases the 10-bit BT.2020 PQ output texture for HDR10 encoding.
    pub fn enable_hdr_output(&mut self, enable: bool) -> bool {
        if enable && self.is_hdr {
            if self.hdr_frame.is_none() {
                self.hdr_frame = texture(&self.device, self.width, self.height, DXGI_FORMAT_R10G10B10A2_UNORM, D3D11_BIND_RENDER_TARGET, 0).ok();
            }
            self.hdr_frame.is_some()
        } else {
            self.hdr_frame = None;
            false
        }
    }

    /// Sets how transparent pixels in a captured window are composited.
    pub fn set_window_backdrop(&mut self, backdrop: crate::WindowBackdrop) {
        self.backdrop = backdrop;
    }

    /// A window is being captured, not a display.
    pub fn is_window(&self) -> bool {
        self.window.as_ref().is_some_and(|feed| feed.handle.is_some())
    }

    /// A camera or capture card is being captured.
    pub fn is_camera(&self) -> bool {
        self.camera.is_some()
    }

    /// Windows is drawing a yellow border round the captured window.
    pub fn bordered(&self) -> bool {
        self.window.as_ref().is_some_and(|feed| feed.border)
    }

    /// Takes the newest picture of the window, waiting up to `wait` for one. An
    /// error means the window has gone, or has settled on another size.
    unsafe fn poll_window(&mut self, wait: Duration) -> Result<()> {
        unsafe {
            let until = Instant::now() + wait;
            let Some(feed) = &mut self.window else { return Ok(()) };
            loop {
                // Older pictures waiting in the pool are passed over.
                let mut newest = None;
                while let Ok(picture) = feed.pool.TryGetNextFrame() {
                    newest = Some(picture);
                }
                let took = newest.is_some();
                if let Some(picture) = newest {
                    let texture: ID3D11Texture2D = picture.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
                    if self.backdrop != crate::WindowBackdrop::Preserve {
                        if self.surface_pass.is_none() {
                            self.surface_pass = crate::hdr::SurfacePass::new(&self.device).ok();
                        }
                        if let Some(pass) = &mut self.surface_pass {
                            let _ = pass.composite_window(&self.context, &texture, &self.frame, (self.width, self.height), self.backdrop);
                        } else {
                            self.context.CopyResource(&self.frame, &texture);
                        }
                    } else {
                        self.context.CopyResource(&self.frame, &texture);
                    }
                    self.clean_synced = false;
                    self.frame_dirty = false;
                    self.last_cursor = None;
                    self.seen = true;
                    let size = picture.ContentSize()?;
                    let now = (size.Width, size.Height);
                    if now == (self.width as i32, self.height as i32) {
                        feed.resized = None;
                    } else if feed.resized.is_none_or(|(to, _)| to != now) {
                        feed.resized = Some((now, Instant::now()));
                    }
                }
                if feed.resized.is_some_and(|(_, since)| since.elapsed() > Duration::from_secs(1)) {
                    return Err(DXGI_ERROR_MODE_CHANGE_IN_PROGRESS.into());
                }
                if took {
                    return Ok(());
                }
                if feed.handle.is_some_and(|window| !IsWindow(Some(window)).as_bool()) {
                    return Err(E_HANDLE.into());
                }
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(());
                }
                match &feed.arrived {
                    Some((event, _)) => {
                        let ms = left.min(Duration::from_millis(50)).as_millis().max(1) as u32;
                        let _ = WaitForSingleObject(event.0, ms);
                    }
                    None => std::thread::sleep(left.min(Duration::from_millis(1))),
                }
            }
        }
    }

    /// Windows is blacking out protected video in the picture, or did a moment
    /// ago, with the program most likely showing it ("" when that cannot be
    /// told). Capture goes on as ever: only the video is black. The name arrives
    /// a few milliseconds after the masking starts; until then this is `None`.
    pub fn protected(&mut self) -> Option<String> {
        // Windows says it per desktop image, and a frame that only moved the
        // pointer says nothing, so a flag seen in the last two seconds still counts.
        let (newest, seen) = self.masked;
        self.masker.follow(newest || seen.is_some_and(|at| at.elapsed() < Duration::from_secs(2)))
    }

    /// Windows has taken the desktop away for now: the last image stands.
    pub fn lost(&self) -> bool {
        self.window.is_none() && self.camera.is_none() && self.duplication.is_none()
    }

    /// Whether Desktop Duplication is active (display/region capture, not window or camera).
    pub fn is_display(&self) -> bool {
        self.output.is_some()
    }

    /// Waits up to `wait` for the desktop to change and takes the new image.
    /// When `freeze` is true (Privacy Shield), DXGI frames are still drained so
    /// the queue never stalls, while `frame` keeps the last safe picture.
    pub fn poll(&mut self, wait: Duration) -> Result<()> {
        self.poll_with_freeze(wait, false)
    }

    pub fn poll_with_freeze(&mut self, wait: Duration, freeze: bool) -> Result<()> {
        unsafe {
            if self.window.is_some() {
                return self.poll_window(wait);
            }
            if let Some((feed, seen)) = &mut self.camera {
                let until = Instant::now() + wait;
                loop {
                    let mut uploaded = None;
                    if let Some(serial) = feed.take_if_newer(*seen, |w, h, bgra| {
                        if (w, h) == (self.width, self.height) {
                            self.context.UpdateSubresource(&self.frame, 0, None, bgra.as_ptr() as _, w * 4, 0);
                        }
                    }) {
                        uploaded = Some(serial);
                    }
                    if let Some(serial) = uploaded {
                        *seen = serial;
                        self.clean_synced = false;
                        self.frame_dirty = false;
                        self.last_cursor = None;
                        self.seen = true;
                        return Ok(());
                    }
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(());
                    }
                    std::thread::sleep(left.min(Duration::from_millis(4)));
                }
            }
            let faked = LOSE.swap(0, Relaxed);
            if faked == 2 {
                return Err(DXGI_ERROR_MODE_CHANGE_IN_PROGRESS.into());
            }
            let Some(duplication) = self.duplication.as_ref().filter(|_| faked == 0) else {
                let now = Instant::now();
                let (since, next) = *self.lost.get_or_insert((now, now));
                self.duplication = None;
                if now < next {
                    std::thread::sleep(wait.min(Duration::from_millis(4)));
                    return Ok(());
                }
                let Some(output) = &self.output else { return Err(Error::from(E_HANDLE)) };
                let (is_hdr, sdr_white_nits) = crate::hdr::output_hdr_info(output);
                return match duplicate(output, &self.device, is_hdr) {
                    Ok(duplication) => {
                        let desc = duplication.GetDesc();
                        let (w, h) = crate::hdr::rotated_size(desc.ModeDesc.Width, desc.ModeDesc.Height, desc.Rotation);
                        // Another size or HDR mode transition: rebuild capture and encoder.
                        if (w, h) != (self.width, self.height) || is_hdr != self.is_hdr {
                            return Err(DXGI_ERROR_MODE_CHANGE_IN_PROGRESS.into());
                        }
                        self.rotation = desc.Rotation;
                        self.sdr_white_nits = sdr_white_nits;
                        (self.duplication, self.lost) = (Some(duplication), None);
                        self.recovered += 1;
                        Ok(())
                    }
                    // A protected screen stays as long as the user leaves it there. Anything
                    // else either passes within seconds or is not going to.
                    Err(e) if e.code() == E_ACCESSDENIED || since.elapsed() < Duration::from_secs(5) => {
                        self.lost = Some((since, now + Duration::from_millis(250)));
                        Ok(())
                    }
                    Err(e) => Err(e),
                };
            };
            let (mut info, mut resource) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            match duplication.AcquireNextFrame(wait.as_millis() as u32, &mut info, &mut resource) {
                Ok(()) => {
                    // A frame with no present time carries no picture: it only moved
                    // the pointer, or it is the empty first frame of a new duplication.
                    if let (false, true, Some(resource)) = (freeze, info.LastPresentTime != 0, resource) {
                        let acquired = resource.cast::<ID3D11Texture2D>()?;
                        let mut adesc = D3D11_TEXTURE2D_DESC::default();
                        acquired.GetDesc(&mut adesc);
                        let is_scrgb = adesc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
                        let needs_pass = is_scrgb || (self.rotation != DXGI_MODE_ROTATION_IDENTITY && self.rotation != DXGI_MODE_ROTATION_UNSPECIFIED);
                        if needs_pass {
                            if self.surface_pass.is_none() {
                                self.surface_pass = crate::hdr::SurfacePass::new(&self.device).ok();
                            }
                            if let Some(pass) = &mut self.surface_pass {
                                let _ = pass.run(&self.context, &acquired, &self.frame, self.hdr_frame.as_ref(), (self.width, self.height), self.rotation, is_scrgb, self.sdr_white_nits);
                            }
                        } else {
                            self.context.CopyResource(&self.frame, &acquired);
                        }
                        self.clean_synced = false;
                        self.frame_dirty = false;
                        self.last_cursor = None;
                        self.seen = true;
                        self.masked.0 = info.ProtectedContentMaskedOut.as_bool();
                    }
                    // Protected video (a film in a browser, say) is black in the
                    // image Windows hands out. That is Windows' doing and is left
                    // so: the rest of the screen is captured as ever.
                    if info.ProtectedContentMaskedOut.as_bool() {
                        self.masked.1 = Some(Instant::now());
                    }
                    duplication.ReleaseFrame()
                }
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => Ok(()),
                Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                    self.duplication = None;
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
    }

    /// Saves the untouched image before another layer draws onto `frame`.
    pub fn before_overlay(&mut self) {
        if !self.frame_dirty && !self.clean_synced {
            unsafe { self.context.CopyResource(&self.clean, &self.frame) };
            self.clean_synced = true;
        }
        self.frame_dirty = true;
        self.last_cursor = None;
    }

    /// Builds `frame` from the newest desktop image, with the pointer on it.
    ///
    /// With `clicks`, a ring is drawn round the pointer while a mouse button is
    /// down and for a moment after: yellow for the left button, red for the right.
    pub fn compose(&mut self, cursor: bool, clicks: bool) {
        unsafe {
            // For a window, Windows draws the pointer into the picture itself.
            if let Some(feed) = &mut self.window {
                if feed.cursor != cursor {
                    feed.cursor = cursor;
                    let _ = feed.session.SetIsCursorCaptureEnabled(cursor);
                }
                if self.frame_dirty {
                    self.context.CopyResource(&self.frame, &self.clean);
                    self.frame_dirty = false;
                    self.last_cursor = None;
                }
                return;
            }
            if self.camera.is_some() {
                if self.frame_dirty {
                    self.context.CopyResource(&self.frame, &self.clean);
                    self.frame_dirty = false;
                    self.last_cursor = None;
                }
                return;
            }
            let (left, right) = (GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || PRETEND_CLICK.load(Relaxed), GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0);
            if clicks && (left || right) {
                self.clicked = Some((Instant::now(), right && !left));
            }
            let ring = self.clicked.filter(|(at, _)| clicks && at.elapsed() < Duration::from_millis(180));
            let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
            let got = GetCursorInfo(&mut info).is_ok();
            let shown = got && cursor && info.flags.0 & CURSOR_SHOWING.0 != 0;
            let at = POINT { x: info.ptScreenPos.x - self.origin.x, y: info.ptScreenPos.y - self.origin.y };
            let in_bounds = got && at.x >= -300 && at.y >= -300 && at.x < self.width as i32 + 300 && at.y < self.height as i32 + 300;
            let will_draw = in_bounds && (ring.is_some() || shown);
            if !will_draw {
                if self.frame_dirty {
                    self.context.CopyResource(&self.frame, &self.clean);
                    self.frame_dirty = false;
                    self.last_cursor = None;
                }
                return;
            }
            let key = (shown, info.hCursor.0 as isize, at.x, at.y, ring.map(|(_, right)| right));
            if self.frame_dirty && self.last_cursor == Some(key) {
                return;
            }
            if self.frame_dirty {
                self.context.CopyResource(&self.frame, &self.clean);
            } else if !self.clean_synced {
                self.context.CopyResource(&self.clean, &self.frame);
                self.clean_synced = true;
            }
            if info.hCursor != self.cursor.0 {
                let mut shape = ICONINFO::default();
                if GetIconInfo(HICON(info.hCursor.0), &mut shape).is_ok() {
                    self.cursor = (info.hCursor, POINT { x: shape.xHotspot as i32, y: shape.yHotspot as i32 });
                    let _ = DeleteObject(shape.hbmMask.into());
                    let _ = DeleteObject(shape.hbmColor.into());
                }
            }
            self.frame_dirty = true;
            self.last_cursor = Some(key);
            if let (Some(pointer), Some(target)) = (&mut self.pointer, &self.target) {
                pointer.draw(&self.device, &self.context, target, shown.then_some(info.hCursor), at, ring.map(|(_, right)| right));
                return;
            }
            let (x, y) = (at.x - self.cursor.1.x, at.y - self.cursor.1.y);
            let Ok(surface) = self.frame.cast::<IDXGISurface1>() else { return };
            if let Ok(dc) = surface.GetDC(false) {
                if let Some((_, right)) = ring {
                    let pen = CreatePen(PS_SOLID, 4, COLORREF(if right { 0x000C_3AED } else { 0x0000_DCFF }));
                    let (old_pen, old_brush) = (SelectObject(dc, pen.into()), SelectObject(dc, GetStockObject(NULL_BRUSH)));
                    let (cx, cy) = (info.ptScreenPos.x - self.origin.x, info.ptScreenPos.y - self.origin.y);
                    let _ = Ellipse(dc, cx - 22, cy - 22, cx + 22, cy + 22);
                    SelectObject(dc, old_pen);
                    SelectObject(dc, old_brush);
                    let _ = DeleteObject(pen.into());
                }
                if shown {
                    let _ = DrawIconEx(dc, x, y, HICON(info.hCursor.0), 0, 0, 0, None, DI_NORMAL);
                }
                let _ = surface.ReleaseDC(None);
            }
        }
    }
}

/// Opens Desktop Duplication, requesting floating-point scRGB on HDR displays
/// via `IDXGIOutput5::DuplicateOutput1` with fallback to `DuplicateOutput`.
unsafe fn duplicate(output: &IDXGIOutput1, device: &ID3D11Device, hdr: bool) -> Result<IDXGIOutputDuplication> {
    unsafe {
        if hdr {
            if let Ok(output5) = output.cast::<IDXGIOutput5>() {
                if let Ok(dupl) = output5.DuplicateOutput1(device, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM]) {
                    return Ok(dupl);
                }
            }
        }
        output.DuplicateOutput(device)
    }
}

/// A plain 2D texture on the GPU.
pub fn texture(device: &ID3D11Device, width: u32, height: u32, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG, misc: u32) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: misc,
    };
    let mut made = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut made))? };
    Ok(made.unwrap())
}

/// A texture the CPU can read, shaped like `source`: the stop on the way from
/// the GPU to system memory.
pub fn staging_like(device: &ID3D11Device, source: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        source.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        device.CreateTexture2D(&desc, None, Some(&mut staging))?;
        Ok(staging.unwrap())
    }
}

/// Copies a BGRA texture to system memory as tightly packed RGBA rows, through
/// a texture from `staging_like`. Waits for the GPU, which can take tens of
/// milliseconds: fine for a screenshot, not for every frame.
#[cfg(test)]
pub fn read_rgba(context: &ID3D11DeviceContext, staging: &ID3D11Texture2D, source: &ID3D11Texture2D) -> Result<(u32, u32, Vec<u8>)> {
    unsafe { context.CopyResource(staging, source) };
    mapped(context, staging, 0)
}

/// The pixels of a staging texture. `flags` is 0 to wait for the GPU, or
/// `D3D11_MAP_FLAG_DO_NOT_WAIT` to fail with "still drawing" instead.
fn mapped(context: &ID3D11DeviceContext, staging: &ID3D11Texture2D, flags: u32) -> Result<(u32, u32, Vec<u8>)> {
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        staging.GetDesc(&mut desc);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(staging, 0, D3D11_MAP_READ, flags, Some(&mut map))?;
        let (w, h) = (desc.Width as usize, desc.Height as usize);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            let src = std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), w * 4);
            let dst = &mut rgba[y * w * 4..][..w * 4];
            for (out, bgra) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                let px = u32::from_le_bytes([bgra[0], bgra[1], bgra[2], bgra[3]]);
                let swizzled = (px & 0x0000_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16) | 0xFF00_0000;
                out.copy_from_slice(&swizzled.to_le_bytes());
            }
        }
        context.Unmap(staging, 0);
        Ok((desc.Width, desc.Height, rgba))
    }
}

/// Unpacks a `DXGI_FORMAT_R10G10B10A2_UNORM` surface (with row stride `pitch`)
/// into tightly packed 16-bit RGBA samples (`0..=65535`).
pub fn unpack_r10g10b10a2_to_rgba16(raw: &[u8], width: u32, height: u32, pitch: usize) -> Vec<u16> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u16; w * h * 4];
    let expand = |v: u32| -> u16 { ((v << 6) | (v >> 4)) as u16 };
    for y in 0..h {
        let row = &raw[y * pitch..][..w * 4];
        let dst = &mut out[y * w * 4..][..w * 4];
        for (px_out, bytes) in dst.chunks_exact_mut(4).zip(row.chunks_exact(4)) {
            let px = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            px_out[0] = expand(px & 0x3FF);
            px_out[1] = expand((px >> 10) & 0x3FF);
            px_out[2] = expand((px >> 20) & 0x3FF);
            px_out[3] = 65535;
        }
    }
    out
}

fn mapped_hdr16(context: &ID3D11DeviceContext, staging: &ID3D11Texture2D, flags: u32) -> Result<(u32, u32, Vec<u16>)> {
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        staging.GetDesc(&mut desc);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(staging, 0, D3D11_MAP_READ, flags, Some(&mut map))?;
        let pitch = map.RowPitch as usize;
        let bytes = std::slice::from_raw_parts(map.pData as *const u8, pitch * desc.Height as usize);
        let rgba16 = unpack_r10g10b10a2_to_rgba16(bytes, desc.Width, desc.Height, pitch);
        context.Unmap(staging, 0);
        Ok((desc.Width, desc.Height, rgba16))
    }
}

struct Staging(ID3D11Texture2D);
unsafe impl Send for Staging {}

#[derive(Clone, Default)]
pub struct GrabPool {
    textures: Arc<Mutex<Vec<Staging>>>,
}

/// A copy of a texture on its way from the GPU to memory, to be collected on
/// another thread: waiting for the GPU on the capture thread costs frames (a
/// screenshot at 240 fps cost five of them).
pub struct Grab {
    context: ID3D11DeviceContext,
    staging: Option<ID3D11Texture2D>,
    pool: Option<GrabPool>,
}

// The device is set up for use from several threads (`device_on`).
unsafe impl Send for Grab {}

impl Drop for Grab {
    fn drop(&mut self) {
        if let (Some(pool), Some(staging)) = (self.pool.take(), self.staging.take()) {
            let mut list = pool.textures.lock().unwrap();
            if list.len() < 4 {
                list.push(Staging(staging));
            }
        }
    }
}

impl Grab {
    /// Asks the GPU for a copy of `source` as it is now. Does not wait.
    pub fn of(device: &ID3D11Device, context: &ID3D11DeviceContext, source: &ID3D11Texture2D) -> Result<Self> {
        let staging = staging_like(device, source)?;
        unsafe {
            context.CopyResource(&staging, source);
            context.Flush();
        }
        Ok(Self { context: context.clone(), staging: Some(staging), pool: None })
    }

    /// As `of`, reusing a staging texture from `pool` when one is free.
    pub fn of_pooled(pool: &GrabPool, device: &ID3D11Device, context: &ID3D11DeviceContext, source: &ID3D11Texture2D) -> Result<Self> {
        let staging = match pool.textures.lock().unwrap().pop() {
            Some(Staging(tex)) => tex,
            None => staging_like(device, source)?,
        };
        unsafe {
            context.CopyResource(&staging, source);
            context.Flush();
        }
        Ok(Self { context: context.clone(), staging: Some(staging), pool: Some(pool.clone()) })
    }

    /// Waits for the copy and returns it as tightly packed RGBA rows. It asks
    /// again every millisecond instead of blocking inside the GPU's lock, which
    /// the capture thread needs meanwhile.
    pub fn wait(self) -> Result<(u32, u32, Vec<u8>)> {
        let staging = self.staging.as_ref().unwrap();
        let patience = Instant::now() + Duration::from_secs(2);
        loop {
            match mapped(&self.context, staging, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32) {
                Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING && Instant::now() < patience => std::thread::sleep(Duration::from_millis(1)),
                done => return done,
            }
        }
    }

    /// Waits for a 10-bit HDR10 (`R10G10B10A2_UNORM`) copy and unpacks it to 16-bit RGBA rows.
    pub fn wait_hdr16(self) -> Result<(u32, u32, Vec<u16>)> {
        let staging = self.staging.as_ref().unwrap();
        let patience = Instant::now() + Duration::from_secs(2);
        loop {
            match mapped_hdr16(&self.context, staging, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32) {
                Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING && Instant::now() < patience => std::thread::sleep(Duration::from_millis(1)),
                done => return done,
            }
        }
    }
}

/// Reads pictures back from the GPU without ever waiting for it: a picture is
/// asked for on one call and collected on a later one. For the live preview.
pub struct Readback {
    staging: Vec<ID3D11Texture2D>,
    /// Slots whose copy has been asked for, oldest first.
    waiting: std::collections::VecDeque<usize>,
}

impl Readback {
    pub fn new(device: &ID3D11Device, like: &ID3D11Texture2D) -> Result<Self> {
        // Three in flight covers a GPU that takes up to about 100 ms at 30 pictures a second.
        let staging = (0..3).map(|_| staging_like(device, like)).collect::<Result<_>>()?;
        Ok(Self { staging, waiting: Default::default() })
    }

    /// Asks for a copy of `source` as it is now. Does nothing if every slot is busy.
    pub fn request(&mut self, context: &ID3D11DeviceContext, source: &ID3D11Texture2D) {
        let Some(free) = (0..self.staging.len()).find(|slot| !self.waiting.contains(slot)) else { return };
        unsafe {
            context.CopyResource(&self.staging[free], source);
            // Without this the copy can sit unsent, and would never become ready.
            context.Flush();
        }
        self.waiting.push_back(free);
    }

    /// The oldest picture asked for, if the GPU has finished it.
    pub fn collect(&mut self, context: &ID3D11DeviceContext) -> Result<Option<(u32, u32, Vec<u8>)>> {
        let Some(&slot) = self.waiting.front() else { return Ok(None) };
        match mapped(context, &self.staging[slot], D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32) {
            Ok(picture) => {
                self.waiting.pop_front();
                Ok(Some(picture))
            }
            Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => Ok(None),
            Err(e) => Err(e),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// How bright the newest composed frame is, 0 to 255.
    fn brightness(capture: &mut Capture) -> f64 {
        capture.compose(false, false);
        let staging = staging_like(&capture.device, &capture.frame).unwrap();
        let (_, _, rgba) = read_rgba(&capture.context, &staging, &capture.frame).unwrap();
        rgba.chunks_exact(4).map(|p| p[0] as f64 + p[1] as f64 + p[2] as f64).sum::<f64>() / (rgba.len() / 4 * 3) as f64
    }

    #[test]
    #[ignore = "needs a display"]
    fn the_first_image_is_the_desktop() {
        let displays = displays().unwrap();
        let mut capture = Capture::open(&displays[0]).unwrap();
        let first = brightness(&mut capture);
        assert!(first > 1.0, "the first image is black ({first:.2})");
    }

    #[test]
    fn unpack_r10g10b10a2_expands_10bit_channels_to_full_16bit_range() {
        let px0 = 0u32;
        let px1 = 1023u32 | (512u32 << 10) | (256u32 << 20) | (3u32 << 30);
        // Pitch 12 bytes for 2-pixel rows (4 bytes padding per row).
        let mut raw = vec![0u8; 12];
        raw[0..4].copy_from_slice(&px0.to_le_bytes());
        raw[4..8].copy_from_slice(&px1.to_le_bytes());
        let out = unpack_r10g10b10a2_to_rgba16(&raw, 2, 1, 12);
        assert_eq!(&out[0..4], &[0, 0, 0, 65535]);
        assert_eq!(&out[4..8], &[65535, (512 << 6) | (512 >> 4), (256 << 6) | (256 >> 4), 65535]);
    }
}