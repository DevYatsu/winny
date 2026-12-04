//! The LLM port, conversation loop, and provider clients.
//!
//! Each provider implements [`LlmClient`] (Strategy pattern).

pub mod agent;
pub mod anthropic;
#[cfg(target_os = "macos")]
pub mod brain;
mod http;
pub mod openai;
pub mod responses;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;

use crate::config::{Config, Provider};

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// JSON text exactly as the model wrote it. It is not yet validated.
    pub arguments: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelTurn {
    pub text: Option<String>,
    pub calls: Vec<ToolCall>,
    /// The provider's own form of this turn, replayed verbatim so that
    /// provider-specific fields (such as reasoning blocks) survive.
    pub replay: Value,
    pub usage: Option<Usage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageAttachment {
    pub media_type: &'static str,
    pub base64: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    User(String),
    Assistant(ModelTurn),
    ToolResult {
        call_id: String,
        content: String,
        is_error: bool,
        image: Option<ImageAttachment>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema of the arguments.
    pub parameters: Value,
}

/// Receives each piece of the reply's text as the model writes it.
pub type TextSink<'a> = &'a (dyn Fn(&str) + Send + Sync);

pub struct Request<'a> {
    pub system: &'a str,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
    /// When set, the reply is streamed and its text reported as it comes.
    pub on_text: Option<TextSink<'a>>,
}

/// The message says what failed and what to do. It never contains the API key.
#[derive(Clone, Debug, PartialEq)]
pub struct LlmError(pub String);

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait LlmClient: Send + Sync {
    fn complete<'a>(&'a self, request: Request<'a>) -> BoxFuture<'a, Result<ModelTurn, LlmError>>;
}

/// The client for the configured provider (Strategy pattern).
pub fn client(config: Config) -> Result<Arc<dyn LlmClient>, LlmError> {
    Ok(match config.provider {
        Provider::OpenAi => Arc::new(openai::OpenAiClient::new(config, http::TIMEOUT)?),
        Provider::Responses => Arc::new(responses::ResponsesClient::new(config, http::TIMEOUT)?),
        Provider::Anthropic => Arc::new(anthropic::AnthropicClient::new(config, http::TIMEOUT)?),
    })
}
