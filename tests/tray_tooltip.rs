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
    assert_eq!(ui.effects.len(), 2, "focus stayed, so only the HUD joins the first tray update");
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

/// A headless popup over a UI-owned `State` fed by the fake GlazeWM.
mod popup {
    use super::*;
    use glaze_hud::{State, tray_popup};
    use rune::{Env, Key, KeyEvent, Runtime};

    fn open_popup(fake: &FakeGlazeWm) -> Runtime<State> {
        let mut ui = Ui::start(fake);
        assert!(ui.snapshot(|s| !s.monitors.is_empty()));
        let mut state = State::new(ui.core, None);
        state.popup_open = true;
        // Sized as `tray_popup::open` sizes the window.
        let size = state.core.snapshot().map_or(tray_popup::SIZE, tray_popup::size);
        let mut rt = Runtime::new(state, tray_popup::view, size, Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        rt
    }

    fn keys(rt: &Runtime<State>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.key).collect()
    }

    #[test]
    fn lists_monitors_left_to_right_with_deduplicated_icons_and_focus_click_closes() {
        let fake = FakeGlazeWm::start();
        let ws = |name: &str, on: bool, wins| workspace(name, on, on, wins);
        let w = |h, p| window(h, p, p, false);
        fake.set_monitors(vec![
            monitor("right", "D2", (1920, 0, 1920, 1080), false, vec![ws("3", true, vec![])]),
            monitor(
                "left",
                "D1",
                (0, 0, 1920, 1080),
                true,
                vec![ws("1", true, vec![w(1, "code"), w(2, "code"), w(3, "chrome")]), ws("2", false, vec![])],
            ),
        ]);
        let mut rt = open_popup(&fake);
        let k = keys(&rt);
        let pos = |key: &str| k.iter().position(|x| x == key).unwrap_or_else(|| panic!("missing {key}: {k:?}"));
        assert!(pos("monitor:left") < pos("monitor:right"));
        assert!(pos("workspace:1") < pos("workspace:2") && pos("workspace:2") < pos("monitor:right") + 5);
        assert_eq!(k.iter().filter(|x| x.starts_with("icon:1:")).count(), 2, "code appears once");

        let (x, y) = rt.find("workspace:3").unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.popup_open == false);
        let sent = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(20));
            fake.frames().contains(&"command focus --workspace 3".to_string())
        });
        assert!(sent);
    }

    /// The element keyed `key`.
    fn element(rt: &Runtime<State>, key: &str) -> rune::ElementInfo {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing {key}"))
    }

    #[test]
    fn fits_its_content_highlights_the_focused_workspace_and_keeps_names_clear_of_icons() {
        let fake = FakeGlazeWm::start();
        let ws = |name: &str, on: bool, wins| workspace(name, on, on, wins);
        // Handle 0 has no executable, so its icon is the lettered fallback tile.
        let workspaces = vec![
            ws("Main", false, vec![window(1, "code", "code", false)]),
            ws("B", false, vec![]),
            ws("C", false, vec![]),
            ws("Gaming", true, vec![window(0, "steam", "Steam", true)]),
            ws("S", false, vec![]),
        ];
        fake.set_monitors(vec![monitor("m1", "D1", (0, 0, 1920, 1080), true, workspaces)]);
        let rt = open_popup(&fake);

        let [x, y, w, h] = element(&rt, "monitor:m1").rect;
        let (width, height) = tray_popup::size(rt.state.core.snapshot().unwrap());
        // The name's width is estimated, so the window may be a few points wider than its content.
        assert!((0.0..8.0).contains(&(width - (x + w + x))) && (y + h + y - height).abs() < 0.5, "content {x},{y} {w}x{h} in {width}x{height}");
        assert!(width < 300.0 && height < 300.0, "{width}x{height}");

        let (row, other) = (element(&rt, "workspace:Gaming"), element(&rt, "workspace:Main"));
        assert_eq!(other.fill.a, 0.0, "no opaque per-row box");
        let glass = element(&rt, "tray-marker:Gaming");
        assert!(glass.fill.a > 0.05 && glass.fill.a < 0.2, "glass fill {:?}", glass.fill);
        assert!((glass.rect[0] - row.rect[0]).abs() < 1.0 && (glass.rect[2] - row.rect[2]).abs() < 1.0, "glass {:?} covers row {:?}", glass.rect, row.rect);
        assert!(rt.find("tray-marker:Main").is_none());

        let label = element(&rt, "workspace-label:Gaming");
        let icon = element(&rt, "icon:Gaming:steam");
        let text_w = label.text_size.unwrap()[0];
        assert!(text_w <= label.rect[2] + 0.5 || label.text_cut, "text {text_w} in {:?}", label.rect);
        assert!(icon.rect[0] >= label.rect[0] + label.rect[2], "label {:?}, icon {:?}", label.rect, icon.rect);
        assert!(icon.rect[0] - (label.rect[0] + label.rect[2]) < 16.0, "name hugs its icons: label {:?}, icon {:?}", label.rect, icon.rect);

        assert_eq!(element(&rt, "letter:icon:Gaming:steam").text.as_deref(), Some("S"));
    }

    #[test]
    fn escape_and_losing_focus_close_it() {
        let fake = FakeGlazeWm::start();
        fake.set_monitors(one_monitor("1"));
        let mut rt = open_popup(&fake);
        rt.update(|_, tx| tx.focus("tray-popup", false));
        rt.frame(1.0 / 60.0);
        rt.key(KeyEvent::from(Key::Escape));
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.popup_open);

        let mut rt = open_popup(&fake);
        rt.window_focus(false);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.popup_open);
    }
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


/// Focus changes send the tray a legible badge label and preserve the display name in the tooltip.
#[test]
fn tray_badge_uses_short_names_or_the_workspace_number() {
    let fake = FakeGlazeWm::start();
    let named = |focused| {
        let mut monitors = one_monitor(focused);
        monitors[0]["children"][0]["displayName"] = json!("Dev");
        monitors[0]["children"][1]["displayName"] = json!("A very long workspace name");
        monitors[0]["children"][2]["displayName"] = json!("WD");
        monitors[0]["children"][3]["displayName"] = json!("WD");
        monitors
    };
    fake.set_monitors(named("3"));
    let mut ui = Ui::start(&fake);
    for (count, (name, tooltip, label)) in [
        ("3", "Workspace WD", "WD"),
        ("4", "Workspace WD", "WD"),
        ("2", "Workspace A very long workspace name", "2"),
        ("1", "Workspace Dev", "1"),
    ].into_iter().enumerate() {
        fake.set_monitors(named(name));
        fake.push_event(json!({"eventType": "focus_changed"}));
        assert!(ui.snapshot(|s| s.focused_workspace().is_some_and(|w| w.name == name)));
        assert!(ui.tooltip(tooltip));
        assert_eq!(ui.effects.iter().filter(|e| matches!(e, Effect::Tray(_))).count(), count + 1);
        let view = ui.effects.iter().rev().find_map(|effect| match effect {
            Effect::Tray(view) => Some(view),
            _ => None,
        }).unwrap();
        assert_eq!(view.label, label);
        assert_ne!(glaze_hud::tray::tile(label), glaze_hud::tray::tile("-"));
    }
}
