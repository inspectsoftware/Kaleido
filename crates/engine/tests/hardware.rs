//! Runs the real engine on this PC's display, sound devices and encoder. Not part
//! of the normal test run, because it needs a desktop session and hardware:
//!
//!   cargo test -p glassview-engine --test hardware -- --ignored --test-threads=1 --nocapture
//!
//! One at a time: several engines capturing at once starve each other.
//!
//! It leaves its files in `target/hardware-test/` so they can be checked with
//! other tools (ffprobe, a player).
use glassview_engine::{AppTrack, Codec, Command, Engine, Event, Quality, Settings, sources};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// The codec under test: H.264 unless `GLASSVIEW_CODEC` says `hevc`.
fn codec() -> Codec {
    if std::env::var("GLASSVIEW_CODEC").as_deref() == Ok("hevc") { Codec::Hevc } else { Codec::H264 }
}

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
    println!("codecs with a hardware encoder here: {:?}", glassview_engine::codecs());
    for (i, source) in sources().iter().enumerate() {
        println!("source {i}: {} at {} Hz", source.name, source.refresh);
    }
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test");
    let _ = std::fs::remove_dir_all(&folder);
    let source = std::env::var("GLASSVIEW_SOURCE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    // 60 fps unless `GLASSVIEW_FPS` asks for another rate.
    let fps = std::env::var("GLASSVIEW_FPS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
    let settings = Settings {
        source,
        height: Some(720),
        fps,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        replay: Some(Duration::from_secs(30)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        thumbnails: Some(folder.with_file_name("hardware-test-thumbnails")),
        system_audio: true,
        microphone: true,
        separate_audio: true,
        app_tracks: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
    };
    let engine = Engine::start(settings);

    watch(&engine, Duration::from_secs(2));
    let pictures = watch(&engine, Duration::from_secs(2));
    println!("{pictures} preview pictures in 2 s");
    let state = engine.snapshot();
    assert!(pictures >= 40, "the preview is slow: {pictures} pictures in 2 s. Engine: problem {:?}, input {:?}, {} fps encoded, {} dropped", state.problem, state.input, state.encoded_fps, state.dropped);
    let preview = engine.preview().expect("no preview picture");
    println!("preview {}x{}", preview.width, preview.height);
    assert!(preview.rgba.iter().any(|&b| b != 0 && b != 255), "the preview is blank");

    engine.send(Command::Record(true));
    watch(&engine, Duration::from_secs(3));
    engine.send(Command::Record(false));
    engine.send(Command::SaveClip { last: Duration::from_secs(5) });
    engine.send(Command::Screenshot { window: false });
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
    assert!(steady.iter().all(|&rate| rate > fps as f32 * 0.95), "frame rate dipped: {steady:?}");
    let saved = |want: fn(&Event) -> bool| events.iter().any(want);
    assert!(saved(|e| matches!(e, Event::RecordingSaved(_))), "no recording");
    assert!(saved(|e| matches!(e, Event::ClipSaved(_))), "no clip");
    assert!(saved(|e| matches!(e, Event::ScreenshotSaved(_))), "no screenshot");
    assert!(!saved(|e| matches!(e, Event::Failed(_))), "something failed");
    for entry in std::fs::read_dir(&folder).unwrap() {
        let entry = entry.unwrap();
        println!("{} ({} bytes)", entry.path().display(), entry.metadata().unwrap().len());
        assert!(entry.metadata().unwrap().len() > 10_000);
        // Glassview's own thumbnail of each video, for PCs where Windows has none.
        if entry.path().extension().is_some_and(|e| e == "mp4") {
            let thumbnail = glassview_engine::thumbnail_file(&folder.with_file_name("hardware-test-thumbnails"), &entry.path());
            let read = glassview_engine::probe(&thumbnail).expect("no thumbnail was kept");
            println!("  thumbnail {:?}", read.size);
            assert!(read.size.0 >= 320 && read.size.0 <= 480, "{read:?}");
        }
        // What the library will show for it: its length, its size, its tracks.
        let info = glassview_engine::probe(&entry.path()).expect("the file cannot be read back");
        println!("  {info:?}");
        assert_eq!(info.size.1, if entry.path().extension().is_some_and(|e| e == "mp4") { 720 } else { 1080 });
        // Video, then the mix, system sound alone and the microphone alone.
        if entry.path().extension().is_some_and(|e| e == "mp4") {
            assert!(info.length > Duration::from_secs(3) && info.audio_tracks == 3, "{info:?}");
            assert_eq!(streams(&entry.path()).unwrap(), 4, "{} should have one video and three audio tracks", entry.path().display());
        }
    }
}
/// How many tracks `file` has, by Windows' own reader.
fn streams(file: &std::path::Path) -> windows::core::Result<u32> {
    use windows::{Win32::Media::MediaFoundation::*, core::HSTRING};
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), None)?;
        Ok((0..).take_while(|&stream| reader.GetNativeMediaType(stream, 0).is_ok()).count() as u32)
    }
}

/// How many video frames a player could read from `file`, using Windows' own reader.
fn readable_frames(file: &std::path::Path) -> windows::core::Result<u32> {
    use windows::{Win32::Media::MediaFoundation::*, core::HSTRING};
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), None)?;
        let mut frames = 0;
        loop {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(frames);
            }
            frames += sample.is_some() as u32;
        }
    }
}

/// Not a test of its own: the process `a_killed_recording_still_plays` starts and kills.
#[test]
#[ignore = "helper for a_killed_recording_still_plays"]
fn child_records_until_killed() {
    let Ok(folder) = std::env::var("GLASSVIEW_CHILD_FOLDER") else { return };
    let settings = Settings {
        source: 0,
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        replay: None,
        folder: folder.into(),
        per_app_folders: false,
        jpeg_screenshots: false,
        thumbnails: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
    };
    let engine = Engine::start(settings);
    std::thread::sleep(Duration::from_secs(1));
    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(3600));
}

/// The promise "a crash never costs the recording": kill the process in the middle
/// of a recording, with no chance to tidy up, and the file must still play.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_killed_recording_still_plays() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-crash");
    let _ = std::fs::remove_dir_all(&folder);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "child_records_until_killed"])
        .env("GLASSVIEW_CHILD_FOLDER", &folder)
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(7));
    child.kill().unwrap();
    child.wait().unwrap();

    let recording = std::fs::read_dir(&folder).expect("the child made no folder").flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "mp4"));
    let recording = recording.expect("the child left no recording");
    let bytes = std::fs::metadata(&recording).unwrap().len();
    let frames = readable_frames(&recording).unwrap_or_else(|e| panic!("the killed recording cannot be read: {e} ({bytes} bytes)"));
    println!("{}: {bytes} bytes, {frames} readable frames after the kill", recording.display());
    // About five seconds were recorded. Losing the last fragment is expected; losing more is not.
    assert!(frames >= 180, "only {frames} frames survived the kill");
}
/// How loud one audio track of `file` is in a 10 Hz band at the test tone, in dB,
/// by ffmpeg. The band is that narrow, and that high, so that whatever else the PC
/// is playing during the test adds next to nothing to it.
fn tone_level(file: &std::path::Path, track: usize) -> f32 {
    let run = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(file)
        .args(["-map", &format!("0:a:{track}"), "-af", "bandpass=f=9000:width_type=h:w=10,volumedetect", "-f", "null", "-"])
        .output()
        .expect("ffmpeg is needed for this test");
    let report = String::from_utf8_lossy(&run.stderr).into_owned();
    let level = report.split("mean_volume: ").nth(1).and_then(|rest| rest.split(' ').next()).and_then(|number| number.parse().ok());
    level.unwrap_or_else(|| panic!("ffmpeg gave no level for track {track}: {report}"))
}

/// Per-program capture: a tone played by ffplay must land on the track made for
/// ffplay, be in the mix, and be absent from the track for every other program.
#[test]
#[ignore = "needs a display, a hardware encoder, ffmpeg and ffplay; plays a quiet tone for a few seconds"]
fn a_program_gets_its_own_track() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-apps");
    let _ = std::fs::remove_dir_all(&folder);
    let mut tone = std::process::Command::new("ffplay")
        .args(["-nodisp", "-loglevel", "quiet", "-f", "lavfi", "-i", "sine=frequency=9000", "-volume", "15"])
        .spawn()
        .expect("ffplay is needed for this test");
    let settings = Settings {
        source: 0,
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        replay: None,
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        thumbnails: None,
        system_audio: true,
        microphone: false,
        separate_audio: true,
        app_tracks: vec![AppTrack { name: "Tone".into(), apps: vec!["FFplay".into()] }],
        gain: [1.0, 1.0],
        audio_kilobits: 192,
    };
    let engine = Engine::start(settings);
    std::thread::sleep(Duration::from_secs(1));
    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(6));
    let heard = engine.snapshot().audio_apps;
    engine.send(Command::Record(false));
    drop(engine);
    let _ = tone.kill();
    let _ = tone.wait();

    println!("programs heard: {heard:?}");
    assert!(heard.contains(&("ffplay".to_owned(), Some(0))), "ffplay was not picked up for its track");
    let recording = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "mp4")).expect("no recording");
    // Tracks: the mix, every other program, the microphone, then "Tone".
    assert_eq!(streams(&recording).unwrap(), 5);
    let (mix, others, own) = (tone_level(&recording, 0), tone_level(&recording, 1), tone_level(&recording, 3));
    println!("the tone: mix {mix} dB, other programs {others} dB, its own track {own} dB");
    assert!(own > -60.0, "the tone is missing from its own track");
    assert!(mix > -60.0, "the tone is missing from the mix");
    assert!(others < own - 20.0, "the tone leaked into the track for other programs");
}
/// A long replay buffer is kept in temporary files, clips still come out of it,
/// and the files are gone when the engine is.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_long_replay_buffer_lives_on_disk() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-long");
    let _ = std::fs::remove_dir_all(&folder);
    let temporary = std::env::temp_dir().join("Glassview");
    let ours = |name: &std::ffi::OsStr| name.to_string_lossy().starts_with(&format!("replay-{}-", std::process::id()));
    let files = || -> usize {
        let folders = std::fs::read_dir(&temporary).into_iter().flatten().flatten().filter(|entry| ours(&entry.file_name()));
        folders.map(|entry| std::fs::read_dir(entry.path()).map_or(0, |inside| inside.count())).sum()
    };
    let settings = Settings {
        source: 0,
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::High,
        cursor: true,
        // An hour of 720p60 at this quality is several gigabytes: too much for memory.
        replay: Some(Duration::from_secs(3600)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        thumbnails: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
    };
    let engine = Engine::start(settings);
    std::thread::sleep(Duration::from_secs(7));
    let snapshot = engine.snapshot();
    println!("replay: {:?}, on disk: {}, temporary files: {}", snapshot.replay, snapshot.replay_on_disk, files());
    println!("fps history {:?}, dropped {}, work {} ms, encode {} ms", snapshot.fps_history, snapshot.dropped, snapshot.work_ms, snapshot.encode_ms);
    assert!(snapshot.replay_on_disk, "an hour-long buffer should be on disk");
    assert!(files() >= 1, "no temporary file was written");
    engine.send(Command::SaveClip { last: Duration::from_secs(4) });
    let mut events = Vec::new();
    for _ in 0..50 {
        events.extend(engine.events());
        if !events.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("{events:?}");
    drop(engine);
    let Some(Event::ClipSaved(clip)) = events.first() else { panic!("no clip: {events:?}") };
    let frames = readable_frames(clip).unwrap();
    println!("the clip has {frames} readable frames");
    assert!(frames >= 220, "the clip from the disk buffer is short: {frames} frames");
    assert_eq!(files(), 0, "temporary files were left behind");
}
/// A paused stretch is left out of the file, and the file has no hole where it was.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_pause_is_left_out_of_the_recording() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-pause");
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        source: 0,
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        replay: None,
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: true,
        thumbnails: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
    };
    let engine = Engine::start(settings);
    std::thread::sleep(Duration::from_secs(1));
    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(2));
    engine.send(Command::Pause(true));
    std::thread::sleep(Duration::from_secs(3));
    let held = engine.snapshot();
    engine.send(Command::Pause(false));
    std::thread::sleep(Duration::from_secs(2));
    engine.send(Command::Screenshot { window: false });
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_secs(1));
    drop(engine);

    assert!(held.paused, "the snapshot should say the recording is paused");
    let shown = held.recording.unwrap();
    assert!(shown > Duration::from_millis(1500) && shown < Duration::from_millis(2600), "the timer ran on through the pause: {shown:?}");
    let files: Vec<PathBuf> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.path()).collect();
    let recording = files.iter().find(|p| p.extension().is_some_and(|e| e == "mp4")).expect("no recording");
    let frames = readable_frames(recording).unwrap();
    println!("{frames} frames from about 4 s recorded around a 3 s pause");
    // Four seconds at 60 fps, less the encoder's start and the wait for a keyframe to go on with.
    assert!((150..=270).contains(&frames), "the pause is in the file, or too much is missing: {frames} frames");
    // The screenshot was asked for as a JPEG.
    let picture = files.iter().find(|p| p.extension().is_some_and(|e| e == "jpg")).expect("no JPEG screenshot");
    assert_eq!(&std::fs::read(picture).unwrap()[..3], &[0xFF, 0xD8, 0xFF], "not a JPEG file");
}