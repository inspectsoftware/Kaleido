# Glassview

Windows screen recorder and clipper in Rust. `DESIGN.md` holds the module design and
the rules of the look.

## Every feature or bugfix ends with a new installer

The owner tests each change by installing it. A change is finished when its installer
is in `installers\` and you have told the owner its path.

1. Raise `version` under `[workspace.package]` in `Cargo.toml`: the patch number for a
   fix, the minor number for a feature. The installer reads its version and file name
   from that line.
2. `cargo build --release -p prototype-ui`
3. `& "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer\glassview.iss`
4. Report the new `installers\Glassview-<version>-setup.exe`.

Earlier installers stay in the folder.

The installer ships the UI prototype until the real app crate exists. From then on,
build that crate in step 2 and point `[Files]` in `installer\glassview.iss` at its exe.
