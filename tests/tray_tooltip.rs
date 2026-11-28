//! Slice tests: the bridge and core against the fake GlazeWM, observed through the tray's effects.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use glaze_hud::Effect;
use glaze_hud::fake_glazewm::{FakeGlazeWm, monitor, window, workspace};
use serde_json::{Value, json};

/// One monitor with workspaces 1 to 4, `focused` holding focus and a window.
fn one_monitor(focused: &str) -> Vec<Value> {
    let workspaces = ["1", "2", "3", "4"]
        .iter()
        .map(|&n| {
            let windows = if n == focused { vec![window(7, "code", "Editor", true)] } else { vec![] };
            workspace(n, n == focused, n == focused, windows)
        })
        .collect();
    vec![monitor("m1", "DISPLAY1", (0, 0, 1920, 1080), true, workspaces)]
}

/// Starts glaze-hud against `fake` and collects every effect it emits.
fn start(fake: &FakeGlazeWm) -> (Arc<Mutex<Vec<Effect>>>, thread::JoinHandle<()>) {
    let effects = Arc::new(Mutex::new(Vec::new()));
    let sink = effects.clone();
    let handle = glaze_hud::start(fake.url(), move |e| sink.lock().unwrap().push(e)).unwrap();
    (effects, handle)
}

/// Waits up to 5 s for the latest tray tooltip to equal `tooltip`.
fn wait_for_tooltip(effects: &Mutex<Vec<Effect>>, tooltip: &str) -> bool {
    wait(|| {
        effects.lock().unwrap().iter().rev().find_map(|e| match e {
            Effect::Tray(t) => Some(t.tooltip.clone()),
            _ => None,
        }) == Some(tooltip.to_string())
    })
}

/// Polls `done` for up to 5 s.
fn wait(done: impl Fn() -> bool) -> bool {
    for _ in 0..500 {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn tooltip_shows_focused_workspace_on_connect_and_after_a_switch() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor("4"));
    let (effects, _) = start(&fake);
    assert!(wait_for_tooltip(&effects, "Workspace 4"));
    assert!(fake.frames().iter().any(|f| f.starts_with("sub -e ") && f.contains("workspace_activated")));

    fake.set_monitors(one_monitor("2"));
    fake.push_event(json!({"eventType": "workspace_activated"}));
    assert!(wait_for_tooltip(&effects, "Workspace 2"));
}

#[test]
fn connects_when_glazewm_starts_late() {
    let fake = FakeGlazeWm::reserve();
    fake.set_monitors(one_monitor("3"));
    let (effects, _) = start(&fake);
    thread::sleep(Duration::from_millis(500));
    assert!(effects.lock().unwrap().is_empty());
    fake.listen();
    assert!(wait_for_tooltip(&effects, "Workspace 3"));
}

#[test]
fn reconnects_when_glazewm_restarts() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor("1"));
    let (effects, _) = start(&fake);
    assert!(wait_for_tooltip(&effects, "Workspace 1"));
    fake.stop();
    fake.set_monitors(one_monitor("3"));
    fake.listen();
    assert!(wait_for_tooltip(&effects, "Workspace 3"));
}

#[test]
fn quits_on_application_exiting() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor("1"));
    let (effects, handle) = start(&fake);
    assert!(wait_for_tooltip(&effects, "Workspace 1"));
    fake.push_event(json!({"eventType": "application_exiting"}));
    assert!(wait(|| effects.lock().unwrap().contains(&Effect::Quit)));
    assert!(wait(|| handle.is_finished()));
}
