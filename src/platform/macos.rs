use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use crate::state::{MonitorInfo, SharedState};

type CGDirectDisplayID = u32;
type CGError = i32;

#[repr(C)]
#[derive(Copy, Clone)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> CGError;
    fn CGMainDisplayID() -> CGDirectDisplayID;
    fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
    fn CGSetDisplayTransferByTable(
        display: CGDirectDisplayID,
        table_size: u32,
        red_table: *const f32,
        green_table: *const f32,
        blue_table: *const f32,
    ) -> CGError;
    fn CGDisplayRestoreColorSyncSettings();
}

enum BackendCmd {
    Sync,
    Quit,
}

static CMD_TX: OnceLock<Mutex<Option<Sender<BackendCmd>>>> = OnceLock::new();

pub fn startup_label() -> &'static str {
    "Start at Login"
}

pub fn is_system_dark_mode() -> bool {
    std::process::Command::new("defaults")
        .args(["read", "-g", "AppleInterfaceStyle"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().eq_ignore_ascii_case("Dark"))
        .unwrap_or(false)
}

pub fn set_system_dark_mode(dark: bool) -> Result<(), String> {
    let script = format!(
        "tell application \"System Events\" to tell appearance preferences to set dark mode to {}",
        if dark { "true" } else { "false" }
    );
    let status = std::process::Command::new("osascript")
        .args(["-e", &script])
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Failed to switch macOS appearance".to_string())
    }
}

fn launch_agent_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents")
            .join("com.dimmer.app.plist"),
    )
}

pub fn is_startup_enabled() -> bool {
    launch_agent_path().map(|p| p.exists()).unwrap_or(false)
}

pub fn set_startup_enabled(enable: bool) -> Result<(), String> {
    let path = launch_agent_path().ok_or_else(|| "Could not resolve HOME directory".to_string())?;
    if enable {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.dimmer.app</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>--minimized</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#,
            exe.display()
        );
        fs::write(&path, plist).map_err(|e| e.to_string())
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

fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    let main_id = unsafe { CGMainDisplayID() };
    let err = unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) };
    if err != 0 || count == 0 {
        return Vec::new();
    }

    let mut monitors = Vec::new();
    for (idx, &id) in ids[..count as usize].iter().enumerate() {
        let b = unsafe { CGDisplayBounds(id) };
        monitors.push(MonitorInfo {
            id: id.to_string(),
            name: format!("Display {}", idx + 1),
            is_primary: id == main_id,
            x: b.origin.x as i32,
            y: b.origin.y as i32,
            width: b.size.width as i32,
            height: b.size.height as i32,
        });
    }
    monitors.sort_by(|a, b| b.is_primary.cmp(&a.is_primary).then_with(|| a.x.cmp(&b.x)));
    monitors
}

fn apply_dimness(state: &SharedState) {
    let (monitors, paused, dimness) = {
        let Ok(st) = state.lock() else { return };
        (st.monitors.clone(), st.paused, st.dimness.clone())
    };

    if paused {
        unsafe { CGDisplayRestoreColorSyncSettings() };
        return;
    }

    for m in &monitors {
        let Ok(display_id) = m.id.parse::<CGDirectDisplayID>() else {
            continue;
        };
        let dim = dimness.get(&m.id).copied().unwrap_or(0.0).clamp(0.0, 0.90);
        let scale = (1.0 - dim).clamp(0.10, 1.0);
        let mut table = [0.0f32; 256];
        for (i, slot) in table.iter_mut().enumerate() {
            *slot = (i as f32 / 255.0) * scale;
        }
        unsafe {
            CGSetDisplayTransferByTable(
                display_id,
                256,
                table.as_ptr(),
                table.as_ptr(),
                table.as_ptr(),
            );
        }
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
        apply_dimness(&state);

        while let Ok(cmd) = rx.recv() {
            match cmd {
                BackendCmd::Sync => apply_dimness(&state),
                BackendCmd::Quit => {
                    unsafe { CGDisplayRestoreColorSyncSettings() };
                    break;
                }
            }
        }
    })
}
