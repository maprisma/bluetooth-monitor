use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub adapters: Vec<AdapterInfo>,
    pub receivers: Vec<ReceiverInfo>,
    pub devices: Vec<DeviceInfo>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AdapterInfo {
    pub name: String,
    pub status: String,
    pub manufacturer: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ReceiverInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    /// "mouse", "keyboard", "headset", "controller", "speaker", "other"
    pub kind: String,
    /// "Bluetooth" or receiver kind
    pub transport: String,
    pub connected: bool,
    pub battery: Option<u8>,
    pub address: Option<String>,
    pub manufacturer: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub language: String,
    pub low_battery: u8,
    pub critical_battery: u8,
    pub refresh_interval: u64,
    pub skin: String,
    pub show_disconnected: bool,
    pub hidden_ids: HashSet<String>,
    #[serde(default = "default_true")]
    pub permanent_tray: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: "system".to_string(),
            low_battery: 20,
            critical_battery: 10,
            refresh_interval: 15,
            skin: "native".to_string(),
            show_disconnected: true,
            hidden_ids: HashSet::new(),
            permanent_tray: true,
        }
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("maprisma-bluetooth-monitor").join("config.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw).unwrap_or_default().sanitized()
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = Self::path() else {
            return Err("config directory unavailable".to_string());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let data = serde_json::to_string_pretty(&self.clone().sanitized())
            .map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, data).map_err(|e| e.to_string())?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    pub fn sanitized(mut self) -> Self {
        self.refresh_interval = self.refresh_interval.clamp(2, 300);
        self.low_battery = self.low_battery.clamp(5, 50);
        self.critical_battery = self.critical_battery.clamp(3, self.low_battery.saturating_sub(1).max(3));
        self
    }
}

pub fn infer_device_kind(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.contains("mouse") || n.contains("mx master") || n.contains("mx anywhere") || n.contains("trackball") || n.contains("trackpad") || n.contains("g pro") || n.contains("deathadder") || n.contains("viper") || n.contains("basilisk") {
        "mouse"
    } else if n.contains("keyboard") || n.contains("tastatur") || n.contains("mx keys") || n.contains("keychron") || n.contains("numpad") {
        "keyboard"
    } else if n.contains("headset") || n.contains("headphone") || n.contains("airpod") || n.contains("buds") || n.contains("earbud") || n.contains("wh-1000") || n.contains("wf-1000") || n.contains("qc ") || n.contains("quietcomfort") || n.contains("jabra") || n.contains("arctis") || n.contains("momentum") || n.contains("hands-free") {
        "headset"
    } else if n.contains("speaker") || n.contains("lautsprecher") || n.contains("soundlink") || n.contains("jbl") || n.contains("flip") || n.contains("charge") || n.contains("boom") || n.contains("sonos") {
        "speaker"
    } else if n.contains("controller") || n.contains("gamepad") || n.contains("xbox") || n.contains("dualsense") || n.contains("dualshock") || n.contains("joy-con") || n.contains("8bitdo") {
        "controller"
    } else {
        "other"
    }
}

pub fn format_mac(raw: &str) -> Option<String> {
    let hex: String = raw.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 12 {
        return None;
    }
    let upper = hex.to_ascii_uppercase();
    Some(format!(
        "{}:{}:{}:{}:{}:{}",
        &upper[0..2],
        &upper[2..4],
        &upper[4..6],
        &upper[6..8],
        &upper[8..10],
        &upper[10..12]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_device_kinds_and_macs() {
        assert_eq!(infer_device_kind("MX Master 3S"), "mouse");
        assert_eq!(infer_device_kind("Keychron K2"), "keyboard");
        assert_eq!(infer_device_kind("AirPods Pro"), "headset");
        assert_eq!(infer_device_kind("Xbox Wireless Controller"), "controller");
        assert_eq!(format_mac("aabbccddeeff").as_deref(), Some("AA:BB:CC:DD:EE:FF"));
    }
}
