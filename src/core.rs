//! The app core: turns the bridge's events into effects for the UI, and sends the UI's actions to
//! GlazeWM. Plain Rust, no Rune or Win32. The UI thread owns it; views read its state.
//!
//! Time is injected: every input carries `now`, the caller's clock reading, so tests can drive it.

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

use crate::bridge::BridgeEvent;
use crate::rules::RulesFile;
use crate::snapshot::Snapshot;

/// What the tray icon shows.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayView {
    /// The text drawn on the icon: the focused workspace's name.
    pub label: String,
    /// The hover tooltip: "Workspace <name>".
    pub tooltip: String,
}

/// Something the UI must do in response to an event.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Redraw the tray icon.
    Tray(TrayView),
    /// Quit glaze-hud.
    Quit,
}

/// The app core's state.
#[derive(Debug, Default)]
pub struct Core {
    snapshot: Option<Snapshot>,
    updated_at: Option<Duration>,
    loaded_config_path: Option<PathBuf>,
    /// The bridge's command channel; `None` for a core with no bridge.
    commands: Option<Sender<String>>,
}

impl Core {
    /// A core that sends commands on the bridge's command channel.
    pub fn new(commands: Sender<String>) -> Self {
        Self { commands: Some(commands), ..Self::default() }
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
                // shortcut: failures are only logged; the board will act on its reload's reply.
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
        self.snapshot = Some(snapshot);
        self.updated_at = Some(now);
        match label {
            Some(label) if changed => {
                vec![Effect::Tray(TrayView { tooltip: format!("Workspace {label}"), label })]
            }
            _ => vec![],
        }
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
        assert_eq!(core.apply(snap("2"), t(3)), [tray("2")]);
        assert_eq!(core.updated_at(), Some(t(3)));
        assert_eq!(core.snapshot().and_then(|s| s.focused_workspace()).map(|w| w.label()), Some("2"));
    }

    #[test]
    fn exiting_quits() {
        assert_eq!(Core::default().apply(BridgeEvent::Exiting, Duration::ZERO), [Effect::Quit]);
    }
}
