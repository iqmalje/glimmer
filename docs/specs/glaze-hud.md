# glaze-hud: workspace HUD, tray popup and default-apps board for GlazeWM

## Problem Statement

I run GlazeWM on Windows with Zebar as its status bar. I don't like a bar across the top of every monitor. On macOS I use Spaceman and love its quiet style: no bar, a small menu-bar icon that lists my workspaces with their apps' icons, a quick capsule that pops up when I switch workspaces and fades away, and a board where I drop apps onto the workspaces they should open on. GlazeWM has none of that, and Spaceman is macOS-only.

## Solution

glaze-hud is a small Windows app that runs beside GlazeWM and replaces Zebar. GlazeWM launches it at startup.

- A **tray icon** shows the focused workspace's name. Left click opens the **tray popup**: every monitor's workspaces with their app icons. Clicking one switches to it. Right click opens the **tray menu** with settings and actions.
- The **HUD** pops up on the monitor that changed when I switch workspaces or send a window to another workspace. It's a capsule showing that monitor's workspaces with app icons and a marker on the one I'm on, then it fades out. It never takes focus and clicks pass through it.
- The **board** lets me assign apps to workspaces. Saving writes GlazeWM window rules and immediately reloads GlazeWM. The rules send new windows to their assigned workspaces, and the reload can also move open windows of assigned apps.

It only watches GlazeWM and sends it commands. It never moves windows itself.

## User Stories

1. As a GlazeWM user, I want a tray icon that shows my focused workspace's name, so that I can see where I am without a bar.
2. As a GlazeWM user, I want to left-click the tray icon and see every monitor's workspaces with the icons of the apps on them, so that I can see what's running where at a glance.
3. As a GlazeWM user, I want to click a workspace in the tray popup to switch to it, so that I can navigate with the mouse.
4. As a GlazeWM user, I want a HUD capsule to appear on the monitor I switched on, showing its workspaces, their app icons and a marker on the new one, then fade away, so that I get feedback without a permanent bar.
5. As a GlazeWM user, I want the HUD to appear when I send a window to another workspace, with that window's icon now under its new workspace, so that I can see where it went.
6. As a GlazeWM user, I want the HUD never to steal focus or block clicks, so that it never gets in the way of typing or clicking.
7. As a GlazeWM user, I want tray menu items to turn the HUD on or off, put it at the top or bottom of the screen, pause or resume tiling, reload GlazeWM's config, open the board, and quit, with my choices remembered across restarts, so that I can control it without editing files.
8. As a GlazeWM user, I want a board that shows my running apps with their icons and lets me assign each to a workspace, so that I can set up default workspaces visually.
9. As a GlazeWM user, I want saving the board to write GlazeWM window rules and reload GlazeWM, without touching anything else in my config, so that open and future windows of those apps go to their assigned workspaces and my hand-written config is safe.
10. As a GlazeWM user, I want glaze-hud to keep working when GlazeWM restarts or isn't running yet, and to quit when GlazeWM exits, so that I never have to babysit it.

## Implementation Decisions

**Shape**
- One Rust crate: a library holding everything testable, and a thin binary that launches it. MIT licensed. One instance at a time (Rune's single-instance support); a second launch just exits.
- Modules: **bridge** (IPC connection), **snapshot** (GlazeWM state model), **core** (turns snapshot changes into UI state, HUD triggers and outgoing commands), **icons** (app icon extraction and cache), **settings**, **rules** (managed-block reader and writer), plus one Rune view per surface (**hud**, **tray popup**, **board**) and thin native adapters (tray icon and menu, overlay windows).
- The core is plain Rust with an injectable clock and no Rune or Win32 dependency, so tests can drive it directly. Views take core state and send user actions back to the core.

**GlazeWM IPC contract** (stock GlazeWM v3; never link GlazeWM crates)
- WebSocket at `ws://127.0.0.1:6123` by default. The URL is configurable (an environment variable and a constructor argument) so tests can point it at a fake server on a free port.
- Requests are text frames in GlazeWM CLI syntax: `query monitors`, `query workspaces`, `query paused`, `sub -e <event> <event> ...`, and `command <command>` (for example `command focus --workspace 3`, `command wm-toggle-pause`, `command wm-reload-config`).
- Replies are JSON tagged by `messageType`. `client_response` has `clientMessage`, `data`, `error` and `success`. `event_subscription` has `subscriptionId`, `data`, `error` and `success`, and its `data` is an event tagged by `eventType`. Fields are camelCase.
- Containers are tagged by `type` (`monitor`, `workspace`, `split`, `window`) and nest through `children`. Windows sit under workspaces, possibly inside split containers.
  - Monitors carry `id`, `x`, `y`, `width`, `height`, `deviceName` and `hasFocus`.
  - Workspaces carry `id`, `name`, `displayName`, `hasFocus` and `isDisplayed`.
  - Windows carry `id`, `handle`, `processName`, `title` and `hasFocus`.
- Subscribed events: `workspace_activated`, `workspace_deactivated`, `workspace_updated`, `focus_changed`, `focused_container_moved`, `window_managed`, `window_unmanaged`, `monitor_added`, `monitor_removed`, `monitor_updated`, `pause_changed`, `user_config_changed`, `application_exiting`.
- Snapshot upkeep: on connect, query monitors (which nest workspaces and windows) and paused state. After any structural event, re-query monitors rather than patching the tree by hand. This favours correctness; queries are cheap and local.
- The bridge runs off the UI thread and reconnects with backoff when the socket drops or GlazeWM isn't running yet. `application_exiting` quits glaze-hud. Snapshots arrive in order, and a command's reply arrives before the snapshot it causes.

**HUD triggers**
- **Workspace switch**: the focused workspace's name differs from the previous snapshot's. The HUD shows on that workspace's monitor.
- **Window move**: GlazeWM emits no dedicated event for `move --workspace`, so detect it by diffing snapshots. A window handle that stays managed but belongs to a different workspace than in the previous snapshot counts as moved. The HUD shows on the destination workspace's monitor. If a switch and a move happen in the same snapshot, show the HUD once per affected monitor.
- Nothing else triggers it. Focus moving between windows on the same workspace, layout and direction changes, and windows opening or closing don't.
- Each trigger restarts that monitor's HUD timer: visible about 1.2 s, then a short fade. Every monitor's HUD is independent.

**HUD presentation**
- One Rune overlay window per monitor: transparent, borderless, topmost, click-through, never activated, kept out of the taskbar and Alt-Tab (Windows no-activate and tool-window options). It is placed in the monitor's work area at the bottom (default) or top, per settings.
- Map GlazeWM monitors to Rune displays by matching physical rectangles. Re-read Rune's display list when GlazeWM reports monitor changes, and open or close overlays to match.
- The capsule lists that monitor's workspaces in GlazeWM order. Each shows its display name (or name) and up to a few app icons, deduplicated by process name, with a "+N" for the rest. A marker sits on the displayed workspace and animates to the new one. Spaceman's HUD is the visual reference.
- Skip showing the HUD while the focused window covers its whole monitor (fullscreen games, video), checked from the snapshot's window rectangle against the monitor's.

**Tray**
- The tray icon's image is drawn from the focused workspace's name (short text on a rounded tile), and its tooltip says "Workspace <name>". It updates on every focus change.
- The tray popup is a borderless, topmost, compact Rune window placed next to the tray icon (Rune reports the tray icon's rectangle). It shows monitors in left-to-right order, each with its workspaces and app icons, and the focused one highlighted. Clicking a workspace sends `focus --workspace <name>` and closes the popup. It closes on losing focus or Escape.
- Tray menu: Show HUD (check), HUD at top (check), Pause tiling (check, reflecting `pause_changed`), Reload GlazeWM config, Default apps…, Quit.

**App icons**
- From a window handle, find the owning process's executable path and extract its shell icon at a HUD-friendly size (at least 32 px, ideally 48–64 px) as straight RGBA.
- Store apps hosted by `ApplicationFrameHost` resolve to the hosted app's process before extraction.
- Cache by process name. When extraction fails, fall back to a tile showing the app name's first letter.

**Settings**
- `%USERPROFILE%\.glzr\glaze-hud\settings.toml` holds the HUD on/off switch (default on) and the HUD position (default bottom). It's read at start and written on change. A missing or invalid file falls back to the defaults and logs a warning.

**Managed block (the board's output)**
- The GlazeWM config path is `GLAZEWM_CONFIG_PATH` when set, otherwise `%USERPROFILE%\.glzr\glazewm\config.yaml`. `user_config_changed` updates it to the path GlazeWM actually loaded.
- glaze-hud owns only the lines between two marker comments (`# glaze-hud:begin` and `# glaze-hud:end`) inside the top-level `window_rules` list. If the markers are missing, they go at the end of that list, and the list is created if it doesn't exist.
- Each assignment becomes one rule: match the window process exactly, run `move --workspace <name>`, on `manage`. One app has at most one assignment.
- The writer is text-based: every byte outside the managed block survives, comments included. Reading parses only the managed block back into assignments. A malformed block is reported as an error, never overwritten silently.
- On save, back up the current file once as `config.yaml.glaze-hud.bak` (overwritten on each save), write atomically (temp file then rename), then immediately send `wm-reload-config`. GlazeWM reapplies `manage` rules to open managed windows, so the reload can move windows of assigned apps to their workspaces. If GlazeWM's reply has `success: false`, restore the backup, reload again, and show the error on the board. [GlazeWM reload implementation](https://github.com/glzr-io/glazewm/blob/v3.9.1/packages/wm/src/commands/general/reload_config.rs#L20-L27)

**Board**
- An ordinary Rune window, opened from the tray menu and closable. It lists running apps (unique process names from the snapshot, with icons) and the workspaces GlazeWM knows. Assigning means dragging an app onto a workspace, or picking a workspace from the app's menu. "None" clears an assignment.
- It opens showing the assignments already in the managed block, including apps not running now. Save writes them as above. The save confirmation notes that open windows of assigned apps may move. If saving fails, the board shows the error.

## Testing Decisions

- Test behaviour through public interfaces: the core's API, each view's headless Rune runtime (elements found by key, the virtual clock stepped with frames), the rules writer's text in and out, and the bridge against a fake GlazeWM. Never assert on private fields or Win32 calls.
- **Fake GlazeWM**: a test-support WebSocket server on a free port that speaks the IPC contract above. It answers queries from a scripted snapshot, pushes events, can change the snapshot between events, answers commands with scripted success or failure, and records every text frame received. Every slice test and acceptance test uses it, and no test needs real GlazeWM.
- Native adapters (tray icon, overlay window creation, Win32 icon extraction) get a thin smoke test each. Icon extraction is tested against a real system executable (for example `explorer.exe`) and must return a non-empty RGBA image of the requested size.
- Unit tests for the snapshot diff (switch and move detection), the rules reader/writer (round trip, byte preservation outside the block, missing markers, missing `window_rules`, malformed block) and settings.
- Acceptance scenarios (written first, under `tests/acceptance/`, run with `cargo test --features acceptance`):
  1. Given a fake GlazeWM with one monitor holding workspaces 1, 2 and 3, Chrome on 1 and Code on 2, when workspace 2 is activated, then that monitor's HUD becomes visible listing 1, 2 and 3 in order, with the marker on 2, Chrome's icon under 1 and Code's under 2, and it is hidden again 2 s later.
  2. Given two monitors, A with workspaces 1–5 and B with 6–10, when workspace 7 is activated, then only B's HUD becomes visible, and it lists 6–10.
  3. Given Chrome on workspace 1, when the fake GlazeWM reports Chrome on workspace 3 (on the same monitor) after a `focus_changed` event, then the HUD becomes visible with Chrome's icon under 3 and not under 1.
  4. Given focus moves from one window to another on the same workspace, when `focus_changed` arrives, then no HUD becomes visible.
  5. Given the HUD is turned off in settings, when a workspace is activated, then no HUD becomes visible.
  6. Given the focused workspace is 4, when glaze-hud connects, then the tray tooltip says "Workspace 4", and it says "Workspace 2" after workspace 2 is activated.
  7. Given the tray popup is open, when the user clicks workspace 3, then glaze-hud sends `command focus --workspace 3` and the popup closes.
  8. Given GlazeWM is not paused, when the user picks Pause tiling, then glaze-hud sends `command wm-toggle-pause`, and the item shows checked after `pause_changed` reports paused.
  9. Given a config file with hand-written rules and comments, when the user assigns Chrome to 1 and Code to 2 on the board and saves, then the file has a managed block with exactly those two rules, every byte outside the block is unchanged, and glaze-hud sends `command wm-reload-config`.
  10. Given the fake GlazeWM answers `wm-reload-config` with `success: false`, when the user saves the board, then the config file is byte-identical to before and the board shows the error.
  11. Given a config file whose managed block assigns Slack to 3, when the board opens with Slack not running, then it shows Slack assigned to 3.
  12. Given GlazeWM isn't running when glaze-hud starts, when the fake GlazeWM starts listening later, then glaze-hud connects and the tray tooltip shows the focused workspace.
  13. Given glaze-hud is connected, when `application_exiting` arrives, then glaze-hud quits.
- Prior art: Rune's headless runtime tests (Rune's `examples/hello` test, and "Testing an app headless" in Rune's README), plus the placeholder headless test in this repo.

## Out of Scope

- HUD on layout or tiling-direction toggles, on focus changes within a workspace, and on window open or close.
- Automatic workspace suggestions by app category, Spaceman's "layouts" HUD style, and custom workspace ordering.
- A full settings window beyond the tray menu, launch-at-login (GlazeWM's `startup_commands` launches it), an updater, an installer.
- Editing GlazeWM config outside the managed block, including removing Zebar from `startup_commands` (a manual step, see Further Notes).
- macOS and Linux.

## Further Notes

- To swap Zebar out (manual, one time): in GlazeWM's config, replace `shell-exec zebar` in `startup_commands` with `shell-exec <path to glaze-hud.exe>`, drop the Zebar `taskkill` from `shutdown_commands`, and lower `gaps.outer_gap.top` (sized for Zebar) to match the other edges.
- GlazeWM emits nothing on `move --workspace`, so move detection relies on the event that follows it (normally `focus_changed`) and the snapshot diff. Verify this against real GlazeWM before release; if some move emits nothing at all, note it rather than polling.
- Rune is pre-release and pinned. Rune doesn't report display changes, so monitor changes come from GlazeWM's events.
