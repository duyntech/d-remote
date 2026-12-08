use crate::i18n::Language;
use d_remote_protocol::normalize_device_id;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedDevice {
    pub device_id: String,
    pub alias: String,
    pub last_connected_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientConfig {
    pub device_id: Option<String>,
    pub server_host: String,
    pub signaling_port: u16,
    #[serde(default)]
    pub language: Language,
    /// Optional fixed password for Unattended Access (accepted alongside the session password).
    #[serde(default)]
    pub unattended_password: Option<String>,
    /// Address book / recent connected partners.
    #[serde(default)]
    pub saved_devices: Vec<SavedDevice>,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            device_id: None,
            server_host: "127.0.0.1".to_string(),
            signaling_port: 7443,
            language: Language::Vi,
            unattended_password: None,
            saved_devices: Vec::new(),
        }
    }
}

fn config_path(service_mode: bool) -> Option<PathBuf> {
    if service_mode {
        let base = std::env::var_os("PROGRAMDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        return Some(base.join("d-remote").join("config.json"));
    }
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("d-remote").join("config.json"))
}

impl ClientConfig {
    pub fn load() -> Self {
        Self::load_with_mode(false)
    }

    pub fn load_service() -> Self {
        Self::load_with_mode(true)
    }

    fn load_with_mode(service_mode: bool) -> Self {
        let Some(path) = config_path(service_mode) else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) {
        self.save_with_mode(false);
    }

    pub fn save_service(&self) {
        self.save_with_mode(true);
    }

    fn save_with_mode(&self, service_mode: bool) {
        let Some(path) = config_path(service_mode) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    /// Record or refresh a connected partner in the Address Book.
    pub fn record_recent_device(&mut self, device_id: &str, host_name: &str) {
        let clean_id = normalize_device_id(device_id);
        if clean_id.len() != 9 {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        if let Some(existing) = self
            .saved_devices
            .iter_mut()
            .find(|d| d.device_id == clean_id)
        {
            existing.last_connected_unix = now;
            if existing.alias.is_empty() && !host_name.is_empty() {
                existing.alias = host_name.to_string();
            }
        } else {
            self.saved_devices.insert(
                0,
                SavedDevice {
                    device_id: clean_id,
                    alias: if host_name.is_empty() {
                        "Remote PC".to_string()
                    } else {
                        host_name.to_string()
                    },
                    last_connected_unix: now,
                },
            );
        }
        self.saved_devices
            .sort_by(|a, b| b.last_connected_unix.cmp(&a.last_connected_unix));
        self.saved_devices.truncate(20);
    }

    pub fn remove_saved_device(&mut self, device_id: &str) {
        self.saved_devices.retain(|d| d.device_id != device_id);
    }
}
