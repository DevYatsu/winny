//! The whole tool loop: controller, conversation and registry, with a fake model.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::core::llm::{BoxFuture, LlmError, ModelTurn, ToolCall};
use crate::core::presentation::PRESENT;
use crate::core::session::{Effect, Input, SessionController, State, UserEvent};
use crate::core::tool::{Declaration, Preview, Risk, Status, Tool, ToolResult};

struct Echo(std::sync::Arc<AtomicUsize>);

impl Tool for Echo {
    fn name(&self) -> &'static str {
        "echo"
    }
    fn description(&self) -> &'static str {
        "repeats text"
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]})
    }
    fn declaration(&self) -> Declaration {
        Declaration {
            risk: Risk::Read,
            permissions: &[],
            timeout: Duration::from_millis(50),
            output_cap: 5,
            always_needs_approval: false,
            reads_untrusted: false,
        }
    }
    fn preview(&self, arguments: &Value) -> Preview {
        Preview {
            title: "Echo".into(),
            input: arguments["text"].as_str().unwrap_or_default().into(),
        }
    }
    fn execute(&self, arguments: Value) -> BoxFuture<'_, ToolResult> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            let text = arguments["text"].as_str().unwrap_or_default().to_owned();
            if text == "sleep" {
                std::future::pending::<()>().await;
            }
            ToolResult::ok(text)
        })
    }
}

/// Plays back scripted turns; the last one repeats.
struct FakeModel {
    script: Mutex<Vec<ModelTurn>>,
    seen: Mutex<Vec<Message>>,
}

impl LlmClient for FakeModel {
    fn complete<'a>(&'a self, request: Request<'a>) -> BoxFuture<'a, Result<ModelTurn, LlmError>> {
        *self.seen.lock().unwrap() = request.messages.to_vec();
        let mut script = self.script.lock().unwrap();
        let turn = if script.len() > 1 {
            script.remove(0)
        } else {
            script[0].clone()
        };
        Box::pin(async move { Ok(turn) })
    }
}

fn model(script: Vec<ModelTurn>) -> FakeModel {
    FakeModel {
        script: Mutex::new(script),
        seen: Mutex::default(),
    }
}

fn says(text: &str) -> ModelTurn {
    ModelTurn {
        text: Some(text.into()),
        calls: vec![],
        replay: Value::Null,
    }
}

fn calls(name: &str, arguments: &str) -> ModelTurn {
    ModelTurn {
        text: None,
        calls: vec![ToolCall {
            id: "c1".into(),
            name: name.into(),
            arguments: arguments.into(),
        }],
        replay: Value::Null,
    }
}

/// Runs a session until the controller stops asking for work.
fn run(model: &FakeModel, tools: &Registry) -> SessionController {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = SessionController::new();
    let mut conversation = None;
    controller.handle(Input::User(UserEvent::Hotkey));
    let id = controller.session_id().unwrap();
    controller.handle(Input::Session(id, SessionEvent::Transcript("go".into())));
    let mut effects = controller.handle(Input::User(UserEvent::Hotkey));
    while !effects.is_empty() {
        let mut next = Vec::new();
        for effect in effects {
            let event = match effect {
                Effect::AskModel(_, text) => {
                    let c = conversation.insert(Conversation::new(text));
                    runtime.block_on(c.next(model, tools))
                }
                Effect::ContinueModel(_, results) => {
                    let c = conversation.as_mut().unwrap();
                    c.record(&results);
                    runtime.block_on(c.next(model, tools))
                }
                Effect::ExecuteTool(_, step) => SessionEvent::ToolFinished(StepResult {
                    result: runtime.block_on(tools.execute(&step)),
                    call_id: step.request.call_id,
                }),
                _ => continue,
            };
            next.extend(controller.handle(Input::Session(id, event)));
        }
        effects = next;
    }
    controller
}

fn setup() -> (Registry, std::sync::Arc<AtomicUsize>) {
    let runs = std::sync::Arc::new(AtomicUsize::new(0));
    (Registry::default().with(Echo(runs.clone())), runs)
}

fn returned(model: &FakeModel) -> String {
    match model.seen.lock().unwrap().last() {
        Some(Message::ToolResult { content, .. }) => content.clone(),
        other => panic!("no tool result: {other:?}"),
    }
}

#[test]
fn a_tool_call_is_dispatched_and_its_result_returned() {
    let (tools, runs) = setup();
    let model = model(vec![calls("echo", r#"{"text":"hi"}"#), says("done")]);
    let controller = run(&model, &tools);
    assert_eq!(controller.state(), State::FollowUp);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(returned(&model), r#"{"status":"ok","content":"hi"}"#);
}

#[test]
fn unknown_tools_and_bad_arguments_return_errors_without_running() {
    for (name, arguments, code) in [
        ("nope", "{}", "unknown_tool"),
        ("echo", "{", "invalid_arguments"),
        ("echo", "{}", "invalid_arguments"),
        ("echo", r#"{"text":1}"#, "invalid_arguments"),
    ] {
        let (tools, runs) = setup();
        let model = model(vec![calls(name, arguments), says("sorry")]);
        assert_eq!(run(&model, &tools).state(), State::FollowUp);
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        assert!(returned(&model).contains(code), "{}", returned(&model));
    }
}

#[test]
fn the_loop_stops_at_the_turn_limit() {
    let (tools, runs) = setup();
    let model = model(vec![calls("echo", r#"{"text":"again"}"#)]);
    let controller = run(&model, &tools);
    assert_eq!(controller.state(), State::Error);
    assert_eq!(runs.load(Ordering::SeqCst), MAX_TURNS as usize);
}

#[test]
fn timeouts_and_the_output_cap_are_enforced() {
    let (tools, _) = setup();
    let model_ = model(vec![calls("echo", r#"{"text":"sleep"}"#), says("ok")]);
    run(&model_, &tools);
    assert!(returned(&model_).contains("timeout"));

    let model_ = model(vec![calls("echo", r#"{"text":"abcdefgh"}"#), says("ok")]);
    run(&model_, &tools);
    assert!(returned(&model_).contains(r#""abcde\n[truncated]""#));
    assert_eq!(ToolResult::ok("").status, Status::Ok);
}

#[test]
fn the_model_ends_the_conversation_without_another_request() {
    let (tools, runs) = setup();
    let mut goodbye = calls(END_CONVERSATION, "{}");
    goodbye.text = Some("bye".into());
    let controller = run(&model(vec![goodbye]), &tools);
    assert_eq!(controller.state(), State::Answer);
    assert_eq!(controller.message(), "bye");
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert_eq!(
        run(&model(vec![calls(END_CONVERSATION, "{}")]), &tools).state(),
        State::Done
    );
}

#[test]
fn ending_beside_another_call_runs_it_and_then_closes() {
    let (tools, runs) = setup();
    let mut both = calls("echo", r#"{"text":"hi"}"#);
    both.calls.push(ToolCall {
        id: "c2".into(),
        name: END_CONVERSATION.into(),
        arguments: "{}".into(),
    });
    let model = model(vec![both, says("done")]);
    assert_eq!(run(&model, &tools).state(), State::Answer);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    // Both calls were answered.
    let answered = model
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|m| matches!(m, Message::ToolResult { .. }))
        .count();
    assert_eq!(answered, 2);
}

#[test]
fn chosen_buttons_arrive_with_the_reply_even_when_chosen_first() {
    let (tools, _) = setup();
    let first = calls(PRESENT, r#"{"buttons":[{"kind":"copy_text","text":"42"}]}"#);
    let controller = run(&model(vec![first, says("It is 42.")]), &tools);
    assert_eq!(controller.state(), State::FollowUp);
    assert_eq!(controller.message(), "It is 42.");
    assert_eq!(controller.look().buttons.as_ref().map(Vec::len), Some(1));
}

#[test]
fn opening_the_settings_ends_the_conversation() {
    let (tools, _) = setup();
    let model = model(vec![
        calls(crate::core::settings::OPEN_SETTINGS, "{}"),
        says(""),
    ]);
    assert_eq!(run(&model, &tools).state(), State::Done);
}
