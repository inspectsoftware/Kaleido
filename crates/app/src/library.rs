//! The library: every saved file as a card with its thumbnail, a search box and
//! two filters above them, and the picked file's details on the right.
use crate::{
    kit::*,
    state::{Action, FileKind, Item, State},
    win,
};
use eframe::egui::*;
use glassview_engine::Info;
use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, Sender, channel},
    time::SystemTime,
};

/// What the reader thread got out of a file.
pub enum Found {
    Info(Option<Info>),
    /// Width, height and RGBA pixels.
    Thumbnail(Option<(usize, usize, Vec<u8>)>),
}

/// Asks go in as a file and whether its thumbnail is wanted (or else what it
/// holds); answers come out.
pub type Reader = (Sender<(PathBuf, bool)>, Receiver<(PathBuf, Found)>);

/// Starts the thread that reads files, so that a slow disk or a large file never
/// holds up the window. It ends when the sender is dropped. A thumbnail is the
/// one the engine kept in `thumbs` when it made the file, or else Windows' own.
pub fn reader(thumbs: Option<PathBuf>, wake: impl Fn() + Send + 'static) -> Reader {
    let (ask, asked) = channel::<(PathBuf, bool)>();
    let (tell, told) = channel();
    std::thread::spawn(move || {
        for (path, thumbnail) in asked {
            let found = if thumbnail {
                let own = thumbs.as_ref().map(|thumbs| glassview_engine::thumbnail_file(thumbs, &path)).filter(|own| own.exists());
                Found::Thumbnail(own.and_then(|own| win::thumbnail(&own, 384, 216)).or_else(|| win::thumbnail(&path, 384, 216)))
            } else {
                Found::Info(glassview_engine::probe(&path))
            };
            if tell.send((path, found)).is_err() {
                break;
            }
            wake();
        }
    });
    (ask, told)
}

/// Puts what the reader has found into the state the window draws.
pub fn take(reader: &Reader, s: &mut State, ctx: &Context) {
    for (path, found) in reader.1.try_iter() {
        // A file that changed or went while it was being read: the answer is stale.
        let Some(detail) = s.details.get_mut(&path) else { continue };
        match found {
            Found::Info(info) => detail.info = info,
            Found::Thumbnail(Some((width, height, rgba))) => {
                let picture = ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                detail.thumb = Some(ctx.load_texture("thumbnail", picture, TextureOptions::LINEAR));
            }
            Found::Thumbnail(None) => {}
        }
    }
}

pub fn show(ui: &mut Ui, main: Rect, side: Rect, s: &mut State) {
    s.read_new();
    let bar = Rect::from_min_size(main.min, vec2(main.width(), 34.0));
    toolbar(ui, bar, s);
    cards(ui, Rect::from_min_max(pos2(main.left(), bar.bottom() + GAP), main.max), s);
    details(ui, side, s);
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
fn ago(time: SystemTime) -> String {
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
    ui.painter().rect_filled(r, R - 2.0, Color32::BLACK);
    match s.thumbnail(&item.path) {
        Some(texture) => drop(picture(ui, r, &texture)),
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
    ScrollArea::vertical().auto_shrink(false).show_rows(&mut child, h, shown.len().div_ceil(columns), |ui, rows| {
        for row in rows {
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            for (column, &i) in shown[row * columns..].iter().take(columns).enumerate() {
                file_card(ui, Rect::from_min_size(pos2(line.left() + (w + GAP) * column as f32, line.top()), vec2(w, h)), s, i);
            }
        }
    });
}

/// One file: a click picks it, a double click plays it, the star keeps it.
fn file_card(ui: &Ui, r: Rect, s: &mut State, i: usize) {
    let item = s.items[i].clone();
    let resp = ui.interact(r, ui.scope_id().with(("file", i)), Sense::click());
    let picked = s.selected.as_ref() == Some(&item.path);
    let over = ui.rect_contains_pointer(r);
    card(ui, r, if over || picked { RAISED } else { PANEL });
    let p = ui.painter();
    if picked {
        p.rect_stroke(r, R, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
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
        s.selected = Some(item.path);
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

    let picked = s.selected.as_ref().and_then(|path| s.items.iter().find(|item| &item.path == path)).cloned();
    let Some(item) = picked else {
        p.text(pos2(inner.center().x, (inner.top() + foot.top()) / 2.0), Align2::CENTER_CENTER, "Pick a file to see what it holds", f(13.5), FAINT);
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
    for (key, value) in &rows {
        kv(ui, Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), 22.0)), key, &elide(ui, value, mono(12.0), inner.width() - 110.0));
        y += 22.0;
    }

    let mut row = Row(Rect::from_min_size(pos2(inner.left(), y + 10.0), vec2(inner.width(), 34.0)));
    let play = if item.kind == FileKind::Screenshot { "Open" } else { "Play" };
    if button(ui, row.left(button_w(ui, ico::PLAY, play, false)), "play", ico::PLAY, play, false, Kind::Plain).clicked() {
        s.actions.push(Action::Open(item.path.clone()));
    }
    if button(ui, row.left(button_w(ui, ico::FOLDER, "Show in folder", false)), "reveal", ico::FOLDER, "Show in folder", false, Kind::Plain).clicked() {
        s.actions.push(Action::Reveal(item.path.clone()));
    }
    if icon_button(ui, row.right(34.0), "delete", ico::DELETE).on_hover_text("Move to the Recycle Bin").clicked() {
        s.actions.push(Action::Delete(item.path.clone()));
    }
    let favorite = s.favorites.contains(&item.path);
    if icon_button(ui, row.right(34.0), "favorite", if favorite { ico::STAR_FILL } else { ico::STAR }).on_hover_text(if favorite { "Remove from favorites" } else { "Add to favorites" }).clicked() {
        s.favor(&item.path);
    }
}
