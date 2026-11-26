//! The Live page. Until it is built to variant F (`prototype/redesign/variant-f.html`),
//! a tray that names it.
use crate::{kit, layout::Body, state::State};
use eframe::egui::Ui;

/// Draws the page inside `body`'s three columns.
pub fn show(ui: &mut Ui, body: Body, _s: &mut State) {
    kit::tray(ui.painter(), body.centre, kit::STREAM, "Live", "");
}
