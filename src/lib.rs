//! glaze-hud: a Rune companion app for GlazeWM.
//!
//! The spec (`docs/specs/glaze-hud.md`) describes what this becomes. Everything testable lives in
//! this library so `tests/` can drive it; `main.rs` only launches it.

pub mod bridge;
pub mod core;
pub mod fake_glazewm;
pub mod icons;
pub mod rules;
pub mod snapshot;
pub mod tray;

use std::thread::JoinHandle;
use std::time::Instant;

pub use crate::core::{Core, Effect, TrayView};

use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, col, text};

/// Placeholder state until the app core lands.
#[derive(Default)]
pub struct State;

/// Placeholder view proving Rune builds and renders on this machine.
pub fn view(_: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    col()
        .w_full()
        .h_full()
        .center()
        .fill(t.bg)
        .child(text("glaze-hud").key("title").font(type_::TITLE).color(t.text))
}

/// Builds the app's window spec.
pub fn app_spec() -> AppSpec<State> {
    AppSpec::new("glaze-hud", (320.0, 200.0), State::default, view)
}

/// Connects to GlazeWM at `url` and runs the core on the bridge thread, handing every `Effect` to
/// `on_effect` in order. The returned thread ends once GlazeWM exits.
pub fn start(url: String, mut on_effect: impl FnMut(Effect) + Send + 'static) -> anyhow::Result<JoinHandle<()>> {
    let mut core = Core::default();
    let clock = Instant::now();
    bridge::spawn(url, move |event| core.apply(event, clock.elapsed()).into_iter().for_each(&mut on_effect))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn placeholder_view_renders_headless() {
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(State, view, (320.0, 200.0), env);
        rt.frame(0.0);
        let title = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("title"))
            .and_then(|e| e.text);
        assert_eq!(title.as_deref(), Some("glaze-hud"));
    }
}
