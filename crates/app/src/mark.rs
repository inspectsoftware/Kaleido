//! A small mark in a corner of the screen that says Kaleido is recording.
//! Windows is told to leave it out of everything captured, so it is seen but
//! never recorded. Clicks pass through it, and it never takes the keyboard.
use std::sync::Mutex;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

/// What the mark shows: its words, and whether its dot is red (recording) or
/// white (only instant replay is armed).
static SHOWN: Mutex<(String, bool)> = Mutex::new((String::new(), false));

const SIZE: (i32, i32) = (128, 28);

pub struct Mark {
    window: HWND,
    /// What is on screen now, and in which corner; `None` while hidden.
    now: Option<(String, bool, usize)>,
}

unsafe extern "system" fn paint(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if message != WM_PAINT {
            return DefWindowProcW(window, message, wparam, lparam);
        }
        let (text, red) = SHOWN.lock().unwrap().clone();
        let mut job = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut job);
        let all = RECT { left: 0, top: 0, right: SIZE.0, bottom: SIZE.1 };
        FillRect(dc, &all, HBRUSH(GetStockObject(BLACK_BRUSH).0));
        // Colours are blue, green, red here.
        let dot = CreateSolidBrush(COLORREF(if red { 0x000C_3AED } else { 0x00F2_F2F2 }));
        let (old_brush, old_pen) = (SelectObject(dc, dot.into()), SelectObject(dc, GetStockObject(NULL_PEN)));
        let _ = Ellipse(dc, 10, 9, 21, 20);
        let font = CreateFontW(-14, 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
        let old_font = SelectObject(dc, font.into());
        SetTextColor(dc, COLORREF(0x00F2_F2F2));
        SetBkMode(dc, TRANSPARENT);
        let mut words: Vec<u16> = text.encode_utf16().collect();
        let mut place = RECT { left: 30, top: 0, right: SIZE.0 - 6, bottom: SIZE.1 };
        // Windows can ask for a painting before there are words, and drawing none crashes.
        if !words.is_empty() {
            DrawTextW(dc, &mut words, &mut place, DT_SINGLELINE | DT_VCENTER | DT_LEFT);
        }
        for old in [old_brush, old_pen, old_font] {
            SelectObject(dc, old);
        }
        let _ = (DeleteObject(dot.into()), DeleteObject(font.into()));
        let _ = EndPaint(window, &job);
        LRESULT(0)
    }
}

impl Mark {
    /// Makes the mark, hidden. `None` on a Windows that cannot keep a window out
    /// of what is captured (before version 2004): a mark that ends up in the
    /// recording is worse than no mark. The thread that makes it must keep
    /// handing out window messages, or it is never painted.
    pub fn new() -> Option<Self> {
        unsafe {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(paint), lpszClassName: w!("KaleidoMark"), ..Default::default() });
            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let window = CreateWindowExW(style, w!("KaleidoMark"), w!("Kaleido mark"), WS_POPUP, 0, 0, SIZE.0, SIZE.1, None, None, None, None).ok()?;
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), 215, LWA_ALPHA);
            if SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE).is_err() {
                let _ = DestroyWindow(window);
                return None;
            }
            Some(Self { window, now: None })
        }
    }

    /// Shows these words, with a red dot or a white one, in a corner of the
    /// primary display: 0 top left, 1 top right, 2 bottom left, 3 bottom right.
    /// Any other number puts it off the screen, for tests. `None` hides it.
    pub fn set(&mut self, what: Option<(&str, bool)>, corner: usize) {
        let wanted = what.map(|(text, red)| (text.to_owned(), red, corner));
        if wanted == self.now {
            return;
        }
        unsafe {
            match &wanted {
                None => drop(ShowWindow(self.window, SW_HIDE)),
                Some((text, red, corner)) => {
                    *SHOWN.lock().unwrap() = (text.clone(), *red);
                    let (wide, high) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
                    let (x, y) = match corner {
                        0 => (16, 16),
                        1 => (wide - SIZE.0 - 16, 16),
                        2 => (16, high - SIZE.1 - 56),
                        3 => (wide - SIZE.0 - 16, high - SIZE.1 - 56),
                        _ => (-32000, -32000),
                    };
                    let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), x, y, SIZE.0, SIZE.1, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    let _ = InvalidateRect(Some(self.window), None, true);
                }
            }
        }
        self.now = wanted;
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off the screen, so nothing shows while the test runs.
    #[test]
    fn the_mark_is_kept_out_of_capture_and_out_of_the_way() {
        let mut mark = Mark::new().expect("this Windows can keep a window out of capture");
        unsafe {
            assert!(!IsWindowVisible(mark.window).as_bool(), "hidden until there is something to say");
            mark.set(Some(("REC 0:05", true)), usize::MAX);
            assert!(IsWindowVisible(mark.window).as_bool());
            let mut kept_out = 0;
            GetWindowDisplayAffinity(mark.window, &mut kept_out).unwrap();
            assert_eq!(kept_out, WDA_EXCLUDEFROMCAPTURE.0, "the mark must not be recorded");
            // Clicks go through it, it is above other windows, and it never takes the keyboard.
            let style = GetWindowLongW(mark.window, GWL_EXSTYLE) as u32;
            for needed in [WS_EX_TRANSPARENT, WS_EX_TOPMOST, WS_EX_NOACTIVATE] {
                assert!(style & needed.0 != 0);
            }
            assert_eq!(*SHOWN.lock().unwrap(), ("REC 0:05".to_owned(), true));
            mark.set(None, 1);
            assert!(!IsWindowVisible(mark.window).as_bool());
        }
    }

    /// Shows the mark for a few seconds in the top right corner of the primary
    /// display and looks for its red dot in what the engine captures there:
    /// found while Windows is not told to keep it out (which proves the looking
    /// works), gone once it is.
    /// cargo test -p kaleido the_mark_is_not -- --ignored --nocapture
    #[test]
    #[ignore]
    fn the_mark_is_not_in_what_the_engine_captures() {
        use kaleido_engine::{Codec, Engine, Quality, Resize, Settings, Target};
        use std::time::{Duration, Instant};
        let mut mark = Mark::new().unwrap();
        let wide = unsafe { GetSystemMetrics(SM_CXSCREEN) } as u32;
        let settings = Settings {
            source: Target::Region(0, [wide - 192, 0, 192, 64]),
            height: None,
            fps: 30,
            codec: Codec::H264,
            quality: Quality::Low,
            cursor: false,
            clicks: false,
            replay: None,
            folder: std::env::temp_dir(),
            per_app_folders: false,
            jpeg_screenshots: false,
            library_data: None,
            system_audio: false,
            microphone: false,
            separate_audio: false,
            app_tracks: Vec::new(),
            program_tracks: 0,
            left_out: Vec::new(),
            gain: [1.0, 1.0],
            audio_kilobits: 128,
            voice: Default::default(),
            bitrate: None,
            resize: Resize::NewFile,
            extra_sources: Vec::new(),
            main_roles: Default::default(),
            record: None,
            stage_sound: None,
            ..Default::default()
        };
        let engine = Engine::start(settings);
        // The mark's red dot, as the engine sees that corner. This thread has to
        // hand out window messages meanwhile, or the mark is never painted.
        let dot = |engine: &Engine| {
            let until = Instant::now() + Duration::from_millis(1200);
            let mut found = 0;
            while Instant::now() < until {
                unsafe {
                    let mut message = MSG::default();
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&message);
                    }
                }
                if let Some(picture) = engine.preview() {
                    // The mark is a little see-through, so its red is mixed with what lies behind.
                    found = picture.rgba.chunks_exact(4).filter(|pixel| pixel[0] > 150 && pixel[1] < 100 && pixel[2] < 70 && pixel[0] > pixel[1] + 90).count();
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            found
        };
        let before = dot(&engine);
        unsafe { SetWindowDisplayAffinity(mark.window, WDA_NONE).unwrap() };
        mark.set(Some(("REC 0:05", true)), 1);
        let unprotected = dot(&engine);
        unsafe { SetWindowDisplayAffinity(mark.window, WDA_EXCLUDEFROMCAPTURE).unwrap() };
        let kept_out = dot(&engine);
        mark.set(None, 1);
        println!("red-dot pixels in the captured corner: {before} with no mark, {unprotected} with an unprotected mark, {kept_out} with the mark kept out");
        assert!(unprotected >= before + 30, "the mark's dot should be seen when nothing keeps it out");
        assert!(kept_out <= before + 2, "the mark is in what was captured");
    }
}