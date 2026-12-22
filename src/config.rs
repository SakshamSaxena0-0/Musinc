//! Settings saved to %APPDATA%\Musinc\config.json.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::sync::{Direction, MatchMode};

pub fn app_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Musinc")
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub pc_folder: String,
    /// Folder on the phone when connected with adb (USB / Wi-Fi debugging).
    pub phone_folder: String,
    /// Folder on the phone in File transfer mode, e.g. "/Internal shared storage/Music".
    /// Empty = pick "<first storage>/Music" automatically.
    pub mtp_folder: String,
    pub device: String,
    pub wifi_address: String,
    pub audio_only: bool,
    pub match_mode: MatchMode,
    pub direction: Direction,
    /// Delete on one side what was deleted on the other since the last sync.
    pub sync_deletions: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            pc_folder: String::new(),
            phone_folder: "/sdcard/Music".into(),
            mtp_folder: String::new(),
            device: String::new(),
            wifi_address: String::new(),
            audio_only: true,
            match_mode: MatchMode::Path,
            direction: Direction::Both,
            sync_deletions: false,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        std::fs::read_to_string(app_dir().join("config.json"))
            .ok()
            .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let dir = app_dir();
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let tmp = dir.join("config.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, dir.join("config.json"));
            }
        }
    }
}
