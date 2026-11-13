# Glassview design

Glassview is a Windows screen recorder and clipper written in Rust. It does three jobs:
record to a file, keep the last few minutes in memory and save clips from them, and
manage what was captured. This file says which modules do that and where the seams are.

Status: design only. The one thing built so far is the UI prototype in
`prototype-ui/`: the main window on a fake engine. The installer ships it for now.

## Terms

| Term | Meaning |
|---|---|
| Source | Something that can be captured: a display, a window or game, a capture card. |
| Frame | One captured picture, held as a GPU texture, with a timestamp. |
| Packet | A piece of encoded video or audio, with a timestamp and a keyframe flag. |
| Recording | Packets written to a file as they are produced. |
| Replay buffer | The newest packets, kept in memory for a fixed length of time. |
| Clip | A file made from part of the replay buffer. |
| Library | Every recording, clip and screenshot in the output folder. |

## The pipeline

```
Source ─► capture ─► scale + convert (GPU) ─► video encoder ─┐
                │                                            ├─► packets ─┬─► recording file
                └─► preview (small CPU copy) ─► UI           │            └─► replay buffer ─► clip file
Audio devices ─► audio capture + mix ─► audio encoder ───────┘
```

Two rules shape everything else:

1. **Frames stay on the GPU** from capture to encoder. The preview and screenshots are
   the only copies to system memory. Overhead while a game runs is the product.
2. **Encode once.** Recording and replay read the same packets. Saving a clip writes
   packets that already exist to a file: no second encode, no frame-rate hit, done in
   well under a second.

## Modules

Three modules, each with a small interface and a lot behind it.

### engine (crate `glassview-engine`)

Everything live: capture, encode, audio, the replay buffer, writing files. This is the
deep module. The UI, the hotkeys and the tests all use the same five calls.

```rust
impl Engine {
    pub fn start(settings: Settings, devices: Devices) -> Result<Engine, StartError>;
    pub fn sources(&self) -> Vec<Source>;        // what can be captured right now
    pub fn send(&self, command: Command);        // returns at once, never blocks
    pub fn snapshot(&self) -> Snapshot;          // cheap; call it every UI frame
    pub fn events(&self) -> Vec<Event>;          // drains what happened since the last call
}

pub enum Command {
    Select(SourceId),
    Apply(Settings),
    Record(bool),
    Replay(bool),
    SaveClip { last: Duration },
    Screenshot,
}
```

`Snapshot` is the state the UI draws: signal, recording time, replay length and memory,
per-stage timings, pacing, the newest preview frame. `Event` is what just happened:
`ClipSaved(path)`, `RecordingSaved(path)`, `Failed { command, reason }`.

What a caller must know beyond the types:

- A command never fails at the call. Its result arrives as an event.
- The engine keeps running when the window is hidden. Closing the window is not stopping.
- Dropping the engine finishes the open recording before it returns.
- If the replay buffer's memory budget is smaller than the requested length, the buffer
  is shorter than asked, and the snapshot says by how much.

What sits behind the interface: threads, the choice of capture method, recovery when the
GPU device is lost or the source resizes, colour conversion, the choice of encoder and
the fallback when one fails, audio and video on one clock, muxing, disk writes.

`Devices` is how the engine gets the outside world. `Devices::system()` is the real
hardware. `Devices::fake()` is a test pattern, a tone, an encoder that emits fixed-size
packets and an in-memory file store. The UI prototype's `fake.rs` is the first draft of
`Snapshot` and `Command`.

Internal seams, private to the engine:

| Seam | Adapters | Why it is a real seam |
|---|---|---|
| capture | Desktop Duplication, Windows Graphics Capture, capture card, test pattern | Four ways to get a frame; see decision 3. |
| video encoder | Media Foundation hardware encoder, software fallback, fake | Hardware differs per machine; tests need none. |
| audio input | WASAPI loopback, WASAPI microphone, tone | Two real kinds plus the test one. |
| file store | Disk, memory | Tests check what was written without touching disk. |

The replay buffer has no seam. It is plain in-memory logic:

```rust
impl ReplayBuffer {
    pub fn new(keep: Duration, budget_bytes: usize) -> Self;
    pub fn push(&mut self, packet: Packet);
    pub fn last(&self, span: Duration) -> impl Iterator<Item = &Packet>;
}
```

`last` always starts on a video keyframe at or before the requested point, with audio
cut to match. Old packets leave a whole group of pictures at a time. This is where a
clipper is right or wrong, and it can be tested with made-up packets and no hardware.

### library (crate `glassview-library`)

Files at rest: list, trim, delete.

```rust
impl Library {
    pub fn open(folder: &Path) -> Result<Library, OpenError>;
    pub fn items(&self) -> Vec<Item>;                                            // newest first
    pub fn trim(&self, id: ItemId, keep: Range<Duration>) -> Result<ItemId, TrimError>;
    pub fn delete(&self, id: ItemId) -> Result<(), DeleteError>;                 // to the recycle bin
    pub fn thumbnail(&self, id: ItemId) -> Option<Image>;
}
```

Behind it: scanning and watching the folder, reading length and codec from the files
themselves, a thumbnail cache, and trimming by copying packets (the cut snaps to a
keyframe, so there is no re-encode).

There is no database. The folder is the truth, so moving or deleting files in Explorer
cannot put the library out of step. The engine and the library never call each other:
the engine writes files into the folder and the library notices them.

### app (crate `glassview`, the binary)

The egui window, the tray icon, global hotkeys, and loading and saving `Settings`.
Hotkeys are a table from key to `Command`. A preset is a named `Settings`. The app holds
no capture logic. If it does, that logic belongs in the engine.

## Testing

The interface is the test surface.

- **Engine**: `Engine::start(settings, Devices::fake())`, send commands, assert on
  events and on the bytes in the memory file store. Example: record for two seconds,
  expect 120 frames in the file; save the last ten seconds, expect the clip to start on
  a keyframe.
- **Replay buffer**: unit tests with made-up packets.
- **Library**: a temporary folder with a few small real files.
- **UI**: `egui_kittest` drives the real UI over a fake-device engine. The prototype
  already renders this way (`cargo test -p prototype-ui` writes `target/shots/*.png`).
- **Real adapters** (Desktop Duplication, hardware encoders, WASAPI): a short smoke
  test each, run on real hardware. They are thin on purpose.

## Decisions

1. **GPU path end to end.** Direct3D 11 textures from capture to encoder.
2. **Encode once, fan out packets.** Stated above.
3. **Two capture methods from the start.** Desktop Duplication for displays, Windows
   Graphics Capture for windows and games. On Windows 10, Graphics Capture draws a
   yellow border around what it captures, and the switch that removes it needs build
   20348 or later. Desktop Duplication has no border.
4. **Media Foundation hardware encoders first.** One code path reaches NVIDIA, AMD and
   Intel encoders, it ships with Windows, and there is no codec library to bundle or
   license. It exposes fewer tuning options than the vendor SDKs. If that hurts, a
   direct NVENC adapter goes behind the same seam. Unproven: needs a spike before the
   engine is built on it.
5. **Fragmented MP4 for recordings**, so a crash or power cut leaves a playable file.
6. **One clock.** Every frame and audio chunk is stamped from the same performance
   counter, so sync is arithmetic.
7. **The engine runs in the app's process**, on its own threads. Its interface is
   already messages in and state out, so it can move to its own process later (a UI
   crash then cannot end a recording) without changing the UI.
8. **egui for the UI.** The preview, timeline and gauges are custom drawing, which egui
   makes direct. MIT licensed. It repaints the whole window on every change, so the app
   must not repaint while hidden.

## Look
 main window is the **Studio** layout: preview and a strip of instrument tiles on left, settings or recent clips on the right, actions along the top. The owner it on 2026-11-14 out of three prototype variants. The other two (a clips-first and a hotkey Overlay) and the switcher between them are on branch
`prototype/ui-variants`.

Two references from the owner, both kept in `reference/`:

- `layout.png` is where things go: preview on the left, a strip of read-outs under it,
  settings on the right, actions along the top.
- `look.mp4` is how things look: an instrument panel. Where the two disagree on
  appearance, the video wins.

The rules taken from the video, as built in `prototype-ui/src/kit.rs`:

- Flat charcoal **tiles** on a near-black page, 3 px apart, 5 px corners, no borders.
  A tile has its name top left and a small grey note (a unit, a time span) top right.
- **One colour.** Red-orange means live, recording or selected. Everything else is
  white and grey. No green, no second accent.
- The tile you are operating gets a 1 px red outline.
- Read-outs are **dot-matrix digits**. Labels are plain sans.
- A value that slides is a **knob**: dot ring, red tick at the value. A value over
  time is a **white line chart** with a faint fill, its range at the right.
- Things you type or drag in sit in darker wells.
- The logo is the owner's lens (`crates/app/assets/logo.png`, 1024 px; the icon is built
  from the same set). It is the one place with a full spectrum.

Colours were sampled from the video: page `#111111`, tile `#2F2F2F`, well `#1E1E1E`,
accent `#ED3A0C`.

## Not designed yet

- **Several sources in one picture** (OBS scenes): a compositing stage between capture
  and encoder, inside the engine.
- **Streaming**: one more consumer of packets, beside recording and replay.
- **Overlay drawn inside a fullscreen game**, HDR recording, webcam.

## Layout

```
Glassview/
  crates/engine/     glassview-engine      planned
  crates/library/    glassview-library     planned
  crates/app/        glassview (binary)    planned
  prototype-ui/      the Studio window on a fake engine; becomes crates/app
  reference/         the owner's two design references
  installer/         Inno Setup script
  installers/        one installer per feature or bugfix (see CLAUDE.md)
```

## Order of work

1. Display capture to encoder to MP4, behind `Engine`, with fake-device tests. This is
   also the spike for decision 4.
2. Replay buffer and `SaveClip`.
3. Audio: system and microphone, in sync.
4. The real UI: the Studio window from `prototype-ui`, moved onto the engine.
5. Library and trimmer.
6. Window and game capture, hotkeys, tray.
