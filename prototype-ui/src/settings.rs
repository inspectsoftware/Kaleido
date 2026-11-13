//! The settings pages as data, and the one renderer that lays them out.
use crate::{fake::Fake, kit};
use eframe::egui::*;

pub enum Ctl {
    Toggle,
    Seg(&'static [&'static str]),
    Drop(&'static [&'static str]),
    /// A hotkey, shown as a key cap.
    Key(&'static str),
}

pub struct Item {
    pub key: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub ctl: Ctl,
    pub default: usize,
}

const fn item(key: &'static str, title: &'static str, desc: &'static str, ctl: Ctl, default: usize) -> Item {
    Item { key, title, desc, ctl, default }
}

/// A named group is drawn as an inner card; the "" group sits directly on the page.
type Group = (&'static str, &'static [Item]);

pub const PAGES: &[(&str, &[Group])] = &[
    ("Video", &[
        ("", &[
            item("video.encoder", "Encoder", "Hardware encoders leave the game its frame rate · x264 is the fallback", Ctl::Drop(&["NVENC HEVC", "NVENC H.264", "NVENC AV1", "x264 (CPU)"]), 0),
            item("video.res", "Output resolution", "Scaled on the GPU before encoding", Ctl::Drop(&["Source", "1920×1080", "1280×720"]), 1),
            item("video.fps", "Frame rate", "", Ctl::Seg(&["30", "60", "120"]), 1),
            item("video.rc", "Rate control", "CQP holds quality steady · best for files kept on disk", Ctl::Seg(&["CQP", "VBR", "CBR"]), 0),
            item("video.quality", "Quality", "", Ctl::Seg(&["Low", "Medium", "High", "Lossless"]), 2),
        ]),
        ("Capture · source handling", &[
            item("video.method", "Capture method", "Automatic uses Desktop Duplication for displays and Windows Graphics Capture for windows", Ctl::Drop(&["Automatic", "Desktop Duplication", "Graphics Capture"]), 0),
            item("video.cursor", "Capture cursor", "", Ctl::Toggle, 1),
            item("video.hdr", "Tone-map HDR to SDR", "Records HDR games to files that play anywhere", Ctl::Toggle, 0),
        ]),
    ]),
    ("Replay", &[
        ("", &[
            item("replay.on", "Instant replay", "Keeps the last minutes in memory · nothing is written until you clip", Ctl::Toggle, 1),
            item("replay.length", "Replay length", "", Ctl::Seg(&["30 s", "1 min", "2 min", "5 min"]), 2),
        ]),
        ("Buffer · memory", &[
            item("replay.store", "Buffer storage", "RAM is fastest · Disk keeps long buffers out of memory", Ctl::Drop(&["RAM", "Disk (temp file)"]), 0),
            item("replay.desktop", "Pause on the desktop", "Buffers only while a game or fullscreen app has focus", Ctl::Toggle, 0),
            item("replay.sound", "Play a sound on save", "", Ctl::Toggle, 1),
            item("replay.after", "After saving a clip", "", Ctl::Seg(&["Nothing", "Open trimmer", "Copy path"]), 0),
        ]),
    ]),
    ("Audio", &[
        ("", &[
            item("audio.system", "System audio", "Everything you hear · track 1", Ctl::Toggle, 1),
            item("audio.mic", "Microphone", "Default input · track 2", Ctl::Toggle, 1),
            item("audio.apps", "Which apps", "Leave voice chat out of clips without muting it for you", Ctl::Drop(&["All apps", "Game only", "All except voice chat"]), 0),
        ]),
        ("Encoding", &[
            item("audio.split", "Separate tracks", "Mic and game stay apart so you can rebalance them later", Ctl::Toggle, 1),
            item("audio.codec", "Codec", "", Ctl::Seg(&["AAC", "Opus"]), 0),
            item("audio.rate", "Bitrate (kb/s)", "", Ctl::Seg(&["128", "192", "320"]), 1),
        ]),
    ]),
    ("Hotkeys", &[
        ("", &[
            item("key.clip", "Save clip", "Writes the replay buffer to a file", Ctl::Key("Alt + F10"), 0),
            item("key.record", "Start or stop recording", "", Ctl::Key("Alt + F9"), 0),
            item("key.shot", "Screenshot", "", Ctl::Key("Alt + F1"), 0),
            item("key.replay", "Turn instant replay on or off", "", Ctl::Key("Alt + Shift + F10"), 0),
            item("key.mic", "Mute microphone", "", Ctl::Key("Alt + M"), 0),
            item("key.overlay", "Show Glassview", "", Ctl::Key("Alt + Z"), 0),
        ]),
    ]),
    ("Output", &[
        ("", &[
            item("out.folder", "Save to", "", Ctl::Drop(&["D:\\Videos\\Glassview", "Choose folder…"]), 0),
            item("out.container", "Container", "MP4 is written in fragments, so a crash cannot corrupt a recording", Ctl::Seg(&["MP4", "MKV"]), 0),
            item("out.sort", "One folder per game", "", Ctl::Toggle, 1),
        ]),
        ("Disk · clean-up", &[
            item("out.limit", "Disk space limit", "The oldest clips are deleted first", Ctl::Drop(&["Off", "50 GB", "100 GB"]), 0),
            item("out.keep", "Never delete starred clips", "", Ctl::Toggle, 1),
        ]),
    ]),
];

pub fn items() -> impl Iterator<Item = &'static Item> {
    PAGES.iter().flat_map(|p| p.1).flat_map(|g| g.1)
}

/// The text of the option a Seg or Drop setting is on.
pub fn label(s: &Fake, key: &str) -> &'static str {
    match items().find(|i| i.key == key).map(|i| &i.ctl) {
        Some(Ctl::Seg(o) | Ctl::Drop(o)) => o[s.get(key)],
        _ => "",
    }
}

pub fn reset(s: &mut Fake, page: usize) {
    for it in PAGES[page].1.iter().flat_map(|g| g.1) {
        s.set(it.key, it.default);
    }
}

/// One line that says what the current settings add up to.
pub fn summary(s: &Fake) -> String {
    let replay = if s.replay_on() { format!("Replay armed · last {}", kit::mmss(s.buffer_secs())) } else { "Replay off".to_owned() };
    let tracks = s.get("audio.system") + s.get("audio.mic");
    format!("{replay} / {} · {} · {} fps · {} / {tracks} audio tracks · {}", label(s, "video.encoder"), label(s, "video.res"), label(s, "video.fps"), label(s, "video.rc"), label(s, "out.container"))
}

pub fn page(ui: &mut Ui, page: usize, s: &mut Fake) {
    for (group, items) in PAGES[page].1 {
        if group.is_empty() {
            items.iter().for_each(|it| row(ui, it, s));
            continue;
        }
        Frame::new().fill(kit::INSET).stroke(Stroke::new(1.0, kit::LINE)).corner_radius(kit::R).inner_margin(12.0).show(ui, |ui| {
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
            ui.painter().text(head.left_center(), Align2::LEFT_CENTER, group, kit::f(13.5), kit::DIM);
            ui.painter().text(head.right_center(), Align2::RIGHT_CENTER, format!("{} items", items.len()), kit::f(12.0), kit::FAINT);
            ui.add_space(6.0);
            items.iter().for_each(|it| row(ui, it, s));
        });
        ui.add_space(10.0);
    }
}

fn row(ui: &mut Ui, it: &Item, s: &mut Fake) {
    let v = s.get(it.key);
    let avail = ui.available_width();
    let (cw, ch) = match it.ctl {
        Ctl::Toggle => (42.0, 24.0),
        Ctl::Seg(o) => (kit::seg_w(ui, o), 34.0),
        Ctl::Drop(_) => ((avail * 0.46).min(190.0), 36.0),
        Ctl::Key(k) => (kit::chip_w(ui, k), 26.0),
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
        Ctl::Seg(o) => kit::segmented(ui, c, it.key, o, v),
        Ctl::Drop(o) => kit::dropdown(ui, c, it.key, o, v),
        Ctl::Key(k) => {
            kit::chip(ui, c, k, kit::TEXT, kit::RAISED);
            None
        }
    };
    if let Some(n) = picked {
        s.set(it.key, n);
    }
}
