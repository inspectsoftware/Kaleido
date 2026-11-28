#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // no console behind the installed app
//! Kaleido's window. It draws the engine's state and turns clicks into engine
//! commands; it holds no capture logic (DESIGN.md).
use eframe::egui::*;
use kaleido_engine::{Command, Engine, Event, Target};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed},
    thread::JoinHandle,
    time::Duration,
};

mod annotate;
mod api;
mod auto;
mod background;
mod chrome;
mod crash;
mod home;
mod hook;
mod hotkey;
mod kit;
mod layout;
mod library;
mod live;
mod mark;
mod overlay;
mod raster;
mod region;
mod settings;
mod stage_place;
mod state;
mod studio;
mod switcher;
mod wall;
mod updater;
mod win;

use state::{Action, Page, State};

const TITLE: &str = concat!("Kaleido v", env!("CARGO_PKG_VERSION"));

/// The whole window for one frame. Free of the engine, so a test can draw it.
fn draw(root: &mut Ui, state: &mut State) {
    let full = root.ctx().content_rect();
    let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
    ui.set_clip_rect(full);
    kit::canvas(ui.painter(), full);
    state.t = ui.input(|i| i.time);
    let body = layout::body(full, state.page, state.popped);
    match state.page {
        Page::Home => home::show(ui, body, state),
        Page::Studio => wall::show(ui, body, state),
        Page::Live => live::show(ui, body, state),
        Page::Library => library::show(ui, body, state),
        Page::Settings => settings::show(ui, body, state),
    }
    chrome::top(ui, full, state);
    chrome::bar(ui, full, &body, state);
    if state.page != Page::Home {
        chrome::corners(ui, full, state);
    }
    annotate::show_modal(ui, full, state);
    updater::show_modal(ui, full, state);

    // What the last action did. Bad news stays longer.
    let Some((text, since, bad)) = &state.toast else { return };
    if state.t - since > if *bad { 7.0 } else { 3.0 } {
        return;
    }
    let text = kit::elide(ui, text, kit::sb(13.5), full.width() - 200.0);
    let r = Rect::from_center_size(pos2(full.center().x, full.top() + 84.0), vec2(kit::text_w(ui, &text, kit::sb(13.5)) + 52.0, 38.0));
    kit::card(ui, r, kit::RAISED);
    ui.painter().circle_filled(r.left_center() + vec2(18.0, 0.0), 4.0, if *bad { kit::ACCENT } else { kit::TEXT });
    ui.painter().text(r.left_center() + vec2(32.0, -1.0), Align2::LEFT_CENTER, text, kit::sb(13.5), kit::TEXT);
}

struct Refresh {
    sources: Vec<kaleido_engine::Source>,
    outputs: Vec<kaleido_engine::SoundOutput>,
    inputs: Vec<kaleido_engine::SoundOutput>,
    cameras: Vec<kaleido_engine::CameraInfo>,
    vst3_plugins: Vec<kaleido_engine::Vst3Plugin>,
    items: Vec<state::Item>,
    free: Option<u64>,
    load: (Option<f32>, Option<f32>),
}

/// The player for the video in the trim view, as loud as the view says.
fn open_player(trim: &state::Trim) -> kaleido_engine::MediaPlayer {
    let player = kaleido_engine::MediaPlayer::open(&trim.path, Duration::from_secs_f32(trim.length), trim.track_names.clone());
    player.set_volume(if trim.muted { 0.0 } else { 1.0 });
    player
}

fn update_texture(slot: &mut Option<TextureHandle>, ctx: &Context, name: &str, image: ColorImage) {
    match slot {
        Some(tex) if tex.size() == image.size => tex.set_partial([0, 0], image, TextureOptions::LINEAR),
        Some(tex) => tex.set(image, TextureOptions::LINEAR),
        None => *slot = Some(ctx.load_texture(name, image, TextureOptions::LINEAR)),
    }
}

/// The window the controls are popped out into, once it is made.
#[derive(Default)]
struct Controls {
    window: Option<windows::Win32::Foundation::HWND>,
    /// The size it was made at, in points, which its builder goes on saying so
    /// that egui leaves its size to `pop_out`.
    made: Vec2,
    /// Its size on the screen, in pixels, when it was last put wholly on a display.
    size: [i32; 2],
    /// While a press holds it: its edges and the pointer on the screen when the
    /// press took hold, and the edges that follow the pointer.
    held: Option<([i32; 4], [i32; 2], [bool; 4])>,
    /// How much it has grown above and below the controls, in points, to show an open menu whole.
    spare: [f32; 2],
}

/// The controls' own window while they are popped out: always on top while
/// pinned, kept out of capture, never taken to the front by a click (so a window
/// shot still takes the game), and where it was last, at the size it was last
/// given. It is drawn in the main window's pass, so what is clicked in it is
/// carried out with the main window's actions, whether that window is on screen,
/// minimised or in the tray. It is made once the main window's zoom has settled,
/// so it is made at its size.
///
/// Being never active, it never has the focus that Windows' own moving and
/// resizing need (egui does not even ask for them without it), so this moves and
/// resizes it: from where the pointer is on the screen and where the window was
/// when the press took hold, never from the pointer in the window, which moves
/// with it.
fn pop_out(ctx: &Context, state: &mut State, controls: &mut Controls, icon: &Arc<IconData>) {
    if !state.popped {
        *controls = Controls::default();
        return;
    }
    let id = ViewportId::from_hash_of(chrome::CONTROLS);
    let size = state.popped_size.map_or(chrome::CONTROLS_SIZE, Vec2::from);
    if controls.window.is_none() {
        controls.made = size;
    }
    let level = if state.pinned { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
    let builder = ViewportBuilder::default().with_title(chrome::CONTROLS).with_icon(icon.clone()).with_inner_size(controls.made).with_resizable(false).with_decorations(false).with_window_level(level).with_visible(controls.window.is_some());
    let spare = controls.spare;
    let (asks, pixels_per_point, closed) = ctx.show_viewport_immediate(id, builder, |ui, _| (chrome::window(ui, state, spare), ui.pixels_per_point(), ui.input(|i| i.viewport().close_requested())));
    if closed {
        (state.popped, state.changed) = (false, true);
        return;
    }
    let window = match controls.window {
        Some(window) => window,
        None => {
            let Some(window) = win::own_window(chrome::CONTROLS) else { return };
            win::keep_out_of_capture(window);
            *controls = Controls { window: Some(window), made: size, ..Controls::default() };
            ctx.request_repaint();
            window
        }
    };
    win::never_activate(window);
    let px = |points: f32| (points * pixels_per_point).round() as i32;
    let home = win::own_window(TITLE);

    match (controls.held, asks.held) {
        (Some((from, pressed, follow)), Some(_)) => {
            let at = win::cursor().unwrap_or(pressed);
            let least = asks.least.map(|least| [px(least.x), px(least.y)]);
            win::set_edges(window, win::dragged(from, follow, [at[0] - pressed[0], at[1] - pressed[1]], &least));
            ctx.request_repaint();
            return;
        }
        (Some(_), None) => {
            controls.held = None;
            if let Some([left, top, right, bottom]) = win::edges_of(window) {
                let display = win::display_of(window);
                let size = [(right - left).min(display[2] - display[0]), (bottom - top).min(display[3] - display[1])];
                state.popped_size = Some(size.map(|side| side as f32 / pixels_per_point));
                state.popped_at = Some(win::place(window, Some([left, top]), size, home));
                (controls.size, state.changed) = (size, true);
            }
        }
        (None, Some(follow)) => {
            if let (Some(pressed), Some([x, y])) = (win::cursor(), state.popped_at) {
                controls.held = Some(([x, y, x + controls.size[0], y + controls.size[1]], pressed, follow));
                controls.spare = [0.0; 2];
                return;
            }
        }
        (None, None) => {}
    }

    let size = [px(size.x), px(size.y)];
    if size != controls.size {
        controls.size = size;
        let at = win::place(window, state.popped_at, size, home);
        if state.popped_at != Some(at) {
            (state.popped_at, state.changed) = (Some(at), true);
        }
    }
    let Some([x, y]) = state.popped_at else { return };
    let [w, h] = size;
    controls.spare = match asks.menu {
        Some([below, _]) if y + h + px(below) <= win::display_of(window)[3] => [0.0, below],
        Some([_, above]) => [above, 0.0],
        None => [0.0; 2],
    };
    let wanted = [x, y - px(controls.spare[0]), x + w, y + h + px(controls.spare[1])];
    if win::edges_of(window) != Some(wanted) {
        win::set_edges(window, wanted);
    }
}

struct App {
    state: State,
    engine: Arc<Engine>,
    shared: background::Shared,
    background: Option<JoinHandle<()>>,
    settings_file: PathBuf,
    /// Reads the library's files off this thread.
    reader: library::Reader,
    /// Background auto-updater checking GitHub releases and commits.
    updater: updater::UpdateWorker,
    /// Optional loopback HTTP/WebSocket automation server for Stream Deck & scripts.
    api_server: api::Server,
    wake_ctx: Context,
    /// The preview picture now on screen.
    shown: u64,
    /// When the display list and the output folder were last looked at.
    looked: f64,
    refresh: Option<std::sync::mpsc::Receiver<Refresh>>,
    occluded: bool,
    occluded_checked: f64,
    refresh_hz: u32,
    refresh_checked: f64,
    /// A part of a display being marked on the display itself, and for which mode
    /// (0 instant replay, 1 recording, 2 one-off region screenshot, 3 OCR text snip).
    marking: Option<(region::Marking, usize)>,
    /// Open the annotation editor when the next region screenshot finishes saving.
    annotate_next_shot: bool,
    /// Active in-app video+audio player for the Library / Trim view, plus last frame serial.
    player: Option<(kaleido_engine::MediaPlayer, u64)>,
    /// The user chose Quit: the next close request is real, not "hide to the tray".
    quitting: bool,
    /// Started by Windows at sign-in: how many more painted frames must hide the
    /// window again. eframe shows it after its first paint whatever it was told,
    /// so the hiding that sticks is the one sent from the second.
    hide: u8,
    controls: Controls,
    icon: Arc<IconData>,
}

impl App {
    fn new(ctx: &Context, hidden: bool, icon: Arc<IconData>) -> Self {
        kit::install(ctx);
        win::move_glassview_settings();
        let settings_file = win::settings_file();
        let mut state = State::new(win::videos().join("Kaleido"));
        state.load(&settings_file);
        if let Some(moved) = win::glassview_folder_moved(&state.folder) {
            state.folder = moved;
            state.save(&settings_file);
        }
        // The sign-in entry names the program by its path, which the rename changed.
        win::start_with_windows(state.get("app.startup") == 1);
        state.thumbs = Some(win::thumbnails());
        state.profiles = state::list_profiles(&win::profiles_dir());
        state.sources = kaleido_engine::sources();
        state.outputs = kaleido_engine::sound_outputs();
        state.inputs = kaleido_engine::sound_inputs();
        state.cameras = kaleido_engine::cameras();
        state.vst3_plugins = kaleido_engine::vst3_plugins();
        if state.picked().is_none() {
            state.target = Target::Display(0);
        }
        state.scan();
        state.prune_thumbnails();

        let engine = Arc::new(Engine::start(state.settings()));
        engine.send(Command::Stage(state.stage_mode()));
        let shared = background::Shared { sound: Arc::new((state.get("replay.sound") == 1).into()), clip: Arc::new(state.hotkey_clip().as_secs().into()), replay_length: Arc::new(state.replay_length().as_secs().into()), stage_hidden: Arc::new((state.get("stage.hide") == 1).into()), ..Default::default() };
        *shared.keys.lock().unwrap() = state.hotkeys();
        shared.auto.store(state.get("rec.auto"), Relaxed);
        *shared.auto_list.lock().unwrap() = state.programs("apps.record");
        shared.mark.store(state.get("app.mark"), Relaxed);
        shared.mark_corner.store(state.get("app.mark.at"), Relaxed);
        *shared.stage_programs.lock().unwrap() = state.stage_programs();
        *shared.alerts.lock().unwrap() = state.alerts();
        *shared.sounds.lock().unwrap() = state.sounds();
        shared.switches.lock().unwrap().follow(&state);
        shared.switch.lock().unwrap().keys = state.switch_keys();
        *shared.switch_keys.lock().unwrap() = state.switch_text();
        *shared.stage_pairs.lock().unwrap() = state.pairs.clone();
        *shared.folder.lock().unwrap() = state.folder.clone();
        *shared.profile_rules.lock().unwrap() = state.profile_rules();
        let (wake, woken, wake_upd) = (ctx.clone(), ctx.clone(), ctx.clone());
        let background = background::start(engine.clone(), shared.clone(), move || wake.request_repaint());
        let reader = library::reader(state.thumbs.clone(), move || woken.request_repaint());
        let updater = updater::start(move || wake_upd.request_repaint());
        let mut app = Self { state, engine, shared, background: Some(background), settings_file, reader, updater, api_server: api::Server::default(), wake_ctx: ctx.clone(), shown: u64::MAX, looked: 0.0, refresh: None, occluded: false, occluded_checked: -1.0, refresh_hz: 60, refresh_checked: -1.0, marking: None, annotate_next_shot: false, player: None, quitting: false, hide: if hidden { 2 } else { 0 }, controls: Controls::default(), icon };
        app.sync_api();
        app
    }

    fn sync_api(&mut self) {
        let on = self.state.get("api.on") == 1;
        let port = self.state.words.get("api.port").and_then(|s| s.trim().parse::<u16>().ok()).filter(|&p| p >= 1024).unwrap_or(4455);
        let token = self.state.words.get("api.token").map(|s| s.trim().to_owned()).unwrap_or_default();
        let wake_ctx = self.wake_ctx.clone();
        self.api_server.sync(on, port, token, self.engine.clone(), self.shared.clone(), Arc::new(move || wake_ctx.request_repaint()));
    }

    /// Runs whether the window is showing or not: what the tray asked for, and
    /// what closing the window means.
    fn tray(&mut self, ctx: &Context) {
        // Closing the window keeps Kaleido in the tray, so replay and the
        // hotkeys go on. Quit is in the tray menu.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.state.get("app.close") == 0 {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        if self.shared.quit.swap(false, Relaxed) {
            self.quitting = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if updater::take(&self.updater, &mut self.state) {
            self.quitting = true;
            self.shut_down();
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if self.shared.snip.swap(false, Relaxed) && self.marking.is_none() {
            let display = match self.state.target {
                Target::Display(d) | Target::Region(d, _) => d,
                _ => 0,
            };
            self.marking = region::start_snip(display).map(|m| (m, 2));
        }
        if self.shared.ocr.swap(false, Relaxed) && self.marking.is_none() {
            let display = match self.state.target {
                Target::Display(d) | Target::Region(d, _) => d,
                _ => 0,
            };
            self.marking = region::start_ocr(display).map(|m| (m, 3));
        }
        let switched = self.shared.switch_profile.lock().unwrap().take();
        if let Some(name) = switched {
            if self.state.active_profile.as_deref() != Some(name.as_str()) && self.state.load_profile(&win::profiles_dir(), &name) {
                self.state.say(format!("Switched to profile '{name}'"), false);
                self.carry_out();
            }
        }
        let switched_scene = self.shared.switch_scene.lock().unwrap().take();
        if let Some(name) = switched_scene {
            if let Some(idx) = self.state.scenes.iter().position(|sc| sc.name.eq_ignore_ascii_case(name.trim())) {
                self.state.active_scene = idx;
                let tr = self.state.transition();
                self.engine.send(Command::SwitchScene { index: idx, transition: tr });
                self.state.say(format!("Scene: {}", self.state.scenes[idx].name), false);
                self.state.changed = true;
                self.carry_out();
            }
        }
        if self.shared.stream_toggle.swap(false, Relaxed) {
            self.engine.send(Command::Stream(if self.state.snap.streaming.is_some() { None } else { self.state.stream_to() }));
        }
        let manual = self.shared.check_update.swap(false, Relaxed);
        if self.shared.show.swap(false, Relaxed) {
            let _ = self.updater.tx.send(updater::UpdateAsk::Check { manual });
            match self.shared.show_view.swap(0, Relaxed) {
                0 => {}
                view => self.state.page = state::Page::of_view(view - 1),
            }
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        // Switches flipped in the overlay. The window may be hidden, so they
        // are carried out here and not when it is next drawn.
        let flipped = std::mem::take(&mut self.shared.switches.lock().unwrap().flipped);
        for key in flipped {
            let now = self.state.get(key);
            self.state.set(key, 1 - now);
        }
        self.carry_out();
        // A program muted for the stream in the switcher, or heard again.
        let muted = std::mem::take(&mut self.shared.switches.lock().unwrap().muted);
        for program in muted {
            let mut list = self.state.programs("apps.stage.mute");
            match list.iter().position(|was| program.starts_with(was.as_str())) {
                Some(there) => drop(list.remove(there)),
                None => list.push(program),
            }
            self.state.words.insert("apps.stage.mute", list.join(", "));
            self.state.changed = true;
            self.carry_out();
        }
        // What was picked for the output window, by a hotkey, the overlay or the switcher.
        let picked = std::mem::take(&mut self.shared.switches.lock().unwrap().picked);
        for picked in picked {
            self.put_on_stage(picked);
        }
    }

    /// Shows a pick in the output window. A pick is what the user wants
    /// Discord to see now, so the output window is turned on, and to listed
    /// programs (or to what is recorded), if it was not, and the message says so.
    fn put_on_stage(&mut self, picked: switcher::Picked) {
        // Picked for instant replay or recording: what that mode captures.
        if picked.mode > 0 {
            let target = match &picked.choice {
                switcher::Choice::Show(kaleido_engine::StagePick::One(kaleido_engine::StageSource::Window(handle))) => Some(Target::Window(*handle)),
                switcher::Choice::Show(kaleido_engine::StagePick::One(kaleido_engine::StageSource::Display(display))) => Some(Target::Display(*display)),
                _ => None,
            };
            if let Some(target) = target {
                let state = &mut self.state;
                if picked.mode == 1 {
                    state.target = target;
                    state.pick = None;
                } else {
                    state.rec_target = (target != state.target).then_some(target);
                }
                state.changed = true;
                let which = if picked.mode == 1 { "Instant replay" } else { "Recording" };
                state.say(format!("{which} captures {}", picked.name), false);
                self.carry_out();
            }
            return;
        }
        let state = &mut self.state;
        state.on_show = Some(picked.name.clone());
        let was = (state.get("stage.on"), state.get("stage.show"));
        let wanted = if picked.choice == switcher::Choice::Recorded { (1, 0) } else { (1, 1) };
        if was != wanted {
            state.set("stage.on", wanted.0);
            state.set("stage.show", wanted.1);
        }
        if let Some(pair) = &picked.pair {
            state.pairs = switcher::remember(&state.pairs, pair);
            state.changed = true;
        }
        // The mode first: the engine takes a pick only while it shows listed programs.
        self.carry_out();
        match picked.choice {
            switcher::Choice::Show(pick) => self.engine.send(Command::StageShow(pick)),
            // The set: whichever of its windows and screens the user is in.
            switcher::Choice::Follow(set) => self.engine.send(Command::StageShow(kaleido_engine::StagePick::Follow(set))),
            switcher::Choice::Recorded => {}
        }
        let turned = match (was, wanted) {
            (now, wanted) if now == wanted => "",
            ((0, _), _) => " · the output window is on now",
            (_, (_, 1)) => " · it shows your picks now, not what is recorded",
            _ => " · it shows what is recorded now",
        };
        self.state.say(format!("Kaleido Output: {}{turned}", picked.name), false);
    }

    /// Hands changed settings to the engine and the background thread, and saves them.
    fn carry_out(&mut self) {
        let state = &mut self.state;
        if std::mem::take(&mut state.changed) {
            self.engine.send(Command::Apply(state.settings()));
            self.engine.send(Command::Stage(state.stage_mode()));
            *self.shared.stage_programs.lock().unwrap() = state.stage_programs();
            self.shared.switches.lock().unwrap().follow(state);
            self.shared.switch.lock().unwrap().keys = state.switch_keys();
            *self.shared.switch_keys.lock().unwrap() = state.switch_text();
            *self.shared.stage_pairs.lock().unwrap() = state.pairs.clone();
            *self.shared.folder.lock().unwrap() = state.folder.clone();
            *self.shared.alerts.lock().unwrap() = state.alerts();
            *self.shared.sounds.lock().unwrap() = state.sounds();
            self.shared.sound.store(state.get("replay.sound") == 1, Relaxed);
            self.shared.clip.store(state.hotkey_clip().as_secs(), Relaxed);
            self.shared.replay_length.store(state.replay_length().as_secs(), Relaxed);
            self.shared.stage_hidden.store(state.get("stage.hide") == 1, Relaxed);
            *self.shared.stage_muted.lock().unwrap() = state.programs("apps.stage.mute");
            *self.shared.keys.lock().unwrap() = state.hotkeys();
            self.shared.auto.store(state.get("rec.auto"), Relaxed);
            *self.shared.auto_list.lock().unwrap() = state.programs("apps.record");
            self.shared.mark.store(state.get("app.mark"), Relaxed);
            self.shared.mark_corner.store(state.get("app.mark.at"), Relaxed);
            *self.shared.profile_rules.lock().unwrap() = state.profile_rules();
            win::start_with_windows(state.get("app.startup") == 1);
            state.save(&self.settings_file);
            self.sync_api();
        }
    }

    fn frame(&mut self, ui: &mut Ui) {
        if self.hide > 0 {
            self.hide -= 1;
            ui.ctx().send_viewport_cmd(ViewportCommand::Visible(false));
        }
        let state = &mut self.state;
        state.follow(self.engine.snapshot());
        let focused = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
        if focused {
            self.occluded = false;
        } else if state.t - self.occluded_checked > 0.25 {
            self.occluded_checked = state.t;
            self.occluded = win::window_occluded();
        }
        let hidden = state.popped && win::own_window(TITLE).is_some_and(|window| win::window_at(window).is_none());
        let occluded = self.occluded || hidden;
        if self.refresh_checked < 0.0 || state.t - self.refresh_checked > 1.0 {
            self.refresh_checked = state.t;
            self.refresh_hz = win::own_window(TITLE).and_then(win::refresh_rate).unwrap_or(60);
        }
        let preview_fps = if state.snap.fps == 0 { 30 } else { state.snap.fps }.clamp(1, self.refresh_hz).min(if focused { u32::MAX } else { 30 });
        if state.page.shows_picture() && !occluded {
            if let Some(preview) = self.engine.preview_at(preview_fps).filter(|p| p.serial != self.shown) {
                self.shown = preview.serial;
                let image = ColorImage::from_rgba_premultiplied([preview.width as usize, preview.height as usize], &preview.rgba);
                update_texture(&mut state.preview, ui.ctx(), "preview", image);
            }
        }
        if let Some(done) = self.refresh.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.refresh = None;
            state.sources = done.sources;
            state.outputs = done.outputs;
            state.inputs = done.inputs;
            state.cameras = done.cameras;
            state.vst3_plugins = done.vst3_plugins;
            state.settle_source();
            state.apply_scan(done.items);
            state.free = done.free;
            state.load = done.load;
        }
        let refresh_interval = if occluded { 6.0 } else { 2.0 };
        if self.refresh.is_none() && state.t - self.looked > refresh_interval {
            self.looked = state.t;
            let folder = state.folder.clone();
            let (give, take) = std::sync::mpsc::channel();
            self.refresh = Some(take);
            std::thread::spawn(move || {
                let _ = give.send(Refresh {
                    sources: kaleido_engine::sources(),
                    outputs: kaleido_engine::sound_outputs(),
                    inputs: kaleido_engine::sound_inputs(),
                    cameras: kaleido_engine::cameras(),
                    vst3_plugins: kaleido_engine::vst3_plugins(),
                    items: state::scan_folder(&folder),
                    free: win::free_space(&folder),
                    load: win::load(),
                });
            });
        }
        library::take(&self.reader, state, ui.ctx());

        for event in std::mem::take(&mut *self.shared.events.lock().unwrap()) {
            match event {
                Event::ClipSaved(path) => {
                    state.say("Clip saved", false);
                    if state.get("replay.after") == 1 {
                        win::reveal(&path);
                    }
                }
                Event::RecordingSaved(_) => state.say("Recording saved", false),
                // The main source's file says it for all of them.
                Event::AlsoSaved(_) => {}
                Event::ScreenshotSaved(path) => {
                    if state.get("shot.copy") == 1 && win::copy_image_to_clipboard(&path) {
                        state.say("Screenshot saved & copied to clipboard", false);
                    } else {
                        state.say("Screenshot saved", false);
                    }
                    if std::mem::take(&mut self.annotate_next_shot) && state.get("shot.annotate") == 1 {
                        if let Some(ed) = annotate::Editor::open(&path) {
                            state.annotate = Some(ed);
                            ui.ctx().send_viewport_cmd(ViewportCommand::Visible(true));
                            ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(false));
                            ui.ctx().send_viewport_cmd(ViewportCommand::Focus);
                        }
                    }
                }
                Event::OcrText(text) => {
                    if win::copy_text_to_clipboard(&text) {
                        state.say(format!("Copied {} characters from screen", text.chars().count()), false);
                    } else {
                        state.say("Could not copy recognized text to clipboard", true);
                    }
                }
                Event::Bookmarked => state.say("Bookmark set", false),
                Event::ReplayPreview { width, height, rgba, back } => {
                    let image = ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                    let tex = match state.replay_preview.take() {
                        Some((mut old, _, _)) if old.size() == image.size => {
                            old.set_partial([0, 0], image, TextureOptions::LINEAR);
                            old
                        }
                        Some((mut old, _, _)) => {
                            old.set(image, TextureOptions::LINEAR);
                            old
                        }
                        None => ui.ctx().load_texture("replay-preview", image, TextureOptions::LINEAR),
                    };
                    state.replay_preview = Some((tex, back, state.t));
                    continue;
                }
                Event::Failed(why) => state.say(why, true),
            }
            // A new file may have taken the folder over its limit.
            match state.clean_up() {
                0 => state.scan(),
                gone => state.say(format!("Over the storage limit: deleted the {gone} oldest files"), false),
            }
        }
        // A part marked on the display: taken, or given up.
        if let Some((done, mode)) = self.marking.as_ref().and_then(|(marking, mode)| marking.done().map(|part| ((marking.display, part), *mode))) {
            self.marking = None;
            if let (display, Some(part)) = done {
                if mode == 2 {
                    self.annotate_next_shot = state.get("shot.annotate") == 1;
                    self.engine.send(Command::ScreenshotRegion { display, part });
                } else if mode == 3 {
                    self.engine.send(Command::OcrRegion { display, part });
                } else {
                    let target = Target::Region(display, part);
                    match mode {
                        1 => state.rec_target = (target != state.target).then_some(target),
                        _ => {
                            state.target = target;
                            state.pick = None;
                        }
                    }
                    state.changed = true;
                    let which = if mode == 1 { "Recording" } else { "Instant replay" };
                    state.say(format!("{which} captures a part of display {}: {}×{}", display + 1, part[2], part[3]), false);
                }
            }
        }
        // Sync in-app media player with Trim view.
        if let Some(trim) = &mut state.trim {
            if self.player.as_ref().is_none_or(|(p, _)| p.path() != trim.path) {
                self.player = Some((open_player(trim), 0));
            }
            if let Some((player, last_serial)) = &mut self.player {
                let snap = player.snapshot();
                trim.playing = snap.playing;
                trim.track = snap.track;
                trim.viewable = snap.viewable;
                if !snap.track_names.is_empty() {
                    trim.track_names = snap.track_names;
                }
                if snap.playing {
                    trim.at = snap.position.as_secs_f32().clamp(0.0, trim.length);
                    trim.asked = trim.at;
                }
                if let Some((serial, w, h, rgba)) = player.take_frame(*last_serial) {
                    *last_serial = serial;
                    let image = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                    update_texture(&mut trim.frame, ui.ctx(), "trim-frame", image);
                }
            }
        } else if self.player.is_some() {
            self.player = None;
        }
        if state.countdown.is_some_and(|at| state.t >= at) {
            state.countdown = None;
            self.engine.send(Command::Record(true));
        }

        let ctx = ui.ctx().clone();
        let zoom = ctx.zoom_factor();
        let wanted = zoom_for(ctx.content_rect().size() * zoom);
        let zooming = !hidden && (wanted - zoom).abs() > 0.005;
        if zooming {
            ctx.set_zoom_factor(wanted);
        }

        if hidden {
            state.t = ui.input(|i| i.time);
        } else {
            draw(ui, state);
        }
        if !(zooming && self.controls.window.is_none()) {
            pop_out(ui.ctx(), state, &mut self.controls, &self.icon);
        }

        for action in std::mem::take(&mut state.actions) {
            match action {
                // With a countdown set, the button starts it; a second press calls it off.
                Action::Record => match (state.snap.recording.is_some(), state.countdown.take(), [0.0, 3.0, 5.0][state.get("rec.countdown")]) {
                    (true, ..) => self.engine.send(Command::Record(false)),
                    (false, Some(_), _) => {}
                    (false, None, wait) if wait > 0.0 => state.countdown = Some(state.t + wait),
                    (false, None, _) => self.engine.send(Command::Record(true)),
                },
                Action::Pause => self.engine.send(Command::Pause(!state.snap.paused)),
                Action::Clip => self.engine.send(Command::SaveClip { last: state.clip() }),
                Action::PreviewReplay(back) => self.engine.send(Command::PreviewReplay { back }),
                Action::Screenshot { window } => self.engine.send(Command::Screenshot { window }),
                Action::SnipRegion => {
                    if self.marking.is_none() {
                        let display = match state.target {
                            Target::Display(d) | Target::Region(d, _) => d,
                            _ => 0,
                        };
                        self.marking = region::start_snip(display).map(|m| (m, 2));
                        if self.marking.is_none() {
                            state.say("No display found for region screenshot", true);
                        }
                    }
                }
                Action::OcrRegion => {
                    if self.marking.is_none() {
                        let display = match state.target {
                            Target::Display(d) | Target::Region(d, _) => d,
                            _ => 0,
                        };
                        self.marking = region::start_ocr(display).map(|m| (m, 3));
                        if self.marking.is_none() {
                            state.say("No display found for text capture", true);
                        }
                    }
                }
                Action::Annotate(path) => match annotate::Editor::open(&path) {
                    Some(ed) => state.annotate = Some(ed),
                    None => state.say("Could not open screenshot for annotation", true),
                },
                Action::SaveAnnotated { source, width, height, rgba } => {
                    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
                    let out = (1..)
                        .map(|n| if n == 1 { format!("{stem} edited.png") } else { format!("{stem} edited ({n}).png") })
                        .map(|name| source.with_file_name(name))
                        .find(|p| !p.exists())
                        .unwrap();
                    match kaleido_engine::save_picture(&out, width, height, &rgba, false) {
                        Ok(()) => {
                            state.say("Annotated copy saved", false);
                            state.scan();
                            state.selected = Some(out);
                        }
                        Err(e) => state.say(format!("Could not save annotated screenshot: {}", e.message()), true),
                    }
                }
                Action::CopyAnnotated { width, height, rgba } => {
                    if win::copy_rgba_to_clipboard(width, height, &rgba) {
                        state.say("Annotated screenshot copied to clipboard", false);
                    } else {
                        state.say("Could not copy annotated screenshot", true);
                    }
                }
                Action::CopyClipboard(paths) => {
                    let copied = if paths.len() == 1 && matches!(paths[0].extension().and_then(|e| e.to_str()), Some("png" | "jpg" | "jpeg" | "bmp")) {
                        win::copy_image_to_clipboard(&paths[0])
                    } else {
                        win::copy_files_to_clipboard(&paths)
                    };
                    if copied {
                        state.say("Copied to clipboard", false);
                    } else {
                        state.say("Could not copy to clipboard", true);
                    }
                }
                Action::PlayToggle => {
                    if let Some(trim) = &mut state.trim {
                        if self.player.as_ref().is_none_or(|(p, _)| p.path() != trim.path) {
                            self.player = Some((open_player(trim), 0));
                        }
                        if let Some((player, _)) = &self.player {
                            if trim.playing {
                                player.pause();
                            } else {
                                player.seek(Duration::from_secs_f32(trim.at));
                                player.play();
                            }
                        }
                    }
                }
                Action::PlaySeek(at) => {
                    if let Some((player, _)) = &self.player {
                        player.seek(at);
                    }
                }
                Action::PlayTrack(track) => {
                    if let Some((player, _)) = &self.player {
                        player.set_track(track);
                    }
                }
                Action::PlayMute => {
                    if let Some(trim) = &mut state.trim {
                        trim.muted = !trim.muted;
                        if let Some((player, _)) = &self.player {
                            player.set_volume(if trim.muted { 0.0 } else { 1.0 });
                        }
                    }
                }
                Action::PickFolder => {
                    if let Some(folder) = win::pick_folder(&state.folder) {
                        state.folder = folder;
                        state.changed = true;
                        state.scan();
                    }
                }
                Action::PickFile(key, media) => {
                    let now = state.words.get(key).map(|file| PathBuf::from(file.trim()));
                    if let Some(file) = win::pick_file(now.as_deref(), media) {
                        state.words.insert(key, file.display().to_string());
                        state.changed = true;
                    }
                }
                Action::TryAlert(key) => {
                    let at = state::ALERTS.iter().position(|alert| *alert == key).unwrap_or(0);
                    match state.alerts().get(at).cloned().flatten() {
                        Some(alert) => self.engine.send(Command::Alert(alert)),
                        None => state.say("Pick a picture first", true),
                    }
                }
                Action::TrySound(key) => {
                    let at = state::SOUNDS.iter().position(|sound| *sound == key).unwrap_or(0);
                    match state.sounds().get(at).cloned().flatten() {
                        Some(sound) => {
                            self.engine.send(Command::Sound(sound));
                            // Silence here is what was asked for. With nothing
                            // being encoded the engine says why instead.
                            if !state.snap.encoder.is_empty() {
                                state.say("Playing into the recording, not on your speakers", false);
                            }
                        }
                        None => state.say("Pick a sound first", true),
                    }
                }
                Action::Open(path) => win::open(&path),
                Action::Reveal(path) => win::reveal(&path),
                Action::Delete(path) => {
                    if win::recycle(&path) {
                        state.forget(&path);
                        state.say("Moved to the Recycle Bin", false);
                        state.scan();
                    } else {
                        state.say("Windows could not delete that file. Is it still being recorded?", true);
                    }
                }
                Action::DeleteMany(files) => {
                    let gone = files.iter().filter(|file| win::recycle(file)).inspect(|file| state.forget(file)).count();
                    state.say(format!("Moved {gone} of {} files to the Recycle Bin", files.len()), gone < files.len());
                    state.scan();
                }
                Action::CopyOut(files) => {
                    if let Some(folder) = win::pick_folder(&state.folder) {
                        // A file of the same name already there is left alone.
                        let copied = files.iter().filter(|file| file.file_name().is_some_and(|name| !folder.join(name).exists() && std::fs::copy(file, folder.join(name)).is_ok())).count();
                        state.say(format!("Copied {copied} of {} files", files.len()), copied < files.len());
                    }
                }
                Action::Bookmark => self.engine.send(Command::Bookmark),
                Action::Overlay => self.shared.overlay_asked.store(true, Relaxed),
                Action::ChooseShown => self.shared.choose_asked.store(true, Relaxed),
                Action::ExportEdl(path, fps, marks) => {
                    let edl_path = path.with_extension("edl");
                    let title = path.file_stem().map_or_else(|| "Kaleido".to_owned(), |s| s.to_string_lossy().into_owned());
                    let durs: Vec<Duration> = marks.into_iter().map(|secs| Duration::from_secs_f32(secs.max(0.0))).collect();
                    match kaleido_engine::export_edl(&edl_path, &title, fps, &durs) {
                        Ok(()) => state.say(format!("Exported {} bookmarks to {}", durs.len(), edl_path.file_name().unwrap_or_default().to_string_lossy()), false),
                        Err(e) => state.say(format!("Could not export .edl: {e}"), true),
                    }
                }
                Action::MarkPart(display, mode) => {
                    if self.marking.is_none() {
                        let now = match if mode == 1 { state.recorded() } else { state.target } {
                            Target::Region(of, part) if of == display => Some(part),
                            _ => None,
                        };
                        self.marking = region::start(display, now).map(|marking| (marking, mode));
                        if self.marking.is_none() {
                            state.say("That display is not there any more", true);
                        }
                    }
                }
                Action::Stream => self.engine.send(Command::Stream(if state.snap.streaming.is_some() { None } else { state.stream_to() })),
                Action::Ask(ask) => drop(self.reader.0.send(ask)),
                Action::SaveProfile(name) => {
                    let dir = win::profiles_dir();
                    match state.save_profile(&dir, &name) {
                        Ok(saved) => {
                            state.active_profile = Some(saved.clone());
                            state.profiles = state::list_profiles(&dir);
                            state.say(format!("Saved profile '{saved}'"), false);
                        }
                        Err(e) => state.say(format!("Could not save profile: {e}"), true),
                    }
                }
                Action::LoadProfile(name) => {
                    let dir = win::profiles_dir();
                    if state.load_profile(&dir, &name) {
                        state.say(format!("Loaded profile '{name}'"), false);
                    } else {
                        state.say(format!("Profile '{name}' was not found"), true);
                    }
                }
                Action::DeleteProfile(name) => {
                    let dir = win::profiles_dir();
                    if state::delete_profile(&dir, &name) {
                        state.profiles = state::list_profiles(&dir);
                        if state.active_profile.as_deref() == Some(name.as_str()) {
                            state.active_profile = None;
                        }
                        state.say(format!("Deleted profile '{name}'"), false);
                    }
                }
                Action::InstallUpdate(info) => {
                    let _ = self.updater.tx.send(updater::UpdateAsk::Install(info));
                }
                Action::CheckUpdate => {
                    let _ = self.updater.tx.send(updater::UpdateAsk::Check { manual: true });
                }
                Action::SwitchScene(index) => {
                    if index < state.scenes.len() {
                        state.active_scene = index;
                        let tr = state.transition();
                        self.engine.send(Command::SwitchScene { index, transition: tr });
                        state.changed = true;
                        state.say(format!("Scene: {}", state.scenes[index].name), false);
                    }
                }
                Action::PickLayerImage(scene_idx) => {
                    if let Some(file) = win::pick_file(None, settings::Media::Picture) {
                        if let Some(sc) = state.scenes.get_mut(scene_idx) {
                            let label = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                            sc.layers.push(kaleido_engine::SceneLayer {
                                name: if label.is_empty() { "Image".into() } else { label },
                                visible: true,
                                rect: [0.05, 0.05, 0.30, 0.30],
                                opacity: 1.0,
                                kind: kaleido_engine::LayerKind::Image(file),
                            });
                            state.changed = true;
                        }
                    }
                }
            }
        }
        self.carry_out();

        // While a new hotkey is being pressed, the old ones must not fire.
        self.shared.keys_paused.store(self.state.binding.is_some(), Relaxed);

        let wait = if occluded {
            Duration::from_millis(500)
        } else if self.state.page.shows_picture() {
            Duration::from_secs_f64(1.0 / preview_fps as f64)
        } else if self.state.trim.as_ref().is_some_and(|trim| trim.playing) {
            Duration::from_secs_f64(1.0 / 60.0)
        } else if focused {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(250)
        };
        ui.ctx().request_repaint_after(wait);
    }

    /// Ends the background thread, so that ours is the last hold on the engine:
    /// dropping it then completes any open recording.
    fn shut_down(&mut self) {
        self.api_server.shutdown();
        self.shared.stop.store(true, Relaxed);
        if let Some(background) = self.background.take() {
            let _ = background.join();
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.tray(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }

    fn on_exit(&mut self) {
        self.shut_down();
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.shut_down();
    }
}

fn main() -> eframe::Result {
    crash::keep_evidence();
    // `--cmd <action>` forwards a control verb to the running instance and exits immediately.
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--cmd") {
        if let Some(cmd) = args.get(pos + 1) {
            let _ = background::send_cli_command(cmd);
        }
        return Ok(());
    }
    // One Kaleido at a time: a second start just brings the first one's window up.
    if background::hand_over_to_running() {
        return Ok(());
    }
    // A test run (CLAUDE.md) must not come back by itself as the user's own Kaleido.
    if std::env::var_os("KALEIDO_DATA").is_none() {
        win::restart_if_it_dies();
    }
    // "--hidden" is how Windows starts us at sign-in: straight to the tray.
    let hidden = std::env::args().any(|arg| arg == "--hidden");
    let icon = Arc::new(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("the bundled icon is a valid PNG"));
    let viewport = ViewportBuilder::default().with_inner_size([1700.0, 1250.0]).with_min_inner_size([800.0, 600.0]).with_icon(icon.clone()).with_visible(!hidden);
    eframe::run_native(TITLE, eframe::NativeOptions { viewport, ..Default::default() }, Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, hidden, icon)))))
}

/// The window's content scales with the window, as a picture does, by one
/// factor for every page: the layout's design size always shows whole.
fn zoom_for(window: Vec2) -> f32 {
    (window.x / layout::DESIGN.x).min(window.y / layout::DESIGN.y).clamp(0.5, 2.0)
}

#[cfg(test)]
mod shots {
    use super::*;
    use kaleido_engine::{Heard, Snapshot};

    /// Two off-screen renders at once crash in the graphics driver (an access
    /// violation, on this PC's pair of GPUs): each render test holds this.
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The dropdown: a click opens its list, a click on an option picks it and
    /// closes the list, and a click elsewhere closes it without a pick.
    #[test]
    fn a_dropdown_opens_picks_and_closes() {
        let picked = std::rc::Rc::new(std::cell::Cell::new(0));
        let (shown, mut fonts_ready) = (picked.clone(), false);
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(300.0, 220.0)).build_ui(move |ui| {
            if !std::mem::replace(&mut fonts_ready, true) {
                return kit::install(ui.ctx());
            }
            let ui = &mut ui.new_child(UiBuilder::new().max_rect(ui.ctx().content_rect()));
            if let Some(option) = kit::dropdown(ui, Rect::from_min_size(pos2(20.0, 20.0), vec2(200.0, 36.0)), "test", &["One", "Two", "Three"], shown.get()) {
                shown.set(option);
            }
        });
        let click = |harness: &mut egui_kittest::Harness<'_>, at: Pos2| {
            harness.hover_at(at);
            harness.drag_at(at);
            harness.drop_at(at);
            harness.run_steps(2);
        };
        harness.run_steps(2);
        // The list opens 3 px under the well, with a 3 px edge and rows of 30.
        let option = |row: f32| pos2(120.0, 20.0 + 36.0 + 6.0 + 30.0 * row + 15.0);
        click(&mut harness, pos2(120.0, 38.0));
        click(&mut harness, option(2.0));
        assert_eq!(picked.get(), 2, "the third option was clicked");
        // Closed now: a click where the list was does nothing.
        click(&mut harness, option(0.0));
        assert_eq!(picked.get(), 2, "the list should have closed after the pick");
        // Open, click away, and the place where an option was is dead again.
        click(&mut harness, pos2(120.0, 38.0));
        click(&mut harness, pos2(280.0, 200.0));
        click(&mut harness, option(0.0));
        assert_eq!(picked.get(), 2, "a click elsewhere should close the list without a pick");
    }
    /// A hotkey waiting for its new keys takes the next ones pressed. Keys that
    /// already do something else are refused, so is a bare letter, and Esc keeps
    /// the old ones.
    #[test]
    fn a_hotkey_takes_the_keys_pressed_for_it() {
        let state = std::rc::Rc::new(std::cell::RefCell::new(State::new(PathBuf::from("C:\\Clips"))));
        let (shown, mut ready) = (state.clone(), false);
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(420.0, 640.0)).build_ui(move |ui| {
            if !std::mem::replace(&mut ready, true) {
                return kit::install(ui.ctx());
            }
            settings::page(ui, settings::page_at("Hotkeys"), &mut shown.borrow_mut());
        });
        harness.run_steps(2);
        let held = Modifiers::CTRL | Modifiers::SHIFT;

        state.borrow_mut().binding = Some("key.clip");
        harness.key_press_modifiers(held, Key::F7);
        harness.run_steps(2);
        assert_eq!(state.borrow().keys["key.clip"], "Ctrl + Shift + F7");
        assert!(state.borrow().binding.is_none() && state.borrow().changed);
        assert_eq!(state.borrow().hotkeys()[0].1, Some((2 | 4, 0x76)));

        state.borrow_mut().binding = Some("key.record");
        harness.key_press_modifiers(held, Key::F7);
        harness.run_steps(2);
        assert_eq!(state.borrow().keys["key.record"], "Alt + R", "keys that already save a clip cannot also record");
        harness.key_press(Key::Q);
        harness.run_steps(2);
        assert_eq!(state.borrow().keys["key.record"], "Alt + R", "a bare letter is not a hotkey");
        assert_eq!(state.borrow().binding, Some("key.record"), "still waiting for keys that can be used");
        harness.key_press(Key::Escape);
        harness.run_steps(2);
        assert!(state.borrow().binding.is_none());
        assert_eq!(state.borrow().keys["key.record"], "Alt + R");
    }

    /// A part of the display is marked by dragging on the preview, and Enter
    /// makes it the thing captured; Esc gives the marking up.
    #[test]
    fn a_part_of_the_display_is_marked_on_the_preview() {
        let mut made = State::new(PathBuf::from("C:\\Clips"));
        made.sources = vec![kaleido_engine::Source { name: "Display 1 · 1920×1080".into(), width: 1920, height: 1080, refresh: 144, target: Target::Display(0) }];
        made.snap = kaleido_engine::Snapshot { input: (1920, 1080), output: (1920, 1080), fps: 60, ..Default::default() };
        made.pick = Some(state::Pick { display: 0, from: None, part: None });
        made.page = Page::Studio;
        let state = std::rc::Rc::new(std::cell::RefCell::new(made));
        let (shown, mut step) = (state.clone(), 0);
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(1280.0, 800.0)).build_ui(move |ui| {
            step += 1;
            if step == 1 {
                return kit::install(ui.ctx());
            }
            let state = &mut shown.borrow_mut();
            if state.preview.is_none() {
                state.preview = Some(ui.ctx().load_texture("preview", ColorImage::new([320, 180], vec![Color32::DARK_BLUE; 320 * 180]), TextureOptions::LINEAR));
            }
            draw(ui, state);
        });
        harness.run_steps(2);
        let shown = wall::preview_rect(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0)), &state.borrow());
        let scale = 1920.0 / shown.width();
        let want = [(400.0 - shown.left()) * scale, (200.0 - shown.top()) * scale, 300.0 * scale, 200.0 * scale].map(|v| v as u32);
        harness.hover_at(pos2(400.0, 200.0));
        harness.drag_at(pos2(400.0, 200.0));
        harness.run_steps(2);
        harness.hover_at(pos2(700.0, 400.0));
        harness.run_steps(2);
        harness.drop_at(pos2(700.0, 400.0));
        harness.run_steps(2);
        let part = state.borrow().pick.as_ref().and_then(|pick| pick.part).expect("nothing was marked");
        for (got, want) in part.into_iter().zip(want) {
            assert!(got % 2 == 0 && got.abs_diff(want) <= 8, "{part:?} against {want}");
        }
        harness.key_press(Key::Enter);
        harness.run_steps(2);
        assert_eq!(state.borrow().target, Target::Region(0, part));
        assert!(state.borrow().pick.is_none() && state.borrow().changed);

        // Esc gives a marking up, and what was being captured stays.
        state.borrow_mut().pick = Some(state::Pick { display: 0, from: None, part: Some([0, 0, 640, 360]) });
        harness.key_press(Key::Escape);
        harness.run_steps(2);
        assert!(state.borrow().pick.is_none());
        assert_eq!(state.borrow().target, Target::Region(0, part));
    }

    #[test]
    fn one_zoom_for_every_page() {
        for window in [vec2(800.0, 600.0), vec2(1280.0, 720.0), vec2(1920.0, 1080.0), vec2(2560.0, 1440.0), vec2(3440.0, 1440.0)] {
            let zoom = zoom_for(window);
            let design = layout::DESIGN;
            assert!(design.x * zoom <= window.x + 0.5 && design.y * zoom <= window.y + 0.5 || zoom == 0.5, "the layout fits a {window:?} window");
            assert!(design.x * zoom >= window.x - 0.5 || design.y * zoom >= window.y - 0.5 || zoom == 2.0, "the layout fills a {window:?} window one way");
        }
    }

    /// A harness's first pass: the fonts, and the zoom the window would have at this size.
    fn first_pass(ui: &Ui, size: Vec2) {
        kit::install(ui.ctx());
        ui.ctx().set_zoom_factor(zoom_for(size));
    }

    /// The stand-in for the screen in every shot: a plain gradient.
    fn gradient() -> ColorImage {
        let pixels = (0..180usize).flat_map(|y| (0..320usize).map(move |x| Color32::from_rgb((40 + x / 3) as u8, (50 + y / 2) as u8, 110)));
        ColorImage::new([320, 180], pixels.collect())
    }

    /// Renders the window off screen from made-up engine state, so the look can
    /// be checked without a display or an encoder, each page at the size the
    /// layout is drawn for: `target/shots/home.png`, `studio.png`, `live.png`,
    /// `settings.png`, other sections of Settings to `settings-*.png` (one with a
    /// hotkey waiting for its keys); Studio with the controls popped out to `popped.png`,
    /// the window they pop out into stacked to `popped-window.png` (with the screenshot
    /// menu open, `popped-window-menu.png`) and in one line to `popped-line.png` (with
    /// the scene menu open above it, `popped-line-menu.png`; narrower,
    /// `popped-line-narrow.png` and `popped-line-least.png`; with instant replay half
    /// full and full, `replay-half.png` and `replay-full.png`), and Home to `home-popped.png`, and Home at a small zoom to `home-zoom-small.png`;
    /// the screenshot and profile menus open to `bar-menu.png` and `top-menu.png`; Studio
    /// with other steps of the mic chain open to `studio-input.png` and
    /// `studio-plugin.png`, and in smaller and wider windows to `studio-small.png` and
    /// `studio-wide.png`; with more scenes and profiles than their trays show at once,
    /// Studio to `studio-many.png` and Settings to `settings-many.png`.
    #[test]
    fn render_window() {
        let _one_at_a_time = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&out).unwrap();
        let mut state = State::new(PathBuf::from("D:\\Videos\\Kaleido"));
        state.sources = vec![
            kaleido_engine::Source { name: "Display 1 · 1920×1080".into(), width: 1920, height: 1080, refresh: 144, target: Target::Display(0) },
            kaleido_engine::Source { name: "Starfall".into(), width: 1600, height: 900, refresh: 144, target: Target::Window(1) },
        ];
        state.snap = Snapshot {
            source: "Display 1 · 1920×1080".into(),
            input: (1920, 1080),
            refresh: 144,
            output: (1920, 1080),
            fps: 60,
            encoder: "NVIDIA H.264 Encoder MFT".into(),
            recording: Some(Duration::from_secs(72)),
            replay: Some((Duration::from_secs(120), 310 << 20)),
            replay_on_disk: false,
            work_ms: 4.1,
            encode_ms: 5.5,
            megabits: 21.4,
            levels: [0.32, 0.02],
            audio_apps: vec![("Starfall".into(), Heard::Track(2)), ("chrome".into(), Heard::Mix), ("Discord".into(), Heard::Track(3)), ("Spotify".into(), Heard::LeftOut)],
            encoded_fps: 59.9,
            fps_history: (0..120).map(|i| 60.0 - if i > 96 { 1.5 * ((i * 7 % 5) as f32 / 4.0) } else { 0.0 }).collect(),
            dropped: 0,
            protected: Some("Opera".into()),
            // Whatever the engine reports beyond this is left at its default.
            ..Default::default()
        };
        state.tab = 0;
        state.set("audio.tracks", 2);
        state.words.insert("apps.leave", "spotify".into());
        state.set("audio.mic", 1);
        state.set("stage.on", 1);
        state.words.insert("alert.p1", r"C:\Pictures\gg.png".into());
        state.words.insert("sound.p1", r"C:\Sounds\airhorn.wav".into());
        state.snap.streaming = Some(Duration::from_secs(5412));
        state.snap.stream_live = true;
        state.on_show = Some("Starfall".into());
        state.profiles = vec!["Counter-Strike 2".into(), "Desktop".into(), "Starfall".into()];
        state.active_profile = Some("Starfall".into());
        state.free = Some(212 << 30);
        state.load = (Some(7.0), Some(31.0));
        made_up_studio(&mut state);
        state.words.insert("profiles.rules", "starfall=Starfall, cs2=Counter-Strike 2".into());
        state.set("app.startup", 1);
        state.set("privacy.on", 1);
        let made = [
            ("Starfall Clip 2026-11-26 20-15-02", "Starfall", state::FileKind::Clip, 20, 3),
            ("Counter-Strike 2 Clip 2026-11-26 19-52-40", "Counter-Strike 2", state::FileKind::Clip, 45, 26),
            ("Starfall 2026-11-26 18-30-11", "Starfall", state::FileKind::Recording, 1840, 70),
            ("Screenshot 2026-11-26 18-12-45", "Starfall", state::FileKind::Screenshot, 0, 130),
            ("Valorant Clip 2026-11-25 23-04-00", "Valorant", state::FileKind::Clip, 30, 1300),
        ];
        for (name, app, kind, seconds, minutes_old) in made {
            let path = state.folder.join(app).join(format!("{name}.mp4"));
            let modified = std::time::SystemTime::now() - Duration::from_secs(minutes_old * 60);
            let info = kaleido_engine::Info { length: Duration::from_secs(seconds), size: (1920, 1080), fps: 60.0, codec: "HEVC".into(), audio_tracks: 1, audio_track_names: Vec::new() };
            state.details.insert(path.clone(), state::Detail { stamp: (modified, 0), info: Some(info), marks: Vec::new(), thumb: None, thumb_asked: true, seen: 0.0 });
            state.items.push(state::Item { path, name: name.into(), app: app.into(), kind, bytes: (seconds + 1) * (3 << 20), modified });
        }
        state.items.sort_by_key(|item| std::cmp::Reverse(item.modified));
        let state = std::cell::RefCell::new(state);
        let shot_with = |size: Vec2, pixels_per_point: f32, name: &str, menu: Option<&str>| {
            let mut step = 0;
            let mut harness = egui_kittest::Harness::builder().with_size(size).with_pixels_per_point(pixels_per_point).wgpu().build_ui(|ui| {
                let state = &mut *state.borrow_mut();
                step += 1;
                if step == 1 {
                    state.preview = None;
                    state.details.values_mut().for_each(|detail| detail.thumb = None);
                    return first_pass(ui, size);
                }
                if state.preview.is_none() {
                    state.preview = Some(ui.ctx().load_texture("preview", gradient(), TextureOptions::LINEAR));
                }
                for detail in state.details.values_mut().filter(|detail| detail.thumb.is_none()) {
                    detail.thumb = Some(ui.ctx().load_texture("thumbnail", gradient(), TextureOptions::LINEAR));
                }
                if let Some(menu) = menu.filter(|_| step == 2) {
                    ui.ctx().data_mut(|data| data.insert_temp(chrome::id(menu).with("menu"), true));
                }
                draw(ui, state);
                state.actions.clear();
            });
            harness.run_steps(4);
            harness.render().unwrap().save(out.join(name)).unwrap();
        };
        let shot_at = |size: Vec2, pixels_per_point: f32, name: &str| shot_with(size, pixels_per_point, name, None);
        let shot = |size: Vec2, name: &str| shot_at(size, 1.5, name);
        let page = |page: Page| state.borrow_mut().page = page;
        let design = layout::DESIGN;
        shot(design, "home.png");
        shot_at(design, 0.6, "home-zoom-small.png");
        page(Page::Studio);
        shot(design, "studio.png");
        shot_at(design, 0.6, "studio-zoom-small.png");
        shot_with(design, 1.5, "bar-menu.png", Some("screenshot"));
        shot_with(design, 1.5, "top-menu.png", Some("profile"));
        state.borrow_mut().open = Some(wall::Step::Input);
        shot(design, "studio-input.png");
        state.borrow_mut().open = Some(wall::Step::Plugin);
        state.borrow_mut().set("mic.talk", 1);
        shot(design, "studio-plugin.png");
        state.borrow_mut().set("mic.talk", 0);
        state.borrow_mut().open = None;
        page(Page::Live);
        shot(design, "live.png");
        shot_at(design, 0.6, "live-zoom-small.png");
        page(Page::Settings);
        shot(design, "settings.png");
        for (section, name) in [("Recording", "settings-recording.png"), ("Sound", "settings-sound.png"), ("Capture", "settings-capture.png"), ("Scenes", "settings-scenes.png"), ("Alerts", "settings-alerts.png"), ("Output window", "settings-output.png"), ("Files", "settings-files.png")] {
            state.borrow_mut().tab = settings::section_at(section);
            shot(design, name);
        }
        state.borrow_mut().tab = settings::section_at("Hotkeys");
        state.borrow_mut().binding = Some("key.record");
        shot(design, "settings-binding.png");
        state.borrow_mut().binding = None;
        state.borrow_mut().tab = 0;
        shot_at(design, 0.6, "settings-zoom-small.png");
        page(Page::Library);
        shot_at(design, 0.6, "library-zoom-small.png");
        page(Page::Studio);
        state.borrow_mut().popped = true;
        shot(design, "popped.png");
        let window_shot = |name: &str, size: Vec2, menu: Option<(&str, bool)>| {
            let spare = std::cell::Cell::new([0.0f32; 2]);
            for last in [false, true] {
                let mut step = 0;
                let grown = size + vec2(0.0, spare.get()[0] + spare.get()[1]);
                let mut harness = egui_kittest::Harness::builder().with_size(grown).with_pixels_per_point(1.5).wgpu().build_ui(|ui| {
                    let state = &mut *state.borrow_mut();
                    step += 1;
                    if step == 1 {
                        return kit::install(ui.ctx());
                    }
                    if let Some((menu, _)) = menu.filter(|_| step == 2) {
                        ui.ctx().data_mut(|data| data.insert_temp(chrome::id(menu).with("menu"), true));
                    }
                    let asks = chrome::window(ui, state, spare.get());
                    if !last {
                        let up = menu.is_some_and(|(_, up)| up);
                        spare.set(asks.menu.map_or([0.0; 2], |[below, above]| if up { [above, 0.0] } else { [0.0, below] }));
                    }
                    state.actions.clear();
                });
                harness.run_steps(4);
                if last {
                    harness.render().unwrap().save(out.join(name)).unwrap();
                }
            }
        };
        window_shot("popped-window.png", chrome::CONTROLS_SIZE, None);
        window_shot("popped-window-menu.png", chrome::CONTROLS_SIZE, Some(("screenshot", false)));
        window_shot("popped-line.png", vec2(1100.0, 48.0), None);
        window_shot("popped-line-menu.png", vec2(1100.0, 48.0), Some(("scene", true)));
        window_shot("popped-line-narrow.png", vec2(720.0, 48.0), None);
        window_shot("popped-line-least.png", vec2(560.0, 48.0), None);
        {
            let kept = state.borrow().snap.replay;
            for (seconds, name) in [(60, "replay-half.png"), (120, "replay-full.png")] {
                state.borrow_mut().snap.replay = Some((Duration::from_secs(seconds), (seconds as usize) << 22));
                window_shot(name, vec2(1400.0, 48.0), None);
            }
            state.borrow_mut().snap.replay = kept;
        }
        assert!(state.borrow().popped, "drawing the window leaves it popped out");
        page(Page::Home);
        shot(design, "home-popped.png");
        state.borrow_mut().popped = false;
        page(Page::Studio);
        shot(vec2(1280.0, 800.0), "studio-small.png");
        shot(vec2(2400.0, 1000.0), "studio-wide.png");
        {
            let state = &mut *state.borrow_mut();
            let more = ["Intermission", "Interview", "Credits"].map(|name| kaleido_engine::Scene { name: name.into(), layers: Vec::new() });
            state.scenes.extend(more);
            state.profiles.extend(["Valorant", "Minecraft", "Desktop capture"].map(String::from));
        }
        shot(design, "studio-many.png");
        page(Page::Settings);
        shot(design, "settings-many.png");
    }

    /// What Studio and Live show beyond the engine's made-up state: scenes with
    /// their layers, a microphone with a plugin, a screenshot, and a second
    /// place to stream to beside one turned off.
    fn made_up_studio(state: &mut State) {
        use kaleido_engine::{LayerKind, Scene, SceneLayer};
        let layer = |name: &str, rect: [f32; 4], kind: LayerKind| SceneLayer { name: name.into(), visible: true, rect, opacity: 1.0, kind };
        let full = [0.0, 0.0, 1.0, 1.0];
        let backdrop = || layer("Backdrop", full, LayerKind::Color([16, 16, 22, 255]));
        state.scenes = vec![
            Scene {
                name: "Gameplay".into(),
                layers: vec![
                    SceneLayer::main_capture(),
                    layer("Webcam frame", [0.76, 0.70, 0.21, 0.25], LayerKind::Image(r"C:\Pictures\frame.png".into())),
                    layer("Alerts", [0.36, 0.04, 0.28, 0.12], LayerKind::Web { url: "https://streamlabs.com/alert-box".into(), refresh_secs: 5 }),
                    SceneLayer { visible: false, ..layer("Banner", [0.25, 0.84, 0.5, 0.1], LayerKind::Text("Back in five".into())) },
                ],
            },
            Scene { name: "Just chatting".into(), layers: vec![backdrop(), SceneLayer::main_capture()] },
            Scene { name: "Starting soon".into(), layers: vec![backdrop(), layer("Title", [0.25, 0.42, 0.5, 0.14], LayerKind::Text("Starting soon".into()))] },
            Scene { name: "Be right back".into(), layers: vec![backdrop()] },
        ];
        state.snap.track_levels = vec![0.42, 0.21, 0.31, 0.12, 0.0, 0.0];
        state.snap.levels = [0.32, 0.21];
        state.snap.stream_megabits = 6.0;
        state.inputs = vec![kaleido_engine::SoundOutput { id: "mv7".into(), name: "Shure MV7".into(), default: true }];
        state.mic_device = Some("mv7".into());
        let comp = PathBuf::from(r"C:\Program Files\Common Files\VST3\ReaComp.vst3");
        state.vst3_plugins = vec![kaleido_engine::Vst3Plugin { name: "ReaComp".into(), path: comp.clone() }];
        state.vst3_plugin = Some(comp);
        for (key, value) in [("mic.clean", 3), ("mic.mid", 3), ("mic.treble", 1), ("mic.duck", 1), ("mic.limit", 1), ("mic.even", 1), ("video.scale", 2), ("rec.split", 2)] {
            state.set(key, value);
        }
        state.words.insert("stream.key", "live_0000".into());
        state.words.insert("stream.extra", "rtmps://a.rtmps.youtube.com/live2|abc, #srt://edit-pc:9000".into());
        let shot = state.folder.join("Starfall").join("Starfall 2026-11-26 18-02-45.png");
        let modified = std::time::SystemTime::now() - Duration::from_secs(2 * 3600);
        let info = kaleido_engine::Info { length: Duration::ZERO, size: (1920, 1080), fps: 0.0, codec: "PNG".into(), audio_tracks: 0, audio_track_names: Vec::new() };
        state.details.insert(shot.clone(), state::Detail { stamp: (modified, 0), info: Some(info), marks: Vec::new(), thumb: None, thumb_asked: true, seen: 0.0 });
        state.items = vec![state::Item { path: shot, name: "Starfall 2026-11-26 18-02-45".into(), app: "Starfall".into(), kind: state::FileKind::Screenshot, bytes: 3 << 20, modified }];
    }
    /// The Video page with two sources recorded beside the main one, one of
    /// which the graphics card gave no encoder, to `target/shots/video.png`.
    #[test]
    fn render_video_page() {
        let _one_at_a_time = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&out).unwrap();
        let mut state = State::new(PathBuf::from("D:\\Videos\\Kaleido"));
        state.sources = vec![
            kaleido_engine::Source { name: "Display 1 · 2560×1440".into(), width: 2560, height: 1440, refresh: 165, target: Target::Display(0) },
            kaleido_engine::Source { name: "Display 2 · 2560×1440".into(), width: 2560, height: 1440, refresh: 60, target: Target::Display(1) },
            kaleido_engine::Source { name: "#general | Friends - Discord".into(), width: 1600, height: 900, refresh: 165, target: Target::Window(9) },
        ];
        state.set_extra(0, Some(Target::Display(1)));
        state.set_extra(1, Some(Target::Window(9)));
        state.snap = Snapshot {
            source: "Display 1 · 2560×1440".into(),
            input: (2560, 1440),
            refresh: 165,
            output: (2560, 1440),
            fps: 165,
            encoder: "NVIDIA H.264 Encoder MFT".into(),
            replay: Some((Duration::from_secs(120), 900 << 20)),
            encoded_fps: 164.8,
            extras: vec![
                kaleido_engine::SourceState { name: "Display 2 · 2560×1440".into(), output: (2560, 1440), fps: 60, encoded_fps: 59.9, encoder: "NVIDIA H.264 Encoder MFT".into(), recording: false, replay: Some((Duration::from_secs(118), 400 << 20)), problem: None },
                kaleido_engine::SourceState { name: "#general | Friends - Discord".into(), output: (1600, 900), fps: 60, problem: Some("The graphics card gave it no encoder (The hardware is busy): it may run only so many at once. Asked again every 10 seconds".into()), ..Default::default() },
            ],
            ..Default::default()
        };
        state.tab = 0;
        state.page = Page::Studio;
        let size = vec2(1280.0, 1640.0);
        let mut step = 0;
        // Tall, so that the extra sources, under the main source's own settings, show without scrolling.
        let mut harness = egui_kittest::Harness::builder().with_size(size).with_pixels_per_point(1.5).wgpu().build_ui(|ui| {
            step += 1;
            if step == 1 {
                return first_pass(ui, size);
            }
            if state.preview.is_none() {
                state.preview = Some(ui.ctx().load_texture("preview", gradient(), TextureOptions::LINEAR));
            }
            draw(ui, &mut state);
        });
        harness.run_steps(4);
        harness.render().unwrap().save(out.join("video.png")).unwrap();
    }

    fn landscape(n: usize, width: usize, height: usize) -> ColorImage {
        let hues = [(92, 60, 110), (150, 110, 60), (60, 90, 150), (40, 120, 110), (130, 70, 90), (70, 120, 70), (120, 100, 150), (160, 90, 70)];
        let (r, g, b) = hues[n % hues.len()];
        let pixels = (0..height).flat_map(|y| {
            (0..width).map(move |x| {
                let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
                let hill = 0.62 - 0.18 * (1.0 - ((u - 0.35 - (0.1 * n as f32) % 0.3) * 3.0).abs()).max(0.0) - 0.05 * (u * 9.0 + n as f32).sin();
                let sun = ((u - 0.62).powi(2) + ((v - 0.38) * height as f32 / width as f32).powi(2)).sqrt() < 0.07;
                let shade = |c: i32, k: f32| (c as f32 * k).clamp(0.0, 255.0) as u8;
                if v > hill {
                    Color32::from_rgb(shade(r, 0.35), shade(g, 0.45), shade(b, 0.5))
                } else if sun {
                    Color32::from_rgb(240, 196, 120)
                } else {
                    let k = 0.55 + 0.6 * v;
                    Color32::from_rgb(shade(r, k), shade(g, k), shade(b, k))
                }
            })
        });
        ColorImage::new([width, height], pixels.collect())
    }

    /// The library, off screen, from made-up files of every kind, to
    /// `target/shots/library.png` (a clip picked, with its bookmarks and tags),
    /// `library-shot.png` (a screenshot and the words in it), `library-many.png`
    /// (three files picked with Ctrl), `library-menu.png` (a card's right-click
    /// menu) and `library-trim.png` (the part to keep moved in from both ends).
    #[test]
    fn render_library() {
        let _one_at_a_time = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        use state::{Detail, FileKind, Item};
        use std::time::SystemTime;
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&out).unwrap();
        let mut state = State::new(PathBuf::from("D:\\Videos\\Kaleido"));
        state.sources = vec![kaleido_engine::Source { name: "Display 1 · 1920×1080".into(), width: 1920, height: 1080, refresh: 144, target: Target::Display(0) }];
        state.snap = Snapshot { input: (1920, 1080), refresh: 144, output: (1920, 1080), fps: 60, encoded_fps: 59.9, encode_ms: 5.5, replay: Some((Duration::from_secs(120), 310 << 20)), ..Default::default() };
        state.page = Page::Library;
        state.free = Some(212 << 30);
        state.load = (Some(7.0), Some(31.0));
        state.profiles = vec!["Starfall".into()];
        state.active_profile = Some("Starfall".into());
        let made = [
            ("Starfall Clip 2026-11-14 20-15-02", "Starfall", FileKind::Clip, 20, 3, "mp4"),
            ("Starfall Clip 2026-11-14 20-15-02 · Display 2", "Starfall", FileKind::Clip, 20, 3, "mp4"),
            ("Ace on Mirage Clip 2026-11-14 19-52-10", "Counter-Strike 2", FileKind::Clip, 45, 26, "mp4"),
            ("Starfall 2026-11-14 19-40-11", "Starfall", FileKind::Recording, 1840, 60, "mp4"),
            ("Screenshot 2026-11-14 18-02-45", "Starfall", FileKind::Screenshot, 0, 120, "png"),
            ("Clutch 1v3 Clip 2026-11-13 23-10-00", "Counter-Strike 2", FileKind::Clip, 30, 1500, "mp4"),
            ("Build tour 2026-11-13 21-00-00", "Blender", FileKind::Recording, 612, 1600, "mkv"),
            ("Screenshot 2026-11-13 20-30-00", "", FileKind::Screenshot, 0, 1630, "png"),
            ("Boss phase two Clip 2026-11-12 22-00-00", "Starfall", FileKind::Clip, 90, 3000, "mp4"),
            ("Desktop 2026-11-12 08-00-00", "", FileKind::Recording, 95, 3500, "mp4"),
            ("Inventory 2026-11-11 12-00-00", "Starfall", FileKind::Screenshot, 0, 5000, "jpg"),
        ];
        for (name, app, kind, seconds, minutes_old, ending) in made {
            let path = state.folder.join(app).join(format!("{name}.{ending}"));
            let modified = SystemTime::now() - Duration::from_secs(minutes_old * 60);
            let video = kind != FileKind::Screenshot;
            let tracks: Vec<String> = if video { vec!["Mix".into(), "Mic".into(), "Starfall".into(), "Discord".into(), "Spotify".into()] } else { Vec::new() };
            let info = kaleido_engine::Info { length: Duration::from_secs(seconds), size: (1920, 1080), fps: if video { 60.0 } else { 0.0 }, codec: if video { "HEVC" } else { "PNG" }.into(), audio_tracks: tracks.len() as u32, audio_track_names: tracks };
            let marks = if name.starts_with("Starfall Clip") { vec![8.0, 14.0] } else if video && seconds > 60 { vec![31.0] } else { Vec::new() };
            state.details.insert(path.clone(), Detail { stamp: (modified, 0), info: Some(info), marks, thumb: None, thumb_asked: false, seen: 0.0 });
            state.items.push(Item { path, name: name.into(), app: app.into(), kind, bytes: (seconds + 1) * (3 << 20), modified });
        }
        for (n, tags) in [(0, "starfall, boss"), (2, "aces"), (3, "starfall"), (5, "aces"), (6, "builds"), (8, "starfall, vod")] {
            state.tags.insert(state.items[n].path.clone(), tags.into());
        }
        for n in [0, 2, 8] {
            state.favorites.insert(state.items[n].path.clone());
        }
        let state = std::cell::RefCell::new(state);
        let shoot = |name: &str, pick: &[usize], words: Option<&str>, menu: bool, part: Option<(f32, f32)>| {
            {
                let mut s = state.borrow_mut();
                s.end_trim();
                s.details.values_mut().for_each(|detail| detail.thumb = None);
                s.selected = Some(s.items[pick[0]].path.clone());
                s.also = pick[1..].iter().map(|&n| s.items[n].path.clone()).collect();
                s.still = None;
                if let Some((from, to)) = part {
                    let path = s.items[pick[0]].path.clone();
                    s.start_trim(&path);
                    let trim = s.trim.as_mut().unwrap();
                    (trim.from, trim.to, trim.at, trim.asked) = (from, to, from + 200.0, from + 200.0);
                }
            }
            let size = layout::DESIGN;
            let mut step = 0;
            let mut harness = egui_kittest::Harness::builder().with_size(size).with_pixels_per_point(1.5).wgpu().build_ui(|ui| {
                let s = &mut *state.borrow_mut();
                step += 1;
                if step == 1 {
                    return first_pass(ui, size);
                }
                for (n, item) in s.items.iter().enumerate() {
                    let detail = s.details.get_mut(&item.path).unwrap();
                    if detail.thumb.is_none() {
                        detail.thumb = Some(ui.ctx().load_texture("thumbnail", landscape(n, 192, 108), TextureOptions::LINEAR));
                    }
                }
                if s.still.is_none() {
                    let n = pick[0];
                    let image = landscape(n, 640, 360);
                    let mut still = library::Still::asked(&s.items[n].path);
                    (still.read, still.words) = (true, words.map(str::to_owned));
                    still.picture = Some(ui.ctx().load_texture("still", image, TextureOptions::LINEAR));
                    s.still = Some(still);
                }
                draw(ui, s);
                s.actions.clear();
            });
            harness.run_steps(4);
            if menu {
                let at = pos2(420.0, 690.0);
                harness.hover_at(at);
                harness.run_steps(1);
                harness.event(eframe::egui::Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE });
                harness.run_steps(1);
                harness.event(eframe::egui::Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE });
                harness.run_steps(4);
            }
            harness.render().unwrap().save(out.join(name)).unwrap();
        };
        shoot("library.png", &[0], None, false, None);
        shoot("library-shot.png", &[4], Some("QUEST LOG  The Ember Gate: speak to the warden before nightfall. Reward: 450 gold, Starforged Blade. Party: Mira (level 34), Oskar (level 33), Vell (level 31)"), false, None);
        shoot("library-many.png", &[2, 5, 8], None, false, None);
        shoot("library-menu.png", &[0], None, true, None);
        shoot("library-trim.png", &[3], None, false, Some((310.0, 1290.0)));
    }

    /// The overlay over a 1920 × 1080 display, off screen. What egui draws is
    /// painted on the CPU, as the overlay's window paints it, and on the GPU: the
    /// two must look the same. The CPU's, with the dim under it, goes to
    /// `target/shots/overlay.png`; with the replay tile's menu open to
    /// `overlay-menu.png`; with nothing running to `overlay-idle.png`.
    #[test]
    fn render_overlay() {
        let _one_at_a_time = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&out).unwrap();
        let view = overlay::sample();
        let size = vec2(1920.0, 1080.0);
        let picture = |painted: &overlay::Painted| image::RgbaImage::from_fn(painted.width as u32, painted.height as u32, |x, y| image::Rgba(painted.pixels[y as usize * painted.width + x as usize].to_srgba_unmultiplied()));
        let mut step = 0;
        let mut harness = egui_kittest::Harness::builder().with_size(size).with_pixels_per_point(1.0).wgpu().build_ui(|ui| {
            step += 1;
            if step == 1 {
                return kit::install(ui.ctx());
            }
            overlay::draw(ui, &view);
        });
        harness.run_steps(4);
        let gpu = harness.render().unwrap();
        drop(harness);
        let cpu = picture(&overlay::Painter::new().paint_panel(&view, size, Vec::new(), 1.0));
        picture(&overlay::Painter::new().paint(&view, size, Vec::new(), 1.0)).save(out.join("overlay.png")).unwrap();
        let replay = overlay::layout(Rect::from_min_size(Pos2::ZERO, size)).tiles[0].center();
        let mut menu = overlay::Painter::new();
        menu.paint(&view, size, vec![eframe::egui::Event::PointerMoved(replay)], 1.0);
        menu.paint(&view, size, vec![eframe::egui::Event::PointerButton { pos: replay, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }], 1.0);
        menu.paint(&view, size, vec![eframe::egui::Event::PointerButton { pos: replay, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }], 1.0);
        picture(&menu.paint(&view, size, vec![eframe::egui::Event::PointerGone], 1.0)).save(out.join("overlay-menu.png")).unwrap();
        let idle = overlay::View { recording: None, kept: None, replay: false, mic: false, stage: false, current: None, problem: Some("A protected screen is showing".into()), ..view.clone() };
        picture(&overlay::Painter::new().paint(&idle, size, Vec::new(), 1.0)).save(out.join("overlay-idle.png")).unwrap();
        assert_eq!(gpu.dimensions(), cpu.dimensions());
        // Where both painted something solid, colour by colour: the two may part only where edges are smoothed.
        let (mut total, mut far, mut count) = (0u64, 0u64, 0u64);
        for (a, b) in gpu.pixels().zip(cpu.pixels()) {
            if a[3] < 250 || b[3] < 250 {
                continue;
            }
            let off = (0..3).map(|i| a[i].abs_diff(b[i]) as u64).max().unwrap();
            total += off;
            far += (off > 48) as u64;
            count += 1;
        }
        println!("CPU against GPU: {:.2} apart on average, {far} of {count} pixels far apart", total as f64 / count as f64);
        assert!(count > 10_000 && total as f64 / (count as f64) < 2.0 && far * 200 < count, "the CPU painting does not match the GPU's");
    }

    /// The output window's switcher, painted on the CPU as its window paints
    /// it, to `target/shots/switcher.png`; with + on Discord, to
    /// `switcher-pair.png`; scrolled, on a narrow display, to
    /// `switcher-narrow.png`; and the message after a pick, to
    /// `switcher-toast.png`. Explorer's own icon stands in for one program's, so
    /// reading a real program's icon is tried too.
    #[test]
    fn render_switcher() {
        use switcher::*;
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&out).unwrap();
        let save = |painted: &overlay::Painted<Click>, name: &str| {
            image::RgbaImage::from_fn(painted.width as u32, painted.height as u32, |x, y| image::Rgba(painted.pixels[y as usize * painted.width + x as usize].to_srgba_unmultiplied())).save(out.join(name)).unwrap();
        };
        let mut painter = overlay::Painter::new();
        // Made-up icons: a plain colour each; Spotify's is left out, so it shows its letter.
        let mut icons = std::collections::HashMap::new();
        let real = win::program_icon(std::path::Path::new("C:\\Windows\\explorer.exe"), 64).expect("Explorer has an icon");
        assert!(real.0 >= 32 && real.2.chunks_exact(4).any(|pixel| pixel[3] == 255) && real.2.chunks_exact(4).any(|pixel| pixel[3] == 0), "an icon with a see-through edge");
        for (program, colour) in [("fortniteclient-win64-shipping", Color32::from_rgb(70, 110, 220)), ("discord", Color32::from_rgb(88, 101, 242)), ("chrome", Color32::from_rgb(230, 190, 40))] {
            let picture = if program == "chrome" { ColorImage::from_rgba_premultiplied([real.0, real.1], &real.2) } else { ColorImage::new([48, 48], vec![colour; 48 * 48]) };
            icons.insert(PathBuf::from(format!("C:\\Apps\\{program}.exe")), painter.ctx().load_texture(program, picture, TextureOptions::LINEAR));
        }
        let lookup = |path: &std::path::Path| icons.get(path).map(TextureHandle::id);
        let pairs = vec!["discord + fortniteclient-win64-shipping".to_owned(), "spotify + discord".to_owned()];
        let on_show = Choice::Show(kaleido_engine::StagePick::One(kaleido_engine::StageSource::Window(12)));
        let mut model = Model::new(entries(&sample_desk(), &pairs), Some(&on_show), true);
        model.step(2);
        let hint = "Let go of Win to show it · O and P move · A click shows one at once; + then another, two · Esc closes";
        let count = model.entries.len();
        let wide = 2560.0 * 0.94;
        let visible = fits(wide, count);
        let shot = painter.paint_with(size(wide, visible), Vec::new(), 1.5, &mut |ui| draw(ui, &model, visible, hint, &lookup));
        save(&shot, "switcher.png");
        assert_eq!(shot.pixels[0].a(), 0, "the corners are rounded off");
        // Discord marked with +, the pointer on Screen 1.
        model.marked = Some(3);
        let screen = cell(columns(wide), 6).center();
        painter.paint_with(size(wide, visible), vec![eframe::egui::Event::PointerMoved(screen)], 1.5, &mut |ui| draw(ui, &model, visible, hint, &lookup));
        let pair = painter.paint_with(size(wide, visible), Vec::new(), 1.5, &mut |ui| draw(ui, &model, visible, hint, &lookup));
        save(&pair, "switcher-pair.png");
        sign_centred(&pair, plus_at(cell(columns(wide), 6)), 1.5, "the + of the card pointed at");
        // Two windows chosen to follow.
        model.marked = None;
        model.chosen = vec![2, 4];
        model.muted = vec!["discord".into(), "chrome".into()];
        let follow = painter.paint_with(size(wide, visible), Vec::new(), 1.5, &mut |ui| draw(ui, &model, visible, hint, &lookup));
        save(&follow, "switcher-follow.png");
        sign_centred(&follow, plus_at(cell(columns(wide), 2)), 1.5, "the − of a card chosen to follow");
        model.chosen.clear();
        // A display too small for every card: pages.
        model.marked = None;
        let narrow_wide = 1280.0 * 0.94 / 1.5;
        let narrow = fits(narrow_wide, count);
        assert!(narrow < count);
        model.selected = count - 1;
        model.follow(narrow);
        let scrolled = painter.paint_with(size(narrow_wide, narrow), vec![eframe::egui::Event::PointerGone], 1.5, &mut |ui| draw(ui, &model, narrow, hint, &lookup));
        save(&scrolled, "switcher-narrow.png");
        let toast = painter.paint_with(TOAST, Vec::new(), 1.5, &mut |ui| {
            draw_toast(ui, "Kaleido Output: Discord + Fortnite");
            None::<Click>
        });
        save(&toast, "switcher-toast.png");
    }

    /// The ink of a + or − on `button` sits in its middle, to half a pixel either way.
    fn sign_centred<P>(painted: &overlay::Painted<P>, button: Rect, pixels_per_point: f32, what: &str) {
        let shown = (button * pixels_per_point).round();
        let luma = |x: usize, y: usize| painted.pixels[y * painted.width + x].to_array()[..3].iter().map(|c| *c as i32).sum::<i32>();
        let ground = luma(shown.left() as usize + 3, shown.top() as usize + 3);
        let inside = shown.shrink(2.0);
        let mut ink = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for y in inside.top() as usize..inside.bottom() as usize {
            for x in inside.left() as usize..inside.right() as usize {
                if (luma(x, y) - ground).abs() > 300 {
                    ink = [ink[0].min(x as f32), ink[1].min(y as f32), ink[2].max(x as f32 + 1.0), ink[3].max(y as f32 + 1.0)];
                }
            }
        }
        assert!(ink[0] < ink[2], "{what}: no ink in {shown:?}");
        for axis in 0..2 {
            let off = (ink[axis] + ink[axis + 2] - shown.min[axis] - shown.max[axis]) / 2.0;
            assert!(off.abs() <= 0.5, "{what}: {off} pixels off the middle along {axis}: ink {ink:?} in {shown:?}");
        }
    }

    /// The Hotkeys page with the switcher's keys, to `target/shots/hotkeys.png`.
    #[test]
    fn render_hotkeys_page() {
        let _one_at_a_time = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
        std::fs::create_dir_all(&out).unwrap();
        let mut state = State::new(PathBuf::from("D:\\Videos\\Kaleido"));
        state.binding = Some("key.switch.right");
        let mut step = 0;
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(520.0, 1500.0)).with_pixels_per_point(1.5).wgpu().build_ui(|ui| {
            step += 1;
            if step == 1 {
                return kit::install(ui.ctx());
            }
            ui.painter().rect_filled(ui.ctx().content_rect(), 0.0, kit::GROUND);
            settings::page(ui, settings::page_at("Output"), &mut state);
        });
        harness.run_steps(4);
        harness.render().unwrap().save(out.join("hotkeys.png")).unwrap();
    }

    /// The switcher's two keys are taken one at a time, on their own: not a
    /// key that cannot be one, nor the key that moves the other way.
    #[test]
    fn the_switchers_keys_are_set_one_key_at_a_time() {
        let state = std::rc::Rc::new(std::cell::RefCell::new(State::new(PathBuf::from("C:\\Clips"))));
        let (shown, mut ready) = (state.clone(), false);
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(420.0, 1400.0)).build_ui(move |ui| {
            if !std::mem::replace(&mut ready, true) {
                return kit::install(ui.ctx());
            }
            settings::page(ui, settings::page_at("Output"), &mut shown.borrow_mut());
        });
        harness.run_steps(2);
        assert_eq!(state.borrow().switch_keys(), Some(hook::Keys { hold: hook::DEFAULT_HOLD, left: 0x4F, right: 0x50 }), "Win + Alt, O and P by default");
        state.borrow_mut().binding = Some("key.switch.left");
        harness.key_press(Key::P);
        harness.run_steps(2);
        assert_eq!(state.borrow().keys["key.switch.left"], "O", "P already moves right");
        harness.key_press(Key::Enter);
        harness.run_steps(2);
        assert_eq!(state.borrow().keys["key.switch.left"], "O", "Enter is not a key it takes");
        harness.key_press(Key::K);
        harness.run_steps(2);
        assert_eq!(state.borrow().keys["key.switch.left"], "K");
        assert!(state.borrow().binding.is_none() && state.borrow().changed);
        state.borrow_mut().set("switch.hold", 3);
        assert_eq!(state.borrow().switch_keys(), Some(hook::Keys { hold: 3, left: 0x4B, right: 0x50 }));
        assert_eq!(state.borrow().switch_text(), ["Ctrl + Alt", "K", "P"].map(String::from));
    }

    /// The library with real files, read by the real reader thread: the ones the
    /// engine's hardware tests leave in target\hardware-test. To
    /// `target/shots/library-real.png`.
    /// cargo test -p kaleido the_library_reads -- --ignored
    #[test]
    #[ignore]
    fn the_library_reads_real_files() {
        let _one_at_a_time = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target");
        let mut state = State::new(root.join("hardware-test"));
        state.page = Page::Library;
        state.scan();
        assert!(state.items.len() >= 3, "expected a recording, a clip and a screenshot");
        let reader = library::reader(Some(root.join("hardware-test-thumbnails")), || {});
        let mut step = 0;
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(1280.0, 800.0)).with_pixels_per_point(1.5).wgpu().build_ui(|ui| {
            step += 1;
            if step == 1 {
                return kit::install(ui.ctx());
            }
            library::take(&reader, &mut state, ui.ctx());
            draw(ui, &mut state);
            for action in std::mem::take(&mut state.actions) {
                if let Action::Ask(ask) = action {
                    reader.0.send(ask).unwrap();
                }
            }
            if state.selected.is_none() {
                state.selected = state.items.iter().find(|item| item.kind == state::FileKind::Clip).map(|item| item.path.clone());
            }
        });
        // Long enough for the reader to get through a handful of files.
        for _ in 0..40 {
            harness.run_steps(2);
            std::thread::sleep(Duration::from_millis(100));
        }
        harness.render().unwrap().save(root.join("shots\\library-real.png")).unwrap();
        drop(harness);
        for item in &state.items {
            let detail = &state.details[&item.path];
            assert!(detail.info.is_some() && detail.thumb.is_some(), "{} was not read", item.name);
        }
    }

    /// The trim view on a real recording (the one the engine's hardware test
    /// leaves in target\hardware-test-trim): its picture arrives, its bookmarks
    /// show, and the Save button writes a copy that the library then selects.
    /// To `target/shots/trim.png`.
    /// cargo test -p kaleido the_trim_view -- --ignored
    #[test]
    #[ignore]
    fn the_trim_view_shows_a_picture_and_saves_a_copy() {
        let _one_at_a_time = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target");
        let mut state = State::new(root.join("hardware-test-trim"));
        state.thumbs = Some(root.join("hardware-test-trim-data"));
        state.page = Page::Library;
        state.scan();
        let before: Vec<PathBuf> = state.items.iter().map(|item| item.path.clone()).collect();
        let whole = state.items.iter().find(|item| item.kind == state::FileKind::Recording && !item.name.contains("trim")).expect("run the engine's hardware tests first").path.clone();
        let reader = library::reader(state.thumbs.clone(), || {});
        let (mut step, mut opened) = (0, false);
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(1280.0, 800.0)).with_pixels_per_point(1.5).wgpu().build_ui(|ui| {
            step += 1;
            if step == 1 {
                return kit::install(ui.ctx());
            }
            library::take(&reader, &mut state, ui.ctx());
            // Once the recording has been read: pick it, open it, and pick a part.
            if !opened && state.details.get(&whole).is_some_and(|detail| detail.info.is_some()) {
                opened = true;
                state.selected = Some(whole.clone());
                state.start_trim(&whole);
                let trim = state.trim.as_mut().expect("the trim view did not open");
                assert_eq!(trim.marks.len(), 2, "the recording's two bookmarks");
                (trim.from, trim.to, trim.at) = (2.5, 5.0, 2.5);
            }
            draw(ui, &mut state);
            for action in std::mem::take(&mut state.actions) {
                if let Action::Ask(ask) = action {
                    reader.0.send(ask).unwrap();
                }
            }
        });
        let run = |harness: &mut egui_kittest::Harness<'_>, tenths: u32| {
            for _ in 0..tenths {
                harness.run_steps(2);
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        run(&mut harness, 30);
        harness.render().unwrap().save(root.join("shots\\trim.png")).unwrap();
        for at in [pos2(826.0, 467.0), pos2(850.0, 536.0)] {
            harness.hover_at(at);
            harness.drag_at(at);
            harness.drop_at(at);
            run(&mut harness, 2);
        }
        run(&mut harness, 30);
        drop(harness);

        let made: Vec<&state::Item> = state.items.iter().filter(|item| !before.contains(&item.path)).collect();
        assert_eq!(made.len(), 1, "one new file was expected");
        assert!(state.trim.is_none(), "the trim view should close when the copy is saved");
        assert_eq!(state.selected.as_ref(), Some(&made[0].path));
        let copy = kaleido_engine::probe(&made[0].path).expect("the copy cannot be read");
        println!("{}: {copy:?}", made[0].name);
        // From the keyframe at or before 2.5 s (they are 2 s apart) to 5 s.
        assert!((2.4..4.8).contains(&copy.length.as_secs_f32()), "{copy:?}");
        std::fs::remove_file(&made[0].path).unwrap();
    }
}
