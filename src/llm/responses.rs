//! Client for Responses API endpoints, such as Mistral's `/v1/responses`.
//!
//! The exchange is stateless: `store` is off and each request carries the
//! whole conversation as input items.

use std::time::Duration;

use serde_json::{Value, json};

use super::http;
use super::{
    BoxFuture, LlmClient, LlmError, Message, ModelTurn, Request, TextSink, ToolCall, Usage,
};
use crate::config::Config;

pub struct ResponsesClient {
    http: reqwest::Client,
    config: Config,
}

impl ResponsesClient {
    pub fn new(config: Config, timeout: Duration) -> Result<Self, LlmError> {
        Ok(Self {
            http: http::client(timeout)?,
            config,
        })
    }

    async fn send(&self, request: Request<'_>) -> Result<ModelTurn, LlmError> {
        let url = format!("{}/responses", self.config.endpoint.trim_end_matches('/'));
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
                let mut last = None;
                let streamed = http::stream(call(true), key, &mut |event| {
                    final_response(event, on_text, &mut last)
                })
                .await?;
                match streamed {
                    http::Streamed::Whole(text) => Some(text),
                    http::Streamed::Events => last,
                }
            }
        };
        // A stream that never delivered the final response is asked again, whole.
        let text = match streamed {
            Some(text) => text,
            None => http::send(call(false), key).await?,
        };
        parse(&text).map_err(|e| LlmError(key.redact(&e)))
    }
}

impl LlmClient for ResponsesClient {
    fn complete<'a>(&'a self, request: Request<'a>) -> BoxFuture<'a, Result<ModelTurn, LlmError>> {
        Box::pin(self.send(request))
    }
}

fn body(model: &str, request: &Request<'_>) -> Value {
    let mut input = Vec::new();
    for message in request.messages {
        match message {
            Message::User(text) => input.push(json!({"role": "user", "content": text})),
            // One turn is several output items, replayed as they came.
            Message::Assistant(turn) => match &turn.replay {
                Value::Array(items) => input.extend(items.iter().cloned()),
                item => input.push(item.clone()),
            },
            Message::ToolResult {
                call_id,
                content,
                image,
                ..
            } => {
                input.push(json!({
                    "type": "function_call_output", "call_id": call_id, "output": content,
                }));
                if let Some(img) = image {
                    let data_url = format!("data:{};base64,{}", img.media_type, img.base64);
                    input.push(json!({
                        "role": "user",
                        "content": [
                            {"type": "input_text", "text": "Attached image from the tool output above."},
                            {"type": "input_image", "image_url": data_url}
                        ]
                    }));
                }
            }
        }
    }
    let mut body = json!({
        "model": model,
        "instructions": request.system,
        "input": input,
        "store": false,
    });
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function", "name": t.name,
                    "description": t.description, "parameters": t.parameters,
                })
            })
            .collect();
    }
    body
}

/// Reports text deltas, and keeps the response the stream ends with: it is
/// the same object a request without streaming returns.
fn final_response(
    event: Value,
    on_text: TextSink<'_>,
    last: &mut Option<String>,
) -> Result<(), String> {
    match event["type"].as_str().unwrap_or_default() {
        "response.output_text.delta" => on_text(event["delta"].as_str().unwrap_or_default()),
        "response.completed" | "response.incomplete" | "response.failed" => {
            *last = Some(event["response"].to_string());
        }
        "error" => {
            let message = event["message"]
                .as_str()
                .or_else(|| event["error"]["message"].as_str())
                .unwrap_or("unknown error");
            return Err(format!("The model request failed: {message}"));
        }
        _ => {}
    }
    Ok(())
}

fn parse(text: &str) -> Result<ModelTurn, String> {
    let value: Value = serde_json::from_str(text).map_err(|_| http::UNREADABLE)?;
    if value.get("error").is_some_and(|e| !e.is_null()) {
        return Err(format!(
            "The model request failed: {}",
            http::error_detail(text)
        ));
    }
    // A cut-off reply may hold half a tool call, so nothing in it is used.
    match value["status"].as_str() {
        Some("completed") => {}
        Some("incomplete") => return Err("The model's reply was cut off. Try again.".into()),
        Some(_) => return Err("The model did not finish its reply. Try again.".into()),
        None => return Err(http::UNREADABLE.into()),
    }
    let output = value["output"].as_array().ok_or(http::UNREADABLE)?;
    let mut reply = String::new();
    let mut calls = Vec::new();
    for item in output {
        match item["type"].as_str() {
            Some("message") => {
                for part in item["content"].as_array().ok_or(http::UNREADABLE)? {
                    if part["type"] == "refusal" {
                        return Err("The model declined this request.".into());
                    }
                    reply.push_str(part["text"].as_str().unwrap_or_default());
                }
            }
            Some("function_call") => calls.push(ToolCall {
                id: item["call_id"].as_str().ok_or(http::UNREADABLE)?.to_owned(),
                name: item["name"].as_str().ok_or(http::UNREADABLE)?.to_owned(),
                arguments: item["arguments"].as_str().unwrap_or_default().to_owned(),
            }),
            // Other items, such as reasoning, only need replaying.
            _ => {}
        }
    }
    let reply = reply.trim();
    Ok(ModelTurn {
        text: (!reply.is_empty()).then(|| reply.to_owned()),
        calls,
        replay: Value::Array(output.clone()),
        usage: parse_usage(&value),
    })
}

fn parse_usage(value: &Value) -> Option<Usage> {
    let usage = value.get("usage")?.as_object()?;
    let input_tokens = usage
        .get("input_tokens")
        .or_else(|| usage.get("prompt_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = usage
        .get("output_tokens")
        .or_else(|| usage.get("completion_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read_tokens = usage
        .get("input_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(Usage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens: 0,
    })
}

#[cfg(test)]
mod tests;
