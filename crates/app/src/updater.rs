//! Auto-updater for Kaleido.
//! Checks GitHub Releases and `main` branch commits/versions on
//! `https://github.com/inspectsoftware/Kaleido`, prompts the user in a centered
//! gray modal, downloads the new setup executable with live progress, and
//! performs a clean full shutdown -> silent install -> relaunch.
use crate::{kit::*, state::{Action, State}};
use eframe::egui::*;
use std::{
    fs::File,
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};
use windows::{
    Win32::Networking::WinHttp::*,
    core::{HSTRING, PCWSTR, PWSTR, w},
};

const REPO: &str = "inspectsoftware/Kaleido";
const REPO_URL: &str = "https://github.com/inspectsoftware/Kaleido";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CURRENT_SHA: &str = env!("KALEIDO_GIT_SHA");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Information about a newer version or commit available on GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub commit_sha: Option<String>,
    pub notes: String,
    pub download_url: Option<String>,
    /// GitHub API asset URL (`.../releases/assets/<id>`) used for authenticated downloads on private repos.
    pub api_asset_url: Option<String>,
    pub page_url: String,
}

/// UI state for the auto-updater modal.
#[derive(Default)]
pub struct UpdateState {
    pub open: bool,
    pub info: Option<UpdateInfo>,
    /// `Some(0.0..=1.0)` while downloading, `Some(1.0)` when handing off to the installer.
    pub progress: Option<f32>,
    pub installing: bool,
    pub error: Option<String>,
    pub dismissed_key: Option<String>,
}

impl UpdateState {
    fn key_for(info: &UpdateInfo) -> String {
        match &info.commit_sha {
            Some(sha) => format!("{}@{sha}", info.version),
            None => info.version.clone(),
        }
    }
}

pub enum UpdateAsk {
    Check { manual: bool },
    Install(UpdateInfo),
}

pub enum UpdateFound {
    Available { info: UpdateInfo, manual: bool },
    UpToDate { manual: bool },
    Progress(f32),
    ReadyToRestart,
    Failed(String),
}

pub struct UpdateWorker {
    pub tx: Sender<UpdateAsk>,
    pub rx: Receiver<UpdateFound>,
}

/// Spawns the background auto-updater thread. Runs an initial check shortly after
/// startup and periodic background checks every 10 minutes.
pub fn start(wake: impl Fn() + Send + Sync + 'static) -> UpdateWorker {
    let (tx, rx_in) = channel::<UpdateAsk>();
    let (tx_out, rx) = channel::<UpdateFound>();
    let wake = Arc::new(wake);
    let _ = std::thread::Builder::new()
        .name("kaleido-updater".into())
        .spawn(move || {
            // Brief delay so app startup is never slowed down by a network check.
            let mut next_auto = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                let wait = next_auto.saturating_duration_since(std::time::Instant::now());
                match rx_in.recv_timeout(wait) {
                    Ok(UpdateAsk::Check { manual }) => {
                        next_auto = std::time::Instant::now() + Duration::from_secs(10 * 60);
                        match check_for_update() {
                            Ok(Some(info)) => {
                                let _ = tx_out.send(UpdateFound::Available { info, manual });
                                wake();
                            }
                            Ok(None) => {
                                let _ = tx_out.send(UpdateFound::UpToDate { manual });
                                wake();
                            }
                            Err(why) if manual => {
                                let _ = tx_out.send(UpdateFound::Failed(why));
                                wake();
                            }
                            Err(_) => {}
                        }
                    }
                    Ok(UpdateAsk::Install(info)) => {
                        let tx_p = tx_out.clone();
                        let wake_p = wake.clone();
                        match download_and_stage(&info, |p| {
                            let _ = tx_p.send(UpdateFound::Progress(p));
                            wake_p();
                        }) {
                            Ok(()) => {
                                let _ = tx_out.send(UpdateFound::ReadyToRestart);
                                wake();
                            }
                            Err(why) => {
                                let _ = tx_out.send(UpdateFound::Failed(why));
                                wake();
                            }
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        next_auto = std::time::Instant::now() + Duration::from_secs(10 * 60);
                        if let Ok(Some(info)) = check_for_update() {
                            let _ = tx_out.send(UpdateFound::Available { info, manual: false });
                            wake();
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
    UpdateWorker { tx, rx }
}

/// Drains results from `UpdateWorker` into `State`. Returns `true` when the installer
/// is staged and Kaleido should cleanly shut down immediately so the update can run.
pub fn take(worker: &UpdateWorker, s: &mut State) -> bool {
    let mut should_restart = false;
    for found in worker.rx.try_iter() {
        match found {
            UpdateFound::Available { info, manual } => {
                let key = UpdateState::key_for(&info);
                if manual || s.update.dismissed_key.as_deref() != Some(key.as_str()) {
                    s.update.info = Some(info);
                    s.update.open = true;
                    s.update.progress = None;
                    s.update.installing = false;
                    s.update.error = None;
                }
            }
            UpdateFound::UpToDate { manual } => {
                if manual {
                    s.say(format!("Kaleido v{CURRENT_VERSION} is up to date"), false);
                }
            }
            UpdateFound::Progress(p) => {
                s.update.progress = Some(p.clamp(0.0, 1.0));
            }
            UpdateFound::ReadyToRestart => {
                s.update.progress = Some(1.0);
                s.update.installing = true;
                should_restart = true;
            }
            UpdateFound::Failed(why) => {
                s.update.installing = false;
                s.update.progress = None;
                if s.update.open {
                    s.update.error = Some(why);
                } else {
                    s.say(why, true);
                }
            }
        }
    }
    should_restart
}

/// Renders the centered gray update prompt modal when an update is available.
pub fn show_modal(ui: &mut Ui, full: Rect, s: &mut State) {
    if !s.update.open {
        return;
    }
    let Some(info) = s.update.info.clone() else {
        s.update.open = false;
        return;
    };

    Area::new(ui.scope_id().with("kaleido-update-modal"))
        .order(Order::Foreground)
        .fixed_pos(full.min)
        .show(ui.ctx(), |ui| {
            ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(150));

            let modal_size = vec2(480.0f32.min(full.width() - 32.0), 330.0f32.min(full.height() - 32.0));
            let modal = Rect::from_center_size(full.center(), modal_size);
            ui.painter().rect_filled(modal, R, MODAL);
            outline(ui.painter(), modal, R, 1.0, BORDER_HI);

            let inner = modal.shrink(18.0);
            let busy = s.update.installing;

            // Header row.
            let head = Rect::from_min_size(inner.min, vec2(inner.width(), 28.0));
            ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Update Available", sb(16.0), TEXT);
            if !busy
                && (icon_button(ui, Rect::from_min_size(pos2(head.right() - 28.0, head.top()), vec2(28.0, 28.0)), "upd-close", ico::CLOSE).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape)))
            {
                s.update.dismissed_key = Some(UpdateState::key_for(&info));
                s.update.open = false;
            }

            // Subtitle: new version vs current version.
            let ver_label = match &info.commit_sha {
                Some(sha) => format!("Kaleido v{} ({sha}) is available", info.version),
                None => format!("Kaleido v{} is available", info.version),
            };
            let sub_y = head.bottom() + 14.0;
            ui.painter().text(pos2(inner.left(), sub_y), Align2::LEFT_CENTER, &ver_label, sb(13.5), TEXT);
            let cur_label = format!("Installed: v{CURRENT_VERSION} ({CURRENT_SHA}) · Do you want to install this update now?");
            ui.painter().text(pos2(inner.left(), sub_y + 20.0), Align2::LEFT_CENTER, &cur_label, f(12.0), DIM);

            // Changelog header + scrollable box.
            let cl_label_y = sub_y + 42.0;
            let cl_title = if s.update.error.is_some() {
                "Error"
            } else if busy {
                "Progress"
            } else {
                "What's New"
            };
            ui.painter().text(pos2(inner.left(), cl_label_y), Align2::LEFT_CENTER, cl_title, sb(12.0), DIM);

            let foot_h = 36.0;
            let notes_r = Rect::from_min_max(pos2(inner.left(), cl_label_y + 12.0), pos2(inner.right(), inner.bottom() - foot_h - 14.0));
            ui.painter().rect_filled(notes_r, 6.0, SUNK);
            outline(ui.painter(), notes_r, 6.0, 1.0, LINE);

            let notes_text = if let Some(err) = &s.update.error {
                format!("Update failed: {err}")
            } else if busy {
                match s.update.progress {
                    Some(p) if p >= 0.999 => "Restarting Kaleido to install the update…".to_owned(),
                    Some(p) => format!("Downloading Kaleido v{}… {:.0}%", info.version, p * 100.0),
                    None => "Preparing update download…".to_owned(),
                }
            } else if info.notes.trim().is_empty() {
                "A newer version of Kaleido is ready on GitHub. Installing will close Kaleido, apply the update, and relaunch automatically.".to_owned()
            } else {
                info.notes.clone()
            };
            let notes_color = if s.update.error.is_some() { ACCENT } else { TEXT };
            let mut n_ui = ui.new_child(UiBuilder::new().max_rect(notes_r.shrink(10.0)));
            let faded = ScrollArea::vertical().id_salt("upd-notes-scroll").auto_shrink(false).show(&mut n_ui, |ui| {
                ui.add(Label::new(RichText::new(notes_text).font(f(12.5)).color(notes_color)).wrap());
            });
            fade_scroll(n_ui.painter(), &faded, SUNK);

            // Footer: progress bar while installing, or Not Now + Install & Restart buttons.
            let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - foot_h), inner.max);
            if busy {
                let p = s.update.progress.unwrap_or(0.0).clamp(0.0, 1.0);
                let bar = Rect::from_min_size(pos2(foot.left(), foot.center().y - 4.0), vec2(foot.width(), 8.0));
                ui.painter().rect_filled(bar, 4.0, SUNK);
                ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * p.max(0.05), bar.height())), 4.0, TEXT);
            } else {
                let mut row = Row(foot);
                if info.download_url.is_some() {
                    let install_lbl = if s.update.error.is_some() { "Retry Install" } else { "Install & Restart" };
                    let iw = button_w(ui, "", install_lbl, false);
                    if button(ui, row.right(iw), "upd-install", "", install_lbl, false, Kind::Plain).clicked() {
                        s.update.installing = true;
                        s.update.progress = Some(0.0);
                        s.update.error = None;
                        s.actions.push(Action::InstallUpdate(info.clone()));
                    }
                } else {
                    let ow = button_w(ui, "", "Open on GitHub", false);
                    if button(ui, row.right(ow), "upd-open-gh", "", "Open on GitHub", false, Kind::Plain).clicked() {
                        s.actions.push(Action::Open(PathBuf::from(&info.page_url)));
                        s.update.dismissed_key = Some(UpdateState::key_for(&info));
                        s.update.open = false;
                    }
                }
                let nw = button_w(ui, "", "Not Now", false);
                if button(ui, row.right(nw), "upd-later", "", "Not Now", false, Kind::Ghost).clicked() {
                    s.update.dismissed_key = Some(UpdateState::key_for(&info));
                    s.update.open = false;
                }
            }
        });
}

/// Resolves an optional GitHub token for private repositories (env var or `gh auth token`).
fn github_token() -> Option<String> {
    for var in ["KALEIDO_GITHUB_TOKEN", "GITHUB_TOKEN", "GH_TOKEN"] {
        if let Ok(tok) = std::env::var(var) {
            let t = tok.trim();
            if !t.is_empty() {
                return Some(t.to_owned());
            }
        }
    }
    Command::new("gh")
        .args(["auth", "token"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Checks GitHub Releases and `main` branch (`Cargo.toml` + latest commit + `installers/`)
/// for a newer version or commit than the running build.
fn check_for_update() -> Result<Option<UpdateInfo>, String> {
    let cur_ver = parse_semver(CURRENT_VERSION).unwrap_or((0, 0, 0));
    let mut token: Option<String> = None;

    // Helper: try unauthenticated first (public repo), then fall back to local GitHub token (private repo).
    let mut gh_get = |url: &str| -> Result<String, String> {
        match http_get_text(url, token.as_deref()) {
            Ok(body) => Ok(body),
            Err(err) if token.is_none() && (err.contains("404") || err.contains("401") || err.contains("403")) => {
                if let Some(tok) = github_token() {
                    token = Some(tok);
                    http_get_text(url, token.as_deref())
                } else {
                    Err(err)
                }
            }
            Err(err) => Err(err),
        }
    };

    // 1. Check latest GitHub Release (if any exists).
    let release = gh_get(&format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .ok()
        .and_then(|json| parse_release_json(&json));

    if let Some(mut rel) = release.clone() {
        if parse_semver(&rel.version).is_some_and(|v| v > cur_ver) {
            if let Some(cl) = fetch_commit_changelog(token.as_deref()) {
                rel.notes = if rel.notes.trim().is_empty() {
                    cl
                } else {
                    format!("{}\n\nRecent changes:\n{cl}", rel.notes.trim())
                };
            }
            return Ok(Some(rel));
        }
    }

    // 2. Check `Cargo.toml` version and latest commit on `main`.
    let cargo_toml = gh_get(&format!("https://raw.githubusercontent.com/{REPO}/main/Cargo.toml"))
        .map_err(|e| format!("Could not reach GitHub: {e}"))?;
    let main_ver_str = parse_cargo_version(&cargo_toml).unwrap_or_else(|| CURRENT_VERSION.to_owned());
    let main_ver = parse_semver(&main_ver_str).unwrap_or(cur_ver);

    let commit_json = gh_get(&format!("https://api.github.com/repos/{REPO}/commits/main")).ok();
    let commit_sha = commit_json.as_deref().and_then(|j| json_string_field(j, "sha")).map(|s| s.chars().take(7).collect::<String>());
    let commit_msg = commit_json.as_deref().and_then(|j| json_string_field(j, "message")).unwrap_or_default();
    let commit_url = commit_json
        .as_deref()
        .and_then(|j| json_string_field(j, "html_url"))
        .unwrap_or_else(|| format!("{REPO_URL}/commits/main"));

    let newer_version = main_ver > cur_ver;
    if !newer_version {
        return Ok(None);
    }

    // Try to find a downloadable setup .exe from the latest release or `installers/` folder on `main`.
    let matching_rel = release.as_ref().filter(|r| parse_semver(&r.version) == Some(main_ver));
    let download_url = matching_rel
        .and_then(|r| r.download_url.clone())
        .or_else(|| find_repo_installer_url(&main_ver_str, token.as_deref()));
    let api_asset_url = matching_rel.and_then(|r| r.api_asset_url.clone());

    let notes = if let Some(cl) = fetch_commit_changelog(token.as_deref()) {
        cl
    } else if !commit_msg.is_empty() {
        commit_msg.replace("\\n", "\n")
    } else {
        release.map(|r| r.notes).unwrap_or_default()
    };

    Ok(Some(UpdateInfo {
        version: main_ver_str,
        commit_sha,
        notes,
        download_url,
        api_asset_url,
        page_url: commit_url,
    }))
}

/// Fetches a bullet-list changelog of commits pushed to `main` since `CURRENT_SHA`.
fn fetch_commit_changelog(token: Option<&str>) -> Option<String> {
    if CURRENT_SHA == "unknown" || CURRENT_SHA.is_empty() {
        return None;
    }
    let json = http_get_text(&format!("https://api.github.com/repos/{REPO}/compare/{CURRENT_SHA}...main"), token).ok()?;
    let mut lines = Vec::new();
    for msg in json_all_string_fields(&json, "message") {
        let first = msg.lines().next().unwrap_or("").trim();
        if !first.is_empty() && !first.starts_with("Merge ") {
            let bullet = format!("• {first}");
            if !lines.contains(&bullet) {
                lines.push(bullet);
            }
        }
    }
    if lines.is_empty() { None } else { Some(lines.join("\n")) }
}

/// Searches `installers/` on `main` for `Kaleido-<version>-setup.exe` (or the latest `*setup.exe`).
fn find_repo_installer_url(wanted_ver: &str, token: Option<&str>) -> Option<String> {
    let json = http_get_text(&format!("https://api.github.com/repos/{REPO}/contents/installers"), token).ok()?;
    let target_name = format!("Kaleido-{wanted_ver}-setup.exe");
    let mut best: Option<((u32, u32, u32), String)> = None;
    for url in json_all_string_fields(&json, "download_url") {
        if url.ends_with(&target_name) {
            return Some(url);
        }
        if let Some(fname) = url.rsplit('/').next() {
            if let Some(ver) = fname.strip_prefix("Kaleido-").and_then(|s| s.strip_suffix("-setup.exe")).and_then(parse_semver) {
                if best.as_ref().is_none_or(|(bv, _)| ver > *bv) {
                    best = Some((ver, url));
                }
            }
        }
    }
    // Only use a fallback installer from `installers/` if its version is at least as new as `wanted_ver`.
    let want = parse_semver(wanted_ver).unwrap_or((0, 0, 0));
    best.filter(|(v, _)| *v >= want).map(|(_, url)| url)
}

/// Downloads the setup executable, verifies it, and spawns a hidden detached helper
/// that waits for this Kaleido process to exit, runs the installer silently, and relaunches Kaleido.
fn download_and_stage(info: &UpdateInfo, on_progress: impl Fn(f32)) -> Result<(), String> {
    let url = info
        .download_url
        .as_deref()
        .or(info.api_asset_url.as_deref())
        .ok_or_else(|| "No installer executable is attached to this release yet.".to_owned())?;
    let _ = url;
    let dir = std::env::temp_dir().join("kaleido-update");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create temp update folder: {e}"))?;
    let installer = dir.join(format!("Kaleido-{}-setup.exe", info.version));
    let _ = std::fs::remove_file(&installer);

    http_download_installer(info, &installer, on_progress)?;

    // Sanity check: must be a real PE executable (> 200 KB and starts with "MZ").
    let meta = std::fs::metadata(&installer).map_err(|e| format!("Downloaded installer missing: {e}"))?;
    if meta.len() < 200_000 {
        let _ = std::fs::remove_file(&installer);
        return Err("Downloaded file is too small to be a valid installer.".to_owned());
    }
    let mut header = [0u8; 2];
    {
        use std::io::Read;
        let mut f = File::open(&installer).map_err(|e| format!("Could not verify installer: {e}"))?;
        f.read_exact(&mut header).map_err(|e| format!("Could not read installer header: {e}"))?;
    }
    if &header != b"MZ" {
        let _ = std::fs::remove_file(&installer);
        return Err("Downloaded file is not a valid Windows executable.".to_owned());
    }

    let current_exe = std::env::current_exe().unwrap_or_default();
    let pid = std::process::id();
    let script_path = dir.join("apply-update.ps1");
    let script = format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
$pidToWait = {pid}
for ($i = 0; $i -lt 100; $i++) {{
    if (-not (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 200
}}
Start-Sleep -Milliseconds 400
$installer = '{installer}'
$p = Start-Process -FilePath $installer -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/CLOSEAPPLICATIONS' -Wait -PassThru
$exe = $null
$reg = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{{61153D10-6CA5-4898-A245-204B50D515D6}}_is1' -ErrorAction SilentlyContinue
if ($reg -and $reg.InstallLocation) {{
    $cand = Join-Path $reg.InstallLocation 'Kaleido.exe'
    if (Test-Path $cand) {{ $exe = $cand }}
}}
if (-not $exe) {{
    $cand = Join-Path $env:LOCALAPPDATA 'Programs\Kaleido\Kaleido.exe'
    if (Test-Path $cand) {{ $exe = $cand }}
}}
if (-not $exe -and (Test-Path '{fallback}')) {{
    $exe = '{fallback}'
}}
if ($exe) {{
    Start-Process -FilePath $exe
}}
Remove-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue
"#,
        pid = pid,
        installer = ps_escape(&installer),
        fallback = ps_escape(&current_exe),
    );
    std::fs::write(&script_path, script).map_err(|e| format!("Could not write update script: {e}"))?;

    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &script_path.to_string_lossy(),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Could not start update helper: {e}"))?;

    Ok(())
}

fn ps_escape(p: &Path) -> String {
    p.to_string_lossy().replace('\'', "''")
}

/// Downloads the installer, trying public URL first and falling back to authenticated
/// private-repo download (resolving GitHub's signed asset redirect cleanly).
fn http_download_installer(info: &UpdateInfo, dest: &Path, on_progress: impl Fn(f32)) -> Result<(), String> {
    if let Some(url) = &info.download_url {
        match http_download_file(url, dest, None, &on_progress) {
            Ok(()) => return Ok(()),
            Err(err) if err.contains("404") || err.contains("401") || err.contains("403") => {}
            Err(err) => return Err(err),
        }
    }
    let tok = github_token().ok_or_else(|| "Repository is private and no GitHub authentication was found.".to_owned())?;
    if let Some(api_url) = &info.api_asset_url {
        let signed = http_resolve_redirect(api_url, &tok, "application/octet-stream")?;
        return http_download_file(&signed, dest, None, &on_progress);
    }
    if let Some(url) = &info.download_url {
        return http_download_file(url, dest, Some(&tok), &on_progress);
    }
    Err("No downloadable installer found.".to_owned())
}

/// Performs an HTTPS GET request via native WinHTTP and returns the UTF-8 response body.
fn http_get_text(url: &str, token: Option<&str>) -> Result<String, String> {
    let mut bytes = Vec::new();
    http_get(url, token, "application/vnd.github+json", |chunk, _| {
        bytes.extend_from_slice(chunk);
        Ok(())
    })?;
    String::from_utf8(bytes).map_err(|e| format!("Invalid UTF-8 response: {e}"))
}

/// Streams an HTTPS GET download to `dest` via WinHTTP, reporting `0.0..=1.0` progress.
fn http_download_file(url: &str, dest: &Path, token: Option<&str>, on_progress: &impl Fn(f32)) -> Result<(), String> {
    let mut file = File::create(dest).map_err(|e| format!("Could not create file: {e}"))?;
    let mut received = 0u64;
    http_get(url, token, "application/octet-stream", |chunk, total| {
        file.write_all(chunk).map_err(|e| format!("Write failed: {e}"))?;
        received += chunk.len() as u64;
        if let Some(total) = total.filter(|&t| t > 0) {
            on_progress((received as f32 / total as f32).clamp(0.0, 0.99));
        }
        Ok(())
    })?;
    file.flush().map_err(|e| format!("Flush failed: {e}"))?;
    on_progress(1.0);
    Ok(())
}

/// Performs an authenticated request with redirects disabled to capture the `Location`
/// signed blob URL (GitHub's storage rejects requests that forward `Authorization`).
fn http_resolve_redirect(url: &str, token: &str, accept: &str) -> Result<String, String> {
    unsafe {
        let (host, path, port, secure) = crack_url(url)?;
        let session = WinHttpOpen(w!("Kaleido-Updater/1.0"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if session.is_null() {
            return Err("WinHttpOpen failed".to_owned());
        }
        let result = (|| {
            let connect = WinHttpConnect(session, &host, port, 0);
            if connect.is_null() {
                return Err("Could not connect to GitHub".to_owned());
            }
            let res = (|| {
                let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
                let req = WinHttpOpenRequest(connect, w!("GET"), &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags);
                if req.is_null() {
                    return Err("WinHttpOpenRequest failed".to_owned());
                }
                let inner = (|| {
                    let disable = WINHTTP_DISABLE_REDIRECTS;
                    let _ = WinHttpSetOption(Some(req), WINHTTP_OPTION_DISABLE_FEATURE, Some(&disable.to_ne_bytes()));
                    let hdrs: Vec<u16> = format!("Accept: {accept}\r\nAuthorization: Bearer {token}\r\n").encode_utf16().collect();
                    let _ = WinHttpAddRequestHeaders(req, &hdrs, WINHTTP_ADDREQ_FLAG_ADD);
                    WinHttpSendRequest(req, None, None, 0, 0, 0).map_err(|e| format!("Request failed: {}", e.message()))?;
                    WinHttpReceiveResponse(req, std::ptr::null_mut()).map_err(|e| format!("No response: {}", e.message()))?;
                    let mut loc_buf = vec![0u16; 4096];
                    let mut loc_bytes = (loc_buf.len() * 2) as u32;
                    WinHttpQueryHeaders(
                        req,
                        WINHTTP_QUERY_LOCATION,
                        PCWSTR::null(),
                        Some(loc_buf.as_mut_ptr() as *mut _),
                        &mut loc_bytes,
                        std::ptr::null_mut(),
                    )
                    .map_err(|e| format!("No redirect Location header: {}", e.message()))?;
                    let len = (loc_bytes as usize / 2).min(loc_buf.len());
                    Ok(String::from_utf16_lossy(&loc_buf[..len]))
                })();
                let _ = WinHttpCloseHandle(req);
                inner
            })();
            let _ = WinHttpCloseHandle(connect);
            res
        })();
        let _ = WinHttpCloseHandle(session);
        result
    }
}

unsafe fn crack_url(url: &str) -> Result<(HSTRING, HSTRING, u16, bool), String> {
    unsafe {
        let wide_url: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
        let mut host_buf = vec![0u16; 256];
        let mut path_buf = vec![0u16; 4096];
        let mut comps = URL_COMPONENTS {
            dwStructSize: size_of::<URL_COMPONENTS>() as u32,
            lpszHostName: PWSTR(host_buf.as_mut_ptr()),
            dwHostNameLength: host_buf.len() as u32,
            lpszUrlPath: PWSTR(path_buf.as_mut_ptr()),
            dwUrlPathLength: path_buf.len() as u32,
            ..Default::default()
        };
        WinHttpCrackUrl(&wide_url[..wide_url.len() - 1], 0, &mut comps).map_err(|e| format!("Invalid URL: {}", e.message()))?;
        let host = HSTRING::from_wide(&host_buf[..comps.dwHostNameLength as usize]);
        let path = HSTRING::from_wide(&path_buf[..comps.dwUrlPathLength as usize]);
        let port = comps.nPort;
        let secure = comps.nScheme == WINHTTP_INTERNET_SCHEME(2); // INTERNET_SCHEME_HTTPS
        Ok((host, path, port, secure))
    }
}

fn http_get(url: &str, token: Option<&str>, accept: &str, mut on_chunk: impl FnMut(&[u8], Option<u64>) -> Result<(), String>) -> Result<(), String> {
    unsafe {
        let (host, path, port, secure) = crack_url(url)?;

        let session = WinHttpOpen(w!("Kaleido-Updater/1.0"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if session.is_null() {
            return Err("WinHttpOpen failed".to_owned());
        }
        let _ = WinHttpSetTimeouts(session, 10_000, 10_000, 15_000, 30_000);

        let result = (|| {
            let connect = WinHttpConnect(session, &host, port, 0);
            if connect.is_null() {
                return Err("Could not connect to GitHub".to_owned());
            }
            let res = (|| {
                let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
                let req = WinHttpOpenRequest(connect, w!("GET"), &path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags);
                if req.is_null() {
                    return Err("WinHttpOpenRequest failed".to_owned());
                }
                let inner = (|| {
                    let mut hdr_str = format!("Accept: {accept}\r\n");
                    if let Some(tok) = token {
                        hdr_str.push_str(&format!("Authorization: Bearer {tok}\r\n"));
                    }
                    let headers: Vec<u16> = hdr_str.encode_utf16().collect();
                    let _ = WinHttpAddRequestHeaders(req, &headers, WINHTTP_ADDREQ_FLAG_ADD);
                    WinHttpSendRequest(req, None, None, 0, 0, 0).map_err(|e| format!("Request failed: {}", e.message()))?;
                    WinHttpReceiveResponse(req, std::ptr::null_mut()).map_err(|e| format!("No response: {}", e.message()))?;

                    let mut status = 0u32;
                    let mut status_len = size_of::<u32>() as u32;
                    WinHttpQueryHeaders(
                        req,
                        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                        PCWSTR::null(),
                        Some(&mut status as *mut u32 as *mut _),
                        &mut status_len,
                        std::ptr::null_mut(),
                    )
                    .map_err(|e| format!("Status header error: {}", e.message()))?;
                    if status != 200 {
                        return Err(format!("HTTP {status}"));
                    }

                    let mut content_len = 0u32;
                    let mut len_size = size_of::<u32>() as u32;
                    let total = WinHttpQueryHeaders(
                        req,
                        WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                        PCWSTR::null(),
                        Some(&mut content_len as *mut u32 as *mut _),
                        &mut len_size,
                        std::ptr::null_mut(),
                    )
                    .ok()
                    .map(|()| content_len as u64);

                    let mut buf = vec![0u8; 32 * 1024];
                    loop {
                        let mut avail = 0u32;
                        WinHttpQueryDataAvailable(req, &mut avail).map_err(|e| format!("Read error: {}", e.message()))?;
                        if avail == 0 {
                            break;
                        }
                        let to_read = (avail as usize).min(buf.len()) as u32;
                        let mut read = 0u32;
                        WinHttpReadData(req, buf.as_mut_ptr() as *mut _, to_read, &mut read).map_err(|e| format!("Read error: {}", e.message()))?;
                        if read == 0 {
                            break;
                        }
                        on_chunk(&buf[..read as usize], total)?;
                    }
                    Ok(())
                })();
                let _ = WinHttpCloseHandle(req);
                inner
            })();
            let _ = WinHttpCloseHandle(connect);
            res
        })();
        let _ = WinHttpCloseHandle(session);
        result
    }
}

/// Parses `"v0.29.0"` or `"0.29.0"` into `(0, 29, 0)`.
pub fn parse_semver(s: &str) -> Option<(u32, u32, u32)> {
    let trimmed = s.trim().trim_start_matches('v').trim_start_matches('V');
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// Extracts `version = "X.Y.Z"` from `[workspace.package]` in `Cargo.toml`.
pub fn parse_cargo_version(toml: &str) -> Option<String> {
    let mut in_pkg = false;
    for line in toml.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_pkg = t == "[workspace.package]" || t == "[package]";
            continue;
        }
        if in_pkg {
            if let Some(rest) = t.strip_prefix("version") {
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix('=') {
                    let val = rest.trim().trim_matches('"');
                    if parse_semver(val).is_some() {
                        return Some(val.to_owned());
                    }
                }
            }
        }
    }
    None
}

/// Parses a GitHub Releases `/releases/latest` JSON payload.
pub fn parse_release_json(json: &str) -> Option<UpdateInfo> {
    let tag = json_string_field(json, "tag_name")?;
    let version = tag.trim_start_matches(['v', 'V']).to_owned();
    parse_semver(&version)?;
    let notes = json_string_field(json, "body").unwrap_or_default().replace("\\r\\n", "\n").replace("\\n", "\n");
    let page_url = json_string_field(json, "html_url").unwrap_or_else(|| format!("{REPO_URL}/releases/latest"));
    let urls = json_all_string_fields(json, "browser_download_url");
    let download_url = urls
        .iter()
        .find(|u| u.to_ascii_lowercase().ends_with("setup.exe"))
        .or_else(|| urls.iter().find(|u| u.to_ascii_lowercase().ends_with(".exe")))
        .cloned();
    // Extract the matching GitHub API asset URL (`.../releases/assets/<id>`) for private-repo downloads.
    let api_asset_url = json_all_string_fields(json, "url")
        .into_iter()
        .find(|u| u.contains("/releases/assets/"));
    Some(UpdateInfo { version, commit_sha: None, notes, download_url, api_asset_url, page_url })
}

/// Minimal JSON string-field extractor (handles escaped quotes/backslashes).
fn json_string_field(json: &str, key: &str) -> Option<String> {
    json_all_string_fields(json, key).into_iter().next()
}

fn json_all_string_fields(json: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let mut out = Vec::new();
    let mut rest = json;
    while let Some(idx) = rest.find(&needle) {
        rest = &rest[idx + needle.len()..];
        let after = rest.trim_start();
        let Some(after) = after.strip_prefix(':') else { continue };
        let after = after.trim_start();
        let Some(after) = after.strip_prefix('"') else { continue };
        let mut val = String::new();
        let mut chars = after.chars();
        let mut escaped = false;
        while let Some(ch) = chars.next() {
            if escaped {
                match ch {
                    'n' => val.push('\n'),
                    'r' => {}
                    't' => val.push('\t'),
                    '"' => val.push('"'),
                    '\\' => val.push('\\'),
                    '/' => val.push('/'),
                    other => {
                        val.push('\\');
                        val.push(other);
                    }
                }
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                break;
            } else {
                val.push(ch);
            }
        }
        out.push(val);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_and_cargo_version_parse_cleanly() {
        assert_eq!(parse_semver("v0.29.1"), Some((0, 29, 1)));
        assert_eq!(parse_semver("0.28.3"), Some((0, 28, 3)));
        assert!(parse_semver("0.29.0") > parse_semver("0.28.3"));
        let toml = "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"0.29.0\"\n";
        assert_eq!(parse_cargo_version(toml).as_deref(), Some("0.29.0"));
    }

    #[test]
    fn release_json_extracts_version_notes_and_setup_exe() {
        let json = r#"{
            "tag_name": "v0.29.0",
            "html_url": "https://github.com/inspectsoftware/Kaleido/releases/tag/v0.29.0",
            "body": "Added auto-updater.\nFixed audio sync.",
            "assets": [
                {"name": "notes.txt", "browser_download_url": "https://example.com/notes.txt"},
                {"name": "Kaleido-0.29.0-setup.exe", "browser_download_url": "https://example.com/Kaleido-0.29.0-setup.exe"}
            ]
        }"#;
        let info = parse_release_json(json).expect("release should parse");
        assert_eq!(info.version, "0.29.0");
        assert_eq!(info.download_url.as_deref(), Some("https://example.com/Kaleido-0.29.0-setup.exe"));
        assert!(info.notes.contains("Added auto-updater."));
    }
}
