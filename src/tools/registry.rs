//! Holds the tools and dispatches calls. Adding a tool means registering it:
//! nothing here changes (Open/Closed principle).

use std::sync::Arc;

use serde_json::Value;

use super::schema;
use super::{Risk, Tool, ToolResult};
use crate::llm::{ToolCall, ToolSpec};
use crate::session::{Step, ToolRequest};

#[derive(Default)]
pub struct Registry {
    tools: Vec<Arc<dyn Tool>>,
}

impl Registry {
    pub fn with(mut self, tool: impl Tool + 'static) -> Self {
        self.tools.push(Arc::new(tool));
        self
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools
            .iter()
            .map(|t| {
                let mut parameters = t.parameters_schema();
                parameters["additionalProperties"] = Value::Bool(false);
                ToolSpec {
                    name: t.name().into(),
                    description: t.description().into(),
                    parameters,
                }
            })
            .collect()
    }

    /// Turns a model's call into what the controller and the UI need. A call
    /// that cannot run still becomes a request, so that executing it returns
    /// the error to the model.
    pub fn prepare(&self, call: &ToolCall) -> ToolRequest {
        let (title, input, risk, needs_approval, reads_untrusted, finishes_silently) =
            match self.resolve(&call.name, &call.arguments) {
                Ok((tool, arguments)) => {
                    let preview = tool.preview(&arguments);
                    let declaration = tool.declaration();
                    (
                        preview.title,
                        preview.input,
                        declaration.risk,
                        tool.needs_approval(&arguments),
                        declaration.reads_untrusted,
                        tool.finishes_silently(&arguments),
                    )
                }
                Err(_) => (
                    format!("Invalid call to {}", call.name),
                    call.arguments.clone(),
                    Risk::Read,
                    false,
                    false,
                    false,
                ),
            };
        ToolRequest {
            call_id: call.id.clone(),
            tool: call.name.clone(),
            arguments: call.arguments.clone(),
            title,
            input,
            risk,
            needs_approval,
            reads_untrusted,
            finishes_silently,
        }
    }

    /// Validates the arguments, then runs the tool within its declared limits.
    pub async fn execute(&self, step: &Step) -> ToolResult {
        let (tool, arguments) = match self.resolve(&step.request.tool, &step.request.arguments) {
            Ok(resolved) => resolved,
            Err(error) => return error,
        };
        let declaration = tool.declaration();
        let mut result = tokio::time::timeout(declaration.timeout, tool.execute(arguments))
            .await
            .unwrap_or_else(|_| {
                ToolResult::error(
                    "timeout",
                    format!("stopped after {} s", declaration.timeout.as_secs()),
                )
            });
        truncate(&mut result.content, declaration.output_cap);
        result
    }

    fn resolve(&self, name: &str, arguments: &str) -> Result<(&dyn Tool, Value), ToolResult> {
        let tool = self
            .tools
            .iter()
            .find(|t| t.name() == name)
            .ok_or_else(|| ToolResult::error("unknown_tool", format!("no tool named {name}")))?;
        // Models send an empty string for a tool without arguments.
        let text = if arguments.trim().is_empty() {
            "{}"
        } else {
            arguments
        };
        let arguments: Value = serde_json::from_str(text)
            .map_err(|e| ToolResult::error("invalid_arguments", format!("not valid JSON: {e}")))?;
        schema::validate(&tool.parameters_schema(), &arguments)
            .map_err(|e| ToolResult::error("invalid_arguments", e))?;
        Ok((tool.as_ref(), arguments))
    }
}

/// Cuts `text` to at most `cap` bytes on a character boundary and says so.
pub fn truncate(text: &mut String, cap: usize) {
    if text.len() > cap {
        text.truncate(text.floor_char_boundary(cap));
        text.push_str("\n[truncated]");
    }
}
