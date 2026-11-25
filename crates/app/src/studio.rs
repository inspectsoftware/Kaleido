//! What the main window's preview needs besides its picture: the list of what
//! can be captured, the marking of a part of a display, and the encoder's name.
use crate::{
    kit::*,
    state::{Action, State},
};
use eframe::egui::*;
use kaleido_engine::Target;

/// What a mode captures: each display, each display again as "a part of it",
/// then the open windows, as a dropdown in `r`. Mode 0 is instant replay's,
/// which is also the preview's; mode 1 is recording's, which may be "the same
/// as instant replay".
pub fn source_picker(ui: &Ui, r: Rect, s: &mut State, mode: usize) {
    if mode == 1 {
        return record_picker(ui, r, s);
    }
    // What is captured: a display, or one window.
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
            Target::Camera(_) => choices.push((format!("Camera · {}", source.name), source.target, false)),
            _ => choices.push((format!("Window · {}", source.name), source.target, false)),
        }
    }
    // A captured window that is minimised or gone is not among the open ones, but it is still the choice.
    if matches!(s.target, Target::Window(_)) && s.pick.is_none() && !choices.iter().any(|(_, target, _)| *target == s.target) {
        let title = if s.snap.source.is_empty() { "not there" } else { s.snap.source.as_str() };
        choices.push((format!("Window · {title}"), s.target, false));
    }
    let names: Vec<String> = choices.iter().map(|(name, ..)| elide(ui, name, f(13.5), r.width() - 46.0)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let marking = s.pick.as_ref().map(|pick| pick.display);
    let now = choices.iter().position(|(_, target, part)| match (marking, s.target) {
        (Some(display), _) => *part && matches!(target, Target::Display(of) | Target::Region(of, _) if *of == display),
        (None, Target::Region(..)) => *part && *target == s.target,
        (None, _) => !*part && *target == s.target,
    });
    match now {
        Some(at) => {
            if let Some(pick) = dropdown(ui, r, "source", &names, at) {
                let (_, target, part) = choices[pick];
                // A part is marked on the display itself; what is captured stays until it is taken.
                match (part, target) {
                    (true, Target::Display(display) | Target::Region(display, _)) => s.actions.push(Action::MarkPart(display, 0)),
                    _ => {
                        s.target = target;
                        s.changed = true;
                    }
                }
            }
        }
        None => drop(button(ui, r, "source", ico::MONITOR, "No display", false, Kind::Plain)),
    }
}

/// Recording's source: the same as instant replay's, or a display, a part of
/// one (marked on the display), or a window of its own.
fn record_picker(ui: &Ui, r: Rect, s: &mut State) {
    let mut choices: Vec<(String, Option<Target>, bool)> = vec![("Same as instant replay".into(), None, false)];
    for source in &s.sources {
        match source.target {
            Target::Display(display) => {
                choices.push((source.name.clone(), Some(source.target), false));
                let short = source.name.split(" · ").next().unwrap_or_default();
                let part = match s.rec_target {
                    Some(Target::Region(of, [.., width, height])) if of == display => format!("Part of {short} · {width}×{height}"),
                    _ => format!("Part of {short}…"),
                };
                choices.push((part, Some(Target::Display(display)), true));
            }
            Target::Camera(_) => choices.push((format!("Camera · {}", source.name), Some(source.target), false)),
            _ => choices.push((format!("Window · {}", source.name), Some(source.target), false)),
        }
    }
    let now = choices.iter().position(|(_, target, part)| match (s.rec_target, target) {
        (None, None) => true,
        (Some(Target::Region(of, _)), Some(Target::Display(display))) => *part && of == *display,
        (Some(now), Some(target)) => !*part && now == *target,
        _ => false,
    });
    let names: Vec<String> = choices.iter().map(|(name, ..)| elide(ui, name, f(13.5), r.width() - 46.0)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    if let Some(pick) = dropdown(ui, r, "rec-source", &names, now.unwrap_or(0)) {
        match choices[pick] {
            (_, Some(Target::Display(display)), true) => s.actions.push(Action::MarkPart(display, 1)),
            (_, target, _) => {
                s.rec_target = target.filter(|target| *target != s.target);
                s.changed = true;
            }
        }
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

