//! The Live page: the scenes to put on air, the alerts and what goes on while
//! live down the left; the program and where each track's sound goes in the centre; the
//! stream, its destinations and its health down the right.
use crate::{
    kit::*,
    layout::Body,
    state::{Action, State},
    wall::{self, Feed, setting_menu, to_settings},
};
use eframe::egui::*;
use kaleido_engine::Heard;

/// Draws the page inside `body`'s three columns.
pub fn show(ui: &mut Ui, body: Body, s: &mut State) {
    left(ui, body.left, s);
    centre(ui, body.centre, s);
    right(ui, body.right, s);
}

fn hit(ui: &Ui, r: Rect, salt: impl std::hash::Hash + std::fmt::Debug) -> Response {
    wall::hit(ui, r, ("live", salt))
}

fn on(s: &State, key: &str) -> bool {
    s.get(key) == 1
}

fn flip(s: &mut State, key: &'static str) {
    s.set(key, 1 - s.get(key).min(1));
}

fn words(s: &State, key: &str) -> String {
    let item = crate::settings::items().find(|item| item.key == key);
    match item.map(|item| &item.ctl) {
        Some(crate::settings::Ctl::Seg(o) | crate::settings::Ctl::Drop(o) | crate::settings::Ctl::Steps(o)) => o[s.chosen(key).min(o.len() - 1)].to_owned(),
        _ => s.keys.get(key).or_else(|| s.words.get(key)).cloned().unwrap_or_default(),
    }
}

/// 6000 as "6,000".
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A line of a tray: quiet words on the left, `value` on the right. With a `tip`, it lights when hovered, for a click.
fn kv(ui: &Ui, r: Rect, salt: &str, label: &str, value: &str, tip: Option<&str>) -> Response {
    let resp = hit(ui, r, salt);
    let p = ui.painter();
    if tip.is_some() && resp.hovered() {
        p.rect_filled(r.expand2(vec2(4.0, 0.0)), CORNER, RAISED);
    }
    p.text(pos2(r.left(), r.center().y - 1.0), Align2::LEFT_CENTER, label, f(BODY), FAINT);
    p.text(pos2(r.right(), r.center().y - 1.0), Align2::RIGHT_CENTER, value, f(BODY), TEXT);
    match tip {
        Some(tip) => resp.on_hover_text(tip),
        None => resp,
    }
}

/// An alert set up: its setting, its file, and its key.
struct Alert {
    key: &'static str,
    hotkey: &'static str,
    file: String,
    sound: bool,
}

fn alerts(s: &State) -> Vec<Alert> {
    let pictures = crate::state::ALERTS.iter().zip(["key.alert1", "key.alert2", "key.alert3", "key.alert4"]).map(|(key, hotkey)| (*key, hotkey, false));
    let sounds = crate::state::SOUNDS.iter().zip(["key.sound1", "key.sound2", "key.sound3", "key.sound4"]).map(|(key, hotkey)| (*key, hotkey, true));
    pictures
        .chain(sounds)
        .filter_map(|(key, hotkey, sound)| {
            let file = s.words.get(key)?.trim();
            (!file.is_empty()).then(|| Alert { key, hotkey, file: file.rsplit(['\\', '/']).next().unwrap_or(file).to_owned(), sound })
        })
        .collect()
}

const PAD_X: f32 = 14.0;

fn left(ui: &mut Ui, r: Rect, s: &mut State) {
    let scenes = Rect::from_min_size(r.min, vec2(r.width(), wall::scenes_height(s)));
    wall::scenes_tray(ui, scenes, s, true);
    let while_h = 50.0 + 25.0 * 8.0;
    let room = r.bottom() - scenes.bottom() - 2.0 * crate::layout::GAP - while_h;
    let set = alerts(s);
    let rows = set.len().max(1).min(((room - 76.0) / 46.0).floor().max(1.0) as usize);
    let alerts_r = Rect::from_min_size(pos2(r.left(), scenes.bottom() + crate::layout::GAP), vec2(r.width(), 76.0 + 46.0 * rows as f32));
    alerts_tray(ui, alerts_r, &set, rows, s);
    while_live(ui, Rect::from_min_max(pos2(r.left(), alerts_r.bottom() + crate::layout::GAP), r.max), s);
}

/// The alerts set up, each a click away from showing (or playing) in the video now.
fn alerts_tray(ui: &Ui, r: Rect, set: &[Alert], rows: usize, s: &mut State) {
    let p = ui.painter().clone();
    let note = format!("{} set", set.len());
    let (inner, _) = Head { title: "Alerts", note: &note, ..Head::default() }.draw(&p, r);
    for (i, alert) in set.iter().take(rows).enumerate() {
        let at = Rect::from_min_size(pos2(inner.left(), inner.top() + 46.0 * i as f32), vec2(inner.width(), 46.0));
        let resp = hit(ui, at, ("alert", alert.key));
        if resp.hovered() {
            p.rect_filled(at, CORNER, RAISED);
        }
        let ext = alert.file.rsplit('.').next().unwrap_or_default().to_lowercase();
        let video = matches!(ext.as_str(), "mp4" | "mov" | "webm");
        let (glyph, kind) = match (alert.sound, video) {
            (true, _) => (wall::ico::VOLUME, "Sound"),
            (_, true) => (wall::ico::VIDEO, "Video"),
            _ => (wall::ico::PHOTO, "Picture"),
        };
        p.text(pos2(at.left() + 15.0, at.center().y), Align2::CENTER_CENTER, glyph, icon(14.0), FAINT);
        let hotkey = s.keys.get(alert.hotkey).cloned().unwrap_or_default();
        let caps_w = keycaps_w(ui, &hotkey);
        keycaps(&p, pos2(at.right() - 8.0 - caps_w, at.center().y), &hotkey, false);
        let room = at.width() - 40.0 - caps_w - 16.0;
        let name = alert.file.rsplit_once('.').map_or(alert.file.as_str(), |(stem, _)| stem);
        p.text(pos2(at.left() + 32.0, at.center().y - 9.0), Align2::LEFT_CENTER, elide(ui, name, f(BODY), room), f(BODY), TEXT);
        let chroma = if !alert.sound && on(s, "alert.chroma") { ", chroma key" } else { "" };
        p.text(pos2(at.left() + 32.0, at.center().y + 9.0), Align2::LEFT_CENTER, elide(ui, &format!("{kind}, {}{chroma}", alert.file), f(SMALL), room), f(SMALL), FAINT);
        if resp.on_hover_text(if alert.sound { "Play it into the video now" } else { "Show it in the video now" }).clicked() {
            s.actions.push(if alert.sound { Action::TrySound(alert.key) } else { Action::TryAlert(alert.key) });
        }
    }
    if set.is_empty() {
        let at = Rect::from_min_size(inner.min, vec2(inner.width(), 46.0));
        let resp = hit(ui, at, "alert-add");
        if resp.hovered() {
            p.rect_filled(at, CORNER, RAISED);
        }
        p.text(pos2(at.left() + 15.0, at.center().y), Align2::CENTER_CENTER, wall::ico::ADD, icon(14.0), FAINT);
        p.text(pos2(at.left() + 32.0, at.center().y - 1.0), Align2::LEFT_CENTER, "Add a picture, a video or a sound", f(BODY), FAINT);
        if resp.clicked() {
            to_settings(s, "Alerts");
        }
    }
    let y = r.bottom() - 8.0 - 13.0;
    p.text(pos2(inner.left() + 8.0, y), Align2::LEFT_CENTER, "Seen and heard only in the video, never by you", f(SMALL), FAINT);
}

/// What goes on while live: what is recorded and kept beside the stream, the
/// stream's own picture, and the keys that matter on air.
fn while_live(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let (inner, _) = Head { title: "While live", ..Head::default() }.draw(&p, r);
    let b = inner.shrink2(vec2(8.0, 0.0));
    let line = |i: usize| Rect::from_min_size(pos2(b.left(), b.top() + 25.0 * i as f32), vec2(b.width(), 25.0));

    let rec = line(0);
    let resp = kv(ui, rec, "rec", "Recording the stream", "", Some(if s.snap.recording.is_some() { "Stop recording" } else { "Start recording" }));
    match s.snap.recording {
        Some(time) => {
            let n = num(&p, pos2(rec.right(), rec.center().y), Align2::RIGHT_CENTER, &mmss(time.as_secs() as u32), BODY, TEXT);
            dot(&p, pos2(n.left() - 8.0, rec.center().y), RED);
        }
        None => drop(p.text(pos2(rec.right(), rec.center().y - 1.0), Align2::RIGHT_CENTER, "Off", f(BODY), TEXT)),
    }
    if resp.clicked() {
        s.actions.push(Action::Record);
    }

    let replay = match s.snap.replay {
        Some(_) => format!("Keeping {}", mmss(s.replay_length().as_secs() as u32)),
        None => "Off".to_owned(),
    };
    if kv(ui, line(1), "replay", "Instant replay", &replay, Some("Turn instant replay on or off")).clicked() {
        flip(s, "replay.on");
    }
    let picture = words(s, "stream.size");
    let resp = kv(ui, line(2), "size", "Stream picture", &picture, Some("The stream's own size, apart from the recording's"));
    setting_menu(ui, &resp, line(2), "Stream picture", "stream.size", s);
    let rate = words(s, "stream.rate");
    let resp = kv(ui, line(3), "rate", "Frame rate", &rate, Some("The stream's frame rate"));
    setting_menu(ui, &resp, line(3), "Frame rate", "stream.rate", s);
    let bitrate = words(s, "stream.bitrate");
    let resp = kv(ui, line(4), "bitrate", "Bit rate", &bitrate, Some("A constant bit rate, sent to each destination"));
    setting_menu(ui, &resp, line(4), "Bit rate", "stream.bitrate", s);
    let maker = crate::studio::encoder(&s.snap.encoder).split(' ').next().unwrap_or_default().to_owned();
    let encoder = if s.snap.encoder.is_empty() { "H.264 CBR".to_owned() } else { format!("{maker} H.264") };
    kv(ui, line(5), "encoder", "Encoder", &encoder, None);
    let muted = s.programs("apps.stream.mute");
    let muted_words = match muted.len() {
        0 => "Nothing".to_owned(),
        1 => muted[0].clone(),
        n => format!("{} and {} more", muted[0], n - 1),
    };
    if kv(ui, line(6), "muted", "Kept off the stream", &muted_words, Some("Programs heard in recordings but not on the stream, as music for a VOD: change them on the Stream page")).clicked() {
        to_settings(s, "Stream");
    }
    let talk = line(7);
    let resp = kv(ui, talk, "talk", "Talk key", "", Some("Push to talk, or open always"));
    if s.get("mic.talk") == 0 {
        p.text(pos2(talk.right(), talk.center().y - 1.0), Align2::RIGHT_CENTER, "Open always", f(BODY), TEXT);
    } else {
        let key = words(s, "mic.key").replace("Mouse button ", "Mouse ");
        let w = keycaps_w(ui, &key);
        keycaps(&p, pos2(talk.right() - w, talk.center().y), &key, false);
    }
    if resp.clicked() {
        s.set("mic.talk", if s.get("mic.talk") == 1 { 0 } else { 1 });
    }
}

/// Where the program's sound goes: into recordings, into clips, onto the stream.
const OUTS: [(&str, Color32); 3] = [("Recording", REC), ("Clips", CLIP), ("Stream", STREAM)];

/// A row of the grid: a source of sound and whether it goes to each of `OUTS`.
struct Route {
    id: String,
    name: String,
    why: String,
    feed: Feed,
    goes: [bool; 3],
}

fn left_out(list: &[String], name: &str) -> bool {
    let name = name.to_lowercase();
    list.iter().any(|entry| name.starts_with(entry.as_str()))
}

fn routes(s: &State) -> Vec<Route> {
    let mic_id = wall::tracks(s).into_iter().find(|track| track.feed == Feed::Mic).map_or_else(|| "T2".to_owned(), |track| track.id);
    let mut out = vec![
        Route { id: "T1".into(), name: "Mix".into(), why: "Everything you hear".into(), feed: Feed::Mix, goes: [on(s, "rec.system"), on(s, "audio.system"), on(s, "audio.system")] },
        Route { id: mic_id, name: "Mic".into(), why: "Your microphone".into(), feed: Feed::Mic, goes: [on(s, "rec.mic"), on(s, "audio.mic"), on(s, "audio.mic")] },
    ];
    let (leave, mute) = (s.programs("apps.leave"), s.programs("apps.stream.mute"));
    for (name, heard) in &s.snap.audio_apps {
        let (id, why) = match heard {
            Heard::Track(track) => (format!("T{}", track + 1), "On a track of its own"),
            Heard::Mix => ("mix".to_owned(), "In the mix"),
            Heard::LeftOut => ("–".to_owned(), "A program"),
        };
        let kept = !left_out(&leave, name);
        out.push(Route { id, name: name.clone(), why: why.into(), feed: Feed::Program(name.to_lowercase()), goes: [kept, kept, kept && !left_out(&mute, name)] });
    }
    for route in &mut out {
        let gone: Vec<&str> = OUTS.iter().zip(route.goes).filter(|(_, goes)| !goes).map(|((name, _), _)| match *name {
            "Recording" => "kept out of recordings",
            "Clips" => "kept out of clips",
            _ => "kept off the stream",
        }).collect();
        if gone.len() == 3 {
            route.why = format!("{}, left out of everything", route.why);
        } else if !gone.is_empty() {
            route.why = format!("{}, {}", route.why, gone.join(", "));
        }
    }
    out
}

/// Adds a program to a list of program names, or takes it out.
fn toggle_program(s: &mut State, key: &'static str, name: &str) {
    let mut list = s.programs(key);
    let low = name.to_lowercase();
    match list.iter().position(|entry| low.starts_with(entry.as_str())) {
        Some(at) => drop(list.remove(at)),
        None => list.push(low),
    }
    s.words.insert(key, list.join(", "));
    s.changed = true;
}

/// What a click on a dot of the grid does, and says.
fn route_click(s: &mut State, route: &Route, out: usize) {
    match (&route.feed, out) {
        (Feed::Mix, 0) => flip(s, "rec.system"),
        (Feed::Mix, _) => flip(s, "audio.system"),
        (Feed::Mic, 0) => flip(s, "rec.mic"),
        (Feed::Mic, _) => flip(s, "audio.mic"),
        (Feed::Program(_), 2) if route.goes[0] => toggle_program(s, "apps.stream.mute", &route.name),
        (Feed::Program(_), _) => toggle_program(s, "apps.leave", &route.name),
        (Feed::Group, _) => {}
    }
}

fn route_tip(route: &Route, out: usize) -> String {
    let (yes, no) = [("goes into recordings", "is kept out of recordings"), ("goes into clips", "is kept out of clips"), ("goes to the stream", "is kept off the stream")][out];
    let state = format!("{}: {}", route.name, if route.goes[out] { yes } else { no });
    let how = match (&route.feed, out) {
        (Feed::Mix | Feed::Mic, 1 | 2) => "Clips and the stream take instant replay's sound: a click changes both",
        (Feed::Program(_), 0 | 1) => "Recordings and clips leave out the same programs: a click changes both",
        _ => "Click to change",
    };
    format!("{state}. {how}")
}

fn routing_height(s: &State) -> f32 {
    42.0 + 24.0 + 26.0 * routes(s).len() as f32 + 24.0 + 8.0
}

/// Where the sound goes, as a grid with no wires: a row for each source of
/// sound, a column for each place it can go, a filled dot where it goes and a
/// hollow one where it is kept out.
fn routing(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let list = routes(s);
    let off: Vec<&str> = list.iter().filter(|route| !route.goes[2] && (route.goes[0] || route.goes[1])).map(|route| route.name.as_str()).collect();
    let note = match off.len() {
        0 => "What is recorded goes to the stream too".to_owned(),
        1 => format!("{} kept off the stream, so the chat never hears it", off[0]),
        _ => format!("{} kept off the stream", off.join(", ")),
    };
    let (inner, _) = Head { title: "Where the sound goes", note: &note, lead: true, ..Head::default() }.draw(&p, r);
    let b = inner.shrink2(vec2(8.0, 0.0));
    let col = |i: usize| b.right() - 108.0 * (3 - i) as f32 + 54.0;
    let y = b.top() + 12.0;
    p.text(pos2(b.left(), y), Align2::LEFT_CENTER, "Track", f(SMALL), FAINT);
    for (i, (name, c)) in OUTS.iter().enumerate() {
        let w = text_w(ui, name, f(SMALL)) + 14.0;
        dot(&p, pos2(col(i) - w / 2.0 + 3.5, y), *c);
        p.text(pos2(col(i) - w / 2.0 + 14.0, y - 1.0), Align2::LEFT_CENTER, *name, f(SMALL), FAINT);
    }
    let mut clicked = None;
    for (n, route) in list.iter().enumerate() {
        let row = Rect::from_min_size(pos2(inner.left(), b.top() + 24.0 + 26.0 * n as f32), vec2(inner.width(), 26.0));
        let y = row.center().y;
        if row.contains(ui.ctx().pointer_hover_pos().unwrap_or_default()) {
            p.rect_filled(row, CORNER, RAISED);
        }
        num(&p, pos2(b.left(), y), Align2::LEFT_CENTER, &route.id, SMALL, FAINT);
        p.text(pos2(b.left() + 26.0, y - 1.0), Align2::LEFT_CENTER, elide(ui, &route.name, f(BODY), 78.0), f(BODY), TEXT);
        let room = col(0) - 54.0 - b.left() - 110.0 - 8.0;
        p.text(pos2(b.left() + 110.0, y - 1.0), Align2::LEFT_CENTER, elide(ui, &route.why, f(SMALL), room), f(SMALL), FAINT);
        for (i, (_, c)) in OUTS.iter().enumerate() {
            let at = Rect::from_center_size(pos2(col(i), y), vec2(24.0, 24.0));
            let resp = hit(ui, at, ("route", n, i));
            if resp.hovered() {
                p.rect_filled(Rect::from_center_size(at.center(), Vec2::splat(24.0)), CORNER, NESTED);
            }
            if route.goes[i] {
                p.circle_filled(at.center(), 4.5, *c);
            } else {
                p.circle_stroke(at.center(), 3.75, Stroke::new(1.5, FAINT));
            }
            if resp.on_hover_text(route_tip(route, i)).clicked() {
                clicked = Some((n, i));
            }
        }
    }
    if let Some((n, i)) = clicked {
        route_click(s, &list[n], i);
    }
    let y = b.top() + 24.0 + 26.0 * list.len() as f32 + 12.0;
    p.text(pos2(b.left(), y), Align2::LEFT_CENTER, "Tracks in each", f(SMALL), FAINT);
    for i in 0..3 {
        let count = format!("{} of {}", list.iter().filter(|route| route.goes[i]).count(), list.len());
        num(&p, pos2(col(i), y), Align2::CENTER_CENTER, &count, SMALL, FAINT);
    }
}

fn centre(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let sound = Rect::from_min_max(pos2(r.left(), r.bottom() - routing_height(s)), r.max);
    let view = Rect::from_min_max(r.min, pos2(r.right(), sound.top() - crate::layout::GAP));
    crate::kit::panel(&p, view);
    let live_on: Vec<String> = destinations(s).into_iter().filter(|dest| dest.on).map(|dest| dest.name).collect();
    let title = match (s.snap.streaming, live_on.len()) {
        (Some(_), 0) => "Live".to_owned(),
        (Some(_), 1) => format!("Live on {}", live_on[0]),
        (Some(_), n) => format!("Live on {} and {}", live_on[..n - 1].join(", "), live_on[n - 1]),
        (None, _) => "Off air".to_owned(),
    };
    let head_y = r.top() + 20.0;
    let title_r = p.text(pos2(r.left() + PAD_X, head_y), Align2::LEFT_CENTER, &title, sb(14.0), TEXT);
    let go = if s.snap.streaming.is_some() { "End stream" } else { "Go live" };
    let go_at = Rect::from_min_size(pos2(r.right() - PAD_X - btn_w(ui, ico::ON_AIR, go, Fill::Raised), head_y - 15.0), vec2(btn_w(ui, ico::ON_AIR, go, Fill::Raised), 30.0));
    if btn(ui, go_at, "go-live", ico::ON_AIR, go, Fill::Raised).clicked() {
        if s.snap.streaming.is_some() || s.stream_to().is_some() {
            s.actions.push(Action::Stream);
        } else {
            to_settings(s, "Stream");
            s.say("Paste your stream key on the Stream page to go live", false);
        }
    }
    let scene = s.scenes.get(s.active_scene).map_or_else(String::new, |scene| format!("{} on air", scene.name));
    let between = format!("{} {} between scenes", words(s, "scene.transition"), words(s, "scene.duration"));
    let between_r = p.text(pos2(go_at.left() - 14.0, head_y), Align2::RIGHT_CENTER, &between, f(SMALL), FAINT);
    p.text(pos2(title_r.right() + 12.0, head_y), Align2::LEFT_CENTER, elide(ui, &scene, f(SMALL), between_r.left() - title_r.right() - 24.0), f(SMALL), FAINT);

    let area = Rect::from_min_max(pos2(view.left() + PAD_X, view.top() + 40.0), pos2(view.right() - PAD_X, view.bottom() - PAD_X));
    let pic = wall::program(ui, area, s, false);
    if s.pick.is_none() {
        let at = pic.left_top() + vec2(12.0, 12.0);
        match s.snap.streaming {
            Some(time) if s.snap.stream_live => drop(label(&p, at, false, Some(RED), "", "Live", &mmss(time.as_secs() as u32), TEXT)),
            Some(_) => drop(label(&p, at, false, Some(RED), "", "Connecting", "", TEXT)),
            None => drop(label(&p, at, false, None, wall::ico::INFO, "Off air", "", MUTED)),
        }
        if s.snap.streaming.is_some() && !live_on.is_empty() {
            let sites = format!("on {} {}", live_on.len(), if live_on.len() == 1 { "site" } else { "sites" });
            label(&p, pic.right_top() + vec2(-12.0, 12.0), true, None, "", &sites, "", TEXT);
        }
    }
    routing(ui, sound, s);
}

/// A place the stream goes: the one set on the Stream page, then the extra ones.
struct Destination {
    name: String,
    on: bool,
    /// Its place among the extra destinations, `None` for the main one.
    extra: Option<usize>,
}

/// A service's name from its address.
fn service(url: &str) -> String {
    let host = url.split("://").nth(1).unwrap_or(url).split(['/', '?', '|']).next().unwrap_or_default();
    let low = host.to_lowercase();
    match () {
        _ if low.contains("twitch") => "Twitch".into(),
        _ if low.contains("youtube") => "YouTube".into(),
        _ if low.contains("kick") || low.contains("live-video.net") => "Kick".into(),
        _ if url.starts_with("srt://") => format!("SRT to {host}"),
        _ => host.to_owned(),
    }
}

/// The extra destinations as typed, each with whether it is on.
fn extras(s: &State) -> Vec<(String, bool)> {
    s.words.get("stream.extra").map_or("", String::as_str).split([',', '\n']).map(str::trim).filter(|entry| !entry.is_empty()).map(|entry| (entry.trim_start_matches('#').trim().to_owned(), !entry.starts_with('#'))).collect()
}

fn destinations(s: &State) -> Vec<Destination> {
    let main = match s.get("stream.to") {
        3 => s.words.get("stream.url").map(|url| service(url.trim())).filter(|name| !name.is_empty()).unwrap_or_else(|| "Custom server".into()),
        i => ["Twitch", "YouTube", "Kick"][i.min(2)].to_owned(),
    };
    let mut out = vec![Destination { name: main, on: s.stream_to().is_some(), extra: None }];
    out.extend(extras(s).into_iter().enumerate().map(|(i, (entry, on))| Destination { name: service(&entry), on, extra: Some(i) }));
    out
}

/// Turns an extra destination on or off.
fn toggle_extra(s: &mut State, at: usize) {
    let text = extras(s).into_iter().enumerate().map(|(i, (entry, on))| if (i == at) == on { format!("#{entry}") } else { entry }).collect::<Vec<_>>().join(", ");
    s.words.insert("stream.extra", text);
    s.changed = true;
}

/// What each destination is sent, in kilobits a second: the stream's rate now, or the one set.
fn kbps(s: &State) -> u64 {
    match s.snap.streaming {
        Some(_) if s.snap.stream_megabits > 0.0 => (s.snap.stream_megabits * 1000.0).round() as u64,
        _ => [4000, 6000, 8000, 12000, 20000][s.get("stream.bitrate").min(4)],
    }
}

fn right(ui: &Ui, r: Rect, s: &mut State) {
    let list = destinations(s);
    let air = Rect::from_min_size(r.min, vec2(r.width(), 128.0));
    on_air(ui, air, &list, s);
    let dests = Rect::from_min_size(pos2(r.left(), air.bottom() + crate::layout::GAP), vec2(r.width(), 50.0 + 48.0 * list.len() as f32 + 36.0));
    destinations_tray(ui, dests, &list, s);
    health(ui, Rect::from_min_max(pos2(r.left(), dests.bottom() + crate::layout::GAP), r.max), &list, s);
}

/// How long the stream has been on, and where.
fn on_air(ui: &Ui, r: Rect, list: &[Destination], s: &State) {
    let p = ui.painter().clone();
    let (inner, _) = Head { mark: STREAM, title: "On air", ..Head::default() }.draw(&p, r);
    let b = inner.shrink2(vec2(6.0, 0.0));
    let time = s.snap.streaming.map_or(0, |time| time.as_secs() as u32);
    let big = num(&p, pos2(b.left(), b.top() + 20.0), Align2::LEFT_CENTER, &mmss(time), 34.0, if s.snap.streaming.is_some() { TEXT } else { FAINT });
    let on = list.iter().filter(|dest| dest.on).count();
    let words = match (s.snap.streaming, s.snap.stream_live) {
        (Some(_), true) => format!("live, on {on} {}", if on == 1 { "site" } else { "sites" }),
        (Some(_), false) => "connecting".to_owned(),
        (None, _) if on == 0 => "no stream key yet".to_owned(),
        (None, _) => format!("not live: Go live sends to {on} {}", if on == 1 { "site" } else { "sites" }),
    };
    p.text(pos2(big.right() + 10.0, big.bottom() - 9.0), Align2::LEFT_CENTER, elide(ui, &words, f(SMALL), b.right() - big.right() - 10.0), f(SMALL), FAINT);
    let sent = if s.snap.streaming.is_some() { format!("{:.1} Mb/s", s.snap.stream_megabits) } else { "–".to_owned() };
    let y = b.top() + 62.0;
    p.text(pos2(b.left(), y), Align2::LEFT_CENTER, "Sending now", f(BODY), FAINT);
    num(&p, pos2(b.right(), y), Align2::RIGHT_CENTER, &sent, BODY, TEXT);
}

/// Each place the stream goes, with its state, what it is sent, and its switch.
fn destinations_tray(ui: &Ui, r: Rect, list: &[Destination], s: &mut State) {
    let p = ui.painter().clone();
    let note = format!("{} of {} on", list.iter().filter(|dest| dest.on).count(), list.len());
    let (inner, _) = Head { title: "Destinations", note: &note, ..Head::default() }.draw(&p, r);
    let rate = thousands(kbps(s));
    let mut flipped = None;
    for (i, dest) in list.iter().enumerate() {
        let at = Rect::from_min_size(pos2(inner.left(), inner.top() + 48.0 * i as f32), vec2(inner.width(), 48.0));
        let resp = hit(ui, at, ("dest", i));
        if resp.hovered() {
            p.rect_filled(at, CORNER, RAISED);
        }
        let live = dest.on && s.snap.streaming.is_some();
        let c = pos2(at.left() + 11.5, at.center().y - 9.0);
        if live {
            dot(&p, c, RED);
        } else {
            ring(&p, c);
        }
        let sub = match (dest.on, s.snap.streaming, dest.extra) {
            (false, _, None) => "No stream key: paste it on the Stream page".to_owned(),
            (false, ..) => format!("Off, {rate} kb/s when on"),
            (true, Some(_), _) if s.snap.stream_live => {
                let health = if s.snap.stream_skipped == 0 { "health good".to_owned() } else { format!("{} pictures skipped", thousands(s.snap.stream_skipped)) };
                format!("Live, {health}, {rate} kb/s")
            }
            (true, Some(_), _) => "Connecting".to_owned(),
            (true, None, _) => format!("On, {rate} kb/s when live"),
        };
        let room = at.width() - 32.0 - 52.0;
        p.text(pos2(at.left() + 25.0, at.center().y - 9.0), Align2::LEFT_CENTER, elide(ui, &dest.name, f(BODY), room), f(BODY), TEXT);
        p.text(pos2(at.left() + 25.0, at.center().y + 9.0), Align2::LEFT_CENTER, elide(ui, &sub, f(SMALL), room), f(SMALL), FAINT);
        match dest.extra {
            Some(extra) => {
                let k = Rect::from_min_size(pos2(at.right() - 8.0 - SWITCH.x, at.center().y - SWITCH.y / 2.0), SWITCH);
                if switch(ui, k, ("dest", extra), dest.on).on_hover_text(if dest.on { "Turn it off: the stream leaves it out" } else { "Turn it on" }).clicked() {
                    flipped = Some(extra);
                }
            }
            None => drop(p.text(pos2(at.right() - 8.0, at.center().y), Align2::RIGHT_CENTER, "Main", f(SMALL), FAINT)),
        }
        if resp.on_hover_text("Change it on the Stream page").clicked() {
            to_settings(s, "Stream");
        }
    }
    if let Some(extra) = flipped {
        toggle_extra(s, extra);
    }
    let add = Rect::from_min_size(pos2(inner.left(), inner.top() + 48.0 * list.len() as f32), vec2(inner.width(), 36.0));
    let resp = hit(ui, add, "dest-add");
    if resp.hovered() {
        p.rect_filled(add, CORNER, RAISED);
    }
    p.text(pos2(add.left() + 15.0, add.center().y), Align2::CENTER_CENTER, wall::ico::ADD, icon(14.0), FAINT);
    p.text(pos2(add.left() + 32.0, add.center().y - 1.0), Align2::LEFT_CENTER, "Add RTMP, RTMPS or SRT", f(BODY), FAINT);
    if resp.on_hover_text("Extra destinations are typed on the Stream page").clicked() {
        to_settings(s, "Stream");
    }
}

/// What the stream sends in all, what it has had to skip, and the switches that keep it going.
fn health(ui: &Ui, r: Rect, list: &[Destination], s: &mut State) {
    let p = ui.painter().clone();
    let live = s.snap.streaming.is_some();
    let note = match (live, s.snap.stream_skipped) {
        (true, 0) => "Nothing dropped".to_owned(),
        (true, n) => format!("{} pictures skipped", thousands(n)),
        (false, _) => String::new(),
    };
    let (inner, _) = Head { title: "Health", note: &note, ..Head::default() }.draw(&p, r);
    let b = inner.shrink2(vec2(8.0, 0.0));
    let live_on: Vec<&Destination> = list.iter().filter(|dest| dest.on).collect();
    let rate = kbps(s);
    let mut y = b.top() + 13.0;
    let line = |y: &mut f32, label: &str, value: &str, indent: bool, strong: bool| {
        p.text(pos2(b.left() + if indent { 12.0 } else { 0.0 }, *y - 1.0), Align2::LEFT_CENTER, label, f(BODY), FAINT);
        num(&p, pos2(b.right(), *y), Align2::RIGHT_CENTER, value, BODY, if strong { TEXT } else { MUTED });
        *y += 26.0;
    };
    let upload = if live { format!("{} kb/s", thousands(rate * live_on.len() as u64)) } else { "–".to_owned() };
    line(&mut y, "Upload", &upload, false, true);
    for dest in &live_on {
        line(&mut y, &dest.name, &format!("{} kb/s", thousands(rate)), true, false);
    }
    p.hline(b.x_range(), y - 7.0, Stroke::new(1.0, STROKE));
    y += 6.0;
    line(&mut y, "Dropped", &if live { thousands(s.snap.stream_skipped) } else { "–".to_owned() }, false, true);
    let k = Rect::from_min_size(pos2(b.right() - SWITCH.x, y - SWITCH.y / 2.0), SWITCH);
    p.text(pos2(b.left(), y - 1.0), Align2::LEFT_CENTER, "Adaptive bit rate", f(BODY), FAINT);
    if switch(ui, k, "adaptive", on(s, "stream.adapt")).on_hover_text("Step down when the network falls behind, back up when it recovers").clicked() {
        flip(s, "stream.adapt");
    }
    y += 32.0;
    p.text(pos2(b.left(), y - 1.0), Align2::LEFT_CENTER, "Delay", f(BODY), FAINT);
    let delays = ["Off", "5 s", "15 s", "30 s", "60 s"];
    let w = choice_w(ui, &delays, 8.0, 3.0);
    let at = Rect::from_min_size(pos2(b.right() - w, y - 16.0), vec2(w, 32.0));
    if let Some(i) = choice(ui, at, "delay", &delays, Some(s.get("stream.delay")), 8.0, 3.0) {
        s.set("stream.delay", i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extra_destination_turns_off_and_on_again() {
        let mut s = State::new(std::path::PathBuf::from("C:\\Clips"));
        s.words.insert("stream.key", "live_123".into());
        s.words.insert("stream.extra", "rtmps://a.rtmps.youtube.com/live2|abc, srt://edit-pc:9000".into());
        let names: Vec<String> = destinations(&s).into_iter().map(|dest| dest.name).collect();
        assert_eq!(names, ["Twitch", "YouTube", "SRT to edit-pc:9000"]);
        toggle_extra(&mut s, 1);
        assert_eq!(s.words["stream.extra"], "rtmps://a.rtmps.youtube.com/live2|abc, #srt://edit-pc:9000");
        assert_eq!(s.stream_to().unwrap().extra_destinations.len(), 1, "a destination turned off is not streamed to");
        toggle_extra(&mut s, 1);
        assert_eq!(s.stream_to().unwrap().extra_destinations.len(), 2);
    }

    #[test]
    fn a_program_kept_off_the_stream_is_still_recorded() {
        let mut s = State::new(std::path::PathBuf::from("C:\\Clips"));
        s.words.insert("apps.stream.mute", String::new());
        s.snap.audio_apps = vec![("Spotify".into(), Heard::Track(2))];
        let spotify = |s: &State| routes(s).into_iter().find(|route| route.name == "Spotify").unwrap().goes;
        assert_eq!(spotify(&s), [true, true, true]);
        let spotify_route = routes(&s).remove(2);
        route_click(&mut s, &spotify_route, 2);
        assert_eq!(spotify(&s), [true, true, false]);
        assert_eq!(s.programs("apps.stream.mute"), ["spotify"]);
        let spotify_route = routes(&s).remove(2);
        route_click(&mut s, &spotify_route, 0);
        assert_eq!(spotify(&s), [false, false, false], "left out of recordings and clips, and so of the stream");
    }
}
