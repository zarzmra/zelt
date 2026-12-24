//! User configuration, stored as a JSON file in the app config directory.
//! There is no settings GUI in v1: the file is edited by hand.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const CONFIG_FILE: &str = "user.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UserConfig {
    /// Hide the launcher window when it loses focus.
    pub hide_on_blur: bool,
    /// Keep recently copied text in memory, shown by typing `clip` or `cb`.
    pub clipboard_history: bool,
    /// Plugin ids the user has explicitly allowed to run with `sandbox: "none"`.
    pub confirmed_unsandboxed_plugins: Vec<String>,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            hide_on_blur: true,
            clipboard_history: true,
            confirmed_unsandboxed_plugins: Vec::new(),
        }
    }
}

/// Path of the config file inside `dir`.
pub fn config_path(dir: &Path) -> PathBuf {
    dir.join(CONFIG_FILE)
}

/// Loads the config from `dir`. A missing file yields the defaults; an
/// unreadable or malformed file is reported on stderr and also yields the
/// defaults, so a typo can never prevent the launcher from starting.
pub fn load(dir: Option<&Path>) -> UserConfig {
    let Some(dir) = dir else {
        return UserConfig::default();
    };
    let path = config_path(dir);
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
            eprintln!("[config] ignoring malformed {}: {err}", path.display());
            UserConfig::default()
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => UserConfig::default(),
        Err(err) => {
            eprintln!("[config] cannot read {}: {err}", path.display());
            UserConfig::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_file_keeps_defaults() {
        let config: UserConfig = serde_json::from_str(r#"{"hide_on_blur": false}"#).unwrap();
        assert!(!config.hide_on_blur);
        assert!(config.confirmed_unsandboxed_plugins.is_empty());
    }

    #[test]
    fn missing_dir_yields_defaults() {
        assert!(load(None).hide_on_blur);
    }
}
