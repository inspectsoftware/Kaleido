//! Variant A, "Studio": the layout of the first reference. Live preview and a strip
//! of instrument tiles on the left, every setting one click away on the right.
//! Primary affordance: the preview.
use crate::{
    fake::{Fake, SOURCES},
    kit::*,
    settings,
};
use eframe::egui::*;

pub fn show(ui: &mut Ui, s: &mut Fake) {
    let full = ui.max_rect().shrink(12.0);
    let top = Rect::from_min_size(full.min, vec2(full.width(), 34.0));
    let side_w = (full.width() * 0.3).clamp(330.0, 430.0);
    let side = Rect::from_min_max(pos2(full.right() - side_w, top.bottom() + GAP), full.max);
    let left = Rect::from_min_max(pos2(full.left(), top.bottom() + GAP), pos2(side.left() - GAP, full.bottom()));
    let strip = Rect::from_min_max(pos2(left.left(), left.bottom() - 188.0), left.max);
    let view = Rect::from_min_max(left.min, pos2(left.right(), strip.top() - GAP));
    top_bar(ui, top, s);
    preview(ui, view, s);
    instruments(ui, strip, s);
    side_panel(ui, side, s);
}

fn top_bar(ui: &Ui, r: Rect, s: &mut Fake) {
    let mut row = Row(r);
    button(ui, row.right(button_w(ui, ico::LAYERS, "Preset: Custom", true)), "preset", ico::LAYERS, "Preset: Custom", true, Kind::Plain);
    let rec = s.rec_secs().map_or("Record".to_owned(), |n| format!("Stop {}", mmss(n)));
    if button(ui, row.right(button_w(ui, ico::DOT, &rec, false)), "record", ico::DOT, &rec, false, Kind::Plain).clicked() {
        s.toggle_record();
    }
    let clip = format!("Clip {}", mmss(s.clip_secs()));
    if button(ui, row.right(button_w(ui, ico::HISTORY, &clip, false)), "clip", ico::HISTORY, &clip, false, Kind::Plain).clicked() {
        s.save_clip();
    }
    if button(ui, row.right(button_w(ui, ico::CAMERA, "Screenshot", false)), "shot", ico::CAMERA, "Screenshot", false, Kind::Plain).clicked() {
        s.screenshot();
    }
    let views = ["Settings", "Clips"];
    if let Some(i) = segmented(ui, row.right(seg_w(ui, &views)), "side", &views, s.side) {
        s.side = i;
    }

    let source = SOURCES[s.source];
    if button(ui, row.left(button_w(ui, ico::MONITOR, source, true)), "source", ico::MONITOR, source, true, Kind::Plain).clicked() {
        s.source = (s.source + 1) % SOURCES.len();
    }
    // The chips are the first thing to go when the window gets narrow.
    let output = format!("Output {} · {} fps", settings::label(s, "video.res"), settings::label(s, "video.fps"));
    row.0.min.x += 6.0;
    for text in ["1440p144 · SDR", &output] {
        let w = chip_w(ui, text);
        if w <= row.0.width() {
            chip(ui, row.left(w), text, DIM, PANEL);
        }
    }
}

fn preview(ui: &Ui, r: Rect, s: &mut Fake) {
    card(ui, r, PANEL);
    let bar = Rect::from_min_max(pos2(r.left() + 10.0, r.bottom() - 38.0), pos2(r.right() - 10.0, r.bottom()));
    let view = Rect::from_min_max(r.min, pos2(r.right(), bar.top()));
    scene(ui, view, s.source as u32, 0.0);
    let mut x = view.left() + 10.0;
    if s.replay_on() {
        x += badge(ui, pos2(x, view.top() + 10.0), TEXT, &format!("REPLAY {}", mmss(s.buffer_secs()))) + GAP;
    }
    if let Some(n) = s.rec_secs() {
        badge(ui, pos2(x, view.top() + 10.0), ACCENT, &format!("REC {}", mmss(n)));
    }

    // The transport is the replay buffer. The red part is what "Clip" saves:
    // drag the handle right to keep less.
    let p = ui.painter();
    let mut row = Row(bar);
    icon_button(ui, row.left(28.0), "pause", ico::PAUSE);
    digits(ui, row.left(56.0).left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, &format!("-{}", mmss(s.clip_secs())), 2.0, TEXT);
    icon_button(ui, row.right(28.0), "fullscreen", ico::FULLSCREEN);
    if icon_button(ui, row.right(28.0), "whole", ico::REFRESH).clicked() {
        s.scrub = 0.0;
    }
    p.text(row.right(40.0).right_center() - vec2(4.0, 0.0), Align2::RIGHT_CENTER, "LIVE", sb(10.5), DIM);
    let track = row.0.shrink2(vec2(8.0, 0.0));
    let resp = ui.interact(track, ui.scope_id().with("scrub"), Sense::click_and_drag());
    if let Some(pos) = resp.interact_pointer_pos() {
        s.scrub = ((pos.x - track.left()) / track.width()).clamp(0.0, 0.98);
    }
    let y = track.center().y;
    p.hline(track.x_range(), y, Stroke::new(2.0, SUNK));
    if s.replay_on() {
        let x = lerp(track.left()..=track.right(), s.scrub);
        p.hline(x..=track.right(), y, Stroke::new(2.0, ACCENT));
        p.circle_filled(pos2(x, y), 5.5, TEXT);
    }
}

fn kv_list(ui: &Ui, r: Rect, rows: &[(&str, String)]) {
    for (i, (k, v)) in rows.iter().enumerate() {
        kv(ui, Rect::from_min_size(pos2(r.left(), r.top() + 22.0 * i as f32), vec2(r.width(), 22.0)), k, v);
    }
}

/// The strip under the preview, laid out like the reference: read-outs, two knobs
/// and a chart, each in its own tile.
fn instruments(ui: &Ui, r: Rect, s: &mut Fake) {
    let w = r.width() - 4.0 * GAP;
    let mut row = Row(r);
    let t = s.t as f32;
    let ms = |base: f32, k: f32| format!("{:.1} ms", base * (1.0 + 0.08 * (t * k).sin()));

    let body = tile(ui, row.left(w * 0.235), "Signal", "", false);
    kv_list(ui, body, &[
        ("Input", "2560x1440 · 144".into()),
        ("Output", format!("{} · {}", settings::label(s, "video.res").replace('×', "x"), settings::label(s, "video.fps"))),
        ("Capture", "Duplication".into()),
        ("Color", "SDR → SDR".into()),
        ("Windows HDR", "Off".into()),
        ("Audio", format!("{} tracks", s.get("audio.system") + s.get("audio.mic"))),
    ]);

    let body = tile(ui, row.left(w * 0.205), "Pipeline", "1 S AVG", false);
    kv_list(ui, body, &[
        ("Capture", ms(0.4, 1.3)),
        ("Scale", ms(0.3, 0.7)),
        ("Convert", ms(0.2, 1.9)),
        ("Encode", ms(3.1, 1.1)),
        ("Mux", ms(0.1, 0.9)),
        ("Replay", if s.replay_on() { format!("{} MB", s.buffer_secs() * 6) } else { "Off".into() }),
    ]);

    for (i, name) in ["Mic", "System"].into_iter().enumerate() {
        let body = tile(ui, row.left(w * 0.125), name, "DB", true);
        let db = format!("{:+.1}", -30.0 + 36.0 * s.gain[i]);
        digits(ui, pos2(body.center().x, body.top() + 6.0), Align2::CENTER_TOP, &db, 2.67, TEXT);
        if let Some(v) = knob(ui, pos2(body.center().x, body.bottom() - 44.0), 25.0, ("gain", i), s.gain[i]) {
            s.gain[i] = v;
        }
    }

    let body = tile(ui, row.0, "Encoded frame rate", "60S", false);
    let history = s.fps_history();
    let p = ui.painter();
    let now = digits(ui, body.left_top() + vec2(0.0, 2.0), Align2::LEFT_TOP, &format!("{:.1}", history[history.len() - 1]), 3.34, TEXT);
    p.text(pos2(now.right() + 7.0, now.bottom() + 2.0), Align2::LEFT_BOTTOM, "fps", sb(13.0), FAINT);
    chart(ui, Rect::from_min_max(pos2(body.left(), now.bottom() + 8.0), body.max), &history);
}

fn side_panel(ui: &mut Ui, r: Rect, s: &mut Fake) {
    card(ui, r, PANEL);
    let inner = r.shrink(10.0);
    if s.side == 1 {
        return clip_list(ui, inner, s);
    }
    let names: Vec<&str> = settings::PAGES.iter().map(|p| p.0).collect();
    let tab_row = Rect::from_min_size(inner.min, vec2(inner.width(), 32.0));
    card(ui, tab_row, SUNK);
    if let Some(i) = tabs(ui, tab_row.shrink(3.0), "tab", &names, s.tab) {
        s.tab = i;
    }
    let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 56.0), inner.max);
    let page = Rect::from_min_max(pos2(inner.left() + 4.0, tab_row.bottom() + 8.0), pos2(inner.right() - 4.0, foot.top() - 8.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(page));
    let tab = s.tab;
    ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| {
        ui.add_space(8.0);
        settings::page(ui, tab, s);
    });

    let p = ui.painter();
    p.hline(inner.x_range(), foot.top(), Stroke::new(1.0, LINE));
    let reset_w = button_w(ui, "", "Reset this page", false);
    let reset = Rect::from_min_max(pos2(foot.right() - reset_w, foot.center().y - 13.0), pos2(foot.right(), foot.center().y + 21.0));
    if button(ui, reset, "reset", "", "Reset this page", false, Kind::Ghost).clicked() {
        settings::reset(s, tab);
    }
    p.circle_filled(pos2(foot.left() + 8.0, foot.top() + 19.0), 4.0, TEXT);
    let summary = p.layout(settings::summary(s), f(12.0), DIM, reset.left() - foot.left() - 30.0);
    p.galley(pos2(foot.left() + 22.0, foot.top() + 10.0), summary, DIM);
}

fn clip_list(ui: &Ui, r: Rect, s: &mut Fake) {
    let p = ui.painter();
    p.text(r.left_top() + vec2(2.0, 4.0), Align2::LEFT_TOP, "Recent clips", sb(12.5), TEXT);
    p.text(r.right_top() + vec2(-2.0, 6.0), Align2::RIGHT_TOP, format!("{} ITEMS", s.clips.len()), sb(10.0), FAINT);
    let mut clicked = None;
    for (i, c) in s.clips.iter().enumerate() {
        let row = Rect::from_min_size(pos2(r.left(), r.top() + 32.0 + (64.0 + GAP) * i as f32), vec2(r.width(), 64.0));
        if row.bottom() > r.bottom() {
            break;
        }
        let resp = ui.interact(row, ui.scope_id().with(("clip", i)), Sense::click());
        if resp.clicked() {
            clicked = Some(i);
        }
        card(ui, row, if i == s.selected || resp.hovered() { RAISED } else { INSET });
        let th = Rect::from_min_size(row.min + vec2(6.0, 6.0), vec2(92.0, 52.0));
        thumb(ui, th, c.seed, c.secs, false);
        p.text(pos2(th.right() + 12.0, row.center().y - 10.0), Align2::LEFT_CENTER, &c.title, sb(13.0), TEXT);
        p.text(pos2(th.right() + 12.0, row.center().y + 10.0), Align2::LEFT_CENTER, format!("{} · {} MB", c.when, c.mb), f(12.0), DIM);
    }
    if let Some(i) = clicked {
        s.selected = i;
    }
}
