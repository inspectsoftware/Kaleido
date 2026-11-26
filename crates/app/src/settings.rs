//! The settings pages as data, and the one renderer that lays them out.
//! Every setting listed here works. One that does not work yet is not listed.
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
type Group = (&'static str, &'static [Item]);

pub const PAGES: &[(&str, &[Group])] = &[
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
            item("key.clip", "Save clip", "How much it saves is set on the Replay page. To change a hotkey, click it and press the new keys", Ctl::Key("Alt + C"), 0),
            item("key.record", "Start or stop recording", "", Ctl::Key("Alt + R"), 0),
            item("key.pause", "Pause or resume recording", "", Ctl::Key("Alt + T"), 0),
            item("key.mark", "Bookmark this moment", "Kept with the recording, and with every clip that reaches back to it. The trim view shows them", Ctl::Key("Alt + B"), 0),
            item("key.shot", "Screenshot", "", Ctl::Key("Alt + S"), 0),
            item("key.window", "Screenshot of the window in front", "", Ctl::Key("Alt + X"), 0),
            item("key.snip", "Region screenshot", "Drag a rectangle on screen for a one-off screenshot without changing your recording region", Ctl::Key("Alt + A"), 0),
            item("key.ocr", "Copy text from screen (OCR)", "Drag a rectangle over any text on screen to copy it to your clipboard with Windows OCR", Ctl::Key("Alt + O"), 0),
            item("key.overlay", "Overlay", "A panel over the game with recording, instant replay, screenshots and the output window at hand, never recorded. It shows over games in a window or borderless. A game in exclusive fullscreen cannot be drawn over without reaching into it, which Kaleido does not do: set such a game to borderless", Ctl::Key("Alt + Z"), 0),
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

/// Pages hidden from the Settings sidebar (none currently).
pub const HIDDEN: &[&str] = &[];

/// The pages shown, as their places in `PAGES`.
pub fn shown_pages() -> Vec<usize> {
    (0..PAGES.len()).filter(|&page| !HIDDEN.contains(&PAGES[page].0)).collect()
}

/// The hotkeys before 0.26, on F-keys and Ctrl, which many keyboards no longer have
/// or make awkward. A settings file written then holds every one of them; one left
/// as it was gives way to today's default, one the user changed stays.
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
];

pub fn items() -> impl Iterator<Item = &'static Item> {
    PAGES.iter().flat_map(|p| p.1).flat_map(|g| g.1)
}

pub fn reset(s: &mut State, page: usize) {
    for it in PAGES[page].1.iter().flat_map(|g| g.1) {
        match it.ctl {
            Ctl::Key(default) | Ctl::Letter(default) => drop(s.keys.insert(it.key, default.to_owned())),
            Ctl::Words(default) => drop(s.words.insert(it.key, default.to_owned())),
            Ctl::Text(_) | Ctl::Secret(_) | Ctl::File(_) => drop(s.words.insert(it.key, String::new())),
            _ => {}
        }
        s.set(it.key, it.default);
    }
}

pub fn page(ui: &mut Ui, page: usize, s: &mut State) {
    let names: Vec<&str> = PAGES[page].1.iter().map(|(group, _)| *group).collect();
    groups(ui, page, &names, s);
}

/// The page with this name, by its place in `PAGES`.
pub fn page_at(name: &str) -> usize {
    PAGES.iter().position(|(page, _)| *page == name).unwrap_or_else(|| panic!("no page {name}"))
}

/// Some of a page's groups, in the page's order. `""` is the group that sits
/// directly on the page; `ALSO` is the Video page's sources recorded beside the
/// main one on their own, which otherwise follow its `""` group.
pub fn groups(ui: &mut Ui, page: usize, which: &[&str], s: &mut State) {
    for (group, items) in PAGES[page].1.iter().filter(|(group, _)| which.contains(group)) {
        if group.is_empty() {
            items.iter().for_each(|it| row(ui, it, s));
            ui.add_space(6.0);
            continue;
        }
        Frame::new().fill(kit::INSET).stroke(Stroke::new(1.0, kit::LINE)).corner_radius(kit::R).inner_margin(12.0).show(ui, |ui| {
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            ui.painter().text(head.left_center(), Align2::LEFT_CENTER, *group, kit::f(13.5), kit::DIM);
            ui.add_space(6.0);
            if PAGES[page].0 == "Sound" && *group == "Devices" {
                audio_devices(ui, s);
            } else if PAGES[page].0 == "Scenes" && *group == "Scenes & layers" {
                scenes_panel(ui, s);
            } else {
                if PAGES[page].0 == "Capture" && *group == "Webcam overlay" {
                    webcam_picker(ui, s);
                }
                if PAGES[page].0 == "Files" && *group == "Profiles" {
                    profiles_panel(ui, s);
                }
                items.iter().for_each(|it| row(ui, it, s));
                if PAGES[page].0 == "Sound" && *group == "Microphone" {
                    vst3_picker(ui, s);
                }
            }
        });
        ui.add_space(10.0);
        // Right under instant replay's sound: which program's sound goes to which track, live.
        let leaving = !s.words.get("apps.leave").is_none_or(|list| list.trim().is_empty());
        if PAGES[page].0 == "Instant replay" && *group == "Sound" && (s.get("audio.tracks") != 0 || leaving) {
            heard(ui, s, leaving);
            ui.add_space(10.0);
        }
        if PAGES[page].0 == "Sound" && *group == "Programs" && !s.snap.audio_apps.is_empty() {
            app_volumes(ui, s);
            ui.add_space(10.0);
        }
        if *group == "Sound for Discord" {
            sound_output(ui, s);
            ui.add_space(10.0);
        }
    }
    if which.contains(&ALSO) {
        extra_record(ui, s);
    }
}

/// The name `groups` knows the Video page's "Also record" by.
pub const ALSO: &str = "Also record";

/// Multi-layer scene management: switch scenes with GPU transitions, add/delete
/// scenes, and reorder/toggle/add Capture, Color, Text, Image, and Browser/Web layers.
fn scenes_panel(ui: &mut Ui, s: &mut State) {
    use kaleido_engine::{LayerKind, Scene, SceneLayer};
    if s.scenes.is_empty() {
        s.scenes.push(Scene::default_main());
        s.active_scene = 0;
    }
    if s.active_scene >= s.scenes.len() {
        s.active_scene = 0;
    }
    let w = ui.available_width();

    // Row 1: Scene switcher pills + Delete button.
    let (pill_line, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
    let mut x = pill_line.left();
    let del_w = if s.scenes.len() > 1 { kit::button_w(ui, "", "Delete scene", false) } else { 0.0 };
    let limit_x = if del_w > 0.0 { pill_line.right() - del_w - kit::GAP } else { pill_line.right() };
    let mut switch_to = None;
    for (idx, sc) in s.scenes.iter().enumerate() {
        let bw = kit::button_w(ui, "", &sc.name, false);
        if x + bw > limit_x && idx > 0 {
            break;
        }
        let br = Rect::from_min_size(pos2(x, pill_line.top()), vec2(bw, 30.0));
        if kit::button(ui, br, ("scene-pick", idx), "", &sc.name, idx == s.active_scene, kit::Kind::Plain).clicked() {
            switch_to = Some(idx);
        }
        x += bw + 6.0;
    }
    if let Some(idx) = switch_to {
        s.actions.push(Action::SwitchScene(idx));
    }
    if del_w > 0.0 {
        let dr = Rect::from_min_size(pos2(pill_line.right() - del_w, pill_line.top()), vec2(del_w, 30.0));
        if kit::button(ui, dr, "scene-del", "", "Delete scene", false, kit::Kind::Ghost).clicked() {
            s.scenes.remove(s.active_scene);
            s.active_scene = s.active_scene.min(s.scenes.len().saturating_sub(1));
            s.changed = true;
        }
    }

    // Row 2: Add new scene draft input.
    let (add_line, _) = ui.allocate_exact_size(vec2(w, 38.0), Sense::hover());
    let add_w = kit::button_w(ui, "", "Add scene", false);
    let field_r = Rect::from_min_max(pos2(add_line.left(), add_line.top() + 2.0), pos2(add_line.right() - add_w - kit::GAP, add_line.bottom() - 2.0));
    kit::card(ui, field_r, kit::SUNK);
    let inner = field_r.shrink2(vec2(12.0, 0.0));
    let mut ed = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    ed.visuals_mut().selection.bg_fill = kit::RAISED;
    ed.add(TextEdit::singleline(&mut s.scene_draft).hint_text("New scene name (e.g. BRB, Starting Soon, Just Chatting)").frame(Frame::NONE).desired_width(inner.width()).font(kit::f(13.5)).text_color(kit::TEXT));
    let add_r = Rect::from_min_max(pos2(field_r.right() + kit::GAP, add_line.top() + 2.0), pos2(add_line.right(), add_line.bottom() - 2.0));
    if kit::button(ui, add_r, "scene-add", "", "Add scene", false, kit::Kind::Plain).clicked() {
        let name = s.scene_draft.trim().to_owned();
        if !name.is_empty() {
            s.scenes.push(Scene { name, layers: vec![SceneLayer::main_capture()] });
            let idx = s.scenes.len() - 1;
            s.scene_draft.clear();
            s.changed = true;
            s.actions.push(Action::SwitchScene(idx));
        }
    }

    ui.add_space(6.0);
    let scene_idx = s.active_scene;
    let scene_name = s.scenes[scene_idx].name.clone();
    let (lh, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    ui.painter().text(lh.left_center(), Align2::LEFT_CENTER, format!("Layers in \"{scene_name}\" (bottom to top) · CLI/API: --cmd scene:{scene_name}"), kit::f(12.5), kit::DIM);

    // Ordered layers list.
    let mut move_op: Option<(usize, isize)> = None;
    let mut remove_idx: Option<usize> = None;
    let mut toggle_idx: Option<usize> = None;
    let count = s.scenes[scene_idx].layers.len();
    for (li, layer) in s.scenes[scene_idx].layers.iter().enumerate() {
        let (row_r, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
        let kind_label = match &layer.kind {
            LayerKind::MainCapture => "Capture".to_owned(),
            LayerKind::Color(_) => "Color".to_owned(),
            LayerKind::Image(p) => format!("Image: {}", p.file_name().unwrap_or_default().to_string_lossy()),
            LayerKind::Text(t) => format!("Text: {t}"),
            LayerKind::Web { url, refresh_secs } => format!("Web ({refresh_secs}s): {url}"),
        };
        let label = kit::elide(ui, &format!("{}. {} — {kind_label}", li + 1, layer.name), kit::f(13.0), (w - 220.0).max(80.0));
        ui.painter().text(row_r.left_center(), Align2::LEFT_CENTER, label, kit::f(13.0), if layer.visible { kit::TEXT } else { kit::DIM });

        let mut rx = row_r.right();
        let rw = kit::button_w(ui, "", "Remove", false);
        rx -= rw;
        if kit::button(ui, Rect::from_min_size(pos2(rx, row_r.top() + 2.0), vec2(rw, 28.0)), ("l-rm", scene_idx, li), "", "Remove", false, kit::Kind::Ghost).clicked() {
            remove_idx = Some(li);
        }
        rx -= 34.0;
        if kit::button(ui, Rect::from_min_size(pos2(rx, row_r.top() + 2.0), vec2(30.0, 28.0)), ("l-dn", scene_idx, li), "", "↓", false, kit::Kind::Ghost).clicked() && li + 1 < count {
            move_op = Some((li, 1));
        }
        rx -= 34.0;
        if kit::button(ui, Rect::from_min_size(pos2(rx, row_r.top() + 2.0), vec2(30.0, 28.0)), ("l-up", scene_idx, li), "", "↑", false, kit::Kind::Ghost).clicked() && li > 0 {
            move_op = Some((li, -1));
        }
        let vw = kit::button_w(ui, "", if layer.visible { "Shown" } else { "Hidden" }, false);
        rx -= vw + 4.0;
        if kit::button(ui, Rect::from_min_size(pos2(rx, row_r.top() + 2.0), vec2(vw, 28.0)), ("l-vis", scene_idx, li), "", if layer.visible { "Shown" } else { "Hidden" }, layer.visible, kit::Kind::Plain).clicked() {
            toggle_idx = Some(li);
        }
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

    // Add layer controls: inline value box (for Text / Web URL) + 5 quick add buttons.
    ui.add_space(4.0);
    let (draft_line, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
    kit::card(ui, draft_line, kit::SUNK);
    let d_inner = draft_line.shrink2(vec2(12.0, 0.0));
    let mut ded = ui.new_child(UiBuilder::new().max_rect(d_inner).layout(Layout::left_to_right(Align::Center)));
    ded.visuals_mut().selection.bg_fill = kit::RAISED;
    ded.add(TextEdit::singleline(&mut s.layer_draft).hint_text("Text banner or browser URL / local .html path for new layer").frame(Frame::NONE).desired_width(d_inner.width()).font(kit::f(13.0)).text_color(kit::TEXT));

    let (btn_line, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
    let mut bx = btn_line.left();
    for (idx, label) in ["+ Capture", "+ Color", "+ Text", "+ Image", "+ Web source"].into_iter().enumerate() {
        let bw = kit::button_w(ui, "", label, false);
        if bx + bw > btn_line.right() {
            break;
        }
        let br = Rect::from_min_size(pos2(bx, btn_line.top() + 3.0), vec2(bw, 28.0));
        if kit::button(ui, br, ("l-add", idx), "", label, false, kit::Kind::Plain).clicked() {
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

/// Save, load and delete named recording/capture profiles without disturbing library favorites or hotkeys.
fn profiles_panel(ui: &mut Ui, s: &mut State) {
    let w = ui.available_width();
    let active = s.active_profile.as_deref().unwrap_or("None");
    let (line, _) = ui.allocate_exact_size(vec2(w, 42.0), Sense::hover());
    ui.painter().text(line.left_center(), Align2::LEFT_CENTER, format!("Active: {active}"), kit::f(13.5), kit::DIM);
    let mut names = vec!["Pick a profile".to_owned()];
    names.extend(s.profiles.iter().cloned());
    let at = s.active_profile.as_deref().and_then(|cur| s.profiles.iter().position(|p| p == cur)).map_or(0, |i| i + 1);
    let del_w = kit::button_w(ui, "", "Delete", false);
    let drop_w = (w * 0.56 - del_w - kit::GAP).max(120.0);
    let del_r = Rect::from_min_max(pos2(line.right() - del_w, line.top() + 3.0), pos2(line.right(), line.bottom() - 3.0));
    let drop_r = Rect::from_min_max(pos2(del_r.left() - kit::GAP - drop_w, line.top() + 3.0), pos2(del_r.left() - kit::GAP, line.bottom() - 3.0));
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    if let Some(i) = kit::dropdown(ui, drop_r, "profile-pick", &refs, at) {
        if i > 0 {
            s.actions.push(Action::LoadProfile(s.profiles[i - 1].clone()));
        }
    }
    if kit::button(ui, del_r, "profile-del", "", "Delete", false, kit::Kind::Ghost).clicked() {
        if let Some(cur) = s.active_profile.clone() {
            s.actions.push(Action::DeleteProfile(cur));
        }
    }
    let (save_line, _) = ui.allocate_exact_size(vec2(w, 42.0), Sense::hover());
    let save_w = kit::button_w(ui, "", "Save profile", false);
    let field_r = Rect::from_min_max(pos2(save_line.left(), save_line.top() + 3.0), pos2(save_line.right() - save_w - kit::GAP, save_line.bottom() - 3.0));
    kit::card(ui, field_r, kit::SUNK);
    let inner = field_r.shrink2(vec2(12.0, 0.0));
    let mut ed = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    ed.visuals_mut().selection.bg_fill = kit::RAISED;
    ed.add(TextEdit::singleline(&mut s.profile_draft).hint_text("Profile name (e.g. Competitive 120fps)").frame(Frame::NONE).desired_width(inner.width()).font(kit::f(13.5)).text_color(kit::TEXT));
    let save_r = Rect::from_min_max(pos2(field_r.right() + kit::GAP, save_line.top() + 3.0), pos2(save_line.right(), save_line.bottom() - 3.0));
    if kit::button(ui, save_r, "profile-save", "", "Save profile", false, kit::Kind::Plain).clicked() {
        let name = s.profile_draft.trim().to_owned();
        if !name.is_empty() {
            s.actions.push(Action::SaveProfile(name));
            s.profile_draft.clear();
        }
    }
}

/// Device pickers for system audio output, primary microphone and an optional second input.
fn webcam_picker(ui: &mut Ui, s: &mut State) {
    let w = ui.available_width();
    let cameras = s.cameras.clone();
    let mut names = vec!["Off".to_owned()];
    names.extend(cameras.iter().map(|c| c.name.clone()));
    let at = s.pip_camera.as_deref().and_then(|wanted| cameras.iter().position(|c| c.link == wanted || c.name == wanted)).map_or(0, |i| i + 1);
    let names: Vec<String> = names.iter().map(|name| kit::elide(ui, name, kit::f(13.5), w * 0.56 - 46.0)).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let about = if cameras.is_empty() { "No camera or capture card detected. Connect a webcam to place it over your video or record it as a separate source" } else { "Draws this camera over the main video on the GPU (or add it as an extra source in Sources for a separate synced file)" };
    let title = ui.painter().layout("Camera".to_owned(), kit::f(14.5), kit::TEXT, w * 0.40);
    let desc = ui.painter().layout(about.to_owned(), kit::f(12.5), kit::DIM, w * 0.40);
    let h = (title.size().y + desc.size().y + 2.0).max(36.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, h + 14.0), Sense::hover());
    let title_h = title.size().y;
    ui.painter().galley(r.left_top(), title, kit::TEXT);
    ui.painter().galley(r.left_top() + vec2(0.0, title_h + 2.0), desc, kit::DIM);
    let pick = Rect::from_min_size(pos2(r.right() - w * 0.56, r.top()), vec2(w * 0.56, 36.0));
    if let Some(i) = kit::dropdown(ui, pick, "pip-camera", &refs, at) {
        s.pip_camera = (i > 0).then(|| {
            let cam = &cameras[i - 1];
            if cam.link.is_empty() { cam.name.clone() } else { cam.link.clone() }
        });
        s.changed = true;
    }
}

fn vst3_picker(ui: &mut Ui, s: &mut State) {
    let w = ui.available_width();
    let plugins = s.vst3_plugins.clone();
    let mut names = vec!["Off".to_owned()];
    names.extend(plugins.iter().map(|p| p.name.clone()));
    let at = s.vst3_plugin.as_ref().and_then(|wanted| plugins.iter().position(|p| &p.path == wanted)).map_or(0, |i| i + 1);
    let names: Vec<String> = names.iter().map(|name| kit::elide(ui, name, kit::f(13.5), w * 0.56 - 46.0)).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let about = if plugins.is_empty() {
        "No VST3 plugins found in Common Files\\VST3. Install 64-bit .vst3 plugins to run them on your microphone chain"
    } else {
        "Optional 64-bit VST3 audio effect run on your microphone after built-in treatment"
    };
    let title = ui.painter().layout("VST3 plugin".to_owned(), kit::f(14.5), kit::TEXT, w * 0.40);
    let desc = ui.painter().layout(about.to_owned(), kit::f(12.5), kit::DIM, w * 0.40);
    let h = (title.size().y + desc.size().y + 2.0).max(36.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, h + 14.0), Sense::hover());
    let title_h = title.size().y;
    ui.painter().galley(r.left_top(), title, kit::TEXT);
    ui.painter().galley(r.left_top() + vec2(0.0, title_h + 2.0), desc, kit::DIM);
    let pick = Rect::from_min_size(pos2(r.right() - w * 0.56, r.top()), vec2(w * 0.56, 36.0));
    if let Some(i) = kit::dropdown(ui, pick, "vst3-plugin", &refs, at) {
        s.vst3_plugin = (i > 0).then(|| plugins[i - 1].path.clone());
        s.changed = true;
    }
}

fn audio_devices(ui: &mut Ui, s: &mut State) {
    let pick_row = |ui: &mut Ui, salt: &'static str, title_s: &str, about: &str, default_label: &str, devices: &[kaleido_engine::SoundOutput], chosen: &mut Option<String>, changed: &mut bool| {
        let w = ui.available_width();
        let mut names = vec![default_label.to_owned()];
        names.extend(devices.iter().map(|d| d.name.clone()));
        let at = chosen.as_ref().and_then(|id| devices.iter().position(|d| &d.id == id)).map_or(0, |i| i + 1);
        let names: Vec<String> = names.iter().map(|name| kit::elide(ui, name, kit::f(13.5), w * 0.56 - 46.0)).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let title = ui.painter().layout(title_s.to_owned(), kit::f(14.5), kit::TEXT, w * 0.40);
        let desc = ui.painter().layout(about.to_owned(), kit::f(12.5), kit::DIM, w * 0.40);
        let h = (title.size().y + desc.size().y + 2.0).max(36.0);
        let (r, _) = ui.allocate_exact_size(vec2(w, h + 14.0), Sense::hover());
        let title_h = title.size().y;
        ui.painter().galley(r.left_top(), title, kit::TEXT);
        ui.painter().galley(r.left_top() + vec2(0.0, title_h + 2.0), desc, kit::DIM);
        let pick = Rect::from_min_size(pos2(r.right() - w * 0.56, r.top()), vec2(w * 0.56, 36.0));
        if let Some(i) = kit::dropdown(ui, pick, salt, &refs, at) {
            *chosen = (i > 0).then(|| devices[i - 1].id.clone());
            *changed = true;
        }
    };
    let outputs = s.outputs.clone();
    let inputs = s.inputs.clone();
    let def_out = outputs.iter().find(|d| d.default).map_or_else(|| "Windows default".to_owned(), |d| format!("Default: {}", d.name));
    let def_in = inputs.iter().find(|d| d.default).map_or_else(|| "Windows default".to_owned(), |d| format!("Default: {}", d.name));
    pick_row(ui, "audio-sys-dev", "System audio", "Follows Windows default changes automatically unless pinned", &def_out, &outputs, &mut s.system_device, &mut s.changed);
    pick_row(ui, "audio-mic-dev", "Microphone", "Primary voice input. Follows Windows default unless pinned", &def_in, &inputs, &mut s.mic_device, &mut s.changed);
    pick_row(ui, "audio-extra-in", "Second audio input", "Optional extra mic, line-in or capture card audio mixed with the microphone", "None", &inputs, &mut s.extra_input, &mut s.changed);
}

/// Per-application recording volume sliders for currently heard programs.
fn app_volumes(ui: &mut Ui, s: &mut State) {
    let apps: Vec<String> = s.snap.audio_apps.iter().filter(|(_, heard)| *heard != Heard::LeftOut).map(|(name, _)| name.clone()).collect();
    if apps.is_empty() {
        return;
    }
    Frame::new().fill(kit::INSET).stroke(Stroke::new(1.0, kit::LINE)).corner_radius(kit::R).inner_margin(12.0).show(ui, |ui| {
        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Per-program recording volume", kit::f(13.5), kit::DIM);
        ui.add_space(4.0);
        for app in apps {
            let key = app.to_lowercase();
            let current = s.app_gains.get(&key).copied().unwrap_or(1.0);
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
            let name = kit::elide(ui, &app, kit::f(13.0), (line.width() * 0.4).max(80.0));
            ui.painter().text(line.left_center(), Align2::LEFT_CENTER, name, kit::f(13.0), kit::TEXT);
            let bar = Rect::from_min_max(pos2(line.right() - 190.0, line.center().y - 8.0), pos2(line.right() - 52.0, line.center().y + 8.0));
            let resp = ui.interact(bar.expand(3.0), ui.scope_id().with(("app-vol", &key)), Sense::click_and_drag());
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
            p.rect_filled(bar, 4.0, kit::SUNK);
            let fill = Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * (next / 2.0).clamp(0.0, 1.0), bar.bottom()));
            p.rect_filled(fill, 4.0, if resp.hovered() || resp.dragged() { kit::LIT } else { kit::DIM });
            let mid = bar.left() + bar.width() * 0.5;
            p.vline(mid, bar.y_range(), Stroke::new(1.0, kit::BORDER_HOT));
            p.text(line.right_center(), Align2::RIGHT_CENTER, format!("{:.0} %", next * 100.0), kit::mono(12.0), if (next - 1.0).abs() > 0.03 { kit::TEXT } else { kit::DIM });
        }
    });
}

/// Where the sound for Discord is played: an output the user does not listen to.
fn sound_output(ui: &mut Ui, s: &mut State) {
    let w = ui.available_width();
    let quiet = kaleido_engine::quiet_output(&s.outputs).map(|output| output.id.clone());
    let mut names = vec![match quiet.as_ref().and_then(|id| s.outputs.iter().find(|output| &output.id == id)) {
        Some(output) => format!("Automatic: {}", output.name),
        None => "Automatic: none found".to_owned(),
    }];
    let listed: Vec<&kaleido_engine::SoundOutput> = s.outputs.iter().filter(|output| !output.default).collect();
    names.extend(listed.iter().map(|output| output.name.clone()));
    let at = s.stage_output.as_ref().and_then(|id| listed.iter().position(|output| &output.id == id)).map_or(0, |at| at + 1);
    let names: Vec<String> = names.iter().map(|name| kit::elide(ui, name, kit::f(13.5), w * 0.6 - 46.0)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let about = if quiet.is_none() && s.stage_output.is_none() { "No output here is plainly not for listening. Install VB-Audio Virtual Cable (free), or pick an output you have turned down" } else { "Not the one you listen to: you would hear the sound twice. Your default output is not offered" };
    let title = ui.painter().layout("Played on".to_owned(), kit::f(14.5), kit::TEXT, w * 0.38);
    let desc = ui.painter().layout(about.to_owned(), kit::f(12.5), kit::DIM, w * 0.38);
    let h = (title.size().y + desc.size().y + 2.0).max(36.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, h + 14.0), Sense::hover());
    let title_h = title.size().y;
    ui.painter().galley(r.left_top(), title, kit::TEXT);
    ui.painter().galley(r.left_top() + vec2(0.0, title_h + 2.0), desc, kit::DIM);
    let pick = Rect::from_min_size(pos2(r.right() - w * 0.6, r.top()), vec2(w * 0.6, 36.0));
    if let Some(i) = kit::dropdown(ui, pick, "sound-output", &names, at) {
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
        1 => vec![("2 · Games and others".into(), on(Heard::Track(1), "-")), ("4 · Voice chat".into(), on(Heard::Track(3), "-")), ("5 · Music".into(), on(Heard::Track(4), "-"))],
        // A program track's number in the file, counted from 1 as editors do, and who holds it.
        2 => (2..2 + PROGRAM_TRACKS).map(|track| (format!("Track {}", track + 1), on(Heard::Track(track), "Free"))).chain([("Mix only".to_owned(), on(Heard::Mix, "-"))]).collect(),
        _ => Vec::new(),
    };
    if leaving {
        rows.push(("Left out".into(), on(Heard::LeftOut, "-")));
    }
    Frame::new().fill(kit::INSET).stroke(Stroke::new(1.0, kit::LINE)).corner_radius(kit::R).inner_margin(12.0).show(ui, |ui| {
        let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Where the sound goes", kit::f(13.5), kit::DIM);
        ui.add_space(4.0);
        for (track, programs) in rows {
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            ui.painter().text(line.left_center(), Align2::LEFT_CENTER, track, kit::f(13.0), kit::DIM);
            let programs = kit::elide(ui, &programs, kit::f(13.0), line.width() - 150.0);
            ui.painter().text(line.right_center(), Align2::RIGHT_CENTER, programs, kit::f(13.0), kit::TEXT);
        }
    });
}

/// The sources recorded beside the main one: for each slot, what it records,
/// at what size and rate, and how it is doing.
fn extra_record(ui: &mut Ui, s: &mut State) {
    // The same words as the main source's own choices.
    let options = |key: &str| match items().find(|item| item.key == key).map(|item| &item.ctl) {
        Some(Ctl::Drop(options)) => *options,
        _ => &[],
    };
    let (sizes, rates) = (options("video.size"), options("video.rate"));
    Frame::new().fill(kit::INSET).stroke(Stroke::new(1.0, kit::LINE)).corner_radius(kit::R).inner_margin(12.0).show(ui, |ui| {
        let w = ui.available_width();
        let (head, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Also record", kit::f(13.5), kit::DIM);
        let about = "Up to four more displays, cameras or windows, each to a file of its own beside the main one's, with the same sound. Each keeps its own instant replay: a clip saves the same moments of all of them. Each needs an encoder of its own, which a graphics card may not have to spare";
        let about = ui.painter().layout(about.to_owned(), kit::f(12.5), kit::DIM, w);
        let (text, _) = ui.allocate_exact_size(about.size() + vec2(0.0, 8.0), Sense::hover());
        ui.painter().galley(text.min, about, kit::DIM);
        for slot in 0..EXTRAS {
            let choices = s.extra_choices(slot);
            let mut names: Vec<String> = vec!["Nothing".to_owned()];
            names.extend(choices.iter().map(|source| match source.target {
                kaleido_engine::Target::Window(_) => format!("Window · {}", source.name),
                kaleido_engine::Target::Camera(_) => format!("Camera · {}", source.name),
                _ => source.name.clone(),
            }));
            // A window that has closed is still the choice, as for the main source.
            let picked = s.extras[slot].map(|also| also.target);
            let at = match picked {
                None => 0,
                Some(target) => match choices.iter().position(|source| source.target == target) {
                    Some(at) => at + 1,
                    None => {
                        // Or one that has since become the main source, which waits in its slot.
                        let display = s.sources.iter().find(|source| source.target == target && !matches!(target, kaleido_engine::Target::Window(_)));
                        names.push(match (display, s.extra_state(slot)) {
                            (Some(display), _) => format!("{} · the main source now", display.name),
                            (None, Some(state)) if !state.name.is_empty() => format!("Window · {}", state.name),
                            _ => "Window · not there".to_owned(),
                        });
                        names.len() - 1
                    }
                },
            };
            let names: Vec<String> = names.iter().map(|name| kit::elide(ui, name, kit::f(13.5), w * 0.62 - 46.0)).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let (line, _) = ui.allocate_exact_size(vec2(w, 44.0), Sense::hover());
            ui.painter().text(line.left_center(), Align2::LEFT_CENTER, format!("Source {}", slot + 2), kit::f(14.5), kit::TEXT);
            let pick = Rect::from_min_max(pos2(line.right() - w * 0.62, line.top() + 4.0), pos2(line.right(), line.bottom() - 4.0));
            if let Some(choice) = kit::dropdown(ui, pick, ("also", slot), &names, at) {
                match choice {
                    0 => s.set_extra(slot, None),
                    choice if choice <= choices.len() => s.set_extra(slot, Some(choices[choice - 1].target)),
                    _ => {}
                }
            }
            let Some(also) = s.extras[slot] else { continue };
            // Its size and rate, from what it can do.
            let (offered_sizes, offered_rates) = s.extra_offered(slot);
            let (line, _) = ui.allocate_exact_size(vec2(w, 44.0), Sense::hover());
            let half = (w * 0.62 - kit::GAP) / 2.0;
            let rate_at = Rect::from_min_max(pos2(line.right() - half, line.top() + 4.0), pos2(line.right(), line.bottom() - 4.0));
            let size_at = rate_at.translate(vec2(-half - kit::GAP, 0.0));
            let shown = |offered: &[usize], labels: &[&'static str]| offered.iter().map(|&i| labels[i]).collect::<Vec<&str>>();
            let nearest = |offered: &[usize], value: usize| offered.iter().position(|&i| i == value).or_else(|| offered.iter().rposition(|&i| i < value)).unwrap_or(0);
            if let Some(i) = kit::dropdown(ui, size_at, ("also-size", slot), &shown(&offered_sizes, sizes), nearest(&offered_sizes, also.size)) {
                s.extras[slot] = Some(Extra { size: offered_sizes[i], ..also });
                s.changed = true;
            }
            if let Some(i) = kit::dropdown(ui, rate_at, ("also-rate", slot), &shown(&offered_rates, rates), nearest(&offered_rates, also.rate)) {
                s.extras[slot] = Some(Extra { rate: offered_rates[i], ..also });
                s.changed = true;
            }
            // How it is doing, quietly: its rate and encoder, or why it is not recorded.
            let (words, colour) = match s.extra_state(slot) {
                Some(state) if state.problem.is_some() => (state.problem.clone().unwrap_or_default(), kit::ACCENT),
                Some(state) if !state.encoder.is_empty() => (format!("{:.0} fps · {}{}", state.encoded_fps, crate::studio::encoder(&state.encoder), state.replay.map_or(String::new(), |(kept, _)| format!(" · replay {}", kit::mmss(kept.as_secs() as u32)))), kit::DIM),
                Some(state) if !state.name.is_empty() => ("Captured; encoded while replay or a recording runs".to_owned(), kit::DIM),
                Some(_) => ("Starting".to_owned(), kit::FAINT),
                None => ("Not recorded again: the main source captures it".to_owned(), kit::FAINT),
            };
            let words = ui.painter().layout(words, kit::f(12.5), colour, w);
            let (line, _) = ui.allocate_exact_size(words.size() + vec2(0.0, 6.0), Sense::hover());
            ui.painter().galley(line.min, words, colour);
        }
    });
}

fn row(ui: &mut Ui, it: &Item, s: &mut State) {
    // Only the choices this PC can do are shown. `offered` leads from what is
    // shown back to the setting's own numbering.
    let options: &[&str] = match it.ctl {
        Ctl::Seg(options) | Ctl::Drop(options) | Ctl::Steps(options) => options,
        _ => &[],
    };
    let offered = s.offered(it.key).unwrap_or_else(|| (0..options.len()).collect());
    let shown: Vec<&str> = offered.iter().map(|&i| options[i]).collect();
    let v = s.chosen(it.key);
    let at = offered.iter().position(|&i| i == v).unwrap_or(0);
    let avail = ui.available_width();
    let waiting = s.binding == Some(it.key);
    let keys = if waiting { if matches!(it.ctl, Ctl::Letter(_)) { "Press the new key" } else { "Press the new keys" }.to_owned() } else { s.keys.get(it.key).cloned().unwrap_or_default() };
    let (cw, ch) = match it.ctl {
        Ctl::Toggle => (42.0, 24.0),
        Ctl::Seg(_) => (kit::seg_w(ui, &shown), 34.0),
        Ctl::Drop(_) => ((avail * 0.46).min(190.0), 36.0),
        Ctl::Steps(_) => ((avail * 0.5).min(300.0), 30.0),
        Ctl::Key(_) | Ctl::Letter(_) => (kit::chip_w(ui, &keys), 26.0),
        Ctl::Words(_) | Ctl::Text(_) | Ctl::Secret(_) | Ctl::Folder | Ctl::File(_) => (avail, 36.0),
    };
    // A control too wide to share the line goes under its title, as in the reference.
    let stacked = cw > avail * 0.5;
    let text_w = if stacked { avail } else { avail - cw - 18.0 };
    let title = ui.painter().layout(it.title.to_owned(), kit::f(14.5), kit::TEXT, text_w);
    let desc = ui.painter().layout(it.desc.to_owned(), kit::f(12.5), kit::DIM, text_w);
    let text_h = title.size().y + if it.desc.is_empty() { 0.0 } else { desc.size().y + 2.0 };
    let h = if stacked { text_h + 8.0 + ch } else { text_h.max(ch) };
    let (r, _) = ui.allocate_exact_size(vec2(avail, h + 14.0), Sense::hover());

    let text_y = if stacked { r.top() } else { r.top() + (h - text_h) / 2.0 };
    let title_h = title.size().y;
    ui.painter().galley(pos2(r.left(), text_y), title, kit::TEXT);
    if !it.desc.is_empty() {
        ui.painter().galley(pos2(r.left(), text_y + title_h + 2.0), desc, kit::DIM);
    }
    let c = if stacked {
        Rect::from_min_size(pos2(r.left(), r.top() + text_h + 8.0), vec2(cw, ch))
    } else {
        Rect::from_center_size(pos2(r.right() - cw / 2.0, r.top() + h / 2.0), vec2(cw, ch))
    };
    let picked = match it.ctl {
        Ctl::Toggle => kit::toggle(ui, c, it.key, v == 1).then_some(1 - v),
        Ctl::Seg(_) => kit::segmented(ui, c, it.key, &shown, at).map(|i| offered[i]),
        Ctl::Drop(_) => kit::dropdown(ui, c, it.key, &shown, at).map(|i| offered[i]),
        Ctl::Steps(_) => kit::steps(ui, c, it.key, &shown, at).map(|i| offered[i]),
        Ctl::Key(_) => {
            let resp = ui.interact(c, ui.scope_id().with(it.key), Sense::click());
            kit::chip(ui, c, &keys, if waiting { kit::INK } else { kit::TEXT }, if waiting { kit::LIT } else if resp.hovered() { kit::LIFTED } else { kit::RAISED });
            if resp.on_hover_text("Click, then press the new keys. Esc keeps the old ones").clicked() {
                s.binding = (!waiting).then_some(it.key);
            }
            // The next key pressed, with whatever is held, becomes the hotkey.
            let pressed = ui.input(|input| input.events.iter().find_map(|event| if let Event::Key { key, pressed: true, modifiers, .. } = event { Some((*key, *modifiers)) } else { None }));
            match pressed.filter(|_| waiting) {
                Some((Key::Escape, _)) => s.binding = None,
                Some((key, modifiers)) => match crate::hotkey::text(modifiers, key) {
                    Some(text) if s.keys.iter().any(|(other, taken)| *other != it.key && *taken == text) => s.say(format!("{text} already does something else"), true),
                    Some(text) => {
                        s.keys.insert(it.key, text);
                        s.binding = None;
                        s.changed = true;
                    }
                    None => s.say("That key needs Ctrl, Alt or Shift held with it", true),
                },
                None => {}
            }
            None
        }
        Ctl::Letter(_) => {
            let resp = ui.interact(c, ui.scope_id().with(it.key), Sense::click());
            kit::chip(ui, c, &keys, if waiting { kit::INK } else { kit::TEXT }, if waiting { kit::LIT } else if resp.hovered() { kit::LIFTED } else { kit::RAISED });
            if resp.on_hover_text("Click, then press the new key. Esc keeps the old one").clicked() {
                s.binding = (!waiting).then_some(it.key);
            }
            // The next key pressed on its own; whatever is held with it does not count.
            let pressed = ui.input(|input| input.events.iter().find_map(|event| if let Event::Key { key, pressed: true, .. } = event { Some(*key) } else { None }));
            let other = if it.key == "key.switch.left" { "key.switch.right" } else { "key.switch.left" };
            match pressed.filter(|_| waiting) {
                Some(Key::Escape) => s.binding = None,
                Some(key) if crate::hotkey::single(key.name()).is_none() => s.say("That needs a letter, a digit or a function key", true),
                Some(key) if s.keys.get(other).is_some_and(|taken| taken == key.name()) => s.say(format!("{} already moves the other way", key.name()), true),
                Some(key) => {
                    s.keys.insert(it.key, key.name().to_owned());
                    s.binding = None;
                    s.changed = true;
                }
                None => {}
            }
            None
        }
        Ctl::Words(_) | Ctl::Text(_) | Ctl::Secret(_) => {
            // What an empty field says; it also names the field for screen readers.
            let hint = match it.ctl {
                Ctl::Text(hint) | Ctl::Secret(hint) => hint.to_owned(),
                _ => format!("{}: names with commas between", it.title),
            };
            kit::card(ui, c, kit::SUNK);
            let field = c.shrink2(vec2(12.0, 0.0));
            let mut line = ui.new_child(UiBuilder::new().max_rect(field).layout(Layout::left_to_right(Align::Center)));
            line.visuals_mut().selection.bg_fill = kit::RAISED;
            let typed = line.add(TextEdit::singleline(s.words.entry(it.key).or_default()).password(matches!(it.ctl, Ctl::Secret(_))).hint_text(hint).frame(Frame::NONE).desired_width(field.width()).font(kit::f(13.5)).text_color(kit::TEXT));
            // Taken over when the user leaves the field, not at every letter: a
            // change of tracks starts capture again.
            if typed.lost_focus() {
                s.changed = true;
            }
            None
        }
        Ctl::File(media) => {
            let (empty, now) = match media {
                Media::Picture => ("Pick a picture or GIF", "Show now"),
                Media::Sound => ("Pick a sound", "Play now"),
            };
            let try_w = kit::button_w(ui, "", now, false);
            let file = s.words.get(it.key).map(|path| path.trim().to_owned()).unwrap_or_default();
            let name = if file.is_empty() { empty.to_owned() } else { kit::elide_front(ui, &file, kit::f(13.5), c.width() - try_w - 40.0) };
            let pick = Rect::from_min_max(c.min, pos2(c.right() - try_w - kit::GAP, c.bottom()));
            if kit::well_button(ui, pick, it.key, &name).clicked() {
                s.actions.push(Action::PickFile(it.key, media));
            }
            let show = Rect::from_min_max(pos2(pick.right() + kit::GAP, c.top()), c.max);
            if kit::button(ui, show, (it.key, "show"), "", now, false, kit::Kind::Plain).clicked() {
                s.actions.push(if media == Media::Sound { Action::TrySound(it.key) } else { Action::TryAlert(it.key) });
            }
            None
        }
        Ctl::Folder => {
            let open_w = kit::button_w(ui, "", "Open", false);
            let path = kit::elide_front(ui, &s.folder.display().to_string(), kit::f(13.5), c.width() - open_w - 40.0);
            let pick = Rect::from_min_max(c.min, pos2(c.right() - open_w - kit::GAP, c.bottom()));
            if kit::well_button(ui, pick, "pick-folder", &path).clicked() {
                s.actions.push(Action::PickFolder);
            }
            let open = Rect::from_min_max(pos2(pick.right() + kit::GAP, c.top()), c.max);
            if kit::button(ui, open, "open-folder", "", "Open", false, kit::Kind::Plain).clicked() {
                s.actions.push(Action::Open(s.folder.clone()));
            }
            None
        }
    };
    if let Some(n) = picked {
        s.set(it.key, n);
    }
}

/// The Settings page, until it is built to variant F: the list of pages on the
/// left, the page picked on the right.
pub fn show(ui: &mut Ui, body: crate::layout::Body, s: &mut State) {
    use crate::wall as w;
    let r = body.whole();
    let p = ui.painter().clone();
    let shown = shown_pages();
    if !shown.contains(&s.tab) {
        s.tab = shown[0];
    }
    let list = Rect::from_min_size(r.min, vec2(220.0, r.height()));
    w::rrect(&p, list, w::R_TILE, w::TILE);
    w::edge(&p, list, w::R_TILE, w::EDGE, 1.0);
    w::caps(&p, list.left_top() + vec2(18.0, 22.0), Align2::LEFT_CENTER, "Settings", 11.0, w::FNT);
    for (i, &page) in shown.iter().enumerate() {
        let row = Rect::from_min_size(list.min + vec2(8.0, 42.0 + i as f32 * 40.0), vec2(list.width() - 16.0, 36.0));
        let resp = w::hit(ui, row, ("page", page));
        let picked = page == s.tab;
        if picked || resp.hovered() {
            w::rrect(&p, row, w::R_TILE - 8.0, if picked { w::CHIP } else { w::al(w::CHIP, 0.6) });
        }
        w::text(&p, row.left_center() + vec2(16.0, 0.0), Align2::LEFT_CENTER, PAGES[page].0, w::sb(14.0), if picked { w::TXT } else { w::DIM });
        if resp.clicked() {
            s.tab = page;
        }
    }

    let panel = Rect::from_min_max(pos2(list.right() + w::GAP, r.top()), r.max);
    w::rrect(&p, panel, w::R_TILE, w::TILE);
    w::edge(&p, panel, w::R_TILE, w::EDGE, 1.0);
    let tab = s.tab;
    w::caps(&p, panel.left_top() + vec2(24.0, 24.0), Align2::LEFT_CENTER, PAGES[tab].0, 11.5, w::TXT);
    let reset_at = Rect::from_min_size(pos2(panel.right() - 24.0 - 130.0, panel.top() + 11.0), vec2(130.0, 26.0));
    let resp = w::hit(ui, reset_at, "reset");
    w::rrect(&p, reset_at, 13.0, if resp.hovered() { w::CAP } else { w::CHIP });
    w::text(&p, reset_at.center(), Align2::CENTER_CENTER, "Reset this page", w::sb(12.0), w::TXT);
    if resp.clicked() {
        reset(s, tab);
    }
    let width = (panel.width() - 48.0).min(760.0);
    let area = Rect::from_min_size(pos2(panel.left() + 24.0, panel.top() + 50.0), vec2(width + 14.0, panel.height() - 60.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt(("every", tab)));
    let faded = ScrollArea::vertical().id_salt(("every-scroll", tab)).auto_shrink(false).show(&mut child, |ui| {
        ui.set_width(width);
        page(ui, tab, s);
    });
    kit::fade_scroll(child.painter(), &faded, w::TILE);
}
