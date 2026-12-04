use std::io::{Read, Write};
use std::net::TcpListener;

use super::*;
use crate::llm::ToolSpec;

/// Serves one canned HTTP response and returns the base URL.
fn serve(status: &'static str, reply: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut buffer = [0; 16384];
        let _ = socket.read(&mut buffer).unwrap();
        if status.is_empty() {
            std::thread::sleep(Duration::from_secs(2));
            return;
        }
        write!(
            socket,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        )
        .unwrap();
    });
    url
}

fn ask(endpoint: String) -> Result<ModelTurn, LlmError> {
    let config = Config::parse(&format!(
        "endpoint='{endpoint}'\nmodel='m'\napi_key='sk-secret'"
    ))
    .unwrap();
    let client = OpenAiClient::new(config, Duration::from_millis(500)).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(client.complete(Request {
        on_text: None,
        system: "s",
        messages: &[Message::User("hi".into())],
        tools: &[],
    }))
}

#[test]
fn a_text_reply_is_parsed() {
    let url = serve(
        "200 OK",
        r#"{"choices":[{"message":{"role":"assistant","content":"hello"}}]}"#,
    );
    assert_eq!(ask(url).unwrap().text.as_deref(), Some("hello"));
}

#[test]
fn a_bad_key_is_explained_without_revealing_it() {
    let url = serve(
        "401 Unauthorized",
        r#"{"error":{"message":"bad key sk-secret"}}"#,
    );
    let error = ask(url).unwrap_err().0;
    assert!(
        error.contains("401") && error.contains("settings"),
        "{error}"
    );
    assert!(!error.contains("sk-secret"), "{error}");
}

#[test]
fn server_errors_garbage_and_timeouts_are_errors() {
    assert!(
        ask(serve("500 Oops", "boom"))
            .unwrap_err()
            .0
            .contains("500")
    );
    assert!(ask(serve("200 OK", "<html>")).is_err());
    assert!(ask(serve("", "")).unwrap_err().0.contains("in time"));
}

#[test]
fn the_request_carries_history_and_tools() {
    let turn = parse(
        r#"{"choices":[{"message":{"role":"assistant","content":null,"reasoning":"r",
        "tool_calls":[{"id":"1","type":"function","function":{"name":"open_url","arguments":"{}"}}]}}]}"#,
    )
    .unwrap();
    assert_eq!(turn.calls[0].name, "open_url");
    let messages = [
        Message::User("hi".into()),
        Message::Assistant(turn),
        Message::ToolResult {
            call_id: "1".into(),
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
    assert_eq!(body["messages"][2]["reasoning"], "r");
    assert_eq!(body["messages"][3]["tool_call_id"], "1");
    assert_eq!(body["tools"][0]["function"]["name"], "open_url");
}

#[test]
fn dropping_the_request_closes_the_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut buffer = [0; 16384];
        // Reads the request, then returns zero once the client hangs up.
        loop {
            match socket.read(&mut buffer) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    });
    let config = Config::parse(&format!("endpoint='{url}'")).unwrap();
    let client = OpenAiClient::new(config, Duration::from_secs(30)).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let request = client.complete(Request {
            on_text: None,
            system: "s",
            messages: &[],
            tools: &[],
        });
        // This is what aborting the task does.
        assert!(
            tokio::time::timeout(Duration::from_millis(300), request)
                .await
                .is_err()
        );
        drop(client);
        tokio::time::sleep(Duration::from_millis(200)).await;
    });
    assert!(server.join().unwrap(), "the connection stayed open");
}

#[test]
fn a_streamed_reply_rebuilds_text_and_tool_calls() {
    let seen = std::sync::Mutex::new(String::new());
    let sink = |piece: &str| seen.lock().unwrap().push_str(piece);
    let mut whole = Assembly::default();
    for event in [
        r#"{"choices":[{"delta":{"role":"assistant","reasoning":"thin"}}]}"#,
        r#"{"choices":[{"delta":{"content":"Hel","reasoning":"king"}}]}"#,
        r#"{"choices":[{"delta":{"content":"lo"}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"open_app","arguments":"{\"na"}}]}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"me\":\"Notes\"}"}}]}}]}"#,
    ] {
        whole
            .add(&serde_json::from_str(event).unwrap(), &sink)
            .unwrap();
    }
    let turn = parse(&whole.finish().unwrap()).unwrap();
    assert_eq!(*seen.lock().unwrap(), "Hello");
    assert_eq!(turn.text.as_deref(), Some("Hello"));
    assert_eq!(turn.calls[0].name, "open_app");
    assert_eq!(turn.calls[0].arguments, r#"{"name":"Notes"}"#);
    assert_eq!(turn.replay["reasoning"], "thinking");
    assert_eq!(Assembly::default().finish(), None);
    let failed = whole_error(r#"{"error":{"message":"overloaded"}}"#);
    assert!(failed.contains("overloaded"));
}

fn whole_error(event: &str) -> String {
    Assembly::default()
        .add(&serde_json::from_str(event).unwrap(), &|_: &str| {})
        .unwrap_err()
}
