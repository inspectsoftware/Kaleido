//! The Home page, a bento grid: what is running now with the control each needs and
//! storage and settings at a glance on the left; in the middle a glowing card of what
//! Kaleido is doing, a card for each kind of file and the newest captures; what is new
//! on the right. Home never shows the live picture: it would be Kaleido's own window.
use crate::{
    kit::{self, ico, *},
    layout::Body,
    state::{Action, FileKind, Page, State},
    wall::to_settings,
};
use eframe::egui::{text::LayoutJob, *};
use std::sync::Arc;

const FOOT: f32 = 246.0;
const STACK: f32 = crate::layout::GAP;
const TILE: f32 = 112.0;
const PAD: f32 = 14.0;
const RUNNING_ROW: f32 = 56.0;
const PERF: f32 = 52.0;
const VERSION: &str = env!("CARGO_PKG_VERSION");

const HISTORY: &str = "\u{E81C}";
const RECORD: &str = "\u{E7C8}";
const PERSON: &str = "\u{E77B}";

/// What this release brought, each with the page it lives on.
const NEW: [(&str, &str, Page); 7] = [
    ("Scenes and transitions", "Layers of displays, cameras and web pages, switched with Cut, Fade, Slide or Wipe", Page::Studio),
    ("Stream to several places", "Twitch, YouTube and Kick at once, with SRT for a second PC", Page::Live),
    ("Web page sources", "Alert boxes and chat drawn from a page, on the GPU", Page::Studio),
    ("Profiles per game", "Each game picks its own picture, sound and replay", Page::Settings),
    ("Text from a screenshot", "Copy the words in any picture with Windows OCR", Page::Library),
    ("Stinger alerts", "Short videos with a chroma key, shown only in the video", Page::Live),
    ("VST3 on the mic", "Your compressor and EQ plugins on the voice", Page::Studio),
];

/// Draws the page inside `body`'s three columns.
pub fn show(ui: &mut Ui, body: Body, s: &mut State) {
    s.read_new();
    let [lead, foot] = stack(body.left);
    running(ui, lead, s);
    storage(ui, foot, s);
    let hero_h = (body.centre.height() * 0.4).clamp(220.0, 330.0);
    let hero_r = Rect::from_min_size(body.centre.min, vec2(body.centre.width(), hero_h));
    hero(ui, hero_r, s);
    let tiles_r = Rect::from_min_size(pos2(body.centre.left(), hero_r.bottom() + STACK), vec2(body.centre.width(), TILE));
    tiles(ui, tiles_r, s);
    recent_captures(ui, Rect::from_min_max(pos2(body.centre.left(), tiles_r.bottom() + STACK), body.centre.max), s);
    whats_new(ui, body.right, s);
}

fn stack(column: Rect) -> [Rect; 2] {
    let split = column.bottom() - FOOT;
    [Rect::from_min_max(column.min, pos2(column.right(), split - STACK)), Rect::from_min_max(pos2(column.left(), split), column.max)]
}

fn open(s: &mut State, page: Page) {
    (s.page, s.open) = (page, None);
}

fn hit(ui: &Ui, r: Rect, salt: impl Salt) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(("home", salt)), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

fn hover_row(ui: &Ui, r: Rect, salt: impl Salt) -> Response {
    let resp = hit(ui, r, salt);
    if resp.hovered() {
        ui.painter().rect_filled(r, kit::CORNER, RAISED);
    }
    resp
}

fn keys_of(s: &State, key: &str) -> String {
    s.keys.get(key).cloned().unwrap_or_default()
}

fn clock(secs: u64) -> String {
    match secs {
        s if s >= 3600 => format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
        s => format!("{}:{:02}", s / 60, s % 60),
    }
}

fn size(bytes: u64) -> String {
    match bytes as f64 / (1 << 20) as f64 {
        megabytes if megabytes >= 102_400.0 => format!("{:.0} GB", megabytes / 1024.0),
        megabytes if megabytes >= 1024.0 => format!("{:.1} GB", megabytes / 1024.0),
        megabytes if megabytes >= 10.0 => format!("{megabytes:.0} MB"),
        megabytes => format!("{megabytes:.1} MB"),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn wrapped(p: &Painter, text: &str, font: FontId, color: Color32, width: f32, line: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.to_owned(), font, color, width);
    job.sections.iter_mut().for_each(|section| section.format.line_height = Some(line));
    job.wrap.max_rows = rows;
    p.layout_job(job)
}

/// Where the stream goes, by the names of the places: the service and the extra destinations.
fn places(s: &State) -> Vec<String> {
    let Some(to) = s.stream_to() else { return Vec::new() };
    std::iter::once(to.url.as_str()).chain(to.extra_destinations.iter().map(|(url, _)| url.as_str())).map(place).collect()
}

fn place(url: &str) -> String {
    let host = url.split("://").nth(1).unwrap_or(url).split(['/', ':', '?']).next().unwrap_or_default();
    let known = [("twitch", "Twitch"), ("youtube", "YouTube"), ("live-video.net", "Kick"), ("kick", "Kick")];
    match known.iter().find(|(word, _)| host.contains(word)) {
        Some((_, name)) => (*name).to_owned(),
        None if url.starts_with("srt://") => format!("SRT to {host}"),
        None => host.to_owned(),
    }
}

fn source_name(s: &State) -> String {
    s.snap.source.split(" · ").next().unwrap_or_default().to_owned()
}

fn scene_name(s: &State) -> String {
    s.scenes.get(s.active_scene).map_or_else(|| "none".to_owned(), |scene| scene.name.clone())
}

/// One sentence of what is happening now: what replay keeps, what is recorded, where it is live.
pub fn now(s: &State) -> String {
    let replay = match s.snap.replay {
        Some(_) => format!("Replay keeps the last {}.", clock(s.replay_length().as_secs())),
        None if s.get("replay.on") == 1 => "Replay is starting.".to_owned(),
        None => "Replay is off.".to_owned(),
    };
    let recording = s.snap.recording.map(|_| format!("recording {}{}", source_name(s), if s.snap.paused { " (paused)" } else { "" }));
    let live = s.snap.streaming.map(|_| match s.snap.stream_live {
        true => format!("live on {}, scene {}", and_list(&places(s)), scene_name(s)),
        false => format!("connecting to {}", and_list(&places(s))),
    });
    let doing = match (recording, live) {
        (Some(recording), Some(live)) => format!("Kaleido is {recording} and {live}."),
        (Some(one), None) | (None, Some(one)) => format!("Kaleido is {one}."),
        (None, None) => "Nothing is being recorded or streamed.".to_owned(),
    };
    format!("{replay} {doing}")
}

fn running(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    kit::panel(&p, r);
    let inner = r.shrink(PAD);
    let heading_y = inner.top() + 11.0;
    p.text(pos2(inner.left() + 2.0, heading_y), Align2::LEFT_CENTER, "Running now", sb(14.0), TEXT);
    let mut row = Rect::from_min_size(pos2(r.left() + 6.0, heading_y + 12.5), vec2(r.width() - 12.0, RUNNING_ROW));
    let mut next = || {
        let this = row;
        row = row.translate(vec2(0.0, RUNNING_ROW));
        this
    };

    let at = next();
    let replay_line = match s.snap.replay {
        Some((_, bytes)) => format!("Keeping {}, {} MB {}", clock(s.kept()), bytes >> 20, if s.snap.replay_on_disk { "on disk" } else { "in memory" }),
        None if s.get("replay.on") == 1 => "Starting".to_owned(),
        None => "Off, nothing is kept".to_owned(),
    };
    if running_row(ui, at, "replay", HISTORY, "Instant replay", &replay_line, 32.0).clicked() {
        open(s, Page::Studio);
    }
    if toggle(ui, toggle_at(at), "home-replay", s.get("replay.on") == 1) {
        s.set("replay.on", 1 - s.get("replay.on"));
    }

    let at = next();
    let recording_line = match (s.snap.recording, s.countdown) {
        (Some(_), _) if s.snap.paused => format!("Paused, {}", s.snap.source),
        (Some(_), _) => s.snap.source.clone(),
        (None, Some(start)) => format!("Starts in {}", (start - s.t).ceil().max(1.0) as u32),
        (None, None) => format!("Off, {} starts it", keys_of(s, "key.record")),
    };
    let recording_time = s.snap.recording.map(|t| clock(t.as_secs()));
    let end_w = end_clock_w(ui, recording_time.as_deref());
    if running_row(ui, at, "recording", RECORD, "Recording", &recording_line, end_w).clicked() {
        open(s, Page::Studio);
    }
    end_clock(&p, at, recording_time.as_deref());

    let at = next();
    let where_to = and_list(&places(s));
    let live_line = match s.snap.streaming {
        Some(_) if s.snap.stream_live => format!("{where_to}, {:.1} Mb/s", s.snap.stream_megabits),
        Some(_) => format!("Connecting to {where_to}"),
        None if where_to.is_empty() => "Off air, no stream key set".to_owned(),
        None => format!("Off air, set for {where_to}"),
    };
    let live_time = s.snap.streaming.filter(|_| s.snap.stream_live).map(|t| clock(t.as_secs()));
    let end_w = end_clock_w(ui, live_time.as_deref());
    if running_row(ui, at, "live", ico::ON_AIR, "Live", &live_line, end_w).clicked() {
        open(s, Page::Live);
    }
    end_clock(&p, at, live_time.as_deref());

    let at = next();
    let profile_line = match &s.active_profile {
        Some(name) => match s.profile_rules().into_iter().find(|(_, profile)| profile == name) {
            Some((program, _)) => format!("{name}, picked by {program}.exe"),
            None => format!("{name}, picked by hand"),
        },
        None => "None in use".to_owned(),
    };
    let change_w = text_w(ui, "Change", sb(SMALL)) + 12.0;
    running_row(ui, at, "profile", PERSON, "Profile", &profile_line, change_w);
    let change = link(ui, pos2(at.right() - 8.0, at.center().y), "home-profile", "Change");
    profile_menu(ui, &change, s);

    let at = next();
    let apps = s.programs("privacy.apps");
    let shield_line = match (s.snap.privacy_active, s.get("privacy.on") == 1, apps.as_slice()) {
        (true, ..) => "Holding the picture: a guarded app is in front".to_owned(),
        (_, true, []) => "On, with no apps to guard".to_owned(),
        (_, true, [_] | [_, _]) => format!("Guards {}", and_list(&apps)),
        (_, true, [first, rest @ ..]) => format!("Guards {first} and {} more", rest.len()),
        (_, false, _) => "Off".to_owned(),
    };
    running_row(ui, at, "shield", ico::LOCK, "Privacy shield", &shield_line, 32.0);
    if toggle(ui, toggle_at(at), "home-shield", s.get("privacy.on") == 1) {
        s.set("privacy.on", 1 - s.get("privacy.on"));
    }

    perf(ui, Rect::from_min_max(pos2(inner.left(), inner.bottom() - PERF), inner.max), s);
}

fn toggle_at(row: Rect) -> Rect {
    Rect::from_min_size(pos2(row.right() - 8.0 - 32.0, row.center().y - 9.0), vec2(32.0, 18.0))
}

fn end_clock_w(ui: &Ui, time: Option<&str>) -> f32 {
    text_w(ui, time.unwrap_or("–"), din(BODY))
}

fn end_clock(p: &Painter, row: Rect, time: Option<&str>) {
    let at = pos2(row.right() - 8.0, row.center().y);
    match time {
        Some(time) => drop(num(p, at, Align2::RIGHT_CENTER, time, BODY, RED)),
        None => drop(num(p, at, Align2::RIGHT_CENTER, "–", BODY, FAINT)),
    }
}

fn running_row(ui: &Ui, r: Rect, salt: &str, glyph: &str, title: &str, line: &str, end_w: f32) -> Response {
    let resp = hover_row(ui, r, salt);
    let p = ui.painter();
    let (x, y) = (r.left() + 8.0, r.center().y);
    p.text(pos2(x + 7.0, y), Align2::CENTER_CENTER, glyph, icon(14.0), FAINT);
    let text_x = x + 24.0;
    let room = r.right() - 8.0 - end_w - 10.0 - text_x;
    p.text(pos2(text_x, y - 9.0), Align2::LEFT_CENTER, elide(ui, title, f(BODY), room), f(BODY), TEXT);
    p.text(pos2(text_x, y + 9.0), Align2::LEFT_CENTER, elide(ui, line, f(SMALL), room), f(SMALL), FAINT);
    resp
}

fn profile_menu(ui: &Ui, resp: &Response, s: &mut State) {
    let mut items: Vec<(&str, &str)> = s.profiles.iter().map(|name| (name.as_str(), if Some(name) == s.active_profile.as_ref() { "In use" } else { "" })).collect();
    if !items.is_empty() {
        items.push(("-", ""));
    }
    items.push(("Edit profiles", ""));
    if let Some(i) = kit::menu(ui, resp, resp.rect, "Profile", &items) {
        match s.profiles.get(i) {
            Some(name) => s.actions.push(Action::LoadProfile(name.clone())),
            None => to_settings(s, "Profiles"),
        }
    }
}

/// The quiet numbers of how capture is doing, from the same sources as the corner stats.
fn perf(ui: &Ui, r: Rect, s: &State) {
    let p = ui.painter();
    p.rect_filled(r, kit::CORNER, WELL);
    let percent = |load: Option<f32>| load.map_or_else(|| "–".to_owned(), |load| format!("{}%", load.round() as u32));
    let cells = [
        (format!("{:.1}", s.snap.encoded_fps), "fps"),
        (s.snap.dropped.to_string(), "dropped"),
        (format!("{:.1} ms", s.snap.encode_ms), "encode"),
        (percent(s.load.1), "GPU"),
        (percent(s.load.0), "CPU"),
    ];
    let w = r.width() / cells.len() as f32;
    for (i, (value, label)) in cells.iter().enumerate() {
        let x = r.left() + w * (i as f32 + 0.5);
        if i > 0 {
            p.vline(r.left() + w * i as f32, r.y_range(), Stroke::new(1.0f32.max(1.0 / p.pixels_per_point()), STROKE));
        }
        num(p, pos2(x, r.top() + 18.0), Align2::CENTER_CENTER, value, 15.0, TEXT);
        p.text(pos2(x, r.bottom() - 16.0), Align2::CENTER_CENTER, *label, f(SMALL), FAINT);
    }
}

fn storage(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let inner = tray(&p, r, TEXT, "Storage and settings", "");
    if link(ui, pos2(r.right() - 8.0, r.top() + 25.0), "home-settings", "All settings").clicked() {
        open(s, Page::Settings);
    }
    let rows = 7;
    let h = inner.height() / rows as f32;
    let row = |i: usize| Rect::from_min_size(pos2(inner.left() + 8.0, inner.top() + h * i as f32), vec2(inner.width() - 16.0, h));
    let label = |i: usize, words: &str| p.text(row(i).left_center(), Align2::LEFT_CENTER, words, f(BODY), FAINT);
    let figure = |i: usize, value: &str| num(&p, row(i).right_center(), Align2::RIGHT_CENTER, value, BODY, TEXT);

    let label_r = label(0, "Files go to");
    let folder = elide_front(ui, &s.folder.display().to_string(), sb(BODY), row(0).right() - label_r.right() - 12.0);
    p.text(row(0).right_center(), Align2::RIGHT_CENTER, folder, sb(BODY), TEXT);

    label(1, "Library");
    figure(1, &format!("{}, {}", plural(s.items.len(), "file", "files"), size(s.items.iter().map(|item| item.bytes).sum())));

    label(2, "Free on the drive");
    figure(2, &s.free.map_or_else(|| "–".to_owned(), |free| format!("{} GB", free >> 30)));

    label(3, "Clean up old files");
    let limit = s.limit().map_or_else(|| "Off".to_owned(), |bytes| format!("At {} GB", bytes >> 30));
    if link(ui, row(3).right_center(), "home-limit", &limit).on_hover_text("Past this, Kaleido deletes its oldest files").clicked() {
        to_settings(s, "Files");
    }

    label(4, "Hotkeys");
    let set = s.hotkeys().iter().filter(|(_, keys)| keys.is_some()).count();
    if link(ui, row(4).right_center(), "home-hotkeys", &format!("{set} set")).clicked() {
        to_settings(s, "Hotkeys");
    }

    label(5, "Starts with Windows");
    let at = Rect::from_min_size(pos2(row(5).right() - 32.0, row(5).center().y - 9.0), vec2(32.0, 18.0));
    if toggle(ui, at, "home-startup", s.get("app.startup") == 1) {
        s.set("app.startup", 1 - s.get("app.startup"));
    }

    let version_r = label(6, "Version");
    let number = num(&p, pos2(version_r.right() + 5.0, row(6).center().y), Align2::LEFT_CENTER, VERSION, BODY, MUTED);
    let newer = s.update.info.as_ref().map(|info| info.version.trim_start_matches('v').to_owned());
    if let Some(newer) = &newer {
        p.text(pos2(number.right(), row(6).center().y), Align2::LEFT_CENTER, format!(", {newer} is out"), f(BODY), FAINT);
    }
    let action = if newer.is_some() { "Update" } else { "Check" };
    if link(ui, row(6).right_center(), "home-update", action).on_hover_text("Look for a newer Kaleido on GitHub").clicked() {
        match newer {
            Some(_) => s.update.open = true,
            None => s.actions.push(Action::CheckUpdate),
        }
    }
}

fn whats_new(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let minor = VERSION.splitn(3, '.').take(2).collect::<Vec<_>>().join(".");
    let inner = tray(&p, r, TEXT, &format!("New in {minor}"), "");
    let width = inner.width() - 16.0;
    let lines: Vec<Arc<Galley>> = NEW.iter().map(|(_, line, _)| wrapped(&p, line, f(SMALL), FAINT, width, 17.0, 2)).collect();
    let heights: Vec<f32> = lines.iter().map(|line| 12.0 + 19.0 + line.size().y).collect();
    let gap = ((inner.height() - heights.iter().sum::<f32>()) / (NEW.len() - 1) as f32).clamp(0.0, 24.0);
    let mut top = inner.top();
    for (i, ((title, _, page), line)) in NEW.iter().zip(lines).enumerate() {
        let row = Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), heights[i]));
        top = row.bottom() + gap;
        if hover_row(ui, row, ("new", i)).on_hover_text(format!("Open {}", page.name())).clicked() {
            open(s, *page);
        }
        let y = row.top() + 6.0 + 9.5;
        let page_r = p.text(pos2(row.right() - 8.0, y), Align2::RIGHT_CENTER, page.name(), sb(SMALL), TEXT);
        p.text(pos2(row.left() + 8.0, y), Align2::LEFT_CENTER, elide(ui, title, f(BODY), page_r.left() - row.left() - 16.0), f(BODY), TEXT);
        p.galley(pos2(row.left() + 8.0, row.top() + 6.0 + 19.0), line, FAINT);
    }
}

/// What Kaleido is doing, in a few big words on the one card that glows, with the
/// time instant replay keeps large behind them.
fn hero(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().with_clip_rect(r);
    kit::glow_panel(&p, r);
    let inner = r.shrink(26.0);
    if s.snap.replay.is_some() {
        let kept = clock(s.kept());
        let size = (r.height() * 0.62).min(170.0);
        num(&p, pos2(inner.right() + 6.0, r.bottom() + size * 0.12), Align2::RIGHT_BOTTOM, &kept, size, Color32::from_rgba_unmultiplied(0x3f, 0xb8, 0xa5, 46));
    }
    let on = s.snap.recording.is_some() || s.snap.streaming.is_some() || s.snap.replay.is_some();
    p.circle_filled(pos2(inner.left() + 4.0, inner.top() + 8.0), 4.0, if on { LIT } else { FAINT });
    let caption = format!("{} saves a clip", keys_of(s, "key.clip"));
    p.text(pos2(inner.left() + 16.0, inner.top() + 8.0), Align2::LEFT_CENTER, caption, f(SMALL), MUTED);
    let heading = match (s.snap.recording, s.snap.streaming, s.snap.replay) {
        (Some(_), Some(_), _) => "Recording and live.".to_owned(),
        (Some(_), None, _) => format!("Recording {}.", source_name(s)),
        (None, Some(_), _) if s.snap.stream_live => format!("Live on {}.", and_list(&places(s))),
        (None, Some(_), _) => "Going live.".to_owned(),
        (None, None, Some(_)) => "Ready to clip.".to_owned(),
        (None, None, None) if s.get("replay.on") == 1 => "Replay is starting.".to_owned(),
        (None, None, None) => "Replay is off.".to_owned(),
    };
    let width = inner.width() * 0.62;
    let heading = wrapped(&p, &heading, bold(32.0), TEXT, width, 36.0, 2);
    let heading_at = pos2(inner.left(), inner.top() + 30.0);
    let heading_h = heading.size().y;
    p.galley(heading_at, heading, TEXT);
    let title = if s.snap.source.is_empty() { "Nothing picked to capture".to_owned() } else { source_name(s) };
    let (w, h) = s.snap.output;
    let about = if w > 0 { format!("{title}, {w}×{h} at {} fps, scene {}", s.snap.fps, scene_name(s)) } else { title };
    p.text(pos2(inner.left(), heading_at.y + heading_h + 16.0), Align2::LEFT_CENTER, elide(ui, &about, f(BODY), width), f(BODY), MUTED);

    let go_w = btn_w(ui, "", "Open Studio", Fill::White);
    let go = Rect::from_min_size(pos2(inner.left(), inner.bottom() - 32.0), vec2(go_w, 32.0));
    if btn(ui, go, "home-studio", "", "Open Studio", Fill::White).clicked() {
        open(s, Page::Studio);
    }
    let record = if s.snap.recording.is_some() { "Stop recording" } else { "Record" };
    let record_w = btn_w(ui, "", record, Fill::Raised);
    let record_at = Rect::from_min_size(pos2(go.right() + 8.0, go.top()), vec2(record_w, 32.0));
    if btn(ui, record_at, "home-record", "", record, Fill::Raised).clicked() {
        s.actions.push(Action::Record);
    }
}

/// A card for each kind of file: how many there are, large, and the room they take.
fn tiles(ui: &Ui, r: Rect, s: &mut State) {
    let kinds = [(FileKind::Clip, "Clips"), (FileKind::Recording, "Recordings"), (FileKind::Screenshot, "Screenshots")];
    let w = (r.width() - STACK * (kinds.len() - 1) as f32) / kinds.len() as f32;
    for (i, (kind, name)) in kinds.into_iter().enumerate() {
        let tile = Rect::from_min_size(pos2(r.left() + i as f32 * (w + STACK), r.top()), vec2(w, r.height()));
        let p = ui.painter().with_clip_rect(tile);
        kit::panel(&p, tile);
        let resp = hit(ui, tile, ("tile", i)).on_hover_text("Open the library");
        if resp.hovered() {
            p.rect_stroke(tile, kit::ROUND, Stroke::new(1.0, TEAL_EDGE), StrokeKind::Inside);
        }
        if resp.clicked() {
            open(s, Page::Library);
        }
        let of_kind: Vec<&crate::state::Item> = s.items.iter().filter(|item| item.kind == kind).collect();
        let inner = tile.shrink2(vec2(20.0, 18.0));
        dot(&p, pos2(inner.left() + 3.5, inner.top() + 8.0), kind_colour(kind));
        p.text(pos2(inner.left() + 14.0, inner.top() + 8.0), Align2::LEFT_CENTER, name, sb(SMALL), MUTED);
        num(&p, pos2(inner.left() - 2.0, inner.bottom() + 4.0), Align2::LEFT_BOTTOM, &of_kind.len().to_string(), 44.0, TEXT);
        let bytes = of_kind.iter().map(|item| item.bytes).sum();
        p.text(pos2(inner.right(), inner.bottom() - 4.0), Align2::RIGHT_BOTTOM, size(bytes), f(SMALL), FAINT);
    }
}

fn recent_captures(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().with_clip_rect(r);
    let inner = tray(&p, r, TEXT, "Recent captures", "");
    if link(ui, pos2(r.right() - 8.0, r.top() + 25.0), "home-library", &format!("All {}", s.items.len())).clicked() {
        open(s, Page::Library);
    }
    if s.items.is_empty() {
        p.text(inner.center(), Align2::CENTER_CENTER, "Nothing saved yet", f(BODY), FAINT);
        return;
    }
    const GUTTER: f32 = 10.0;
    const WORDS: f32 = 44.0;
    let inner = inner.shrink2(vec2(8.0, 2.0));
    let across = ((inner.width() + GUTTER) / (190.0 + GUTTER)).floor().clamp(1.0, 6.0) as usize;
    let card_w = (inner.width() - GUTTER * (across - 1) as f32) / across as f32;
    let thumb_h = (card_w * 9.0 / 16.0).min(inner.height() - WORDS);
    if thumb_h < 48.0 {
        return;
    }
    let card_h = thumb_h + WORDS;
    let down = ((inner.height() + GUTTER) / (card_h + GUTTER)).floor().max(1.0) as usize;
    let newest: Vec<crate::state::Item> = s.items.iter().take(across * down).cloned().collect();
    for (i, item) in newest.into_iter().enumerate() {
        let card = Rect::from_min_size(inner.min + vec2((i % across) as f32 * (card_w + GUTTER), (i / across) as f32 * (card_h + GUTTER)), vec2(card_w, card_h));
        let resp = hit(ui, card, ("recent", i)).on_hover_text("Open in the library");
        if resp.clicked() {
            open(s, Page::Library);
            s.pick(&item.path, false);
        }
        let thumb = Rect::from_min_size(card.min, vec2(card_w, thumb_h));
        p.rect_filled(thumb, kit::CORNER, Color32::BLACK);
        match s.thumbnail(&item.path) {
            Some(texture) => drop(picture(ui, thumb, &texture)),
            None => drop(p.text(thumb.center(), Align2::CENTER_CENTER, if item.kind == FileKind::Screenshot { ico::CAMERA } else { ico::VIDEO }, icon(18.0), FAINT)),
        }
        if resp.hovered() {
            outline(&p, thumb, 1.5, LIT);
        }
        let (top_y, low_y) = (thumb.bottom() + 14.0, thumb.bottom() + 33.0);
        let age = p.text(pos2(card.right() - 2.0, top_y), Align2::RIGHT_CENTER, crate::library::ago(item.modified), f(SMALL), FAINT);
        p.text(pos2(card.left() + 2.0, top_y), Align2::LEFT_CENTER, elide(ui, &item.title(), f(BODY), age.left() - card.left() - 10.0), f(BODY), TEXT);
        dot(&p, pos2(card.left() + 5.5, low_y), kind_colour(item.kind));
        let kind = match item.kind {
            FileKind::Clip => "Clip",
            FileKind::Recording => "Recording",
            FileKind::Screenshot => "Screenshot",
        };
        let length = s.details.get(&item.path).and_then(|detail| detail.info.as_ref()).filter(|_| item.kind != FileKind::Screenshot).map(|info| clock(info.length.as_secs()));
        let line = [Some(kind.to_owned()), length, Some(size(item.bytes))].into_iter().flatten().collect::<Vec<_>>().join(", ");
        p.text(pos2(card.left() + 14.0, low_y), Align2::LEFT_CENTER, elide(ui, &line, f(SMALL), card.width() - 16.0), f(SMALL), FAINT);
    }
}
