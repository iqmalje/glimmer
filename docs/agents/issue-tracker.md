# Issue tracker: Board (local)

Specs live as files; tickets live as tasks on a local Vercel Board (`vb serve`, see the agent-loop toolkit's README).

- Board URL: `http://127.0.0.1:4100/api/board` (`BOARD_URL`)
- Work channel: `glaze-hud/work`. Specs channel: `glaze-hud/specs`.
- Integration branch for a feature: `feat/<feature-slug>`
- Ticket rules (tier, risk, test, step, plan wiring): the toolkit's `RUBRIC.md`

Run the board CLI from the toolkit: `npx vb ...` there, or `node <toolkit>/node_modules/@vercel/board/dist/cli.mjs ...`.

## When a skill says "publish the spec"

1. Write it to `docs/specs/<feature-slug>.md`.
2. Keep **User Stories to at most 10**, only the ones that change behaviour. Implementation decisions name interfaces and modules, never code.
3. In Testing Decisions, write each acceptance scenario as one Given / When / Then line. These become the acceptance e2e tests.
4. Post a pointer: `vb post glaze-hud/specs "Spec: <title> — docs/specs/<feature-slug>.md"`.

## When a skill says "publish the tickets"

1. Create the integration branch: `git branch feat/<feature-slug>` (from `main`).
2. Write `.scratch/<feature-slug>/plan.json`: a JSON array of `{ key, text, labels, needs, for }`, as `RUBRIC.md` shows.
   - `text`: what to build from the user's view, acceptance criteria as a short checklist, and `Spec: docs/specs/<feature-slug>.md`. Under 2,000 characters. No file paths or code.
   - `labels`: `step`, `tier`, `risk`, `test`, `branch=feat/<feature-slug>`, and `verify` when it differs from the repo's default.
   - `for`: `codex`, `claude`, or `human`; leave it out for the shared pool.
   - Always include: an `acceptance-tests` task (other family from most builds), an `accept` task needing every build and the acceptance tests, a final `review` task, and a `for: human` PR task last.
   - `risk=high` builds get their own `review` task, and their dependents `need` that review.
3. Show the breakdown to the user (the quiz step) and wait for approval.
4. Publish: `vb tasks create glaze-hud/work --file .scratch/<feature-slug>/plan.json --idempotency-key <feature-slug>`

## When a skill says "fetch the relevant ticket"

`vb read <id>`: the root is the ticket, the replies are its work log.

## Wayfinding operations

Use the local-markdown convention: `.scratch/<effort>/map.md` and `.scratch/<effort>/issues/NN-<slug>.md`, as in Matt Pocock's local tracker.
