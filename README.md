# Dimmer

A lightweight cross-platform utility written in Rust (`egui` + native OS backends) that dims individual monitors beyond their minimum hardware brightness, featuring **5 switchable themes** (via right-click tray menu → **Theme ▸** or `Ctrl+T` when the flyout is open).

## Themes

1. **Control Center** *(default)* — Chunky 42px tactile drag pills with embedded moon icon & auto-inverting `%` readout.
2. **Win11 Fluent** — Native Windows 11 Quick Settings cards, circular halo slider, and quick-toggle tiles.
3. **GNOME Adwaita** — Adw-Dark boxed list, Adwaita blue accents, full-pill buttons, and flat thumb with focus halo.
4. **Hyprland Mocha** — Catppuccin Mocha palette, 2px Mauve border, monospace chips, and 18-block Sapphire→Mauve→Red bar.

## Platform Support

| OS | Dimming Engine | Startup Persistence |
| :--- | :--- | :--- |
| **Windows** | Click-through topmost layered overlays (`WS_EX_LAYERED \| WS_EX_TRANSPARENT`), native system tray icon, cursor-anchored flyout, global `Ctrl+Alt+D` hotkey, `WM_DISPLAYCHANGE` hot-plug support | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` |
| **macOS** | Per-display CoreGraphics gamma scaling (`CGSetDisplayTransferByTable`) with automatic restore on pause/quit | `~/Library/LaunchAgents/com.dimmer.app.plist` |
| **Linux (X11)** | Per-output `xrandr --output <name> --brightness <val>` scaling with automatic restore on pause/quit | `~/.config/autostart/dimmer.desktop` |

## Build & Run

```bash
cargo build --release
```

- **Windows:** `target\release\dimmer.exe` (no console window)
- **macOS / Linux:** `target/release/dimmer`
