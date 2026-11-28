//! Runs the real engine on this PC's display, sound devices and encoder. Not part
//! of the normal test run, because it needs a desktop session and hardware:
//!
//!   cargo test -p kaleido-engine --test hardware -- --ignored --test-threads=1 --nocapture
//!
//! One at a time: several engines capturing at once starve each other.
//!
//! It leaves its files in `target/hardware-test/` so they can be checked with
//! other tools (ffprobe, a player).
use kaleido_engine::{AppTrack, Codec, Command, Engine, Event, ExtraSource, Heard, Quality, Resize, Settings, Target, sources};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// The codec under test: H.264 unless `KALEIDO_CODEC` says `hevc`.
fn codec() -> Codec {
    match std::env::var("KALEIDO_CODEC").as_deref() {
        Ok("hevc") => Codec::Hevc,
        Ok("av1") => Codec::Av1,
        _ => Codec::H264,
    }
}

/// Lets the engine run for `time` the way a window would: asking for the preview
/// at every frame it captures, all along. Returns how many different pictures came.
fn watch(engine: &Engine, time: Duration) -> usize {
    let (until, mut last, mut pictures) = (Instant::now() + time, 0, 0);
    while Instant::now() < until {
        if let Some(preview) = engine.preview_at(u32::MAX).filter(|p| p.serial != last) {
            (last, pictures) = (preview.serial, pictures + 1);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    pictures
}

#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn records_clips_and_takes_a_screenshot() {
    println!("codecs with a hardware encoder here: {:?}", kaleido_engine::codecs());
    for (i, source) in sources().iter().enumerate() {
        println!("source {i}: {} at {} Hz", source.name, source.refresh);
    }
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test");
    let _ = std::fs::remove_dir_all(&folder);
    let source = std::env::var("KALEIDO_SOURCE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    // 60 fps unless `KALEIDO_FPS` asks for another rate.
    let fps = std::env::var("KALEIDO_FPS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
    // 720p unless `KALEIDO_HEIGHT` asks for another height; 0 is the display's own.
    let height = std::env::var("KALEIDO_HEIGHT").ok().and_then(|s| s.parse().ok()).map_or(Some(720), |height: u32| (height > 0).then_some(height));
    let settings = Settings {
        source: Target::Display(source),
        height,
        fps,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: Some(Duration::from_secs(30)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: Some(folder.with_file_name("hardware-test-thumbnails")),
        system_audio: true,
        microphone: true,
        separate_audio: true,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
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
        // Kaleido's own thumbnail of each video, for PCs where Windows has none.
        if entry.path().extension().is_some_and(|e| e == "mp4") {
            let thumbnail = kaleido_engine::thumbnail_file(&folder.with_file_name("hardware-test-thumbnails"), &entry.path());
            let read = kaleido_engine::probe(&thumbnail).expect("no thumbnail was kept");
            println!("  thumbnail {:?}", read.size);
            assert!(read.size.0 >= 320 && read.size.0 <= 480, "{read:?}");
        }
        // What the library will show for it: its length, its size, its tracks.
        let info = kaleido_engine::probe(&entry.path()).expect("the file cannot be read back");
        println!("  {info:?}");
        // Videos at the height asked for; the screenshot at the display's own.
        assert_eq!(info.size.1, if entry.path().extension().is_some_and(|e| e == "mp4") { height.unwrap_or(sources()[source].height) } else { sources()[source].height });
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
    let Ok(folder) = std::env::var("KALEIDO_CHILD_FOLDER") else { return };
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: None,
        folder: folder.into(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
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
        .env("KALEIDO_CHILD_FOLDER", &folder)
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
    level_at(file, track, TONE)
}

/// The test tones, in Hz: soft enough to bear in headphones (the owner found
/// 9 and 7 kHz shrill), played at 5 % and faded in, and apart from each other.
const TONE: u32 = 2500;
const OTHER_TONE: u32 = 2000;

/// The same for a tone at another frequency.
fn level_at(file: &std::path::Path, track: usize, hertz: u32) -> f32 {
    let run = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(file)
        .args(["-map", &format!("0:a:{track}"), "-af", &format!("bandpass=f={hertz}:width_type=h:w=10,volumedetect"), "-f", "null", "-"])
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
        .args(["-nodisp", "-loglevel", "quiet", "-f", "lavfi", "-i", &format!("sine=frequency={TONE},afade=t=in:d=0.5"), "-volume", "5"])
        .spawn()
        .expect("ffplay is needed for this test");
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: None,
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: true,
        app_tracks: vec![AppTrack { name: "Tone".into(), apps: vec!["FFplay".into()] }],
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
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
    assert!(heard.contains(&("ffplay".to_owned(), Heard::Track(3))), "ffplay was not picked up for its track");
    let recording = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "mp4")).expect("no recording");
    // Tracks: the mix, every other program, the microphone, then "Tone".
    assert_eq!(streams(&recording).unwrap(), 5);
    let (mix, others, own) = (tone_level(&recording, 0), tone_level(&recording, 1), tone_level(&recording, 3));
    println!("the tone: mix {mix} dB, other programs {others} dB, its own track {own} dB");
    assert!(own > -60.0, "the tone is missing from its own track");
    assert!(mix > -60.0, "the tone is missing from the mix");
    // A leak would put the tone there at the level of its own track. What the
    // user's own programs play near the tone while this runs is some 20 dB under it.
    assert!(others < own - 10.0, "the tone leaked into the track for other programs");
}

/// The names of the audio tracks of a recording, as our own writer puts them
/// in its header: each track's handler box ends with its name.
fn track_names(file: &std::path::Path) -> Vec<String> {
    let bytes = std::fs::read(file).unwrap();
    let head = &bytes[..bytes.len().min(1 << 16)];
    let found = head.windows(4).enumerate().filter(|(_, word)| *word == b"hdlr").map(|(at, _)| at);
    // After "hdlr": version and flags, a zero, the handler type, 12 zero bytes, the name.
    let audio = found.filter(|&at| head.get(at + 12..at + 16) == Some(&b"soun"[..]));
    audio.map(|at| head[at + 28..].split(|&byte| byte == 0).next().map(|name| String::from_utf8_lossy(name).into_owned()).unwrap_or_default()).collect()
}

/// Tracks for programs, with nothing played by the test, so it can run while
/// the PC is in use: whatever the user's programs play takes the program
/// tracks. The file has the mix, the microphone and the program tracks, each
/// named after the program the engine says holds it; a list of programs to
/// leave out that names none playing changes nothing, and one changed while
/// sound runs takes effect.
#[test]
#[ignore = "needs a display and a hardware encoder"]
fn program_tracks_are_in_the_file_and_named() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-programs");
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: Some(Duration::from_secs(10)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: true,
        app_tracks: Vec::new(),
        program_tracks: 3,
        left_out: vec!["kaleido-no-such-program".into()],
        gain: [1.0, 1.0],
        audio_kilobits: 128,
        voice: Default::default(),
        bitrate: Some(4_000_000),
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings.clone());
    std::thread::sleep(Duration::from_secs(3));
    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(3));
    let heard = engine.snapshot().audio_apps;
    engine.send(Command::SaveClip { last: Duration::from_secs(2) });
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_secs(2));
    let events = engine.events();
    println!("programs heard: {heard:?}");
    // Leaving out one of the user's programs, while sound is captured, takes it
    // off its track and out of the mix within a second or two.
    if let Some((program, _)) = heard.first() {
        engine.send(Command::Apply(Settings { left_out: vec![program.to_uppercase()], ..settings }));
        std::thread::sleep(Duration::from_millis(2500));
        let now = engine.snapshot().audio_apps;
        println!("with {program} left out: {now:?}");
        assert!(now.iter().any(|(name, to)| name == program && *to == Heard::LeftOut), "{program} was not left out");
    }
    drop(engine);
    let saved = |clip: bool| events.iter().find_map(|event| match event {
        Event::ClipSaved(path) if clip => Some(path.clone()),
        Event::RecordingSaved(path) if !clip => Some(path.clone()),
        _ => None,
    });
    let (recording, clip) = (saved(false).expect("no recording"), saved(true).expect("no clip"));
    assert_eq!(streams(&recording).unwrap(), 6, "the video and five audio tracks");
    assert_eq!(streams(&clip).unwrap(), 6, "the clip carries every track");
    assert!(heard.iter().all(|(_, to)| *to != Heard::LeftOut), "nothing playing was to be left out");
    let names = track_names(&recording);
    println!("tracks: {names:?}");
    assert_eq!(names.len(), 5);
    assert_eq!(names[..2], ["Everything", "Microphone"]);
    // The recording was named when it started; a program may have taken a
    // track since, but none gives one up.
    for (track, name) in names.iter().enumerate().skip(2) {
        let holder = heard.iter().find(|(_, to)| *to == Heard::Track(track)).map(|(program, _)| program);
        match holder {
            Some(program) => assert!(name == program || *name == format!("Program {}", track - 1), "track {track} is named {name} but holds {program}"),
            None => assert_eq!(*name, format!("Program {}", track - 1), "track {track} is held by nobody"),
        }
    }
}

/// Tracks for programs and a program left out: a tone from ffplay takes a
/// program track named after it and is in the mix; another tone, from a copy
/// of ffplay under another name that is left out, is on no track and not in
/// the mix.
#[test]
#[ignore = "needs a display, a hardware encoder, ffmpeg and ffplay; plays two quiet tones for a few seconds"]
fn a_program_takes_a_track_and_one_left_out_is_heard_nowhere() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-left-out");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let found = std::process::Command::new("where").arg("ffplay").output().expect("ffplay is needed for this test");
    let ffplay = String::from_utf8_lossy(&found.stdout).lines().next().map(str::trim).map(PathBuf::from).expect("ffplay is needed for this test");
    let copy = folder.join("kaleido-quiet-tone.exe");
    std::fs::copy(&ffplay, &copy).unwrap();
    let play = |program: &std::path::Path, hertz: u32| {
        std::process::Command::new(program).args(["-nodisp", "-loglevel", "quiet", "-f", "lavfi", "-i", &format!("sine=frequency={hertz},afade=t=in:d=0.5"), "-volume", "5"]).current_dir(ffplay.parent().unwrap()).spawn().unwrap()
    };
    let mut tones = [play(&ffplay, TONE), play(&copy, OTHER_TONE)];
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: Some(Duration::from_secs(10)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: true,
        app_tracks: Vec::new(),
        program_tracks: 4,
        left_out: vec!["Kaleido-Quiet-Tone".into()],
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    // Long enough for both to be found and the tone to take its track before the file starts.
    std::thread::sleep(Duration::from_secs(3));
    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(5));
    let heard = engine.snapshot().audio_apps;
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_secs(1));
    let events = engine.events();
    drop(engine);
    for tone in &mut tones {
        let _ = tone.kill();
        let _ = tone.wait();
    }

    println!("programs heard: {heard:?}");
    assert!(heard.contains(&("kaleido-quiet-tone".to_owned(), Heard::LeftOut)), "the copy was not left out");
    // The user's own programs may have taken tracks first.
    let Some(&(_, Heard::Track(own))) = heard.iter().find(|(name, _)| name == "ffplay") else { panic!("ffplay took no track") };
    let recording = events.iter().find_map(|event| if let Event::RecordingSaved(path) = event { Some(path.clone()) } else { None }).expect("no recording");
    // The video, the mix, the microphone and four program tracks.
    assert_eq!(streams(&recording).unwrap(), 7);
    assert_eq!(track_names(&recording)[own], "ffplay");
    let (mix, on_its_track) = (level_at(&recording, 0, TONE), level_at(&recording, own, TONE));
    println!("the tone: mix {mix} dB, its own track {on_its_track} dB");
    assert!(on_its_track > -60.0 && mix > -60.0, "the tone is missing from its track or the mix");
    // Left out, the other tone would be there at the level of the first.
    for track in 0..6 {
        let left_out = level_at(&recording, track, OTHER_TONE);
        println!("the left out tone on track {track}: {left_out} dB");
        assert!(left_out < on_its_track - 10.0, "the left out tone is on track {track}");
    }
}
/// A long replay buffer is kept in temporary files, clips still come out of it,
/// and the files are gone when the engine is.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_long_replay_buffer_lives_on_disk() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-long");
    let _ = std::fs::remove_dir_all(&folder);
    let temporary = std::env::temp_dir().join("Kaleido");
    let ours = |name: &std::ffi::OsStr| name.to_string_lossy().starts_with(&format!("replay-{}-", std::process::id()));
    let files = || -> usize {
        let folders = std::fs::read_dir(&temporary).into_iter().flatten().flatten().filter(|entry| ours(&entry.file_name()));
        folders.map(|entry| std::fs::read_dir(entry.path()).map_or(0, |inside| inside.count())).sum()
    };
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::High,
        cursor: true,
        clicks: false,
        // An hour of 720p60 at this quality is several gigabytes: too much for memory.
        replay: Some(Duration::from_secs(3600)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    std::thread::sleep(Duration::from_secs(7));
    let snapshot = engine.snapshot();
    println!("replay: {:?}, on disk: {}, temporary files: {}", snapshot.replay, snapshot.replay_on_disk, files());
    println!("fps history {:?}, dropped {}, work {} ms, encode {} ms", snapshot.fps_history, snapshot.dropped, snapshot.work_ms, snapshot.encode_ms);
    assert!(snapshot.replay_on_disk, "an hour-long buffer should be on disk");
    assert!(files() >= 1, "no temporary file was written");
    engine.send(Command::SaveClip { last: Duration::from_millis(2500) });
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
    // Never shorter than the 2.5 s asked for (150 frames, less the few still in
    // the encoder), and up to 2 s longer: it starts on a keyframe.
    assert!((142..=280).contains(&frames), "the clip from the disk buffer is not the part asked for: {frames} frames");
    assert_eq!(files(), 0, "temporary files were left behind");
}
/// A paused stretch is left out of the file, and the file has no hole where it was.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_pause_is_left_out_of_the_recording() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-pause");
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: None,
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: true,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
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
/// Bookmarks set while recording are kept with the file at the right moments, a
/// clip carries the ones it reaches back to, and a trimmed copy is the part
/// asked for: it starts on the keyframe before the start, keeps every track,
/// and its pictures can be looked at one by one.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_recording_keeps_its_bookmarks_and_can_be_trimmed() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-trim");
    let beside = folder.with_file_name("hardware-test-trim-data");
    let _ = std::fs::remove_dir_all(&folder);
    let _ = std::fs::remove_dir_all(&beside);
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: Some(Duration::from_secs(30)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: Some(beside.clone()),
        system_audio: true,
        microphone: true,
        separate_audio: true,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        // Push to talk on Scroll Lock, which nobody is holding: the microphone must be silent.
        // With noise suppression and the tone control running too, so that they are met by real sound.
        voice: kaleido_engine::Voice { key: Some((0x91, false)), limiter: true, suppress: Some(18.0), tone: [3.0, 0.0, -3.0], ..Default::default() },
        bitrate: Some(4_000_000),
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    std::thread::sleep(Duration::from_secs(3));
    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(2));
    engine.send(Command::Bookmark);
    std::thread::sleep(Duration::from_secs(3));
    engine.send(Command::Bookmark);
    std::thread::sleep(Duration::from_secs(2));
    engine.send(Command::SaveClip { last: Duration::from_millis(2500) });
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_secs(2));
    let events = engine.events();
    drop(engine);
    assert_eq!(events.iter().filter(|event| matches!(event, Event::Bookmarked)).count(), 2, "{events:?}");
    let saved = |clip: bool| events.iter().find_map(|event| match event {
        Event::ClipSaved(path) if clip => Some(path.clone()),
        Event::RecordingSaved(path) if !clip => Some(path.clone()),
        _ => None,
    });
    let (recording, clip) = (saved(false).expect("no recording"), saved(true).expect("no clip"));

    // The recording starts on a keyframe up to 2 s before Record, so its marks
    // fall 2 to 4 s and 5 to 7 s in.
    let marks = kaleido_engine::marks(&beside, &recording);
    println!("recording marks: {marks:?}");
    assert_eq!(marks.len(), 2);
    assert!((1.8..4.3).contains(&marks[0].as_secs_f32()) && (4.8..7.3).contains(&marks[1].as_secs_f32()), "{marks:?}");
    assert!((2.8..3.2).contains(&(marks[1] - marks[0]).as_secs_f32()), "the marks were set 3 s apart: {marks:?}");
    // The clip of the last 2.5 s starts on a keyframe up to 2 s earlier: after the
    // first mark, set 5 s before it, and before the second, set 2 s before it.
    let clip_marks = kaleido_engine::marks(&beside, &clip);
    println!("clip marks: {clip_marks:?}");
    assert_eq!(clip_marks.len(), 1);
    assert!((0.0..2.6).contains(&clip_marks[0].as_secs_f32()), "{clip_marks:?}");

    // Track 3 is the microphone alone, and its talk key was never held.
    let microphone = std::process::Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&recording).args(["-map", "0:a:2", "-f", "s16le", "-"]).output().expect("ffmpeg is needed for this test");
    let loudest = microphone.stdout.chunks_exact(2).map(|sample| i16::from_le_bytes([sample[0], sample[1]]).unsigned_abs()).max().unwrap_or(u16::MAX);
    println!("microphone track: {} samples, the loudest {loudest} of 32767", microphone.stdout.len() / 2);
    assert!(microphone.stdout.len() > 100_000 && loudest <= 2, "the microphone should be silent with its talk key up");
    // The bit rate was set to 4 Mb/s, where automatic would be 7.7. The encoder
    // treats it as a ceiling: a still screen takes far less, so only "not above"
    // can be checked here.
    let megabits = std::fs::metadata(&recording).unwrap().len() as f32 * 8.0 / 1e6 / kaleido_engine::probe(&recording).unwrap().length.as_secs_f32();
    println!("recording: {megabits:.1} Mb/s in all");
    assert!(megabits < 5.2, "4 Mb/s of video and three sound tracks were asked for: {megabits:.1} Mb/s");

    // Trim both kinds of file: the recording is fragmented, the clip is not.
    let whole = kaleido_engine::probe(&recording).unwrap();
    // And parts that start inside the first two seconds, before the second keyframe.
    for (n, (source, from, to)) in [(&recording, 2.5, 5.0), (&recording, 0.5, 1.5), (&clip, 1.0, 3.0f32)].into_iter().enumerate() {
        let cut = source.with_file_name(format!("{} trim {n}.mp4", source.file_stem().unwrap().to_string_lossy()));
        kaleido_engine::trim(source, Duration::from_secs_f32(from), Duration::from_secs_f32(to), &cut).expect("the copy failed");
        let part = kaleido_engine::probe(&cut).expect("the copy cannot be read back");
        println!("trimmed {from} to {to} s: {part:?}");
        // From the keyframe at or before `from` (they are 2 s apart) to `to`.
        let length = part.length.as_secs_f32();
        assert!(length >= to - from - 0.1 && length <= to - from + 2.2, "{part:?}");
        assert_eq!((part.size, part.audio_tracks, &part.codec), (whole.size, whole.audio_tracks, &whole.codec));
        assert!(readable_frames(&cut).unwrap() as f32 >= (to - from) * 55.0);

        // Windows decodes H.264 everywhere; HEVC only with an extra codec.
        match kaleido_engine::Viewer::open(&cut) {
            Some(mut viewer) => {
                for at in [1.0, 1.5, 0.2] {
                    let (width, height, rgba) = viewer.frame(Duration::from_secs_f32(at)).expect("no picture");
                    assert_eq!((width, height, rgba.len()), (1280, 720, 1280 * 720 * 4));
                    assert!(rgba.chunks_exact(4).any(|pixel| pixel[..3] != rgba[..3]), "the picture at {at} s is one flat colour");
                }
                assert!(viewer.frame(part.length).is_some(), "at the very end, the last picture should stand");
            }
            None => assert_ne!(codec(), Codec::H264, "an H.264 file could not be opened for viewing"),
        }
    }
    // A whole file reads through to its end. One cut off in the middle of its data is told apart.
    let (pictures, last) = kaleido_engine::verify(&clip).expect("the clip should read through");
    println!("the clip reads through: {pictures} pictures, the last at {last:?}");
    assert!(pictures >= 140 && last > Duration::from_secs(2));
    let bytes = std::fs::read(&clip).unwrap();
    let cut = folder.join("cut off.mp4");
    std::fs::write(&cut, &bytes[..bytes.len() * 2 / 3]).unwrap();
    println!("two thirds of it: {:?}", kaleido_engine::verify(&cut));
    assert!(kaleido_engine::verify(&cut).is_err(), "a file with a third missing is not whole");
    assert!(kaleido_engine::verify(&folder.join("not there.mp4")).is_err());
    // A GIF of two seconds of the clip: 30 pictures, 480 wide, that another
    // program reads. Only where Windows can decode the video.
    let moving = folder.join("clip.gif");
    match kaleido_engine::gif(&clip, Duration::from_millis(500), Duration::from_millis(2500), &moving) {
        Ok(()) => {
            let read = std::process::Command::new("ffprobe").args(["-v", "error", "-count_frames", "-show_entries", "stream=codec_name,width,height,nb_read_frames", "-of", "csv=p=0"]).arg(&moving).output().expect("ffprobe is needed for this test");
            let seen = String::from_utf8_lossy(&read.stdout).trim().to_owned();
            println!("the GIF, as ffprobe reads it: {seen} ({} bytes)", std::fs::metadata(&moving).unwrap().len());
            assert_eq!(seen, "gif,480,270,30");
            assert_eq!(kaleido_engine::probe(&moving).map(|info| (info.size, info.codec)), Some(((480, 270), "GIF".to_owned())));
        }
        Err(why) => {
            println!("no GIF: {why}");
            assert_ne!(codec(), Codec::H264, "an H.264 clip could not be turned into a GIF");
            assert!(!moving.exists());
        }
    }
    assert!(kaleido_engine::trim(&recording, Duration::from_secs(50), Duration::from_secs(60), &folder.join("nothing.mp4")).is_err(), "a part past the end is no file");
    assert!(!folder.join("nothing.mp4").exists());
}
/// A look at how steady capture is on this PC right now: every time capture
/// stops with a reason, and every time instant replay starts afresh (which is
/// what a reopened capture does), over twenty seconds. It asserts nothing, and
/// only runs when asked for by name: set `KALEIDO_WATCH=1`.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn watch_capture_for_twenty_seconds() {
    if std::env::var_os("KALEIDO_WATCH").is_none() {
        return;
    }
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-watch");
    let settings = Settings {
        source: Target::Display(std::env::var("KALEIDO_SOURCE").ok().and_then(|s| s.parse().ok()).unwrap_or(0)),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: Some(Duration::from_secs(60)),
        folder,
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    let started = Instant::now();
    let (mut problem, mut kept, mut restarts, mut stops) = (None, Duration::ZERO, 0, 0);
    let (mut dropped, mut second) = (0, 0);
    while started.elapsed() < Duration::from_secs(20) {
        let state = engine.snapshot();
        if state.problem != problem {
            println!("{:6.2} s: problem {:?}", started.elapsed().as_secs_f32(), state.problem);
            stops += state.problem.is_some() as u32;
            problem = state.problem.clone();
        }
        let now = state.replay.map_or(Duration::ZERO, |(kept, _)| kept);
        if now + Duration::from_millis(500) < kept {
            println!("{:6.2} s: instant replay started afresh (it held {kept:?})", started.elapsed().as_secs_f32());
            restarts += 1;
        }
        kept = now;
        // Each second: frames dropped in it, and how much replay holds.
        if started.elapsed().as_secs() > second {
            second = started.elapsed().as_secs();
            print!("[{second}s {:.1}s kept, {} dropped] ", kept.as_secs_f32(), state.dropped - dropped);
            dropped = state.dropped;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let state = engine.snapshot();
    println!("after 20 s: {stops} stops, {restarts} restarts, replay holds {:?}, {} dropped, {:.1} fps", state.replay.map(|(kept, _)| kept), state.dropped, state.encoded_fps);
}
/// When Windows takes the desktop away for a moment, the recording goes on in
/// the same file. When capture has to start again, it goes on in a new one.
/// Both are set off by the engine's own test switch: the real causes (a game
/// going fullscreen, a change of display mode) would disturb the display.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_lost_desktop_does_not_end_the_recording() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-lost");
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: None,
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    std::thread::sleep(Duration::from_secs(1));
    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(2));

    kaleido_engine::lose_desktop(false);
    std::thread::sleep(Duration::from_secs(2));
    let (state, events) = (engine.snapshot(), engine.events());
    println!("after the desktop was lost and got back: recording {:?}, recovered {}, frozen {}, {events:?}", state.recording, state.recovered, state.frozen);
    assert!(state.recording.is_some_and(|time| time > Duration::from_secs(3)), "the recording should have gone on: {:?}", state.recording);
    assert_eq!((state.recovered, state.frozen, &state.problem), (1, false, &None));
    assert!(events.is_empty(), "nothing should have been saved or have failed: {events:?}");

    kaleido_engine::lose_desktop(true);
    std::thread::sleep(Duration::from_secs(4));
    let state = engine.snapshot();
    println!("after capture started again: recording {:?}, problem {:?}", state.recording, state.problem);
    assert!(state.recording.is_some(), "the recording should have started again in a new file");
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_millis(1500));
    let events = engine.events();
    drop(engine);
    println!("{events:?}");

    let files: Vec<&PathBuf> = events.iter().filter_map(|event| if let Event::RecordingSaved(path) = event { Some(path) } else { None }).collect();
    assert_eq!(files.len(), 2, "one file up to the restart of capture, one after");
    assert_eq!(events.iter().filter(|event| matches!(event, Event::Failed(why) if why.contains("new file"))).count(), 1, "the user should be told once");
    assert_eq!(events.len(), 3, "{events:?}");
    // The first holds the four seconds up to the restart, the loss in its middle included.
    let first = kaleido_engine::probe(files[0]).expect("the first file cannot be read");
    println!("first file: {first:?}, {} frames", readable_frames(files[0]).unwrap());
    assert!((3.5..6.5).contains(&first.length.as_secs_f32()), "{first:?}");
    // Asking Windows for the desktop again takes a moment, in which the last
    // picture stands: up to a second of the four may be missing as frames.
    assert!(readable_frames(files[0]).unwrap() >= 170);
    assert!(readable_frames(files[1]).unwrap() >= 60, "the second file is short");
}
/// With `Resize::Fit`, capture starting again at another size (here the same
/// size, set off by the test switch) keeps the recording in its one file: the
/// encoder, the file and the replay buffer never notice.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_change_of_size_keeps_the_recording_in_one_file() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-resize");
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: Some(Duration::from_secs(30)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::Fit,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        left_out: Vec::new(),
        program_tracks: 0,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    std::thread::sleep(Duration::from_secs(1));
    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(2));
    let before = engine.snapshot().replay.map(|(kept, _)| kept).unwrap_or_default();
    kaleido_engine::lose_desktop(true);
    std::thread::sleep(Duration::from_secs(3));
    let state = engine.snapshot();
    println!("after capture started again: recording {:?}, replay {:?} (was {before:?}), problem {:?}", state.recording, state.replay, state.problem);
    assert!(state.recording.is_some_and(|time| time > Duration::from_secs(4)), "the same recording should have gone on: {:?}", state.recording);
    assert!(state.replay.is_some_and(|(kept, _)| kept > before), "instant replay should have kept its buffer");
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_millis(1500));
    let events = engine.events();
    drop(engine);
    println!("{events:?}");
    let files: Vec<&PathBuf> = events.iter().filter_map(|event| if let Event::RecordingSaved(path) = event { Some(path) } else { None }).collect();
    assert_eq!(files.len(), 1, "one file, through the restart of capture");
    assert!(!events.iter().any(|event| matches!(event, Event::Failed(_))), "nothing should have failed: {events:?}");
    let info = kaleido_engine::probe(files[0]).expect("the file cannot be read");
    println!("{info:?}, {} frames", readable_frames(files[0]).unwrap());
    assert!((4.0..7.0).contains(&info.length.as_secs_f32()), "{info:?}");
}

/// A stand-in window for capture tests: a plain magenta rectangle. Windows only
/// captures what a window has painted, and a window only paints what is on a
/// display, so it has to be on screen. It is kept out of the user's way all the
/// same: behind every other window, let through for clicks, and one part in 255
/// opaque, which the eye does not see and capture does not care about. Its own
/// thread answers Windows for it.
struct StandIn {
    handle: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl StandIn {
    fn open(width: i32, height: i32) -> Self {
        use windows::{
            Win32::{
                Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM},
                Graphics::Gdi::CreateSolidBrush,
                UI::WindowsAndMessaging::*,
            },
            core::w,
        };
        unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            unsafe {
                if message == WM_DESTROY {
                    PostQuitMessage(0);
                }
                DefWindowProcW(window, message, wparam, lparam)
            }
        }
        let (tell, told) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || unsafe {
            // Blue and red full, green none.
            let class = WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: w!("KaleidoStandIn"), hbrBackground: CreateSolidBrush(COLORREF(0x00FF_00FF)), ..Default::default() };
            RegisterClassW(&class);
            let window = CreateWindowExW(WS_EX_LAYERED | WS_EX_TRANSPARENT, w!("KaleidoStandIn"), w!("Kaleido stand-in"), WS_POPUP, 40, 40, width, height, None, None, None, None).unwrap();
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), 1, LWA_ALPHA);
            let _ = SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            tell.send(window.0 as isize).unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                DispatchMessageW(&message);
            }
        });
        Self { handle: told.recv().unwrap(), thread: Some(thread) }
    }

    fn resize(&self, width: i32, height: i32) {
        use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
        unsafe { SetWindowPos(HWND(self.handle as _), None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).unwrap() };
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        use windows::Win32::{Foundation::{HWND, LPARAM, WPARAM}, UI::WindowsAndMessaging::*};
        unsafe {
            let _ = PostMessageW(Some(HWND(self.handle as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One window is captured, not the display it is on: the picture is the window's
/// own, at the window's size. When the window settles on another size, capture
/// follows and the recording goes on in a new file. When it closes, the engine
/// says so.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_window_is_captured_by_itself() {
    let stand_in = StandIn::open(640, 360);
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-window");
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        source: Target::Window(stand_in.handle),
        height: None,
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: false,
        clicks: false,
        replay: None,
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    watch(&engine, Duration::from_secs(2));
    let state = engine.snapshot();
    println!("capturing {:?} at {:?}, problem {:?}", state.source, state.input, state.problem);
    assert_eq!((state.input, &state.problem), ((640, 360), &None));
    assert_eq!(state.source, "Kaleido stand-in");
    let preview = engine.preview().expect("no picture of the window");
    let magenta = preview.rgba.chunks_exact(4).filter(|pixel| pixel[0] > 200 && pixel[1] < 60 && pixel[2] > 200).count();
    println!("{magenta} of {} pixels are the window's colour", preview.rgba.len() / 4);
    assert!(magenta * 10 > preview.rgba.len() / 4 * 9, "the picture is not the window");

    engine.send(Command::Record(true));
    watch(&engine, Duration::from_secs(2));
    stand_in.resize(800, 450);
    watch(&engine, Duration::from_secs(5));
    let state = engine.snapshot();
    println!("after the resize: {:?}, recording {:?}, problem {:?}", state.input, state.recording, state.problem);
    assert_eq!(state.input, (800, 450), "capture should have followed the window's new size");
    assert!(state.recording.is_some(), "the recording should have gone on");
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_millis(1500));
    let events = engine.events();

    drop(stand_in);
    std::thread::sleep(Duration::from_secs(3));
    let gone = engine.snapshot().problem;
    println!("after the window closed: {gone:?}");
    assert!(gone.is_some_and(|why| why.contains("gone")), "the engine should say that the window is gone");
    drop(engine);

    let sizes: Vec<(u32, u32)> = events.iter().filter_map(|event| if let Event::RecordingSaved(path) = event { kaleido_engine::probe(path).map(|info| info.size) } else { None }).collect();
    assert_eq!(sizes, [(640, 360), (800, 450)], "one file at each size: {events:?}");
}
/// A part of a display is recorded at that part's own size, a screenshot is of
/// that part, and a mouse click draws a ring round the pointer. The part is
/// laid round the pointer, wherever the user has left it; the click is the
/// engine's pretend one, so the user's mouse is not touched.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_part_of_the_display_is_recorded_with_its_clicks() {
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        UI::WindowsAndMessaging::GetCursorPos,
    };
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-region");
    let _ = std::fs::remove_dir_all(&folder);
    // The display the pointer is on: the primary one starts at 0,0 on the desktop
    // and is the engine's display 0; with two displays the other is display 1.
    let mut pointer = POINT::default();
    let mut display = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        GetCursorPos(&mut pointer).unwrap();
        let _ = GetMonitorInfoW(MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST), &mut display);
    }
    let area = display.rcMonitor;
    let index = if (area.left, area.top) == (0, 0) { 0 } else { 1 };
    let on_display = sources().iter().filter(|source| matches!(source.target, Target::Display(_))).count() <= 2;
    // The pointer's place on that display, and the part laid round it.
    let pointer = POINT { x: pointer.x - area.left, y: pointer.y - area.top };
    let _ = pointer;
    let (left, top) = ((pointer.x - 640).clamp(0, area.right - area.left - 1280) as u32, (pointer.y - 360).clamp(0, area.bottom - area.top - 720) as u32);
    println!("the pointer is at {},{} on display {index}", pointer.x, pointer.y);
    let settings = Settings {
        source: Target::Region(index, [left, top, 1280, 720]),
        height: None,
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: true,
        replay: None,
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    watch(&engine, Duration::from_secs(2));
    let state = engine.snapshot();
    println!("capturing {:?} at {:?}", state.source, state.input);
    assert_eq!((state.input, state.output, &state.problem), ((1280, 720), (1280, 720), &None));

    // Ring-coloured pixels in the picture, before and during a click. The whole
    // picture is counted: the user may be moving the mouse while this runs.
    let ring = |engine: &Engine| {
        let picture = engine.preview().expect("no preview");
        assert_eq!((picture.width, picture.height), (1280, 720));
        picture.rgba.chunks_exact(4).filter(|pixel| pixel[0] > 230 && (190..=240).contains(&pixel[1]) && pixel[2] < 60).count()
    };
    let before = ring(&engine);
    kaleido_engine::pretend_click(true);
    watch(&engine, Duration::from_millis(500));
    let during = ring(&engine);
    kaleido_engine::pretend_click(false);
    // The ring is only in the picture if the pointer still is: the user may have
    // moved it to another display, or out of the part, while this ran.
    let mut now = POINT::default();
    unsafe { GetCursorPos(&mut now).unwrap() };
    let (x, y) = (now.x - area.left - left as i32, now.y - area.top - top as i32);
    let stayed = on_display && (25..1255).contains(&x) && (25..695).contains(&y);
    println!("ring-coloured pixels: {before} before the click, {during} during it (the pointer stayed in the part: {stayed})");
    if stayed {
        assert!(during >= before + 200, "no ring was drawn round the pointer");
    }
    engine.send(Command::Record(true));
    watch(&engine, Duration::from_secs(2));
    engine.send(Command::Screenshot { window: false });
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_millis(1500));
    let events = engine.events();
    drop(engine);
    for event in &events {
        let (Event::RecordingSaved(path) | Event::ScreenshotSaved(path)) = event else { panic!("{events:?}") };
        let held = kaleido_engine::probe(path).expect("the file cannot be read");
        println!("{}: {:?}", path.file_name().unwrap().to_string_lossy(), held.size);
        assert_eq!(held.size, (1280, 720));
    }
    assert_eq!(events.len(), 2, "{events:?}");
}
/// A picture of the pointer as the engine draws it, for a person to look at: a
/// small part of the display round the pointer, saved as a screenshot. Only runs
/// when asked for by name: set `KALEIDO_WATCH=1`.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_picture_of_the_pointer() {
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        UI::WindowsAndMessaging::GetCursorPos,
    };
    if std::env::var_os("KALEIDO_WATCH").is_none() {
        return;
    }
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-pointer");
    let _ = std::fs::remove_dir_all(&folder);
    let mut pointer = POINT::default();
    let mut display = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        GetCursorPos(&mut pointer).unwrap();
        let _ = GetMonitorInfoW(MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST), &mut display);
    }
    let area = display.rcMonitor;
    let index = if (area.left, area.top) == (0, 0) { 0 } else { 1 };
    let (left, top) = ((pointer.x - area.left - 80).clamp(0, area.right - area.left - 160) as u32, (pointer.y - area.top - 60).clamp(0, area.bottom - area.top - 120) as u32);
    let settings = Settings {
        source: Target::Region(index, [left, top, 160, 120]),
        height: None,
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: true,
        replay: None,
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: false,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    watch(&engine, Duration::from_secs(1));
    kaleido_engine::pretend_click(true);
    watch(&engine, Duration::from_millis(300));
    engine.send(Command::Screenshot { window: false });
    watch(&engine, Duration::from_millis(800));
    kaleido_engine::pretend_click(false);
    println!("{:?}", engine.events());
}
/// A live stream reaches an RTMP server whole. ffmpeg plays the server, on this
/// PC only, and writes down what it is sent; nothing leaves the machine.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_stream_reaches_a_server() {
    use kaleido_engine::StreamTo;
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-stream");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let taken = folder.join("taken.flv");
    let mut server = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "flv", "-listen", "1", "-timeout", "20", "-i", "rtmp://127.0.0.1:19350/live/secret-key", "-c", "copy", "-f", "flv"])
        .arg(&taken)
        .spawn()
        .expect("ffmpeg is needed for this test");
    std::thread::sleep(Duration::from_millis(1500));
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: Codec::H264,
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: None,
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: true,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: Some(6_000_000),
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings.clone());
    std::thread::sleep(Duration::from_secs(1));
    engine.send(Command::Stream(Some(StreamTo { url: "rtmp://127.0.0.1:19350/live".into(), key: "secret-key".into(), extra_destinations: Vec::new(), adaptive_bitrate: false, height: Some(720), fps: 60, bitrate: 6_000_000, delay: Duration::ZERO, mute_apps: Vec::new() })));
    std::thread::sleep(Duration::from_secs(6));
    let state = engine.snapshot();
    println!("streaming {:?}, live {}, {:.2} Mb/s, {} skipped, encoder {:?}", state.streaming, state.stream_live, state.stream_megabits, state.stream_skipped, state.encoder);
    assert!(state.stream_live && state.streaming.is_some_and(|time| time > Duration::from_secs(5)), "the stream is not being taken");
    assert!(state.stream_megabits > 0.05 && state.stream_skipped == 0);
    // The server goes away in the middle. Another takes its place: the stream
    // finds it by itself and goes on. A recording made meanwhile is whole.
    engine.send(Command::Record(true));
    server.kill().unwrap();
    let _ = server.wait();
    let again = folder.join("taken again.flv");
    let mut server = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "flv", "-listen", "1", "-timeout", "20", "-i", "rtmp://127.0.0.1:19350/live/secret-key", "-c", "copy", "-f", "flv"])
        .arg(&again)
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(8));
    let state = engine.snapshot();
    println!("after the server was replaced: live {}, {:.2} Mb/s, {} skipped, recording {:?}", state.stream_live, state.stream_megabits, state.stream_skipped, state.recording);
    assert!(state.stream_live && state.stream_megabits > 0.05, "the stream did not find the new server");
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_secs(1));
    let recorded: Vec<PathBuf> = engine.events().into_iter().filter_map(|event| if let Event::RecordingSaved(path) = event { Some(path) } else { None }).collect();
    assert_eq!(recorded.len(), 1, "one recording was made while live");
    assert!(readable_frames(&recorded[0]).unwrap() > 400, "the recording made while the stream was being mended has holes");
    let taken = again;
    engine.send(Command::Stream(None));
    std::thread::sleep(Duration::from_millis(700));
    assert!(engine.snapshot().streaming.is_none(), "the stream should have ended");
    let events = engine.events();
    assert!(events.is_empty(), "{events:?}");

    // What cannot work is refused in words, at once.
    engine.send(Command::Stream(Some(StreamTo { url: "https://live.example/app".into(), key: "k".into(), extra_destinations: Vec::new(), adaptive_bitrate: false, height: Some(720), fps: 60, bitrate: 6_000_000, delay: Duration::ZERO, mute_apps: Vec::new() })));
    engine.send(Command::Stream(Some(StreamTo { url: "rtmps://127.0.0.1:19350/live".into(), key: "".into(), extra_destinations: Vec::new(), adaptive_bitrate: false, height: Some(720), fps: 60, bitrate: 6_000_000, delay: Duration::ZERO, mute_apps: Vec::new() })));
    std::thread::sleep(Duration::from_millis(500));
    let refused: Vec<String> = engine.events().into_iter().filter_map(|event| if let Event::Failed(why) = event { Some(why) } else { None }).collect();
    println!("{refused:?}");
    assert!(refused.len() == 2 && refused[0].contains("rtmp://") && refused[1].contains("key"), "{refused:?}");
    drop(engine);

    // The server ends when its sender has gone.
    let ended = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        server.try_wait().is_ok_and(|status| status.is_some())
    });
    if !ended {
        let _ = server.kill();
    }
    assert!(ended, "the server was still waiting: the stream never closed");
    let read = std::process::Command::new("ffprobe").args(["-v", "error", "-count_packets", "-show_entries", "stream=codec_name,width,height,nb_read_packets", "-of", "csv=p=0"]).arg(&taken).output().unwrap();
    let seen = String::from_utf8_lossy(&read.stdout).replace("\r\n", "\n");
    println!("what the server took:\n{seen}");
    let lines: Vec<Vec<&str>> = seen.lines().map(|line| line.split(',').collect()).collect();
    let video = lines.iter().find(|line| line[0] == "h264").expect("no picture arrived");
    let sound = lines.iter().find(|line| line[0] == "aac").expect("no sound arrived");
    assert_eq!(&video[1..3], ["1280", "720"]);
    assert!(video[3].parse::<u32>().unwrap() > 200, "several seconds at 60 fps were sent to the second server");
    assert!(sound.last().unwrap().parse::<u32>().unwrap() > 200);
    let decoded = std::process::Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&taken).args(["-f", "null", "-"]).output().unwrap();
    assert!(decoded.stderr.is_empty(), "what arrived does not decode: {}", String::from_utf8_lossy(&decoded.stderr));
}

/// Writes one second of a 1 kHz tone at half of full scale, 48 kHz stereo, as a WAV.
fn tone_file(file: &std::path::Path) {
    let samples: Vec<i16> = (0..48_000).flat_map(|i| [((i as f32 / 48.0 * std::f32::consts::TAU).sin() * 16_384.0) as i16; 2]).collect();
    let data = samples.len() as u32 * 2;
    let mut bytes = Vec::new();
    for part in [&b"RIFF"[..], &(36 + data).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(), &2u16.to_le_bytes(), &48_000u32.to_le_bytes(), &192_000u32.to_le_bytes(), &4u16.to_le_bytes(), &16u16.to_le_bytes(), b"data", &data.to_le_bytes()] {
        bytes.extend_from_slice(part);
    }
    bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(file, bytes).unwrap();
}

/// Where the sound in a file's mix is loud, in frames from its start: the
/// first and the last loud frame, and the loudest frame outside them.
fn loud_stretch(mix: &[[f32; 2]]) -> (usize, usize, f32) {
    let loud = |frame: &[f32; 2]| frame[0].abs().max(frame[1].abs()) > 0.05;
    let first = mix.iter().position(loud).expect("no sound in the mix");
    let last = mix.iter().rposition(loud).unwrap();
    // A coded sound rings a little past its ends: 50 ms either side are not looked at.
    let outside = mix[..first.saturating_sub(2400)].iter().chain(&mix[(last + 2400).min(mix.len())..]);
    (first, last, outside.fold(0f32, |most, frame| most.max(frame[0].abs().max(frame[1].abs()))))
}

/// Records about eight seconds with a one-second sound at half volume played two
/// seconds after Record, and saves a clip of the last five. System sound and the
/// microphone are off, so the sound is all the file can hold. Returns the
/// recording and the clip.
fn record_a_sound(folder: &std::path::Path, separate: bool) -> (PathBuf, PathBuf) {
    let _ = std::fs::remove_dir_all(folder);
    std::fs::create_dir_all(folder).unwrap();
    let tone = folder.join("tone.wav");
    tone_file(&tone);
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: Some(Duration::from_secs(30)),
        folder: folder.to_owned(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: false,
        microphone: false,
        separate_audio: separate,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    std::thread::sleep(Duration::from_secs(3));
    engine.send(Command::Record(true));
    std::thread::sleep(Duration::from_secs(2));
    engine.send(Command::Sound(kaleido_engine::Sound { file: tone, volume: 0.5 }));
    std::thread::sleep(Duration::from_secs(3));
    engine.send(Command::SaveClip { last: Duration::from_secs(5) });
    engine.send(Command::Record(false));
    std::thread::sleep(Duration::from_secs(2));
    let events = engine.events();
    drop(engine);
    println!("{events:#?}");
    assert!(!events.iter().any(|event| matches!(event, Event::Failed(_))), "something failed");
    let saved = |clip: bool| events.iter().find_map(|event| match event {
        Event::ClipSaved(path) if clip => Some(path.clone()),
        Event::RecordingSaved(path) if !clip => Some(path.clone()),
        _ => None,
    });
    (saved(false).expect("no recording"), saved(true).expect("no clip"))
}

/// Sound track `track` of a file, in Windows' numbering.
fn sound_track(file: &std::path::Path, track: usize) -> Vec<[f32; 2]> {
    kaleido_engine::decode_sound(file, track).unwrap_or_else(|e| panic!("track {track} of {} could not be read back: {e}", file.display()))
}

fn seconds(frames: usize) -> f32 {
    frames as f32 / 48_000.0
}

/// A sound at a hotkey is in the recording and in a clip, at the moment it was
/// played, as long as the file and at the volume asked for. Nothing is played on
/// the speakers: the engine has no way to.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_sound_is_in_the_recording_and_not_on_the_speakers() {
    let (recording, clip) = record_a_sound(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-sound"), false);
    assert_eq!(streams(&recording).unwrap(), 2, "the video and the mix");
    let mix = sound_track(&recording, 0);
    let (first, last, outside) = loud_stretch(&mix);
    println!("recording: loud from {:.3} s to {:.3} s, the loudest elsewhere {outside}", seconds(first), seconds(last));
    // The recording starts on a keyframe up to 2 s before Record, and the sound
    // came 2 s after Record. A keyframe is every 120 pictures at 60 fps: on a PC
    // that encodes fewer a second (33 on an Iris Xe laptop) they are further apart.
    assert!((1.8..6.0).contains(&seconds(first)), "the sound starts {} s in", seconds(first));
    assert!((seconds(last - first) - 1.0).abs() < 0.03, "the one-second sound lasted {} s", seconds(last - first));
    assert!(outside < 0.01, "the mix is not silent outside the sound: {outside}");
    // A tone peaking at 0.5, at half volume: its root mean square is 0.25 / √2.
    let rms = (mix[first..last].iter().map(|frame| frame[0] * frame[0]).sum::<f32>() / (last - first) as f32).sqrt();
    println!("recording: the sound's level {rms}, 0.177 asked for");
    assert!((0.16..0.19).contains(&rms), "the sound is at {rms}, not at half volume");

    let (first, last, outside) = loud_stretch(&sound_track(&clip, 0));
    println!("clip: loud from {:.3} s to {:.3} s, the loudest elsewhere {outside}", seconds(first), seconds(last));
    assert!((seconds(last - first) - 1.0).abs() < 0.03 && outside < 0.01, "the clip's sound is not whole");
}

/// With separate tracks the sound is in the mix and on the system sound track,
/// in the same place, and not on the microphone's. Windows does not number a
/// file's sound tracks in the file's order, so they are told apart by what
/// they hold: two carry the sound, one is silent.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn a_sound_is_on_the_mix_and_the_system_sound_track() {
    let (recording, _) = record_a_sound(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-sound-tracks"), true);
    assert_eq!(track_names(&recording), ["Everything", "System sound", "Microphone"]);
    let tracks: Vec<Vec<[f32; 2]>> = (0..3).map(|track| sound_track(&recording, track)).collect();
    let loudest = |track: &[[f32; 2]]| track.iter().fold(0f32, |most, frame| most.max(frame[0].abs().max(frame[1].abs())));
    println!("the loudest on each track: {:?}", tracks.iter().map(|track| loudest(track)).collect::<Vec<_>>());
    let (silent, heard): (Vec<&Vec<[f32; 2]>>, Vec<&Vec<[f32; 2]>>) = tracks.iter().partition(|track| loudest(track) < 0.001);
    assert_eq!((silent.len(), heard.len()), (1, 2), "the sound should be on two tracks of three");
    let (a, b) = (loud_stretch(heard[0]), loud_stretch(heard[1]));
    assert!(a.0.abs_diff(b.0) < 480 && a.1.abs_diff(b.1) < 480, "the two tracks have it in different places: {a:?} and {b:?}");
    assert!((seconds(a.1 - a.0) - 1.0).abs() < 0.03 && a.2 < 0.01, "{a:?}");
}

/// How many seconds of sound the first audio track of `file` holds, by Windows' own reader.
fn sound_length(file: &std::path::Path) -> windows::core::Result<f64> {
    use windows::{Win32::Media::MediaFoundation::*, core::HSTRING};
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_os_str()), None)?;
        let mut ticks = 0i64;
        loop {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(ticks as f64 / 1e7);
            }
            if let Some(sample) = sample {
                ticks += sample.GetSampleDuration()?;
            }
        }
    }
}

/// Two sources at once, as for a game's display and a Discord window: the
/// display and a stand-in window. A recording records both, each to a file of
/// its own under one time stamp; each keeps its own instant replay, and a clip
/// saves the same moments of both. Both files carry the sound. Then, with the
/// graphics card allowed one encoder only, the window says it has none and the
/// display goes on.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn several_sources_record_and_clip_together() {
    let stand_in = StandIn::open(640, 360);
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-sources");
    let _ = std::fs::remove_dir_all(&folder);
    let window = ExtraSource { target: Target::Window(stand_in.handle), height: None, fps: 30, roles: Default::default() };
    let settings = Settings {
        source: Target::Display(0),
        height: Some(720),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: Some(Duration::from_secs(30)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: Some(folder.with_file_name("hardware-test-sources-data")),
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 192,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: vec![window],
        main_roles: Default::default(),
        record: None,
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings.clone());
    watch(&engine, Duration::from_secs(5));
    let state = engine.snapshot();
    println!("main: {} at {} fps, problem {:?}\nextras: {:#?}", state.source, state.encoded_fps, state.problem, state.extras);
    assert_eq!(state.extras.len(), 1);
    let extra = &state.extras[0];
    assert_eq!((extra.name.as_str(), extra.output, &extra.problem), ("Kaleido stand-in", (640, 360), &None));
    assert!(!extra.encoder.is_empty() && extra.encoded_fps > 10.0, "the window is not being encoded: {extra:?}");
    assert!(extra.replay.is_some_and(|(kept, _)| kept > Duration::from_secs(2)), "the window keeps no replay: {extra:?}");

    engine.send(Command::Record(true));
    watch(&engine, Duration::from_secs(4));
    assert!(engine.snapshot().extras[0].recording, "the window is not being recorded");
    engine.send(Command::Record(false));
    engine.send(Command::SaveClip { last: Duration::from_secs(3) });
    let mut events = Vec::new();
    for _ in 0..80 {
        events.extend(engine.events());
        if events.iter().filter(|event| matches!(event, Event::RecordingSaved(_) | Event::ClipSaved(_) | Event::AlsoSaved(_))).count() >= 4 {
            break;
        }
        watch(&engine, Duration::from_millis(100));
    }
    println!("{events:#?}");
    assert!(!events.iter().any(|event| matches!(event, Event::Failed(_))), "something failed");

    // With the card allowed one encoder, the window's is refused when it asks
    // for a new one (a new frame rate makes it), and the display goes on.
    kaleido_engine::limit_encoders(Some(1));
    engine.send(Command::Apply(Settings { extra_sources: vec![ExtraSource { fps: 24, ..window }], ..settings }));
    watch(&engine, Duration::from_secs(3));
    let refused = engine.snapshot();
    kaleido_engine::limit_encoders(None);
    println!("one encoder only: main {} fps, problem {:?}; window {:?}", refused.encoded_fps, refused.problem, refused.extras[0]);
    assert!(refused.problem.is_none() && refused.encoded_fps > 10.0, "the display should go on");
    assert!(refused.extras[0].problem.as_ref().is_some_and(|why| why.contains("no encoder")), "the window should say it has no encoder: {:?}", refused.extras[0]);
    assert!(refused.extras[0].encoder.is_empty());
    drop(engine);
    drop(stand_in);

    let saved = |want: fn(&Event) -> Option<&PathBuf>| events.iter().filter_map(want).cloned().collect::<Vec<PathBuf>>();
    let (recording, clip, also) = (saved(|e| if let Event::RecordingSaved(path) = e { Some(path) } else { None }), saved(|e| if let Event::ClipSaved(path) = e { Some(path) } else { None }), saved(|e| if let Event::AlsoSaved(path) = e { Some(path) } else { None }));
    assert_eq!((recording.len(), clip.len(), also.len()), (1, 1, 2), "{events:?}");
    for main in [&recording[0], &clip[0]] {
        // The window's file has the main one's name, and says what it is.
        let stem = main.file_stem().unwrap().to_string_lossy().into_owned();
        let beside = main.with_file_name(format!("{stem} · Kaleido stand-in.mp4"));
        assert!(also.contains(&beside), "{} has no file of the window beside it", main.display());
        let (one, two) = (kaleido_engine::probe(main).expect("the main file cannot be read"), kaleido_engine::probe(&beside).expect("the window's file cannot be read"));
        println!("{stem}\n  main   {one:?}\n  window {two:?}");
        assert_eq!((one.size.1, two.size), (720, (640, 360)));
        assert_eq!((one.audio_tracks, two.audio_tracks), (1, 1), "each file carries the sound");
        let (one_frames, two_frames) = (readable_frames(main).unwrap(), readable_frames(&beside).unwrap());
        let (one_sound, two_sound) = (sound_length(main).unwrap(), sound_length(&beside).unwrap());
        println!("  frames {one_frames} and {two_frames}; sound {one_sound:.2} s and {two_sound:.2} s");
        assert!(one_frames > 30 && two_frames > 30, "the files cannot be played through");
        // A recording of four seconds starts up to two seconds early, at the
        // newest keyframe; a clip of three is at least three, and starts at the
        // keyframe before.
        let (least, most) = if *main == recording[0] { (3.5, 6.5) } else { (2.9, 5.5) };
        for (length, sound) in [(one.length.as_secs_f64(), one_sound), (two.length.as_secs_f64(), two_sound)] {
            assert!((least..most).contains(&length), "{stem}: {length:.2} s long, not between {least} and {most}");
            assert!((sound - length).abs() < 0.5, "{stem}: {sound:.2} s of sound in {length:.2} s of picture");
        }
    }
}

/// Instant replay and recording each with their own picture: one capture of the
/// display, two encoders. The clip is replay's size, the recording its own.
#[test]
#[ignore = "needs a display and a hardware encoder"]
fn replay_and_recording_have_their_own_picture() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-profiles");
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        source: Target::Display(0),
        height: Some(1080),
        fps: 60,
        codec: codec(),
        quality: Quality::Medium,
        cursor: true,
        clicks: false,
        replay: Some(Duration::from_secs(30)),
        folder: folder.clone(),
        per_app_folders: false,
        jpeg_screenshots: false,
        library_data: None,
        system_audio: true,
        microphone: false,
        separate_audio: false,
        app_tracks: Vec::new(),
        program_tracks: 0,
        left_out: Vec::new(),
        gain: [1.0, 1.0],
        audio_kilobits: 160,
        voice: Default::default(),
        bitrate: None,
        resize: Resize::NewFile,
        extra_sources: Vec::new(),
        main_roles: Default::default(),
        record: Some(kaleido_engine::RecordProfile { part: None, whole_or_part: false, height: Some(720), fps: 30, codec: codec(), quality: Quality::Low, bitrate: None, rate_control: kaleido_engine::RateControl::Vbr, cfr: true, hdr: false, container: kaleido_engine::Container::Mp4, system_audio: true, microphone: false, separate_audio: true, program_tracks: 0, audio_kilobits: 128, pcm_audio: false }),
        stage_sound: None,
        ..Default::default()
    };
    let engine = Engine::start(settings);
    watch(&engine, Duration::from_secs(3));
    engine.send(Command::Record(true));
    watch(&engine, Duration::from_secs(4));
    let during = engine.snapshot();
    engine.send(Command::Record(false));
    engine.send(Command::SaveClip { last: Duration::from_secs(5) });
    watch(&engine, Duration::from_secs(3));
    println!("during: problem {:?}, replay {:?}, recording {:?}, {:.1} fps", during.problem, during.replay, during.recording, during.encoded_fps);
    let mut events = engine.events();
    for _ in 0..50 {
        if events.iter().filter(|event| matches!(event, Event::RecordingSaved(_) | Event::ClipSaved(_))).count() >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        events.extend(engine.events());
    }
    println!("events: {events:?}");
    let recording = events.iter().find_map(|event| if let Event::RecordingSaved(path) = event { Some(path.clone()) } else { None }).expect("no recording");
    let clip = events.iter().find_map(|event| if let Event::ClipSaved(path) = event { Some(path.clone()) } else { None }).expect("no clip");
    let (r, c) = (kaleido_engine::probe(&recording).unwrap(), kaleido_engine::probe(&clip).unwrap());
    println!("recording {r:?}\nclip {c:?}");
    assert_eq!(r.size.1, 720, "the recording is its own size");
    assert!((r.fps - 30.0).abs() < 2.0, "and its own rate");
    assert_eq!(r.audio_tracks, 3, "and its own sound: separate tracks");
    assert_eq!(c.size.1, 1080, "the clip is instant replay's");
    assert!(r.length > Duration::from_secs(3));
}

/// A stream ends while its own H.264 encoder is busy, again and again, and the
/// engine lives on. NVIDIA's encoder took the process down with an access
/// violation on a Media Foundation work queue thread within a few of these
/// when it was let go of with frames still in flight. The server on this PC
/// hangs up at once, so each stream ends without waiting on the network.
#[test]
#[ignore = "needs a display and a hardware H.264 encoder"]
fn streams_end_one_after_another() {
    use kaleido_engine::StreamTo;
    let server = std::net::TcpListener::bind("127.0.0.1:19399").unwrap();
    std::thread::spawn(move || server.incoming().for_each(drop));
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-stream-ends");
    let source = std::env::var("KALEIDO_SOURCE").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let settings = Settings { source: Target::Display(source), height: Some(720), fps: 60, codec: codec(), replay: None, folder, system_audio: true, microphone: false, ..Default::default() };
    let engine = Engine::start(settings);
    watch(&engine, Duration::from_secs(2));
    for n in 0..40 {
        let to = StreamTo { url: "rtmp://127.0.0.1:19399/live".into(), key: "test-key".into(), extra_destinations: Vec::new(), adaptive_bitrate: false, height: Some(720), fps: 30, bitrate: 4_000_000, delay: Duration::ZERO, mute_apps: Vec::new() };
        engine.send(Command::Stream(Some(to)));
        watch(&engine, Duration::from_millis(300 + n * 37 % 900));
        engine.send(Command::Stream(None));
        watch(&engine, Duration::from_millis(300));
    }
    let state = engine.snapshot();
    assert!(state.streaming.is_none() && watch(&engine, Duration::from_secs(1)) > 10, "the engine stopped: {:?}", state.problem);
}

/// A 1080p clip at 240 fps with two seconds between keyframes, as Kaleido saves them.
fn clip_at_240(name: &str) -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/hardware-test-player");
    std::fs::create_dir_all(&folder).unwrap();
    let clip = folder.join(name);
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=240", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "5"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "480", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&clip)
        .status()
        .expect("ffmpeg is needed for this test");
    assert!(made.success());
    clip
}

fn first_picture(player: &kaleido_engine::MediaPlayer) -> u64 {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some((serial, ..)) = player.take_frame(0) {
            return serial;
        }
        assert!(Instant::now() < until, "no first picture");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "needs a graphics card that decodes H.264 and ffmpeg"]
fn a_240_fps_clip_plays_smoothly() {
    let player = kaleido_engine::MediaPlayer::open(&clip_at_240("plays.mp4"), Duration::from_secs(5), Vec::new());
    player.set_volume(0.0);
    let mut last = first_picture(&player);
    player.play();
    let start = Instant::now();
    let (mut pictures, mut longest, mut previous) = (0, Duration::ZERO, Instant::now());
    while start.elapsed() < Duration::from_secs(2) {
        if let Some((serial, ..)) = player.take_frame(last) {
            (last, pictures) = (serial, pictures + 1);
            longest = longest.max(previous.elapsed());
            previous = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let position = player.snapshot().position;
    println!("{pictures} pictures in 2 s, longest gap {longest:?}, at {position:?}");
    assert!(pictures >= 90, "playback is slow: {pictures} pictures in 2 s");
    assert!(longest < Duration::from_millis(150), "playback stalled for {longest:?}");
    assert!(position >= Duration::from_millis(1800), "playback fell behind: {position:?} after 2 s");
}

#[test]
#[ignore = "needs a graphics card that decodes H.264 and ffmpeg"]
fn a_240_fps_clip_follows_the_scrub_bar() {
    let player = kaleido_engine::MediaPlayer::open(&clip_at_240("scrubs.mp4"), Duration::from_secs(5), Vec::new());
    player.set_volume(0.0);
    let mut last = first_picture(&player);
    let mut during = 0;
    for step in 0..60 {
        player.seek(Duration::from_secs_f64(4.5 - step as f64 * 0.07));
        std::thread::sleep(Duration::from_millis(8));
        if let Some((serial, ..)) = player.take_frame(last) {
            (last, during) = (serial, during + 1);
        }
    }
    let released = Instant::now();
    let mut settled = None;
    while released.elapsed() < Duration::from_secs(4) {
        if let Some((serial, ..)) = player.take_frame(last) {
            (last, settled) = (serial, Some(released.elapsed()));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    println!("{during} pictures while dragging, the last {settled:?} after letting go");
    assert!(during >= 4, "the picture hardly followed the drag: {during} pictures");
    assert!(settled.is_some_and(|at| at < Duration::from_millis(1500)), "the exact picture came {settled:?} after letting go");
}
