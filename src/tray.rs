//! The tray icon adapter: a rounded tile with the focused workspace's name, and its tooltip.

use anyhow::{Result, anyhow};
use rune::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use crate::core::{MenuState, TrayView};

/// The tray tile's width and height in pixels.
pub const TILE: u32 = 32;

/// An item of the tray menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    /// Toggle the HUD on or off.
    ShowHud,
    /// Toggle the HUD between the bottom and the top of the screen.
    HudAtTop,
    /// Pause or resume GlazeWM's tiling.
    PauseTiling,
    /// Make GlazeWM reload its config.
    ReloadConfig,
    /// Open the board.
    DefaultApps,
    /// Quit glaze-hud.
    Quit,
}

impl MenuAction {
    /// The menu item ids, which come back in `TrayEvent::Menu`.
    const IDS: [(MenuAction, &'static str); 6] = [
        (Self::ShowHud, "show-hud"),
        (Self::HudAtTop, "hud-at-top"),
        (Self::PauseTiling, "pause-tiling"),
        (Self::ReloadConfig, "reload-config"),
        (Self::DefaultApps, "default-apps"),
        (Self::Quit, "quit"),
    ];

    /// This action's menu item id.
    fn id(self) -> &'static str {
        Self::IDS.iter().find(|(a, _)| *a == self).map_or("", |(_, i)| i)
    }

    /// The action whose menu item has `id`.
    fn from_id(id: &str) -> Option<Self> {
        Self::IDS.iter().find(|(_, i)| *i == id).map(|(a, _)| *a)
    }
}

/// The tray menu for `state`, in display order.
pub fn menu_items(state: &MenuState) -> Vec<TrayItem> {
    let check = |a: MenuAction, label, on| TrayItem::check(a.id(), label, on);
    vec![
        check(MenuAction::ShowHud, "Show HUD", state.show_hud),
        check(MenuAction::HudAtTop, "HUD at top", state.hud_at_top),
        check(MenuAction::PauseTiling, "Pause tiling", state.pause_tiling_checked),
        TrayItem::Separator,
        TrayItem::action(MenuAction::ReloadConfig.id(), "Reload GlazeWM config"),
        TrayItem::action(MenuAction::DefaultApps.id(), "Default apps..."),
        TrayItem::Separator,
        TrayItem::action(MenuAction::Quit.id(), "Quit"),
    ]
}

/// Creates the tray icon with its menu, showing a placeholder until the first snapshot arrives.
/// `on_click` runs on a left click and `on_menu` on each picked item, both on the tray's thread.
pub fn create(
    state: &MenuState,
    on_click: impl Fn() + Send + Sync + 'static,
    on_menu: impl Fn(MenuAction) + Send + Sync + 'static,
) -> Result<Tray> {
    let icon = TrayIcon::rgba(TILE, TILE, tile("-"));
    let spec = TraySpec::new("dev.glaze-hud", "glaze-hud", icon)
        .tooltip("glaze-hud: connecting to GlazeWM")
        .menu(menu_items(state));
    Tray::new(spec, move |event| {
        match event {
            TrayEvent::Activate { .. } => on_click(),
            TrayEvent::Menu(id) => MenuAction::from_id(&id).iter().for_each(|&a| on_menu(a)),
            _ => {}
        }
    })
    .map_err(|e| anyhow!("create tray icon: {e}"))
}

/// Shows `state` in the tray menu.
pub fn show_menu(tray: &Tray, state: &MenuState) {
    tray.set_menu(menu_items(state));
}

/// Shows `view` on the tray icon.
pub fn show(tray: &Tray, view: &TrayView) {
    if let Err(e) = tray.set_icon(TrayIcon::rgba(TILE, TILE, tile(&view.label))) {
        tracing::warn!("set tray icon: {e}");
    }
    tray.set_tooltip(view.tooltip.clone());
}

/// Draws `label` (its first three characters, upper-cased) in white on a dark rounded tile, as
/// straight RGBA rows of `TILE` × `TILE` pixels.
pub fn tile(label: &str) -> Vec<u8> {
    let size = TILE as usize;
    let mut px = vec![0u8; size * size * 4];
    let (radius, half) = (7.0f32, TILE as f32 / 2.0);
    for y in 0..size {
        for x in 0..size {
            // Signed distance to the rounded rectangle, anti-aliased over one pixel.
            let q = |v: usize| ((v as f32 + 0.5 - half).abs() - (half - radius)).max(0.0);
            let d = (q(x).powi(2) + q(y).powi(2)).sqrt() - radius;
            let alpha = ((0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u8;
            px[(y * size + x) * 4..][..4].copy_from_slice(&[40, 40, 46, alpha]);
        }
    }
    let chars: Vec<char> = label.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_uppercase).take(3).collect();
    let n = chars.len().max(1);
    // Glyphs are 3 × 5 cells with a one-cell gap; pick the largest cell that fits the tile.
    let cell = (28 / (4 * n - 1)).min(4);
    let (width, height) = ((4 * n - 1) * cell, 5 * cell);
    let (left, top) = ((size - width) / 2, (size - height) / 2);
    for (i, &c) in chars.iter().enumerate() {
        for (row, bits) in glyph(c).iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) == 0 {
                    continue;
                }
                for dy in 0..cell {
                    for dx in 0..cell {
                        let (x, y) = (left + (i * 4 + col) * cell + dx, top + row * cell + dy);
                        px[(y * size + x) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
                    }
                }
            }
        }
    }
    px
}

/// A 3 × 5 bitmap for `c`, one row per byte, leftmost cell in bit 2. Unknown characters draw a dash.
fn glyph(c: char) -> [u8; 5] {
    match c {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b001, 0b001, 0b001],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        'A' => [0b010, 0b101, 0b111, 0b101, 0b101],
        'B' => [0b110, 0b101, 0b110, 0b101, 0b110],
        'C' => [0b011, 0b100, 0b100, 0b100, 0b011],
        'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        'F' => [0b111, 0b100, 0b110, 0b100, 0b100],
        'G' => [0b011, 0b100, 0b101, 0b101, 0b011],
        'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        'J' => [0b001, 0b001, 0b001, 0b101, 0b010],
        'K' => [0b101, 0b101, 0b110, 0b101, 0b101],
        'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
        'M' => [0b101, 0b111, 0b111, 0b101, 0b101],
        'N' => [0b110, 0b101, 0b101, 0b101, 0b101],
        'O' => [0b010, 0b101, 0b101, 0b101, 0b010],
        'P' => [0b110, 0b101, 0b110, 0b100, 0b100],
        'Q' => [0b010, 0b101, 0b101, 0b110, 0b011],
        'R' => [0b110, 0b101, 0b110, 0b101, 0b101],
        'S' => [0b011, 0b100, 0b010, 0b001, 0b110],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'V' => [0b101, 0b101, 0b101, 0b101, 0b010],
        'W' => [0b101, 0b101, 0b111, 0b111, 0b101],
        'X' => [0b101, 0b101, 0b010, 0b101, 0b101],
        'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
        'Z' => [0b111, 0b001, 0b010, 0b100, 0b111],
        _ => [0b000, 0b000, 0b111, 0b000, 0b000],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white(px: &[u8]) -> usize {
        px.chunks(4).filter(|p| p == &[255, 255, 255, 255]).count()
    }

    #[test]
    fn tile_is_rounded_and_draws_the_label() {
        let one = tile("1");
        assert_eq!(one.len(), (TILE * TILE * 4) as usize);
        assert_eq!(one[3], 0, "corner is transparent");
        assert_eq!(one[((16 * TILE + 1) * 4 + 3) as usize], 255, "edge midpoint is opaque");
        assert!(white(&one) > 0);
        assert_ne!(one, tile("2"));
        // Long names fit: up to three characters, never out of bounds.
        assert!(white(&tile("web dev")) > 0);
        assert_eq!(tile("web"), tile("WEB"));
        assert!(white(&tile("")) == 0 && white(&tile("é")) > 0);
    }
}
