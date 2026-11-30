#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod config;
mod hid;
mod storage;
mod teams;
mod ui;
mod updater;
mod flasher;
mod update_ui;
mod self_update;

use std::sync::{Arc, Mutex, MutexGuard};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use config::Config;
use hid::HidManager;
use teams::TeamsClient;
use eframe::egui;

// HID open/reconnect attempts are spaced out; the USB enumeration itself is cheap but noisy.
const HID_RETRY_INTERVAL: Duration = Duration::from_secs(5);

// After a self-update the previous instance may still be shutting down and holding its locks.
const POST_UPDATE_LOCK_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Default, PartialEq, Debug)]
pub struct AppStatus {
    pub esp_connected: bool,
    pub teams_parsing: bool,
    /// Teams accounts (cloud contexts) seen in the log, for the account selector.
    pub teams_cloud_contexts: Vec<String>,
    pub firmware_version: Option<(u8, u8, u8, u8)>,
    pub update_available: bool,
}

/// Mutex lock that recovers from poisoning instead of propagating a panic across threads.
pub trait LockOrRecover<T> {
    fn lock_or_recover(&self) -> MutexGuard<'_, T>;
}

impl<T> LockOrRecover<T> for Mutex<T> {
    fn lock_or_recover(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn main() -> eframe::Result<()> {
    let post_update = std::env::args().any(|a| a == self_update::POST_UPDATE_ARG);
    let lock_deadline = Instant::now() + if post_update { POST_UPDATE_LOCK_WAIT } else { Duration::ZERO };
    // Held for the whole process; dropping it releases the single-instance locks.
    let storage = loop {
        match storage::resolve(&storage::exe_dir(), storage::appdata_dir().as_deref()) {
            Err(storage::StorageError::AlreadyRunning { .. }) if Instant::now() < lock_deadline => {
                thread::sleep(Duration::from_millis(250));
            }
            result => break result,
        }
    };
    let storage = match storage {
        Ok(s) => s,
        Err(e @ storage::StorageError::AlreadyRunning { .. }) => {
            eprintln!("[Bridge] Another instance of Teams Presence Bridge is ALREADY running in the background/system tray! ({})", e);
            eprintln!("[Bridge] To reopen the settings window, click the Teams icon in your Windows System Tray (bottom right near clock).");
            return Ok(());
        }
        Err(e) => {
            eprintln!("[Bridge] {}. Cannot start without a writable lock location.", e);
            return Ok(());
        }
    };
    eprintln!(
        "[Bridge] Storage: {:?} mode, config {} (migration: {:?})",
        storage.mode,
        storage.config_path.display(),
        storage.migration
    );
    if let Ok(exe) = std::env::current_exe() {
        thread::spawn(move || self_update::cleanup_leftovers(&exe));
    }
    let config_path = storage.config_path.clone();
    let config = config::load_or_init(&config_path);

    let shared_config = Arc::new(Mutex::new(config));
    let background_config = shared_config.clone();
    
    let app_status = Arc::new(Mutex::new(AppStatus::default()));
    let background_status = app_status.clone();

    let calibration_state = Arc::new(Mutex::new(hid::CalibrationState::default()));
    let background_calibration = calibration_state.clone();
    let app_calibration = calibration_state.clone();
    
    let shared_ctx: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let background_ctx = shared_ctx.clone();

    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let background_shutdown = shutdown_flag.clone();

    let flash_pause_flag = Arc::new(AtomicBool::new(false));
    let background_flash_pause = flash_pause_flag.clone();
    let app_flash_pause = flash_pause_flag.clone();

    let bootloader_trigger = Arc::new(AtomicBool::new(false));
    let background_bootloader_trigger = bootloader_trigger.clone();
    let app_bootloader_trigger = bootloader_trigger.clone();

    let update_ui_state = Arc::new(Mutex::new(update_ui::UpdateUiState::new(
        semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap(),
    )));
    let app_update_ui_state = update_ui_state.clone();

    // Spawn background bridge thread; a panic inside the loop is logged and the loop restarted
    let bridge_thread = thread::spawn(move || {
        loop {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_bridge_loop(
                    background_config.clone(),
                    background_status.clone(),
                    background_calibration.clone(),
                    background_ctx.clone(),
                    background_shutdown.clone(),
                    background_flash_pause.clone(),
                    background_bootloader_trigger.clone(),
                );
            }));
            match result {
                Ok(()) => break,
                Err(_) => {
                    eprintln!("[Bridge] Bridge loop panicked; restarting in 1 s");
                    thread::sleep(Duration::from_secs(1));
                }
            }
        }
    });

    // Spawn background update check on startup
    let startup_update_state = update_ui_state.clone();
    let startup_status = app_status.clone();
    let startup_ctx = shared_ctx.clone();
    thread::spawn(move || {
        // Wait up to 10 seconds for the egui Context to be initialized
        let mut egui_ctx = None;
        for _ in 0..100 {
            if let Some(c) = startup_ctx.lock_or_recover().as_ref() {
                egui_ctx = Some(c.clone());
                break;
            }
            thread::sleep(std::time::Duration::from_millis(100));
        }

        // Run the update check
        if let Ok(latest) = updater::fetch_latest_release() {
            let mut s = startup_update_state.lock_or_recover();
            let fw_version_opt = s.firmware_current.clone();
            let res = updater::check_updates(&s.bridge_current, fw_version_opt.as_ref(), &latest);
            s.latest_release = Some(latest);
            s.bridge_update_available = res.bridge_update_available;
            s.firmware_update_available = res.firmware_update_available;
            
            startup_status.lock_or_recover().update_available = res.bridge_update_available || res.firmware_update_available;

            if let Some(c) = egui_ctx {
                c.request_repaint();
            }
        }
    });

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_visible(false) // Start hidden
            .with_taskbar(false) // Hide from taskbar when hidden
            .with_inner_size([420.0, 600.0])
            .with_min_inner_size([360.0, 300.0])
            .with_title("Teams Presence Bridge Settings"),
        ..Default::default()
    };

    // Run the eframe app
    let app_shutdown = shutdown_flag.clone();
    let ui_result = eframe::run_native(
        "Teams Presence Bridge Settings",
        options,
        Box::new(move |cc| {
            *shared_ctx.lock_or_recover() = Some(cc.egui_ctx.clone());
            Ok(Box::new(ui::TeamsBridgeApp::new(
                cc,
                shared_config,
                app_calibration,
                app_status,
                config_path,
                app_shutdown,
                app_flash_pause,
                app_bootloader_trigger,
                app_update_ui_state,
            )))
        }),
    );

    // Let the bridge loop observe the shutdown and send CMD_OFF before the process exits.
    shutdown_flag.store(true, Ordering::Relaxed);
    if bridge_thread.join().is_err() {
        eprintln!("[Bridge] Bridge thread panicked during shutdown");
    }
    // The updated exe must find the single-instance locks free.
    drop(storage);
    self_update::restart_if_requested();
    ui_result
}

pub fn create_dummy_icon() -> tray_icon::Icon {
    let width = 32;
    let height = 32;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        rgba.extend_from_slice(&[0, 120, 215, 255]); // Teams Blue
    }
    tray_icon::Icon::from_rgba(rgba, width, height).unwrap()
}

fn presence_command(
    config: &Config,
    presence: &str,
    firmware_version: Option<(u8, u8, u8, u8)>,
) -> Option<((u8, u8, u8, u8), bool)> {
    let command = config.presence_map.get(presence).or_else(|| config.presence_map.get("Unknown"))?;
    let unsupported_rainbow = !command.command.supported_by_firmware(firmware_version);
    let params = if unsupported_rainbow {
        (config::LedMode::Off.command_id(), 0, 0, 0)
    } else {
        command.to_hid_params()
    };
    Some((params, unsupported_rainbow))
}

fn run_bridge_loop(
    config: Arc<Mutex<Config>>,
    status: Arc<Mutex<AppStatus>>,
    calibration: Arc<Mutex<hid::CalibrationState>>,
    ctx: Arc<Mutex<Option<egui::Context>>>,
    shutdown_flag: Arc<AtomicBool>,
    flash_pause_flag: Arc<AtomicBool>,
    bootloader_trigger: Arc<AtomicBool>,
) {
    let mut hid_manager: Option<HidManager> = None;
    let mut last_hid_init_attempt = Instant::now() - HID_RETRY_INTERVAL;
    let mut teams_client = TeamsClient::new();
    
    let mut previous_presence: Option<String> = None;
    let mut last_sent_presence_command: Option<(u8, u8, u8, u8)> = None;
    let mut last_ping_time = Instant::now();
    let mut last_poll_time = Instant::now();
    let mut last_sent_brightness: Option<u8> = None; // Track to detect live slider changes
    let mut last_sent_transition: Option<u16> = None; // Track to detect live slider changes
    let mut teams_parsing = false;

    loop {
        let now = Instant::now();

        if shutdown_flag.load(Ordering::Relaxed) {
            if let Some(h) = hid_manager.as_mut() {
                h.send_color_command(0x02, 0, 0, 0); // CMD_OFF
            }
            break;
        }

        let hid_connected = hid_manager.as_ref().is_some_and(|h| h.is_connected());
        if !hid_connected && now.duration_since(last_hid_init_attempt) >= HID_RETRY_INTERVAL {
            last_hid_init_attempt = now;
            // The HidApi handle is created once; only the device open is retried.
            if hid_manager.is_none() {
                match HidManager::new() {
                    Ok(manager) => hid_manager = Some(manager),
                    Err(e) => eprintln!("[Bridge] HID init failed, will retry: {}", e),
                }
            }
            if let Some(manager) = hid_manager.as_mut()
                && manager.connect()
            {
                let device_calibration = manager.query_calibration().map(hid::CalibrationProfile::normalized);
                let device_led_count = manager.query_led_count();
                let device_led_type = manager.query_led_type();
                {
                    let mut state = calibration.lock_or_recover();
                    state.connected = true;
                    state.supported = Some(device_calibration.is_some());
                    if let Some(profile) = device_calibration {
                        state.profile = profile;
                    }
                    state.preview_pending = false;
                    state.save_pending = false;
                    state.test_pending = false;
                    state.cancel_pending = false;
                    state.led_count.supported = Some(device_led_count.is_some());
                    if let Some(info) = device_led_count {
                        state.led_count.apply(info);
                    }
                    state.led_count.clear_pending();
                    state.led_type.supported = Some(device_led_type.is_some());
                    if let Some(info) = device_led_type {
                        state.led_type.apply(info);
                    }
                    state.led_type.clear_pending();
                }
                let c = config.lock_or_recover();
                manager.send_brightness(c.brightness);
                last_sent_brightness = Some(c.brightness);
                std::thread::sleep(std::time::Duration::from_millis(10));
                
                manager.send_transition(c.transition_duration_ms);
                last_sent_transition = Some(c.transition_duration_ms);
                std::thread::sleep(std::time::Duration::from_millis(10));
                
                previous_presence = None; // Force re-send of presence color
                last_sent_presence_command = None;
            }
        }

        // Pause during firmware flash
        if flash_pause_flag.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(100));
            continue;
        }

        // Check if we need to put the device into bootloader mode
        if bootloader_trigger.load(Ordering::Relaxed) {
            if hid_manager.as_ref().is_some_and(|h| h.is_connected()) {
                eprintln!("[Bridge] Entering bootloader mode as requested...");
                if let Some(h) = hid_manager.as_mut() {
                    h.enter_bootloader();
                }
            }
            bootloader_trigger.store(false, Ordering::Relaxed);
            flash_pause_flag.store(true, Ordering::Relaxed);
            previous_presence = None; // Force re-send on reconnect
            thread::sleep(Duration::from_millis(100));
            continue;
        }

        let (poll_interval, ping_interval, brightness, transition_duration_ms) = {
            let c = config.lock_or_recover();
            teams_client.set_cloud_filter(&c.presence_cloud_context);
            (c.poll_interval_ms, c.ping_interval_ms, c.brightness, c.transition_duration_ms)
        };

        // 1. Slow tick: Teams polling and version query
        if now.duration_since(last_poll_time).as_millis() as u64 >= poll_interval {
            last_poll_time = now;

            // Query version if we are connected but don't have it yet
            if let Some(h) = hid_manager.as_mut()
                && h.is_connected() {
                    let has_version = status.lock_or_recover().firmware_version.is_some();
                    if !has_version
                        && let Some(ver) = h.query_firmware_version() {
                            eprintln!("[Bridge] Queried firmware version: v{}.{}.{} (variant: {})", ver.0, ver.1, ver.2, ver.3);
                            status.lock_or_recover().firmware_version = Some(ver);
                            if let Some(ctx) = ctx.lock_or_recover().as_ref() {
                                ctx.request_repaint();
                            }
                        }
                }

            let presence = teams_client.get_presence();
            teams_parsing = teams_client.has_valid_log();
            if let Some(p) = &presence {
                if presence != previous_presence {
                    eprintln!("[Bridge] Presence changed to: {}", p);
                }
                let version = status.lock_or_recover().firmware_version;
                let command = presence_command(&config.lock_or_recover(), p, version);
                if let (Some(h), Some((cmd_params, unsupported_rainbow))) = (hid_manager.as_mut(), command)
                    && h.is_connected()
                    && (presence != previous_presence || last_sent_presence_command != Some(cmd_params))
                {
                    if unsupported_rainbow {
                        eprintln!("[Bridge] Selected rainbow mode requires newer firmware; turning LEDs off until firmware support is verified");
                    } else {
                        eprintln!("[Bridge] Sending HID presence command: {:?}", cmd_params);
                    }
                    h.send_color_command(cmd_params.0, cmd_params.1, cmd_params.2, cmd_params.3);
                    last_ping_time = Instant::now(); // Presence command proves host is alive
                    if h.is_connected() {
                        last_sent_presence_command = Some(cmd_params);
                    }
                } else if command.is_none() && presence != previous_presence {
                    eprintln!("[Bridge] Unknown presence '{}' and no 'Unknown' mapping found; leaving LEDs unchanged", p);
                }
            } else if presence != previous_presence {
                eprintln!("[Bridge] Presence changed to: None (Teams not running or no status detected)");
            }

            previous_presence = presence;
        }

        // 2. Fast tick updates: Live brightness update from UI
        if let Some(h) = hid_manager.as_mut()
            && h.is_connected() {
                if last_sent_brightness != Some(brightness) {
                    h.send_brightness(brightness);
                    last_sent_brightness = Some(brightness);
                }
                if last_sent_transition != Some(transition_duration_ms) {
                    h.send_transition(transition_duration_ms);
                    last_sent_transition = Some(transition_duration_ms);
                }
            }

        // 3. Ping tick
        if let Some(h) = hid_manager.as_mut()
            && h.is_connected() && now.duration_since(last_ping_time).as_millis() as u64 >= ping_interval {
                h.send_ping();
                last_ping_time = Instant::now();
            }

        // 4. Update UI Status
        let connected = hid_manager.as_ref().is_some_and(|h| h.is_connected());
        if !connected {
            let mut state = calibration.lock_or_recover();
            if state.connected {
                state.connected = false;
                state.supported = None;
                state.led_count.supported = None;
                state.led_type.supported = None;
            }
        }

        let mut status_changed = false;
        {
            let mut s = status.lock_or_recover();
            if s.esp_connected != connected || s.teams_parsing != teams_parsing {
                s.esp_connected = connected;
                s.teams_parsing = teams_parsing;
                if !connected {
                    s.firmware_version = None;
                }
                status_changed = true;
            }
            if s.teams_cloud_contexts != teams_client.cloud_contexts() {
                s.teams_cloud_contexts = teams_client.cloud_contexts();
                status_changed = true;
            }
        }

        let calibration_actions = {
            let mut state = calibration.lock_or_recover();
            if state.connected && state.supported == Some(true) {
                let actions = (state.preview_pending, state.save_pending, state.test_pending, state.cancel_pending, state.profile, state.test_pattern);
                state.preview_pending = false;
                state.save_pending = false;
                state.test_pending = false;
                state.cancel_pending = false;
                actions
            } else {
                (false, false, false, false, state.profile, state.test_pattern)
            }
        };
        if let Some(h) = hid_manager.as_mut()
            && h.is_connected() {
                let (preview, save, test, cancel, profile, pattern) = calibration_actions;
                if cancel {
                    h.cancel_calibration_test();
                    // Re-read the persisted profile so the sliders reflect what the device reverted to.
                    if let Some(device_profile) = h.query_calibration() {
                        calibration.lock_or_recover().profile = device_profile.normalized();
                    }
                } else {
                    if preview {
                        h.preview_calibration(profile);
                    }
                    if save {
                        h.save_calibration();
                    }
                    if test {
                        h.start_calibration_test(pattern);
                    }
                }
            }

        let led_count_actions = {
            let mut state = calibration.lock_or_recover();
            if state.connected && state.led_count.supported == Some(true) {
                let snapshot = state.led_count;
                state.led_count.clear_pending();
                Some(snapshot)
            } else {
                None
            }
        };
        if let (Some(h), Some(led)) = (hid_manager.as_mut(), led_count_actions)
            && h.is_connected() {
                if led.cancel_pending {
                    h.set_led_count(led.saved, false);
                } else {
                    if led.preview_pending && !led.save_pending {
                        h.set_led_count(led.count, false);
                    }
                    if led.save_pending {
                        h.set_led_count(led.count, true);
                    }
                }
                if led.cancel_pending || led.save_pending {
                    // Re-read so the UI shows what the device actually holds.
                    if let Some(info) = h.query_led_count() {
                        calibration.lock_or_recover().led_count.apply(info);
                    }
                }
            }

        let led_type_actions = {
            let mut state = calibration.lock_or_recover();
            if state.connected && state.led_type.supported == Some(true) {
                let snapshot = state.led_type;
                state.led_type.clear_pending();
                Some(snapshot)
            } else {
                None
            }
        };
        if let (Some(h), Some(led)) = (hid_manager.as_mut(), led_type_actions)
            && h.is_connected() {
                if led.cancel_pending {
                    h.set_led_type(led.saved, false);
                } else {
                    if led.preview_pending && !led.save_pending {
                        h.set_led_type(led.selected, false);
                    }
                    if led.save_pending {
                        h.set_led_type(led.selected, true);
                    }
                }
                if (led.cancel_pending || led.save_pending)
                    && let Some(info) = h.query_led_type() {
                        calibration.lock_or_recover().led_type.apply(info);
                    }
            }
        if status_changed
            && let Some(ctx) = ctx.lock_or_recover().as_ref() {
                ctx.request_repaint();
            }

        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod presence_tests {
    use super::*;

    #[test]
    fn rainbow_mapping_checks_firmware_and_reflects_saved_speed() {
        let mut config = Config::default();
        let command = config.presence_map.get_mut("Available").unwrap();
        command.command = config::LedMode::Rainbow;
        command.rainbow_speed = 1;
        assert_eq!(presence_command(&config, "Available", None), Some(((0x02, 0, 0, 0), true)));
        assert_eq!(presence_command(&config, "Available", Some((0, 7, 2, 1))), Some(((0x02, 0, 0, 0), true)));
        assert_eq!(presence_command(&config, "Available", Some((0, 7, 3, 1))), Some(((0x13, 1, 0, 0), false)));
        config.presence_map.get_mut("Available").unwrap().rainbow_speed = 100;
        assert_eq!(presence_command(&config, "Available", Some((0, 8, 0, 2))), Some(((0x13, 100, 0, 0), false)));
    }

    #[test]
    fn unknown_presence_uses_its_mapping_and_other_modes_work_on_old_firmware() {
        let mut config = Config::default();
        let unknown = config.presence_map.get_mut("Unknown").unwrap();
        unknown.command = config::LedMode::Rainbow;
        unknown.rainbow_speed = 42;
        assert_eq!(presence_command(&config, "Unrecognized", Some((0, 7, 3, 1))), Some(((0x13, 42, 0, 0), false)));
        assert_eq!(presence_command(&config, "Busy", Some((0, 7, 2, 1))), Some(((0x03, 200, 0, 0), false)));
    }

    #[test]
    fn rainbow_ring_requires_its_own_firmware_version() {
        let mut config = Config::default();
        let command = config.presence_map.get_mut("Busy").unwrap();
        command.command = config::LedMode::RainbowRing;
        command.rainbow_speed = 75;
        assert_eq!(presence_command(&config, "Busy", None), Some(((0x02, 0, 0, 0), true)));
        assert_eq!(presence_command(&config, "Busy", Some((0, 7, 3, 2))), Some(((0x02, 0, 0, 0), true)));
        assert_eq!(presence_command(&config, "Busy", Some((0, 7, 4, 2))), Some(((0x14, 75, 0, 0), false)));
        config.presence_map.get_mut("Busy").unwrap().command = config::LedMode::Rainbow;
        assert_eq!(presence_command(&config, "Busy", Some((0, 7, 3, 2))), Some(((0x13, 75, 0, 0), false)));
    }
}
