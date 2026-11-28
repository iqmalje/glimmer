//! glaze-hud entry point: sets up logging, keeps one instance, and runs the app from the library.

use glaze_hud::{State, bridge, tray};

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    if !rune::single_instance("dev.glaze-hud") {
        tracing::info!("glaze-hud is already running");
        return Ok(());
    }
    let app = rune::App::new(glaze_hud::app_spec()).windowless();
    let handle = app.handle();
    let tray = tray::create()?;
    // Bridge events reach the UI-owned core in order through Rune's update queue.
    let core = glaze_hud::start(bridge::url_from_env(), move |event| {
        handle.update(move |state: &mut State, tx| state.apply(event, tx));
    })?;
    app.init(move || State::new(core, Some(tray))).run();
    Ok(())
}
