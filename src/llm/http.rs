//! The HTTP exchange every provider adapter shares: timeout, status handling
//! and error messages that never contain the API key.

use std::time::Duration;

use serde_json::Value;

use super::LlmError;
use crate::config::ApiKey;

/// How long the endpoint may stay silent. It bounds each wait, not the whole
/// reply, so a stream may run as long as the model keeps writing.
pub const TIMEOUT: Duration = Duration::from_secs(120);

pub const UNREADABLE: &str =
    "The endpoint sent a reply winny cannot read. Check provider, endpoint and model.";

pub fn client(timeout: Duration) -> Result<reqwest::Client, LlmError> {
    reqwest::Client::builder()
        .connect_timeout(timeout)
        .read_timeout(timeout)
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
    Err(failure(status, &text, key))
}

/// What a streamed request returned.
pub enum Streamed {
    /// Every event went to the handler.
    Events,
    /// The server answered with a whole body instead of a stream.
    Whole(String),
}

/// Sends a streaming request and hands each server-sent event's JSON to
/// `on_event` as it arrives. An error from `on_event` stops the stream.
pub async fn stream(
    request: reqwest::RequestBuilder,
    key: &ApiKey,
    on_event: &mut (dyn FnMut(Value) -> Result<(), String> + Send),
) -> Result<Streamed, LlmError> {
    let mut response = request.send().await.map_err(transport)?;
    let status = response.status();
    let is_stream = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"));
    if !status.is_success() || !is_stream {
        let text = response.text().await.map_err(transport)?;
        return if status.is_success() {
            Ok(Streamed::Whole(text))
        } else {
            Err(failure(status, &text, key))
        };
    }
    let mut events = Events::default();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        for data in events.feed(&chunk) {
            deliver(&data, on_event, key)?;
        }
    }
    if let Some(data) = events.finish() {
        deliver(&data, on_event, key)?;
    }
    Ok(Streamed::Events)
}

fn deliver(
    data: &str,
    on_event: &mut (dyn FnMut(Value) -> Result<(), String> + Send),
    key: &ApiKey,
) -> Result<(), LlmError> {
    // OpenAI-compatible streams end with a marker that is not JSON.
    if data == "[DONE]" {
        return Ok(());
    }
    let value: Value = serde_json::from_str(data).map_err(|_| LlmError(UNREADABLE.into()))?;
    on_event(value).map_err(|e| LlmError(key.redact(&e)))
}

/// Splits a server-sent event stream into the data of each event. Chunks may
/// end anywhere, even inside a character.
#[derive(Default)]
pub struct Events {
    pending: Vec<u8>,
}

impl Events {
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<String> {
        self.pending
            .extend(chunk.iter().copied().filter(|byte| *byte != b'\r'));
        let mut found = Vec::new();
        while let Some(end) = self.pending.windows(2).position(|w| w == b"\n\n") {
            let event: Vec<u8> = self.pending.drain(..end + 2).collect();
            if let Some(data) = data_of(&event) {
                found.push(data);
            }
        }
        found
    }

    /// The last event, if the stream ended without a blank line.
    pub fn finish(&mut self) -> Option<String> {
        data_of(&std::mem::take(&mut self.pending))
    }
}

fn data_of(event: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(event);
    let lines: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|data| data.strip_prefix(' ').unwrap_or(data))
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn failure(status: reqwest::StatusCode, text: &str, key: &ApiKey) -> LlmError {
    let advice = match status.as_u16() {
        401 | 403 => "Check your API key: say \"settings\" to enter it again.",
        404 => "Check endpoint and model in the config file.",
        429 => "Wait a moment, or check your quota.",
        _ => "Try again later.",
    };
    LlmError(format!(
        "The model request failed (HTTP {}): {} {advice}",
        status.as_u16(),
        key.redact(&error_detail(text))
    ))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_split_whatever_the_chunks() {
        let stream = "event: a\r\ndata: {\"x\":1}\r\n\r\ndata: {\"y\":\ndata: 2}\n\n: comment\n\ndata: [DONE]";
        let mut events = Events::default();
        let mut found = Vec::new();
        // One byte at a time: the worst a network can do.
        for byte in stream.as_bytes() {
            found.extend(events.feed(std::slice::from_ref(byte)));
        }
        found.extend(events.finish());
        assert_eq!(found, ["{\"x\":1}", "{\"y\":\n2}", "[DONE]"]);
    }
}
