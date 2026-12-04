use super::*;
use crate::llm::ToolSpec;

/// The shape Mistral returned for a tool request.
const TOOL_TURN: &str = r#"{"status":"completed","error":null,"output":[
    {"id":"msg_1","type":"message","role":"assistant","status":"completed",
     "content":[{"type":"output_text","text":"Opening it.\n\n","annotations":[]}]},
    {"id":"fc_1","type":"function_call","call_id":"call-1","name":"open_url",
     "arguments":"{\"url\": \"https://github.com\"}","status":"completed"}]}"#;

#[test]
fn text_and_tool_calls_are_parsed() {
    let turn = parse(TOOL_TURN).unwrap();
    assert_eq!(turn.text.as_deref(), Some("Opening it."));
    assert_eq!(turn.calls[0].id, "call-1");
    assert_eq!(turn.calls[0].name, "open_url");
}

#[test]
fn the_request_replays_output_items_and_answers_each_call() {
    let messages = [
        Message::User("open github".into()),
        Message::Assistant(parse(TOOL_TURN).unwrap()),
        Message::ToolResult {
            call_id: "call-1".into(),
            content: "ok".into(),
            is_error: false,
            image: None,
        },
    ];
    let tools = [ToolSpec {
        name: "open_url".into(),
        description: "d".into(),
        parameters: json!({"type": "object"}),
    }];
    let body = body(
        "m",
        &Request {
            on_text: None,
            system: "s",
            messages: &messages,
            tools: &tools,
        },
    );
    assert_eq!(body["instructions"], "s");
    assert_eq!(body["store"], false);
    assert_eq!(body["input"][1]["id"], "msg_1");
    assert_eq!(body["input"][2]["call_id"], "call-1");
    assert_eq!(body["input"][3]["type"], "function_call_output");
    assert_eq!(body["input"][3]["output"], "ok");
    assert_eq!(body["tools"][0]["name"], "open_url");
}

#[test]
fn failed_cut_off_refused_and_unreadable_replies_are_errors() {
    for reply in [
        r#"{"status":"incomplete","output":[]}"#,
        r#"{"status":"failed","output":[]}"#,
        r#"{"status":"completed","error":{"code":"x","message":"boom"},"output":[]}"#,
        r#"{"status":"completed","output":[{"type":"message","content":[{"type":"refusal","refusal":"no"}]}]}"#,
        r#"{"choices":[]}"#,
        "<html>",
    ] {
        assert!(parse(reply).is_err(), "{reply}");
    }
}

#[test]
fn a_streamed_reply_ends_with_the_whole_response() {
    let seen = std::sync::Mutex::new(String::new());
    let sink = |piece: &str| seen.lock().unwrap().push_str(piece);
    let mut last = None;
    for event in [
        r#"{"type":"response.created","response":{"status":"in_progress"}}"#,
        r#"{"type":"response.output_text.delta","delta":"Hi "}"#,
        r#"{"type":"response.output_text.delta","delta":"there"}"#,
        r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":500,"output_tokens":25,"input_tokens_details":{"cached_tokens":400}},"output":[{"type":"message","content":[{"type":"output_text","text":"Hi there"}]}]}}"#,
    ] {
        final_response(serde_json::from_str(event).unwrap(), &sink, &mut last).unwrap();
    }
    assert_eq!(*seen.lock().unwrap(), "Hi there");
    let turn = parse(&last.unwrap()).unwrap();
    assert_eq!(turn.text.as_deref(), Some("Hi there"));
    let usage = turn.usage.unwrap();
    assert_eq!(usage.input_tokens, 500);
    assert_eq!(usage.output_tokens, 25);
    assert_eq!(usage.cache_read_tokens, 400);
    let error = serde_json::json!({"type": "error", "message": "rate limited"});
    assert!(
        final_response(error, &sink, &mut None)
            .unwrap_err()
            .contains("rate limited")
    );
}
