//! API keys in the macOS Keychain, and the `winny set-key` command.

use std::io::{BufRead, IsTerminal};

use security_framework::passwords::{get_generic_password, set_generic_password};

use super::log::log;
use crate::adapters::config_file;
use crate::core::config::ApiKey;
use crate::core::secrets::SecretStore;

const SERVICE: &str = "com.devyatsu.winny";
/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

pub struct Keychain;

impl SecretStore for Keychain {
    fn read(&self, account: &str) -> Result<Option<ApiKey>, String> {
        match get_generic_password(SERVICE, account) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(|key| Some(ApiKey::new(key)))
                .map_err(|_| "the stored key is not text".into()),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn write(&self, account: &str, secret: &ApiKey) -> Result<(), String> {
        set_generic_password(SERVICE, account, secret.expose().as_bytes())
            .map_err(|e| e.to_string())
    }
}

/// Stores the key for the configured endpoint. It is typed without echo, or
/// piped in, so it never appears in the shell history or the process list.
pub fn set_key() -> Result<String, String> {
    let settings = config_file::load(&Keychain)?;
    for warning in &settings.warnings {
        log!("{warning}");
    }
    let account = settings.config.key_account();
    let stdin = std::io::stdin();
    let typed = if stdin.is_terminal() {
        rpassword::prompt_password(format!("API key for {account}: "))
    } else {
        let mut line = String::new();
        stdin.lock().read_line(&mut line).map(|_| line)
    }
    .map_err(|e| format!("Cannot read the key: {e}."))?;
    if typed.trim().is_empty() {
        return Err("No key entered. Nothing changed.".into());
    }
    Keychain
        .write(&account, &ApiKey::new(typed.trim().to_owned()))
        .map_err(|e| format!("Cannot store the key in the Keychain: {e}."))?;
    Ok(format!("Stored the API key for {account} in the Keychain."))
}
