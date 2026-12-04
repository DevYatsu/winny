//! Loads `~/.config/winny/config.toml`. A bundled app does not
//! inherit shell variables, so a file is the only configuration source.

use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use global_hotkey::hotkey::{Code, HotKey};

use crate::core::config::{ApiKey, Config, SAMPLE};
use crate::core::secrets::SecretStore;
use crate::core::settings::{self, Form};

#[derive(Debug)]
pub struct Settings {
    pub config: Config,
    pub hotkey: HotKey,
    /// Problems that do not stop winny.
    pub warnings: Vec<String>,
}

pub fn path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config/winny/config.toml"))
}

pub fn load(secrets: &dyn SecretStore) -> Result<Settings, String> {
    let path = path().ok_or("HOME is not set, so the config file cannot be found.")?;
    load_from(&path, secrets)
}

/// A missing file yields the defaults, and a sample is written in its place.
pub fn load_from(path: &Path, secrets: &dyn SecretStore) -> Result<Settings, String> {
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
    let mut config = Config::parse(&text).map_err(fix)?;
    let hotkey = hotkey(&config.hotkey).map_err(fix)?;
    let account = config.key_account();
    if config.api_key.is_empty() {
        config.api_key = secrets
            .read(&account)
            .map_err(|e| format!("Cannot read the API key from the Keychain: {e}."))?
            .unwrap_or_default();
    } else {
        // A key typed into the file is moved to secure storage.
        match migrate(path, &text, &account, &config.api_key, secrets) {
            Ok(()) => warnings.push(format!(
                "moved the API key for {account} from {} to the Keychain",
                path.display()
            )),
            Err(e) => warnings.push(format!("the API key is still in {}: {e}", path.display())),
        }
    }
    Ok(Settings {
        config,
        hotkey,
        warnings,
    })
}

/// Writes the settings window's values, and a new key if one was typed.
pub fn save(form: &Form, key: Option<&ApiKey>, secrets: &dyn SecretStore) -> Result<(), String> {
    let path = path().ok_or("HOME is not set, so the config file cannot be found.")?;
    save_to(&path, form, key, secrets)
}

/// Nothing changes unless the result is a valid config.
pub fn save_to(
    path: &Path,
    form: &Form,
    key: Option<&ApiKey>,
    secrets: &dyn SecretStore,
) -> Result<(), String> {
    // Loading first moves a key still in the file to the secret store.
    load_from(path, secrets)?;
    let cannot = |e: std::io::Error| format!("Cannot update {}: {e}.", path.display());
    let text = settings::edit(&fs::read_to_string(path).map_err(cannot)?, form);
    let config = Config::parse(&text).map_err(|e| format!("{e}."))?;
    hotkey(&config.hotkey).map_err(|e| format!("{e}."))?;
    if let Some(key) = key {
        secrets
            .write(&config.key_account(), key)
            .map_err(|e| format!("Cannot store the key in the Keychain: {e}."))?;
    }
    fs::write(path, text).map_err(cannot)
}

/// Stores the key, checks that it reads back, and only then removes it from
/// the file.
fn migrate(
    path: &Path,
    text: &str,
    account: &str,
    key: &ApiKey,
    secrets: &dyn SecretStore,
) -> Result<(), String> {
    secrets.write(account, key)?;
    if secrets.read(account)?.as_ref() != Some(key) {
        return Err("the stored key did not read back".into());
    }
    let cleaned: String = text
        .split_inclusive('\n')
        .map(|line| {
            if settings::assigns(line, "api_key") {
                "# The API key is in the macOS Keychain.\n"
            } else {
                line
            }
        })
        .collect();
    if !Config::parse(&cleaned)?.api_key.is_empty() {
        return Err("remove the api_key line by hand".into());
    }
    fs::write(path, cleaned).map_err(|e| e.to_string())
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
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[derive(Default)]
    struct Memory {
        keys: RefCell<HashMap<String, ApiKey>>,
        locked: bool,
    }

    impl SecretStore for Memory {
        fn read(&self, account: &str) -> Result<Option<ApiKey>, String> {
            Ok(self.keys.borrow().get(account).cloned())
        }

        fn write(&self, account: &str, secret: &ApiKey) -> Result<(), String> {
            if self.locked {
                return Err("locked".into());
            }
            self.keys
                .borrow_mut()
                .insert(account.into(), secret.clone());
            Ok(())
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("winny-config-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        directory.join("config.toml")
    }

    fn file(name: &str, text: &str) -> PathBuf {
        let path = scratch(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn a_missing_file_yields_defaults_and_a_private_sample() {
        let path = scratch("missing");
        let store = Memory::default();
        let settings = load_from(&path, &store).unwrap();
        assert_eq!(settings.config, Config::default());
        assert_eq!(fs::read_to_string(&path).unwrap(), SAMPLE);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(load_from(&path, &store).unwrap().warnings.is_empty());
    }

    #[test]
    fn a_key_in_the_file_moves_to_the_secret_store() {
        let path = file("migrate", "model='m'\n  api_key = 'sk-secret'\n# kept\n");
        let store = Memory::default();
        let settings = load_from(&path, &store).unwrap();
        assert_eq!(settings.config.api_key.expose(), "sk-secret");
        assert!(settings.warnings[0].contains("Keychain"));
        let left = fs::read_to_string(&path).unwrap();
        assert!(
            !left.contains("sk-secret") && left.contains("model='m'") && left.contains("# kept")
        );
        let again = load_from(&path, &store).unwrap();
        assert_eq!(again.config.api_key.expose(), "sk-secret");
        assert!(again.warnings.is_empty());
    }

    #[test]
    fn the_file_is_left_alone_when_the_store_refuses() {
        let path = file("locked", "api_key='sk-secret'");
        let store = Memory {
            locked: true,
            ..Memory::default()
        };
        let settings = load_from(&path, &store).unwrap();
        assert_eq!(settings.config.api_key.expose(), "sk-secret");
        assert!(settings.warnings[0].contains("still in"));
        assert!(!settings.warnings[0].contains("sk-secret"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "api_key='sk-secret'");
    }

    #[test]
    fn saving_writes_valid_settings_and_stores_the_key_apart() {
        let path = scratch("save");
        let store = Memory::default();
        let mut form = Form::of(&Config::default());
        form.language = "fr-FR".into();
        let key = ApiKey::new("sk-secret".into());
        save_to(&path, &form, Some(&key), &store).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("sk-secret"));
        let settings = load_from(&path, &store).unwrap();
        assert_eq!(settings.config.language.as_deref(), Some("fr-FR"));
        assert_eq!(settings.config.api_key, key);

        form.hotkey = "a".into();
        assert!(
            save_to(&path, &form, None, &store)
                .unwrap_err()
                .contains("`hotkey`")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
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
