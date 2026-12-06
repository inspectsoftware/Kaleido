# Kaleido design

Kaleido is a Windows screen recorder and clipper written in Rust. It does three jobs:
record to a file, keep the last few minutes in memory and save clips from them, and
manage what was captured. This file says which modules do that, where the seams are,
and what is built so far.

## Terms

| Term | Meaning |
|---|---|
| Source | Something that can be captured: a display, a part of one, a window. One is the main source; up to four more can be recorded beside it. |
| Frame | One captured picture, held as a GPU texture. |
| Packet | A piece of encoded video or audio, with a timestamp and a keyframe flag. |
| Recording | Packets written to a file as they are produced. |
| Replay buffer | The newest packets, kept in memory for a fixed length of time. |
| Clip | A file made from part of the replay buffer. |

## The pipeline

```
Display ─► capture ─► scale + convert (GPU) ─► H.264 / HEVC / AV1 encoder ─┐
                │                                                          ├─► packets ─┬─► recording file
                └─► preview (small CPU copy) ─► window                     │            └─► replay buffer ─► clip file
System sound + microphone ─► mix ─► AAC encoder ───────────────────────────┘
```

Two rules shape everything else:

1. **Frames stay on the GPU** from capture to encoder. The preview and screenshots are
   the only copies to system memory. Overhead while a game runs is the product.
2. **Encode once.** Recording and replay read the same packets. Saving a clip writes
   packets that already exist to a file: no second encode, no frame-rate hit.

With extra sources (`Settings::extra_sources`, at most four in the window), each one
is a second, smaller copy of the top row, on a thread of its own:

```
Main source ─► capture ─► convert ─► encoder ─┬─► recording, replay, stream
                                              │
Sound ─► mix ─► AAC ──────────────────────────┤  (the same sound packets)
                                              │
Display 2 ─► capture ─► convert ─► encoder ───┴─► its own recording and replay buffer
Discord window ─► capture ─► convert ─► encoder ─► its own recording and replay buffer
```

Each is still encoded once, on the GPU that drives it; sound is captured and encoded
once, and its packets go into every source's files.

## Modules

### engine (`crates/engine`, built)

Everything live. The window, the hotkeys and the tests all use the same calls:

```rust
pub fn sources() -> Vec<Source>;                 // what can be captured right now

impl Engine {
    pub fn start(settings: Settings) -> Engine;
    pub fn send(&self, command: Command);        // returns at once, never blocks
    pub fn snapshot(&self) -> Snapshot;          // cheap; call it every frame
    pub fn events(&self) -> Vec<Event>;          // what happened since the last call
    pub fn preview(&self) -> Option<Arc<Preview>>;
}

pub enum Command { Apply(Settings), Record(bool), SaveClip { last: Duration }, Screenshot }
pub enum Event { RecordingSaved(PathBuf), ClipSaved(PathBuf), AlsoSaved(PathBuf), ScreenshotSaved(PathBuf), Failed(String) }
```

What a caller must know beyond the types:

- A command never fails at the call. Its result arrives as an event.
- The engine keeps running when the window is hidden. It makes preview pictures only
  while someone keeps asking for them.
- Changing the source, size, frame rate, quality or audio bit rate while a recording
  runs takes effect when that recording stops.
- A recording starts up to two seconds before the click: it begins at the newest
  keyframe in the replay buffer, so there is nothing to wait for.
- A clip is never shorter than asked. It starts on the keyframe at or before the
  point asked for.
- If capture cannot run (the display changed mode, a protected screen is showing, no
  hardware encoder), `Snapshot::problem` says why and the engine keeps retrying. An
  open recording is completed first.
- Protected video (DRM) is black in the picture where Windows blacks it out, and
  `Snapshot::protected` names the program most likely showing it. Nothing stops,
  starts again or loses the replay buffer over it, and nothing tries to get round it.
- Dropping the engine completes the open recording before it returns.
- Extra sources record and keep instant replay beside the main one. Record starts a
  file for every source, and a clip saves the same moments of every source, each
  file under the main one's name and time stamp with its source's name after it
  ("Starfall Clip 2026-11-14 20-15-02 · Discord.mp4"), so a save's files sort
  together. The main file's event is `RecordingSaved` or `ClipSaved`; each extra
  file's is `AlsoSaved`, so a window says "Clip saved" and beeps once per save.
  `Snapshot::extras` says how each one is doing, and why one is not recorded.

Inside, one thread runs the loop: wait for the frame's moment, take the newest desktop
image, draw the cursor, convert, hand to the encoder, route packets. Sound is captured
on a second thread. Every file is written on a thread of its own, so the disk never
holds up capture.

| Part | File | Notes |
|---|---|---|
| Pointer | `pointer.rs` | The mouse pointer and click rings, drawn onto the frame on the GPU. The pointer's picture is read from Windows once per shape, with its see-through and its inverting pixels. |
| Cameras & PiP | `camera.rs` | Enumerates webcams and UVC capture cards via Media Foundation without activating them (`cameras()`), captures live RGB32 frames on a reader thread (`CameraFeed`), and draws an optional GPU picture-in-picture overlay (`PipDrawer`) with rounded/circle SDF masks, mirroring and green-screen chroma key. |
| Capture | `capture.rs` | A display (Desktop Duplication, using `DuplicateOutput1` on HDR displays), one window (Windows Graphics Capture), or a camera/capture card (`CameraFeed`). All end in upright BGRA8 (and optional 10-bit BT.2020 PQ `hdr_frame` on HDR displays). |
| HDR & rotation | `hdr.rs` | Detects Windows HDR10 displays (`IDXGIOutput6`) and SDR content brightness (`DISPLAYCONFIG_SDR_WHITE_LEVEL`), swaps portrait/rotated monitor dimensions, and runs GPU HLSL shaders (`SurfacePass`) for rotation, scRGB-to-SDR tone-mapping, scRGB-to-HDR10 PQ encoding, and transparent window backdrop compositing (black or chroma green). |
| OCR | `ocr.rs` | On-device optical character recognition via Windows' built-in WinRT `OcrEngine` for drag-to-copy screen text (`Command::OcrRegion`) and saved screenshots (`recognize_file`). |
| Convert | `convert.rs` | Direct3D 11 video processor: BGRA to NV12 for the encoder, and a small RGB copy for the preview. It can take just a part of the source, which is how a part of a display is captured: capture itself still takes the whole display. |
| GPU downscaler | `scaler.rs` | Separable two-pass D3D11 HLSL `GpuScaler` supporting Catmull-Rom Bicubic (4-tap) and Lanczos-3 (6-tap) downscaling on 8-bit BGRA and 10-bit HDR10 surfaces before NV12/P010 conversion. |
| Video encoder | `encode.rs` | Media Foundation hardware H.264, HEVC or AV1. Tries each hardware encoder until one accepts the capture device. A thread of its own answers the encoder the moment it asks for a frame or has a packet; polling it from the capture loop capped the frame rate near 105 fps. An encoder that is let go of drains first, for half a second at most: NVIDIA's runs the frames still queued on Media Foundation's work queue after it is shut down, and once it has been released that is an access violation (it ended the app when a stream ended, because the stream's own H.264 encoder goes then). |
| Sound | `audio.rs` | WASAPI loopback and microphone at 48 kHz stereo, Microsoft AAC encoder or uncompressed 16-bit PCM (`sowt`). One mixed track, or several: the mix, every other program, the microphone, and one per group of programs (voice chat, music); or the mix, the microphone and a fixed number of program tracks. Each program is captured on its own with process loopback and sorted by name, or takes the first free program track when it is first heard above -60 dB, and keeps it while the sound thread runs (`Slots`, plain logic, unit tested): a file's tracks are fixed when it starts, and the replay buffer spans many files. A program left out is in no track; while one plays, system sound is put together from the other programs, because Windows' loopback holds it too. Where two captured programs are parent and child, only the child's capture is used. |
| Microphone treatment | `voice.rs` | Talk key, delay, spectral noise suppression (257 bands) or RNNoise neural denoising (`nnnoiseless`), a three-band tone control, noise gate, compressor, limiter, voice-spike auto-bookmark detector (`SpikeDetector`), and smooth sidechain voice auto-ducker (`Ducker`): plain arithmetic on samples, unit tested. Runs in the sound thread on the microphone alone, before the mix. |
| VST3 plugin host | `vst3.rs` | Scans `%CommonProgramFiles%\VST3` and `%LOCALAPPDATA%\Programs\Common\VST3` for single-file `.vst3` modules and `.vst3\Contents\x86_64-win` bundles (`vst3_plugins`, unit tested), and loads an optional stereo 32-bit float `IAudioProcessor` on the microphone chain via Win32 `LoadLibraryW`/`GetProcAddress`. |
| Replay buffer | `replay.rs` | Plain logic, unit tested. Drops whole groups of pictures; honours a budget. A buffer expected to weigh over 1 GB keeps its packets in 10-second files under `%TEMP%\Kaleido`; a file deletes itself when its last packet is dropped, so a clip being written keeps the files it needs. |
| Recording writer | `fmp4.rs`, `mkv.rs` | Our own fragmented MP4 / QuickTime MOV (`qt  ` brand) writer (`fmp4.rs`) and pure-Rust crash-safe EBML/Matroska writer (`mkv.rs`) sharing a unified `Writer` enum. Supports H.264/HEVC/AV1, HDR10 metadata, AAC (`mp4a`/`A_AAC`) and lossless 16-bit 48 kHz PCM (`sowt`/`A_PCM/INT/LIT`), named audio tracks, embedded chapters (`udta/chpl` & Matroska `Chapters`), and seamless keyframe-aligned recording segmentation. |
| Clip writer | `mux.rs` | Media Foundation sink writer, copying packets into a plain MP4 in one go. |
| The loop | `pipeline.rs` | Commands, pacing, routing, statistics. The one clock every source and the sound are timed from. Names the files of one save (`group`, unit tested). |
| Extra sources | `extra.rs` | A source recorded beside the main one, on a thread of its own: capture on the GPU that drives it, convert, its own hardware encoder, replay buffer and recording; the pointer drawn, nothing else. The engine loop hands it the main source's sound packets each frame and tells it to record, pause, bookmark and save a clip from a given moment (`replay::clip_from`, unit tested: so far back from the end of the buffer that is furthest behind that no file is shorter than asked). It asks for an encoder only once the main source has one, and gives its own back when the main source cannot get one (`Shared::yield_encoders`); a refused one says so in its state and asks again every ten seconds. |
| Desktop | `desktop.rs` | The program in front and its window, names fit for files, PNG and JPEG writing (Windows' codecs), thumbnails. Which program is showing protected video: a browser or player in front, else the topmost one on screen, else the program in front (`protected_by`, unit tested), looked up on a thread of its own each time the masking starts. |
| Reading back | `reader.rs` | `Viewer`: one picture of a saved video at a time, decoded by Windows. `trim`: a part of a video copied into a new file packet by packet, every track, from the keyframe at or before the start. |
| GIF | `gif.rs` | A part of a saved video as an animated GIF: our own writer (a fixed table of 252 colours, an ordered dither, LZW), fed by `Viewer`. |
| WebM export | `webm.rs` | Exports a trim selection as an AV1 WebM (`DocType = "webm"`, `V_AV1`) using the hardware AV1 encoder and `mkv::Mkv::create_webm`. |
| Live stream | `rtmp.rs`, `tls.rs`, `ts.rs`, `srt.rs` | RTMP, Windows Schannel encrypted RTMPS, and pure-Rust SRT v1.4/1.5 UDP Caller (`srt://`, MPEG-TS PAT/PMT/PCR/H.264/AAC-ADTS, HSv5 handshake, NAK retransmission ring) streaming on dedicated threads, with multistream fan-out (`Vec<LiveOut>` sharing one encode), configurable broadcast delay (`DelayQueue`), dynamic `ICodecAPI` adaptive bitrate (`BitrateAdapter`), automatic reconnection, and VOD-safe app exclusions (`mute_apps`). |
| Virtual camera | `vcam.rs` | Dynamically probes Windows 11 `mfsensorgroup.dll` (`MFCreateVirtualCamera`) so Windows 10 starts cleanly, reporting explicit status when an elevated FrameServer media source driver is not registered. |
| Stage | `stage.rs` | The output window, "Kaleido Output", for Discord's screen share to pick up. The engine loop owns the window, so it outlives a pipeline and a share goes on when capture starts again; each pipeline draws into it with a flip-model swap chain on the capture device, through the video processor, letterboxed to the window's size. Or, with listed programs, a feed of its own (`StageFeed`, its own thread and device) captures the window of the listed program in front, looked for ten times a second; another program in front leaves the last listed one on show, so a browser is never shared by accident. A pick (`Command::StageShow(StagePick)`) shows something else whatever is in front: a program (listed or not, by its window nearest the front), a window, a display, or two of them side by side; `StagePick::Front` hands back to the program in front. What is wanted is looked for at the same pace (`wanted`, unit tested): a part already on show stays, a program's window stays its while it is open, and two windows of one program can stand side by side. Two parts are captured on one device, on the graphics card of the first display among them (Desktop Duplication takes no other); a display that Duplication refuses (the main source already duplicates it, or it is on another card) is captured with Windows Graphics Capture instead. Each is converted into its own half of the back buffer (`places`, unit tested; `Converter::place_in` limits a converter to its half, so the second does not paint over the first) and fitted there with black bars; alerts are laid over the whole. What cannot be captured is said once and not tried again for five seconds. A minimised window gives no pictures, so a pinned program that is minimised is not found. Present never waits: a picture the window is not ready for is left out. No minimise or close button, because a minimised window gives Discord nothing. Discord does not list windows of a process running as administrator. |
| Output sound | `stage_sound.rs` | What Discord hears when it shares the output window with sound. Discord takes a shared window's sound from the program that owns it, so Kaleido plays it: the program on show and the programs the user lists, each captured with process loopback, on an output the user does not listen to, so it is not heard twice. |
| Alerts | `alert.rs` | A picture, animated GIF, or MP4/MOV/WebM video stinger at a hotkey, laid over the frame on the GPU right after the pointer, with optional green-screen chroma key removal and spill suppression. Images/GIFs decode via WIC; video stingers decode via Media Foundation `IMFSourceReader` (capped at 1080 px and 300 frames). |
| GPU text & privacy | `overlay_gfx.rs` | Cached D3D11 text-pill overlay (`BannerDrawer`), Privacy Shield app matcher (`is_private_app`), and non-intrusive `GetAsyncKeyState` keystroke overlay tracker (`KeystrokeTracker`, paused whenever Privacy Shield is active). |
| Scenes & browser sources | `scene.rs`, `browser.rs` | Multi-layer GPU scene compositor (`SceneCompositor`) supporting MainCapture, Color, Image, Text, and headless Microsoft Edge Web/HTML layers (`WebSource`) with GPU Cut/Fade/Slide/Wipe transitions and zero-overhead passthrough for default scenes. |
| Cursor telemetry | `telemetry.rs` | Optional deduplicated normalized cursor & mouse-click recorder (`Telemetry`), writing `<video>.cursor.json` sidecars beside saved recordings and clips. |
| Sounds | `sound.rs` | A sound at a hotkey (`Command::Sound`: WAV, MP3, M4A, whatever Windows decodes), mixed into what is recorded and never played: nothing in Kaleido opens an output device for it, so the user does not hear it and whoever watches the recording does. The file is decoded on a thread of its own by Media Foundation's source reader to 48 kHz stereo (Windows resamples; where it will not, `fit` does by straight lines), at most a minute of it, and left on a `Deck` that outlives pipelines. The sound thread takes it up and lays it on its own timeline at the moment it was asked for, or at the first frame not yet mixed when decoding took longer (`Player`, plain logic, unit tested). It goes into the mix, and with separate tracks also into the system sound track ("System sound", "Games and other programs"), where it would be had it been played out loud like any program's sound; it has no track of its own, so a file's tracks stay what the layout says, and with tracks per program it is in the mix only. One plays at a time: a new one cuts the one playing short, so hotkeys pressed in a hurry never stack loud sounds onto the mix. Asked for while nothing is encoded, it is refused with a message: there is nothing to play it into. |
| Probe | `probe.rs` | What a saved file holds: length, picture size, frame rate, codec, audio tracks and track names for MP4, MOV, MKV, and WebM (plus Matroska `Chapters` bookmark extraction). No decoder needed. |
| Playback | `playback.rs` | In-app video and synchronized WASAPI audio playback (`MediaPlayer`) for the Library and Trim view, with selectable audio track soloing accounting for Media Foundation's fragmented-MP4 stream ordering. |
| Shrink | `shrink.rs` | Target-size GPU re-encoding (`shrink_plan`, `shrink_video`) via `Viewer` + `OfflineVideo` for 1-click 10 MB / 25 MB / 50 MB Discord sharing. |
| Offline writer | `offline.rs` | Internal `OfflineVideo` GPU hardware encoder used by `shrink.rs` to re-encode clips into compact MP4 files without holding all frames in memory. |

Not built: a `Devices` seam with fake capture and a fake encoder. The two capture
methods live inside `Capture` itself, which keeps one interface (`poll`,
`compose`, `frame`); a trait would only earn its place with a fake for tests, and
the tests that matter here run on the real display.

### app (`crates/app`, built)

The egui window, the settings pages, global hotkeys, and loading and saving settings.
It holds no capture logic. `state.rs` is plain data: the window draws it and queues
actions, and `main.rs` carries them out on the engine. That keeps drawing testable
without hardware.

A background thread owns the tray icon, the hotkeys and the save sound, so all three
work while the window is hidden, minimised or behind a game. Closing the window hides
it to the tray; Quit is in the tray menu. Only one Kaleido runs: starting it again
brings the first one's window up. `KALEIDO_DATA=<folder>` moves its settings and
default output there, which is how test runs stay out of the user's own files.

A crash leaves evidence in `crash.log` beside the settings (`%APPDATA%\Kaleido`, or the
`KALEIDO_DATA` folder): `crash.rs` appends the message of a panic on any thread, or the
code of a fault that ends the process (an access violation in a driver), each with the
thread's stack as module+offset.

The default hotkeys are Alt + one key (Alt + R records, Alt + C saves a clip, Alt + 1 to 4 pick the output window's programs), so they need no F row, and none holds Shift, which with Alt switches the keyboard language. `settings::OLD_KEYS` lists the F-key defaults before 0.26: a settings file holding one unchanged takes today's.

The Settings page (`settings.rs`) lists its sections on the left, each with what it is set
to now: Instant replay, Recording, Picture, Capture, Sound, Hotkeys, Scenes, Stream,
Alerts, Profiles, Privacy, Output window, Files and Control API. The one picked is a
sheet in the middle: its settings in rows (title and what it does on the left, the
control on the right), groups under headings, Reset this page, and for instant replay
and recording a note of what they make ("Alt + C saves a 2:00 clip of about 300 MB"),
from the rate instant replay is really writing, else the bit rate set, else what the
quality makes at that size. On the right the Profiles tray (each profile, the one in
use, the programs that pick it, four rows at most with more scrolling inside, these
settings saved as a new one) and the Hotkeys
tray (every hotkey as keys; a click, then the new keys). The settings themselves stay
in `settings::PAGES`, by page and group, which the Studio's tiles also show;
`settings::SECTIONS` says which groups each section shows, and every group is in one.

**Every control in the window works.** A setting that is not implemented yet is not
shown.

The window has five pages, `state::Page`: Home, Studio, Live, Library and Settings. It
opens on Home. `main::draw` lays every page out the same way (`layout.rs`): the top
bar along the top (`chrome.rs`), the page's body under it in three columns
(`layout::Body`: 300 points, the rest, 300), each a column of cards in one bento grid,
10 points apart and 10 from the window's sides and bottom, starting under the 44 point
top bar.
Each page's body is one function in its own module, `show(ui, body, state)`:
`home.rs`, `wall.rs` (Studio), `live.rs`, `library.rs` and `settings.rs`, built to
variant F and drawn in Kaleido Suite's look.

Home (`home.rs`) is a bento grid. The top bar carries "Home" and
one sentence of what is happening now (`home::now`: what replay keeps, what is
recorded, where it is live and on which scene). On the left, "Running now": instant
replay (its toggle, `replay.on`), recording and live (their red times; live names its
places from `State::stream_to` and the rate it sends), the profile (what picked it,
from the per-game rules; Change opens the same menu as the top bar's) and the privacy
shield (its toggle, `privacy.on`), then the performance strip, from the same numbers
as the corner stats. Under it, "Storage and settings": the folder, the library's files
and size, free space, the clean-up limit and the hotkeys (each opening its Settings
page), starting with Windows (`app.startup`), and the version with Check
(`Action::CheckUpdate`, a manual updater check) or Update when a newer one is known.
In the centre, the one card that glows teal: what Kaleido is doing in a few big words
("Ready to clip.", "Recording Display 1."), the save-clip hotkey, what is captured, the
time instant replay keeps large behind them, the white Open Studio and Record. Home
never shows the live picture: captured from the display it would hold Kaleido's own
window, a mirror inside a mirror. Under it a card for each kind of file with its count
and size, each opening the library; under those "Recent captures", the newest files as
cards as wide as fit at 190 points or more, with their thumbnail, name, age, kind,
length and size, in as many rows as fit whole (thumbnails shrink to fit one); a click
opens one in the library, "All" the library. On the right, "New in" the version's major and minor, `home::NEW`, each
opening its page.
The overlay's Gallery and Settings, the tray menu's Library and starting Kaleido
again open their page through `Shared::show_view` (`Page::of_view`).

The control bar under every page and the small window it popped out into are gone
(0.36): what they did is in the overlay (below), which shows over the game itself. Saving
a clip and a bookmark are the overlay's, the hotkeys' and the tray menu's; going live is
also on the Live page, by the program's title. In the
top cluster, the shield turns the privacy shield (`privacy.on`) on and off, "Discord
sees" names what the output window shows and opens the switcher (`Shared::choose_asked`),
and the profile menu loads a profile or opens the Profiles section of Settings.

**Studio** (`wall.rs`) is where the program is built and watched. Down the left: the
scenes (four rows at most, more scroll inside the tray so the trays under it keep
their rows; a click puts one on air, `Action::SwitchScene`; + opens the Scenes page,
where a new one is named; the transition and its length, `scene.transition` and
`scene.duration`), the layers of the scene on air, bottom first (the eye shows or
hides one; its menu moves or removes it; "Add a source" adds the capture, a colour
or a picture, and sends text and web pages to the Scenes page, where they are typed),
and the sound: instant replay's tracks as `audio.tracks` lays them out, each with
its loudness, its level as a white tick dragged along the bar (the gain knobs for
the mix and the microphone, `State::app_gains` for a program) and its mute (for the
mix `audio.system` and `rec.system` together, for the microphone `audio.mic` and
`rec.mic`: a muted track is silent in instant replay, on the stream and in recordings
alike, and shows muted only while it is off in all of them; for a program its gain at
nothing); the Live page's grid sets each place apart. The note opens the
tracks setting. In the centre: the scene's name and where the program is kept, the
program, the dashed outlines of the scene's layers and of where alerts
show (`alert.place`, `alert.size`), and quiet tags for recording, a replay peek (a
click goes back to live), Windows hiding the screen, the shield, protected video,
going live and the sources recorded beside it. Under it, the tools: what is captured
(`studio::choices`, a menu), marking a part of a display, the pointer, clicks and keys
drawn in (`video.cursor`, `video.clicks`, `video.keys`) and `video.resize`. Under
them, the microphone's chain as an ordered list with no wires, in the order the sound
takes: the device (open, its key, delay, which microphone), noise removal and the gate,
the EQ, even out and never clip (and bookmarking shouts), the VST3 plugin when one is
chosen, and the Mic track (its level, ducking, monitoring). A click on a step shows its
controls on the right (`State::open`); Talk, Gate and Monitor are chips under them,
Edit opens the Sound page and + Plugin picks a plugin. Down the right: instant replay
(on and off, what it keeps and its ticks, Keep, what the clip key saves, Peek, the save sound, what
happens after a save; its … menu changes its picture a click at a time), recording
(its time, pause and stop or record, what it records, its picture as a grid of cells
and chips, each a menu of its setting; its … menu the countdown and starting by
itself) and screenshots (PNG or JPEG, the three kinds with their keys, and the last
one, which opens in the library, with Copy text, which reads its text). Instant
replay's ticks, there and in the overlay, are one row of
equal segments laid out by the row's width alone (`chrome::ticks`): as replay fills,
only their colour changes, the segment it ends in lit part way, and the words beside
them keep room for the most they say, so nothing moves as the seconds pass. They take a click or
a drag (`chrome::replay_ticks`): the moment under the pointer, of what is kept, is
decoded (`Action::PreviewReplay`, at most four times a second while dragging) and
shown in place of the program, as Peek shows the moment halfway back (at most 15
seconds); the replay tag over the picture goes back to live.

Instant replay's and recording's … menus also open a panel over the picture that
picks under "Also captured" up to four sources to record beside the main one
(`State::extras`, `state::EXTRAS`): displays and open windows from
`kaleido_engine::sources()`, not the main source, each with a size below its own and
a frame rate up to its display's own (more would only repeat pictures and spend an
encoder). The program has a quiet tag for each, which says when one is not recorded;
a click on it opens the panel.

What the old wall's tiles held that Studio does not show lives elsewhere: the files in
Library, the performance on Home, the hotkeys on the Hotkeys page, the
alerts on Live and the Alerts page, the output window for Discord in the top cluster
and on the Output page.

**Live** (`live.rs`) is for while on air. Down the left: the scenes (a click puts one
on air), the alerts set up (each with its key, kind and file; a click shows it or
plays it in the video now, `Action::TryAlert`, `Action::TrySound`) and what goes on
while live: recording (a click starts or stops it), instant replay, the stream's own
size, frame rate and bit rate (menus), its encoder, the programs kept off the stream
and the talk key. In the centre: the program, its live tag and how many sites it goes
to, and where the sound goes as a grid with no wires: the mix, the microphone and each
program the engine hears down, Recording, Clips and Stream across, a filled dot where
it goes and a hollow one where it is kept out, with the reason. A click changes the
real setting: `rec.system`, `rec.mic` for recordings, `audio.system`, `audio.mic` for
clips and the stream (which takes instant replay's sound), `apps.leave` for a program
in recordings and clips, `apps.stream.mute` for a program on the stream. Down the
right: how long the stream has been on and what it sends, the destinations (the one
set on the Stream page, then each extra one, with its state, rate and a switch that
turns it off by writing a `#` before it in `stream.extra`, which `parse_extra_destinations`
leaves out), and the health: the upload as the stream's rate times the destinations
on, the pictures skipped, adaptive bit rate (`stream.adapt`) and the delay
(`stream.delay`). Kaleido does not read how many people watch: the services do not
tell it.

The mark on screen (`mark.rs`) is a small window of the background thread's: above
everything, let through for clicks, and kept out of capture by Windows
(`WDA_EXCLUDEFROMCAPTURE`, Windows 10 version 2004 and later; on an older Windows
no mark is shown, because it would be recorded).

The overlay (`overlay.rs`, hotkey Alt + X by default; before 0.36 Alt + Z, which the
window screenshot took in a swap, `settings::OLD_KEYS`) is Kaleido's own Alt + Z:
trays round the edges of the display in front, laid out as the owner drew it (variant A
of `prototype/overlay`, chosen 2026-12-01), the game seen through the middle under a
light dim. A status line at the top centre says what is captured and what is running,
and under it how to leave. At the top left, recording (start or stop, pause, its time);
at the top right, screenshots (the display, the window in front, a part dragged out,
text copied); under them going live (or "Set a stream key", which opens the Stream
settings) and the scenes to put on air; at the bottom right the output window for
Discord (on and off, its programs, Follow me, "Choose what Discord sees", which opens
the switcher, below); at the bottom left the microphone, a bookmark, the library and
the settings; and along the bottom instant replay: on and off, what it keeps, its
ticks and Save clip. The clip is as long as the clip hotkey saves; a click or a drag
along the ticks moves where it starts (`chrome::moment_back`), and Save clip says how
long it is. Trays are the kit's (`kit::Head`), lifted off the game by a shadow; rows
and buttons are 40 points tall, for a pointer moved in a hurry. A display with less
room than `overlay::LEAST` draws it all at a smaller scale.
Esc, the hotkey again or a click on the game or another window puts it away. It is a
window of the background thread's, so it works with the main window in the tray, and it is
kept out of capture like the mark: never in a recording, the replay buffer or the
output window. It takes the keyboard while open and hands it back to the game.

- How it is drawn: `overlay::draw` lays it out with egui from plain data (`View`),
  in the kit's tiles, and returns what was clicked. A `Painter` runs egui for it on
  its own `Context`, `raster.rs` paints egui's triangles into pixels on the CPU,
  and `UpdateLayeredWindow` shows them with their own see-through corners. Not a
  second eframe viewport: eframe runs no egui pass for a hidden main window, so a
  viewport would depend on drawing the whole studio unseen while in the tray, and
  eframe does not hand out the window to be kept out of capture. Not a second GPU
  device either: the CPU takes nothing from the GPU the game is using, and the
  panel is painted only when what it shows changes (the time, once a second) or
  the pointer moves on it. The same pixels are painted off screen in a test.
- A click that makes a file (record, clip, screenshot, bookmark) puts the overlay
  away first: files are named after the program in front, which must be the game.
  Switches (pause, replay, microphone, the output window's program, the scene, going
  live) leave it open. Going live and the scene are the window's, which keeps the stream
  settings and the scenes: the overlay asks through the same `Shared::stream_toggle`
  and `Shared::switch_scene` the remote API uses, and the window shares the scenes'
  names and whether a stream key is set (`Shared::scenes`, `Shared::stream_ready`).
  Replay and the microphone are settings, which the window owns: the overlay
  queues the flip (`Shared::switches`) and the window carries it out in `logic`,
  which eframe runs while the window is hidden.
- Exclusive fullscreen: nothing can be shown over a game that owns the display
  without reaching into the game, which the project rules forbid. When Windows
  reports one (`SHQueryUserNotificationState`), the overlay does not open, since
  taking the keyboard would knock the game out of fullscreen, and says why.
  Borderless and windowed games are covered like any window.
- The program the output window is showing is as last asked for by a hotkey, the
  overlay or the switcher: the engine does not report it.

The switcher (`switcher.rs`, `hook.rs`) is Alt + Tab for the output window: hold
Win + Alt (the user's to change: Win + Alt, Win, Alt, Ctrl, Ctrl + Alt, Shift) and press O or P (any
letter, digit or function key), and a row of tiles comes up over the display in
front: the program in front, what is recorded, every window that can be shown
(`kaleido_engine::open_windows`, front to back, which is most recently used
first), every display, the pairs used last (four, kept in the settings file by
their programs: a window's handle means nothing after it closes) and Screen 1 +
Screen 2. O and P move the selection, round from end to end; letting go of the
modifier shows the one selected; Esc closes. A click on a tile shows it at once;
a click on the + of a tile and then on another tile shows the two side by side,
the first on the left. The overlay's "Choose…" and the tray menu open it for the mouse; then
it takes the keyboard and stays until a click, Esc, or a click elsewhere. After a
pick it says for a moment, at the top of the display in front, what is on show
("Kaleido Output: Discord"); the window's own message says so too.

- The keys are read by a low-level keyboard hook on a thread of its own: a
  registered hotkey cannot say when the modifier is let go of, nor keep a key
  from the game. Windows waits for the hook on every key pressed on the PC and
  drops one that is slow, so the hook only feeds `Machine` (plain logic, unit
  tested) and posts what it says to the background thread. While the modifier is
  held the two keys are swallowed, press and release. When Win or Alt is let go
  of after the switcher had the keys, an unassigned key (0xE8) is pressed first,
  as PowerToys does, so the Start menu or a menu bar does not open. The machine
  asks Windows whether the modifiers are really down before it takes a key, and
  the background thread asks while it is open: a release the hook never heard
  (the sign-in screen came up) neither keeps the keys for good nor the switcher
  open.
- It is painted like the overlay (the same `Painter`, on the CPU), kept out of
  capture, so it is never in a recording nor in the output window it switches,
  and it never takes the keyboard when its keys opened it: a click on it does not
  either (`WS_EX_NOACTIVATE`), so the game keeps the focus. Program icons are
  read from the program files by the shell on a thread of their own.
- A pick is carried out by the window, which owns the settings: the output
  window is turned on, and to listed programs (or to what is recorded), if it was
  not, before the pick goes to the engine, and a pair is remembered. The program
  hotkeys go the same way, so Alt + 1 to 4 work whatever the output
  window was set to; the same key again goes back to the program in front.

Hotkeys are the user's: a click on one, then the new keys (`hotkey.rs` turns them
into text and into what Windows registers). While one waits for its keys, none is
registered, so the keys reach the window. A recording can start by itself
(`auto.rs`): the background thread looks once a second at the program in front and
asks plain, tested logic whether to start or stop.

**Updates** (`updater.rs`). A thread of its own asks GitHub for the latest release of
`inspectsoftware/Kaleido` three seconds after the start, every ten minutes, each time
the window is brought up from the tray or by a second launch, and when "Check for
updates" is chosen in the tray menu. A release whose version is above the running one
opens a dialog with its notes. "Not Now" passes over that version until a check asked
for by hand. "Install & Restart" downloads the release's `setup.exe` to
`%TEMP%\kaleido-update`, refuses a file under 200 KB or one that is not a Windows
executable, writes a small PowerShell script beside it and starts it hidden, and
Kaleido quits. The script waits for Kaleido to exit, runs the setup with
`/VERYSILENT`, starts the installed Kaleido again, and deletes the setup and itself.
A release with no setup attached offers "Open on GitHub" instead. The requests go
through WinHTTP with the system's proxy and carry no credentials.

The rest of the app's files:

| File | What it holds |
|---|---|
| `main.rs` | The eframe app: starts the engine and the background thread, carries out the window's actions, and the off-screen render tests. |
| `state.rs` | The window's plain data, named settings profiles (`save_profile`, `load_profile`, per-game rule matching) and the actions it queues. |
| `settings.rs` | The settings, their items and defaults, the sections of the Settings page, and drawing it. |
| `wall.rs` | The Studio page, and drawing helpers the overlay, the switcher and the older pages share. |
| `live.rs` | The Live page. |
| `studio.rs` | What the program's picture needs besides itself: what can be captured (`choices`, `choose`, `source_picker`), marking a part of a display, the encoder's name. |
| `region.rs` | Marking a part of a display on the display itself: it dims, a drag draws the part, which can be moved and resized before it is taken (for capture regions, one-off region screenshots, or drag-to-OCR text snips). Kept out of capture like the overlay. |
| `annotate.rs` | Quick screenshot annotation modal and pure-Rust RGBA rasterizer supporting arrows, boxes, translucent highlights, and mosaic blur redaction, with clipboard copy and lossless PNG save. |
| `kit.rs` | The shared look, Kaleido Suite's: colours, fonts and the painted widgets every surface uses. |
| `background.rs` | The background thread: tray icon and menu, global hotkeys, CLI `--cmd` `WM_COPYDATA` receiver, per-game profile watcher, the save sound, the mark, the overlay and the switcher. |
| `api.rs` | Optional loopback-only (`127.0.0.1`) RFC 6455 WebSocket + HTTP JSON server with optional token authentication for Stream Deck, Loupedeck and local automation scripts. |
| `stage_place.rs` | Where the output window sits: out of sight past the edge of every display, or as a normal window the user sizes. |
| `win.rs` | The Windows calls the window needs: known folders, the folder picker, opening files, the Recycle Bin, start with Windows. |
| `crash.rs` | The panic hook and the unhandled-fault filter that write `crash.log`. |

### library (`crates/app/src/library.rs`, built in part)

The Library page, as variant F lays it out. There is no database: the output folder
is the truth (`State::scan`, the folder and one level of folders in it), and
favourites and tags are lines in the settings file.

- On the left, the Filters tray: the search box, the kinds with their counts (All,
  Clips, Recordings, Screenshots), Favourites, With bookmarks and Duplicates (one
  row is chosen at a time; Duplicates also offers "Pick the extra copies"), the
  length and format pickers, and the collections the tags make. At its foot the
  folder, how much of its drive the library takes, the room left, and Open folder.
  Kaleido saves no stream files of their own, so there is no Streams row.
- In the middle, the picked file as large as fits,
  its name, program, time and format over it. Under it the transport: for a video
  the white Play button, where it is, the scrub bar (the part to keep between two
  handles, the bookmarks as blue marks), Trim (a menu: the part as a copy, a GIF,
  an AV1 WebM, shrunk to 10, 25 or 50 MB, or the whole video again) and the sound
  track heard (a menu of the tracks, and mute). For a screenshot: Copy text, Mark
  up (`annotate.rs`) and Copy picture. Under that, every file that passes the
  filters in a strip by day, newest first, which the wheel scrolls sideways and
  which brings the picked file into view.
- On the right, the Details tray (kind, made in, saved, size, length, picture,
  frame rate, format, sound tracks and their names, the bookmarks, which seek the
  video, with Export .edl, the angles saved with it, a screenshot's words, and the
  tags) with the favourite star at its top; under it the Share tray: shrink for
  Discord (a video), open in its program, copy, show in Explorer, check the file is
  whole (a video), delete to the Recycle Bin.
- A card's right click opens a menu of all of it; with several picked, of what can
  be done to all of them; it is the menu of the file it was opened on (a card is
  known by its file, not its place in the strip), and closes if that file goes.
  Ctrl C copies what is picked, Del sends it to the Recycle Bin and picks the file
  beside it, or none, and Space plays and pauses, while no text field has the
  keyboard; a key held down acts once. The newest file is picked when the page
  opens and never otherwise, so Del with nothing picked does nothing.
- What a file holds comes from `kaleido_engine::probe`, read on a thread of the
  library's own and kept until the file changes. A file written to in the last few
  seconds is left alone.
- A thumbnail is the picture the engine kept when it made the file
  (`Settings::thumbnails`, in `%APPDATA%\Kaleido\thumbnails`), or else Windows'
  own. Kaleido's are needed because Windows has no thumbnail for a codec it
  cannot decode, and HEVC is one on most PCs. Only cards on screen have their
  thumbnail loaded, and it is dropped ten seconds after it was last shown.
- The large picture (`Ask::Still`, `library::Still`) is read when a file is picked:
  a frame of a video up to 1280 by 720, else the engine's or Windows' thumbnail at
  that size, and a picture through Windows. For a PNG or JPEG screenshot the reader
  also asks Windows OCR for its words, which the Details tray shows. Copy text reads
  them again and puts them on the clipboard.
- The search box matches every word against the name, the program's folder, the
  day, the kind, what the file holds ("1080p", "60 fps", "hevc") and the tags.
- Playing, the scrub bar and the handles open the video in the trim state
  (`State::trim`): the player plays it with its sound, and the reader thread keeps
  one `Viewer` open for the picture at the moment picked, answering only the newest
  moment asked for. Picking another file closes it.
- Bookmarks (`Command::Bookmark`) are kept by the engine beside the thumbnail AND
  embedded into the MP4 `moov/udta/chpl` chapter box (patched into a crash-safe `free`
  slot on `finish`), read back from MP4 chapters if the sidecar is absent, preserved and
  offset across trims, and exportable as CMX 3600 `.edl` marker files from Library details.
- Tags are the user's own words for a file, kept in the settings file and searched
  with everything else. `verify` reads a video through without decoding it.
- Multi-source saves sharing a Kaleido timestamp stem (`group_sessions`, unit tested)
  are one card with an angle-count badge, and the angles are in its details, under
  local day labels (`Today`, `Yesterday`, `YYYY-MM-DD`).
- Hovering across a video card lazily requests coalesced 384×216 keyframe scrub
  previews (`Ask::HoverFrame`) from the reader thread without stalling UI frames.
- Ctrl and a click picks several files; the right column then counts them and
  offers what can be done to all of them: favourite, copy to the clipboard, copy to
  a folder, pick none, the Recycle Bin.

## Testing

- **Replay buffer, settings, small parsers**: unit tests. `cargo test` runs them.
- **Window**: `cargo test -p kaleido` draws the real window from made-up engine
  state, off screen and at the zoom the window would have at that size, to
  `target/shots/`: a picture of each page (`home.png`, `studio.png`, `live.png`,
  `library.png`, `settings.png`), Home at a small zoom (`home-zoom-small.png`), the
  profile menu open (`top-menu.png`), Studio with other steps of its mic
  chain open, at other sizes and with more scenes than its tray shows (`studio-*.png`),
  Settings with more profiles than its tray shows (`settings-many.png`), and the overlay, painted
  on the CPU, to `overlay.png`, which must match egui's own render of it (with nothing
  running, `overlay-idle.png`; live, `overlay-live.png`; paused, `overlay-paused.png`; on
  the least display it is drawn whole on, `overlay-least.png`), and the
  switcher, painted on the CPU, to
  `switcher.png` (with a pair begun, `switcher-pair.png`; on a narrow display,
  `switcher-narrow.png`; the message after a pick, `switcher-toast.png`). The overlay's window is tested off every
  display and without taking the keyboard: clicks are posted to it. Two tests
  marked ignored read real files (the ones the engine's hardware test leaves):
  `cargo test -p kaleido -- --ignored --test-threads=1`.
- **Streaming** is tested against ffmpeg playing the RTMP server on the same PC: it
  writes down what it is sent, which is then read back. The test also takes the
  server away mid-stream and puts another in its place. `streams_end_one_after_another`
  ends forty streams in a row while the stream's own H.264 encoder is busy, against a
  server on the same PC that hangs up at once.
- **Window capture** is tested on a stand-in window the test makes itself: behind
  every other window, let through for clicks and one part in 255 opaque, so the
  user sees neither it nor the yellow border.
- **What cannot be asked of Windows politely**: `kaleido_engine::lose_desktop`
  makes capture lose its desktop as a fullscreen switch or a change of mode does.
  A hardware test uses it; the real causes would disturb the display in use.
- **Engine on real hardware**:
  `cargo test -p kaleido-engine -- --ignored --test-threads=1`. It
  records, clips and takes a screenshot on the PC's display, checks 60 fps is held
  with the preview running, and leaves the files in `target/hardware-test/` for
  ffprobe. Set `KALEIDO_SOURCE=1` to run it on the second display.
- **Several sources** are tested with the display and the stand-in window as a second
  source: two files each for a recording and a clip, with their lengths and sound,
  and with the engine allowed one encoder (`kaleido_engine::limit_encoders`), the
  window saying it has none while the display goes on.

## Decisions

Measurements below were made on the development laptop: an NVIDIA GPU and an AMD
integrated GPU, Windows 10 LTSC 21H2.

1. **GPU path end to end.** Direct3D 11 textures from capture to encoder.
2. **Encode once, fan out packets.** Stated above.
3. **Desktop Duplication for displays, Windows Graphics Capture for one window.**
   Graphics Capture draws a yellow border on Windows 10 that only build 20348 and
   later can remove, so displays stay on Duplication. For a single window it is the
   only way that shows the window's own picture whatever covers it.
4. **Media Foundation hardware encoders.** Proven on the development laptop with both
   the NVIDIA and the AMD encoder: one code path, nothing to bundle or license. It
   exposes fewer tuning options than the vendor SDKs; a direct NVENC adapter can come
   later.
5. **Fragmented MP4 for recordings**, so a crash leaves a playable file. Kaleido
   writes it itself, so this holds for every codec. Clips are plain MP4, written in
   one go by Windows' writer.
6. **One clock.** Video frames are numbered from the pipeline's start, and sound is
   stamped against the same moment.
7. **The engine runs in the app's process**, on its own threads. Its interface is
   already messages in and state out, so it can move to its own process later.
8. **egui for the window.** The preview, knobs and charts are custom drawing, which
   egui makes direct. MIT licensed.
9. **A two-second keyframe interval, no B-frames.** That is the grain at which a clip
   or a recording can start, and it keeps packets in display order.
10. **Ahead of ordinary programs.** The process runs one priority step above normal
    and the capture, encoder and sound threads highest within it. With every core
    busy at normal priority the encoder's own driver threads starved: 22 s to start
    and 44 fps, against 2.7 s and a steady 60 fps after the change.
11. **A lost desktop is not an error.** Windows takes the desktop away when a game
    goes fullscreen or a protected screen shows. `Capture::poll` keeps the last
    picture and asks for the desktop again on the same device, so the encoder, the
    replay buffer and the recording never notice. Only a change of size rebuilds
    the pipeline, and then a running recording goes on in a new file.
12. **A new encoder's first picture is thrown away.** A hardware encoder puts out
    one picture and then stalls while it sets itself up (0.35 s on the development
    laptop, seconds under load). The pipeline drops that picture and forces a
    keyframe, so files and the replay buffer start where the encoder runs steadily.
13. **Nothing waits for the GPU on the capture thread.** The pointer and click
    rings are drawn there by a shader (`pointer.rs`): through GDI they cost 2 ms a
    frame, half of a frame at 240 fps. Screenshots and thumbnails are copied on
    the GPU and collected by the thread that writes the file (`capture::Grab`).
14. **Protected video is told, not fought.** Desktop Duplication says on each
    picture whether Windows blacked out protected content
    (`ProtectedContentMaskedOut`). `Capture` keeps that for two seconds, since a
    picture that only moved the pointer says nothing, and the window says it once
    and keeps a quiet mark. NVIDIA's recorder turns recording and replay off for
    it; here only the video itself is black.
15. **Several sources: a pipeline each, one sound, files side by side.** Each extra
    source has its own capture, converter and encoder on a thread of its own, on the
    GPU that drives it; no compositing, since each source is wanted as a file
    of its own, like NVIDIA's instant replay for each. The main source keeps all it
    had (preview, alerts, output window, stream, screenshots); an extra one has the
    pointer and nothing else, so it costs a capture, a conversion and an encode.
    Sound is captured and encoded once, by the main source, and every file carries
    it: a clip of the Discord window alone is of no use without the voices, AAC
    packets cost next to nothing to keep twice, and the shared tracks let an editor
    line the files up by their sound. The engine keeps one clock for its whole life
    (decision 6), so the extra sources' pictures and the sound handed to them agree,
    and go on agreeing when the main pipeline starts again. The main source comes
    first for encoders: an extra one asks once the main one has one, and gives its
    own back if the main one is refused. Each source has its own replay buffer, in
    temporary files of its own when long.

## Known limits

- Desktop Duplication reports a window that keeps itself out of capture (Kaleido's own mark and overlay, some password managers and chat apps) exactly as it reports protected video. While such a window is on screen, a blacking out is put down to it and nothing is said, so protected video played at the same time goes unmentioned.
- An animated pointer (the busy ring) is drawn as its first picture.
- Protected video is noticed on displays only: Windows Graphics Capture does not
  say when it blacks out a captured window's video. The program it is put down to
  is a guess from the windows on screen; a film playing in a browser behind
  another browser can be put down to the wrong one. It has not been tried with
  real protected video.
- The automatic bit rate grows with the frame rate up to 60 fps and with its power
  0.65 above (1080p High: 35 Mb/s at 60, 55 at 120, 86 at 240). A judgment, not a
  measurement of picture quality.
- 240 fps leaves 4 ms a frame. The development laptop's NVIDIA encoder holds it at
  720p and falls to about 215 at 1080p when the GPU is shared with a game; the AMD integrated
  GPU's encoder stops near 200.
- Sound from devices that do not run at 48 kHz is resampled by straight-line
  interpolation.
- A recording's sound ends about 0.15 s before its picture.
- With separate tracks, a program's first second of sound can miss its own track
  (it is always in the mix): programs are looked for once a second. For the same
  reason a program that is left out can be heard in the mix for its first second.
- Process loopback takes a program with every program it started. When both have
  sound open, only the one it started is used, so the first one's own sound is lost
  meanwhile; the one it started is never heard twice.
- While a program that is left out plays, the mix is put together from the other
  programs: Windows' own sounds, and programs Windows will not hand over, are
  missing from it meanwhile.
- A program track goes to whoever is heard first, for good: a browser that only
  played a notification keeps its track until the sound thread starts again (a
  change of source, size, frame rate, codec, quality, a bit rate or the tracks, or
  replay, recording and stream all off). A file names its tracks when it starts: a recording that began before
  a program took a track calls it "Program 2".
- A captured window that changes size restarts capture once it has kept the new size
  for a second, and a running recording goes on in a new file. While it is being
  dragged, its picture is cut or padded to the old size.
- A minimised window gives no new pictures: the last one stands.
- A captured window that closes is never swapped for the display behind it: the
  user asked for that window. Capture stops with a message, a running recording is
  completed, and the user picks what to capture next.
- Windows refuses to capture some windows (tool windows, ones that never take
  focus). They are left out of the list where that can be told.
- Recording by itself goes by the program in front: one that starts and stays in
  the background is not noticed. "Games" means "fills its display and is not a
  browser or a film player", which also catches other full-screen programs.
- A part of a display is a fixed rectangle of that display: it does not follow a
  window that moves.
- When local recording and live streaming use different codecs, resolutions, frame rates, bitrates or stream-muted apps, Kaleido runs a second hardware H.264 CBR encoder (`StreamOut`) beside the local encoder; consumer NVIDIA cards cap simultaneous hardware encoder sessions.
- Stream keys and optional local API tokens are kept in `%APPDATA%\Kaleido\settings.txt` (excluded from saved profiles); `rtmps://` uses Windows Schannel TLS with system root verification, while `rtmp://` is unencrypted.
- Virtual camera publishing on Windows 11 requires an elevated COM media source DLL registration (`HKLM`), which per-user installs do not create; **Kaleido Output** provides driverless sharing into Discord and OBS.
- The files of one save start each on its own keyframe, at or before the moment the
  clip starts: their starts can be up to two seconds apart. Each is at least as long
  as asked. Their shared sound lines them up in an editor.
- An extra source records while instant replay or the main source's recording runs,
  and only once the main source has an encoder: while the main source cannot be
  captured, an extra one's encoder goes on but the main source's sound does not
  reach it.
- A graphics card's limit on encoders running at once (NVIDIA's consumer cards) is
  only met by refusing: an extra source then says it has no encoder and asks again
  every ten seconds. Tested with the engine's own limit (`limit_encoders`), not with a
  real card's.
- Each long replay buffer checks the disk's free space for itself when it starts, so
  three long buffers together can take more than one alone would leave.
- An extra source that is a window is not kept for the next run, as for the main
  source; a display is.
- AV1 clips are written by our own writer, in pieces like a recording, because
  Windows' writer cannot hold AV1. Trimmed copies of HEVC and AV1 files are too:
  given HEVC as a reader hands it out, Windows' writer makes a file with no picture.
- The hardware tests run with H.264 unless `KALEIDO_CODEC` says `hevc` or `av1`;
  a release runs them with H.264 only.
- A recording's pieces reach the file through Windows' cache. A crash of Kaleido
  loses at most the last second; a power cut can lose the few seconds not yet on disk.
- A trimmed copy preserves and offsets bookmarks falling within the trimmed range
  (both in `.marks` and embedded MP4 `udta/chpl` chapters); its thumbnail starts as the
  original's.
- The trim view decodes on the CPU, and going backwards decodes from the keyframe
  before: fine for looking, too slow to play. Without a decoder for the codec
  (HEVC on most PCs) it shows no picture, and trimming still works.
- The frame rate the library shows is the file's average: a clip with a stall in it
  reads lower than it was recorded at.
- Playing a file opens the user's own player. For HEVC that player needs its own
  decoder; Windows ships none.
- Started with `--hidden` (Start with Windows), the window shows for one frame
  before it hides: eframe shows it after its first paint whatever it is told.
- Alert sounds are not in the output window for Discord: Discord takes a shared
  window's sound from the process that owns it, and playing them there would
  mean playing them on the user's speakers. They are in recordings, instant
  replay and a live stream. A sound longer than a minute is cut there. Of a file
  with several sound tracks, the one Windows lists first is played: for a
  Kaleido recording or clip that is its last track, not the mix.
- The switcher's keys are not seen while a program running as administrator is in
  front (Windows keeps a hook of an ordinary program out of it); the overlay and
  the tray menu still open it. With Win alone held, O and P lose Windows' own
  shortcuts (orientation lock, the Project menu): that is why Win + Alt is the
  default. With Ctrl + Alt held, AltGr counts as both on keyboards that have
  it. The hook and Win's Start menu have been tested as logic only, not with a
  real keyboard.
- A display shown in the output window while the main source duplicates it is
  captured with Windows Graphics Capture, which draws a yellow border round it on
  Windows 10. Two displays on different graphics cards are shown side by side the
  same way; where even that fails, the output window shows the first and says why.
- The overlay does not open over a game in exclusive fullscreen. If Windows does not
  let it take the keyboard (it is allowed to after its own hotkey), Esc and a click
  elsewhere do not close it; the hotkey always does.

## Look

Kaleido is a bento grid in Kaleido Suite's colours (2026-12-06): every page is rounded
cards of different sizes set close on a dark ground, teal for what is on. The pages'
columns are still variant F's of 2026-11-27 (`prototype/redesign/variant-f.html`).

Every page sits in the same frame. Along the top, one thin 44 point line on the
ground: the logo (a click goes Home), the page's name and a line about it on the left;
the five pages in the middle in a small well, with their icons, the open one framed in
teal; on the right the privacy shield (framed in teal while on), what Discord sees,
then the profile, each 26 points high in 12.5 point words.

The rules, in `crates/app/src/kit.rs`, `layout.rs` and `chrome.rs`:

- **One scale.** The window zooms its content by one factor for every page, fitted to
  F's 1440 by 900 (`layout::DESIGN`, `zoom_for` in `main.rs`): switching never makes
  things larger or smaller, and the layout is never narrower than that.
- **Studio's colours.** Suite Studio's tokens: the ground `#171717` (`kit::canvas`,
  flat), trays `#252525`, buttons and chips `#303030` to `#383838`, held `#424242`,
  wells `#1a1a1a`, menus `#2b2b2b`. Text `#e8e8e8`, `MUTED` `#a0a0a0`, `FAINT`
  `#929292`; nothing fainter is used for words.
- **Alpha borders.** Edges and rules are white at a low alpha (`kit::STROKE`,
  `STROKE_HI`), so one reads the same on the ground, a tray or a picture. Raised
  buttons, selects and dropdowns carry one.
- **Cards.** What a page holds sits in cards on the ground (`kit::tray`, `kit::panel`):
  grey a shade lighter at the top (`#272727` to `#232323`, around `SURFACE`, so a fade into `SURFACE` meets it), rounded 12 (`kit::ROUND`),
  a 1 point edge, 10 points apart (`layout::GAP`), and a title line with the title in
  14 point semibold and a quiet note or a small action (`kit::link`) on its right. The
  centre of Studio, Live, Library and Settings is a card too, with what goes under the
  picture (the mic chain, the sound routing) in a card of its own. A tray about one kind of capture puts that
  kind's dot before its title. `kit::Head` draws one whose note follows the title or
  that keeps room for its own buttons.
- **Controls.** In trays: switches (`kit::switch`, a teal pill with a dark knob when
  on), sliders (`kit::slider`, teal up to a white round handle), options side by side
  in a well (`kit::choice`, `segments`), raised or ghost buttons (`kit::action`,
  `btn`), chips of a value (`kit::tag`), level bars (`kit::meter`, teal); over a
  picture, dark tags (`kit::label`); buttons along a line of their own
  (`kit::trayline`). No wires: an order is a list, a routing a grid of dots.
- **Teal is on.** Teal (`kit::LIT`, `#3fb8a5`) marks what is on, chosen or live. What
  is open or chosen is framed (`kit::framed`): a lighter fill and a 1.5 point teal
  outline round the whole cell; the top bar's open page and the shield on take Suite's
  darker teal fill and edge (`kit::TEAL_ON`, `TEAL_EDGE`). A chosen row in a list is a
  teal grey (`kit::ROW_ON`).
- **Colour means something.** White (`kit::PRIMARY`) is only the one button that
  matters most: Save the last, Open Studio, Play. Red is a recording or a stream in
  progress and what went wrong, nothing else. Four quiet kind colours, only as small
  dots: clip blue, recording green, screenshot yellow, stream pink (`kit::CLIP`,
  `REC`, `SHOT`, `STREAM`, `kit::kind_colour`).
- **One glow.** Only Home's first card glows (`kit::glow_panel`): teal rising from its
  lower left into the grey, with big bold words on it. Nothing else lights a preview,
  a picture or a chosen card; depth is the steps of grey and a menu's shadow.
- **Smooth edges.** Cards are shaded from a small texture, other surfaces are flat
  rounded rects, which epaint smooths and snaps to pixels like the outline on them. Outlines are never thinner than one
  screen pixel (`kit::outline`).
- **One corner, 8 points**, 12 for a card. Rows, chips, buttons (the white Save clip one too),
  keycaps, switches and their knobs, sliders and their handles, menus and tooltips
  (egui's own radii too, `kit::install`), pictures, thumbnails, the overlay and the
  switcher all round their corners by
  `kit::CORNER`. A shape smaller than 16 points across rounds to a pill or a circle.
  Square stay what stands for the screen or a picture's pixels: the window itself,
  backdrops, the ground, a region being picked and marks drawn on a screenshot.
- **Signs are drawn.** A + or − on a button is two lines or one (`kit::sign`), on whole
  pixels in the exact middle, never a glyph, whose ink sits off the middle of its line.
- **Masked edges.** A row or list that goes on past what is shown fades out at that
  edge (`kit::fade`, `kit::fade_scroll`) instead of cutting a card in half.
- No rail bars: nothing marks a row or a tile with a bar on its edge.
- **Sentence case.** Labels and titles are in sentence case, at 13 points (12 for small
  print, notes, keys and stats, 20 for a page's heading); no spaced capitals. Numbers
  are in Bahnschrift (`kit::num`, its digits centred on the line), icons from Segoe
  MDL2 Assets, keys as small caps (`kit::keycaps`). The old pages' spaced capitals go
  as each page is rebuilt.
- The logo is a lens with a kaleidoscope in its glass ("Lens mandala", chosen
  2026-11-22 out of eleven directions): a turned metal barrel, a domed front glass,
  and behind it six-fold mirrored facets of coloured glass round a star glint. Its sources are `reference/logo/logo.svg` (128 px and up) and
  `logo-small.svg`, a simpler master for 64 px and below. `crates/app/assets` holds
  them rendered: `logo.png` 1024, `icon.png` 256, `icon-small.png` 64 (the top of the
  window), and `icon.ico` with each Windows size drawn at its own size. It is the one
  place with a full spectrum.

## Not designed yet

- **Several sources in one picture** (OBS scenes): a compositing stage between capture
  and encoder, inside the engine. Only the output window shows two side by side;
  what is recorded is one source a file. Several sources as files of their own are built
  (decision 15).
- **Overlay drawn inside a game in exclusive fullscreen**: only by hooking the
  game's drawing, which the project rules forbid. Webcam.

## Layout

```
Kaleido/
  .cargo/            links the C runtime statically
  crates/engine/     kaleido-engine: capture, encode, replay, files
  crates/app/        kaleido: the window, settings, hotkeys
  installer/         Inno Setup script, third-party licence notices
  tools/             release.ps1 (version, tests, build, installer, commit, GitHub Release),
                     third-party-notices.ps1
  reference/logo/    the logo's SVG sources
  docs/              pictures for the README
```

Installers are not kept in the repository: `tools/release.ps1` builds them and, with
`-Publish`, publishes each as a GitHub Release, which is where the updater finds them.

## What comes next

`REQUIREMENTS.md` is the project's full feature list, with the state of every item
and the order of work.
