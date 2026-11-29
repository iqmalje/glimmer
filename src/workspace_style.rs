//! Shared material, typography and workspace tiles for the HUD and tray popup.

use std::collections::HashSet;

use rune::color::srgb_decode;
use rune::tok::{Family, TextStyle};
use rune::{Color, El, col, el, row, text};
use windows::UI::ViewManagement::{UIColorType, UISettings};

use crate::snapshot::{Window, Workspace};

/// The Windows UI font stack for workspace names and icon counts.
const UI_FONT: Family = Family::Named("Segoe UI Variable, Segoe UI");
/// The maximum number of icons shown before an overflow count.
const MAX_ICONS: usize = 4;
/// Points between tiles in a mosaic.
const TILE_GAP: f32 = 2.0;

/// Reads the accent Windows uses for UI controls.
pub(crate) fn system_accent() -> Color {
    let color = UISettings::new().and_then(|settings| settings.GetColorValue(UIColorType::Accent));
    accent(color.ok().map(|color| [color.R, color.G, color.B]))
}

/// The fallback accent when Windows cannot report the user's setting.
pub(crate) fn fallback_accent() -> Color {
    rgb([0x60, 0xaa, 0xff])
}

/// Converts Windows' RGB bytes or resolves the fallback.
fn accent(color: Option<[u8; 3]>) -> Color {
    color.map_or_else(fallback_accent, rgb)
}

/// Converts straight sRGB bytes to Rune's linear colour.
fn rgb(channels: [u8; 3]) -> Color {
    let [r, g, b] = channels.map(|c| srgb_decode(f32::from(c) / 255.0));
    Color { r, g, b, a: 1.0 }
}

/// Gives a surface a soft shadow, a dark tint and a one-physical-pixel top edge.
pub(crate) fn material(surface: El, scale: f32, opaque: bool) -> El {
    surface
        .radius(9.0)
        .fill(rgb([0x1b, 0x20, 0x29]).alpha(if opaque { 1.0 } else { 0.93 }))
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.42))
        .child(
            el().key("surface-highlight")
                .pin(Some(9.0), Some(0.0), Some(9.0), None)
                .h(1.0 / scale.max(1.0))
                .fill(Color::WHITE.alpha(0.18)),
        )
}

/// Corner radius of the glass box: the capsule's radius minus its padding.
const GLASS_RADIUS: f32 = 3.0;

/// Builds the frosted glass box behind a current workspace group, shared by the HUD and popup.
/// It fills its parent, so the parent's size is the box's size.
pub(crate) fn marker(key: &str, accent: Color, scale: f32) -> El {
    el().key(key)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(GLASS_RADIUS)
        .fill(Color::WHITE.alpha(0.12))
        .border(1.0, accent.alpha(0.35))
        .child(
            el().key(format!("{key}-highlight"))
                .pin(Some(GLASS_RADIUS), Some(0.0), Some(GLASS_RADIUS), None)
                .h(1.0 / scale.max(1.0))
                .fill(Color::WHITE.alpha(0.32)),
        )
}

/// The GlazeWM display name, constrained by the caller's layout.
pub(crate) fn label(workspace: &Workspace) -> El {
    text(workspace.label())
        .key(format!("workspace-label:{}", workspace.name))
        .font(TextStyle::new(12.0, 600.0).family(UI_FONT))
        .color(rgb([0xf3, 0xf6, 0xfa]))
        .truncate()
}

/// Packs the first four unique app icons into one or two rows and shows any remainder.
pub(crate) fn mosaic(
    workspace: &Workspace,
    icon_size: f32,
    mut tile: impl FnMut(&Window, String, f32) -> El,
) -> El {
    let mut seen = HashSet::new();
    let mut windows = workspace
        .windows
        .iter()
        .filter(|window| seen.insert(window.process_name.as_str()));
    let tiles: Vec<_> = windows
        .by_ref()
        .take(MAX_ICONS)
        .map(|window| {
            let key = format!("icon:{}:{}", workspace.name, window.process_name);
            tile(window, key, icon_size)
        })
        .collect();
    let remaining = windows.count();
    let mut grid = col().gap(TILE_GAP).items_center();
    let mut tiles = tiles.into_iter();
    while let Some(first) = tiles.next() {
        let mut line = row().gap(TILE_GAP).child(first);
        if let Some(second) = tiles.next() {
            line = line.child(second);
        }
        grid = grid.child(line);
    }
    let mut mosaic = row()
        .key(format!("mosaic:{}", workspace.name))
        .gap(4.0)
        .items_center()
        .child(grid);
    if remaining > 0 {
        mosaic = mosaic.child(
            text(format!("+{remaining}"))
                .key(format!("more:{}", workspace.name))
                .font(TextStyle::new(10.0, 600.0).family(UI_FONT))
                .color(rgb([0xc3, 0xcd, 0xdc])),
        );
    }
    mosaic
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marker keeps a reported accent and uses blue when the system provides none.
    #[test]
    fn system_accent_rgb_or_blue_fallback() {
        assert_eq!(accent(Some([0x16, 0x93, 0xa6])).hex(), "#1693a6ff");
        assert_eq!(accent(None).hex(), "#60aaffff");
    }
}
