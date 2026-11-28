//! The few Windows calls the window needs: known folders, the folder picker,
//! opening things, the confirmation sound.
use std::{
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    time::SystemTime,
};
use windows::{
    Win32::{
        Foundation::{FILETIME, GlobalFree, HANDLE, HWND, LPARAM, POINT, RECT, SIZE, SYSTEMTIME},
        Graphics::Gdi::{BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDIBits, GetMonitorInfoW, GetObjectW, DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW, MonitorFromWindow},
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Diagnostics::Debug::MessageBeep,
            Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock},
            Performance::{PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW},
            Recovery::{RESTART_NO_REBOOT, RegisterApplicationRestart},
            Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
            Threading::{GetCurrentThreadId, GetSystemTimes},
            Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
        },
        UI::{
            Shell::{
                DROPFILES, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING, FOLDERID_Videos, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, IShellItemImageFactory, KF_FLAG_DEFAULT,
                SHCreateItemFromParsingName, SHFILEOPSTRUCTW, SHFileOperationW, SHGetKnownFolderPath, SIGDN_FILESYSPATH, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY, ShellExecuteW,
            },
            WindowsAndMessaging::{
                EnumThreadWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetCursorPos, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, MB_OK, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowDisplayAffinity, SetWindowLongW, SetWindowPos,
                WDA_EXCLUDEFROMCAPTURE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            },
        },
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR, w},
};

/// Whether the calling UI thread's main window is completely covered by another
/// program's foreground window (such as a fullscreen or borderless game).
pub fn window_occluded() -> bool {
    unsafe extern "system" fn find_main(window: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let tool = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            if !tool && IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() && title(window) != crate::chrome::CONTROLS {
                *(out.0 as *mut HWND) = window;
                return false.into();
            }
            true.into()
        }
    }
    unsafe {
        let mut ours = HWND::default();
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(find_main), LPARAM(&mut ours as *mut HWND as isize));
        if ours.is_invalid() {
            return false;
        }
        let fg = GetForegroundWindow();
        if fg.is_invalid() || fg == ours {
            return false;
        }
        let mut fg_pid = 0;
        GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        if fg_pid == 0 || fg_pid == std::process::id() {
            return false;
        }
        let (mut our_rect, mut fg_rect) = (RECT::default(), RECT::default());
        if GetWindowRect(ours, &mut our_rect).is_err() || GetWindowRect(fg, &mut fg_rect).is_err() {
            return false;
        }
        rect_covered_by([our_rect.left, our_rect.top, our_rect.right, our_rect.bottom], [fg_rect.left, fg_rect.top, fg_rect.right, fg_rect.bottom])
    }
}

fn title(window: HWND) -> String {
    let mut text = [0u16; 128];
    let len = unsafe { GetWindowTextW(window, &mut text) };
    String::from_utf16_lossy(&text[..len.max(0) as usize])
}

/// The window of this thread's with this title, shown or not.
pub fn own_window(wanted: &str) -> Option<HWND> {
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        let (wanted, out) = unsafe { &mut *(found.0 as *mut (&str, Option<HWND>)) };
        if title(window) == *wanted {
            *out = Some(window);
            return false.into();
        }
        true.into()
    }
    let mut found = (wanted, None);
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(look), LPARAM(&mut found as *mut _ as isize));
    }
    found.1
}

/// Keeps a window out of every capture, so it is in no recording, clip,
/// screenshot or stream.
pub fn keep_out_of_capture(window: HWND) {
    unsafe {
        let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
    }
}

/// A click on a window leaves the program in front where it is, as with the
/// on-screen keyboard. winit writes the extended style anew whenever it changes
/// the window (shown, on top or not), so this is called again after it.
pub fn never_activate(window: HWND) {
    unsafe {
        let style = GetWindowLongW(window, GWL_EXSTYLE);
        if style as u32 & WS_EX_NOACTIVATE.0 == 0 {
            SetWindowLongW(window, GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as i32);
        }
    }
}

/// A window's top left corner on the screen and its size, unless it is hidden or minimised.
pub fn window_at(window: HWND) -> Option<([i32; 2], [i32; 2])> {
    let mut r = RECT::default();
    unsafe { (IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() && GetWindowRect(window, &mut r).is_ok()).then_some(([r.left, r.top], [r.right - r.left, r.bottom - r.top])) }
}

/// Where a window of `size` goes to be at `at` wholly on a display, or with no
/// `at` in a corner of the display `home` is on.
pub fn place(window: HWND, at: Option<[i32; 2]>, size: [i32; 2], home: Option<HWND>) -> [i32; 2] {
    unsafe extern "system" fn collect(display: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<[i32; 4]>)).push(work_area(display)) };
        true.into()
    }
    let mut displays: Vec<[i32; 4]> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut displays as *mut _ as isize));
    }
    let home = work_area(unsafe {
        match home {
            Some(home) => MonitorFromWindow(home, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY),
        }
    });
    spot(at, size, &displays, home)
}

fn work_area(display: HMONITOR) -> [i32; 4] {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(display, &mut info) };
    let r = info.rcWork;
    [r.left, r.top, r.right, r.bottom]
}

/// The work area of the display most of a window is on: left, top, right, bottom.
pub fn display_of(window: HWND) -> [i32; 4] {
    work_area(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) })
}

/// How many times a second the display most of a window is on shows a new picture.
pub fn refresh_rate(window: HWND) -> Option<u32> {
    let mut info = MONITORINFOEXW { monitorInfo: MONITORINFO { cbSize: size_of::<MONITORINFOEXW>() as u32, ..Default::default() }, ..Default::default() };
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe {
        let display = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(display, &mut info.monitorInfo).as_bool().then_some(())?;
        EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool().then_some(())?;
    }
    (mode.dmDisplayFrequency > 1).then_some(mode.dmDisplayFrequency)
}

/// A window's edges on the screen, shown or not: left, top, right, bottom.
pub fn edges_of(window: HWND) -> Option<[i32; 4]> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(window, &mut r).is_ok().then_some([r.left, r.top, r.right, r.bottom]) }
}

/// Moves and sizes a window to these edges at once, leaving the window in front where it is.
pub fn set_edges(window: HWND, [left, top, right, bottom]: [i32; 4]) {
    unsafe {
        let _ = SetWindowPos(window, None, left, top, right - left, bottom - top, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Where the pointer is on the screen, in pixels.
pub fn cursor() -> Option<[i32; 2]> {
    let mut at = POINT::default();
    unsafe { GetCursorPos(&mut at).is_ok().then_some([at.x, at.y]) }
}

/// Where a window's edges go when it was at `from` (left, top, right, bottom) as the
/// pointer is held down and moved `by`: the edges that `follow` the pointer move with
/// it, and the others stay. All four following moves it; those of a side or a corner
/// resize it, and it stays at least one of the `least` sizes, the one nearest to
/// where the pointer would take it.
pub fn dragged(from: [i32; 4], follow: [bool; 4], by: [i32; 2], least: &[[i32; 2]]) -> [i32; 4] {
    let free: [i32; 4] = std::array::from_fn(|i| from[i] + if follow[i] { by[i % 2] } else { 0 });
    let kept = |least: &[i32; 2]| {
        let mut to = free;
        for axis in 0..2 {
            let (low, high) = (axis, axis + 2);
            if to[high] - to[low] < least[axis] {
                if follow[low] && !follow[high] {
                    to[low] = to[high] - least[axis];
                } else {
                    to[high] = to[low] + least[axis];
                }
            }
        }
        to
    };
    least.iter().map(kept).min_by_key(|to| (0..4).map(|i| (to[i] - free[i]).abs()).sum::<i32>()).unwrap_or(free)
}

/// Where a window of `size` goes: at `at`, moved wholly onto the display most of
/// it is on; or, on none or with no `at`, in the bottom right corner of `home`.
/// Displays are work areas: left, top, right, bottom.
fn spot(at: Option<[i32; 2]>, [w, h]: [i32; 2], displays: &[[i32; 4]], home: [i32; 4]) -> [i32; 2] {
    let overlap = |[x, y]: [i32; 2], d: &[i32; 4]| (((x + w).min(d[2]) - x.max(d[0])).max(0)) * (((y + h).min(d[3]) - y.max(d[1])).max(0));
    let onto = |[x, y]: [i32; 2], d: [i32; 4]| [x.min(d[2] - w).max(d[0]), y.min(d[3] - h).max(d[1])];
    let on = at.and_then(|at| displays.iter().map(|d| (overlap(at, d), *d)).filter(|(shared, _)| *shared > 0).max_by_key(|(shared, _)| *shared).map(|(_, d)| onto(at, d)));
    on.unwrap_or_else(|| onto([home[2] - w - 24, home[3] - h - 24], home))
}

fn rect_covered_by(ours: [i32; 4], fg: [i32; 4]) -> bool {
    // Windows 10/11 normal and maximized windows extend ~7-8 px past their visible edges for DWM borders.
    const BORDER: i32 = 8;
    ours[2] > ours[0] && ours[3] > ours[1] && fg[0] <= ours[0] + BORDER && fg[1] <= ours[1] + BORDER && fg[2] >= ours[2] - BORDER && fg[3] >= ours[3] - BORDER
}

/// Takes a string Windows allocated, and frees it.
unsafe fn owned(text: PWSTR) -> Option<String> {
    unsafe {
        let string = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as _));
        string
    }
}

/// Set `KALEIDO_DATA` to a folder and Kaleido keeps its settings and its
/// default output there, and leaves the sign-in list alone. Test runs use it so
/// they never touch the user's own settings or files.
fn other_home() -> Option<PathBuf> {
    std::env::var_os("KALEIDO_DATA").map(PathBuf::from)
}

/// The user's Videos folder.
pub fn videos() -> PathBuf {
    if let Some(home) = other_home() {
        return home.join("Videos");
    }
    let known = unsafe { SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok().and_then(|path| owned(path)) };
    known.map_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Videos"), PathBuf::from)
}

/// Where the settings are kept between runs.
pub fn settings_file() -> PathBuf {
    if let Some(home) = other_home() {
        return home.join("settings.txt");
    }
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Kaleido").join("settings.txt")
}

/// Where named settings profiles are stored (`<data>/profiles/*.profile`).
pub fn profiles_dir() -> PathBuf {
    settings_file().parent().unwrap_or_else(|| Path::new(".")).join("profiles")
}

/// Kaleido was called Glassview before 0.25. The first time Kaleido starts, the
/// settings folder takes the new name and the old sign-in entry goes.
pub fn move_glassview_settings() {
    if other_home().is_some() {
        return;
    }
    let appdata = PathBuf::from(std::env::var("APPDATA").unwrap_or_default());
    let (old, new) = (appdata.join("Glassview"), appdata.join("Kaleido"));
    if old.is_dir() && !new.exists() {
        let _ = std::fs::rename(old, new);
    }
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"), w!("Glassview"));
    }
}

/// The output folder Glassview made, Videos\Glassview, becomes Videos\Kaleido:
/// the new folder to use, or `None` to keep `folder`. One the user picked
/// stays, and so does Videos\Glassview while a file in it is open or a
/// Videos\Kaleido is already there; the next start tries again.
pub fn glassview_folder_moved(folder: &Path) -> Option<PathBuf> {
    let (old, new) = (videos().join("Glassview"), videos().join("Kaleido"));
    if other_home().is_some() || folder != old {
        return None;
    }
    (!old.exists() || (!new.exists() && std::fs::rename(&old, &new).is_ok())).then_some(new)
}

/// Where the engine keeps its own thumbnails of the files it makes.
pub fn thumbnails() -> PathBuf {
    settings_file().with_file_name("thumbnails")
}

/// Asks the user for a folder, starting in `start`. `None` if they cancelled.
pub fn pick_folder(start: &Path) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_PICKFOLDERS).ok()?;
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None) {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(None).ok()?;
        owned(dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?).map(PathBuf::from)
    }
}

/// Asks the user for a picture or GIF file, or a sound, starting where `now` is. `None` if
/// they cancelled.
pub fn pick_file(now: Option<&Path>, media: crate::settings::Media) -> Option<PathBuf> {
    let (name, spec) = match media {
        crate::settings::Media::Picture => (w!("Pictures, GIFs and Videos"), w!("*.png;*.gif;*.jpg;*.jpeg;*.bmp;*.mp4;*.mov;*.webm")),
        crate::settings::Media::Sound => (w!("Sounds"), w!("*.wav;*.mp3;*.m4a;*.aac;*.wma")),
    };
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let kinds = [windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC { pszName: name, pszSpec: spec }];
        let _ = dialog.SetFileTypes(&kinds);
        if let Some(folder) = now.and_then(Path::parent).filter(|folder| folder.is_dir()) {
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder.as_os_str()), None) {
                let _ = dialog.SetFolder(&item);
            }
        }
        dialog.Show(None).ok()?;
        owned(dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?).map(PathBuf::from)
    }
}

/// Opens a file with its usual program, or a folder in Explorer.
pub fn open(path: &Path) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_os_str()), None, None, SW_SHOWNORMAL);
    }
}

/// Shows a file, selected, in its folder.
pub fn reveal(path: &Path) {
    // Explorer wants the quotes around the path only, not around the whole switch.
    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

/// Adds Kaleido to, or takes it out of, the programs Windows starts at sign-in.
/// Started that way it goes straight to the tray.
pub fn start_with_windows(on: bool) {
    let (Ok(exe), None) = (std::env::current_exe(), other_home()) else { return };
    let command: Vec<u16> = format!("\"{}\" --hidden", exe.display()).encode_utf16().chain([0]).collect();
    let (run, name) = (w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"), w!("Kaleido"));
    unsafe {
        if on {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, run, name, REG_SZ.0, Some(command.as_ptr() as _), command.len() as u32 * 2);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, run, name);
        }
    }
}

/// Asks Windows to start Kaleido again, in the tray, if it crashes or hangs, or
/// when an installer had to close it. Windows does so only for a program that
/// had been running for a minute. Not after a restart of Windows: whether
/// Kaleido starts then is the user's own setting.
pub fn restart_if_it_dies() -> bool {
    unsafe { RegisterApplicationRestart(w!("--hidden"), RESTART_NO_REBOOT).is_ok() }
}

/// The system's default sound: a clip was saved.
pub fn beep() {
    unsafe {
        let _ = MessageBeep(MB_OK);
    }
}

/// A file's thumbnail from Windows, as RGBA pixels no larger than `width` by
/// `height`. `None` when Windows has none to give: a video in a codec it has no
/// decoder for, or a file that is still being written.
pub fn thumbnail(path: &Path, width: i32, height: i32) -> Option<(usize, usize, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let bitmap = item.GetImage(SIZE { cx: width, cy: height }, SIIGBF_THUMBNAILONLY).ok()?;
        let mut shape = BITMAP::default();
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut shape as *mut _ as _));
        let (w, h) = (shape.bmWidth, shape.bmHeight);
        // Ask for 32-bit pixels, top row first, whatever the bitmap is inside.
        let mut wanted = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut pixels = vec![0u8; (w.max(0) * h.max(0) * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let rows = GetDIBits(dc, bitmap, 0, h as u32, Some(pixels.as_mut_ptr() as _), &mut wanted, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        // Windows puts blue first, and its alpha means nothing for a video frame.
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        (w > 0 && rows == h).then_some((w as usize, h as usize, pixels))
    }
}

/// A program's icon, from its program file, as premultiplied RGBA pixels about
/// `size` large. `None` when Windows has none to give.
pub fn program_icon(program: &Path, size: i32) -> Option<(usize, usize, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(program.as_os_str()), None).ok()?;
        let bitmap = item.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let mut shape = BITMAP::default();
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut shape as *mut _ as _));
        let (w, h) = (shape.bmWidth, shape.bmHeight);
        let mut wanted = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut pixels = vec![0u8; (w.max(0) * h.max(0) * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let rows = GetDIBits(dc, bitmap, 0, h as u32, Some(pixels.as_mut_ptr() as _), &mut wanted, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        // An icon's see-through edges are usually premultiplied already; one
        // whose colour is brighter than its alpha anywhere is not, and is made so.
        if pixels.chunks_exact(4).any(|pixel| pixel[..3].iter().any(|&colour| colour > pixel[3])) {
            for pixel in pixels.chunks_exact_mut(4) {
                let alpha = pixel[3] as u32;
                for colour in &mut pixel[..3] {
                    *colour = (*colour as u32 * alpha / 255) as u8;
                }
            }
        }
        (w > 0 && rows == h).then_some((w as usize, h as usize, pixels))
    }
}

/// Places file paths on the Windows clipboard (`CF_HDROP`) so Ctrl+V pastes
/// clips or recordings straight into Discord, Slack, or Explorer.
pub fn copy_files_to_clipboard(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let mut wide: Vec<u16> = Vec::new();
    for path in paths {
        wide.extend(path.as_os_str().encode_wide());
        wide.push(0);
    }
    wide.push(0);
    let total = size_of::<DROPFILES>() + wide.len() * 2;
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            let _ = GlobalFree(Some(mem));
            let _ = CloseClipboard();
            return false;
        }
        *(ptr as *mut DROPFILES) = DROPFILES {
            pFiles: size_of::<DROPFILES>() as u32,
            pt: POINT::default(),
            fNC: false.into(),
            fWide: true.into(),
        };
        std::ptr::copy_nonoverlapping(wide.as_ptr(), (ptr as *mut u8).add(size_of::<DROPFILES>()) as *mut u16, wide.len());
        let _ = GlobalUnlock(mem);
        const CF_HDROP: u32 = 15;
        let ok = SetClipboardData(CF_HDROP, Some(HANDLE(mem.0))).is_ok();
        if !ok {
            let _ = GlobalFree(Some(mem));
        }
        let _ = CloseClipboard();
        ok
    }
}

/// Copies a saved screenshot image onto the Windows clipboard as a 32-bit DIB
/// (`CF_DIB`) so Ctrl+V pastes the picture inline in Discord or chat apps.
pub fn copy_image_to_clipboard(path: &Path) -> bool {
    let Some((w, h, bgra)) = kaleido_engine::read_picture_bgra(path) else { return false };
    copy_bgra_to_clipboard(w, h, &bgra)
}

/// Copies tightly packed RGBA8 pixels directly onto the Windows clipboard (`CF_DIB`).
pub fn copy_rgba_to_clipboard(width: u32, height: u32, rgba: &[u8]) -> bool {
    let needed = width as usize * height as usize * 4;
    if width == 0 || height == 0 || rgba.len() < needed {
        return false;
    }
    let mut bgra = vec![0u8; needed];
    for (dst, src) in bgra.chunks_exact_mut(4).zip(rgba[..needed].chunks_exact(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 255;
    }
    copy_bgra_to_clipboard(width, height, &bgra)
}

fn copy_bgra_to_clipboard(w: u32, h: u32, bgra: &[u8]) -> bool {
    let row = w as usize * 4;
    let total = size_of::<BITMAPINFOHEADER>() + bgra.len();
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, total) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            let _ = GlobalFree(Some(mem));
            let _ = CloseClipboard();
            return false;
        }
        *(ptr as *mut BITMAPINFOHEADER) = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: h as i32,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            biSizeImage: bgra.len() as u32,
            ..Default::default()
        };
        // Bottom-up DIB rows maximize compatibility across Discord, browsers and Paint.
        let pixels = (ptr as *mut u8).add(size_of::<BITMAPINFOHEADER>());
        for y in 0..h as usize {
            let src = &bgra[(h as usize - 1 - y) * row..(h as usize - y) * row];
            std::ptr::copy_nonoverlapping(src.as_ptr(), pixels.add(y * row), row);
        }
        let _ = GlobalUnlock(mem);
        const CF_DIB: u32 = 8;
        let ok = SetClipboardData(CF_DIB, Some(HANDLE(mem.0))).is_ok();
        if !ok {
            let _ = GlobalFree(Some(mem));
        }
        let _ = CloseClipboard();
        ok
    }
}

/// Copies Unicode text (`CF_UNICODETEXT`) onto the Windows clipboard (used for OCR).
pub fn copy_text_to_clipboard(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            let _ = GlobalFree(Some(mem));
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(mem);
        const CF_UNICODETEXT: u32 = 13;
        let ok = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))).is_ok();
        if !ok {
            let _ = GlobalFree(Some(mem));
        }
        let _ = CloseClipboard();
        ok
    }
}

/// Moves a file to the Recycle Bin, and says whether it went. Where there is no
/// bin (a network drive, a file too large for it) Windows asks the user itself
/// before it deletes for good.
pub fn recycle(path: &Path) -> bool {
    // A list of names, ended by an empty one.
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_WANTNUKEWARNING;
    let mut job = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: PCWSTR(from.as_ptr()), fFlags: flags.0 as u16, ..Default::default() };
    unsafe { SHFileOperationW(&mut job) == 0 && !job.fAnyOperationsAborted.as_bool() && !path.exists() }
}

/// How many bytes are free on the drive a folder is on.
pub fn free_space(folder: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder.as_os_str()), Some(&mut free), None, None).ok()? };
    Some(free)
}

/// How busy the processor and the graphics card have been since this was last
/// asked, in percent: `(processor, graphics card)`. `None` the first time, and
/// for a graphics card Windows does not count. With two graphics cards, the busier.
pub fn load() -> (Option<f32>, Option<f32>) {
    type Ticks = (u64, u64);
    type Query = (usize, usize);
    static BEFORE: std::sync::Mutex<(Option<Ticks>, Option<Query>)> = std::sync::Mutex::new((None, None));
    let mut before = BEFORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let cpu = processor_times().and_then(|now| {
        let was = before.0.replace(now)?;
        let (busy, all) = (now.0.saturating_sub(was.0), now.1.saturating_sub(was.1));
        (all > 0).then(|| (100.0 * busy as f32 / all as f32).min(100.0))
    });
    if before.1.is_none() {
        before.1 = graphics_query();
    }
    (cpu, before.1.and_then(|(query, counter)| graphics_busy(query, counter)))
}

fn processor_times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
    let ticks = |time: FILETIME| (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64;
    let all = ticks(kernel) + ticks(user);
    Some((all.saturating_sub(ticks(idle)), all))
}

/// The query for every 3D engine's use, kept as numbers so it can sit in a static.
fn graphics_query() -> Option<(usize, usize)> {
    let (mut query, mut counter) = (PDH_HQUERY::default(), PDH_HCOUNTER::default());
    unsafe {
        if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
            return None;
        }
        if PdhAddEnglishCounterW(query, w!(r"\GPU Engine(*engtype_3D)\Utilization Percentage"), 0, &mut counter) != 0 {
            PdhCloseQuery(query);
            return None;
        }
        PdhCollectQueryData(query);
    }
    Some((query.0 as usize, counter.0 as usize))
}

/// The 3D engines' use summed per graphics card, as Task Manager shows it, of the busiest card.
fn graphics_busy(query: usize, counter: usize) -> Option<f32> {
    let (query, counter) = (PDH_HQUERY(query as _), PDH_HCOUNTER(counter as _));
    unsafe {
        if PdhCollectQueryData(query) != 0 {
            return None;
        }
        let (mut size, mut count) = (0u32, 0u32);
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None) != PDH_MORE_DATA {
            return None;
        }
        let mut buffer = vec![0u64; size as usize / 8 + 1];
        let items = buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items)) != 0 {
            return None;
        }
        let mut cards = std::collections::HashMap::<String, f64>::new();
        for item in std::slice::from_raw_parts(items, count as usize).iter().filter(|item| item.FmtValue.CStatus <= 1) {
            let name = item.szName.to_string().unwrap_or_default();
            let card = name.split("luid_").nth(1).and_then(|rest| rest.split("_phys").next()).unwrap_or_default().to_owned();
            *cards.entry(card).or_default() += item.FmtValue.Anonymous.doubleValue;
        }
        cards.into_values().reduce(f64::max).map(|busy| busy.min(100.0) as f32)
    }
}

/// A file's time as the clock on the wall had it: year, month, day, hour, minute.
pub fn local(time: SystemTime) -> (u16, u16, u16, u16, u16) {
    // Windows counts 100 ns steps from the year 1601.
    let since_1970 = time.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let ticks = (since_1970.as_secs() + 11_644_473_600) * 10_000_000 + since_1970.subsec_nanos() as u64 / 100;
    let file_time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file_time, &mut utc);
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut here).is_err() {
            here = utc;
        }
    }
    (here.wYear, here.wMonth, here.wDay, here.wHour, here.wMinute)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_popped_controls_stay_on_a_display() {
        let left = [-1920, 0, 0, 1040];
        let main = [0, 0, 2560, 1400];
        let displays = [left, main];
        let size = [624, 261];
        assert_eq!(spot(Some([-1800, 300]), size, &displays, main), [-1800, 300], "wholly on a display: left where it was");
        assert_eq!(spot(Some([-500, 600]), size, &displays, main), [-624, 600], "mostly on the left display: moved wholly onto it");
        assert_eq!(spot(Some([-100, 900]), size, &displays, main), [0, 900], "mostly on the main display: moved onto that");
        assert_eq!(spot(Some([5000, 300]), size, &displays, main), [1912, 1115], "on no display, as when one is unplugged: the home corner");
        assert_eq!(spot(None, size, &displays, left), [-648, 755], "nowhere yet: the corner of the main window's display");
        assert_eq!(spot(Some([10, 10]), [3000, 2000], &[main], main), [0, 0], "larger than the display: its top left on it");
    }

    #[test]
    fn the_popped_controls_follow_the_pointer() {
        let from = [100, 200, 1200, 248];
        let line = [[600, 44]];
        let all = [true; 4];
        let right = [false, false, true, false];
        assert_eq!(dragged(from, all, [-30, 15], &line), [70, 215, 1170, 263], "held anywhere but an edge: moved, its size kept");
        assert_eq!(dragged(from, right, [-200, 99], &line), [100, 200, 1000, 248], "by the right side: only narrower or wider");
        assert_eq!(dragged(from, right, [-900, 0], &line), [100, 200, 700, 248], "never narrower than it can be");
        assert_eq!(dragged(from, [true, true, false, false], [50, -120], &line), [150, 80, 1200, 248], "by the top left corner");
        assert_eq!(dragged(from, [true, false, false, false], [1000, 0], &line), [600, 200, 1200, 248], "the left side stops where the right one keeps it");
        assert_eq!(dragged(from, [false, true, false, false], [0, 30], &line), [100, 204, 1200, 248], "the top stops short of the least height");

        let both = [[600, 44], [380, 174]];
        let stacked = [500, 300, 916, 474];
        let bottom = [false, false, false, true];
        assert_eq!(dragged(stacked, bottom, [0, -120], &both), stacked, "too narrow for one line: it stays tall enough to stack");
        assert_eq!(dragged(stacked, right, [-30, 0], &both), [500, 300, 886, 474], "stacked, it can be narrower than the line");
        assert_eq!(dragged(stacked, [false, false, true, true], [600, -120], &both), [500, 300, 1516, 354], "wide enough, it can be as short as a line");
    }

    #[test]
    fn the_processor_load_is_a_share_of_its_time() {
        load();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let (cpu, gpu) = load();
        assert!(cpu.is_some_and(|cpu| (0.0..=100.0).contains(&cpu)), "{cpu:?}");
        assert!(gpu.is_none_or(|gpu| (0.0..=100.0).contains(&gpu)), "{gpu:?}");
    }

    #[test]
    fn rect_covered_by_detects_fullscreen_and_border_tolerance() {
        assert!(rect_covered_by([100, 100, 1500, 900], [0, 0, 1920, 1080]));
        assert!(rect_covered_by([-8, -8, 1928, 1088], [0, 0, 1920, 1080]));
        assert!(!rect_covered_by([1920, 0, 3840, 1080], [0, 0, 1920, 1080]));
        assert!(!rect_covered_by([0, 0, 1920, 1080], [100, 100, 1800, 900]));
    }

    #[test]
    fn windows_is_told_how_to_restart_kaleido() {
        use windows::Win32::System::{Recovery::GetApplicationRestartSettings, Threading::GetCurrentProcess};
        assert!(restart_if_it_dies());
        let (mut command, mut length, mut flags) = ([0u16; 64], 64, 0);
        unsafe { GetApplicationRestartSettings(GetCurrentProcess(), Some(PWSTR(command.as_mut_ptr())), &mut length, Some(&mut flags)).unwrap() };
        assert_eq!(String::from_utf16_lossy(&command[..length as usize]).trim_end_matches('\0'), "--hidden");
        assert_eq!(flags, RESTART_NO_REBOOT.0);
    }

    #[test]
    fn a_file_time_becomes_a_local_date() {
        // Noon UTC is the same day everywhere from UTC-11 to UTC+11.
        let noon = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_794_657_600); // 2026-11-14 12:00 UTC
        let (year, month, day, ..) = local(noon);
        assert_eq!((year, month, day), (2026, 11, 14));
    }

    /// Needs the files the engine's hardware tests leave in target\hardware-test,
    /// and puts one small file in the Recycle Bin:
    /// cargo test -p kaleido windows_gives -- --ignored --nocapture
    #[test]
    #[ignore]
    fn windows_gives_thumbnails_and_takes_files_to_the_bin() {
        let made = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target\\hardware-test");
        let mut seen = 0;
        for file in std::fs::read_dir(&made).expect("run the engine's hardware tests first").flatten() {
            let found = thumbnail(&file.path(), 384, 216);
            println!("{}: {:?}", file.file_name().to_string_lossy(), found.as_ref().map(|(w, h, _)| (w, h)));
            // Windows has none for a codec it cannot decode (HEVC, on many PCs).
            let Some((w, h, pixels)) = found else { continue };
            assert!(w <= 384 && h <= 216 && pixels.len() == w * h * 4);
            // A real picture, not one flat colour.
            assert!(pixels.chunks_exact(4).any(|pixel| pixel[..3] != pixels[..3]));
            seen += 1;
        }
        assert!(seen >= 1, "Windows gave no thumbnail at all, not even of the screenshot");
        assert!(free_space(&made).is_some_and(|free| free > 0));

        let scrap = std::env::temp_dir().join(format!("kaleido-recycle-test-{}.txt", std::process::id()));
        std::fs::write(&scrap, "made by a Kaleido test").unwrap();
        assert!(recycle(&scrap));
        assert!(!scrap.exists());
        assert!(!recycle(&scrap), "a file that is not there cannot be moved");
    }
}