//! Runs the real engine on this PC's display and encoder. Not part of the normal
//! test run, because it needs a desktop session and a hardware encoder:
//!
//!   cargo test -p glassview-engine --test hardware -- --ignored --nocapture
//!
//! It leaves its files in `target/hardware-test/` so they can be checked with
//! other tools (ffprobe, a player).
use glassview_engine::{Command, Engine, Event, Quality, Settings, sources};
use std::{path::PathBuf, time::Duration};

fn folder() -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test");
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn records_clips_and_takes_a_screenshot() {
    for (i, source) in sources().iter().enumerate() {
        println!("source {i}: {} at {} Hz", source.name, source.refresh);
    }
    let folder = folder();
    let source = std::env::var("GLASSVIEW_SOURCE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let settings = Settings { source, height: Some(720), fps: 60, quality: Quality::Medium, cursor: true, replay: Some(Duration::from_secs(30)), folder: folder.clone() };
    let engine = Engine::start(settings);

    std::thread::sleep(Duration::from_secs(4));
    println!("after 4 s: {:#?}", engine.snapshot());
    assert!(engine.preview().is_some(), "no preview picture");
    std::thread::sleep(Duration::from_millis(300));
    let preview = engine.preview().expect("no preview picture");
    println!("preview {}x{}, serial {}", preview.width, preview.height, preview.serial);
    assert!(preview.rgba.iter().any(|&b| b != 0 && b != 255), "the preview is blank");

    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(3));
    engine.send(Command::Record(false));
    engine.send(Command::SaveClip { last: Duration::from_secs(5) });
    engine.send(Command::Screenshot);
    std::thread::sleep(Duration::from_secs(2));

    let snapshot = engine.snapshot();
    println!("at the end: {snapshot:#?}");
    let events = engine.events();
    println!("{events:#?}");
    drop(engine);

    assert!(snapshot.problem.is_none(), "{:?}", snapshot.problem);
    assert!(snapshot.encoded_fps > 50.0, "encoded only {} fps", snapshot.encoded_fps);
    let saved = |want: fn(&Event) -> bool| events.iter().any(want);
    assert!(saved(|e| matches!(e, Event::RecordingSaved(_))), "no recording");
    assert!(saved(|e| matches!(e, Event::ClipSaved(_))), "no clip");
    assert!(saved(|e| matches!(e, Event::ScreenshotSaved(_))), "no screenshot");
    assert!(!saved(|e| matches!(e, Event::Failed(_))), "something failed");
    for entry in std::fs::read_dir(&folder).unwrap() {
        let entry = entry.unwrap();
        println!("{} ({} bytes)", entry.path().display(), entry.metadata().unwrap().len());
        assert!(entry.metadata().unwrap().len() > 10_000);
    }
}
