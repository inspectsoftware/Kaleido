//! The Home page. Until it is built to variant F (`prototype/redesign/variant-f.html`),
//! a tray that names it.
use crate::{kit, layout::Body, state::State};
use eframe::egui::{Align2, Ui, vec2};

/// Draws the page inside `body`'s three columns.
pub fn show(ui: &mut Ui, body: Body, _s: &mut State) {
    let p = ui.painter();
    p.rect_filled(body.left, kit::R_TRAY, kit::SURFACE);
    kit::outline(p, body.left, kit::R_TRAY, 1.0, kit::STROKE);
    p.text(body.left.min + vec2(15.0, 14.0), Align2::LEFT_TOP, "Home", kit::sb(kit::HEADING), kit::TEXT);
}
