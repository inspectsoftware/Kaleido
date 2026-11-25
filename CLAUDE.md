# Kaleido

Windows screen recorder and clipper in Rust. `REQUIREMENTS.md` is the feature list with
the state of each item: update its marks when a feature lands. `DESIGN.md` holds the
module design and the rules of the look. `CONTRIBUTING.md` covers building, testing and
commit style for people; this file adds what an agent needs on top.

## Testing on a machine someone is using

Assume the machine you test on has Kaleido installed and in daily use, with real clips
in `Videos\Kaleido`, and that its user may be at it while tests run: playing, moving the
mouse, with other builds going.

- Run the app for a test with `KALEIDO_DATA` set to a scratch folder. It then keeps
  its settings and output there, and runs beside the installed copy instead of handing
  over to it.
- With `KALEIDO_DATA` set, Kaleido opens only a Kaleido Suite named by
  `KALEIDO_SUITE_EXE` and run with `KALEIDO_SUITE_DATA`, never the installed one.
- Delete only files a test created, in that scratch folder. A file in `Videos\Kaleido`
  belongs to the user.
- Leave the installed copy alone: a test install or uninstall shares its AppId and
  would replace or remove it.
- Nothing a test does may show on the displays or touch the mouse and keyboard. The
  hardware tests have their own ways round this: a stand-in window nobody can see,
  `lose_desktop` and `pretend_click` in the engine.
- A hardware test that fails once may only have met a busy PC. Look at the CPU
  (another `rustc`?) and run it again before reading anything into it. The release
  script runs the suite with H.264; run it with `KALEIDO_CODEC=hevc` and `av1` too
  when a change touches encoding, the file writers or trimming.

## Finishing a change

A change is finished when `cargo test --workspace` passes and the app builds. Installed
copies update themselves from GitHub Releases, so a change does not need its own
installer.

Cut a release only when the maintainer asks for one:
`tools\release.ps1 <version> "<commit subject>" "<what changed>"`. It sets the version
(the patch number up for a fix, the minor number for a feature), runs the tests, builds,
compiles `%USERPROFILE%\Downloads\Kaleido-<version>-setup.exe`, starts the built app
once, and commits. Add `-Hardware` when the engine changed: it also runs the tests that
need a real display and GPUs. Add `-Publish` to push and create the GitHub Release the
updater offers.
