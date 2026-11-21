//! The main window: actions along the top; under them the studio (live preview,
//! a strip of instrument tiles, settings on the right) or the library.
use crate::{
    kit::*,
    library, settings,
    state::{Action, Pick, State, decibels, protected_video},
    suite,
};
use eframe::egui::*;
use kaleido_engine::{MICROPHONE, SYSTEM, Target};

pub fn show(ui: &mut Ui, s: &mut State) {
    let full = ui.max_rect().shrink(12.0);
    let top = Rect::from_min_size(full.min, vec2(full.width(), 34.0));
    let body = Rect::from_min_max(pos2(full.left(), top.bottom() + GAP), full.max);
    let side_w = (full.width() * 0.3).clamp(330.0, 430.0);
    let side = Rect::from_min_max(pos2(full.right() - side_w, top.bottom() + GAP), full.max);
    let left = Rect::from_min_max(pos2(full.left(), top.bottom() + GAP), pos2(side.left() - GAP, full.bottom()));
    let strip = Rect::from_min_max(pos2(left.left(), left.bottom() - 188.0), left.max);
    let view = Rect::from_min_max(left.min, pos2(left.right(), strip.top() - GAP));
    top_bar(ui, top, s);
    if s.side == 1 {
        return suite::show(ui, body, s);
    }
    if s.side == 2 {
        return library::show(ui, left, side, s);
    }
    preview(ui, view, s);
    instruments(ui, strip, s);
    side_panel(ui, side, s);
}

fn top_bar(ui: &Ui, r: Rect, s: &mut State) {
    // Extra spacing on top of Row's default GAP (3px) for clean, readable top-bar buttons.
    const BTN_EXTRA: f32 = 5.0; // 8px total between buttons
    const GROUP_EXTRA: f32 = 13.0; // 16px total between view tabs and capture actions
    let mut row = Row(r);
    let rec = match (s.snap.recording, s.countdown) {
        (Some(time), _) => format!("Stop {}", mmss(time.as_secs() as u32)),
        (None, Some(at)) => format!("Cancel {}", (at - s.t).ceil().max(1.0) as u32),
        (None, None) => "Record".to_owned(),
    };
    if button(ui, row.right(button_w(ui, ico::DOT, &rec, false)), "record", ico::DOT, &rec, false, Kind::Plain).clicked() {
        s.actions.push(Action::Record);
    }
    row.0.max.x -= BTN_EXTRA;
    // Going live is offered once there is a stream key (the Stream page).
    if s.snap.streaming.is_some() || s.stream_to().is_some() {
        let live = match s.snap.streaming {
            Some(time) => format!("End stream {}", mmss(time.as_secs() as u32)),
            None => "Go live".to_owned(),
        };
        let glyph = if s.snap.streaming.is_some() { ico::DOT } else { "" };
        if button(ui, row.right(button_w(ui, glyph, &live, false)), "live", glyph, &live, false, Kind::Plain).clicked() {
            s.actions.push(Action::Stream);
        }
        row.0.max.x -= BTN_EXTRA;
    }
    if s.snap.recording.is_some() {
        let glyph = if s.snap.paused { ico::PLAY } else { ico::PAUSE };
        let hint = if s.snap.paused { "Go on recording" } else { "Pause the recording" };
        let pause = row.right(34.0);
        card(ui, pause, PANEL);
        if icon_button(ui, pause, "pause", glyph).on_hover_text(hint).clicked() {
            s.actions.push(Action::Pause);
        }
        row.0.max.x -= BTN_EXTRA;
    }
    let clip = format!("Clip {}", mmss(s.clip().as_secs() as u32));
    if button(ui, row.right(button_w(ui, ico::HISTORY, &clip, false)), "clip", ico::HISTORY, &clip, false, Kind::Plain).clicked() {
        s.actions.push(Action::Clip);
    }
    row.0.max.x -= BTN_EXTRA;
    if button(ui, row.right(button_w(ui, ico::CAMERA, "Screenshot", false)), "shot", ico::CAMERA, "Screenshot", false, Kind::Plain).clicked() {
        s.actions.push(Action::Screenshot { window: false });
    }
    row.0.max.x -= GROUP_EXTRA;
    let views = ["Studio", "Suite", "Library"];
    if let Some(i) = segmented(ui, row.right(seg_w(ui, &views)), "side", &views, s.side) {
        s.side = i;
    }

    // What is captured: a display, or one window.
    let width = 250.0;
    // Each display, each display again as "a part of it", then the open windows.
    // What a choice stands for: a source as it is, or a display to mark a part of.
    let mut choices: Vec<(String, Target, bool)> = Vec::new();
    for source in &s.sources {
        match source.target {
            Target::Display(display) => {
                choices.push((source.name.clone(), source.target, false));
                let short = source.name.split(" · ").next().unwrap_or_default();
                let part = match s.target {
                    Target::Region(of, [.., width, height]) if of == display => (format!("Part of {short} · {width}×{height}"), s.target),
                    _ => (format!("Part of {short}…"), source.target),
                };
                choices.push((part.0, part.1, true));
            }
            _ => choices.push((format!("Window · {}", source.name), source.target, false)),
        }
    }
    // A captured window that is minimised or gone is not among the open ones, but it is still the choice.
    if matches!(s.target, Target::Window(_)) && s.pick.is_none() && !choices.iter().any(|(_, target, _)| *target == s.target) {
        let title = if s.snap.source.is_empty() { "not there" } else { s.snap.source.as_str() };
        choices.push((format!("Window · {title}"), s.target, false));
    }
    let names: Vec<String> = choices.iter().map(|(name, ..)| elide(ui, name, f(13.5), width - 46.0)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let source = row.left(width);
    let marking = s.pick.as_ref().map(|pick| pick.display);
    let now = choices.iter().position(|(_, target, part)| match (marking, s.target) {
        (Some(display), _) => *part && matches!(target, Target::Display(of) | Target::Region(of, _) if *of == display),
        (None, Target::Region(..)) => *part && *target == s.target,
        (None, _) => !*part && *target == s.target,
    });
    match now {
        Some(at) => {
            if let Some(pick) = dropdown(ui, source, "source", &names, at) {
                let (_, target, part) = choices[pick];
                // Marking a part starts from the whole display, so that all of it shows.
                let display = match target {
                    Target::Display(display) | Target::Region(display, _) => display,
                    Target::Window(_) => 0,
                };
                s.pick = part.then_some(Pick { display, from: None, part: None });
                s.target = if part { Target::Display(display) } else { target };
                s.changed = true;
            }
        }
        None => drop(button(ui, source, "source", ico::MONITOR, "No display", false, Kind::Plain)),
    }
    if s.snap.input.0 == 0 {
        return;
    }
    // The chips are the first thing to go when the window gets narrow.
    row.0.min.x += 6.0;
    let input = format!("{}×{} · {} Hz", s.snap.input.0, s.snap.input.1, s.snap.refresh);
    let output = format!("Output {}×{} · {} fps", s.snap.output.0, s.snap.output.1, s.snap.fps);
    // Said because it would otherwise look like Kaleido's doing.
    let border = if s.snap.bordered { "The yellow border is Windows 10's" } else { "" }.to_owned();
    let mut chips: Vec<(String, Color32)> = [input, output, border].into_iter().filter(|text| !text.is_empty()).map(|text| (text, DIM)).collect();
    // The sources recorded beside it, quietly: what each encodes, or that it is
    // not being recorded (the Video page says why).
    for state in &s.snap.extras {
        let name = state.name.split(" · ").next().unwrap_or_default();
        chips.push(match (&state.problem, name.is_empty()) {
            (Some(_), _) => (format!("+ {}: not recorded", if name.is_empty() { "a source" } else { name }), ACCENT),
            // Still starting.
            (None, true) => continue,
            (None, false) if state.encoder.is_empty() => (format!("+ {name}"), DIM),
            (None, false) => (format!("+ {name} · {:.0} fps", state.encoded_fps), DIM),
        });
    }
    if s.get("stage.on") == 1 {
        let shows = if s.get("stage.show") == 1 { "listed programs" } else { "what is recorded" };
        chips.push((format!("Discord window · {shows}"), DIM));
    }
    for (text, colour) in chips {
        let w = chip_w(ui, &text);
        if w <= row.0.width() {
            chip(ui, row.left(w), &text, colour, PANEL);
            row.0.min.x += 3.0;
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
        (None, Some(texture)) => {
            let shown = picture(ui, view.shrink(1.0), texture);
            mark_part(ui, shown, s);
        }
        (None, None) => drop(p.text(view.center(), Align2::CENTER_CENTER, "Starting capture", f(14.0), FAINT)),
    }
    let mut x = view.left() + 10.0;
    if s.snap.replay.is_some() {
        x += badge(ui, pos2(x, view.top() + 10.0), TEXT, &format!("REPLAY {}", mmss(s.kept() as u32))) + GAP;
    }
    if let Some(time) = s.snap.recording {
        let word = if s.snap.paused { "PAUSED" } else { "REC" };
        x += badge(ui, pos2(x, view.top() + 10.0), if s.snap.paused { DIM } else { ACCENT }, &format!("{word} {}", mmss(time.as_secs() as u32))) + GAP;
    }
    // Live only once the service is taking the stream; until then, and while a
    // lost connection is being made again, it says so.
    if let Some(time) = s.snap.streaming {
        let words = if s.snap.stream_live { format!("LIVE {}", mmss(time.as_secs() as u32)) } else { "CONNECTING TO THE STREAM".to_owned() };
        badge(ui, pos2(x, view.top() + 10.0), if s.snap.stream_live { ACCENT } else { DIM }, &words);
    }
    let mut y = view.top() + 40.0;
    if s.snap.frozen {
        badge(ui, pos2(view.left() + 10.0, y), ACCENT, "WINDOWS IS HIDING THE SCREEN");
        y += 30.0;
    }
    // Quiet, for as long as it lasts: the toast said it once when it began.
    if let Some(by) = &s.snap.protected {
        badge(ui, pos2(view.left() + 10.0, y), DIM, &format!("{} IS BLACK", protected_video(by).to_uppercase()));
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

/// While the user is marking out a part of the display: drag on the picture to
/// draw it, Enter or the button to capture it, Esc to give up.
fn mark_part(ui: &Ui, shown: Rect, s: &mut State) {
    let Some(mut pick) = s.pick.take() else { return };
    let p = ui.painter();
    // Until capture shows the whole display, a drag would be measured against the wrong picture.
    let whole = s.sources.iter().find(|source| source.target == Target::Display(pick.display)).map(|source| (source.width, source.height));
    if whole.is_some_and(|whole| whole != s.snap.input) {
        badge(ui, pos2(shown.center().x - 60.0, shown.center().y - 12.0), TEXT, "ONE MOMENT");
        s.pick = Some(pick);
        return;
    }
    let resp = ui.interact(shown, ui.scope_id().with("mark-part"), Sense::click_and_drag());
    // Display pixels for each point of the picture on screen.
    let scale = s.snap.input.0.max(1) as f32 / shown.width();
    if resp.drag_started() {
        pick.from = ui.input(|i| i.pointer.press_origin());
    }
    if let (true, Some(from), Some(to)) = (resp.dragged(), pick.from, resp.interact_pointer_pos()) {
        let drawn = Rect::from_two_pos(from, to).intersect(shown);
        // Even numbers, as encoders want, and nothing too small to be a video.
        let even = |length: f32| (length * scale) as u32 & !1;
        pick.part = Some([even(drawn.left() - shown.left()), even(drawn.top() - shown.top()), even(drawn.width()).max(64), even(drawn.height()).max(64)]);
    }
    let buttons = Rect::from_center_size(pos2(shown.center().x, shown.bottom() - 30.0), vec2(shown.width(), 34.0));
    match pick.part {
        None => drop(badge(ui, pos2(shown.center().x - 150.0, shown.center().y - 12.0), TEXT, "DRAG ON THE PICTURE TO MARK THE PART TO CAPTURE")),
        Some([left, top, width, height]) => {
            let part = Rect::from_min_size(shown.min + vec2(left as f32, top as f32) / scale, vec2(width as f32, height as f32) / scale).intersect(shown);
            // Everything outside the part is dimmed.
            let veil = Color32::from_black_alpha(150);
            for outside in [
                Rect::from_min_max(shown.min, pos2(shown.right(), part.top())),
                Rect::from_min_max(pos2(shown.left(), part.bottom()), shown.max),
                Rect::from_min_max(pos2(shown.left(), part.top()), pos2(part.left(), part.bottom())),
                Rect::from_min_max(pos2(part.right(), part.top()), pos2(shown.right(), part.bottom())),
            ] {
                p.rect_filled(outside, 0.0, veil);
            }
            p.rect_stroke(part, 0.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
            badge(ui, part.left_top() + vec2(6.0, 6.0), ACCENT, &format!("{width}×{height}"));
        }
    }
    let use_w = button_w(ui, ico::DOT, "Capture this part", false);
    let cancel_w = button_w(ui, "", "Cancel", false);
    let mut row = Row(Rect::from_center_size(buttons.center(), vec2(use_w + GAP + cancel_w, 34.0)));
    let take = pick.part.is_some() && (button(ui, row.left(use_w), "use-part", ico::DOT, "Capture this part", false, Kind::Plain).clicked() || ui.input(|i| i.key_pressed(Key::Enter)));
    let cancel = button(ui, row.right(cancel_w), "cancel-part", "", "Cancel", false, Kind::Plain).clicked() || ui.input(|i| i.key_pressed(Key::Escape));
    match (take, cancel, pick.part) {
        (true, _, Some(part)) => {
            s.target = Target::Region(pick.display, part);
            s.changed = true;
        }
        (_, true, _) => {}
        _ => s.pick = Some(pick),
    }
}
fn kv_list(ui: &Ui, r: Rect, rows: &[(&str, String)]) {
    for (i, (k, v)) in rows.iter().enumerate() {
        kv(ui, Rect::from_min_size(pos2(r.left(), r.top() + 22.0 * i as f32), vec2(r.width(), 22.0)), k, v);
    }
}

/// The driver's name for the encoder, cut down to what fits a tile.
pub fn encoder(name: &str) -> String {
    if name.is_empty() {
        return "Idle".to_owned();
    }
    let maker = [("NVIDIA", "NVENC"), ("AMD", "AMD"), ("Intel", "Quick Sync")].into_iter().find(|(word, _)| name.contains(word)).map_or("", |(_, short)| short);
    let codec = if name.contains("AV1") { "AV1" } else if name.contains("HEVC") || name.contains("265") { "HEVC" } else { "H.264" };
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
        ("Capture", if matches!(s.target, Target::Window(_)) { "Window" } else { "Duplication" }.into()),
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
        // While live, what the stream sends and has had to skip matters more than the disk.
        match snap.streaming {
            Some(_) => ("Stream", format!("{:.1} Mb/s · {} skipped", snap.stream_megabits, snap.stream_skipped)),
            None => ("Disk", if snap.recording.is_some() { "Writing".into() } else { "Idle".to_owned() }),
        },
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
    let shown = settings::shown_pages();
    let names: Vec<&str> = shown.iter().map(|&page| settings::PAGES[page].0).collect();
    let tab_row = Rect::from_min_size(inner.min, vec2(inner.width(), 32.0));
    card(ui, tab_row, SUNK);
    let at = shown.iter().position(|&page| page == s.tab).unwrap_or(0);
    s.tab = shown[at];
    if let Some(i) = tabs(ui, tab_row.shrink(3.0), "tab", &names, at) {
        s.tab = shown[i];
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
