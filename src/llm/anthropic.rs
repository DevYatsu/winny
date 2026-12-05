//! Client for the Anthropic Messages API.

use std::time::Duration;

use serde_json::{Value, json};

use super::http;
use super::{
    BoxFuture, LlmClient, LlmError, Message, ModelTurn, Request, TextSink, ToolCall, Usage,
};
use crate::config::Config;

const VERSION: &str = "2026-10-21";
/// For a whole reply, which must arrive before the HTTP timeout.
const MAX_TOKENS: u32 = 16_000;
/// For a streamed reply: room for a custom window's whole page. Every current
/// Claude model accepts it.
const STREAMED_MAX_TOKENS: u32 = 64_000;
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// Models whose safety classifiers support server-side fallback.
const WITH_FALLBACK: [&str; 5] = [
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-5",
];

pub struct AnthropicClient {
    http: reqwest::Client,
    config: Config,
}

impl AnthropicClient {
    pub fn new(config: Config, timeout: Duration) -> Result<Self, LlmError> {
        Ok(Self {
            http: http::client(timeout)?,
            config,
        })
    }

    /// Fallback exists only on Anthropic's own endpoint, for some models.
    fn uses_fallback(&self) -> bool {
        WITH_FALLBACK.contains(&self.config.model.as_str())
            && url::Url::parse(&self.config.endpoint)
                .is_ok_and(|u| u.host_str() == Some("api.anthropic.com"))
    }

    async fn send(&self, request: Request<'_>) -> Result<ModelTurn, LlmError> {
        let url = format!("{}/messages", self.config.endpoint.trim_end_matches('/'));
        let mut body = body(&self.config.model, &request);
        let mut call = self.http.post(url).header("anthropic-version", VERSION);
        if self.uses_fallback() {
            body["fallbacks"] = json!("default");
            call = call.header("anthropic-beta", FALLBACK_BETA);
        }
        let key = &self.config.api_key;
        if !key.is_empty() {
            call = call.header("x-api-key", key.expose());
        }
        let streamed = match request.on_text {
            None => None,
            Some(on_text) => {
                let mut streaming = body.clone();
                streaming["stream"] = json!(true);
                streaming["max_tokens"] = json!(STREAMED_MAX_TOKENS);
                let mut whole = Assembly::default();
                match http::stream(
                    call.try_clone()
                        .ok_or(LlmError(http::UNREADABLE.into()))?
                        .json(&streaming),
                    key,
                    &mut |event| whole.add(event, on_text),
                )
                .await?
                {
                    http::Streamed::Whole(text) => Some(text),
                    http::Streamed::Events => whole.finish(),
                }
            }
        };
        // A stream that never started a message is asked for again, whole.
        let text = match streamed {
            Some(text) => text,
            None => http::send(call.json(&body), key).await?,
        };
        parse(&text).map_err(|e| LlmError(key.redact(&e)))
    }
}

impl LlmClient for AnthropicClient {
    fn complete<'a>(&'a self, request: Request<'a>) -> BoxFuture<'a, Result<ModelTurn, LlmError>> {
        Box::pin(self.send(request))
    }
}

fn body(model: &str, request: &Request<'_>) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    // All results of one turn must share a single user message.
    let mut results: Vec<Value> = Vec::new();
    for message in request.messages {
        if let Message::ToolResult {
            call_id,
            content,
            is_error,
            image,
        } = message
        {
            let result_content = match image {
                Some(img) => json!([
                    {"type": "text", "text": content},
                    {
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": img.media_type,
                            "data": img.base64,
                        }
                    }
                ]),
                None => json!(content),
            };
            results.push(json!({
                "type": "tool_result", "tool_use_id": call_id,
                "content": result_content, "is_error": is_error,
            }));
            continue;
        }
        flush(&mut messages, &mut results);
        messages.push(match message {
            Message::User(text) => json!({"role": "user", "content": text}),
            Message::Assistant(turn) => json!({"role": "assistant", "content": turn.replay}),
            Message::ToolResult { .. } => unreachable!("handled above"),
        });
    }
    flush(&mut messages, &mut results);

    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "system": [{
            "type": "text",
            "text": request.system,
            "cache_control": {"type": "ephemeral"},
        }],
        "messages": messages,
    });
    if !request.tools.is_empty() {
        let last = request.tools.len() - 1;
        body["tools"] = request
            .tools
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut tool = json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters,
                });
                // Cache the static tool list prefix across turns and sessions.
                if i == last {
                    tool["cache_control"] = json!({"type": "ephemeral"});
                }
                tool
            })
            .collect();
    }
    body
}

fn flush(messages: &mut Vec<Value>, results: &mut Vec<Value>) {
    if !results.is_empty() {
        messages.push(json!({"role": "user", "content": std::mem::take(results)}));
    }
}

/// Drops what must not be echoed after a mid-reply fallback: the declining
/// model's reasoning and tool calls before the last `fallback` block.
fn replayable(content: &[Value]) -> Vec<Value> {
    let boundary = content
        .iter()
        .rposition(|b| b["type"] == "fallback")
        .unwrap_or(0);
    content
        .iter()
        .enumerate()
        .filter(|(i, block)| {
            *i >= boundary
                || !matches!(
                    block["type"].as_str(),
                    Some("thinking" | "redacted_thinking" | "connector_text" | "tool_use")
                )
        })
        .map(|(_, block)| block.clone())
        .collect()
}

/// Rebuilds the message from its stream: blocks start whole, then grow by
/// deltas. A tool call's input arrives as pieces of JSON text, parsed once
/// the block ends. Thinking and signatures are kept for replay.
#[derive(Default)]
struct Assembly {
    message: Value,
    blocks: Vec<Value>,
    inputs: Vec<String>,
}

impl Assembly {
    fn add(&mut self, event: Value, on_text: TextSink<'_>) -> Result<(), String> {
        let index = event["index"].as_u64().map_or(0, |i| i as usize);
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => self.message = event["message"].clone(),
            "content_block_start" => {
                if self.blocks.len() <= index {
                    self.blocks.resize(index + 1, Value::Null);
                    self.inputs.resize(index + 1, String::new());
                }
                self.blocks[index] = event["content_block"].clone();
            }
            "content_block_delta" => {
                let Some(block) = self.blocks.get_mut(index) else {
                    return Err(http::UNREADABLE.into());
                };
                let delta = &event["delta"];
                let append = |block: &mut Value, field: &str, piece: &str| {
                    let old = block[field].as_str().unwrap_or_default();
                    block[field] = Value::String(format!("{old}{piece}"));
                };
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let piece = delta["text"].as_str().unwrap_or_default();
                        append(block, "text", piece);
                        on_text(piece);
                    }
                    "input_json_delta" => {
                        self.inputs[index]
                            .push_str(delta["partial_json"].as_str().unwrap_or_default());
                    }
                    "thinking_delta" => {
                        append(
                            block,
                            "thinking",
                            delta["thinking"].as_str().unwrap_or_default(),
                        );
                    }
                    "signature_delta" => {
                        block["signature"] = delta["signature"].clone();
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let input = self
                    .inputs
                    .get(index)
                    .map(String::as_str)
                    .unwrap_or_default();
                if let Some(block) = self.blocks.get_mut(index)
                    && block["type"] == "tool_use"
                    && !input.trim().is_empty()
                {
                    // Unreadable input becomes an error the registry reports.
                    block["input"] = serde_json::from_str(input).unwrap_or(Value::Null);
                }
            }
            "message_delta" => {
                if let Some(stop) = event["delta"].get("stop_reason") {
                    self.message["stop_reason"] = stop.clone();
                }
                if let Some(delta_usage) = event.get("usage").and_then(Value::as_object) {
                    if !self.message["usage"].is_object() {
                        self.message["usage"] = json!({});
                    }
                    if let Some(target) = self.message["usage"].as_object_mut() {
                        for (k, v) in delta_usage {
                            target.insert(k.clone(), v.clone());
                        }
                    }
                }
            }
            "error" => {
                return Err(format!(
                    "The model request failed: {}",
                    http::error_detail(&event.to_string())
                ));
            }
            _ => {}
        }
        Ok(())
    }

    /// The whole message, or `None` if the stream never started one.
    fn finish(mut self) -> Option<String> {
        if !self.message.is_object() {
            return None;
        }
        self.blocks.retain(|block| !block.is_null());
        self.message["content"] = Value::Array(self.blocks);
        Some(self.message.to_string())
    }
}

fn parse(text: &str) -> Result<ModelTurn, String> {
    let value: Value = serde_json::from_str(text).map_err(|_| http::UNREADABLE)?;
    let stop = value["stop_reason"].as_str().unwrap_or_default();
    if stop == "refusal" {
        return Err("The model declined this request. Try rephrasing it.".into());
    }
    // Kept verbatim otherwise: thinking blocks must be passed back unchanged.
    let content = replayable(value["content"].as_array().ok_or(http::UNREADABLE)?);
    let mut reply = String::new();
    let mut calls = Vec::new();
    for block in &content {
        match block["type"].as_str() {
            Some("text") => reply.push_str(block["text"].as_str().unwrap_or_default()),
            Some("tool_use") => calls.push(ToolCall {
                id: block["id"].as_str().ok_or(http::UNREADABLE)?.to_owned(),
                name: block["name"].as_str().ok_or(http::UNREADABLE)?.to_owned(),
                arguments: block["input"].to_string(),
            }),
            _ => {}
        }
    }
    // A cut-off tool call could run with half its input.
    if stop == "max_tokens" && (!calls.is_empty() || reply.is_empty()) {
        return Err("The model's reply was cut off. Try a simpler request.".into());
    }
    Ok(ModelTurn {
        text: Some(reply).filter(|t| !t.is_empty()),
        calls,
        replay: Value::Array(content),
        usage: parse_usage(&value),
    })
}

fn parse_usage(value: &Value) -> Option<Usage> {
    let usage = value.get("usage")?.as_object()?;
    Some(Usage {
        input_tokens: usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_read_tokens: usage
            .get("cache_read_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_write_tokens: usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    })
}

#[cfg(test)]
mod tests;
