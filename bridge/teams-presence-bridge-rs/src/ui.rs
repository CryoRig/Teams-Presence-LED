use eframe::egui;
use std::sync::{Arc, Mutex};
use crate::LockOrRecover;
use crate::config::{Config, ColorCommand};

pub struct TeamsBridgeApp {
    config: Arc<Mutex<Config>>,
    calibration: Arc<Mutex<crate::hid::CalibrationState>>,
    local_config: Config,
    #[allow(dead_code)]
    tray_icon: Option<tray_icon::TrayIcon>,
    is_first_frame: bool,
    status: Arc<Mutex<crate::AppStatus>>,
    last_status: crate::AppStatus,
    esp_status_item: tray_icon::menu::MenuItem,
    teams_status_item: tray_icon::menu::MenuItem,
    update_item: tray_icon::menu::MenuItem,
    config_path: std::path::PathBuf,
    shutdown_flag: Arc<std::sync::atomic::AtomicBool>,
    autostart_enabled: bool,
    flash_pause_flag: Arc<std::sync::atomic::AtomicBool>,
    bootloader_trigger: Arc<std::sync::atomic::AtomicBool>,
    update_ui_state: Arc<Mutex<crate::update_ui::UpdateUiState>>,
    config_dirty: bool,
    last_saved_time: Option<std::time::Instant>,
}

impl TeamsBridgeApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: Arc<Mutex<Config>>,
        calibration: Arc<Mutex<crate::hid::CalibrationState>>,
        status: Arc<Mutex<crate::AppStatus>>,
        config_path: std::path::PathBuf,
        shutdown_flag: Arc<std::sync::atomic::AtomicBool>,
        flash_pause_flag: Arc<std::sync::atomic::AtomicBool>,
        bootloader_trigger: Arc<std::sync::atomic::AtomicBool>,
        update_ui_state: Arc<Mutex<crate::update_ui::UpdateUiState>>,
    ) -> Self {
        let local_config = config.lock_or_recover().clone();

        let tray_menu = tray_icon::menu::Menu::new();
        let esp_status_item = tray_icon::menu::MenuItem::with_id("esp_status", "ESP32: Disconnected", false, None);
        let teams_status_item = tray_icon::menu::MenuItem::with_id("teams_status", "Teams: Log Not Found", false, None);
        let update_item = tray_icon::menu::MenuItem::with_id("updates", "Check for Updates", true, None);
        let quit_i = tray_icon::menu::MenuItem::with_id("quit", "Quit", true, None);
        let _ = tray_menu.append_items(&[
            &esp_status_item,
            &teams_status_item,
            &tray_icon::menu::PredefinedMenuItem::separator(),
            &update_item,
            &tray_icon::menu::PredefinedMenuItem::separator(),
            &quit_i,
        ]);

        // At logon the shell's notification area may not exist yet; retry before giving up.
        let mut tray_icon = None;
        for attempt in 0..30 {
            match tray_icon::TrayIconBuilder::new()
                .with_menu(Box::new(tray_menu.clone()))
                .with_menu_on_left_click(false)
                .with_tooltip("Teams Presence Bridge")
                .with_icon(crate::create_dummy_icon())
                .build()
            {
                Ok(icon) => {
                    tray_icon = Some(icon);
                    break;
                }
                Err(e) => {
                    eprintln!("[UI] Tray icon creation failed (attempt {}): {}", attempt + 1, e);
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            }
        }
        if tray_icon.is_none() {
            eprintln!("[UI] Tray icon unavailable; showing settings window instead");
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
            
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            let receiver = tray_icon::TrayIconEvent::receiver();
            while let Ok(event) = receiver.recv() {
                if let tray_icon::TrayIconEvent::Click { button: tray_icon::MouseButton::Left, button_state: tray_icon::MouseButtonState::Up, .. } = event {
                    // Show the window
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    ctx.request_repaint();
                }
            }
        });

        let ctx_menu = cc.egui_ctx.clone();
        let shutdown_quit = shutdown_flag.clone();
        let menu_update_state = update_ui_state.clone();
        std::thread::spawn(move || {
            let receiver = tray_icon::menu::MenuEvent::receiver();
            while let Ok(event) = receiver.recv() {
                if event.id.0 == "quit" {
                    if menu_update_state.lock_or_recover().busy() {
                        eprintln!("[UI] Quit ignored: update in progress");
                        continue;
                    }
                    shutdown_quit.store(true, std::sync::atomic::Ordering::Relaxed);
                    ctx_menu.send_viewport_cmd(egui::ViewportCommand::Close);
                } else if event.id.0 == "updates" {
                    menu_update_state.lock_or_recover().show_window = true;
                    ctx_menu.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx_menu.send_viewport_cmd(egui::ViewportCommand::Focus);
                    ctx_menu.request_repaint();
                }
            }
        });
            
        Self {
            config,
            calibration,
            local_config,
            tray_icon,
            is_first_frame: true,
            status,
            last_status: crate::AppStatus::default(),
            esp_status_item,
            teams_status_item,
            update_item,
            config_path,
            shutdown_flag,
            autostart_enabled: crate::autostart::is_autostart_enabled(),
            flash_pause_flag,
            bootloader_trigger,
            update_ui_state,
            config_dirty: false,
            last_saved_time: None,
        }
    }
}

impl eframe::App for TeamsBridgeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // --- Status Update Logic ---
        let current_status = self.status.lock_or_recover().clone();
        
        // Sync firmware version from status to update state
        if let Some(fw_ver_tuple) = current_status.firmware_version {
            if let Ok(fw_semver) = semver::Version::parse(&format!("{}.{}.{}", fw_ver_tuple.0, fw_ver_tuple.1, fw_ver_tuple.2)) {
                let mut state = self.update_ui_state.lock_or_recover();
                let new_fw_state = Some((fw_semver.clone(), fw_ver_tuple.3));
                if state.firmware_current != new_fw_state {
                    state.firmware_current = new_fw_state.clone();
                    if let Some(ref latest) = state.latest_release {
                        let res = crate::updater::check_updates(&state.bridge_current, new_fw_state.as_ref(), latest);
                        state.firmware_update_available = res.firmware_update_available;
                        
                        let update_avail = state.bridge_update_available || res.firmware_update_available;
                        self.status.lock_or_recover().update_available = update_avail;
                    }
                }
            }
        } else {
            let mut state = self.update_ui_state.lock_or_recover();
            if state.firmware_current.is_some() {
                state.firmware_current = None;
                state.firmware_update_available = false;
                self.status.lock_or_recover().update_available = state.bridge_update_available;
            }
        }

        let current_status = self.status.lock_or_recover().clone(); // Re-read since we might have updated update_available
        if current_status != self.last_status {
            if current_status.esp_connected {
                self.esp_status_item.set_text("ESP32: Connected (USB HID)");
            } else {
                self.esp_status_item.set_text("ESP32: Disconnected");
            }

            if current_status.teams_parsing {
                self.teams_status_item.set_text("Teams: Log Parsing Active");
            } else {
                self.teams_status_item.set_text("Teams: Log Not Found");
            }

            if current_status.update_available {
                self.update_item.set_text("⬆ Update Available!");
            } else {
                self.update_item.set_text("Check for Updates");
            }

            self.last_status = current_status.clone();
        }
        // ---------------------------
        
        if self.is_first_frame {
            if self.tray_icon.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            self.is_first_frame = false;
        }

        // Intercept window close to hide instead of quit, unless we are genuinely shutting down
        if ctx.input(|i| i.viewport().close_requested()) && !self.shutdown_flag.load(std::sync::atomic::Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // Hide it
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.heading("Teams Presence Bridge Settings");

                ui.add_space(10.0);
                egui::Grid::new("settings_grid")
                    .num_columns(2)
                    .spacing([20.0, 10.0])
                    .min_col_width(120.0)
                    .show(ui, |ui| {
                        ui.label("Run on Windows Startup:");
                        if ui.checkbox(&mut self.autostart_enabled, "Enable Autostart").changed()
                            && let Err(e) = crate::autostart::set_autostart(self.autostart_enabled) {
                                eprintln!("Failed to update autostart setting: {}", e);
                                // Revert on failure
                                self.autostart_enabled = !self.autostart_enabled;
                            }
                        ui.end_row();

                        ui.label("Poll Interval (ms):");
                        if ui.add(egui::DragValue::new(&mut self.local_config.poll_interval_ms).speed(100.0).range(crate::config::MIN_POLL_INTERVAL_MS..=crate::config::MAX_POLL_INTERVAL_MS)).changed() {
                            self.config_dirty = true;
                        }
                        ui.end_row();

                        ui.label("Ping Interval (ms):");
                        if ui.add(egui::DragValue::new(&mut self.local_config.ping_interval_ms).speed(1000.0).range(crate::config::MIN_PING_INTERVAL_MS..=crate::config::MAX_PING_INTERVAL_MS)).changed() {
                            self.config_dirty = true;
                        }
                        ui.end_row();

                        ui.label("Teams Account:");
                        let selected = &mut self.local_config.presence_cloud_context;
                        // A saved context that has not logged yet still needs to be selectable.
                        let mut contexts = current_status.teams_cloud_contexts.clone();
                        if !selected.is_empty() && !contexts.contains(selected) {
                            contexts.push(selected.clone());
                        }
                        let selected_label = if selected.is_empty() { "Any (last update wins)".to_string() } else { selected.clone() };
                        egui::ComboBox::from_id_salt("presence_cloud_context")
                            .selected_text(selected_label)
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(selected.is_empty(), "Any (last update wins)").clicked() && !selected.is_empty() {
                                    selected.clear();
                                    self.config_dirty = true;
                                }
                                for context in &contexts {
                                    if ui.selectable_label(selected == context, context).clicked() && selected != context {
                                        *selected = context.clone();
                                        self.config_dirty = true;
                                    }
                                }
                            })
                            .response
                            .on_hover_text("With several accounts signed in, Teams logs presence for each. Pick the account the lamp should follow.");
                        ui.end_row();
                    });

                ui.add_space(20.0);
                ui.heading("Brightness & Transitions");
                ui.add_space(5.0);

                let brightness_pct = (self.local_config.brightness as f32 / 255.0 * 100.0).round() as u32;
                let mut brightness_slider_val = brightness_pct as i32;
                let slider = egui::Slider::new(&mut brightness_slider_val, 0..=100)
                    .suffix("%")
                    .text("Global LED Brightness");
                if ui.add(slider).changed() {
                    let new_brightness = (brightness_slider_val as f32 * 255.0 / 100.0).round() as u8;
                    self.local_config.brightness = new_brightness;
                    self.config_dirty = true;
                    // Live preview: immediately push brightness to shared config
                    // so the bridge loop picks it up and sends to ESP
                    self.config.lock_or_recover().brightness = new_brightness;
                }

                let mut transition_val = self.local_config.transition_duration_ms as i32;
                let transition_slider = egui::Slider::new(&mut transition_val, 0..=2000)
                    .step_by(50.0)
                    .suffix(" ms")
                    .text("Transition Duration (0 = Disabled)");
                if ui.add(transition_slider).changed() {
                    let new_transition = transition_val as u16;
                    self.local_config.transition_duration_ms = new_transition;
                    self.config_dirty = true;
                    self.config.lock_or_recover().transition_duration_ms = new_transition;
                }

                ui.add_space(20.0);
                ui.heading("LED Calibration");
                ui.add_space(5.0);
                {
                    let mut calibration = self.calibration.lock_or_recover();
                    match (calibration.connected, calibration.supported) {
                        (false, _) => { ui.label("Connect an LED device to calibrate its colors."); }
                        (true, Some(false)) => { ui.label("Calibration requires newer firmware."); }
                        (true, _) => {
                            let mut changed = false;
                            let max_gain = crate::hid::MAX_GAIN;
                            changed |= ui.add(egui::Slider::new(&mut calibration.profile.red_gain, 0..=max_gain).text("Red balance")).changed();
                            changed |= ui.add(egui::Slider::new(&mut calibration.profile.green_gain, 0..=max_gain).text("Green balance")).changed();
                            changed |= ui.add(egui::Slider::new(&mut calibration.profile.blue_gain, 0..=max_gain).text("Blue balance")).changed();
                            let mut gamma = calibration.profile.gamma_tenths as f32 / 10.0;
                            if ui.add(egui::Slider::new(&mut gamma, 0.5..=3.0).step_by(0.1).text("Gamma")).changed() {
                                calibration.profile.gamma_tenths = (gamma * 10.0).round() as u8;
                                changed = true;
                            }
                            if changed {
                                calibration.preview_pending = true;
                            }
                            ui.horizontal(|ui| {
                                let mut pattern_changed = ui.selectable_value(&mut calibration.test_pattern, crate::hid::CalibrationTestPattern::White, "White").changed();
                                pattern_changed |= ui.selectable_value(&mut calibration.test_pattern, crate::hid::CalibrationTestPattern::MidGray, "Mid-gray").changed();
                                if pattern_changed {
                                    calibration.test_pending = true;
                                }
                            });
                            if ui.button("Show calibration pattern").clicked() {
                                calibration.test_pending = true;
                            }
                            ui.horizontal(|ui| {
                                if ui.button("Save to device").clicked() {
                                    calibration.save_pending = true;
                                }
                                if ui.button("Cancel").on_hover_text("Exit the test pattern and discard unsaved changes").clicked() {
                                    calibration.preview_pending = false;
                                    calibration.test_pending = false;
                                    calibration.cancel_pending = true;
                                }
                                if ui.button("Reset to neutral").clicked() {
                                    calibration.profile = crate::hid::CalibrationProfile::default();
                                    calibration.preview_pending = true;
                                    calibration.save_pending = true;
                                }
                            });
                            ui.label("Balance: 100% is unchanged; lower the channels that are too strong. Gamma: 1.0 is neutral.");
                        }
                    }
                }

                ui.add_space(20.0);
                ui.heading("LED Hardware");
                ui.add_space(5.0);
                {
                    let mut calibration = self.calibration.lock_or_recover();
                    let connected = calibration.connected;
                    let hw = &mut *calibration;
                    match (connected, hw.led_count.supported) {
                        (false, _) => { ui.label("Connect an LED device to configure its LED hardware."); }
                        (true, Some(false)) => { ui.label("LED hardware configuration requires firmware 0.7.1 or newer."); }
                        (true, _) => {
                            let led = &mut hw.led_count;
                            let max = led.max;
                            if ui.add(egui::Slider::new(&mut led.count, 1..=max).text("Number of LEDs")).changed() {
                                led.preview_pending = true;
                            }
                            ui.label(format!("Saved on device: {}", led.saved));

                            ui.add_space(5.0);
                            let kind = &mut hw.led_type;
                            if kind.supported == Some(false) {
                                ui.label("LED type selection requires firmware 0.7.2 or newer.");
                            } else {
                                egui::ComboBox::from_label("LED type")
                                    .selected_text(crate::hid::led_type_name(kind.selected))
                                    .show_ui(ui, |ui| {
                                        for id in 0..kind.count {
                                            if ui.selectable_value(&mut kind.selected, id, crate::hid::led_type_name(id)).changed() {
                                                kind.preview_pending = true;
                                            }
                                        }
                                    });
                                ui.label(format!("Saved on device: {}", crate::hid::led_type_name(kind.saved)));
                                if kind.restart_required {
                                    ui.label("Restart the lamp to apply this LED type.");
                                }
                            }

                            ui.add_space(5.0);
                            ui.horizontal(|ui| {
                                if ui.button("Save to device").clicked() {
                                    hw.led_count.save_pending = true;
                                    if hw.led_type.supported == Some(true) {
                                        hw.led_type.save_pending = true;
                                    }
                                }
                                if ui.button("Cancel").on_hover_text("Revert to the LED hardware settings saved on the device").clicked() {
                                    hw.led_count.preview_pending = false;
                                    hw.led_count.save_pending = false;
                                    hw.led_count.cancel_pending = true;
                                    if hw.led_type.supported == Some(true) {
                                        hw.led_type.preview_pending = false;
                                        hw.led_type.save_pending = false;
                                        hw.led_type.cancel_pending = true;
                                    }
                                }
                            });
                            ui.label("LED Brightness limited by 5V / 480mA USB power limit.");
                        }
                    }
                }

                ui.add_space(20.0);
                ui.heading("Presence Mapping");
                ui.add_space(10.0);
                for mode in [crate::config::LedMode::Rainbow, crate::config::LedMode::RainbowRing] {
                    if self.local_config.presence_map.values().any(|cmd| cmd.command == mode)
                        && !mode.supported_by_firmware(current_status.firmware_version)
                        && let Some((major, minor, patch)) = mode.required_firmware() {
                            let message = format!("{} requires firmware {}.{}.{} or newer. The lamp stays off for this mode until support is verified.", mode.label(), major, minor, patch);
                            ui.colored_label(egui::Color32::from_rgb(255, 165, 0), message);
                    }
                }
                
                self.config_dirty |= render_presence_mapping(ui, &mut self.local_config.presence_map).inner;

                ui.add_space(20.0);
                let save_label = if self.config_dirty {
                    "Save Configuration *"
                } else {
                    "Save Configuration"
                };

                if ui.button(save_label).clicked() {
                    if let Err(e) = crate::config::save_config(&self.config_path, &self.local_config) {
                        eprintln!("Failed to save config: {}", e);
                    } else {
                        // Update shared config
                        *self.config.lock_or_recover() = self.local_config.clone();
                        self.config_dirty = false;
                        self.last_saved_time = Some(std::time::Instant::now());
                        ctx.request_repaint_after(std::time::Duration::from_secs(4));
                    }
                }

                if self.config_dirty {
                    ui.colored_label(egui::Color32::from_rgb(255, 165, 0), "⚠ Unsaved configuration changes");
                } else if let Some(saved_time) = self.last_saved_time {
                    let elapsed = saved_time.elapsed();
                    if elapsed < std::time::Duration::from_secs(4) {
                        ui.colored_label(egui::Color32::from_rgb(0, 200, 0), "✔ Configuration saved successfully");
                        ctx.request_repaint_after(std::time::Duration::from_secs(4) - elapsed);
                    }
                }

                ui.add_space(15.0);
                ui.separator();
                ui.vertical_centered(|ui| {
                    ui.hyperlink_to(
                        egui::RichText::new(format!("Teams Presence Bridge v{}  ·  Sim-Lab", env!("CARGO_PKG_VERSION"))).small(),
                        crate::updater::GITHUB_REPO_URL,
                    )
                    .on_hover_text(crate::updater::GITHUB_REPO_URL);
                });
                ui.add_space(5.0);
            });
        });

        crate::update_ui::render(
            &ctx,
            &self.update_ui_state,
            &self.status,
            &self.flash_pause_flag,
            &self.bootloader_trigger,
            &self.shutdown_flag,
            current_status.esp_connected,
        );
    }
}

fn render_presence_mapping(
    ui: &mut egui::Ui,
    presence_map: &mut std::collections::HashMap<String, ColorCommand>,
) -> egui::InnerResponse<bool> {
    let mut keys: Vec<String> = presence_map.keys().cloned().collect();
    keys.sort();

    egui::Grid::new("presence_mapping_grid")
        .num_columns(2)
        .spacing([8.0, 10.0])
        .min_col_width(0.0)
        .show(ui, |ui| {
            let mut changed = false;
            for key in keys {
                ui.label(format!("{}:", key));
                if let Some(cmd) = presence_map.get_mut(&key) {
                    ui.horizontal(|ui| {
                        changed |= render_color_command(ui, cmd, &key);
                    });
                }
                ui.end_row();
            }
            changed
        })
}

fn render_color_command(ui: &mut egui::Ui, cmd: &mut ColorCommand, id_salt: &str) -> bool {
    let mut changed = false;

    egui::ComboBox::from_id_salt(format!("cmd_{}", id_salt))
        .selected_text(cmd.command.label())
        .show_ui(ui, |ui| {
            for mode in crate::config::LedMode::ALL {
                changed |= ui.selectable_value(&mut cmd.command, mode, mode.label()).changed();
            }
        });

    if cmd.command.is_rainbow() {
        let label_width = ui.painter().layout_no_wrap(
            "Speed".to_string(), egui::TextStyle::Body.resolve(ui.style()), ui.visuals().text_color()
        ).size().x;
        let remaining = ui.clip_rect().right() - ui.next_widget_position().x;
        let trailing_width = ui.spacing().interact_size.x + label_width + 2.0 * ui.spacing().item_spacing.x;
        ui.spacing_mut().slider_width = (remaining - trailing_width).clamp(20.0, 55.0);
        changed |= ui.add(
            egui::Slider::new(&mut cmd.rainbow_speed, crate::config::MIN_RAINBOW_SPEED..=crate::config::MAX_RAINBOW_SPEED)
                .text("Speed")
        ).on_hover_text("Rainbow color speed").changed();
    } else {
        let mut color = [cmd.r, cmd.g, cmd.b];
        changed |= ui.color_edit_button_srgb(&mut color).changed();
        cmd.r = color[0];
        cmd.g = color[1];
        cmd.b = color[2];
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping_size(mut config: Config) -> egui::Vec2 {
        let ctx = egui::Context::default();
        let mut size = egui::Vec2::ZERO;
        let mut edges = (0.0, 0.0);
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 300.0))),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                        .show(ui, |ui| {
                            let grid = render_presence_mapping(ui, &mut config.presence_map);
                            edges = (grid.response.rect.right(), ui.clip_rect().right());
                            size = grid.response.rect.size();
                        });
                });
            });
            output.drop_without_applying_deltas();
        }
        assert!(edges.0 <= edges.1, "mapping right edge {} exceeds clip edge {}", edges.0, edges.1);
        size
    }

    #[test]
    fn rainbow_controls_fit_on_same_line_at_minimum_width() {
        let config = Config::default();
        let solid_size = mapping_size(config.clone());
        for mode in [crate::config::LedMode::Rainbow, crate::config::LedMode::RainbowRing] {
            let mut rainbow_config = config.clone();
            let rainbow = rainbow_config.presence_map.get_mut("Available").unwrap();
            rainbow.command = mode;
            rainbow.rainbow_speed = 100;
            let rainbow_size = mapping_size(rainbow_config);
            assert_eq!(rainbow_size.y, solid_size.y, "{mode:?}");
        }
    }
}
