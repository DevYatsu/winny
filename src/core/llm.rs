//! The LLM port: a provider-neutral conversation and the client interface.
//!
//! Each provider implements [`LlmClient`] (Strategy pattern).

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// JSON text exactly as the model wrote it. It is not yet validated.
    pub arguments: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelTurn {
    pub text: Option<String>,
    pub calls: Vec<ToolCall>,
    /// The provider's own form of this turn, replayed verbatim so that
    /// provider-specific fields (such as reasoning blocks) survive.
    pub replay: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    User(String),
    Assistant(ModelTurn),
    ToolResult {
        call_id: String,
        content: String,
        is_error: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema of the arguments.
    pub parameters: Value,
}

pub struct Request<'a> {
    pub system: &'a str,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
}

/// The message says what failed and what to do. It never contains the API key.
#[derive(Clone, Debug, PartialEq)]
pub struct LlmError(pub String);

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait LlmClient: Send + Sync {
    fn complete<'a>(&'a self, request: Request<'a>) -> BoxFuture<'a, Result<ModelTurn, LlmError>>;
}
