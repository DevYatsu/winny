//! Client for OpenAI-compatible chat completions endpoints.

use std::time::Duration;

use serde_json::{Value, json};

use crate::core::config::Config;
use crate::core::llm::{BoxFuture, LlmClient, LlmError, Message, ModelTurn, Request, ToolCall};

pub const TIMEOUT: Duration = Duration::from_secs(60);

pub struct OpenAiClient {
    http: reqwest::Client,
    config: Config,
}

impl OpenAiClient {
    pub fn new(config: Config, timeout: Duration) -> Result<Self, LlmError> {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| LlmError(format!("Cannot set up HTTPS: {e}.")))?;
        Ok(Self { http, config })
    }

    async fn send(&self, request: Request<'_>) -> Result<ModelTurn, LlmError> {
        let url = format!(
            "{}/chat/completions",
            self.config.endpoint.trim_end_matches('/')
        );
        let mut call = self
            .http
            .post(url)
            .json(&body(&self.config.model, &request));
        let key = self.config.api_key.expose();
        if !key.is_empty() {
            call = call.bearer_auth(key);
        }
        let response = call.send().await.map_err(transport)?;
        let status = response.status();
        let text = response.text().await.map_err(transport)?;
        if !status.is_success() {
            let advice = match status.as_u16() {
                401 | 403 => "Check api_key in the config file.",
                404 => "Check endpoint and model in the config file.",
                429 => "Wait a moment, or check your quota.",
                _ => "Try again later.",
            };
            let detail = self.config.api_key.redact(&error_detail(&text));
            return Err(LlmError(format!(
                "The model request failed (HTTP {}): {detail} {advice}",
                status.as_u16()
            )));
        }
        parse(&text).map_err(|e| LlmError(self.config.api_key.redact(&e)))
    }
}

impl LlmClient for OpenAiClient {
    fn complete<'a>(&'a self, request: Request<'a>) -> BoxFuture<'a, Result<ModelTurn, LlmError>> {
        Box::pin(self.send(request))
    }
}

fn transport(error: reqwest::Error) -> LlmError {
    LlmError(if error.is_timeout() {
        "The model did not answer in time. Try again.".into()
    } else {
        "Cannot reach the model endpoint. Check your network and endpoint in the config file."
            .into()
    })
}

fn body(model: &str, request: &Request<'_>) -> Value {
    let mut messages = vec![json!({"role": "system", "content": request.system})];
    messages.extend(request.messages.iter().map(|m| match m {
        Message::User(text) => json!({"role": "user", "content": text}),
        Message::Assistant(turn) => turn.replay.clone(),
        Message::ToolResult { call_id, content } => {
            json!({"role": "tool", "tool_call_id": call_id, "content": content})
        }
    }));
    let mut body = json!({"model": model, "messages": messages});
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|t| {
                json!({"type": "function", "function": {
                    "name": t.name, "description": t.description, "parameters": t.parameters,
                }})
            })
            .collect();
    }
    body
}

fn error_detail(text: &str) -> String {
    let message = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_owned));
    match message {
        Some(m) => format!(
            "{}.",
            m.chars()
                .take(200)
                .collect::<String>()
                .trim_end_matches('.')
        ),
        None => String::new(),
    }
}

fn parse(text: &str) -> Result<ModelTurn, String> {
    const BAD: &str = "The endpoint sent a reply winny cannot read. Check endpoint and model.";
    let value: Value = serde_json::from_str(text).map_err(|_| BAD)?;
    // Some gateways report failures inside a successful response.
    if value.get("error").is_some_and(|e| !e.is_null()) {
        return Err(format!("The model request failed: {}", error_detail(text)));
    }
    let message = value["choices"][0]["message"]
        .as_object()
        .ok_or(BAD)?
        .clone();
    let mut calls = Vec::new();
    for call in message
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        calls.push(ToolCall {
            id: call["id"].as_str().ok_or(BAD)?.to_owned(),
            name: call["function"]["name"].as_str().ok_or(BAD)?.to_owned(),
            arguments: call["function"]["arguments"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        });
    }
    Ok(ModelTurn {
        text: message
            .get("content")
            .and_then(Value::as_str)
            .map(str::to_owned),
        calls,
        replay: Value::Object(message),
    })
}

#[cfg(test)]
mod tests;
