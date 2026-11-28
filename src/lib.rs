//! glaze-hud: a Rune companion app for GlazeWM.
//!
//! The spec (`docs/specs/glaze-hud.md`) describes what this becomes. Everything testable lives in
//! this library so `tests/` can drive it; `main.rs` only launches it.

pub mod bridge;
pub mod core;
pub mod fake_glazewm;
pub mod hud;
pub mod icons;
pub mod rules;
pub mod settings;
pub mod snapshot;
pub mod tray;

use std::time::Instant;

pub use crate::bridge::BridgeEvent;
pub use crate::core::{Core, Effect, MenuState, TrayView};

use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, Tray, Tx, WindowHandle, col, text};

/// The app's UI-thread state: the core that views read and send actions through.
pub struct State {
    /// The app core.
    pub core: Core,
    /// The tray icon, absent in headless tests.
    pub tray: Option<Tray>,
    /// Opens the board window; absent in headless tests.
    pub board: Option<WindowHandle>,
    /// Every monitor's HUD; headless unless the app sets `Huds::native`.
    pub huds: hud::Huds,
    /// The clock `Core::apply` reads, started with the app.
    clock: Instant,
}

impl State {
    /// State around `core`, showing effects on `tray`.
    pub fn new(core: Core, tray: Option<Tray>) -> Self {
        Self { core, tray, board: None, huds: hud::Huds::default(), clock: Instant::now() }
    }

    /// Applies one bridge event to the core on the UI thread and carries out its effects.
    pub fn apply(&mut self, event: BridgeEvent, tx: &mut Tx) {
        let effects = self.core.apply(event, self.clock.elapsed());
        self.run(effects, tx);
    }

    /// Carries out the tray menu item `action` on the core.
    pub fn menu_action(&mut self, action: tray::MenuAction, tx: &mut Tx) {
        let effects = self.core.menu_action(action);
        self.run(effects, tx);
    }

    /// Carries out `effects`, matches the HUD overlays to the monitors, then brings the tray
    /// menu's checkmarks up to date.
    fn run(&mut self, effects: Vec<Effect>, tx: &mut Tx) {
        for effect in effects {
            match effect {
                Effect::Tray(view) => self.tray.iter().for_each(|t| tray::show(t, &view)),
                Effect::Quit => tx.quit(),
                Effect::OpenBoard => self.board.iter().for_each(|b| b.open()),
                Effect::Hud { monitor, position } => self.huds.show(monitor, position),
            }
        }
        // GlazeWM's monitor events re-query the snapshot, so this follows monitor changes.
        if let Some(snapshot) = self.core.snapshot() {
            self.huds.sync(snapshot);
        }
        self.tray.iter().for_each(|t| tray::show_menu(t, &self.core.menu()));
    }
}

impl Default for State {
    /// State with a bridgeless core and no tray.
    fn default() -> Self {
        Self::new(Core::default(), None)
    }
}

/// Placeholder view proving Rune builds and renders on this machine.
pub fn view(_: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    col()
        .w_full()
        .h_full()
        .center()
        .fill(t.bg)
        .child(text("glaze-hud").key("title").font(type_::TITLE).color(t.text))
}

/// The board window's placeholder view, until the board lands.
pub fn board_view(_: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    col().w_full().h_full().center().fill(t.bg).child(text("Default apps").key("board-title").font(type_::TITLE).color(t.text))
}

/// Builds the app's window spec.
pub fn app_spec() -> AppSpec<State> {
    AppSpec::new("glaze-hud", (320.0, 200.0), State::default, view)
}

/// Connects to GlazeWM at `url` and returns the core for the UI thread to own. `deliver` gets every
/// bridge event in order, on the bridge thread, to pass to the UI thread's `Core::apply`. The
/// bridge drops `deliver` once GlazeWM exits.
pub fn start(url: String, deliver: impl FnMut(BridgeEvent) + Send + 'static) -> anyhow::Result<Core> {
    let (commands, _thread) = bridge::spawn(url, deliver)?;
    Ok(Core::new(commands))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn placeholder_view_renders_headless() {
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(State::default(), view, (320.0, 200.0), env);
        rt.frame(0.0);
        let title = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("title"))
            .and_then(|e| e.text);
        assert_eq!(title.as_deref(), Some("glaze-hud"));
    }
}
