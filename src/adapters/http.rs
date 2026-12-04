//! The HTTP exchange every provider adapter shares: timeout, status handling
//! and error messages that never contain the API key.

use std::time::Duration;

use serde_json::Value;

use crate::core::config::ApiKey;
use crate::core::llm::LlmError;

pub const TIMEOUT: Duration = Duration::from_secs(60);

pub const UNREADABLE: &str =
    "The endpoint sent a reply winny cannot read. Check provider, endpoint and model.";

pub fn client(timeout: Duration) -> Result<reqwest::Client, LlmError> {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| LlmError(format!("Cannot set up HTTPS: {e}.")))
}

/// Sends the request and returns the body of a successful response.
pub async fn send(request: reqwest::RequestBuilder, key: &ApiKey) -> Result<String, LlmError> {
    let response = request.send().await.map_err(transport)?;
    let status = response.status();
    let text = response.text().await.map_err(transport)?;
    if status.is_success() {
        return Ok(text);
    }
    let advice = match status.as_u16() {
        401 | 403 => "Check your API key. Store it again with `winny set-key`.",
        404 => "Check endpoint and model in the config file.",
        429 => "Wait a moment, or check your quota.",
        _ => "Try again later.",
    };
    Err(LlmError(format!(
        "The model request failed (HTTP {}): {} {advice}",
        status.as_u16(),
        key.redact(&error_detail(&text))
    )))
}

fn transport(error: reqwest::Error) -> LlmError {
    LlmError(if error.is_timeout() {
        "The model did not answer in time. Try again.".into()
    } else {
        "Cannot reach the model endpoint. Check your network and endpoint in the config file."
            .into()
    })
}

/// The `error.message` field both providers use, shortened.
pub fn error_detail(text: &str) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
        .map(|m| {
            let short: String = m.chars().take(200).collect();
            format!("{}.", short.trim_end_matches('.'))
        })
        .unwrap_or_default()
}
