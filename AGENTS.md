# glaze-hud

A Windows companion app for GlazeWM, built with Rune (github.com/anomalyco/rune). It replaces Zebar with a tray icon and popup, shows a quick workspace HUD on workspace switches, and offers a default-apps board that writes GlazeWM window rules. What it does and why: `docs/specs/glaze-hud.md`.

- Talks to GlazeWM only over its IPC WebSocket (`ws://127.0.0.1:6123`, JSON). Never depend on GlazeWM's crates: they are GPL-3.0 and this repo is MIT.
- Everything testable lives in the library (`src/lib.rs` and its modules). `src/main.rs` only launches.
- Native adapters (tray icon, overlay windows, Win32 icon extraction) stay thin. Behaviour sits in the app core and in Rune views, which tests drive headless.

## Commands

- Tests (the per-task verify): `cargo test`
- Acceptance scenarios too: `cargo test --features acceptance` (they live in `tests/acceptance/`, wired through `tests/acceptance.rs`, and fail until the feature lands)
- Run: `cargo run` (needs GlazeWM running to show anything useful)
- Lint: `cargo clippy --all-targets`
- Rune is large. Set `CARGO_TARGET_DIR=C:\Users\iqmal\.cargo-target\glaze-hud` so every worktree reuses one build.

## Rune

- Pinned to one `dev` rev in `Cargo.toml`, with Rune's `[patch.crates-io]` list at the same rev. Bump them together, never one line.
- Docs at that rev: Rune's `crates/rune/README.md`, especially "Multiple windows and overlays", "Compact tray-controlled windows" and "Testing an app headless". Examples: `examples/overlay`, `examples/hello`.
- Test views with `Runtime::new(...)` or `App::new(spec).headless_runtime(...)`, find elements by `.key(...)`, and step the virtual clock with `rt.frame(dt)`. No real windows in tests.
- Spaceman (github.com/anomalyco/spaceman, MIT, also Rune) has a polished HUD in `agent/src/hud.rs` and `agent/src/hud/`. Borrow its look and motion freely, with a credit comment. Its Rune rev differs, so adapt the API calls.

## Code style

- Avoid `.unwrap()` and `.expect()` outside tests.
- Errors: `anyhow` (`anyhow::Result`, `.context(...)`).
- Logging: `tracing` macros.
- Document every function and type. End comments with punctuation. Wrap type names in backticks.
- Any `unsafe` (Win32 calls) gets a `// SAFETY: ...` comment.
- Unit tests in `#[cfg(test)]` modules; slice tests in `tests/`.

## Agent skills

### Issue tracker

Specs in `docs/specs/`, tickets as tasks on a local Board. See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context: `GLOSSARY.md` and `docs/adr/` at the root. See `docs/agents/domain.md`.
