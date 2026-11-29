//! glaze-hud: a Rune companion app for GlazeWM.
//!
//! The spec (`docs/specs/glaze-hud.md`) describes what this becomes. Everything testable lives in
//! this library so `tests/` can drive it; `main.rs` only launches it.

pub mod board;
pub mod bridge;
pub mod core;
pub mod fake_glazewm;
pub mod hud;
pub mod icons;
pub mod rules;
pub mod settings;
pub mod snapshot;
pub mod tray;
pub mod tray_popup;
mod workspace_style;

use std::cell::RefCell;
use std::time::Instant;

pub use crate::bridge::BridgeEvent;
pub use crate::core::{Core, Effect, MenuState, TrayView};

use rune::{AppHandle, AppSpec, Tray, Tx, WindowHandle};

/// The app's UI-thread state: the core that views read and send actions through.
pub struct State {
    /// The app core.
    pub core: Core,
    /// The tray icon, absent in headless tests.
    pub tray: Option<Tray>,
    /// Whether the tray popup is showing.
    pub popup_open: bool,
    /// The Windows accent used by the popup.
    popup_accent: rune::Color,
    /// App icons for the popup, cached by process name.
    pub icons: RefCell<icons::Icons>,
    /// Opens the board window; absent in headless tests.
    pub board: Option<WindowHandle>,
    /// Every monitor's HUD; headless unless the app sets `Huds::native`.
    pub huds: hud::Huds,
    /// The board window's editable state.
    pub board_ui: board::Board,
    /// The board window's app handle, which mirrors this state's bridge events.
    pub board_app: Option<AppHandle<State>>,
    /// The clock `Core::apply` reads, started with the app.
    clock: Instant,
}

impl State {
    /// State around `core`, showing effects on `tray`.
    pub fn new(core: Core, tray: Option<Tray>) -> Self {
        Self {
            core,
            tray,
            popup_open: false,
            popup_accent: workspace_style::fallback_accent(),
            icons: RefCell::new(icons::Icons::new(32)),
            board: None,
            huds: hud::Huds::default(),
            board_ui: board::Board::default(),
            board_app: None,
            clock: Instant::now(),
        }
    }

    /// Applies one bridge event to the core on the UI thread and carries out its effects.
    pub fn apply(&mut self, event: BridgeEvent, tx: &mut Tx) {
        if let Some(board) = &self.board_app {
            let (event, bridge, me) = (event.clone(), self.core.clone_bridge(), board.clone());
            board.update(move |s: &mut State, tx| {
                s.core.bridge_from(&bridge);
                s.board_ui.handle.get_or_insert(me);
                s.apply(event, tx);
            });
        }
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
                Effect::Quit => {
                    // Rune's quit ends the process at once, so the workers finish first.
                    self.core.shutdown();
                    tx.quit();
                }
                Effect::OpenBoard => {
                    self.board_app.iter().for_each(|b| b.update(|s: &mut State, _| s.reset_board()));
                    self.board.iter().for_each(|b| b.open());
                }
                Effect::Hud { monitor, position } => self.huds.show(monitor, position),
            }
        }
        // GlazeWM's monitor events re-query the snapshot, so this follows monitor changes.
        if let Some(snapshot) = self.core.snapshot() {
            self.huds.sync(snapshot, self.core.settings().hud_position);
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

/// Builds the app's window spec.
pub fn app_spec() -> AppSpec<State> {
    AppSpec::new("glaze-hud", tray_popup::SIZE, State::default, tray_popup::view)
}

/// Connects to GlazeWM at `url` and returns the core for the UI thread to own. `deliver` gets every
/// bridge event in order, on the bridge thread, to pass to the UI thread's `Core::apply`. The
/// bridge drops `deliver` once GlazeWM exits or `Core::shutdown` stops it.
pub fn start(url: String, deliver: impl FnMut(BridgeEvent) + Send + 'static) -> anyhow::Result<Core> {
    let (commands, thread) = bridge::spawn(url, deliver)?;
    Ok(Core::new(commands, thread))
}
