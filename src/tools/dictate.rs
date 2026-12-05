//! Inserts dictated or drafted text directly at the cursor in the frontmost
//! application via the clipboard, restoring the user's previous clipboard
//! contents afterward.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::clipboard::{CAP, TextClipboard};
use super::selection::Desktop;
use super::{Declaration, Permission, Preview, Risk, Tool, ToolResult};
use crate::llm::BoxFuture;

const PASTE_WAIT: Duration = Duration::from_millis(400);
const NEEDS_ACCESSIBILITY: &str = "winny needs Accessibility access. Tell the user to allow winny \
     in System Settings, Privacy & Security, Accessibility, then ask again.";

/// Restores the user's previous clipboard contents on drop.
struct Restore<'a> {
    clipboard: &'a dyn TextClipboard,
    previous: Option<String>,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let _ = match &self.previous {
            Some(text) => self.clipboard.write(text),
            None => self.clipboard.clear(),
        };
    }
}

/// Inserts text directly at the cursor in the frontmost app.
pub struct TypeText {
    desktop: Arc<dyn Desktop>,
    clipboard: Arc<dyn TextClipboard>,
}

impl TypeText {
    pub fn new(desktop: Arc<dyn Desktop>, clipboard: Arc<dyn TextClipboard>) -> Self {
        Self { desktop, clipboard }
    }
}

impl Tool for TypeText {
    fn name(&self) -> &'static str {
        "type_text"
    }

    fn description(&self) -> &'static str {
        "Insert text directly at the cursor in the currently focused app without replacing the \
         user's clipboard. Use when the user wants to dictate, type, or write text into the \
         active text field (unlike replace_selection, no text needs to be highlighted first)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "text": {
                    "type": "string",
                    "maxLength": CAP,
                    "description": "Exact cleaned-up text to insert at the cursor"
                }
            },
            "required": ["text"]
        })
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Write,
            permissions: &[Permission::Accessibility],
            timeout: Duration::from_secs(5),
            output_cap: 256,
            always_needs_approval: false,
            reads_untrusted: false,
        }
    }

    fn finishes_silently(&self, _arguments: &Value) -> bool {
        true
    }

    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: "Type text".into(),
            input: arguments["text"].as_str().unwrap_or_default().into(),
        }
    }

    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            let text = arguments["text"].as_str().unwrap_or_default();
            if text.is_empty() {
                return ToolResult::error("invalid_arguments", "text must not be empty");
            }
            if !self.desktop.can_send_keys() {
                return ToolResult::error("no_accessibility", NEEDS_ACCESSIBILITY);
            }
            let _restore = Restore {
                clipboard: self.clipboard.as_ref(),
                previous: self.clipboard.read().unwrap_or_default(),
            };
            if let Err(e) = self.clipboard.write(text) {
                return ToolResult::error("clipboard_unavailable", e);
            }
            if let Err(e) = self.desktop.send_paste() {
                return ToolResult::error("keystroke_failed", e);
            }
            tokio::time::sleep(PASTE_WAIT).await;
            ToolResult::ok(format!("Inserted {} characters.", text.chars().count()))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::tools::{Status, schema};

    struct FakeClipboard(Mutex<Option<String>>);

    impl TextClipboard for FakeClipboard {
        fn read(&self) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn write(&self, text: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(text.to_owned());
            Ok(())
        }
        fn clear(&self) -> Result<(), String> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    struct FakeDesktop {
        allowed: bool,
        pasted: Mutex<Option<String>>,
        clipboard: Arc<FakeClipboard>,
    }

    impl Desktop for FakeDesktop {
        fn can_send_keys(&self) -> bool {
            self.allowed
        }
        fn frontmost_app(&self) -> Option<i32> {
            Some(42)
        }
        fn clipboard_revision(&self) -> i64 {
            1
        }
        fn send_copy(&self) -> Result<(), String> {
            Ok(())
        }
        fn send_paste(&self) -> Result<(), String> {
            *self.pasted.lock().unwrap() = self.clipboard.read().unwrap();
            Ok(())
        }
    }

    #[test]
    fn pastes_text_and_restores_previous_clipboard() {
        let clip = Arc::new(FakeClipboard(Mutex::new(Some("original".into()))));
        let desktop = Arc::new(FakeDesktop {
            allowed: true,
            pasted: Mutex::new(None),
            clipboard: clip.clone(),
        });
        let tool = TypeText::new(desktop.clone(), clip.clone());

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let res = rt.block_on(tool.execute(json!({"text": "Hello, world!"})));
        assert_eq!(res.status, Status::Ok);
        assert_eq!(
            desktop.pasted.lock().unwrap().as_deref(),
            Some("Hello, world!")
        );
        assert_eq!(clip.read().unwrap().as_deref(), Some("original"));
    }

    #[test]
    fn schema_requires_text() {
        let clip = Arc::new(FakeClipboard(Mutex::new(None)));
        let desktop = Arc::new(FakeDesktop {
            allowed: true,
            pasted: Mutex::new(None),
            clipboard: clip.clone(),
        });
        let s = TypeText::new(desktop, clip).parameters_schema();
        assert!(schema::validate(&s, &json!({"text": "hi"})).is_ok());
        assert!(schema::validate(&s, &json!({})).is_err());
    }
}
