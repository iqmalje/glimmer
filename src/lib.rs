//! glaze-hud: a Rune companion app for GlazeWM.
//!
//! Scaffold only. The spec (`docs/specs/glaze-hud.md`) describes what this becomes. Everything
//! testable lives in this library so `tests/` can drive it; `main.rs` only launches it.

pub mod fake_glazewm;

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
