//! Where the output window for Discord sits. The owner shares it, but should not
//! have to see it (2026-11-21): out of sight it is a window with no frame, as
//! large as the largest display so Discord gets every pixel, placed past the
//! right edge of every display, with no taskbar button. It is still a plain
//! window of its own, which is what Discord lists ("Kaleido Output").
//!
//! In sight, as before: a window with a frame on a display, which the user sizes.
//! That is there for a Discord that shows a window out of sight as black.
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HWND, RECT},
    System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx},
    UI::{
        Shell::{ITaskbarList, TaskbarList},
        WindowsAndMessaging::*,
    },
};

#[derive(Default)]
pub struct Placed {
    done: Option<(isize, bool, (i32, i32))>,
    checked: Option<Instant>,
    taskbar: Option<ITaskbarList>,
}

/// The size of the largest display, in pixels.
fn largest() -> (i32, i32) {
    kaleido_engine::display_areas().iter().map(|a| (a[2] - a[0], a[3] - a[1])).max_by_key(|(w, h)| w * h).unwrap_or((1920, 1080))
}

/// Puts the output window, if there is one, out of sight or in sight. Cheap
/// to call often: it does something only when the window or the wish changed.
pub fn keep(placed: &mut Placed, hidden: bool) {
    let Some(handle) = kaleido_engine::stage_window() else {
        placed.done = None;
        placed.checked = None;
        return;
    };
    let same = placed.done.is_some_and(|(h, was_hidden, _)| h == handle && was_hidden == hidden);
    if same && placed.checked.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) {
        return;
    }
    let size = largest();
    placed.checked = Some(Instant::now());
    if placed.done == Some((handle, hidden, size)) {
        return;
    }
    let window = HWND(handle as _);
    unsafe {
        if placed.taskbar.is_none() {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            placed.taskbar = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_ALL).ok().filter(|list| list.HrInit().is_ok());
        }
        let framed = WS_OVERLAPPED | WS_CAPTION | WS_THICKFRAME;
        if hidden {
            // Past the right edge of every display, so nothing of it shows on any.
            let right = GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN);
            SetWindowLongW(window, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as i32);
            let _ = SetWindowPos(window, Some(HWND_BOTTOM), right + 64, GetSystemMetrics(SM_YVIRTUALSCREEN), size.0, size.1, SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW);
            if let Some(list) = &placed.taskbar {
                let _ = list.DeleteTab(window);
            }
        } else {
            SetWindowLongW(window, GWL_STYLE, (framed | WS_VISIBLE).0 as i32);
            let mut frame = RECT { left: 0, top: 0, right: 1280, bottom: 720 };
            let _ = AdjustWindowRect(&mut frame, framed, false);
            let _ = SetWindowPos(window, None, 120, 120, frame.right - frame.left, frame.bottom - frame.top, SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW);
            if let Some(list) = &placed.taskbar {
                let _ = list.AddTab(window);
            }
        }
    }
    placed.done = Some((handle, hidden, size));
}
