# Contributing to Kaleido

Kaleido is a Windows-only program. Everything below runs on Windows 10 or 11 with a
graphics card that has a hardware video encoder.

## Build

You need Rust 1.95 or later (stable, `x86_64-pc-windows-msvc`), the Visual Studio C++
build tools and a Windows SDK.

```
cargo build -p kaleido               # debug build of the app
cargo build --release -p kaleido     # target\release\kaleido.exe
```

Debug builds compile the dependencies and the engine with optimisations (see
`Cargo.toml`): unoptimised, the engine cannot hold 60 fps.

The installer needs Inno Setup 6: after a release build, run
`tools\third-party-notices.ps1` and then `ISCC.exe installer\kaleido.iss`. You only
need it to test the installer itself.

When you add, remove or update a dependency, run
`powershell -ExecutionPolicy Bypass -File tools\third-party-notices.ps1` and commit the
new `installer\third-party\THIRD_PARTY_NOTICES.txt` with the change.

## Test

```
cargo test --workspace
```

This is what must pass before a change is done. It includes the window rendered off
screen to `target/shots/*.png`, so it needs a working GPU adapter. Look at those
pictures when you change the window.

Tests that need real hardware are marked `#[ignore]` and run one at a time:

```
cargo test -p kaleido-engine --test hardware -- --ignored --test-threads=1 --nocapture
cargo test -p kaleido -- --ignored --test-threads=1
```

The first records, clips and takes screenshots on a real display, sound devices and
encoder, and leaves its files in `target/hardware-test/`. Some of its tests need
`ffmpeg`, `ffprobe` and `ffplay` on `PATH`, and one plays a quiet tone. The second reads
the files the first leaves. Some ignored tests show Kaleido's recording mark on the
primary display for a few seconds or put a file in the Recycle Bin: read a test's doc
comment before you run it on its own.

### Testing on a PC someone is using

Assume the PC you test on has Kaleido installed and in daily use, with real clips in
`Videos\Kaleido`, and that someone may be at it while the tests run.

- Run the app with `KALEIDO_DATA` set to a scratch folder. It then keeps its settings,
  thumbnails and output there, does not register itself to start with Windows, and runs
  beside the installed copy instead of handing over to it.
- Delete only files your test created, in that scratch folder. A file in
  `Videos\Kaleido` belongs to the user.
- Do not install or uninstall a test build over a real install. Every installer shares
  one AppId, so it would replace or remove the installed copy.
- Nothing a test does may show on the displays or take the mouse and keyboard. The
  engine has ways round this: window capture is tested on a stand-in window nobody can
  see, `lose_desktop` makes capture lose its desktop as a fullscreen switch would, and
  `pretend_click` makes the engine see the left button held, so click rings are checked
  without touching the mouse.
- A hardware test that fails once may only have met a busy PC. Check the CPU (another
  `rustc`?) and run it again before reading anything into it.
- The hardware tests use H.264 unless `KALEIDO_CODEC` says otherwise. When a change
  touches encoding, the file writers or trimming, run them with `KALEIDO_CODEC=hevc`
  and `KALEIDO_CODEC=av1` too. `KALEIDO_SOURCE=1` runs them on the second display.

## Code style

- **No comments.** Make the code say it through names, types and structure. A surprise
  in our own code gets fixed (rename, extract, type), not explained. The exceptions:
  - legal or licence headers;
  - behaviour forced by something we cannot change: an external dependency, Windows, a
    driver, a protocol;
  - `// prettier-ignore`, and lint suppressions only when the rule is wrong, pedantic
    or about style; never suppress a rule that protects correctness or safety;
  - doc comments that define a public API contract;
  - links to an issue or a specification for a constraint the code cannot express.

  No narration, banners, commented-out code or TODOs. When unsure, leave the comment
  out.
- **No `cargo fmt`.** The code is not rustfmt-formatted: it keeps related things on one
  line and runs to long lines where that reads better, and `cargo fmt` would rewrite
  most files. Follow the style of the file you are in, and do not reformat code you are
  not changing.
- **Plain logic is unit tested.** Code that decides something (the replay buffer, track
  slots, the switcher's key machine, what to capture) is kept apart from the Windows
  calls so it can be tested without hardware.

## Commits

Subjects follow the Conventional Commits prefixes and say what changed for the user, in
lower case:

```
feat: a switcher for what Discord sees, and pairs side by side
fix: times in the mode pills sit level with their icons
```

`feat:` for a new feature, `fix:` for a bug or a visual correction, `docs:` and `test:`
where they fit, `release:` for a release commit. A scope may follow the type, as in
`feat(engine):`.

When a feature lands, update its mark in [REQUIREMENTS.md](REQUIREMENTS.md) in the same
change. If it changes how a module works, update [DESIGN.md](DESIGN.md) too.

## Versions and releases

The version is in `[workspace.package]` in the root `Cargo.toml`; the installer and the
updater read it from there. Do not change it by hand in a pull request.

A release raises the patch number for fixes and the minor number for a feature. The
maintainer cuts releases with `tools\release.ps1`, which sets the version, runs the
tests (with `-Hardware`, the hardware tests too), builds, compiles the installer, starts
the built app once, and commits; with `-Publish` it pushes and creates the GitHub
Release that installed copies update from. Ordinary changes do not need an installer.
