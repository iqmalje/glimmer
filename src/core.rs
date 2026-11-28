//! The app core: turns the bridge's events into effects for the UI, and sends the UI's actions to
//! GlazeWM. Plain Rust, no Rune or Win32. The UI thread owns it; views read its state.
//!
//! Time is injected: every input carries `now`, the caller's clock reading, so tests can drive it.

use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use crate::bridge::BridgeEvent;
use crate::rules::{Assignments, RulesFile};
use crate::settings::{HudPosition, Settings};
use crate::snapshot::{Monitor, Snapshot};
use crate::tray::MenuAction;

/// What the tray icon shows.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayView {
    /// The text drawn on the icon: the focused workspace's name.
    pub label: String,
    /// The hover tooltip: "Workspace <name>".
    pub tooltip: String,
}

/// The checkmarks of the tray menu.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuState {
    /// "Show HUD".
    pub show_hud: bool,
    /// "HUD at top".
    pub hud_at_top: bool,
    /// "Pause tiling": GlazeWM is paused.
    pub pause_tiling_checked: bool,
}

/// Something the UI must do in response to an event.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Redraw the tray icon.
    Tray(TrayView),
    /// Quit glaze-hud.
    Quit,
    /// Open the board window.
    OpenBoard,
    /// Show `monitor`'s HUD at `position`, restarting its timer.
    Hud {
        /// The monitor whose HUD shows, with its workspaces as they are now.
        monitor: Monitor,
        /// Where the HUD sits on it.
        position: HudPosition,
    },
}

/// The app core's state.
#[derive(Debug, Default)]
pub struct Core {
    snapshot: Option<Snapshot>,
    updated_at: Option<Duration>,
    loaded_config_path: Option<PathBuf>,
    /// The bridge's command channel; `None` for a core with no bridge.
    commands: Option<Sender<String>>,
    settings: Settings,
    /// Where `settings` are saved; `None` keeps them in memory only.
    settings_path: Option<PathBuf>,
    /// Where `wm-reload-config` replies go while a rules save waits for one.
    reload_replies: Option<Sender<Result<(), String>>>,
}

impl Core {
    /// A core that sends commands on the bridge's command channel.
    pub fn new(commands: Sender<String>) -> Self {
        Self { commands: Some(commands), ..Self::default() }
    }

    /// Loads the settings from `path` and saves every change there.
    pub fn with_settings_file(mut self, path: PathBuf) -> Self {
        self.settings = Settings::load(&path);
        self.settings_path = Some(path);
        self
    }

    /// The current settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The tray menu's checkmarks.
    pub fn menu(&self) -> MenuState {
        MenuState {
            show_hud: self.settings.hud_enabled,
            hud_at_top: self.settings.hud_position == HudPosition::Top,
            pause_tiling_checked: self.snapshot.as_ref().is_some_and(|s| s.paused),
        }
    }

    /// Carries out the tray menu item `action` and returns the effects it causes.
    pub fn menu_action(&mut self, action: MenuAction) -> Vec<Effect> {
        match action {
            MenuAction::ShowHud => self.settings.hud_enabled = !self.settings.hud_enabled,
            MenuAction::HudAtTop => {
                self.settings.hud_position = match self.settings.hud_position {
                    HudPosition::Top => HudPosition::Bottom,
                    HudPosition::Bottom => HudPosition::Top,
                }
            }
            MenuAction::PauseTiling => self.send_command("wm-toggle-pause"),
            MenuAction::ReloadConfig => self.send_command("wm-reload-config"),
            MenuAction::DefaultApps => return vec![Effect::OpenBoard],
            MenuAction::Quit => return vec![Effect::Quit],
        }
        if matches!(action, MenuAction::ShowHud | MenuAction::HudAtTop) {
            if let Some(path) = &self.settings_path {
                if let Err(e) = self.settings.save(path) {
                    tracing::warn!("cannot save settings: {e:#}");
                }
            }
        }
        vec![]
    }

    /// A core with this one's bridge and nothing else, for `bridge_from` in another window.
    pub fn clone_bridge(&self) -> Core {
        Core { commands: self.commands.clone(), ..Core::default() }
    }

    /// Shares `other`'s bridge when this core has none, so a second window can send commands.
    pub fn bridge_from(&mut self, other: &Core) {
        if self.commands.is_none() {
            self.commands = other.commands.clone();
        }
    }

    /// Saves `assignments` to the rules file on a worker thread, reloading GlazeWM and waiting for
    /// its reply (fed through `apply`); a rejected reload restores the file. `done` gets the result.
    pub fn save_rules(
        &mut self,
        assignments: Assignments,
        done: impl FnOnce(anyhow::Result<()>) + Send + 'static,
    ) -> anyhow::Result<()> {
        let file = self.rules_file()?;
        let commands = self.commands.clone().ok_or_else(|| anyhow::anyhow!("not connected to GlazeWM"))?;
        let (replies, rx) = channel();
        self.reload_replies = Some(replies);
        std::thread::spawn(move || {
            done(file.save(&assignments, || {
                commands.send("wm-reload-config".into())?;
                let reply = rx.recv_timeout(Duration::from_secs(10))?;
                reply.map_err(|e| anyhow::anyhow!(e))
            }))
        });
        Ok(())
    }

    /// Sends a GlazeWM command (without the `command ` prefix, e.g. `wm-toggle-pause`). Its reply
    /// comes back through `apply` as `BridgeEvent::CommandReply`.
    pub fn send_command(&self, command: &str) {
        if self.commands.as_ref().is_none_or(|c| c.send(command.to_string()).is_err()) {
            tracing::warn!("no bridge to send {command:?} to");
        }
    }

    /// Applies one bridge event at time `now` and returns the effects it causes.
    pub fn apply(&mut self, event: BridgeEvent, now: Duration) -> Vec<Effect> {
        let snapshot = match event {
            BridgeEvent::Exiting => return vec![Effect::Quit],
            BridgeEvent::UserConfigChanged(path) => {
                self.loaded_config_path = Some(path);
                return vec![];
            }
            BridgeEvent::CommandReply { command, result } => {
                if command == "wm-reload-config" {
                    self.reload_replies.iter().for_each(|r| drop(r.send(result.clone())));
                }
                if let Err(e) = result {
                    tracing::warn!("GlazeWM rejected {command:?}: {e}");
                }
                return vec![];
            }
            BridgeEvent::Snapshot(s) => s,
        };
        let focused = |s: &Snapshot| s.focused_workspace().map(|w| w.label().to_string());
        let label = focused(&snapshot);
        let changed = label != self.snapshot.as_ref().and_then(focused);
        let mut effects = Vec::new();
        if let Some(label) = label.filter(|_| changed) {
            effects.push(Effect::Tray(TrayView { tooltip: format!("Workspace {label}"), label }));
        }
        if let Some(previous) = self.snapshot.as_ref().filter(|_| self.settings.hud_enabled) {
            let mut affected = snapshot.switched_monitor(previous).into_iter().collect::<Vec<_>>();
            for m in snapshot.moved_monitors(previous) {
                if !affected.iter().any(|a| a.id == m.id) {
                    affected.push(m);
                }
            }
            for monitor in affected.into_iter().filter(|m| !m.is_covered()) {
                effects.push(Effect::Hud { monitor: monitor.clone(), position: self.settings.hud_position });
            }
        }
        self.snapshot = Some(snapshot);
        self.updated_at = Some(now);
        effects
    }

    /// Select the rules file using GlazeWM's latest reported path or the startup environment.
    pub fn rules_file(&self) -> anyhow::Result<RulesFile> {
        match &self.loaded_config_path {
            Some(path) => Ok(RulesFile::new(path.clone())),
            None => RulesFile::from_env(),
        }
    }

    /// The latest snapshot, once connected.
    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    /// When the latest snapshot arrived, by the injected clock.
    pub fn updated_at(&self) -> Option<Duration> {
        self.updated_at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_glazewm::{monitor, workspace};
    use serde_json::json;

    fn snap(focused: &str) -> BridgeEvent {
        let ws = ["1", "2"].iter().map(|&n| workspace(n, n == focused, n == focused, vec![])).collect();
        BridgeEvent::Snapshot(Snapshot::from_monitors(&json!([monitor("m", "D", (0, 0, 1, 1), true, ws)]), false))
    }

    fn tray(name: &str) -> Effect {
        Effect::Tray(TrayView { label: name.into(), tooltip: format!("Workspace {name}") })
    }

    #[test]
    fn tray_updates_only_when_the_focused_workspace_changes() {
        let mut core = Core::default();
        let t = Duration::from_secs;
        assert_eq!(core.apply(snap("1"), t(1)), [tray("1")]);
        assert_eq!(core.apply(snap("1"), t(2)), []);
        assert_eq!(core.apply(snap("2"), t(3)).first(), Some(&tray("2")));
        assert_eq!(core.updated_at(), Some(t(3)));
        assert_eq!(core.snapshot().and_then(|s| s.focused_workspace()).map(|w| w.label()), Some("2"));
    }

    /// The monitor `m` with workspaces 1 and 2, `focused` holding focus.
    fn monitor_of(focused: &str) -> Monitor {
        match snap(focused) {
            BridgeEvent::Snapshot(s) => s.monitors[0].clone(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_switch_shows_its_monitors_hud_unless_the_hud_is_off() {
        let mut core = Core::default();
        let t = Duration::from_secs;
        assert_eq!(core.apply(snap("1"), t(1)), [tray("1")], "connecting is no switch");
        let hud = Effect::Hud { monitor: monitor_of("2"), position: HudPosition::Bottom };
        assert_eq!(core.apply(snap("2"), t(2)), [tray("2"), hud]);
        assert_eq!(core.apply(snap("2"), t(3)), []);
        core.menu_action(MenuAction::ShowHud);
        assert_eq!(core.apply(snap("1"), t(4)), [tray("1")]);
        core.menu_action(MenuAction::ShowHud);
        core.menu_action(MenuAction::HudAtTop);
        let hud = Effect::Hud { monitor: monitor_of("2"), position: HudPosition::Top };
        assert_eq!(core.apply(snap("2"), t(5)), [tray("2"), hud]);
    }

    #[test]
    fn no_hud_while_the_focused_window_covers_its_monitor() {
        let mut game = crate::fake_glazewm::window(9, "game", "Game", true);
        for (key, value) in [("x", 0), ("y", 0), ("width", 1), ("height", 1)] {
            game[key] = json!(value);
        }
        let ws = vec![workspace("1", false, false, vec![]), workspace("2", true, true, vec![game])];
        let fullscreen = Snapshot::from_monitors(&json!([monitor("m", "D", (0, 0, 1, 1), true, ws)]), false);
        let mut core = Core::default();
        core.apply(snap("1"), Duration::ZERO);
        assert_eq!(core.apply(BridgeEvent::Snapshot(fullscreen), Duration::ZERO), [tray("2")]);
    }

    #[test]
    fn menu_toggles_persist_and_commands_go_to_the_bridge() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut core = Core::new(tx).with_settings_file(path.clone());
        assert_eq!(core.menu(), MenuState { show_hud: true, hud_at_top: false, pause_tiling_checked: false });
        core.menu_action(MenuAction::ShowHud);
        core.menu_action(MenuAction::HudAtTop);
        let reloaded = Core::default().with_settings_file(path);
        assert_eq!(reloaded.menu(), MenuState { show_hud: false, hud_at_top: true, pause_tiling_checked: false });
        core.menu_action(MenuAction::PauseTiling);
        core.menu_action(MenuAction::ReloadConfig);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["wm-toggle-pause", "wm-reload-config"]);
        assert_eq!(core.menu_action(MenuAction::DefaultApps), [Effect::OpenBoard]);
        assert_eq!(core.menu_action(MenuAction::Quit), [Effect::Quit]);
    }

    #[test]
    fn exiting_quits() {
        assert_eq!(Core::default().apply(BridgeEvent::Exiting, Duration::ZERO), [Effect::Quit]);
    }
}
