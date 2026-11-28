//! The tray popup: every monitor's workspaces with their app icons. Clicking one focuses it and
//! closes the popup, as do Escape and losing focus.

use std::collections::HashSet;

use rune::tok::{self, type_};
use rune::{El, Key, Pixels, Tx, col, el, row, text};

use crate::State;
use crate::snapshot::Workspace;

/// The popup window's size in logical points.
pub const SIZE: (f32, f32) = (480.0, 400.0);

/// App icon side in points.
const ICON: f32 = 20.0;

/// Where to put a `size` popup (physical pixels) beside the tray icon `rect` (`[x, y, w, h]`):
/// centred on the icon, on the side of it facing the screen's middle, taskbar-style.
/// shortcut: assumes a bottom taskbar and the primary monitor, upgrade by clamping to the work area.
pub fn position(rect: [i32; 4], size: (i32, i32)) -> (i32, i32) {
    let [x, y, w, _] = rect;
    (x + w / 2 - size.0 / 2, y - size.1 - 8)
}

/// Opens the popup: positions it by the tray icon and shows it with focus.
pub fn open(state: &mut State, tx: &mut Tx, handle: &rune::AppHandle<State>) {
    state.popup_open = true;
    // Escape reaches the popup only while it holds keyboard focus.
    tx.focus_when_shown("tray-popup", false);
    if let Some(rect) = state.tray.as_ref().and_then(|t| t.rect()) {
        handle.set_position(position(rect, (SIZE.0 as i32, SIZE.1 as i32)));
    }
    handle.open();
}

/// Closes the popup.
fn close(state: &mut State, tx: &mut Tx) {
    state.popup_open = false;
    tx.close_window();
}

/// The popup view: monitors left to right, each listing its workspaces.
pub fn view(state: &State, _: &mut rune::Cx<State>) -> El {
    let t = tok::theme(true);
    let mut monitors = row().gap(12.0).padding(12.0);
    if let Some(snapshot) = state.core.snapshot().filter(|_| state.popup_open) {
        let mut sorted: Vec<_> = snapshot.monitors.iter().collect();
        sorted.sort_by_key(|m| m.rect.0);
        for m in sorted {
            let mut column = col().key(format!("monitor:{}", m.id)).gap(6.0).w(200.0);
            for w in &m.workspaces {
                column = column.child(workspace_row(state, w));
            }
            monitors = monitors.child(column);
        }
    }
    col()
        .key("tray-popup")
        .w_full()
        .h_full()
        .fill(t.bg)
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
        .child(monitors)
}

/// One clickable workspace: its label and the deduplicated icons of its apps.
fn workspace_row(state: &State, w: &Workspace) -> El {
    let t = tok::theme(true);
    let mut seen = HashSet::new();
    let mut r = row()
        .key(format!("workspace:{}", w.name))
        .gap(8.0)
        .padding(8.0)
        .radius(8.0)
        .fill(if w.has_focus { t.press } else { t.card })
        .child(text(w.label()).font(type_::BODY).color(t.text).w(40.0));
    for win in w.windows.iter().filter(|win| seen.insert(win.process_name.as_str())) {
        let icon = state.icons.borrow_mut().get(win.handle as isize, &win.process_name);
        let pixels = Pixels::new();
        pixels.set(icon.width, icon.height, icon.rgba.clone());
        r = r.child(el().key(format!("icon:{}:{}", w.name, win.process_name)).w(ICON).h(ICON).pixels(&pixels));
    }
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
        assert_eq!(position([1800, 1040, 32, 40], (480, 400)), (1800 + 16 - 240, 1040 - 408));
    }
}
