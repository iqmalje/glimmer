//! Slice tests: the bridge and a UI-owned core against the fake GlazeWM, observed through the
//! core's state and the tray's effects.

use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use glaze_hud::fake_glazewm::{FakeGlazeWm, monitor, window, workspace};
use glaze_hud::{BridgeEvent, Core, Effect};
use serde_json::{Value, json};

/// One monitor with workspaces 1 to 4, `focused` holding focus and window 7 on `holder`.
fn monitor_with(focused: &str, holder: &str) -> Vec<Value> {
    let workspaces = ["1", "2", "3", "4"]
        .iter()
        .map(|&n| {
            let windows = if n == holder { vec![window(7, "code", "Editor", true)] } else { vec![] };
            workspace(n, n == focused, n == focused, windows)
        })
        .collect();
    vec![monitor("m1", "DISPLAY1", (0, 0, 1920, 1080), true, workspaces)]
}

/// One monitor with workspaces 1 to 4, `focused` holding focus and a window.
fn one_monitor(focused: &str) -> Vec<Value> {
    monitor_with(focused, focused)
}

/// glaze-hud's core, owned by the test thread as the UI thread owns it in the app.
struct Ui {
    core: Core,
    events: Receiver<BridgeEvent>,
    effects: Vec<Effect>,
    /// Whether the bridge has stopped and dropped its sink.
    stopped: bool,
}

impl Ui {
    /// Starts glaze-hud against `fake`.
    fn start(fake: &FakeGlazeWm) -> Self {
        let (tx, events) = channel();
        let core = glaze_hud::start(fake.url(), move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        Self { core, events, effects: Vec::new(), stopped: false }
    }

    /// Applies bridge events as they arrive until `done` holds, for up to 5 s.
    fn until(&mut self, done: impl Fn(&Self) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            match self.events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(event) => self.effects.extend(self.core.apply(event, Duration::ZERO)),
                Err(RecvTimeoutError::Disconnected) => self.stopped = true,
                Err(RecvTimeoutError::Timeout) => return false,
            }
            if self.stopped && !done(self) {
                return false;
            }
        }
        true
    }

    /// Waits for the latest tray tooltip to equal `tooltip`.
    fn tooltip(&mut self, tooltip: &str) -> bool {
        self.until(|ui| {
            ui.effects.iter().rev().find_map(|e| match e {
                Effect::Tray(t) => Some(t.tooltip.as_str()),
                _ => None,
            }) == Some(tooltip)
        })
    }

    /// Waits for the core's snapshot to satisfy `matches`.
    fn snapshot(&mut self, matches: impl Fn(&glaze_hud::snapshot::Snapshot) -> bool) -> bool {
        self.until(|ui| ui.core.snapshot().is_some_and(&matches))
    }
}

#[test]
fn tooltip_shows_focused_workspace_on_connect_and_after_a_switch() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor("4"));
    let mut ui = Ui::start(&fake);
    assert!(ui.tooltip("Workspace 4"));
    assert!(fake.frames().iter().any(|f| f.starts_with("sub -e ") && f.contains("workspace_activated")));

    fake.set_monitors(one_monitor("2"));
    fake.push_event(json!({"eventType": "workspace_activated"}));
    assert!(ui.tooltip("Workspace 2"));
}

#[test]
fn a_window_move_on_the_focused_workspace_reaches_the_core() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(monitor_with("1", "1"));
    let mut ui = Ui::start(&fake);
    assert!(ui.tooltip("Workspace 1"));
    fake.set_monitors(monitor_with("1", "3"));
    fake.push_event(json!({"eventType": "focused_container_moved"}));
    let window_on = |s: &glaze_hud::snapshot::Snapshot, name: &str| {
        s.monitors[0].workspaces.iter().any(|w| w.name == name && w.windows.iter().any(|w| w.handle == 7))
    };
    assert!(ui.snapshot(|s| window_on(s, "3")));
    assert_eq!(ui.effects.len(), 1, "focus stayed, so the tray is untouched");
}

#[test]
fn paused_state_on_connect_and_after_a_toggle_from_the_ui() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor("1"));
    fake.set_paused(true);
    let mut ui = Ui::start(&fake);
    assert!(ui.snapshot(|s| s.paused));
    ui.core.send_command("wm-toggle-pause");
    assert!(ui.snapshot(|s| !s.paused));
    assert!(fake.frames().contains(&"command wm-toggle-pause".to_string()));
}

#[test]
fn connects_when_glazewm_starts_late() {
    let fake = FakeGlazeWm::reserve();
    fake.set_monitors(one_monitor("3"));
    let mut ui = Ui::start(&fake);
    thread::sleep(Duration::from_millis(500));
    assert!(ui.events.try_recv().is_err());
    fake.listen();
    assert!(ui.tooltip("Workspace 3"));
}

#[test]
fn reconnects_when_glazewm_restarts() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor("1"));
    let mut ui = Ui::start(&fake);
    assert!(ui.tooltip("Workspace 1"));
    fake.stop();
    fake.set_monitors(one_monitor("3"));
    fake.listen();
    assert!(ui.tooltip("Workspace 3"));
}

#[test]
fn quits_on_application_exiting() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor("1"));
    let mut ui = Ui::start(&fake);
    assert!(ui.tooltip("Workspace 1"));
    fake.push_event(json!({"eventType": "application_exiting"}));
    assert!(ui.until(|ui| ui.effects.contains(&Effect::Quit)));
    assert!(ui.until(|ui| ui.stopped), "the bridge stops");
}

#[test]
fn pause_tiling_sends_the_toggle_and_the_check_follows_pause_changed() {
    use glaze_hud::tray::MenuAction;
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor("1"));
    let mut ui = Ui::start(&fake);
    assert!(ui.snapshot(|_| true));
    assert!(!ui.core.menu().pause_tiling_checked);
    ui.core.menu_action(MenuAction::PauseTiling);
    assert!(fake.wait_for_frame("command wm-toggle-pause"));
    assert!(ui.until(|ui| ui.core.menu().pause_tiling_checked));
    ui.core.menu_action(MenuAction::PauseTiling);
    assert!(ui.until(|ui| !ui.core.menu().pause_tiling_checked));
}

#[test]
fn reload_sends_wm_reload_config() {
    use glaze_hud::tray::MenuAction;
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor("1"));
    let mut ui = Ui::start(&fake);
    assert!(ui.snapshot(|_| true));
    ui.core.menu_action(MenuAction::ReloadConfig);
    assert!(fake.wait_for_frame("command wm-reload-config"));
}
