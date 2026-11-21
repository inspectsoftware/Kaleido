use std::process::Command;

fn main() {
    // The icon the exe shows in Explorer, the taskbar and the Start menu.
    winresource::WindowsResource::new().set_icon("assets/icon.ico").compile().expect("embed the icon");

    // Embed the current git commit SHA so the auto-updater can detect new commits on main.
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    let sha = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=KALEIDO_GIT_SHA={sha}");
}