#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // no console behind the installed app
//! PROTOTYPE of the Glassview main window, on a fake engine.
//!
//! The layout question is settled: the owner picked "Studio" out of three variants.
//! The other two, and the switcher between them, are on branch `prototype/ui-variants`.
//! What is left to do here is replace `fake` with the real engine (DESIGN.md).
use eframe::egui::*;

mod fake;
mod kit;
mod settings;
mod studio;

struct Proto {
    fake: fake::Fake,
}

impl Proto {
    fn draw(&mut self, root: &mut Ui) {
        let full = root.ctx().content_rect();
        let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
        ui.set_clip_rect(full);
        ui.painter().rect_filled(full, 0.0, kit::BG);
        self.fake.t = ui.input(|i| i.time);
        studio::show(ui, &mut self.fake);
        self.toast(ui, full);
    }

    /// What the last action did, so every click visibly changes something.
    fn toast(&self, ui: &Ui, full: Rect) {
        let Some((msg, since)) = &self.fake.toast else { return };
        if self.fake.t - since > 3.0 {
            return;
        }
        let r = Rect::from_center_size(pos2(full.center().x, full.top() + 84.0), vec2(kit::text_w(ui, msg, kit::sb(13.5)) + 52.0, 38.0));
        kit::card(ui, r, kit::RAISED);
        ui.painter().circle_filled(r.left_center() + vec2(18.0, 0.0), 4.0, kit::TEXT);
        ui.painter().text(r.left_center() + vec2(32.0, -1.0), Align2::LEFT_CENTER, msg, kit::sb(13.5), kit::TEXT);
    }
}

impl eframe::App for Proto {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        // Keeps the fake clocks and meters moving.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    }
}

fn main() -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("the bundled icon is a valid PNG");
    let viewport = ViewportBuilder::default().with_inner_size([1280.0, 800.0]).with_min_inner_size([1080.0, 700.0]).with_icon(icon);
    eframe::run_native(
        "Glassview · UI prototype",
        eframe::NativeOptions { viewport, ..Default::default() },
        Box::new(|cc| {
            kit::install(&cc.egui_ctx);
            Ok(Box::new(Proto { fake: fake::Fake::new() }))
        }),
    )
}

#[cfg(test)]
mod shots {
    use super::*;

    /// Renders the window off screen to `target/shots/studio.png`, so the look can
    /// be checked (and compared with the references) without opening a window.
    #[test]
    fn render_window() {
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&out).unwrap();
        let mut app = Proto { fake: fake::Fake::new() };
        let mut fonts_ready = false;
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(1280.0, 800.0)).with_pixels_per_point(1.5).wgpu().build_ui(|ui| {
            // New fonts only apply from the next pass, and text in a family that
            // is not registered yet panics: spend the first pass installing them.
            if !std::mem::replace(&mut fonts_ready, true) {
                return kit::install(ui.ctx());
            }
            app.draw(ui);
        });
        harness.run_steps(4);
        harness.render().unwrap().save(out.join("studio.png")).unwrap();
    }
}
