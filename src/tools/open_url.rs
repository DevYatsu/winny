//! Opens a web page in the default browser.

use std::time::Duration;

use serde_json::{Value, json};
use url::Url;

use super::{Declaration, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

pub struct OpenUrl;

/// Returns the normalized address, which is both what is shown and opened.
fn web_address(arguments: &Value) -> Result<Url, String> {
    let text = arguments["url"].as_str().unwrap_or_default();
    let url = Url::parse(text).map_err(|e| format!("not a full URL: {e}"))?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        other => Err(format!("only http and https are allowed, not {other}")),
    }
}

impl Tool for OpenUrl {
    fn name(&self) -> &'static str {
        "open_url"
    }

    fn description(&self) -> &'static str {
        "Open a web page in the user's default browser."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"url": {
                "type": "string",
                "maxLength": 2048,
                "description": "Full URL starting with https:// or http://",
            }},
            "required": ["url"],
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::External,
            permissions: &[],
            timeout: Duration::from_secs(10),
            output_cap: 1024,
            always_needs_approval: false,
            reads_untrusted: false,
        }
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: "Open website".into(),
            input: web_address(arguments).map_or_else(
                |_| arguments["url"].as_str().unwrap_or_default().into(),
                String::from,
            ),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let url = match web_address(&arguments) {
                Ok(url) => url,
                Err(message) => return ToolResult::error("invalid_url", message),
            };
            let target = url.to_string();
            match tokio::task::spawn_blocking(move || open::that(target)).await {
                Ok(Ok(())) => ToolResult::ok(format!("Opened {url}")),
                Ok(Err(e)) => ToolResult::error("open_failed", e.to_string()),
                Err(e) => ToolResult::error("open_failed", e.to_string()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_schemes_are_accepted() {
        assert!(web_address(&json!({"url": "https://github.com"})).is_ok());
        assert!(web_address(&json!({"url": "HTTP://example.com/a"})).is_ok());
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "github.com",
            "x-apple.systempreferences:",
            "",
        ] {
            assert!(web_address(&json!({"url": bad})).is_err(), "{bad}");
        }
    }
}
