//! Slice tests: the bridge and a UI-owned core against the fake GlazeWM, routing HUD effects to
//! headless HUD views as the app does.

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use glaze_hud::fake_glazewm::{FakeGlazeWm, monitor, window, workspace};
use glaze_hud::hud::{self, Hud, Huds};
use glaze_hud::snapshot::Snapshot;
use glaze_hud::{BridgeEvent, Core, Effect};
use rune::{Env, Runtime};
use serde_json::{Value, json};

/// Monitor `id` at `x` with workspaces `names`, `shown` displayed, focused when `focus`, and
/// `windows` as `(workspace, handle, process, focused)`.
fn screen(id: &str, x: i32, names: &[&str], shown: &str, focus: bool, windows: &[(&str, u64, &str, bool)]) -> Value {
    let workspaces = names
        .iter()
        .map(|&n| {
            let on = windows.iter().filter(|w| w.0 == n).map(|&(_, h, p, f)| window(h, p, p, f)).collect();
            workspace(n, focus && n == shown, n == shown, on)
        })
        .collect();
    monitor(id, id, (x, 0, 1920, 1080), focus, workspaces)
}

/// glaze-hud's core and HUDs, owned by the test thread as the UI thread owns them in the app.
struct Ui {
    core: Core,
    huds: Huds,
    events: Receiver<BridgeEvent>,
    _dir: tempfile::TempDir,
}

impl Ui {
    /// Starts glaze-hud against `fake` with settings file text `settings`.
    fn start(fake: &FakeGlazeWm, settings: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, settings).unwrap();
        let (tx, events) = channel();
        let core = glaze_hud::start(fake.url(), move |e| {
            let _ = tx.send(e);
        })
        .unwrap()
        .with_settings_file(path);
        let mut ui = Self { core, huds: Huds::default(), events, _dir: dir };
        assert!(ui.until(|_| true), "initial snapshot");
        ui
    }

    /// A headless HUD view for monitor `id`.
    fn hud(&mut self, id: &str) -> Runtime<Hud> {
        let mut rt = hud::app(self.huds.feed(id), (0.0, 0.0)).headless_runtime((960.0, 180.0), Env::default());
        rt.frame(0.0);
        rt
    }

    /// Applies bridge events, routing HUD effects as `State` does, until the snapshot satisfies
    /// `done` (5 s at most).
    fn until(&mut self, done: impl Fn(&Snapshot) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.core.snapshot().is_some_and(&done) {
            let Ok(event) = self.events.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
                return false;
            };
            for effect in self.core.apply(event, Duration::ZERO) {
                if let Effect::Hud { monitor, position } = effect {
                    self.huds.show(monitor, position);
                }
            }
            if let Some(snapshot) = self.core.snapshot() {
                self.huds.sync(snapshot, self.core.settings().hud_position);
            }
        }
        true
    }
}

/// Makes `fake` show `monitors`, sends `event`, and waits until `ui` applies a snapshot where
/// `done` holds.
fn publish(fake: &FakeGlazeWm, ui: &mut Ui, monitors: Vec<Value>, event: &str, done: impl Fn(&Snapshot) -> bool) {
    fake.set_monitors(monitors);
    fake.push_event(json!({ "eventType": event }));
    assert!(ui.until(done), "glaze-hud did not apply the {event} snapshot");
}

/// Whether workspace `name` holds focus.
fn focused(name: &'static str) -> impl Fn(&Snapshot) -> bool {
    move |s| s.focused_workspace().is_some_and(|w| w.name == name)
}

/// The keyed element, when laid out and visible.
fn visible(rt: &Runtime<Hud>, key: &str) -> Option<rune::runtime::ElementInfo> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && e.opacity * e.layer_opacity > 0.01 && e.visible[2] > 0.0)
}

/// Steps `rt`'s virtual clock by `secs` in 10 ms frames.
fn run(rt: &mut Runtime<Hud>, secs: f64) {
    for _ in 0..(secs * 100.0).round() as usize {
        rt.frame(0.01);
    }
}

/// The glass box covers workspace `name`'s whole group.
fn marker_on(rt: &Runtime<Hud>, name: &str) -> bool {
    let (Some(m), Some(w)) = (visible(rt, "marker"), visible(rt, &format!("workspace:{name}"))) else { return false };
    (m.rect[0] - w.rect[0]).abs() < 1.0 && (m.rect[2] - w.rect[2]).abs() < 1.0
}

/// The visible workspace labels, left to right.
fn labels(rt: &Runtime<Hud>) -> Vec<String> {
    let mut cells: Vec<_> = rt
        .elements()
        .into_iter()
        .filter_map(|e| {
            let name = e.key.as_deref()?.strip_prefix("workspace:")?;
            Some((e.rect[0], visible(rt, &format!("workspace-label:{name}"))?.text?))
        })
        .collect();
    cells.sort_by(|a, b| a.0.total_cmp(&b.0));
    cells.into_iter().map(|(_, l)| l).collect()
}

const ONE: [&str; 3] = ["1", "2", "3"];

#[test]
fn a_switch_on_one_monitor_shows_its_workspaces_icons_and_marker_then_hides() {
    let fake = FakeGlazeWm::start();
    let apps = [("1", 41, "chrome", true), ("2", 42, "code", false)];
    fake.set_monitors(vec![screen("A", 0, &ONE, "1", true, &apps)]);
    let mut ui = Ui::start(&fake, "");
    let mut a = ui.hud("A");
    run(&mut a, 0.3);
    assert!(visible(&a, "hud").is_none(), "connecting shows nothing");

    let apps = [("1", 41, "chrome", false), ("2", 42, "code", true)];
    publish(&fake, &mut ui, vec![screen("A", 0, &ONE, "2", true, &apps)], "workspace_activated", focused("2"));
    run(&mut a, 0.3);
    assert!(visible(&a, "hud").is_some());
    assert_eq!(labels(&a), ONE);
    assert!(marker_on(&a, "2"));
    assert!(visible(&a, "icon:1:chrome").is_some());
    assert!(visible(&a, "icon:2:code").is_some());

    run(&mut a, 0.7);
    publish(&fake, &mut ui, vec![screen("A", 0, &ONE, "3", true, &apps)], "workspace_activated", focused("3"));
    run(&mut a, 1.0);
    assert!(visible(&a, "hud").is_some(), "the second switch restarted the timer");
    assert!(marker_on(&a, "3"));
    run(&mut a, 1.0);
    assert!(visible(&a, "hud").is_none(), "hidden once the fade ends");
}

#[test]
fn a_switch_on_one_of_two_monitors_shows_only_that_monitors_hud() {
    let fake = FakeGlazeWm::start();
    let (left, right) = (["1", "2", "3", "4", "5"], ["6", "7", "8", "9", "10"]);
    fake.set_monitors(vec![screen("A", 0, &left, "1", true, &[]), screen("B", 1920, &right, "6", false, &[])]);
    let mut ui = Ui::start(&fake, "");
    let (mut a, mut b) = (ui.hud("A"), ui.hud("B"));

    let monitors = vec![screen("A", 0, &left, "1", false, &[]), screen("B", 1920, &right, "7", true, &[])];
    publish(&fake, &mut ui, monitors, "workspace_activated", focused("7"));
    for _ in 0..30 {
        a.frame(0.01);
        b.frame(0.01);
        assert!(visible(&a, "hud").is_none(), "monitor A stays quiet");
    }
    assert!(visible(&b, "hud").is_some());
    assert_eq!(labels(&b), right);
    assert!(marker_on(&b, "7"));
}

#[test]
fn sending_a_window_to_another_monitor_shows_the_destination_hud_with_its_icon() {
    let fake = FakeGlazeWm::start();
    let (left, right) = (["1", "2"], ["6", "7"]);
    let before = [("1", 41, "chrome", true)];
    fake.set_monitors(vec![screen("A", 0, &left, "1", true, &before), screen("B", 1920, &right, "6", false, &[])]);
    let mut ui = Ui::start(&fake, "");
    let (mut a, mut b) = (ui.hud("A"), ui.hud("B"));

    let after = [("7", 41, "chrome", true)];
    let monitors = vec![screen("A", 0, &left, "1", true, &[]), screen("B", 1920, &right, "6", false, &after)];
    publish(&fake, &mut ui, monitors, "focus_changed", |s| s.monitors[1].workspaces[1].windows.len() == 1);
    run(&mut a, 0.3);
    run(&mut b, 0.3);
    assert!(visible(&a, "hud").is_none(), "the source monitor stays quiet");
    assert!(visible(&b, "hud").is_some());
    assert!(visible(&b, "icon:7:chrome").is_some());
}

#[test]
fn a_switch_and_a_move_in_one_snapshot_show_both_monitors() {
    let fake = FakeGlazeWm::start();
    let (left, right) = (["1", "2"], ["6", "7"]);
    fake.set_monitors(vec![screen("A", 0, &left, "1", true, &[]), screen("B", 1920, &right, "6", false, &[("6", 41, "chrome", false)])]);
    let mut ui = Ui::start(&fake, "");
    let (mut a, mut b) = (ui.hud("A"), ui.hud("B"));

    let monitors = vec![screen("A", 0, &left, "2", true, &[]), screen("B", 1920, &right, "6", false, &[("7", 41, "chrome", false)])];
    publish(&fake, &mut ui, monitors, "workspace_activated", focused("2"));
    run(&mut a, 0.3);
    run(&mut b, 0.3);
    assert!(visible(&a, "hud").is_some());
    assert!(visible(&b, "hud").is_some());
}

#[test]
fn a_switch_with_the_hud_off_shows_nothing() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(vec![screen("A", 0, &ONE, "1", true, &[])]);
    let mut ui = Ui::start(&fake, "hud_enabled = false
");
    let mut a = ui.hud("A");
    publish(&fake, &mut ui, vec![screen("A", 0, &ONE, "2", true, &[])], "workspace_activated", focused("2"));
    for _ in 0..30 {
        a.frame(0.01);
        assert!(visible(&a, "hud").is_none());
    }
}

#[test]
fn focus_moving_within_a_workspace_shows_nothing() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(vec![screen("A", 0, &ONE, "1", true, &[("1", 41, "chrome", true), ("1", 42, "code", false)])]);
    let mut ui = Ui::start(&fake, "");
    let mut a = ui.hud("A");
    let apps = [("1", 41, "chrome", false), ("1", 42, "code", true)];
    let code_focused = |s: &Snapshot| s.monitors[0].workspaces[0].windows.iter().any(|w| w.handle == 42 && w.has_focus);
    publish(&fake, &mut ui, vec![screen("A", 0, &ONE, "1", true, &apps)], "focus_changed", code_focused);
    for _ in 0..30 {
        a.frame(0.01);
        assert!(visible(&a, "hud").is_none());
    }
}

/// A switch lays out a compact capsule, then rapidly switching back retargets its marker in place.
#[test]
fn capsule_tiles_apps_and_retargets_the_marker() {
    let fake = FakeGlazeWm::start();
    let apps = [("1", 41, "chrome", false), ("1", 42, "code", false), ("1", 43, "slack", false),
        ("1", 44, "zoom", false), ("1", 45, "obs", false)];
    let named = |shown| {
        let mut m = screen("A", 0, &ONE, shown, true, &apps);
        m["children"][1]["displayName"] = json!("A very long workspace display name");
        vec![m]
    };
    fake.set_monitors(named("1"));
    let mut ui = Ui::start(&fake, "");
    let mut rt = ui.hud("A");
    let get = |rt: &Runtime<Hud>, key: &str| visible(rt, key).unwrap_or_else(|| panic!("missing {key}"));
    let x = |rt: &Runtime<Hud>, key: &str| {
        let [x, _, width, _] = get(rt, key).rect;
        x + width / 2.0
    };

    publish(&fake, &mut ui, named("2"), "workspace_activated", focused("2"));
    run(&mut rt, 0.04);
    let entering = get(&rt, "hud");
    assert!(entering.opacity < 1.0 && entering.scale < 1.0);
    let first_travel = x(&rt, "marker");
    assert!(first_travel > x(&rt, "workspace:1") && first_travel < x(&rt, "workspace:2"));
    run(&mut rt, 0.31);
    let capsule = get(&rt, "hud");
    assert!(entering.rect[1] > capsule.rect[1], "bottom HUD rises into place");
    let left = get(&rt, "workspace:1");
    let current = get(&rt, "workspace:2");
    let right = get(&rt, "workspace:3");
    let span = right.rect[0] + right.rect[2] - left.rect[0];
    assert!((8.0..=10.0).contains(&capsule.radius));
    assert!((0.0..=24.0).contains(&(capsule.rect[2] - span)));
    assert!(capsule.rect[2] < 250.0, "capsule width: {}", capsule.rect[2]);
    assert!((current.opacity * current.layer_opacity - 1.0).abs() < 0.01);
    assert!(left.opacity * left.layer_opacity < 0.75 && right.opacity * right.layer_opacity < 0.75);
    let label = get(&rt, "workspace-label:2");
    assert_eq!(label.text.as_deref(), Some("A very long workspace display name"));
    assert!(label.text_cut);
    let [a, b, c, d] = ["chrome", "code", "slack", "zoom"]
        .map(|app| get(&rt, &format!("icon:1:{app}")).rect);
    assert!(a[0] < b[0] && a[1] < c[1] && c[0] < d[0], "expected two rows of tiles");
    assert_eq!(get(&rt, "more:1").text.as_deref(), Some("+1"));

    assert!(get(&rt, "marker").fill.a > 0.05 && get(&rt, "marker").fill.a < 0.2, "translucent glass");
    let rest = x(&rt, "marker");
    assert!((rest - x(&rt, "workspace:2")).abs() < 1.0);
    publish(&fake, &mut ui, named("3"), "workspace_activated", focused("3"));
    run(&mut rt, 0.05);
    let moving = x(&rt, "marker");
    assert!(moving > rest + 1.0 && moving < x(&rt, "workspace:3") - 1.0);
    publish(&fake, &mut ui, named("1"), "workspace_activated", focused("1"));
    rt.frame(0.0);
    assert!((x(&rt, "marker") - moving).abs() < 1.0, "the marker jumped on retarget");
    run(&mut rt, 0.08);
    assert!(x(&rt, "marker") < moving);
    run(&mut rt, 0.3);
    assert!(marker_on(&rt, "1"));
    run(&mut rt, 0.84);
    let exiting = get(&rt, "hud");
    assert!(exiting.opacity < 1.0 && exiting.scale < 1.0 && exiting.rect[1] > capsule.rect[1]);
    run(&mut rt, 0.4);
    assert!(visible(&rt, "hud").is_none());
}
