//! What the main window's preview needs besides its picture: the list of what
//! can be captured, the marking of a part of a display, and the encoder's name.
use crate::{
    kit::*,
    state::{Action, State},
};
use eframe::egui::*;
use kaleido_engine::Target;

/// One thing a mode can capture, as its picker lists it.
pub struct Choice {
    pub name: String,
    target: Option<Target>,
    /// A display to mark a part of, on the display itself.
    part: bool,
}

/// What a mode can capture, and which of them it captures now. Mode 0 is
/// instant replay's, which is also the preview's: each display, each display
/// again as "a part of it", then the cameras and the open windows. Mode 1 is
/// recording's, which may also be "the same as instant replay".
pub fn choices(s: &State, mode: usize) -> (Vec<Choice>, Option<usize>) {
    let now = if mode == 1 { s.rec_target } else { Some(s.target) };
    let mut out: Vec<Choice> = Vec::new();
    if mode == 1 {
        out.push(Choice { name: "Same as instant replay".into(), target: None, part: false });
    }
    for source in &s.sources {
        match source.target {
            Target::Display(display) => {
                out.push(Choice { name: source.name.clone(), target: Some(source.target), part: false });
                let short = source.name.split(" · ").next().unwrap_or_default();
                let name = match now {
                    Some(Target::Region(of, [.., width, height])) if of == display => format!("Part of {short} · {width}×{height}"),
                    _ => format!("Part of {short}…"),
                };
                out.push(Choice { name, target: Some(source.target), part: true });
            }
            Target::Camera(_) => out.push(Choice { name: format!("Camera · {}", source.name), target: Some(source.target), part: false }),
            _ => out.push(Choice { name: format!("Window · {}", source.name), target: Some(source.target), part: false }),
        }
    }
    if mode == 0 && matches!(s.target, Target::Window(_)) && s.pick.is_none() && !out.iter().any(|choice| choice.target == Some(s.target)) {
        let title = if s.snap.source.is_empty() { "not there" } else { s.snap.source.as_str() };
        out.push(Choice { name: format!("Window · {title}"), target: Some(s.target), part: false });
    }
    let marking = s.pick.as_ref().filter(|_| mode == 0).map(|pick| pick.display);
    let at = out.iter().position(|choice| match (marking, now, choice.target) {
        (Some(display), _, Some(Target::Display(of))) => choice.part && of == display,
        (Some(_), ..) => false,
        (None, None, None) => true,
        (None, Some(Target::Region(of, _)), Some(Target::Display(display))) => choice.part && of == display,
        (None, Some(now), Some(target)) => !choice.part && now == target,
        _ => false,
    });
    (out, at)
}

/// Captures `choice` in `mode`. A part of a display is marked on the display
/// itself, and what is captured stays until it is taken.
pub fn choose(s: &mut State, mode: usize, choice: &Choice) {
    match (choice.part, choice.target) {
        (true, Some(Target::Display(display))) => s.actions.push(Action::MarkPart(display, mode)),
        (_, target) if mode == 1 => {
            s.rec_target = target.filter(|target| *target != s.target);
            s.changed = true;
        }
        (_, Some(target)) => {
            s.target = target;
            s.changed = true;
        }
        (_, None) => {}
    }
}

/// `choices` as a dropdown in `r`.
pub fn source_picker(ui: &Ui, r: Rect, s: &mut State, mode: usize) {
    let (list, at) = choices(s, mode);
    let names: Vec<String> = list.iter().map(|choice| elide(ui, &choice.name, f(13.5), r.width() - 46.0)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    match at.or((mode == 1).then_some(0)) {
        Some(at) => {
            if let Some(pick) = dropdown(ui, r, ("source", mode), &names, at) {
                choose(s, mode, &list[pick]);
            }
        }
        None => drop(button(ui, r, "source", ico::MONITOR, "No display", false, Kind::Plain)),
    }
}

/// While the user is marking out a part of the display: drag on the picture to
/// draw it, Enter or the button to capture it, Esc to give up.
pub fn mark_part(ui: &Ui, shown: Rect, s: &mut State) {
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
            p.rect_stroke(part, 0.0, Stroke::new(1.0, LIT), StrokeKind::Inside);
            badge(ui, part.left_top() + vec2(6.0, 6.0), LIT, &format!("{width}×{height}"));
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
/// The driver's name for the encoder, cut down to what fits a tile.
pub fn encoder(name: &str) -> String {
    if name.is_empty() {
        return "Idle".to_owned();
    }
    let maker = [("NVIDIA", "NVENC"), ("AMD", "AMD"), ("Intel", "Quick Sync")].into_iter().find(|(word, _)| name.contains(word)).map_or("", |(_, short)| short);
    let codec = if name.contains("AV1") { "AV1" } else if name.contains("HEVC") || name.contains("265") { "HEVC" } else { "H.264" };
    format!("{maker} {codec}").trim().to_owned()
}

