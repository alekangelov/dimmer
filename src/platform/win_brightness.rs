//! Hardware (backlight) brightness control for Windows.
//!
//! * External monitors: DDC/CI VCP code 0x10 (Luminance) via `dxva2.dll`.
//! * Internal laptop panels: WMI `WmiMonitorBrightness(Methods)` via a hidden PowerShell
//!   process (only spawned when an internal panel is actually present).
//!
//! DDC/CI is slow (tens of milliseconds per command, sometimes more), so all I/O happens on a
//! dedicated worker thread. The UI writes the requested value straight into `AppState` for a
//! responsive slider and queues the request here; the worker coalesces bursts of slider drags so
//! only the newest value per monitor is ever sent to the hardware.

use std::collections::{HashMap, HashSet};
use std::mem::{size_of, zeroed};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Devices::Display::{
    DestroyPhysicalMonitors, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
    GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR,
    GetVCPFeatureAndVCPFeatureReply, QueryDisplayConfig, SetVCPFeature,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, PHYSICAL_MONITOR, QDC_ONLY_ACTIVE_PATHS,
};
use windows_sys::Win32::Foundation::{GetLastError, BOOL, ERROR_SUCCESS, LPARAM, RECT, TRUE};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};

use crate::state::SharedState;

/// MCCS VCP code for luminance / backlight.
const VCP_LUMINANCE: u8 = 0x10;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DDC_RETRIES: usize = 3;
const DDC_RETRY_DELAY: Duration = Duration::from_millis(50);
/// Reads are far flakier than writes on many monitors (some Samsungs answer ~1 read in 10),
/// so retry them more patiently. This only ever runs on the worker thread.
const DDC_READ_RETRIES: usize = 10;
const DDC_READ_RETRY_DELAY: Duration = Duration::from_millis(100);
/// MCCS asks hosts to wait >= 50 ms between commands; slow firmware drops commands sent faster.
const DDC_WRITE_GAP: Duration = Duration::from_millis(60);
/// `ERROR_GRAPHICS_I2C_ERROR_TRANSMITTING_DATA`: nothing on the DDC bus acknowledged us, i.e. DDC/CI
/// is disabled in the monitor's menu or unsupported. Any other failure means the monitor is there
/// but replied badly (flaky firmware), which is worth keeping as write-only.
const ERR_I2C_TRANSMIT: u32 = 0xC026_2582;
/// Assumed VCP maximum (and starting value) for monitors that accept writes but never answer reads.
const DDC_ASSUMED_MAX: u32 = 100;

#[derive(Default)]
struct Queue {
    /// Newest requested brightness (0..=100) per monitor id, not yet sent to hardware.
    pending: HashMap<String, u8>,
    /// Full re-detection: drop all handles and re-enumerate monitors (startup, display change).
    refresh: bool,
    /// Cheap re-read of current values from already-known devices (flyout opened).
    reread: bool,
    quit: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    cv: Condvar,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Start the worker thread (idempotent) and schedule an initial read of all monitors.
pub fn start(state: SharedState, egui_ctx: Arc<Mutex<Option<egui::Context>>>) {
    let mut created = false;
    let shared = SHARED.get_or_init(|| {
        created = true;
        Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            cv: Condvar::new(),
        })
    });
    if created {
        let shared = shared.clone();
        let _ = thread::Builder::new()
            .name("dimmer-brightness".into())
            .spawn(move || worker(shared, state, egui_ctx));
    }
    request_refresh();
}

/// Re-detect DDC/CI / internal-panel support and re-read current hardware values.
pub fn request_refresh() {
    with_queue(|q| q.refresh = true);
}

/// Re-read current values from known devices only (keeps handles, tolerates a flaky read).
pub fn request_reread() {
    with_queue(|q| q.reread = true);
}

/// Queue a hardware brightness change (percent, 0..=100).
pub fn queue_set(monitor_id: &str, percent: u8) {
    with_queue(|q| {
        q.pending.insert(monitor_id.to_string(), percent.min(100));
    });
}

pub fn shutdown() {
    with_queue(|q| q.quit = true);
}

fn with_queue(f: impl FnOnce(&mut Queue)) {
    if let Some(shared) = SHARED.get() {
        if let Ok(mut q) = shared.queue.lock() {
            f(&mut q);
        }
        shared.cv.notify_one();
    }
}

// ----------------------------------------------------------------------------
// Worker
// ----------------------------------------------------------------------------

enum Backend {
    /// DDC/CI physical monitor handles (several when a GDI display is cloned).
    Ddc {
        handles: Vec<PHYSICAL_MONITOR>,
        max: u32,
    },
    /// Internal laptop panel driven through WMI.
    Wmi,
}

struct Device {
    backend: Backend,
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Backend::Ddc { handles, .. } = &self.backend {
            if !handles.is_empty() {
                unsafe {
                    DestroyPhysicalMonitors(handles.len() as u32, handles.as_ptr());
                }
            }
        }
    }
}

fn worker(shared: Arc<Shared>, state: SharedState, egui_ctx: Arc<Mutex<Option<egui::Context>>>) {
    let mut devices: HashMap<String, Device> = HashMap::new();

    loop {
        let (sets, refresh, reread) = {
            let Ok(mut q) = shared.queue.lock() else {
                return;
            };
            while !q.quit && q.pending.is_empty() && !q.refresh && !q.reread {
                q = match shared.cv.wait(q) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if q.quit {
                return;
            }
            (
                std::mem::take(&mut q.pending),
                std::mem::take(&mut q.refresh),
                std::mem::take(&mut q.reread),
            )
        };

        for (id, percent) in &sets {
            if let Some(dev) = devices.get(id) {
                write_brightness(dev, *percent);
            }
        }

        if refresh {
            // Drop old handles before re-acquiring fresh ones.
            devices.clear();
            let mut readings: HashMap<String, u8> = HashMap::new();
            let previous = state
                .lock()
                .map(|st| st.hw_brightness.clone())
                .unwrap_or_default();
            for (id, (dev, value)) in detect_devices(&previous) {
                readings.insert(id.clone(), value);
                devices.insert(id, dev);
            }
            publish(&shared, &state, &egui_ctx, readings, true);
        } else if reread {
            let mut readings: HashMap<String, u8> = HashMap::new();
            for (id, dev) in &devices {
                // A failed read keeps the last known value instead of hiding the slider.
                if let Some(v) = read_brightness(dev) {
                    readings.insert(id.clone(), v);
                }
            }
            publish(&shared, &state, &egui_ctx, readings, false);
        }
    }
}

/// Store hardware readouts in `AppState`. With `replace`, monitors missing from `readings` lose
/// their slider; otherwise only the given values are updated. Values the user changed while we
/// were reading take precedence over the readout.
fn publish(
    shared: &Shared,
    state: &SharedState,
    egui_ctx: &Arc<Mutex<Option<egui::Context>>>,
    readings: HashMap<String, u8>,
    replace: bool,
) {
    let still_pending: HashSet<String> = shared
        .queue
        .lock()
        .map(|q| q.pending.keys().cloned().collect())
        .unwrap_or_default();

    let mut changed = false;
    if let Ok(mut st) = state.lock() {
        let mut next = if replace {
            HashMap::new()
        } else {
            st.hw_brightness.clone()
        };
        for (id, value) in readings {
            let v = if still_pending.contains(&id) {
                st.hw_brightness.get(&id).copied().unwrap_or(value)
            } else {
                value
            };
            next.insert(id, v);
        }
        if next != st.hw_brightness {
            st.hw_brightness = next;
            changed = true;
        }
    }
    if changed {
        if let Ok(guard) = egui_ctx.lock() {
            if let Some(ctx) = guard.as_ref() {
                ctx.request_repaint();
            }
        }
    }
}

fn read_brightness(dev: &Device) -> Option<u8> {
    match &dev.backend {
        Backend::Ddc { handles, .. } => {
            let (cur, max) = ddc_read(handles.first()?.hPhysicalMonitor).ok()?;
            Some(((cur.min(max) as f32 / max as f32) * 100.0).round() as u8)
        }
        Backend::Wmi => wmi_read(),
    }
}

fn write_brightness(dev: &Device, percent: u8) {
    match &dev.backend {
        Backend::Ddc { handles, max } => {
            let raw = ((percent.min(100) as f32 / 100.0) * *max as f32).round() as u32;
            for pm in handles {
                for attempt in 0..DDC_RETRIES {
                    let ok = unsafe { SetVCPFeature(pm.hPhysicalMonitor, VCP_LUMINANCE, raw) } != 0;
                    thread::sleep(DDC_WRITE_GAP);
                    if ok {
                        break;
                    }
                    if attempt + 1 < DDC_RETRIES {
                        thread::sleep(DDC_RETRY_DELAY);
                    }
                }
            }
        }
        Backend::Wmi => wmi_write(percent),
    }
}

/// Reads `(current, maximum)` for VCP 0x10, retrying because DDC/CI is flaky on many monitors.
/// On failure, returns whether the monitor ever responded on the bus at all.
fn ddc_read(h: windows_sys::Win32::Foundation::HANDLE) -> Result<(u32, u32), bool> {
    let mut responded = false;
    for attempt in 0..DDC_READ_RETRIES {
        let mut cur = 0u32;
        let mut max = 0u32;
        let ok = unsafe {
            GetVCPFeatureAndVCPFeatureReply(h, VCP_LUMINANCE, null_mut(), &mut cur, &mut max)
        };
        if ok != 0 && max > 0 {
            return Ok((cur, max));
        }
        if ok != 0 || unsafe { GetLastError() } != ERR_I2C_TRANSMIT {
            responded = true;
        }
        if attempt + 1 < DDC_READ_RETRIES {
            thread::sleep(DDC_READ_RETRY_DELAY);
        }
    }
    Err(responded)
}

// ----------------------------------------------------------------------------
// Detection
// ----------------------------------------------------------------------------

fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Map of GDI device name (`\\.\DISPLAYn`, same id as `MonitorInfo::id`) → HMONITOR.
fn gdi_monitors() -> Vec<(String, HMONITOR)> {
    unsafe extern "system" fn enum_proc(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = &mut *(lparam as *mut Vec<(String, HMONITOR)>);
        let mut info: MONITORINFOEXW = zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, &mut info.monitorInfo) != 0 {
            list.push((wide_to_string(&info.szDevice), hmonitor));
        }
        TRUE
    }

    let mut list: Vec<(String, HMONITOR)> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(enum_proc),
            &mut list as *mut Vec<(String, HMONITOR)> as LPARAM,
        );
    }
    list
}

/// GDI device names of displays that are built-in panels (laptop screens).
fn internal_panel_ids() -> HashSet<String> {
    let mut out = HashSet::new();
    unsafe {
        let mut n_paths = 0u32;
        let mut n_modes = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n_paths, &mut n_modes)
            != ERROR_SUCCESS
        {
            return out;
        }
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![zeroed(); n_paths as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![zeroed(); n_modes as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut n_paths,
            paths.as_mut_ptr(),
            &mut n_modes,
            modes.as_mut_ptr(),
            null_mut(),
        ) != ERROR_SUCCESS
        {
            return out;
        }
        paths.truncate(n_paths as usize);

        for path in &paths {
            let tech = path.targetInfo.outputTechnology;
            let internal = tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED;
            if !internal {
                continue;
            }
            let mut name: DISPLAYCONFIG_SOURCE_DEVICE_NAME = zeroed();
            name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            name.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            name.header.adapterId = path.sourceInfo.adapterId;
            name.header.id = path.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut name.header) == 0 {
                out.insert(wide_to_string(&name.viewGdiDeviceName));
            }
        }
    }
    out
}

/// Every display whose brightness can be controlled, with its current value (0..=100).
///
/// A monitor that responds on the DDC bus but never gives a valid read is still kept as write-only
/// (writes often work when reads don't); its value comes from `previous` or defaults to 100.
/// A monitor with no DDC/CI responder at all is skipped.
fn detect_devices(previous: &HashMap<String, u8>) -> HashMap<String, (Device, u8)> {
    let internal = internal_panel_ids();
    let mut devices = HashMap::new();
    let mut wmi_value: Option<Option<u8>> = None;

    for (id, hmon) in gdi_monitors() {
        if internal.contains(&id) {
            if let Some(v) = *wmi_value.get_or_insert_with(wmi_read) {
                devices.insert(
                    id,
                    (
                        Device {
                            backend: Backend::Wmi,
                        },
                        v,
                    ),
                );
                continue;
            }
        }

        let handles = unsafe {
            let mut count = 0u32;
            if GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) == 0 || count == 0 {
                continue;
            }
            let mut arr: Vec<PHYSICAL_MONITOR> = vec![zeroed(); count as usize];
            if GetPhysicalMonitorsFromHMONITOR(hmon, count, arr.as_mut_ptr()) == 0 {
                continue;
            }
            arr
        };
        match ddc_read(handles[0].hPhysicalMonitor) {
            Ok((cur, max)) => {
                let percent = ((cur.min(max) as f32 / max as f32) * 100.0).round() as u8;
                devices.insert(
                    id,
                    (
                        Device {
                            backend: Backend::Ddc { handles, max },
                        },
                        percent,
                    ),
                );
            }
            // The monitor talks but its replies are garbled: writes usually still work.
            Err(true) => {
                let percent = previous.get(&id).copied().unwrap_or(100);
                devices.insert(
                    id,
                    (
                        Device {
                            backend: Backend::Ddc {
                                handles,
                                max: DDC_ASSUMED_MAX,
                            },
                        },
                        percent,
                    ),
                );
            }
            // Nothing on the DDC bus (DDC/CI off in the monitor menu, or unsupported): no slider.
            Err(false) => unsafe {
                DestroyPhysicalMonitors(handles.len() as u32, handles.as_ptr());
            },
        }
    }
    devices
}

// ----------------------------------------------------------------------------
// WMI (internal panels)
// ----------------------------------------------------------------------------

fn run_powershell(script: &str) -> Option<String> {
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NoLogo",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn wmi_read() -> Option<u8> {
    let s = run_powershell(
        "(Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightness -ErrorAction Stop \
         | Select-Object -First 1).CurrentBrightness",
    )?;
    s.lines()
        .next()?
        .trim()
        .parse::<u8>()
        .ok()
        .map(|v| v.min(100))
}

fn wmi_write(percent: u8) {
    let script = format!(
        "Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightnessMethods -ErrorAction Stop \
         | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=[uint32]1;Brightness=[byte]{}}} \
         | Out-Null",
        percent.min(100)
    );
    let _ = run_powershell(&script);
}
