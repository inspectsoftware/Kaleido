//! Variant C, "Overlay": no window chrome at all. The game fills the screen and
//! Glassview is a small deck of tiles you call up over it with a hotkey, then dismiss.
//! Primary affordance: three big actions.
use crate::{
    fake::{Fake, SOURCES},
    kit::*,
};
use eframe::egui::*;

pub fn show(ui: &mut Ui, s: &mut Fake) {
    let full = ui.max_rect();
    scene(ui, full, 4, 0.55);
    let panel = Rect::from_center_size(full.center(), vec2(780.0_f32.min(full.width() - 40.0), 420.0));
    let p = ui.painter();
    p.rect_filled(panel, R + 3.0, Color32::from_rgba_unmultiplied(17, 17, 17, 246));
    let inner = panel.shrink(12.0);

    let mut row = Row(Rect::from_min_size(inner.min, vec2(inner.width(), 30.0)));
    p.text(row.left(text_w(ui, "Glassview", sb(15.0)) + 10.0).left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, "Glassview", sb(15.0), TEXT);
    let source = SOURCES[1];
    chip(ui, row.left(chip_w(ui, source)), source, DIM, PANEL);
    icon_button(ui, row.right(30.0), "settings", ico::SETTINGS);
    p.text(row.right(96.0).right_center() - vec2(6.0, 0.0), Align2::RIGHT_CENTER, "ALT + Z TO HIDE", sb(10.0), FAINT);

    let w = (inner.width() - 2.0 * GAP) / 3.0;
    let tile_at = |i: usize| Rect::from_min_size(pos2(inner.left() + (w + GAP) * i as f32, inner.top() + 40.0), vec2(w, 168.0));

    let on = s.replay_on();
    let state = if on { format!("On · last {} in memory", mmss(s.buffer_secs())) } else { "Off".to_owned() };
    let act = action(ui, tile_at(0), ico::HISTORY, "Instant replay", &state, if on { TEXT } else { DIM }, "ALT + F10");
    let switch = Rect::from_center_size(pos2(act.right() - 21.0, act.center().y), vec2(42.0, 24.0));
    if toggle(ui, switch, "replay.on", on) {
        s.set("replay.on", 1 - on as usize);
    }
    let save = format!("Save last {}", mmss(s.clip_secs()));
    if button(ui, Rect::from_min_max(act.min, pos2(switch.left() - 10.0, act.bottom())), "save", "", &save, false, Kind::Primary).clicked() {
        s.save_clip();
    }

    let (state, color, label) = match s.rec_secs() {
        Some(n) => (format!("Recording · {}", mmss(n)), ACCENT, "Stop recording"),
        None => ("Ready · 1920x1080 · 60 fps".to_owned(), DIM, "Start recording"),
    };
    let act = action(ui, tile_at(1), ico::DOT, "Record", &state, color, "ALT + F9");
    if button(ui, act, "record", "", label, false, Kind::Plain).clicked() {
        s.toggle_record();
    }

    let act = action(ui, tile_at(2), ico::CAMERA, "Screenshot", "PNG · full resolution", DIM, "ALT + F1");
    if button(ui, act, "shot", "", "Capture", false, Kind::Plain).clicked() {
        s.screenshot();
    }

    // Two mixer tiles: a knob for the gain, a meter for the level.
    let half = (inner.width() - GAP) / 2.0;
    let audio_top = tile_at(0).bottom() + GAP;
    for (i, (glyph, name, key)) in [(ico::MIC, "Microphone", "audio.mic"), (ico::VOLUME, "System audio", "audio.system")].into_iter().enumerate() {
        let cell = Rect::from_min_size(pos2(inner.left() + (half + GAP) * i as f32, audio_top), vec2(half, 54.0));
        card(ui, cell, PANEL);
        if ui.rect_contains_pointer(cell) {
            p.rect_stroke(cell, R, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        }
        let live = s.get(key) == 1;
        let mut row = Row(cell.shrink2(vec2(12.0, 0.0)));
        p.text(row.left(22.0).left_center(), Align2::LEFT_CENTER, glyph, icon(15.0), if live { TEXT } else { FAINT });
        p.text(row.left(96.0).left_center() - vec2(0.0, 1.0), Align2::LEFT_CENTER, name, sb(12.5), TEXT);
        if toggle(ui, Rect::from_center_size(row.right(42.0).center(), vec2(42.0, 24.0)), key, live) {
            s.set(key, 1 - live as usize);
        }
        if let Some(v) = knob(ui, row.right(52.0).center(), 14.0, ("gain", i), s.gain[i]) {
            s.gain[i] = v;
        }
        digits(ui, row.right(54.0).right_center(), Align2::RIGHT_CENTER, &format!("{:+.1}", -30.0 + 36.0 * s.gain[i]), 2.0, TEXT);
        let meter = Rect::from_center_size(row.0.center(), vec2(row.0.width() - 12.0, 3.0));
        p.rect_filled(meter, 1.5, SUNK);
        if live {
            let level = s.gain[i] * (0.4 + 0.45 * ((s.t as f32) * (2.3 + i as f32)).sin().abs());
            p.rect_filled(Rect::from_min_size(meter.min, vec2(meter.width() * level, meter.height())), 1.5, TEXT);
        }
    }

    p.text(pos2(inner.left() + 4.0, audio_top + 54.0 + 17.0), Align2::LEFT_CENTER, "RECENT", sb(10.0), FAINT);
    let strip = Rect::from_min_max(pos2(inner.left(), audio_top + 54.0 + 30.0), inner.max);
    let w = (strip.width() - 4.0 * GAP) / 5.0;
    let mut clicked = None;
    for (i, c) in s.clips.iter().take(5).enumerate() {
        let r = Rect::from_min_size(pos2(strip.left() + (w + GAP) * i as f32, strip.top()), vec2(w, strip.height()));
        thumb(ui, r, c.seed, c.secs, i == s.selected);
        if ui.interact(r, ui.scope_id().with(("recent", i)), Sense::click()).clicked() {
            clicked = Some(i);
        }
    }
    if let Some(i) = clicked {
        s.selected = i;
    }
}

/// Paints one action tile and returns the rect its action row goes in.
fn action(ui: &Ui, r: Rect, glyph: &str, title: &str, state: &str, state_color: Color32, hotkey: &str) -> Rect {
    card(ui, r, PANEL);
    let i = r.shrink(12.0);
    let p = ui.painter();
    if ui.rect_contains_pointer(r) {
        p.rect_stroke(r, R, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
    }
    if glyph == ico::DOT {
        p.circle_filled(i.left_top() + vec2(11.0, 13.0), 9.0, ACCENT);
    } else {
        p.text(i.left_top() + vec2(0.0, 2.0), Align2::LEFT_TOP, glyph, icon(22.0), TEXT);
    }
    p.text(i.right_top() + vec2(0.0, 4.0), Align2::RIGHT_TOP, hotkey, sb(10.0), FAINT);
    p.text(i.left_top() + vec2(0.0, 42.0), Align2::LEFT_TOP, title, sb(15.0), TEXT);
    p.text(i.left_top() + vec2(0.0, 65.0), Align2::LEFT_TOP, state, f(12.5), state_color);
    Rect::from_min_max(pos2(i.left(), i.bottom() - 36.0), i.max)
}
