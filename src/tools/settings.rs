//! `open_settings`: lets the model open winny's settings window.

use std::time::Duration;

use serde_json::{Value, json};

use crate::app;
use crate::config::settings::OPEN_SETTINGS;
use crate::llm::BoxFuture;
use crate::tools::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::ui::settings_window::{self, Purpose};

/// Lets the model open the window for phrasings the local check misses.
pub struct OpenSettings;

impl Tool for OpenSettings {
    fn name(&self) -> &'static str {
        OPEN_SETTINGS
    }

    fn description(&self) -> &'static str {
        "Open winny's own settings window. It holds the AI provider, endpoint, model, API key, \
         speech recognition language and hotkey. Call it whenever the user wants to see or \
         change any of these, or says winny misunderstands their language, or asks for \
         winny's settings in any words. Not for another app's settings, nor the Mac's \
         System Settings: open those with open_app."
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Write,
            permissions: &[],
            timeout: Duration::from_secs(5),
            output_cap: 256,
            always_needs_approval: false,
            reads_untrusted: false,
        }
    }

    fn preview(&self, _arguments: &Value) -> Preview {
        Preview {
            title: "Open settings".into(),
            input: String::new(),
        }
    }

    fn execute(&self, _arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async {
            app::on_main(|_| settings_window::open(Purpose::Settings));
            ToolResult::ok("The settings window is open. Reply with no text.")
        })
    }
}
