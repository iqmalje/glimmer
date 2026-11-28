//! Scenarios 9–11 act on the board through the headless Rune view.

use std::fs;

use glaze_hud::{board, rules, tray::MenuAction};
use rune::Env;

use crate::support::{App, click, drag, one_monitor, visible, wait_until};

/// The existing comments and hand-written rule before the managed block.
const BEFORE_BLOCK: &str = concat!(
    "# Config edited by hand.\r\n",
    "window_rules:\r\n",
    "  # Leave this rule alone.\r\n",
    "  - commands: ['ignore']\r\n",
    "    match:\r\n",
    "      - window_process: { equals: 'zebar' }\r\n",
);

/// An unrelated section after the managed block, including its final comment.
const AFTER_BLOCK: &str = "general:\r\n  focus_follows_cursor: false\r\n# End of config.\r\n";

/// A starting config in which Slack has an assignment but is no longer running.
const SLACK_BLOCK: &str = concat!(
    "  # glaze-hud:begin\r\n",
    "  - commands: ['move --workspace 3']\r\n",
    "    match:\r\n",
    "      - window_process: { equals: 'slack' }\r\n",
    "    on: ['manage']\r\n",
    "  # glaze-hud:end\r\n",
);

/// The exact reload command recorded by the fake GlazeWM.
const RELOAD: &str = "command wm-reload-config";

/// Saving two assignments writes exactly those rules, preserves surrounding bytes and reloads.
#[test]
fn saving_chrome_and_code_assignments_preserves_the_config_and_reloads_glazewm() {
    let original = format!("{BEFORE_BLOCK}{AFTER_BLOCK}");
    let app = App::start(
        one_monitor(3, 1, &[(2, 41, "chrome", false), (1, 42, "code", true)]),
        "",
        &original,
    );
    app.session.tray_menu_action(MenuAction::DefaultApps);
    let mut board =
        rune::App::new(board::app_spec(app.session.clone())).headless_runtime((900.0, 620.0), Env::default());
    board.frame(0.0);

    drag(&mut board, "app:chrome", "workspace:1");
    drag(&mut board, "app:code", "workspace:2");
    click(&mut board, "save");

    assert!(app.fake.wait_for_frame(RELOAD));
    let saved = fs::read_to_string(app.config()).unwrap();
    assert_eq!(saved.matches("# glaze-hud:begin").count(), 1);
    assert_eq!(saved.matches("# glaze-hud:end").count(), 1);
    let (prefix, _) = saved.split_once("# glaze-hud:begin").unwrap();
    let begin_line = prefix.rfind('\n').unwrap() + 1;
    assert_eq!(&prefix.as_bytes()[..begin_line], BEFORE_BLOCK.as_bytes());
    let (_, after_end_marker) = saved.split_once("# glaze-hud:end").unwrap();
    let (_, suffix) = after_end_marker.split_once('\n').unwrap();
    assert_eq!(suffix.as_bytes(), AFTER_BLOCK.as_bytes());

    let assignments = rules::read_assignments(&saved).unwrap();
    assert_eq!(assignments.len(), 2);
    assert_eq!(assignments.get("chrome").map(String::as_str), Some("1"));
    assert_eq!(assignments.get("code").map(String::as_str), Some("2"));
}

/// A failed reload restores the original config and displays GlazeWM's error on the board.
#[test]
fn a_rejected_reload_restores_the_config_and_shows_the_board_error() {
    let original = format!("{BEFORE_BLOCK}{SLACK_BLOCK}{AFTER_BLOCK}");
    let app = App::start(one_monitor(3, 1, &[(1, 41, "chrome", true)]), "", &original);
    let error = "rejected acceptance config";
    app.fake.script_command("wm-reload-config", Err(error.into()));
    app.session.tray_menu_action(MenuAction::DefaultApps);
    let mut board =
        rune::App::new(board::app_spec(app.session.clone())).headless_runtime((900.0, 620.0), Env::default());
    board.frame(0.0);

    drag(&mut board, "app:chrome", "workspace:1");
    click(&mut board, "save");

    assert!(
        wait_until(|| {
            board.frame(1.0 / 60.0);
            visible(&board, "save-error")
                .and_then(|element| element.text)
                .is_some_and(|message| message.contains(error))
        }),
        "the board did not show the reload error"
    );
    assert!(wait_until(|| app
        .fake
        .frames()
        .iter()
        .filter(|frame| frame.as_str() == RELOAD)
        .count()
        == 2));
    assert_eq!(fs::read(app.config()).unwrap(), original.as_bytes());
}

/// Opening the board shows Slack assigned to workspace 3 while Slack is absent from the snapshot.
#[test]
fn opening_the_board_shows_slacks_existing_assignment_when_slack_is_not_running() {
    let config = format!("{BEFORE_BLOCK}{SLACK_BLOCK}{AFTER_BLOCK}");
    let app = App::start(one_monitor(3, 1, &[(1, 41, "chrome", true)]), "", &config);
    app.session.tray_menu_action(MenuAction::DefaultApps);
    let mut board =
        rune::App::new(board::app_spec(app.session.clone())).headless_runtime((900.0, 620.0), Env::default());
    board.frame(0.0);

    let slack = visible(&board, "assignment:3:slack").expect("Slack assignment on workspace 3");
    assert!(
        slack
            .text
            .or(slack.label)
            .unwrap_or_default()
            .eq_ignore_ascii_case("slack")
    );
}
