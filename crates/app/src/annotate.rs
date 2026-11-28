//! Post-snip and Library screenshot annotation editor: arrows, boxes,
//! highlighter, and irreversible mosaic blur redaction, baked directly into
//! RGBA pixels with zero external image-editing crates.
use crate::{
    kit::{self, *},
    state::{Action, Ask, State},
};
use eframe::egui::*;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Arrow,
    Box,
    Highlight,
    Blur,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub tool: Tool,
    pub color: [u8; 4],
    pub from: [f32; 2],
    pub to: [f32; 2],
}

const PALETTE: [[u8; 4]; 5] = [
    [255, 59, 70, 255],   // Red
    [255, 214, 10, 255],  // Yellow
    [48, 209, 88, 255],   // Green
    [10, 132, 255, 255],  // Blue
    [244, 244, 245, 255], // White
];

pub struct Editor {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub original: Vec<u8>,
    pub baked: Vec<u8>,
    pub texture: Option<TextureHandle>,
    pub dirty: bool,
    pub tool: Tool,
    pub color_idx: usize,
    pub shapes: Vec<Shape>,
    pub dragging: Option<([f32; 2], [f32; 2])>,
}

impl Editor {
    pub fn open(path: &Path) -> Option<Self> {
        let (width, height, bgra) = kaleido_engine::read_picture_bgra(path)?;
        if width == 0 || height == 0 {
            return None;
        }
        let mut original = vec![0u8; bgra.len()];
        for (dst, src) in original.chunks_exact_mut(4).zip(bgra.chunks_exact(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }
        let baked = original.clone();
        Some(Self {
            path: path.to_path_buf(),
            width,
            height,
            original,
            baked,
            texture: None,
            dirty: true,
            tool: Tool::Arrow,
            color_idx: 0,
            shapes: Vec::new(),
            dragging: None,
        })
    }

    pub fn rebake(&mut self) {
        self.baked.copy_from_slice(&self.original);
        render_annotations(self.width, self.height, &mut self.baked, &self.shapes);
        self.dirty = false;
    }
}

/// Renders all vector markup shapes onto tightly packed `RGBA8` pixels.
pub fn render_annotations(width: u32, height: u32, rgba: &mut [u8], shapes: &[Shape]) {
    let (w, h) = (width as i32, height as i32);
    if w <= 0 || h <= 0 || rgba.len() < (w as usize * h as usize * 4) {
        return;
    }
    let thick = ((w.min(h) as f32) * 0.0045).clamp(2.5, 8.0);
    for shape in shapes {
        let x0 = (shape.from[0].clamp(0.0, 1.0) * (w - 1) as f32).round() as i32;
        let y0 = (shape.from[1].clamp(0.0, 1.0) * (h - 1) as f32).round() as i32;
        let x1 = (shape.to[0].clamp(0.0, 1.0) * (w - 1) as f32).round() as i32;
        let y1 = (shape.to[1].clamp(0.0, 1.0) * (h - 1) as f32).round() as i32;
        match shape.tool {
            Tool::Blur => apply_mosaic(w, h, rgba, x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1), ((w.min(h) / 70).clamp(8, 22)) as i32),
            Tool::Highlight => {
                let mut col = shape.color;
                col[3] = 92;
                fill_rect_blend(w, h, rgba, x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1), col);
            }
            Tool::Box => {
                let t = thick.round() as i32;
                let (l, top, r, b) = (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
                fill_rect_blend(w, h, rgba, l, top, r, (top + t).min(b), shape.color);
                fill_rect_blend(w, h, rgba, l, (b - t).max(top), r, b, shape.color);
                fill_rect_blend(w, h, rgba, l, top, (l + t).min(r), b, shape.color);
                fill_rect_blend(w, h, rgba, (r - t).max(l), top, r, b, shape.color);
            }
            Tool::Arrow => draw_arrow(w, h, rgba, x0 as f32, y0 as f32, x1 as f32, y1 as f32, thick, shape.color),
        }
    }
}

fn blend_px(rgba: &mut [u8], w: i32, h: i32, x: i32, y: i32, col: [u8; 4]) {
    if x < 0 || y < 0 || x >= w || y >= h {
        return;
    }
    let idx = ((y * w + x) * 4) as usize;
    let a = col[3] as u32;
    let inv = 255 - a;
    rgba[idx] = ((col[0] as u32 * a + rgba[idx] as u32 * inv + 127) / 255) as u8;
    rgba[idx + 1] = ((col[1] as u32 * a + rgba[idx + 1] as u32 * inv + 127) / 255) as u8;
    rgba[idx + 2] = ((col[2] as u32 * a + rgba[idx + 2] as u32 * inv + 127) / 255) as u8;
    rgba[idx + 3] = 255;
}

fn fill_rect_blend(w: i32, h: i32, rgba: &mut [u8], l: i32, t: i32, r: i32, b: i32, col: [u8; 4]) {
    for y in t.max(0)..=b.min(h - 1) {
        for x in l.max(0)..=r.min(w - 1) {
            blend_px(rgba, w, h, x, y, col);
        }
    }
}

fn apply_mosaic(w: i32, h: i32, rgba: &mut [u8], l: i32, t: i32, r: i32, b: i32, cell: i32) {
    let (l, t, r, b) = (l.max(0), t.max(0), r.min(w - 1), b.min(h - 1));
    let cell = cell.max(4);
    let mut by = t;
    while by <= b {
        let ye = (by + cell - 1).min(b);
        let mut bx = l;
        while bx <= r {
            let xe = (bx + cell - 1).min(r);
            let (mut sr, mut sg, mut sb, mut n) = (0u64, 0u64, 0u64, 0u64);
            for y in by..=ye {
                for x in bx..=xe {
                    let i = ((y * w + x) * 4) as usize;
                    sr += rgba[i] as u64;
                    sg += rgba[i + 1] as u64;
                    sb += rgba[i + 2] as u64;
                    n += 1;
                }
            }
            if n > 0 {
                let (ar, ag, ab) = ((sr / n) as u8, (sg / n) as u8, (sb / n) as u8);
                for y in by..=ye {
                    for x in bx..=xe {
                        let i = ((y * w + x) * 4) as usize;
                        rgba[i] = ar;
                        rgba[i + 1] = ag;
                        rgba[i + 2] = ab;
                        rgba[i + 3] = 255;
                    }
                }
            }
            bx += cell;
        }
        by += cell;
    }
}

fn draw_arrow(w: i32, h: i32, rgba: &mut [u8], x0: f32, y0: f32, x1: f32, y1: f32, thick: f32, col: [u8; 4]) {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = dx.hypot(dy);
    if len < 1.0 {
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let (px, py) = (-uy, ux);
    let head_len = (thick * 4.5).min(len * 0.45);
    let head_w = thick * 2.6;
    let shaft_x1 = x1 - ux * head_len * 0.7;
    let shaft_y1 = y1 - uy * head_len * 0.7;
    let r = thick * 0.65;
    let min_x = (x0.min(x1) - head_w - r).floor().max(0.0) as i32;
    let max_x = (x0.max(x1) + head_w + r).ceil().min((w - 1) as f32) as i32;
    let min_y = (y0.min(y1) - head_w - r).floor().max(0.0) as i32;
    let max_y = (y0.max(y1) + head_w + r).ceil().min((h - 1) as f32) as i32;

    let base_x = x1 - ux * head_len;
    let base_y = y1 - uy * head_len;
    let t1 = (x1, y1);
    let t2 = (base_x + px * head_w, base_y + py * head_w);
    let t3 = (base_x - px * head_w, base_y - py * head_w);
    let cross = |ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32| (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);

    let (sdx, sdy) = (shaft_x1 - x0, shaft_y1 - y0);
    let slen2 = (sdx * sdx + sdy * sdy).max(1e-4);

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let (fx, fy) = (x as f32, y as f32);
            let t = (((fx - x0) * sdx + (fy - y0) * sdy) / slen2).clamp(0.0, 1.0);
            let dist = (fx - (x0 + sdx * t)).hypot(fy - (y0 + sdy * t));
            let in_shaft = dist <= r;
            let c1 = cross(t1.0, t1.1, t2.0, t2.1, fx, fy);
            let c2 = cross(t2.0, t2.1, t3.0, t3.1, fx, fy);
            let c3 = cross(t3.0, t3.1, t1.0, t1.1, fx, fy);
            let in_head = (c1 >= 0.0 && c2 >= 0.0 && c3 >= 0.0) || (c1 <= 0.0 && c2 <= 0.0 && c3 <= 0.0);
            if in_shaft || in_head {
                blend_px(rgba, w, h, x, y, col);
            }
        }
    }
}

/// Shows the screenshot annotation modal over the main window when open.
pub fn show_modal(ui: &mut Ui, full: Rect, s: &mut State) {
    let Some(mut ed) = s.annotate.take() else { return };
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        return;
    }
    if ed.dirty {
        ed.rebake();
        let img = ColorImage::from_rgba_unmultiplied([ed.width as usize, ed.height as usize], &ed.baked);
        match &mut ed.texture {
            Some(tex) => tex.set(img, TextureOptions::LINEAR),
            None => ed.texture = Some(ui.ctx().load_texture("annotate-preview", img, TextureOptions::LINEAR)),
        }
    }
    let p = ui.painter();
    p.rect_filled(full, 0.0, Color32::from_black_alpha(190));
    let modal = full.shrink2(vec2((full.width() * 0.07).clamp(24.0, 90.0), (full.height() * 0.07).clamp(24.0, 64.0)));
    card(ui, modal, MODAL);
    kit::outline(p, modal, 1.0, BORDER_HI);
    let inner = modal.shrink(14.0);

    // Header
    let head = Rect::from_min_size(inner.min, vec2(inner.width(), 34.0));
    let mut hrow = Row(head);
    let mut close = button(ui, hrow.right(button_w(ui, "", "Close", false)), "ann-close", "", "Close", false, Kind::Ghost).clicked();
    let title = format!("Annotate · {}", ed.path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()));
    p.text(hrow.0.left_center(), Align2::LEFT_CENTER, elide(ui, &title, sb(14.5), hrow.0.width()), sb(14.5), TEXT);

    // Toolbar
    let tools_r = Rect::from_min_size(pos2(inner.left(), head.bottom() + 8.0), vec2(inner.width(), 34.0));
    let mut trow = Row(tools_r);
    let tool_names = ["Arrow", "Box", "Highlight", "Blur"];
    let cur_tool = match ed.tool {
        Tool::Arrow => 0,
        Tool::Box => 1,
        Tool::Highlight => 2,
        Tool::Blur => 3,
    };
    if let Some(i) = segmented(ui, trow.left(seg_w(ui, &tool_names)), "ann-tool", &tool_names, cur_tool) {
        ed.tool = [Tool::Arrow, Tool::Box, Tool::Highlight, Tool::Blur][i];
    }
    // Color swatches
    trow.left(8.0);
    for (i, c) in PALETTE.iter().enumerate() {
        let sr = trow.left(26.0);
        let swatch = Rect::from_center_size(sr.center(), vec2(20.0, 20.0));
        let hit = ui.interact(swatch.expand(3.0), ui.scope_id().with(("ann-col", i)), Sense::click());
        ui.painter().rect_filled(Rect::from_center_size(swatch.center(), Vec2::splat(17.0)), kit::CORNER, Color32::from_rgb(c[0], c[1], c[2]));
        if ed.color_idx == i {
            ui.painter().rect_stroke(Rect::from_center_size(swatch.center(), Vec2::splat(21.0)), kit::CORNER, Stroke::new(1.5, TEXT), StrokeKind::Middle);
        }
        if hit.clicked() {
            ed.color_idx = i;
        }
    }
    // Right-side actions: Save copy, Copy image, OCR, Clear, Undo
    if button(ui, trow.right(button_w(ui, "", "Save copy", false)), "ann-save", "", "Save copy", true, Kind::Plain).clicked() {
        s.actions.push(Action::SaveAnnotated { source: ed.path.clone(), width: ed.width, height: ed.height, rgba: ed.baked.clone() });
        close = true;
    }
    if button(ui, trow.right(button_w(ui, ico::COPY, "Copy", false)), "ann-copy", ico::COPY, "Copy", false, Kind::Plain).clicked() {
        s.actions.push(Action::CopyAnnotated { width: ed.width, height: ed.height, rgba: ed.baked.clone() });
    }
    if button(ui, trow.right(button_w(ui, "", "OCR text", false)), "ann-ocr", "", "OCR text", false, Kind::Plain).clicked() {
        s.actions.push(Action::Ask(Ask::Ocr(ed.path.clone())));
    }
    if button(ui, trow.right(button_w(ui, "", "Clear", false)), "ann-clear", "", "Clear", false, Kind::Ghost).clicked() && !ed.shapes.is_empty() {
        ed.shapes.clear();
        ed.dirty = true;
    }
    if button(ui, trow.right(button_w(ui, "", "Undo", false)), "ann-undo", "", "Undo", false, Kind::Ghost).clicked() && ed.shapes.pop().is_some() {
        ed.dirty = true;
    }

    // Canvas
    let canvas_box = Rect::from_min_max(pos2(inner.left(), tools_r.bottom() + 10.0), pos2(inner.right(), inner.bottom() - 22.0));
    ui.painter().rect_filled(canvas_box, kit::CORNER, Color32::BLACK);
    if let Some(tex) = &ed.texture {
        let shown = picture(ui, canvas_box.shrink(2.0), tex);
        let resp = ui.interact(shown, ui.scope_id().with("ann-canvas"), Sense::click_and_drag());
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        let norm = |pos: Pos2| -> [f32; 2] {
            [((pos.x - shown.left()) / shown.width()).clamp(0.0, 1.0), ((pos.y - shown.top()) / shown.height()).clamp(0.0, 1.0)]
        };
        if resp.drag_started() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let pt = norm(pos);
                ed.dragging = Some((pt, pt));
            }
        } else if resp.dragged() {
            if let (Some(pos), Some((_, to))) = (resp.interact_pointer_pos(), &mut ed.dragging) {
                *to = norm(pos);
            }
        } else if resp.drag_stopped() {
            if let Some((from, to)) = ed.dragging.take() {
                if (to[0] - from[0]).hypot(to[1] - from[1]) > 0.005 {
                    ed.shapes.push(Shape { tool: ed.tool, color: PALETTE[ed.color_idx], from, to });
                    ed.dirty = true;
                }
            }
        }
        if let Some((from, to)) = ed.dragging {
            let p0 = pos2(lerp(shown.left()..=shown.right(), from[0]), lerp(shown.top()..=shown.bottom(), from[1]));
            let p1 = pos2(lerp(shown.left()..=shown.right(), to[0]), lerp(shown.top()..=shown.bottom(), to[1]));
            let c = PALETTE[ed.color_idx];
            let col = Color32::from_rgb(c[0], c[1], c[2]);
            let r = Rect::from_two_pos(p0, p1);
            match ed.tool {
                Tool::Arrow => { ui.painter().line_segment([p0, p1], Stroke::new(3.0, col)); }
                Tool::Box => { ui.painter().rect_stroke(r, 0.0, Stroke::new(2.5, col), StrokeKind::Inside); }
                Tool::Highlight => { ui.painter().rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 92)); }
                Tool::Blur => {
                    ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(150));
                    ui.painter().rect_stroke(r, 0.0, Stroke::new(1.5, TEXT), StrokeKind::Inside);
                }
            }
        }
    }
    ui.painter().text(pos2(inner.left() + 2.0, inner.bottom() - 6.0), Align2::LEFT_CENTER, "Drag on the image to draw · Save copy writes a new PNG beside the original · Esc closes", f(12.0), FAINT);

    if !close {
        s.annotate = Some(ed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_tools_rasterize_box_highlight_blur_and_arrow() {
        let (w, h) = (64, 64);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        // Checkerboard background so blur averaging changes pixel values.
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let v = if (x + y) % 2 == 0 { 200 } else { 40 };
                rgba[i] = v;
                rgba[i + 1] = v;
                rgba[i + 2] = v;
                rgba[i + 3] = 255;
            }
        }
        let shapes = [
            Shape { tool: Tool::Blur, color: [0, 0, 0, 255], from: [0.0, 0.0], to: [0.3, 0.3] },
            Shape { tool: Tool::Highlight, color: [255, 255, 0, 255], from: [0.4, 0.0], to: [0.7, 0.3] },
            Shape { tool: Tool::Box, color: [255, 0, 0, 255], from: [0.1, 0.5], to: [0.4, 0.8] },
            Shape { tool: Tool::Arrow, color: [0, 255, 0, 255], from: [0.5, 0.5], to: [0.9, 0.9] },
        ];
        render_annotations(w, h, &mut rgba, &shapes);
        let px = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * w + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        // Blur region averages 200 and 40 to ~120 uniformly.
        assert!((px(2, 2)[0] as i32 - 120).abs() <= 2 && px(2, 2) == px(3, 2), "mosaic blur averages block");
        // Highlight tints yellow over background without wiping it opaque.
        assert!(px(35, 10)[0] > px(35, 10)[2] && px(35, 10)[2] > 0, "highlight blends translucently");
        // Box draws red outline at top edge while leaving center untouched.
        assert_eq!(px(16, 32), [255, 0, 0, 255], "box border is red");
        assert!(px(16, 42)[0] != 255 || px(16, 42)[1] != 0, "box interior stays hollow");
        // Arrow hits green along diagonal shaft & tip.
        assert_eq!(px(56, 56), [0, 255, 0, 255], "arrow tip is green");
    }
}
