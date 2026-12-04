use super::*;
use crate::llm::ToolSpec;

const TOOL_TURN: &str = r#"{"stop_reason":"tool_use","content":[
    {"type":"thinking","thinking":"","signature":"sig"},
    {"type":"tool_use","id":"a","name":"open_url","input":{"url":"https://github.com"}},
    {"type":"tool_use","id":"b","name":"get_clipboard","input":{}}]}"#;

#[test]
fn tool_calls_are_parsed() {
    let turn = parse(TOOL_TURN).unwrap();
    assert_eq!(turn.calls.len(), 2);
    assert_eq!(turn.calls[0].arguments, r#"{"url":"https://github.com"}"#);
    assert_eq!(turn.text, None);
}

#[test]
fn the_request_replays_the_turn_and_groups_results() {
    let result = |id: &str, is_error| Message::ToolResult {
        call_id: id.into(),
        content: "r".into(),
        is_error,
        image: None,
    };
    let messages = [
        Message::User("hi".into()),
        Message::Assistant(parse(TOOL_TURN).unwrap()),
        result("a", false),
        result("b", true),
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
    assert_eq!(body["system"][0]["text"], "s");
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(body["messages"].as_array().unwrap().len(), 3);
    assert_eq!(body["messages"][1]["content"][0]["signature"], "sig");
    assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "a");
    assert_eq!(body["messages"][2]["content"][1]["is_error"], true);
    assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
    assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
}

#[test]
fn refusals_and_cut_off_tool_calls_do_not_run() {
    assert!(parse(r#"{"stop_reason":"refusal","content":[]}"#).is_err());
    let cut = TOOL_TURN.replace(
        "\"stop_reason\":\"tool_use\"",
        "\"stop_reason\":\"max_tokens\"",
    );
    assert!(parse(&cut).is_err());
}

#[test]
fn blocks_from_a_declining_model_are_dropped() {
    let turn = parse(
        r#"{"stop_reason":"end_turn","content":[
        {"type":"thinking","thinking":""},
        {"type":"tool_use","id":"x","name":"run_command","input":{}},
        {"type":"fallback"},
        {"type":"text","text":"ok"}]}"#,
    )
    .unwrap();
    assert!(turn.calls.is_empty());
    assert_eq!(turn.replay.as_array().unwrap().len(), 2);
}

#[test]
fn fallback_is_requested_only_where_it_exists() {
    let uses = |text: &str| {
        AnthropicClient::new(Config::parse(text).unwrap(), http::TIMEOUT)
            .unwrap()
            .uses_fallback()
    };
    assert!(uses("provider='anthropic'"));
    assert!(!uses("provider='anthropic'\nmodel='claude-haiku-5-5'"));
    assert!(!uses(
        "provider='anthropic'\nendpoint='http://localhost:1/v1'"
    ));
}

#[test]
fn a_streamed_reply_rebuilds_blocks_for_replay() {
    let seen = std::sync::Mutex::new(String::new());
    let sink = |piece: &str| seen.lock().unwrap().push_str(piece);
    let mut whole = Assembly::default();
    for event in [
        r#"{"type":"message_start","message":{"role":"assistant","content":[],"stop_reason":null,"usage":{"input_tokens":100,"cache_read_input_tokens":80,"cache_creation_input_tokens":20}}}"#,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Opening"}}"#,
        r#"{"type":"content_block_stop","index":1}"#,
        r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t1","name":"open_app","input":{}}}"#,
        r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"name\":"}}"#,
        r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"Notes\"}"}}"#,
        r#"{"type":"content_block_stop","index":2}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":42}}"#,
    ] {
        whole
            .add(serde_json::from_str(event).unwrap(), &sink)
            .unwrap();
    }
    let turn = parse(&whole.finish().unwrap()).unwrap();
    assert_eq!(Assembly::default().finish(), None);
    assert_eq!(*seen.lock().unwrap(), "Opening");
    assert_eq!(turn.text.as_deref(), Some("Opening"));
    assert_eq!(turn.calls[0].arguments, r#"{"name":"Notes"}"#);
    assert_eq!(turn.replay[0]["thinking"], "hmm");
    assert_eq!(turn.replay[0]["signature"], "sig");
    let usage = turn.usage.unwrap();
    assert_eq!(usage.input_tokens, 100);
    assert_eq!(usage.output_tokens, 42);
    assert_eq!(usage.cache_read_tokens, 80);
    assert_eq!(usage.cache_write_tokens, 20);
}
