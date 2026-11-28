//! Scenarios 6–8 observe the tray icon, tray popup and tray menu.

use glaze_hud::fake_glazewm::FakeGlazeWm;
use glaze_hud::tray::MenuAction;
use serde_json::json;

use crate::lifecycle::RunningApp;
use crate::support::{App, click, one_monitor, visible, wait_until};

/// The tooltip shows workspace 4 on connect and workspace 2 after activation.
#[test]
fn tray_tooltip_shows_the_focused_workspace_on_connect_and_after_activation() {
    let fake = FakeGlazeWm::start();
    fake.set_monitors(one_monitor(4, 4, &[]));
    let mut app = RunningApp::start(&fake);
    app.expect_tooltip("Workspace 4");

    fake.set_monitors(one_monitor(4, 2, &[]));
    fake.push_event(json!({ "eventType": "workspace_activated" }));
    app.expect_tooltip("Workspace 2");
}

/// Clicking workspace 3 sends the focus command and closes the tray popup.
#[test]
fn clicking_workspace_three_in_the_tray_popup_focuses_it_and_closes_the_popup() {
    let mut app = App::start(one_monitor(3, 1, &[]), "", "");
    app.ui.update(|state, _| state.popup_open = true);
    app.ui.frame(0.0);
    assert!(visible(&app.ui, "workspace:3").is_some());

    click(&mut app.ui, "workspace:3");

    assert!(app.fake.wait_for_frame("command focus --workspace 3"));
    assert!(!app.ui.state.popup_open, "the popup closed");
}

/// Selecting Pause tiling sends the toggle and the pause event checks the menu item.
#[test]
fn selecting_pause_tiling_sends_the_toggle_and_the_pause_event_checks_the_item() {
    let mut app = App::start(one_monitor(3, 1, &[]), "", "");
    assert!(!app.menu().pause_tiling_checked);

    app.menu_action(MenuAction::PauseTiling);
    assert!(app.fake.wait_for_frame("command wm-toggle-pause"));
    assert!(!app.menu().pause_tiling_checked);

    app.fake.set_paused(true);
    app.fake
        .push_event(json!({ "eventType": "pause_changed", "pausedState": true }));
    assert!(wait_until(|| {
        app.pump();
        app.menu().pause_tiling_checked
    }));
}
