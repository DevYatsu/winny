//! Loads `~/.config/voice-assistant/config.toml`. A bundled app does not
//! inherit shell variables, so a file is the only configuration source.

use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use global_hotkey::hotkey::{Code, HotKey};

use crate::core::config::{Config, SAMPLE};

#[derive(Debug)]
pub struct Settings {
    pub config: Config,
    pub hotkey: HotKey,
    /// Problems that do not stop winny.
    pub warnings: Vec<String>,
}

pub fn path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".config/voice-assistant/config.toml"))
}

pub fn load() -> Result<Settings, String> {
    let path = path().ok_or("HOME is not set, so the config file cannot be found.")?;
    load_from(&path)
}

/// A missing file yields the defaults, and a sample is written in its place.
pub fn load_from(path: &Path) -> Result<Settings, String> {
    let mut warnings = Vec::new();
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            warnings.push(match write_sample(path) {
                Ok(()) => format!("created a sample config at {}", path.display()),
                Err(e) => format!("could not create {}: {e}", path.display()),
            });
            SAMPLE.to_owned()
        }
        Err(e) => return Err(format!("Cannot read {}: {e}.", path.display())),
    };
    let fix = |e: String| format!("Fix {}: {e}.", path.display());
    let config = Config::parse(&text).map_err(fix)?;
    let hotkey = hotkey(&config.hotkey).map_err(fix)?;
    let readable_by_others = fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o044 != 0);
    if !config.api_key.is_empty() && readable_by_others {
        warnings.push(format!(
            "other users can read the API key. Run: chmod 600 {}",
            path.display()
        ));
    }
    Ok(Settings {
        config,
        hotkey,
        warnings,
    })
}

fn write_sample(path: &Path) -> std::io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(SAMPLE.as_bytes())
}

fn hotkey(text: &str) -> Result<HotKey, String> {
    let key: HotKey = text
        .parse()
        .map_err(|_| "`hotkey` is not a key combination such as option+a".to_owned())?;
    // A global key without a modifier would swallow ordinary typing.
    if key.mods.is_empty() {
        return Err("`hotkey` needs a modifier such as option or command".into());
    }
    if key.key == Code::Escape {
        return Err("`hotkey` cannot use Esc, which cancels".into());
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("winny-config-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        directory.join("config.toml")
    }

    #[test]
    fn a_missing_file_yields_defaults_and_a_private_sample() {
        let path = scratch("missing");
        let settings = load_from(&path).unwrap();
        assert_eq!(settings.config, Config::default());
        assert_eq!(fs::read_to_string(&path).unwrap(), SAMPLE);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(load_from(&path).unwrap().warnings.is_empty());
    }

    #[test]
    fn a_readable_key_is_warned_about() {
        let path = scratch("readable");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "api_key='k'").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_from(&path).unwrap().warnings[0].contains("chmod 600"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(load_from(&path).unwrap().warnings.is_empty());
    }

    #[test]
    fn hotkeys_are_validated() {
        assert!(hotkey("option+a").is_ok());
        assert!(hotkey("cmd+shift+space").is_ok());
        for bad in ["a", "option+escape", "hyper+a", "option+"] {
            assert!(hotkey(bad).unwrap_err().contains("`hotkey`"), "{bad}");
        }
    }
}
