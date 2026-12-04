//! The secret store port. API keys live in the operating system's secure
//! storage, never in a file winny writes.

use super::config::ApiKey;

pub trait SecretStore {
    /// `Ok(None)` when nothing is stored for `account`.
    fn read(&self, account: &str) -> Result<Option<ApiKey>, String>;
    /// Creates or replaces the secret.
    fn write(&self, account: &str, secret: &ApiKey) -> Result<(), String>;
}
