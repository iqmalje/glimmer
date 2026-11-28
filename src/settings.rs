//! glaze-hud's own preferences, kept in `%USERPROFILE%\.glzr\glaze-hud\settings.toml`.

use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Where the HUD sits on its monitor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HudPosition {
    /// At the top of the work area.
    Top,
    /// At the bottom of the work area.
    #[default]
    Bottom,
}

/// The saved preferences. Missing keys take their defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Whether the HUD shows on workspace switches.
    pub hud_enabled: bool,
    /// Where the HUD sits.
    pub hud_position: HudPosition,
}

impl Default for Settings {
    /// HUD on, at the bottom.
    fn default() -> Self {
        Self { hud_enabled: true, hud_position: HudPosition::Bottom }
    }
}

impl Settings {
    /// The default settings path under `USERPROFILE`.
    pub fn default_path() -> Result<PathBuf> {
        let home = env::var_os("USERPROFILE").context("USERPROFILE is not set")?;
        Ok(PathBuf::from(home).join(".glzr").join("glaze-hud").join("settings.toml"))
    }

    /// Reads `path`; a missing or invalid file gives the defaults, with a warning.
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!("invalid settings file {}: {e}; using defaults", path.display());
                Self::default()
            }),
            Err(e) => {
                tracing::warn!("cannot read settings file {}: {e}; using defaults", path.display());
                Self::default()
            }
        }
    }

    /// Writes the settings to `path`, creating its directory.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
        fs::write(path, toml::to_string(self)?).with_context(|| format!("write {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_invalid_files_give_defaults_and_changes_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("settings.toml");
        assert_eq!(Settings::load(&path), Settings::default());
        assert!(Settings::default().hud_enabled);
        assert_eq!(Settings::default().hud_position, HudPosition::Bottom);

        let changed = Settings { hud_enabled: false, hud_position: HudPosition::Top };
        changed.save(&path).unwrap();
        assert_eq!(Settings::load(&path), changed);

        fs::write(&path, "hud_position = 5 [[").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        fs::write(&path, "hud_enabled = false").unwrap();
        assert_eq!(Settings::load(&path), Settings { hud_enabled: false, ..Settings::default() });
    }
}
