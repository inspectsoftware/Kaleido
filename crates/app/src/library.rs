//! The Library page, as variant F lays it out: the filters and the storage on the
//! left; in the middle the picked file large, its transport (play, the scrub bar
//! with the two ends of the part to keep and the bookmarks, trim, the sound
//! track) and under it every file in a strip by day; its details and what can be
//! done with it on the right.
use crate::{
    kit::{self, *},
    layout::Body,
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
    /// A large picture of the file, and for a screenshot the words Windows read in it.
    Still(Option<Picture>, Option<String>),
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
                Ask::Still(path) => {
                    let ending = path.extension().map_or(String::new(), |ending| ending.to_string_lossy().to_ascii_lowercase());
                    let video = matches!(ending.as_str(), "mp4" | "mkv" | "mov" | "webm");
                    let own = beside.as_ref().map(|beside| kaleido_engine::thumbnail_file(beside, &path)).filter(|own| own.exists());
                    let picture = if video {
                        Viewer::open_within(&path, (1280, 720)).and_then(|mut viewer| viewer.frame_mode(Duration::ZERO, false)).or_else(|| own.and_then(|own| win::thumbnail(&own, 1280, 720))).or_else(|| win::thumbnail(&path, 1280, 720))
                    } else {
                        win::thumbnail(&path, 1280, 720)
                    };
                    let words = matches!(ending.as_str(), "png" | "jpg").then(|| kaleido_engine::recognize_file(&path).ok()).flatten();
                    (path, Found::Still(picture, words))
                }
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
            Found::Still(picture, words) => {
                let Some(still) = s.still.as_mut().filter(|still| still.path == path) else { continue };
                if let Some((width, height, rgba)) = picture {
                    let image = ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                    still.picture = Some(ctx.load_texture("still", image, TextureOptions::LINEAR));
                }
                (still.words, still.read) = (words, true);
            }
            Found::Made(Err(why)) => {
                s.say(why, true);
                if let Some(trim) = &mut s.trim {
                    trim.saving = false;
                }
            }
        }
    }
}

/// The picked file's large picture, read once it is picked: a frame of a video
/// as large as the view, or the picture itself, and the words in a screenshot.
pub struct Still {
    pub path: PathBuf,
    pub picture: Option<TextureHandle>,
    pub words: Option<String>,
    /// The reader has answered.
    pub read: bool,
}

impl Still {
    pub fn asked(path: &Path) -> Self {
        Self { path: path.to_owned(), picture: None, words: None, read: false }
    }
}

const CARD: Vec2 = vec2(150.0, 128.0);
const DAY: f32 = 20.0;

/// The Library page.
pub fn show(ui: &mut Ui, body: Body, s: &mut State) {
    s.read_new();
    let shown = s.shown();
    if just_opened(ui) && s.selected.is_none() {
        s.selected = shown.first().map(|&i| s.items[i].path.clone());
    }
    if s.trim.as_ref().is_some_and(|trim| Some(&trim.path) != s.selected.as_ref()) {
        s.end_trim();
    }
    let item = s.selected.as_ref().and_then(|path| s.items.iter().find(|item| &item.path == path)).cloned();
    if let Some(item) = &item {
        if s.still.as_ref().is_none_or(|still| still.path != item.path) {
            s.still = Some(Still::asked(&item.path));
            s.actions.push(Action::Ask(Ask::Still(item.path.clone())));
        }
    }
    filters(ui, body.left, s);
    centre(ui, body.centre, s, &shown, item.as_ref());
    if !s.also.is_empty() {
        several(ui, body.right, s);
    } else if let Some(item) = &item {
        let share_h = share_height(item, s);
        let gap = 12.0;
        let details_r = Rect::from_min_max(body.right.min, pos2(body.right.right(), body.right.bottom() - share_h - gap));
        details(ui, details_r, s, item);
        share(ui, Rect::from_min_max(pos2(body.right.left(), details_r.bottom() + gap), body.right.max), s, item);
    } else {
        let p = ui.painter();
        tray(p, body.right, TEXT, "Details", "");
        let first = if s.items.is_empty() { "What a file holds shows here" } else { "Pick a file to see what it holds" };
        p.text(body.right.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, first, f(BODY), FAINT);
        p.text(body.right.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, "Ctrl and a click picks several", f(SMALL), FAINT);
    }
    if let Some(item) = &item {
        keys(ui, s, item);
    }
}

/// The page was not drawn in the pass before this one.
fn just_opened(ui: &Ui) -> bool {
    let (id, pass) = (Id::NULL.with("library-drawn"), ui.ctx().cumulative_pass_nr());
    let last = ui.data(|data| data.get_temp::<u64>(id));
    ui.data_mut(|data| data.insert_temp(id, pass));
    last.is_none_or(|last| last + 1 < pass)
}

fn keys(ui: &Ui, s: &mut State, item: &Item) {
    if ui.ctx().egui_wants_keyboard_input() || s.annotate.is_some() {
        return;
    }
    let first_press = |i: &InputState, wanted: Key| i.events.iter().any(|event| matches!(event, Event::Key { key, pressed: true, repeat: false, .. } if *key == wanted));
    let (copy, delete, space) = ui.input(|i| (i.events.iter().any(|event| matches!(event, Event::Copy)), first_press(i, Key::Delete), first_press(i, Key::Space)));
    if copy {
        run(s, item, Do::CopyFile);
    }
    if delete {
        run(s, item, Do::Delete);
    }
    if space && item.kind != FileKind::Screenshot {
        run(s, item, Do::Play);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Do {
    Play,
    Open,
    CopyFile,
    CopyText,
    MarkUp,
    Reveal,
    Verify,
    Edl,
    Shrink(u64),
    Favour,
    Angles,
    CopyOut,
    PickNone,
    Delete,
}

fn files_for(s: &State, item: &Item) -> Vec<PathBuf> {
    let files = s.picked_files();
    if files.len() > 1 && files.contains(&item.path) { files } else { vec![item.path.clone()] }
}

fn length_of(s: &State, path: &Path) -> Option<f32> {
    s.details.get(path).and_then(|detail| detail.info.as_ref()).map(|info| info.length.as_secs_f32()).filter(|&seconds| seconds >= 1.0)
}

fn run(s: &mut State, item: &Item, what: Do) {
    let path = item.path.clone();
    match what {
        Do::Play => match length_of(s, &path).filter(|_| item.kind != FileKind::Screenshot) {
            Some(_) => {
                if s.trim.as_ref().is_none_or(|trim| trim.path != path) {
                    s.end_trim();
                    s.start_trim(&path);
                }
                s.actions.push(Action::PlayToggle);
            }
            None => s.actions.push(Action::Open(path)),
        },
        Do::Open => s.actions.push(Action::Open(path)),
        Do::CopyFile => s.actions.push(Action::CopyClipboard(files_for(s, item))),
        Do::CopyText => {
            s.say("Reading the text in the picture", false);
            s.actions.push(Action::Ask(Ask::Ocr(path)));
        }
        Do::MarkUp => s.actions.push(Action::Annotate(path)),
        Do::Reveal => s.actions.push(Action::Reveal(path)),
        Do::Verify => {
            s.say("Reading the file through", false);
            s.actions.push(Action::Ask(Ask::Verify(path)));
        }
        Do::Edl => {
            let detail = s.details.get(&path);
            let marks = detail.map(|detail| detail.marks.clone()).unwrap_or_default();
            let fps = detail.and_then(|detail| detail.info.as_ref()).map_or(60.0, |info| info.fps);
            s.actions.push(Action::ExportEdl(path, fps, marks));
        }
        Do::Shrink(mb) => {
            let length = length_of(s, &path).unwrap_or(0.0);
            s.say(format!("Shrinking to fit under {mb} MB"), false);
            s.actions.push(Action::Ask(Ask::Shrink(path, Duration::ZERO, Duration::from_secs_f32(length), mb << 20)));
        }
        Do::Favour => {
            let files = files_for(s, item);
            let all = files.iter().all(|file| s.favorites.contains(file));
            for file in &files {
                if s.favorites.contains(file) == all {
                    s.favor(file);
                }
            }
        }
        Do::Angles => {
            let mates = angles(s, item);
            if let Some(((_, first), rest)) = mates.split_first() {
                s.selected = Some(first.clone());
                s.also = rest.iter().map(|(_, path)| path.clone()).collect();
            }
        }
        Do::CopyOut => s.actions.push(Action::CopyOut(files_for(s, item))),
        Do::PickNone => (s.selected, s.also) = (None, Default::default()),
        Do::Delete => {
            let files = files_for(s, item);
            if s.trim.as_ref().is_some_and(|trim| files.contains(&trim.path)) {
                s.end_trim();
            }
            let shown = s.shown();
            let neighbour = shown.iter().position(|&i| s.items[i].path == path).and_then(|at| shown[at + 1..].iter().chain(shown[..at].iter().rev()).map(|&i| &s.items[i].path).find(|other| !files.contains(other)).cloned());
            (s.selected, s.also) = (neighbour, Default::default());
            s.actions.push(if files.len() == 1 { Action::Delete(path) } else { Action::DeleteMany(files) });
        }
    }
}

fn angles(s: &State, item: &Item) -> Vec<(String, PathBuf)> {
    let Some(key) = session_key(item) else { return Vec::new() };
    s.items.iter().filter(|other| session_key(other).as_ref() == Some(&key)).map(|other| (angle_label(other), other.path.clone())).collect()
}

fn menu_for(s: &State, item: &Item) -> Vec<(String, &'static str, Option<Do>)> {
    let files = files_for(s, item);
    let rule = || ("-".to_owned(), "", None);
    let favourite = if files.iter().all(|file| s.favorites.contains(file)) { "Remove from favourites" } else { "Add to favourites" };
    if files.len() > 1 {
        return vec![
            (favourite.to_owned(), "", Some(Do::Favour)),
            ("Copy the files".to_owned(), "Ctrl C", Some(Do::CopyFile)),
            ("Copy them to a folder".to_owned(), "", Some(Do::CopyOut)),
            ("Pick none".to_owned(), "", Some(Do::PickNone)),
            rule(),
            (format!("Delete {} to the Recycle Bin", files.len()), "Del", Some(Do::Delete)),
        ];
    }
    let mut items = Vec::new();
    let picture = item.kind == FileKind::Screenshot;
    let gif = item.path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("gif"));
    if picture {
        items.push(("Open in its program".to_owned(), "", Some(Do::Open)));
        items.push(("Copy the picture".to_owned(), "Ctrl C", Some(Do::CopyFile)));
        if !gif {
            items.push(("Copy the text in it".to_owned(), "", Some(Do::CopyText)));
            items.push(("Mark up".to_owned(), "", Some(Do::MarkUp)));
        }
    } else {
        items.push(("Play".to_owned(), "Space", Some(Do::Play)));
        items.push(("Open in its program".to_owned(), "", Some(Do::Open)));
        items.push(("Copy the file".to_owned(), "Ctrl C", Some(Do::CopyFile)));
        if length_of(s, &item.path).is_some() {
            items.push(rule());
            for mb in [10, 25, 50] {
                items.push((format!("Shrink for Discord, {mb} MB"), "", Some(Do::Shrink(mb))));
            }
        }
        if s.details.get(&item.path).is_some_and(|detail| !detail.marks.is_empty()) {
            items.push(("Export the bookmarks (.edl)".to_owned(), "", Some(Do::Edl)));
        }
        items.push(("Check the file is whole".to_owned(), "", Some(Do::Verify)));
    }
    items.push(rule());
    items.push((favourite.to_owned(), "", Some(Do::Favour)));
    if angles(s, item).len() > 1 {
        items.push(("Pick every angle".to_owned(), "", Some(Do::Angles)));
    }
    items.push(("Show in Explorer".to_owned(), "", Some(Do::Reveal)));
    items.push(rule());
    items.push(("Delete to the Recycle Bin".to_owned(), "Del", Some(Do::Delete)));
    items
}

fn context_menu(ui: &Ui, resp: &Response, s: &mut State, item: &Item) {
    let anchor = ui.interact(Rect::NOTHING, resp.id.with("context"), Sense::hover());
    let (open_id, at_id, target_id) = (anchor.id.with("menu"), anchor.id.with("at"), anchor.id.with("target"));
    if resp.secondary_clicked() {
        if !s.picked_files().contains(&item.path) {
            s.pick(&item.path, false);
        }
        let at = ui.ctx().pointer_interact_pos().unwrap_or(resp.rect.center());
        ui.data_mut(|data| {
            data.insert_temp(open_id, true);
            data.insert_temp(at_id, at);
            data.insert_temp(target_id, item.path.clone());
        });
        return;
    }
    if !ui.data(|data| data.get_temp::<bool>(open_id)).unwrap_or(false) {
        return;
    }
    if ui.data(|data| data.get_temp::<PathBuf>(target_id)).as_ref() != Some(&item.path) {
        ui.data_mut(|data| data.insert_temp(open_id, false));
        return;
    }
    let at = ui.data(|data| data.get_temp::<Pos2>(at_id)).unwrap_or(resp.rect.center());
    let items = menu_for(s, item);
    let words: Vec<(&str, &str)> = items.iter().map(|(label, keys, _)| (label.as_str(), *keys)).collect();
    let title = match files_for(s, item).len() {
        1 => item.title(),
        n => format!("{n} files"),
    };
    if let Some(what) = kit::menu(ui, &anchor, Rect::from_min_size(at, Vec2::ZERO), &title, &words).and_then(|i| items[i].2) {
        run(s, item, what);
    }
}

fn kind_name(item: &Item) -> &'static str {
    match item.kind {
        FileKind::Clip => "Clip",
        FileKind::Recording => "Recording",
        FileKind::Screenshot if item.path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("gif")) => "GIF",
        FileKind::Screenshot => "Screenshot",
    }
}

fn when(time: SystemTime) -> String {
    let (year, month, day, hour, minute) = win::local(time);
    let now = SystemTime::now();
    let (ty, tm, td, ..) = win::local(now);
    let (yy, ym, yd, ..) = win::local(now.checked_sub(Duration::from_secs(86_400)).unwrap_or(now));
    format!("{} {hour:02}:{minute:02}", day_label((year, month, day), (ty, tm, td), (yy, ym, yd)))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn sub(p: &Painter, left: Pos2, words: &str) {
    p.text(left, Align2::LEFT_CENTER, words, f(SMALL), FAINT);
}

#[derive(Clone, Copy)]
enum Mark {
    None,
    Dot(Color32),
    Glyph(&'static str),
}

fn filter_row(ui: &Ui, r: Rect, salt: impl Salt, mark: Mark, words: &str, count: Option<usize>, on: bool) -> Response {
    let resp = list_row(ui, r, salt, on);
    let p = ui.painter();
    let mut x = r.left() + 8.0;
    match mark {
        Mark::None => {}
        Mark::Dot(colour) => {
            dot(p, pos2(x + 3.5, r.center().y), colour);
            x += 17.0;
        }
        Mark::Glyph(glyph) => {
            p.text(pos2(x + 7.0, r.center().y), Align2::CENTER_CENTER, glyph, icon(14.0), FAINT);
            x += 24.0;
        }
    }
    let right = r.right() - 8.0;
    if let Some(count) = count {
        num(p, pos2(right, r.center().y), Align2::RIGHT_CENTER, &count.to_string(), SMALL, MUTED);
    }
    p.text(pos2(x, r.center().y - 1.0), Align2::LEFT_CENTER, elide(ui, words, f(BODY), right - x - 30.0), f(BODY), TEXT);
    resp
}

fn filters(ui: &mut Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let inner = tray(&p, r, TEXT, "Filters", &plural(s.items.len(), "file", "files"));
    let search = Rect::from_min_size(inner.min, vec2(inner.width(), 32.0));
    field(ui, search, ico::SEARCH, &mut s.search, "Name, game, date, tag", false);
    let mut y = search.bottom() + 8.0;
    let count = |kind: FileKind| s.items.iter().filter(|item| item.kind == kind).count();
    let favourites = s.items.iter().filter(|item| s.favorites.contains(&item.path)).count();
    let marked = s.items.iter().filter(|item| s.details.get(&item.path).is_some_and(|detail| !detail.marks.is_empty())).count();
    let doubles: usize = s.duplicate_groups.iter().map(Vec::len).sum();
    let kinds = [
        (Mark::None, "All", s.items.len()),
        (Mark::Dot(CLIP), "Clips", count(FileKind::Clip)),
        (Mark::Dot(REC), "Recordings", count(FileKind::Recording)),
        (Mark::Dot(SHOT), "Screenshots", count(FileKind::Screenshot)),
        (Mark::Glyph(ico::STAR), "Favourites", favourites),
        (Mark::Glyph(ico::BOOKMARK), "With bookmarks", marked),
    ];
    let row_at = |y: f32| Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), 32.0));
    for (i, (mark, words, n)) in kinds.into_iter().enumerate() {
        if filter_row(ui, row_at(y), ("kind", i), mark, words, Some(n), !s.duplicates_only && s.filter == i).clicked() {
            (s.filter, s.duplicates_only) = (i, false);
        }
        y += 32.0;
    }
    let doubles_row = filter_row(ui, row_at(y), "duplicates", Mark::Glyph(ico::COPY), "Duplicates", Some(doubles), s.duplicates_only);
    if doubles_row.on_hover_text("Files with the same size and the same bytes").clicked() && (doubles > 0 || s.duplicates_only) {
        s.duplicates_only = !s.duplicates_only;
    }
    y += 32.0;
    if s.duplicates_only && !s.duplicate_groups.is_empty() {
        if filter_row(ui, row_at(y), "extras", Mark::Glyph(ico::CHECK), "Pick the extra copies", None, false).on_hover_text("Picks every copy but the newest of each, to delete them at once").clicked() {
            let extras: Vec<PathBuf> = s.duplicate_groups.iter().flat_map(|group| group.iter().skip(1).cloned()).collect();
            if let Some((first, rest)) = extras.split_first() {
                s.selected = Some(first.clone());
                s.also = rest.iter().cloned().collect();
            }
        }
        y += 32.0;
    }

    sub(&p, pos2(inner.left() + 8.0, y + 18.0), "Length and format");
    y += 30.0;
    let lengths = ["Any length", "Under 30 s", "30 s to 5 min", "Over 5 min"];
    let formats = ["Any format", "2160p", "1440p", "1080p", "720p", "60+ fps", "H.264", "HEVC", "AV1"];
    let length_w = select_w(ui, lengths[s.length]).min((inner.width() - 22.0) / 2.0);
    let length_r = Rect::from_min_size(pos2(inner.left() + 8.0, y), vec2(length_w, 30.0));
    if let Some(i) = select(ui, length_r, "length", &lengths, s.length) {
        s.length = i;
    }
    let format_r = Rect::from_min_size(pos2(length_r.right() + 6.0, y), vec2(select_w(ui, formats[s.format_filter]).min(inner.right() - 8.0 - length_r.right() - 6.0), 30.0));
    if let Some(i) = select(ui, format_r, "format", &formats, s.format_filter) {
        s.format_filter = i;
    }
    y += 34.0;

    let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 74.0), inner.max);
    sub(&p, pos2(inner.left() + 8.0, y + 18.0), "Collections");
    y += 30.0;
    let cols = s.collections();
    let list = Rect::from_min_max(pos2(inner.left(), y), pos2(inner.right(), foot.top() - 8.0));
    if cols.is_empty() {
        let words = p.layout("Tags given to files gather them here".to_owned(), f(SMALL), FAINT, list.width() - 16.0);
        p.galley(pos2(list.left() + 8.0, list.top() + 4.0), words, FAINT);
    } else {
        let mut child = ui.new_child(UiBuilder::new().max_rect(list).id_salt("collections"));
        let faded = ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, (name, n)) in cols.iter().enumerate() {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                let active = s.collection.as_ref().is_some_and(|c| c.eq_ignore_ascii_case(name));
                if filter_row(ui, r, ("collection", i), Mark::Glyph(ico::TAG), name, Some(*n), active).clicked() {
                    s.collection = if active { None } else { Some(name.clone()) };
                }
            }
        });
        fade_scroll(child.painter(), &faded, SURFACE);
    }

    p.hline(foot.x_range().shrink(8.0), foot.top(), Stroke::new(1.0, STROKE));
    let folder = elide_front(ui, &s.folder.display().to_string(), f(SMALL), foot.width() - 16.0);
    p.text(pos2(foot.left() + 8.0, foot.top() + 18.0), Align2::LEFT_CENTER, folder, f(SMALL), FAINT);
    let used: u64 = s.items.iter().map(|item| item.bytes).sum();
    let bar = Rect::from_min_size(pos2(foot.left() + 8.0, foot.top() + 32.0), vec2(foot.width() - 16.0, 8.0));
    p.rect_filled(bar, kit::CORNER, WELL);
    let share = s.free.map_or(0.0, |free| used as f32 / (used + free).max(1) as f32);
    p.rect_filled(Rect::from_min_size(bar.min, vec2((bar.width() * share).max(4.0), bar.height())), kit::CORNER, TEXT);
    let room = format!("{}{}", size(used), s.free.map_or(String::new(), |free| format!(", {} free", size(free))));
    let y = foot.bottom() - 13.0;
    let open = link(ui, pos2(foot.right() - 2.0, y), "open-folder", "Open folder");
    p.text(pos2(foot.left() + 8.0, y), Align2::LEFT_CENTER, elide(ui, &room, f(BODY), open.rect.left() - foot.left() - 16.0), f(BODY), FAINT);
    if open.clicked() {
        s.actions.push(Action::Open(s.folder.clone()));
    }
}

fn centre(ui: &mut Ui, c: Rect, s: &mut State, shown: &[usize], item: Option<&Item>) {
    let p = ui.painter().clone();
    let strip_r = Rect::from_min_max(pos2(c.left(), c.bottom() - CARD.y - DAY), c.max);
    let board = Rect::from_min_max(pos2(c.left(), strip_r.top() - 26.0), pos2(c.right(), strip_r.top() - 4.0));
    let transport_r = Rect::from_min_max(pos2(c.left(), board.top() - 58.0), pos2(c.right(), board.top() - 12.0));
    let head = Rect::from_min_size(c.min, vec2(c.width(), 20.0));
    let view = Rect::from_min_max(pos2(c.left(), head.bottom() + 12.0), pos2(c.right(), transport_r.top() - 12.0));

    let everything = p.text(pos2(board.left() + 4.0, board.center().y), Align2::LEFT_CENTER, "Everything", sb(BODY), TEXT);
    let counted = if shown.len() == s.items.len() { plural(s.items.len(), "file", "files") } else { format!("{} of {}", shown.len(), plural(s.items.len(), "file", "files")) };
    p.text(pos2(everything.right() + 10.0, board.center().y), Align2::LEFT_CENTER, format!("{counted}, newest first"), f(SMALL), FAINT);
    strip(ui, strip_r, s, shown);

    let Some(item) = item else {
        let empty = Rect::from_min_max(view.min, pos2(view.right(), transport_r.bottom()));
        p.rect_filled(empty, kit::CORNER, WELL);
        let why = if s.items.is_empty() { "Nothing saved yet: a clip, a recording or a screenshot shows here" } else { "No file matches the filters" };
        p.text(empty.center(), Align2::CENTER_CENTER, why, f(BODY), FAINT);
        return;
    };
    let info = s.details.get(&item.path).and_then(|detail| detail.info.clone());
    let title = p.text(pos2(head.left() + 4.0, head.center().y), Align2::LEFT_CENTER, elide(ui, &item.title(), sb(14.0), head.width() * 0.45), sb(14.0), TEXT);
    let made = if item.app.is_empty() { when(item.modified) } else { format!("{}, {}", item.app, when(item.modified)) };
    let held = info.as_ref().filter(|info| info.size.1 > 0).map_or(String::new(), |info| {
        let picture = format!("{}×{}", info.size.0, info.size.1);
        if info.fps > 0.0 { format!("{picture}, {:.0} fps, {}", info.fps, info.codec) } else { picture }
    });
    let held_r = p.text(pos2(head.right() - 4.0, head.center().y), Align2::RIGHT_CENTER, &held, f(SMALL), FAINT);
    p.text(pos2(title.right() + 12.0, head.center().y), Align2::LEFT_CENTER, elide(ui, &made, f(SMALL), held_r.left() - title.right() - 28.0), f(SMALL), FAINT);

    picture_view(ui, view, s, item);
    match item.kind {
        FileKind::Screenshot => picture_transport(ui, transport_r, s, item, &held),
        _ => video_transport(ui, transport_r, s, item),
    }
}

fn picture_view(ui: &Ui, view: Rect, s: &mut State, item: &Item) {
    let p = ui.painter();
    let trim = s.trim.as_ref().filter(|trim| trim.path == item.path);
    let still = s.still.as_ref().filter(|still| still.path == item.path);
    let texture = trim.and_then(|trim| trim.frame.clone()).or_else(|| still.and_then(|still| still.picture.clone())).or_else(|| s.thumbnail(&item.path));
    let shape = texture.as_ref().map_or(vec2(16.0, 9.0), |texture| texture.size_vec2());
    let fit = Rect::from_center_size(view.center(), shape * (view.width() / shape.x).min(view.height() / shape.y));
    match &texture {
        Some(texture) => drop(p.add(epaint::RectShape::filled(fit, kit::CORNER, Color32::WHITE).with_texture(texture.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))))),
        None => {
            p.rect_filled(fit, kit::CORNER, WELL);
            p.text(fit.center(), Align2::CENTER_CENTER, if item.kind == FileKind::Screenshot { ico::CAMERA } else { ico::VIDEO }, icon(28.0), FAINT);
        }
    }
    outline(p, fit, 1.0, STROKE_HI);
    let resp = ui.interact(fit, ui.scope_id().with("library-view"), Sense::click());
    if resp.double_clicked() {
        run(s, item, Do::Open);
    }
    context_menu(ui, &resp, s, item);
    if s.favorites.contains(&item.path) {
        let w = text_w(ui, "Favourite", f(SMALL)) + 41.0;
        let chip = Rect::from_min_size(pos2(fit.right() - 12.0 - w, fit.top() + 12.0), vec2(w, 26.0));
        p.rect_filled(chip, kit::CORNER, Color32::from_rgba_unmultiplied(6, 6, 7, 199));
        p.text(pos2(chip.left() + 17.0, chip.center().y), Align2::CENTER_CENTER, ico::STAR_FILL, icon(13.0), TEXT);
        p.text(pos2(chip.left() + 31.0, chip.center().y - 1.0), Align2::LEFT_CENTER, "Favourite", f(SMALL), TEXT);
    }
    if s.trim.as_ref().is_some_and(|trim| trim.path == item.path && !trim.viewable) {
        let words = "Windows cannot show this video here. Trimming still copies it exactly";
        let w = text_w(ui, words, f(SMALL)) + 20.0;
        let chip = Rect::from_min_size(pos2(fit.center().x - w / 2.0, fit.bottom() - 38.0), vec2(w, 26.0));
        p.rect_filled(chip, kit::CORNER, Color32::from_rgba_unmultiplied(6, 6, 7, 199));
        p.text(chip.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, words, f(SMALL), TEXT);
    }
}

fn trayline(p: &Painter, r: Rect) {
    p.rect_filled(r, kit::CORNER, SURFACE);
    outline(p, r, 1.0, STROKE);
}

fn picture_transport(ui: &Ui, r: Rect, s: &mut State, item: &Item, held: &str) {
    let p = ui.painter();
    trayline(p, r);
    let y = r.center().y;
    let gif = item.path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("gif"));
    let mut x = r.left() + 6.0;
    let button = |ui: &Ui, x: &mut f32, salt: &str, glyph: &str, label: &str, fill: Fill| {
        let w = btn_w(ui, glyph, label, fill);
        let at = Rect::from_min_size(pos2(*x, y - 15.0), vec2(w, 30.0));
        *x += w + 8.0;
        btn(ui, at, salt, glyph, label, fill).clicked()
    };
    if gif {
        if button(ui, &mut x, "open", ico::PLAY, "Open", Fill::White) {
            run(s, item, Do::Open);
        }
    } else {
        if button(ui, &mut x, "copy-text", ico::COPY, "Copy text", Fill::White) {
            run(s, item, Do::CopyText);
        }
        if button(ui, &mut x, "mark-up", ico::EDIT, "Mark up", Fill::Raised) {
            run(s, item, Do::MarkUp);
        }
    }
    let copy_w = btn_w(ui, ico::COPY, "Copy picture", Fill::Raised);
    let copy = Rect::from_min_size(pos2(r.right() - 8.0 - copy_w, y - 15.0), vec2(copy_w, 30.0));
    if btn(ui, copy, "copy-picture", ico::COPY, "Copy picture", Fill::Raised).clicked() {
        run(s, item, Do::CopyFile);
    }
    let kind = item.path.extension().map_or(String::new(), |ending| ending.to_string_lossy().to_uppercase());
    let about = [held, kind.as_str()].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(", ");
    p.text(pos2(copy.left() - 12.0, y - 1.0), Align2::RIGHT_CENTER, elide(ui, &about, f(BODY), copy.left() - x - 20.0), f(BODY), FAINT);
}

fn video_transport(ui: &Ui, r: Rect, s: &mut State, item: &Item) {
    let p = ui.painter();
    trayline(p, r);
    let y = r.center().y;
    let Some(length) = length_of(s, &item.path) else {
        let w = btn_w(ui, ico::PLAY, "Play", Fill::White);
        if btn(ui, Rect::from_min_size(pos2(r.left() + 6.0, y - 15.0), vec2(w, 30.0)), "play", ico::PLAY, "Play", Fill::White).clicked() {
            run(s, item, Do::Open);
        }
        let why = if s.details.get(&item.path).is_some_and(|detail| detail.info.is_none()) { "Reading the file" } else { "Too short to trim: it plays in its own program" };
        p.text(pos2(r.left() + w + 22.0, y - 1.0), Align2::LEFT_CENTER, why, f(BODY), FAINT);
        return;
    };
    let live = s.trim.as_ref().is_some_and(|trim| trim.path == item.path);
    let playing = live && s.trim.as_ref().is_some_and(|trim| trim.playing);
    let (glyph, label) = if playing { (ico::PAUSE, "Pause") } else { (ico::PLAY, "Play") };
    let play_w = btn_w(ui, ico::PAUSE, "Pause", Fill::White).max(btn_w(ui, ico::PLAY, "Play", Fill::White));
    let play = Rect::from_min_size(pos2(r.left() + 6.0, y - 15.0), vec2(play_w, 30.0));
    if btn(ui, play, "play", glyph, label, Fill::White).on_hover_text("Play or pause, Space").clicked() {
        run(s, item, Do::Play);
    }

    let tracks = s.trim.as_ref().filter(|_| live).map(|trim| trim.track_names.clone()).unwrap_or_else(|| {
        let info = s.details.get(&item.path).and_then(|detail| detail.info.as_ref());
        let mut names = info.map(|info| info.audio_track_names.clone()).unwrap_or_default();
        while names.len() < info.map_or(0, |info| info.audio_tracks as usize) {
            names.push(format!("Track {}", names.len() + 1));
        }
        names
    });
    let count = tracks.len().to_string();
    let sound_w = btn_w(ui, ico::VOLUME, &count, Fill::Raised);
    let sound = Rect::from_min_size(pos2(r.right() - 8.0 - sound_w, y - 15.0), vec2(sound_w, 30.0));
    let muted = s.trim.as_ref().is_some_and(|trim| live && trim.muted);
    let sound_resp = btn(ui, sound, "sound", ico::VOLUME, &count, Fill::Raised).on_hover_text("The sound track heard while it plays");
    let pending = ui.scope_id().with("library-pending-track");
    if live {
        if let Some(track) = ui.data_mut(|data| data.remove_temp::<usize>(pending)) {
            s.actions.push(Action::PlayTrack(track));
        }
    }
    let current = s.trim.as_ref().filter(|_| live).map_or(0, |trim| trim.track);
    let mut sound_items: Vec<(String, &str)> = tracks.iter().enumerate().map(|(i, name)| (name.clone(), if i == current { "Heard" } else { "" })).collect();
    sound_items.push(("-".to_owned(), ""));
    sound_items.push((if muted { "Unmute" } else { "Mute" }.to_owned(), ""));
    let sound_words: Vec<(&str, &str)> = sound_items.iter().map(|(label, keys)| (label.as_str(), *keys)).collect();
    if let Some(i) = kit::menu(ui, &sound_resp, sound, "Sound tracks", &sound_words) {
        if !live {
            run(s, item, Do::Play);
            s.actions.retain(|action| !matches!(action, Action::PlayToggle));
        }
        if i < tracks.len() {
            if live {
                s.actions.push(Action::PlayTrack(i));
            } else {
                ui.data_mut(|data| data.insert_temp(pending, i));
            }
        } else {
            s.actions.push(Action::PlayMute);
        }
    }

    let saving = s.trim.as_ref().is_some_and(|trim| live && trim.saving);
    let trim_label = if saving { "Saving" } else { "Trim" };
    let trim_w = btn_w(ui, ico::CUT, "Saving", Fill::Raised);
    let trim_r = Rect::from_min_size(pos2(sound.left() - 6.0 - trim_w, y - 15.0), vec2(trim_w, 30.0));
    let trim_resp = btn(ui, trim_r, "trim", ico::CUT, trim_label, Fill::Raised).on_hover_text("Drag the two ends on the bar, then save the part between them");
    let (from, to) = s.trim.as_ref().filter(|_| live).map_or((0.0, length), |trim| (trim.from, trim.to));
    let trim_items = [
        ("Save the part as a copy", ""),
        ("Save it as a GIF", ""),
        ("Save it as WebM (AV1)", ""),
        ("-", ""),
        ("Shrink it to 10 MB for Discord", ""),
        ("Shrink it to 25 MB", ""),
        ("Shrink it to 50 MB", ""),
        ("-", ""),
        ("Keep the whole video", ""),
    ];
    let title = format!("The part between the ends: {}", clock(to - from));
    if let Some(i) = kit::menu(ui, &trim_resp, trim_r, &title, &trim_items) {
        save_part(s, item, i, from, to, length);
    }

    let time = format!("{} / {}", mmss(s.trim.as_ref().filter(|_| live).map_or(0.0, |trim| trim.at) as u32), mmss(length as u32));
    let time_r = Rect::from_min_size(pos2(play.right() + 6.0, y - 15.0), vec2(text_w(ui, "00:00 / 00:00", din(BODY)) + 12.0, 30.0));
    num(p, time_r.center(), Align2::CENTER_CENTER, &time, BODY, MUTED);
    let bar = Rect::from_min_max(pos2(time_r.right() + 6.0, y - 15.0), pos2(trim_r.left() - 12.0, y + 15.0));
    scrub(ui, bar, s, item, length);
}

fn save_part(s: &mut State, item: &Item, i: usize, from: f32, to: f32, length: f32) {
    if i == 8 {
        if let Some(trim) = s.trim.as_mut().filter(|trim| trim.path == item.path) {
            (trim.from, trim.to) = (0.0, trim.length);
        }
        return;
    }
    if s.trim.as_ref().is_some_and(|trim| trim.path == item.path && trim.saving) {
        return;
    }
    let part = (Duration::from_secs_f32(from), Duration::from_secs_f32(to.min(length)));
    let path = item.path.clone();
    let ask = match i {
        0 => {
            let marks = s.details.get(&path).map(|detail| detail.marks.iter().map(|&secs| Duration::from_secs_f32(secs.max(0.0))).collect()).unwrap_or_default();
            Ask::Trim(path, part.0, part.1, marks)
        }
        1 if to - from > 30.0 => return s.say("A GIF can be 30 seconds at most: bring the two ends closer together", true),
        1 => Ask::Gif(path, part.0, part.1),
        2 => {
            s.say("Saving it as an AV1 WebM", false);
            Ask::Webm(path, part.0, part.1)
        }
        _ => {
            let mb = [10u64, 25, 50][(i - 4).min(2)];
            s.say(format!("Shrinking the part to fit under {mb} MB"), false);
            Ask::Shrink(path, part.0, part.1, mb << 20)
        }
    };
    if let Some(trim) = s.trim.as_mut().filter(|trim| trim.path == item.path) {
        trim.saving = true;
    }
    s.actions.push(Action::Ask(ask));
}

fn scrub(ui: &Ui, r: Rect, s: &mut State, item: &Item, length: f32) {
    let track = r.shrink2(vec2(8.0, 0.0));
    let x = |time: f32| lerp(track.left()..=track.right(), (time / length).clamp(0.0, 1.0));
    let id = ui.scope_id().with("library-scrub");
    let resp = ui.interact(r, id, Sense::click_and_drag());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let live = s.trim.as_ref().is_some_and(|trim| trim.path == item.path);
    if !live && (resp.drag_started() || resp.clicked()) {
        s.end_trim();
        s.start_trim(&item.path);
    }
    if let Some(trim) = s.trim.as_mut().filter(|trim| trim.path == item.path) {
        let least = 0.5f32.min(trim.length);
        if resp.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).map_or(0.0, |at| at.x);
            let ends = [(1u8, (x(trim.from) - 4.0 - origin).abs()), (2, (x(trim.to) + 4.0 - origin).abs())];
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
        if sought {
            if trim.at != trim.asked {
                trim.asked = trim.at;
                s.actions.push(Action::PlaySeek(Duration::from_secs_f32(trim.at)));
            }
        } else if !trim.playing && trim.viewable && (trim.at - trim.asked).abs() > 0.004 {
            trim.asked = trim.at;
            s.actions.push(Action::Ask(Ask::Frame(trim.path.clone(), Duration::from_secs_f32(trim.at))));
        }
    }
    let marks = match s.trim.as_ref().filter(|trim| trim.path == item.path) {
        Some(trim) => trim.marks.clone(),
        None => s.details.get(&item.path).map(|detail| detail.marks.clone()).unwrap_or_default(),
    };
    let (from, to, at) = s.trim.as_ref().filter(|trim| trim.path == item.path).map_or((0.0, length, 0.0), |trim| (trim.from, trim.to, trim.at));
    let p = ui.painter();
    let y = r.center().y;
    let line = |a: f32, b: f32| Rect::from_min_max(pos2(a, y - 3.0), pos2(b, y + 3.0));
    p.rect_filled(line(r.left(), r.right()), kit::CORNER, NESTED);
    if from > 0.0 || to < length {
        p.rect_filled(line(x(from), x(to)), kit::CORNER, PRESSED);
    }
    p.rect_filled(line(x(from), x(at).max(x(from))), kit::CORNER, TEXT);
    for mark in marks {
        p.rect_filled(Rect::from_center_size(pos2(x(mark), y), vec2(2.0, 24.0)), kit::CORNER, CLIP);
    }
    let stroke = Stroke::new(1.5, TEXT);
    p.rect_stroke(Rect::from_min_max(pos2(x(from) - 8.0, y - 13.0), pos2(x(from), y + 13.0)), kit::CORNER, stroke, StrokeKind::Inside);
    p.rect_stroke(Rect::from_min_max(pos2(x(to), y - 13.0), pos2(x(to) + 8.0, y + 13.0)), kit::CORNER, stroke, StrokeKind::Inside);
    p.rect_filled(Rect::from_center_size(pos2(x(at), y), Vec2::splat(14.0)), kit::CORNER, TEXT);
}

fn strip(ui: &mut Ui, r: Rect, s: &mut State, shown: &[usize]) {
    if shown.is_empty() {
        s.hover_scrub = None;
        let why = if s.items.is_empty() { "Nothing saved yet" } else { "No file matches" };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, why, f(BODY), FAINT);
        return;
    }
    let sessions = group_sessions(&s.items, shown);
    let now = SystemTime::now();
    let (ty, tm, td, ..) = win::local(now);
    let (yy, ym, yd, ..) = win::local(now.checked_sub(Duration::from_secs(86_400)).unwrap_or(now));
    let mut days: Vec<((u16, u16, u16), Vec<&Session>)> = Vec::new();
    for session in &sessions {
        match days.last_mut() {
            Some((day, list)) if *day == session.day => list.push(session),
            _ => days.push((session.day, vec![session])),
        }
    }
    let group_w = |n: usize| n as f32 * CARD.x + n.saturating_sub(1) as f32 * 8.0;
    let content = days.iter().map(|(_, list)| group_w(list.len())).sum::<f32>() + days.len().saturating_sub(1) as f32 * 17.0 + 8.0;
    let id = ui.scope_id().with("library-strip");
    let mut offset = ui.data(|data| data.get_temp::<f32>(id)).unwrap_or(0.0);
    if ui.rect_contains_pointer(r) {
        let wheel = ui.input(|i| i.smooth_scroll_delta);
        offset -= wheel.x + wheel.y;
    }
    let most = (content - r.width()).max(0.0);
    let seen_id = id.with("selected");
    if ui.data(|data| data.get_temp::<Option<PathBuf>>(seen_id)) != Some(s.selected.clone()) {
        ui.data_mut(|data| data.insert_temp(seen_id, s.selected.clone()));
        let mut at = 4.0;
        for (_, list) in &days {
            for session in list {
                if session.angles.iter().any(|&a| Some(&s.items[a].path) == s.selected.as_ref()) {
                    if at < offset + 24.0 {
                        offset = at - 24.0;
                    } else if at + CARD.x > offset + r.width() - 48.0 {
                        offset = at + CARD.x - r.width() + 48.0;
                    }
                }
                at += CARD.x + 8.0;
            }
            at += 9.0;
        }
    }
    offset = offset.clamp(0.0, most);
    ui.data_mut(|data| data.insert_temp(id, offset));
    let mut child = ui.new_child(UiBuilder::new().max_rect(r).id_salt("strip"));
    child.set_clip_rect(r.intersect(ui.clip_rect()));
    let mut x = r.left() + 4.0 - offset;
    let mut hovered = false;
    for (n, (day, list)) in days.iter().enumerate() {
        let w = group_w(list.len());
        if n > 0 {
            child.painter().vline(x - 9.0, (r.top() + 2.0)..=r.bottom(), Stroke::new(1.0, STROKE));
        }
        if x + w >= r.left() && x <= r.right() {
            child.painter().text(pos2(x + 6.0, r.top() + 8.0), Align2::LEFT_CENTER, day_label(*day, (ty, tm, td), (yy, ym, yd)), f(SMALL), FAINT);
        }
        for (i, session) in list.iter().enumerate() {
            let card_r = Rect::from_min_size(pos2(x + i as f32 * (CARD.x + 8.0), r.top() + DAY), CARD);
            if card_r.right() >= r.left() && card_r.left() <= r.right() {
                hovered |= card(&child, card_r, s, session);
            }
        }
        x += w + 17.0;
    }
    if !hovered {
        s.hover_scrub = None;
    }
    if offset > 0.5 {
        fade(ui.painter(), r, GROUND, Align2::LEFT_CENTER, 24.0_f32.min(offset));
    }
    if most - offset > 0.5 {
        fade(ui.painter(), r, GROUND, Align2::RIGHT_CENTER, 48.0_f32.min(most - offset));
    }
}

/// The file's thumbnail in `r`, or a glyph for its kind while Windows has none.
fn thumbnail(ui: &Ui, r: Rect, s: &mut State, item: &Item) {
    ui.painter().rect_filled(r, kit::CORNER, WELL);
    match s.thumbnail(&item.path) {
        Some(texture) => drop(ui.painter().add(epaint::RectShape::filled(r, kit::CORNER, Color32::WHITE).with_texture(texture.id(), crop(texture.size_vec2(), r.size())))),
        None => drop(ui.painter().text(r.center(), Align2::CENTER_CENTER, if item.kind == FileKind::Screenshot { ico::CAMERA } else { ico::VIDEO }, icon(20.0), FAINT)),
    }
}

fn crop(size: Vec2, frame: Vec2) -> Rect {
    let (picture, wanted) = (size.x / size.y.max(1.0), frame.x / frame.y.max(1.0));
    if picture > wanted {
        let keep = wanted / picture;
        Rect::from_min_max(pos2((1.0 - keep) / 2.0, 0.0), pos2((1.0 + keep) / 2.0, 1.0))
    } else {
        let keep = picture / wanted;
        Rect::from_min_max(pos2(0.0, (1.0 - keep) / 2.0), pos2(1.0, (1.0 + keep) / 2.0))
    }
}

fn card(ui: &Ui, r: Rect, s: &mut State, session: &Session) -> bool {
    let i = session.primary;
    let item = s.items[i].clone();
    let resp = ui.interact(r, ui.scope_id().with(("file", &item.path)), Sense::click());
    let picked = session.angles.iter().any(|&a| {
        let path = &s.items[a].path;
        s.selected.as_ref() == Some(path) || s.also.contains(path)
    });
    if picked || resp.hovered() {
        ui.painter().rect_filled(r, kit::CORNER, if picked { NESTED } else { RAISED });
    }
    let pic = Rect::from_min_size(r.min + vec2(4.0, 4.0), vec2(r.width() - 8.0, 80.0));
    let info = s.details.get(&item.path).and_then(|detail| detail.info.clone());

    let mut scrubbing = None;
    if let Some(length) = info.as_ref().map(|info| info.length.as_secs_f32()).filter(|&length| length >= 1.0 && item.kind != FileKind::Screenshot) {
        if let Some(pointer) = ui.ctx().pointer_hover_pos().filter(|&at| pic.contains(at) && ui.clip_rect().contains(at)) {
            let frac = ((pointer.x - pic.left()) / pic.width()).clamp(0.0, 1.0);
            scrubbing = Some((frac, (frac * length) as u32));
            let ask = match &s.hover_scrub {
                Some((path, asked, before, _)) if *path == item.path => s.t - *asked >= 0.16 && (frac - *before).abs() >= 0.04,
                _ => true,
            };
            if ask {
                let kept = s.hover_scrub.as_ref().filter(|(path, ..)| *path == item.path).and_then(|(.., texture)| texture.clone());
                s.hover_scrub = Some((item.path.clone(), s.t, frac, kept));
                s.actions.push(Action::Ask(Ask::HoverFrame(item.path.clone(), Duration::from_secs_f32(frac * length))));
            }
        }
    }
    let hover_texture = scrubbing.and_then(|_| s.hover_scrub.as_ref().filter(|(path, ..)| *path == item.path).and_then(|(.., texture)| texture.clone()));
    let p = ui.painter();
    match hover_texture {
        Some(texture) => {
            p.rect_filled(pic, kit::CORNER, WELL);
            p.add(epaint::RectShape::filled(pic, kit::CORNER, Color32::WHITE).with_texture(texture.id(), crop(texture.size_vec2(), pic.size())));
        }
        None => thumbnail(ui, pic, s, &item),
    }
    if let Some((frac, _)) = scrubbing {
        let bar = Rect::from_min_max(pos2(pic.left() + 6.0, pic.bottom() - 6.0), pos2(pic.right() - 6.0, pic.bottom() - 3.0));
        p.rect_filled(bar, kit::CORNER, Color32::from_black_alpha(160));
        p.rect_filled(Rect::from_min_max(bar.min, pos2(lerp(bar.left()..=bar.right(), frac), bar.bottom())), kit::CORNER, TEXT);
    }
    let tag = |p: &Painter, at: Pos2, anchor: Align2, words: &str| {
        let size = vec2(text_w(ui, words, din(11.0)) + 8.0, 17.0);
        let back = anchor.anchor_size(at, size);
        p.rect_filled(back, kit::CORNER, Color32::from_rgba_unmultiplied(6, 6, 7, 204));
        num(p, back.center(), Align2::CENTER_CENTER, words, 11.0, TEXT);
    };
    if session.angles.len() > 1 {
        let words = format!("{} angles", session.angles.len());
        let size = vec2(text_w(ui, &words, f(11.0)) + 10.0, 17.0);
        let back = Rect::from_min_size(pic.min + vec2(4.0, 4.0), size);
        p.rect_filled(back, kit::CORNER, Color32::from_rgba_unmultiplied(6, 6, 7, 204));
        p.text(back.center() - vec2(0.0, 0.5), Align2::CENTER_CENTER, words, f(11.0), TEXT);
    }
    if let Some(length) = info.as_ref().map(|info| info.length).filter(|length| !length.is_zero() && item.kind != FileKind::Screenshot) {
        let words = match scrubbing {
            Some((_, at)) => format!("{} / {}", mmss(at), mmss(length.as_secs() as u32)),
            None => mmss(length.as_secs() as u32),
        };
        tag(p, pic.right_bottom() - vec2(4.0, 4.0 + if scrubbing.is_some() { 6.0 } else { 0.0 }), Align2::RIGHT_BOTTOM, &words);
    }
    let favourite = s.favorites.contains(&item.path);
    if favourite || resp.hovered() || ui.rect_contains_pointer(r) {
        let star = Rect::from_min_size(pos2(pic.right() - 26.0, pic.top() + 4.0), vec2(22.0, 22.0));
        let hit = ui.interact(star, ui.scope_id().with(("star", &item.path)), Sense::click());
        if favourite || hit.hovered() || ui.rect_contains_pointer(r) {
            p.rect_filled(star, kit::CORNER, Color32::from_rgba_unmultiplied(6, 6, 7, 204));
            p.text(star.center(), Align2::CENTER_CENTER, if favourite { ico::STAR_FILL } else { ico::STAR }, icon(12.0), if favourite || hit.hovered() { TEXT } else { MUTED });
        }
        if hit.on_hover_text(if favourite { "Remove from favourites" } else { "Add to favourites" }).clicked() {
            s.favor(&item.path);
        }
    }
    let y = pic.bottom() + 15.0;
    dot(p, pos2(r.left() + 9.5, y), kind_colour(item.kind));
    p.text(pos2(r.left() + 19.0, y - 1.0), Align2::LEFT_CENTER, elide(ui, &item.title(), f(12.5), r.width() - 25.0), f(12.5), TEXT);
    let bytes: u64 = session.angles.iter().map(|&a| s.items[a].bytes).sum();
    let about = format!("{}, {}", ago(item.modified), size(bytes));
    p.text(pos2(r.left() + 6.0, y + 18.0), Align2::LEFT_CENTER, elide(ui, &about, f(SMALL), r.width() - 12.0), f(SMALL), FAINT);

    if resp.double_clicked() {
        run(s, &item, Do::Play);
    } else if resp.clicked() {
        s.pick(&item.path, ui.input(|i| i.modifiers.command));
    }
    context_menu(ui, &resp, s, &item);
    scrubbing.is_some()
}

enum Value {
    Words(String),
    Number(String),
    Kind(Color32, &'static str),
}

fn kv(ui: &mut Ui, key: &str, value: Value) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let p = ui.painter();
    let (left, right) = (r.left() + 8.0, r.right() - 8.0);
    p.text(pos2(left, r.center().y - 1.0), Align2::LEFT_CENTER, key, f(BODY), FAINT);
    let room = r.width() - 16.0 - text_w(ui, key, f(BODY)) - 16.0;
    match value {
        Value::Words(words) => drop(p.text(pos2(right, r.center().y - 1.0), Align2::RIGHT_CENTER, elide(ui, &words, f(BODY), room), f(BODY), TEXT)),
        Value::Number(words) => drop(num(p, pos2(right, r.center().y), Align2::RIGHT_CENTER, &words, BODY, TEXT)),
        Value::Kind(colour, words) => {
            let at = p.text(pos2(right, r.center().y - 1.0), Align2::RIGHT_CENTER, words, f(BODY), TEXT);
            dot(p, pos2(at.left() - 8.0, r.center().y), colour);
        }
    }
}

fn heading(ui: &mut Ui, words: &str, action: &str) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    sub(ui.painter(), pos2(r.left() + 8.0, r.bottom() - 10.0), words);
    !action.is_empty() && link(ui, pos2(r.right() - 2.0, r.bottom() - 10.0), ("heading", words), action).clicked()
}

fn chips(ui: &mut Ui, list: &[(Option<Color32>, String, bool)], salt: &str) -> Option<usize> {
    let width = ui.available_width() - 16.0;
    let measure = |(colour, words, number): &(Option<Color32>, String, bool)| text_w(ui, words, if *number { din(SMALL) } else { f(SMALL) }) + 16.0 + if colour.is_some() { 12.0 } else { 0.0 };
    let widths: Vec<f32> = list.iter().map(measure).collect();
    let (mut x, mut lines) = (0.0, 1);
    for &w in &widths {
        if x > 0.0 && x + w > width {
            (x, lines) = (0.0, lines + 1);
        }
        x += w + 5.0;
    }
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), lines as f32 * 28.0 + 2.0), Sense::hover());
    let (mut at, mut hit) = (pos2(r.left() + 8.0, r.top() + 2.0), None);
    for (i, (chip, &w)) in list.iter().zip(&widths).enumerate() {
        if at.x > r.left() + 8.0 && at.x + w > r.left() + 8.0 + width {
            at = pos2(r.left() + 8.0, at.y + 28.0);
        }
        let back = Rect::from_min_size(at, vec2(w, 23.0));
        let resp = ui.interact(back, ui.scope_id().with((salt, i)), Sense::click());
        ui.painter().rect_filled(back, kit::CORNER, if resp.hovered() { NESTED } else { RAISED });
        let mut x = back.left() + 8.0;
        if let Some(colour) = chip.0 {
            dot(ui.painter(), pos2(x + 3.5, back.center().y), colour);
            x += 12.0;
        }
        if chip.2 {
            num(ui.painter(), pos2(x, back.center().y), Align2::LEFT_CENTER, &chip.1, SMALL, TEXT);
        } else {
            ui.painter().text(pos2(x, back.center().y - 1.0), Align2::LEFT_CENTER, &chip.1, f(SMALL), MUTED);
        }
        if resp.clicked() {
            hit = Some(i);
        }
        at.x += w + 5.0;
    }
    hit
}

fn details(ui: &mut Ui, r: Rect, s: &mut State, item: &Item) {
    let p = ui.painter().clone();
    let inner = tray(&p, r, kind_colour(item.kind), "Details", "");
    let favourite = s.favorites.contains(&item.path);
    let star = Rect::from_center_size(pos2(r.right() - 25.0, r.top() + 25.0), vec2(30.0, 30.0));
    if btn(ui, star, "details-star", if favourite { ico::STAR_FILL } else { ico::STAR }, "", Fill::Bare).on_hover_text(if favourite { "Remove from favourites" } else { "Add to favourites" }).clicked() {
        s.favor(&item.path);
    }
    let info = s.details.get(&item.path).and_then(|detail| detail.info.clone());
    let marks = s.details.get(&item.path).map(|detail| detail.marks.clone()).unwrap_or_default();
    let video = item.kind != FileKind::Screenshot;
    let mut child = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(inner.left(), inner.top() - 6.0), inner.max)).id_salt(("details", &item.path)));
    let faded = ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        kv(ui, "Kind", Value::Kind(kind_colour(item.kind), kind_name(item)));
        kv(ui, "Made in", Value::Words(if item.app.is_empty() { "The desktop".to_owned() } else { item.app.clone() }));
        kv(ui, "Saved", Value::Words(when(item.modified)));
        kv(ui, "Size", Value::Number(size(item.bytes)));
        match &info {
            Some(info) => {
                if video {
                    kv(ui, "Length", Value::Number(mmss(info.length.as_secs() as u32)));
                }
                kv(ui, "Picture", Value::Number(format!("{}×{}", info.size.0, info.size.1)));
                if video {
                    kv(ui, "Frame rate", Value::Number(format!("{:.0} fps", info.fps)));
                }
                if !info.codec.is_empty() {
                    kv(ui, "Format", Value::Words(info.codec.clone()));
                }
                if video {
                    kv(ui, "Sound tracks", Value::Number(info.audio_tracks.to_string()));
                    if !info.audio_track_names.is_empty() {
                        ui.add_space(3.0);
                        let names: Vec<_> = info.audio_track_names.iter().map(|name| (None, name.clone(), false)).collect();
                        chips(ui, &names, "tracks");
                    }
                }
            }
            None => kv(ui, "What it holds", Value::Words("Reading".to_owned())),
        }
        if video && !marks.is_empty() {
            if heading(ui, "Bookmarks", "Export .edl") {
                run(s, item, Do::Edl);
            }
            let list: Vec<_> = marks.iter().map(|&mark| (Some(CLIP), mmss(mark as u32), true)).collect();
            if let Some(i) = chips(ui, &list, "marks") {
                if s.trim.as_ref().is_none_or(|trim| trim.path != item.path) {
                    s.end_trim();
                    s.start_trim(&item.path);
                }
                if let Some(trim) = s.trim.as_mut() {
                    trim.at = marks[i].min(trim.length);
                    s.actions.push(Action::PlaySeek(Duration::from_secs_f32(trim.at)));
                }
            }
        }
        let mates = angles(s, item);
        if mates.len() > 1 {
            if heading(ui, "Angles saved with it", "Pick all") {
                run(s, item, Do::Angles);
            }
            let list: Vec<_> = mates.iter().map(|(name, path)| ((*path == item.path).then_some(TEXT), name.clone(), false)).collect();
            if let Some(i) = chips(ui, &list, "angles") {
                s.pick(&mates[i].1, false);
            }
        }
        let gif = item.path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("gif"));
        if !video && !gif {
            let still = s.still.as_ref().filter(|still| still.path == item.path);
            let words = still.and_then(|still| still.words.clone()).filter(|words| !words.trim().is_empty());
            let read = still.is_some_and(|still| still.read);
            if heading(ui, "Text in the picture", if words.is_some() { "Copy" } else { "" }) {
                run(s, item, Do::CopyText);
            }
            let shown = words.clone().unwrap_or_else(|| if read { "Windows found no words in it".to_owned() } else { "Reading the words".to_owned() });
            let width = ui.available_width() - 36.0;
            let galley = ui.painter().layout(shown, f(BODY), if words.is_some() { TEXT } else { FAINT }, width);
            let height = galley.size().y.min(6.0 * 18.5);
            let (well, _) = ui.allocate_exact_size(vec2(ui.available_width(), height + 16.0), Sense::hover());
            let well = well.shrink2(vec2(8.0, 0.0));
            ui.painter().rect_filled(well, kit::CORNER, WELL);
            ui.painter().with_clip_rect(well.shrink(6.0)).galley(well.min + vec2(10.0, 8.0), galley, TEXT);
        }
        heading(ui, "Tags", "");
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        let tags = s.tags.entry(item.path.clone()).or_default();
        let hint = "Your own words, to search for";
        if field(ui, line.shrink2(vec2(8.0, 0.0)), ico::TAG, tags, hint, false).lost_focus() {
            s.changed = true;
        }
        ui.add_space(4.0);
    });
    fade_scroll(child.painter(), &faded, SURFACE);
}

fn share_height(item: &Item, s: &State) -> f32 {
    let rows = share_rows(item, s).len() as f32;
    let shrink = if length_of(s, &item.path).is_some() && item.kind != FileKind::Screenshot { 64.0 } else { 0.0 };
    42.0 + shrink + rows * 32.0 + 8.0
}

fn share_rows(item: &Item, s: &State) -> Vec<(&'static str, &'static str, &'static str, Do)> {
    let mut rows = vec![(ico::POP_OUT, "Open in its program", "", Do::Open)];
    if item.kind == FileKind::Screenshot {
        rows.push((ico::COPY, "Copy the picture", "Ctrl C", Do::CopyFile));
    } else {
        rows.push((ico::COPY, "Copy the file", "Ctrl C", Do::CopyFile));
    }
    rows.push((ico::FOLDER, "Show in Explorer", "", Do::Reveal));
    if item.kind != FileKind::Screenshot && s.details.get(&item.path).is_some_and(|detail| detail.info.is_some()) {
        rows.push((ico::CHECK, "Check the file is whole", "", Do::Verify));
    }
    rows.push((ico::DELETE, "Delete to the Recycle Bin", "Del", Do::Delete));
    rows
}

fn share(ui: &Ui, r: Rect, s: &mut State, item: &Item) {
    let p = ui.painter();
    let inner = tray(p, r, TEXT, "Share", "");
    let mut y = inner.top();
    if length_of(s, &item.path).is_some() && item.kind != FileKind::Screenshot {
        sub(p, pos2(inner.left() + 8.0, y + 6.0), "Shrink for Discord");
        y += 20.0;
        let w = (inner.width() - 16.0 - 12.0) / 3.0;
        for (i, mb) in [10u64, 25, 50].into_iter().enumerate() {
            let at = Rect::from_min_size(pos2(inner.left() + 8.0 + i as f32 * (w + 6.0), y), vec2(w, 30.0));
            if btn(ui, at, ("shrink", mb), "", &format!("{mb} MB"), Fill::Raised).on_hover_text(format!("A copy re-encoded on the graphics card to fit under {mb} MB")).clicked() {
                run(s, item, Do::Shrink(mb));
            }
        }
        y += 44.0;
    }
    for (glyph, words, keys, what) in share_rows(item, s) {
        let row = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), 32.0));
        if share_row(ui, row, glyph, words, keys).clicked() {
            run(s, item, what);
        }
        y += 32.0;
    }
}

fn share_row(ui: &Ui, r: Rect, glyph: &str, words: &str, keys: &str) -> Response {
    let resp = list_row(ui, r, ("share", words), false);
    let p = ui.painter();
    p.text(pos2(r.left() + 15.0, r.center().y), Align2::CENTER_CENTER, glyph, icon(14.0), TEXT);
    p.text(pos2(r.left() + 32.0, r.center().y - 1.0), Align2::LEFT_CENTER, words, f(BODY), TEXT);
    if !keys.is_empty() {
        p.text(pos2(r.right() - 8.0, r.center().y - 1.0), Align2::RIGHT_CENTER, keys, f(SMALL), FAINT);
    }
    resp
}

fn several(ui: &mut Ui, right: Rect, s: &mut State) {
    let files = s.picked_files();
    let picked: Vec<Item> = s.items.iter().filter(|item| files.contains(&item.path)).cloned().collect();
    let Some(first) = picked.first().cloned() else { return };
    let rows = menu_for(s, &first).into_iter().filter(|(_, _, what)| what.is_some()).collect::<Vec<_>>();
    let share_h = 42.0 + rows.len() as f32 * 32.0 + 8.0;
    let details_r = Rect::from_min_max(right.min, pos2(right.right(), right.bottom() - share_h - 12.0));
    let p = ui.painter().clone();
    let inner = tray(&p, details_r, TEXT, &plural(files.len(), "file picked", "files picked"), "");
    let mut child = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(inner.left(), inner.top() - 6.0), inner.max)).id_salt("several"));
    child.spacing_mut().item_spacing.y = 0.0;
    for (kind, words) in [(FileKind::Clip, "Clips"), (FileKind::Recording, "Recordings"), (FileKind::Screenshot, "Screenshots")] {
        let n = picked.iter().filter(|item| item.kind == kind).count();
        if n > 0 {
            kv(&mut child, words, Value::Number(n.to_string()));
        }
    }
    kv(&mut child, "Size", Value::Number(size(picked.iter().map(|item| item.bytes).sum())));
    let seconds: u64 = picked.iter().filter(|item| item.kind != FileKind::Screenshot).filter_map(|item| s.details.get(&item.path).and_then(|detail| detail.info.as_ref())).map(|info| info.length.as_secs()).sum();
    if seconds > 0 {
        kv(&mut child, "Length", Value::Number(mmss(seconds as u32)));
    }
    let note = child.painter().layout("Ctrl and a click adds a file or takes it out. A click alone picks one".to_owned(), f(SMALL), FAINT, inner.width() - 16.0);
    let (r, _) = child.allocate_exact_size(vec2(inner.width(), note.size().y + 16.0), Sense::hover());
    child.painter().galley(r.min + vec2(8.0, 10.0), note, FAINT);
    heading(&mut child, "Picked", "");
    let list = Rect::from_min_max(pos2(inner.left(), child.cursor().top()), inner.max);
    let mut listed = child.new_child(UiBuilder::new().max_rect(list).id_salt("several-list"));
    let faded = ScrollArea::vertical().auto_shrink(false).show(&mut listed, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for item in &picked {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            if filter_row(ui, r, ("picked", &item.path), Mark::Dot(kind_colour(item.kind)), &item.title(), None, false).on_hover_text("Shows this one alone").clicked() {
                s.pick(&item.path, false);
            }
            num(ui.painter(), pos2(r.right() - 8.0, r.center().y), Align2::RIGHT_CENTER, &size(item.bytes), SMALL, MUTED);
        }
    });
    fade_scroll(listed.painter(), &faded, SURFACE);

    let share_r = Rect::from_min_max(pos2(right.left(), details_r.bottom() + 12.0), right.max);
    let inner = tray(&p, share_r, TEXT, "Share", "");
    let glyph = |what: Do| match what {
        Do::Favour => ico::STAR,
        Do::CopyFile => ico::COPY,
        Do::CopyOut => ico::FOLDER,
        Do::Delete => ico::DELETE,
        _ => ico::CLOSE,
    };
    for (n, (words, keys, what)) in rows.into_iter().enumerate() {
        let Some(what) = what else { continue };
        let row = Rect::from_min_size(pos2(inner.left(), inner.top() + n as f32 * 32.0), vec2(inner.width(), 32.0));
        if share_row(ui, row, glyph(what), &words, keys).clicked() {
            run(s, &first, what);
        }
    }
}

/// A time in a video, to a tenth of a second: "1:02.5".
fn clock(seconds: f32) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u32;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(name: &str, app: &str, kind: FileKind) -> Item {
        Item { path: PathBuf::from(format!("C:\\Clips\\{app}\\{name}.mp4")), name: name.into(), app: app.into(), kind, bytes: 1000, modified: SystemTime::UNIX_EPOCH }
    }

    #[test]
    fn del_deletes_the_picked_file_once_and_never_one_picked_for_it() {
        use crate::{layout, state::Page};
        use std::{cell::RefCell, rc::Rc};
        let mut made = State::new(PathBuf::from("C:\\Clips"));
        made.items = ["A", "B", "C"].map(|name| mk(name, "Game", FileKind::Clip)).to_vec();
        let paths: Vec<PathBuf> = made.items.iter().map(|item| item.path.clone()).collect();
        let state = Rc::new(RefCell::new(made));
        let (shown, mut ready) = (state.clone(), false);
        let window = Rect::from_min_size(Pos2::ZERO, layout::DESIGN);
        let mut harness = egui_kittest::Harness::builder().with_size(layout::DESIGN).build_ui(move |ui| {
            if !std::mem::replace(&mut ready, true) {
                return kit::install(ui.ctx());
            }
            let ui = &mut ui.new_child(UiBuilder::new().max_rect(window));
            show(ui, layout::body(window, Page::Library, false), &mut shown.borrow_mut());
        });
        let deleted = |state: &Rc<RefCell<State>>| state.borrow_mut().actions.drain(..).filter_map(|action| if let Action::Delete(path) = action { Some(path) } else { None }).collect::<Vec<_>>();
        harness.run_steps(2);
        assert_eq!(state.borrow().selected.as_ref(), Some(&paths[0]), "the newest is picked when the page opens");

        deleted(&state);
        let delete = |pressed: bool| Event::Key { key: Key::Delete, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        harness.event(delete(true));
        harness.run_steps(2);
        assert_eq!(deleted(&state), [paths[0].clone()]);
        assert_eq!(state.borrow().selected.as_ref(), Some(&paths[1]), "its neighbour is picked after it");
        for _ in 0..3 {
            harness.event(delete(true));
            harness.run_steps(1);
        }
        harness.event(delete(false));
        harness.run_steps(2);
        assert!(deleted(&state).is_empty(), "a held key deletes nothing more");

        let left = state.borrow().items[1..].to_vec();
        state.borrow_mut().apply_scan(left);
        state.borrow_mut().selected = None;
        harness.run_steps(2);
        harness.key_press(Key::Delete);
        harness.run_steps(2);
        assert!(state.borrow().selected.is_none(), "nothing is picked again while the page stays open");
        assert!(deleted(&state).is_empty(), "Del with nothing picked deletes nothing");
    }

    #[test]
    fn a_files_menu_stays_with_its_file_when_a_new_one_arrives() {
        use crate::{layout, state::Page};
        use std::{cell::RefCell, rc::Rc};
        let mut made = State::new(PathBuf::from("C:\\Clips"));
        made.items = ["B", "C"].map(|name| mk(name, "Game", FileKind::Clip)).to_vec();
        let target = made.items[1].path.clone();
        let state = Rc::new(RefCell::new(made));
        let (shown, mut ready) = (state.clone(), false);
        let window = Rect::from_min_size(Pos2::ZERO, layout::DESIGN);
        let body = layout::body(window, Page::Library, false);
        let mut harness = egui_kittest::Harness::builder().with_size(layout::DESIGN).build_ui(move |ui| {
            if !std::mem::replace(&mut ready, true) {
                return kit::install(ui.ctx());
            }
            let ui = &mut ui.new_child(UiBuilder::new().max_rect(window));
            show(ui, body, &mut shown.borrow_mut());
        });
        harness.run_steps(2);
        let card = |i: f32| pos2(body.centre.left() + 4.0 + i * (CARD.x + 8.0) + CARD.x / 2.0, body.centre.bottom() - 20.0);
        let right_click = |pressed| Event::PointerButton { pos: card(1.0), button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        harness.hover_at(card(1.0));
        harness.event(right_click(true));
        harness.event(right_click(false));
        harness.run_steps(2);
        assert_eq!(state.borrow().selected.as_ref(), Some(&target));

        let mut items = vec![mk("A", "Game", FileKind::Clip)];
        items.extend(state.borrow().items.iter().cloned());
        state.borrow_mut().apply_scan(items);
        harness.run_steps(2);
        let menu = harness.ctx.memory(|memory| memory.areas().visible_layer_ids().into_iter().filter(|layer| layer.order == Order::Foreground).find_map(|layer| memory.area_rect(layer.id))).expect("the menu is still open");
        let delete = pos2(menu.center().x, menu.bottom() - 6.0 - 16.0);
        state.borrow_mut().actions.clear();
        harness.hover_at(delete);
        harness.drag_at(delete);
        harness.drop_at(delete);
        harness.run_steps(2);
        let deleted: Vec<PathBuf> = state.borrow().actions.iter().filter_map(|action| if let Action::Delete(path) = action { Some(path.clone()) } else { None }).collect();
        assert_eq!(deleted, [target]);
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