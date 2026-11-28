//! The spec's 13 acceptance scenarios, available with `cargo test --features acceptance`.
//!
//! They drive the library's real seams, as `main.rs` wires them: `glaze_hud::start` feeds bridge
//! events to a UI-owned `State` (or `Core`) in a headless Rune runtime of the tray popup or the
//! board, and each HUD runs `hud::app` on that state's `Huds` feed. `rules::read_assignments`
//! reads managed config text, and the settings fixture uses `hud_enabled`. The view keys are
//! specified at their assertions.
#![cfg(feature = "acceptance")]

#[path = "acceptance/board.rs"]
mod board;
#[path = "acceptance/hud.rs"]
mod hud;
#[path = "acceptance/lifecycle.rs"]
mod lifecycle;
#[path = "acceptance/support.rs"]
mod support;
#[path = "acceptance/tray.rs"]
mod tray;
