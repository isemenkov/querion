use serde_json::{Value, json};

use super::*;
use crate::framer::Framer;
use crate::protocol::Position;

fn init() -> Init {
    Init {
        process_id: Some(42),
        client_name: "glyph".to_owned(),
        client_version: Some("0.1.29".to_owned()),
        root_uri: "file:///w".to_owned(),
        root_name: "w".to_owned(),
        initialization_options: Some(json!({"check": {"command": "clippy"}})),
    }
}

/// Every message the client queued, decoded.
fn sent(client: &mut Client) -> Vec<Value> {
    Framer::new()
        .feed(&client.outgoing())
        .into_iter()
        .map(|body| {
            let body = body.unwrap_or_else(|err| panic!("{err}"));
            serde_json::from_slice(&body).unwrap_or_else(|err| panic!("{err}"))
        })
        .collect()
}

fn methods(messages: &[Value]) -> Vec<&str> {
    messages
        .iter()
        .map(|message| message["method"].as_str().unwrap_or("<answer>"))
        .collect()
}

fn receive(client: &mut Client, message: &Value) -> Vec<Event> {
    client.receive(message.to_string().as_bytes())
}

fn answer_initialize(client: &mut Client, capabilities: &Value) -> Vec<Event> {
    receive(
        client,
        &json!({"jsonrpc": "2.0", "id": 1, "result": {"capabilities": capabilities}}),
    )
}

fn ready(capabilities: &Value) -> Client {
    let mut client = Client::new(init());
    sent(&mut client);
    answer_initialize(&mut client, capabilities);
    sent(&mut client);
    client
}

const INCREMENTAL: &str = r#"{"positionEncoding": "utf-8", "textDocumentSync": {"openClose": true, "change": 2, "save": {}}}"#;

fn incremental() -> Value {
    serde_json::from_str(INCREMENTAL).unwrap_or_default()
}

#[test]
fn initialize_offers_encodings_sync_and_diagnostics() {
    let mut client = Client::new(init());
    assert!(!client.is_ready());
    let messages = sent(&mut client);
    assert_eq!(
        messages,
        [json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "processId": 42,
                "clientInfo": {"name": "glyph", "version": "0.1.29"},
                "rootUri": "file:///w",
                "initializationOptions": {"check": {"command": "clippy"}},
                "capabilities": {
                    "general": {"positionEncodings": ["utf-8", "utf-16"]},
                    "textDocument": {
                        "synchronization": {"didSave": true},
                        "publishDiagnostics": {"versionSupport": true}
                    }
                },
                "workspaceFolders": [{"uri": "file:///w", "name": "w"}]
            }
        })]
    );
    assert_eq!(client.outgoing(), Vec::<u8>::new());
}

#[test]
fn documents_wait_for_the_handshake() {
    let mut client = Client::new(init());
    sent(&mut client);
    client.did_open("file:///w/a.rs", "rust", 0, ["fn a", "() {}\n"]);
    client.did_save("file:///w/a.rs");
    assert_eq!(sent(&mut client), Vec::<Value>::new());
    let events = answer_initialize(&mut client, &incremental());
    assert_eq!(
        events,
        [Event::Ready {
            encoding: PositionEncoding::Utf8,
            sync: Sync::Incremental,
            server: None,
        }]
    );
    assert!(client.is_ready());
    let messages = sent(&mut client);
    assert_eq!(
        methods(&messages),
        [
            "initialized",
            "textDocument/didOpen",
            "textDocument/didSave"
        ]
    );
    assert_eq!(messages[0]["params"], json!({}));
    assert_eq!(
        messages[1]["params"],
        json!({"textDocument": {"uri": "file:///w/a.rs", "languageId": "rust", "version": 0, "text": "fn a() {}\n"}})
    );
    assert_eq!(
        messages[2]["params"],
        json!({"textDocument": {"uri": "file:///w/a.rs"}})
    );
}

#[test]
fn open_text_is_escaped_piece_by_piece() {
    let mut client = ready(&incremental());
    client.did_open("file:///w/q\"", "rust", 3, ["\"\\", "\n\té\u{1}", ""]);
    let messages = sent(&mut client);
    assert_eq!(
        messages[0]["params"]["textDocument"]["text"],
        "\"\\\n\té\u{1}"
    );
    assert_eq!(
        messages[0]["params"]["textDocument"]["uri"],
        "file:///w/q\""
    );
    assert_eq!(messages[0]["params"]["textDocument"]["version"], 3);
}

#[test]
fn the_encoding_is_the_servers_choice_or_utf16() {
    for (named, encoding) in [
        (json!("utf-8"), PositionEncoding::Utf8),
        (json!("utf-16"), PositionEncoding::Utf16),
        (json!("utf-32"), PositionEncoding::Utf32),
        (json!("ucs-2"), PositionEncoding::Utf16),
        (Value::Null, PositionEncoding::Utf16),
    ] {
        let client = ready(&json!({"positionEncoding": named, "textDocumentSync": 2}));
        assert_eq!(client.encoding(), encoding, "{named}");
    }
    assert_eq!(Client::new(init()).encoding(), PositionEncoding::Utf16);
}

#[test]
fn changes_follow_the_sync_kind() {
    let range = Range {
        start: Position::new(0, 1),
        end: Position::new(0, 2),
    };
    let change = || {
        vec![TextChange {
            range: Some(range),
            text: "x".to_owned(),
        }]
    };
    let mut none = ready(&json!({"textDocumentSync": 0}));
    assert_eq!(none.sync(), Sync::None);
    none.did_change("file:///a", 1, change());
    none.did_change_full("file:///a", 1, ["a"]);
    assert_eq!(sent(&mut none), Vec::<Value>::new());
    let mut absent = ready(&json!({}));
    assert_eq!(absent.sync(), Sync::None);
    absent.did_save("file:///a");
    assert_eq!(sent(&mut absent), Vec::<Value>::new());

    let mut full = ready(&json!({"textDocumentSync": 1}));
    assert_eq!(full.sync(), Sync::Full);
    full.did_change_full("file:///a", 2, ["ab", "\"c"]);
    full.did_save("file:///a");
    let messages = sent(&mut full);
    assert_eq!(
        methods(&messages),
        ["textDocument/didChange", "textDocument/didSave"]
    );
    assert_eq!(
        messages[0]["params"],
        json!({"textDocument": {"uri": "file:///a", "version": 2}, "contentChanges": [{"text": "ab\"c"}]})
    );

    let mut incremental = ready(&incremental());
    incremental.did_change("file:///a", 3, change());
    incremental.did_change("file:///a", 4, Vec::new());
    let messages = sent(&mut incremental);
    assert_eq!(
        messages,
        [json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {"uri": "file:///a", "version": 3},
                "contentChanges": [{"range": {"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 2}}, "text": "x"}]
            }
        })]
    );
    let mut options = ready(&json!({"textDocumentSync": {"change": 9, "save": false}}));
    assert_eq!(options.sync(), Sync::None);
    options.did_save("file:///a");
    options.did_close("file:///a");
    assert_eq!(methods(&sent(&mut options)), ["textDocument/didClose"]);
    let saving = ready(&json!({"textDocumentSync": {"change": 1, "save": true}}));
    assert_eq!(saving.sync(), Sync::Full);
}

#[test]
fn every_server_request_is_answered() {
    let mut client = ready(&incremental());
    for request in [
        json!({"jsonrpc": "2.0", "id": 5, "method": "window/workDoneProgress/create", "params": {"token": "t"}}),
        json!({"jsonrpc": "2.0", "id": "r", "method": "client/registerCapability", "params": {"registrations": []}}),
        json!({"jsonrpc": "2.0", "id": 6, "method": "workspace/configuration", "params": {"items": [{"section": "a"}, {}]}}),
        json!({"jsonrpc": "2.0", "id": 7, "method": "workspace/configuration"}),
        json!({"jsonrpc": "2.0", "id": 8, "method": "workspace/applyEdit", "params": {}}),
    ] {
        assert_eq!(receive(&mut client, &request), []);
    }
    assert_eq!(
        sent(&mut client),
        [
            json!({"jsonrpc": "2.0", "id": 5, "result": null}),
            json!({"jsonrpc": "2.0", "id": "r", "result": null}),
            json!({"jsonrpc": "2.0", "id": 6, "result": [null, null]}),
            json!({"jsonrpc": "2.0", "id": 7, "result": []}),
            json!({"jsonrpc": "2.0", "id": 8, "error": {"code": -32601, "message": "workspace/applyEdit is not supported"}}),
        ]
    );
}

#[test]
fn notifications_become_events() {
    let mut client = ready(&incremental());
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": "file:///w/a.rs", "version": 2,
            "diagnostics": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "severity": 1, "message": "bad"}]
        }}),
    );
    let [
        Event::Diagnostics {
            uri,
            version,
            items,
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!(
        (uri.as_str(), *version, items.len()),
        ("file:///w/a.rs", Some(2), 1)
    );
    assert_eq!(
        receive(
            &mut client,
            &json!({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": 3, "message": "hi"}})
        ),
        [Event::Log {
            level: Level::Info,
            text: "hi".to_owned()
        }]
    );
    assert_eq!(
        receive(
            &mut client,
            &json!({"jsonrpc": "2.0", "method": "window/showMessage", "params": {"type": 1, "message": "no"}})
        ),
        [Event::Log {
            level: Level::Error,
            text: "no".to_owned()
        }]
    );
    for kind in [2, 4] {
        let events = receive(
            &mut client,
            &json!({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": kind, "message": "m"}}),
        );
        let level = if kind == 2 { Level::Warn } else { Level::Debug };
        assert_eq!(
            events,
            [Event::Log {
                level,
                text: "m".to_owned()
            }]
        );
    }
    assert_eq!(
        receive(
            &mut client,
            &json!({"jsonrpc": "2.0", "method": "$/progress", "params": {}})
        ),
        []
    );
    assert_eq!(
        receive(
            &mut client,
            &json!({"jsonrpc": "2.0", "method": "window/logMessage"})
        ),
        []
    );
    assert_eq!(sent(&mut client), Vec::<Value>::new());
}

#[test]
fn bad_payloads_are_logged_and_the_stream_goes_on() {
    let mut client = ready(&incremental());
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": 3}}),
    );
    let [
        Event::Log {
            level: Level::Warn,
            text,
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert!(
        text.starts_with("skipped textDocument/publishDiagnostics: "),
        "{text}"
    );
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "method": "window/logMessage", "params": {"type": "x"}}),
    );
    assert!(matches!(
        events.as_slice(),
        [Event::Log {
            level: Level::Warn,
            ..
        }]
    ));
    let events = client.receive(b"{not json");
    let [
        Event::Log {
            level: Level::Warn,
            text,
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert!(text.starts_with("unreadable message: "), "{text}");
    assert!(client.is_ready());
}

#[test]
fn answers_to_unknown_ids_are_dropped() {
    let mut client = ready(&incremental());
    for (id, shown) in [
        (json!(99), "99"),
        (json!("s"), "\"s\""),
        (Value::Null, "null"),
    ] {
        assert_eq!(
            receive(
                &mut client,
                &json!({"jsonrpc": "2.0", "id": id, "result": {}})
            ),
            [Event::Log {
                level: Level::Debug,
                text: format!("answer to unknown request {shown}")
            }]
        );
    }
    assert!(client.is_ready());
}

#[test]
fn a_refused_initialize_fails_and_sends_nothing_more() {
    let mut client = Client::new(init());
    sent(&mut client);
    client.did_open("file:///a", "rust", 0, ["x"]);
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32603, "message": "no workspace"}}),
    );
    assert_eq!(events, [Event::Failed("no workspace".to_owned())]);
    client.did_open("file:///b", "rust", 0, ["x"]);
    assert_eq!(sent(&mut client), Vec::<Value>::new());
    assert!(!client.is_ready());
    assert_eq!(client.shutdown(), [Event::Exited]);
    assert_eq!(methods(&sent(&mut client)), ["exit"]);
}

#[test]
fn an_unreadable_initialize_answer_fails() {
    for result in [Value::Null, json!({"capabilities": 3})] {
        let mut client = Client::new(init());
        sent(&mut client);
        let events = receive(
            &mut client,
            &json!({"jsonrpc": "2.0", "id": 1, "result": result}),
        );
        let [Event::Failed(reason)] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert!(
            reason == "initialize answered with null"
                || reason.starts_with("unreadable initialize answer: "),
            "{reason}"
        );
    }
}

#[test]
fn server_info_names_the_server() {
    let mut client = Client::new(init());
    sent(&mut client);
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "id": 1, "result": {"capabilities": {}, "serverInfo": {"name": "rust-analyzer", "version": "1.0"}}}),
    );
    assert!(matches!(
        events.as_slice(),
        [Event::Ready { server: Some(name), .. }] if name == "rust-analyzer 1.0"
    ));
    let mut bare = Client::new(init());
    sent(&mut bare);
    let events = receive(
        &mut bare,
        &json!({"jsonrpc": "2.0", "id": 1, "result": {"capabilities": {}, "serverInfo": {"name": "x"}}}),
    );
    assert!(matches!(
        events.as_slice(),
        [Event::Ready { server: Some(name), .. }] if name == "x"
    ));
}

#[test]
fn shutdown_then_exit() {
    let mut client = ready(&incremental());
    assert_eq!(client.shutdown(), []);
    assert_eq!(client.shutdown(), []);
    let messages = sent(&mut client);
    assert_eq!(
        messages,
        [json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null})]
    );
    client.did_close("file:///a");
    assert_eq!(sent(&mut client), Vec::<Value>::new());
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "id": 2, "result": null}),
    );
    assert_eq!(events, [Event::Exited]);
    assert_eq!(
        sent(&mut client),
        [json!({"jsonrpc": "2.0", "method": "exit"})]
    );
    assert_eq!(client.shutdown(), []);

    let mut refused = ready(&incremental());
    refused.shutdown();
    sent(&mut refused);
    let events = receive(
        &mut refused,
        &json!({"jsonrpc": "2.0", "id": 2, "error": {"code": 1, "message": "busy"}}),
    );
    assert_eq!(
        events,
        [
            Event::Log {
                level: Level::Warn,
                text: "shutdown failed: busy".to_owned()
            },
            Event::Exited
        ]
    );

    let mut starting = Client::new(init());
    sent(&mut starting);
    starting.did_open("file:///a", "rust", 0, ["x"]);
    assert_eq!(starting.shutdown(), [Event::Exited]);
    assert_eq!(methods(&sent(&mut starting)), ["exit"]);
    assert_eq!(
        answer_initialize(&mut starting, &incremental()),
        [Event::Log {
            level: Level::Debug,
            text: "answer to unknown request 1".to_owned()
        }]
    );
    assert!(!starting.is_ready());
}

#[test]
fn encoding_names() {
    assert_eq!(PositionEncoding::Utf8.name(), "utf-8");
    assert_eq!(PositionEncoding::Utf16.name(), "utf-16");
    assert_eq!(PositionEncoding::Utf32.name(), "utf-32");
    assert_eq!(PositionEncoding::from_name("utf-9"), None);
}
