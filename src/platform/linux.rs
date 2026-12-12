use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use crate::state::{MonitorInfo, SharedState};

enum BackendCmd {
    Sync,
    Quit,
}

static CMD_TX: OnceLock<Mutex<Option<Sender<BackendCmd>>>> = OnceLock::new();

pub fn startup_label() -> &'static str {
    "Start at Login"
}

pub fn is_system_dark_mode() -> bool {
    Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("prefer-dark"))
        .unwrap_or(true)
}

pub fn set_system_dark_mode(dark: bool) -> Result<(), String> {
    let scheme = if dark { "prefer-dark" } else { "default" };
    let status = Command::new("gsettings")
        .args(["set", "org.gnome.desktop.interface", "color-scheme", scheme])
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Failed to switch desktop color-scheme via gsettings".to_string())
    }
}

fn autostart_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("autostart")
            .join("dimmer.desktop"),
    )
}

pub fn is_startup_enabled() -> bool {
    autostart_path().map(|p| p.exists()).unwrap_or(false)
}

pub fn set_startup_enabled(enable: bool) -> Result<(), String> {
    let path = autostart_path().ok_or_else(|| "Could not resolve HOME directory".to_string())?;
    if enable {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let desktop = format!(
            "[Desktop Entry]\nType=Application\nName=Dimmer\nExec=\"{}\" --minimized\nX-GNOME-Autostart-enabled=true\n",
            exe.display()
        );
        fs::write(&path, desktop).map_err(|e| e.to_string())
    } else {
        if path.exists() {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

pub struct SingleInstanceGuard;

impl SingleInstanceGuard {
    pub fn acquire() -> Option<Self> {
        Some(Self)
    }
}

pub fn register_flyout_window() -> bool {
    true
}

pub fn hide_flyout() {}

pub fn is_flyout_recently_shown() -> bool {
    true
}

pub fn take_pending_show_flyout() -> bool {
    false
}

pub fn position_and_focus_flyout(_logical_width: f32, _logical_height: f32) {}

pub fn resize_flyout_in_place(_logical_width: f32, _logical_height: f32) {}

pub fn set_flyout_border_color(_r: u8, _g: u8, _b: u8) {}

/// Hardware brightness control is not implemented on this platform yet.
pub fn set_hw_brightness(_monitor_id: &str, _percent: u8) {}

pub fn refresh_hw_brightness() {}

pub fn notify_backend_sync() {
    if let Some(tx) = CMD_TX.get().and_then(|m| m.lock().ok()).and_then(|g| g.clone()) {
        let _ = tx.send(BackendCmd::Sync);
    }
}

pub fn notify_backend_quit() {
    if let Some(tx) = CMD_TX.get().and_then(|m| m.lock().ok()).and_then(|g| g.clone()) {
        let _ = tx.send(BackendCmd::Quit);
    }
}

/// Parses connected displays from `xrandr --query` (X11).
fn enumerate_monitors() -> Vec<MonitorInfo> {
    let Ok(out) = Command::new("xrandr").arg("--query").output() else {
        return Vec::new();
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut monitors = Vec::new();

    for line in stdout.lines() {
        if !line.contains(" connected") {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else { continue };
        let is_primary = line.contains(" primary ");

        // Find geometry token like 2560x1440+0+0
        let mut width = 1920;
        let mut height = 1080;
        let mut x = 0;
        let mut y = 0;
        for tok in parts {
            if tok.contains('x') && tok.contains('+') {
                let mut plus = tok.split('+');
                if let Some(wh) = plus.next() {
                    let mut wh_parts = wh.split('x');
                    if let (Some(w), Some(h)) = (wh_parts.next(), wh_parts.next()) {
                        if let (Ok(wi), Ok(hi)) = (w.parse::<i32>(), h.parse::<i32>()) {
                            width = wi;
                            height = hi;
                        }
                    }
                }
                if let Some(xs) = plus.next() {
                    x = xs.parse::<i32>().unwrap_or(0);
                }
                if let Some(ys) = plus.next() {
                    y = ys.parse::<i32>().unwrap_or(0);
                }
                break;
            }
        }

        monitors.push(MonitorInfo {
            id: name.to_string(),
            name: name.to_string(),
            is_primary,
            x,
            y,
            width,
            height,
        });
    }

    monitors.sort_by(|a, b| b.is_primary.cmp(&a.is_primary).then_with(|| a.x.cmp(&b.x)));
    monitors
}

fn apply_dimness(state: &SharedState, force_reset: bool) {
    let (monitors, paused, dimness) = {
        let Ok(st) = state.lock() else { return };
        (st.monitors.clone(), st.paused, st.dimness.clone())
    };

    for m in &monitors {
        let brightness = if force_reset || paused {
            1.0
        } else {
            let dim = dimness.get(&m.id).copied().unwrap_or(0.0).clamp(0.0, 0.90);
            (1.0 - dim).clamp(0.10, 1.0)
        };
        let _ = Command::new("xrandr")
            .args([
                "--output",
                &m.id,
                "--brightness",
                &format!("{brightness:.3}"),
            ])
            .status();
    }
}

pub fn spawn_backend_thread(
    state: SharedState,
    _egui_ctx: Arc<Mutex<Option<egui::Context>>>,
) -> thread::JoinHandle<()> {
    let (tx, rx) = mpsc::channel();
    let _ = CMD_TX.set(Mutex::new(Some(tx)));

    thread::spawn(move || {
        let monitors = enumerate_monitors();
        if let Ok(mut st) = state.lock() {
            st.monitors = monitors;
        }
        apply_dimness(&state, false);

        while let Ok(cmd) = rx.recv() {
            match cmd {
                BackendCmd::Sync => apply_dimness(&state, false),
                BackendCmd::Quit => {
                    apply_dimness(&state, true);
                    break;
                }
            }
        }
    })
}
