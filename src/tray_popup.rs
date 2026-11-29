//! The tray popup: every monitor's workspaces with their app icons. Clicking one focuses it and
//! closes the popup, as do Escape and losing focus.

use rune::{Color, Display, El, Key, Pixels, Tx, col, el, row};

use crate::State;
use crate::icons;
use crate::snapshot::{Snapshot, Workspace};
use crate::workspace_style;

/// The popup window's size in logical points before its first snapshot.
pub const SIZE: (f32, f32) = (224.0, 84.0);

/// App icon side in points.
const ICON: f32 = 14.0;
/// A workspace row's height in points.
const ROW: f32 = 34.0;
/// Points between workspace rows.
const ROW_GAP: f32 = 4.0;
/// Points between monitor columns, and around them.
const PAD: f32 = 8.0;
/// Transparent space around the material for its shadow.
const SHADOW_PAD: f32 = 12.0;
/// Points between a workspace's name and its icons.
const NAME_GAP: f32 = 8.0;
/// Horizontal padding inside a workspace row.
const ROW_PAD: f32 = 8.0;
/// The narrowest a column gets.
const MIN_ROW: f32 = 56.0;
/// Points kept for a workspace's name at most; longer names truncate.
const LABEL: f32 = 64.0;
/// Physical pixels between the popup and the tray icon.
const GAP: i32 = 8;

/// The popup's size in logical points for `snapshot`: just its monitor columns, padded. Rows hug
/// their content, so each column is as wide as its widest row.
pub fn size(snapshot: &Snapshot) -> (f32, f32) {
    let rows = snapshot.monitors.iter().map(|m| m.workspaces.len()).max().unwrap_or(0).max(1) as f32;
    let columns = snapshot.monitors.len().max(1) as f32;
    let widths: f32 = snapshot.monitors.iter()
        .map(|m| m.workspaces.iter().map(row_width).fold(MIN_ROW, f32::max))
        .sum::<f32>()
        .max(MIN_ROW);
    let inset = 2.0 * (PAD + SHADOW_PAD);
    (inset + widths + (columns - 1.0) * PAD, inset + rows * ROW + (rows - 1.0) * ROW_GAP)
}

/// A workspace row's width: padding, an estimate of its name's text, and its mosaic (two icons a
/// line, plus the overflow count).
fn row_width(w: &Workspace) -> f32 {
    let mut apps: Vec<_> = w.windows.iter().map(|x| x.process_name.as_str()).collect();
    apps.sort_unstable();
    apps.dedup();
    let across = apps.len().min(2) as f32;
    let more = if apps.len() > 4 { 22.0 } else { 0.0 };
    let mosaic = if apps.is_empty() { 0.0 } else { NAME_GAP + across * ICON + (across - 1.0) * 2.0 + more };
    2.0 * ROW_PAD + (w.label().chars().count() as f32 * 7.5).min(LABEL) + mosaic
}

/// Where to put a `size` popup (physical pixels) beside the tray icon `rect` (`[x, y, w, h]`):
/// centred on the icon and above it, then pushed inside `work` (the work area's origin and size),
/// which puts it beside the taskbar on whichever edge that sits.
pub fn position(rect: [i32; 4], size: (i32, i32), work: ((i32, i32), (u32, u32))) -> (i32, i32) {
    let [x, y, w, _] = rect;
    let ((left, top), (width, height)) = work;
    let inside = |v: i32, start: i32, span: u32, len: i32| v.min(start + span as i32 - len).max(start);
    (inside(x + w / 2 - size.0 / 2, left, width, size.0), inside(y - size.1 - GAP, top, height, size.1))
}

/// The display holding the tray icon `rect`'s centre, else the primary one.
fn display_of(rect: [i32; 4], displays: &[Display]) -> Option<&Display> {
    let (cx, cy) = (rect[0] + rect[2] / 2, rect[1] + rect[3] / 2);
    let holds = |d: &&Display| {
        let ((x, y), (w, h)) = (d.position, d.size);
        (x..x + w as i32).contains(&cx) && (y..y + h as i32).contains(&cy)
    };
    displays.iter().find(holds).or_else(|| displays.iter().find(|d| d.primary)).or(displays.first())
}

/// Opens the popup: sizes it to its content, places it beside the tray icon and shows it with
/// focus.
pub fn open(state: &mut State, tx: &mut Tx, handle: &rune::AppHandle<State>) {
    state.popup_open = true;
    state.popup_accent = workspace_style::system_accent();
    // Escape reaches the popup only while it holds keyboard focus.
    tx.focus_when_shown("tray-popup", false);
    let points = state.core.snapshot().map_or(SIZE, size);
    tx.resize_window_instant(points);
    if let Some(rect) = state.tray.as_ref().and_then(|t| t.rect()) {
        let displays = rune::displays();
        if let Some(display) = display_of(rect, &displays) {
            let scale = display.scale.max(1.0) as f32;
            let pixels = ((points.0 * scale).round() as i32, (points.1 * scale).round() as i32);
            let at = position(rect, pixels, display.work_area());
            tracing::debug!("tray popup at {at:?}, {pixels:?} px, beside the tray icon at {rect:?}");
            handle.set_position(at);
        }
    }
    handle.open();
}

/// Closes the popup.
fn close(state: &mut State, tx: &mut Tx) {
    state.popup_open = false;
    tx.close_window();
}

/// The popup view: monitors left to right, each listing its workspaces.
pub fn view(state: &State, cx: &mut rune::Cx<State>) -> El {
    let mut monitors = row().gap(PAD).padding(PAD);
    if let Some(snapshot) = state.core.snapshot().filter(|_| state.popup_open) {
        let mut sorted: Vec<_> = snapshot.monitors.iter().collect();
        sorted.sort_by_key(|m| m.rect.0);
        for m in sorted {
            let mut column = col().key(format!("monitor:{}", m.id)).gap(ROW_GAP);
            for w in &m.workspaces {
                column = column.child(workspace_row(state, w, cx.env().scale));
            }
            monitors = monitors.child(column);
        }
    }
    col()
        .key("tray-popup")
        .w_full()
        .h_full()
        .padding(SHADOW_PAD)
        .focusable(true)
        .on_key::<State>(|s, ev, tx| {
            let hit = ev.key == Key::Escape;
            if hit {
                close(s, tx);
            }
            hit
        })
        .on_window_focus::<State>(|s, focused, tx| {
            if !focused && s.popup_open {
                close(s, tx);
            }
        })
        .child(workspace_style::material(
            el().key("tray-surface").w_full().h_full(),
            cx.env().scale,
            cx.system_reduced_transparency(),
        ).child(monitors))
}

/// One clickable workspace: its display name and app mosaic, on a glass box when focused.
fn workspace_row(state: &State, w: &Workspace, scale: f32) -> El {
    let mosaic = workspace_style::mosaic(w, ICON, |window, key, size| {
        let icon = state.icons.borrow_mut().get(window.handle as isize, &window.process_name);
        let pixels = Pixels::new();
        pixels.set(icon.width, icon.height, icon.rgba.clone());
        icons::tile(key, &pixels, icon.letter, size)
    });
    let mut r = row()
        .key(format!("workspace:{}", w.name))
        .h(ROW)
        .items_center()
        .gap(NAME_GAP)
        .px(ROW_PAD)
        .radius(3.0)
        .hover_fill(Color::WHITE.alpha(0.06))
        .focus_selected(w.has_focus);
    if w.has_focus {
        r = r.child(workspace_style::marker(&format!("tray-marker:{}", w.name), state.popup_accent, scale));
    }
    let r = r.child(workspace_style::label(w).max_w(LABEL)).child(mosaic);
    let name = w.name.clone();
    r.on_press_tx::<State>(move |s, tx| {
        s.core.send_command(&format!("focus --workspace {name}"));
        close(s, tx);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_sits_above_and_centred_on_the_tray_icon() {
        let work = ((0, 0), (1920, 1032));
        assert_eq!(position([1800, 1040, 32, 40], (200, 300), work), (1800 + 16 - 100, 1040 - 308));
    }

    #[test]
    fn popup_stays_inside_the_work_area() {
        // Icon at the right end of a bottom taskbar: pushed left so its right edge meets the work area's.
        assert_eq!(position([1900, 1040, 20, 40], (400, 300), ((0, 0), (1920, 1032))), (1520, 732));
        // Top taskbar: below it rather than off the top.
        assert_eq!(position([1800, 0, 32, 40], (200, 300), ((0, 48), (1920, 1032))), (1716, 48));
        // A second monitor's work area, left of the primary.
        assert_eq!(position([-40, 1040, 32, 40], (200, 300), ((-1920, 0), (1920, 1032))), (-200, 732));
    }

    #[test]
    fn the_tray_icons_display_holds_its_centre() {
        let display = |x, primary| Display { id: None, name: None, position: (x, 0), size: (1920, 1080), scale: 1.0, primary };
        let displays = [display(0, true), display(-1920, false)];
        assert_eq!(display_of([-40, 1040, 32, 40], &displays).map(|d| d.position.0), Some(-1920));
        assert_eq!(display_of([9000, 0, 32, 40], &displays).map(|d| d.position.0), Some(0));
    }
}
