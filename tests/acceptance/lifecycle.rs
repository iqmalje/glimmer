//! Scenarios 12–13 drive the public startup and exit path against fake GlazeWM.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use glaze_hud::fake_glazewm::FakeGlazeWm;
use glaze_hud::{BridgeEvent, Core, Effect};
use serde_json::json;

use crate::support::{one_monitor, wait_until};

/// The UI-owned core and its bridge's event stream for a single fake GlazeWM.
pub struct RunningApp<'a> {
    fake: &'a FakeGlazeWm,
    core: Core,
    events: Receiver<BridgeEvent>,
}

impl<'a> RunningApp<'a> {
    /// Starts the library and applies its events without creating native windows.
    pub fn start(fake: &'a FakeGlazeWm) -> Self {
        let (sink, events) = mpsc::channel();
        let core = glaze_hud::start(fake.url(), move |event| drop(sink.send(event))).unwrap();
        Self { fake, core, events }
    }

    /// Waits for a tray icon update with the expected tooltip.
    pub fn expect_tooltip(&mut self, expected: &str) {
        self.expect_effect(|effect| matches!(effect, Effect::Tray(tray) if tray.tooltip == expected));
    }

    /// Applies bridge events until one causes a matching effect, with a bounded IPC timeout.
    fn expect_effect(&mut self, matches: impl Fn(&Effect) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let event = self
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("expected app effect");
            if self.core.apply(event, Duration::ZERO).iter().any(&matches) {
                return;
            }
        }
    }

    /// Whether the bridge has stopped, dropping its event sink.
    fn bridge_stopped(&self) -> bool {
        loop {
            match self.events.try_recv() {
                Ok(_) => continue,
                Err(error) => return error == TryRecvError::Disconnected,
            }
        }
    }
}

impl Drop for RunningApp<'_> {
    /// Ends a connected test session.
    fn drop(&mut self) {
        self.fake.push_event(json!({ "eventType": "application_exiting" }));
    }
}

/// The bridge connects and displays the tray tooltip when GlazeWM starts later.
#[test]
fn starting_before_glazewm_connects_when_it_starts_and_shows_the_tooltip() {
    let fake = FakeGlazeWm::reserve();
    fake.set_monitors(one_monitor(4, 4, &[]));
    let mut app = RunningApp::start(&fake);

    thread::sleep(Duration::from_millis(150));
    assert!(app.events.try_recv().is_err());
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
    assert!(wait_until(|| app.bridge_stopped()), "bridge did not quit");
}
