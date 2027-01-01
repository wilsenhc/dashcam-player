use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub hardware_hevc: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hardware_hevc: true,
        }
    }
}

static CURRENT: OnceLock<Settings> = OnceLock::new();

pub fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("dashcam-player").join("settings.json")
}

pub fn load() -> Settings {
    fs::read_to_string(path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Stores the startup settings so `State::default` and the UI see the same values.
pub fn install(settings: Settings) {
    let _ = CURRENT.set(settings);
}

pub fn current() -> Settings {
    CURRENT.get().cloned().unwrap_or_default()
}

pub fn save(settings: &Settings) -> std::io::Result<()> {
    let path = path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(settings)
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    fs::write(path, format!("{text}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_to_hardware_hevc_enabled() {
        assert!(Settings::default().hardware_hevc);
    }
}
