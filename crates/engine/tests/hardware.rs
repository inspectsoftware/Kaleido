//! Runs the real engine on this PC's display, sound devices and encoder. Not part
//! of the normal test run, because it needs a desktop session and hardware:
//!
//!   cargo test -p glassview-engine --test hardware -- --ignored --nocapture
//!
//! It leaves its files in `target/hardware-test/` so they can be checked with
//! other tools (ffprobe, a player).
use glassview_engine::{Command, Engine, Event, Quality, Settings, sources};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// Lets the engine run for `time` the way a window would: asking for the preview
/// all along. Returns how many different pictures came.
fn watch(engine: &Engine, time: Duration) -> usize {
    let (until, mut last, mut pictures) = (Instant::now() + time, 0, 0);
    while Instant::now() < until {
        if let Some(preview) = engine.preview().filter(|p| p.serial != last) {
            (last, pictures) = (preview.serial, pictures + 1);
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    pictures
}

#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn records_clips_and_takes_a_screenshot() {
    for (i, source) in sources().iter().enumerate() {
        println!("source {i}: {} at {} Hz", source.name, source.refresh);
    }
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test");
    let _ = std::fs::remove_dir_all(&folder);
    let source = std::env::var("GLASSVIEW_SOURCE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let settings = Settings {
        source,
        height: Some(720),
        fps: 60,
        quality: Quality::Medium,
        cursor: true,
        replay: Some(Duration::from_secs(30)),
        folder: folder.clone(),
        system_audio: true,
        microphone: true,
        gain: [1.0, 1.0],
        audio_kilobits: 192,
    };
    let engine = Engine::start(settings);

    watch(&engine, Duration::from_secs(2));
    let pictures = watch(&engine, Duration::from_secs(2));
    println!("{pictures} preview pictures in 2 s");
    assert!(pictures >= 40, "the preview is slow: {pictures} pictures in 2 s");
    let preview = engine.preview().expect("no preview picture");
    println!("preview {}x{}", preview.width, preview.height);
    assert!(preview.rgba.iter().any(|&b| b != 0 && b != 255), "the preview is blank");

    engine.send(Command::Record(true));
    watch(&engine, Duration::from_secs(3));
    engine.send(Command::Record(false));
    engine.send(Command::SaveClip { last: Duration::from_secs(5) });
    engine.send(Command::Screenshot);
    watch(&engine, Duration::from_secs(2));

    let snapshot = engine.snapshot();
    println!("at the end: {snapshot:#?}");
    // The three files are written on their own threads: give them a moment.
    let mut events = engine.events();
    for _ in 0..50 {
        if events.len() >= 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        events.extend(engine.events());
    }
    println!("{events:#?}");
    drop(engine);

    assert!(snapshot.problem.is_none(), "{:?}", snapshot.problem);
    // The first second is the encoder starting up; after it, every frame counts.
    let steady = &snapshot.fps_history[2..];
    assert!(steady.iter().all(|&fps| fps > 57.0), "frame rate dipped: {steady:?}");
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