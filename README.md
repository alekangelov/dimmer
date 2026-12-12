<p align="center">
  <img src="assets/hero.png" alt="Dimmer — Per-monitor screen dimmer" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-2021-orange?style=flat-square&logo=rust" alt="Rust" />
  <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-blue?style=flat-square" alt="Platforms" />
  <img src="https://img.shields.io/badge/Binary-~3.7%20MB-brightgreen?style=flat-square" alt="Binary Size" />
  <img src="https://img.shields.io/badge/Safety%20Cap-90%25%20Max-lightgrey?style=flat-square" alt="Safety Cap" />
</p>

# Dimmer

A lightweight system-tray utility written in **Rust** (`egui` + native OS backends) that dims individual monitors **beyond their minimum hardware brightness** using zero-interference click-through overlays (Windows) or native per-display gamma scaling (macOS / Linux).

---

## Themes

Switch themes anytime via **right-click tray icon → `Theme ▸`** or press **`Ctrl+T`** while the flyout is open.

<p align="center">
  <img src="assets/themes.png" alt="Dimmer 4 Built-in Themes" width="100%" />
</p>

1. **Control Center** *(default)* — Chunky 42px tactile drag pills with embedded crescent moon & auto-inverting `%` readout.
2. **Win11 Fluent** — Native Windows 11 Quick Settings cards, circular halo slider, and quick-toggle tiles.
3. **GNOME Adwaita** — Adw-Dark boxed list, Adwaita blue accents, full-pill buttons, and flat thumb with focus halo.
4. **Hyprland Mocha** — Catppuccin Mocha palette, 2px Mauve border, monospace chips, and 18-block Sapphire→Mauve→Red bar.

---

## Features

- **Per-monitor dimness sliders** in a compact, cursor-anchored flyout with native Windows 11 rounded corners.
- **Real hardware brightness control** *(Windows)* — a ☀ brightness slider appears above the ☾ dim slider for every monitor that supports it: external displays via **DDC/CI** (VCP `0x10`), built-in laptop panels via **WMI**. Use it to turn the backlight down first, then add the overlay to go darker than the panel allows.
- **Click-through overlays** (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) — never steals focus or blocks clicks.
- **Hard 90% safety cap** so you can never accidentally black out your screens.
- **Instant Pause / Resume (`Ctrl+Alt+D`)** global hotkey without losing your per-monitor slider values.
- **OS Light / Dark Mode quick toggle** right inside the flyout and tray menu (instant Windows Registry + `WM_SETTINGCHANGE` broadcast, macOS AppleScript, Linux `gsettings`).
- **Link Monitors** toggle to move all displays together.
- **Persistent settings** saved automatically per OS (`%APPDATA%\Dimmer\config.json`, `~/Library/Application Support/Dimmer/config.json`, `~/.config/dimmer/config.json`).
- **Start with OS** toggle (Windows Registry `Run`, macOS `LaunchAgents`, Linux XDG `autostart`).
- **Monitor hot-plug aware** (`WM_DISPLAYCHANGE`) + single-instance guard.

---

## Controls & Shortcuts

| Action | Shortcut / Interaction |
| :--- | :--- |
| Open / hide flyout | **Left-click** tray moon icon (opens near mouse cursor) |
| Context menu & theme picker | **Right-click** tray moon icon → `Theme ▸` |
| Pause / resume dimming | **`Ctrl+Alt+D`** (global hotkey) |
| Cycle themes | **`Ctrl+T`** (while flyout is focused) |
| Dismiss flyout | **`Esc`** or click outside |

---

## Platform Support

| OS | Dimming Engine | Startup Persistence |
| :--- | :--- | :--- |
| **Windows** | Hardware brightness via DDC/CI (`dxva2`) / WMI for laptop panels, plus click-through topmost layered overlays (`WS_EX_LAYERED \| WS_EX_TRANSPARENT`), native system tray icon, DWM rounded corners, cursor-anchored flyout, global `Ctrl+Alt+D` hotkey, `WM_DISPLAYCHANGE` | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` |
| **macOS** | Per-display CoreGraphics gamma scaling (`CGSetDisplayTransferByTable`) with automatic restore on pause/quit | `~/Library/LaunchAgents/com.dimmer.app.plist` |
| **Linux (X11)** | Per-output `xrandr --output <name> --brightness <val>` scaling with automatic restore on pause/quit | `~/.config/autostart/dimmer.desktop` |

> **Brightness slider does nothing?** The monitor isn't accepting DDC/CI. Enable **DDC/CI** in the monitor's on-screen menu (on Samsungs, also turn off Eye Saver Mode / Dynamic Contrast and HDR picture modes, which lock brightness), and note that some docks, KVMs and USB-C hubs don't pass DDC through. Monitors that accept writes but rarely answer reads (common on Samsung) are still controlled; their slider starts at 100%. The dim overlay keeps working either way.

---

## Build from Source

```bash
git clone https://github.com/alekangelov/dimmer.git
cd dimmer
cargo build --release
```

- **Windows:** `target\release\dimmer.exe` (no console window)
- **macOS / Linux:** `target/release/dimmer`
