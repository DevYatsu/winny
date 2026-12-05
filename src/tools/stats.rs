//! `open_stats`: lets the model open winny's stats window.

use std::time::Duration;

use serde_json::{Value, json};

use crate::app;
use crate::llm::BoxFuture;
use crate::stats::OPEN_STATS;
use crate::tools::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::ui::stats_window;

/// Lets the model open the stats window for any natural phrasing asking about
/// winny's usage, tokens, latency, or tool statistics.
pub struct OpenStats;

impl Tool for OpenStats {
    fn name(&self) -> &'static str {
        OPEN_STATS
    }

    fn description(&self) -> &'static str {
        "Open winny's statistics window (sessions, model turns, token usage, latency, tool calls, \
         and workspace inventory). Use whenever the user asks to see winny's stats, usage, or \
         metrics."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Read,
            permissions: &[],
            timeout: Duration::from_secs(5),
            output_cap: 256,
            always_needs_approval: false,
            reads_untrusted: false,
        }
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, _arguments: &Value) -> Preview {
        Preview {
            title: "Open stats".into(),
            input: String::new(),
        }
    }

    fn execute(&self, _arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async {
            app::on_main(|_| stats_window::open());
            ToolResult::ok("The stats window is open. Reply with no text.")
        })
    }
}
