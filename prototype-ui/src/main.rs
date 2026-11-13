#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // no console behind the installed app
//! PROTOTYPE. Throwaway code: no tests worth keeping, no error handling, a fake engine.
//!
//! Question: what should the Glassview main window look like?
//! Three structurally different answers in the look of the reference screenshot,
//! on one window. Switch with the bar at the bottom, the left and right arrow keys,
//! or start on one with `cargo run -p prototype-ui -- --variant b`.
use eframe::egui::*;

mod fake;
mod hud;
mod kit;
mod library;
mod settings;
mod studio;

const VARIANTS: [(&str, &str); 3] = [("a", "Studio"), ("b", "Library"), ("c", "Overlay")];

struct Proto {
    variant: usize,
    fake: fake::Fake,
    /// The variant switcher. Off for screenshots, which show the design alone.
    bar: bool,
}

impl Proto {
    fn new(variant: usize) -> Self {
        Self { variant, fake: fake::Fake::new(), bar: true }
    }

    fn draw(&mut self, root: &mut Ui) {
        let full = root.ctx().content_rect();
        let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
        ui.set_clip_rect(full);
        ui.painter().rect_filled(full, 0.0, kit::BG);
        self.fake.t = ui.input(|i| i.time);
        // No text fields in the prototype, so the arrow keys are always free.
        let n = VARIANTS.len();
        let step = ui.input(|i| i.key_pressed(Key::ArrowRight) as usize + i.key_pressed(Key::ArrowLeft) as usize * (n - 1));
        self.variant = (self.variant + step) % n;

        match self.variant {
            0 => studio::show(ui, &mut self.fake),
            1 => library::show(ui, &mut self.fake),
            _ => hud::show(ui, &mut self.fake),
        }
        self.toast(ui, full);
        // The whole binary is the prototype, release builds and the installer included,
        // so the bar is not hidden outside debug builds.
        if self.bar {
            self.switcher(ui, full);
        }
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

    fn switcher(&mut self, ui: &Ui, full: Rect) {
        let r = Rect::from_center_size(pos2(full.center().x, full.bottom() - 34.0), vec2(210.0, 36.0));
        // Faded until the pointer comes near, so it does not hide the design under it.
        let near = ui.input(|i| i.pointer.hover_pos()).is_some_and(|pos| r.expand(70.0).contains(pos));
        let mut p = ui.painter().clone();
        p.set_opacity(if near { 1.0 } else { 0.35 });
        p.rect_filled(r.translate(vec2(0.0, 3.0)).expand(2.0), 20.0, Color32::from_black_alpha(130));
        p.rect_filled(r, 18.0, Color32::WHITE);
        let (key, name) = VARIANTS[self.variant];
        p.text(r.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, format!("{} · {name}", key.to_uppercase()), kit::sb(13.5), Color32::BLACK);
        let n = VARIANTS.len();
        for (glyph, x, step) in [(kit::ico::LEFT, r.left() + 20.0, n - 1), (kit::ico::RIGHT, r.right() - 20.0, 1)] {
            let hit = Rect::from_center_size(pos2(x, r.center().y), vec2(36.0, 36.0));
            let resp = ui.interact(hit, ui.scope_id().with(("switch", step)), Sense::click());
            if resp.clicked() {
                self.variant = (self.variant + step) % n;
            }
            p.text(hit.center(), Align2::CENTER_CENTER, glyph, kit::icon(12.0), if resp.hovered() { kit::ACCENT } else { Color32::BLACK });
        }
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
    let arg = std::env::args().skip_while(|a| a != "--variant").nth(1).unwrap_or_default().to_lowercase();
    let variant = VARIANTS.iter().position(|v| v.0 == arg).unwrap_or(0);
    let viewport = ViewportBuilder::default().with_inner_size([1280.0, 800.0]).with_min_inner_size([1080.0, 700.0]);
    eframe::run_native(
        "Glassview · UI prototype",
        eframe::NativeOptions { viewport, ..Default::default() },
        Box::new(move |cc| {
            kit::install(&cc.egui_ctx);
            Ok(Box::new(Proto::new(variant)))
        }),
    )
}

#[cfg(test)]
mod shots {
    use super::*;

    /// Renders every variant off screen to `target/shots/`, so the look can be
    /// checked (and compared with the reference) without opening a window.
    #[test]
    fn render_every_variant() {
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/shots");
        std::fs::create_dir_all(&out).unwrap();
        for (i, (key, name)) in VARIANTS.iter().enumerate() {
            let mut app = Proto { bar: false, ..Proto::new(i) };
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
            harness.render().unwrap().save(out.join(format!("{key}-{}.png", name.to_lowercase()))).unwrap();
        }
    }
}
