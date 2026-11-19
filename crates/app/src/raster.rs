//! egui's triangles painted into pixels on the CPU, for the overlay. The
//! overlay is a small window of the background thread's that shows over a
//! game: drawing it this way needs no graphics device of its own, takes
//! nothing from the GPU the game is using, and paints the same pixels off
//! screen in a test as it does on screen.
use eframe::egui::{
    Color32, TextureId, TexturesDelta,
    epaint::{ClippedPrimitive, Primitive, Vertex, textures::TextureFilter},
};
use std::collections::HashMap;

/// A picture egui asked to keep: premultiplied pixels, row by row.
struct Image {
    size: [usize; 2],
    pixels: Vec<Color32>,
    smooth: bool,
}

/// The pictures egui has handed over, the font atlas among them. egui sends a
/// picture once and then only its changes, so this lives as long as the
/// egui context it serves.
#[derive(Default)]
pub struct Textures(HashMap<TextureId, Image>);

impl Textures {
    /// Takes in what egui changed before this pass is painted.
    pub fn set(&mut self, delta: &mut TexturesDelta) {
        for (id, changes) in delta.set.drain() {
            for change in changes {
                let eframe::egui::ImageData::Color(image) = &change.image;
                let smooth = change.options.magnification == TextureFilter::Linear;
                match change.pos {
                    None => drop(self.0.insert(id, Image { size: image.size, pixels: image.pixels.clone(), smooth })),
                    Some([left, top]) => {
                        let Some(whole) = self.0.get_mut(&id) else { continue };
                        for row in 0..image.size[1] {
                            let to = (top + row) * whole.size[0] + left;
                            let width = image.size[0].min(whole.size[0].saturating_sub(left));
                            if top + row < whole.size[1] {
                                whole.pixels[to..to + width].copy_from_slice(&image.pixels[row * image.size[0]..][..width]);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Lets go of what egui no longer needs, after painting.
    pub fn free(&mut self, delta: &mut TexturesDelta) {
        for id in delta.free.drain() {
            self.0.remove(&id);
        }
    }
}

/// Positions are kept in 1/256 of a pixel as whole numbers, so that two
/// triangles sharing an edge agree exactly on which pixels are whose.
const SUB: f32 = 256.0;

/// Paints `primitives` (in points) into a fresh `width` by `height` picture of
/// premultiplied pixels, transparent where nothing is drawn.
pub fn paint(textures: &Textures, primitives: &[ClippedPrimitive], pixels_per_point: f32, width: usize, height: usize) -> Vec<Color32> {
    let mut out = vec![Color32::TRANSPARENT; width * height];
    for primitive in primitives {
        let Primitive::Mesh(mesh) = &primitive.primitive else { continue };
        let Some(texture) = textures.0.get(&mesh.texture_id) else { continue };
        // As a GPU's scissor: the clip rectangle in whole pixels.
        let clip = primitive.clip_rect;
        let left = ((clip.min.x * pixels_per_point).round().max(0.0) as usize).min(width);
        let top = ((clip.min.y * pixels_per_point).round().max(0.0) as usize).min(height);
        let right = ((clip.max.x * pixels_per_point).round().max(0.0) as usize).min(width);
        let bottom = ((clip.max.y * pixels_per_point).round().max(0.0) as usize).min(height);
        if left >= right || top >= bottom {
            continue;
        }
        for corners in mesh.indices.chunks_exact(3) {
            let corner = |i: usize| &mesh.vertices[corners[i] as usize];
            triangle(&mut out, width, [left, top, right, bottom], texture, [corner(0), corner(1), corner(2)], pixels_per_point);
        }
    }
    out
}

fn triangle(out: &mut [Color32], width: usize, clip: [usize; 4], texture: &Image, corners: [&Vertex; 3], pixels_per_point: f32) {
    let at = |vertex: &Vertex| [(vertex.pos.x * pixels_per_point * SUB).round() as i64, (vertex.pos.y * pixels_per_point * SUB).round() as i64];
    let (a, mut b, mut c) = (corners[0], corners[1], corners[2]);
    let edge = |from: [i64; 2], to: [i64; 2], p: [i64; 2]| (to[0] - from[0]) * (p[1] - from[1]) - (to[1] - from[1]) * (p[0] - from[0]);
    let mut area = edge(at(a), at(b), at(c));
    if area == 0 {
        return;
    }
    // One winding for all, so "inside" is the same sign for every triangle.
    if area < 0 {
        (b, c) = (c, b);
        area = -area;
    }
    let (pa, pb, pc) = (at(a), at(b), at(c));
    // A pixel whose centre lies exactly on an edge belongs to the triangle for
    // which that edge is a top or a left one, so shared edges are painted once.
    let top_left = |from: [i64; 2], to: [i64; 2]| {
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        dy < 0 || (dy == 0 && dx > 0)
    };
    let bias = [top_left(pb, pc), top_left(pc, pa), top_left(pa, pb)].map(|inclusive| if inclusive { 0 } else { 1 });
    let low = |i: usize| ((pa[i].min(pb[i]).min(pc[i]) as f32 / SUB).floor().max(0.0)) as usize;
    let high = |i: usize| ((pa[i].max(pb[i]).max(pc[i]) as f32 / SUB).ceil().max(0.0)) as usize;
    let (x0, x1) = (low(0).max(clip[0]), high(0).min(clip[2]));
    let (y0, y1) = (low(1).max(clip[1]), high(1).min(clip[3]));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let colour = |vertex: &Vertex| vertex.color.to_array().map(f32::from);
    let (ca, cb, cc) = (colour(a), colour(b), colour(c));
    // Most of a panel is flat colour: one colour and one spot of the texture
    // (egui's white pixel) for the whole triangle, worked out once.
    let flat = (ca == cb && cb == cc && a.uv == b.uv && b.uv == c.uv).then(|| {
        let texel = sample(texture, a.uv.x, a.uv.y);
        let source: [f32; 4] = std::array::from_fn(|i| texel[i] * ca[i] / 255.0);
        source
    });
    if flat.is_some_and(|source| source == [0.0; 4]) {
        return;
    }
    let area = area as f32;
    // The edge functions at the first pixel centre, and how they change a pixel
    // to the right and a pixel down.
    let (half, one) = (SUB as i64 / 2, SUB as i64);
    let first = [x0 as i64 * one + half, y0 as i64 * one + half];
    let mut row = [edge(pb, pc, first), edge(pc, pa, first), edge(pa, pb, first)];
    let right = [-(pc[1] - pb[1]) * one, -(pa[1] - pc[1]) * one, -(pb[1] - pa[1]) * one];
    let down = [(pc[0] - pb[0]) * one, (pa[0] - pc[0]) * one, (pb[0] - pa[0]) * one];
    for y in y0..y1 {
        let mut w = row;
        let mut entered = false;
        for x in x0..x1 {
            let inside = w[0] >= bias[0] && w[1] >= bias[1] && w[2] >= bias[2];
            if !inside {
                // A triangle is convex: once a row has left it, the rest of the row is outside.
                if entered {
                    break;
                }
                w = [w[0] + right[0], w[1] + right[1], w[2] + right[2]];
                continue;
            }
            entered = true;
            let source = flat.unwrap_or_else(|| {
                let (la, lb, lc) = (w[0] as f32 / area, w[1] as f32 / area, w[2] as f32 / area);
                let shade: [f32; 4] = std::array::from_fn(|i| ca[i] * la + cb[i] * lb + cc[i] * lc);
                let texel = sample(texture, a.uv.x * la + b.uv.x * lb + c.uv.x * lc, a.uv.y * la + b.uv.y * lb + c.uv.y * lc);
                // Both are premultiplied, so the product is too.
                std::array::from_fn(|i| texel[i] * shade[i] / 255.0)
            });
            // Then "over" what is there.
            let under = &mut out[y * width + x];
            *under = if source[3] >= 255.0 {
                Color32::from_rgba_premultiplied(source[0].round() as u8, source[1].round() as u8, source[2].round() as u8, 255)
            } else {
                let (keep, was) = (1.0 - source[3] / 255.0, under.to_array());
                let mixed: [u8; 4] = std::array::from_fn(|i| (source[i] + was[i] as f32 * keep).round().clamp(0.0, 255.0) as u8);
                Color32::from_rgba_premultiplied(mixed[0], mixed[1], mixed[2], mixed[3])
            };
            w = [w[0] + right[0], w[1] + right[1], w[2] + right[2]];
        }
        row = [row[0] + down[0], row[1] + down[1], row[2] + down[2]];
    }
}

/// The picture's colour at `u`, `v` (0 to 1 across it), blended between the
/// four nearest pixels for a smooth texture.
fn sample(image: &Image, u: f32, v: f32) -> [f32; 4] {
    let [w, h] = image.size;
    let pixel = |x: usize, y: usize| image.pixels[y.min(h - 1) * w + x.min(w - 1)].to_array().map(f32::from);
    let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
    if !image.smooth {
        return pixel((x + 0.5).max(0.0) as usize, (y + 0.5).max(0.0) as usize);
    }
    let (fx, fy) = (x.max(0.0), y.max(0.0));
    let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let (p00, p10, p01, p11) = (pixel(x0, y0), pixel(x0 + 1, y0), pixel(x0, y0 + 1), pixel(x0 + 1, y0 + 1));
    std::array::from_fn(|i| (p00[i] * (1.0 - tx) + p10[i] * tx) * (1.0 - ty) + (p01[i] * (1.0 - tx) + p11[i] * tx) * ty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Mesh, Pos2, Rect, pos2, vec2};

    fn white(textures: &mut Textures) {
        textures.0.insert(TextureId::default(), Image { size: [1, 1], pixels: vec![Color32::WHITE], smooth: true });
    }

    /// Two triangles of a see-through rectangle meet on its diagonal: every
    /// pixel is painted once, so the diagonal shows no line and no gap.
    #[test]
    fn a_rectangle_is_painted_once_everywhere() {
        let mut textures = Textures::default();
        white(&mut textures);
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(Rect::from_min_size(pos2(1.0, 1.0), vec2(10.0, 10.0)), Color32::from_black_alpha(128));
        let primitive = ClippedPrimitive { clip_rect: Rect::EVERYTHING, primitive: Primitive::Mesh(mesh) };
        let pixels = paint(&textures, &[primitive], 1.0, 12, 12);
        for y in 0..12 {
            for x in 0..12 {
                let inside = (1..11).contains(&x) && (1..11).contains(&y);
                assert_eq!(pixels[y * 12 + x].a(), if inside { 128 } else { 0 }, "pixel {x}, {y}");
            }
        }
    }

    /// The clip rectangle cuts what is painted, as a GPU's scissor does.
    #[test]
    fn nothing_is_painted_outside_the_clip() {
        let mut textures = Textures::default();
        white(&mut textures);
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(Rect::from_min_size(Pos2::ZERO, vec2(8.0, 8.0)), Color32::RED);
        let primitive = ClippedPrimitive { clip_rect: Rect::from_min_size(Pos2::ZERO, vec2(2.0, 2.0)), primitive: Primitive::Mesh(mesh) };
        // Two pixels a point: the clip is 4 by 4 pixels.
        let pixels = paint(&textures, &[primitive], 2.0, 16, 16);
        assert_eq!(pixels.iter().filter(|pixel| **pixel == Color32::RED).count(), 16);
    }
}
