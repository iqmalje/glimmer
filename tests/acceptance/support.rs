//! Shared fixtures for acceptance scenarios that drive Rune views through a library session.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use glaze_hud::core::Session;
use glaze_hud::fake_glazewm::{FakeGlazeWm, monitor, window, workspace};
use glaze_hud::snapshot::Snapshot;
use rune::Runtime;
use rune::runtime::ElementInfo;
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

/// An isolated directory for settings, config and the board's backup.
struct FixtureDir(PathBuf);

impl FixtureDir {
    /// Creates a directory owned by this scenario.
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("glaze-hud-acceptance-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create fixture directory: {error}"),
            }
        }
    }

    /// Returns a path for a file owned by this scenario.
    fn path(&self, file: &str) -> PathBuf {
        self.0.join(file)
    }
}

impl Drop for FixtureDir {
    /// Removes the files created by the scenario.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A glaze-hud session with its own paths, fake GlazeWM and injected clock.
pub struct App {
    pub session: Session,
    pub fake: FakeGlazeWm,
    clock: Arc<AtomicU64>,
    config: PathBuf,
    _dir: FixtureDir,
}

impl App {
    /// Starts the real library against a scripted fake and waits for the initial snapshot.
    pub fn start(monitors: Vec<Value>, settings: &str, config: &str) -> Self {
        let dir = FixtureDir::new();
        let settings_path = dir.path("settings.toml");
        let config_path = dir.path("config.yaml");
        fs::write(&settings_path, settings).unwrap();
        fs::write(&config_path, config).unwrap();

        let fake = FakeGlazeWm::start();
        fake.set_monitors(monitors);
        let clock = Arc::new(AtomicU64::new(0));
        let session_clock = Arc::clone(&clock);
        let session = Session::start(fake.url(), settings_path, config_path.clone(), move || {
            Duration::from_millis(session_clock.load(Ordering::Relaxed))
        })
        .expect("start glaze-hud");
        let app = Self {
            session,
            fake,
            clock,
            config: config_path,
            _dir: dir,
        };
        app.wait_for_snapshot("initial snapshot", |_| true);
        app
    }

    /// Installs a fresh snapshot and delivers a matching GlazeWM event.
    pub fn publish(&self, monitors: Vec<Value>, event: &str) {
        self.fake.set_monitors(monitors);
        self.fake.push_event(json!({ "eventType": event }));
    }

    /// Waits for the app to apply a particular snapshot before inspecting the UI.
    pub fn wait_for_snapshot(&self, description: &str, matches: impl Fn(&Snapshot) -> bool) {
        assert!(
            wait_until(|| self.session.snapshot().as_ref().is_some_and(&matches)),
            "glaze-hud did not apply {description}"
        );
    }

    /// Advances both injected clocks while checking the actual rendered HUD.
    pub fn frame<S: 'static>(&self, runtime: &mut Runtime<S>, millis: u64) {
        self.clock.fetch_add(millis, Ordering::Relaxed);
        runtime.frame(Duration::from_millis(millis).as_secs_f64());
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
