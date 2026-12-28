//! %APPDATA%\Island\settings.json

use serde_json::{Value, json};

#[derive(Default)]
pub struct Settings {
    pub keep_screen_on: bool,
    /// "off", "on" or "until"
    pub awake: String,
    /// Unix seconds, for "until".
    pub awake_until: u64,
    pub awake_preset: u32,
}

fn path() -> std::path::PathBuf {
    island::paths::data_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        let v: Value = std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        Settings {
            keep_screen_on: v["keep_screen_on"].as_bool().unwrap_or(false),
            awake: v["awake"].as_str().unwrap_or("off").to_string(),
            awake_until: v["awake_until"].as_u64().unwrap_or(0),
            awake_preset: v["awake_preset"].as_u64().unwrap_or(0) as u32,
        }
    }

    pub fn save(&self) {
        let v = json!({
            "keep_screen_on": self.keep_screen_on,
            "awake": self.awake,
            "awake_until": self.awake_until,
            "awake_preset": self.awake_preset,
        });
        let _ = std::fs::create_dir_all(island::paths::data_dir());
        let _ = std::fs::write(path(), serde_json::to_string_pretty(&v).unwrap_or_default());
    }
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
