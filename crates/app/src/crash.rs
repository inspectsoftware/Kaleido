//! What a crash leaves behind: `crash.log` beside the settings, so that a report
//! of one comes with evidence. A panic on any thread writes its message; a fault
//! that takes the process down (an access violation in a driver, say) writes its
//! code. Both write where each frame of the thread's stack is, as module+offset.
use std::{ffi::c_void, io::Write, path::PathBuf, time::SystemTime};
use windows::{
    Win32::{
        Foundation::HMODULE,
        System::{
            Diagnostics::Debug::{EXCEPTION_POINTERS, RtlCaptureStackBackTrace, SetUnhandledExceptionFilter},
            LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW},
        },
    },
    core::PCWSTR,
};

const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

fn log_file() -> PathBuf {
    crate::win::settings_file().with_file_name("crash.log")
}

pub fn keep_evidence() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write(&format!("panic on thread {}: {info}", thread_name()));
        default(info);
    }));
    unsafe { SetUnhandledExceptionFilter(Some(fault)) };
}

unsafe extern "system" fn fault(pointers: *const EXCEPTION_POINTERS) -> i32 {
    let record = unsafe { pointers.as_ref().and_then(|pointers| pointers.ExceptionRecord.as_ref()) };
    if let Some(record) = record {
        let detail = &record.ExceptionInformation[..(record.NumberParameters as usize).min(2)];
        write(&format!("fault {:#010x} at {} {detail:x?} on thread {}", record.ExceptionCode.0 as u32, place(record.ExceptionAddress), thread_name()));
    }
    EXCEPTION_CONTINUE_SEARCH
}

fn thread_name() -> String {
    let thread = std::thread::current();
    thread.name().map_or_else(|| format!("{:?}", thread.id()), str::to_owned)
}

fn place(address: *const c_void) -> String {
    let mut module = HMODULE::default();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if unsafe { GetModuleHandleExW(flags, PCWSTR(address.cast()), &mut module) }.is_err() {
        return format!("{address:?}");
    }
    let mut name = [0u16; 260];
    let length = unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize;
    let path = String::from_utf16_lossy(&name[..length]);
    format!("{}+{:#x}", path.rsplit('\\').next().unwrap_or_default(), address as usize - module.0 as usize)
}

fn write(what: &str) {
    let mut frames = [std::ptr::null_mut(); 48];
    let captured = unsafe { RtlCaptureStackBackTrace(1, &mut frames, None) } as usize;
    let stack: String = frames[..captured].iter().map(|frame| format!("\n    {}", place(*frame))).collect();
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    let entry = format!("Kaleido {} at {since} (seconds since 1970): {what}{stack}\n\n", env!("CARGO_PKG_VERSION"));
    let file = log_file();
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = log.write_all(entry.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_place_in_code_is_named_by_its_module() {
        let here = super::place(super::place as *const std::ffi::c_void);
        assert!(here.contains(".exe+0x"), "{here}");
    }
}
