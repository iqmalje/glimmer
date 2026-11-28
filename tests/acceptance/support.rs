//! Shared fixtures for acceptance scenarios that drive Rune views through a library session.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use glaze_hud::fake_glazewm::{FakeGlazeWm, monitor, window, workspace};
use glaze_hud::hud::{self, Hud};
use glaze_hud::snapshot::Snapshot;
use glaze_hud::tray::MenuAction;
use glaze_hud::{BridgeEvent, MenuState, State, board, tray_popup};
use rune::runtime::ElementInfo;
use rune::{AppSpec, Env, Runtime};
use tempfile::TempDir;
use serde_json::{Value, json};

/// Waits for real IPC without advancing the HUD's virtual clock.
pub fn wait_until(mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

/// Builds a numbered monitor with the given displayed workspace and child windows.
pub fn monitor_with_workspaces(
    id: &str,
    x: i32,
    names: std::ops::RangeInclusive<u32>,
    displayed: u32,
    focused: bool,
    windows: &[(u32, u64, &str, bool)],
) -> Value {
    let workspaces = names
        .map(|name| {
            let children = windows
                .iter()
                .filter(|entry| entry.0 == name)
                .map(|&(_, handle, process, focus)| window(handle, process, process, focus))
                .collect();
            workspace(
                &name.to_string(),
                focused && name == displayed,
                name == displayed,
                children,
            )
        })
        .collect();
    monitor(id, id, (x, 0, 1920, 1080), focused, workspaces)
}

/// Builds monitor A with the numbered workspaces and child windows.
pub fn one_monitor(last: u32, focused: u32, windows: &[(u32, u64, &str, bool)]) -> Vec<Value> {
    vec![monitor_with_workspaces("A", 0, 1..=last, focused, true, windows)]
}

/// Reads the name of the focused workspace.
pub fn focused_workspace_is(snapshot: &Snapshot, name: &str) -> bool {
    snapshot
        .focused_workspace()
        .is_some_and(|workspace| workspace.name == name)
}

/// Finds a currently visible keyed element in a headless Rune surface.
pub fn visible<S: 'static>(runtime: &Runtime<S>, key: &str) -> Option<ElementInfo> {
    runtime.elements().into_iter().find(|element| {
        element.key.as_deref() == Some(key)
            && element.opacity * element.layer_opacity > 0.01
            && element.visible[2] > 0.0
            && element.visible[3] > 0.0
    })
}

/// Clicks a keyed element as the user would.
pub fn click<S: 'static>(runtime: &mut Runtime<S>, key: &str) {
    let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("missing control {key}"));
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(1.0 / 60.0);
}

/// Drags a keyed app onto a keyed workspace.
pub fn drag<S: 'static>(runtime: &mut Runtime<S>, app: &str, workspace: &str) {
    let (x0, y0) = runtime.find(app).unwrap_or_else(|| panic!("missing app {app}"));
    let (x1, y1) = runtime
        .find(workspace)
        .unwrap_or_else(|| panic!("missing workspace {workspace}"));
    runtime.pointer_move(x0, y0);
    runtime.pointer_down(x0, y0);
    runtime.frame(1.0 / 60.0);
    for step in 1..=6 {
        let progress = step as f32 / 6.0;
        runtime.pointer_move(x0 + (x1 - x0) * progress, y0 + (y1 - y0) * progress);
        runtime.frame(1.0 / 60.0);
    }
    runtime.pointer_up(x1, y1);
    runtime.frame(1.0 / 60.0);
}

/// glaze-hud's UI-thread `State` in a headless window, fed by the bridge to a scripted fake.
pub struct App {
    pub ui: Runtime<State>,
    pub fake: FakeGlazeWm,
    events: Receiver<BridgeEvent>,
    config: PathBuf,
    _dir: TempDir,
}

impl App {
    /// Starts the real library with the tray popup (the app's main window) as its view.
    pub fn start(monitors: Vec<Value>, settings: &str, config: &str) -> Self {
        let mut app = Self::launch(glaze_hud::app_spec(), tray_popup::SIZE, monitors, settings, config);
        // `tray_popup::open` fits the window to its content before showing it.
        let size = app.ui.state.core.snapshot().map_or(tray_popup::SIZE, tray_popup::size);
        app.ui.set_viewport(size, 1.0);
        app
    }

    /// Starts the real library with the board as its view, opened as the tray menu opens it.
    pub fn board(monitors: Vec<Value>, settings: &str, config: &str) -> Self {
        let spec = AppSpec::new("glaze-hud board", board::SIZE, State::default, board::view);
        let mut app = Self::launch(spec, board::SIZE, monitors, settings, config);
        app.ui.update(|state, _| state.reset_board());
        app.ui.frame(0.0);
        app
    }

    /// Connects a core to a fake with isolated settings and config files and waits for the
    /// initial snapshot.
    fn launch(spec: AppSpec<State>, size: (f32, f32), monitors: Vec<Value>, settings: &str, config: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let settings_path = dir.path().join("settings.toml");
        let config_path = dir.path().join("config.yaml");
        fs::write(&settings_path, settings).unwrap();
        fs::write(&config_path, config).unwrap();

        let fake = FakeGlazeWm::start();
        fake.set_monitors(monitors);
        let (sink, events) = mpsc::channel();
        let core = glaze_hud::start(fake.url(), move |event| drop(sink.send(event)))
            .expect("start glaze-hud")
            .with_settings_file(settings_path);
        let ui = rune::App::new(spec)
            .init(move || State::new(core, None))
            .headless_runtime(size, Env::default());
        let mut app = Self { ui, fake, events, config: config_path.clone(), _dir: dir };
        app.wait_for_snapshot("initial snapshot", |_| true);
        // GlazeWM reports the config it loaded in `user_config_changed`.
        app.ui.update(|state, tx| state.apply(BridgeEvent::UserConfigChanged(config_path), tx));
        app.ui.frame(0.0);
        app
    }

    /// Installs a fresh snapshot and delivers a matching GlazeWM event.
    pub fn publish(&self, monitors: Vec<Value>, event: &str) {
        self.fake.set_monitors(monitors);
        self.fake.push_event(json!({ "eventType": event }));
    }

    /// Applies waiting bridge events and finished board saves, then draws a frame.
    pub fn pump(&mut self) {
        while let Ok(event) = self.events.recv_timeout(Duration::from_millis(5)) {
            self.ui.update(|state, tx| state.apply(event, tx));
        }
        self.ui.update(|state, _| state.poll_board());
        self.ui.frame(1.0 / 60.0);
    }

    /// Waits for the app to apply a particular snapshot before inspecting the UI.
    pub fn wait_for_snapshot(&mut self, description: &str, matches: impl Fn(&Snapshot) -> bool) {
        assert!(
            wait_until(|| {
                self.pump();
                self.ui.state.core.snapshot().is_some_and(&matches)
            }),
            "glaze-hud did not apply {description}"
        );
    }

    /// Picks a tray menu item.
    pub fn menu_action(&mut self, action: MenuAction) {
        self.ui.update(move |state, tx| state.menu_action(action, tx));
    }

    /// The tray menu's checkmarks.
    pub fn menu(&self) -> MenuState {
        self.ui.state.core.menu()
    }

    /// A headless HUD for monitor `id`, fed as the app feeds its overlay.
    pub fn hud(&mut self, id: &str) -> Runtime<Hud> {
        let mut hud = hud::app(self.ui.state.huds.feed(id), (0.0, 0.0)).headless_runtime((960.0, 180.0), Env::default());
        hud.frame(0.0);
        hud
    }

    /// Returns the isolated GlazeWM config file path.
    pub fn config(&self) -> &Path {
        &self.config
    }
}

impl Drop for App {
    /// Asks the connected session to exit before its fake is dropped.
    fn drop(&mut self) {
        self.fake.push_event(json!({ "eventType": "application_exiting" }));
    }
}
