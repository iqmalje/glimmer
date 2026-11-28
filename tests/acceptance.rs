//! The spec's acceptance scenarios (`docs/specs/glaze-hud.md`, Testing Decisions).
//!
//! Off by default so the per-task `cargo test` stays green while features land. Run them with
//! `cargo test --features acceptance`. Add one module per scenario group under `tests/acceptance/`
//! and declare it below with `#[path = "acceptance/<name>.rs"] mod <name>;`.
#![cfg(feature = "acceptance")]
