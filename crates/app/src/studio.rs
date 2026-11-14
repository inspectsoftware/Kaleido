//! The main window: live preview and a strip of instrument tiles on the left,
//! settings or recent files on the right, actions along the top.
use crate::{
    kit::*,
    settings,
    state::{Action, State, decibels},
};
use eframe::egui::*;
use glassview_engine::{MICROPHONE, SYSTEM};
use std::time::SystemTime;

pub fn show(ui: &mut Ui, s: &mut State) {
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

fn top_bar(ui: &Ui, r: Rect, s: &mut State) {
    let mut row = Row(r);
    let rec = match (s.snap.recording, s.countdown) {
        (Some(time), _) => format!("Stop {}", mmss(time.as_secs() as u32)),
        (None, Some(at)) => format!("Cancel {}", (at - s.t).ceil().max(1.0) as u32),
        (None, None) => "Record".to_owned(),
    };
    if button(ui, row.right(button_w(ui, ico::DOT, &rec, false)), "record", ico::DOT, &rec, false, Kind::Plain).clicked() {
        s.actions.push(Action::Record);
    }
    if s.snap.recording.is_some() {
        let glyph = if s.snap.paused { ico::PLAY } else { ico::PAUSE };
        let hint = if s.snap.paused { "Go on recording" } else { "Pause the recording" };
        let pause = row.right(34.0);
        card(ui, pause, PANEL);
        if icon_button(ui, pause, "pause", glyph).on_hover_text(hint).clicked() {
            s.actions.push(Action::Pause);
        }
    }
    let clip = format!("Clip {}", mmss(s.clip().as_secs() as u32));
    if button(ui, row.right(button_w(ui, ico::HISTORY, &clip, false)), "clip", ico::HISTORY, &clip, false, Kind::Plain).clicked() {
        s.actions.push(Action::Clip);
    }
    if button(ui, row.right(button_w(ui, ico::CAMERA, "Screenshot", false)), "shot", ico::CAMERA, "Screenshot", false, Kind::Plain).clicked() {
        s.actions.push(Action::Screenshot { window: false });
    }
    let views = ["Settings", "Files"];
    if let Some(i) = segmented(ui, row.right(seg_w(ui, &views)), "side", &views, s.side) {
        s.side = i;
    }

    // A click moves to the next display.
    let source = s.sources.get(s.source).map_or("No display", |source| source.name.as_str());
    let several = s.sources.len() > 1;
    if button(ui, row.left(button_w(ui, ico::MONITOR, source, several)), "source", ico::MONITOR, source, several, Kind::Plain).clicked() && several {
        s.source = (s.source + 1) % s.sources.len();
        s.changed = true;
    }
    if s.snap.input.0 == 0 {
        return;
    }
    // The chips are the first thing to go when the window gets narrow.
    row.0.min.x += 6.0;
    let input = format!("{}×{} · {} Hz", s.snap.input.0, s.snap.input.1, s.snap.refresh);
    let output = format!("Output {}×{} · {} fps", s.snap.output.0, s.snap.output.1, s.snap.fps);
    for text in [input, output] {
        let w = chip_w(ui, &text);
        if w <= row.0.width() {
            chip(ui, row.left(w), &text, DIM, PANEL);
        }
    }
}

fn preview(ui: &Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let bar = Rect::from_min_max(pos2(r.left() + 10.0, r.bottom() - 38.0), pos2(r.right() - 10.0, r.bottom()));
    let view = Rect::from_min_max(r.min, pos2(r.right(), bar.top()));
    let p = ui.painter();
    p.rect_filled(view, R, Color32::BLACK);
    match (&s.snap.problem, &s.preview) {
        (Some(problem), _) => {
            let text = p.layout(problem.clone(), f(14.0), DIM, view.width() * 0.7);
            p.galley(view.center() - text.size() / 2.0, text, DIM);
        }
        (None, Some(texture)) => drop(picture(ui, view.shrink(1.0), texture)),
        (None, None) => drop(p.text(view.center(), Align2::CENTER_CENTER, "Starting capture", f(14.0), FAINT)),
    }
    let mut x = view.left() + 10.0;
    if s.snap.replay.is_some() {
        x += badge(ui, pos2(x, view.top() + 10.0), TEXT, &format!("REPLAY {}", mmss(s.kept() as u32))) + GAP;
    }
    if let Some(time) = s.snap.recording {
        let word = if s.snap.paused { "PAUSED" } else { "REC" };
        badge(ui, pos2(x, view.top() + 10.0), if s.snap.paused { DIM } else { ACCENT }, &format!("{word} {}", mmss(time.as_secs() as u32)));
    }
    // The countdown, large, over the middle of the picture.
    if let Some(at) = s.countdown {
        p.circle_filled(view.center(), 46.0, Color32::from_black_alpha(190));
        digits(ui, view.center(), Align2::CENTER_CENTER, &format!("{}", (at - s.t).ceil().max(1.0) as u32), 6.0, TEXT);
    }

    // The transport is the replay buffer. The red part is what "Clip" saves:
    // drag the handle right to keep less.
    let mut row = Row(bar);
    let armed = s.kept() > 0;
    let length = if armed { format!("-{}", mmss(s.clip().as_secs() as u32)) } else { "-0:00".to_owned() };
    digits(ui, row.left(58.0).left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, &length, 2.0, if armed { TEXT } else { FAINT });
    if icon_button(ui, row.right(28.0), "whole", ico::REFRESH).on_hover_text("Clip the whole buffer").clicked() {
        s.scrub = 0.0;
    }
    p.text(row.right(40.0).right_center() - vec2(4.0, 0.0), Align2::RIGHT_CENTER, "LIVE", sb(10.5), DIM);
    let track = row.0.shrink2(vec2(8.0, 0.0));
    let resp = ui.interact(track, ui.scope_id().with("scrub"), Sense::click_and_drag());
    if let (true, Some(pos)) = (armed, resp.interact_pointer_pos()) {
        s.scrub = ((pos.x - track.left()) / track.width()).clamp(0.0, 0.98);
    }
    let y = track.center().y;
    p.hline(track.x_range(), y, Stroke::new(2.0, SUNK));
    if armed {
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

/// The driver's name for the encoder, cut down to what fits a tile.
fn encoder(name: &str) -> String {
    if name.is_empty() {
        return "Idle".to_owned();
    }
    let maker = [("NVIDIA", "NVENC"), ("AMD", "AMD"), ("Intel", "Quick Sync")].into_iter().find(|(word, _)| name.contains(word)).map_or("", |(_, short)| short);
    let codec = if name.contains("HEVC") || name.contains("265") { "HEVC" } else { "H.264" };
    format!("{maker} {codec}").trim().to_owned()
}

/// The strip under the preview: read-outs, two gain knobs and a chart, each in
/// its own tile.
fn instruments(ui: &Ui, r: Rect, s: &mut State) {
    let w = r.width() - 4.0 * GAP;
    let mut row = Row(r);
    let snap = &s.snap;
    let sound = match (s.get("audio.system") == 1, s.get("audio.mic") == 1) {
        (true, true) => "System + mic",
        (true, false) => "System",
        (false, true) => "Mic",
        (false, false) => "Off",
    };

    let body = tile(ui, row.left(w * 0.235), "Signal", "", false);
    kv_list(ui, body, &[
        ("Input", format!("{}x{} · {}", snap.input.0, snap.input.1, snap.refresh)),
        ("Output", format!("{}x{} · {}", snap.output.0, snap.output.1, snap.fps)),
        ("Capture", "Duplication".into()),
        ("Encoder", encoder(&snap.encoder).into()),
        ("Bitrate", format!("{:.1} Mb/s", snap.megabits)),
        ("Audio", sound.into()),
    ]);

    let body = tile(ui, row.left(w * 0.205), "Pipeline", "0.5 S AVG", false);
    kv_list(ui, body, &[
        ("Frame work", format!("{:.1} ms", snap.work_ms)),
        ("Encode", format!("{:.1} ms", snap.encode_ms)),
        ("Dropped", snap.dropped.to_string()),
        (if snap.replay_on_disk { "Replay, disk" } else { "Replay, RAM" }, snap.replay.map_or("Off".into(), |(_, bytes)| format!("{} MB", bytes >> 20))),
        ("Kept", snap.replay.map_or("-".into(), |(kept, _)| mmss(kept.as_secs() as u32))),
        ("Disk", if snap.recording.is_some() { "Writing".into() } else { "Idle".to_owned() }),
    ]);

    for (name, which, key) in [("System", SYSTEM, "audio.system"), ("Mic", MICROPHONE, "audio.mic")] {
        let on = s.get(key) == 1;
        let body = tile(ui, row.left(w * 0.125), name, if on { "DB" } else { "OFF" }, true);
        let db = format!("{:+.1}", decibels(s.knob[which]));
        digits(ui, pos2(body.center().x, body.top() + 4.0), Align2::CENTER_TOP, &db, 2.67, if on { TEXT } else { FAINT });
        if let Some(v) = knob(ui, pos2(body.center().x, body.bottom() - 52.0), 24.0, ("gain", which), s.knob[which]) {
            s.knob[which] = v;
            s.changed = true;
        }
        meter(ui, Rect::from_min_max(pos2(body.left(), body.bottom() - 3.0), body.max), if on { s.snap.levels[which] } else { 0.0 });
    }

    let body = tile(ui, row.0, "Encoded frame rate", "60S", false);
    let now = digits(ui, body.left_top() + vec2(0.0, 2.0), Align2::LEFT_TOP, &format!("{:.1}", s.snap.encoded_fps), 3.34, TEXT);
    ui.painter().text(pos2(now.right() + 7.0, now.bottom() + 2.0), Align2::LEFT_BOTTOM, "fps", sb(13.0), FAINT);
    if s.snap.fps_history.len() > 1 {
        chart(ui, Rect::from_min_max(pos2(body.left(), now.bottom() + 8.0), body.max), &s.snap.fps_history);
    }
}

fn side_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let inner = r.shrink(10.0);
    if s.side == 1 {
        return files(ui, inner, s);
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
    // One line that says what the settings add up to right now.
    let replay = if s.snap.replay.is_some() { format!("Replay armed · last {}", mmss(s.replay_length().as_secs() as u32)) } else { "Replay off".to_owned() };
    let state = match (&s.snap.problem, s.snap.recording) {
        (Some(_), _) => "Capture is not running".to_owned(),
        (None, Some(_)) => format!("Recording / {replay}"),
        (None, None) => replay,
    };
    let summary = format!("{state} / {}×{} · {} fps · {}", s.snap.output.0, s.snap.output.1, s.snap.fps, encoder(&s.snap.encoder));
    p.circle_filled(pos2(foot.left() + 8.0, foot.top() + 19.0), 4.0, if s.snap.problem.is_some() || s.snap.recording.is_some() { ACCENT } else { TEXT });
    let summary = p.layout(summary, f(12.0), DIM, reset.left() - foot.left() - 30.0);
    p.galley(pos2(foot.left() + 22.0, foot.top() + 10.0), summary, DIM);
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

/// The output folder's files, newest first. A click plays or shows one.
fn files(ui: &mut Ui, r: Rect, s: &mut State) {
    let head = Rect::from_min_size(r.min, vec2(r.width(), 30.0));
    ui.painter().text(head.left_center() + vec2(2.0, 0.0), Align2::LEFT_CENTER, "Recent", sb(12.5), TEXT);
    let open_w = button_w(ui, "", "Open folder", false);
    if button(ui, Rect::from_min_max(pos2(head.right() - open_w, head.top()), head.max), "open-folder", "", "Open folder", false, Kind::Ghost).clicked() {
        s.actions.push(Action::Open(s.folder.clone()));
    }
    let list = Rect::from_min_max(pos2(r.left(), head.bottom() + GAP), r.max);
    if s.items.is_empty() {
        ui.painter().text(list.center(), Align2::CENTER_CENTER, "Nothing saved yet", f(13.5), FAINT);
        return;
    }
    let mut asked = None;
    let mut child = ui.new_child(UiBuilder::new().max_rect(list));
    ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| {
        ui.spacing_mut().item_spacing.y = GAP;
        for (i, item) in s.items.iter().enumerate() {
            let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
            card(ui, row, if resp.hovered() { RAISED } else { INSET });
            let picture = item.path.extension().is_some_and(|e| e == "png");
            let badge = Rect::from_min_size(row.min + vec2(8.0, 8.0), vec2(40.0, 40.0));
            card(ui, badge, SUNK);
            let p = ui.painter();
            p.text(badge.center(), Align2::CENTER_CENTER, if picture { ico::CAMERA } else { ico::VIDEO }, icon(16.0), DIM);
            let size = if item.bytes < 10 << 20 { format!("{:.1} MB", item.bytes as f64 / (1 << 20) as f64) } else { format!("{} MB", item.bytes >> 20) };
            let name = elide(ui, &item.name, sb(13.0), row.width() - 100.0);
            p.text(pos2(badge.right() + 10.0, row.center().y - 9.0), Align2::LEFT_CENTER, name, sb(13.0), TEXT);
            p.text(pos2(badge.right() + 10.0, row.center().y + 10.0), Align2::LEFT_CENTER, format!("{} · {size}", ago(item.modified)), f(12.0), DIM);
            let reveal = Rect::from_center_size(pos2(row.right() - 22.0, row.center().y), vec2(30.0, 30.0));
            if icon_button(ui, reveal, ("reveal", i), ico::FOLDER).on_hover_text("Show in folder").clicked() {
                asked = Some(Action::Reveal(item.path.clone()));
            } else if resp.clicked() {
                asked = Some(Action::Open(item.path.clone()));
            }
        }
    });
    s.actions.extend(asked);
}
