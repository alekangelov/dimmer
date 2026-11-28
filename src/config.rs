use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::state::{AppState, Theme, MAX_DIMNESS};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SavedConfig {
    #[serde(default)]
    pub dimness: HashMap<String, f32>,
    #[serde(default)]
    pub link_monitors: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub theme: Theme,
}

pub fn config_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var_os("APPDATA")?;
        Some(PathBuf::from(appdata).join("Dimmer").join("config.json"))
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Dimmer")
                .join("config.json"),
        )
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return Some(PathBuf::from(xdg).join("dimmer").join("config.json"));
        }
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join(".config")
                .join("dimmer")
                .join("config.json"),
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

pub fn load_config() -> SavedConfig {
    let Some(path) = config_path() else {
        return SavedConfig::default();
    };
    let Ok(text) = fs::read_to_string(&path) else {
        return SavedConfig::default();
    };
    let mut cfg: SavedConfig = serde_json::from_str(&text).unwrap_or_default();
    for val in cfg.dimness.values_mut() {
        *val = val.clamp(0.0, MAX_DIMNESS);
    }
    cfg
}

pub fn save_config(state: &AppState) {
    let Some(path) = config_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let cfg = SavedConfig {
        dimness: state.dimness.clone(),
        link_monitors: state.link_monitors,
        paused: state.paused,
        theme: state.theme,
    };
    if let Ok(json) = serde_json::to_string_pretty(&cfg) {
        let _ = fs::write(&path, json);
    }
}
