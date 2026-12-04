//! Settings from `config.toml`. Reading the file is left to an adapter.

use std::fmt;

use serde::Deserialize;

pub const SAMPLE: &str = r#"# winny settings.

# Any OpenAI-compatible endpoint with tool support. The recommended setup is
# DeepSeek through OpenRouter. A local server works too.
endpoint = "https://openrouter.ai/api/v1"
model = "deepseek/deepseek-v4.1-flash"

# Leave empty for a local server that needs no key.
api_key = ""
"#;

/// A secret that cannot leak through `Debug` formatting.
#[derive(Clone, Default, Deserialize, PartialEq)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn expose(&self) -> &str {
        &self.0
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

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Config {
    pub endpoint: String,
    pub model: String,
    #[serde(default)]
    pub api_key: ApiKey,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        // The TOML error's source excerpt could contain the key, so only the
        // message is kept.
        toml::from_str(text).map_err(|e| e.message().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_parses() {
        let config = Config::parse(SAMPLE).unwrap();
        assert_eq!(config.endpoint, "https://openrouter.ai/api/v1");
    }

    #[test]
    fn neither_debug_nor_errors_reveal_the_key() {
        let text = "endpoint='e'\nmodel='m'\napi_key='sk-secret'";
        assert!(!format!("{:?}", Config::parse(text).unwrap()).contains("sk-secret"));
        let error = Config::parse("api_key='sk-secret").unwrap_err();
        assert!(!error.contains("sk-secret"), "{error}");
    }
}
