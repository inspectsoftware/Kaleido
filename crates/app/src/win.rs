//! The few Windows calls the window needs: known folders, the folder picker,
//! opening things, the confirmation sound.
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
            Diagnostics::Debug::MessageBeep,
        },
        UI::{
            Shell::{FOLDERID_Videos, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHGetKnownFolderPath, SIGDN_FILESYSPATH, ShellExecuteW},
            WindowsAndMessaging::{MB_OK, SW_SHOWNORMAL},
        },
    },
    core::{HSTRING, PWSTR, w},
};

/// Takes a string Windows allocated, and frees it.
unsafe fn owned(text: PWSTR) -> Option<String> {
    unsafe {
        let string = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as _));
        string
    }
}

/// The user's Videos folder.
pub fn videos() -> PathBuf {
    let known = unsafe { SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok().and_then(|path| owned(path)) };
    known.map_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Videos"), PathBuf::from)
}

/// Where the settings are kept between runs.
pub fn settings_file() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Glassview").join("settings.txt")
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

/// The system's default sound: a clip was saved.
pub fn beep() {
    unsafe {
        let _ = MessageBeep(MB_OK);
    }
}
