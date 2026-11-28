//! VST3 plugin discovery and stereo 32-bit float audio processor hosting for the
//! microphone chain, using standard Steinberg VST3 COM ABI directly via Win32
//! `LoadLibraryW` / `GetProcAddress` with no external crates.
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};
use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
    core::{HSTRING, PCSTR, PCWSTR},
};

/// A discovered VST3 plugin on this PC.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Vst3Plugin {
    pub name: String,
    pub path: PathBuf,
}

/// Scans standard Windows VST3 plugin folders (`%CommonProgramFiles%\VST3` and
/// `%LOCALAPPDATA%\Programs\Common\VST3`) for `.vst3` modules and bundles.
pub fn vst3_plugins() -> Vec<Vst3Plugin> {
    let mut dirs = Vec::new();
    if let Ok(common) = std::env::var("CommonProgramFiles") {
        dirs.push(PathBuf::from(common).join("VST3"));
    } else {
        dirs.push(PathBuf::from(r"C:\Program Files\Common Files\VST3"));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join(r"Programs\Common\VST3"));
    }
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in dirs {
        for plugin in scan_vst3_dir(&dir) {
            let key = plugin.path.to_string_lossy().to_lowercase();
            if seen.insert(key) {
                out.push(plugin);
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Recursively finds VST3 binaries under `dir` (both single-file `.vst3` DLLs
/// and `.vst3\Contents\x86_64-win\*.vst3` bundles).
pub(crate) fn scan_vst3_dir(dir: &Path) -> Vec<Vst3Plugin> {
    let mut found = Vec::new();
    scan_dir(dir, 0, &mut found);
    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    found
}

fn scan_dir(dir: &Path, depth: usize, out: &mut Vec<Vst3Plugin>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_vst3 = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("vst3"));
        if path.is_file() && is_vst3 {
            let name = path.file_stem().map_or_else(|| "VST3".to_owned(), |s| s.to_string_lossy().into_owned());
            out.push(Vst3Plugin { name, path });
        } else if path.is_dir() {
            if is_vst3 {
                let bin_dir = path.join("Contents").join("x86_64-win");
                let stem = path.file_stem().map_or_else(|| "VST3".to_owned(), |s| s.to_string_lossy().into_owned());
                let direct = bin_dir.join(format!("{stem}.vst3"));
                let binary = if direct.is_file() {
                    Some(direct)
                } else {
                    std::fs::read_dir(&bin_dir)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|e| e.path())
                        .find(|p| p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("vst3")))
                };
                if let Some(binary) = binary {
                    out.push(Vst3Plugin { name: stem, path: binary });
                }
            } else {
                scan_dir(&path, depth + 1, out);
            }
        }
    }
}

/// Converts Steinberg `DECLARE_CLASS_IID(l1, l2, l3, l4)` to Windows COM TUID byte order.
const fn vst3_iid(l1: u32, l2: u32, l3: u32, l4: u32) -> [u8; 16] {
    let a = l1.to_le_bytes();
    let b = ((l2 >> 16) as u16).to_le_bytes();
    let c = (l2 as u16).to_le_bytes();
    let d = l3.to_be_bytes();
    let e = l4.to_be_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], e[0], e[1], e[2], e[3]]
}

const IID_FUNKNOWN: [u8; 16] = vst3_iid(0x0000_0000, 0x0000_0000, 0xC000_0000, 0x0000_0046);
const IID_ICOMPONENT: [u8; 16] = vst3_iid(0xE831_FF31, 0xF2D5_4301, 0x928E_BBEE, 0x2569_7802);
const IID_IAUDIO_PROCESSOR: [u8; 16] = vst3_iid(0x4204_3F99, 0xB7DA_453C, 0xA569_E79D, 0x9AAE_C33D);
const IID_IHOST_APPLICATION: [u8; 16] = vst3_iid(0x58E5_95CC, 0xDB2D_4969, 0x8B6A_AF8C, 0x36A6_64E5);

const K_RESULT_OK: i32 = 0;
const K_NO_INTERFACE: i32 = -2147467262; // E_NOINTERFACE (0x80004002)
const K_NOT_IMPLEMENTED: i32 = -2147467263; // E_NOTIMPL (0x80004001)
const K_AUDIO: i32 = 0;
const K_INPUT: i32 = 0;
const K_OUTPUT: i32 = 1;
const K_REALTIME: i32 = 0;
const K_SAMPLE32: i32 = 0;
const K_STEREO: u64 = 0x3;
const MAX_BLOCK: usize = 2048;

#[repr(C)]
struct FUnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const [u8; 16], *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct PClassInfo {
    cid: [u8; 16],
    cardinality: i32,
    category: [u8; 32],
    name: [u8; 64],
}

#[repr(C)]
struct IPluginFactoryVtbl {
    base: FUnknownVtbl,
    get_factory_info: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
    count_classes: unsafe extern "system" fn(*mut c_void) -> i32,
    get_class_info: unsafe extern "system" fn(*mut c_void, i32, *mut PClassInfo) -> i32,
    create_instance: unsafe extern "system" fn(*mut c_void, *const [u8; 16], *const [u8; 16], *mut *mut c_void) -> i32,
}

#[repr(C)]
struct IComponentVtbl {
    base: FUnknownVtbl,
    initialize: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
    terminate: unsafe extern "system" fn(*mut c_void) -> i32,
    get_controller_class_id: unsafe extern "system" fn(*mut c_void, *mut [u8; 16]) -> i32,
    set_io_mode: unsafe extern "system" fn(*mut c_void, i32) -> i32,
    get_bus_count: unsafe extern "system" fn(*mut c_void, i32, i32) -> i32,
    get_bus_info: unsafe extern "system" fn(*mut c_void, i32, i32, i32, *mut c_void) -> i32,
    get_routing_info: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
    activate_bus: unsafe extern "system" fn(*mut c_void, i32, i32, i32, u8) -> i32,
    set_active: unsafe extern "system" fn(*mut c_void, u8) -> i32,
    set_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
    get_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
}

#[repr(C)]
struct ProcessSetup {
    process_mode: i32,
    symbolic_sample_size: i32,
    max_samples_per_block: i32,
    sample_rate: f64,
}

#[repr(C)]
struct AudioBusBuffers {
    num_channels: i32,
    silence_flags: u64,
    channel_buffers32: *mut *mut f32,
}

#[repr(C)]
struct ProcessData {
    process_mode: i32,
    symbolic_sample_size: i32,
    num_samples: i32,
    num_inputs: i32,
    num_outputs: i32,
    inputs: *mut AudioBusBuffers,
    outputs: *mut AudioBusBuffers,
    input_parameter_changes: *mut c_void,
    output_parameter_changes: *mut c_void,
    input_events: *mut c_void,
    output_events: *mut c_void,
    process_context: *mut c_void,
}

#[repr(C)]
struct IAudioProcessorVtbl {
    base: FUnknownVtbl,
    set_bus_arrangements: unsafe extern "system" fn(*mut c_void, *mut u64, i32, *mut u64, i32) -> i32,
    get_bus_arrangement: unsafe extern "system" fn(*mut c_void, i32, i32, *mut u64) -> i32,
    can_process_sample_size: unsafe extern "system" fn(*mut c_void, i32) -> i32,
    get_latency_samples: unsafe extern "system" fn(*mut c_void) -> u32,
    setup_processing: unsafe extern "system" fn(*mut c_void, *mut ProcessSetup) -> i32,
    set_processing: unsafe extern "system" fn(*mut c_void, u8) -> i32,
    process: unsafe extern "system" fn(*mut c_void, *mut ProcessData) -> i32,
    get_tail_samples: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct IHostApplicationVtbl {
    base: FUnknownVtbl,
    get_name: unsafe extern "system" fn(*mut c_void, *mut u16) -> i32,
    create_instance: unsafe extern "system" fn(*mut c_void, *mut [u8; 16], *mut [u8; 16], *mut *mut c_void) -> i32,
}

#[repr(C)]
struct HostApp {
    vtbl: &'static IHostApplicationVtbl,
    refs: AtomicU32,
}

static HOST_VTBL: IHostApplicationVtbl = IHostApplicationVtbl {
    base: FUnknownVtbl { query_interface: host_qi, add_ref: host_add_ref, release: host_release },
    get_name: host_get_name,
    create_instance: host_create_instance,
};

unsafe extern "system" fn host_qi(this: *mut c_void, iid: *const [u8; 16], obj: *mut *mut c_void) -> i32 {
    if iid.is_null() || obj.is_null() {
        return K_NO_INTERFACE;
    }
    let want = unsafe { *iid };
    if want == IID_FUNKNOWN || want == IID_IHOST_APPLICATION {
        unsafe {
            *obj = this;
            host_add_ref(this);
        }
        K_RESULT_OK
    } else {
        unsafe { *obj = std::ptr::null_mut() };
        K_NO_INTERFACE
    }
}

unsafe extern "system" fn host_add_ref(this: *mut c_void) -> u32 {
    unsafe { (*(this as *const HostApp)).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn host_release(this: *mut c_void) -> u32 {
    unsafe { (*(this as *const HostApp)).refs.fetch_sub(1, Ordering::AcqRel).saturating_sub(1) }
}

unsafe extern "system" fn host_get_name(_this: *mut c_void, name: *mut u16) -> i32 {
    if name.is_null() {
        return K_NO_INTERFACE;
    }
    let text = [b'K' as u16, b'a' as u16, b'l' as u16, b'e' as u16, b'i' as u16, b'd' as u16, b'o' as u16, 0];
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), name, text.len()) };
    K_RESULT_OK
}

unsafe extern "system" fn host_create_instance(_this: *mut c_void, _cid: *mut [u8; 16], _iid: *mut [u8; 16], obj: *mut *mut c_void) -> i32 {
    if !obj.is_null() {
        unsafe { *obj = std::ptr::null_mut() };
    }
    K_NOT_IMPLEMENTED
}

/// Live loaded VST3 stereo `f32` audio processor bound to the audio capture thread.
pub(crate) struct Vst3Host {
    module: HMODULE,
    exit_dll: Option<unsafe extern "system" fn() -> bool>,
    factory: *mut c_void,
    component: *mut c_void,
    processor: *mut c_void,
    _host: Box<HostApp>,
    in_l: Vec<f32>,
    in_r: Vec<f32>,
    out_l: Vec<f32>,
    out_r: Vec<f32>,
}

impl Vst3Host {
    /// Loads the first `Audio Module Class` stereo `f32` processor from a `.vst3` binary.
    /// Returns `None` cleanly if the plugin cannot be loaded or does not support 48 kHz stereo `f32`.
    pub fn load(path: &Path) -> Option<Self> {
        if !path.is_file() {
            return None;
        }
        unsafe {
            let wide = HSTRING::from(path.as_os_str());
            let module = LoadLibraryW(PCWSTR(wide.as_ptr())).ok()?;
            let init_dll: Option<unsafe extern "system" fn() -> bool> = GetProcAddress(module, PCSTR(b"InitDll\0".as_ptr())).map(|f| std::mem::transmute(f));
            let exit_dll: Option<unsafe extern "system" fn() -> bool> = GetProcAddress(module, PCSTR(b"ExitDll\0".as_ptr())).map(|f| std::mem::transmute(f));
            if let Some(init) = init_dll {
                if !init() {
                    let _ = FreeLibrary(module);
                    return None;
                }
            }
            let get_factory: Option<unsafe extern "system" fn() -> *mut c_void> = GetProcAddress(module, PCSTR(b"GetPluginFactory\0".as_ptr())).map(|f| std::mem::transmute(f));
            let factory = get_factory.map(|f| f()).unwrap_or(std::ptr::null_mut());
            if factory.is_null() {
                if let Some(exit) = exit_dll {
                    exit();
                }
                let _ = FreeLibrary(module);
                return None;
            }
            let f_vtbl = &**(factory as *const *const IPluginFactoryVtbl);
            let count = (f_vtbl.count_classes)(factory);
            let mut audio_cid: Option<[u8; 16]> = None;
            for i in 0..count.max(0) {
                let mut info = std::mem::zeroed::<PClassInfo>();
                if (f_vtbl.get_class_info)(factory, i, &mut info) == K_RESULT_OK {
                    let end = info.category.iter().position(|&b| b == 0).unwrap_or(info.category.len());
                    if &info.category[..end] == b"Audio Module Class" {
                        audio_cid = Some(info.cid);
                        break;
                    }
                }
            }
            let Some(cid) = audio_cid else {
                (f_vtbl.base.release)(factory);
                if let Some(exit) = exit_dll {
                    exit();
                }
                let _ = FreeLibrary(module);
                return None;
            };
            let mut component: *mut c_void = std::ptr::null_mut();
            if (f_vtbl.create_instance)(factory, &cid, &IID_ICOMPONENT, &mut component) != K_RESULT_OK || component.is_null() {
                (f_vtbl.base.release)(factory);
                if let Some(exit) = exit_dll {
                    exit();
                }
                let _ = FreeLibrary(module);
                return None;
            }
            let mut host = Box::new(HostApp { vtbl: &HOST_VTBL, refs: AtomicU32::new(1) });
            let c_vtbl = &**(component as *const *const IComponentVtbl);
            if (c_vtbl.initialize)(component, (&mut *host as *mut HostApp).cast()) != K_RESULT_OK {
                (c_vtbl.base.release)(component);
                (f_vtbl.base.release)(factory);
                if let Some(exit) = exit_dll {
                    exit();
                }
                let _ = FreeLibrary(module);
                return None;
            }
            let mut processor: *mut c_void = std::ptr::null_mut();
            if (c_vtbl.base.query_interface)(component, &IID_IAUDIO_PROCESSOR, &mut processor) != K_RESULT_OK || processor.is_null() {
                (c_vtbl.terminate)(component);
                (c_vtbl.base.release)(component);
                (f_vtbl.base.release)(factory);
                if let Some(exit) = exit_dll {
                    exit();
                }
                let _ = FreeLibrary(module);
                return None;
            }
            let p_vtbl = &**(processor as *const *const IAudioProcessorVtbl);
            let mut in_arr = K_STEREO;
            let mut out_arr = K_STEREO;
            let _ = (p_vtbl.set_bus_arrangements)(processor, &mut in_arr, 1, &mut out_arr, 1);
            let mut setup = ProcessSetup { process_mode: K_REALTIME, symbolic_sample_size: K_SAMPLE32, max_samples_per_block: MAX_BLOCK as i32, sample_rate: crate::audio::RATE as f64 };
            let ok = (p_vtbl.can_process_sample_size)(processor, K_SAMPLE32) == K_RESULT_OK
                && (p_vtbl.setup_processing)(processor, &mut setup) == K_RESULT_OK
                && (c_vtbl.get_bus_count)(component, K_AUDIO, K_INPUT) >= 1
                && (c_vtbl.get_bus_count)(component, K_AUDIO, K_OUTPUT) >= 1;
            if !ok {
                (p_vtbl.base.release)(processor);
                (c_vtbl.terminate)(component);
                (c_vtbl.base.release)(component);
                (f_vtbl.base.release)(factory);
                if let Some(exit) = exit_dll {
                    exit();
                }
                let _ = FreeLibrary(module);
                return None;
            }
            let _ = (c_vtbl.activate_bus)(component, K_AUDIO, K_INPUT, 0, 1);
            let _ = (c_vtbl.activate_bus)(component, K_AUDIO, K_OUTPUT, 0, 1);
            if (c_vtbl.set_active)(component, 1) != K_RESULT_OK {
                (p_vtbl.base.release)(processor);
                (c_vtbl.terminate)(component);
                (c_vtbl.base.release)(component);
                (f_vtbl.base.release)(factory);
                if let Some(exit) = exit_dll {
                    exit();
                }
                let _ = FreeLibrary(module);
                return None;
            }
            let _ = (p_vtbl.set_processing)(processor, 1);
            Some(Self {
                module,
                exit_dll,
                factory,
                component,
                processor,
                _host: host,
                in_l: vec![0.0; MAX_BLOCK],
                in_r: vec![0.0; MAX_BLOCK],
                out_l: vec![0.0; MAX_BLOCK],
                out_r: vec![0.0; MAX_BLOCK],
            })
        }
    }

    /// Processes interleaved 48 kHz stereo frames in place through the plugin.
    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        for chunk in frames.chunks_mut(MAX_BLOCK) {
            let n = chunk.len();
            for (i, frame) in chunk.iter().enumerate() {
                self.in_l[i] = frame[0];
                self.in_r[i] = frame[1];
                self.out_l[i] = 0.0;
                self.out_r[i] = 0.0;
            }
            let mut in_ptrs = [self.in_l.as_mut_ptr(), self.in_r.as_mut_ptr()];
            let mut out_ptrs = [self.out_l.as_mut_ptr(), self.out_r.as_mut_ptr()];
            let mut inputs = AudioBusBuffers { num_channels: 2, silence_flags: 0, channel_buffers32: in_ptrs.as_mut_ptr() };
            let mut outputs = AudioBusBuffers { num_channels: 2, silence_flags: 0, channel_buffers32: out_ptrs.as_mut_ptr() };
            let mut data = ProcessData {
                process_mode: K_REALTIME,
                symbolic_sample_size: K_SAMPLE32,
                num_samples: n as i32,
                num_inputs: 1,
                num_outputs: 1,
                inputs: &mut inputs,
                outputs: &mut outputs,
                input_parameter_changes: std::ptr::null_mut(),
                output_parameter_changes: std::ptr::null_mut(),
                input_events: std::ptr::null_mut(),
                output_events: std::ptr::null_mut(),
                process_context: std::ptr::null_mut(),
            };
            let ok = unsafe {
                let p_vtbl = &**(self.processor as *const *const IAudioProcessorVtbl);
                (p_vtbl.process)(self.processor, &mut data) == K_RESULT_OK
            };
            if ok {
                for (i, frame) in chunk.iter_mut().enumerate() {
                    let l = self.out_l[i];
                    let r = self.out_r[i];
                    frame[0] = if l.is_finite() { l.clamp(-1.0, 1.0) } else { 0.0 };
                    frame[1] = if r.is_finite() { r.clamp(-1.0, 1.0) } else { 0.0 };
                }
            }
        }
    }
}

impl Drop for Vst3Host {
    fn drop(&mut self) {
        unsafe {
            let p_vtbl = &**(self.processor as *const *const IAudioProcessorVtbl);
            let c_vtbl = &**(self.component as *const *const IComponentVtbl);
            let f_vtbl = &**(self.factory as *const *const IPluginFactoryVtbl);
            let _ = (p_vtbl.set_processing)(self.processor, 0);
            let _ = (c_vtbl.set_active)(self.component, 0);
            let _ = (c_vtbl.terminate)(self.component);
            (p_vtbl.base.release)(self.processor);
            (c_vtbl.base.release)(self.component);
            (f_vtbl.base.release)(self.factory);
            if let Some(exit) = self.exit_dll {
                exit();
            }
            let _ = FreeLibrary(self.module);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vst3_scanner_finds_single_files_bundles_and_nested_plugins() {
        let dir = std::env::temp_dir().join(format!("kaleido-vst3-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Vendor\\Eq.vst3\\Contents\\x86_64-win")).unwrap();
        std::fs::write(dir.join("Gate.vst3"), b"fake").unwrap();
        std::fs::write(dir.join("Vendor\\Eq.vst3\\Contents\\x86_64-win\\Eq.vst3"), b"fake").unwrap();
        std::fs::write(dir.join("Readme.txt"), b"ignore").unwrap();

        let found = scan_vst3_dir(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<&str> = found.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Eq", "Gate"]);
        assert!(found[0].path.ends_with("Eq.vst3"));
    }

    #[test]
    fn host_application_com_interface_matches_windows_tuid_layout() {
        assert_eq!(IID_FUNKNOWN, [0, 0, 0, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
        let mut host = Box::new(HostApp { vtbl: &HOST_VTBL, refs: AtomicU32::new(1) });
        let ptr = (&mut *host as *mut HostApp).cast::<c_void>();
        let mut out = std::ptr::null_mut();
        let mut name = [0u16; 128];
        unsafe {
            assert_eq!(host_qi(ptr, &IID_IHOST_APPLICATION, &mut out), K_RESULT_OK);
            assert_eq!(out, ptr);
            assert_eq!(host_get_name(ptr, name.as_mut_ptr()), K_RESULT_OK);
            assert_eq!(host_release(ptr), 1);
        }
        let got: String = name.iter().take_while(|&&c| c != 0).map(|&c| c as u8 as char).collect();
        assert_eq!(got, "Kaleido");
    }
}
