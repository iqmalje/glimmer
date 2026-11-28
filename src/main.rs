//! glaze-hud entry point: sets up logging and runs the app from the library.

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    rune::run(glaze_hud::app_spec());
}
