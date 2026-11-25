//! The library: every saved file as a card with its thumbnail, a search box and
//! two filters above them, and the picked file's details on the right. A video
//! can be opened in the trim view, which takes the cards' place.
use crate::{
    kit::*,
    state::{Action, Ask, FileKind, Item, State},
    win,
};
use eframe::egui::*;
use kaleido_engine::{Info, Viewer};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender, channel},
    time::{Duration, SystemTime},
};

/// A picture: width, height and RGBA pixels.
type Picture = (usize, usize, Vec<u8>);

/// What the reader thread got out of a file.
pub enum Found {
    /// What it holds, and its bookmarks.
    Info(Option<Info>, Vec<Duration>),
    Thumbnail(Option<Picture>),
    /// The picture a video shows at the moment asked for. `None`: Windows cannot decode it.
    Frame(Option<Picture>),
    /// A file made from this one (a trimmed copy, a GIF) with what to say about
    /// it, or why there is none, in words for the user.
    Made(Result<(PathBuf, &'static str), String>),
    /// The file read through: its pictures and the time of the last. Or the time at which reading stopped.
    Verified(Result<(u64, Duration), Duration>),
}

/// Asks go in; what was found comes out, with the file it is about.
pub type Reader = (Sender<Ask>, Receiver<(PathBuf, Found)>);

/// Starts the thread that reads files, so that a slow disk or a large file never
/// holds up the window. It ends when the sender is dropped. `beside` is where the
/// engine keeps each file's own thumbnail and bookmarks.
pub fn reader(beside: Option<PathBuf>, wake: impl Fn() + Send + 'static) -> Reader {
    let (ask, asked) = channel::<Ask>();
    let (tell, told) = channel();
    std::thread::spawn(move || {
        // The video open in the trim view.
        let mut viewer: Option<(PathBuf, Viewer)> = None;
        let mut waiting = VecDeque::new();
        loop {
            if waiting.is_empty() {
                match asked.recv() {
                    Ok(ask) => waiting.push_back(ask),
                    Err(_) => break,
                }
            }
            waiting.extend(asked.try_iter());
            let Some(ask) = waiting.pop_front() else { continue };
            // Of several pictures asked for while the user drags, only the newest is still wanted.
            if matches!(ask, Ask::Frame(..)) && waiting.iter().any(|later| matches!(later, Ask::Frame(..))) {
                continue;
            }
            let (path, found) = match ask {
                Ask::Info(path) => {
                    let marks = beside.as_ref().map_or(Vec::new(), |beside| kaleido_engine::marks(beside, &path));
                    (path.clone(), Found::Info(kaleido_engine::probe(&path), marks))
                }
                // The engine's own thumbnail if it kept one, else Windows'.
                Ask::Thumbnail(path) => {
                    let own = beside.as_ref().map(|beside| kaleido_engine::thumbnail_file(beside, &path)).filter(|own| own.exists());
                    let picture = own.and_then(|own| win::thumbnail(&own, 384, 216)).or_else(|| win::thumbnail(&path, 384, 216));
                    (path, Found::Thumbnail(picture))
                }
                Ask::Frame(path, at) => {
                    if viewer.as_ref().is_none_or(|(open, _)| *open != path) {
                        viewer = Viewer::open(&path).map(|viewer| (path.clone(), viewer));
                    }
                    let picture = viewer.as_mut().and_then(|(_, viewer)| viewer.frame(at));
                    (path, Found::Frame(picture))
                }
                Ask::Gif(path, from, to) => {
                    let into = unused(&path, "", "gif");
                    let done = kaleido_engine::gif(&path, from, to, &into);
                    (path, Found::Made(done.map(|()| (into, "GIF saved"))))
                }
                Ask::Shrink(path, from, to, target_bytes) => {
                    let mb = (target_bytes >> 20).max(1);
                    let into = unused(&path, &format!(" {mb}MB"), "mp4");
                    let done = kaleido_engine::shrink_video(&path, from, to, target_bytes, &into);
                    if let (Ok(()), Some(beside)) = (&done, &beside) {
                        let _ = std::fs::copy(kaleido_engine::thumbnail_file(beside, &path), kaleido_engine::thumbnail_file(beside, &into));
                    }
                    (path, Found::Made(done.map(|()| (into, "Shrunk for Discord"))))
                }
                Ask::Trim(path, from, to, marks) => {
                    let copy = unused(&path, " trim", "mp4");
                    let done = kaleido_engine::trim_with_marks(&path, from, to, &copy, &marks).map_err(|e| format!("The trimmed copy could not be saved: {}", e.message()));
                    // The copy looks like the original until it has a thumbnail of its own, and keeps shifted bookmarks.
                    if let (Ok(shifted), Some(beside)) = (&done, &beside) {
                        let _ = std::fs::copy(kaleido_engine::thumbnail_file(beside, &path), kaleido_engine::thumbnail_file(beside, &copy));
                        let ticks: Vec<i64> = shifted.iter().map(|d| (d.as_nanos() / 100) as i64).collect();
                        kaleido_engine::keep_marks(beside, &copy, &ticks);
                    }
                    (path, Found::Made(done.map(|_| (copy, "Trimmed copy saved"))))
                }
                Ask::Verify(path) => (path.clone(), Found::Verified(kaleido_engine::verify(&path))),
                Ask::Close => {
                    viewer = None;
                    continue;
                }
            };
            if tell.send((path, found)).is_err() {
                break;
            }
            wake();
        }
    });
    (ask, told)
}

/// A name beside `source` that no file has yet: its own name, then `added`
/// (such as " trim"), then the ending.
fn unused(source: &Path, added: &str, ending: &str) -> PathBuf {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let names = (1..).map(|n| if n == 1 { format!("{stem}{added}.{ending}") } else { format!("{stem}{added} ({n}).{ending}") });
    names.map(|name| source.with_file_name(name)).find(|path| !path.exists()).unwrap()
}

/// Puts what the reader has found into the state the window draws.
pub fn take(reader: &Reader, s: &mut State, ctx: &Context) {
    let texture = |name: &str, (width, height, rgba): Picture| ctx.load_texture(name, ColorImage::from_rgba_unmultiplied([width, height], &rgba), TextureOptions::LINEAR);
    for (path, found) in reader.1.try_iter() {
        match found {
            // For a file that changed or went while it was being read, the answer is stale.
            Found::Info(info, marks) => {
                if let Some(detail) = s.details.get_mut(&path) {
                    (detail.info, detail.marks) = (info, marks.iter().map(Duration::as_secs_f32).collect());
                }
            }
            Found::Thumbnail(picture) => {
                if let (Some(detail), Some(picture)) = (s.details.get_mut(&path), picture) {
                    detail.thumb = Some(texture("thumbnail", picture));
                }
            }
            Found::Frame(picture) => {
                let Some(trim) = s.trim.as_mut().filter(|trim| trim.path == path) else { continue };
                match picture {
                    Some(picture) => trim.frame = Some(texture("frame", picture)),
                    // No picture at the first try: Windows cannot decode this video.
                    None => trim.viewable = trim.frame.is_some(),
                }
            }
            Found::Made(Ok((copy, saved))) => {
                s.say(saved, false);
                s.end_trim();
                s.scan();
                s.selected = Some(copy);
            }
            Found::Verified(Ok((pictures, last))) => s.say(format!("The file is whole: {pictures} pictures, {} long", mmss(last.as_secs() as u32)), false),
            Found::Verified(Err(at)) => s.say(format!("The file is damaged: it cannot be read past {}", mmss(at.as_secs() as u32)), true),
            Found::Made(Err(why)) => {
                s.say(why, true);
                if let Some(trim) = &mut s.trim {
                    trim.saving = false;
                }
            }
        }
    }
}

pub fn show(ui: &mut Ui, main: Rect, side: Rect, s: &mut State) {
    s.read_new();
    if s.trim.is_some() {
        trim_view(ui, main, s);
    } else {
        let bar = Rect::from_min_size(main.min, vec2(main.width(), 34.0));
        toolbar(ui, bar, s);
        cards(ui, Rect::from_min_max(pos2(main.left(), bar.bottom() + GAP), main.max), s);
    }
    details(ui, side, s);
}

/// A time in a video, to a tenth of a second: "1:02.5".
fn clock(seconds: f32) -> String {
    let tenths = (seconds * 10.0).round() as u32;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// One video, large, and under it a track on which the part to keep is picked.
/// Drag either end of the red part; click or drag elsewhere to look around.
fn trim_view(ui: &mut Ui, r: Rect, s: &mut State) {
    let Some(mut trim) = s.trim.take() else { return };
    card(ui, r, PANEL);
    let inner = r.shrink(10.0);
    // Said plainly under everything, because it is not what the handles suggest.
    let note = "Space plays/pauses with audio. Save copy starts on the keyframe at or before From without re-encoding; Discord shrink re-encodes on GPU to fit the size cap.";
    ui.painter().text(pos2(inner.left() + 10.0, inner.bottom() - 8.0), Align2::LEFT_CENTER, elide(ui, note, f(12.0), inner.width() - 20.0), f(12.0), FAINT);
    let controls = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 56.0), pos2(inner.right(), inner.bottom() - 22.0));
    let track = Rect::from_min_max(pos2(inner.left() + 10.0, controls.top() - 42.0), pos2(inner.right() - 10.0, controls.top() - 8.0));
    let view = Rect::from_min_max(inner.min, pos2(inner.right(), track.top() - 4.0));
    let p = ui.painter();
    p.rect_filled(view, R - 2.0, Color32::BLACK);
    match (&trim.frame, trim.viewable) {
        (Some(texture), _) => drop(picture(ui, view.shrink(1.0), texture, R - 1.0)),
        (None, true) => drop(p.text(view.center(), Align2::CENTER_CENTER, "Reading the video", f(13.5), FAINT)),
        (None, false) => {
            let why = "Windows has no decoder for this video on this PC, so there is no picture to show. The part between the two ends is still copied exactly.";
            let text = p.layout(why.to_owned(), f(13.5), DIM, (view.width() * 0.6).min(460.0));
            p.galley(view.center() - text.size() / 2.0, text, DIM);
        }
    }
    if ui.input(|i| i.key_pressed(Key::Space)) && !ui.ctx().egui_wants_keyboard_input() {
        s.actions.push(Action::PlayToggle);
    }

    // The shortest part that can be kept.
    let least = 0.5f32.min(trim.length);
    let x = |time: f32| lerp(track.left()..=track.right(), (time / trim.length).clamp(0.0, 1.0));
    let (from_x, to_x) = (x(trim.from), x(trim.to));
    let id = ui.scope_id().with("trim-track");
    let resp = ui.interact(track.expand2(vec2(10.0, 0.0)), id, Sense::click_and_drag());
    // What a drag holds: an end of the part if it started within reach of one, else the moment shown.
    if resp.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin()).map_or(0.0, |at| at.x);
        let ends = [(1u8, (from_x - origin).abs()), (2, (to_x - origin).abs())];
        let held = ends.into_iter().filter(|(_, away)| *away <= 10.0).min_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |(end, _)| end);
        ui.data_mut(|data| data.insert_temp(id, held));
    }
    let mut sought = false;
    if let Some(pointer) = resp.interact_pointer_pos() {
        let time = ((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0) * trim.length;
        match if resp.dragged() { ui.data(|data| data.get_temp::<u8>(id)).unwrap_or(0) } else { 0 } {
            1 => (trim.from, trim.at) = (time.min(trim.to - least), time.min(trim.to - least)),
            2 => (trim.to, trim.at) = (time.max(trim.from + least), time.max(trim.from + least)),
            _ => trim.at = time,
        }
        sought = true;
    }
    let x = |time: f32| lerp(track.left()..=track.right(), (time / trim.length).clamp(0.0, 1.0));
    let y = track.center().y;
    p.hline(track.x_range(), y, Stroke::new(2.0, SUNK));
    p.hline(x(trim.from)..=x(trim.to), y, Stroke::new(2.0, LIT));
    for &mark in &trim.marks {
        p.vline(x(mark), (y - 12.0)..=(y - 5.0), Stroke::new(1.5, TEXT));
    }
    for end in [trim.from, trim.to] {
        p.rect_filled(Rect::from_center_size(pos2(x(end), y), vec2(4.0, 20.0)), 1.0, TEXT);
    }
    p.circle_filled(pos2(x(trim.at), y), 5.5, Color32::BLACK);
    p.circle_filled(pos2(x(trim.at), y), 4.0, TEXT);

    let mut row = Row(controls);
    let save = if trim.saving { "Saving" } else { "Save copy" };
    let part = (Duration::from_secs_f32(trim.from), Duration::from_secs_f32(trim.to));
    if button(ui, row.right(button_w(ui, ico::CUT, save, false)), "trim-save", ico::CUT, save, false, Kind::Plain).on_hover_text("The part between the two ends as a video, every sound track kept").clicked() && !trim.saving {
        trim.saving = true;
        let marks: Vec<Duration> = trim.marks.iter().map(|&secs| Duration::from_secs_f32(secs.max(0.0))).collect();
        s.actions.push(Action::Ask(Ask::Trim(trim.path.clone(), part.0, part.1, marks)));
    }
    // Quick Discord target-size shrink (10 MB, 25 MB, 50 MB).
    for (mb, label) in [(50u64, "50 MB"), (25, "25 MB"), (10, "10 MB")] {
        if button(ui, row.right(button_w(ui, "", label, false)), ("trim-shrink", mb), "", label, false, Kind::Plain).on_hover_text(format!("Shrink selection on GPU to fit under {mb} MB for Discord")).clicked() && !trim.saving {
            trim.saving = true;
            s.say(format!("Shrinking selection to fit under {mb} MB…"), false);
            s.actions.push(Action::Ask(Ask::Shrink(trim.path.clone(), part.0, part.1, mb << 20)));
        }
    }
    // A GIF is for short moments: it has no sound, 15 pictures a second, and grows fast.
    if button(ui, row.right(button_w(ui, "", "GIF", false)), "trim-gif", "", "GIF", false, Kind::Plain).on_hover_text("The part between the two ends as a GIF: no sound, 480 pixels at most, 30 seconds at most").clicked() && !trim.saving {
        if trim.to - trim.from > 30.0 {
            s.say("A GIF can be 30 seconds at most: bring the two ends closer together", true);
        } else {
            trim.saving = true;
            s.actions.push(Action::Ask(Ask::Gif(trim.path.clone(), part.0, part.1)));
        }
    }
    let cancel = button(ui, row.right(button_w(ui, "", "Close", false)), "trim-cancel", "", "Close", false, Kind::Ghost).clicked();

    let play_ico = if trim.playing { ico::PAUSE } else { ico::PLAY };
    if icon_button(ui, row.left(34.0), "trim-play", play_ico).on_hover_text("Play / Pause (Space)").clicked() {
        s.actions.push(Action::PlayToggle);
    }
    if icon_button(ui, row.left(34.0), "trim-mute", ico::VOLUME).on_hover_text(if trim.muted { "Unmute audio" } else { "Mute audio" }).clicked() {
        s.actions.push(Action::PlayMute);
    }
    if trim.track_names.len() > 1 {
        let refs: Vec<&str> = trim.track_names.iter().map(String::as_str).collect();
        let w = (row.0.width() * 0.36).clamp(96.0, 150.0);
        if let Some(i) = dropdown(ui, row.left(w), "trim-track", &refs, trim.track.min(refs.len() - 1)) {
            s.actions.push(Action::PlayTrack(i));
        }
    }
    let mut left = row.0.left() + 8.0;
    for (label, time) in [("At", trim.at), ("Keeps", trim.to - trim.from)] {
        if left + 80.0 > row.0.right() {
            break;
        }
        p.text(pos2(left, controls.center().y), Align2::LEFT_CENTER, label, f(12.0), DIM);
        left += text_w(ui, label, f(12.0)) + 6.0;
        left = digits(ui, pos2(left, controls.center().y), Align2::LEFT_CENTER, &clock(time), 2.0, TEXT).right() + 14.0;
    }

    if sought {
        trim.asked = trim.at;
        s.actions.push(Action::PlaySeek(Duration::from_secs_f32(trim.at)));
    } else if !trim.playing && trim.viewable && (trim.at - trim.asked).abs() > 0.004 {
        trim.asked = trim.at;
        s.actions.push(Action::Ask(Ask::Frame(trim.path.clone(), Duration::from_secs_f32(trim.at))));
    }
    s.trim = Some(trim);
    if cancel {
        s.end_trim();
    }
}
fn toolbar(ui: &mut Ui, r: Rect, s: &mut State) {
    let mut row = Row(r);
    let lengths = ["Any length", "Under 30 s", "30 s to 5 min", "Over 5 min"];
    if let Some(i) = dropdown(ui, row.right(150.0), "length", &lengths, s.length) {
        s.length = i;
    }
    let kinds = ["All", "Clips", "Recordings", "Screenshots", "Favorites"];
    if let Some(i) = segmented(ui, row.right(seg_w(ui, &kinds)), "kind", &kinds, s.filter) {
        s.filter = i;
    }
    let well = row.0;
    card(ui, well, SUNK);
    ui.painter().text(well.left_center() + vec2(13.0, 0.0), Align2::LEFT_CENTER, ico::SEARCH, icon(13.0), FAINT);
    let field = Rect::from_min_max(pos2(well.left() + 36.0, well.top()), pos2(well.right() - 8.0, well.bottom()));
    let mut line = ui.new_child(UiBuilder::new().max_rect(field).layout(Layout::left_to_right(Align::Center)));
    line.visuals_mut().selection.bg_fill = RAISED;
    line.add(TextEdit::singleline(&mut s.search).hint_text("Search: name, game, date, 1080p, HEVC").frame(Frame::NONE).desired_width(field.width()).font(f(13.5)).text_color(TEXT));
}

/// "3 min ago", from a file's time.
pub fn ago(time: SystemTime) -> String {
    match time.elapsed().map_or(0, |d| d.as_secs()) {
        s if s < 60 => "Just now".to_owned(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3600),
        s => format!("{} d ago", s / 86_400),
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

/// The file's thumbnail in `r`, or a glyph for its kind while Windows has none.
fn thumbnail(ui: &Ui, r: Rect, s: &mut State, item: &Item) {
    ui.painter().rect_filled(r, R - 4.0, Color32::BLACK);
    match s.thumbnail(&item.path) {
        Some(texture) => drop(picture(ui, r, &texture, R - 4.0)),
        None => drop(ui.painter().text(r.center(), Align2::CENTER_CENTER, if item.kind == FileKind::Screenshot { ico::CAMERA } else { ico::VIDEO }, icon(22.0), FAINT)),
    }
}

/// The files that pass the filters, newest first, in as many columns as fit.
/// Only the rows on screen are drawn, so only their thumbnails are read.
fn cards(ui: &mut Ui, r: Rect, s: &mut State) {
    let shown = s.shown();
    if shown.is_empty() {
        card(ui, r, PANEL);
        let why = if s.items.is_empty() { "Nothing saved yet" } else { "No file matches" };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, why, f(13.5), FAINT);
        return;
    }
    let columns = ((r.width() + GAP) / 228.0).floor().max(1.0) as usize;
    let w = ((r.width() - GAP * (columns - 1) as f32) / columns as f32).floor();
    let h = ((w - 8.0) * 9.0 / 16.0).round() + 54.0;
    let mut child = ui.new_child(UiBuilder::new().max_rect(r));
    child.spacing_mut().item_spacing.y = GAP;
    let faded = ScrollArea::vertical().auto_shrink(false).show_rows(&mut child, h, shown.len().div_ceil(columns), |ui, rows| {
        for row in rows {
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            for (column, &i) in shown[row * columns..].iter().take(columns).enumerate() {
                file_card(ui, Rect::from_min_size(pos2(line.left() + (w + GAP) * column as f32, line.top()), vec2(w, h)), s, i);
            }
        }
    });
    fade_scroll(child.painter(), &faded, BG);
}

/// One file: a click picks it, a double click plays it, the star keeps it.
fn file_card(ui: &Ui, r: Rect, s: &mut State, i: usize) {
    let item = s.items[i].clone();
    let resp = ui.interact(r, ui.scope_id().with(("file", i)), Sense::click());
    let picked = s.selected.as_ref() == Some(&item.path) || s.also.contains(&item.path);
    let over = ui.rect_contains_pointer(r);
    card(ui, r, if over || picked { RAISED } else { PANEL });
    let p = ui.painter();
    if picked {
        p.rect_stroke(r, R, Stroke::new(1.0, LIT), StrokeKind::Inside);
    }
    let pic = Rect::from_min_size(r.min + vec2(4.0, 4.0), vec2(r.width() - 8.0, ((r.width() - 8.0) * 9.0 / 16.0).round()));
    thumbnail(ui, pic, s, &item);

    let info = s.details.get(&item.path).and_then(|detail| detail.info.clone());
    if let Some(length) = info.as_ref().map(|info| info.length).filter(|length| !length.is_zero()) {
        let text = mmss(length.as_secs() as u32);
        let w = text_w(ui, &text, sb(11.0)) + 10.0;
        let tag = Rect::from_min_size(pic.right_bottom() - vec2(w + 5.0, 23.0), vec2(w, 18.0));
        p.rect_filled(tag, 3.0, Color32::from_black_alpha(190));
        p.text(tag.center() - vec2(0.0, 0.5), Align2::CENTER_CENTER, text, sb(11.0), TEXT);
    }
    let favorite = s.favorites.contains(&item.path);
    if favorite || over {
        let star = Rect::from_min_size(pos2(pic.right() - 31.0, pic.top() + 5.0), vec2(26.0, 26.0));
        let hit = ui.interact(star, ui.scope_id().with(("star", i)), Sense::click());
        p.rect_filled(star, 3.0, Color32::from_black_alpha(190));
        p.text(star.center(), Align2::CENTER_CENTER, if favorite { ico::STAR_FILL } else { ico::STAR }, icon(13.0), if favorite || hit.hovered() { TEXT } else { DIM });
        if hit.on_hover_text(if favorite { "Remove from favorites" } else { "Add to favorites" }).clicked() {
            s.favor(&item.path);
        }
    }
    if over {
        let add = Rect::from_min_size(pos2(pic.right() - 61.0, pic.top() + 5.0), vec2(26.0, 26.0));
        let hit = ui.interact(add, ui.scope_id().with(("suite-open", i)), Sense::click());
        p.rect_filled(add, 3.0, Color32::from_black_alpha(190));
        p.text(add.center(), Align2::CENTER_CENTER, ico::PLUS, icon(13.0), if hit.hovered() { TEXT } else { DIM });
        if hit.on_hover_text("Open in Kaleido Suite").clicked() {
            s.actions.push(Action::OpenInSuite(vec![item.path.clone()]));
        }
    }

    let (x, y) = (r.left() + 8.0, pic.bottom());
    p.text(pos2(x, y + 17.0), Align2::LEFT_CENTER, elide(ui, &item.title(), sb(13.0), r.width() - 16.0), sb(13.0), TEXT);
    // "1080p60" for a video, "1920×1080" for a picture.
    let held = info.filter(|info| info.size.1 > 0).map_or(String::new(), |info| if info.fps > 0.0 { format!("{}p{:.0}", info.size.1, info.fps) } else { format!("{}×{}", info.size.0, info.size.1) });
    p.text(pos2(r.right() - 8.0, y + 36.0), Align2::RIGHT_CENTER, &held, f(12.0), FAINT);
    let when = elide(ui, &format!("{} · {}", ago(item.modified), size(item.bytes)), f(12.0), r.width() - 24.0 - text_w(ui, &held, f(12.0)));
    p.text(pos2(x, y + 36.0), Align2::LEFT_CENTER, when, f(12.0), DIM);

    if resp.double_clicked() {
        s.actions.push(Action::Open(item.path));
    } else if resp.clicked() {
        s.pick(&item.path, ui.input(|i| i.modifiers.command));
    }
}

/// The picked file: what it holds, and what can be done with it. Under it, how
/// much room the library takes and how much the drive has left.
fn details(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let inner = r.shrink(10.0);
    let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 36.0), inner.max);
    let open_w = button_w(ui, "", "Open folder", false);
    let open = Rect::from_min_max(pos2(foot.right() - open_w, foot.bottom() - 30.0), foot.max);
    if button(ui, open, "open-folder", "", "Open folder", false, Kind::Ghost).clicked() {
        s.actions.push(Action::Open(s.folder.clone()));
    }
    let p = ui.painter();
    p.hline(inner.x_range(), foot.top(), Stroke::new(1.0, LINE));
    let total = size(s.items.iter().map(|item| item.bytes).sum());
    let room = format!("{} files · {total}{}", s.items.len(), s.free.map_or(String::new(), |free| format!(" · {} free", size(free))));
    p.text(pos2(foot.left() + 2.0, open.center().y), Align2::LEFT_CENTER, elide(ui, &room, f(12.0), open.left() - foot.left() - 10.0), f(12.0), DIM);

    if !s.also.is_empty() {
        return several(ui, inner, s);
    }
    let picked = s.selected.as_ref().and_then(|path| s.items.iter().find(|item| &item.path == path)).cloned();
    let Some(item) = picked else {
        p.text(pos2(inner.center().x, (inner.top() + foot.top()) / 2.0 - 10.0), Align2::CENTER_CENTER, "Pick a file to see what it holds", f(13.5), FAINT);
        p.text(pos2(inner.center().x, (inner.top() + foot.top()) / 2.0 + 12.0), Align2::CENTER_CENTER, "Ctrl and a click picks several", f(12.0), FAINT);
        return;
    };
    let pic = Rect::from_min_size(inner.min, vec2(inner.width(), (inner.width() * 9.0 / 16.0).round()));
    thumbnail(ui, pic, s, &item);
    let name = p.layout(item.path.file_name().map_or(String::new(), |name| name.to_string_lossy().into_owned()), sb(14.5), TEXT, inner.width());
    let mut y = pic.bottom() + 12.0;
    let name_h = name.size().y;
    p.galley(pos2(inner.left(), y), name, TEXT);
    y += name_h + 10.0;

    let (year, month, day, hour, minute) = win::local(item.modified);
    let kind = match item.kind {
        FileKind::Clip => "Clip",
        FileKind::Recording => "Recording",
        FileKind::Screenshot if item.path.extension().is_some_and(|ending| ending == "gif") => "GIF",
        FileKind::Screenshot => "Screenshot",
    };
    let mut rows = vec![
        ("Kind", kind.to_owned()),
        ("Made in", if item.app.is_empty() { "-".to_owned() } else { item.app.clone() }),
        ("Saved", format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")),
        ("Size", size(item.bytes)),
    ];
    if let Some(info) = s.details.get(&item.path).and_then(|detail| detail.info.as_ref()) {
        if !info.length.is_zero() {
            rows.push(("Length", mmss(info.length.as_secs() as u32)));
        }
        rows.push(("Picture", format!("{}×{}", info.size.0, info.size.1)));
        if info.fps > 0.0 {
            rows.push(("Frame rate", format!("{:.0} fps", info.fps)));
        }
        if !info.codec.is_empty() {
            rows.push(("Format", info.codec.clone()));
        }
        if item.kind != FileKind::Screenshot {
            rows.push(("Audio tracks", info.audio_tracks.to_string()));
        }
    }
    if let Some(marks) = s.details.get(&item.path).map(|detail| detail.marks.len()).filter(|&marks| marks > 0) {
        rows.push(("Bookmarks", marks.to_string()));
    }
    for (key, value) in &rows {
        kv(ui, Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), 22.0)), key, &elide(ui, value, mono(12.0), inner.width() - 110.0));
        y += 22.0;
    }

    // The user's own words for the file. Searching finds them.
    let well = Rect::from_min_size(pos2(inner.left(), y + 8.0), vec2(inner.width(), 34.0));
    card(ui, well, SUNK);
    let field = well.shrink2(vec2(12.0, 0.0));
    let mut line = ui.new_child(UiBuilder::new().max_rect(field).layout(Layout::left_to_right(Align::Center)));
    line.visuals_mut().selection.bg_fill = RAISED;
    let typed = line.add(TextEdit::singleline(s.tags.entry(item.path.clone()).or_default()).hint_text("Tags: your own words, to search for").frame(Frame::NONE).desired_width(field.width()).font(f(13.5)).text_color(TEXT));
    if typed.lost_focus() {
        s.changed = true;
    }
    y = well.bottom();
    let mut row = Row(Rect::from_min_size(pos2(inner.left(), y + 10.0), vec2(inner.width(), 34.0)));
    let detail = s.details.get(&item.path);
    let trimmable = detail.and_then(|detail| detail.info.as_ref()).is_some_and(|info| info.length.as_secs_f32() >= 1.0) && item.kind != FileKind::Screenshot;
    let play = if item.kind == FileKind::Screenshot { "Open" } else { "Play" };
    if button(ui, row.left(button_w(ui, ico::PLAY, play, false)), "play", ico::PLAY, play, false, Kind::Plain).clicked() {
        if trimmable {
            s.end_trim();
            s.start_trim(&item.path);
            s.actions.push(Action::PlayToggle);
        } else {
            s.actions.push(Action::Open(item.path.clone()));
        }
    }
    if trimmable && button(ui, row.left(button_w(ui, ico::CUT, "Trim", false)), "trim", ico::CUT, "Trim", false, Kind::Plain).clicked() {
        s.end_trim();
        s.start_trim(&item.path);
    }
    if icon_button(ui, row.right(34.0), "copy-clip", ico::COPY).on_hover_text(if item.kind == FileKind::Screenshot { "Copy image to clipboard" } else { "Copy file to clipboard (Ctrl+V into Discord)" }).clicked() {
        s.actions.push(Action::CopyClipboard(vec![item.path.clone()]));
    }
    if item.kind != FileKind::Screenshot && icon_button(ui, row.right(34.0), "verify", ico::CHECK).on_hover_text("Check that the file is whole").clicked() {
        s.say("Reading the file through", false);
        s.actions.push(Action::Ask(Ask::Verify(item.path.clone())));
    }
    if icon_button(ui, row.right(34.0), "reveal", ico::FOLDER).on_hover_text("Show in folder").clicked() {
        s.actions.push(Action::Reveal(item.path.clone()));
    }
    if icon_button(ui, row.right(34.0), "delete", ico::DELETE).on_hover_text("Move to the Recycle Bin").clicked() {
        s.actions.push(Action::Delete(item.path.clone()));
    }
    let favorite = s.favorites.contains(&item.path);
    if icon_button(ui, row.right(34.0), "favorite", if favorite { ico::STAR_FILL } else { ico::STAR }).on_hover_text(if favorite { "Remove from favorites" } else { "Add to favorites" }).clicked() {
        s.favor(&item.path);
    }
    let suite_row = Rect::from_min_size(pos2(inner.left(), row.0.bottom() + 8.0), vec2(inner.width(), 32.0));
    if button(ui, suite_row, "details-open-suite", ico::FILM, "Open in Kaleido Suite", false, Kind::Plain).clicked() {
        s.actions.push(Action::OpenInSuite(vec![item.path.clone()]));
    }
    if trimmable {
        let len = s.details.get(&item.path).and_then(|d| d.info.as_ref()).map_or(Duration::ZERO, |i| i.length);
        let shrink_y = suite_row.bottom() + 8.0;
        if shrink_y + 32.0 < foot.top() - 6.0 {
            let bw = (inner.width() - GAP * 2.0) / 3.0;
            for (i, mb) in [10u64, 25, 50].into_iter().enumerate() {
                let r = Rect::from_min_size(pos2(inner.left() + i as f32 * (bw + GAP), shrink_y), vec2(bw, 30.0));
                if button(ui, r, ("detail-shrink", mb), "", &format!("Discord {mb}MB"), false, Kind::Plain).on_hover_text(format!("Shrink whole video on GPU to fit under {mb} MB")).clicked() {
                    s.say(format!("Shrinking to fit under {mb} MB…"), false);
                    s.actions.push(Action::Ask(Ask::Shrink(item.path.clone(), Duration::ZERO, len, mb << 20)));
                }
            }
        }
        let marks = s.details.get(&item.path).map(|d| d.marks.clone()).unwrap_or_default();
        let fps = s.details.get(&item.path).and_then(|d| d.info.as_ref()).map_or(60.0, |i| i.fps);
        let edl_y = shrink_y + 38.0;
        if !marks.is_empty() && edl_y + 30.0 < foot.top() - 6.0 {
            let label = format!("Export {} bookmark{} (.edl)", marks.len(), if marks.len() == 1 { "" } else { "s" });
            let r = Rect::from_min_size(pos2(inner.left(), edl_y), vec2(inner.width(), 30.0));
            if button(ui, r, "detail-edl", ico::BOOKMARK, &label, false, Kind::Plain).on_hover_text("Write a CMX 3600 .edl marker file beside this video for Resolve or Premiere").clicked() {
                s.actions.push(Action::ExportEdl(item.path.clone(), fps, marks));
            }
        }
    }
}

/// Several files picked: how many and how much, and what can be done to all of them.
fn several(ui: &mut Ui, inner: Rect, s: &mut State) {
    let files = s.picked_files();
    let bytes: u64 = s.items.iter().filter(|item| files.contains(&item.path)).map(|item| item.bytes).sum();
    let p = ui.painter();
    p.text(inner.left_top() + vec2(2.0, 8.0), Align2::LEFT_TOP, format!("{} files picked", files.len()), sb(16.0), TEXT);
    p.text(inner.left_top() + vec2(2.0, 34.0), Align2::LEFT_TOP, format!("{} in all. Ctrl and a click adds or removes one", size(bytes)), f(12.5), DIM);
    let all_favorites = files.iter().all(|file| s.favorites.contains(file));
    let favorite = if all_favorites { "Remove from favorites" } else { "Add to favorites" };
    let mut y = inner.top() + 70.0;
    let mut wide = |ui: &Ui, salt: &'static str, glyph: &str, label: &str| {
        let r = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), 36.0));
        y += 36.0 + GAP;
        button(ui, r, salt, glyph, label, false, Kind::Plain).clicked()
    };
    if wide(ui, "many-favorite", ico::STAR, favorite) {
        for file in &files {
            if s.favorites.contains(file) == all_favorites {
                s.favor(file);
            }
        }
    }
    if wide(ui, "many-suite", ico::FILM, "Open all in Kaleido Suite") {
        s.actions.push(Action::OpenInSuite(files.clone()));
    }
    if wide(ui, "many-clipboard", ico::COPY, "Copy to clipboard") {
        s.actions.push(Action::CopyClipboard(files.clone()));
    }
    if wide(ui, "many-copy", ico::FOLDER, "Copy to a folder") {
        s.actions.push(Action::CopyOut(files.clone()));
    }
    if wide(ui, "many-delete", ico::DELETE, "Move to the Recycle Bin") {
        s.actions.push(Action::DeleteMany(files.clone()));
    }
    if wide(ui, "many-none", "", "Pick none") {
        (s.selected, s.also) = (None, Default::default());
    }
}