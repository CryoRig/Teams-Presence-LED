use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use eframe::egui;
use semver::Version;
use crate::{AppStatus, LockOrRecover};
use crate::updater;
use crate::flasher::{FlashResult, FlashStage};

// Bridge loop retries HID init every 5 s; allow a few attempts after the post-flash reset.
const RECONNECT_TIMEOUT: Duration = Duration::from_secs(20);

pub struct UpdateUiState {
    pub show_window: bool,
    pub bridge_current: Version,
    pub firmware_current: Option<(Version, u8)>,
    pub latest_release: Option<updater::ReleaseInfo>,
    pub bridge_update_available: bool,
    pub firmware_update_available: bool,
    pub flash_in_progress: bool,
    pub flash_stage: Option<FlashStage>,
    pub bridge_update_in_progress: bool,
    pub checking: bool,
    pub error_message: Option<String>,
}

impl UpdateUiState {
    pub fn new(bridge_current: Version) -> Self {
        Self {
            show_window: false,
            bridge_current,
            firmware_current: None,
            latest_release: None,
            bridge_update_available: false,
            firmware_update_available: false,
            flash_in_progress: false,
            flash_stage: None,
            bridge_update_in_progress: false,
            checking: false,
            error_message: None,
        }
    }

    /// An update that must not be interrupted by quitting or a second update is running.
    pub fn busy(&self) -> bool {
        self.flash_in_progress || self.bridge_update_in_progress
    }
}

pub fn render(
    ctx: &egui::Context,
    state: &Arc<Mutex<UpdateUiState>>,
    status: &Arc<Mutex<AppStatus>>,
    flash_pause_flag: &Arc<AtomicBool>,
    bootloader_trigger: &Arc<AtomicBool>,
    shutdown_flag: &Arc<AtomicBool>,
    esp_connected: bool,
) {
    let mut show_win = {
        let s = state.lock_or_recover();
        s.show_window
    };

    if !show_win {
        return;
    }

    let flash_in_progress = {
        let s = state.lock_or_recover();
        s.busy()
    };

    // If an update is in progress, do not show the close button, to prevent user from closing during it
    let mut window = egui::Window::new("Software Updates")
        .resizable(false)
        .collapsible(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]);

    if !flash_in_progress {
        window = window.open(&mut show_win);
    }

    window.show(ctx, |ui| {
        let mut check_now = false;
        let mut flash_now = false;
        let mut update_bridge_now = false;

        {
            let s = state.lock_or_recover();
            
            ui.vertical(|ui| {
                ui.heading("Teams Presence Bridge Updates");
                ui.add_space(5.0);

                // --- Bridge Section ---
                ui.group(|ui| {
                    ui.label("Bridge Application");
                    ui.horizontal(|ui| {
                        ui.label(format!("Current version: v{}", s.bridge_current));
                        if s.bridge_update_available {
                            ui.colored_label(egui::Color32::from_rgb(0, 180, 0), "⬆ Update Available!");
                        }
                    });

                    if let Some(ref latest) = s.latest_release {
                        ui.label(format!("Latest version: v{}", latest.version));
                        if s.bridge_update_available {
                            ui.add_space(5.0);
                            ui.horizontal(|ui| {
                                if latest.bridge_download_url.is_some()
                                    && ui.add_enabled(!s.busy(), egui::Button::new("Update && Restart")).clicked()
                                {
                                    update_bridge_now = true;
                                }
                                if ui.button("Open GitHub Release Page").clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(&latest.html_url));
                                }
                            });
                            if s.bridge_update_in_progress {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label("Downloading and installing the bridge update...");
                                });
                            }
                        }
                    }
                });

                ui.add_space(10.0);

                // --- Firmware Section ---
                ui.group(|ui| {
                    ui.label("ESP32-S3 Firmware");
                    ui.horizontal(|ui| {
                        match &s.firmware_current {
                            Some((v, _)) => ui.label(format!("Current version: v{}", v)),
                            None => ui.label("Current version: Unknown (Device disconnected)"),
                        };
                        if s.firmware_update_available {
                            ui.colored_label(egui::Color32::from_rgb(0, 180, 0), "⬆ Update Available!");
                        }
                    });

                    if let Some(ref latest) = s.latest_release {
                        let has_fw_url = s.firmware_current.as_ref()
                            .is_some_and(|(_, variant)| latest.firmware_url_for(*variant).is_some());
                        if has_fw_url {
                            let latest_installed = s.firmware_current.as_ref()
                                .is_some_and(|(version, _)| *version == latest.firmware_version);
                            if s.firmware_update_available || latest_installed {
                                if latest_installed {
                                    ui.label("Firmware is up to date.");
                                }
                                ui.add_space(5.0);
                                ui.horizontal(|ui| {
                                    let label = if latest_installed { "Reinstall Firmware" } else { "Update Firmware" };
                                    if ui.add_enabled(!s.busy(), egui::Button::new(label)).clicked() {
                                        flash_now = true;
                                    }
                                });
                            } else {
                                ui.label("Firmware is up to date.");
                            }
                        } else if let Some((_, variant)) = &s.firmware_current {
                            ui.label(format!("No {} firmware binary in latest release.", updater::board_name(*variant)));
                        } else {
                            ui.label("No firmware binary in latest release.");
                        }
                    }
                });

                // --- Flash Status and Progress ---
                if s.flash_in_progress {
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(5.0);
                    
                    let stage_text = match &s.flash_stage {
                        Some(FlashStage::Downloading) => "Downloading firmware...".to_string(),
                        Some(FlashStage::WaitingForDevice) => "Waiting for device in bootloader mode...".to_string(),
                        Some(FlashStage::Connecting { port }) => format!("Connecting to {}...", port),
                        Some(FlashStage::Erasing) => "Erasing flash...".to_string(),
                        Some(FlashStage::Flashing { percent }) => format!("Flashing firmware... {}%", percent),
                        Some(FlashStage::Verifying) => "Verifying flash...".to_string(),
                        Some(FlashStage::Resetting) => "Resetting ESP32 device...".to_string(),
                        Some(FlashStage::WaitingForReconnect) => "Waiting for device to reconnect...".to_string(),
                        Some(FlashStage::Done) => "Done!".to_string(),
                        Some(FlashStage::Error(err)) => format!("Error: {}", err),
                        None => "Initializing...".to_string(),
                    };

                    ui.label(stage_text);

                    let progress = match &s.flash_stage {
                        Some(FlashStage::Flashing { percent }) => *percent as f32 / 100.0,
                        Some(FlashStage::Verifying | FlashStage::Resetting | FlashStage::WaitingForReconnect | FlashStage::Done) => 1.0,
                        _ => 0.0,
                    };

                    ui.add(egui::ProgressBar::new(progress).show_percentage());
                }

                // --- Error message ---
                if let Some(ref err) = s.error_message {
                    ui.add_space(10.0);
                    ui.colored_label(egui::Color32::from_rgb(220, 0, 0), err);
                }

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(5.0);

                ui.horizontal(|ui| {
                    if ui.add_enabled(!s.checking && !s.busy(), egui::Button::new("Check for Updates")).clicked() {
                        check_now = true;
                    }
                    if s.checking {
                        ui.spinner();
                    }
                });
            });

        }

        if check_now {
            trigger_update_check(state.clone(), ctx.clone());
        }

        if update_bridge_now {
            start_bridge_update(state.clone(), shutdown_flag.clone(), ctx.clone());
        }

        if flash_now {
            start_firmware_update(
                state.clone(),
                status.clone(),
                flash_pause_flag.clone(),
                bootloader_trigger.clone(),
                esp_connected,
                ctx.clone(),
            );
        }
    });

    if !flash_in_progress {
        let mut s = state.lock_or_recover();
        s.show_window = show_win;
    }
}

pub fn trigger_update_check(state: Arc<Mutex<UpdateUiState>>, ctx: egui::Context) {
    {
        let mut s = state.lock_or_recover();
        s.checking = true;
        s.error_message = None;
    }
    ctx.request_repaint();

    thread::spawn(move || {
        match updater::fetch_latest_release() {
            Ok(latest) => {
                let mut s = state.lock_or_recover();
                let fw_version_opt = s.firmware_current.clone();
                let res = updater::check_updates(&s.bridge_current, fw_version_opt.as_ref(), &latest);
                s.latest_release = Some(latest);
                s.bridge_update_available = res.bridge_update_available;
                s.firmware_update_available = res.firmware_update_available;
                s.checking = false;
            }
            Err(e) => {
                let mut s = state.lock_or_recover();
                s.error_message = Some(format!("Failed to fetch release: {}", e));
                s.checking = false;
            }
        }
        ctx.request_repaint();
    });
}

fn start_bridge_update(state: Arc<Mutex<UpdateUiState>>, shutdown_flag: Arc<AtomicBool>, ctx: egui::Context) {
    let (url, sums_url) = {
        let mut s = state.lock_or_recover();
        let Some(latest) = s.latest_release.as_ref().filter(|l| l.version > s.bridge_current) else {
            return;
        };
        let Some(url) = latest.bridge_download_url.clone() else {
            return;
        };
        let sums_url = latest.sha256sums_url.clone();
        s.bridge_update_in_progress = true;
        s.error_message = None;
        (url, sums_url)
    };
    ctx.request_repaint();

    thread::spawn(move || {
        let result = std::env::current_exe()
            .map_err(|e| format!("cannot locate the running executable: {e}"))
            .and_then(|exe| {
                let bytes = updater::download_bridge(&url, sums_url.as_deref())
                    .map_err(|e| format!("download failed: {e}"))?;
                crate::self_update::install(&exe, &bytes)
                    .map_err(|e| format!("cannot replace {} ({e}); is the folder writable?", exe.display()))?;
                Ok(exe)
            });

        match result {
            Ok(exe) => {
                eprintln!("[SelfUpdate] Installed {}; restarting", exe.display());
                crate::self_update::request_restart(exe);
                shutdown_flag.store(true, Ordering::Relaxed);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(msg) => {
                let mut s = state.lock_or_recover();
                s.bridge_update_in_progress = false;
                s.error_message = Some(format!("Bridge update failed: {msg}. You can download it from the release page instead."));
            }
        }
        ctx.request_repaint();
    });
}

fn fail_flash(state: &Arc<Mutex<UpdateUiState>>, ctx: &egui::Context, msg: String, fw_path: Option<&std::path::Path>) {
    if let Some(p) = fw_path {
        let _ = std::fs::remove_file(p);
    }
    let mut s = state.lock_or_recover();
    s.flash_in_progress = false;
    s.flash_stage = Some(FlashStage::Error(msg.clone()));
    s.error_message = Some(msg);
    ctx.request_repaint();
}

fn start_firmware_update(
    state: Arc<Mutex<UpdateUiState>>,
    status: Arc<Mutex<AppStatus>>,
    flash_pause_flag: Arc<AtomicBool>,
    bootloader_trigger: Arc<AtomicBool>,
    esp_connected: bool,
    ctx: egui::Context,
) {
    let latest_release = {
        let s = state.lock_or_recover();
        s.latest_release.clone()
    };

    let variant = { let s = state.lock_or_recover(); s.firmware_current.as_ref().map(|(_, v)| *v) };

    let (firmware_url, sha256sums_url, expected_version) = match (latest_release, variant) {
        (Some(r), Some(v)) => (r.firmware_url_for(v).map(str::to_owned), r.sha256sums_url, Some(r.firmware_version)),
        _ => (None, None, None),
    };

    let (firmware_url, expected_variant) = match (firmware_url, variant) {
        (Some(url), Some(variant)) => (url, variant),
        (_, variant) => {
            let board = variant.map_or("this device", updater::board_name);
            let mut s = state.lock_or_recover();
            s.error_message = Some(format!("No firmware binary for the {board} found in the latest release."));
            return;
        }
    };

    {
        let mut s = state.lock_or_recover();
        s.flash_in_progress = true;
        s.flash_stage = Some(FlashStage::Downloading);
        s.error_message = None;
    }
    ctx.request_repaint();

    let state_clone = state.clone();
    let ctx_clone = ctx.clone();

    thread::spawn(move || {
        // Step 1: Download firmware binary
        let fw_path = match updater::download_firmware(&firmware_url, sha256sums_url.as_deref()) {
            Ok(path) => path,
            Err(e) => {
                fail_flash(&state_clone, &ctx_clone, format!("Download failed: {}", e), None);
                return;
            }
        };

        // Step 2: Trigger bootloader mode (or just proceed if already disconnected)
        // ESP ports present *before* the reset are excluded so only our device can be flashed.
        let exclude_ports = if esp_connected {
            let known = crate::flasher::list_esp_ports();
            bootloader_trigger.store(true, Ordering::Relaxed);

            // Wait for bridge loop to pause
            let start = Instant::now();
            let mut ok = false;
            while start.elapsed().as_secs() < 5 {
                if flash_pause_flag.load(Ordering::Relaxed) {
                    ok = true;
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }

            if !ok {
                // Clear both flags so a late-reacting bridge loop cannot pause itself permanently.
                bootloader_trigger.store(false, Ordering::Relaxed);
                flash_pause_flag.store(false, Ordering::Relaxed);
                fail_flash(&state_clone, &ctx_clone, "Failed to enter bootloader mode (bridge timed out).".to_string(), Some(&fw_path));
                return;
            }
            known
        } else {
            // Not connected via HID, so we assume it might already be in bootloader mode.
            // Directly pause the bridge loop and proceed.
            flash_pause_flag.store(true, Ordering::Relaxed);
            Vec::new()
        };

        {
            let mut device_status = status.lock_or_recover();
            device_status.esp_connected = false;
            device_status.firmware_version = None;
        }

        // Step 3: Flash the firmware
        let state_cb = state_clone.clone();
        let ctx_cb = ctx_clone.clone();
        
        let flash_res = crate::flasher::flash_firmware_esp32(&fw_path, &exclude_ports, move |stage| {
            let mut s = state_cb.lock_or_recover();
            s.flash_stage = Some(stage);
            ctx_cb.request_repaint();
        });
        let _ = std::fs::remove_file(&fw_path);

        let finalization_error = match flash_res {
            Ok(FlashResult::Complete) => None,
            Ok(FlashResult::VerifiedButFinalizationFailed(error)) => Some(error),
            Err(error) => {
                flash_pause_flag.store(false, Ordering::Relaxed);
                fail_flash(&state_clone, &ctx_clone, format!("Flash failed: {error:#}"), None);
                return;
            }
        };

        // Step 4: Resume the bridge loop and confirm the device actually came back via HID.
        {
            let mut s = state_clone.lock_or_recover();
            s.flash_stage = Some(FlashStage::WaitingForReconnect);
        }
        ctx_clone.request_repaint();
        flash_pause_flag.store(false, Ordering::Relaxed);

        let start = Instant::now();
        let mut reconnected = false;
        while start.elapsed() < RECONNECT_TIMEOUT {
            let device_status = status.lock_or_recover();
            if device_status.esp_connected && device_status.firmware_version.is_some_and(|(major, minor, patch, variant)| {
                variant == expected_variant
                    && expected_version.as_ref().is_some_and(|version| *version == Version::new(major.into(), minor.into(), patch.into()))
            }) {
                reconnected = true;
                break;
            }
            drop(device_status);
            thread::sleep(Duration::from_millis(250));
        }

        let mut s = state_clone.lock_or_recover();
        s.flash_in_progress = false;
        s.flash_stage = None;
        if reconnected {
            if let Some(error) = finalization_error {
                eprintln!("[Flasher] Firmware version confirmed after ROM finalization error: {error}");
            }
            s.error_message = None;
        } else {
            s.error_message = Some(match finalization_error {
                Some(error) => format!("Image verified, but ROM finalization failed ({error}) and the expected firmware version did not reconnect. Unplug and re-plug USB, then check the reported version."),
                None => "Flash completed, but the expected firmware version did not reconnect. Please unplug and re-plug USB, then check the reported version.".to_string(),
            });
        }
        drop(s);
        ctx_clone.request_repaint();
    });
}
