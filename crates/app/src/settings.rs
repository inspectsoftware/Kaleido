//! The settings as data, and the Settings page: the sections on the left, the
//! one picked as a sheet of settings in the middle, the profiles and the hotkeys
//! on the right.
use crate::{
    kit,
    state::{Action, EXTRAS, Extra, PROGRAM_TRACKS, State},
};
use eframe::egui::*;
use kaleido_engine::Heard;

pub enum Ctl {
    Toggle,
    Seg(&'static [&'static str]),
    Drop(&'static [&'static str]),
    /// Many choices in order, picked along a slider: the value's words show beside it.
    Steps(&'static [&'static str]),
    /// A hotkey, shown as a key cap with its default. A click, then the new keys, changes it.
    Key(&'static str),
    /// One key on its own (a letter, a digit, a function key), with its
    /// default: the switcher's two keys, used while its modifier is held.
    Letter(&'static str),
    /// A list of program names typed with commas between, with its default.
    Words(&'static str),
    /// A line of text, with what an empty field says; and one that shows as dots.
    Text(&'static str),
    Secret(&'static str),
    /// The output folder: shows the path, a click picks another.
    Folder,
    /// A file for an alert, a picture or a sound: shows its name, a click
    /// picks another, and a button beside it shows or plays it in the video now.
    File(Media),
}

/// What an alert's file holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Media {
    Picture,
    Sound,
}

pub struct Item {
    pub key: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub ctl: Ctl,
    pub default: usize,
}

impl Item {
    /// How many values the setting can take, for checking a saved one.
    pub fn choices(&self) -> usize {
        match self.ctl {
            Ctl::Toggle => 2,
            Ctl::Seg(options) | Ctl::Drop(options) | Ctl::Steps(options) => options.len(),
            Ctl::Key(_) | Ctl::Letter(_) | Ctl::Words(_) | Ctl::Text(_) | Ctl::Secret(_) | Ctl::Folder | Ctl::File(_) => 1,
        }
    }
}

const fn item(key: &'static str, title: &'static str, desc: &'static str, ctl: Ctl, default: usize) -> Item {
    Item { key, title, desc, ctl, default }
}

/// A named group is drawn as an inner card; the "" group sits directly on the page.
type Named = (&'static str, &'static [Item]);

pub const PAGES: &[(&str, &[Named])] = &[
    ("Instant replay", &[
        ("", &[
            item("replay.on", "Instant replay", "Keeps the last minutes in memory · nothing is written until you clip", Ctl::Toggle, 1),
            item("replay.length", "Replay length", "How much is kept, from 15 seconds to an hour: finely at first, in bigger steps as it grows. Short buffers stay in memory. Long ones go to temporary files", Ctl::Steps(&crate::state::REPLAY_WORDS), 7),
            item("replay.hotkey", "The clip hotkey saves", "The Clip button uses the handle under the preview instead", Ctl::Drop(&["Everything kept", "The last 15 seconds", "The last 30 seconds", "The last minute", "The last 2 minutes", "The last 5 minutes"]), 0),
        ]),
        ("Picture", &[
            item("video.size", "Output resolution", "Scaled on the GPU before encoding. Sizes above the display's are not offered", Ctl::Drop(&["Source", "2160p", "1440p", "1080p", "720p"]), 0),
            item("video.rate", "Frame rate", "A rate above the display's own records repeated pictures: Windows shows no more than the display does. What is really encoded is under the preview", Ctl::Drop(&["24 fps", "30 fps", "60 fps", "90 fps", "120 fps", "144 fps", "165 fps", "240 fps"]), 2),
            item("video.codec", "Codec", "H.264 plays everywhere. HEVC makes smaller files at the same quality, AV1 smaller still; Windows needs an extra codec to play either. Only what this PC's graphics cards can encode is offered", Ctl::Seg(&["H.264", "HEVC", "AV1"]), 0),
            item("video.container", "File container", "MP4 plays everywhere. MKV is crash-safe and open-standard. MOV uses QuickTime packaging for NLEs like Premiere and DaVinci Resolve", Ctl::Seg(&["MP4", "MKV", "MOV"]), 0),
            item("video.quality", "Quality", "About 9, 17, 35 and 80 Mb/s (near-lossless) at 1080p60. Above 60 fps the bit rate grows more slowly than the frame rate", Ctl::Seg(&["Low", "Medium", "High", "Lossless"]), 2),
            item("video.rc", "Rate control", "VBR saves disk on calm scenes and spends bits on fast motion. CQP targets constant visual quality. CBR holds a steady bit rate", Ctl::Seg(&["VBR", "CQP", "CBR"]), 0),
            item("video.bitrate", "Bit rate", "Automatic follows Quality, the picture size and the frame rate. A set rate is the most the video may use; a still screen uses less", Ctl::Drop(&["Automatic", "6 Mb/s", "10 Mb/s", "16 Mb/s", "25 Mb/s", "40 Mb/s", "60 Mb/s", "100 Mb/s"]), 0),
            item("video.cfr", "Frame timing", "Constant (CFR) repeats missed slots so editors like Premiere Pro never drift audio. Variable (VFR) skips stalled frames", Ctl::Seg(&["Constant (CFR)", "Variable (VFR)"]), 0),
            item("video.hdr", "HDR10 (10-bit)", "Records 10-bit BT.2020 PQ on an HDR display with HEVC or AV1. When off, HDR displays are automatically tone-mapped to accurate SDR", Ctl::Toggle, 0),
        ]),
        ("Sound", &[
            item("audio.system", "System audio", "Everything you hear", Ctl::Toggle, 1),
            item("audio.mic", "Microphone", "The default input device", Ctl::Toggle, 0),
            item("audio.tracks", "Tracks", "Players play the mix; an editor shows every track. Separate adds games and other programs, the microphone, voice chat and music. Per program adds the microphone and a track for each of the first four programs to make sound, named after it", Ctl::Seg(&["One, mixed", "Mix + separate", "Per program"]), 0),
            item("audio.rate", "Audio quality", "AAC bit rate per track (kb/s), or uncompressed 16-bit 48 kHz PCM", Ctl::Seg(&["128", "160", "192", "Lossless"]), 2),
        ]),
        ("When a clip is saved", &[
            item("replay.sound", "Play a sound", "Also when a bookmark is set", Ctl::Toggle, 1),
            item("replay.after", "Then", "", Ctl::Seg(&["Nothing", "Show in folder"]), 0),
        ]),
    ]),
    ("Recording", &[
        ("", &[
            item("rec.countdown", "Countdown before recording", "For the Record button. The hotkey always starts at once", Ctl::Seg(&["Off", "3 s", "5 s"]), 0),
            item("rec.split", "Automatic file splitting", "Seamlessly rolls long recordings into numbered files on a keyframe with zero dropped frames", Ctl::Seg(&["Off", "5 min", "15 min", "30 min", "60 min"]), 0),
        ]),
        ("Picture", &[
            item("rec.size", "Output resolution", "Of recordings. Scaled on the GPU before encoding. Sizes above the source's are not offered", Ctl::Drop(&["Source", "2160p", "1440p", "1080p", "720p"]), 0),
            item("rec.rate", "Frame rate", "A rate above the display's own records repeated pictures: Windows shows no more than the display does. What is really encoded is under the preview", Ctl::Drop(&["24 fps", "30 fps", "60 fps", "90 fps", "120 fps", "144 fps", "165 fps", "240 fps"]), 2),
            item("rec.codec", "Codec", "H.264 plays everywhere. HEVC makes smaller files at the same quality, AV1 smaller still; Windows needs an extra codec to play either. Only what this PC's graphics cards can encode is offered", Ctl::Seg(&["H.264", "HEVC", "AV1"]), 0),
            item("rec.container", "File container", "MP4 plays everywhere. MKV is crash-safe and open-standard. MOV uses QuickTime packaging for NLEs like Premiere and DaVinci Resolve", Ctl::Seg(&["MP4", "MKV", "MOV"]), 0),
            item("rec.quality", "Quality", "About 9, 17, 35 and 80 Mb/s (near-lossless) at 1080p60. Above 60 fps the bit rate grows more slowly than the frame rate", Ctl::Seg(&["Low", "Medium", "High", "Lossless"]), 2),
            item("rec.rc", "Rate control", "VBR saves disk on calm scenes and spends bits on fast motion. CQP targets constant visual quality. CBR holds a steady bit rate", Ctl::Seg(&["VBR", "CQP", "CBR"]), 0),
            item("rec.bitrate", "Bit rate", "Automatic follows Quality, the picture size and the frame rate. A set rate is the most the video may use; a still screen uses less", Ctl::Drop(&["Automatic", "6 Mb/s", "10 Mb/s", "16 Mb/s", "25 Mb/s", "40 Mb/s", "60 Mb/s", "100 Mb/s"]), 0),
            item("rec.cfr", "Frame timing", "Constant (CFR) repeats missed slots so editors like Premiere Pro never drift audio. Variable (VFR) skips stalled frames", Ctl::Seg(&["Constant (CFR)", "Variable (VFR)"]), 0),
            item("rec.hdr", "HDR10 (10-bit)", "Records 10-bit BT.2020 PQ on an HDR display with HEVC or AV1. When off, HDR displays are automatically tone-mapped to accurate SDR", Ctl::Toggle, 0),
        ]),
        ("Sound", &[
            item("rec.system", "System audio", "Everything you hear", Ctl::Toggle, 1),
            item("rec.mic", "Microphone", "The default input device", Ctl::Toggle, 0),
            item("rec.tracks", "Tracks", "Players play the mix; an editor shows every track. Separate adds games and other programs, the microphone, voice chat and music. Per program adds the microphone and a track for each of the first four programs to make sound, named after it", Ctl::Seg(&["One, mixed", "Mix + separate", "Per program"]), 0),
            item("rec.arate", "Audio quality", "AAC bit rate per track (kb/s), or uncompressed 16-bit 48 kHz PCM", Ctl::Seg(&["128", "160", "192", "Lossless"]), 2),
        ]),
        ("Recording by itself", &[
            item("rec.auto", "Start recording for", "A game is a program that fills the screen, other than a browser or a film player. The recording starts when it comes to the front and stops when it ends", Ctl::Seg(&["Nothing", "Games", "Listed programs"]), 0),
            item("apps.record", "Listed programs", "Names as in Task Manager, without .exe, with commas between", Ctl::Words(""), 0),
        ]),
    ]),
    ("Output", &[
        ("", &[
            item("stage.on", "Output window", "Opens a window named Kaleido Output: share that window in Discord", Ctl::Toggle, 0),
            item("stage.hide", "Keep it out of sight", "The window sits past the edge of every display, as large as your largest one so Discord gets every pixel, with no taskbar button. Discord still lists it. If Discord shows it black, turn this off: it becomes a window you can see and size, which may sit behind others but not be minimised", Ctl::Toggle, 1),
            item("stage.show", "It shows", "Listed programs: the one you have in front. Turn to one that is not listed, a browser say, and the window goes on showing the last listed one. Or what you pick with the switcher (Hotkeys page) or a program's hotkey: a pick turns this to Listed programs", Ctl::Seg(&["What is recorded", "Listed programs"]), 0),
            item("apps.stage", "Programs it may show", "Names as in Task Manager, without .exe, with commas between. A name also takes in longer ones it begins: fortnite is FortniteClient-Win64-Shipping", Ctl::Words("discord, fortnite"), 0),
        ]),
        ("Sound for Discord", &[
            item("stage.sound", "Sound for Discord", "Discord takes the sound of the window it shares from Kaleido: Kaleido plays it the sound you choose here, on an output you do not listen to, so you do not hear it twice. Share Kaleido Output with sound", Ctl::Toggle, 1),
            item("stage.sound.shown", "The program on show", "The sound of the program the output window shows: a game, Discord, a browser. Nothing of a program on another screen", Ctl::Toggle, 1),
            item("apps.stage.mute", "Muted for the stream", "Never heard, whatever is on show. Voice chat above all: played back into a stream, whoever is talking would hear themselves. The three dots on a window in the switcher mute or unmute it", Ctl::Words("discord, discordptb, discordcanary, vesktop"), 0),
            item("apps.stage.sound", "Also heard", "Programs heard whatever is on show, such as music over a game. Names as in Task Manager, without .exe, with commas between", Ctl::Words(""), 0),
        ]),
        ("Switching", &[
            item("switch.hold", "Hold", "While it is held, the two keys below bring up a row of what the output window can show (the program in front, each window, each screen, two side by side) and move along it, as Alt + Tab does; letting go shows the one picked. The game never gets the two keys. With Win alone, O and P are Windows' own shortcuts, so Win + Alt is the default. The overlay and the tray menu open the row for the mouse", Ctl::Seg(&crate::hook::HOLDS), crate::hook::DEFAULT_HOLD),
            item("key.switch.left", "Move left", "", Ctl::Letter("O"), 0),
            item("key.switch.right", "Move right", "", Ctl::Letter("P"), 0),
        ]),
        ("Programs on keys", &[
            item("stage.p1", "Program 1", "The output window shows it at its hotkey, whatever you have in front, listed or not, and turns on to show listed programs if it was not. The hotkey again, or the one below, goes back to the program in front. Names as in Task Manager, without .exe", Ctl::Words("discord"), 0),
            item("key.stage1", "Show program 1", "", Ctl::Key("Alt + 1"), 0),
            item("stage.p2", "Program 2", "", Ctl::Words("fortnite"), 0),
            item("key.stage2", "Show program 2", "", Ctl::Key("Alt + 2"), 0),
            item("stage.p3", "Program 3", "", Ctl::Words("spotify"), 0),
            item("key.stage3", "Show program 3", "", Ctl::Key("Alt + 3"), 0),
            item("stage.p4", "Program 4", "", Ctl::Words("steam"), 0),
            item("key.stage4", "Show program 4", "", Ctl::Key("Alt + 4"), 0),
            item("key.stage0", "Back to the program in front", "", Ctl::Key("Alt + 0"), 0),
        ]),
    ]),
    ("Capture", &[
        ("", &[
            item("video.cursor", "Capture cursor", "", Ctl::Toggle, 1),
            item("video.clicks", "Show mouse clicks", "A ring round the pointer at each click: yellow for the left button, red for the right. On displays; a captured window draws its own pointer", Ctl::Toggle, 0),
            item("video.keys", "Keystroke overlay", "Draws pressed keys and mouse buttons in the bottom-left corner of the video (automatically hidden when Privacy shield is active)", Ctl::Toggle, 0),
            item("video.telemetry", "Cursor telemetry (.cursor.json)", "Saves normalized cursor positions and clicks beside each recording and clip for automated zoom editors", Ctl::Toggle, 0),
            item("video.backdrop", "Transparent windows", "How transparent areas of a captured window are composited", Ctl::Seg(&["Original", "Solid black", "Chroma green"]), 0),
            item("video.scale", "Downscale filter", "GPU filter used when scaling capture to a lower output resolution. Bicubic and Lanczos preserve sharp UI text and HUD edges", Ctl::Seg(&["Bilinear", "Bicubic", "Lanczos"]), 0),
            item("video.resize", "When the picture changes size", "A game switching resolution, say 2560×1440 to a stretched 1280×960, or a window being resized. Fit and Stretch keep one file at its first size; Stretch fills it, as stretched games look to the player", Ctl::Seg(&["Fit", "Stretch", "New file"]), 0),
        ]),
        ("Privacy shield", &[
            item("privacy.on", "Freeze on sensitive apps", "Holds the last safe frame and hides the keystroke overlay whenever a listed app is in front during display capture", Ctl::Toggle, 0),
            item("privacy.apps", "Protected apps", "Names without .exe, with commas between", Ctl::Words("1password, bitwarden, keepass, keepassxc, dashlane, lastpass, protonpass, authy, signal"), 0),
        ]),
        ("Webcam overlay", &[
            item("pip.place", "Corner", "Where the webcam appears over your capture, instant replay and Discord output", Ctl::Drop(&["Top left", "Top right", "Bottom left", "Bottom right"]), 3),
            item("pip.size", "Size", "Height of the webcam overlay relative to the video", Ctl::Seg(&["Small", "Medium", "Large"]), 1),
            item("pip.shape", "Shape", "Rounded corners, plain rectangle, or centered circle", Ctl::Seg(&["Rounded", "Rectangle", "Circle"]), 0),
            item("pip.mirror", "Mirror horizontally", "Flips the camera like a mirror", Ctl::Toggle, 1),
            item("pip.chroma", "Green-screen chroma key", "Removes a bright green background on the GPU with spill suppression", Ctl::Toggle, 0),
        ]),
        ("Text overlay & virtual camera", &[
            item("overlay.text", "Text / watermark overlay", "Optional text pill rendered on the GPU into recordings, replay, live stream and Discord output", Ctl::Text("Channel name or watermark"), 0),
            item("overlay.text.place", "Text corner", "", Ctl::Drop(&["Top left", "Top right", "Bottom left", "Bottom right"]), 1),
            item("video.vcam", "Virtual camera (Windows 11)", "Publishes capture to Windows 11 Virtual Camera when a registered camera driver is available", Ctl::Toggle, 0),
        ]),
    ]),
    ("Sound", &[
        ("Devices", &[]),
        ("Programs", &[
            item("apps.voice", "Voice chat programs", "With Mix + separate, their sound goes on the voice chat track. Names without .exe, with commas between", Ctl::Words("discord, discordptb, discordcanary, vesktop, teamspeak, ts3client_win64, mumble, skype, ms-teams, zoom, slack, telegram"), 0),
            item("apps.music", "Music programs", "Their sound goes on the music track", Ctl::Words("spotify, itunes, applemusic, foobar2000, musicbee, aimp, tidal, deezer, winamp"), 0),
            item("apps.leave", "Leave out", "Programs that are not recorded at all, not even in the mix, whatever the tracks. Names without .exe, with commas between", Ctl::Words(""), 0),
        ]),
        ("Microphone", &[
            item("mic.talk", "Open", "With a key: hold it to talk, or hold it to be silent", Ctl::Seg(&["Always", "Push to talk", "Push to mute"]), 0),
            item("mic.key", "The key", "Works in any program, and still does what it always did there", Ctl::Drop(&["Mouse button 4", "Mouse button 5", "Right Ctrl", "Right Alt", "Caps Lock", "V", "The key left of 1"]), 0),
            item("mic.clean", "Noise suppression", "Light and Strong take steady hiss and hum out. AI (RNNoise) also removes keyboard clicks and room transients (10 ms delay)", Ctl::Seg(&["Off", "Light", "Strong", "AI"]), 0),
            item("mic.gate", "Noise gate", "Silences the microphone while you are not speaking: fans, keys, the room", Ctl::Drop(&["Off", "Light", "Medium", "Strong"]), 0),
            item("mic.even", "Even out loud and quiet", "Lifts quiet speech and holds down loud speech", Ctl::Toggle, 0),
            item("mic.limit", "Never clip", "Holds a shout just under the top instead of letting it distort", Ctl::Toggle, 1),
            item("mic.monitor", "Monitor microphone", "Play your treated microphone on your default output so you can hear EQ, gate and noise suppression live. System audio excludes Kaleido while monitoring", Ctl::Toggle, 0),
            item("mic.automark", "Auto-bookmark shouts", "Drops a bookmark automatically when your microphone stays loud for 0.35 s, with a 15 s cooldown", Ctl::Seg(&["Off", "Sensitive", "Normal", "Loud"]), 0),
            item("mic.duck", "Auto-duck game & music", "Smoothly lowers system audio while you speak on the microphone", Ctl::Seg(&["Off", "-6 dB", "-12 dB"]), 0),
            item("mic.delay", "Delay", "Holds the microphone back, to line your voice up with the picture", Ctl::Drop(&["None", "50 ms", "100 ms", "150 ms", "200 ms", "300 ms", "500 ms"]), 0),
        ]),
        ("Microphone tone", &[
            item("mic.bass", "Bass", "Under about 200 Hz: warmth, and rumble", Ctl::Drop(&["-6 dB", "-3 dB", "As it is", "+3 dB", "+6 dB"]), 2),
            item("mic.mid", "Voice", "Around 1.5 kHz: how clearly words come through", Ctl::Drop(&["-6 dB", "-3 dB", "As it is", "+3 dB", "+6 dB"]), 2),
            item("mic.treble", "Treble", "Over about 6 kHz: air, and hiss", Ctl::Drop(&["-6 dB", "-3 dB", "As it is", "+3 dB", "+6 dB"]), 2),
        ]),
    ]),
    ("Hotkeys", &[
        ("", &[
            item("keys.off", "Turn off every hotkey", "None of Kaleido's hotkeys, nor the switcher's keys, does anything while this is on: each key goes to the game as it is. The buttons, the tray menu and the overlay still work", Ctl::Toggle, 0),
            item("key.clip", "Save clip", "How much it saves is set on the Replay page. To change a hotkey, click it and press the new keys", Ctl::Key("Alt + C"), 0),
            item("key.record", "Start or stop recording", "", Ctl::Key("Alt + R"), 0),
            item("key.pause", "Pause or resume recording", "", Ctl::Key("Alt + T"), 0),
            item("key.mark", "Bookmark this moment", "Kept with the recording, and with every clip that reaches back to it. The trim view shows them", Ctl::Key("Alt + B"), 0),
            item("key.shot", "Screenshot", "", Ctl::Key("Alt + S"), 0),
            item("key.window", "Screenshot of the window in front", "", Ctl::Key("Alt + Z"), 0),
            item("key.snip", "Region screenshot", "Drag a rectangle on screen for a one-off screenshot without changing your recording region", Ctl::Key("Alt + A"), 0),
            item("key.ocr", "Copy text from screen (OCR)", "Drag a rectangle over any text on screen to copy it to your clipboard with Windows OCR", Ctl::Key("Alt + O"), 0),
            item("key.overlay", "Overlay", "A panel over the game with recording, instant replay, screenshots, going live and the output window at hand, never recorded. It shows over games in a window or borderless. A game in exclusive fullscreen cannot be drawn over without reaching into it, which Kaleido does not do: set such a game to borderless", Ctl::Key("Alt + X"), 0),
        ]),
    ]),
    ("Alerts", &[
        ("", &[
            item("alert.p1", "Picture / video 1", "A PNG, JPEG, GIF or MP4/MOV/WebM video stinger shown over the video at its hotkey: in recordings, instant replay, live streams and the output window for Discord, never on your own screen", Ctl::File(Media::Picture), 0),
            item("key.alert1", "Show picture 1", "", Ctl::Key("Alt + 5"), 0),
            item("alert.p2", "Picture / video 2", "", Ctl::File(Media::Picture), 0),
            item("key.alert2", "Show picture 2", "", Ctl::Key("Alt + 6"), 0),
            item("alert.p3", "Picture / video 3", "", Ctl::File(Media::Picture), 0),
            item("key.alert3", "Show picture 3", "", Ctl::Key("Alt + 7"), 0),
            item("alert.p4", "Picture / video 4", "", Ctl::File(Media::Picture), 0),
            item("key.alert4", "Show picture 4", "", Ctl::Key("Alt + 8"), 0),
        ]),
        ("How they show", &[
            item("alert.time", "For", "Another picture's hotkey replaces the one on show", Ctl::Seg(&["3 s", "5 s", "10 s"]), 1),
            item("alert.place", "Where", "", Ctl::Drop(&["In the middle", "Top left", "Top right", "Bottom left", "Bottom right"]), 2),
            item("alert.size", "Size", "Its height against the video's: a fifth, a third, or more than half", Ctl::Seg(&["Small", "Medium", "Large"]), 1),
            item("alert.chroma", "Green-screen chroma key", "Removes bright green backgrounds from alert pictures, GIFs and video stingers with spill suppression", Ctl::Toggle, 0),
        ]),
        ("Sounds", &[
            item("sound.p1", "Sound 1", "A WAV, MP3 or M4A file played into the video at its hotkey: heard in recordings, instant replay and a live stream, never on your speakers, so only those who watch hear it. For now not in the output window for Discord: Discord takes a shared window's sound from the program it belongs to. Up to a minute of it", Ctl::File(Media::Sound), 0),
            item("key.sound1", "Play sound 1", "", Ctl::Key("Ctrl + Alt + 5"), 0),
            item("sound.p2", "Sound 2", "", Ctl::File(Media::Sound), 0),
            item("key.sound2", "Play sound 2", "", Ctl::Key("Ctrl + Alt + 6"), 0),
            item("sound.p3", "Sound 3", "", Ctl::File(Media::Sound), 0),
            item("key.sound3", "Play sound 3", "", Ctl::Key("Ctrl + Alt + 7"), 0),
            item("sound.p4", "Sound 4", "", Ctl::File(Media::Sound), 0),
            item("key.sound4", "Play sound 4", "", Ctl::Key("Ctrl + Alt + 8"), 0),
            item("sound.volume", "Volume", "Against the file as it is. Another sound's hotkey, or the same one again, cuts the one playing short", Ctl::Seg(&["25 %", "50 %", "75 %", "100 %"]), 3),
        ]),
    ]),
    ("Stream", &[
        ("", &[
            item("stream.to", "Stream to", "Pick Twitch, YouTube, Kick (encrypted RTMPS) or a custom RTMP/RTMPS/SRT server. Uses an independent H.264 CBR stream encoder whenever local recording uses another codec, HDR or bitrate", Ctl::Seg(&["Twitch", "YouTube", "Kick", "Custom"]), 0),
            item("stream.url", "Server", "For Custom only: rtmp://, rtmps://server/app, or srt://host:port?streamid=...", Ctl::Text("rtmps://server/app or srt://host:9000"), 0),
            item("stream.key", "Stream key", "From the service's dashboard (not needed for SRT). Kept in Kaleido's settings file on this PC", Ctl::Secret("Paste the stream key"), 0),
            item("stream.extra", "Extra destinations (multistream)", "Optional additional RTMP, RTMPS or SRT targets separated by commas: rtmps://server/app|key or srt://host:9000?streamid=... (reuses the same encode)", Ctl::Text("rtmps://a.rtmps.youtube.com/live2|key, srt://host:9000"), 0),
        ]),
        ("Stream encoder", &[
            item("stream.size", "Resolution", "Independent from local recording. Scaled on the GPU and encoded as H.264 CBR", Ctl::Drop(&["Source", "1080p", "720p"]), 1),
            item("stream.rate", "Frame rate", "", Ctl::Seg(&["30 fps", "60 fps"]), 1),
            item("stream.bitrate", "Bit rate", "Constant bit rate (CBR) sent to the service (Twitch recommends 6 Mb/s)", Ctl::Drop(&["4 Mb/s", "6 Mb/s", "8 Mb/s", "12 Mb/s", "20 Mb/s"]), 1),
            item("stream.adapt", "Adaptive bitrate", "Automatically lowers stream bitrate when the network drops frames and gradually recovers when stable", Ctl::Toggle, 1),
            item("stream.delay", "Stream delay", "Holds packets in memory before transmitting to prevent stream sniping", Ctl::Seg(&["Off", "5 s", "15 s", "30 s", "60 s"]), 0),
            item("apps.stream.mute", "Muted on stream (VOD safe)", "Programs excluded from the live stream audio mix while still recorded locally (e.g. Spotify for Twitch VODs)", Ctl::Words("spotify"), 0),
        ]),
    ]),
    ("Scenes", &[
        ("", &[
            item("scene.transition", "Scene transition", "GPU transition effect played when switching between scenes", Ctl::Seg(&["Cut", "Fade", "Slide", "Wipe"]), 1),
            item("scene.duration", "Transition duration", "", Ctl::Seg(&["150 ms", "350 ms", "600 ms", "1000 ms"]), 1),
        ]),
        ("Scenes & layers", &[]),
    ]),
    ("Files", &[
        ("", &[
            item("out.folder", "Save to", "Recordings, clips and screenshots", Ctl::Folder, 0),
            item("out.games", "A folder for each game or program", "Files are named after the program in front when they start", Ctl::Toggle, 1),
            item("out.template", "File name template", "Blank keeps Kaleido's default name. Tokens: {app}, {kind}, {date}, {time}, {res}, {fps}", Ctl::Text("{app} {kind} {date} {time}"), 0),
            item("out.limit", "Keep at most", "Past this, Kaleido deletes its oldest files, for good", Ctl::Drop(&["No limit", "10 GB", "25 GB", "50 GB", "100 GB", "250 GB"]), 0),
            item("shot.format", "Screenshots as", "PNG keeps every pixel. JPEG is several times smaller", Ctl::Seg(&["PNG", "JPEG"]), 0),
            item("shot.hdr", "HDR screenshots (16-bit PNG)", "On an HDR display, saves 16-bit HDR10 PQ PNG screenshots instead of tone-mapped SDR", Ctl::Toggle, 0),
            item("shot.copy", "Copy screenshots to clipboard", "Automatically puts each new screenshot on the clipboard so Ctrl+V pastes straight into Discord or chat", Ctl::Toggle, 0),
            item("shot.annotate", "Annotate after region snip", "Opens the quick markup editor (arrows, boxes, highlight, blur) right after taking a region screenshot", Ctl::Toggle, 0),
        ]),
        ("Profiles", &[
            item("profiles.rules", "Per-game auto-profiles", "Switch profiles when a game or app comes to the front: program=Profile, separated by commas (e.g. cs2=FPS, blender=4K)", Ctl::Text("cs2=FPS, blender=4K"), 0),
        ]),
        ("Automation", &[
            item("api.on", "Local WebSocket & HTTP API", "Listen on 127.0.0.1 for Stream Deck, Loupedeck, scripts and local tools (GET /status, POST /cmd/<action>, or WebSocket JSON commands)", Ctl::Toggle, 0),
            item("api.port", "Port", "Loopback port (1024–65535, default 4455)", Ctl::Text("4455"), 0),
            item("api.token", "Access token", "Optional secret required via ?token= or Authorization: Bearer", Ctl::Secret("Leave blank for no token"), 0),
        ]),
        ("Kaleido itself", &[
            item("app.close", "Closing the window", "In the tray, replay and the hotkeys keep working. Quit is in the tray menu", Ctl::Seg(&["Keeps it in the tray", "Quits"]), 0),
            item("app.mark", "A mark on screen", "A small sign in a corner that Kaleido is recording. It is seen but never recorded, and clicks go through it. Not shown over games that take the whole screen for themselves", Ctl::Seg(&["Never", "While recording", "Also for replay"]), 1),
            item("app.mark.at", "Its corner", "", Ctl::Drop(&["Top left", "Top right", "Bottom left", "Bottom right"]), 1),
            item("app.startup", "Start with Windows", "Starts in the tray, so replay is armed before you think of it", Ctl::Toggle, 0),
        ]),
    ]),
];

/// What a section of the Settings page shows, in order.
pub enum Part {
    /// A group of `PAGES`, by its page and its name, under a heading ("" for none).
    Group(&'static str, &'static str, &'static str),
    /// Single settings, by their keys, with nothing over them.
    Items(&'static [&'static str]),
    /// The sources recorded beside the main one.
    Also,
}

use Part::{Also, Group, Items};

/// The Settings page's sections, as F lists them on the left. Each shows
/// groups of `PAGES`; every group is in one of them.
pub const SECTIONS: &[(&str, &[Part])] = &[
    ("Instant replay", &[Group("Instant replay", "", ""), Items(&["key.clip"]), Group("Instant replay", "When a clip is saved", "When a clip is saved")]),
    ("Recording", &[Group("Recording", "", ""), Items(&["key.record", "key.pause"]), Group("Recording", "Recording by itself", "Recording by itself")]),
    ("Picture", &[Group("Instant replay", "Picture", "Instant replay"), Group("Recording", "Picture", "Recordings")]),
    ("Capture", &[Group("Capture", "", ""), Also, Group("Capture", "Webcam overlay", "Webcam overlay"), Group("Capture", "Text overlay & virtual camera", "Text overlay and virtual camera")]),
    ("Sound", &[Group("Sound", "Devices", "Devices"), Group("Instant replay", "Sound", "Instant replay"), Group("Recording", "Sound", "Recordings"), Group("Sound", "Programs", "Programs"), Group("Sound", "Microphone", "Microphone"), Group("Sound", "Microphone tone", "Microphone tone")]),
    ("Hotkeys", &[Group("Hotkeys", "", "")]),
    ("Scenes", &[Group("Scenes", "", ""), Group("Scenes", "Scenes & layers", "Scenes and layers")]),
    ("Stream", &[Group("Stream", "", ""), Group("Stream", "Stream encoder", "Stream encoder")]),
    ("Alerts", &[Group("Alerts", "", "Pictures and videos"), Group("Alerts", "How they show", "How they show"), Group("Alerts", "Sounds", "Sounds")]),
    ("Profiles", &[Group("Files", "Profiles", "")]),
    ("Privacy", &[Group("Capture", "Privacy shield", "")]),
    ("Output window", &[Group("Output", "", ""), Group("Output", "Sound for Discord", "Sound for Discord"), Group("Output", "Switching", "Switching"), Group("Output", "Programs on keys", "Programs on keys")]),
    ("Files", &[Group("Files", "", ""), Group("Files", "Kaleido itself", "Kaleido itself")]),
    ("Control API", &[Group("Files", "Automation", "")]),
];

/// The section with this name, by its place in `SECTIONS`.
pub fn section_at(name: &str) -> usize {
    SECTIONS.iter().position(|(section, _)| *section == name).unwrap_or_else(|| panic!("no section {name}"))
}

/// Defaults that changed: the F-key and Ctrl hotkeys before 0.26, which many keyboards
/// no longer have or make awkward, and the overlay and the window screenshot, which
/// swapped Alt + Z and Alt + X in 0.36. A settings file holds every hotkey; one left as
/// it was gives way to today's default, one the user changed stays.
pub const OLD_KEYS: &[(&str, &str)] = &[
    ("key.clip", "Alt + F10"),
    ("key.record", "Alt + F9"),
    ("key.pause", "Alt + F8"),
    ("key.mark", "Alt + F3"),
    ("key.shot", "Alt + F1"),
    ("key.window", "Alt + F2"),
    ("key.stage1", "Ctrl + Alt + 1"),
    ("key.stage2", "Ctrl + Alt + 2"),
    ("key.stage3", "Ctrl + Alt + 3"),
    ("key.stage4", "Ctrl + Alt + 4"),
    ("key.stage0", "Ctrl + Alt + 0"),
    ("key.alert1", "Ctrl + Shift + 1"),
    ("key.alert2", "Ctrl + Shift + 2"),
    ("key.alert3", "Ctrl + Shift + 3"),
    ("key.alert4", "Ctrl + Shift + 4"),
    ("key.sound1", "Ctrl + Shift + 5"),
    ("key.sound2", "Ctrl + Shift + 6"),
    ("key.sound3", "Ctrl + Shift + 7"),
    ("key.sound4", "Ctrl + Shift + 8"),
    ("key.overlay", "Alt + Z"),
    ("key.window", "Alt + X"),
];

pub fn items() -> impl Iterator<Item = &'static Item> {
    PAGES.iter().flat_map(|p| p.1).flat_map(|g| g.1)
}

fn item_at(key: &str) -> Option<&'static Item> {
    items().find(|item| item.key == key)
}

fn reset_item(s: &mut State, it: &Item) {
    match it.ctl {
        Ctl::Key(default) | Ctl::Letter(default) => drop(s.keys.insert(it.key, default.to_owned())),
        Ctl::Words(default) => drop(s.words.insert(it.key, default.to_owned())),
        Ctl::Text(_) | Ctl::Secret(_) | Ctl::File(_) => drop(s.words.insert(it.key, String::new())),
        _ => {}
    }
    s.set(it.key, it.default);
}

/// The settings a section shows.
fn section_items(section: usize) -> Vec<&'static Item> {
    SECTIONS[section]
        .1
        .iter()
        .flat_map(|part| match part {
            Group(page, group, _) => PAGES[page_at(page)].1.iter().filter(|(name, _)| name == group).flat_map(|(_, items)| items.iter()).collect::<Vec<_>>(),
            Items(keys) => keys.iter().filter_map(|key| item_at(key)).collect(),
            Also => Vec::new(),
        })
        .collect()
}

/// Puts every setting of a section back as it came.
pub fn reset_section(s: &mut State, section: usize) {
    for it in section_items(section) {
        reset_item(s, it);
    }
}

#[cfg(test)]
pub fn page(ui: &mut Ui, page: usize, s: &mut State) {
    for (name, _) in PAGES[page].1 {
        group(ui, page, name, name, s);
    }
}

/// The page with this name, by its place in `PAGES`.
pub fn page_at(name: &str) -> usize {
    PAGES.iter().position(|(page, _)| *page == name).unwrap_or_else(|| panic!("no page {name}"))
}

fn heading(ui: &mut Ui, words: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    ui.painter().text(pos2(r.left() + 8.0, r.bottom() - 10.0), Align2::LEFT_CENTER, words, kit::sb(kit::BODY), kit::MUTED);
}

fn group(ui: &mut Ui, page: usize, name: &str, title: &str, s: &mut State) {
    let Some((_, items)) = PAGES[page].1.iter().find(|(group, _)| *group == name) else { return };
    let page_name = PAGES[page].0;
    if !title.is_empty() {
        heading(ui, title);
    }
    match (page_name, name) {
        ("Sound", "Devices") => audio_devices(ui, s),
        ("Scenes", "Scenes & layers") => scenes_panel(ui, s),
        _ => {
            if (page_name, name) == ("Capture", "Webcam overlay") {
                webcam_picker(ui, s);
            }
            if (page_name, name) == ("Files", "Profiles") {
                profiles_panel(ui, s);
            }
            items.iter().for_each(|it| row(ui, it, s));
            if (page_name, name) == ("Sound", "Microphone") {
                vst3_picker(ui, s);
            }
        }
    }
    let leaving = !s.words.get("apps.leave").is_none_or(|list| list.trim().is_empty());
    if (page_name, name) == ("Instant replay", "Sound") && (s.get("audio.tracks") != 0 || leaving) {
        heard(ui, s, leaving);
    }
    if (page_name, name) == ("Sound", "Programs") && !s.snap.audio_apps.is_empty() {
        app_volumes(ui, s);
    }
    if name == "Sound for Discord" {
        sound_output(ui, s);
    }
}

fn labelled(ui: &mut Ui, title: &str, desc: &str, size: Vec2) -> Rect {
    let avail = ui.available_width();
    let stacked = size.x > avail * 0.55;
    let words_w = if stacked { avail - 16.0 } else { avail - 16.0 - size.x - 24.0 };
    let described = !desc.is_empty();
    let title = ui.painter().layout(title.to_owned(), kit::sb(kit::BODY), kit::TEXT, words_w);
    let desc = ui.painter().layout(desc.to_owned(), kit::f(kit::SMALL), kit::FAINT, words_w);
    let title_h = title.size().y;
    let words_h = title_h + if described { desc.size().y + 1.0 } else { 0.0 };
    let inner_h = if stacked { words_h + 8.0 + size.y } else { words_h.max(size.y) };
    let h = (inner_h + 26.0).max(60.0);
    let (r, _) = ui.allocate_exact_size(vec2(avail, h), Sense::hover());
    let top = r.top() + (h - inner_h) / 2.0;
    let words_y = if stacked { top } else { r.center().y - words_h / 2.0 };
    let p = ui.painter();
    p.galley(pos2(r.left() + 8.0, words_y), title, kit::TEXT);
    if described {
        p.galley(pos2(r.left() + 8.0, words_y + title_h + 1.0), desc, kit::FAINT);
    }
    p.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, kit::STROKE));
    if stacked {
        Rect::from_min_size(pos2(r.left() + 8.0, top + words_h + 8.0), size)
    } else {
        Rect::from_center_size(pos2(r.right() - 8.0 - size.x / 2.0, r.center().y), size)
    }
}

fn pick(ui: &mut Ui, title: &str, desc: &str, salt: impl kit::Salt, names: &[String], at: usize) -> Option<usize> {
    let names: Vec<String> = names.iter().map(|name| kit::elide(ui, name, kit::f(kit::BODY), 300.0)).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let w = refs.iter().map(|name| kit::select_w(ui, name)).fold(120.0, f32::max).min(338.0);
    let r = labelled(ui, title, desc, vec2(w, 30.0));
    kit::select(ui, r, salt, &refs, at.min(refs.len().saturating_sub(1)))
}

/// Multi-layer scene management: switch scenes with GPU transitions, add/delete
/// scenes, and reorder/toggle/add Capture, Color, Text, Image, and Browser/Web layers.
fn scenes_panel(ui: &mut Ui, s: &mut State) {
    use kaleido_engine::{LayerKind, Scene, SceneLayer};
    use kit::{Fill, btn, btn_w};
    if s.scenes.is_empty() {
        s.scenes.push(Scene::default_main());
        s.active_scene = 0;
    }
    if s.active_scene >= s.scenes.len() {
        s.active_scene = 0;
    }
    let w = ui.available_width();
    let (pills, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
    let mut x = pills.left() + 8.0;
    let del_w = if s.scenes.len() > 1 { btn_w(ui, "", "Delete scene", Fill::Bare) } else { 0.0 };
    let limit = pills.right() - 8.0 - del_w - 8.0;
    let mut switch_to = None;
    for (idx, scene) in s.scenes.iter().enumerate() {
        let fill = if idx == s.active_scene { Fill::White } else { Fill::Raised };
        let bw = btn_w(ui, "", &scene.name, fill);
        if x + bw > limit && idx > 0 {
            break;
        }
        if btn(ui, Rect::from_min_size(pos2(x, pills.top() + 5.0), vec2(bw, 30.0)), ("scene-pick", idx), "", &scene.name, fill).clicked() {
            switch_to = Some(idx);
        }
        x += bw + 6.0;
    }
    if let Some(idx) = switch_to {
        s.actions.push(Action::SwitchScene(idx));
    }
    if del_w > 0.0 && btn(ui, Rect::from_min_size(pos2(pills.right() - 8.0 - del_w, pills.top() + 5.0), vec2(del_w, 30.0)), "scene-del", "", "Delete scene", Fill::Bare).clicked() {
        s.scenes.remove(s.active_scene);
        s.active_scene = s.active_scene.min(s.scenes.len().saturating_sub(1));
        s.changed = true;
    }

    let (add_line, _) = ui.allocate_exact_size(vec2(w, 42.0), Sense::hover());
    let add_w = btn_w(ui, kit::ico::ADD, "Add scene", Fill::Raised);
    let field = Rect::from_min_max(pos2(add_line.left() + 8.0, add_line.top() + 5.0), pos2(add_line.right() - 8.0 - add_w - 6.0, add_line.bottom() - 5.0));
    kit::field(ui, field, "", &mut s.scene_draft, "New scene name: BRB, Starting soon, Just chatting", false);
    let add = Rect::from_min_max(pos2(field.right() + 6.0, field.top()), pos2(add_line.right() - 8.0, field.bottom()));
    if btn(ui, add, "scene-add", kit::ico::ADD, "Add scene", Fill::Raised).clicked() {
        let name = s.scene_draft.trim().to_owned();
        if !name.is_empty() {
            s.scenes.push(Scene { name, layers: vec![SceneLayer::main_capture()] });
            let idx = s.scenes.len() - 1;
            s.scene_draft.clear();
            s.changed = true;
            s.actions.push(Action::SwitchScene(idx));
        }
    }

    let scene_idx = s.active_scene;
    let scene_name = s.scenes[scene_idx].name.clone();
    let (lh, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
    let about = format!("Layers in {scene_name}, bottom to top. Scripts switch to it with --cmd scene:{scene_name}");
    ui.painter().text(pos2(lh.left() + 8.0, lh.center().y), Align2::LEFT_CENTER, kit::elide(ui, &about, kit::f(kit::SMALL), w - 16.0), kit::f(kit::SMALL), kit::FAINT);

    let mut move_op: Option<(usize, isize)> = None;
    let mut remove_idx: Option<usize> = None;
    let mut toggle_idx: Option<usize> = None;
    let count = s.scenes[scene_idx].layers.len();
    for (li, layer) in s.scenes[scene_idx].layers.iter().enumerate() {
        let (row_r, _) = ui.allocate_exact_size(vec2(w, 36.0), Sense::hover());
        let kind_label = match &layer.kind {
            LayerKind::MainCapture => "Capture".to_owned(),
            LayerKind::Color(_) => "Colour".to_owned(),
            LayerKind::Image(p) => format!("Image, {}", p.file_name().unwrap_or_default().to_string_lossy()),
            LayerKind::Text(t) => format!("Text, {t}"),
            LayerKind::Web { url, refresh_secs } => format!("Web page every {refresh_secs} s, {url}"),
        };
        let shown_words = if layer.visible { "Shown" } else { "Hidden" };
        let mut rx = row_r.right() - 8.0;
        let mut at = |w: f32| {
            rx -= w;
            let r = Rect::from_min_size(pos2(rx, row_r.top() + 4.0), vec2(w, 28.0));
            rx -= 4.0;
            r
        };
        let remove_w = btn_w(ui, "", "Remove", Fill::Bare);
        if btn(ui, at(remove_w), ("l-rm", scene_idx, li), "", "Remove", Fill::Bare).clicked() {
            remove_idx = Some(li);
        }
        if btn(ui, at(30.0), ("l-dn", scene_idx, li), "\u{E74B}", "", Fill::Bare).on_hover_text("Down a layer").clicked() && li + 1 < count {
            move_op = Some((li, 1));
        }
        if btn(ui, at(30.0), ("l-up", scene_idx, li), "\u{E74A}", "", Fill::Bare).on_hover_text("Up a layer").clicked() && li > 0 {
            move_op = Some((li, -1));
        }
        let shown_w = btn_w(ui, "", "Hidden", Fill::Raised);
        if btn(ui, at(shown_w), ("l-vis", scene_idx, li), "", shown_words, if layer.visible { Fill::Raised } else { Fill::Bare }).clicked() {
            toggle_idx = Some(li);
        }
        let label = kit::elide(ui, &format!("{}. {}, {kind_label}", li + 1, layer.name), kit::f(kit::BODY), (rx - row_r.left() - 16.0).max(60.0));
        ui.painter().text(pos2(row_r.left() + 8.0, row_r.center().y - 1.0), Align2::LEFT_CENTER, label, kit::f(kit::BODY), if layer.visible { kit::TEXT } else { kit::FAINT });
    }
    if let Some(i) = toggle_idx {
        s.scenes[scene_idx].layers[i].visible = !s.scenes[scene_idx].layers[i].visible;
        s.changed = true;
    }
    if let Some((i, dir)) = move_op {
        let j = (i as isize + dir) as usize;
        s.scenes[scene_idx].layers.swap(i, j);
        s.changed = true;
    }
    if let Some(i) = remove_idx {
        s.scenes[scene_idx].layers.remove(i);
        s.changed = true;
    }

    let (draft_line, _) = ui.allocate_exact_size(vec2(w, 42.0), Sense::hover());
    kit::field(ui, draft_line.shrink2(vec2(8.0, 5.0)), "", &mut s.layer_draft, "Words for a text layer, or a web address or .html file for a web layer", false);
    let (btn_line, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
    let mut bx = btn_line.left() + 8.0;
    for (idx, label) in ["Capture", "Colour", "Text", "Image", "Web page"].into_iter().enumerate() {
        let bw = btn_w(ui, kit::ico::ADD, label, Fill::Raised);
        if bx + bw > btn_line.right() {
            break;
        }
        if btn(ui, Rect::from_min_size(pos2(bx, btn_line.top() + 5.0), vec2(bw, 30.0)), ("l-add", idx), kit::ico::ADD, label, Fill::Raised).clicked() {
            let draft = s.layer_draft.trim().to_owned();
            match idx {
                0 => {
                    s.scenes[scene_idx].layers.push(SceneLayer::main_capture());
                    s.changed = true;
                }
                1 => {
                    s.scenes[scene_idx].layers.push(SceneLayer { name: "Dark backdrop".into(), visible: true, rect: [0.0, 0.0, 1.0, 1.0], opacity: 0.85, kind: LayerKind::Color([16, 16, 22, 255]) });
                    s.changed = true;
                }
                2 => {
                    let text = if draft.is_empty() { "Be Right Back".to_owned() } else { draft };
                    s.scenes[scene_idx].layers.push(SceneLayer { name: "Text".into(), visible: true, rect: [0.25, 0.42, 0.50, 0.14], opacity: 1.0, kind: LayerKind::Text(text) });
                    s.layer_draft.clear();
                    s.changed = true;
                }
                3 => s.actions.push(Action::PickLayerImage(scene_idx)),
                _ => {
                    let url = if draft.is_empty() { "https://example.com".to_owned() } else { draft };
                    s.scenes[scene_idx].layers.push(SceneLayer { name: "Browser".into(), visible: true, rect: [0.65, 0.05, 0.30, 0.25], opacity: 1.0, kind: LayerKind::Web { url, refresh_secs: 5 } });
                    s.layer_draft.clear();
                    s.changed = true;
                }
            }
        }
        bx += bw + 6.0;
    }
}

fn profiles_panel(ui: &mut Ui, s: &mut State) {
    let mut names = vec!["None".to_owned()];
    names.extend(s.profiles.iter().cloned());
    let at = s.active_profile.as_deref().and_then(|cur| s.profiles.iter().position(|p| p == cur)).map_or(0, |i| i + 1);
    let desc = "Loading one sets every setting it holds; favourites, tags and hotkeys stay";
    let del_w = kit::btn_w(ui, "", "Delete", kit::Fill::Bare);
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let pick_w = refs.iter().map(|name| kit::select_w(ui, name)).fold(140.0, f32::max).min(260.0);
    let r = labelled(ui, "Profile in use", desc, vec2(pick_w + 6.0 + del_w, 30.0));
    if let Some(i) = kit::select(ui, Rect::from_min_size(r.min, vec2(pick_w, 30.0)), "profile-pick", &refs, at) {
        if i > 0 {
            s.actions.push(Action::LoadProfile(s.profiles[i - 1].clone()));
        }
    }
    if kit::btn(ui, Rect::from_min_max(pos2(r.right() - del_w, r.top()), r.max), "profile-del", "", "Delete", kit::Fill::Bare).clicked() {
        if let Some(cur) = s.active_profile.clone() {
            s.actions.push(Action::DeleteProfile(cur));
        }
    }
    let line = labelled(ui, "Save these settings as a profile", "Its name, such as Competitive 120 fps", vec2(338.0, 32.0));
    save_profile_row(ui, line, s, "profile-save");
}

fn save_profile_row(ui: &mut Ui, r: Rect, s: &mut State, salt: &str) {
    let save_w = kit::btn_w(ui, "", "Save", kit::Fill::Raised);
    let field = Rect::from_min_max(r.min, pos2(r.right() - save_w - 6.0, r.bottom()));
    let typed = kit::field(ui, field, "", &mut s.profile_draft, "Profile name", false);
    let entered = typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if kit::btn(ui, Rect::from_min_max(pos2(field.right() + 6.0, r.top()), r.max), salt, "", "Save", kit::Fill::Raised).clicked() || entered {
        let name = s.profile_draft.trim().to_owned();
        if !name.is_empty() {
            s.actions.push(Action::SaveProfile(name));
            s.profile_draft.clear();
        }
    }
}

fn webcam_picker(ui: &mut Ui, s: &mut State) {
    let cameras = s.cameras.clone();
    let mut names = vec!["Off".to_owned()];
    names.extend(cameras.iter().map(|c| c.name.clone()));
    let at = s.pip_camera.as_deref().and_then(|wanted| cameras.iter().position(|c| c.link == wanted || c.name == wanted)).map_or(0, |i| i + 1);
    let about = if cameras.is_empty() { "No camera or capture card found. Connect a webcam to place it over the video or record it as a source of its own" } else { "Drawn over the main video on the GPU. To keep it as a file of its own, add it as a source under Capture" };
    if let Some(i) = pick(ui, "Camera", about, "pip-camera", &names, at) {
        s.pip_camera = (i > 0).then(|| {
            let cam = &cameras[i - 1];
            if cam.link.is_empty() { cam.name.clone() } else { cam.link.clone() }
        });
        s.changed = true;
    }
}

fn vst3_picker(ui: &mut Ui, s: &mut State) {
    let plugins = s.vst3_plugins.clone();
    let mut names = vec!["Off".to_owned()];
    names.extend(plugins.iter().map(|p| p.name.clone()));
    let at = s.vst3_plugin.as_ref().and_then(|wanted| plugins.iter().position(|p| &p.path == wanted)).map_or(0, |i| i + 1);
    let about = if plugins.is_empty() { "None found in Common Files\\VST3. Install a 64-bit .vst3 plugin to run it on the microphone" } else { "A 64-bit VST3 effect run on the microphone after Kaleido's own treatment" };
    if let Some(i) = pick(ui, "VST3 plugin", about, "vst3-plugin", &names, at) {
        s.vst3_plugin = (i > 0).then(|| plugins[i - 1].path.clone());
        s.changed = true;
    }
}

fn audio_devices(ui: &mut Ui, s: &mut State) {
    let device = |ui: &mut Ui, salt: &'static str, title: &str, about: &str, first: String, devices: &[kaleido_engine::SoundOutput], chosen: &mut Option<String>| {
        let mut names = vec![first];
        names.extend(devices.iter().map(|d| d.name.clone()));
        let at = chosen.as_ref().and_then(|id| devices.iter().position(|d| &d.id == id)).map_or(0, |i| i + 1);
        let picked = pick(ui, title, about, salt, &names, at);
        if let Some(i) = picked {
            *chosen = (i > 0).then(|| devices[i - 1].id.clone());
        }
        picked.is_some()
    };
    let (outputs, inputs) = (s.outputs.clone(), s.inputs.clone());
    let default_of = |list: &[kaleido_engine::SoundOutput]| list.iter().find(|d| d.default).map_or_else(|| "Windows default".to_owned(), |d| format!("Default: {}", d.name));
    let mut changed = device(ui, "audio-sys-dev", "System audio", "Follows Windows' default as it changes, unless one is picked", default_of(&outputs), &outputs, &mut s.system_device);
    changed |= device(ui, "audio-mic-dev", "Microphone", "The voice. Follows Windows' default unless one is picked", default_of(&inputs), &inputs, &mut s.mic_device);
    changed |= device(ui, "audio-extra-in", "Second input", "Another microphone, line-in or a capture card's sound, mixed with the microphone", "None".to_owned(), &inputs, &mut s.extra_input);
    s.changed |= changed;
}

fn app_volumes(ui: &mut Ui, s: &mut State) {
    let apps: Vec<String> = s.snap.audio_apps.iter().filter(|(_, heard)| *heard != Heard::LeftOut).map(|(name, _)| name.clone()).collect();
    if apps.is_empty() {
        return;
    }
    heading(ui, "How loud each program is recorded");
    for app in apps {
        let key = app.to_lowercase();
        let current = s.app_gains.get(&key).copied().unwrap_or(1.0);
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        let name = kit::elide(ui, &app, kit::f(kit::BODY), (line.width() * 0.4).max(80.0));
        ui.painter().text(pos2(line.left() + 8.0, line.center().y - 1.0), Align2::LEFT_CENTER, name, kit::f(kit::BODY), kit::TEXT);
        let bar = Rect::from_min_max(pos2(line.right() - 8.0 - 60.0 - 220.0, line.center().y - 2.0), pos2(line.right() - 8.0 - 60.0, line.center().y + 2.0));
        let resp = ui.interact(bar.expand2(vec2(8.0, 8.0)), ui.scope_id().with(("app-vol", &key)), Sense::click_and_drag());
        let mut next = current;
        if resp.double_clicked() {
            next = 1.0;
        } else if resp.dragged() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                next = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0) * 2.0;
            }
        }
        if (next - current).abs() > 1e-3 {
            if (next - 1.0).abs() < 0.03 {
                s.app_gains.remove(&key);
            } else {
                s.app_gains.insert(key.clone(), next);
            }
            s.changed = true;
        }
        let p = ui.painter();
        let x = bar.left() + bar.width() * (next / 2.0).clamp(0.0, 1.0);
        p.rect_filled(bar, kit::CORNER, kit::NESTED);
        p.rect_filled(Rect::from_min_max(bar.min, pos2(x, bar.bottom())), kit::CORNER, kit::TEXT);
        p.vline(bar.center().x, (bar.top() - 4.0)..=(bar.bottom() + 4.0), Stroke::new(1.0, kit::STROKE_HI));
        p.rect_filled(Rect::from_center_size(pos2(x, bar.center().y), Vec2::splat(2.0 * (if resp.hovered() || resp.dragged() { 8.0 } else { 7.0 }))), kit::CORNER, kit::TEXT);
        kit::num(p, pos2(line.right() - 8.0, line.center().y), Align2::RIGHT_CENTER, &format!("{:.0} %", next * 100.0), kit::BODY, if (next - 1.0).abs() > 0.03 { kit::TEXT } else { kit::FAINT });
        p.hline(line.x_range(), line.bottom() - 0.5, Stroke::new(1.0, kit::STROKE));
    }
}

/// Where the sound for Discord is played: an output the user does not listen to.
fn sound_output(ui: &mut Ui, s: &mut State) {
    let quiet = kaleido_engine::quiet_output(&s.outputs).map(|output| output.id.clone());
    let mut names = vec![match quiet.as_ref().and_then(|id| s.outputs.iter().find(|output| &output.id == id)) {
        Some(output) => format!("Automatic: {}", output.name),
        None => "Automatic: none found".to_owned(),
    }];
    let listed: Vec<kaleido_engine::SoundOutput> = s.outputs.iter().filter(|output| !output.default).cloned().collect();
    names.extend(listed.iter().map(|output| output.name.clone()));
    let at = s.stage_output.as_ref().and_then(|id| listed.iter().position(|output| &output.id == id)).map_or(0, |at| at + 1);
    let about = if quiet.is_none() && s.stage_output.is_none() { "No output here is plainly not for listening. Install VB-Audio Virtual Cable (free), or pick an output you have turned down" } else { "Not the one you listen to, or you would hear it twice. Your default output is not offered" };
    if let Some(i) = pick(ui, "Played on", about, "sound-output", &names, at) {
        s.stage_output = (i > 0).then(|| listed[i - 1].id.clone());
        s.changed = true;
    }
}

/// Which program's sound is going to which track, live. It answers "is my voice
/// chat really on its own track?" before the recording, not after.
fn heard(ui: &mut Ui, s: &State, leaving: bool) {
    let on = |to: Heard, none: &str| -> String {
        let names: Vec<&str> = s.snap.audio_apps.iter().filter(|(_, heard)| *heard == to).map(|(name, _)| name.as_str()).collect();
        if names.is_empty() { none.to_owned() } else { names.join(", ") }
    };
    let mut rows: Vec<(String, String)> = match s.get("audio.tracks") {
        1 => vec![("2, games and others".into(), on(Heard::Track(1), "None")), ("4, voice chat".into(), on(Heard::Track(3), "None")), ("5, music".into(), on(Heard::Track(4), "None"))],
        2 => (2..2 + PROGRAM_TRACKS).map(|track| (format!("Track {}", track + 1), on(Heard::Track(track), "Free"))).chain([("Mix only".to_owned(), on(Heard::Mix, "None"))]).collect(),
        _ => Vec::new(),
    };
    if leaving {
        rows.push(("Left out".into(), on(Heard::LeftOut, "None")));
    }
    heading(ui, "Where the sound goes now");
    for (track, programs) in rows {
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        ui.painter().text(pos2(line.left() + 8.0, line.center().y - 1.0), Align2::LEFT_CENTER, track, kit::f(kit::BODY), kit::FAINT);
        let programs = kit::elide(ui, &programs, kit::f(kit::BODY), line.width() - 180.0);
        ui.painter().text(pos2(line.right() - 8.0, line.center().y - 1.0), Align2::RIGHT_CENTER, programs, kit::f(kit::BODY), kit::TEXT);
    }
}

/// The sources recorded beside the main one: for each slot, what it records,
/// at what size and rate, and how it is doing.
fn extra_record(ui: &mut Ui, s: &mut State) {
    let options = |key: &str| match item_at(key).map(|item| &item.ctl) {
        Some(Ctl::Drop(options)) => *options,
        _ => &[],
    };
    let (sizes, rates) = (options("video.size"), options("video.rate"));
    heading(ui, "Also record");
    let w = ui.available_width();
    let about = "Up to four more displays, cameras or windows, each to a file of its own beside the main one's, with the same sound. Each keeps its own instant replay: a clip saves the same moments of all of them. Each needs an encoder of its own, which a graphics card may not have to spare";
    let about = ui.painter().layout(about.to_owned(), kit::f(kit::SMALL), kit::FAINT, w - 16.0);
    let (text, _) = ui.allocate_exact_size(about.size() + vec2(0.0, 8.0), Sense::hover());
    ui.painter().galley(text.min + vec2(8.0, 0.0), about, kit::FAINT);
    for slot in 0..EXTRAS {
        let choices = s.extra_choices(slot);
        let mut names: Vec<String> = vec!["Nothing".to_owned()];
        names.extend(choices.iter().map(|source| match source.target {
            kaleido_engine::Target::Window(_) => format!("Window, {}", source.name),
            kaleido_engine::Target::Camera(_) => format!("Camera, {}", source.name),
            _ => source.name.clone(),
        }));
        let picked = s.extras[slot].map(|also| also.target);
        let at = match picked {
            None => 0,
            Some(target) => match choices.iter().position(|source| source.target == target) {
                Some(at) => at + 1,
                None => {
                    let display = s.sources.iter().find(|source| source.target == target && !matches!(target, kaleido_engine::Target::Window(_)));
                    names.push(match (display, s.extra_state(slot)) {
                        (Some(display), _) => format!("{}, the main source now", display.name),
                        (None, Some(state)) if !state.name.is_empty() => format!("Window, {}", state.name),
                        _ => "A window that is not there".to_owned(),
                    });
                    names.len() - 1
                }
            },
        };
        let (words, colour) = match s.extra_state(slot) {
            Some(state) if state.problem.is_some() => (state.problem.clone().unwrap_or_default(), kit::RED),
            Some(state) if !state.encoder.is_empty() => (format!("{:.0} fps on {}{}", state.encoded_fps, crate::studio::encoder(&state.encoder), state.replay.map_or(String::new(), |(kept, _)| format!(", replay {}", kit::mmss(kept.as_secs() as u32)))), kit::FAINT),
            Some(state) if !state.name.is_empty() => ("Captured; encoded while replay or a recording runs".to_owned(), kit::FAINT),
            Some(_) => ("Starting".to_owned(), kit::FAINT),
            None if picked.is_some() => ("Not recorded again: the main source captures it".to_owned(), kit::FAINT),
            None => (String::new(), kit::FAINT),
        };
        let title = format!("Source {}", slot + 2);
        let names: Vec<String> = names.iter().map(|name| kit::elide(ui, name, kit::f(kit::BODY), 300.0)).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let pick_w = refs.iter().map(|name| kit::select_w(ui, name)).fold(160.0, f32::max).min(338.0);
        let also = s.extras[slot];
        let size_w = 110.0;
        let total = if also.is_some() { pick_w + 2.0 * (size_w + 6.0) } else { pick_w };
        let r = labelled(ui, &title, if colour == kit::RED { "" } else { &words }, vec2(total.min(w * 0.55), 30.0));
        let pick_r = Rect::from_min_size(pos2(r.right() - total.min(w * 0.55), r.top()), vec2(pick_w.min(r.width()), 30.0));
        if let Some(choice) = kit::select(ui, pick_r, ("also", slot), &refs, at) {
            match choice {
                0 => s.set_extra(slot, None),
                choice if choice <= choices.len() => s.set_extra(slot, Some(choices[choice - 1].target)),
                _ => {}
            }
        }
        if colour == kit::RED {
            let note = ui.painter().layout(words, kit::f(kit::SMALL), kit::RED, w - 16.0);
            let (line, _) = ui.allocate_exact_size(note.size() + vec2(0.0, 10.0), Sense::hover());
            ui.painter().galley(line.min + vec2(8.0, 0.0), note, kit::RED);
        }
        let Some(also) = also else { continue };
        let (offered_sizes, offered_rates) = s.extra_offered(slot);
        let shown = |offered: &[usize], labels: &[&'static str]| offered.iter().map(|&i| labels[i]).collect::<Vec<&str>>();
        let nearest = |offered: &[usize], value: usize| offered.iter().position(|&i| i == value).or_else(|| offered.iter().rposition(|&i| i < value)).unwrap_or(0);
        let rate_at = Rect::from_min_size(pos2(r.right() - size_w, r.top()), vec2(size_w, 30.0));
        let size_at = rate_at.translate(vec2(-size_w - 6.0, 0.0));
        if let Some(i) = kit::select(ui, size_at, ("also-size", slot), &shown(&offered_sizes, sizes), nearest(&offered_sizes, also.size)) {
            s.extras[slot] = Some(Extra { size: offered_sizes[i], ..also });
            s.changed = true;
        }
        if let Some(i) = kit::select(ui, rate_at, ("also-rate", slot), &shown(&offered_rates, rates), nearest(&offered_rates, also.rate)) {
            s.extras[slot] = Some(Extra { rate: offered_rates[i], ..also });
            s.changed = true;
        }
    }
}

fn key_words(s: &State, it: &Item) -> String {
    if s.binding == Some(it.key) {
        if matches!(it.ctl, Ctl::Letter(_)) { "Press the new key" } else { "Press the new keys" }.to_owned()
    } else {
        s.keys.get(it.key).cloned().unwrap_or_default()
    }
}

fn key_w(ui: &Ui, s: &State, it: &Item) -> f32 {
    if s.binding == Some(it.key) { kit::text_w(ui, &key_words(s, it), kit::sb(kit::SMALL)) + 18.0 } else { kit::keycaps_w(ui, &key_words(s, it)).max(18.0) + 8.0 }
}

fn key_button(ui: &Ui, r: Rect, salt: impl kit::Salt, it: &Item, s: &mut State) {
    let waiting = s.binding == Some(it.key);
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    let p = ui.painter();
    if waiting {
        p.rect_filled(r, kit::CORNER, kit::LIT);
        p.text(r.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, key_words(s, it), kit::sb(kit::SMALL), kit::INK);
    } else {
        if resp.hovered() {
            p.rect_filled(r, kit::CORNER, kit::RAISED);
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let caps_w = kit::keycaps_w(ui, &key_words(s, it));
        kit::keycaps(p, pos2(r.right() - 4.0 - caps_w, r.center().y), &key_words(s, it), false);
    }
    let hint = if matches!(it.ctl, Ctl::Letter(_)) { "Click, then press the new key. Esc keeps the old one" } else { "Click, then press the new keys. Esc keeps the old ones" };
    if resp.on_hover_text(hint).clicked() {
        s.binding = (!waiting).then_some(it.key);
    }
    bind(ui, it, s);
}

fn bind(ui: &Ui, it: &Item, s: &mut State) {
    if s.binding != Some(it.key) {
        return;
    }
    let pressed = ui.input(|input| input.events.iter().find_map(|event| if let Event::Key { key, pressed: true, modifiers, .. } = event { Some((*key, *modifiers)) } else { None }));
    let Some((key, modifiers)) = pressed else { return };
    if key == Key::Escape {
        s.binding = None;
        return;
    }
    if matches!(it.ctl, Ctl::Letter(_)) {
        let other = if it.key == "key.switch.left" { "key.switch.right" } else { "key.switch.left" };
        if crate::hotkey::single(key.name()).is_none() {
            s.say("That needs a letter, a digit or a function key", true);
        } else if s.keys.get(other).is_some_and(|taken| taken == key.name()) {
            s.say(format!("{} already moves the other way", key.name()), true);
        } else {
            s.keys.insert(it.key, key.name().to_owned());
            s.binding = None;
            s.changed = true;
        }
        return;
    }
    match crate::hotkey::text(modifiers, key) {
        Some(text) if s.keys.iter().any(|(other, taken)| *other != it.key && *taken == text) => s.say(format!("{text} already does something else"), true),
        Some(text) => {
            s.keys.insert(it.key, text);
            s.binding = None;
            s.changed = true;
        }
        None => s.say("That key needs Ctrl, Alt or Shift held with it", true),
    }
}

fn row(ui: &mut Ui, it: &Item, s: &mut State) {
    let options: &[&str] = match it.ctl {
        Ctl::Seg(options) | Ctl::Drop(options) | Ctl::Steps(options) => options,
        _ => &[],
    };
    let offered = s.offered(it.key).unwrap_or_else(|| (0..options.len()).collect());
    let shown: Vec<&str> = offered.iter().map(|&i| options[i]).collect();
    let v = s.chosen(it.key);
    let at = offered.iter().position(|&i| i == v).unwrap_or(0);
    let avail = ui.available_width();
    let size = match it.ctl {
        Ctl::Toggle => vec2(32.0, 18.0),
        Ctl::Seg(_) => vec2(kit::segments_w(ui, &shown), 32.0),
        Ctl::Drop(_) => vec2(shown.iter().map(|o| kit::select_w(ui, o)).fold(96.0, f32::max).min(280.0), 30.0),
        Ctl::Steps(_) => vec2(300.0, 30.0),
        Ctl::Key(_) | Ctl::Letter(_) => vec2(key_w(ui, s, it), 26.0),
        Ctl::Words(_) | Ctl::Text(_) | Ctl::Secret(_) => vec2(300.0_f32.min(avail * 0.5), 32.0),
        Ctl::Folder | Ctl::File(_) => vec2(360.0_f32.min(avail * 0.55), 32.0),
    };
    let c = labelled(ui, it.title, it.desc, size);
    let picked = match it.ctl {
        Ctl::Toggle => kit::toggle(ui, c, it.key, v == 1).then_some(1 - v),
        Ctl::Seg(_) => kit::segments(ui, c, it.key, &shown, at).map(|i| offered[i]),
        Ctl::Drop(_) => kit::select(ui, c, it.key, &shown, at).map(|i| offered[i]),
        Ctl::Steps(_) => kit::steps(ui, c, it.key, &shown, at).map(|i| offered[i]),
        Ctl::Key(_) | Ctl::Letter(_) => {
            key_button(ui, c, it.key, it, s);
            None
        }
        Ctl::Words(_) | Ctl::Text(_) | Ctl::Secret(_) => {
            let hint = match it.ctl {
                Ctl::Text(hint) | Ctl::Secret(hint) => hint.to_owned(),
                _ => format!("{}: names with commas between", it.title),
            };
            let typed = kit::field(ui, c, "", s.words.entry(it.key).or_default(), &hint, matches!(it.ctl, Ctl::Secret(_)));
            if typed.lost_focus() {
                s.changed = true;
            }
            None
        }
        Ctl::File(media) => {
            let (empty, now) = match media {
                Media::Picture => ("No picture picked", "Show now"),
                Media::Sound => ("No sound picked", "Play now"),
            };
            let (pick_w, now_w) = (kit::btn_w(ui, "", "Pick", kit::Fill::Raised), kit::btn_w(ui, "", now, kit::Fill::Raised));
            let file = s.words.get(it.key).map(|path| path.trim().to_owned()).unwrap_or_default();
            let room = c.width() - pick_w - now_w - 24.0;
            let name = if file.is_empty() { empty.to_owned() } else { kit::elide_front(ui, &file, kit::f(kit::BODY), room) };
            let now_r = Rect::from_min_max(pos2(c.right() - now_w, c.top()), c.max);
            let pick_r = Rect::from_min_max(pos2(now_r.left() - 6.0 - pick_w, c.top()), pos2(now_r.left() - 6.0, c.bottom()));
            ui.painter().text(pos2(pick_r.left() - 12.0, c.center().y - 1.0), Align2::RIGHT_CENTER, name, kit::f(kit::BODY), if file.is_empty() { kit::FAINT } else { kit::MUTED });
            if kit::btn(ui, pick_r, (it.key, "pick"), "", "Pick", kit::Fill::Raised).clicked() {
                s.actions.push(Action::PickFile(it.key, media));
            }
            if kit::btn(ui, now_r, (it.key, "show"), "", now, kit::Fill::Raised).clicked() {
                s.actions.push(if media == Media::Sound { Action::TrySound(it.key) } else { Action::TryAlert(it.key) });
            }
            None
        }
        Ctl::Folder => {
            let (change_w, open_w) = (kit::btn_w(ui, "", "Change", kit::Fill::Raised), kit::btn_w(ui, "", "Open", kit::Fill::Raised));
            let open_r = Rect::from_min_max(pos2(c.right() - open_w, c.top()), c.max);
            let change_r = Rect::from_min_max(pos2(open_r.left() - 6.0 - change_w, c.top()), pos2(open_r.left() - 6.0, c.bottom()));
            let path = kit::elide_front(ui, &s.folder.display().to_string(), kit::f(kit::BODY), c.width() - change_w - open_w - 24.0);
            ui.painter().text(pos2(change_r.left() - 12.0, c.center().y - 1.0), Align2::RIGHT_CENTER, path, kit::f(kit::BODY), kit::MUTED);
            if kit::btn(ui, change_r, "pick-folder", "", "Change", kit::Fill::Raised).clicked() {
                s.actions.push(Action::PickFolder);
            }
            if kit::btn(ui, open_r, "open-folder", "", "Open", kit::Fill::Raised).clicked() {
                s.actions.push(Action::Open(s.folder.clone()));
            }
            None
        }
    };
    if let Some(n) = picked {
        s.set(it.key, n);
    }
}

fn option(s: &State, key: &str) -> &'static str {
    match item_at(key).map(|item| &item.ctl) {
        Some(Ctl::Seg(options) | Ctl::Drop(options) | Ctl::Steps(options)) => options.get(s.chosen(key)).copied().unwrap_or_default(),
        _ => "",
    }
}

fn on_off(s: &State, key: &str) -> &'static str {
    if s.get(key) == 1 { "on" } else { "off" }
}

fn typed(s: &State, key: &str) -> String {
    s.words.get(key).map_or(String::new(), |words| words.trim().to_owned())
}

fn rate(s: &State, prefix: &str) -> (f64, &'static str) {
    if prefix == "video" {
        if let Some((kept, bytes)) = s.snap.replay.filter(|(kept, _)| kept.as_secs() >= 5) {
            return (bytes as f64 / kept.as_secs_f64(), "at the rate instant replay is writing now");
        }
        if s.snap.megabits > 0.0 {
            return (s.snap.megabits as f64 * 125_000.0, "at the rate it is encoding now");
        }
    }
    let set = s.get(&format!("{prefix}.bitrate"));
    if set > 0 {
        return ([6.0, 10.0, 16.0, 25.0, 40.0, 60.0, 100.0][(set - 1).min(6)] * 125_000.0, "at the bit rate set");
    }
    let height = match option(s, &format!("{prefix}.size")) {
        "2160p" => 2160.0,
        "1440p" => 1440.0,
        "1080p" => 1080.0,
        "720p" => 720.0,
        _ => s.snap.output.1.max(s.snap.input.1).max(720) as f64,
    };
    let fps = option(s, &format!("{prefix}.rate")).trim_end_matches(" fps").parse::<f64>().unwrap_or(60.0);
    let base = [9.0, 17.0, 35.0, 80.0][s.get(&format!("{prefix}.quality")).min(3)];
    let motion = if fps <= 60.0 { fps / 60.0 } else { (fps / 60.0).sqrt() };
    (base * (height / 1080.0).powi(2) * motion * 125_000.0, "at what this quality makes at this size")
}

fn megabytes(bytes: f64) -> String {
    match bytes / f64::from(1 << 20) {
        mb if mb >= 1024.0 => format!("{:.1} GB", mb / 1024.0),
        mb => format!("{mb:.0} MB"),
    }
}

/// The line under each section's name in the list: what it is set to now.
pub fn note(s: &State, section: usize) -> String {
    match SECTIONS[section].0 {
        "Instant replay" if s.get("replay.on") == 0 => "Off".to_owned(),
        "Instant replay" => format!("{} kept, sound {}", option(s, "replay.length"), if s.get("audio.system") == 1 || s.get("audio.mic") == 1 { "on" } else { "off" }),
        "Recording" => format!("{}, {}", option(s, "rec.container"), match option(s, "rec.split") {
            "Off" => "one file".to_owned(),
            every => format!("split every {every}"),
        }),
        "Picture" => format!("{}, {}, {}", option(s, "video.size"), option(s, "video.rate"), option(s, "video.codec")),
        "Capture" => {
            let source = s.picked().map_or_else(|| s.snap.source.clone(), |source| source.name);
            let source = source.split(" · ").next().unwrap_or_default().to_owned();
            format!("{}cursor {}", if source.is_empty() { String::new() } else { format!("{source}, ") }, on_off(s, "video.cursor"))
        }
        "Sound" => format!("{}, microphone {}", option(s, "audio.tracks"), on_off(s, "audio.mic")),
        "Hotkeys" => format!("{} set", items().filter(|item| matches!(item.ctl, Ctl::Key(_)) && !typed_key(s, item.key).is_empty()).count()),
        "Scenes" => format!("{}, {} {}", if s.scenes.len() == 1 { "1 scene".to_owned() } else { format!("{} scenes", s.scenes.len()) }, option(s, "scene.transition"), option(s, "scene.duration")),
        "Stream" => format!("{}, {}", option(s, "stream.to"), if s.stream_to().is_some() { "ready" } else { "no key yet" }),
        "Alerts" => match ["alert.p1", "alert.p2", "alert.p3", "alert.p4", "sound.p1", "sound.p2", "sound.p3", "sound.p4"].iter().filter(|key| !typed(s, key).is_empty()).count() {
            0 => "None set".to_owned(),
            n => format!("{n} set"),
        },
        "Profiles" => match (&s.active_profile, s.profiles.len()) {
            (_, 0) => "None saved".to_owned(),
            (Some(name), _) => format!("{name} in use"),
            (None, n) => format!("{n} saved, none in use"),
        },
        "Privacy" => format!("Shield {}, {} programs", on_off(s, "privacy.on"), s.programs("privacy.apps").len()),
        "Output window" if s.get("stage.on") == 0 => "Off".to_owned(),
        "Output window" => format!("Shows {}", option(s, "stage.show").to_lowercase()),
        "Files" => {
            let folder = s.folder.display().to_string();
            s.free.map_or(folder.clone(), |free| format!("{folder}, {} free", megabytes(free as f64)))
        }
        "Control API" if s.get("api.on") == 0 => "Off".to_owned(),
        "Control API" => format!("On, port {}", if typed(s, "api.port").is_empty() { "4455".to_owned() } else { typed(s, "api.port") }),
        _ => String::new(),
    }
}

fn typed_key(s: &State, key: &str) -> String {
    s.keys.get(key).cloned().unwrap_or_default()
}

fn makes(s: &State, section: usize) -> Option<(String, String, String)> {
    match SECTIONS[section].0 {
        "Instant replay" if s.get("replay.on") == 1 => {
            let length = s.hotkey_clip().min(s.replay_length());
            let (bytes, from) = rate(s, "video");
            let keys = typed_key(s, "key.clip");
            let first = format!("saves a {} clip of about {}", kit::mmss(length.as_secs() as u32), megabytes(bytes * length.as_secs_f64()));
            let second = format!("Instant replay keeps {}, {from}: {:.0} Mb/s", option(s, "replay.length"), bytes * 8.0 / 1e6);
            Some((keys, first, second))
        }
        "Recording" => {
            let (bytes, from) = rate(s, "rec");
            let keys = typed_key(s, "key.record");
            let first = format!("records about {} a minute", megabytes(bytes * 60.0));
            let second = format!("An hour is about {}, {from}: {:.0} Mb/s", megabytes(bytes * 3600.0), bytes * 8.0 / 1e6);
            Some((keys, first, second))
        }
        _ => None,
    }
}

fn makes_note(ui: &mut Ui, s: &mut State, (keys, first, second): (String, String, String)) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.0), Sense::hover());
    let well = Rect::from_min_max(r.min + vec2(8.0, 6.0), r.max - vec2(8.0, 6.0));
    ui.painter().rect_filled(well, kit::CORNER, kit::WELL);
    let thumb = Rect::from_min_size(well.min + vec2(12.0, 8.0), vec2(96.0, 54.0));
    let newest = s.items.iter().find(|item| item.kind == crate::state::FileKind::Clip).map(|item| item.path.clone());
    let texture = newest.and_then(|path| s.thumbnail(&path));
    let p = ui.painter();
    p.rect_filled(thumb, kit::CORNER, kit::RAISED);
    if let Some(texture) = texture {
        kit::picture(ui, thumb, &texture);
    } else {
        p.text(thumb.center(), Align2::CENTER_CENTER, kit::ico::VIDEO, kit::icon(18.0), kit::FAINT);
    }
    let x = thumb.right() + 14.0;
    let caps = kit::keycaps(p, pos2(x, well.center().y - 10.0), &keys, false);
    p.text(pos2(caps.right() + 8.0, well.center().y - 11.0), Align2::LEFT_CENTER, first, kit::f(kit::BODY), kit::TEXT);
    p.text(pos2(x, well.center().y + 11.0), Align2::LEFT_CENTER, kit::elide(ui, &second, kit::f(kit::SMALL), well.right() - x - 12.0), kit::f(kit::SMALL), kit::FAINT);
}

fn sheet(ui: &mut Ui, section: usize, s: &mut State) {
    if let Some(made) = makes(s, section) {
        makes_note(ui, s, made);
    }
    for part in SECTIONS[section].1 {
        match part {
            Group(page, name, title) => group(ui, page_at(page), name, title, s),
            Items(keys) => keys.iter().filter_map(|key| item_at(key)).for_each(|it| row(ui, it, s)),
            Also => extra_record(ui, s),
        }
    }
}

fn short(key: &str) -> Option<&'static str> {
    Some(match key {
        "key.clip" => "Save clip",
        "key.record" => "Record",
        "key.pause" => "Pause",
        "key.mark" => "Bookmark",
        "key.shot" => "Screenshot",
        "key.window" => "Window shot",
        "key.snip" => "Region",
        "key.ocr" => "Copy text",
        "key.overlay" => "Overlay",
        "key.stage0" => "Program in front",
        "key.stage1" => "Program 1",
        "key.stage2" => "Program 2",
        "key.stage3" => "Program 3",
        "key.stage4" => "Program 4",
        "key.alert1" => "Picture 1",
        "key.alert2" => "Picture 2",
        "key.alert3" => "Picture 3",
        "key.alert4" => "Picture 4",
        "key.sound1" => "Sound 1",
        "key.sound2" => "Sound 2",
        "key.sound3" => "Sound 3",
        "key.sound4" => "Sound 4",
        _ => return None,
    })
}

/// The Settings page: the sections on the left with what each is set to, the
/// one picked as a sheet in the middle, and the profiles and the hotkeys on the right.
pub fn show(ui: &mut Ui, body: crate::layout::Body, s: &mut State) {
    if s.tab >= SECTIONS.len() {
        s.tab = 0;
    }
    let p = ui.painter().clone();
    let inner = kit::tray(&p, body.left, kit::TEXT, "Settings", &format!("{} sections", SECTIONS.len()));
    let row_h = (inner.height() / SECTIONS.len() as f32).min(46.0);
    for (i, (name, _)) in SECTIONS.iter().enumerate() {
        let r = Rect::from_min_size(pos2(inner.left(), inner.top() + i as f32 * row_h), vec2(inner.width(), row_h));
        if kit::list_row(ui, r, ("section", i), i == s.tab).clicked() {
            s.tab = i;
        }
        p.text(pos2(r.left() + 8.0, r.center().y - 9.0), Align2::LEFT_CENTER, *name, kit::f(kit::BODY), kit::TEXT);
        let note = kit::elide(ui, &note(s, i), kit::f(kit::SMALL), r.width() - 16.0);
        p.text(pos2(r.left() + 8.0, r.center().y + 9.0), Align2::LEFT_CENTER, note, kit::f(kit::SMALL), kit::FAINT);
    }

    let tab = s.tab;
    let sheet_r = body.centre;
    p.rect_filled(sheet_r, kit::CORNER, kit::SURFACE);
    kit::outline(&p, sheet_r, 1.0, kit::STROKE);
    let head = Rect::from_min_size(sheet_r.min, vec2(sheet_r.width(), 88.0));
    p.text(pos2(head.left() + 28.0, head.top() + 38.0), Align2::LEFT_CENTER, SECTIONS[tab].0, kit::sb(kit::HEADING), kit::TEXT);
    let about = match &s.active_profile {
        Some(profile) => format!("{}, in the {profile} profile", note(s, tab)),
        None => note(s, tab),
    };
    let reset_w = kit::btn_w(ui, "", "Reset this page", kit::Fill::Bare);
    let reset_r = Rect::from_min_size(pos2(head.right() - 28.0 - reset_w, head.top() + 50.0), vec2(reset_w, 30.0));
    p.text(pos2(head.left() + 28.0, head.top() + 63.0), Align2::LEFT_CENTER, kit::elide(ui, &about, kit::f(kit::BODY), reset_r.left() - head.left() - 44.0), kit::f(kit::BODY), kit::FAINT);
    if kit::btn(ui, reset_r, "reset", "", "Reset this page", kit::Fill::Bare).on_hover_text("Puts every setting on this page back as it came").clicked() {
        reset_section(s, tab);
    }
    p.hline(sheet_r.x_range(), head.bottom(), Stroke::new(1.0, kit::STROKE));
    let area = Rect::from_min_max(pos2(sheet_r.left() + 20.0, head.bottom() + 1.0), pos2(sheet_r.right() - 12.0, sheet_r.bottom() - 12.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt(("sheet", tab)));
    let faded = ScrollArea::vertical().id_salt(("sheet-scroll", tab)).auto_shrink(false).show(&mut child, |ui| {
        ui.set_width(area.width() - 8.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(8.0);
        sheet(ui, tab, s);
        ui.add_space(8.0);
    });
    kit::fade_scroll(child.painter(), &faded, kit::SURFACE);

    let profiles_h = 42.0 + s.profiles.len().clamp(1, PROFILE_ROWS) as f32 * 46.0 + 56.0;
    let profiles_r = Rect::from_min_size(body.right.min, vec2(body.right.width(), profiles_h));
    profiles_tray(ui, profiles_r, s);
    hotkeys_tray(ui, Rect::from_min_max(pos2(body.right.left(), profiles_r.bottom() + 12.0), body.right.max), s);
}

/// The most profiles the tray shows at once; more scroll inside it.
const PROFILE_ROWS: usize = 4;

fn profiles_tray(ui: &mut Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let inner = kit::tray(&p, r, kit::TEXT, "Profiles", "");
    if s.profiles.is_empty() {
        p.text(pos2(inner.left() + 8.0, inner.top() + 23.0), Align2::LEFT_CENTER, "None saved yet", kit::f(kit::BODY), kit::FAINT);
    }
    let list = Rect::from_min_size(inner.min, vec2(inner.width(), 46.0 * s.profiles.len().min(PROFILE_ROWS) as f32));
    let mut child = ui.new_child(UiBuilder::new().max_rect(list).id_salt("profiles-tray"));
    let faded = ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        profile_rows(ui, s);
    });
    kit::fade_scroll(child.painter(), &faded, kit::SURFACE);
    let line = Rect::from_min_max(pos2(inner.left() + 8.0, r.bottom() - 46.0), pos2(inner.right() - 8.0, r.bottom() - 14.0));
    save_profile_row(ui, line, s, "tray-profile-save");
}

fn profile_rows(ui: &mut Ui, s: &mut State) {
    let rules = s.profile_rules();
    for (i, name) in s.profiles.clone().iter().enumerate() {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        let p = ui.painter();
        let active = s.active_profile.as_ref() == Some(name);
        let resp = kit::list_row(ui, row, ("profile", i), active);
        p.text(pos2(row.left() + 15.0, row.center().y), Align2::CENTER_CENTER, kit::ico::GAME, kit::icon(14.0), kit::FAINT);
        let programs: Vec<String> = rules.iter().filter(|(_, profile)| profile.eq_ignore_ascii_case(name)).map(|(program, _)| format!("{program}.exe")).collect();
        let when = if programs.is_empty() { "Picked by hand".to_owned() } else { format!("When {} runs", programs.join(" or ")) };
        let right = if active { p.text(pos2(row.right() - 10.0, row.center().y - 1.0), Align2::RIGHT_CENTER, "In use", kit::f(kit::BODY), kit::TEXT).left() } else { row.right() };
        let room = right - row.left() - 46.0;
        p.text(pos2(row.left() + 32.0, row.center().y - 9.0), Align2::LEFT_CENTER, kit::elide(ui, name, kit::f(kit::BODY), room), kit::f(kit::BODY), kit::TEXT);
        p.text(pos2(row.left() + 32.0, row.center().y + 9.0), Align2::LEFT_CENTER, kit::elide(ui, &when, kit::f(kit::SMALL), room), kit::f(kit::SMALL), kit::FAINT);
        let items = [(if active { "Load it again" } else { "Use this profile" }, ""), ("Set the program that picks it", ""), ("-", ""), ("Delete", "")];
        match kit::menu(ui, &resp, row, name, &items) {
            Some(0) => s.actions.push(Action::LoadProfile(name.clone())),
            Some(1) => s.tab = section_at("Profiles"),
            Some(3) => s.actions.push(Action::DeleteProfile(name.clone())),
            _ => {}
        }
    }
}

fn hotkeys_tray(ui: &mut Ui, r: Rect, s: &mut State) {
    let hotkeys = page_at("Hotkeys");
    let keyed: Vec<&'static Item> = PAGES[hotkeys].1.iter().flat_map(|(_, items)| items.iter()).chain(PAGES.iter().enumerate().filter(|(page, _)| *page != hotkeys).flat_map(|(_, (_, groups))| groups.iter().flat_map(|(_, items)| items.iter()))).filter(|item| matches!(item.ctl, Ctl::Key(_))).collect();
    let p = ui.painter().clone();
    let set = keyed.iter().filter(|item| !typed_key(s, item.key).is_empty()).count();
    let inner = kit::tray(&p, r, kit::TEXT, "Hotkeys", &format!("{set} set"));
    let foot = 26.0;
    let list = Rect::from_min_max(inner.min, pos2(inner.right(), inner.bottom() - foot));
    let mut child = ui.new_child(UiBuilder::new().max_rect(list).id_salt("hotkeys-tray"));
    let faded = ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for it in &keyed {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
            let w = key_w(ui, s, it);
            let caps = Rect::from_min_size(pos2(row.right() - 4.0 - w, row.center().y - 12.0), vec2(w, 24.0));
            let name = short(it.key).unwrap_or(it.title);
            ui.painter().text(pos2(row.left() + 8.0, row.center().y - 1.0), Align2::LEFT_CENTER, kit::elide(ui, name, kit::f(kit::BODY), caps.left() - row.left() - 16.0), kit::f(kit::BODY), kit::TEXT);
            key_button(ui, caps, ("tray-key", it.key), it, s);
        }
    });
    kit::fade_scroll(child.painter(), &faded, kit::SURFACE);
    p.text(pos2(inner.left() + 8.0, inner.bottom() - 9.0), Align2::LEFT_CENTER, "Click a key, then press the new one", kit::f(kit::SMALL), kit::FAINT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_is_in_one_section() {
        for (page, groups) in PAGES {
            for (group, _) in groups.iter() {
                let found = SECTIONS.iter().flat_map(|(_, parts)| parts.iter()).filter(|part| matches!(part, Group(p, g, _) if p == page && g == group)).count();
                assert_eq!(found, 1, "{page} / {group}");
            }
        }
        for (_, parts) in SECTIONS {
            for part in parts.iter() {
                if let Items(keys) = part {
                    assert!(keys.iter().all(|key| item_at(key).is_some()));
                }
            }
        }
    }

    #[test]
    fn every_link_to_a_section_opens_the_section_of_that_name() {
        let sources = [include_str!("wall.rs"), include_str!("live.rs"), include_str!("home.rs"), include_str!("chrome.rs"), include_str!("settings.rs")];
        let calls = ["to_settings(s, \"", "section_at(\""];
        let names: Vec<&str> = sources.iter().flat_map(|source| calls.iter().flat_map(move |call| source.match_indices(call).map(move |(at, _)| source[at + call.len()..].split('"').next().unwrap()))).collect();
        assert!(names.len() >= 15, "{names:?}");
        for name in names {
            let mut s = State::new(std::path::PathBuf::from("C:\\Clips"));
            crate::wall::to_settings(&mut s, name);
            assert_eq!(SECTIONS[s.tab].0, name);
        }
    }

    #[test]
    fn a_section_resets_only_its_own_settings() {
        let mut s = State::new(std::path::PathBuf::from("C:\\Clips"));
        s.set("replay.length", 3);
        s.set("rec.countdown", 2);
        s.keys.insert("key.clip", "Alt + Q".into());
        reset_section(&mut s, section_at("Instant replay"));
        assert_eq!(s.get("replay.length"), 7);
        assert_eq!(s.keys["key.clip"], "Alt + C");
        assert_eq!(s.get("rec.countdown"), 2, "recording's settings are another section's");
    }

    #[test]
    fn a_clips_size_follows_what_replay_writes() {
        let mut s = State::new(std::path::PathBuf::from("C:\\Clips"));
        s.snap.replay = Some((std::time::Duration::from_secs(100), 250 << 20));
        s.set("replay.hotkey", 4);
        let (_, first, _) = makes(&s, section_at("Instant replay")).unwrap();
        assert_eq!(first, "saves a 2:00 clip of about 300 MB");
        s.snap.replay = None;
        s.set("video.bitrate", 2);
        assert_eq!(rate(&s, "video").0, 1_250_000.0);
    }
}
