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
    /// Fast hover-scrub preview frame for a library card.
    HoverFrame(Option<Picture>),
    /// A file made from this one (a trimmed copy, a GIF) with what to say about
    /// it, or why there is none, in words for the user.
    Made(Result<(PathBuf, &'static str), String>),
    /// The file read through: its pictures and the time of the last. Or the time at which reading stopped.
    Verified(Result<(u64, Duration), Duration>),
    /// Recognized text extracted from a saved screenshot via Windows OCR.
    Ocr(Result<String, String>),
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
        // The video open in the trim view, and a lightweight 384×216 reader for card hover-scrubbing.
        let mut viewer: Option<(PathBuf, Viewer)> = None;
        let mut hover_viewer: Option<(PathBuf, Viewer)> = None;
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
            // Of several pictures asked for while the user drags or scrubs, only the newest is still wanted.
            if matches!(ask, Ask::Frame(..)) && waiting.iter().any(|later| matches!(later, Ask::Frame(..))) {
                continue;
            }
            if matches!(ask, Ask::HoverFrame(..)) && waiting.iter().any(|later| matches!(later, Ask::HoverFrame(..))) {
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
                Ask::HoverFrame(path, at) => {
                    if hover_viewer.as_ref().is_none_or(|(open, _)| *open != path) {
                        hover_viewer = Viewer::open_within(&path, (384, 216)).map(|viewer| (path.clone(), viewer));
                    }
                    let picture = hover_viewer.as_mut().and_then(|(_, viewer)| viewer.frame_mode(at, false));
                    (path, Found::HoverFrame(picture))
                }
                Ask::Gif(path, from, to) => {
                    let into = unused(&path, "", "gif");
                    let done = kaleido_engine::gif(&path, from, to, &into);
                    (path, Found::Made(done.map(|()| (into, "GIF saved"))))
                }
                Ask::Webm(path, from, to) => {
                    let into = unused(&path, "", "webm");
                    let done = kaleido_engine::webm(&path, from, to, &into);
                    if let (Ok(()), Some(beside)) = (&done, &beside) {
                        let _ = std::fs::copy(kaleido_engine::thumbnail_file(beside, &path), kaleido_engine::thumbnail_file(beside, &into));
                    }
                    (path, Found::Made(done.map(|()| (into, "WebM saved"))))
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
                Ask::Ocr(path) => (path.clone(), Found::Ocr(kaleido_engine::recognize_file(&path))),
                Ask::Close => {
                    viewer = None;
                    hover_viewer = None;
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
            Found::HoverFrame(picture) => {
                if let (Some((hp, _, _, tex)), Some(picture)) = (&mut s.hover_scrub, picture) {
                    if *hp == path {
                        *tex = Some(texture("hover-frame", picture));
                    }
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
            Found::Ocr(Ok(text)) => {
                if text.is_empty() {
                    s.say("No text was recognized in this screenshot", true);
                } else if win::copy_text_to_clipboard(&text) {
                    s.say(format!("Copied {} characters to clipboard", text.chars().count()), false);
                } else {
                    s.say("Could not copy recognized text to clipboard", true);
                }
            }
            Found::Ocr(Err(why)) => s.say(why, true),
            Found::Made(Err(why)) => {
                s.say(why, true);
                if let Some(trim) = &mut s.trim {
                    trim.saving = false;
                }
            }
        }
    }
}

/// The Library page, until it is built to variant F: the files across the page,
/// and the one picked in a panel on the right.
pub fn show(ui: &mut Ui, body: crate::layout::Body, s: &mut State) {
    let r = body.whole();
    let side_w = (r.width() * 0.3).clamp(330.0, 430.0);
    let side = Rect::from_min_max(pos2(r.right() - side_w, r.top()), r.max);
    let main = Rect::from_min_max(r.min, pos2(side.left() - crate::wall::GAP, r.bottom()));
    s.read_new();
    if s.trim.is_some() {
        trim_view(ui, main, s);
    } else {
        let bar = Rect::from_min_size(main.min, vec2(main.width(), 34.0));
        toolbar(ui, bar, s);
        let mut top = bar.bottom() + GAP;
        let cols = s.collections();
        if !cols.is_empty() || s.duplicates_only {
            let strip = Rect::from_min_size(pos2(main.left(), top), vec2(main.width(), 28.0));
            collections_strip(ui, strip, s, &cols);
            top = strip.bottom() + GAP;
        }
        cards(ui, Rect::from_min_max(pos2(main.left(), top), main.max), s);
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
    if button(ui, row.right(button_w(ui, "", "WebM", false)), "trim-webm", "", "WebM", false, Kind::Plain).on_hover_text("Export the selection as an AV1 WebM video (requires hardware AV1 encoder)").clicked() && !trim.saving {
        trim.saving = true;
        s.say("Exporting AV1 WebM…", false);
        s.actions.push(Action::Ask(Ask::Webm(trim.path.clone(), part.0, part.1)));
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
    let dup_count: usize = s.duplicate_groups.iter().map(|g| g.len().saturating_sub(1)).sum();
    if dup_count > 0 || s.duplicates_only {
        let label = format!("Duplicates ({dup_count})");
        let w = button_w(ui, "", &label, false);
        if button(ui, row.right(w), "dup-toggle", "", &label, s.duplicates_only, Kind::Plain).on_hover_text("Show exact duplicate files (same size and content hash)").clicked() {
            s.duplicates_only = !s.duplicates_only;
        }
    }
    let formats = ["Any format", "2160p", "1440p", "1080p", "720p", "60+ fps", "H.264", "HEVC", "AV1"];
    if let Some(i) = dropdown(ui, row.right(124.0), "format-filter", &formats, s.format_filter) {
        s.format_filter = i;
    }
    let lengths = ["Any length", "Under 30 s", "30 s to 5 min", "Over 5 min"];
    if let Some(i) = dropdown(ui, row.right(134.0), "length", &lengths, s.length) {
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
    line.add(TextEdit::singleline(&mut s.search).hint_text("Search: name, game, date, tag").frame(Frame::NONE).desired_width(field.width()).font(f(13.5)).text_color(TEXT));
}

/// Horizontal collection tag strip and duplicate batch-select helper.
fn collections_strip(ui: &mut Ui, r: Rect, s: &mut State, cols: &[(String, usize)]) {
    let mut x = r.left();
    let right_limit = if s.duplicates_only && !s.duplicate_groups.is_empty() {
        let label = "Select redundant copies";
        let bw = button_w(ui, "", label, false);
        let br = Rect::from_min_size(pos2(r.right() - bw, r.top()), vec2(bw, r.height()));
        if button(ui, br, "dup-select-extras", "", label, false, Kind::Plain).on_hover_text("Select every older duplicate copy so you can delete them in one click").clicked() {
            let extras: Vec<PathBuf> = s.duplicate_groups.iter().flat_map(|g| g.iter().skip(1).cloned()).collect();
            if let Some((first, rest)) = extras.split_first() {
                s.selected = Some(first.clone());
                s.also = rest.iter().cloned().collect();
            }
        }
        br.left() - GAP
    } else {
        r.right()
    };
    if cols.is_empty() {
        return;
    }
    let all_w = button_w(ui, "", "All tags", false);
    if x + all_w <= right_limit {
        let br = Rect::from_min_size(pos2(x, r.top()), vec2(all_w, r.height()));
        if button(ui, br, "col-all", "", "All tags", s.collection.is_none(), Kind::Ghost).clicked() {
            s.collection = None;
        }
        x += all_w + 6.0;
    }
    for (ci, (name, count)) in cols.iter().enumerate() {
        let label = format!("{name} ({count})");
        let w = button_w(ui, "", &label, false);
        if x + w > right_limit {
            break;
        }
        let active = s.collection.as_ref().is_some_and(|c| c.eq_ignore_ascii_case(name));
        let br = Rect::from_min_size(pos2(x, r.top()), vec2(w, r.height()));
        if button(ui, br, ("col", ci), "", &label, active, Kind::Plain).clicked() {
            s.collection = if active { None } else { Some(name.clone()) };
        }
        x += w + 6.0;
    }
}

/// Fast deterministic 64-bit FNV-1a fingerprint over a file's byte length, first 16 KiB, and last 16 KiB.
fn file_fingerprint(path: &Path, bytes: u64) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut hash = 0xcbf2_9ce4_8422_2325u64 ^ bytes;
    let mut mix = |buf: &[u8]| {
        for &b in buf {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
    };
    let mut buf = [0u8; 16_384];
    let head = f.read(&mut buf).ok()?;
    mix(&buf[..head]);
    if bytes > 16_384 {
        let tail_start = bytes.saturating_sub(16_384);
        if f.seek(SeekFrom::Start(tail_start)).is_ok() {
            if let Ok(tail) = f.read(&mut buf) {
                mix(&buf[..tail]);
            }
        }
    }
    Some(hash)
}

/// Detects exact duplicate files in `items` (matching non-zero byte length and head+tail content hash).
/// Each returned group contains 2 or more paths in `items` order (newest first).
pub fn find_duplicates(items: &[Item]) -> Vec<Vec<PathBuf>> {
    let mut by_size: std::collections::HashMap<u64, Vec<&Item>> = std::collections::HashMap::new();
    for item in items {
        if item.bytes > 0 {
            by_size.entry(item.bytes).or_default().push(item);
        }
    }
    let mut groups = Vec::new();
    for (bytes, group) in by_size {
        if group.len() < 2 {
            continue;
        }
        let mut by_hash: std::collections::HashMap<u64, Vec<PathBuf>> = std::collections::HashMap::new();
        for item in group {
            if let Some(h) = file_fingerprint(&item.path, bytes) {
                by_hash.entry(h).or_default().push(item.path.clone());
            }
        }
        for paths in by_hash.into_values() {
            if paths.len() >= 2 {
                groups.push(paths);
            }
        }
    }
    groups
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

/// One logical capture session shown as a single library card (holding 1 or more synced angles).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Session {
    primary: usize,
    angles: Vec<usize>,
    day: (u16, u16, u16),
}

/// Session grouping key for multi-source saves sharing a Kaleido timestamp stem
/// (e.g. `"Starfall Clip 2026-11-14 20-15-02"` and `"... · Display 2"`).
fn session_key(item: &Item) -> Option<(String, String, u8)> {
    let at = crate::state::stamp(&item.name)?;
    let end = at + crate::state::STAMP_LEN;
    let after = &item.name[end..];
    let base = match after.split_once(" · ") {
        Some((prefix, _)) => format!("{}{prefix}", &item.name[..end]),
        None => item.name.clone(),
    };
    let kind = match item.kind {
        FileKind::Recording => 0,
        FileKind::Clip => 1,
        FileKind::Screenshot => 2,
    };
    Some((item.app.to_lowercase(), base.to_lowercase(), kind))
}

/// Short angle name for an item inside a multi-source session (`"Main"`, `"Display 2"`, etc.).
fn angle_label(item: &Item) -> String {
    let Some(at) = crate::state::stamp(&item.name) else { return "Main".to_owned() };
    let after = &item.name[at + crate::state::STAMP_LEN..];
    match after.split_once(" · ") {
        Some((_, label)) if !label.trim().is_empty() => label.trim().to_owned(),
        _ => "Main".to_owned(),
    }
}

/// Groups multi-source files sharing a Kaleido timestamp stem into single sessions,
/// keeping the newest-first ordering and preferring the main angle as `primary`.
fn group_sessions(items: &[Item], shown: &[usize]) -> Vec<Session> {
    let mut sessions: Vec<Session> = Vec::new();
    let mut keys: std::collections::HashMap<(String, String, u8), usize> = std::collections::HashMap::new();
    for &i in shown {
        let item = &items[i];
        let (y, m, d, ..) = win::local(item.modified);
        if let Some(key) = session_key(item) {
            if let Some(&pos) = keys.get(&key) {
                let s = &mut sessions[pos];
                let is_main = angle_label(item) == "Main";
                if is_main && angle_label(&items[s.primary]) != "Main" {
                    s.primary = i;
                }
                s.angles.push(i);
                continue;
            }
            keys.insert(key, sessions.len());
        }
        sessions.push(Session { primary: i, angles: vec![i], day: (y, m, d) });
    }
    sessions
}

/// Human-friendly section header for a local calendar day relative to `today`.
fn day_label(day: (u16, u16, u16), today: (u16, u16, u16), yesterday: (u16, u16, u16)) -> String {
    if day == today {
        "Today".to_owned()
    } else if day == yesterday {
        "Yesterday".to_owned()
    } else {
        format!("{:04}-{:02}-{:02}", day.0, day.1, day.2)
    }
}

/// The files that pass the filters, grouped by multi-source session and day, newest first.
fn cards(ui: &mut Ui, r: Rect, s: &mut State) {
    let shown = s.shown();
    if shown.is_empty() {
        s.hover_scrub = None;
        card(ui, r, PANEL);
        let why = if s.items.is_empty() { "Nothing saved yet" } else { "No file matches" };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, why, f(13.5), FAINT);
        return;
    }
    let sessions = group_sessions(&s.items, &shown);
    let now = SystemTime::now();
    let (ty, tm, td, ..) = win::local(now);
    let (yy, ym, yd, ..) = win::local(now.checked_sub(Duration::from_secs(86_400)).unwrap_or(now));
    let columns = ((r.width() + GAP) / 228.0).floor().max(1.0) as usize;
    let w = ((r.width() - GAP * (columns - 1) as f32) / columns as f32).floor();
    let h = ((w - 8.0) * 9.0 / 16.0).round() + 54.0;
    let mut child = ui.new_child(UiBuilder::new().max_rect(r));
    child.spacing_mut().item_spacing.y = GAP;
    let mut hovered_any = false;
    let faded = ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| {
        let mut idx = 0;
        while idx < sessions.len() {
            let day = sessions[idx].day;
            let mut end = idx + 1;
            while end < sessions.len() && sessions[end].day == day {
                end += 1;
            }
            let group = &sessions[idx..end];
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            if ui.is_rect_visible(head) {
                let label = format!("{} · {}", day_label(day, (ty, tm, td), (yy, ym, yd)), group.len());
                ui.painter().text(head.left_center() + vec2(4.0, 1.0), Align2::LEFT_CENTER, label, sb(12.0), DIM);
            }
            for chunk in group.chunks(columns) {
                let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                if !ui.is_rect_visible(line) {
                    continue;
                }
                for (column, session) in chunk.iter().enumerate() {
                    let card_r = Rect::from_min_size(pos2(line.left() + (w + GAP) * column as f32, line.top()), vec2(w, h));
                    if file_card(ui, card_r, s, session) {
                        hovered_any = true;
                    }
                }
            }
            ui.add_space(6.0);
            idx = end;
        }
    });
    if !hovered_any {
        s.hover_scrub = None;
    }
    fade_scroll(child.painter(), &faded, BG);
}

/// One session card: a click picks it, a double click plays it, hovering a video scrubs it.
fn file_card(ui: &Ui, r: Rect, s: &mut State, session: &Session) -> bool {
    let i = session.primary;
    let item = s.items[i].clone();
    let resp = ui.interact(r, ui.scope_id().with(("file", i)), Sense::click());
    let picked = session.angles.iter().any(|&a| {
        let p = &s.items[a].path;
        s.selected.as_ref() == Some(p) || s.also.contains(p)
    });
    let over = ui.rect_contains_pointer(r);
    card(ui, r, if over || picked { RAISED } else { PANEL });
    let p = ui.painter();
    if picked {
        p.rect_stroke(r, R, Stroke::new(1.0, LIT), StrokeKind::Inside);
    }
    let pic = Rect::from_min_size(r.min + vec2(4.0, 4.0), vec2(r.width() - 8.0, ((r.width() - 8.0) * 9.0 / 16.0).round()));
    let info = s.details.get(&item.path).and_then(|detail| detail.info.clone());

    let mut scrubbing = false;
    let mut scrub_frac = 0.0f32;
    let mut scrub_secs = 0u32;
    if item.kind != FileKind::Screenshot {
        if let Some(len) = info.as_ref().map(|info| info.length.as_secs_f32()).filter(|&l| l >= 1.0) {
            if let Some(ptr) = ui.ctx().pointer_hover_pos().filter(|&pt| pic.contains(pt)) {
                scrubbing = true;
                scrub_frac = ((ptr.x - pic.left()) / pic.width()).clamp(0.0, 1.0);
                scrub_secs = (scrub_frac * len) as u32;
                let need_ask = match &s.hover_scrub {
                    Some((hp, asked_t, prev_frac, _)) if *hp == item.path => {
                        s.t - *asked_t >= 0.16 && (scrub_frac - *prev_frac).abs() >= 0.04
                    }
                    _ => true,
                };
                if need_ask {
                    let prev_tex = s.hover_scrub.as_ref().filter(|(hp, ..)| *hp == item.path).and_then(|(.., t)| t.clone());
                    s.hover_scrub = Some((item.path.clone(), s.t, scrub_frac, prev_tex));
                    s.actions.push(Action::Ask(Ask::HoverFrame(item.path.clone(), Duration::from_secs_f32(scrub_frac * len))));
                }
            }
        }
    }

    let hover_tex = scrubbing.then(|| s.hover_scrub.as_ref().filter(|(hp, ..)| *hp == item.path).and_then(|(.., t)| t.clone())).flatten();
    if let Some(tex) = hover_tex {
        p.rect_filled(pic, R - 4.0, Color32::BLACK);
        picture(ui, pic, &tex, R - 4.0);
    } else {
        thumbnail(ui, pic, s, &item);
    }
    if scrubbing {
        let bar = Rect::from_min_max(pos2(pic.left(), pic.bottom() - 3.0), pic.right_bottom());
        p.rect_filled(bar, 1.0, Color32::from_black_alpha(180));
        let fill = Rect::from_min_max(bar.min, pos2(lerp(bar.left()..=bar.right(), scrub_frac), bar.bottom()));
        p.rect_filled(fill, 1.0, LIT);
    }

    if session.angles.len() > 1 {
        let badge = format!("{} angles", session.angles.len());
        let bw = text_w(ui, &badge, sb(11.0)) + 10.0;
        let tag = Rect::from_min_size(pic.left_top() + vec2(5.0, 5.0), vec2(bw, 18.0));
        p.rect_filled(tag, 3.0, Color32::from_black_alpha(205));
        p.text(tag.center() - vec2(0.0, 0.5), Align2::CENTER_CENTER, badge, sb(11.0), LIT);
    }

    if let Some(length) = info.as_ref().map(|info| info.length).filter(|length| !length.is_zero()) {
        let text = if scrubbing { format!("{} / {}", mmss(scrub_secs), mmss(length.as_secs() as u32)) } else { mmss(length.as_secs() as u32) };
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

    let (x, y) = (r.left() + 8.0, pic.bottom());
    p.text(pos2(x, y + 17.0), Align2::LEFT_CENTER, elide(ui, &item.title(), sb(13.0), r.width() - 16.0), sb(13.0), TEXT);
    // "1080p60" for a video, "1920×1080" for a picture.
    let held = info.filter(|info| info.size.1 > 0).map_or(String::new(), |info| if info.fps > 0.0 { format!("{}p{:.0}", info.size.1, info.fps) } else { format!("{}×{}", info.size.0, info.size.1) });
    p.text(pos2(r.right() - 8.0, y + 36.0), Align2::RIGHT_CENTER, &held, f(12.0), FAINT);
    let total_bytes: u64 = session.angles.iter().map(|&a| s.items[a].bytes).sum();
    let when = elide(ui, &format!("{} · {}", ago(item.modified), size(total_bytes)), f(12.0), r.width() - 24.0 - text_w(ui, &held, f(12.0)));
    p.text(pos2(x, y + 36.0), Align2::LEFT_CENTER, when, f(12.0), DIM);

    if resp.double_clicked() {
        s.actions.push(Action::Open(item.path));
    } else if resp.clicked() {
        s.pick(&item.path, ui.input(|i| i.modifiers.command));
    }
    scrubbing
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

    // Multi-angle session switcher when extra sources were saved alongside this file.
    if let Some(key) = session_key(&item) {
        let mates: Vec<(String, PathBuf)> = s.items.iter().filter(|other| session_key(other).as_ref() == Some(&key)).map(|other| (angle_label(other), other.path.clone())).collect();
        if mates.len() > 1 {
            let mut ax = inner.left();
            for (mi, (label, path)) in mates.iter().enumerate() {
                let bw = (text_w(ui, label, sb(11.5)) + 16.0).min(inner.width() * 0.45);
                if ax + bw > inner.right() {
                    break;
                }
                let active = *path == item.path;
                let br = Rect::from_min_size(pos2(ax, y), vec2(bw, 24.0));
                if button(ui, br, ("angle-pick", mi), "", label, active, Kind::Plain).clicked() {
                    s.selected = Some(path.clone());
                }
                ax += bw + 4.0;
            }
            let all_w = text_w(ui, "Pick all", sb(11.5)) + 14.0;
            if ax + all_w <= inner.right() {
                let ar = Rect::from_min_size(pos2(inner.right() - all_w, y), vec2(all_w, 24.0));
                if button(ui, ar, "angle-all", "", "Pick all", false, Kind::Ghost).clicked() {
                    s.selected = Some(mates[0].1.clone());
                    s.also = mates[1..].iter().map(|(_, p)| p.clone()).collect();
                }
            }
            y += 30.0;
        }
    }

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
    let kind_y = y + 11.0;
    for (key, value) in &rows {
        kv(ui, Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), 22.0)), key, &elide(ui, value, mono(12.0), inner.width() - 110.0));
        y += 22.0;
    }
    dot(ui.painter(), pos2(inner.right() - text_w(ui, kind, mono(12.0)) - 10.0, kind_y), kind_colour(item.kind));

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
    if item.kind == FileKind::Screenshot && item.path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("gif")) {
        let extra_y = row.0.bottom() + 8.0;
        if extra_y + 30.0 < foot.top() - 6.0 {
            let bw = (inner.width() - GAP) / 2.0;
            let r1 = Rect::from_min_size(pos2(inner.left(), extra_y), vec2(bw, 30.0));
            let r2 = Rect::from_min_size(pos2(inner.left() + bw + GAP, extra_y), vec2(bw, 30.0));
            if button(ui, r1, "detail-annotate", "", "Annotate", false, Kind::Plain).on_hover_text("Draw arrows, boxes, highlights or blur redaction on this screenshot").clicked() {
                s.actions.push(Action::Annotate(item.path.clone()));
            }
            if button(ui, r2, "detail-ocr", "", "Copy text (OCR)", false, Kind::Plain).on_hover_text("Extract text from this screenshot using Windows OCR").clicked() {
                s.say("Reading text from screenshot…", false);
                s.actions.push(Action::Ask(Ask::Ocr(item.path.clone())));
            }
        }
    }
    if trimmable {
        let len = s.details.get(&item.path).and_then(|d| d.info.as_ref()).map_or(Duration::ZERO, |i| i.length);
        let shrink_y = row.0.bottom() + 8.0;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(name: &str, app: &str, kind: FileKind) -> Item {
        Item { path: PathBuf::from(format!("C:\\Clips\\{app}\\{name}.mp4")), name: name.into(), app: app.into(), kind, bytes: 1000, modified: SystemTime::UNIX_EPOCH }
    }

    #[test]
    fn group_sessions_merges_multi_angle_saves_and_formats_day_labels() {
        let items = vec![
            mk("Starfall Clip 2026-11-14 20-15-02 · Display 2", "Starfall", FileKind::Clip),
            mk("Starfall Clip 2026-11-14 20-15-02", "Starfall", FileKind::Clip),
            mk("Starfall Clip 2026-11-14 20-15-02 · Cam Link", "Starfall", FileKind::Clip),
            mk("Starfall Clip 2026-11-14 20-18-00", "Starfall", FileKind::Clip),
        ];
        let sessions = group_sessions(&items, &[0, 1, 2, 3]);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].primary, 1, "main angle becomes primary even if extra appears first");
        assert_eq!(sessions[0].angles, [0, 1, 2]);
        assert_eq!(angle_label(&items[1]), "Main");
        assert_eq!(angle_label(&items[0]), "Display 2");
        assert_eq!(angle_label(&items[2]), "Cam Link");
        assert_eq!(sessions[1].angles, [3]);

        assert_eq!(day_label((2026, 11, 26), (2026, 11, 26), (2026, 11, 25)), "Today");
        assert_eq!(day_label((2026, 11, 25), (2026, 11, 26), (2026, 11, 25)), "Yesterday");
        assert_eq!(day_label((2026, 11, 14), (2026, 11, 26), (2026, 11, 25)), "2026-11-14");
    }

    #[test]
    fn duplicate_detector_and_library_pro_filters_work() {
        let dir = std::env::temp_dir().join(format!("kaleido-dups-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p1 = dir.join("Clip 2026-11-20 10-00-00.mp4");
        let p2 = dir.join("Clip 2026-11-20 10-00-01.mp4");
        let p3 = dir.join("Clip 2026-11-20 10-00-02.mp4");
        std::fs::write(&p1, b"identical video bytes payload 12345").unwrap();
        std::fs::write(&p2, b"identical video bytes payload 12345").unwrap();
        std::fs::write(&p3, b"different video bytes payload 99999").unwrap();

        let mut s = State::new(dir.clone());
        s.scan();
        assert_eq!(s.duplicate_groups.len(), 1);
        assert_eq!(s.duplicate_groups[0].len(), 2);

        s.tags.insert(p1.clone(), "Clutch, Highlights".into());
        s.tags.insert(p3.clone(), "clutch".into());
        let cols = s.collections();
        assert_eq!(cols[0].1, 2, "case-insensitive collection merges counts");
        s.collection = Some("Highlights".into());
        assert_eq!(s.shown().len(), 1);
        s.collection = None;

        // Format filter (resolution/fps/codec).
        let item1 = s.items.iter().find(|i| i.path == p1).unwrap().clone();
        s.details.insert(p1.clone(), crate::state::Detail {
            stamp: (item1.modified, item1.bytes),
            info: Some(Info { length: Duration::from_secs(10), size: (2560, 1440), fps: 60.0, codec: "AV1".into(), audio_tracks: 1, audio_track_names: vec![] }),
            marks: vec![],
            thumb: None,
            thumb_asked: false,
            seen: 0.0,
        });
        s.format_filter = 2; // 1440p
        assert_eq!(s.shown().len(), 1);
        s.format_filter = 8; // AV1
        assert_eq!(s.shown().len(), 1);
        s.format_filter = 7; // HEVC
        assert!(s.shown().is_empty());
        s.format_filter = 0;

        s.duplicates_only = true;
        assert_eq!(s.shown().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}