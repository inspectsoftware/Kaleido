# Glassview

Windows screen recorder and clipper in Rust. `REQUIREMENTS.md` is the owner's feature
list with the state of each item: update its marks when a feature lands. `DESIGN.md`
holds the module design and the rules of the look.

## Testing on the owner's PC

The owner uses Glassview on this PC, installed, with real clips in `Videos\Glassview`.

- Run the app for a test with `GLASSVIEW_DATA` set to a scratch folder. It then keeps
  its settings and output there, and runs beside the owner's copy instead of handing
  over to it.
- Delete only files a test created, in that scratch folder. A file in the owner's
  `Videos\Glassview` is theirs.
- Leave the installed copy alone: a test install or uninstall shares its AppId and
  would replace or remove it.
- The owner is often at this PC while tests run: playing, moving the mouse, with
  other builds going. Nothing a test does may show on their displays or touch their
  mouse and keyboard. The hardware tests have their own ways round this: a stand-in
  window nobody can see, `lose_desktop` and `pretend_click` in the engine.
- A hardware test that fails once may only have met a busy PC. Look at the CPU
  (another `rustc`?) and run it again before reading anything into it. The release
  script runs the suite with H.264; run it with `GLASSVIEW_CODEC=hevc` and `av1` too
  when a change touches encoding, the file writers or trimming.

## Every feature or bugfix ends with a new installer

The owner tests each change by installing it. A change is finished when its installer
is in `installers\` and you have told the owner its path.

Run `tools\release.ps1 <version> "<commit subject>" "<what changed>"`. It sets the
version (the patch number up for a fix, the minor number for a feature), runs the
tests, builds, compiles `installers\Glassview-<version>-setup.exe`, starts the built
app once, and commits. Add `-Hardware` when the engine changed: it also runs the
tests that need this PC's display and GPUs. Then tell the owner the installer's path.

Earlier installers stay in the folder.
