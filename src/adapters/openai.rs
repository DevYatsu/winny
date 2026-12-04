//! Client for OpenAI-compatible chat completions endpoints.

use std::time::Duration;

use serde_json::{Value, json};

use super::http;
use crate::core::config::Config;
use crate::core::llm::{BoxFuture, LlmClient, LlmError, Message, ModelTurn, Request, ToolCall};

pub struct OpenAiClient {
    http: reqwest::Client,
    config: Config,
}

impl OpenAiClient {
    pub fn new(config: Config, timeout: Duration) -> Result<Self, LlmError> {
        Ok(Self {
            http: http::client(timeout)?,
            config,
        })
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
        let key = &self.config.api_key;
        if !key.is_empty() {
            call = call.bearer_auth(key.expose());
        }
        let text = http::send(call, key).await?;
        parse(&text).map_err(|e| LlmError(key.redact(&e)))
    }
}

impl LlmClient for OpenAiClient {
    fn complete<'a>(&'a self, request: Request<'a>) -> BoxFuture<'a, Result<ModelTurn, LlmError>> {
        Box::pin(self.send(request))
    }
}

fn body(model: &str, request: &Request<'_>) -> Value {
    let mut messages = vec![json!({"role": "system", "content": request.system})];
    messages.extend(request.messages.iter().map(|m| match m {
        Message::User(text) => json!({"role": "user", "content": text}),
        Message::Assistant(turn) => turn.replay.clone(),
        Message::ToolResult {
            call_id, content, ..
        } => {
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

fn parse(text: &str) -> Result<ModelTurn, String> {
    let value: Value = serde_json::from_str(text).map_err(|_| http::UNREADABLE)?;
    // Some gateways report failures inside a successful response.
    if value.get("error").is_some_and(|e| !e.is_null()) {
        return Err(format!(
            "The model request failed: {}",
            http::error_detail(text)
        ));
    }
    let message = value["choices"][0]["message"]
        .as_object()
        .ok_or(http::UNREADABLE)?
        .clone();
    let mut calls = Vec::new();
    for call in message
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        calls.push(ToolCall {
            id: call["id"].as_str().ok_or(http::UNREADABLE)?.to_owned(),
            name: call["function"]["name"]
                .as_str()
                .ok_or(http::UNREADABLE)?
                .to_owned(),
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
