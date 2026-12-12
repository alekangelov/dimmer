use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// Hard safety cap so the user can never accidentally black out their screens.
pub const MAX_DIMNESS: f32 = 0.90;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    ControlCenter,
    Win11Fluent,
    GnomeAdwaita,
    HyprlandMocha,
}

impl Default for Theme {
    fn default() -> Self {
        Self::ControlCenter
    }
}

impl Theme {
    pub const ALL: [Theme; 4] = [
        Theme::ControlCenter,
        Theme::Win11Fluent,
        Theme::GnomeAdwaita,
        Theme::HyprlandMocha,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Theme::ControlCenter => "Control Center",
            Theme::Win11Fluent => "Win11 Fluent",
            Theme::GnomeAdwaita => "GNOME Adwaita",
            Theme::HyprlandMocha => "Hyprland Mocha",
        }
    }

    /// Logical (width, height) for the flyout window, given the monitor count and how many of
    /// those monitors show an extra hardware-brightness slider.
    pub fn flyout_size(self, monitor_count: usize, brightness_rows: usize) -> (f32, f32) {
        let count = monitor_count.max(1) as f32;
        let bright = brightness_rows.min(monitor_count) as f32;
        match self {
            Theme::ControlCenter => (
                348.0,
                (216.0 + count * 74.0 + bright * 52.0).clamp(290.0, 640.0),
            ),
            Theme::Win11Fluent => (
                364.0,
                (224.0 + count * 76.0 + bright * 32.0).clamp(300.0, 640.0),
            ),
            Theme::GnomeAdwaita => (
                356.0,
                (222.0 + count * 72.0 + bright * 32.0).clamp(294.0, 640.0),
            ),
            Theme::HyprlandMocha => (
                372.0,
                (192.0 + count * 66.0 + bright * 30.0).clamp(258.0, 600.0),
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    /// Stable device name, e.g. `\\.\DISPLAY1`, `DP-1`, or `Display 1`
    pub id: String,
    /// Human-friendly label, e.g. `LG UltraGear` or `Display 1`
    pub name: String,
    pub is_primary: bool,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone)]
pub struct AppState {
    pub monitors: Vec<MonitorInfo>,
    /// Dimness per monitor id, in `0.0..=MAX_DIMNESS`
    pub dimness: HashMap<String, f32>,
    /// Hardware (backlight) brightness per monitor id, in percent `0..=100`.
    /// Only monitors whose brightness can be controlled (DDC/CI, laptop panel) have an entry.
    pub hw_brightness: HashMap<String, u8>,
    /// When true, dragging any slider moves all monitors together
    pub link_monitors: bool,
    /// When true, all overlays are temporarily hidden without losing slider values
    pub paused: bool,
    /// Launch automatically on OS sign-in
    pub start_with_windows: bool,
    /// Current OS system Dark Mode state
    pub system_dark_mode: bool,
    /// Active UI theme
    pub theme: Theme,
    /// Whether the global hotkey (Ctrl+Alt+D) was registered successfully
    pub hotkey_registered: bool,
    /// Request the eframe app to exit cleanly
    pub should_exit: bool,
}

impl AppState {
    pub fn new(
        dimness: HashMap<String, f32>,
        link_monitors: bool,
        paused: bool,
        start_with_windows: bool,
        system_dark_mode: bool,
        theme: Theme,
    ) -> Self {
        Self {
            monitors: Vec::new(),
            dimness,
            hw_brightness: HashMap::new(),
            link_monitors,
            paused,
            start_with_windows,
            system_dark_mode,
            theme,
            hotkey_registered: false,
            should_exit: false,
        }
    }

    pub fn get_dimness(&self, monitor_id: &str) -> f32 {
        self.dimness
            .get(monitor_id)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, MAX_DIMNESS)
    }

    pub fn set_dimness(&mut self, monitor_id: &str, value: f32) {
        let clamped = value.clamp(0.0, MAX_DIMNESS);
        if self.link_monitors {
            for m in &self.monitors {
                self.dimness.insert(m.id.clone(), clamped);
            }
        } else {
            self.dimness.insert(monitor_id.to_string(), clamped);
        }
    }

    /// Sets hardware brightness (honouring Link Monitors) and returns the ids whose value changed,
    /// so the caller only sends real changes to the (slow) hardware.
    pub fn set_hw_brightness(&mut self, monitor_id: &str, percent: u8) -> Vec<String> {
        let percent = percent.min(100);
        let targets: Vec<String> = if self.link_monitors {
            self.hw_brightness.keys().cloned().collect()
        } else {
            vec![monitor_id.to_string()]
        };
        let mut changed = Vec::new();
        for id in targets {
            if let Some(v) = self.hw_brightness.get_mut(&id) {
                if *v != percent {
                    *v = percent;
                    changed.push(id);
                }
            }
        }
        changed
    }

    pub fn set_all_dimness(&mut self, value: f32) {
        let clamped = value.clamp(0.0, MAX_DIMNESS);
        for m in &self.monitors {
            self.dimness.insert(m.id.clone(), clamped);
        }
    }

    pub fn any_active(&self) -> bool {
        if self.paused {
            return false;
        }
        self.monitors
            .iter()
            .any(|m| self.get_dimness(&m.id) > 0.004)
    }
}

pub type SharedState = Arc<Mutex<AppState>>;
