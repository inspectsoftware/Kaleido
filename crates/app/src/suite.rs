//! Kaleido Suite: non-destructive photo, video & audio editor with multi-project tabs,
//! Media bin, live Preview, Inspector (Color, Effects, Text, Audio), multi-track Timeline,
//! Library picker, and Export dialog.
use crate::{
    kit::*,
    state::{Action, Ask, FileKind, Item, State},
    suite_state::{
        BitratePreset, FORMATS, FRAME_RATES, InspectorTab, MediaKind, RESOLUTIONS, Selection, SuiteState,
    },
    win,
};
use eframe::egui::*;
use kaleido_engine::{
    Codec, RateControl,
    suite_export::{
        ExportConfig, TimelineSpec, export_still_frame, export_timeline, mix_timeline_audio_cached, render_frame_ex,
    },
    suite_fx::{ColorGrade, Effects, TextAlign, load_photo},
    suite_play::{AudioClock, AudioClockState, AudioPlayer},
};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{Receiver, Sender, channel},
    },
};

type Picture = (usize, usize, Vec<u8>);

pub enum SuiteAsk {
    LoadAsset(PathBuf),
    RenderPreview { t: f32, exact: bool, timeline: TimelineSpec },
    Export { timeline: TimelineSpec, config: ExportConfig, at_secs: f32, cancel: Arc<AtomicBool> },
    ExportFrame { timeline: TimelineSpec, at_secs: f32, width: u32, height: u32, output: PathBuf, jpeg: bool },
}

pub enum AudioAsk {
    Predecode(PathBuf),
    Play { token: u64, timeline: TimelineSpec, start_secs: f32 },
    Pause,
}

pub enum SuiteFound {
    AssetLoaded { path: PathBuf, duration: Option<f32>, size: (u32, u32), fps: f32, has_audio: bool, thumb: Option<Picture> },
    Preview { picture: Picture, undecodable: bool },
    ExportProgress(f32),
    ExportDone(Result<PathBuf, String>),
}

pub struct SuiteWorker {
    pub tx: Sender<SuiteAsk>,
    pub audio_tx: Sender<AudioAsk>,
    pub audio_clock: Arc<AudioClock>,
    pub rx: Receiver<SuiteFound>,
    pub export_cancel: Option<Arc<AtomicBool>>,
}

/// Spawns the background workers: one for media loading, live preview frames, and
/// offline exports, and a dedicated audio thread for pre-decoding, timeline mixing,
/// and clock-synced persistent WASAPI playback so video decoding never delays audio.
pub fn worker(wake: impl Fn() + Send + Sync + 'static) -> SuiteWorker {
    let (tx, rx_in) = channel::<SuiteAsk>();
    let (audio_tx, audio_rx) = channel::<AudioAsk>();
    let (tx_out, rx) = channel::<SuiteFound>();
    let audio_clock = Arc::new(AudioClock::new());
    let wake = Arc::new(wake);

    // Dedicated audio thread: pre-decodes video/audio clips, caches timeline mix,
    // and drives the persistent WASAPI stream without ever blocking on video frames.
    {
        let clock = audio_clock.clone();
        let wake_audio = wake.clone();
        let _ = std::thread::Builder::new()
            .name("kaleido-suite-audio".into())
            .spawn(move || {
                let mut audio_cache: HashMap<PathBuf, Vec<[f32; 2]>> = HashMap::new();
                let mut last_mix: Option<(u64, Arc<[[f32; 2]]>)> = None;
                let mut audio_player: Option<AudioPlayer> = None;
                let mut predecodes: VecDeque<PathBuf> = VecDeque::new();
                let mut pending_ctrl: Option<AudioAsk> = None;

                let enqueue = |msg: AudioAsk, predecodes: &mut VecDeque<PathBuf>, pending_ctrl: &mut Option<AudioAsk>| match msg {
                    AudioAsk::Predecode(path) => {
                        if !predecodes.contains(&path) {
                            predecodes.push_back(path);
                        }
                    }
                    ctrl => *pending_ctrl = Some(ctrl),
                };

                loop {
                    if pending_ctrl.is_none() && predecodes.is_empty() {
                        match audio_rx.recv() {
                            Ok(msg) => enqueue(msg, &mut predecodes, &mut pending_ctrl),
                            Err(_) => break,
                        }
                    }
                    for msg in audio_rx.try_iter() {
                        enqueue(msg, &mut predecodes, &mut pending_ctrl);
                    }

                    // Always prioritize Play/Pause over background Predecode.
                    if let Some(ctrl) = pending_ctrl.take() {
                        match ctrl {
                            AudioAsk::Play { token, timeline, start_secs } => {
                                let fp = timeline.audio_fingerprint();
                                let samples = if let Some((cached_fp, cached)) = &last_mix {
                                    if *cached_fp == fp {
                                        cached.clone()
                                    } else {
                                        let mixed: Arc<[[f32; 2]]> = mix_timeline_audio_cached(&timeline, &mut audio_cache).into();
                                        last_mix = Some((fp, mixed.clone()));
                                        mixed
                                    }
                                } else {
                                    let mixed: Arc<[[f32; 2]]> = mix_timeline_audio_cached(&timeline, &mut audio_cache).into();
                                    last_mix = Some((fp, mixed.clone()));
                                    mixed
                                };
                                let start_frame = ((start_secs.max(0.0) as f64) * 48_000.0).round() as usize;
                                let has_audible = !samples.is_empty()
                                    && start_frame < samples.len()
                                    && samples[start_frame..].iter().any(|s| s[0].abs() > 1e-6 || s[1].abs() > 1e-6);
                                if has_audible {
                                    if !audio_player.as_ref().is_some_and(|p| p.is_alive()) {
                                        audio_player = Some(AudioPlayer::new(clock.clone()));
                                    }
                                    if let Some(player) = audio_player.as_ref().filter(|p| p.is_alive()) {
                                        player.play(token, samples, start_frame);
                                    } else {
                                        clock.set_no_audio(token);
                                    }
                                } else {
                                    if let Some(player) = &audio_player {
                                        player.silence();
                                    }
                                    clock.set_no_audio(token);
                                }
                                wake_audio();
                            }
                            AudioAsk::Pause => {
                                if let Some(player) = &audio_player {
                                    player.pause();
                                } else {
                                    clock.clear();
                                }
                            }
                            AudioAsk::Predecode(_) => {}
                        }
                        continue;
                    }

                    if let Some(path) = predecodes.pop_front() {
                        // Pre-warm the persistent WASAPI stream once Suite has audio media.
                        if !audio_player.as_ref().is_some_and(|p| p.is_alive()) {
                            audio_player = Some(AudioPlayer::new(clock.clone()));
                        }
                        if !audio_cache.contains_key(&path) {
                            let samples = kaleido_engine::decode_full(&path, 0).unwrap_or_default();
                            audio_cache.insert(path, samples);
                        }
                    }
                }
            });
    }

    // Video preview, asset metadata, and export worker thread.
    let audio_tx_bg = audio_tx.clone();
    std::thread::Builder::new()
        .name("kaleido-suite".into())
        .spawn(move || {
            let mut viewers = HashMap::new();
            let mut photos = HashMap::new();
            let mut waiting = VecDeque::new();
            loop {
                if waiting.is_empty() {
                    match rx_in.recv() {
                        Ok(ask) => waiting.push_back(ask),
                        Err(_) => break,
                    }
                }
                waiting.extend(rx_in.try_iter());
                let Some(ask) = waiting.pop_front() else { continue };
                // Drop superseded preview frame requests while scrubbing/sliding.
                if matches!(ask, SuiteAsk::RenderPreview { .. })
                    && waiting.iter().any(|later| matches!(later, SuiteAsk::RenderPreview { .. }))
                {
                    continue;
                }
                match ask {
                    SuiteAsk::LoadAsset(path) => {
                        let kind = MediaKind::from_path(&path);
                        let (duration, size, fps, has_audio, thumb) = match kind {
                            MediaKind::Photo => {
                                let loaded = load_photo(&path, Some((320, 180))).ok();
                                let full_size = load_photo(&path, None).map(|(w, h, _)| (w as u32, h as u32)).unwrap_or((1920, 1080));
                                (Some(5.0), full_size, 0.0, false, loaded)
                            }
                            MediaKind::Audio => {
                                let samples = kaleido_engine::decode_full(&path, 0).unwrap_or_default();
                                let dur = if samples.is_empty() {
                                    None
                                } else {
                                    Some((samples.len() as f32 / 48_000.0).max(0.25))
                                };
                                let _ = audio_tx_bg.send(AudioAsk::Predecode(path.clone()));
                                (dur, (0, 0), 0.0, true, None)
                            }
                            MediaKind::Video => {
                                let info = kaleido_engine::probe(&path);
                                let thumb = win::thumbnail(&path, 320, 180);
                                let has_audio = info.as_ref().map_or(true, |i| i.audio_tracks > 0);
                                if has_audio {
                                    let _ = audio_tx_bg.send(AudioAsk::Predecode(path.clone()));
                                }
                                if let Some(info) = info {
                                    (
                                        Some(info.length.as_secs_f32().max(0.5)),
                                        info.size,
                                        info.fps as f32,
                                        info.audio_tracks > 0,
                                        thumb,
                                    )
                                } else {
                                    (Some(10.0), (1920, 1080), 30.0, true, thumb)
                                }
                            }
                        };
                        let _ = tx_out.send(SuiteFound::AssetLoaded { path, duration, size, fps, has_audio, thumb });
                        wake();
                    }
                    SuiteAsk::RenderPreview { t, exact, timeline } => {
                        // Use exact 16:9 even dimensions (800×450) so Viewer::open_within matches
                        // 1:1 with zero CPU bilinear rescaling on 16:9 recordings.
                        let (pw, ph) = (800, 450);
                        let (rgba, undecodable) = render_frame_ex(&timeline, t, pw, ph, exact, &mut viewers, &mut photos);
                        let _ = tx_out.send(SuiteFound::Preview { picture: (pw, ph, rgba), undecodable });
                        wake();
                    }
                    SuiteAsk::Export { timeline, config, at_secs, cancel } => {
                        let tx_exp = tx_out.clone();
                        let wake_exp = wake.clone();
                        let _ = std::thread::Builder::new().name("kaleido-export".into()).spawn(move || {
                            let res = export_timeline(
                                &timeline,
                                &config,
                                at_secs,
                                |p| {
                                    let _ = tx_exp.send(SuiteFound::ExportProgress(p));
                                    wake_exp();
                                },
                                cancel,
                            );
                            let _ = tx_exp.send(SuiteFound::ExportDone(res));
                            wake_exp();
                        });
                    }
                    SuiteAsk::ExportFrame { timeline, at_secs, width, height, output, jpeg } => {
                        let tx_exp = tx_out.clone();
                        let wake_exp = wake.clone();
                        let _ = std::thread::Builder::new().name("kaleido-frame-export".into()).spawn(move || {
                            let res = export_still_frame(&timeline, at_secs, width, height, &output, jpeg);
                            let _ = tx_exp.send(SuiteFound::ExportDone(res));
                            wake_exp();
                        });
                    }
                }
            }
        })
        .ok();
    SuiteWorker { tx, audio_tx, audio_clock, rx, export_cancel: None }
}

/// Applies results from `SuiteWorker` into `State` and schedules preview frames when dirty.
pub fn take(worker: &mut SuiteWorker, s: &mut State, ctx: &Context) {
    let make_tex = |name: &str, (w, h, rgba): Picture| {
        ctx.load_texture(name, ColorImage::from_rgba_unmultiplied([w, h], &rgba), TextureOptions::LINEAR)
    };
    for found in worker.rx.try_iter() {
        match found {
            SuiteFound::AssetLoaded { path, duration, size, fps, has_audio, thumb } => {
                let tex = thumb.map(|pic| make_tex("suite-thumb", pic));
                for proj in &mut s.suite.projects {
                    if let Some(asset) = proj.media.iter_mut().find(|m| m.path == path) {
                        if let Some(d) = duration {
                            asset.duration = d;
                        }
                        if size.0 > 0 && size.1 > 0 {
                            asset.size = size;
                        }
                        asset.fps = fps;
                        asset.has_audio = has_audio;
                        if let Some(t) = &tex {
                            asset.thumb = Some(t.clone());
                        }
                    }
                    if let Some(d) = duration {
                        for ac in &mut proj.audio_clips {
                            if ac.path == path && (ac.max_source_duration - d).abs() > 0.1 && ac.source_start == 0.0 {
                                ac.max_source_duration = d;
                                ac.duration = d;
                            }
                        }
                    }
                }
            }
            SuiteFound::Preview { picture, undecodable } => {
                s.suite.preview_undecodable = undecodable;
                let image = ColorImage::from_rgba_unmultiplied([picture.0, picture.1], &picture.2);
                match &mut s.suite.preview {
                    Some(tex) => tex.set(image, TextureOptions::LINEAR),
                    None => s.suite.preview = Some(ctx.load_texture("suite-preview", image, TextureOptions::LINEAR)),
                }
            }
            SuiteFound::ExportProgress(p) => {
                s.suite.export_progress = Some(p);
            }
            SuiteFound::ExportDone(res) => {
                s.suite.export_progress = None;
                worker.export_cancel = None;
                match res {
                    Ok(path) => {
                        s.suite.export_open = false;
                        s.suite.export_error = None;
                        s.say(format!("Exported {}", path.file_name().unwrap_or_default().to_string_lossy()), false);
                        win::reveal(&path);
                    }
                    Err(why) => {
                        s.suite.export_error = Some(why.clone());
                        s.say(why, true);
                    }
                }
            }
        }
    }

    // Advance playhead during playback when Suite is active, locked to the WASAPI audio clock.
    if s.side == 3 && s.suite.playing {
        let dt = if s.suite.last_tick > 0.0 { (s.t - s.suite.last_tick).clamp(0.0, 0.1) as f32 } else { 0.0 };
        s.suite.last_tick = s.t;
        let total = s.suite.duration();
        if total <= 0.0 {
            s.suite.playing = false;
            s.suite.playing_audio_fp = None;
            let _ = worker.audio_tx.send(AudioAsk::Pause);
        } else {
            // If audio properties (volume, mute, fades, clip trims/deletes) changed while playing,
            // immediately re-mix and switch the live WASAPI stream at the current playhead.
            let fp = s.suite.project().audio_fingerprint();
            if s.suite.playing_audio_fp != Some(fp) {
                s.suite.playing_audio_fp = Some(fp);
                s.suite.play_gen = s.suite.play_gen.wrapping_add(1).max(1);
                let _ = worker.audio_tx.send(AudioAsk::Play {
                    token: s.suite.play_gen,
                    timeline: s.suite.to_timeline_spec(),
                    start_secs: s.suite.project().playhead,
                });
            }

            let mut stop_at_end = false;
            let mut moved = false;
            match worker.audio_clock.state(s.suite.play_gen) {
                AudioClockState::Pending => {
                    // Wait for audio decoding/WASAPI start before advancing the playhead
                    // so video and audio always launch in exact lockstep.
                }
                AudioClockState::Playing(secs) => {
                    let proj = s.suite.project_mut();
                    let next = secs.clamp(0.0, total);
                    if (next - proj.playhead).abs() > 1e-4 {
                        proj.playhead = next;
                        moved = true;
                    }
                    if proj.playhead >= total {
                        stop_at_end = true;
                    }
                }
                AudioClockState::Finished => {
                    let proj = s.suite.project_mut();
                    if proj.playhead < total - 0.05 {
                        proj.playhead += dt;
                        moved = true;
                        if proj.playhead >= total {
                            stop_at_end = true;
                        }
                    } else {
                        stop_at_end = true;
                    }
                }
                AudioClockState::NoAudio => {
                    let proj = s.suite.project_mut();
                    proj.playhead += dt;
                    moved = true;
                    if proj.playhead >= total {
                        stop_at_end = true;
                    }
                }
            }
            if stop_at_end {
                s.suite.project_mut().playhead = 0.0;
                s.suite.playing = false;
                s.suite.playing_audio_fp = None;
                let _ = worker.audio_tx.send(AudioAsk::Pause);
                s.suite.mark_dirty();
            } else if moved {
                s.suite.mark_dirty();
            }
        }
    } else {
        s.suite.playing_audio_fp = None;
        s.suite.last_tick = s.t;
    }

    // Request a new preview composite when dirty and Suite is active.
    if s.side == 3 && s.suite.preview_dirty {
        s.suite.preview_dirty = false;
        let _ = worker.tx.send(SuiteAsk::RenderPreview {
            t: s.suite.project().playhead,
            exact: s.suite.preview_exact,
            timeline: s.suite.to_timeline_spec(),
        });
    }
}

/// Main Suite workspace layout.
pub fn show(ui: &mut Ui, area: Rect, s: &mut State) {
    // Keyboard shortcuts (when not typing in a text field and no modal is open).
    if !s.suite.export_open && !s.suite.library_picker_open && !ui.ctx().egui_wants_keyboard_input() {
        if ui.input(|i| i.key_pressed(Key::Space)) {
            toggle_playback(s);
        }
        if ui.input(|i| i.key_pressed(Key::S)) {
            if s.suite.split_at_playhead() {
                s.say("Clip split at playhead", false);
            }
        }
        if ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace)) {
            s.suite.delete_selected();
        }
        if ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
            s.suite.project_mut().playhead = (s.suite.project().playhead - 1.0 / 30.0).max(0.0);
            s.suite.mark_dirty();
        }
        if ui.input(|i| i.key_pressed(Key::ArrowRight)) {
            let dur = s.suite.duration().max(0.0);
            s.suite.project_mut().playhead = (s.suite.project().playhead + 1.0 / 30.0).min(dur);
            s.suite.mark_dirty();
        }
        if ui.input(|i| i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)) {
            let z = (s.suite.project().zoom * 1.2).clamp(20.0, 240.0);
            s.suite.project_mut().zoom = z;
        }
        if ui.input(|i| i.key_pressed(Key::Minus)) {
            let z = (s.suite.project().zoom / 1.2).clamp(20.0, 240.0);
            s.suite.project_mut().zoom = z;
        }
    }

    // Top project tabs bar (work on multiple clip projects at the same time).
    let tab_bar_h = 28.0;
    let tab_bar = Rect::from_min_size(area.min, vec2(area.width(), tab_bar_h));
    project_tabs_bar(ui, tab_bar, s);

    let work = Rect::from_min_max(pos2(area.left(), tab_bar.bottom() + GAP), area.max);
    let timeline_h = (work.height() * 0.34).clamp(200.0, 265.0);
    let top_rect = Rect::from_min_max(work.min, pos2(work.right(), work.bottom() - timeline_h - GAP));
    let timeline_rect = Rect::from_min_max(pos2(work.left(), top_rect.bottom() + GAP), work.max);

    let media_w = (work.width() * 0.22).clamp(230.0, 290.0);
    let inspector_w = (work.width() * 0.25).clamp(280.0, 340.0);
    let media_rect = Rect::from_min_size(top_rect.min, vec2(media_w, top_rect.height()));
    let inspector_rect = Rect::from_min_max(pos2(top_rect.right() - inspector_w, top_rect.top()), top_rect.max);
    let preview_rect = Rect::from_min_max(pos2(media_rect.right() + GAP, top_rect.top()), pos2(inspector_rect.left() - GAP, top_rect.bottom()));

    media_bin(ui, media_rect, s);
    preview_panel(ui, preview_rect, s);
    inspector_panel(ui, inspector_rect, s);
    timeline_panel(ui, timeline_rect, s);

    // Floating drag ghost when dragging an asset from Media bin to Timeline.
    if let Some(asset_id) = s.suite.dragging_asset {
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
            let label = s.suite.project().media.iter().find(|m| m.id == asset_id).map(|m| m.name.as_str()).unwrap_or("Media");
            let w = (text_w(ui, label, sb(12.0)) + 24.0).min(220.0);
            let ghost = Rect::from_min_size(pos + vec2(12.0, 12.0), vec2(w, 28.0));
            let layer = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, ui.scope_id().with("suite-drag-ghost")));
            layer.rect(ghost, R, RAISED, Stroke::new(1.0, LIT), StrokeKind::Inside);
            layer.text(ghost.center(), Align2::CENTER_CENTER, elide(ui, label, sb(12.0), w - 16.0), sb(12.0), TEXT);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            s.suite.dragging_asset = None;
        }
    }

    if s.suite.library_picker_open {
        library_picker_modal(ui, area, s);
    }
    if s.suite.export_open {
        export_modal(ui, area, s);
    }
}

/// Top strip of Suite: switch between open clip projects, close tabs, or create a new project.
fn project_tabs_bar(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let inner = r.shrink2(vec2(6.0, 3.0));
    let mut x = inner.left();
    let count = s.suite.projects.len();
    let active = s.suite.active_project;
    let mut switch_to = None;
    let mut close_idx = None;
    let mut want_new = false;

    let new_w = button_w(ui, ico::PLUS, "New project", false);
    let max_tabs_right = inner.right() - new_w - 8.0;

    for i in 0..count {
        let proj = &s.suite.projects[i];
        let is_active = i == active;
        let close_w = if count > 1 { 18.0 } else { 0.0 };
        let label_w = text_w(ui, &proj.name, sb(12.0));
        let tab_w = (label_w + 22.0 + close_w).clamp(76.0, 160.0);
        if x + tab_w > max_tabs_right && i > 0 {
            break;
        }
        let tab_r = Rect::from_min_size(pos2(x, inner.top()), vec2(tab_w, inner.height()));
        let tab_resp = ui.interact(tab_r, ui.scope_id().with(("proj-tab", proj.id)), Sense::click());
        let bg = if is_active {
            RAISED
        } else if tab_resp.hovered() {
            LIFTED
        } else {
            INSET
        };
        let p = ui.painter();
        p.rect_filled(tab_r, R - 3.0, bg);
        if is_active {
            p.hline((tab_r.left() + 4.0)..=(tab_r.right() - 4.0), tab_r.bottom() - 1.0, Stroke::new(2.0, LIT));
        }
        let text_max = tab_w - 14.0 - close_w;
        p.text(
            pos2(tab_r.left() + 8.0, tab_r.center().y),
            Align2::LEFT_CENTER,
            elide(ui, &proj.name, sb(12.0), text_max),
            sb(12.0),
            if is_active { TEXT } else { DIM },
        );

        let mut close_clicked = false;
        if count > 1 {
            let cr = Rect::from_min_size(pos2(tab_r.right() - 20.0, tab_r.center().y - 8.0), vec2(16.0, 16.0));
            let c_resp = ui.interact(cr, ui.scope_id().with(("proj-close", proj.id)), Sense::click());
            p.text(cr.center(), Align2::CENTER_CENTER, ico::CLOSE, icon(9.0), if c_resp.hovered() { TEXT } else { FAINT });
            if c_resp.clicked() {
                close_idx = Some(i);
                close_clicked = true;
            }
        }
        if tab_resp.clicked() && !close_clicked && !is_active {
            switch_to = Some(i);
        }
        x = tab_r.right() + 4.0;
    }

    let new_r = Rect::from_min_size(pos2(x.min(max_tabs_right + 4.0), inner.top()), vec2(new_w, inner.height()));
    if button(ui, new_r, "suite-new-proj", ico::PLUS, "New project", false, Kind::Ghost)
        .on_hover_text("Open a new clip project tab")
        .clicked()
    {
        want_new = true;
    }

    if let Some(idx) = close_idx {
        if s.suite.playing {
            s.actions.push(Action::SuiteStopAudio);
        }
        s.suite.close_project(idx);
    } else if let Some(idx) = switch_to {
        if s.suite.playing {
            s.actions.push(Action::SuiteStopAudio);
        }
        s.suite.switch_project(idx);
    } else if want_new {
        if s.suite.playing {
            s.actions.push(Action::SuiteStopAudio);
        }
        s.suite.new_project();
    }
}

fn toggle_playback(s: &mut State) {
    if s.suite.duration() <= 0.0 {
        return;
    }
    s.suite.playing = !s.suite.playing;
    if s.suite.playing {
        if s.suite.project().playhead >= s.suite.duration() - 0.05 {
            s.suite.project_mut().playhead = 0.0;
        }
        s.suite.play_gen = s.suite.play_gen.wrapping_add(1).max(1);
        s.actions.push(Action::SuitePlayAudio);
    } else {
        s.actions.push(Action::SuiteStopAudio);
    }
}

fn clock(secs: f32) -> String {
    let tenths = (secs.max(0.0) * 10.0).round() as u32;
    format!("{}:{:02}.{}", tenths / 600, (tenths / 10) % 60, tenths % 10)
}

/// Top-left tile: Media bin with Import from PC, Add from Library, and draggable items.
fn media_bin(ui: &mut Ui, r: Rect, s: &mut State) {
    let note = format!("{} items", s.suite.project().media.len());
    let inner = tile(ui, r, "Media", &note, false);
    let bar = Rect::from_min_size(inner.min, vec2(inner.width(), 30.0));
    let half = ((bar.width() - GAP) / 2.0).floor();
    if button(ui, Rect::from_min_size(bar.min, vec2(half, 30.0)), "suite-import-pc", ico::PLUS, "PC", false, Kind::Plain)
        .on_hover_text("Browse videos, photos, or audio from your PC")
        .clicked()
    {
        s.actions.push(Action::ImportSuiteMedia);
    }
    if button(ui, Rect::from_min_size(pos2(bar.left() + half + GAP, bar.top()), vec2(bar.width() - half - GAP, 30.0)), "suite-import-lib", ico::FILM, "Library", false, Kind::Plain)
        .on_hover_text("Pick videos or screenshots from Kaleido Library")
        .clicked()
    {
        s.suite.library_picker_open = true;
    }

    let list_r = Rect::from_min_max(pos2(inner.left(), bar.bottom() + 8.0), inner.max);
    if s.suite.project().media.is_empty() {
        let p = ui.painter();
        let text = p.layout("Add videos, photos, or audio from PC or Library, then drag them to the timeline.".to_owned(), f(12.5), FAINT, list_r.width() - 16.0);
        p.galley(list_r.center() - text.size() / 2.0, text, FAINT);
        return;
    }

    let mut child = ui.new_child(UiBuilder::new().max_rect(list_r));
    child.spacing_mut().item_spacing.y = 4.0;
    let mut remove_id = None;
    let mut double_clicked_id = None;
    let mut drag_started_id = None;
    let faded = ScrollArea::vertical().id_salt("suite-media-scroll").auto_shrink(false).show(&mut child, |ui| {
        for asset in &s.suite.project().media {
            let (row_r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::click_and_drag());
            let over = ui.rect_contains_pointer(row_r);
            card(ui, row_r, if over { RAISED } else { INSET });
            let p = ui.painter();

            // Thumbnail box.
            let thumb_r = Rect::from_min_size(row_r.min + vec2(4.0, 4.0), vec2(74.0, 46.0));
            p.rect_filled(thumb_r, 3.0, if asset.kind == MediaKind::Audio { Color32::from_rgb(28, 48, 44) } else { Color32::BLACK });
            match &asset.thumb {
                Some(tex) => drop(picture(ui, thumb_r, tex, 3.0)),
                None => {
                    let glyph = match asset.kind {
                        MediaKind::Photo => ico::CAMERA,
                        MediaKind::Audio => ico::MUSIC,
                        MediaKind::Video => ico::VIDEO,
                    };
                    p.text(thumb_r.center(), Align2::CENTER_CENTER, glyph, icon(16.0), if asset.kind == MediaKind::Audio { TEXT } else { FAINT });
                }
            }

            // Remove button on hover.
            let close_r = Rect::from_min_size(pos2(row_r.right() - 24.0, row_r.top() + 4.0), vec2(20.0, 20.0));
            if over {
                let close_hit = ui.interact(close_r, ui.scope_id().with(("rm-asset", asset.id)), Sense::click());
                p.text(close_r.center(), Align2::CENTER_CENTER, ico::CLOSE, icon(10.0), if close_hit.hovered() { TEXT } else { DIM });
                if close_hit.clicked() {
                    remove_id = Some(asset.id);
                }
            }

            let text_x = thumb_r.right() + 8.0;
            let text_w_avail = (row_r.right() - text_x - 24.0).max(20.0);
            p.text(pos2(text_x, row_r.top() + 18.0), Align2::LEFT_CENTER, elide(ui, &asset.name, sb(12.5), text_w_avail), sb(12.5), TEXT);
            let meta = match asset.kind {
                MediaKind::Photo => format!("Photo · {}×{}", asset.size.0, asset.size.1),
                MediaKind::Video => format!("Video · {}", clock(asset.duration)),
                MediaKind::Audio => format!("Audio · {}", clock(asset.duration)),
            };
            p.text(pos2(text_x, row_r.top() + 37.0), Align2::LEFT_CENTER, elide(ui, &meta, f(11.5), text_w_avail), f(11.5), DIM);

            if resp.drag_started() {
                drag_started_id = Some(asset.id);
            }
            if resp.double_clicked() {
                double_clicked_id = Some(asset.id);
            }
        }
    });
    fade_scroll(child.painter(), &faded, PANEL);
    if let Some(id) = drag_started_id {
        s.suite.dragging_asset = Some(id);
    }
    if let Some(id) = remove_id {
        s.suite.project_mut().media.retain(|m| m.id != id);
    }
    if let Some(id) = double_clicked_id {
        s.suite.add_asset_to_timeline(id, None);
    }
}

/// Top-center tile: live composited preview canvas + transport bar + Export buttons.
fn preview_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let inner = r.shrink(8.0);
    let bar = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 34.0), inner.max);
    let view = Rect::from_min_max(inner.min, pos2(inner.right(), bar.top() - 6.0));
    let p = ui.painter();
    p.rect_filled(view, R - 2.0, Color32::BLACK);

    let proj_empty = s.suite.project().video_clips.is_empty() && s.suite.project().text_clips.is_empty();
    let audio_only = proj_empty && !s.suite.project().audio_clips.is_empty();

    if proj_empty && !audio_only {
        p.text(view.center(), Align2::CENTER_CENTER, "Drag media onto the timeline to begin editing", f(13.5), FAINT);
    } else if audio_only {
        p.text(view.center(), Align2::CENTER_CENTER, "Audio-only timeline", f(13.5), DIM);
    } else if s.suite.preview_undecodable {
        let why = "Windows has no decoder for this video's codec (e.g. HEVC/AV1 without Windows Video Extensions), so preview is unavailable. You can still trim, cut, and arrange clips.";
        let text = p.layout(why.to_owned(), f(13.0), DIM, (view.width() * 0.7).min(460.0));
        p.galley(view.center() - text.size() / 2.0, text, DIM);
    } else if let Some(tex) = &s.suite.preview {
        let shown = picture(ui, view.shrink(2.0), tex, 0.0);
        // Allow dragging selected text overlay directly inside the preview.
        if let Some(Selection::Text(tid)) = s.suite.project().selected {
            let drag_resp = ui.interact(shown, ui.scope_id().with("suite-text-drag"), Sense::drag());
            if let (true, Some(pos)) = (drag_resp.dragged(), drag_resp.interact_pointer_pos()) {
                if let Some(tc) = s.suite.project_mut().text_clips.iter_mut().find(|c| c.id == tid) {
                    tc.overlay.x = ((pos.x - shown.left()) / shown.width().max(1.0)).clamp(0.05, 0.95);
                    tc.overlay.y = ((pos.y - shown.top()) / shown.height().max(1.0)).clamp(0.05, 0.95);
                    s.suite.mark_dirty();
                }
            }
        }
    } else {
        p.text(view.center(), Align2::CENTER_CENTER, "Rendering preview…", f(13.0), FAINT);
    }

    // Transport & Export bar.
    let mut row = Row(bar);
    let play_glyph = if s.suite.playing { ico::PAUSE } else { ico::PLAY };
    if icon_button(ui, row.left(34.0), "suite-play", play_glyph).on_hover_text("Play / Pause (Space)").clicked() {
        toggle_playback(s);
    }
    let time_str = format!("{} / {}", clock(s.suite.project().playhead), clock(s.suite.duration()));
    digits(ui, row.left(145.0).left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, &time_str, 1.8, TEXT);

    // Right side: Export + Export Frame buttons.
    let export_w = button_w(ui, ico::SAVE, "Export", false);
    if button(ui, row.right(export_w), "suite-export-btn", ico::SAVE, "Export", false, Kind::Plain).clicked() {
        s.suite.playing = false;
        s.actions.push(Action::SuiteStopAudio);
        let src = s.suite.source_size();
        s.suite.project_mut().export.sync_preset_bitrate(src);
        s.suite.export_open = true;
    }
    let frame_w = button_w(ui, ico::CAMERA, "Export frame", false);
    if button(ui, row.right(frame_w), "suite-export-frame", ico::CAMERA, "Export frame", false, Kind::Ghost)
        .on_hover_text("Save current preview frame as PNG")
        .clicked()
    {
        s.actions.push(Action::SuiteExportFrame);
    }
}

/// Top-right tile: Inspector for the selected Video/Photo, Text, or Audio clip.
fn inspector_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    let sel = s.suite.project().selected;
    let title = match sel {
        Some(Selection::Video(_)) => "Clip Inspector",
        Some(Selection::Text(_)) => "Text Inspector",
        Some(Selection::Audio(_)) => "Audio Inspector",
        None => "Inspector",
    };
    let inner = tile(ui, r, title, "", false);

    let Some(sel) = sel else {
        let p = ui.painter();
        let text = p.layout("Select a clip on the timeline to adjust Color Correction, Effects, Text, or Audio.".to_owned(), f(12.5), FAINT, inner.width() - 16.0);
        p.galley(inner.center() - text.size() / 2.0, text, FAINT);
        return;
    };

    match sel {
        Selection::Video(id) => video_inspector(ui, inner, s, id),
        Selection::Text(id) => text_inspector(ui, inner, s, id),
        Selection::Audio(id) => audio_inspector(ui, inner, s, id),
    }
}

fn slider_row(ui: &mut Ui, salt: impl Salt, label: &str, value: &mut f32, lo: f32, hi: f32, fmt: impl FnOnce(f32) -> String) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let p = ui.painter();
    p.text(row.left_top() + vec2(0.0, 2.0), Align2::LEFT_TOP, label, f(12.0), DIM);
    p.text(row.right_top() + vec2(0.0, 2.0), Align2::RIGHT_TOP, fmt(*value), mono(11.5), TEXT);
    let track = Rect::from_min_max(pos2(row.left(), row.top() + 22.0), pos2(row.right(), row.bottom()));
    if let Some(nv) = slider(ui, track, salt, *value, lo, hi) {
        if (nv - *value).abs() > 1e-4 {
            *value = nv;
            return true;
        }
    }
    false
}

fn toggle_row(ui: &mut Ui, salt: impl Salt, label: &str, on: &mut bool) -> bool {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    ui.painter().text(row.left_center(), Align2::LEFT_CENTER, label, f(12.5), TEXT);
    let sw = Rect::from_min_size(pos2(row.right() - 40.0, row.center().y - 10.0), vec2(40.0, 20.0));
    if toggle(ui, sw, salt, *on) {
        *on = !*on;
        return true;
    }
    false
}

fn video_inspector(ui: &mut Ui, inner: Rect, s: &mut State, id: u64) {
    let tab_r = Rect::from_min_size(inner.min, vec2(inner.width(), 28.0));
    let tab_idx = if s.suite.project().inspector_tab == InspectorTab::Effects { 1 } else { 0 };
    if let Some(pick) = segmented(ui, tab_r, "suite-insp-tabs", &["Color", "Effects"], tab_idx) {
        s.suite.project_mut().inspector_tab = if pick == 1 { InspectorTab::Effects } else { InspectorTab::Color };
    }

    let body = Rect::from_min_max(pos2(inner.left(), tab_r.bottom() + 8.0), pos2(inner.right() - 6.0, inner.bottom()));
    let mut dirty = false;
    let mut want_detach = false;

    let tab = s.suite.project().inspector_tab;
    let Some(clip) = s.suite.project_mut().video_clips.iter_mut().find(|c| c.id == id) else { return };
    let mut child = ui.new_child(UiBuilder::new().max_rect(body));
    child.spacing_mut().item_spacing.y = 4.0;
    let faded = ScrollArea::vertical().id_salt("suite-insp-scroll").auto_shrink(false).show(&mut child, |ui| {
        ui.set_max_width((body.width() - 12.0).max(120.0));
        if tab == InspectorTab::Effects {
            dirty |= toggle_row(ui, "fx-gray", "Grayscale (B&W)", &mut clip.effects.grayscale);
            dirty |= toggle_row(ui, "fx-sepia", "Sepia", &mut clip.effects.sepia);
            dirty |= slider_row(ui, "fx-vig", "Vignette", &mut clip.effects.vignette, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            dirty |= slider_row(ui, "fx-blur", "Blur", &mut clip.effects.blur, 0.0, 10.0, |v| format!("{:.1} px", v));
            dirty |= slider_row(ui, "fx-sharp", "Sharpen", &mut clip.effects.sharpen, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
            dirty |= slider_row(ui, "fx-fi", "Fade In", &mut clip.effects.fade_in, 0.0, 3.0, |v| format!("{:.1} s", v));
            dirty |= slider_row(ui, "fx-fo", "Fade Out", &mut clip.effects.fade_out, 0.0, 3.0, |v| format!("{:.1} s", v));
            let (br, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            if button(ui, br, "fx-reset", "", "Reset effects", false, Kind::Ghost).clicked() {
                clip.effects = Effects::default();
                dirty = true;
            }
        } else {
            dirty |= slider_row(ui, "cc-bright", "Brightness", &mut clip.grade.brightness, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            dirty |= slider_row(ui, "cc-cont", "Contrast", &mut clip.grade.contrast, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            dirty |= slider_row(ui, "cc-sat", "Saturation", &mut clip.grade.saturation, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            dirty |= slider_row(ui, "cc-temp", "Temperature", &mut clip.grade.temperature, -1.0, 1.0, |v| format!("{:+.0}", v * 100.0));
            dirty |= slider_row(ui, "cc-exp", "Exposure", &mut clip.grade.exposure, -2.0, 2.0, |v| format!("{:+.2} EV", v));
            let (br, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            if button(ui, br, "cc-reset", "", "Reset color", false, Kind::Ghost).clicked() {
                clip.grade = ColorGrade::default();
                dirty = true;
            }
        }

        // Audio controls for video clips.
        if !clip.is_photo {
            ui.add_space(6.0);
            let (div, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().hline(div.x_range(), div.center().y, Stroke::new(1.0, LINE));
            ui.add_space(4.0);
            if clip.audio_linked {
                dirty |= slider_row(ui, "v-vol", "Audio Volume", &mut clip.volume, 0.0, 2.0, |v| format!("{:.0}%", v * 100.0));
                dirty |= toggle_row(ui, "v-mute", "Mute Audio", &mut clip.muted);
                let (dr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                if button(ui, dr, "v-detach", ico::MUSIC, "Detach Audio to Track", false, Kind::Plain).clicked() {
                    want_detach = true;
                }
            } else {
                let (nr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                ui.painter().text(nr.left_center(), Align2::LEFT_CENTER, "Audio detached (see A1 track)", f(12.0), DIM);
            }
        }
    });
    fade_scroll(child.painter(), &faded, PANEL);

    if dirty {
        s.suite.mark_dirty();
    }
    if want_detach && s.suite.detach_audio() {
        s.say("Audio detached to A1 track", false);
    }
}

fn text_inspector(ui: &mut Ui, inner: Rect, s: &mut State, id: u64) {
    let mut dirty = false;
    let body = Rect::from_min_max(inner.min, pos2(inner.right() - 6.0, inner.bottom()));
    let Some(tc) = s.suite.project_mut().text_clips.iter_mut().find(|c| c.id == id) else { return };
    let mut child = ui.new_child(UiBuilder::new().max_rect(body));
    child.spacing_mut().item_spacing.y = 6.0;
    let faded = ScrollArea::vertical().id_salt("suite-text-insp").auto_shrink(false).show(&mut child, |ui| {
        ui.set_max_width((body.width() - 12.0).max(120.0));
        let (lbl, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        ui.painter().text(lbl.left_center(), Align2::LEFT_CENTER, "Text", f(12.0), DIM);

        let (well, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::hover());
        card(ui, well, SUNK);
        let edit_rect = well.shrink(6.0);
        let mut te_ui = ui.new_child(UiBuilder::new().max_rect(edit_rect));
        ScrollArea::vertical().id_salt(("tx-edit-scroll", id)).auto_shrink(false).show(&mut te_ui, |ui| {
            let wrap_w = (edit_rect.width() - 14.0).max(80.0);
            ui.set_max_width(wrap_w);
            if ui
                .add(
                    TextEdit::multiline(&mut tc.overlay.text)
                        .hint_text("Overlay text")
                        .frame(Frame::NONE)
                        .desired_width(wrap_w)
                        .desired_rows(3)
                        .font(f(13.0))
                        .text_color(TEXT),
                )
                .changed()
            {
                dirty = true;
            }
        });

        dirty |= slider_row(ui, "tx-size", "Font Size", &mut tc.overlay.font_size, 18.0, 160.0, |v| format!("{:.0} px", v));
        dirty |= toggle_row(ui, "tx-bold", "Bold", &mut tc.overlay.bold);

        let (ar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let cur_align = match tc.overlay.align {
            TextAlign::Left => 0,
            TextAlign::Center => 1,
            TextAlign::Right => 2,
        };
        if let Some(pick) = segmented(ui, ar, "tx-align", &["Left", "Center", "Right"], cur_align) {
            tc.overlay.align = match pick {
                0 => TextAlign::Left,
                2 => TextAlign::Right,
                _ => TextAlign::Center,
            };
            dirty = true;
        }

        // Color swatches.
        let (cr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        ui.painter().text(cr.left_center(), Align2::LEFT_CENTER, "Color", f(12.0), DIM);
        let swatches: [[u8; 4]; 6] = [
            [255, 255, 255, 255],
            [20, 20, 20, 255],
            [237, 58, 12, 255],
            [250, 204, 21, 255],
            [56, 189, 248, 255],
            [74, 222, 128, 255],
        ];
        for (i, sw) in swatches.iter().enumerate() {
            let sr = Rect::from_min_size(pos2(cr.right() - (swatches.len() - i) as f32 * 26.0, cr.center().y - 10.0), vec2(20.0, 20.0));
            let resp = ui.interact(sr, ui.scope_id().with(("tx-sw", i)), Sense::click());
            ui.painter().rect_filled(sr, 3.0, Color32::from_rgb(sw[0], sw[1], sw[2]));
            if tc.overlay.color == *sw {
                ui.painter().rect_stroke(sr, 3.0, Stroke::new(1.5, LIT), StrokeKind::Outside);
            }
            if resp.clicked() {
                tc.overlay.color = *sw;
                dirty = true;
            }
        }

        let mut has_bg = tc.overlay.bg_color.is_some();
        if toggle_row(ui, "tx-bg", "Background Box", &mut has_bg) {
            tc.overlay.bg_color = if has_bg { Some([0, 0, 0, 150]) } else { None };
            dirty = true;
        }
        dirty |= slider_row(ui, "tx-op", "Opacity", &mut tc.overlay.opacity, 0.0, 1.0, |v| format!("{:.0}%", v * 100.0));
        dirty |= slider_row(ui, "tx-x", "Position X", &mut tc.overlay.x, 0.05, 0.95, |v| format!("{:.0}%", v * 100.0));
        dirty |= slider_row(ui, "tx-y", "Position Y", &mut tc.overlay.y, 0.05, 0.95, |v| format!("{:.0}%", v * 100.0));
    });
    fade_scroll(child.painter(), &faded, PANEL);
    if dirty {
        s.suite.mark_dirty();
    }
}

fn audio_inspector(ui: &mut Ui, inner: Rect, s: &mut State, id: u64) {
    let mut dirty = false;
    let Some(ac) = s.suite.project_mut().audio_clips.iter_mut().find(|c| c.id == id) else { return };
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    child.spacing_mut().item_spacing.y = 6.0;
    dirty |= slider_row(&mut child, "a-vol", "Volume", &mut ac.volume, 0.0, 2.0, |v| format!("{:.0}%", v * 100.0));
    dirty |= toggle_row(&mut child, "a-mute", "Mute", &mut ac.muted);
    dirty |= slider_row(&mut child, "a-fi", "Fade In", &mut ac.fade_in, 0.0, 3.0, |v| format!("{:.1} s", v));
    dirty |= slider_row(&mut child, "a-fo", "Fade Out", &mut ac.fade_out, 0.0, 3.0, |v| format!("{:.1} s", v));
    if dirty {
        s.suite.mark_dirty();
    }
}

/// Bottom tile: Multi-track Timeline (T1 Text, V1 Video/Photo, A1 Audio).
fn timeline_panel(ui: &mut Ui, r: Rect, s: &mut State) {
    card(ui, r, PANEL);
    let inner = r.shrink(8.0);

    // Toolbar.
    let bar = Rect::from_min_size(inner.min, vec2(inner.width(), 30.0));
    let mut row = Row(bar);
    if button(ui, row.left(button_w(ui, ico::CUT, "Split", false)), "tl-split", ico::CUT, "Split", false, Kind::Plain)
        .on_hover_text("Split selected clip at playhead (S)")
        .clicked()
    {
        if s.suite.split_at_playhead() {
            s.say("Split clip at playhead", false);
        } else {
            s.say("Move playhead inside a clip to split it", true);
        }
    }
    if button(ui, row.left(button_w(ui, ico::MUSIC, "Detach audio", false)), "tl-detach", ico::MUSIC, "Detach audio", false, Kind::Plain)
        .on_hover_text("Split audio from selected video clip onto the A1 track")
        .clicked()
    {
        if s.suite.detach_audio() {
            s.say("Audio detached to A1 track", false);
        } else {
            s.say("Select a video clip with linked audio first", true);
        }
    }
    if button(ui, row.left(button_w(ui, ico::TEXT, "Add text", false)), "tl-text", ico::TEXT, "Add text", false, Kind::Plain)
        .on_hover_text("Add a text overlay at the playhead")
        .clicked()
    {
        s.suite.add_text_clip();
    }
    if button(ui, row.left(button_w(ui, ico::DELETE, "Delete", false)), "tl-del", ico::DELETE, "Delete", false, Kind::Ghost)
        .on_hover_text("Delete selected clip (Del)")
        .clicked()
    {
        s.suite.delete_selected();
    }

    // Zoom slider on right (+ Ctrl+Scroll / +/- keyboard zoom).
    let zoom_r = row.right(120.0);
    ui.painter().text(row.right(38.0).right_center(), Align2::RIGHT_CENTER, "Zoom", f(12.0), DIM);
    if let Some(z) = slider(ui, zoom_r, "tl-zoom", s.suite.project().zoom, 20.0, 240.0) {
        s.suite.project_mut().zoom = z;
    }

    // Ctrl + Scroll wheel over the timeline zooms smoothly.
    if ui.rect_contains_pointer(r) {
        let zoom_delta = ui.input(|i| i.zoom_delta());
        if (zoom_delta - 1.0).abs() > 1e-3 {
            let z = (s.suite.project().zoom * zoom_delta).clamp(20.0, 240.0);
            s.suite.project_mut().zoom = z;
        }
    }

    // Track headers (left column) + scrollable timeline canvas.
    let body = Rect::from_min_max(pos2(inner.left(), bar.bottom() + 6.0), inner.max);
    let label_w = 68.0;
    let tracks_rect = Rect::from_min_max(pos2(body.left() + label_w, body.top()), body.max);
    let ruler_h = 22.0;
    let track_h = ((body.height() - ruler_h - 8.0) / 3.0).clamp(32.0, 48.0);

    // Paint track labels.
    let p = ui.painter();
    for (idx, name) in [(0, "T1 Text"), (1, "V1 Video"), (2, "A1 Audio")] {
        let ty = body.top() + ruler_h + 4.0 + idx as f32 * (track_h + 2.0);
        let lr = Rect::from_min_size(pos2(body.left(), ty), vec2(label_w - 4.0, track_h));
        card(ui, lr, INSET);
        p.text(lr.center(), Align2::CENTER_CENTER, name, sb(11.0), DIM);
    }

    let zoom = s.suite.project().zoom;
    let total_secs = (s.suite.duration() + 10.0).max(20.0);
    let canvas_w = (total_secs * zoom).max(tracks_rect.width());

    let mut scroll_ui = ui.new_child(UiBuilder::new().max_rect(tracks_rect));
    let scroll_out = ScrollArea::horizontal().id_salt("suite-tl-scroll").auto_shrink(false).show(&mut scroll_ui, |ui| {
        let (canvas, _) = ui.allocate_exact_size(vec2(canvas_w, body.height()), Sense::hover());
        let p = ui.painter();
        card(ui, canvas, SUNK);

        // Time ruler.
        let ruler = Rect::from_min_size(canvas.min, vec2(canvas.width(), ruler_h));
        p.rect_filled(ruler, 0.0, INSET);
        let ruler_resp = ui.interact(ruler, ui.scope_id().with("tl-ruler"), Sense::click_and_drag());
        let step_secs = if zoom >= 100.0 { 1.0 } else if zoom >= 45.0 { 2.0 } else { 5.0 };
        let mut sec = 0.0f32;
        while sec <= total_secs {
            let x = canvas.left() + sec * zoom;
            p.vline(x, (ruler.bottom() - 6.0)..=ruler.bottom(), Stroke::new(1.0, LINE));
            p.text(pos2(x + 3.0, ruler.center().y - 1.0), Align2::LEFT_CENTER, mmss(sec as u32), f(10.5), DIM);
            sec += step_secs;
        }

        // Blank-space click/scrub target registered BEFORE clips so clicking any empty space
        // in the editor immediately moves the playhead to that frame/time.
        let tracks_bg = Rect::from_min_max(pos2(canvas.left(), ruler.bottom()), canvas.max);
        let bg_resp = ui.interact(tracks_bg, ui.scope_id().with("tl-bg"), Sense::click_and_drag());

        // Track lanes background.
        let lane_y = |idx: usize| canvas.top() + ruler_h + 4.0 + idx as f32 * (track_h + 2.0);
        for idx in 0..3 {
            let y = lane_y(idx);
            p.rect_filled(Rect::from_min_size(pos2(canvas.left(), y), vec2(canvas.width(), track_h)), 2.0, Color32::from_rgb(24, 24, 26));
        }

        // Draw T1 Text clips.
        draw_text_track(ui, canvas.left(), lane_y(0), track_h, zoom, &mut s.suite);
        // Draw V1 Video/Photo clips.
        draw_video_track(ui, canvas.left(), lane_y(1), track_h, zoom, &mut s.suite);
        // Draw A1 Audio clips.
        draw_audio_track(ui, canvas.left(), lane_y(2), track_h, zoom, &mut s.suite);

        // Playhead line + directly draggable red pill handle.
        let px = canvas.left() + s.suite.project().playhead * zoom;
        let head_hit = Rect::from_min_max(pos2(px - 8.0, ruler.top()), pos2(px + 8.0, canvas.bottom()));
        let head_resp = ui.interact(head_hit, ui.scope_id().with("tl-playhead"), Sense::click_and_drag());
        if head_resp.hovered() || head_resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let scrubbing_now = ruler_resp.dragged() || head_resp.dragged() || bg_resp.dragged();
        let clicked_now = ruler_resp.clicked() || head_resp.clicked() || bg_resp.clicked();
        if let Some(pos) = ruler_resp
            .interact_pointer_pos()
            .or_else(|| head_resp.interact_pointer_pos())
            .or_else(|| bg_resp.interact_pointer_pos())
        {
            let nt = ((pos.x - canvas.left()) / zoom).max(0.0);
            if (nt - s.suite.project().playhead).abs() > 1e-3 {
                s.suite.project_mut().playhead = nt;
                if s.suite.playing {
                    s.suite.playing = false;
                    s.actions.push(Action::SuiteStopAudio);
                }
                if scrubbing_now {
                    s.suite.mark_scrub_dirty();
                } else {
                    s.suite.mark_dirty();
                }
            }
        }
        // When the user finishes dragging or clicks the timeline, snap to an exact frame.
        if (s.suite.scrubbing && !scrubbing_now) || (clicked_now && !s.suite.preview_exact) {
            s.suite.mark_dirty();
        }
        s.suite.scrubbing = scrubbing_now;

        let px = canvas.left() + s.suite.project().playhead * zoom;
        p.vline(px, canvas.top()..=canvas.bottom(), Stroke::new(1.5, LIT));
        p.rect_filled(Rect::from_center_size(pos2(px, ruler.bottom() - 3.0), vec2(14.0, 14.0)), 3.0, LIT);
        canvas
    });

    // Drop target check when releasing a dragged Media bin asset over the timeline.
    if let Some(asset_id) = s.suite.dragging_asset {
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
            if tracks_rect.contains(pos) {
                ui.painter().rect_stroke(tracks_rect, R, Stroke::new(1.5, LIT), StrokeKind::Inside);
                if !ui.input(|i| i.pointer.primary_down()) {
                    let drop_x = pos.x - tracks_rect.left() + scroll_out.state.clamped_offset().x;
                    let drop_t = (drop_x / zoom).max(0.0);
                    let is_audio = s.suite.project().media.iter().find(|m| m.id == asset_id).is_some_and(|m| m.kind == MediaKind::Audio);
                    let (end, empty) = if is_audio {
                        (s.suite.audio_end(), s.suite.project().audio_clips.is_empty())
                    } else {
                        (s.suite.video_end(), s.suite.project().video_clips.is_empty())
                    };
                    let placed = if (drop_t - end).abs() < 0.4 || empty { end } else { drop_t };
                    s.suite.add_asset_to_timeline(asset_id, Some(placed));
                    s.suite.dragging_asset = None;
                }
            }
        }
    }
}

fn draw_video_track(ui: &Ui, origin_x: f32, y: f32, h: f32, zoom: f32, suite: &mut SuiteState) {
    let mut dirty = false;
    let mut bring_front = None;
    let mut resolve_overlap = None;
    let proj = suite.project_mut();
    for clip in &mut proj.video_clips {
        let x0 = origin_x + clip.timeline_start * zoom;
        let w = (clip.duration * zoom).max(16.0);
        let rect = Rect::from_min_size(pos2(x0, y + 2.0), vec2(w, h - 4.0));
        let selected = proj.selected == Some(Selection::Video(clip.id));
        let fill = if clip.is_photo { Color32::from_rgb(52, 64, 82) } else { Color32::from_rgb(56, 56, 62) };
        ui.painter().rect_filled(rect, 4.0, fill);
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { LIT } else { LINE }), StrokeKind::Inside);

        // Non-overlapping body + left/right edge trim handles (handles registered last so they win edge drags).
        let hw = (rect.width() * 0.25).min(10.0).max(4.0);
        let body_r = Rect::from_min_max(pos2(rect.left() + hw, rect.top()), pos2(rect.right() - hw, rect.bottom()));
        let left_h = Rect::from_min_size(rect.min, vec2(hw, rect.height()));
        let right_h = Rect::from_min_size(pos2(rect.right() - hw, rect.top()), vec2(hw, rect.height()));
        let rb = ui.interact(body_r, ui.scope_id().with(("v-b", clip.id)), Sense::click_and_drag());
        let rl = ui.interact(left_h, ui.scope_id().with(("v-l", clip.id)), Sense::click_and_drag());
        let rr = ui.interact(right_h, ui.scope_id().with(("v-r", clip.id)), Sense::click_and_drag());

        if rl.hovered() || rl.dragged() || rr.hovered() || rr.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if selected || rb.hovered() || rl.hovered() || rr.hovered() {
            let grip = Stroke::new(2.0, if selected { LIT } else { DIM });
            ui.painter().vline(rect.left() + 4.0, (rect.top() + 8.0)..=(rect.bottom() - 8.0), grip);
            ui.painter().vline(rect.right() - 4.0, (rect.top() + 8.0)..=(rect.bottom() - 8.0), grip);
        }

        if rb.clicked() || rl.clicked() || rr.clicked() || rl.drag_started() || rr.drag_started() || rb.drag_started() {
            proj.selected = Some(Selection::Video(clip.id));
        }
        if rb.drag_started() || rl.drag_started() || rr.drag_started() {
            bring_front = Some(clip.id);
        }
        if rl.dragged() {
            let dt = rl.drag_delta().x / zoom;
            let max_shrink = clip.duration - 0.25;
            let min_shift = if clip.is_photo { -clip.timeline_start } else { (-clip.source_start).max(-clip.timeline_start) };
            let delta = dt.clamp(min_shift, max_shrink);
            clip.timeline_start += delta;
            if !clip.is_photo {
                clip.source_start += delta;
            }
            clip.duration -= delta;
            dirty = true;
        } else if rr.dragged() {
            let dt = rr.drag_delta().x / zoom;
            let max_dur = (clip.max_source_duration - clip.source_start).max(0.25);
            clip.duration = (clip.duration + dt).clamp(0.25, max_dur);
            dirty = true;
        } else if rb.dragged() {
            clip.timeline_start = (clip.timeline_start + rb.drag_delta().x / zoom).max(0.0);
            dirty = true;
        }
        if rb.drag_stopped() || rl.drag_stopped() || rr.drag_stopped() {
            resolve_overlap = Some(clip.id);
        }

        let badge_txt = if !clip.is_photo && !clip.audio_linked { " [No Audio]" } else { "" };
        let label = format!("{}{badge_txt}", clip.name);
        ui.painter().text(rect.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, elide(ui, &label, sb(11.5), (w - 14.0).max(10.0)), sb(11.5), TEXT);
    }
    if let Some(id) = bring_front {
        suite.project_mut().bring_video_to_front(id);
        dirty = true;
    }
    if let Some(id) = resolve_overlap {
        suite.project_mut().resolve_video_overlaps(id);
        dirty = true;
    }
    if dirty {
        suite.mark_dirty();
    }
}

fn draw_audio_track(ui: &Ui, origin_x: f32, y: f32, h: f32, zoom: f32, suite: &mut SuiteState) {
    let mut dirty = false;
    let proj = suite.project_mut();
    for clip in &mut proj.audio_clips {
        let x0 = origin_x + clip.timeline_start * zoom;
        let w = (clip.duration * zoom).max(16.0);
        let rect = Rect::from_min_size(pos2(x0, y + 2.0), vec2(w, h - 4.0));
        let selected = proj.selected == Some(Selection::Audio(clip.id));
        let fill = if clip.muted { Color32::from_rgb(44, 44, 44) } else { Color32::from_rgb(36, 74, 68) };
        ui.painter().rect_filled(rect, 4.0, fill);
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { LIT } else { LINE }), StrokeKind::Inside);

        let hw = (rect.width() * 0.25).min(10.0).max(4.0);
        let body_r = Rect::from_min_max(pos2(rect.left() + hw, rect.top()), pos2(rect.right() - hw, rect.bottom()));
        let left_h = Rect::from_min_size(rect.min, vec2(hw, rect.height()));
        let right_h = Rect::from_min_size(pos2(rect.right() - hw, rect.top()), vec2(hw, rect.height()));
        let rb = ui.interact(body_r, ui.scope_id().with(("a-b", clip.id)), Sense::click_and_drag());
        let rl = ui.interact(left_h, ui.scope_id().with(("a-l", clip.id)), Sense::click_and_drag());
        let rr = ui.interact(right_h, ui.scope_id().with(("a-r", clip.id)), Sense::click_and_drag());

        if rl.hovered() || rl.dragged() || rr.hovered() || rr.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if selected || rb.hovered() || rl.hovered() || rr.hovered() {
            let grip = Stroke::new(2.0, if selected { LIT } else { DIM });
            ui.painter().vline(rect.left() + 4.0, (rect.top() + 8.0)..=(rect.bottom() - 8.0), grip);
            ui.painter().vline(rect.right() - 4.0, (rect.top() + 8.0)..=(rect.bottom() - 8.0), grip);
        }

        if rb.clicked() || rl.clicked() || rr.clicked() || rl.drag_started() || rr.drag_started() || rb.drag_started() {
            proj.selected = Some(Selection::Audio(clip.id));
        }
        if rl.dragged() {
            let dt = rl.drag_delta().x / zoom;
            let delta = dt.clamp((-clip.source_start).max(-clip.timeline_start), clip.duration - 0.25);
            clip.timeline_start += delta;
            clip.source_start += delta;
            clip.duration -= delta;
            dirty = true;
        } else if rr.dragged() {
            let dt = rr.drag_delta().x / zoom;
            let max_dur = (clip.max_source_duration - clip.source_start).max(0.25);
            clip.duration = (clip.duration + dt).clamp(0.25, max_dur);
            dirty = true;
        } else if rb.dragged() {
            clip.timeline_start = (clip.timeline_start + rb.drag_delta().x / zoom).max(0.0);
            dirty = true;
        }

        ui.painter().text(rect.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, elide(ui, &clip.name, sb(11.5), (w - 14.0).max(10.0)), sb(11.5), TEXT);
    }
    if dirty {
        suite.mark_dirty();
    }
}

fn draw_text_track(ui: &Ui, origin_x: f32, y: f32, h: f32, zoom: f32, suite: &mut SuiteState) {
    let mut dirty = false;
    let proj = suite.project_mut();
    for clip in &mut proj.text_clips {
        let x0 = origin_x + clip.timeline_start * zoom;
        let w = (clip.duration * zoom).max(16.0);
        let rect = Rect::from_min_size(pos2(x0, y + 2.0), vec2(w, h - 4.0));
        let selected = proj.selected == Some(Selection::Text(clip.id));
        ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(88, 56, 46));
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { LIT } else { LINE }), StrokeKind::Inside);

        let hw = (rect.width() * 0.25).min(10.0).max(4.0);
        let body_r = Rect::from_min_max(pos2(rect.left() + hw, rect.top()), pos2(rect.right() - hw, rect.bottom()));
        let left_h = Rect::from_min_size(rect.min, vec2(hw, rect.height()));
        let right_h = Rect::from_min_size(pos2(rect.right() - hw, rect.top()), vec2(hw, rect.height()));
        let rb = ui.interact(body_r, ui.scope_id().with(("t-b", clip.id)), Sense::click_and_drag());
        let rl = ui.interact(left_h, ui.scope_id().with(("t-l", clip.id)), Sense::click_and_drag());
        let rr = ui.interact(right_h, ui.scope_id().with(("t-r", clip.id)), Sense::click_and_drag());

        if rl.hovered() || rl.dragged() || rr.hovered() || rr.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if selected || rb.hovered() || rl.hovered() || rr.hovered() {
            let grip = Stroke::new(2.0, if selected { LIT } else { DIM });
            ui.painter().vline(rect.left() + 4.0, (rect.top() + 8.0)..=(rect.bottom() - 8.0), grip);
            ui.painter().vline(rect.right() - 4.0, (rect.top() + 8.0)..=(rect.bottom() - 8.0), grip);
        }

        if rb.clicked() || rl.clicked() || rr.clicked() || rl.drag_started() || rr.drag_started() || rb.drag_started() {
            proj.selected = Some(Selection::Text(clip.id));
        }
        if rl.dragged() {
            let dt = rl.drag_delta().x / zoom;
            let delta = dt.clamp(-clip.timeline_start, clip.duration - 0.25);
            clip.timeline_start += delta;
            clip.duration -= delta;
            dirty = true;
        } else if rr.dragged() {
            clip.duration = (clip.duration + rr.drag_delta().x / zoom).clamp(0.25, 3600.0);
            dirty = true;
        } else if rb.dragged() {
            clip.timeline_start = (clip.timeline_start + rb.drag_delta().x / zoom).max(0.0);
            dirty = true;
        }

        let label = format!("T: {}", clip.overlay.text.lines().next().unwrap_or("Text"));
        ui.painter().text(rect.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, elide(ui, &label, sb(11.5), (w - 14.0).max(10.0)), sb(11.5), TEXT);
    }
    if dirty {
        suite.mark_dirty();
    }
}

/// Formats a human-readable distinguishing title for Library items in the Suite picker
/// so desktop recordings aren't all identically labeled "Recording".
fn picker_title(item: &Item) -> String {
    let base = item.title();
    let (year, month, day, hour, minute) = win::local(item.modified);
    if base.eq_ignore_ascii_case("Recording") || base.eq_ignore_ascii_case("Clip") || base.eq_ignore_ascii_case("Screenshot") {
        // Keep the full timestamp (including seconds if present in the filename) so every recording is distinct.
        let stamp_part = item.name.trim();
        if !stamp_part.is_empty() && !stamp_part.eq_ignore_ascii_case(&base) {
            // Turn "2026-11-21 21-15-03" into "2026-11-21 21:15:03" for readability.
            let pretty = if stamp_part.len() >= 19
                && stamp_part.as_bytes().get(10) == Some(&b' ')
                && stamp_part.as_bytes().get(13) == Some(&b'-')
                && stamp_part.as_bytes().get(16) == Some(&b'-')
            {
                format!("{} {}:{}:{}", &stamp_part[..10], &stamp_part[11..13], &stamp_part[14..16], &stamp_part[17..19])
            } else {
                stamp_part.to_owned()
            };
            format!("{base} · {pretty}")
        } else {
            format!("{base} · {year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
        }
    } else {
        base
    }
}

fn fmt_bytes(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * MB;
    if bytes as f64 >= GB {
        format!("{:.1} GB", bytes as f64 / GB)
    } else if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{} KB", (bytes / 1024).max(1))
    }
}

/// In-Suite modal to browse and add videos/screenshots from Kaleido's Library.
fn library_picker_modal(ui: &mut Ui, full: Rect, s: &mut State) {
    Area::new(ui.scope_id().with("suite-lib-picker")).order(Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
        ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(160));
        let modal = Rect::from_center_size(full.center(), vec2(full.width().min(680.0), full.height().min(520.0)));
        card(ui, modal, MODAL);
        outline(ui.painter(), modal, R, 1.0, BORDER_HI);
        let inner = modal.shrink(14.0);

        let head = Rect::from_min_size(inner.min, vec2(inner.width(), 30.0));
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Add from Library", sb(15.0), TEXT);
        if icon_button(ui, Rect::from_min_size(pos2(head.right() - 28.0, head.top()), vec2(28.0, 28.0)), "lib-pick-close", ico::CLOSE).clicked()
            || ui.input(|i| i.key_pressed(Key::Escape))
        {
            s.suite.library_picker_open = false;
        }

        // Search box.
        let search_r = Rect::from_min_size(pos2(inner.left(), head.bottom() + 8.0), vec2(inner.width(), 32.0));
        card(ui, search_r, SUNK);
        let mut s_ui = ui.new_child(UiBuilder::new().max_rect(search_r.shrink2(vec2(10.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
        s_ui.add(TextEdit::singleline(&mut s.suite.library_picker_search).hint_text("Search Library videos & screenshots…").frame(Frame::NONE).desired_width(search_r.width() - 20.0).font(f(13.0)).text_color(TEXT));

        let list_r = Rect::from_min_max(pos2(inner.left(), search_r.bottom() + 10.0), pos2(inner.right(), inner.bottom() - 40.0));
        let q = s.suite.library_picker_search.trim().to_lowercase();
        let items: Vec<_> = s
            .items
            .iter()
            .filter(|it| q.is_empty() || it.name.to_lowercase().contains(&q) || it.app.to_lowercase().contains(&q) || it.title().to_lowercase().contains(&q))
            .cloned()
            .collect();

        let mut thumb_asks: Vec<PathBuf> = Vec::new();
        let mut add_paths: Vec<PathBuf> = Vec::new();

        let mut list_ui = ui.new_child(UiBuilder::new().max_rect(list_r));
        list_ui.spacing_mut().item_spacing.y = 5.0;
        let faded = ScrollArea::vertical().id_salt("suite-lib-pick-scroll").auto_shrink(false).show(&mut list_ui, |ui| {
            if items.is_empty() {
                ui.painter().text(list_r.center(), Align2::CENTER_CENTER, "No Library files found", f(13.0), FAINT);
            }
            for (idx, item) in items.iter().enumerate() {
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
                card(ui, row, RAISED);

                // Thumbnail preview (or fallback icon while loading).
                let thumb_r = Rect::from_min_size(row.min + vec2(6.0, 6.0), vec2(78.0, 44.0));
                ui.painter().rect_filled(thumb_r, 3.0, Color32::BLACK);
                let detail = s.details.get(&item.path);
                if let Some(tex) = detail.and_then(|d| d.thumb.as_ref()) {
                    let _ = picture(ui, thumb_r, tex, 2.0);
                } else {
                    let kind = if item.kind == FileKind::Screenshot { ico::CAMERA } else { ico::VIDEO };
                    ui.painter().text(thumb_r.center(), Align2::CENTER_CENTER, kind, icon(15.0), FAINT);
                    if detail.is_some_and(|d| !d.thumb_asked) && ui.is_rect_visible(row) {
                        thumb_asks.push(item.path.clone());
                    }
                }

                let already = s.suite.project().media.iter().any(|m| m.path == item.path);
                let btn_lbl = if already { "Added" } else { "Add" };
                let bw = button_w(ui, "", btn_lbl, false);
                let br = Rect::from_min_size(pos2(row.right() - bw - 8.0, row.center().y - 14.0), vec2(bw, 28.0));

                let text_x = thumb_r.right() + 10.0;
                let text_w = (br.left() - text_x - 10.0).max(40.0);
                let title = picker_title(item);
                ui.painter().text(pos2(text_x, row.top() + 19.0), Align2::LEFT_CENTER, elide(ui, &title, sb(13.0), text_w), sb(13.0), TEXT);

                // Metadata sub-line: date/time, duration, size, and app name if present.
                let (year, month, day, hour, minute) = win::local(item.modified);
                let mut parts = vec![format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")];
                if let Some(info) = detail.and_then(|d| d.info.as_ref()) {
                    if !info.length.is_zero() {
                        parts.push(mmss(info.length.as_secs() as u32));
                    }
                }
                parts.push(fmt_bytes(item.bytes));
                if !item.app.is_empty() {
                    parts.push(item.app.clone());
                }
                let meta = parts.join(" · ");
                ui.painter().text(pos2(text_x, row.top() + 38.0), Align2::LEFT_CENTER, elide(ui, &meta, f(11.5), text_w), f(11.5), DIM);

                if button(ui, br, ("lib-add", idx), "", btn_lbl, false, if already { Kind::Ghost } else { Kind::Plain }).clicked() && !already {
                    add_paths.push(item.path.clone());
                }
            }
        });
        fade_scroll(list_ui.painter(), &faded, MODAL);

        for path in thumb_asks {
            if let Some(d) = s.details.get_mut(&path) {
                d.thumb_asked = true;
            }
            s.actions.push(Action::Ask(Ask::Thumbnail(path)));
        }
        for path in add_paths {
            s.actions.push(Action::AddToSuite(path));
        }

        let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 32.0), inner.max);
        let done_w = button_w(ui, "", "Done", false);
        if button(ui, Rect::from_min_size(pos2(foot.right() - done_w, foot.top()), vec2(done_w, 32.0)), "lib-pick-done", "", "Done", false, Kind::Plain).clicked() {
            s.suite.library_picker_open = false;
        }
    });
}

/// Export modal matching every option from the user's reference export panel.
fn export_modal(ui: &mut Ui, full: Rect, s: &mut State) {
    Area::new(ui.scope_id().with("suite-export-modal")).order(Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
        ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(170));
        let modal = Rect::from_center_size(full.center(), vec2(490.0, 640.0f32.min(full.height() - 24.0)));
        card(ui, modal, MODAL);
        outline(ui.painter(), modal, R, 1.0, BORDER_HI);
        let inner = modal.shrink(18.0);
        let exporting = s.suite.export_progress.is_some();

        // Header.
        let head = Rect::from_min_size(inner.min, vec2(inner.width(), 28.0));
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, "Export", sb(16.0), TEXT);
        if !exporting
            && (icon_button(ui, Rect::from_min_size(pos2(head.right() - 28.0, head.top()), vec2(28.0, 28.0)), "exp-close", ico::CLOSE).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape)))
        {
            s.suite.export_open = false;
        }

        let body = Rect::from_min_max(pos2(inner.left(), head.bottom() + 10.0), pos2(inner.right(), inner.bottom() - if s.suite.export_error.is_some() { 70.0 } else { 48.0 }));
        let mut child = ui.new_child(UiBuilder::new().max_rect(body));
        child.spacing_mut().item_spacing.y = 8.0;

        let label_w = 132.0;
        let field_x = |row: Rect| row.left() + label_w;
        let field_w = |row: Rect| (row.width() - label_w).max(120.0);
        let src_size = s.suite.source_size();

        let faded = ScrollArea::vertical().id_salt("suite-export-scroll").auto_shrink(false).show(&mut child, |ui| {
            // Export timeline.
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Export timeline", f(13.0), DIM);
            ui.painter().text(pos2(field_x(r), r.center().y), Align2::LEFT_CENTER, &s.suite.project().export.timeline_name, f(13.0), TEXT);

            // Name.
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Name", f(13.0), TEXT);
            let well = Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0));
            card(ui, well, SUNK);
            let mut te = ui.new_child(UiBuilder::new().max_rect(well.shrink2(vec2(10.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
            te.add(TextEdit::singleline(&mut s.suite.project_mut().export.name).hint_text("File name").frame(Frame::NONE).desired_width(well.width() - 20.0).font(f(13.0)).text_color(TEXT));

            // Export to + folder picker.
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Export to", f(13.0), TEXT);
            let pick_r = Rect::from_min_size(pos2(r.right() - 34.0, r.top()), vec2(34.0, 32.0));
            let path_r = Rect::from_min_max(pos2(field_x(r), r.top()), pos2(pick_r.left() - 6.0, r.bottom()));
            card(ui, path_r, SUNK);
            let out_str = s.suite.project().export.output_path().display().to_string().replace('\\', "/");
            ui.painter().text(path_r.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, elide_front(ui, &out_str, f(12.5), path_r.width() - 18.0), f(12.5), TEXT);
            card(ui, pick_r, RAISED);
            if icon_button(ui, pick_r, "exp-folder", ico::FOLDER).on_hover_text("Choose export folder").clicked() {
                s.actions.push(Action::PickExportFolder);
            }

            // Divider.
            let (div, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            ui.painter().hline(div.x_range(), div.center().y, Stroke::new(1.0, LINE));

            // [x] Video ^ collapsible header.
            let (vh, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
            let chk = Rect::from_min_size(pos2(vh.left(), vh.center().y - 9.0), vec2(18.0, 18.0));
            let chk_resp = ui.interact(chk, ui.scope_id().with("exp-vid-chk"), Sense::click());
            let inc_vid = s.suite.project().export.include_video;
            let vid_exp = s.suite.project().export.video_expanded;
            ui.painter().rect_filled(chk, 3.0, if inc_vid { LIT } else { SUNK });
            if inc_vid {
                ui.painter().text(chk.center(), Align2::CENTER_CENTER, ico::CHECK, icon(11.0), BG);
            }
            if chk_resp.clicked() {
                s.suite.project_mut().export.include_video = !inc_vid;
            }
            let exp_hit = ui.interact(Rect::from_min_max(pos2(chk.right() + 8.0, vh.top()), vh.max), ui.scope_id().with("exp-vid-fold"), Sense::click());
            ui.painter().text(pos2(chk.right() + 10.0, vh.center().y), Align2::LEFT_CENTER, "Video", sb(13.5), TEXT);
            ui.painter().text(pos2(chk.right() + 56.0, vh.center().y), Align2::LEFT_CENTER, if vid_exp { ico::UP } else { ico::DOWN }, icon(10.0), DIM);
            if exp_hit.clicked() {
                s.suite.project_mut().export.video_expanded = !vid_exp;
            }

            if s.suite.project().export.include_video && s.suite.project().export.video_expanded {
                // Resolution.
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Resolution", f(13.0), TEXT);
                let res_names: Vec<&str> = RESOLUTIONS.iter().map(|(n, ..)| *n).collect();
                if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-res", &res_names, s.suite.project().export.resolution) {
                    s.suite.project_mut().export.resolution = pick;
                    s.suite.project_mut().export.sync_preset_bitrate(src_size);
                }

                // Bit rate preset + tooltip.
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Bit rate", f(13.0), TEXT);
                let help_r = Rect::from_min_size(pos2(r.left() + 52.0, r.center().y - 9.0), vec2(18.0, 18.0));
                ui.painter().text(help_r.center(), Align2::CENTER_CENTER, ico::HELP, icon(12.0), DIM);
                ui.interact(help_r, ui.scope_id().with("exp-br-help"), Sense::hover())
                    .on_hover_text("Higher Kbps gives sharper video and larger files. CBR keeps a constant rate; VBR adapts to scene motion.");
                if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-br-preset", &BitratePreset::ALL, s.suite.project().export.bitrate_preset.index()) {
                    s.suite.project_mut().export.bitrate_preset = BitratePreset::from_index(pick);
                    s.suite.project_mut().export.sync_preset_bitrate(src_size);
                }

                // Numeric Kbps input.
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                let kbps_box = Rect::from_min_size(pos2(field_x(r), r.top()), vec2((field_w(r) - 46.0).max(90.0), 32.0));
                card(ui, kbps_box, SUNK);
                let mut te = ui.new_child(UiBuilder::new().max_rect(kbps_box.shrink2(vec2(10.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
                if te.add(TextEdit::singleline(&mut s.suite.project_mut().export.bitrate_kbps_text).hint_text("Bitrate Kbps").frame(Frame::NONE).desired_width(kbps_box.width() - 20.0).font(mono(13.0)).text_color(TEXT)).changed() {
                    s.suite.project_mut().export.bitrate_preset = BitratePreset::Custom;
                }
                ui.painter().text(pos2(kbps_box.right() + 10.0, r.center().y), Align2::LEFT_CENTER, "Kbps", f(12.5), DIM);

                // CBR / VBR radio buttons.
                for (mode, label) in [(RateControl::Cbr, "CBR (Static Bit Rate)"), (RateControl::Vbr, "VBR (Variable Bit Rate)")] {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                    let hit_r = Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 24.0));
                    let resp = ui.interact(hit_r, ui.scope_id().with(("exp-rc", label)), Sense::click());
                    let c = pos2(hit_r.left() + 8.0, hit_r.center().y);
                    let active = s.suite.project().export.rate_control == mode;
                    ui.painter().circle_stroke(c, 7.0, Stroke::new(1.5, if active { LIT } else { DIM }));
                    if active {
                        ui.painter().circle_filled(c, 3.5, LIT);
                    }
                    ui.painter().text(pos2(c.x + 14.0, c.y), Align2::LEFT_CENTER, label, f(12.5), TEXT);
                    if resp.clicked() {
                        s.suite.project_mut().export.rate_control = mode;
                    }
                }

                // Codec (from hardware-supported codecs on this PC).
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Codec", f(13.0), TEXT);
                let codec_names: Vec<&str> = s
                    .codecs
                    .iter()
                    .map(|c| match c {
                        Codec::H264 => "H.264",
                        Codec::Hevc => "HEVC",
                        Codec::Av1 => "AV1",
                    })
                    .collect();
                let cur_codec = s.suite.project().export.codec.min(codec_names.len().saturating_sub(1));
                if !codec_names.is_empty() {
                    if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-codec", &codec_names, cur_codec) {
                        s.suite.project_mut().export.codec = pick;
                    }
                }

                // Format (mp4, mov, png, jpg).
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Format", f(13.0), TEXT);
                let fmt_names: Vec<&str> = FORMATS.iter().map(|(n, _)| *n).collect();
                if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-fmt", &fmt_names, s.suite.project().export.format) {
                    s.suite.project_mut().export.format = pick;
                }

                // Frame rate.
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Frame rate", f(13.0), TEXT);
                let fps_names: Vec<&str> = FRAME_RATES.iter().map(|(n, _)| *n).collect();
                if let Some(pick) = dropdown(ui, Rect::from_min_size(pos2(field_x(r), r.top()), vec2(field_w(r), 32.0)), "exp-fps", &fps_names, s.suite.project().export.fps) {
                    s.suite.project_mut().export.fps = pick;
                    s.suite.project_mut().export.sync_preset_bitrate(src_size);
                }

                // Color space.
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Color space", f(13.0), DIM);
                ui.painter().text(pos2(field_x(r), r.center().y), Align2::LEFT_CENTER, "Rec. 709 SDR", f(13.0), DIM);
            } else if !s.suite.project().export.include_video {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, "Video disabled — timeline audio will export as 48 kHz stereo WAV.", f(12.0), DIM);
            }
        });
        fade_scroll(child.painter(), &faded, MODAL);

        // Footer: optional error message, progress bar or estimated size + Cancel / Export buttons.
        if let Some(err) = &s.suite.export_error {
            let err_r = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 64.0), pos2(inner.right(), inner.bottom() - 42.0));
            ui.painter().text(err_r.left_center(), Align2::LEFT_CENTER, elide(ui, err, f(12.0), err_r.width()), f(12.0), ACCENT);
        }
        let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 36.0), inner.max);
        ui.painter().hline(inner.x_range(), foot.top() - 6.0, Stroke::new(1.0, LINE));
        if let Some(prog) = s.suite.export_progress {
            let cancel_w = button_w(ui, "", "Cancel", false);
            let cancel_r = Rect::from_min_size(pos2(foot.right() - cancel_w, foot.top() + 2.0), vec2(cancel_w, 32.0));
            let bar_r = Rect::from_min_max(pos2(foot.left(), foot.center().y - 5.0), pos2(cancel_r.left() - 12.0, foot.center().y + 5.0));
            ui.painter().rect_filled(bar_r, 4.0, SUNK);
            ui.painter().rect_filled(Rect::from_min_size(bar_r.min, vec2(bar_r.width() * prog.clamp(0.0, 1.0), bar_r.height())), 4.0, LIT);
            ui.painter().text(pos2(bar_r.left(), bar_r.top() - 10.0), Align2::LEFT_CENTER, format!("Exporting {:.0}%", prog * 100.0), f(11.5), DIM);
            if button(ui, cancel_r, "exp-abort", "", "Cancel", false, Kind::Ghost).clicked() {
                s.actions.push(Action::CancelSuiteExport);
            }
        } else {
            let est_mb = (s.suite.project().export.bitrate_kbps(src_size) as f32 / 8.0) * s.suite.duration() / 1024.0;
            let est = if s.suite.project().export.format().is_image() {
                "Still image".to_owned()
            } else {
                format!("Est. {:.1} MB · {}", est_mb, clock(s.suite.duration()))
            };
            ui.painter().text(foot.left_center(), Align2::LEFT_CENTER, est, f(12.0), DIM);
            let exp_w = button_w(ui, ico::SAVE, "Export", false);
            let can_w = button_w(ui, "", "Cancel", false);
            let exp_r = Rect::from_min_size(pos2(foot.right() - exp_w, foot.top() + 2.0), vec2(exp_w, 32.0));
            let can_r = Rect::from_min_size(pos2(exp_r.left() - can_w - 6.0, foot.top() + 2.0), vec2(can_w, 32.0));
            if button(ui, can_r, "exp-cancel", "", "Cancel", false, Kind::Ghost).clicked() {
                s.suite.export_open = false;
            }
            if button(ui, exp_r, "exp-go", ico::SAVE, "Export", false, Kind::Plain).clicked() {
                s.suite.export_error = None;
                s.actions.push(Action::StartSuiteExport);
            }
        }
    });
}
