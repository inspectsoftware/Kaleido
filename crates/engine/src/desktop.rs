//! What the engine asks Windows about the desktop: which program is in front and
//! where its window is, a program's proper name, and writing a picture file.
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, E_FAIL, GENERIC_WRITE, HWND, LPARAM, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
            Imaging::*,
        },
        Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
            Threading::{GetCurrentThread, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetThreadPriority, THREAD_PRIORITY_HIGHEST},
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_TOOLWINDOW,
        },
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR, Result},
};

/// Puts the calling thread ahead of ordinary work. Capture, the encoder and sound
/// each need a little CPU at exact moments; a game or a build that takes every
/// core must not make them late. They do little, so nothing else is held up.
pub fn ahead_of_others() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
}

/// The text in a window's title bar.
pub fn window_title(handle: isize) -> String {
    let mut text = [0u16; 256];
    let length = unsafe { GetWindowTextW(HWND(handle as _), &mut text) };
    String::from_utf16_lossy(&text[..length.max(0) as usize]).trim().to_owned()
}

/// The windows a user would call open: on screen, with a title, belonging to
/// another program. Each with its handle and its size.
pub fn windows() -> Vec<(isize, String, u32, u32)> {
    unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<HWND>)).push(window) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut all as *mut _ as isize));
    }
    let open = |window: &HWND| unsafe {
        let window = *window;
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        // Windows keeps some windows "cloaked": there, but not shown (other desktops, idle apps).
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
        let mut class = [0u16; 64];
        let length = GetClassNameW(window, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        let shown = IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() && cloaked == 0;
        let own = GetWindow(window, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()) || GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        if !shown || own || pid == std::process::id() || ["Progman", "WorkerW", "Shell_TrayWnd"].contains(&class.as_str()) {
            return None;
        }
        let title = window_title(window.0 as isize);
        let mut area = RECT::default();
        if DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, &mut area as *mut _ as _, size_of::<RECT>() as u32).is_err() {
            GetWindowRect(window, &mut area).ok()?;
        }
        let (width, height) = ((area.right - area.left).max(0) as u32, (area.bottom - area.top).max(0) as u32);
        (!title.is_empty() && width >= 64 && height >= 64).then_some((window.0 as isize, title, width, height))
    };
    all.iter().filter_map(open).collect()
}

/// The window the user is working in.
#[derive(Clone, Debug, PartialEq)]
pub struct Foreground {
    /// The program's name, fit for a folder or file name: "Counter-Strike 2".
    pub name: String,
    /// Its program file's name without ".exe", in small letters: "cs2".
    pub program: String,
    /// Its process, to ask later whether it is still running.
    pub pid: u32,
    /// The window covers its whole display, as games do.
    pub fullscreen: bool,
}

/// Whether a process is still running.
pub fn running(pid: u32) -> bool {
    program_path(pid).is_some()
}

/// Where a process's program file is.
pub fn program_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut path, mut length) = ([0u16; 1024], 1024);
        let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        named.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(&path[..length as usize])))
    }
}

/// The window in front and its program file's name without ".exe", in small
/// letters. Not when that is Kaleido's own.
pub(crate) fn front_window() -> Option<(isize, String)> {
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if window.is_invalid() || pid == 0 || pid == std::process::id() {
            return None;
        }
        let program = program_path(pid)?.file_stem()?.to_string_lossy().to_lowercase();
        Some((window.0 as isize, program))
    }
}

/// The open window of a program, by its file name or the start of it, in
/// small letters: the one nearest the front, if it has several, leaving out
/// the windows in `skip`.
pub(crate) fn window_of(name: &str, skip: &[isize]) -> Option<(isize, String)> {
    windows().into_iter().filter(|(handle, ..)| !skip.contains(handle)).find_map(|(handle, ..)| {
        let program = program_of(handle)?;
        program.starts_with(name).then_some((handle, program))
    })
}

/// A window's program file name without ".exe", in small letters.
pub(crate) fn program_of(handle: isize) -> Option<String> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(HWND(handle as _), Some(&mut pid)) };
    Some(program_path(pid)?.file_stem()?.to_string_lossy().to_lowercase())
}

/// The display a window is on, by where its middle is, counted as `Target::Display` counts them.
pub(crate) fn display_of(handle: isize) -> Option<usize> {
    let mut at = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(HWND(handle as _), DWMWA_EXTENDED_FRAME_BOUNDS, &mut at as *mut _ as _, size_of::<RECT>() as u32).is_err() {
            GetWindowRect(HWND(handle as _), &mut at).ok()?;
        }
    }
    let (x, y) = ((at.left + at.right) / 2, (at.top + at.bottom) / 2);
    crate::capture::displays().ok()?.iter().position(|display| x >= display.area[0] && x < display.area[2] && y >= display.area[1] && y < display.area[3])
}

/// The programs with a window on the display at `area` (left, top, right,
/// bottom): the window's middle is on it. Each once, in small letters.
pub(crate) fn programs_on(area: [i32; 4]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (handle, ..) in windows() {
        let mut at = RECT::default();
        unsafe {
            if DwmGetWindowAttribute(HWND(handle as _), DWMWA_EXTENDED_FRAME_BOUNDS, &mut at as *mut _ as _, size_of::<RECT>() as u32).is_err() && GetWindowRect(HWND(handle as _), &mut at).is_err() {
                continue;
            }
        }
        let (x, y) = ((at.left + at.right) / 2, (at.top + at.bottom) / 2);
        if x >= area[0] && x < area[2] && y >= area[1] && y < area[3] {
            if let Some(program) = program_of(handle).filter(|program| !found.contains(program)) {
                found.push(program);
            }
        }
    }
    found
}

/// The programs whose sound goes with a source: a window's own program, or
/// every program with a window on the display (or the part of it).
pub(crate) fn programs_of(target: crate::Target) -> Vec<String> {
    match target {
        crate::Target::Window(handle) => program_of(handle).into_iter().collect(),
        crate::Target::Display(at) | crate::Target::Region(at, _) => crate::capture::displays().ok().and_then(|all| all.get(at).map(|display| display.area)).map(programs_on).unwrap_or_default(),
        crate::Target::Camera(_) => Vec::new(),
    }
}

/// A window that can be shown, as the output window's switcher lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenWindow {
    pub handle: isize,
    pub title: String,
    /// Its program file's name without ".exe", in small letters: "discord".
    pub program: String,
    /// The program's own name: "Discord". Its file's name where it carries none.
    pub name: String,
    /// Where its program file is, for its icon.
    pub path: Option<PathBuf>,
}

/// Program names already read from their files. Reading one opens the file,
/// and the switcher lists every window each time it opens.
static NAMES: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, String>>> = std::sync::Mutex::new(None);

fn cached_name(path: &Path, stem: &str) -> String {
    NAMES.lock().unwrap().get_or_insert_default().entry(path.to_path_buf()).or_insert_with(|| product_name(path).unwrap_or_else(|| stem.to_owned())).clone()
}

/// The windows that can be shown, the one nearest the front first: on screen,
/// not minimised, not Kaleido's own. Front to back is also most recently
/// used first, as Alt + Tab lists them.
pub fn open_windows() -> Vec<OpenWindow> {
    windows()
        .into_iter()
        .filter_map(|(handle, title, ..)| {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(HWND(handle as _), Some(&mut pid)) };
            let path = program_path(pid)?;
            let stem = path.file_stem()?.to_string_lossy().into_owned();
            let name = cached_name(&path, &stem);
            Some(OpenWindow { handle, title, program: stem.to_lowercase(), name, path: Some(path) })
        })
        .collect()
}

/// Whether a window is still there.
pub(crate) fn is_window(handle: isize) -> bool {
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(HWND(handle as _))).as_bool() }
}

/// Reads a saved image (PNG, JPEG, BMP, GIF) to tightly packed BGRA32 rows using WIC.
pub fn read_picture_bgra(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnLoad).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let conv = factory.CreateFormatConverter().ok()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let (mut w, mut h) = (0, 0);
        conv.GetSize(&mut w, &mut h).ok()?;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut bgra).ok()?;
        Some((w, h, bgra))
    }
}

/// The program in front, unless that is the desktop itself or Kaleido.
pub fn foreground() -> Option<Foreground> {
    foreground_area().map(|(front, _)| front)
}

/// The same, with where its window is on the desktop, without its shadow.
pub(crate) fn foreground_area() -> Option<(Foreground, RECT)> {
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if window.is_invalid() || pid == 0 || pid == std::process::id() {
            return None;
        }
        let path = program_path(pid)?;
        let stem = path.file_stem()?.to_string_lossy().into_owned();
        // The desktop, the taskbar and the Start menu are not "a program in front".
        if ["explorer", "searchhost", "shellexperiencehost", "startmenuexperiencehost", "lockapp"].contains(&stem.to_lowercase().as_str()) {
            return None;
        }
        let mut area = RECT::default();
        if DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, &mut area as *mut _ as _, size_of::<RECT>() as u32).is_err() {
            GetWindowRect(window, &mut area).ok()?;
        }
        let mut display = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut display);
        let whole = display.rcMonitor;
        let fullscreen = whole.right > whole.left && area.left <= whole.left && area.top <= whole.top && area.right >= whole.right && area.bottom >= whole.bottom;
        let name = cached_name(&path, &stem);
        Some((Foreground { name: file_name(&name), program: stem.to_lowercase(), pid, fullscreen }, area))
    }
}

/// Programs that play protected video, by their program file's name in small
/// letters, with the name their users know them by. A store app's window
/// belongs to "applicationframehost": its title is its name.
const PLAYERS: [(&str, &str); 11] = [
    ("chrome", "Chrome"),
    ("msedge", "Edge"),
    ("firefox", "Firefox"),
    ("opera", "Opera"),
    ("brave", "Brave"),
    ("vivaldi", "Vivaldi"),
    ("spotify", "Spotify"),
    ("netflix", "Netflix"),
    ("wmplayer", "Windows Media Player"),
    ("microsoft.media.player", "Media Player"),
    ("applicationframehost", ""),
];

/// A window that may be showing protected video.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Showing {
    /// Its program file's name without ".exe", in small letters.
    pub program: String,
    /// The program's own name, where it has been read.
    pub name: String,
    pub title: String,
}

impl Showing {
    /// What to call it if it plays protected video: `None` if it is not known to.
    fn player(&self) -> Option<String> {
        let (_, known) = PLAYERS.iter().find(|(program, _)| *program == self.program)?;
        Some(if known.is_empty() { self.title.clone() } else { known.to_string() }).filter(|name| !name.is_empty())
    }
}

/// Which program is most likely showing the protected video Windows blacked out,
/// from the program in front and the windows on screen, topmost first. A browser
/// or player in front is the best guess; then the topmost one on screen; then
/// whatever is in front. `None` when nothing can be told.
pub(crate) fn protected_by(front: Option<&Showing>, open: &[Showing]) -> Option<String> {
    front
        .and_then(Showing::player)
        .or_else(|| open.iter().find_map(Showing::player))
        .or_else(|| front.map(|front| if front.name.is_empty() { front.program.clone() } else { front.name.clone() }).filter(|name| !name.is_empty()))
}

/// Whether a window on screen keeps itself out of capture (Kaleido's own mark
/// and overlay, a password manager, some chat apps). Desktop Duplication blacks
/// such a window out and reports it exactly as it reports protected video.
fn kept_out_of_capture_on_screen() -> bool {
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        unsafe {
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
            let mut affinity = 0u32;
            let shown = IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() && cloaked == 0;
            if shown && windows::Win32::UI::WindowsAndMessaging::GetWindowDisplayAffinity(window, &mut affinity).is_ok() && affinity != 0 {
                *(found.0 as *mut bool) = true;
                return false.into();
            }
            true.into()
        }
    }
    let mut found = false;
    unsafe {
        let _ = EnumWindows(Some(look), LPARAM(&mut found as *mut _ as isize));
    }
    found
}

/// Asks Windows which program is most likely showing protected video. `Err`
/// when a window kept out of capture explains the blacking out instead.
fn look_for_protected() -> std::result::Result<Option<String>, ()> {
    if kept_out_of_capture_on_screen() {
        return Err(());
    }
    Ok(look_for_protected_video())
}

fn look_for_protected_video() -> Option<String> {
    let program = |handle: isize| unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(HWND(handle as _), Some(&mut pid));
        program_path(pid).and_then(|path| Some(path.file_stem()?.to_string_lossy().to_lowercase()))
    };
    let front = foreground().map(|front| {
        let handle = unsafe { GetForegroundWindow() }.0 as isize;
        Showing { program: front.program, name: front.name, title: window_title(handle) }
    });
    let open: Vec<Showing> = windows().into_iter().filter_map(|(handle, title, ..)| Some(Showing { program: program(handle)?, name: String::new(), title })).collect();
    protected_by(front.as_ref(), &open)
}

/// Follows protected video being blacked out, and names the program showing it.
#[derive(Default)]
pub(crate) struct Masker {
    name: Option<String>,
    /// The blacking out is a window kept out of capture, not protected video.
    explained: bool,
    asked: Option<std::sync::mpsc::Receiver<std::result::Result<Option<String>, ()>>>,
}

impl Masker {
    /// While `masked`: the program showing the protected video, "" if it cannot
    /// be told, `None` until the lookup is done. The lookup asks about every
    /// window on screen, which a capture thread at 240 fps has no time for, so
    /// it runs on a thread of its own, once each time the masking starts.
    pub fn follow(&mut self, masked: bool) -> Option<String> {
        if !masked {
            *self = Self::default();
            return None;
        }
        if self.explained {
            return None;
        }
        if self.name.is_none() {
            match &self.asked {
                None => {
                    let (answer, asked) = std::sync::mpsc::channel();
                    self.asked = Some(asked);
                    let _ = std::thread::Builder::new().name("kaleido-protected".into()).spawn(move || answer.send(look_for_protected()));
                }
                Some(asked) => match asked.try_recv() {
                    Ok(Ok(name)) => self.name = Some(name.unwrap_or_default()),
                    Ok(Err(())) => self.explained = true,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => self.name = Some(String::new()),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                },
            }
        }
        self.name.clone()
    }
}

/// The product name a program file carries, such as "Counter-Strike 2" for cs2.exe.
fn product_name(program: &Path) -> Option<String> {
    unsafe {
        let file = HSTRING::from(program.as_os_str());
        let size = GetFileVersionInfoSizeW(&file, None);
        let mut info = vec![0u8; size as usize];
        GetFileVersionInfoW(&file, None, size, info.as_mut_ptr() as _).ok()?;
        // The name is stored per language: ask which languages there are, take the first.
        let (mut found, mut length) = (std::ptr::null_mut(), 0);
        VerQueryValueW(info.as_ptr() as _, windows::core::w!("\\VarFileInfo\\Translation"), &mut found, &mut length).ok().ok()?;
        if length < 4 {
            return None;
        }
        let language = std::slice::from_raw_parts(found as *const u16, 2);
        let key = HSTRING::from(format!("\\StringFileInfo\\{:04x}{:04x}\\ProductName", language[0], language[1]));
        VerQueryValueW(info.as_ptr() as _, &key, &mut found, &mut length).ok().ok()?;
        let name = PCWSTR(found as _).to_string().ok()?.trim().to_owned();
        // Windows' own programs all say "Microsoft Windows Operating System".
        (!name.is_empty() && !name.contains("Operating System")).then_some(name)
    }
}

/// A name made safe for a folder or a file: no characters Windows forbids, not
/// too long, no dot or space at the end.
pub fn file_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
    let short: String = clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    let trimmed = short.trim_end_matches(['.', ' ']).to_owned();
    if trimmed.is_empty() { "Unnamed".to_owned() } else { trimmed }
}

/// Where Kaleido's own thumbnail of a file is kept: in `folder`, under the
/// file's name with ".jpg" added.
pub fn thumbnail_file(folder: &Path, of: &Path) -> PathBuf {
    let mut name = of.file_name().unwrap_or_default().to_owned();
    name.push(".jpg");
    folder.join(name)
}

/// Keeps a small picture as the thumbnail of the file `of`. Best effort: a
/// file without one still shows in the library, with Windows' thumbnail or none.
pub fn keep_thumbnail(folder: &Path, of: &Path, (width, height, rgba): &(u32, u32, Vec<u8>)) {
    let _ = std::fs::create_dir_all(folder);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let _ = save_picture(&thumbnail_file(folder, of), *width, *height, rgba, true);
}

/// Deletes what is kept beside a file that has itself been deleted.
pub fn forget(folder: &Path, of: &Path) {
    let _ = std::fs::remove_file(thumbnail_file(folder, of));
    let _ = std::fs::remove_file(marks_file(folder, of));
}

/// Where a file's bookmarks are kept: beside its thumbnail.
fn marks_file(folder: &Path, of: &Path) -> PathBuf {
    thumbnail_file(folder, of).with_extension("marks")
}

/// Keeps the bookmarks set while the file `of` was made: times in the file, in
/// 100 ns steps, written as one count of milliseconds a line.
pub fn keep_marks(folder: &Path, of: &Path, marks: &[i64]) {
    if marks.is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(folder);
    let lines: Vec<String> = marks.iter().map(|mark| (mark / 10_000).to_string()).collect();
    let _ = std::fs::write(marks_file(folder, of), lines.join("\n"));
}

/// The bookmarks set while a file was made, as times in the file. Reads Kaleido's
/// sidecar `.marks` file first and falls back to embedded MP4 `udta/chpl` chapters
/// so bookmarks survive moving the video to another folder or PC.
pub fn marks(folder: &Path, of: &Path) -> Vec<Duration> {
    let kept = std::fs::read_to_string(marks_file(folder, of)).unwrap_or_default();
    let sidecar: Vec<Duration> = kept.lines().filter_map(|line| line.trim().parse().ok()).map(Duration::from_millis).collect();
    if !sidecar.is_empty() {
        return sidecar;
    }
    if of.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("mkv") || e.eq_ignore_ascii_case("webm")) {
        return crate::probe::read_mkv_chapters(of);
    }
    crate::probe::read_mp4_chapters(of)
}

/// Formats bookmarks as a CMX 3600 EDL with Resolve/Premiere marker comments.
pub fn format_edl(title: &str, fps: f32, marks: &[Duration]) -> String {
    let rate = if fps >= 1.0 && fps.is_finite() { fps.round() as u64 } else { 60 };
    let tc = |frames: u64| {
        let f = frames % rate;
        let total_s = frames / rate;
        let s = total_s % 60;
        let m = (total_s / 60) % 60;
        let h = total_s / 3600;
        format!("{h:02}:{m:02}:{s:02}:{f:02}")
    };
    let clean_title: String = title.chars().filter(|c| !c.is_control()).collect();
    let mut out = format!("TITLE: {}\nFCM: NON-DROP FRAME\n\n", if clean_title.is_empty() { "Kaleido" } else { clean_title.as_str() });
    for (i, mark) in marks.iter().enumerate() {
        let start = (mark.as_secs_f64() * rate as f64).round() as u64;
        let end = start + 1;
        let a = tc(start);
        let b = tc(end);
        let n = i + 1;
        out.push_str(&format!("{n:03}  001      V     C        {a} {b} {a} {b}\n|C:ResolveColorBlue |M:Bookmark {n} |D:1\n\n"));
    }
    out
}

/// Writes bookmarks to a CMX 3600 `.edl` file importable by DaVinci Resolve and Premiere Pro.
pub fn export_edl(path: &Path, title: &str, fps: f32, marks: &[Duration]) -> std::io::Result<()> {
    std::fs::write(path, format_edl(title, fps, marks))
}

/// Writes tightly packed RGBA pixels as a PNG or a JPEG, with Windows' own codecs.
pub fn save_picture(path: &Path, width: u32, height: u32, rgba: &[u8], jpeg: bool) -> Result<()> {
    // Both formats take 24-bit BGR; neither would keep the alpha, which is all 255.
    let bgr: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0)?;
        let container = if jpeg { GUID_ContainerFormatJpeg } else { GUID_ContainerFormatPng };
        let encoder = factory.CreateEncoder(&container, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or(E_FAIL)?;
        frame.Initialize(None)?;
        frame.SetSize(width, height)?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut format)?;
        if format != GUID_WICPixelFormat24bppBGR {
            return Err(E_FAIL.into());
        }
        frame.WritePixels(height, width * 3, &bgr)?;
        frame.Commit()?;
        encoder.Commit()
    }
}

/// Writes tightly packed 16-bit-per-channel RGBA pixels (`[R, G, B, A]` in 0..=65535)
/// as a lossless 64-bit PNG, preserving full 10-bit HDR10 PQ precision.
pub fn save_picture_hdr16(path: &Path, width: u32, height: u32, rgba16: &[u16]) -> Result<()> {
    let bytes = unsafe { std::slice::from_raw_parts(rgba16.as_ptr() as *const u8, rgba16.len() * 2) };
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0)?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or(E_FAIL)?;
        frame.Initialize(None)?;
        frame.SetSize(width, height)?;
        let mut format = GUID_WICPixelFormat64bppRGBA;
        frame.SetPixelFormat(&mut format)?;
        if format != GUID_WICPixelFormat64bppRGBA {
            return Err(E_FAIL.into());
        }
        frame.WritePixels(height, width * 8, bytes)?;
        frame.Commit()?;
        encoder.Commit()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bookmarks_are_kept_beside_the_thumbnail_and_read_back() {
        let folder = std::env::temp_dir().join(format!("kaleido-marks-test-{}", std::process::id()));
        let film = std::path::Path::new("D:\\Videos\\Starfall\\Starfall Clip 2026-11-14 20-15-02.mp4");
        assert_eq!(super::thumbnail_file(&folder, film), folder.join("Starfall Clip 2026-11-14 20-15-02.mp4.jpg"));
        assert!(super::marks(&folder, film).is_empty(), "a file without bookmarks has none");
        super::keep_marks(&folder, film, &[25_000_000, 615_000_000]);
        assert_eq!(super::marks(&folder, film), [std::time::Duration::from_millis(2500), std::time::Duration::from_millis(61_500)]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn protected_video_is_put_down_to_the_likeliest_program() {
        use super::{Showing, protected_by};
        let window = |program: &str, name: &str, title: &str| Showing { program: program.into(), name: name.into(), title: title.into() };
        let opera = window("opera", "Opera Internet Browser", "Netflix - Opera");
        let discord = window("discord", "Discord", "Discord");
        let game = window("cs2", "Counter-Strike 2", "Counter-Strike 2");
        assert_eq!(protected_by(Some(&opera), &[]).as_deref(), Some("Opera"), "a browser in front, by its short name");
        assert_eq!(protected_by(Some(&discord), &[discord.clone(), opera.clone()]).as_deref(), Some("Opera"), "a browser on screen beats a chat in front");
        let chrome = window("chrome", "", "Spotify - Google Chrome");
        assert_eq!(protected_by(None, &[chrome, opera.clone()]).as_deref(), Some("Chrome"), "the topmost browser on screen");
        assert_eq!(protected_by(Some(&game), &[game.clone()]).as_deref(), Some("Counter-Strike 2"), "with no browser or player, the program in front");
        let store = window("applicationframehost", "", "Netflix");
        assert_eq!(protected_by(Some(&store), &[]).as_deref(), Some("Netflix"), "a store app by its window's title");
        assert_eq!(protected_by(None, &[game]), None, "nothing to go by");
        assert_eq!(protected_by(Some(&window("unknown", "", "")), &[]).as_deref(), Some("unknown"), "a program without a name, by its file");
    }

    #[test]
    fn the_name_is_looked_up_once_each_time_the_masking_starts() {
        let mut masker = super::Masker::default();
        assert_eq!(masker.follow(false), None);
        let patience = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let named = loop {
            if let Some(name) = masker.follow(true) {
                break name;
            }
            assert!(std::time::Instant::now() < patience, "the lookup never answered");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(masker.follow(true), Some(named), "the name stays while the masking lasts");
        assert_eq!(masker.follow(false), None, "and goes with it");
        assert!(masker.asked.is_none() && masker.name.is_none(), "the next masking looks again");
    }

    #[test]
    fn names_are_made_safe_for_files() {
        assert_eq!(super::file_name("Half-Life 2: Episode One"), "Half-Life 2 Episode One");
        assert_eq!(super::file_name("  What?  \t Why*  "), "What Why");
        assert_eq!(super::file_name("Ends with dots..."), "Ends with dots");
        assert_eq!(super::file_name("<>|"), "Unnamed");
        assert_eq!(super::file_name(&"x".repeat(100)).len(), 60);
    }

    #[test]
    fn edl_formats_cmx3600_markers_with_smpte_timecodes() {
        let edl = super::format_edl("Starfall Match", 60.0, &[std::time::Duration::from_millis(12_500), std::time::Duration::from_secs(3661)]);
        assert!(edl.starts_with("TITLE: Starfall Match\nFCM: NON-DROP FRAME\n"));
        assert!(edl.contains("001  001      V     C        00:00:12:30 00:00:12:31 00:00:12:30 00:00:12:31"));
        assert!(edl.contains("|C:ResolveColorBlue |M:Bookmark 1 |D:1"));
        assert!(edl.contains("002  001      V     C        01:01:01:00 01:01:01:01 01:01:01:00 01:01:01:01"));
        assert!(edl.contains("|C:ResolveColorBlue |M:Bookmark 2 |D:1"));
    }
}
