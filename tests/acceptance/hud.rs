//! Scenarios 1–5 observe HUD capsules in Rune without opening native overlays.

use glaze_hud::hud;
use rune::Env;

use crate::support::{App, focused_workspace_is, monitor_with_workspaces, one_monitor, visible};

/// Activating workspace 2 shows the ordered capsule, moves its marker and hides it after 2 s.
#[test]
fn activating_workspace_two_shows_the_hud_then_it_hides() {
    let app = App::start(
        one_monitor(3, 1, &[(1, 41, "chrome", true), (2, 42, "code", false)]),
        "",
        "",
    );
    let mut hud =
        rune::App::new(hud::app_spec(app.session.clone(), "A")).headless_runtime((960.0, 180.0), Env::default());
    hud.frame(0.0);
    assert!(visible(&hud, "hud").is_none());

    app.publish(
        one_monitor(3, 2, &[(1, 41, "chrome", false), (2, 42, "code", true)]),
        "workspace_activated",
    );
    app.wait_for_snapshot("workspace 2 activation", |s| focused_workspace_is(s, "2"));
    for _ in 0..20 {
        app.frame(&mut hud, 10);
    }

    assert!(visible(&hud, "hud").is_some());
    assert_workspace_order(&hud, &["1", "2", "3"]);
    let marker = visible(&hud, "marker").expect("displayed workspace marker");
    let workspace = visible(&hud, "workspace:2").expect("workspace 2");
    let marker_x = marker.rect[0] + marker.rect[2] / 2.0;
    assert!((workspace.rect[0]..workspace.rect[0] + workspace.rect[2]).contains(&marker_x));
    assert!(visible(&hud, "icon:1:chrome").is_some());
    assert!(visible(&hud, "icon:2:code").is_some());

    for _ in 0..180 {
        app.frame(&mut hud, 10);
    }
    assert!(visible(&hud, "hud").is_none());
}

/// Activating workspace 7 shows only monitor B's capsule, with workspaces 6–10.
#[test]
fn activating_workspace_seven_shows_only_monitor_bs_hud() {
    let app = App::start(
        vec![
            monitor_with_workspaces("A", 0, 1..=5, 1, true, &[]),
            monitor_with_workspaces("B", 1920, 6..=10, 6, false, &[]),
        ],
        "",
        "",
    );
    let mut a =
        rune::App::new(hud::app_spec(app.session.clone(), "A")).headless_runtime((960.0, 180.0), Env::default());
    let mut b =
        rune::App::new(hud::app_spec(app.session.clone(), "B")).headless_runtime((960.0, 180.0), Env::default());
    a.frame(0.0);
    b.frame(0.0);
    assert!(visible(&a, "hud").is_none());
    assert!(visible(&b, "hud").is_none());

    app.publish(
        vec![
            monitor_with_workspaces("A", 0, 1..=5, 1, false, &[]),
            monitor_with_workspaces("B", 1920, 6..=10, 7, true, &[]),
        ],
        "workspace_activated",
    );
    app.wait_for_snapshot("workspace 7 activation", |s| focused_workspace_is(s, "7"));
    for _ in 0..20 {
        app.frame(&mut b, 10);
        a.frame(0.01);
        assert!(visible(&a, "hud").is_none());
    }
    assert!(visible(&b, "hud").is_some());
    assert_workspace_order(&b, &["6", "7", "8", "9", "10"]);
}

/// Moving Chrome to workspace 3 shows the HUD with its icon at the destination.
#[test]
fn moving_chrome_to_workspace_three_shows_the_hud_with_its_icon_there() {
    let app = App::start(one_monitor(3, 1, &[(1, 41, "chrome", true)]), "", "");
    let mut hud =
        rune::App::new(hud::app_spec(app.session.clone(), "A")).headless_runtime((960.0, 180.0), Env::default());
    hud.frame(0.0);

    app.publish(one_monitor(3, 1, &[(3, 41, "chrome", false)]), "focus_changed");
    app.wait_for_snapshot("Chrome on workspace 3", |s| {
        s.monitors
            .iter()
            .flat_map(|m| &m.workspaces)
            .any(|w| w.name == "3" && w.windows.iter().any(|window| window.handle == 41))
    });
    for _ in 0..20 {
        app.frame(&mut hud, 10);
    }
    assert!(visible(&hud, "hud").is_some());
    assert!(visible(&hud, "icon:3:chrome").is_some());
    assert!(visible(&hud, "icon:1:chrome").is_none());
}

/// Window focus changing within the focused workspace leaves the HUD hidden.
#[test]
fn changing_window_focus_on_the_same_workspace_does_not_show_the_hud() {
    let app = App::start(
        one_monitor(3, 1, &[(1, 41, "chrome", true), (1, 42, "code", false)]),
        "",
        "",
    );
    let mut hud =
        rune::App::new(hud::app_spec(app.session.clone(), "A")).headless_runtime((960.0, 180.0), Env::default());
    hud.frame(0.0);

    app.publish(
        one_monitor(3, 1, &[(1, 41, "chrome", false), (1, 42, "code", true)]),
        "focus_changed",
    );
    app.wait_for_snapshot("window 42 focused on workspace 1", |s| {
        s.focused_workspace()
            .is_some_and(|w| w.name == "1" && w.windows.iter().any(|window| window.handle == 42 && window.has_focus))
    });
    for _ in 0..20 {
        app.frame(&mut hud, 10);
        assert!(visible(&hud, "hud").is_none());
    }
}

/// A workspace activation leaves the HUD hidden when settings disable it.
#[test]
fn activating_a_workspace_with_the_hud_disabled_does_not_show_it() {
    let app = App::start(one_monitor(3, 1, &[]), "hud_enabled = false\n", "");
    let mut hud =
        rune::App::new(hud::app_spec(app.session.clone(), "A")).headless_runtime((960.0, 180.0), Env::default());
    hud.frame(0.0);

    app.publish(one_monitor(3, 2, &[]), "workspace_activated");
    app.wait_for_snapshot("workspace 2 activation", |s| focused_workspace_is(s, "2"));
    for _ in 0..20 {
        app.frame(&mut hud, 10);
        assert!(visible(&hud, "hud").is_none());
    }
}

/// Checks the visible workspace labels in their rendered left-to-right order.
fn assert_workspace_order<S: 'static>(runtime: &rune::Runtime<S>, expected: &[&str]) {
    let mut workspaces: Vec<_> = runtime
        .elements()
        .into_iter()
        .filter_map(|element| {
            let name = element.key.as_deref()?.strip_prefix("workspace:")?;
            let label = visible(runtime, &format!("workspace-label:{name}"))?.text?;
            Some((element.rect[0], label))
        })
        .collect();
    workspaces.sort_by(|left, right| left.0.total_cmp(&right.0));
    let labels: Vec<_> = workspaces.iter().map(|(_, label)| label.as_str()).collect();
    assert_eq!(labels, expected);
}
