# Agents

See `CLAUDE.md` for project testing, hardware test, and release installer rules.

## Background tasks in T3 Code

Whenever you start a background command (such as `cargo test`, `cargo build`, or `tools\release.ps1`) and end your turn to wait for it, call `t3_background_wait` with the background task ID(s) so T3 Code keeps the thread in **Working** state until the task finishes. Clear it (`waiting: false`) once the task completes.
