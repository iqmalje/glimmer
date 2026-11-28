//! The spec's 13 acceptance scenarios, available with `cargo test --features acceptance`.
//!
//! The in-progress public seams are `core::Session::start` (IPC URL, settings path, config path
//! and injected clock), `Session::snapshot`, `Session::open_tray_popup`, `Session::tray_menu`
//! and `Session::tray_menu_action`. The menu exposes `pause_tiling_checked` and uses
//! `tray::MenuAction::{PauseTiling, DefaultApps}`. The three surfaces expose `app_spec` with a
//! session (and a monitor ID for the HUD). `rules::read_assignments` reads managed config text,
//! and the settings fixture uses `hud_enabled`. The view keys are specified at their assertions.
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
