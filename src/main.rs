//! glaze-hud entry point: sets up logging, keeps one instance, and runs the app from the library.

// A GUI-subsystem executable: launched from GlazeWM or a shell, no console window opens.
#![windows_subsystem = "windows"]

use glaze_hud::settings::Settings;
use glaze_hud::{Core, State, bridge, tray, tray_popup};

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    if !rune::single_instance("dev.glaze-hud") {
        tracing::info!("glaze-hud is already running");
        return Ok(());
    }
    let mut app = rune::App::new(glaze_hud::app_spec())
        .window_options(rune::WindowOptions {
            borderless: true,
            transparent: true,
            always_on_top: true,
            resizable: false,
            // The popup fits its content (`tray_popup::size`), smaller than Rune's default minimum.
            min_size: Some((0.0, 0.0)),
            ..Default::default()
        })
        // A tool window: no taskbar button, and GlazeWM leaves it alone instead of managing it.
        .windows_window(rune::WindowsWindowOptions::default().tool_window(true))
        .windowless();
    let handle = app.handle();
    let hidden = rune::WindowOptions { visible: false, ..Default::default() };
    let board_spec = rune::AppSpec::new("glaze-hud board", glaze_hud::board::SIZE, State::default, glaze_hud::board::view);
    let (board_app, board) = app.window(rune::WindowSpec::new("board", board_spec).options(hidden));
    let settings_path = Settings::default_path()?;
    let menu = Core::default().with_settings_file(settings_path.clone()).menu();
    let menu_handle = handle.clone();
    let opener = handle.clone();
    let tray = tray::create(
        &menu,
        move || {
            let handle = opener.clone();
            opener.update(move |state: &mut State, tx| tray_popup::open(state, tx, &handle));
        },
        move |action| {
            menu_handle.update(move |state: &mut State, tx| state.menu_action(action, tx));
        },
    )?;
    // Bridge events reach the UI-owned core in order through Rune's update queue.
    let core = glaze_hud::start(bridge::url_from_env(), move |event| {
        handle.update(move |state: &mut State, tx| state.apply(event, tx));
    })?
    .with_settings_file(settings_path);
    app.init(move || {
        let mut state = State::new(core, Some(tray));
        state.board = Some(board);
        state.huds = glaze_hud::hud::Huds::native();
        state.board_app = Some(board_app);
        state
    })
    .run();
    Ok(())
}
