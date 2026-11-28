# Glossary

| Term | Meaning |
|---|---|
| **GlazeWM** | The tiling window manager this app sits beside. Owns all window management; glaze-hud only observes it and sends it commands. |
| **IPC** | GlazeWM's WebSocket server on `127.0.0.1:6123`. Text messages in (queries, commands, subscriptions), JSON messages out. |
| **Bridge** | glaze-hud's one connection to the IPC: queries, subscribes, sends commands, reconnects when GlazeWM restarts. |
| **Snapshot** | glaze-hud's current picture of GlazeWM: monitors, their workspaces in order, each workspace's windows, which workspace is focused, and whether GlazeWM is paused. Rebuilt from queries, kept current by events. |
| **Workspace** | A GlazeWM workspace, identified by its `name` (shown as `displayName` when set). Each lives on one monitor. |
| **Displayed workspace** | The workspace currently shown on a monitor (`isDisplayed`). Each monitor has one. |
| **Focused workspace** | The displayed workspace that holds focus (`hasFocus`). There is one at a time. |
| **App** | A program identified by its **process name** as GlazeWM reports it (`processName`, e.g. `chrome`). Assignments and icons key on it. |
| **App icon** | The RGBA image glaze-hud shows for an app, extracted from its executable and cached per process name. Falls back to a lettered tile. |
| **HUD** | The transient, click-through, never-focused overlay on a monitor: a **capsule** showing that monitor's workspaces in order with their app icons and a **marker** on the displayed workspace. Fades out after a short time. |
| **HUD trigger** | An event that shows the HUD: a **workspace switch** (the focused workspace changes) or a **window move** (a window now belongs to a different workspace than before). |
| **Tray icon** | glaze-hud's notification-area icon. Shows the focused workspace's name. |
| **Tray popup** | The panel a left click on the tray icon opens: every monitor's workspaces with their app icons. Clicking a workspace focuses it. |
| **Tray menu** | The right-click menu on the tray icon: settings toggles and actions. |
| **Board** | The default-apps window: running apps on one side, workspaces on the other. The user assigns apps to workspaces and saves. |
| **Assignment** | One app (process name) → one workspace name. Saved as a GlazeWM window rule. |
| **Managed block** | The part of GlazeWM's `config.yaml` that glaze-hud owns: the window rules between its begin and end marker comments. glaze-hud never edits anything outside it. |
| **Settings** | glaze-hud's own preferences (HUD on/off, HUD position), in `%USERPROFILE%\.glzr\glaze-hud\settings.toml`. |
