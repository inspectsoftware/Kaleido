//! Headless Browser / Web source renderer for live HTML/URL scene layers.
//!
//! Spawns system Microsoft Edge (`msedge.exe --headless=new --screenshot=...`)
//! on a background thread at a configurable refresh cadence (or immediately when
//! a local `.html` file changes on disk), decoding the result to premultiplied
//! BGRA pixels for GPU compositing. Falls back cleanly to a rendered status card
//! when Edge is unavailable or offline.
use crate::desktop::read_picture_bgra;
use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
static NEXT_WEB_ID: AtomicU64 = AtomicU64::new(1);

/// Normalizes a user-typed browser source target: accepts `http://`, `https://`,
/// `file://`, or a local `.html`/`.htm` path (converted to a `file:///` URL).
pub fn normalize_web_url(raw: &str) -> Option<(String, Option<PathBuf>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return Some((trimmed.to_owned(), None));
    }
    if let Some(rest) = trimmed.strip_prefix("file:///") {
        let path = PathBuf::from(rest.replace('/', "\\"));
        return Some((trimmed.to_owned(), Some(path)));
    }
    let p = PathBuf::from(trimmed);
    if p.exists() || trimmed.contains('\\') || trimmed.ends_with(".html") || trimmed.ends_with(".htm") {
        let abs = std::fs::canonicalize(&p).unwrap_or(p.clone());
        let s = abs.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/");
        return Some((format!("file:///{s}"), Some(p)));
    }
    Some((format!("https://{trimmed}"), None))
}

/// Clamps user refresh interval to a safe range (2 to 60 seconds).
pub fn clamp_refresh_secs(secs: u32) -> u32 {
    secs.clamp(2, 60)
}

/// Finds Microsoft Edge (`msedge.exe`) installed on Windows.
pub fn find_edge() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];
    for c in candidates {
        let p = Path::new(c);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let p = PathBuf::from(local).join(r"Microsoft\Edge\Application\msedge.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Latest rendered frame from a background headless web source.
#[derive(Clone)]
pub struct WebFrame {
    pub serial: u64,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Background worker periodically capturing a URL or local HTML file into BGRA pixels.
pub struct WebSource {
    pub url: String,
    pub refresh_secs: u32,
    frame: Arc<Mutex<Option<WebFrame>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl WebSource {
    pub fn start(raw_url: &str, width: u32, height: u32, refresh_secs: u32) -> Self {
        let frame = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let refresh = clamp_refresh_secs(refresh_secs);
        let url = raw_url.trim().to_owned();
        let (frame_t, stop_t, url_t) = (frame.clone(), stop.clone(), url.clone());
        let w = width.clamp(160, 1920);
        let h = height.clamp(90, 1080);

        let thread = std::thread::Builder::new()
            .name("kaleido-web-source".into())
            .spawn(move || run_worker(url_t, w, h, refresh, frame_t, stop_t))
            .ok();

        Self { url, refresh_secs: refresh, frame, stop, thread }
    }

    pub fn latest(&self) -> Option<WebFrame> {
        self.frame.lock().unwrap().clone()
    }
}

impl Drop for WebSource {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run_worker(raw_url: String, width: u32, height: u32, refresh_secs: u32, out: Arc<Mutex<Option<WebFrame>>>, stop: Arc<AtomicBool>) {
    let Some((url, local_path)) = normalize_web_url(&raw_url) else { return };
    let edge = find_edge();
    let id = NEXT_WEB_ID.fetch_add(1, Relaxed);
    let tmp_dir = std::env::temp_dir().join("Kaleido").join(format!("web-{}-{id}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let shot_path = tmp_dir.join("frame.png");
    let profile_dir = tmp_dir.join("profile");

    let mut serial = 0u64;
    let mut last_run = Instant::now() - Duration::from_secs(refresh_secs as u64 + 1);
    let mut last_mtime: Option<SystemTime> = None;

    while !stop.load(Relaxed) {
        let file_changed = local_path
            .as_ref()
            .and_then(|p| p.metadata().ok()?.modified().ok())
            .is_some_and(|m| last_mtime.is_none_or(|prev| prev != m));

        if last_run.elapsed() >= Duration::from_secs(refresh_secs as u64) || file_changed {
            last_run = Instant::now();
            if let Some(p) = &local_path {
                last_mtime = p.metadata().ok().and_then(|m| m.modified().ok());
            }
            let rendered = edge.as_ref().and_then(|exe| {
                let _ = std::fs::remove_file(&shot_path);
                let status = Command::new(exe)
                    .creation_flags(CREATE_NO_WINDOW)
                    .args([
                        "--headless=new",
                        "--disable-gpu",
                        "--hide-scrollbars",
                        "--no-first-run",
                        "--no-default-browser-check",
                        "--disable-background-networking",
                        "--virtual-time-budget=2000",
                    ])
                    .arg(format!("--user-data-dir={}", profile_dir.display()))
                    .arg(format!("--window-size={width},{height}"))
                    .arg(format!("--screenshot={}", shot_path.display()))
                    .arg(&url)
                    .status()
                    .ok()?;
                if !status.success() || !shot_path.is_file() {
                    return None;
                }
                let (rw, rh, mut bgra) = read_picture_bgra(&shot_path)?;
                // Premultiply alpha for GPU shader blending.
                for px in bgra.chunks_exact_mut(4) {
                    let a = px[3] as u16;
                    px[0] = ((px[0] as u16 * a) / 255) as u8;
                    px[1] = ((px[1] as u16 * a) / 255) as u8;
                    px[2] = ((px[2] as u16 * a) / 255) as u8;
                }
                Some((rw, rh, bgra))
            });
            if let Some((rw, rh, bgra)) = rendered {
                serial += 1;
                *out.lock().unwrap() = Some(WebFrame { serial, width: rw, height: rh, bgra });
            } else if out.lock().unwrap().is_none() {
                // Clean translucent dark placeholder card when Edge is absent or offline.
                let mut bgra = vec![0u8; (width * height * 4) as usize];
                for y in 0..height {
                    for x in 0..width {
                        let i = ((y * width + x) * 4) as usize;
                        let border = x < 2 || y < 2 || x + 2 >= width || y + 2 >= height;
                        if border {
                            bgra[i..i + 4].copy_from_slice(&[90, 90, 95, 220]);
                        } else {
                            bgra[i..i + 4].copy_from_slice(&[18, 18, 22, 190]);
                        }
                    }
                }
                serial += 1;
                *out.lock().unwrap() = Some(WebFrame { serial, width, height, bgra });
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_web_url_handles_http_https_and_local_files() {
        assert_eq!(normalize_web_url("https://example.com/overlay").unwrap().0, "https://example.com/overlay");
        assert_eq!(normalize_web_url("http://127.0.0.1:8080/chat").unwrap().0, "http://127.0.0.1:8080/chat");
        assert_eq!(normalize_web_url("widgets.example.com/score").unwrap().0, "https://widgets.example.com/score");
        let (file_url, path) = normalize_web_url(r"C:\Overlays\hud.html").unwrap();
        assert!(file_url.starts_with("file:///"));
        assert!(path.is_some());
        assert!(normalize_web_url("   ").is_none());
        assert_eq!(clamp_refresh_secs(0), 2);
        assert_eq!(clamp_refresh_secs(5), 5);
        assert_eq!(clamp_refresh_secs(999), 60);
    }
}
