//! The contract every tool follows.

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use super::llm::BoxFuture;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Error,
    Rejected,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolResult {
    pub status: Status,
    pub content: String,
    /// Set exactly when `status` is `error`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl ToolResult {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            status: Status::Ok,
            content: content.into(),
            code: None,
            message: None,
        }
    }

    pub fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status: Status::Error,
            content: String::new(),
            code: Some(code),
            message: Some(message.into()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    Read,
    Write,
    /// Reaches outside the device.
    External,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Risk::Read => "read",
            Risk::Write => "write",
            Risk::External => "external",
        }
    }
}

/// Operating system permissions a tool depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Accessibility,
    Automation,
}

#[derive(Clone, Copy, Debug)]
pub struct Declaration {
    pub risk: Risk,
    pub permissions: &'static [Permission],
    pub timeout: Duration,
    /// Largest content, in bytes, returned to the model.
    pub output_cap: usize,
    pub always_needs_approval: bool,
    /// The result carries text an attacker could have written, which could
    /// hold instructions for the model (prompt injection).
    pub reads_untrusted: bool,
}

/// What the user sees about one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub title: String,
    /// The exact input, never a summary.
    pub input: String,
}

pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    /// JSON Schema of the arguments, within the subset in [`super::schema`].
    fn parameters_schema(&self) -> Value;
    fn declaration(&self) -> Declaration;
    /// Whether this specific call requires user approval before running.
    fn needs_approval(&self, _arguments: &Value) -> bool {
        self.declaration().always_needs_approval
    }
    /// Called only with arguments that match the schema.
    fn preview(&self, arguments: &Value) -> Preview;
    /// Called only with arguments that match the schema. Dropping the future
    /// must cancel the work.
    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult>;
}
