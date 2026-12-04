use std::sync::Mutex;

use super::*;
use crate::core::llm::ToolCall;
use crate::core::registry::Registry;
use crate::core::session::{Step, StepId};
use crate::core::tool::Status;

#[derive(Default)]
struct Fake(Mutex<Option<String>>);

impl TextClipboard for Fake {
    fn read(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn write(&self, text: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(text.into());
        Ok(())
    }
    fn clear(&self) -> Result<(), String> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

fn call(registry: &Registry, name: &str, arguments: Value) -> ToolResult {
    let request = registry.prepare(&ToolCall {
        id: "1".into(),
        name: name.into(),
        arguments: arguments.to_string(),
    });
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(registry.execute(&Step {
            id: StepId(1),
            request,
        }))
}

fn setup() -> (Arc<Fake>, Registry) {
    let fake = Arc::new(Fake::default());
    let registry = Registry::default()
        .with(GetClipboard(fake.clone()))
        .with(SetClipboard(fake.clone()));
    (fake, registry)
}

#[test]
fn writes_then_reads_text() {
    let (_, registry) = setup();
    call(&registry, "set_clipboard", json!({"text": "bonjour"}));
    assert_eq!(
        call(&registry, "get_clipboard", json!({})).content,
        "bonjour"
    );
}

#[test]
fn an_empty_clipboard_is_a_clear_error() {
    let (_, registry) = setup();
    let result = call(&registry, "get_clipboard", json!({}));
    assert_eq!(
        (result.status, result.code),
        (Status::Error, Some("no_text"))
    );
}

#[test]
fn text_is_capped_in_both_directions() {
    let (fake, registry) = setup();
    *fake.0.lock().unwrap() = Some("é".repeat(CAP));
    let read = call(&registry, "get_clipboard", json!({}));
    assert!(read.content.len() < CAP + 20 && read.content.ends_with("[truncated]"));
    let write = call(&registry, "set_clipboard", json!({"text": "é".repeat(CAP)}));
    assert_eq!(write.code, Some("too_large"));
}

#[test]
fn risk_labels_and_trust() {
    let (fake, _) = setup();
    let get = GetClipboard(fake.clone()).declaration();
    let set = SetClipboard(fake).declaration();
    assert_eq!((get.risk, get.reads_untrusted), (Risk::Read, true));
    assert_eq!((set.risk, set.reads_untrusted), (Risk::Write, false));
}
