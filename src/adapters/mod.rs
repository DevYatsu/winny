//! Adapters that are portable across Unix systems.

pub mod anthropic;
pub mod config_file;
mod http;
pub mod openai;
pub mod responses;
pub mod tools;
pub mod window_store;

use std::sync::Arc;

use crate::core::config::{Config, Provider};
use crate::core::llm::{LlmClient, LlmError};

/// The client for the configured provider (Strategy pattern).
pub fn llm_client(config: Config) -> Result<Arc<dyn LlmClient>, LlmError> {
    Ok(match config.provider {
        Provider::OpenAi => Arc::new(openai::OpenAiClient::new(config, http::TIMEOUT)?),
        Provider::Responses => Arc::new(responses::ResponsesClient::new(config, http::TIMEOUT)?),
        Provider::Anthropic => Arc::new(anthropic::AnthropicClient::new(config, http::TIMEOUT)?),
    })
}
