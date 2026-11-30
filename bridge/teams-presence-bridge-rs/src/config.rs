use std::collections::HashMap;
use std::fs;
use std::path::Path;
use serde::{Deserialize, Serialize};

// Firmware watchdog fires after 60 s without a command; keep pings well below that.
pub const MIN_POLL_INTERVAL_MS: u64 = 100;
pub const MAX_POLL_INTERVAL_MS: u64 = 10_000;
pub const MIN_PING_INTERVAL_MS: u64 = 1_000;
pub const MAX_PING_INTERVAL_MS: u64 = 30_000;
pub const MIN_RAINBOW_SPEED: u8 = 1;
pub const MAX_RAINBOW_SPEED: u8 = 100;

fn default_rainbow_speed() -> u8 {
    50
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default = "default_poll_interval")]
    pub poll_interval_ms: u64,
    #[serde(default = "default_ping_interval")]
    pub ping_interval_ms: u64,
    #[serde(default = "default_brightness")]
    pub brightness: u8,
    #[serde(default = "default_transition")]
    pub transition_duration_ms: u16,
    /// Teams `cloud_context` whose presence drives the lamp; empty = last update from any account.
    #[serde(default)]
    pub presence_cloud_context: String,
    #[serde(default)]
    pub presence_map: HashMap<String, ColorCommand>,
}

fn default_poll_interval() -> u64 {
    5000
}

fn default_ping_interval() -> u64 {
    15000
}

fn default_brightness() -> u8 {
    191 // ~75% of 255
}

fn default_transition() -> u16 {
    500
}

impl Config {
    pub fn clamp_ranges(&mut self) {
        self.poll_interval_ms = self.poll_interval_ms.clamp(MIN_POLL_INTERVAL_MS, MAX_POLL_INTERVAL_MS);
        self.ping_interval_ms = self.ping_interval_ms.clamp(MIN_PING_INTERVAL_MS, MAX_PING_INTERVAL_MS);
        for command in self.presence_map.values_mut() {
            command.rainbow_speed = command.rainbow_speed.clamp(MIN_RAINBOW_SPEED, MAX_RAINBOW_SPEED);
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        use LedMode::*;
        let mut presence_map = HashMap::new();
        presence_map.insert("DoNotDisturb".into(), ColorCommand { command: Solid, r: 200, g: 0, b: 0, rainbow_speed: default_rainbow_speed() });
        presence_map.insert("Away".into(), ColorCommand { command: BreatheSlow, r: 255, g: 120, b: 0, rainbow_speed: default_rainbow_speed() });
        presence_map.insert("Busy".into(), ColorCommand { command: Solid, r: 200, g: 0, b: 0, rainbow_speed: default_rainbow_speed() });
        presence_map.insert("BusyIdle".into(), ColorCommand { command: BreatheSlow, r: 200, g: 0, b: 0, rainbow_speed: default_rainbow_speed() });
        presence_map.insert("BeRightBack".into(), ColorCommand { command: BreatheSlow, r: 255, g: 80, b: 0, rainbow_speed: default_rainbow_speed() });
        presence_map.insert("Unknown".into(), ColorCommand { command: Breathe, r: 80, g: 80, b: 80, rainbow_speed: default_rainbow_speed() });
        presence_map.insert("Available".into(), ColorCommand { command: Solid, r: 0, g: 200, b: 0, rainbow_speed: default_rainbow_speed() });
        presence_map.insert("AvailableIdle".into(), ColorCommand { command: BreatheSlow, r: 255, g: 120, b: 0, rainbow_speed: default_rainbow_speed() });
        presence_map.insert("Offline".into(), ColorCommand { command: Off, r: 0, g: 0, b: 0, rainbow_speed: default_rainbow_speed() });

        Self {
            poll_interval_ms: default_poll_interval(),
            ping_interval_ms: default_ping_interval(),
            brightness: default_brightness(),
            transition_duration_ms: default_transition(),
            presence_cloud_context: String::new(),
            presence_map,
        }
    }
}

/// LED behaviour for a presence state; serialized as the protocol command name.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LedMode {
    Off,
    Solid,
    Breathe,
    BreatheSlow,
    Rainbow,
    RainbowRing,
}

impl LedMode {
    pub const ALL: [LedMode; 6] = [LedMode::Off, LedMode::Solid, LedMode::Breathe, LedMode::BreatheSlow, LedMode::Rainbow, LedMode::RainbowRing];

    pub fn is_rainbow(self) -> bool {
        matches!(self, LedMode::Rainbow | LedMode::RainbowRing)
    }

    pub fn required_firmware(self) -> Option<(u8, u8, u8)> {
        match self {
            LedMode::Rainbow => Some((0, 7, 3)),
            LedMode::RainbowRing => Some((0, 7, 4)),
            _ => None,
        }
    }

    pub fn supported_by_firmware(self, version: Option<(u8, u8, u8, u8)>) -> bool {
        self.required_firmware().is_none_or(|required| {
            version.is_some_and(|(major, minor, patch, _)| (major, minor, patch) >= required)
        })
    }

    /// HID command ID (protocol.md).
    pub fn command_id(self) -> u8 {
        match self {
            LedMode::Off => 0x02,
            LedMode::Solid => 0x03,
            LedMode::Breathe => 0x04,
            LedMode::BreatheSlow => 0x05,
            LedMode::Rainbow => 0x13,
            LedMode::RainbowRing => 0x14,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LedMode::Off => "OFF",
            LedMode::Solid => "SOLID",
            LedMode::Breathe => "BREATHE",
            LedMode::BreatheSlow => "BREATHE_SLOW",
            LedMode::Rainbow => "RAINBOW",
            LedMode::RainbowRing => "RAINBOW_RING",
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct ColorCommand {
    pub command: LedMode,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    #[serde(rename = "rainbowSpeed", default = "default_rainbow_speed")]
    pub rainbow_speed: u8,
}

impl ColorCommand {
    pub fn to_hid_params(&self) -> (u8, u8, u8, u8) {
        if self.command.is_rainbow() {
            (self.command.command_id(), self.rainbow_speed, 0, 0)
        } else {
            (self.command.command_id(), self.r, self.g, self.b)
        }
    }
}

// Methods brightness_command and transition_command were removed as they are unused

pub fn load_config(path: &Path) -> Result<Config, Box<dyn std::error::Error>> {
    let contents = fs::read_to_string(path)?;
    let mut config: Config = serde_json::from_str(&contents)?;
    let default = Config::default();
    for (k, v) in default.presence_map {
        config.presence_map.entry(k).or_insert(v);
    }
    config.clamp_ranges();
    Ok(config)
}

/// Loads `path`, writing defaults when it is missing or empty. An unparsable file is renamed to
/// `<name>.bak` (never deleted) before defaults are written.
pub fn load_or_init(path: &Path) -> Config {
    let is_empty = fs::metadata(path).map(|m| m.len() == 0).unwrap_or(false);
    if !path.exists() || is_empty {
        let default_config = Config::default();
        if let Err(e) = save_config(path, &default_config) {
            eprintln!("Failed to create default config at {}: {}", path.display(), e);
        }
        return default_config;
    }
    match load_config(path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Failed to parse config from {}: {}", path.display(), e);
            let backup_path = path.with_extension("json.bak");
            match fs::rename(path, &backup_path) {
                Ok(_) => eprintln!("Backed up invalid config to {}", backup_path.display()),
                Err(rename_err) => eprintln!("Failed to back up invalid config to {}: {}", backup_path.display(), rename_err),
            }
            let default_config = Config::default();
            if let Err(save_err) = save_config(path, &default_config) {
                eprintln!("Failed to write default config after parse error: {}", save_err);
            }
            default_config
        }
    }
}

/// Writes to a sibling temp file and renames over the target so a crash never leaves a truncated config.
pub fn save_config(path: &Path, config: &Config) -> Result<(), Box<dyn std::error::Error>> {
    let json = serde_json::to_string_pretty(config)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config_includes_all_presence_states() {
        let config = Config::default();
        assert!(config.presence_map.contains_key("Available"));
        assert!(config.presence_map.contains_key("AvailableIdle"));
        assert!(config.presence_map.contains_key("Busy"));
        assert!(config.presence_map.contains_key("BusyIdle"));
        assert!(config.presence_map.contains_key("Away"));
        assert!(config.presence_map.contains_key("BeRightBack"));
        assert!(config.presence_map.contains_key("DoNotDisturb"));
        assert!(config.presence_map.contains_key("Offline"));
        assert!(config.presence_map.contains_key("Unknown"));
    }

    #[test]
    fn test_load_config_merges_missing_defaults() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("partial_config.json");
        // Write a json missing AvailableIdle and BusyIdle
        let partial_json = r#"{
            "pollIntervalMs": 5000,
            "pingIntervalMs": 15000,
            "brightness": 191,
            "transitionDurationMs": 500,
            "presenceMap": {
                "Available": { "command": "SOLID", "r": 0, "g": 200, "b": 0 }
            }
        }"#;
        fs::write(&path, partial_json).unwrap();

        let loaded = load_config(&path).unwrap();
        assert!(loaded.presence_map.contains_key("AvailableIdle"));
        assert!(loaded.presence_map.contains_key("BusyIdle"));
        assert_eq!(loaded.presence_map.get("Available").unwrap().command, LedMode::Solid);
    }

    #[test]
    fn test_load_config_tolerates_missing_fields_and_clamps_ranges() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("minimal_config.json");
        // Legacy "watchdog" key must be ignored, not rejected.
        fs::write(&path, r#"{ "pingIntervalMs": 0, "pollIntervalMs": 999999, "watchdog": { "command": "BREATHE_SLOW", "r": 255, "g": 255, "b": 255 } }"#).unwrap();

        let loaded = load_config(&path).unwrap();
        assert_eq!(loaded.ping_interval_ms, MIN_PING_INTERVAL_MS);
        assert_eq!(loaded.poll_interval_ms, MAX_POLL_INTERVAL_MS);
        assert!(loaded.presence_map.contains_key("Offline"));
    }

    #[test]
    fn test_unknown_led_mode_is_rejected_at_load() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("typo_config.json");
        fs::write(&path, r#"{ "presenceMap": { "Busy": { "command": "BRETHE", "r": 1, "g": 2, "b": 3 } } }"#).unwrap();
        assert!(load_config(&path).is_err());
    }

    #[test]
    fn test_led_mode_round_trips_as_protocol_names() {
        for mode in LedMode::ALL {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, format!("\"{}\"", mode.label()));
            assert_eq!(serde_json::from_str::<LedMode>(&json).unwrap(), mode);
        }
        assert_eq!(LedMode::Off.command_id(), 0x02);
        assert_eq!(LedMode::BreatheSlow.command_id(), 0x05);
    }

    #[test]
    fn rainbow_speed_round_trips_without_losing_legacy_color() {
        let mut command: ColorCommand = serde_json::from_str(
            r#"{ "command": "SOLID", "r": 12, "g": 34, "b": 56 }"#
        ).unwrap();
        assert_eq!(command.rainbow_speed, 50);
        command.command = LedMode::Rainbow;
        command.rainbow_speed = 77;
        assert_eq!(command.to_hid_params(), (0x13, 77, 0, 0));
        let json = serde_json::to_string(&command).unwrap();
        let mut restored: ColorCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.rainbow_speed, 77);
        restored.command = LedMode::Solid;
        assert_eq!(restored.to_hid_params(), (0x03, 12, 34, 56));
    }

    #[test]
    fn rainbow_ring_round_trips_with_shared_speed_and_color() {
        let mut command: ColorCommand = serde_json::from_str(
            r#"{ "command": "RAINBOW", "r": 12, "g": 34, "b": 56, "rainbowSpeed": 77 }"#
        ).unwrap();
        command.command = LedMode::RainbowRing;
        assert_eq!(command.to_hid_params(), (0x14, 77, 0, 0));
        let json = serde_json::to_string(&command).unwrap();
        let mut restored: ColorCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.command, LedMode::RainbowRing);
        assert_eq!(restored.rainbow_speed, 77);
        restored.command = LedMode::Solid;
        assert_eq!(restored.to_hid_params(), (0x03, 12, 34, 56));
    }

    #[test]
    fn loading_config_clamps_rainbow_speed() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("rainbow.json");
        fs::write(&path, r#"{ "presenceMap": {
            "Busy": { "command": "RAINBOW", "r": 1, "g": 2, "b": 3, "rainbowSpeed": 0 },
            "Away": { "command": "RAINBOW", "r": 1, "g": 2, "b": 3, "rainbowSpeed": 255 }
        } }"#).unwrap();
        let config = load_config(&path).unwrap();
        assert_eq!(config.presence_map["Busy"].rainbow_speed, 1);
        assert_eq!(config.presence_map["Away"].rainbow_speed, 100);
    }

    #[test]
    fn test_save_config_is_atomic_and_leaves_no_temp_file() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("config.json");
        save_config(&path, &Config::default()).unwrap();
        assert!(path.exists());
        assert!(!temp_dir.path().join("config.json.tmp").exists());
        load_config(&path).unwrap();
    }

    #[test]
    fn test_load_or_init_backs_up_invalid_config() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("config.portable.json");
        fs::write(&path, "{ broken").unwrap();
        load_or_init(&path);
        assert_eq!(fs::read_to_string(temp_dir.path().join("config.portable.json.bak")).unwrap(), "{ broken");
        load_config(&path).unwrap();
    }
}
