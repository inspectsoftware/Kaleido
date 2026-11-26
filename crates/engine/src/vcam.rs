//! Windows 11 Virtual Camera probe (`mfsensorgroup.dll` `MFCreateVirtualCamera`).
//! Loaded dynamically so Windows 10 systems start without missing-DLL errors.
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
    core::{PCSTR, w},
};

/// Returns `true` when the OS provides Windows 11's Media Foundation Virtual Camera API
/// (`mfsensorgroup.dll` exporting `MFCreateVirtualCamera`).
pub fn virtual_camera_supported() -> bool {
    unsafe {
        let Ok(lib) = LoadLibraryW(w!("mfsensorgroup.dll")) else { return false };
        let ok = GetProcAddress(lib, PCSTR(b"MFCreateVirtualCamera\0".as_ptr())).is_some();
        let _ = FreeLibrary(lib);
        ok
    }
}

/// Formats an honest user-facing explanation when Virtual Camera cannot start.
pub(crate) fn unavailable_reason(api_present: bool) -> String {
    if api_present {
        "Virtual camera requires a registered Kaleido Media Foundation camera driver (admin install). Use Kaleido Output in the Output tab to share in Discord or OBS without a driver".to_owned()
    } else {
        "Virtual camera requires Windows 11 (build 22000+) with Media Foundation Virtual Camera support".to_owned()
    }
}

/// Active virtual camera handle. Only constructed when OS API and driver registration succeed.
pub(crate) struct VirtualCamera {
    _lib: HMODULE,
}

impl VirtualCamera {
    pub fn start() -> Result<Self, String> {
        let api = virtual_camera_supported();
        // Publishing a system-wide MF virtual camera requires an elevated COM out-of-proc
        // media source DLL registered under HKLM\Software\Classes\CLSID. Kaleido installs
        // per-user without admin rights, so report clearly instead of faking success.
        Err(unavailable_reason(api))
    }
}

impl Drop for VirtualCamera {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self._lib);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_reason_distinguishes_windows_10_and_11() {
        assert!(unavailable_reason(false).contains("Windows 11"));
        assert!(unavailable_reason(true).contains("Kaleido Output"));
        let _ = virtual_camera_supported();
    }
}
