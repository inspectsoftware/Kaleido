//! Marking a part of a display to record, on the display itself, as Windows'
//! own Win + Shift + S marks a part to snip: the display dims, a drag draws the
//! part, and the part can then be moved (drag inside it) and resized (drag a
//! corner or an edge) before it is taken. Enter or "Record this part" takes it,
//! Esc or "Cancel" gives up.
//!
//! The dim is a window over the whole display, on a thread of its own, kept out
//! of capture like the overlay. It is painted straight into its pixels, a few
//! flat rectangles a pass, so it follows the pointer on a 2560 × 1440 display;
//! only the small bar of words and buttons goes through egui (`overlay::Painter`).
use crate::{
    kit::{f, sb},
    overlay::{Painted, Painter, show},
    wall::{INK, LIT, TXT, al, caps, edge, rrect, text, wid},
};
use eframe::egui::*;
use std::{cell::RefCell, sync::mpsc};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE, VK_RETURN},
            WindowsAndMessaging::*,
        },
        Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint},
    },
    core::w,
};

/// The smallest part that can be taken, in pixels a side: anything less is not a video.
const LEAST: i32 = 64;
/// How near a corner or an edge the pointer must be to take hold of it, in pixels.
const REACH: i32 = 10;

/// A part being marked: what the window thread hands back when it is done.
pub struct Marking {
    pub display: usize,
    taken: mpsc::Receiver<Option<[u32; 4]>>,
}

impl Marking {
    /// `None` while the user is still marking; then the part taken, in the
    /// display's own pixels (left, top, width, height), or `None` for given up.
    pub fn done(&self) -> Option<Option<[u32; 4]>> {
        match self.taken.try_recv() {
            Ok(part) => Some(part),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        }
    }
}

/// Starts marking a part of display `display` (counted as `Target::Display`
/// counts them), beginning from `now` if a part of it is already captured.
pub fn start(display: usize, now: Option<[u32; 4]>) -> Option<Marking> {
    start_with_labels(display, now, "Record this part", "Drag to mark the part to record · Esc cancels")
}

/// Starts a one-off drag-to-snip screenshot selection on `display`.
pub fn start_snip(display: usize) -> Option<Marking> {
    start_with_labels(display, None, "Save screenshot", "Drag to snip a region · Esc cancels")
}

/// Starts a one-off drag-to-OCR text selection on `display`.
pub fn start_ocr(display: usize) -> Option<Marking> {
    start_with_labels(display, None, "Copy text", "Drag over text to copy · Esc cancels")
}

fn start_with_labels(display: usize, now: Option<[u32; 4]>, action_label: &'static str, hint: &'static str) -> Option<Marking> {
    let area = *kaleido_engine::display_areas().get(display)?;
    let (give, taken) = mpsc::channel();
    std::thread::Builder::new()
        .name("kaleido-region".into())
        .spawn(move || {
            let part = unsafe { run(area, now, action_label, hint) };
            let _ = give.send(part);
        })
        .ok()?;
    Some(Marking { display, taken })
}

thread_local! {
    static INPUT: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
}

enum Input {
    Move(i32, i32),
    Button(i32, i32, bool),
    Double,
    Take,
    Escape,
}

unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = ((lparam.0 & 0xFFFF) as u16 as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32);
    let input = match message {
        WM_MOUSEMOVE => Some(Input::Move(x, y)),
        WM_LBUTTONDOWN => Some(Input::Button(x, y, true)),
        WM_LBUTTONUP => Some(Input::Button(x, y, false)),
        WM_LBUTTONDBLCLK => Some(Input::Double),
        WM_RBUTTONUP => Some(Input::Escape),
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => Some(Input::Escape),
        WM_KEYDOWN if wparam.0 == VK_RETURN.0 as usize => Some(Input::Take),
        WM_SETCURSOR => return LRESULT(1),
        _ => None,
    };
    if let Some(input) = input {
        INPUT.with_borrow_mut(|queue| queue.push(input));
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// What a drag holds.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hold {
    /// A new part, from this corner.
    New(i32, i32),
    /// The whole part, by this much from its corner.
    Move(i32, i32),
    /// Edges: left, top, right, bottom.
    Edges([bool; 4]),
}

/// A part as left, top, right, bottom, in the window's pixels.
type Part = [i32; 4];

/// Which edges of `part` the point is within reach of; inside: none of them.
fn edges_at(part: Part, x: i32, y: i32) -> [bool; 4] {
    let inside_x = x >= part[0] - REACH && x <= part[2] + REACH;
    let inside_y = y >= part[1] - REACH && y <= part[3] + REACH;
    [inside_y && (x - part[0]).abs() <= REACH, inside_x && (y - part[1]).abs() <= REACH, inside_y && (x - part[2]).abs() <= REACH, inside_x && (y - part[3]).abs() <= REACH]
}

/// The part as kept: even numbers, as encoders want, at least `LEAST` a side, on the display.
fn settle(part: Part, w: i32, h: i32) -> Part {
    let (mut l, mut t, mut r, mut b) = (part[0].min(part[2]), part[1].min(part[3]), part[0].max(part[2]), part[1].max(part[3]));
    (l, t) = (l.clamp(0, w - LEAST) & !1, t.clamp(0, h - LEAST) & !1);
    (r, b) = (r.clamp(l + LEAST, w), b.clamp(t + LEAST, h));
    r = l + ((r - l) & !1);
    b = t + ((b - t) & !1);
    [l, t, r, b]
}

/// The bar under (or over) the part: its size and the two buttons. Its rect,
/// and the two buttons', in the window's pixels.
fn bar_rects(part: Part, w: i32, h: i32, scale: f32) -> (Rect, Rect, Rect) {
    let size = vec2(380.0, 48.0) * scale;
    let below = part[3] as f32 + 12.0 * scale + size.y <= h as f32;
    let y = if below { part[3] as f32 + 12.0 * scale } else { (part[1] as f32 - 12.0 * scale - size.y).max(0.0) };
    let x = ((part[0] + part[2]) as f32 / 2.0 - size.x / 2.0).clamp(0.0, (w as f32 - size.x).max(0.0));
    let bar = Rect::from_min_size(pos2(x, y), size);
    let cancel = Rect::from_min_max(pos2(bar.right() - 96.0 * scale, bar.top() + 8.0 * scale), pos2(bar.right() - 8.0 * scale, bar.bottom() - 8.0 * scale));
    let take = Rect::from_min_max(pos2(cancel.left() - 160.0 * scale, cancel.top()), pos2(cancel.left() - 6.0 * scale, cancel.bottom()));
    (bar, take, cancel)
}

unsafe fn run(area: [i32; 4], now: Option<[u32; 4]>, action_label: &str, hint: &str) -> Option<[u32; 4]> {
    unsafe {
        let (w, h) = (area[2] - area[0], area[3] - area[1]);
        let monitor = MonitorFromPoint(POINT { x: area[0] + w / 2, y: area[1] + h / 2 }, MONITOR_DEFAULTTONEAREST);
        let (mut dpi, mut unused) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
        let scale = dpi as f32 / 96.0;
        RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(handle), lpszClassName: w!("KaleidoRegion"), ..Default::default() });
        let style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        let window = CreateWindowExW(style & !WS_EX_LAYERED, w!("KaleidoRegion"), w!("Kaleido: mark a part"), WS_POPUP, area[0], area[1], w, h, None, None, None, None).ok()?;
        // Never in what is recorded: the dim would end up in the very part it marks.
        let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
        SetWindowLongW(window, GWL_EXSTYLE, style.0 as i32);

        let mut part: Option<Part> = now.map(|[l, t, pw, ph]| [l as i32, t as i32, (l + pw) as i32, (t + ph) as i32]);
        let mut hold: Option<Hold> = None;
        let mut pointer = (w / 2, h / 2);
        let mut painter = Painter::new();
        let mut dirty = true;
        let mut shown = false;
        let arrow = LoadCursorW(None, IDC_ARROW).ok();
        let cross = LoadCursorW(None, IDC_CROSS).ok();
        let all = LoadCursorW(None, IDC_SIZEALL).ok();
        let (we, ns, nwse, nesw) = (LoadCursorW(None, IDC_SIZEWE).ok(), LoadCursorW(None, IDC_SIZENS).ok(), LoadCursorW(None, IDC_SIZENWSE).ok(), LoadCursorW(None, IDC_SIZENESW).ok());
        let result = loop {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            let mut done: Option<Option<Part>> = None;
            for input in INPUT.take() {
                dirty = true;
                match input {
                    Input::Escape => done = Some(None),
                    Input::Take | Input::Double => {
                        if let Some(part) = part {
                            done = Some(Some(part));
                        }
                    }
                    Input::Move(x, y) => {
                        pointer = (x, y);
                        match hold {
                            Some(Hold::New(fx, fy)) => part = Some([fx.min(x), fy.min(y), fx.max(x), fy.max(y)]),
                            Some(Hold::Move(dx, dy)) => {
                                if let Some(p) = part {
                                    let (pw, ph) = (p[2] - p[0], p[3] - p[1]);
                                    let (l, t) = ((x - dx).clamp(0, w - pw), (y - dy).clamp(0, h - ph));
                                    part = Some([l, t, l + pw, t + ph]);
                                }
                            }
                            Some(Hold::Edges(edges)) => {
                                if let Some(mut p) = part {
                                    if edges[0] {
                                        p[0] = x.clamp(0, p[2] - LEAST);
                                    }
                                    if edges[1] {
                                        p[1] = y.clamp(0, p[3] - LEAST);
                                    }
                                    if edges[2] {
                                        p[2] = x.clamp(p[0] + LEAST, w);
                                    }
                                    if edges[3] {
                                        p[3] = y.clamp(p[1] + LEAST, h);
                                    }
                                    part = Some(p);
                                }
                            }
                            None => {}
                        }
                    }
                    Input::Button(x, y, true) => {
                        let _ = SetCapture(window);
                        // The bar's buttons first, then the part's edges, its inside, and a new part.
                        if let Some(p) = part {
                            let (_, take, cancel) = bar_rects(p, w, h, scale);
                            let at = pos2(x as f32, y as f32);
                            if take.contains(at) {
                                done = Some(Some(p));
                                continue;
                            }
                            if cancel.contains(at) {
                                done = Some(None);
                                continue;
                            }
                            let edges = edges_at(p, x, y);
                            hold = Some(if edges.iter().any(|&e| e) {
                                Hold::Edges(edges)
                            } else if x > p[0] && x < p[2] && y > p[1] && y < p[3] {
                                Hold::Move(x - p[0], y - p[1])
                            } else {
                                part = None;
                                Hold::New(x, y)
                            });
                        } else {
                            hold = Some(Hold::New(x, y));
                        }
                    }
                    Input::Button(_, _, false) => {
                        let _ = ReleaseCapture();
                        hold = None;
                        // A click with no drag leaves no part worth keeping.
                        part = part.filter(|p| p[2] - p[0] >= 8 && p[3] - p[1] >= 8).map(|p| settle(p, w, h));
                    }
                }
            }
            if let Some(done) = done {
                break done;
            }
            // The pointer's shape says what a drag would do.
            let (x, y) = pointer;
            let cursor = match (hold, part) {
                (Some(Hold::New(..)), _) | (_, None) => cross,
                (Some(Hold::Move(..)), _) => all,
                (_, Some(p)) => {
                    let e = edges_at(p, x, y);
                    match e {
                        [true, true, false, false] | [false, false, true, true] => nwse,
                        [false, true, true, false] | [true, false, false, true] => nesw,
                        [true, false, false, false] | [false, false, true, false] => we,
                        [false, true, false, false] | [false, false, false, true] => ns,
                        _ if bar_rects(p, w, h, scale).0.contains(pos2(x as f32, y as f32)) => arrow,
                        _ if x > p[0] && x < p[2] && y > p[1] && y < p[3] => all,
                        _ => cross,
                    }
                }
            };
            if let Some(cursor) = cursor {
                SetCursor(Some(cursor));
            }
            if dirty {
                let frame = paint(&mut painter, part, w, h, scale, pointer, action_label, hint);
                show(window, POINT { x: area[0], y: area[1] }, &frame);
                if !shown {
                    let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
                    let _ = SetForegroundWindow(window);
                    shown = true;
                }
                dirty = false;
            }
            let _ = MsgWaitForMultipleObjects(None, false, 16, QS_ALLINPUT);
        };
        let _ = DestroyWindow(window);
        result.map(|p| {
            let p = settle(p, w, h);
            [p[0] as u32, p[1] as u32, (p[2] - p[0]) as u32, (p[3] - p[1]) as u32]
        })
    }
}

/// One pass: the dim with the part cut out of it, the part's outline and
/// handles, and the bar of words and buttons. In the window's pixels.
fn paint(painter: &mut Painter, part: Option<Part>, w: i32, h: i32, scale: f32, pointer: (i32, i32), action_label: &str, hint: &str) -> Painted<()> {
    let (wu, hu) = (w as usize, h as usize);
    // The dim. Inside the part, all but see-through: still the window's, so a drag there moves it.
    let dim = Color32::from_rgba_premultiplied(0, 0, 0, 140);
    let mut pixels = vec![dim; wu * hu];
    let mut fill = |r: Part, c: Color32| {
        for y in r[1].max(0)..r[3].min(h) {
            let row = y as usize * wu;
            pixels[row + r[0].max(0) as usize..row + r[2].min(w) as usize].fill(c);
        }
    };
    let mut bar_at = None;
    match part {
        Some(p) => {
            fill(p, Color32::from_rgba_premultiplied(0, 0, 0, 1));
            let line = (scale.round() as i32).max(1) * 2;
            let white = Color32::WHITE;
            fill([p[0] - line, p[1] - line, p[2] + line, p[1]], white);
            fill([p[0] - line, p[3], p[2] + line, p[3] + line], white);
            fill([p[0] - line, p[1], p[0], p[3]], white);
            fill([p[2], p[1], p[2] + line, p[3]], white);
            // Handles at the corners and the middles of the edges.
            let k = (6.0 * scale) as i32;
            let (cx, cy) = ((p[0] + p[2]) / 2, (p[1] + p[3]) / 2);
            for (x, y) in [(p[0], p[1]), (cx, p[1]), (p[2], p[1]), (p[2], cy), (p[2], p[3]), (cx, p[3]), (p[0], p[3]), (p[0], cy)] {
                fill([x - k - 1, y - k - 1, x + k + 1, y + k + 1], Color32::BLACK);
                fill([x - k, y - k, x + k, y + k], white);
            }
            bar_at = Some(bar_rects(p, w, h, scale).0);
        }
        None => {
            // Crosshair lines through the pointer, faint, to aim the first corner.
            let (x, y) = pointer;
            let faint = Color32::from_rgba_premultiplied(60, 60, 60, 160);
            fill([0, y, w, y + 1], faint);
            fill([x, 0, x + 1, h], faint);
        }
    }
    // The bar, painted by egui at its own size and laid over the dim.
    let (bar, size_words) = match (bar_at, part) {
        (Some(bar), Some(p)) => (bar, Some(format!("{} × {}", (p[2] - p[0]) & !1, (p[3] - p[1]) & !1))),
        _ => {
            let size = vec2(520.0, 48.0) * scale;
            (Rect::from_min_size(pos2((w as f32 - size.x) / 2.0, 48.0 * scale), size), None)
        }
    };
    let hovered = |r: Rect| r.contains(pos2(pointer.0 as f32, pointer.1 as f32));
    let (take_hot, cancel_hot) = part.map_or((false, false), |p| {
        let (_, take, cancel) = bar_rects(p, w, h, scale);
        (hovered(take), hovered(cancel))
    });
    let panel: Painted<()> = painter.paint_with(bar.size() / scale, Vec::new(), scale, &mut |ui| {
        let full = ui.ctx().content_rect();
        let p = ui.painter().clone();
        rrect(&p, full, 12.0, Color32::from_rgba_unmultiplied(20, 20, 22, 246));
        edge(&p, full, 12.0, al(Color32::WHITE, 0.16), 1.0);
        match &size_words {
            Some(words) => {
                caps(&p, pos2(16.0, full.center().y), Align2::LEFT_CENTER, "Part", 10.0, crate::wall::DIM);
                text(&p, pos2(56.0, full.center().y), Align2::LEFT_CENTER, words, sb(14.0), TXT);
                let cancel = Rect::from_min_max(pos2(full.right() - 96.0, 8.0), pos2(full.right() - 8.0, full.bottom() - 8.0));
                let take = Rect::from_min_max(pos2(cancel.left() - 160.0, 8.0), pos2(cancel.left() - 6.0, full.bottom() - 8.0));
                rrect(&p, take, 4.0, if take_hot { Color32::WHITE } else { LIT });
                text(&p, take.center(), Align2::CENTER_CENTER, action_label, sb(13.0), INK);
                rrect(&p, cancel, 4.0, if cancel_hot { Color32::from_rgb(52, 52, 56) } else { Color32::from_rgb(36, 36, 39) });
                text(&p, cancel.center(), Align2::CENTER_CENTER, "Cancel", sb(13.0), TXT);
            }
            None => {
                text(&p, full.center(), Align2::CENTER_CENTER, hint, f(14.0), TXT);
                let _ = wid(&p, hint, f(14.0));
            }
        }
        None
    });
    let (bx, by) = (bar.left().round() as usize, bar.top().round() as usize);
    for y in 0..panel.height {
        let row = by + y;
        if row >= hu {
            break;
        }
        for x in 0..panel.width {
            let col = bx + x;
            if col >= wu {
                break;
            }
            let s = panel.pixels[y * panel.width + x];
            let d = &mut pixels[row * wu + col];
            let keep = 255 - s.a() as u32;
            let mix = |a: u8, b: u8| (a as u32 + (b as u32 * keep + 127) / 255).min(255) as u8;
            *d = Color32::from_rgba_premultiplied(mix(s.r(), d.r()), mix(s.g(), d.g()), mix(s.b(), d.b()), mix(s.a(), d.a()));
        }
    }
    Painted { width: wu, height: hu, pixels, pick: None, again: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A part is kept in even numbers, at least 64 a side, and on the display,
    /// whichever way it was dragged.
    #[test]
    fn a_part_is_settled_even_large_enough_and_on_the_display() {
        assert_eq!(settle([101, 51, 501, 351], 1920, 1080), [100, 50, 500, 350]);
        assert_eq!(settle([500, 350, 101, 51], 1920, 1080), [100, 50, 500, 350], "dragged up and to the left");
        assert_eq!(settle([10, 10, 20, 20], 1920, 1080), [10, 10, 74, 74], "too small grows to 64");
        assert_eq!(settle([1900, 1070, 1990, 1100], 1920, 1080), [1856, 1016, 1920, 1080], "kept on the display");
    }

    /// A corner is two edges, the middle of an edge one, the inside none.
    #[test]
    fn the_edges_within_reach_are_found() {
        let part = [100, 100, 500, 300];
        assert_eq!(edges_at(part, 102, 98), [true, true, false, false]);
        assert_eq!(edges_at(part, 300, 305), [false, false, false, true]);
        assert_eq!(edges_at(part, 300, 200), [false; 4]);
        assert_eq!(edges_at(part, 50, 200), [false; 4], "far outside");
    }

    /// The painted pass: dim outside the part, all but clear inside, white on its edge.
    #[test]
    fn the_dim_has_the_part_cut_out_of_it() {
        let mut painter = Painter::new();
        let frame = paint(&mut painter, Some([200, 200, 600, 400]), 1280, 720, 1.0, (0, 0), "Record this part", "Drag");
        assert_eq!((frame.width, frame.height), (1280, 720));
        assert_eq!(frame.pixels[50 * 1280 + 50].a(), 140, "outside is dimmed");
        assert_eq!(frame.pixels[300 * 1280 + 300].a(), 1, "inside is clear but still the window's");
        assert_eq!(frame.pixels[199 * 1280 + 300], Color32::WHITE, "the outline");
    }
}
