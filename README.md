<p align="center"><img src="reference/logo/logo.svg" width="128" alt="Kaleido logo"></p>

# Kaleido

Kaleido is a screen recorder and instant-replay clipper for Windows, written in Rust.
It captures on the GPU (Desktop Duplication for displays, Windows Graphics Capture for
windows), encodes once with the graphics card's hardware encoder (H.264, HEVC or AV1
through Media Foundation), and writes fragmented MP4 that stays playable if the process
is killed. It also has a built-in library for browsing, playing, trimming and sharing what it saved.

![The Studio view, rendered off screen by the test suite from made-up engine state](docs/studio.png)

## Features

- **Instant replay.** Keeps the last 15 seconds to 60 minutes. Up to about 1 GB stays
  in memory; longer buffers go to temporary files. Saving a clip does not stop the
  buffer, and the hotkey can save everything kept or the last 15 s, 30 s, 1, 2 or 5 min.
- **Recording.** Start, stop, pause and resume (the paused stretch is left out), with
  an optional 3 s or 5 s countdown on the Record button. Recording and instant replay
  have their own resolution, frame rate, codec, quality, bit rate and sound settings;
  when they match, one encoder serves both.
- **Sources.** A whole display, one window (it follows resizes), or a part of a display
  marked by dragging. Up to four more displays or windows can be recorded beside the
  main one, each to a file of its own with its own encoder and replay buffer, sharing
  the main sound.
- **Video.** H.264, HEVC and AV1, each offered only when the PC has a hardware encoder
  for it. Source size or 2160p, 1440p, 1080p, 720p (only sizes below the source's). 24
  to 240 fps. Quality Low, Medium or High, and an automatic bit rate or a ceiling from 6
  to 100 Mb/s. Cursor capture, click rings, and a choice of Fit, Stretch or New file
  when the source changes size.
- **Crash-safe files.** Recordings are written in pieces of about a second, so a crash
  loses at most the last one. Clips are MP4 too.
- **Sound.** System sound and the default microphone, AAC at 48 kHz. One mixed track;
  or the mix plus games and other programs, microphone, voice chat and music on tracks
  of their own; or the mix, the microphone and a track for each of the first four
  programs heard. A leave-out list keeps programs out of every track and the mix.
- **Microphone.** Push to talk or push to mute, noise suppression, noise gate, a
  compressor, a limiter, a three-band tone control and a delay of up to 500 ms.
- **Screenshots** of the display or the window in front, as PNG or JPEG.
- **Bookmarks** during a recording, kept with the recording and with clips that reach
  back to them.
- **Hotkeys**, all rebindable. The defaults are Alt and one key: R record, T pause,
  C clip, S screenshot, X window screenshot, B bookmark, Z overlay.
- **Overlay** (Alt + Z) over windowed and borderless games: record, pause, instant
  replay, screenshot, bookmark, microphone and the output window. It is never recorded.
- **Output window for Discord.** "Kaleido Output" is a window to share in Discord. It
  shows what is recorded or the listed program in front, or two sources side by side,
  and can carry chosen programs' sound. A switcher (hold Win + Alt, press O or P) and
  Alt + 1 to 4 pick what it shows.
- **Alerts.** Four pictures (animated GIFs play) and four sounds on hotkeys, laid into
  recordings and instant replay (the pictures also into the output window). They never
  show on your own screen or play on your speakers.
- **Automatic recording** when a game or a listed program comes to the front.
- **Library.** Every saved file as a card with a thumbnail. Search by name, program,
  date, kind or what the file holds ("1080p", "60 fps", "hevc"), filters by kind and
  length, favorites and tags. Built-in playback with audio track soloing, lossless trim
  that copies every audio track and preserves bookmarks, 1-click Discord target-size
  shrink, clipboard copy, Save as GIF, an integrity check, and delete to the Recycle Bin.
- **Background running.** Closing the window keeps Kaleido in the tray with replay and
  hotkeys running. It can start with Windows, Windows restarts it after a crash or a
  hang, and only one copy runs at a time. An optional storage limit deletes the oldest
  Kaleido files.

- **Live streaming & scenes.** RTMP, Windows Schannel encrypted RTMPS, and pure-Rust
  SRT (`srt://`, MPEG-TS + NAK retransmission) to Twitch, YouTube, Kick and custom
  servers; multistreaming fan-out sharing one GPU encode; dynamic adaptive bitrate;
  configurable stream delay (0–60 s); VOD-safe muted apps; and multi-layer scenes with
  GPU Cut/Fade/Slide/Wipe transitions and headless Browser/HTML sources.
- **Containers, scaling & power tools.** MP4, crash-safe MKV (EBML) and QuickTime MOV
  containers; Low/Medium/High/Lossless quality; GPU Bilinear, Bicubic and Lanczos-3
  downscaling; keyframe-aligned recording splitting; live replay-buffer preview scrubbing;
  GPU AV1 WebM export; MP4/MOV/WebM video stinger alerts with chroma key; Windows OCR
  screen text copy (`Alt + O`); built-in screenshot annotation editor; 16-bit HDR PNG
  screenshots; Library format/collection filters & duplicate detection; Webcam PiP;
  Privacy Shield; cursor telemetry; named profiles; lossless PCM audio; RNNoise AI
  denoising; VST3 mic plugins; and loopback WebSocket/HTTP + CLI `--cmd` API.

[REQUIREMENTS.md](REQUIREMENTS.md) lists what is built, what is partly there, and what is not started.

## System requirements

- Windows 10 or 11, 64-bit.
- A graphics card with a hardware video encoder that Media Foundation can use (NVIDIA,
  AMD or Intel) and Direct3D 11. There is no software encoder: without a hardware
  encoder Kaleido says so and does not record.
- Windows 10 version 2004 or later for per-program sound capture and for keeping the
  on-screen mark and the overlay out of recordings. On an older Windows they are not
  shown.
- To play HEVC or AV1 files, Windows needs Microsoft's codec extensions. Kaleido's own
  thumbnails and trimming work without them.

On Windows 10, Windows draws a yellow border round a window captured with Windows
Graphics Capture. [DESIGN.md](DESIGN.md) has the full list of known limits.

## Install

Download `Kaleido-<version>-setup.exe` from
[Releases](https://github.com/inspectsoftware/Kaleido/releases) and run it. It installs
for the current user, without an administrator prompt, to
`%LOCALAPPDATA%\Programs\Kaleido`. The installer is not code-signed, so Windows
SmartScreen may warn about an unknown publisher.

Kaleido updates itself. It looks for a newer release on GitHub a few seconds after it
starts, every 10 minutes while it runs, whenever its window is brought up, and when you
choose "Check for updates" in the tray menu. When there is one it asks first; "Install &
Restart" downloads the setup, runs it silently and starts Kaleido again.

## Your files and the network

- Settings: `%APPDATA%\Kaleido\settings.txt`, plain text. Favorites and tags are kept
  there too.
- Thumbnails and bookmarks: `%APPDATA%\Kaleido\thumbnails`.
- Recordings, clips and screenshots: `Videos\Kaleido` by default, with a folder per
  game or program.
- Long replay buffers: `%TEMP%\Kaleido`. Files a crashed run left there are removed the
  next time a long replay buffer is made.
- "Start with Windows" adds a `Kaleido` value under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

Kaleido's only outbound network traffic is the update check and installer download from
GitHub, plus RTMP/RTMPS traffic to your chosen server while actively streaming. The
optional automation API listens on `127.0.0.1` only. There is no telemetry, analytics or
crash reporting.

## Build from source

You need:

- Rust 1.95 or later, stable, with the `x86_64-pc-windows-msvc` target.
- The Visual Studio C++ build tools and a Windows SDK (the linker, and the resource
  compiler that embeds the icon).
- Git on `PATH` is optional: the build embeds the commit it was built from, or
  `unknown`.

```
cargo build --release -p kaleido
```

That gives `target\release\kaleido.exe`. The C runtime is linked in statically
(`.cargo/config.toml`), so the exe needs no Visual C++ redistributable.

To make the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php),
refresh the licence notices of the crates compiled in, and run Inno Setup's compiler
on the script:

```
powershell -ExecutionPolicy Bypass -File tools\third-party-notices.ps1
ISCC.exe installer\kaleido.iss
```

The installer takes the version from `[workspace.package]` in `Cargo.toml`, puts
`THIRD_PARTY_NOTICES.txt` next to `Kaleido.exe`, and is written to your `Downloads`
folder as `Kaleido-<version>-setup.exe`.

## Tests

```
cargo test --workspace
```

This runs the unit tests and renders the real window off screen, from made-up engine
state, to `target/shots/*.png` with `egui_kittest` and wgpu, so it needs a working GPU
adapter. The screenshot above is one of those renders.

The tests that need a real display, sound devices and a hardware encoder are marked
`#[ignore]` and run one at a time:

```
cargo test -p kaleido-engine --test hardware -- --ignored --test-threads=1 --nocapture
```

They record, clip and take screenshots on a real display, leave their files in
`target/hardware-test/`, and use H.264 unless `KALEIDO_CODEC` is `hevc` or `av1`. Some
need `ffmpeg`, `ffprobe` and `ffplay` on `PATH`, and one plays a quiet tone.
[CONTRIBUTING.md](CONTRIBUTING.md) explains how to run them on a PC someone is using.

## Repository layout

| Path | What it holds |
|---|---|
| `crates/engine` | `kaleido-engine`: capture, GPU conversion, hardware encoding, sound, the replay buffer, the file writers, reading back, trimming, GIF, the output window, alerts, the offline video writer |
| `crates/engine/tests/hardware.rs` | The ignored tests that run the engine on real hardware |
| `crates/app` | `kaleido`, the exe: the window (Studio, Library), settings, hotkeys, tray, overlay, switcher, updater |
| `crates/app/assets` | The icon and logo renders; the icons are built into the exe |
| `installer` | The Inno Setup 6 script and the third-party licence notices it installs |
| `tools/release.ps1` | The maintainer's release script |
| `tools/third-party-notices.ps1` | Writes the licence notices of every crate compiled into the exe |
| `reference/logo` | The logo's SVG sources |
| `docs` | Pictures for this README |

## More

- [DESIGN.md](DESIGN.md): the modules, the decisions behind them, known limits and the
  rules of the look.
- [REQUIREMENTS.md](REQUIREMENTS.md): the feature list, with the state of each item.
- [CONTRIBUTING.md](CONTRIBUTING.md): building, testing, code style and commits.
- [SECURITY.md](SECURITY.md): how to report a vulnerability.

## Licence

The code and the docs are under the [MIT licence](LICENSE).

The name Kaleido and the logo (the files in `reference/logo/` and `crates/app/assets/`)
are not part of that licence. A fork is welcome; give it a name and a logo of its own,
and say what you changed.
