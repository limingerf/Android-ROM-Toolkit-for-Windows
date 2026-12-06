use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSettings {
    pub theme: String,
    pub backend: String,
    pub windows_tools_dir: String,
    pub last_project_dir: String,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            theme: "light".to_string(),
            backend: "native".to_string(),
            windows_tools_dir: String::new(),
            last_project_dir: String::new(),
        }
    }
}

pub fn load_settings_resilient(path: &Path) -> (UiSettings, Option<String>) {
    let Ok(raw) = fs::read_to_string(path) else {
        return (UiSettings::default(), None);
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
        return (
            UiSettings::default(),
            Some("配置文件损坏或非对象 JSON，已回退默认设置".to_string()),
        );
    };

    let mut cfg = UiSettings::default();
    if let Some(s) = map.get("theme").and_then(|v| v.as_str()) {
        if s.eq_ignore_ascii_case("dark") || s.eq_ignore_ascii_case("light") {
            cfg.theme = s.to_ascii_lowercase();
        }
    }
    if let Some(s) = map.get("backend").and_then(|v| v.as_str()) {
        if s.eq_ignore_ascii_case("wsl") || s.eq_ignore_ascii_case("native") {
            cfg.backend = s.to_ascii_lowercase();
        }
    }
    if let Some(s) = map.get("windows_tools_dir").and_then(|v| v.as_str()) {
        cfg.windows_tools_dir = s.to_string();
    }
    if let Some(s) = map.get("last_project_dir").and_then(|v| v.as_str()) {
        cfg.last_project_dir = s.to_string();
    }
    (cfg, None)
}

pub fn save_settings(path: &Path, settings: &UiSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(settings).unwrap_or_else(|_| "{}".to_string());
    fs::write(&tmp, json)?;
    fs::rename(tmp, path)
}
