//! The `Snapshot`: glaze-hud's picture of GlazeWM, built from `query monitors` and `query paused`.

use serde_json::Value;

/// glaze-hud's current picture of GlazeWM.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// Monitors in GlazeWM's order.
    pub monitors: Vec<Monitor>,
    /// Whether GlazeWM's tiling is paused.
    pub paused: bool,
}

/// A GlazeWM monitor and its workspaces in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// GlazeWM's container id.
    pub id: String,
    /// The OS device name, e.g. `\\.\DISPLAY1`.
    pub device_name: String,
    /// Physical rectangle as `(x, y, width, height)`.
    pub rect: (i64, i64, i64, i64),
    /// Whether this monitor holds focus.
    pub has_focus: bool,
    /// Workspaces in GlazeWM's order.
    pub workspaces: Vec<Workspace>,
}

/// A GlazeWM workspace and the windows under it.
#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    /// The workspace's identifying name.
    pub name: String,
    /// The name to show instead of `name`, when set.
    pub display_name: Option<String>,
    /// Whether this is the focused workspace.
    pub has_focus: bool,
    /// Whether this is its monitor's displayed workspace.
    pub is_displayed: bool,
    /// Every window under the workspace, split containers flattened.
    pub windows: Vec<Window>,
}

/// A window GlazeWM manages.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// The native window handle.
    pub handle: u64,
    /// The owning process's name, e.g. `chrome`.
    pub process_name: String,
    /// The window title.
    pub title: String,
    /// Physical rectangle as `(x, y, width, height)`.
    pub rect: (i64, i64, i64, i64),
    /// Whether this window holds focus.
    pub has_focus: bool,
}

impl Snapshot {
    /// Builds a snapshot from `query monitors`' `monitors` array and the paused state.
    /// Missing fields fall back to empty values rather than failing the whole snapshot.
    pub fn from_monitors(monitors: &Value, paused: bool) -> Self {
        let monitors = children(monitors)
            .iter()
            .map(|m| Monitor {
                id: string(&m["id"]),
                device_name: string(&m["deviceName"]),
                rect: rect(m),
                has_focus: m["hasFocus"].as_bool().unwrap_or(false),
                workspaces: children(&m["children"])
                    .iter()
                    .filter(|w| w["type"] == "workspace")
                    .map(workspace)
                    .collect(),
            })
            .collect();
        Self { monitors, paused }
    }

    /// The workspace that holds focus, if any.
    pub fn focused_workspace(&self) -> Option<&Workspace> {
        self.monitors.iter().flat_map(|m| &m.workspaces).find(|w| w.has_focus)
    }
}

impl Workspace {
    /// The name to show: `display_name` when set, otherwise `name`.
    pub fn label(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }
}

/// Parses one workspace container.
fn workspace(w: &Value) -> Workspace {
    let mut windows = Vec::new();
    collect_windows(&w["children"], &mut windows);
    Workspace {
        name: string(&w["name"]),
        display_name: w["displayName"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
        has_focus: w["hasFocus"].as_bool().unwrap_or(false),
        is_displayed: w["isDisplayed"].as_bool().unwrap_or(false),
        windows,
    }
}

/// Collects windows from a `children` array, descending into split containers.
fn collect_windows(nodes: &Value, out: &mut Vec<Window>) {
    for node in children(nodes) {
        match node["type"].as_str() {
            Some("window") => out.push(Window {
                handle: node["handle"].as_u64().unwrap_or(0),
                process_name: string(&node["processName"]),
                title: string(&node["title"]),
                rect: rect(node),
                has_focus: node["hasFocus"].as_bool().unwrap_or(false),
            }),
            Some("split") => collect_windows(&node["children"], out),
            _ => {}
        }
    }
}

/// The array in `v`, or an empty slice.
fn children(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// The string in `v`, or an empty string.
fn string(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// The container's `(x, y, width, height)`, missing values as 0.
fn rect(c: &Value) -> (i64, i64, i64, i64) {
    (int(&c["x"]), int(&c["y"]), int(&c["width"]), int(&c["height"]))
}

/// The integer in `v`, or 0.
fn int(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_glazewm::{monitor, split, window, workspace};
    use serde_json::json;

    #[test]
    fn parses_monitors_workspaces_and_nested_windows() {
        let mut nested = window(2, "code", "Ed", true);
        for (key, value) in [("x", 1920), ("y", 0), ("width", 1280), ("height", 1440)] {
            nested[key] = json!(value);
        }
        let monitors = json!([
            monitor("m1", "DISPLAY1", (0, 0, 1920, 1080), false, vec![workspace("1", false, true, vec![])]),
            monitor(
                "m2",
                "DISPLAY2",
                (1920, 0, 2560, 1440),
                true,
                vec![workspace(
                    "2",
                    true,
                    true,
                    vec![window(1, "chrome", "Tab", false), split("s", vec![nested])],
                )],
            ),
        ]);
        let s = Snapshot::from_monitors(&monitors, true);
        assert!(s.paused);
        assert_eq!(s.monitors.len(), 2);
        assert_eq!(s.monitors[1].rect, (1920, 0, 2560, 1440));
        let focused = s.focused_workspace().unwrap();
        assert_eq!(focused.label(), "2");
        let procs: Vec<_> = focused.windows.iter().map(|w| w.process_name.as_str()).collect();
        assert_eq!(procs, ["chrome", "code"]);
        assert_eq!(focused.windows[1].handle, 2);
        assert_eq!(focused.windows[1].rect, (1920, 0, 1280, 1440));
    }

    #[test]
    fn label_prefers_display_name() {
        let mut w = workspace("1", true, true, vec![]);
        w["displayName"] = json!("web");
        let s = Snapshot::from_monitors(&json!([monitor("m", "D", (0, 0, 1, 1), true, vec![w])]), false);
        assert_eq!(s.focused_workspace().unwrap().label(), "web");
    }
}
