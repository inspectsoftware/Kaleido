//! Kaleido Suite, the editor installed as a program of its own: finding it,
//! starting it, handing it files, and saying so when it is not there.
use crate::{kit::*, state::{Action, State}};
use eframe::egui::*;
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT,
            Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
        },
        UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA},
    },
    core::{HSTRING, w},
};

const SUITE_APPID: &str = "{9D2E4EA7-07F4-4A83-B08B-2CD528374DB0}";
const RELEASES: &str = "https://github.com/inspectsoftware/Kaleido-Suite/releases/latest";
const COPYDATA_PATHS: usize = 0x4B53_0001;
const EXE: &str = "KaleidoSuite.exe";
const MAX_UNITS: usize = 32 * 1024;
const MAX_COMMAND_LINE: usize = 30_000;

pub enum Opened {
    Handed,
    Started,
    Missing,
    Failed(String),
}

/// Hands `paths` to a running Kaleido Suite, or starts it with them; with no
/// paths, Suite only comes to the front. A run with `KALEIDO_DATA` set looks only
/// for a test Suite and starts only the one `KALEIDO_SUITE_EXE` names.
pub fn open(paths: &[PathBuf]) -> Opened {
    let test = std::env::var_os("KALEIDO_DATA").map(PathBuf::from);
    let class = if test.is_some() { "KaleidoSuiteHostTest" } else { "KaleidoSuiteHost" };
    let installed: Vec<PathBuf> = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().filter_map(install_location).collect();
    let local_appdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let exe = pick_exe(test.is_some(), std::env::var_os("KALEIDO_SUITE_EXE").map(PathBuf::from), &installed, local_appdata.as_deref(), Path::is_file);
    open_with(class, exe.as_deref(), test.map(|data| data.join("Suite")).as_deref(), paths)
}

fn open_with(class: &str, exe: Option<&Path>, suite_data: Option<&Path>, paths: &[PathBuf]) -> Opened {
    if let Some(host) = find(class) {
        return if hand(host, paths) { Opened::Handed } else { Opened::Failed("Kaleido Suite did not answer".into()) };
    }
    let Some(exe) = exe else { return Opened::Missing };
    let many = paths.iter().map(|path| path.as_os_str().len() + 3).sum::<usize>() > MAX_COMMAND_LINE;
    let mut command = Command::new(exe);
    command.current_dir(exe.parent().unwrap_or(Path::new(".")));
    if let Some(data) = suite_data {
        command.env("KALEIDO_SUITE_DATA", data);
    }
    if !many {
        command.args(paths);
    }
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    if let Err(why) = command.spawn() {
        return Opened::Failed(format!("Kaleido Suite did not start: {why}"));
    }
    if many {
        let (class, paths) = (class.to_owned(), paths.to_vec());
        std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until {
                if let Some(host) = find(&class) {
                    hand(host, &paths);
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    }
    Opened::Started
}

fn find(class: &str) -> Option<HWND> {
    unsafe { FindWindowW(&HSTRING::from(class), None).ok() }
}

fn hand(host: HWND, paths: &[PathBuf]) -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(host, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
    }
    batches(paths).into_iter().all(|batch| {
        let data = payload(batch);
        let copy = COPYDATASTRUCT { dwData: COPYDATA_PATHS, cbData: (data.len() * 2) as u32, lpData: data.as_ptr() as *mut _ };
        unsafe { SendMessageTimeoutW(host, WM_COPYDATA, WPARAM(0), LPARAM(&copy as *const _ as isize), SMTO_ABORTIFHUNG, 2000, None).0 != 0 }
    })
}

fn batches(paths: &[PathBuf]) -> Vec<&[PathBuf]> {
    let mut out = Vec::new();
    let (mut start, mut units) = (0, 0);
    for (i, path) in paths.iter().enumerate() {
        let wide = path.as_os_str().encode_wide().count() + usize::from(i > start);
        if i > start && units + wide > MAX_UNITS {
            out.push(&paths[start..i]);
            (start, units) = (i, wide - 1);
        } else {
            units += wide;
        }
    }
    out.push(&paths[start..]);
    out
}

/// The paths as Kaleido Suite reads them from `WM_COPYDATA`: UTF-16, joined by `\0`.
pub fn payload(paths: &[PathBuf]) -> Vec<u16> {
    paths.iter().map(|path| path.as_os_str().encode_wide().collect::<Vec<u16>>()).collect::<Vec<_>>().join(&0)
}

fn pick_exe(test: bool, chosen: Option<PathBuf>, installed: &[PathBuf], local_appdata: Option<&Path>, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    if chosen.is_some() || test {
        return chosen;
    }
    installed.iter().map(|dir| dir.join(EXE)).chain(local_appdata.map(|dir| dir.join("Programs").join("Kaleido Suite").join(EXE))).find(|exe| exists(exe))
}

fn install_location(root: HKEY) -> Option<PathBuf> {
    let key = HSTRING::from(format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{SUITE_APPID}_is1"));
    let mut text = vec![0u16; 1024];
    let mut bytes = (text.len() * 2) as u32;
    unsafe { RegGetValueW(root, &key, w!("InstallLocation"), RRF_RT_REG_SZ, None, Some(text.as_mut_ptr() as _), Some(&mut bytes)) }.ok().ok()?;
    text.truncate((bytes as usize / 2).saturating_sub(1));
    Some(PathBuf::from(OsString::from_wide(&text))).filter(|dir| !dir.as_os_str().is_empty())
}

/// Says Kaleido Suite is not installed, and offers its download page.
pub fn show_modal(ui: &mut Ui, full: Rect, s: &mut State) {
    if !s.suite_missing {
        return;
    }
    Area::new(ui.scope_id().with("suite-missing-modal")).order(Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
        ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(150));
        let modal = Rect::from_center_size(full.center(), vec2(460.0f32.min(full.width() - 32.0), 190.0f32.min(full.height() - 32.0)));
        ui.painter().rect_filled(modal, R, MODAL);
        outline(ui.painter(), modal, R, 1.0, BORDER_HI);
        let inner = modal.shrink(18.0);
        let head = Rect::from_min_size(inner.min, vec2(inner.width(), 28.0));
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Kaleido Suite is not installed", sb(16.0), TEXT);
        if icon_button(ui, Rect::from_min_size(pos2(head.right() - 28.0, head.top()), vec2(28.0, 28.0)), "suite-missing-close", ico::CLOSE).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            s.suite_missing = false;
        }
        let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 36.0), inner.max);
        let body = Rect::from_min_max(pos2(inner.left(), head.bottom() + 12.0), pos2(inner.right(), foot.top() - 12.0));
        let mut text = ui.new_child(UiBuilder::new().max_rect(body));
        text.add(Label::new(RichText::new("Kaleido Suite, the photo and video editor, is a program of its own. Install it, and the Library opens your clips in it.").font(f(13.0)).color(DIM)).wrap());
        let mut row = Row(foot);
        let get = "Get Kaleido Suite";
        if button(ui, row.right(button_w(ui, "", get, false)), "suite-missing-get", "", get, false, Kind::Plain).clicked() {
            s.actions.push(Action::Open(PathBuf::from(RELEASES)));
            s.suite_missing = false;
        }
        if button(ui, row.right(button_w(ui, "", "Not Now", false)), "suite-missing-later", "", "Not Now", false, Kind::Ghost).clicked() {
            s.suite_missing = false;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows::Win32::{Foundation::LRESULT, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*};

    fn fixture() -> Vec<PathBuf> {
        vec!["C:\\Videos\\a b.mp4", "D:\\Ünïcode\\clip 2.png"].into_iter().map(PathBuf::from).collect()
    }

    #[test]
    fn payload_is_utf16_joined_by_nul() {
        let expected: Vec<u16> = "C:\\Videos\\a b.mp4\0D:\\Ünïcode\\clip 2.png".encode_utf16().collect();
        assert_eq!(payload(&fixture()), expected);
        assert!(payload(&[]).is_empty());
    }

    #[test]
    fn a_test_run_takes_only_the_suite_it_is_given() {
        let chosen = PathBuf::from("C:\\scratch\\kaleido-suite.exe");
        let installed = [PathBuf::from("C:\\Programs\\Kaleido Suite")];
        assert_eq!(pick_exe(true, Some(chosen.clone()), &installed, Some(Path::new("C:\\Local")), |_| true), Some(chosen.clone()));
        assert_eq!(pick_exe(true, None, &installed, Some(Path::new("C:\\Local")), |_| true), None);
        assert_eq!(pick_exe(false, Some(chosen.clone()), &installed, Some(Path::new("C:\\Local")), |_| true), Some(chosen));
    }

    #[test]
    fn the_install_comes_before_local_appdata() {
        let installed = [PathBuf::from("C:\\Users\\me\\Kaleido Suite"), PathBuf::from("C:\\Program Files\\Kaleido Suite")];
        let local = Some(Path::new("C:\\Users\\me\\AppData\\Local"));
        let in_local = PathBuf::from("C:\\Users\\me\\AppData\\Local\\Programs\\Kaleido Suite\\KaleidoSuite.exe");
        assert_eq!(pick_exe(false, None, &installed, local, |_| true), Some(installed[0].join(EXE)));
        assert_eq!(pick_exe(false, None, &installed, local, |exe| exe.starts_with("C:\\Program Files")), Some(installed[1].join(EXE)));
        assert_eq!(pick_exe(false, None, &installed, local, |exe| *exe == in_local), Some(in_local.clone()));
        assert_eq!(pick_exe(false, None, &[], local, |_| false), None);
    }

    static HEARD: Mutex<Vec<(usize, Vec<u16>)>> = Mutex::new(Vec::new());

    unsafe extern "system" fn listen(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if message == WM_COPYDATA {
            let copy = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            let data = if copy.cbData == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(copy.lpData as *const u16, copy.cbData as usize / 2) }.to_vec() };
            HEARD.lock().unwrap().push((copy.dwData, data));
            return LRESULT(1);
        }
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    #[test]
    fn a_running_suite_is_handed_the_files_in_batches() {
        let class = format!("KaleidoSuiteLinkTest{}", std::process::id());
        let (ready, up) = std::sync::mpsc::channel();
        let name = HSTRING::from(class.as_str());
        std::thread::spawn(move || unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(listen), hInstance: instance.into(), lpszClassName: windows::core::PCWSTR(name.as_ptr()), ..Default::default() });
            let _window = CreateWindowExW(WINDOW_EX_STYLE(0), &name, w!("Kaleido Suite link test"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(instance.into()), None).unwrap();
            ready.send(()).unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                DispatchMessageW(&message);
            }
        });
        up.recv().unwrap();

        assert!(matches!(open_with(&class, None, None, &fixture()), Opened::Handed));
        assert!(matches!(open_with(&class, None, None, &[]), Opened::Handed));
        let many: Vec<PathBuf> = (0..130).map(|i| PathBuf::from(format!("C:\\Videos\\clip {i}.mp4"))).collect();
        assert!(matches!(open_with(&class, None, None, &many), Opened::Handed));

        let heard = std::mem::take(&mut *HEARD.lock().unwrap());
        assert!(heard.iter().all(|(kind, _)| *kind == COPYDATA_PATHS));
        let sizes: Vec<usize> = heard.iter().map(|(_, data)| data.split(|unit| *unit == 0).filter(|path| !path.is_empty()).count()).collect();
        assert_eq!(sizes, [2, 0, 130]);
        assert_eq!(heard[0].1, payload(&fixture()));
        assert_eq!(heard[2].1, payload(&many));
    }

    #[test]
    fn every_batch_fits_in_64_kib_and_keeps_every_path() {
        let long = |i: usize| PathBuf::from(format!(r"C:\{}\clip {i}.mp4","deep folder ".repeat(40)));
        let paths: Vec<PathBuf> = (0..300).map(long).collect();
        let split = batches(&paths);
        assert!(split.len() > 1);
        assert!(split.iter().all(|batch| !batch.is_empty() && payload(batch).len() <= MAX_UNITS));
        assert_eq!(split.concat(), paths);
        assert_eq!(batches(&[]), [&[] as &[PathBuf]]);
    }

    #[test]
    fn without_a_suite_it_is_missing_or_says_why_it_did_not_start() {
        let class = format!("KaleidoSuiteLinkNobody{}", std::process::id());
        assert!(matches!(open_with(&class, None, None, &fixture()), Opened::Missing));
        let nowhere = Path::new("C:\\kaleido-nowhere\\KaleidoSuite.exe");
        assert!(matches!(open_with(&class, Some(nowhere), None, &fixture()), Opened::Failed(why) if why.starts_with("Kaleido Suite did not start")));
    }
}
