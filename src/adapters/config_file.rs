//! Loads `~/.config/voice-assistant/config.toml`. A bundled app does not
//! inherit shell variables, so a file is the only configuration source.

use std::io::ErrorKind;
use std::path::PathBuf;

use crate::core::config::Config;

pub fn path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".config/voice-assistant/config.toml"))
}

pub fn load() -> Result<Config, String> {
    let path = path().ok_or("HOME is not set, so the config file cannot be found.")?;
    let text = std::fs::read_to_string(&path).map_err(|e| match e.kind() {
        ErrorKind::NotFound => format!(
            "No config file. Create {} with endpoint, model and api_key (see the README).",
            path.display()
        ),
        _ => format!("Cannot read {}: {e}.", path.display()),
    })?;
    Config::parse(&text).map_err(|e| format!("Fix {}: {e}.", path.display()))
}
