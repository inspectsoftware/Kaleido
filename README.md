# Kaleido

A screen recorder and instant-replay clipper for Windows, written in Rust.

![The Studio view](docs/studio.png)

## Features

- **Instant replay.** Keeps the last 15 seconds to 60 minutes and saves a clip on a
  hotkey without stopping the buffer.
- **Hardware encoding.** Captures on the GPU and encodes H.264, HEVC or AV1 with the
  graphics card's encoder through Media Foundation.
- **Crash-safe files.** Fragmented MP4 written in pieces of about a second, so a crash
  loses at most the last one.
- **Sources.** A whole display, one window, or a dragged region, plus up to four more
  displays or windows recorded beside it.
- **Sound.** System sound and microphone as one mixed track or the mix plus separate tracks for
  microphone, voice chat, music and programs, with noise suppression, gate, compressor and push to talk.
- **Overlay and hotkeys.** An in-game overlay (Alt + X) and rebindable hotkeys for
  record, pause, clip, screenshot and bookmark.
- **Library.** Every saved file with a thumbnail, search, tags, lossless trim and
  Save as GIF.
- **Local only.** The only network traffic is the update check against GitHub
  Releases. No telemetry.

## Download

Get `Kaleido-<version>-setup.exe` from the
[latest release](https://github.com/inspectsoftware/Kaleido/releases/latest). It
installs for the current user without an administrator prompt and updates itself.
The installer is not code-signed, so SmartScreen may warn about an unknown publisher.

### System requirements

- Windows 10 or 11, 64-bit. Version 2004 or later for per-program sound capture.
- A Direct3D 11 graphics card with a hardware video encoder (NVIDIA, AMD or Intel).
  There is no software encoder.
- Playing HEVC or AV1 files in other apps needs Microsoft's codec extensions.

## Build from source

You need Rust 1.95 or later (stable, `x86_64-pc-windows-msvc`), the Visual Studio C++
build tools and a Windows SDK.

```
cargo build --release -p kaleido
```

The exe is `target\release\kaleido.exe`, with the C runtime linked in statically.

Run the tests (they render the window off screen, so they need a GPU adapter):

```
cargo test --workspace
```

To build the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php), then:

```
powershell -ExecutionPolicy Bypass -File tools\third-party-notices.ps1
ISCC.exe installer\kaleido.iss
```

The setup is written to your `Downloads` folder. See [CONTRIBUTING.md](CONTRIBUTING.md)
for the hardware tests and code style, and [DESIGN.md](DESIGN.md) for the architecture.

## License

[MIT](LICENSE). The name Kaleido and the logo are not covered by the license; forks
should use their own.
