#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod platform;
mod state;
mod ui;

use std::sync::{Arc, Mutex};

use crate::state::AppState;
use crate::ui::DimmerApp;

fn main() -> eframe::Result<()> {
    let _instance_guard = match platform::SingleInstanceGuard::acquire() {
        Some(g) => g,
        None => return Ok(()),
    };

    let saved = config::load_config();
    let start_with_windows = platform::is_startup_enabled();
    let system_dark_mode = platform::is_system_dark_mode();
    let initial_theme = saved.theme;
    let shared_state = Arc::new(Mutex::new(AppState::new(
        saved.dimness,
        saved.link_monitors,
        saved.paused,
        start_with_windows,
        system_dark_mode,
        initial_theme,
    )));
    let egui_ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));

    let _backend_handle =
        platform::spawn_backend_thread(shared_state.clone(), egui_ctx_slot.clone());

    let (init_w, init_h) = initial_theme.flyout_size(1, 0);

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(platform::FLYOUT_WINDOW_TITLE)
            .with_inner_size([init_w, init_h])
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false),
        ..Default::default()
    };

    let start_minimized = std::env::args().any(|a| a == "--minimized");
    let state_for_ui = shared_state.clone();
    let ctx_for_ui = egui_ctx_slot.clone();

    eframe::run_native(
        platform::FLYOUT_WINDOW_TITLE,
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(DimmerApp::new(
                cc,
                state_for_ui,
                ctx_for_ui,
                start_minimized,
            )))
        }),
    )
}
