//! glaze-hud entry point: sets up logging, keeps one instance, and runs the app from the library.

use glaze_hud::{Effect, bridge, tray};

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
    glaze_hud::start(bridge::url_from_env(), move |effect| match effect {
        Effect::Tray(view) => tray::show(&tray, &view),
        Effect::Quit => handle.quit(),
    })?;
    app.run();
    Ok(())
}
