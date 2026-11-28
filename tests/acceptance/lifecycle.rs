//! Scenarios 12–13 drive the public startup and exit path against fake GlazeWM.

use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use glaze_hud::Effect;
use glaze_hud::fake_glazewm::FakeGlazeWm;
use serde_json::json;

use crate::support::{one_monitor, wait_until};

/// The library's effect stream and bridge thread for a single fake GlazeWM.
pub struct RunningApp<'a> {
    fake: &'a FakeGlazeWm,
    effects: Receiver<Effect>,
    bridge: Option<JoinHandle<()>>,
}

impl<'a> RunningApp<'a> {
    /// Starts the library and listens to its effects without creating native windows.
    pub fn start(fake: &'a FakeGlazeWm) -> Self {
        let (sink, effects) = mpsc::channel();
        let bridge = glaze_hud::start(fake.url(), move |effect| {
            let _ = sink.send(effect);
        })
        .unwrap();
        Self {
            fake,
            effects,
            bridge: Some(bridge),
        }
    }

    /// Waits for a tray icon update with the expected tooltip.
    pub fn expect_tooltip(&self, expected: &str) {
        self.expect_effect(|effect| matches!(effect, Effect::Tray(tray) if tray.tooltip == expected));
    }

    /// Waits for a matching app effect with a bounded IPC timeout.
    fn expect_effect(&self, matches: impl Fn(&Effect) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let effect = self
                .effects
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("expected app effect");
            if matches(&effect) {
                return;
            }
        }
    }
}

impl Drop for RunningApp<'_> {
    /// Ends a connected test session and joins its bridge if it has stopped.
    fn drop(&mut self) {
        self.fake.push_event(json!({ "eventType": "application_exiting" }));
        if let Some(bridge) = self.bridge.take() {
            if wait_until(|| bridge.is_finished()) {
                bridge.join().unwrap();
            }
        }
    }
}

/// The bridge connects and displays the tray tooltip when GlazeWM starts later.
#[test]
fn starting_before_glazewm_connects_when_it_starts_and_shows_the_tooltip() {
    let fake = FakeGlazeWm::reserve();
    fake.set_monitors(one_monitor(4, 4, &[]));
    let app = RunningApp::start(&fake);

    thread::sleep(Duration::from_millis(150));
    assert!(app.effects.try_recv().is_err());
    fake.listen();
    app.expect_tooltip("Workspace 4");
}

/// The exit event quits glaze-hud and ends its bridge thread.
#[test]
fn application_exiting_quits_glaze_hud() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor(3, 1, &[]));
    let mut app = RunningApp::start(&fake);
    app.expect_tooltip("Workspace 1");

    fake.push_event(json!({ "eventType": "application_exiting" }));

    app.expect_effect(|effect| matches!(effect, Effect::Quit));
    let bridge = app.bridge.take().unwrap();
    assert!(wait_until(|| bridge.is_finished()), "bridge did not quit");
    bridge.join().unwrap();
}
