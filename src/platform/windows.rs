use std::collections::HashMap;
use std::ffi::OsStr;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use super::win_brightness;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, FALSE, HWND, LPARAM,
    LRESULT, POINT, RECT, TRUE, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, CreateSolidBrush, DeleteObject, EnumDisplayDevicesW,
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, DISPLAY_DEVICEW, HBRUSH, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
    MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos,
    GetMessageW, GetWindowRect, IsWindowVisible, PostMessageW, PostQuitMessage, RegisterClassExW,
    SendMessageTimeoutW, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowPos, ShowWindow,
    ShowWindowAsync, SystemParametersInfoW, TrackPopupMenu, TranslateMessage, HICON,
    HWND_BROADCAST, HWND_TOPMOST, ICONINFO, LWA_ALPHA, MF_CHECKED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, MSG, SMTO_ABORTIFHUNG, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN,
    TPM_RIGHTALIGN, TPM_RIGHTBUTTON, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_USER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::FLYOUT_WINDOW_TITLE;
use crate::config;
use crate::state::{MonitorInfo, SharedState, Theme};

const WM_TRAY_ICON: u32 = WM_USER + 1;
const WM_APP_SYNC: u32 = WM_APP + 1;
const WM_APP_QUIT: u32 = WM_APP + 2;
const WM_APP_SHOW_FLYOUT: u32 = WM_APP + 3;

const CONTROLLER_CLASS_NAME: &str = "DimmerControllerWindowClass";

const HOTKEY_TOGGLE_PAUSE_ID: i32 = 1;
const VK_D: u32 = 0x44;

const MENU_TOGGLE_FLYOUT: usize = 1001;
const MENU_TOGGLE_PAUSE: usize = 1002;
const MENU_RESET_ALL: usize = 1003;
const MENU_QUIT: usize = 1004;
const MENU_TOGGLE_DARK_MODE: usize = 1005;
const MENU_THEME_BASE: usize = 1100;

const TRAY_UID: u32 = 1;

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE_NAME: &str = "Dimmer";
const PERSONALIZE_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";

static BACKEND_HWND: AtomicUsize = AtomicUsize::new(0);
static FLYOUT_HWND: AtomicUsize = AtomicUsize::new(0);
/// Whether the user can see the flyout. `IsWindowVisible` can't tell: a dismissed flyout is only
/// cloaked (see `conceal_flyout`).
static FLYOUT_SHOWN: AtomicBool = AtomicBool::new(true);
static LAST_FLYOUT_SHOW_MS: AtomicU64 = AtomicU64::new(0);
static PENDING_SHOW_FLYOUT: AtomicBool = AtomicBool::new(false);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn startup_label() -> &'static str {
    "Start with Windows"
}

pub fn is_system_dark_mode() -> bool {
    unsafe {
        let subkey = to_wide(PERSONALIZE_SUBKEY);
        let value_name = to_wide("AppsUseLightTheme");
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return true;
        }
        let mut val: u32 = 0;
        let mut data_len: u32 = size_of::<u32>() as u32;
        let status = RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null_mut(),
            null_mut(),
            &mut val as *mut u32 as *mut u8,
            &mut data_len,
        );
        RegCloseKey(hkey);
        if status == ERROR_SUCCESS {
            val == 0
        } else {
            true
        }
    }
}

pub fn set_system_dark_mode(dark: bool) -> Result<(), String> {
    unsafe {
        let subkey = to_wide(PERSONALIZE_SUBKEY);
        let mut hkey: HKEY = null_mut();
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey);
        if status != ERROR_SUCCESS {
            return Err(format!("Failed to open Personalize key (code {status})"));
        }

        let light_val: u32 = if dark { 0 } else { 1 };
        let apps_name = to_wide("AppsUseLightTheme");
        let sys_name = to_wide("SystemUsesLightTheme");

        let s1 = RegSetValueExW(
            hkey,
            apps_name.as_ptr(),
            0,
            REG_DWORD,
            &light_val as *const u32 as *const u8,
            size_of::<u32>() as u32,
        );
        let s2 = RegSetValueExW(
            hkey,
            sys_name.as_ptr(),
            0,
            REG_DWORD,
            &light_val as *const u32 as *const u8,
            size_of::<u32>() as u32,
        );
        RegCloseKey(hkey);

        if s1 != ERROR_SUCCESS || s2 != ERROR_SUCCESS {
            return Err(format!("Failed to write theme values ({s1}, {s2})"));
        }

        // Notify Explorer, taskbar, and running apps immediately on a background thread
        // so the flyout UI never blocks waiting for slow top-level windows.
        thread::spawn(|| {
            let param = to_wide("ImmersiveColorSet");
            let mut _result: usize = 0;
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                param.as_ptr() as LPARAM,
                SMTO_ABORTIFHUNG,
                1000,
                &mut _result,
            );
        });

        Ok(())
    }
}

pub fn is_startup_enabled() -> bool {
    unsafe {
        let subkey = to_wide(RUN_SUBKEY);
        let value_name = to_wide(RUN_VALUE_NAME);
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let mut data_len: u32 = 0;
        let status = RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut data_len,
        );
        RegCloseKey(hkey);
        status == ERROR_SUCCESS && data_len > 0
    }
}

pub fn set_startup_enabled(enable: bool) -> Result<(), String> {
    unsafe {
        let subkey = to_wide(RUN_SUBKEY);
        let value_name = to_wide(RUN_VALUE_NAME);
        let mut hkey: HKEY = null_mut();
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey);
        if status != ERROR_SUCCESS {
            return Err(format!("RegOpenKeyExW failed with code {status}"));
        }

        let result = if enable {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Failed to resolve executable path: {e}"))?;
            let quoted = format!("\"{}\" --minimized", exe.display());
            let wide = to_wide(&quoted);
            let byte_len = (wide.len() * 2) as u32;
            let set_status = RegSetValueExW(
                hkey,
                value_name.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr() as *const u8,
                byte_len,
            );
            if set_status == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!("RegSetValueExW failed with code {set_status}"))
            }
        } else {
            let del_status = RegDeleteValueW(hkey, value_name.as_ptr());
            if del_status == ERROR_SUCCESS || del_status == 2 {
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed with code {del_status}"))
            }
        };

        RegCloseKey(hkey);
        result
    }
}

pub struct SingleInstanceGuard {
    handle: *mut core::ffi::c_void,
}

impl SingleInstanceGuard {
    pub fn acquire() -> Option<Self> {
        unsafe {
            let name = to_wide("Local\\DimmerTrayUtilitySingleInstance");
            let handle = CreateMutexW(null(), FALSE, name.as_ptr());
            if handle.is_null() {
                return None;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                let class_name = to_wide(CONTROLLER_CLASS_NAME);
                let existing = FindWindowW(class_name.as_ptr(), null());
                if !existing.is_null() {
                    PostMessageW(existing, WM_APP_SHOW_FLYOUT, 0, 0);
                }
                return None;
            }
            Some(Self { handle })
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_null() {
                CloseHandle(self.handle);
            }
        }
    }
}

pub fn register_flyout_window() -> bool {
    if FLYOUT_HWND.load(Ordering::Relaxed) != 0 {
        return true;
    }
    unsafe {
        let title = to_wide(FLYOUT_WINDOW_TITLE);
        let hwnd = FindWindowW(null(), title.as_ptr());
        if !hwnd.is_null() {
            FLYOUT_HWND.store(hwnd as usize, Ordering::SeqCst);
            // Apply native Windows 11 rounded corners + shadow to the frameless flyout
            let pref: u32 = DWMWCP_ROUND as u32;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &pref as *const u32 as *const core::ffi::c_void,
                size_of::<u32>() as u32,
            );
            true
        } else {
            false
        }
    }
}

/// Sets the native Windows 11 DWM rounded border color (RGB) to match the active theme.
pub fn set_flyout_border_color(r: u8, g: u8, b: u8) {
    let raw = FLYOUT_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    unsafe {
        let colorref: u32 = (r as u32) | ((g as u32) << 8) | ((b as u32) << 16);
        DwmSetWindowAttribute(
            raw as HWND,
            DWMWA_BORDER_COLOR as u32,
            &colorref as *const u32 as *const core::ffi::c_void,
            size_of::<u32>() as u32,
        );
    }
}

unsafe fn set_cloaked(hwnd: HWND, cloaked: bool) {
    let value: BOOL = if cloaked { TRUE } else { FALSE };
    DwmSetWindowAttribute(
        hwnd,
        DWMWA_CLOAK as u32,
        &value as *const BOOL as *const core::ffi::c_void,
        size_of::<BOOL>() as u32,
    );
}

/// Dismisses the flyout by cloaking it rather than leaving it hidden.
///
/// Windows never sends `WM_PAINT` to a hidden window, but eframe switches its event loop to
/// `ControlFlow::Poll` for every repaint request and only leaves that mode once an event such as
/// the paint arrives. A repaint requested while hidden would therefore spin a full CPU core.
unsafe fn conceal_flyout(show_window: unsafe extern "system" fn(HWND, i32) -> BOOL) {
    let raw = FLYOUT_HWND.load(Ordering::SeqCst);
    // Only act on a real transition: this is called on every frame while unfocused.
    if raw == 0 || !FLYOUT_SHOWN.swap(false, Ordering::SeqCst) {
        return;
    }
    let hwnd = raw as HWND;
    set_cloaked(hwnd, true);
    // Hiding hands focus to the next window; then make it paintable again, still cloaked.
    show_window(hwnd, SW_HIDE);
    show_window(hwnd, SW_SHOWNOACTIVATE);
}

pub fn hide_flyout() {
    unsafe { conceal_flyout(ShowWindow) }
}

pub fn is_flyout_recently_shown() -> bool {
    let last = LAST_FLYOUT_SHOW_MS.load(Ordering::SeqCst);
    now_ms().saturating_sub(last) < 300
}

pub fn take_pending_show_flyout() -> bool {
    PENDING_SHOW_FLYOUT.swap(false, Ordering::SeqCst)
}

/// Anchors the flyout near the current mouse cursor, clamped inside that monitor's work area.
pub fn position_and_focus_flyout(logical_width: f32, logical_height: f32) {
    let raw = FLYOUT_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let hwnd = raw as HWND;
    unsafe {
        let mut cursor: POINT = zeroed();
        GetCursorPos(&mut cursor);

        let hmon = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut work_area: RECT = zeroed();
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
            work_area = mi.rcWork;
        } else {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                &mut work_area as *mut RECT as *mut core::ffi::c_void,
                0,
            );
        }

        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
        let width_px = (logical_width * scale).round() as i32;
        let height_px = (logical_height * scale).round() as i32;
        let margin = (12.0 * scale).round() as i32;

        let mid_y = (work_area.top + work_area.bottom) / 2;
        let desired_x = cursor.x - width_px / 2;
        let desired_y = if cursor.y >= mid_y {
            cursor.y - height_px - margin
        } else {
            cursor.y + margin
        };

        let min_x = work_area.left + margin;
        let max_x = (work_area.right - width_px - margin).max(min_x);
        let min_y = work_area.top + margin;
        let max_y = (work_area.bottom - height_px - margin).max(min_y);

        let x = desired_x.clamp(min_x, max_x);
        let y = desired_y.clamp(min_y, max_y);

        LAST_FLYOUT_SHOW_MS.store(now_ms(), Ordering::SeqCst);

        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width_px,
            height_px,
            SWP_SHOWWINDOW,
        );
        FLYOUT_SHOWN.store(true, Ordering::SeqCst);
        set_cloaked(hwnd, false);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}

/// Resizes the currently visible flyout cleanly (e.g. when switching themes) while keeping it on-screen.
pub fn resize_flyout_in_place(logical_width: f32, logical_height: f32) {
    let raw = FLYOUT_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let hwnd = raw as HWND;
    unsafe {
        if !FLYOUT_SHOWN.load(Ordering::SeqCst) {
            return;
        }
        let mut rect: RECT = zeroed();
        GetWindowRect(hwnd, &mut rect);
        let center = POINT {
            x: (rect.left + rect.right) / 2,
            y: (rect.top + rect.bottom) / 2,
        };
        let hmon = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
        let mut work_area: RECT = zeroed();
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
            work_area = mi.rcWork;
        } else {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                &mut work_area as *mut RECT as *mut core::ffi::c_void,
                0,
            );
        }

        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
        let width_px = (logical_width * scale).round() as i32;
        let height_px = (logical_height * scale).round() as i32;
        let margin = (12.0 * scale).round() as i32;

        // Keep bottom-center anchored when near bottom of screen
        let desired_x = center.x - width_px / 2;
        let desired_y = rect.bottom - height_px;
        let min_x = work_area.left + margin;
        let max_x = (work_area.right - width_px - margin).max(min_x);
        let min_y = work_area.top + margin;
        let max_y = (work_area.bottom - height_px - margin).max(min_y);

        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            desired_x.clamp(min_x, max_x),
            desired_y.clamp(min_y, max_y),
            width_px,
            height_px,
            SWP_NOACTIVATE,
        );
    }
}

pub fn request_show_flyout(egui_ctx: &Arc<Mutex<Option<egui::Context>>>) {
    let raw = FLYOUT_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    PENDING_SHOW_FLYOUT.store(true, Ordering::SeqCst);
    LAST_FLYOUT_SHOW_MS.store(now_ms(), Ordering::SeqCst);
    unsafe {
        // Still cloaked here; `position_and_focus_flyout` reveals it on the next frame.
        ShowWindowAsync(raw as HWND, SW_SHOWNOACTIVATE);
    }
    if let Ok(guard) = egui_ctx.lock() {
        if let Some(ctx) = guard.as_ref() {
            ctx.request_repaint();
        }
    }
}

pub fn toggle_flyout(egui_ctx: &Arc<Mutex<Option<egui::Context>>>) {
    let raw = FLYOUT_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    if FLYOUT_SHOWN.load(Ordering::SeqCst) {
        unsafe { conceal_flyout(ShowWindowAsync) }
    } else {
        request_show_flyout(egui_ctx);
    }
}

/// Queue a hardware (DDC/CI or laptop backlight) brightness change, in percent.
pub fn set_hw_brightness(monitor_id: &str, percent: u8) {
    win_brightness::queue_set(monitor_id, percent);
}

/// Re-read hardware brightness from all monitors (e.g. after the user used the monitor's OSD).
pub fn refresh_hw_brightness() {
    win_brightness::request_reread();
}

pub fn notify_backend_sync() {
    let hwnd = BACKEND_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_APP_SYNC, 0, 0);
        }
    }
}

pub fn notify_backend_quit() {
    let hwnd = BACKEND_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as HWND, WM_APP_QUIT, 0, 0);
        }
    }
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn enum_proc(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = &mut *(lparam as *mut Vec<MonitorInfo>);
        let mut info: MONITORINFOEXW = zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, &mut info.monitorInfo) != 0 {
            let id = from_wide(&info.szDevice);
            let is_primary = (info.monitorInfo.dwFlags & 1) != 0;
            let r = info.monitorInfo.rcMonitor;

            let mut friendly = String::new();
            let mut dd: DISPLAY_DEVICEW = zeroed();
            dd.cb = size_of::<DISPLAY_DEVICEW>() as u32;
            if EnumDisplayDevicesW(info.szDevice.as_ptr(), 0, &mut dd, 0) != 0 {
                let raw_name = from_wide(&dd.DeviceString);
                if !raw_name.is_empty() && !raw_name.eq_ignore_ascii_case("Generic PnP Monitor") {
                    friendly = raw_name;
                }
            }

            let index = list.len() + 1;
            let name = if friendly.is_empty() {
                format!("Display {index}")
            } else {
                friendly
            };

            list.push(MonitorInfo {
                id,
                name,
                is_primary,
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
            });
        }
        TRUE
    }

    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(enum_proc),
            &mut monitors as *mut Vec<MonitorInfo> as LPARAM,
        );
    }
    monitors.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.x.cmp(&b.x))
            .then_with(|| a.y.cmp(&b.y))
    });
    monitors
}

unsafe fn create_tray_icon(active: bool) -> HICON {
    const SIZE: i32 = 32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [zeroed()],
    };

    let mut bits: *mut core::ffi::c_void = null_mut();
    let hbm_color = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if hbm_color.is_null() || bits.is_null() {
        return null_mut();
    }

    let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (SIZE * SIZE * 4) as usize);
    let (r_fg, g_fg, b_fg) = if active {
        (255u8, 200u8, 87u8)
    } else {
        (180u8, 195u8, 215u8)
    };

    let cx = 15.5f32;
    let cy = 16.0f32;
    let outer_r = 12.2f32;
    let cut_cx = 21.0f32;
    let cut_cy = 12.2f32;
    let cut_r = 9.8f32;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let d_outer = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let d_cut = ((fx - cut_cx).powi(2) + (fy - cut_cy).powi(2)).sqrt();
            let outer_cov = (outer_r + 0.7 - d_outer).clamp(0.0, 1.0);
            let cut_cov = (d_cut - (cut_r - 0.7)).clamp(0.0, 1.0);
            let alpha_f = (outer_cov * cut_cov).clamp(0.0, 1.0);
            let a = (alpha_f * 255.0).round() as u8;

            let idx = ((y * SIZE + x) * 4) as usize;
            pixels[idx] = ((b_fg as f32) * alpha_f).round() as u8;
            pixels[idx + 1] = ((g_fg as f32) * alpha_f).round() as u8;
            pixels[idx + 2] = ((r_fg as f32) * alpha_f).round() as u8;
            pixels[idx + 3] = a;
        }
    }

    let hbm_mask = CreateBitmap(SIZE, SIZE, 1, 1, null());
    let ii = ICONINFO {
        fIcon: TRUE,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: hbm_mask,
        hbmColor: hbm_color,
    };
    let hicon = CreateIconIndirect(&ii);
    DeleteObject(hbm_color as _);
    DeleteObject(hbm_mask as _);
    hicon
}

struct BackendContext {
    state: SharedState,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
    overlays: HashMap<String, HWND>,
    overlay_class_wide: Vec<u16>,
    black_brush: HBRUSH,
    icon_active: HICON,
    icon_idle: HICON,
    tray_added: bool,
    last_icon_active: bool,
}

impl BackendContext {
    unsafe fn ensure_overlays(&mut self, hinstance: *mut core::ffi::c_void) {
        let monitors = enumerate_monitors();
        let active_ids: std::collections::HashSet<String> =
            monitors.iter().map(|m| m.id.clone()).collect();

        let stale: Vec<String> = self
            .overlays
            .keys()
            .filter(|id| !active_ids.contains(*id))
            .cloned()
            .collect();
        for id in stale {
            if let Some(hwnd) = self.overlays.remove(&id) {
                DestroyWindow(hwnd);
            }
        }

        for m in &monitors {
            let hwnd = if let Some(&existing) = self.overlays.get(&m.id) {
                existing
            } else {
                let created = CreateWindowExW(
                    WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOPMOST
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE,
                    self.overlay_class_wide.as_ptr(),
                    null(),
                    WS_POPUP,
                    m.x,
                    m.y,
                    m.width,
                    m.height,
                    null_mut(),
                    null_mut(),
                    hinstance,
                    null(),
                );
                if !created.is_null() {
                    self.overlays.insert(m.id.clone(), created);
                }
                created
            };

            if !hwnd.is_null() {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    m.x,
                    m.y,
                    m.width,
                    m.height,
                    SWP_NOACTIVATE,
                );
            }
        }

        if let Ok(mut st) = self.state.lock() {
            st.monitors = monitors;
        }
    }

    unsafe fn apply_dimness(&mut self, controller_hwnd: HWND) {
        let (monitors, paused, dimness_map, any_active) = {
            let Ok(st) = self.state.lock() else {
                return;
            };
            (
                st.monitors.clone(),
                st.paused,
                st.dimness.clone(),
                st.any_active(),
            )
        };

        for m in &monitors {
            let Some(&hwnd) = self.overlays.get(&m.id) else {
                continue;
            };
            let dim = if paused {
                0.0
            } else {
                dimness_map.get(&m.id).copied().unwrap_or(0.0)
            };
            let alpha = (dim * 255.0).round().clamp(0.0, 230.0) as u8;

            if alpha == 0 {
                if IsWindowVisible(hwnd) != 0 {
                    ShowWindow(hwnd, SW_HIDE);
                }
            } else {
                SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
                if IsWindowVisible(hwnd) == 0 {
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        m.x,
                        m.y,
                        m.width,
                        m.height,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }

        let flyout_raw = FLYOUT_HWND.load(Ordering::SeqCst);
        if flyout_raw != 0 && FLYOUT_SHOWN.load(Ordering::SeqCst) {
            SetWindowPos(
                flyout_raw as HWND,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }

        if self.tray_added {
            let tip = if paused {
                "Dimmer — Paused (Ctrl+Alt+D)"
            } else if any_active {
                "Dimmer — Active (Ctrl+Alt+D)"
            } else {
                "Dimmer — 0% (Click to adjust)"
            };
            self.update_tray(controller_hwnd, any_active, tip);
        }
    }

    unsafe fn add_tray(&mut self, hwnd: HWND) {
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = self.icon_idle;
        set_tip(&mut nid.szTip, "Dimmer — Click to adjust");
        if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
            self.tray_added = true;
            self.last_icon_active = false;
        }
    }

    unsafe fn update_tray(&mut self, hwnd: HWND, active: bool, tip: &str) {
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_ICON | NIF_TIP;
        nid.hIcon = if active {
            self.icon_active
        } else {
            self.icon_idle
        };
        set_tip(&mut nid.szTip, tip);
        Shell_NotifyIconW(NIM_MODIFY, &nid);
        self.last_icon_active = active;
    }

    unsafe fn remove_tray(&mut self, hwnd: HWND) {
        if self.tray_added {
            let mut nid: NOTIFYICONDATAW = zeroed();
            nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_UID;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            self.tray_added = false;
        }
    }

    unsafe fn show_context_menu(&self, hwnd: HWND) {
        let (paused, active_theme) = self
            .state
            .lock()
            .map(|s| (s.paused, s.theme))
            .unwrap_or((false, Theme::default()));
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let open_label = to_wide("Show / Hide Sliders");
        let pause_label = to_wide("Pause Dimming (Ctrl+Alt+D)");
        let dark_label = to_wide("Windows Dark Mode");
        let reset_label = to_wide("Reset All to 0%");
        let theme_label = to_wide("Theme");
        let quit_label = to_wide("Quit Dimmer");
        let is_dark = is_system_dark_mode();

        AppendMenuW(menu, MF_STRING, MENU_TOGGLE_FLYOUT, open_label.as_ptr());
        AppendMenuW(
            menu,
            MF_STRING | if paused { MF_CHECKED } else { MF_UNCHECKED },
            MENU_TOGGLE_PAUSE,
            pause_label.as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING | if is_dark { MF_CHECKED } else { MF_UNCHECKED },
            MENU_TOGGLE_DARK_MODE,
            dark_label.as_ptr(),
        );
        AppendMenuW(menu, MF_STRING, MENU_RESET_ALL, reset_label.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());

        let theme_menu = CreatePopupMenu();
        if !theme_menu.is_null() {
            for (idx, &t) in Theme::ALL.iter().enumerate() {
                let lbl = to_wide(t.label());
                let flag = if t == active_theme {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING | MF_UNCHECKED
                };
                AppendMenuW(theme_menu, flag, MENU_THEME_BASE + idx, lbl.as_ptr());
            }
            AppendMenuW(menu, MF_POPUP, theme_menu as usize, theme_label.as_ptr());
        }

        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, MENU_QUIT, quit_label.as_ptr());

        let mut pt: POINT = zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RIGHTALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
    }

    fn request_ui_repaint(&self) {
        if let Ok(guard) = self.egui_ctx.lock() {
            if let Some(ctx) = guard.as_ref() {
                ctx.request_repaint();
            }
        }
    }

    fn request_app_exit(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.should_exit = true;
        }
        let flyout_raw = FLYOUT_HWND.load(Ordering::SeqCst);
        if flyout_raw != 0 {
            unsafe {
                PostMessageW(flyout_raw as HWND, WM_CLOSE, 0, 0);
            }
        }
        if let Ok(guard) = self.egui_ctx.lock() {
            if let Some(ctx) = guard.as_ref() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
            }
        }
    }

    unsafe fn cleanup(&mut self, hwnd: HWND) {
        UnregisterHotKey(hwnd, HOTKEY_TOGGLE_PAUSE_ID);
        self.remove_tray(hwnd);
        for (_, ov_hwnd) in self.overlays.drain() {
            DestroyWindow(ov_hwnd);
        }
        if !self.icon_active.is_null() {
            DestroyIcon(self.icon_active);
            self.icon_active = null_mut();
        }
        if !self.icon_idle.is_null() {
            DestroyIcon(self.icon_idle);
            self.icon_idle = null_mut();
        }
        if !self.black_brush.is_null() {
            DeleteObject(self.black_brush as _);
            self.black_brush = null_mut();
        }
    }
}

fn set_tip(dst: &mut [u16; 128], text: &str) {
    dst.fill(0);
    for (i, ch) in text.encode_utf16().take(127).enumerate() {
        dst[i] = ch;
    }
}

thread_local! {
    static CTX_PTR: std::cell::Cell<*mut BackendContext> = const { std::cell::Cell::new(null_mut()) };
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn controller_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = CTX_PTR.with(|c| c.get());
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ctx = &mut *ptr;

    match msg {
        WM_APP_SYNC => {
            ctx.apply_dimness(hwnd);
            0
        }
        WM_APP_SHOW_FLYOUT => {
            request_show_flyout(&ctx.egui_ctx);
            0
        }
        WM_DISPLAYCHANGE => {
            let hinst = GetModuleHandleW(null());
            ctx.ensure_overlays(hinst);
            win_brightness::request_refresh();
            ctx.apply_dimness(hwnd);
            ctx.request_ui_repaint();
            0
        }
        WM_HOTKEY => {
            if wparam as i32 == HOTKEY_TOGGLE_PAUSE_ID {
                if let Ok(mut st) = ctx.state.lock() {
                    st.paused = !st.paused;
                    config::save_config(&st);
                }
                ctx.apply_dimness(hwnd);
                ctx.request_ui_repaint();
            }
            0
        }
        WM_TRAY_ICON => {
            let event = (lparam & 0xFFFF) as u32;
            match event {
                WM_LBUTTONUP => {
                    toggle_flyout(&ctx.egui_ctx);
                }
                WM_RBUTTONUP => {
                    ctx.show_context_menu(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            let cmd = wparam & 0xFFFF;
            match cmd {
                MENU_TOGGLE_FLYOUT => {
                    toggle_flyout(&ctx.egui_ctx);
                }
                MENU_TOGGLE_PAUSE => {
                    if let Ok(mut st) = ctx.state.lock() {
                        st.paused = !st.paused;
                        config::save_config(&st);
                    }
                    ctx.apply_dimness(hwnd);
                    ctx.request_ui_repaint();
                }
                MENU_TOGGLE_DARK_MODE => {
                    let next_dark = !is_system_dark_mode();
                    if set_system_dark_mode(next_dark).is_ok() {
                        if let Ok(mut st) = ctx.state.lock() {
                            st.system_dark_mode = next_dark;
                        }
                        ctx.request_ui_repaint();
                    }
                }
                MENU_RESET_ALL => {
                    if let Ok(mut st) = ctx.state.lock() {
                        st.set_all_dimness(0.0);
                        st.paused = false;
                        config::save_config(&st);
                    }
                    ctx.apply_dimness(hwnd);
                    ctx.request_ui_repaint();
                }
                MENU_QUIT => {
                    ctx.cleanup(hwnd);
                    ctx.request_app_exit();
                    PostQuitMessage(0);
                }
                c if c >= MENU_THEME_BASE && c < MENU_THEME_BASE + Theme::ALL.len() => {
                    let new_theme = Theme::ALL[c - MENU_THEME_BASE];
                    if let Ok(mut st) = ctx.state.lock() {
                        st.theme = new_theme;
                        config::save_config(&st);
                    }
                    ctx.request_ui_repaint();
                }
                _ => {}
            }
            0
        }
        WM_APP_QUIT | WM_DESTROY => {
            ctx.cleanup(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn spawn_backend_thread(
    state: SharedState,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
) -> thread::JoinHandle<()> {
    win_brightness::start(state.clone(), egui_ctx.clone());
    thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(null());
        let black_brush = CreateSolidBrush(0x0000_0000);

        let overlay_class_wide = to_wide("DimmerOverlayWindowClass");
        let overlay_wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(overlay_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: black_brush,
            lpszMenuName: null(),
            lpszClassName: overlay_class_wide.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&overlay_wc);

        let ctrl_class_wide = to_wide(CONTROLLER_CLASS_NAME);
        let ctrl_wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(controller_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: ctrl_class_wide.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&ctrl_wc);

        let icon_active = create_tray_icon(true);
        let icon_idle = create_tray_icon(false);

        let mut backend = Box::new(BackendContext {
            state: state.clone(),
            egui_ctx,
            overlays: HashMap::new(),
            overlay_class_wide,
            black_brush,
            icon_active,
            icon_idle,
            tray_added: false,
            last_icon_active: false,
        });
        CTX_PTR.with(|c| c.set(&mut *backend as *mut BackendContext));

        let ctrl_hwnd = CreateWindowExW(
            0,
            ctrl_class_wide.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        BACKEND_HWND.store(ctrl_hwnd as usize, Ordering::SeqCst);

        let hotkey_ok = RegisterHotKey(
            ctrl_hwnd,
            HOTKEY_TOGGLE_PAUSE_ID,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            VK_D,
        ) != 0;
        if let Ok(mut st) = state.lock() {
            st.hotkey_registered = hotkey_ok;
        }

        backend.add_tray(ctrl_hwnd);
        backend.ensure_overlays(hinst);
        backend.apply_dimness(ctrl_hwnd);

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        BACKEND_HWND.store(0, Ordering::SeqCst);
        CTX_PTR.with(|c| c.set(null_mut()));
        win_brightness::shutdown();
    })
}
