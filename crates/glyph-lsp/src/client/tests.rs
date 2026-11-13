use serde_json::{Value, json};

use super::*;
use crate::framer::Framer;
use crate::protocol::{
    Command, CompletionItem, CompletionResponse, CompletionTextEdit, Disabled, DocumentChange,
    FormattingOptions, Location, OptionalVersionedDocument, Position, Range, RawJson,
    ResourceOperation, SignatureHelp, TextDocumentEdit, TextEdit, WorkspaceEdit,
};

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
                    "textDocument": crate::protocol::text_document_json(),
                    "workspace": crate::protocol::workspace_json()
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
            features: Features::default(),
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
        json!({"jsonrpc": "2.0", "id": 8, "method": "workspace/codeLens/refresh"}),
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
            json!({"jsonrpc": "2.0", "id": 8, "error": {"code": -32601, "message": "workspace/codeLens/refresh is not supported"}}),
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
            raw,
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!(
        (uri.as_str(), *version, items.len()),
        ("file:///w/a.rs", Some(2), 1)
    );
    let kept: Vec<Value> = raw
        .iter()
        .map(|item| serde_json::from_str(&item.0).unwrap_or_default())
        .collect();
    assert_eq!(
        kept,
        [
            json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "severity": 1, "message": "bad"})
        ]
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

const FEATURES: &str = r#"{"positionEncoding": "utf-16", "textDocumentSync": 2, "hoverProvider": true, "completionProvider": {"triggerCharacters": [".", ":"], "resolveProvider": true}, "signatureHelpProvider": {"triggerCharacters": ["(", ","], "retriggerCharacters": [")"]}}"#;

fn featured() -> Client {
    ready(&serde_json::from_str(FEATURES).unwrap_or_default())
}

fn answer(client: &mut Client, id: i64, result: &Value) -> Vec<Event> {
    receive(
        client,
        &json!({"jsonrpc": "2.0", "id": id, "result": result}),
    )
}

fn request_id(message: &Value) -> i64 {
    message["id"].as_i64().unwrap_or_default()
}

#[test]
fn features_come_from_the_server_capabilities() {
    let mut client = Client::new(init());
    sent(&mut client);
    let events = answer_initialize(
        &mut client,
        &serde_json::from_str(FEATURES).unwrap_or_default(),
    );
    let expected = Features {
        hover: true,
        completion: Some(CompletionFeature {
            triggers: vec![".".to_owned(), ":".to_owned()],
            resolve: true,
        }),
        signature: Some(SignatureFeature {
            triggers: vec!["(".to_owned(), ",".to_owned()],
            retriggers: vec![")".to_owned()],
        }),
        ..Features::default()
    };
    assert!(matches!(&events[..], [Event::Ready { features, .. }] if *features == expected));
    assert_eq!(client.features(), &expected);
    for (hover, on) in [
        (json!(true), true),
        (json!({"workDoneProgress": false}), true),
        (json!(false), false),
    ] {
        let client = ready(&json!({"hoverProvider": hover, "completionProvider": {}}));
        assert_eq!(client.features().hover, on, "{hover}");
        assert_eq!(
            client.features().completion,
            Some(CompletionFeature::default())
        );
        assert_eq!(client.features().signature, None);
    }
    assert_eq!(ready(&json!({})).features(), &Features::default());
}

#[test]
fn requests_before_the_handshake_or_without_the_feature_are_refused() {
    let mut early = Client::new(init());
    sent(&mut early);
    let at = Position::new(0, 1);
    assert_eq!(early.hover("file:///w/a.rs", at), None);
    assert_eq!(
        early.completion("file:///w/a.rs", at, CompletionTrigger::Invoked),
        None
    );
    assert_eq!(
        early.signature_help("file:///w/a.rs", at, SignatureTrigger::Invoked, None),
        None
    );
    assert_eq!(early.resolve(&CompletionItem::default()), None);
    assert_eq!(sent(&mut early), Vec::<Value>::new());
    let mut bare = ready(&incremental());
    assert_eq!(bare.hover("file:///w/a.rs", at), None);
    assert_eq!(
        bare.completion("file:///w/a.rs", at, CompletionTrigger::Invoked),
        None
    );
    assert_eq!(
        bare.signature_help("file:///w/a.rs", at, SignatureTrigger::Invoked, None),
        None
    );
    let mut unresolving = ready(&json!({"completionProvider": {}}));
    assert_eq!(unresolving.resolve(&CompletionItem::default()), None);
    assert_eq!(sent(&mut bare), Vec::<Value>::new());
}

#[test]
fn requests_are_framed_with_their_params() {
    let mut client = featured();
    let at = Position::new(2, 5);
    let hover = client.hover("file:///w/a.rs", at);
    let typed = client.completion(
        "file:///w/a.rs",
        at,
        CompletionTrigger::Character(".".to_owned()),
    );
    let again = client.completion("file:///w/a.rs", at, CompletionTrigger::Incomplete);
    let invoked = client.completion("file:///w/a.rs", at, CompletionTrigger::Invoked);
    let help = SignatureHelp {
        signatures: vec![protocol::SignatureInformation {
            label: "f(a)".to_owned(),
            documentation: None,
            parameters: None,
            active_parameter: None,
        }],
        active_signature: Some(0),
        active_parameter: None,
    };
    let signature = client.signature_help(
        "file:///w/a.rs",
        at,
        SignatureTrigger::Character("(".to_owned()),
        None,
    );
    let retrigger = client.signature_help(
        "file:///w/a.rs",
        at,
        SignatureTrigger::ContentChange,
        Some(help),
    );
    let messages = sent(&mut client);
    assert_eq!(
        methods(&messages),
        [
            "textDocument/hover",
            "textDocument/completion",
            "textDocument/completion",
            "textDocument/completion",
            "textDocument/signatureHelp",
            "textDocument/signatureHelp"
        ]
    );
    let ids: Vec<Option<RequestId>> = messages
        .iter()
        .map(|message| Some(RequestId(request_id(message))))
        .collect();
    assert_eq!(ids, [hover, typed, again, invoked, signature, retrigger]);
    let document = json!({"uri": "file:///w/a.rs"});
    let position = json!({"line": 2, "character": 5});
    assert_eq!(
        messages[0]["params"],
        json!({"textDocument": document, "position": position})
    );
    assert_eq!(
        messages[1]["params"],
        json!({"textDocument": document, "position": position, "context": {"triggerKind": 2, "triggerCharacter": "."}})
    );
    assert_eq!(messages[2]["params"]["context"], json!({"triggerKind": 3}));
    assert_eq!(messages[3]["params"]["context"], json!({"triggerKind": 1}));
    assert_eq!(
        messages[4]["params"]["context"],
        json!({"triggerKind": 2, "triggerCharacter": "(", "isRetrigger": false})
    );
    assert_eq!(
        messages[5]["params"]["context"],
        json!({"triggerKind": 3, "isRetrigger": true, "activeSignatureHelp": {"signatures": [{"label": "f(a)"}], "activeSignature": 0}})
    );
}

#[test]
fn answers_go_to_their_request_by_id() {
    let mut client = featured();
    let at = Position::new(0, 0);
    let hover = client.hover("file:///w/a.rs", at);
    let completion = client.completion("file:///w/a.rs", at, CompletionTrigger::Invoked);
    sent(&mut client);
    let (Some(hover), Some(completion)) = (hover, completion) else {
        panic!("not asked");
    };
    let events = answer(
        &mut client,
        completion.0,
        &json!([{"label": "len", "kind": 2}]),
    );
    assert_eq!(
        events,
        [Event::Completion {
            id: completion,
            incomplete: false,
            items: vec![CompletionItem {
                label: "len".to_owned(),
                kind: Some(2),
                ..CompletionItem::default()
            }],
        }]
    );
    let events = answer(
        &mut client,
        hover.0,
        &json!({"contents": {"kind": "markdown", "value": "**x**"}}),
    );
    assert_eq!(
        events,
        [Event::Hover {
            id: hover,
            contents: Some(Markup {
                markdown: true,
                text: "**x**".to_owned()
            }),
        }]
    );
    let again = answer(&mut client, hover.0, &Value::Null);
    assert!(matches!(
        &again[..],
        [Event::Log {
            level: Level::Debug,
            ..
        }]
    ));
}

#[test]
fn cancel_frames_cancel_request_and_drops_the_answer() {
    let mut client = featured();
    let Some(id) = client.hover("file:///w/a.rs", Position::new(0, 0)) else {
        panic!("not asked");
    };
    sent(&mut client);
    client.cancel(id);
    let messages = sent(&mut client);
    assert_eq!(
        messages,
        [json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": id.0}})]
    );
    client.cancel(id);
    assert_eq!(sent(&mut client), Vec::<Value>::new());
    let events = answer(&mut client, id.0, &json!({"contents": "x"}));
    assert!(matches!(
        &events[..],
        [Event::Log {
            level: Level::Debug,
            ..
        }]
    ));
}

#[test]
fn cancellation_errors_give_no_event_and_others_fail_the_request() {
    let mut client = featured();
    let at = Position::new(0, 0);
    let ids: Vec<RequestId> = (0..3)
        .filter_map(|_| client.hover("file:///w/a.rs", at))
        .collect();
    sent(&mut client);
    let error = |id: RequestId, code: i64| json!({"jsonrpc": "2.0", "id": id.0, "error": {"code": code, "message": "no"}});
    assert_eq!(receive(&mut client, &error(ids[0], -32800)), []);
    assert_eq!(receive(&mut client, &error(ids[1], -32801)), []);
    assert_eq!(
        receive(&mut client, &error(ids[2], -32603)),
        [Event::RequestFailed {
            id: ids[2],
            message: "no".to_owned()
        }]
    );
}

#[test]
fn hover_contents_in_every_form() {
    let mut client = featured();
    let mut hover = |contents: Value| {
        let Some(id) = client.hover("file:///w/a.rs", Position::new(0, 0)) else {
            panic!("not asked");
        };
        match &answer(&mut client, id.0, &contents)[..] {
            [Event::Hover { contents, .. }] => contents.clone(),
            other => panic!("{other:?}"),
        }
    };
    let markdown = |text: &str| {
        Some(Markup {
            markdown: true,
            text: text.to_owned(),
        })
    };
    assert_eq!(
        hover(json!({"contents": {"kind": "plaintext", "value": "a\nb"}})),
        Some(Markup {
            markdown: false,
            text: "a\nb".to_owned()
        })
    );
    assert_eq!(hover(json!({"contents": "*a*"})), markdown("*a*"));
    assert_eq!(
        hover(json!({"contents": {"language": "rust", "value": "fn a()"}})),
        markdown("```rust\nfn a()\n```")
    );
    assert_eq!(
        hover(json!({"contents": ["one", {"language": "c", "value": "x"}, ""]})),
        markdown("one\n\n---\n\n```c\nx\n```")
    );
    assert_eq!(hover(json!({"contents": []})), None);
    assert_eq!(hover(json!({"contents": "  "})), None);
    assert_eq!(hover(Value::Null), None);
    let Some(id) = client.hover("file:///w/a.rs", Position::new(0, 0)) else {
        panic!("not asked");
    };
    assert!(matches!(
        &answer(&mut client, id.0, &json!({"contents": 3}))[..],
        [Event::RequestFailed { message, .. }] if message.starts_with("unreadable answer")
    ));
}

/// A `textDocument/completion` answer of rust-analyzer, cut to three
/// items.
const RUST_ANALYZER_COMPLETION: &str = r#"{"isIncomplete":true,"items":[{"label":"len()","kind":2,"detail":"fn(&self) -> usize","documentation":{"kind":"markdown","value":"Returns the length."},"sortText":"7fffffff","filterText":"len","textEdit":{"range":{"start":{"line":3,"character":6},"end":{"line":3,"character":8}},"newText":"len()"},"additionalTextEdits":[],"data":{"position":{"textDocument":{"uri":"file:///w/src/main.rs"},"position":{"line":3,"character":8}},"imports":[],"version":4,"trigger_character":null,"for_ref":false,"hash":"Ab1/"}},{"label":"HashMap","labelDetails":{"description":"std::collections::HashMap"},"kind":22,"deprecated":false,"preselect":true,"textEdit":{"insert":{"start":{"line":3,"character":6},"end":{"line":3,"character":8}},"replace":{"start":{"line":3,"character":6},"end":{"line":3,"character":10}},"newText":"HashMap"},"additionalTextEdits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"use std::collections::HashMap;\n"}],"tags":[1]},{"label":"loop","kind":14,"insertTextFormat":2,"insertText":"loop {\n    $0\n}","weird":1}]}"#;

#[test]
fn completion_lists_and_rust_analyzer_items_decode() {
    let mut client = featured();
    let Some(id) = client.completion(
        "file:///w/a.rs",
        Position::new(3, 8),
        CompletionTrigger::Invoked,
    ) else {
        panic!("not asked");
    };
    let body = format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{RUST_ANALYZER_COMPLETION}}}"#,
        id.0
    );
    let events = client.receive(body.as_bytes());
    let [
        Event::Completion {
            incomplete, items, ..
        },
    ] = &events[..]
    else {
        panic!("{events:?}");
    };
    assert!(*incomplete);
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].filter_text.as_deref(), Some("len"));
    assert!(matches!(
        &items[0].text_edit,
        Some(CompletionTextEdit::Edit(edit)) if edit.new_text == "len()"
    ));
    assert_eq!(
        items[1]
            .label_details
            .as_ref()
            .and_then(|d| d.description.as_deref()),
        Some("std::collections::HashMap")
    );
    assert!(matches!(
        &items[1].text_edit,
        Some(CompletionTextEdit::InsertReplace(edit)) if edit.insert.end.character == 8 && edit.replace.end.character == 10
    ));
    assert_eq!(
        items[1].additional_text_edits.as_ref().map(Vec::len),
        Some(1)
    );
    assert_eq!(items[1].tags, Some(vec![1]));
    assert_eq!(items[1].preselect, Some(true));
    assert_eq!(items[2].insert_text_format, Some(2));
    assert_eq!(
        items[0].data.as_ref().map(|data| data.0.as_str()),
        Some(
            r#"{"position":{"textDocument":{"uri":"file:///w/src/main.rs"},"position":{"line":3,"character":8}},"imports":[],"version":4,"trigger_character":null,"for_ref":false,"hash":"Ab1/"}"#
        )
    );
    let Some(resolve) = client.resolve(&items[0]) else {
        panic!("not resolved");
    };
    let out = String::from_utf8(client.outgoing()).unwrap_or_default();
    assert!(
        out.contains(r#""method":"completionItem/resolve""#),
        "{out}"
    );
    let last = out;
    assert!(last.contains(r#""data":{"position":{"textDocument":{"uri":"file:///w/src/main.rs"},"position":{"line":3,"character":8}},"imports":[],"version":4,"trigger_character":null,"for_ref":false,"hash":"Ab1/"}"#), "{last}");
    let events = answer(
        &mut client,
        resolve.0,
        &json!({"label": "len()", "documentation": "Length."}),
    );
    assert!(matches!(
        &events[..],
        [Event::Resolved { id, item }] if *id == resolve && item.documentation == Some(protocol::Documentation::Plain("Length.".to_owned()))
    ));
}

#[test]
fn item_defaults_fill_what_items_leave_out() {
    let mut client = featured();
    let mut complete = |result: Value| {
        let Some(id) = client.completion(
            "file:///w/a.rs",
            Position::new(0, 0),
            CompletionTrigger::Invoked,
        ) else {
            panic!("not asked");
        };
        match answer(&mut client, id.0, &result).pop() {
            Some(Event::Completion { items, .. }) => items,
            other => panic!("{other:?}"),
        }
    };
    let range = json!({"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 3}});
    let items = complete(json!({
        "isIncomplete": false,
        "itemDefaults": {"editRange": range, "insertTextFormat": 2, "data": {"d": 1}},
        "items": [
            {"label": "a"},
            {"label": "b", "textEditText": "bb", "insertTextFormat": 1, "data": [2]},
            {"label": "c", "textEdit": {"range": range, "newText": "cc"}}
        ]
    }));
    let edit = |item: &CompletionItem| match &item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => {
            Some((edit.range.start.character, edit.new_text.clone()))
        }
        _ => None,
    };
    assert_eq!(edit(&items[0]), Some((1, "a".to_owned())));
    assert_eq!(edit(&items[1]), Some((1, "bb".to_owned())));
    assert_eq!(edit(&items[2]), Some((1, "cc".to_owned())));
    assert_eq!(items[0].insert_text_format, Some(2));
    assert_eq!(items[1].insert_text_format, Some(1));
    assert_eq!(
        items[0].data.as_ref().map(|d| d.0.as_str()),
        Some(r#"{"d":1}"#)
    );
    assert!(CompletionResponse::decode("3").is_err());
    assert_eq!(items[1].data.as_ref().map(|d| d.0.as_str()), Some("[2]"));
    let insert = json!({"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 2}});
    let items = complete(json!({
        "items": [{"label": "a"}],
        "itemDefaults": {"editRange": {"insert": insert, "replace": range}}
    }));
    assert!(matches!(
        &items[0].text_edit,
        Some(CompletionTextEdit::InsertReplace(edit)) if edit.insert.end.character == 2
    ));
    assert_eq!(complete(Value::Null), []);
    assert_eq!(
        complete(json!([{"label": "x", "kind": 99}]))[0].kind,
        Some(99)
    );
}

/// A `textDocument/signatureHelp` answer of rust-analyzer.
const RUST_ANALYZER_SIGNATURE: &str = r#"{"signatures":[{"label":"fn push(&mut self, value: T)","documentation":{"kind":"markdown","value":"Appends an element."},"parameters":[{"label":[8,17]},{"label":[19,27]}],"activeParameter":1}],"activeSignature":0,"activeParameter":1}"#;

#[test]
fn signature_help_decodes_offset_and_string_labels() {
    let mut client = featured();
    let mut help = |result: Value| {
        let Some(id) = client.signature_help(
            "file:///w/a.rs",
            Position::new(0, 0),
            SignatureTrigger::Invoked,
            None,
        ) else {
            panic!("not asked");
        };
        match answer(&mut client, id.0, &result).pop() {
            Some(Event::SignatureHelp { help, .. }) => help,
            other => panic!("{other:?}"),
        }
    };
    let Some(rust) = help(serde_json::from_str(RUST_ANALYZER_SIGNATURE).unwrap_or_default()) else {
        panic!("no help");
    };
    let signature = &rust.signatures[0];
    assert_eq!(signature.active_parameter, Some(1));
    assert_eq!(
        signature.parameters.as_ref().map(|p| p[1].label.clone()),
        Some(protocol::ParameterLabel::Offsets([19, 27]))
    );
    assert_eq!(rust.active_parameter, Some(1));
    let Some(text) = help(
        json!({"signatures": [{"label": "f(a, b)", "parameters": [{"label": "a"}, {"label": "b", "documentation": "B."}]}]}),
    ) else {
        panic!("no help");
    };
    assert_eq!(
        text.signatures[0]
            .parameters
            .as_ref()
            .map(|p| p[1].label.clone()),
        Some(protocol::ParameterLabel::Text("b".to_owned()))
    );
    assert_eq!(text.active_signature, None);
    assert_eq!(help(Value::Null), None);
    assert_eq!(help(json!({"signatures": []})), None);
}

const NAVIGATING: &str = r#"{"positionEncoding": "utf-16", "textDocumentSync": 2, "definitionProvider": true, "declarationProvider": {"id": "d"}, "typeDefinitionProvider": true, "implementationProvider": {}, "referencesProvider": true, "renameProvider": {"prepareProvider": true}, "codeActionProvider": {"codeActionKinds": ["quickfix"], "resolveProvider": true}, "executeCommandProvider": {"commands": ["rust-analyzer.applyFix"]}, "documentFormattingProvider": true, "documentRangeFormattingProvider": true}"#;

fn navigating() -> Client {
    ready(&serde_json::from_str(NAVIGATING).unwrap_or_default())
}

const URI: &str = "file:///w/a.rs";

fn range(start: (u32, u32), end: (u32, u32)) -> Range {
    Range {
        start: Position::new(start.0, start.1),
        end: Position::new(end.0, end.1),
    }
}

fn text_edit(start: (u32, u32), end: (u32, u32), text: &str) -> TextEdit {
    TextEdit {
        range: range(start, end),
        new_text: text.to_owned(),
    }
}

#[test]
fn navigation_features_come_from_the_providers() {
    let client = navigating();
    let features = client.features();
    assert!(features.definition && features.declaration && features.type_definition);
    assert!(features.implementation && features.references);
    assert_eq!(features.rename, Some(RenameFeature { prepare: true }));
    assert_eq!(
        features.code_action,
        Some(CodeActionFeature { resolve: true })
    );
    assert_eq!(features.commands, ["rust-analyzer.applyFix"]);
    assert!(features.formatting && features.range_formatting);
    let plain = ready(&json!({
        "renameProvider": true,
        "codeActionProvider": true,
        "definitionProvider": false,
        "documentFormattingProvider": {"workDoneProgress": true}
    }));
    let features = plain.features();
    assert_eq!(features.rename, Some(RenameFeature { prepare: false }));
    assert_eq!(
        features.code_action,
        Some(CodeActionFeature { resolve: false })
    );
    assert!(!features.definition && features.formatting && !features.range_formatting);
    assert_eq!(features.commands, Vec::<String>::new());
    let none = ready(&json!({"renameProvider": false, "codeActionProvider": false}));
    assert_eq!(none.features().rename, None);
    assert_eq!(none.features().code_action, None);
}

#[test]
fn navigation_requests_wait_for_the_handshake_and_the_feature() {
    let at = Position::new(0, 1);
    let options = FormattingOptions {
        tab_size: 4,
        insert_spaces: true,
    };
    let command = Command {
        title: "fix".to_owned(),
        command: "rust-analyzer.applyFix".to_owned(),
        arguments: None,
    };
    let raw = RawJson("{}".to_owned());
    let mut early = Client::new(init());
    sent(&mut early);
    let mut bare = ready(&incremental());
    for client in [&mut early, &mut bare] {
        for kind in [
            Goto::Definition,
            Goto::Declaration,
            Goto::TypeDefinition,
            Goto::Implementation,
        ] {
            assert_eq!(client.goto(kind, URI, at), None);
        }
        assert_eq!(client.references(URI, at), None);
        assert_eq!(client.prepare_rename(URI, at), None);
        assert_eq!(client.rename(URI, at, "b"), None);
        assert_eq!(
            client.code_action(URI, range((0, 0), (0, 1)), Vec::new()),
            None
        );
        assert_eq!(client.resolve_code_action(&raw), None);
        assert_eq!(client.execute_command(&command), None);
        assert_eq!(client.formatting(URI, options), None);
        assert_eq!(
            client.range_formatting(URI, range((0, 0), (1, 0)), options),
            None
        );
        assert_eq!(sent(client), Vec::<Value>::new());
    }
    let mut renames = ready(&json!({"renameProvider": true}));
    assert_eq!(renames.prepare_rename(URI, at), None);
    assert!(renames.rename(URI, at, "b").is_some());
    let mut client = navigating();
    let other = Command {
        command: "rust-analyzer.runSingle".to_owned(),
        ..command
    };
    assert_eq!(client.execute_command(&other), None);
}

#[test]
fn navigation_requests_are_framed_with_their_params() {
    let mut client = navigating();
    let at = Position::new(2, 5);
    let position = json!({"textDocument": {"uri": URI}, "position": {"line": 2, "character": 5}});
    for (kind, method) in [
        (Goto::Definition, "textDocument/definition"),
        (Goto::Declaration, "textDocument/declaration"),
        (Goto::TypeDefinition, "textDocument/typeDefinition"),
        (Goto::Implementation, "textDocument/implementation"),
    ] {
        let id = client.goto(kind, URI, at);
        let messages = sent(&mut client);
        assert_eq!(methods(&messages), [method]);
        assert_eq!(messages[0]["params"], position);
        assert_eq!(id, Some(RequestId(request_id(&messages[0]))));
    }
    client.references(URI, at);
    client.prepare_rename(URI, at);
    client.rename(URI, at, "renamed");
    let diagnostic = RawJson(r#"{"range":{"start":{"line":2,"character":0},"end":{"line":2,"character":3}},"message":"m","data":{"k":[1, 2]}}"#.to_owned());
    client.code_action(URI, range((2, 0), (2, 9)), vec![diagnostic]);
    let action = RawJson(r#"{"title":"Import","data":{"id":7,"x":[1, 2.50]}}"#.to_owned());
    client.resolve_code_action(&action);
    client.execute_command(&Command {
        title: "fix".to_owned(),
        command: "rust-analyzer.applyFix".to_owned(),
        arguments: Some(RawJson(r#"[{"a":1}]"#.to_owned())),
    });
    let options = FormattingOptions {
        tab_size: 2,
        insert_spaces: false,
    };
    client.formatting(URI, options);
    client.range_formatting(URI, range((1, 0), (3, 0)), options);
    let out = client.outgoing();
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains(r#""data":{"id":7,"x":[1, 2.50]}"#), "{text}");
    assert!(text.contains(r#""data":{"k":[1, 2]}"#), "{text}");
    let messages: Vec<Value> = Framer::new()
        .feed(&out)
        .into_iter()
        .map(|body| serde_json::from_slice(&body.unwrap_or_default()).unwrap_or_default())
        .collect();
    assert_eq!(
        methods(&messages),
        [
            "textDocument/references",
            "textDocument/prepareRename",
            "textDocument/rename",
            "textDocument/codeAction",
            "codeAction/resolve",
            "workspace/executeCommand",
            "textDocument/formatting",
            "textDocument/rangeFormatting"
        ]
    );
    assert_eq!(
        messages[0]["params"],
        json!({"textDocument": {"uri": URI}, "position": {"line": 2, "character": 5}, "context": {"includeDeclaration": true}})
    );
    assert_eq!(messages[1]["params"], position);
    assert_eq!(messages[2]["params"]["newName"], "renamed");
    assert_eq!(
        messages[3]["params"],
        json!({
            "textDocument": {"uri": URI},
            "range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 9}},
            "context": {
                "diagnostics": [{"range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 3}}, "message": "m", "data": {"k": [1, 2]}}],
                "triggerKind": 1
            }
        })
    );
    assert_eq!(
        messages[5]["params"],
        json!({"command": "rust-analyzer.applyFix", "arguments": [{"a": 1}]})
    );
    assert_eq!(
        messages[6]["params"],
        json!({"textDocument": {"uri": URI}, "options": {"tabSize": 2, "insertSpaces": false}})
    );
    assert_eq!(
        messages[7]["params"]["range"],
        json!({"start": {"line": 1, "character": 0}, "end": {"line": 3, "character": 0}})
    );
}

fn asked(client: &mut Client, ask: impl FnOnce(&mut Client) -> Option<RequestId>) -> i64 {
    let id = ask(client).map_or(0, |id| id.0);
    sent(client);
    id
}

fn location(uri: &str, start: (u32, u32), end: (u32, u32)) -> Location {
    Location {
        uri: uri.to_owned(),
        range: range(start, end),
    }
}

#[test]
fn goto_answers_in_every_form() {
    let mut client = navigating();
    let at = Position::new(0, 0);
    let goto = |client: &mut Client, result: Value| {
        let id = asked(client, |c| c.goto(Goto::Definition, URI, at));
        answer(client, id, &result)
    };
    let one = json!({"uri": "file:///w/b.rs", "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 4}}});
    let events = goto(&mut client, one.clone());
    assert!(matches!(&events[..], [Event::Locations { locations, .. }]
        if *locations == [location("file:///w/b.rs", (1, 2), (1, 4))]));
    let events = goto(
        &mut client,
        json!([one, one, {"uri": URI, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}]),
    );
    assert!(matches!(&events[..], [Event::Locations { locations, .. }]
        if *locations == [location("file:///w/b.rs", (1, 2), (1, 4)), location(URI, (0, 0), (0, 1))]));
    let links = json!([{
        "originSelectionRange": {"start": {"line": 4, "character": 8}, "end": {"line": 4, "character": 11}},
        "targetUri": "file:///w/src/lib.rs",
        "targetRange": {"start": {"line": 0, "character": 0}, "end": {"line": 2, "character": 1}},
        "targetSelectionRange": {"start": {"line": 0, "character": 7}, "end": {"line": 0, "character": 10}}
    }]);
    let events = goto(&mut client, links);
    assert!(matches!(&events[..], [Event::Locations { locations, .. }]
        if *locations == [location("file:///w/src/lib.rs", (0, 7), (0, 10))]));
    let events = goto(&mut client, Value::Null);
    assert!(matches!(&events[..], [Event::Locations { locations, .. }] if locations.is_empty()));
    let events = goto(&mut client, json!(7));
    assert!(matches!(&events[..], [Event::RequestFailed { .. }]));
    let id = asked(&mut client, |c| c.references(URI, at));
    let events = answer(&mut client, id, &json!([]));
    assert!(
        matches!(&events[..], [Event::Locations { id: got, locations }] if got.0 == id && locations.is_empty())
    );
}

#[test]
fn prepare_rename_in_its_three_forms() {
    let mut client = navigating();
    let at = Position::new(0, 0);
    let cases = [
        (
            json!({"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}}),
            Some(Prepared::Range {
                range: range((0, 3), (0, 6)),
                placeholder: None,
            }),
        ),
        (
            json!({"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 2}}, "placeholder": "ab"}),
            Some(Prepared::Range {
                range: range((1, 0), (1, 2)),
                placeholder: Some("ab".to_owned()),
            }),
        ),
        (json!({"defaultBehavior": true}), Some(Prepared::Default)),
        (json!({"defaultBehavior": false}), None),
        (Value::Null, None),
    ];
    for (result, expected) in cases {
        let id = asked(&mut client, |c| c.prepare_rename(URI, at));
        let events = answer(&mut client, id, &result);
        assert!(
            matches!(&events[..], [Event::PrepareRename { prepared, .. }] if *prepared == expected),
            "{result}: {events:?}"
        );
    }
}

#[test]
fn rename_answers_decode_changes_and_document_changes() {
    let mut client = navigating();
    let at = Position::new(0, 0);
    let id = asked(&mut client, |c| c.rename(URI, at, "b"));
    let events = answer(
        &mut client,
        id,
        &json!({"changes": {URI: [{"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 4}}, "newText": "b"}]}}),
    );
    let expected = WorkspaceEdit {
        changes: Some(std::collections::BTreeMap::from([(
            URI.to_owned(),
            vec![text_edit((0, 3), (0, 4), "b")],
        )])),
        document_changes: None,
    };
    assert!(matches!(&events[..], [Event::Rename { edit: Some(edit), .. }] if *edit == expected));
    let id = asked(&mut client, |c| c.rename(URI, at, "b"));
    let events = answer(
        &mut client,
        id,
        &json!({"documentChanges": [
            {"textDocument": {"uri": URI, "version": 3}, "edits": [{"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 4}}, "newText": "b", "annotationId": "x"}]},
            {"textDocument": {"uri": "file:///w/c.rs", "version": null}, "edits": []},
            {"kind": "rename", "oldUri": "file:///w/m.rs", "newUri": "file:///w/n.rs"}
        ]}),
    );
    let [
        Event::Rename {
            edit: Some(edit), ..
        },
    ] = &events[..]
    else {
        panic!("{events:?}");
    };
    let changes = edit.document_changes.clone().unwrap_or_default();
    assert_eq!(
        changes,
        [
            DocumentChange::Edit(TextDocumentEdit {
                text_document: OptionalVersionedDocument {
                    uri: URI.to_owned(),
                    version: Some(3),
                },
                edits: vec![text_edit((0, 3), (0, 4), "b")],
            }),
            DocumentChange::Edit(TextDocumentEdit {
                text_document: OptionalVersionedDocument {
                    uri: "file:///w/c.rs".to_owned(),
                    version: None,
                },
                edits: Vec::new(),
            }),
            DocumentChange::Operation(ResourceOperation {
                kind: "rename".to_owned()
            }),
        ]
    );
    let id = asked(&mut client, |c| c.rename(URI, at, "b"));
    let events = answer(&mut client, id, &Value::Null);
    assert!(matches!(&events[..], [Event::Rename { edit: None, .. }]));
}

#[test]
fn code_actions_mix_commands_and_actions_and_resolve_keeps_data() {
    let mut client = navigating();
    let id = asked(&mut client, |c| {
        c.code_action(URI, range((0, 0), (0, 1)), Vec::new())
    });
    let body = r#"{"jsonrpc":"2.0","id":ID,"result":[{"title":"Run","command":"rust-analyzer.runSingle","arguments":[{"label":"t"}]},{"title":"Import `HashMap`","kind":"quickfix","isPreferred":true,"data":{"codeActionParams":{"x":1},"id":"auto_import:0","version":3}},{"title":"Extract","kind":"refactor.extract","disabled":{"reason":"select an expression"}}]}"#
        .replace("ID", &id.to_string());
    let events = client.receive(body.as_bytes());
    let [Event::CodeActions { actions, .. }] = &events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(actions.len(), 3);
    assert_eq!(actions[0].raw, None);
    assert_eq!(
        actions[0].action.command,
        Some(Command {
            title: "Run".to_owned(),
            command: "rust-analyzer.runSingle".to_owned(),
            arguments: Some(RawJson(r#"[{"label":"t"}]"#.to_owned())),
        })
    );
    assert_eq!(actions[0].action.title, "Run");
    assert_eq!(actions[1].action.is_preferred, Some(true));
    assert_eq!(actions[1].action.kind.as_deref(), Some("quickfix"));
    assert_eq!(
        actions[1].action.data,
        Some(RawJson(
            r#"{"codeActionParams":{"x":1},"id":"auto_import:0","version":3}"#.to_owned()
        ))
    );
    assert_eq!(
        actions[2].action.disabled,
        Some(Disabled {
            reason: "select an expression".to_owned()
        })
    );
    let Some(raw) = actions[1].raw.clone() else {
        panic!("no raw action");
    };
    client.resolve_code_action(&raw);
    let out = String::from_utf8_lossy(&client.outgoing()).into_owned();
    assert!(
        out.contains(r#""params":{"title":"Import `HashMap`","kind":"quickfix","isPreferred":true,"data":{"codeActionParams":{"x":1},"id":"auto_import:0","version":3}}"#),
        "{out}"
    );
    let resolve = id + 1;
    let events = answer(
        &mut client,
        resolve,
        &json!({"title": "Import `HashMap`", "edit": {"changes": {URI: [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "use std::collections::HashMap;\n"}]}}}),
    );
    let [Event::ResolvedAction { action, .. }] = &events[..] else {
        panic!("{events:?}");
    };
    assert!(
        action
            .edit
            .as_ref()
            .is_some_and(|edit| edit.changes.is_some())
    );
    let id = asked(&mut client, |c| {
        c.code_action(URI, range((0, 0), (0, 1)), Vec::new())
    });
    let events = answer(&mut client, id, &Value::Null);
    assert!(matches!(&events[..], [Event::CodeActions { actions, .. }] if actions.is_empty()));
    let id = asked(&mut client, |c| {
        c.execute_command(&Command {
            title: "f".to_owned(),
            command: "rust-analyzer.applyFix".to_owned(),
            arguments: None,
        })
    });
    let events = answer(&mut client, id, &Value::Null);
    assert!(matches!(&events[..], [Event::Executed { id: got }] if got.0 == id));
}

#[test]
fn formatting_answers_are_edits() {
    let mut client = navigating();
    let options = FormattingOptions {
        tab_size: 4,
        insert_spaces: true,
    };
    let id = asked(&mut client, |c| c.formatting(URI, options));
    let events = answer(
        &mut client,
        id,
        &json!([{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 9, "character": 0}}, "newText": "fn a() {}\n"}]),
    );
    assert!(matches!(&events[..], [Event::Formatting { edits, .. }]
        if *edits == [text_edit((0, 0), (9, 0), "fn a() {}\n")]));
    let id = asked(&mut client, |c| {
        c.range_formatting(URI, range((0, 0), (1, 0)), options)
    });
    let events = answer(&mut client, id, &Value::Null);
    assert!(matches!(&events[..], [Event::Formatting { edits, .. }] if edits.is_empty()));
}

#[test]
fn apply_edit_waits_for_its_answer() {
    let mut client = navigating();
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "id": "e1", "method": "workspace/applyEdit", "params": {"label": "fix", "edit": {"changes": {}}}}),
    );
    let id = Id::String("e1".to_owned());
    assert!(matches!(&events[..], [Event::ApplyEdit { id: got, edit }]
        if *got == id && edit.changes == Some(std::collections::BTreeMap::new())));
    assert_eq!(sent(&mut client), Vec::<Value>::new());
    client.answer_apply_edit(&id, Ok(()));
    assert_eq!(
        sent(&mut client),
        [json!({"jsonrpc": "2.0", "id": "e1", "result": {"applied": true}})]
    );
    client.answer_apply_edit(&id, Ok(()));
    assert_eq!(sent(&mut client), Vec::<Value>::new());
    receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "id": 9, "method": "workspace/applyEdit", "params": {"edit": {}}}),
    );
    client.answer_apply_edit(&Id::Number(9), Err("a.rs changed".to_owned()));
    assert_eq!(
        sent(&mut client),
        [
            json!({"jsonrpc": "2.0", "id": 9, "result": {"applied": false, "failureReason": "a.rs changed"}})
        ]
    );
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "id": 10, "method": "workspace/applyEdit", "params": {"edit": 3}}),
    );
    assert!(matches!(
        &events[..],
        [Event::Log {
            level: Level::Warn,
            ..
        }]
    ));
    let messages = sent(&mut client);
    assert_eq!(messages[0]["id"], 10);
    assert_eq!(messages[0]["result"]["applied"], false);
    receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "id": 11, "method": "workspace/applyEdit", "params": {"edit": {}}}),
    );
    client.shutdown();
    let messages = sent(&mut client);
    assert_eq!(
        messages[0],
        json!({"jsonrpc": "2.0", "id": 11, "result": {"applied": false, "failureReason": "the client is shutting down"}})
    );
    assert_eq!(messages[1]["method"], "shutdown");
}

const FILE_OPERATIONS: &str = r#"{"textDocumentSync": 2, "workspace": {"fileOperations": {
    "willRename": {"filters": [
        {"scheme": "file", "pattern": {"glob": "**/*.rs", "matches": "file"}},
        {"scheme": "file", "pattern": {"glob": "**", "matches": "folder"}}
    ]},
    "didCreate": {"filters": [{"pattern": {"glob": "**/*.RS", "options": {"ignoreCase": true}}}]}
}}}"#;

#[test]
fn file_operation_filters_come_from_the_handshake() {
    let capabilities = serde_json::from_str(FILE_OPERATIONS).unwrap_or_default();
    let client = ready(&capabilities);
    let operations = &client.features().file_operations;
    assert_eq!(operations.will_rename.len(), 2);
    assert!(crate::any_matches(
        &operations.will_rename,
        "/w/a.rs",
        false
    ));
    assert!(crate::any_matches(&operations.will_rename, "/w/src", true));
    assert!(!crate::any_matches(
        &operations.will_rename,
        "/w/a.md",
        false
    ));
    assert!(crate::any_matches(&operations.did_create, "/w/a.rs", false));
    assert!(operations.did_rename.is_empty() && operations.did_delete.is_empty());
    assert_eq!(
        ready(&incremental()).features().file_operations,
        FileOperations::default()
    );
}

#[test]
fn will_rename_files_asks_and_its_edit_comes_back() {
    let mut client = ready(&incremental());
    let files = vec![FileRename {
        old_uri: "file:///w/a.rs".to_owned(),
        new_uri: "file:///w/b.rs".to_owned(),
    }];
    assert_eq!(client.will_rename_files(Vec::new()), None);
    let id = client.will_rename_files(files).map_or(0, |id| id.0);
    let messages = sent(&mut client);
    assert_eq!(methods(&messages), ["workspace/willRenameFiles"]);
    assert_eq!(
        messages[0]["params"],
        json!({"files": [{"oldUri": "file:///w/a.rs", "newUri": "file:///w/b.rs"}]})
    );
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "id": id, "result": {"changes": {"file:///w/lib.rs": []}}}),
    );
    assert!(matches!(
        &events[..],
        [Event::WillRename { edit: Some(_), .. }]
    ));
    let id = client
        .will_rename_files(vec![FileRename {
            old_uri: "file:///w/c.rs".to_owned(),
            new_uri: "file:///w/d.rs".to_owned(),
        }])
        .map_or(0, |id| id.0);
    sent(&mut client);
    let events = receive(
        &mut client,
        &json!({"jsonrpc": "2.0", "id": id, "result": null}),
    );
    assert!(matches!(
        &events[..],
        [Event::WillRename { edit: None, .. }]
    ));
}

#[test]
fn file_notifications_name_each_file() {
    let mut client = ready(&incremental());
    client.did_create_files(vec!["file:///w/n.rs".to_owned()]);
    client.did_rename_files(vec![FileRename {
        old_uri: "file:///w/a.rs".to_owned(),
        new_uri: "file:///w/b.rs".to_owned(),
    }]);
    client.did_delete_files(vec!["file:///w/old.rs".to_owned()]);
    client.did_delete_files(Vec::new());
    let messages = sent(&mut client);
    assert_eq!(
        methods(&messages),
        [
            "workspace/didCreateFiles",
            "workspace/didRenameFiles",
            "workspace/didDeleteFiles"
        ]
    );
    assert_eq!(
        messages[0]["params"],
        json!({"files": [{"uri": "file:///w/n.rs"}]})
    );
    assert_eq!(
        messages[2]["params"],
        json!({"files": [{"uri": "file:///w/old.rs"}]})
    );
}
