//! Slice tests: the board's headless view over a UI-owned `State` fed by the fake GlazeWM, saving
//! to a temp config file.

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use glaze_hud::fake_glazewm::{FakeGlazeWm, monitor, window, workspace};
use glaze_hud::rules::read_assignments;
use glaze_hud::{BridgeEvent, State, board};
use rune::{Env, Runtime};

const SLACK: &str = "  # glaze-hud:begin\n  - commands: ['move --workspace 3']\n    match:\n      - window_process: { equals: 'slack' }\n    on: ['manage']\n  # glaze-hud:end\n";
const HAND: &str = "# hand written\nwindow_rules:\n  - commands: ['ignore']\n    match:\n      - window_process: { equals: 'zebar' }\n";
const AFTER: &str = "general:\n  x: 1\n# end\n";
const RELOAD: &str = "command wm-reload-config";

/// A board over a fake GlazeWM with workspaces 1 to 3, Chrome and Code running.
struct Fixture {
    fake: FakeGlazeWm,
    rt: Runtime<State>,
    events: Receiver<BridgeEvent>,
    config: PathBuf,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new(config: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        fs::write(&path, config).unwrap();
        let fake = FakeGlazeWm::start();
        let ws = |n: &str, w| workspace(n, n == "1", n == "1", w);
        fake.set_monitors(vec![monitor(
            "m",
            "D",
            (0, 0, 1920, 1080),
            true,
            vec![ws("1", vec![window(1, "chrome", "c", true)]), ws("2", vec![window(2, "code", "c", false)]), ws("3", vec![])],
        )]);
        let (tx, events) = channel();
        let core = glaze_hud::start(fake.url(), move |e| drop(tx.send(e))).unwrap();
        let state = State::new(core, None);
        let rt = Runtime::new(state, board::view, board::SIZE, Env { system_dark: true, scale: 1.0 });
        let mut f = Self { fake, rt, events, config: path.clone(), _dir: dir };
        f.pump(|rt| rt.state.core.snapshot().is_some());
        f.rt.update(|s, tx| s.apply(BridgeEvent::UserConfigChanged(path), tx));
        f.rt.update(|s, _| s.reset_board());
        f.rt.frame(0.0);
        f
    }

    /// Applies bridge events and polls the save until `done`, for up to 5 s.
    fn pump(&mut self, done: impl Fn(&Runtime<State>) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&self.rt) && Instant::now() < deadline {
            if let Ok(e) = self.events.recv_timeout(Duration::from_millis(10)) {
                self.rt.update(|s, tx| s.apply(e, tx));
            }
            self.rt.update(|s, _| s.poll_board());
            self.rt.frame(1.0 / 60.0);
        }
        done(&self.rt)
    }

    fn click(&mut self, key: &str) {
        self.rt.frame(1.0); // Lets layout motion settle so the pointer lands where the element ends up.
        let (x, y) = self.rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.rt.frame(1.0 / 60.0);
    }

    fn drag(&mut self, app: &str, workspace: &str) {
        let (x0, y0) = self.rt.find(app).unwrap();
        let (x1, y1) = self.rt.find(workspace).unwrap();
        self.rt.pointer_move(x0, y0);
        self.rt.pointer_down(x0, y0);
        self.rt.frame(1.0 / 60.0);
        for i in 1..=6 {
            let p = i as f32 / 6.0;
            self.rt.pointer_move(x0 + (x1 - x0) * p, y0 + (y1 - y0) * p);
            self.rt.frame(1.0 / 60.0);
        }
        self.rt.pointer_up(x1, y1);
        self.rt.frame(1.0 / 60.0);
    }

    fn has(&self, key: &str) -> bool {
        self.rt.find(key).is_some()
    }

    fn text_of(&self, key: &str) -> Option<String> {
        self.rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.text)
    }
}

#[test]
fn dragging_apps_saves_rules_outside_the_block_untouched_and_reloads() {
    let original = format!("{HAND}{AFTER}");
    let mut f = Fixture::new(&original);
    f.drag("app:chrome", "workspace:1");
    f.drag("app:code", "workspace:2");
    f.click("save");
    assert!(f.pump(|rt| rt.state.board_ui.status == board::Status::Saved));
    assert!(f.has("save-ok"));
    assert!(f.fake.frames().contains(&RELOAD.to_string()));
    let saved = fs::read_to_string(&f.config).unwrap();
    assert!(saved.starts_with(HAND) && saved.ends_with(AFTER));
    let a = read_assignments(&saved).unwrap();
    assert_eq!((a["chrome"].as_str(), a["code"].as_str(), a.len()), ("1", "2", 2));
}

#[test]
fn a_rejected_reload_restores_the_file_and_shows_the_error() {
    let original = format!("{HAND}{SLACK}{AFTER}");
    let mut f = Fixture::new(&original);
    f.fake.script_command("wm-reload-config", Err("bad config".into()));
    f.drag("app:chrome", "workspace:1");
    f.click("save");
    assert!(f.pump(|rt| matches!(rt.state.board_ui.status, board::Status::Failed(_))));
    assert!(f.text_of("save-error").unwrap().contains("bad config"));
    assert_eq!(fs::read_to_string(&f.config).unwrap(), original);
    assert!(f.fake.wait_for_frame(RELOAD));
}

#[test]
fn opens_with_assignments_from_the_block_including_apps_not_running() {
    let f = Fixture::new(&format!("{HAND}{SLACK}{AFTER}"));
    assert!(f.has("app:slack"));
    assert_eq!(f.text_of("assignment:3:slack").as_deref(), Some("slack"));
}

#[test]
fn the_app_menu_assigns_and_none_clears() {
    let mut f = Fixture::new(HAND);
    f.click("app:chrome");
    f.click("menu:chrome:2");
    assert!(f.has("assignment:2:chrome"));
    f.click("app:chrome");
    f.click("menu:chrome:none");
    assert!(!f.has("assignment:2:chrome"));
}
