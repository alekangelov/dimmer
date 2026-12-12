use std::sync::{Arc, Mutex};

use egui::{
    Align, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Pos2, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::config;
use crate::platform;
use crate::state::{MonitorInfo, SharedState, Theme, MAX_DIMNESS};

pub struct DimmerApp {
    state: SharedState,
    egui_ctx_slot: Arc<Mutex<Option<egui::Context>>>,
    start_minimized: bool,
    hwnd_registered: bool,
    last_theme: Theme,
    /// (monitor count, brightness rows) the flyout was last sized for
    last_layout: (usize, usize),
    startup_error: Option<String>,
}

impl DimmerApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        state: SharedState,
        egui_ctx_slot: Arc<Mutex<Option<egui::Context>>>,
        start_minimized: bool,
    ) -> Self {
        let initial_theme = state.lock().map(|s| s.theme).unwrap_or_default();
        apply_theme_visuals(&cc.egui_ctx, initial_theme);
        if let Ok(mut slot) = egui_ctx_slot.lock() {
            *slot = Some(cc.egui_ctx.clone());
        }
        Self {
            state,
            egui_ctx_slot,
            start_minimized,
            hwnd_registered: false,
            last_theme: initial_theme,
            last_layout: (0, 0),
            startup_error: None,
        }
    }
}

fn theme_border_rgb(theme: Theme) -> (u8, u8, u8) {
    match theme {
        Theme::ControlCenter => (58, 58, 60),
        Theme::Win11Fluent => (58, 58, 58),
        Theme::GnomeAdwaita => (61, 61, 61),
        Theme::HyprlandMocha => (203, 166, 247),
    }
}

fn apply_theme_visuals(ctx: &egui::Context, theme: Theme) {
    let (r, g, b) = theme_border_rgb(theme);
    platform::set_flyout_border_color(r, g, b);
    let mut v = egui::Visuals::dark();
    match theme {
        Theme::ControlCenter => {
            v.panel_fill = Color32::from_rgb(28, 28, 30);
            v.window_fill = Color32::from_rgb(28, 28, 30);
            v.widgets.inactive.bg_fill = Color32::from_rgb(44, 44, 46);
            v.widgets.hovered.bg_fill = Color32::from_rgb(58, 58, 62);
            v.selection.bg_fill = Color32::from_rgb(10, 132, 255);
        }
        Theme::Win11Fluent => {
            v.panel_fill = Color32::from_rgb(32, 32, 32);
            v.window_fill = Color32::from_rgb(32, 32, 32);
            v.widgets.inactive.bg_fill = Color32::from_rgb(43, 43, 43);
            v.widgets.hovered.bg_fill = Color32::from_rgb(52, 52, 52);
            v.selection.bg_fill = Color32::from_rgb(96, 205, 255);
        }
        Theme::GnomeAdwaita => {
            v.panel_fill = Color32::from_rgb(36, 36, 36);
            v.window_fill = Color32::from_rgb(36, 36, 36);
            v.widgets.inactive.bg_fill = Color32::from_rgb(48, 48, 48);
            v.widgets.hovered.bg_fill = Color32::from_rgb(58, 58, 58);
            v.selection.bg_fill = Color32::from_rgb(53, 132, 228);
        }
        Theme::HyprlandMocha => {
            v.panel_fill = Color32::from_rgb(30, 30, 46);
            v.window_fill = Color32::from_rgb(30, 30, 46);
            v.widgets.inactive.bg_fill = Color32::from_rgb(49, 50, 68);
            v.widgets.hovered.bg_fill = Color32::from_rgb(69, 71, 90);
            v.selection.bg_fill = Color32::from_rgb(203, 166, 247);
        }
    }
    ctx.set_visuals(v);
}

#[derive(Default)]
struct UiActions {
    changed: bool,
    theme_changed: Option<Theme>,
    set_dim: Option<(String, f32)>,
    /// Hardware brightness request: (monitor id, percent 0..=100)
    set_brightness: Option<(String, u8)>,
    toggle_pause: bool,
    toggle_link: bool,
    toggle_system_dark: bool,
    reset_all: bool,
    toggle_startup: bool,
    hide_flyout: bool,
    quit: bool,
}

impl eframe::App for DimmerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let (
            monitors,
            paused,
            link_monitors,
            start_with_windows,
            system_dark_mode,
            theme,
            hotkey_ok,
            should_exit,
            bright_values,
        ) = {
            let st = self.state.lock().unwrap();
            let bright: Vec<Option<u8>> = st
                .monitors
                .iter()
                .map(|m| st.hw_brightness.get(&m.id).copied())
                .collect();
            (
                st.monitors.clone(),
                st.paused,
                st.link_monitors,
                st.start_with_windows,
                st.system_dark_mode,
                st.theme,
                st.hotkey_registered,
                st.should_exit,
                bright,
            )
        };

        let bright_rows = bright_values.iter().filter(|b| b.is_some()).count();
        let (target_w, target_h) = theme.flyout_size(monitors.len(), bright_rows);

        if !self.hwnd_registered {
            self.hwnd_registered = platform::register_flyout_window();
            if self.hwnd_registered {
                let (r, g, b) = theme_border_rgb(theme);
                platform::set_flyout_border_color(r, g, b);
                if self.start_minimized {
                    platform::hide_flyout();
                } else {
                    platform::position_and_focus_flyout(target_w, target_h);
                }
            }
        }

        if platform::take_pending_show_flyout() {
            if let Ok(mut st) = self.state.lock() {
                st.system_dark_mode = platform::is_system_dark_mode();
            }
            // Pick up changes made with the monitor's own OSD buttons.
            platform::refresh_hw_brightness();
            platform::position_and_focus_flyout(target_w, target_h);
        }

        let layout = (monitors.len(), bright_rows);
        if theme != self.last_theme || layout != self.last_layout {
            if theme != self.last_theme {
                self.last_theme = theme;
                apply_theme_visuals(ctx, theme);
            }
            self.last_layout = layout;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                target_w, target_h,
            )));
            platform::resize_flyout_in_place(target_w, target_h);
        }

        if should_exit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        let esc_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let cycle_theme = ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::T));
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if esc_pressed || (!focused && !platform::is_flyout_recently_shown()) {
            platform::hide_flyout();
        }

        let dim_values: Vec<f32> = {
            let st = self.state.lock().unwrap();
            monitors.iter().map(|m| st.get_dimness(&m.id)).collect()
        };

        let mut actions = UiActions::default();
        if cycle_theme {
            let idx = Theme::ALL.iter().position(|&t| t == theme).unwrap_or(0);
            actions.theme_changed = Some(Theme::ALL[(idx + 1) % Theme::ALL.len()]);
        }

        match theme {
            Theme::ControlCenter => render_control_center(
                ctx,
                &monitors,
                &dim_values,
                &bright_values,
                paused,
                link_monitors,
                start_with_windows,
                system_dark_mode,
                hotkey_ok,
                &self.startup_error,
                &mut actions,
            ),
            Theme::Win11Fluent => render_fluent(
                ctx,
                &monitors,
                &dim_values,
                &bright_values,
                paused,
                link_monitors,
                start_with_windows,
                system_dark_mode,
                hotkey_ok,
                &self.startup_error,
                &mut actions,
            ),
            Theme::GnomeAdwaita => render_gnome_adwaita(
                ctx,
                &monitors,
                &dim_values,
                &bright_values,
                paused,
                link_monitors,
                start_with_windows,
                system_dark_mode,
                hotkey_ok,
                &self.startup_error,
                &mut actions,
            ),
            Theme::HyprlandMocha => render_hyprland_mocha(
                ctx,
                &monitors,
                &dim_values,
                &bright_values,
                paused,
                link_monitors,
                start_with_windows,
                system_dark_mode,
                hotkey_ok,
                &self.startup_error,
                &mut actions,
            ),
        }

        if let Some(new_theme) = actions.theme_changed {
            if let Ok(mut st) = self.state.lock() {
                st.theme = new_theme;
                actions.changed = true;
            }
            self.last_theme = new_theme;
            apply_theme_visuals(ctx, new_theme);
            let (nw, nh) = new_theme.flyout_size(monitors.len(), bright_rows);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(nw, nh)));
            platform::resize_flyout_in_place(nw, nh);
        }

        if let Some((id, val)) = actions.set_dim {
            if let Ok(mut st) = self.state.lock() {
                st.set_dimness(&id, val);
                if st.paused && val > 0.0 {
                    st.paused = false;
                }
                actions.changed = true;
            }
        }

        if let Some((id, val)) = actions.set_brightness {
            let changed = self
                .state
                .lock()
                .map(|mut st| st.set_hw_brightness(&id, val))
                .unwrap_or_default();
            for id in changed {
                platform::set_hw_brightness(&id, val);
            }
        }

        if actions.toggle_pause {
            if let Ok(mut st) = self.state.lock() {
                st.paused = !st.paused;
                actions.changed = true;
            }
        }

        if actions.toggle_link {
            if let Ok(mut st) = self.state.lock() {
                st.link_monitors = !st.link_monitors;
                actions.changed = true;
            }
        }

        if actions.toggle_system_dark {
            let next_dark = !system_dark_mode;
            match platform::set_system_dark_mode(next_dark) {
                Ok(()) => {
                    self.startup_error = None;
                    if let Ok(mut st) = self.state.lock() {
                        st.system_dark_mode = next_dark;
                    }
                }
                Err(e) => self.startup_error = Some(e),
            }
        }

        if actions.reset_all {
            if let Ok(mut st) = self.state.lock() {
                st.set_all_dimness(0.0);
                st.paused = false;
                actions.changed = true;
            }
        }

        if actions.toggle_startup {
            let next = !start_with_windows;
            match platform::set_startup_enabled(next) {
                Ok(()) => {
                    self.startup_error = None;
                    if let Ok(mut st) = self.state.lock() {
                        st.start_with_windows = next;
                    }
                }
                Err(e) => self.startup_error = Some(e),
            }
        }

        if actions.changed {
            if let Ok(st) = self.state.lock() {
                config::save_config(&st);
            }
            platform::notify_backend_sync();
        }

        if actions.hide_flyout {
            platform::hide_flyout();
        }

        if actions.quit {
            platform::notify_backend_quit();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Ok(mut slot) = self.egui_ctx_slot.lock() {
            *slot = None;
        }
        platform::notify_backend_quit();
    }
}

// ============================================================================
// Shared custom widgets
// ============================================================================

fn paint_crescent(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    color: Color32,
    cutout: Color32,
) {
    painter.circle_filled(center, radius, color);
    painter.circle_filled(
        Pos2::new(center.x + radius * 0.42, center.y - radius * 0.28),
        radius * 0.82,
        cutout,
    );
}

fn paint_pill_switch(
    ui: &mut Ui,
    on: bool,
    on_bg: Color32,
    off_bg: Color32,
    knob_on: Color32,
    knob_off: Color32,
    size: Vec2,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let radius = rect.height() * 0.5;
    let bg = if on { on_bg } else { off_bg };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius as u8), bg);
    let knob_r = (rect.height() - 4.0) * 0.5;
    let knob_x = if on {
        rect.right() - 2.0 - knob_r
    } else {
        rect.left() + 2.0 + knob_r
    };
    ui.painter().circle_filled(
        Pos2::new(knob_x, rect.center().y),
        knob_r,
        if on { knob_on } else { knob_off },
    );
    resp
}

fn paint_sun(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    painter.circle_filled(center, radius * 0.48, color);
    let stroke = Stroke::new((radius * 0.2).max(1.2), color);
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let dir = Vec2::new(a.cos(), a.sin());
        painter.line_segment(
            [center + dir * (radius * 0.72), center + dir * radius],
            stroke,
        );
    }
}

/// Maps a pointer x position to `0..=1` inside `[left, right]` while clicked / dragged.
fn pointer_frac(resp: &Response, left: f32, right: f32) -> Option<f32> {
    if resp.clicked() || resp.dragged() {
        let pos = resp.interact_pointer_pos()?;
        Some(((pos.x - left) / (right - left).max(1.0)).clamp(0.0, 1.0))
    } else {
        None
    }
}

/// One labelled slider line: `[lead] [slider ...........] [value]`.
/// Returns the new slider fraction when the user clicked / dragged it.
fn slider_row(
    ui: &mut Ui,
    lead: impl FnOnce(&mut Ui),
    value: RichText,
    value_w: f32,
    slider: impl FnOnce(&mut Ui, f32) -> Option<f32>,
) -> Option<f32> {
    let mut out = None;
    ui.horizontal(|ui| {
        lead(ui);
        let w = (ui.available_width() - value_w - ui.spacing().item_spacing.x).max(40.0);
        out = slider(ui, w);
        ui.allocate_ui_with_layout(
            Vec2::new(value_w, 22.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.label(value);
            },
        );
    });
    out
}

/// Leading sun (brightness) or crescent (dim) icon for a `slider_row`.
fn icon_lead(sun: bool, color: Color32, cutout: Color32) -> impl FnOnce(&mut Ui) {
    move |ui: &mut Ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(16.0, 22.0), Sense::hover());
        if sun {
            paint_sun(ui.painter(), r.center(), 7.0, color);
        } else {
            paint_crescent(ui.painter(), r.center(), 6.0, color, cutout);
        }
    }
}

fn pct_text(percent: f32) -> String {
    format!("{:.0}%", percent.round())
}

// ============================================================================
// 1. Control Center (Default)
// ============================================================================

/// Chunky 42px Control Center drag pill with an embedded sun / crescent icon and `%` readout.
fn cc_pill(
    ui: &mut Ui,
    frac: f32,
    value: &str,
    inactive: bool,
    sun: bool,
    bg: Color32,
    hover: Option<&str>,
) -> Option<f32> {
    let desired = Vec2::new(ui.available_width(), 42.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click_and_drag());
    let resp = match hover {
        Some(h) => resp.on_hover_text(h),
        None => resp,
    };
    let frac = frac.clamp(0.0, 1.0);
    let picked = pointer_frac(&resp, rect.left(), rect.right());

    let track_bg = Color32::from_rgb(50, 50, 54);
    let fill_col = if inactive {
        Color32::from_rgb(86, 86, 94)
    } else {
        Color32::from_rgb(245, 245, 247)
    };
    let rounding = CornerRadius::same(13);

    let p = ui.painter();
    p.rect_filled(rect, rounding, track_bg);

    let fill_w = rect.width() * frac;
    if fill_w > 1.0 {
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        let clipped = p.with_clip_rect(fill_rect);
        clipped.rect_filled(rect, rounding, fill_col);
    }

    let outline = if resp.dragged() || resp.hovered() {
        Color32::from_rgba_unmultiplied(255, 255, 255, 70)
    } else {
        Color32::from_rgb(66, 66, 72)
    };
    p.rect_stroke(rect, rounding, Stroke::new(1.0_f32, outline), StrokeKind::Inside);

    let icon_dark = frac > 0.12 && !inactive;
    let icon_col = if icon_dark {
        bg
    } else {
        Color32::from_rgb(160, 160, 168)
    };
    let icon_center = Pos2::new(rect.left() + 20.0, rect.center().y);
    if sun {
        paint_sun(p, icon_center, 8.0, icon_col);
    } else {
        let icon_cut = if icon_dark { fill_col } else { track_bg };
        paint_crescent(p, icon_center, 6.5, icon_col, icon_cut);
    }

    let pct_dark = frac > 0.80 && !inactive;
    let pct_col = if pct_dark { bg } else { Color32::WHITE };
    p.text(
        Pos2::new(rect.right() - 14.0, rect.center().y),
        Align2::RIGHT_CENTER,
        value,
        FontId::new(14.0, FontFamily::Monospace),
        pct_col,
    );

    picked
}

#[allow(clippy::too_many_arguments)]
fn render_control_center(
    ctx: &egui::Context,
    monitors: &[MonitorInfo],
    dim_values: &[f32],
    bright_values: &[Option<u8>],
    paused: bool,
    linked: bool,
    startup: bool,
    system_dark: bool,
    hotkey_ok: bool,
    startup_error: &Option<String>,
    actions: &mut UiActions,
) {
    let bg = Color32::from_rgb(28, 28, 30);
    let card = Color32::from_rgb(44, 44, 46);
    let muted = Color32::from_rgb(142, 142, 147);
    let blue = Color32::from_rgb(10, 132, 255);
    let green = Color32::from_rgb(48, 209, 88);
    let danger = Color32::from_rgb(255, 69, 58);

    egui::CentralPanel::default()
        .frame(Frame::new().fill(bg).inner_margin(Margin::same(14)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Dimmer")
                        .size(15.5)
                        .strong()
                        .color(Color32::WHITE),
                );
                Frame::new()
                    .fill(card)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(7, 2))
                    .show(ui, |ui| {
                        ui.label(RichText::new("Max 90%").size(10.0).color(muted));
                    });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("×")
                                    .size(14.0)
                                    .color(Color32::from_rgb(215, 215, 222)),
                            )
                            .fill(card)
                            .corner_radius(CornerRadius::same(13))
                            .min_size(Vec2::splat(25.0)),
                        )
                        .on_hover_text("Close popup (stays in tray)")
                        .clicked()
                    {
                        actions.hide_flyout = true;
                    }
                });
            });

            ui.add_space(10.0);

            egui::ScrollArea::vertical()
                .max_height(380.0)
                .show(ui, |ui| {
                    for ((m, &dim), &bright) in
                        monitors.iter().zip(dim_values.iter()).zip(bright_values.iter())
                    {
                        ui.horizontal(|ui| {
                            let label = if m.is_primary {
                                format!("{} · Primary", m.name)
                            } else {
                                m.name.clone()
                            };
                            ui.label(RichText::new(label).size(12.0).strong().color(Color32::WHITE));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("{}×{}", m.width, m.height))
                                        .size(11.0)
                                        .color(muted),
                                );
                            });
                        });
                        ui.add_space(4.0);

                        if let Some(b) = bright {
                            let frac = b as f32 / 100.0;
                            let hover = Some("Monitor brightness (hardware)");
                            if let Some(f) =
                                cc_pill(ui, frac, &pct_text(b as f32), false, true, bg, hover)
                            {
                                actions.set_brightness =
                                    Some((m.id.clone(), (f * 100.0).round() as u8));
                            }
                            ui.add_space(6.0);
                        }

                        let frac = (dim / MAX_DIMNESS).clamp(0.0, 1.0);
                        let hover = bright.map(|_| "Extra dimming overlay");
                        if let Some(f) =
                            cc_pill(ui, frac, &pct_text(dim * 100.0), paused, false, bg, hover)
                        {
                            actions.set_dim = Some((m.id.clone(), f * MAX_DIMNESS));
                        }

                        ui.add_space(10.0);
                    }
                });

            let third_w = (ui.available_width() - 16.0) / 3.0;
            ui.horizontal(|ui| {
                let pause_lbl = if paused { "Resume" } else { "Pause" };
                let pause_tip = if hotkey_ok {
                    "Toggle dimming (Ctrl+Alt+D)"
                } else {
                    "Toggle dimming"
                };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(pause_lbl)
                                .size(11.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(if paused { blue } else { card })
                        .corner_radius(CornerRadius::same(11))
                        .min_size(Vec2::new(third_w, 38.0)),
                    )
                    .on_hover_text(pause_tip)
                    .clicked()
                {
                    actions.toggle_pause = true;
                }

                let link_lbl = if linked { "Linked" } else { "Link" };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(link_lbl)
                                .size(11.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(if linked { blue } else { card })
                        .corner_radius(CornerRadius::same(11))
                        .min_size(Vec2::new(third_w, 38.0)),
                    )
                    .on_hover_text("Sync all monitor sliders together")
                    .clicked()
                {
                    actions.toggle_link = true;
                }

                let mode_lbl = if system_dark { "Dark Mode" } else { "Light Mode" };
                let mode_fill = if system_dark {
                    card
                } else {
                    Color32::from_rgb(245, 245, 247)
                };
                let mode_fg = if system_dark {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(24, 24, 28)
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(mode_lbl).size(11.5).strong().color(mode_fg))
                            .fill(mode_fill)
                            .corner_radius(CornerRadius::same(11))
                            .min_size(Vec2::new(third_w, 38.0)),
                    )
                    .on_hover_text(if system_dark {
                        "Switch OS to Light Mode"
                    } else {
                        "Switch OS to Dark Mode"
                    })
                    .clicked()
                {
                    actions.toggle_system_dark = true;
                }
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                if paint_pill_switch(
                    ui,
                    startup,
                    green,
                    Color32::from_rgb(58, 58, 62),
                    Color32::WHITE,
                    Color32::from_rgb(220, 220, 226),
                    Vec2::new(34.0, 19.0),
                )
                .clicked()
                {
                    actions.toggle_startup = true;
                }
                ui.label(
                    RichText::new(platform::startup_label())
                        .size(12.0)
                        .color(Color32::from_rgb(228, 228, 234)),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Reset 0%")
                                    .size(11.0)
                                    .color(Color32::from_rgb(230, 230, 236)),
                            )
                            .fill(card)
                            .corner_radius(CornerRadius::same(10))
                            .min_size(Vec2::new(66.0, 24.0)),
                        )
                        .clicked()
                    {
                        actions.reset_all = true;
                    }
                });
            });

            if let Some(err) = startup_error {
                ui.label(RichText::new(err).size(10.0).color(danger));
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("90% safety limit active")
                        .size(11.0)
                        .color(muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Quit").size(12.0).strong().color(danger),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        actions.quit = true;
                    }
                });
            });
        });
}

// ============================================================================
// 2. Windows 11 Fluent / Nocturnal Mica
// ============================================================================

/// Windows 11 style slider: 4px track, end tick, and haloed thumb.
fn fluent_slider(
    ui: &mut Ui,
    width: f32,
    frac: f32,
    inactive: bool,
    accent: Color32,
) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::click_and_drag());
    let frac = frac.clamp(0.0, 1.0);
    let picked = pointer_frac(&resp, rect.left() + 10.0, rect.right() - 10.0);

    let p = ui.painter();
    let track_y = rect.center().y;
    let track_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 10.0, track_y - 2.0),
        Pos2::new(rect.right() - 10.0, track_y + 2.0),
    );
    p.rect_filled(track_rect, CornerRadius::same(2), Color32::from_rgb(69, 69, 69));

    let fill_x = track_rect.left() + track_rect.width() * frac;
    let fill_rect = Rect::from_min_max(track_rect.min, Pos2::new(fill_x, track_rect.max.y));
    p.rect_filled(
        fill_rect,
        CornerRadius::same(2),
        if inactive {
            Color32::from_rgb(105, 105, 105)
        } else {
            accent
        },
    );

    p.rect_filled(
        Rect::from_center_size(Pos2::new(track_rect.right(), track_y), Vec2::new(2.0, 8.0)),
        CornerRadius::same(1),
        Color32::from_rgb(110, 110, 110),
    );

    let thumb_center = Pos2::new(fill_x, track_y);
    p.circle_filled(thumb_center, 10.0, Color32::from_rgb(69, 69, 69));
    p.circle_stroke(
        thumb_center,
        10.0,
        Stroke::new(1.0_f32, Color32::from_rgb(102, 102, 102)),
    );
    let inner_r = if resp.dragged() {
        4.0
    } else if resp.hovered() {
        6.0
    } else {
        5.0
    };
    p.circle_filled(
        thumb_center,
        inner_r,
        if inactive {
            Color32::from_rgb(130, 130, 130)
        } else {
            accent
        },
    );

    picked
}

#[allow(clippy::too_many_arguments)]
fn render_fluent(
    ctx: &egui::Context,
    monitors: &[MonitorInfo],
    dim_values: &[f32],
    bright_values: &[Option<u8>],
    paused: bool,
    linked: bool,
    startup: bool,
    system_dark: bool,
    hotkey_ok: bool,
    startup_error: &Option<String>,
    actions: &mut UiActions,
) {
    let bg = Color32::from_rgb(32, 32, 32);
    let card = Color32::from_rgb(43, 43, 43);
    let border = Color32::from_rgb(58, 58, 58);
    let text = Color32::from_rgb(243, 243, 243);
    let muted = Color32::from_rgb(158, 158, 158);
    let accent = Color32::from_rgb(96, 205, 255);
    let danger = Color32::from_rgb(255, 153, 164);

    egui::CentralPanel::default()
        .frame(Frame::new().fill(bg).inner_margin(Margin::same(14)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                paint_crescent(ui.painter(), icon_rect.center(), 7.0, accent, bg);
                ui.label(RichText::new("Dimmer").size(15.0).strong().color(text));

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("×").size(13.5).color(text))
                                .fill(card)
                                .stroke(Stroke::new(1.0_f32, border))
                                .corner_radius(CornerRadius::same(6))
                                .min_size(Vec2::splat(26.0)),
                        )
                        .on_hover_text("Close popup (stays in tray)")
                        .clicked()
                    {
                        actions.hide_flyout = true;
                    }
                });
            });

            ui.add_space(10.0);

            egui::ScrollArea::vertical()
                .max_height(360.0)
                .show(ui, |ui| {
                    for ((m, &dim), &bright) in
                        monitors.iter().zip(dim_values.iter()).zip(bright_values.iter())
                    {
                        Frame::new()
                            .fill(card)
                            .stroke(Stroke::new(1.0_f32, border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 9))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&m.name).size(13.0).strong().color(text),
                                    );
                                    if m.is_primary {
                                        Frame::new()
                                            .fill(Color32::from_rgb(54, 54, 54))
                                            .corner_radius(CornerRadius::same(4))
                                            .inner_margin(Margin::symmetric(5, 1))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new("Primary")
                                                        .size(10.0)
                                                        .color(Color32::from_rgb(195, 195, 195)),
                                                );
                                            });
                                    }
                                    ui.label(
                                        RichText::new(format!("{}×{}", m.width, m.height))
                                            .size(11.0)
                                            .color(muted),
                                    );
                                    if bright.is_none() {
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(pct_text(dim * 100.0))
                                                        .size(13.5)
                                                        .strong()
                                                        .color(if paused { muted } else { text }),
                                                );
                                            },
                                        );
                                    }
                                });

                                ui.add_space(6.0);

                                let dim_frac = (dim / MAX_DIMNESS).clamp(0.0, 1.0);
                                if let Some(b) = bright {
                                    let pct = |v: f32, dimmed: bool| {
                                        RichText::new(pct_text(v))
                                            .size(12.5)
                                            .strong()
                                            .color(if dimmed { muted } else { text })
                                    };
                                    if let Some(f) = slider_row(
                                        ui,
                                        icon_lead(true, text, card),
                                        pct(b as f32, false),
                                        38.0,
                                        |ui, w| fluent_slider(ui, w, b as f32 / 100.0, false, accent),
                                    ) {
                                        actions.set_brightness =
                                            Some((m.id.clone(), (f * 100.0).round() as u8));
                                    }
                                    if let Some(f) = slider_row(
                                        ui,
                                        icon_lead(false, text, card),
                                        pct(dim * 100.0, paused),
                                        38.0,
                                        |ui, w| fluent_slider(ui, w, dim_frac, paused, accent),
                                    ) {
                                        actions.set_dim = Some((m.id.clone(), f * MAX_DIMNESS));
                                    }
                                } else {
                                    let w = ui.available_width();
                                    if let Some(f) = fluent_slider(ui, w, dim_frac, paused, accent)
                                    {
                                        actions.set_dim = Some((m.id.clone(), f * MAX_DIMNESS));
                                    }
                                }
                            });
                        ui.add_space(8.0);
                    }
                });

            let third_w = (ui.available_width() - 16.0) / 3.0;
            ui.horizontal(|ui| {
                let p_bg = if paused { accent } else { card };
                let p_fg = if paused {
                    Color32::from_rgb(17, 17, 17)
                } else {
                    text
                };
                let p_text = if paused {
                    "Resume\nCtrl+Alt+D"
                } else if hotkey_ok {
                    "Pause\nCtrl+Alt+D"
                } else {
                    "Pause"
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(p_text).size(11.0).color(p_fg))
                            .fill(p_bg)
                            .stroke(Stroke::new(1.0_f32, if paused { accent } else { border }))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(third_w, 44.0)),
                    )
                    .clicked()
                {
                    actions.toggle_pause = true;
                }

                let l_bg = if linked { accent } else { card };
                let l_fg = if linked {
                    Color32::from_rgb(17, 17, 17)
                } else {
                    text
                };
                let l_text = if linked {
                    "Link\nSynced"
                } else {
                    "Link\nSeparate"
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(l_text).size(11.0).color(l_fg))
                            .fill(l_bg)
                            .stroke(Stroke::new(1.0_f32, if linked { accent } else { border }))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(third_w, 44.0)),
                    )
                    .clicked()
                {
                    actions.toggle_link = true;
                }

                let m_bg = if system_dark { card } else { accent };
                let m_fg = if system_dark {
                    text
                } else {
                    Color32::from_rgb(17, 17, 17)
                };
                let m_text = if system_dark {
                    "OS Theme\nDark"
                } else {
                    "OS Theme\nLight"
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(m_text).size(11.0).color(m_fg))
                            .fill(m_bg)
                            .stroke(Stroke::new(
                                1.0_f32,
                                if system_dark { border } else { accent },
                            ))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(third_w, 44.0)),
                    )
                    .on_hover_text("Toggle Windows Light / Dark mode")
                    .clicked()
                {
                    actions.toggle_system_dark = true;
                }
            });

            ui.add_space(8.0);

            ui.horizontal(|ui| {
                if paint_pill_switch(
                    ui,
                    startup,
                    accent,
                    Color32::from_rgb(69, 69, 69),
                    Color32::from_rgb(17, 17, 17),
                    Color32::from_rgb(212, 212, 212),
                    Vec2::new(34.0, 17.0),
                )
                .clicked()
                {
                    actions.toggle_startup = true;
                }
                ui.label(RichText::new(platform::startup_label()).size(12.0).color(text));

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Reset 0%").size(11.0).color(text))
                                .fill(card)
                                .stroke(Stroke::new(1.0_f32, border))
                                .corner_radius(CornerRadius::same(6))
                                .min_size(Vec2::new(66.0, 24.0)),
                        )
                        .clicked()
                    {
                        actions.reset_all = true;
                    }
                });
            });

            if let Some(err) = startup_error {
                ui.label(RichText::new(err).size(10.0).color(danger));
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Safety cap: 90%").size(11.0).color(muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Quit").size(11.5).color(danger))
                                .fill(Color32::from_rgb(58, 34, 36))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(85, 48, 52)))
                                .corner_radius(CornerRadius::same(6))
                                .min_size(Vec2::new(46.0, 22.0)),
                        )
                        .clicked()
                    {
                        actions.quit = true;
                    }
                });
            });
        });
}

// ============================================================================
// 4. GNOME 47 / Libadwaita (Adw-Dark)
// ============================================================================

/// Adwaita 6px trough + 20px flat white thumb + soft blue focus halo.
fn adw_slider(
    ui: &mut Ui,
    width: f32,
    frac: f32,
    inactive: bool,
    accent: Color32,
) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::click_and_drag());
    let frac = frac.clamp(0.0, 1.0);
    let picked = pointer_frac(&resp, rect.left() + 10.0, rect.right() - 10.0);

    let p = ui.painter();
    let cy = rect.center().y;
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 10.0, cy - 3.0),
        Pos2::new(rect.right() - 10.0, cy + 3.0),
    );
    p.rect_filled(track, CornerRadius::same(3), Color32::from_rgb(69, 69, 69));

    let fx = track.left() + track.width() * frac;
    p.rect_filled(
        Rect::from_min_max(track.min, Pos2::new(fx, track.max.y)),
        CornerRadius::same(3),
        if inactive {
            Color32::from_rgb(100, 100, 100)
        } else {
            accent
        },
    );

    let tc = Pos2::new(fx, cy);
    if resp.hovered() || resp.dragged() {
        p.circle_filled(tc, 14.0, Color32::from_rgba_unmultiplied(53, 132, 228, 70));
    }
    p.circle_filled(tc, 9.5, Color32::WHITE);

    picked
}

#[allow(clippy::too_many_arguments)]
fn render_gnome_adwaita(
    ctx: &egui::Context,
    monitors: &[MonitorInfo],
    dim_values: &[f32],
    bright_values: &[Option<u8>],
    paused: bool,
    linked: bool,
    startup: bool,
    system_dark: bool,
    _hotkey_ok: bool,
    startup_error: &Option<String>,
    actions: &mut UiActions,
) {
    let bg = Color32::from_rgb(36, 36, 36);
    let card = Color32::from_rgb(48, 48, 48);
    let muted = Color32::from_rgb(154, 153, 150);
    let adw_blue = Color32::from_rgb(53, 132, 228);
    let danger = Color32::from_rgb(255, 123, 99);

    egui::CentralPanel::default()
        .frame(Frame::new().fill(bg).inner_margin(Margin::same(14)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Dimmer")
                        .size(15.0)
                        .strong()
                        .color(Color32::WHITE),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("×").size(14.5).color(Color32::WHITE))
                                .fill(card)
                                .corner_radius(CornerRadius::same(14))
                                .min_size(Vec2::splat(26.0)),
                        )
                        .on_hover_text("Close popup (stays in tray)")
                        .clicked()
                    {
                        actions.hide_flyout = true;
                    }
                });
            });

            ui.add_space(10.0);

            // Adwaita Boxed-List Monitor Card
            Frame::new()
                .fill(card)
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(330.0)
                        .show(ui, |ui| {
                            for (idx, ((m, &dim), &bright)) in monitors
                                .iter()
                                .zip(dim_values.iter())
                                .zip(bright_values.iter())
                                .enumerate()
                            {
                                if idx > 0 {
                                    ui.add_space(4.0);
                                    ui.separator();
                                    ui.add_space(6.0);
                                }
                                ui.horizontal(|ui| {
                                    let title = if m.is_primary {
                                        format!("{} (Primary)", m.name)
                                    } else {
                                        m.name.clone()
                                    };
                                    ui.label(
                                        RichText::new(title)
                                            .size(12.5)
                                            .strong()
                                            .color(Color32::WHITE),
                                    );
                                    ui.label(
                                        RichText::new(format!("{}×{}", m.width, m.height))
                                            .size(10.5)
                                            .color(muted),
                                    );
                                    if bright.is_none() {
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(pct_text(dim * 100.0))
                                                        .family(FontFamily::Monospace)
                                                        .size(13.0)
                                                        .strong()
                                                        .color(if paused {
                                                            muted
                                                        } else {
                                                            Color32::WHITE
                                                        }),
                                                );
                                            },
                                        );
                                    }
                                });

                                ui.add_space(6.0);

                                let dim_frac = (dim / MAX_DIMNESS).clamp(0.0, 1.0);
                                if let Some(b) = bright {
                                    let pct = |v: f32, dimmed: bool| {
                                        RichText::new(pct_text(v))
                                            .family(FontFamily::Monospace)
                                            .size(12.0)
                                            .strong()
                                            .color(if dimmed { muted } else { Color32::WHITE })
                                    };
                                    if let Some(f) = slider_row(
                                        ui,
                                        icon_lead(true, Color32::WHITE, card),
                                        pct(b as f32, false),
                                        40.0,
                                        |ui, w| adw_slider(ui, w, b as f32 / 100.0, false, adw_blue),
                                    ) {
                                        actions.set_brightness =
                                            Some((m.id.clone(), (f * 100.0).round() as u8));
                                    }
                                    if let Some(f) = slider_row(
                                        ui,
                                        icon_lead(false, Color32::WHITE, card),
                                        pct(dim * 100.0, paused),
                                        40.0,
                                        |ui, w| adw_slider(ui, w, dim_frac, paused, adw_blue),
                                    ) {
                                        actions.set_dim = Some((m.id.clone(), f * MAX_DIMNESS));
                                    }
                                } else {
                                    let w = ui.available_width();
                                    if let Some(f) = adw_slider(ui, w, dim_frac, paused, adw_blue) {
                                        actions.set_dim = Some((m.id.clone(), f * MAX_DIMNESS));
                                    }
                                }
                            }
                        });
                });

            ui.add_space(10.0);

            // Adwaita full-pill buttons
            let third_w = (ui.available_width() - 16.0) / 3.0;
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if paused { "Resume" } else { "Pause" })
                                .size(11.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(if paused { adw_blue } else { card })
                        .corner_radius(CornerRadius::same(20))
                        .min_size(Vec2::new(third_w, 38.0)),
                    )
                    .on_hover_text("Toggle dimming (Ctrl+Alt+D)")
                    .clicked()
                {
                    actions.toggle_pause = true;
                }

                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if linked { "Linked" } else { "Link" })
                                .size(11.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(if linked { adw_blue } else { card })
                        .corner_radius(CornerRadius::same(20))
                        .min_size(Vec2::new(third_w, 38.0)),
                    )
                    .clicked()
                {
                    actions.toggle_link = true;
                }

                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if system_dark { "Dark" } else { "Light" })
                                .size(11.5)
                                .strong()
                                .color(if system_dark {
                                    Color32::WHITE
                                } else {
                                    Color32::from_rgb(24, 24, 24)
                                }),
                        )
                        .fill(if system_dark {
                            card
                        } else {
                            Color32::from_rgb(242, 242, 242)
                        })
                        .corner_radius(CornerRadius::same(20))
                        .min_size(Vec2::new(third_w, 38.0)),
                    )
                    .on_hover_text("Toggle OS Light / Dark mode")
                    .clicked()
                {
                    actions.toggle_system_dark = true;
                }
            });

            ui.add_space(10.0);

            // Compact boxed preference row
            Frame::new()
                .fill(card)
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if paint_pill_switch(
                            ui,
                            startup,
                            adw_blue,
                            Color32::from_rgb(79, 79, 79),
                            Color32::WHITE,
                            Color32::from_rgb(220, 220, 220),
                            Vec2::new(36.0, 20.0),
                        )
                        .clicked()
                        {
                            actions.toggle_startup = true;
                        }
                        ui.label(
                            RichText::new(platform::startup_label())
                                .size(12.0)
                                .color(Color32::WHITE),
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Reset 0%")
                                            .size(11.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(Color32::from_rgb(64, 64, 64))
                                    .corner_radius(CornerRadius::same(12))
                                    .min_size(Vec2::new(66.0, 24.0)),
                                )
                                .clicked()
                            {
                                actions.reset_all = true;
                            }
                        });
                    });
                });

            if let Some(err) = startup_error {
                ui.label(RichText::new(err).size(10.0).color(danger));
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Safety cap: 90%").size(11.0).color(muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Quit").size(12.0).strong().color(danger),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        actions.quit = true;
                    }
                });
            });
        });
}

// ============================================================================
// 5. Hyprland / Catppuccin Mocha
// ============================================================================

/// Segmented Waybar-style bar; each block lights up progressively as `frac` passes it.
fn hypr_blocks(
    ui: &mut Ui,
    width: f32,
    frac: f32,
    segs: usize,
    inactive: bool,
    empty: Color32,
    color_for: impl Fn(usize) -> Color32,
) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::click_and_drag());
    let picked = pointer_frac(&resp, rect.left(), rect.right());

    let p = ui.painter();
    let gap = 3.0;
    let seg_w = (rect.width() - gap * (segs - 1) as f32) / segs as f32;
    let lit = frac.clamp(0.0, 1.0) * segs as f32;

    for i in 0..segs {
        let x0 = rect.left() + i as f32 * (seg_w + gap);
        let seg_r = Rect::from_min_size(Pos2::new(x0, rect.top()), Vec2::new(seg_w, rect.height()));
        let fill = (lit - i as f32).clamp(0.0, 1.0);
        let col = if inactive || fill <= 0.01 {
            empty
        } else {
            let c = color_for(i);
            let a = ((0.30 + 0.70 * fill) * 255.0).round() as u8;
            Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
        };
        p.rect_filled(seg_r, CornerRadius::same(3), col);
    }

    picked
}

#[allow(clippy::too_many_arguments)]
fn render_hyprland_mocha(
    ctx: &egui::Context,
    monitors: &[MonitorInfo],
    dim_values: &[f32],
    bright_values: &[Option<u8>],
    paused: bool,
    linked: bool,
    startup: bool,
    system_dark: bool,
    _hotkey_ok: bool,
    startup_error: &Option<String>,
    actions: &mut UiActions,
) {
    let base = Color32::from_rgb(30, 30, 46);
    let mantle = Color32::from_rgb(24, 24, 37);
    let surface0 = Color32::from_rgb(49, 50, 68);
    let text = Color32::from_rgb(205, 214, 244);
    let subtext = Color32::from_rgb(166, 173, 200);
    let mauve = Color32::from_rgb(203, 166, 247);
    let blue = Color32::from_rgb(137, 180, 250);
    let green = Color32::from_rgb(166, 227, 161);
    let red = Color32::from_rgb(243, 139, 168);
    let crust = Color32::from_rgb(17, 17, 27);

    egui::CentralPanel::default()
        .frame(Frame::new().fill(base).inner_margin(Margin::same(12)))
        .show(ctx, |ui| {
            // Waybar Header Bar
            Frame::new()
                .fill(mantle)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (m_rect, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                        paint_crescent(ui.painter(), m_rect.center(), 5.8, mauve, mantle);
                        ui.label(
                            RichText::new("dimmer")
                                .family(FontFamily::Monospace)
                                .size(12.5)
                                .strong()
                                .color(mauve),
                        );
                        Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(243, 139, 168, 30))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("cap:90%")
                                        .family(FontFamily::Monospace)
                                        .size(9.5)
                                        .color(red),
                                );
                            });

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("×")
                                            .family(FontFamily::Monospace)
                                            .size(12.0)
                                            .strong()
                                            .color(red),
                                    )
                                    .fill(surface0)
                                    .corner_radius(CornerRadius::same(5))
                                    .min_size(Vec2::splat(21.0)),
                                )
                                .on_hover_text("Close popup (stays in tray)")
                                .clicked()
                            {
                                actions.hide_flyout = true;
                            }
                        });
                    });
                });

            ui.add_space(8.0);

            // Monitor Modules with 18-block Sapphire -> Mauve -> Red bar
            egui::ScrollArea::vertical()
                .max_height(340.0)
                .show(ui, |ui| {
                    for (idx, ((m, &dim), &bright)) in monitors
                        .iter()
                        .zip(dim_values.iter())
                        .zip(bright_values.iter())
                        .enumerate()
                    {
                        Frame::new()
                            .fill(mantle)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 9))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("OUT-{}", idx + 1))
                                            .family(FontFamily::Monospace)
                                            .size(11.0)
                                            .strong()
                                            .color(mauve),
                                    );
                                    let name_lbl = if m.is_primary {
                                        format!("· {} ★", m.name)
                                    } else {
                                        format!("· {}", m.name)
                                    };
                                    ui.label(
                                        RichText::new(name_lbl)
                                            .family(FontFamily::Monospace)
                                            .size(11.0)
                                            .color(text),
                                    );
                                    if bright.is_none() {
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(pct_text(dim * 100.0))
                                                        .family(FontFamily::Monospace)
                                                        .size(11.5)
                                                        .strong()
                                                        .color(if paused { subtext } else { blue }),
                                                );
                                            },
                                        );
                                    }
                                });

                                ui.add_space(7.0);

                                // 18 chamfered blocks (5% each up to 90%): Sapphire -> Mauve -> Red
                                let dim_frac = (dim / MAX_DIMNESS).clamp(0.0, 1.0);
                                let dim_color = |i: usize| {
                                    if i == 17 {
                                        red
                                    } else if i > 10 {
                                        mauve
                                    } else {
                                        blue
                                    }
                                };

                                if let Some(b) = bright {
                                    // 20 blocks (5% each up to 100%): Yellow -> Peach
                                    let yellow = Color32::from_rgb(249, 226, 175);
                                    let peach = Color32::from_rgb(250, 179, 135);
                                    let tag = |t: &'static str| {
                                        move |ui: &mut Ui| {
                                            ui.add_sized(
                                                Vec2::new(24.0, 18.0),
                                                egui::Label::new(
                                                    RichText::new(t)
                                                        .family(FontFamily::Monospace)
                                                        .size(10.5)
                                                        .color(subtext),
                                                ),
                                            );
                                        }
                                    };
                                    let pct = |v: f32, c: Color32| {
                                        RichText::new(pct_text(v))
                                            .family(FontFamily::Monospace)
                                            .size(11.0)
                                            .strong()
                                            .color(c)
                                    };
                                    if let Some(f) = slider_row(
                                        ui,
                                        tag("bri"),
                                        pct(b as f32, yellow),
                                        34.0,
                                        |ui, w| {
                                            hypr_blocks(ui, w, b as f32 / 100.0, 20, false, surface0, |i| {
                                                if i >= 14 { peach } else { yellow }
                                            })
                                        },
                                    ) {
                                        actions.set_brightness =
                                            Some((m.id.clone(), (f * 100.0).round() as u8));
                                    }
                                    if let Some(f) = slider_row(
                                        ui,
                                        tag("dim"),
                                        pct(dim * 100.0, if paused { subtext } else { blue }),
                                        34.0,
                                        |ui, w| hypr_blocks(ui, w, dim_frac, 18, paused, surface0, dim_color),
                                    ) {
                                        actions.set_dim = Some((m.id.clone(), f * MAX_DIMNESS));
                                    }
                                } else {
                                    let w = ui.available_width();
                                    if let Some(f) =
                                        hypr_blocks(ui, w, dim_frac, 18, paused, surface0, dim_color)
                                    {
                                        actions.set_dim = Some((m.id.clone(), f * MAX_DIMNESS));
                                    }
                                }
                            });
                        ui.add_space(8.0);
                    }
                });

            // Monospace Action Chips
            let avail = ui.available_width();
            let chip_w = (avail - 18.0) / 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if paused { "RESUME" } else { "PAUSE" })
                                .family(FontFamily::Monospace)
                                .size(10.5)
                                .strong()
                                .color(if paused { crust } else { text }),
                        )
                        .fill(if paused { mauve } else { surface0 })
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(chip_w, 30.0)),
                    )
                    .on_hover_text("Toggle dimming (Ctrl+Alt+D)")
                    .clicked()
                {
                    actions.toggle_pause = true;
                }

                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if linked { "LINKED" } else { "LINK" })
                                .family(FontFamily::Monospace)
                                .size(10.5)
                                .strong()
                                .color(if linked { crust } else { text }),
                        )
                        .fill(if linked { blue } else { surface0 })
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(chip_w, 30.0)),
                    )
                    .clicked()
                {
                    actions.toggle_link = true;
                }

                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if system_dark { "DARK" } else { "LIGHT" })
                                .family(FontFamily::Monospace)
                                .size(10.5)
                                .strong()
                                .color(if system_dark { text } else { crust }),
                        )
                        .fill(if system_dark { surface0 } else { text })
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(chip_w, 30.0)),
                    )
                    .on_hover_text("Toggle OS Light / Dark mode")
                    .clicked()
                {
                    actions.toggle_system_dark = true;
                }

                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("RST 0%")
                                .family(FontFamily::Monospace)
                                .size(10.5)
                                .strong()
                                .color(text),
                        )
                        .fill(surface0)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(chip_w, 30.0)),
                    )
                    .clicked()
                {
                    actions.reset_all = true;
                }
            });

            if let Some(err) = startup_error {
                ui.label(RichText::new(err).size(10.0).color(red));
            }

            ui.add_space(8.0);

            // Mantle Footer Bar
            Frame::new()
                .fill(mantle)
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let st_col = if startup { green } else { subtext };
                        let st_txt = if startup {
                            "● autostart · max 90%"
                        } else {
                            "○ autostart · max 90%"
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(st_txt)
                                        .family(FontFamily::Monospace)
                                        .size(10.5)
                                        .color(st_col),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            actions.toggle_startup = true;
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("[quit]")
                                            .family(FontFamily::Monospace)
                                            .size(10.5)
                                            .strong()
                                            .color(red),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                actions.quit = true;
                            }
                        });
                    });
                });
        });
}
