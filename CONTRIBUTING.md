# Contributing to Glimmer

Glimmer is an early alpha, so the rules are short.

## Issues: open to everyone

[Open an issue](https://github.com/iqmalje/glimmer/issues/new) for a bug, an idea or a question. Search the open ones first, and
add to one that fits instead of starting another.

For a bug, please say:

- what you did, what you expected, and what happened instead
- your Windows and GlazeWM versions
- your graphics card, if it's about drawing, speed or battery

A screenshot helps. Check it for anything private first: the workspace display shows which apps you have open.

## Pull requests: only from the maintainer, for now

GitHub won't let anyone else open one. If you know how to fix something, describe the fix in an
issue; that's just as welcome. You're free to fork Glimmer and change your copy, under the
[MIT license](LICENSE).

This will be looked at again once Glimmer is past its alpha.

## Rules for the code

- `cargo fmt`, `cargo clippy --all-targets` and `cargo test` all pass, without warnings from this
  code.
- No `.unwrap()` outside tests. Errors use `anyhow`, and logs use `tracing`.
- Every function has a doc comment, and every `unsafe` block has a `SAFETY:` one.
- New logic comes with a test.
- Rune and the crates patched beside it in `Cargo.toml` always move to a new version together.
