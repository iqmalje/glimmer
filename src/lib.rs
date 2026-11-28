//! glaze-hud: a Rune companion app for GlazeWM.
//!
//! The spec (`docs/specs/glaze-hud.md`) describes what this becomes. Everything testable lives in
//! this library so `tests/` can drive it; `main.rs` only launches it.

pub mod bridge;
pub mod core;
pub mod fake_glazewm;
pub mod icons;
pub mod rules;
pub mod snapshot;
pub mod tray;
pub mod tray_popup;

use std::cell::RefCell;
use std::time::Instant;

pub use crate::bridge::BridgeEvent;
pub use crate::core::{Core, Effect, TrayView};

use rune::{AppSpec, Tray, Tx};

/// The app's UI-thread state: the core that views read and send actions through.
pub struct State {
    /// The app core.
    pub core: Core,
    /// The tray icon, absent in headless tests.
    pub tray: Option<Tray>,
    /// Whether the tray popup is showing.
    pub popup_open: bool,
    /// App icons for the popup, cached by process name.
    pub icons: RefCell<icons::Icons>,
    /// The clock `Core::apply` reads, started with the app.
    clock: Instant,
}

impl State {
    /// State around `core`, showing effects on `tray`.
    pub fn new(core: Core, tray: Option<Tray>) -> Self {
        Self { core, tray, popup_open: false, icons: RefCell::new(icons::Icons::new(32)), clock: Instant::now() }
    }

    /// Applies one bridge event to the core on the UI thread and carries out its effects.
    pub fn apply(&mut self, event: BridgeEvent, tx: &mut Tx) {
        for effect in self.core.apply(event, self.clock.elapsed()) {
            match effect {
                Effect::Tray(view) => self.tray.iter().for_each(|t| tray::show(t, &view)),
                Effect::Quit => tx.quit(),
            }
        }
    }
}

impl Default for State {
    /// State with a bridgeless core and no tray.
    fn default() -> Self {
        Self::new(Core::default(), None)
    }
}

/// Builds the app's window spec.
pub fn app_spec() -> AppSpec<State> {
    AppSpec::new("glaze-hud", tray_popup::SIZE, State::default, tray_popup::view)
}

/// Connects to GlazeWM at `url` and returns the core for the UI thread to own. `deliver` gets every
/// bridge event in order, on the bridge thread, to pass to the UI thread's `Core::apply`. The
/// bridge drops `deliver` once GlazeWM exits.
pub fn start(url: String, deliver: impl FnMut(BridgeEvent) + Send + 'static) -> anyhow::Result<Core> {
    let (commands, _thread) = bridge::spawn(url, deliver)?;
    Ok(Core::new(commands))
}
