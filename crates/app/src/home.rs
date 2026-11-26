//! The Home page, variant F's: what is running now with the control each needs,
//! storage and settings at a glance, Kaleido's pipeline drawn as an exploded
//! blueprint whose parts open the other pages, what is new in this version and the
//! newest captures.
use crate::{
    kit::{self, ico, *},
    layout::Body,
    settings,
    state::{Action, FileKind, Page, State},
};
use eframe::egui::{epaint::TextShape, text::LayoutJob, *};
use kaleido_engine::LayerKind;
use std::sync::Arc;

const FOOT: f32 = 246.0;
const STACK: f32 = 12.0;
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
    blueprint(ui, body.centre, s);
    let [news, recent] = stack(body.right);
    whats_new(ui, news, s);
    recent_captures(ui, recent, s);
}

fn stack(column: Rect) -> [Rect; 2] {
    let split = column.bottom() - FOOT;
    [Rect::from_min_max(column.min, pos2(column.right(), split - STACK)), Rect::from_min_max(pos2(column.left(), split), column.max)]
}

fn open(s: &mut State, page: Page) {
    (s.page, s.open) = (page, None);
}

fn open_settings(s: &mut State, section: &str) {
    open(s, Page::Settings);
    s.tab = settings::page_at(section);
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
        ui.painter().rect_filled(r, R_ROW, RAISED);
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
fn now(s: &State) -> String {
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
    p.rect_filled(r, R_TRAY, SURFACE);
    outline(&p, r, R_TRAY, 1.0, STROKE);
    let inner = r.shrink(PAD);
    p.text(pos2(inner.left(), inner.top() + 14.0), Align2::LEFT_CENTER, "Home", sb(HEADING), TEXT);
    let said = wrapped(&p, &now(s), f(BODY), MUTED, inner.width(), 19.0, 4);
    let said_at = pos2(inner.left(), inner.top() + 32.0);
    let heading_y = said_at.y + said.size().y + 12.0 + 14.0 + 8.5;
    p.galley(said_at, said, MUTED);
    p.text(pos2(inner.left(), heading_y), Align2::LEFT_CENTER, "Running now", f(SMALL), FAINT);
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
            None => open_settings(s, "Files"),
        }
    }
}

/// The quiet numbers of how capture is doing, from the same sources as the corner stats.
fn perf(ui: &Ui, r: Rect, s: &State) {
    let p = ui.painter();
    p.rect_filled(r, 11.0, WELL);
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
        open_settings(s, "Files");
    }

    label(4, "Hotkeys");
    let set = s.hotkeys().iter().filter(|(_, keys)| keys.is_some()).count();
    if link(ui, row(4).right_center(), "home-hotkeys", &format!("{set} set")).clicked() {
        open_settings(s, "Hotkeys");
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
    let gap = ((inner.height() - heights.iter().sum::<f32>()) / (NEW.len() - 1) as f32).max(0.0);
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

fn recent_captures(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let inner = tray(&p, r, TEXT, "Recent captures", "");
    if link(ui, pos2(r.right() - 8.0, r.top() + 25.0), "home-library", &format!("All {}", s.items.len())).clicked() {
        open(s, Page::Library);
    }
    if s.items.is_empty() {
        p.text(inner.center(), Align2::CENTER_CENTER, "Nothing saved yet", f(BODY), FAINT);
        return;
    }
    let shown = 4;
    let h = inner.height() / shown as f32;
    for (i, item) in s.items.clone().into_iter().take(shown).enumerate() {
        let row = Rect::from_min_size(pos2(inner.left(), inner.top() + h * i as f32), vec2(inner.width(), h)).shrink2(vec2(0.0, 0.5));
        if hover_row(ui, row, ("recent", i)).on_hover_text("Open in the library").clicked() {
            open(s, Page::Library);
            s.pick(&item.path, false);
        }
        let thumb = Rect::from_min_size(pos2(row.left() + 8.0, row.center().y - 18.0), vec2(64.0, 36.0));
        p.rect_filled(thumb, 6.0, Color32::BLACK);
        match s.thumbnail(&item.path) {
            Some(texture) => drop(picture(ui, thumb, &texture, 6.0)),
            None => drop(p.text(thumb.center(), Align2::CENTER_CENTER, if item.kind == FileKind::Screenshot { ico::CAMERA } else { ico::VIDEO }, icon(16.0), FAINT)),
        }
        let x = thumb.right() + 10.0;
        let (top_y, low_y) = (row.center().y - 9.0, row.center().y + 9.0);
        let age = p.text(pos2(row.right() - 8.0, top_y), Align2::RIGHT_CENTER, crate::library::ago(item.modified), f(SMALL), FAINT);
        p.text(pos2(x, top_y), Align2::LEFT_CENTER, elide(ui, &item.title(), f(BODY), age.left() - x - 8.0), f(BODY), TEXT);
        dot(&p, pos2(x + 3.5, low_y), kind_colour(item.kind));
        let kind = match item.kind {
            FileKind::Clip => "Clip",
            FileKind::Recording => "Recording",
            FileKind::Screenshot => "Screenshot",
        };
        let length = s.details.get(&item.path).and_then(|detail| detail.info.as_ref()).filter(|_| item.kind != FileKind::Screenshot).map(|info| clock(info.length.as_secs()));
        let line = [Some(kind.to_owned()), length, Some(size(item.bytes))].into_iter().flatten().collect::<Vec<_>>().join(", ");
        p.text(pos2(x + 12.0, low_y), Align2::LEFT_CENTER, elide(ui, &line, f(SMALL), row.right() - 8.0 - x - 12.0), f(SMALL), FAINT);
    }
}

const W: f32 = 300.0;
const D: f32 = 200.0;
const RISE: f32 = 110.0;
const PLATES: usize = 5;
const VIEW_CENTRE: Vec2 = vec2(360.0, 445.0);
const VIEW_SIZE: Vec2 = vec2(720.0, 782.0);
const INK_LINE: Color32 = Color32::from_rgb(230, 230, 232);
const PLATE_PAGES: [Page; PLATES] = [Page::Library, Page::Settings, Page::Studio, Page::Live, Page::Studio];

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Plate(usize),
    Callout(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Line,
    Fine,
    Fill,
    Solid,
    Dash,
    Plate,
}

/// The blueprint's sheet: its viewBox, F's 720 by 782 from y 54, fitted into a rect.
struct Sheet<'a> {
    p: &'a Painter,
    origin: Pos2,
    k: f32,
}

impl Sheet<'_> {
    fn view(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.k
    }

    fn unview(&self, at: Pos2) -> Pos2 {
        ((at - self.origin) / self.k).to_pos2()
    }

    fn iso(&self, x: f32, y: f32, z: f32) -> Pos2 {
        let at = iso_view(x, y, z);
        self.view(at.x, at.y)
    }

    fn font(&self, size: f32) -> f32 {
        (size * self.k).clamp(11.0, 15.0)
    }

    fn stroke(&self, width: f32, alpha: f32, hot: bool) -> Stroke {
        let color = if hot { Color32::WHITE } else { INK_LINE.gamma_multiply(alpha) };
        Stroke::new(width.max(1.0 / self.p.pixels_per_point()), color)
    }

    fn lead(&self, points: [Pos2; 2], hot: bool) {
        self.p.line_segment(points, self.stroke(0.8, 0.6, hot));
    }

    fn shape(&self, points: Vec<Pos2>, closed: bool, ink: Ink, hot: bool) {
        let fine = self.stroke(0.8, 0.72, hot);
        match ink {
            Ink::Plate => drop(self.p.add(Shape::convex_polygon(points, if hot { Color32::from_rgb(20, 20, 22) } else { GROUND }, self.stroke(1.0, 1.0, hot)))),
            Ink::Fill => drop(self.p.add(Shape::convex_polygon(points, INK_LINE.gamma_multiply(0.16), fine))),
            Ink::Solid => drop(self.p.add(Shape::convex_polygon(points, INK_LINE.gamma_multiply(if hot { 0.8 } else { 0.55 }), Stroke::NONE))),
            Ink::Dash => {
                let mut path = points;
                if closed {
                    path.push(path[0]);
                }
                self.p.extend(Shape::dashed_line(&path, self.stroke(1.0, 0.5, hot), 3.0 * self.k, 4.0 * self.k));
            }
            Ink::Line | Ink::Fine => {
                let stroke = if ink == Ink::Line { self.stroke(1.0, 1.0, hot) } else { fine };
                self.p.add(if closed { Shape::closed_line(points, stroke) } else { Shape::line(points, stroke) });
            }
        }
    }
}

fn iso_view(x: f32, y: f32, z: f32) -> Pos2 {
    pos2(345.0 + (x - y) * 0.866, 520.0 + (x + y) * 0.5 - z)
}

/// One plate of the drawing, at its height, lit while the pointer is on it.
struct Plate<'a> {
    sheet: &'a Sheet<'a>,
    z: f32,
    hot: bool,
}

impl Plate<'_> {
    fn quad(&self, x: f32, y: f32, w: f32, d: f32, ink: Ink) {
        let corners = [(x, y), (x + w, y), (x + w, y + d), (x, y + d)];
        self.sheet.shape(corners.iter().map(|&(x, y)| self.sheet.iso(x, y, self.z)).collect(), true, ink, self.hot);
    }

    fn line(&self, points: &[(f32, f32)], ink: Ink) {
        self.sheet.shape(points.iter().map(|&(x, y)| self.sheet.iso(x, y, self.z)).collect(), false, ink, self.hot);
    }

    fn disc(&self, cx: f32, cy: f32, r: f32) {
        let around = (0..28).map(|i| i as f32 / 28.0 * std::f32::consts::TAU).map(|a| self.sheet.iso(cx + r * a.cos(), cy + r * a.sin(), self.z));
        self.sheet.shape(around.collect(), true, Ink::Fine, self.hot);
    }

    fn base(&self) {
        self.quad(0.0, 0.0, W, D, Ink::Plate);
    }

    fn turned(&self, text: &str, x: f32, y: f32, degrees: f32) {
        let p = self.sheet.p;
        let galley = p.layout_no_wrap(text.to_owned(), f(self.sheet.font(13.0)), MUTED);
        let at = self.sheet.iso(x, y, self.z) - galley.rect.center_bottom().to_vec2();
        p.add(TextShape::new(at, galley, MUTED).with_angle_and_anchor(degrees.to_radians(), Align2::CENTER_BOTTOM));
    }
}

/// What the blueprint shows, from the window's state.
struct Facts {
    notes: [(String, String); PLATES],
    capture: (u32, u32),
    kept: f32,
    places: usize,
    live: bool,
    files: bool,
    scene: Option<kaleido_engine::Scene>,
}

fn facts(s: &State) -> Facts {
    let places = places(s);
    let files = plural(s.items.len(), "file", "files");
    let stream = match s.snap.streaming {
        Some(_) if s.snap.stream_live => format!("{files}, {} live", plural(places.len(), "place", "places")),
        Some(_) => format!("{files}, connecting"),
        None => format!("{files}, off air"),
    };
    let encoder = match s.snap.encoder.as_str() {
        "" => "Idle".to_owned(),
        name => format!("{}, {:.1} ms", crate::studio::encoder(name), s.snap.encode_ms),
    };
    let replay = match s.snap.replay {
        Some((_, bytes)) => format!("{} kept, {} MB", clock(s.kept()), bytes >> 20),
        None => "Off".to_owned(),
    };
    let scene = s.scenes.get(s.active_scene).cloned();
    let transition = ["Cut", "Fade", "Slide", "Wipe"][s.get("scene.transition").min(3)];
    let layers = scene.as_ref().map_or(0, |scene| scene.layers.len());
    let (w, h) = s.snap.input;
    let display = match source_name(s) {
        name if name.is_empty() => ("Capture".to_owned(), "Not running".to_owned()),
        name => (name, format!("{w}×{h}, {} fps", s.snap.fps)),
    };
    Facts {
        notes: [
            ("Files and stream".to_owned(), stream),
            ("Encoder".to_owned(), encoder),
            ("Replay buffer".to_owned(), replay),
            (format!("Scene {}", scene_name(s)), format!("{}, {transition}", plural(layers, "layer", "layers"))),
            display,
        ],
        capture: s.snap.input,
        kept: s.kept() as f32 / s.replay_length().as_secs().max(1) as f32,
        places: places.len().clamp(1, 4),
        live: s.snap.stream_live,
        files: !s.items.is_empty(),
        scene,
    }
}

fn draw_plate(plate: &Plate, i: usize, facts: &Facts) {
    plate.base();
    match i {
        0 => {
            plate.line(&[(W / 2.0, 10.0), (W / 2.0, D - 10.0)], Ink::Fine);
            for (c, r) in (0..3).flat_map(|c| (0..2).map(move |r| (c, r))) {
                let newest = c + r == 0 && facts.files;
                plate.quad(18.0 + c as f32 * 40.0, 24.0 + r as f32 * 82.0, 32.0, 70.0, if newest { Ink::Fill } else { Ink::Fine });
            }
            for place in 0..facts.places {
                plate.quad(168.0, 26.0 + place as f32 * 40.0, 114.0, 26.0, if facts.live { Ink::Fill } else { Ink::Fine });
            }
        }
        1 => {
            let (cx, cy) = (170.0, 92.0);
            plate.quad(cx, cy, 80.0, 80.0, Ink::Line);
            plate.quad(cx + 16.0, cy + 16.0, 48.0, 48.0, Ink::Fill);
            for pin in 0..5 {
                let t = 9.0 + pin as f32 * 15.5;
                plate.line(&[(cx + t, cy), (cx + t, cy - 14.0)], Ink::Fine);
                plate.line(&[(cx + t, cy + 80.0), (cx + t, cy + 94.0)], Ink::Fine);
                plate.line(&[(cx, cy + t), (cx - 14.0, cy + t)], Ink::Fine);
                plate.line(&[(cx + 80.0, cy + t), (cx + 94.0, cy + t)], Ink::Fine);
            }
            plate.line(&[(cx - 14.0, cy + 40.0), (60.0, cy + 40.0), (60.0, 180.0)], Ink::Fine);
            plate.line(&[(cx + 40.0, cy + 94.0), (cx + 40.0, 192.0)], Ink::Fine);
            plate.line(&[(cx + 94.0, cy + 24.0), (290.0, cy + 24.0)], Ink::Fine);
        }
        2 => {
            let bars = 30;
            let filled = (bars as f32 * facts.kept).round() as usize;
            for bar in 0..bars {
                plate.quad(20.0 + bar as f32 * 8.7, 112.0, 5.0, 52.0, if bar < filled { Ink::Solid } else { Ink::Fine });
            }
            plate.line(&[(20.0, 180.0), (281.0, 180.0)], Ink::Fine);
            plate.line(&[(20.0, 174.0), (20.0, 186.0)], Ink::Fine);
            plate.line(&[(281.0, 174.0), (281.0, 186.0)], Ink::Fine);
            plate.line(&[(281.0, 100.0), (281.0, 172.0)], Ink::Line);
        }
        3 => {
            let (fx, fy, fw, fd) = (16.0, 16.0, 268.0, 168.0);
            plate.quad(fx, fy, fw, fd, Ink::Line);
            for layer in facts.scene.iter().flat_map(|scene| &scene.layers) {
                let [x, y, w, h] = layer.rect;
                let whole = x <= 0.001 && y <= 0.001 && w >= 0.999 && h >= 0.999;
                if layer.kind == LayerKind::MainCapture && whole {
                    continue;
                }
                let (x, y, w, d) = (fx + x * fw, fy + y * fd, w * fw, h * fd);
                let ink = match (&layer.kind, layer.visible) {
                    (_, false) => Ink::Dash,
                    (LayerKind::MainCapture | LayerKind::Color(_), true) => Ink::Fine,
                    _ => Ink::Fill,
                };
                plate.quad(x, y, w, d, ink);
                if matches!(layer.kind, LayerKind::Text(_) | LayerKind::Web { .. }) && layer.visible {
                    plate.line(&[(x + w * 0.15, y + d / 2.0), (x + w * 0.85, y + d / 2.0)], Ink::Fine);
                }
            }
        }
        _ => {
            plate.quad(12.0, 12.0, 276.0, 176.0, Ink::Line);
            plate.line(&[(12.0, 124.0), (64.0, 84.0), (112.0, 112.0), (160.0, 70.0), (218.0, 116.0), (256.0, 92.0), (288.0, 108.0)], Ink::Fine);
            plate.line(&[(12.0, 140.0), (288.0, 140.0)], Ink::Fine);
            plate.disc(186.0, 74.0, 15.0);
            plate.line(&[(86.0, 150.0), (86.0, 172.0), (92.0, 166.0), (98.0, 176.0)], Ink::Line);
            plate.line(&[(0.0, -18.0), (W, -18.0)], Ink::Fine);
            plate.line(&[(0.0, -24.0), (0.0, -12.0)], Ink::Fine);
            plate.line(&[(W, -24.0), (W, -12.0)], Ink::Fine);
            plate.line(&[(-18.0, 0.0), (-18.0, D)], Ink::Fine);
            plate.line(&[(-24.0, 0.0), (-12.0, 0.0)], Ink::Fine);
            plate.line(&[(-24.0, D), (-12.0, D)], Ink::Fine);
            let (w, h) = facts.capture;
            let side = |n: u32| if n == 0 { "–".to_owned() } else { n.to_string() };
            plate.turned(&side(w), W / 2.0, -26.0, 30.0);
            plate.turned(&side(h), -26.0, D / 2.0, -30.0);
        }
    }
}

/// A lettered callout: where its leader starts, where its circle sits, and the page it opens.
struct Callout {
    letter: &'static str,
    label: &'static str,
    page: Page,
    from: Pos2,
    circle: Pos2,
}

fn callouts() -> [Callout; 4] {
    let side = |letter, label, page, from: Pos2| Callout { letter, label, page, from, circle: pos2(640.0, from.y) };
    let below = |letter, label, page, from: Pos2, y| Callout { letter, label, page, from, circle: pos2(from.x, y) };
    [
        side("A", "Studio", Page::Studio, iso_view(W, 40.0, RISE * 4.0)),
        below("B", "Live", Page::Live, iso_view(225.0, 140.0, 0.0), 800.0),
        below("C", "Library", Page::Library, iso_view(75.0, 140.0, 0.0), 788.0),
        side("D", "Settings", Page::Settings, iso_view(W, 40.0, RISE)),
    ]
}

/// Kaleido's pipeline as an exploded isometric line drawing on the canvas: the display,
/// the scene, the replay buffer, the encoder, and the files and stream, each plate
/// labelled with what it is doing now. A plate or a lettered callout opens its page.
fn blueprint(ui: &Ui, r: Rect, s: &mut State) {
    let k = (r.width() / VIEW_SIZE.x).min(r.height() / VIEW_SIZE.y);
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    let sheet = Sheet { p: &p, origin: r.center() - VIEW_CENTRE * k, k };
    let facts = facts(s);
    let calls = callouts();
    let font = f(sheet.font(13.0));
    let label_rect = |call: &Callout| {
        let size = p.layout_no_wrap(call.label.to_owned(), font.clone(), TEXT).size();
        let circle = Rect::from_center_size(sheet.view(call.circle.x, call.circle.y), Vec2::splat(22.0 * k));
        circle.union(Rect::from_min_size(sheet.view(call.circle.x + 16.0, call.circle.y) - vec2(0.0, size.y / 2.0), size))
    };

    let resp = ui.interact(r, ui.scope_id().with(("home", "blueprint")), Sense::click());
    let hot = resp.hover_pos().and_then(|at| {
        let callout = calls.iter().position(|call| label_rect(call).expand(3.0).contains(at)).map(Part::Callout);
        callout.or_else(|| {
            let v = sheet.unview(at);
            (0..PLATES).rev().find(|&i| {
                let (across, along) = ((v.x - 345.0) / 0.866, (v.y - 520.0 + RISE * i as f32) / 0.5);
                let (x, y) = ((across + along) / 2.0, (along - across) / 2.0);
                (0.0..=W).contains(&x) && (0.0..=D).contains(&y)
            })
            .map(Part::Plate)
        })
    });
    if hot.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if resp.clicked() {
        match hot {
            Some(Part::Plate(i)) => open(s, PLATE_PAGES[i]),
            Some(Part::Callout(i)) => open(s, calls[i].page),
            None => {}
        }
    }

    for i in 0..PLATES {
        let z = RISE * i as f32;
        draw_plate(&Plate { sheet: &sheet, z, hot: hot == Some(Part::Plate(i)) }, i, &facts);
        if i + 1 < PLATES {
            for (x, y) in [(0.0, 0.0), (W, 0.0), (W, D), (0.0, D)] {
                sheet.shape(vec![sheet.iso(x, y, z), sheet.iso(x, y, z + RISE)], false, Ink::Dash, false);
            }
        }
    }

    for (i, (name, value)) in facts.notes.iter().enumerate() {
        let corner = iso_view(0.0, D, RISE * i as f32);
        sheet.lead([sheet.view(corner.x - 6.0, corner.y), sheet.view(22.0, corner.y)], false);
        let room = (corner.x - 6.0 - 22.0) * k;
        let at = sheet.view(22.0, corner.y);
        p.text(at - vec2(0.0, 5.0 * k), Align2::LEFT_BOTTOM, elide(ui, name, font.clone(), room), font.clone(), TEXT);
        p.text(at + vec2(0.0, 5.0 * k), Align2::LEFT_TOP, elide(ui, value, font.clone(), room), font.clone(), MUTED);
    }

    let letter_font = din(sheet.font(12.0));
    for (i, call) in calls.iter().enumerate() {
        let lit = hot == Some(Part::Callout(i));
        let circle = sheet.view(call.circle.x, call.circle.y);
        let leader_end = if call.circle.y == call.from.y { pos2(call.circle.x - 12.0, call.circle.y) } else { pos2(call.circle.x, call.circle.y - 10.0) };
        sheet.lead([sheet.view(call.from.x, call.from.y), sheet.view(leader_end.x, leader_end.y)], lit);
        let radius = 10.0 * k;
        p.circle(circle, radius, if lit { Color32::WHITE } else { GROUND }, sheet.stroke(1.0, 1.0, lit));
        p.text(circle, Align2::CENTER_CENTER, call.letter, letter_font.clone(), if lit { Color32::BLACK } else { TEXT });
        p.text(sheet.view(call.circle.x + 16.0, call.circle.y), Align2::LEFT_CENTER, call.label, font.clone(), if lit { Color32::WHITE } else { TEXT });
    }

    p.text(sheet.view(698.0, 832.0), Align2::RIGHT_BOTTOM, format!("Kaleido {VERSION}, exploded view, not to scale"), font, MUTED);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout;
    use std::{cell::RefCell, path::PathBuf, rc::Rc};

    #[test]
    fn the_blueprints_parts_open_their_pages() {
        let state = Rc::new(RefCell::new(State::new(PathBuf::from("C:\\Clips"))));
        let (shown, mut ready) = (state.clone(), false);
        let window = Rect::from_min_size(Pos2::ZERO, layout::DESIGN);
        let mut harness = egui_kittest::Harness::builder().with_size(layout::DESIGN).build_ui(move |ui| {
            if !std::mem::replace(&mut ready, true) {
                return kit::install(ui.ctx());
            }
            let ui = &mut ui.new_child(UiBuilder::new().max_rect(window));
            show(ui, layout::body(window, Page::Home, false), &mut shown.borrow_mut());
        });
        let centre = layout::body(window, Page::Home, false).centre;
        let k = (centre.width() / VIEW_SIZE.x).min(centre.height() / VIEW_SIZE.y);
        let at = |view: Pos2| centre.center() + (view.to_vec2() - VIEW_CENTRE) * k;
        let calls = callouts();
        let cases = [
            (at(calls[0].circle), Page::Studio),
            (at(calls[1].circle), Page::Live),
            (at(calls[2].circle), Page::Library),
            (at(calls[3].circle), Page::Settings),
            (at(iso_view(W / 2.0, D / 2.0, 0.0)), Page::Library),
            (at(iso_view(W / 2.0, D / 2.0, RISE * 2.0)), Page::Studio),
            (at(iso_view(W / 2.0, D / 2.0, RISE * 3.0)), Page::Live),
        ];
        harness.run_steps(2);
        for (point, page) in cases {
            state.borrow_mut().page = Page::Home;
            harness.hover_at(point);
            harness.drag_at(point);
            harness.drop_at(point);
            harness.run_steps(2);
            assert_eq!(state.borrow().page, page, "a click at {point:?}");
        }
    }
}
