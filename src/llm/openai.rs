//! Client for OpenAI-compatible chat completions endpoints.

use std::time::Duration;

use serde_json::{Value, json};

use super::http;
use super::{
    BoxFuture, LlmClient, LlmError, Message, ModelTurn, Request, TextSink, ToolCall, Usage,
};
use crate::config::Config;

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
        let key = &self.config.api_key;
        let call = |stream: bool| {
            let mut body = body(&self.config.model, &request);
            if stream {
                body["stream"] = json!(true);
            }
            let call = self.http.post(&url).json(&body);
            if key.is_empty() {
                call
            } else {
                call.bearer_auth(key.expose())
            }
        };
        let streamed = match request.on_text {
            None => None,
            Some(on_text) => {
                let mut whole = Assembly::default();
                match http::stream(call(true), key, &mut |event| whole.add(&event, on_text)).await?
                {
                    http::Streamed::Whole(text) => Some(text),
                    http::Streamed::Events => whole.finish(),
                }
            }
        };
        // A stream this client could not follow is asked for again, whole.
        let text = match streamed {
            Some(text) => text,
            None => http::send(call(false), key).await?,
        };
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
    for m in request.messages {
        match m {
            Message::User(text) => messages.push(json!({"role": "user", "content": text})),
            Message::Assistant(turn) => messages.push(turn.replay.clone()),
            Message::ToolResult {
                call_id,
                content,
                image,
                ..
            } => {
                messages.push(json!({"role": "tool", "tool_call_id": call_id, "content": content}));
                if let Some(img) = image {
                    let data_url = format!("data:{};base64,{}", img.media_type, img.base64);
                    messages.push(json!({
                        "role": "user",
                        "content": [
                            {"type": "text", "text": "Attached image from the tool output above."},
                            {"type": "image_url", "image_url": {"url": data_url}}
                        ]
                    }));
                }
            }
        }
    }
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

/// Rebuilds a whole response from streamed chunks, so the same parser reads
/// both. Each chunk's `delta` holds pieces of the message: text, pieces of tool
/// calls by index, and any other text field (such as reasoning) to replay.
#[derive(Default)]
struct Assembly {
    /// At least one chunk had the expected shape.
    understood: bool,
    message: serde_json::Map<String, Value>,
    content: String,
    calls: Vec<(String, String, String)>,
    usage: Option<Value>,
}

impl Assembly {
    fn add(&mut self, event: &Value, on_text: TextSink<'_>) -> Result<(), String> {
        if event.get("error").is_some_and(|e| !e.is_null()) {
            return Err(format!(
                "The model request failed: {}",
                http::error_detail(&event.to_string())
            ));
        }
        if let Some(usage) = event.get("usage").filter(|u| u.is_object()) {
            self.usage = Some(usage.clone());
        }
        let Some(delta) = event["choices"][0]["delta"].as_object() else {
            return Ok(());
        };
        self.understood = true;
        for (name, value) in delta {
            match (name.as_str(), value) {
                ("role", _) => {}
                ("content", Value::String(piece)) => {
                    self.content.push_str(piece);
                    on_text(piece);
                }
                ("tool_calls", Value::Array(pieces)) => {
                    for (position, piece) in pieces.iter().enumerate() {
                        let index = piece["index"].as_u64().map_or(position, |i| i as usize);
                        if self.calls.len() <= index {
                            self.calls.resize(index + 1, Default::default());
                        }
                        let call = &mut self.calls[index];
                        if let Some(id) = piece["id"].as_str() {
                            call.0 = id.to_owned();
                        }
                        call.1
                            .push_str(piece["function"]["name"].as_str().unwrap_or_default());
                        call.2
                            .push_str(piece["function"]["arguments"].as_str().unwrap_or_default());
                    }
                }
                (_, Value::String(piece)) => {
                    let field = self
                        .message
                        .entry(name.clone())
                        .or_insert_with(|| Value::String(String::new()));
                    if let Value::String(text) = field {
                        text.push_str(piece);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The whole response, or `None` if the stream had nothing recognizable.
    fn finish(mut self) -> Option<String> {
        if !self.understood {
            return None;
        }
        self.message.insert("role".into(), json!("assistant"));
        let has_calls = !self.calls.is_empty();
        self.message.insert(
            "content".into(),
            if self.content.is_empty() && has_calls {
                Value::Null
            } else {
                json!(self.content)
            },
        );
        if has_calls {
            let calls: Vec<Value> = self
                .calls
                .into_iter()
                .map(|(id, name, arguments)| {
                    json!({"id": id, "type": "function",
                           "function": {"name": name, "arguments": arguments}})
                })
                .collect();
            self.message
                .insert("tool_calls".into(), Value::Array(calls));
        }
        let mut whole = json!({"choices": [{"message": self.message}]});
        if let Some(usage) = self.usage {
            whole["usage"] = usage;
        }
        Some(whole.to_string())
    }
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
        usage: parse_usage(&value),
    })
}

fn parse_usage(value: &Value) -> Option<Usage> {
    let usage = value.get("usage")?.as_object()?;
    let cached = usage
        .get("prompt_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(Usage {
        input_tokens: usage
            .get("prompt_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: usage
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_read_tokens: cached,
        cache_write_tokens: 0,
    })
}

#[cfg(test)]
mod tests;
