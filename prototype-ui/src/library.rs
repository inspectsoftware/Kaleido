//! Variant B, "Library": the clips are the app. A grid of what you captured, with
//! the trimmer beside it; capture shrinks to a status line and two buttons.
//! Primary affordance: the clip grid.
use crate::{fake::Fake, kit::*};
use eframe::egui::*;

pub fn show(ui: &mut Ui, s: &mut Fake) {
    let full = ui.max_rect();
    let rail = Rect::from_min_size(full.min, vec2(56.0, full.height()));
    nav_rail(ui, rail, s);

    let main = Rect::from_min_max(pos2(rail.right() + 12.0, full.top() + 12.0), full.max - vec2(12.0, 12.0));
    let head = Rect::from_min_size(main.min, vec2(main.width(), 34.0));
    header(ui, head, s);
    let tools = Rect::from_min_size(pos2(main.left(), head.bottom() + 10.0), vec2(main.width(), 34.0));
    let filters = ["All", "Clips", "Recordings", "Screenshots"];
    if let Some(i) = segmented(ui, Rect::from_min_size(tools.min, vec2(seg_w(ui, &filters), 34.0)), "filter", &filters, s.filter) {
        s.filter = i;
    }

    let detail_w = (main.width() * 0.42).clamp(360.0, 520.0);
    let detail = Rect::from_min_max(pos2(main.right() - detail_w, tools.top()), main.max);
    let search = Rect::from_min_max(pos2(detail.left() - GAP - 210.0, tools.top()), pos2(detail.left() - GAP, tools.bottom()));
    card(ui, search, SUNK);
    ui.painter().text(search.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, ico::SEARCH, icon(13.0), FAINT);
    ui.painter().text(search.left_center() + vec2(34.0, -1.0), Align2::LEFT_CENTER, "Search clips", f(13.5), FAINT);

    grid(ui, Rect::from_min_max(pos2(main.left(), tools.bottom() + GAP), pos2(detail.left() - GAP, main.bottom())), s);
    trimmer(ui, detail, s);
}

fn nav_rail(ui: &Ui, r: Rect, s: &mut Fake) {
    let p = ui.painter();
    p.rect_filled(r, 0.0, PANEL);
    p.text(pos2(r.center().x, r.top() + 29.0), Align2::CENTER_CENTER, "G", sb(19.0), TEXT);
    for (i, glyph) in [ico::VIDEO, ico::LIBRARY, ico::CAMERA, ico::SETTINGS].iter().enumerate() {
        let cell = Rect::from_center_size(pos2(r.center().x, r.top() + 82.0 + 46.0 * i as f32), vec2(40.0, 40.0));
        if i == 1 {
            p.rect_filled(cell, R, RAISED);
            p.rect_filled(Rect::from_min_size(pos2(r.left(), cell.top() + 10.0), vec2(2.0, 20.0)), 0.0, ACCENT);
            p.text(cell.center(), Align2::CENTER_CENTER, *glyph, icon(16.0), TEXT);
        } else {
            icon_button(ui, cell, ("nav", i), glyph);
        }
    }
    let rec = Rect::from_center_size(pos2(r.center().x, r.bottom() - 34.0), vec2(40.0, 40.0));
    if ui.interact(rec, ui.scope_id().with("rail-rec"), Sense::click()).clicked() {
        s.toggle_record();
    }
    p.circle_filled(rec.center(), 15.0, Color32::BLACK);
    p.circle_stroke(rec.center(), 15.0, Stroke::new(1.5, if s.recording_since.is_some() { ACCENT } else { LINE }));
    p.circle_filled(rec.center(), 6.0, ACCENT);
}

fn header(ui: &Ui, r: Rect, s: &mut Fake) {
    let p = ui.painter();
    let title = p.text(r.left_center(), Align2::LEFT_CENTER, "Library", sb(20.0), TEXT);
    let mb: u32 = s.clips.iter().map(|c| c.mb).sum();
    p.text(pos2(title.right() + 12.0, r.center().y + 2.0), Align2::LEFT_CENTER, format!("{} items · {:.1} GB", s.clips.len(), mb as f32 / 1024.0), f(12.5), DIM);

    let mut row = Row(r);
    let rec = s.rec_secs().map_or("Record".to_owned(), |n| format!("Stop {}", mmss(n)));
    if button(ui, row.right(button_w(ui, ico::DOT, &rec, false)), "record", ico::DOT, &rec, false, Kind::Plain).clicked() {
        s.toggle_record();
    }
    let clip = format!("Clip {}", mmss(s.clip_secs()));
    if button(ui, row.right(button_w(ui, ico::HISTORY, &clip, false)), "clip", ico::HISTORY, &clip, false, Kind::Primary).clicked() {
        s.save_clip();
    }
    let (dot, status) = if s.replay_on() { (TEXT, format!("Replay armed · {}", mmss(s.buffer_secs()))) } else { (FAINT, "Replay off".to_owned()) };
    let at = row.right(text_w(ui, &status, f(12.5)) + 14.0);
    p.text(at.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, &status, f(12.5), DIM);
    p.circle_filled(at.left_center() - vec2(8.0, 0.0), 3.5, dot);
}

fn grid(ui: &Ui, r: Rect, s: &mut Fake) {
    let p = ui.painter().with_clip_rect(r);
    let shown: Vec<usize> = (0..s.clips.len())
        .filter(|&i| match s.filter {
            1 => s.clips[i].secs <= 120,
            2 => s.clips[i].secs > 120,
            3 => false,
            _ => true,
        })
        .collect();
    if shown.is_empty() {
        p.text(r.center(), Align2::CENTER_CENTER, "Nothing here yet", f(14.0), DIM);
    }
    let cols = ((r.width() + GAP) / 190.0).floor().max(2.0);
    let w = (r.width() - GAP * (cols - 1.0)) / cols;
    let (thumb_h, cell_h) = (w * 9.0 / 16.0, w * 9.0 / 16.0 + 52.0);
    for (n, &i) in shown.iter().enumerate() {
        let (col, line) = ((n % cols as usize) as f32, (n / cols as usize) as f32);
        let cell = Rect::from_min_size(r.min + vec2(col * (w + GAP), line * (cell_h + GAP)), vec2(w, cell_h));
        if cell.top() > r.bottom() {
            break;
        }
        let resp = ui.interact(cell.intersect(r), ui.scope_id().with(("cell", i)), Sense::click());
        if resp.clicked() {
            s.selected = i;
        }
        let c = &s.clips[i];
        p.rect_filled(cell, R, PANEL);
        thumb(ui, Rect::from_min_size(cell.min, vec2(w, thumb_h)).intersect(r), c.seed, c.secs, false);
        p.text(cell.min + vec2(10.0, thumb_h + 8.0), Align2::LEFT_TOP, &c.title, sb(12.5), TEXT);
        p.text(cell.min + vec2(10.0, thumb_h + 27.0), Align2::LEFT_TOP, format!("{} · {} MB", c.when, c.mb), f(12.0), DIM);
        // The reference's mark for the tile in use: a red outline.
        if i == s.selected || resp.hovered() {
            p.rect_stroke(cell, R, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        }
    }
}

fn trimmer(ui: &Ui, r: Rect, s: &mut Fake) {
    card(ui, r, PANEL);
    let inner = r.shrink(12.0);
    let p = ui.painter();
    let c = &s.clips[s.selected];
    let (title, secs, seed) = (c.title.clone(), c.secs, c.seed);
    let facts = [("Captured", c.when.clone()), ("Size", format!("{} MB", c.mb)), ("Video", "HEVC · 1920x1080 · 60".to_owned()), ("Audio", "2 tracks · AAC".to_owned())];

    let player = Rect::from_min_size(inner.min, vec2(inner.width(), inner.width() * 9.0 / 16.0));
    scene(ui, player, seed, 0.12);
    p.circle_filled(player.center(), 26.0, Color32::from_black_alpha(160));
    p.text(player.center() + vec2(1.0, 0.0), Align2::CENTER_CENTER, ico::PLAY, icon(20.0), TEXT);

    // Film strip with in and out handles: the bright part is what is kept.
    let strip = Rect::from_min_size(pos2(inner.left(), player.bottom() + 14.0), vec2(inner.width(), 44.0));
    for k in 0..8 {
        let w = strip.width() / 8.0;
        scene(ui, Rect::from_min_size(pos2(strip.left() + w * k as f32, strip.top()), vec2(w - 1.0, strip.height())), seed, 0.0);
    }
    for (i, salt) in ["in", "out"].into_iter().enumerate() {
        let x = strip.left() + strip.width() * s.trim[i];
        let grab = Rect::from_center_size(pos2(x, strip.center().y), vec2(18.0, strip.height() + 12.0));
        let resp = ui.interact(grab, ui.scope_id().with(salt), Sense::drag());
        if resp.dragged() {
            let limit = if i == 0 { 0.0..=s.trim[1] - 0.05 } else { s.trim[0] + 0.05..=1.0 };
            s.trim[i] = (s.trim[i] + resp.drag_delta().x / strip.width()).clamp(*limit.start(), *limit.end());
        }
    }
    let (x0, x1) = (strip.left() + strip.width() * s.trim[0], strip.left() + strip.width() * s.trim[1]);
    let shade = Color32::from_black_alpha(185);
    p.rect_filled(Rect::from_min_max(strip.min, pos2(x0, strip.bottom())), 0.0, shade);
    p.rect_filled(Rect::from_min_max(pos2(x1, strip.top()), strip.max), 0.0, shade);
    p.rect_stroke(Rect::from_min_max(pos2(x0, strip.top()), pos2(x1, strip.bottom())), 2.0, Stroke::new(1.5, ACCENT), StrokeKind::Outside);
    for x in [x0, x1] {
        p.rect_filled(Rect::from_center_size(pos2(x, strip.center().y), vec2(6.0, strip.height() + 8.0)), 2.0, ACCENT);
    }
    let at = |frac: f32| mmss((frac * secs as f32).round() as u32);
    let times = strip.bottom() + 20.0;
    digits(ui, pos2(strip.left(), times), Align2::LEFT_CENTER, &at(s.trim[0]), 2.0, DIM);
    digits(ui, pos2(strip.right(), times), Align2::RIGHT_CENTER, &at(s.trim[1]), 2.0, DIM);
    p.text(pos2(strip.center().x, times), Align2::CENTER_CENTER, format!("Keep {} of {}", at(s.trim[1] - s.trim[0]), mmss(secs)), f(12.5), TEXT);

    let mut row = Row(Rect::from_min_size(pos2(inner.left(), times + 22.0), vec2(inner.width(), 34.0)));
    for (glyph, label, kind) in [(ico::CUT, "Save trim", Kind::Primary), (ico::SHARE, "Export", Kind::Plain), (ico::COPY, "Copy path", Kind::Plain)] {
        button(ui, row.left(button_w(ui, glyph, label, false)), label, glyph, label, false, kind);
    }
    icon_button(ui, row.right(34.0), "delete", ico::DELETE);

    let facts_top = row.0.bottom() + 22.0;
    p.text(pos2(inner.left(), facts_top), Align2::LEFT_CENTER, title, sb(14.0), TEXT);
    for (i, (k, v)) in facts.iter().enumerate() {
        let line = Rect::from_min_size(pos2(inner.left(), facts_top + 16.0 + 23.0 * i as f32), vec2(inner.width(), 23.0));
        if line.bottom() < inner.bottom() {
            kv(ui, line, k, v);
        }
    }
}
