//! Settings from `config.toml`, secret storage, and Keychain integration.

pub mod file;
#[cfg(target_os = "macos")]
pub mod keychain;
pub mod secrets;
pub mod settings;

use std::fmt;

pub const DEFAULT_ENDPOINT: &str = "https://api.mistral.ai/v1";
pub const DEFAULT_MODEL: &str = "deepseek-v4-1-flash-1017";
pub const OPENAI_ENDPOINT: &str = "https://openrouter.ai/api/v1";
pub const OPENAI_MODEL: &str = "deepseek/deepseek-v4.1-flash";
pub const DEFAULT_HOTKEY: &str = "option+a";
pub const ANTHROPIC_ENDPOINT: &str = "https://api.anthropic.com/v1";
pub const ANTHROPIC_MODEL: &str = "claude-opus-5-5";

/// The API format the endpoint speaks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Provider {
    /// The Responses API.
    #[default]
    Responses,
    /// OpenAI-compatible chat completions.
    OpenAi,
    Anthropic,
}

pub const SAMPLE: &str = r#"# winny settings. Every key is optional.

# "responses" for the Responses API, "openai" for OpenAI-compatible chat
# completions, or "anthropic".
provider = "responses"

# The endpoint and model need tool support. The recommended setup is DeepSeek
# through Mistral. After changing provider, remove endpoint and model to get
# that provider's defaults.
endpoint = "https://api.mistral.ai/v1"
model = "deepseek-v4-1-flash-1017"

# The API key is not kept here. Store it in the macOS Keychain with:
#   winny.app/Contents/MacOS/winny set-key
# A local server that needs no key works without one.

# Speech language, such as "fr-FR". The default is the system language. It must
# support on-device recognition on this Mac, and the model must understand it.
# language = "en-US"

# Needs at least one of option, command, control or shift. Restart winny after
# changing it.
hotkey = "option+a"
"#;

/// A secret that cannot leak through `Debug` formatting.
#[derive(Clone, Default, PartialEq)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(key: String) -> Self {
        Self(key)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Removes the key from text that is about to be shown or logged.
    pub fn redact(&self, text: &str) -> String {
        if self.0.is_empty() {
            text.to_owned()
        } else {
            text.replace(&self.0, "[api key]")
        }
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey([redacted])")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub provider: Provider,
    pub endpoint: String,
    pub model: String,
    pub api_key: ApiKey,
    /// `None` follows the system language.
    pub language: Option<String>,
    /// Checked by the adapter that knows the platform's key names.
    pub hotkey: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: Provider::Responses,
            endpoint: DEFAULT_ENDPOINT.into(),
            model: DEFAULT_MODEL.into(),
            api_key: ApiKey::default(),
            language: None,
            hotkey: DEFAULT_HOTKEY.into(),
        }
    }
}

impl Config {
    /// A remote endpoint without a key: winny is not set up yet. A server on
    /// this machine needs none.
    pub fn needs_key(&self) -> bool {
        let local = url::Url::parse(&self.endpoint)
            .is_ok_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")));
        self.api_key.is_empty() && !local
    }

    /// Under which name the key is kept: the endpoint's host and port, so that
    /// a key is only ever sent to the service it was stored for.
    pub fn key_account(&self) -> String {
        url::Url::parse(&self.endpoint)
            .ok()
            .and_then(|url| {
                let host = url.host_str()?;
                Some(match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_owned(),
                })
            })
            .unwrap_or_else(|| self.endpoint.clone())
    }

    /// Every error names the offending key and never quotes a value, which
    /// could be the API key.
    pub fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
            // The error's source excerpt could contain the key.
            let line = e
                .span()
                .map_or(1, |s| text[..s.start].matches('\n').count() + 1);
            format!("line {line}: {}", e.message())
        })?;
        let mut config = Self::default();
        let (mut has_endpoint, mut has_model) = (false, false);
        for (key, value) in table {
            let value = value
                .as_str()
                .ok_or_else(|| format!("`{key}` must be a string in quotes"))?
                .trim()
                .to_owned();
            match key.as_str() {
                "provider" => config.provider = provider(&value)?,
                "endpoint" => {
                    config.endpoint = endpoint(value)?;
                    has_endpoint = true;
                }
                "model" => {
                    config.model = non_empty("model", value)?;
                    has_model = true;
                }
                "api_key" => config.api_key = ApiKey(value),
                "language" => config.language = language(value)?,
                "hotkey" => config.hotkey = non_empty("hotkey", value)?,
                _ => return Err(format!("unknown key `{key}`")),
            }
        }
        // Each provider has its own defaults.
        let (endpoint, model) = defaults(config.provider);
        if !has_endpoint {
            config.endpoint = endpoint.into();
        }
        if !has_model {
            config.model = model.into();
        }
        Ok(config)
    }
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Responses, Provider::OpenAi, Provider::Anthropic];

    /// The value written in the config file.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Responses => "responses",
            Provider::OpenAi => "openai",
            Provider::Anthropic => "anthropic",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// The endpoint and model used when the file names neither.
pub fn defaults(provider: Provider) -> (&'static str, &'static str) {
    match provider {
        Provider::Responses => (DEFAULT_ENDPOINT, DEFAULT_MODEL),
        Provider::OpenAi => (OPENAI_ENDPOINT, OPENAI_MODEL),
        Provider::Anthropic => (ANTHROPIC_ENDPOINT, ANTHROPIC_MODEL),
    }
}

fn provider(value: &str) -> Result<Provider, String> {
    Provider::named(value).ok_or_else(|| "`provider` must be responses, openai or anthropic".into())
}

fn non_empty(key: &str, value: String) -> Result<String, String> {
    if value.is_empty() {
        Err(format!("`{key}` must not be empty"))
    } else {
        Ok(value)
    }
}

fn endpoint(value: String) -> Result<String, String> {
    match url::Url::parse(&value) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.has_host() => Ok(value),
        _ => Err("`endpoint` must be an http or https URL".into()),
    }
}

/// An empty value means the system language.
fn language(value: String) -> Result<Option<String>, String> {
    if value.is_empty() {
        return Ok(None);
    }
    let shaped = value.split(['-', '_']).enumerate().all(|(i, part)| {
        let length = if i == 0 { 2..=3 } else { 2..=8 };
        length.contains(&part.len()) && part.chars().all(|c| c.is_ascii_alphanumeric())
    });
    if shaped {
        Ok(Some(value))
    } else {
        Err("`language` must be a tag such as en-US".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_matches_the_defaults() {
        assert_eq!(Config::parse(SAMPLE).unwrap(), Config::default());
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn every_setting_can_be_set() {
        let c = Config::parse(
            "endpoint='http://localhost:11434/v1'\nmodel='m'\napi_key='k'\n\
             language='fr-FR'\nhotkey='cmd+shift+space'",
        )
        .unwrap();
        assert_eq!(c.language.as_deref(), Some("fr-FR"));
        assert_eq!(c.hotkey, "cmd+shift+space");
        assert_eq!(c.api_key.expose(), "k");
    }

    #[test]
    fn switching_provider_switches_the_defaults() {
        let c = Config::parse("provider='openai'").unwrap();
        assert_eq!(
            (c.endpoint.as_str(), c.model.as_str()),
            (OPENAI_ENDPOINT, OPENAI_MODEL)
        );
        let c = Config::parse("provider='anthropic'").unwrap();
        assert_eq!(c.provider, Provider::Anthropic);
        assert_eq!(
            (c.endpoint.as_str(), c.model.as_str()),
            (ANTHROPIC_ENDPOINT, ANTHROPIC_MODEL)
        );
        let c = Config::parse(
            "model='claude-haiku-5-5'
provider='anthropic'",
        )
        .unwrap();
        assert_eq!(c.model, "claude-haiku-5-5");
    }

    #[test]
    fn only_a_remote_endpoint_without_a_key_needs_setup() {
        assert!(Config::default().needs_key());
        assert!(!Config::parse("api_key='k'").unwrap().needs_key());
        for local in [
            "http://localhost:11434/v1",
            "http://127.0.0.1/v1",
            "http://[::1]/v1",
        ] {
            let config = Config::parse(&format!("endpoint='{local}'")).unwrap();
            assert!(!config.needs_key(), "{local}");
        }
    }

    #[test]
    fn keys_are_filed_by_host() {
        assert_eq!(Config::default().key_account(), "api.mistral.ai");
        let local = Config::parse("endpoint='http://localhost:11434/v1'").unwrap();
        assert_eq!(local.key_account(), "localhost:11434");
    }

    #[test]
    fn errors_name_the_key() {
        for (text, key) in [
            ("colour='red'", "colour"),
            ("provider='other'", "provider"),
            ("model=3", "model"),
            ("model=''", "model"),
            ("endpoint='ftp://x'", "endpoint"),
            ("endpoint='nonsense'", "endpoint"),
            ("language='French please'", "language"),
            ("hotkey=''", "hotkey"),
        ] {
            let error = Config::parse(text).unwrap_err();
            assert!(error.contains(&format!("`{key}`")), "{text}: {error}");
        }
    }

    #[test]
    fn neither_debug_nor_errors_reveal_the_key() {
        let config = Config::parse("api_key='sk-secret'").unwrap();
        assert!(!format!("{config:?}").contains("sk-secret"));
        for broken in ["api_key='sk-secret", "api_key=['sk-secret']"] {
            let error = Config::parse(broken).unwrap_err();
            assert!(!error.contains("sk-secret"), "{error}");
        }
    }
}
