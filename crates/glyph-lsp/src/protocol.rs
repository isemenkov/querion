//! The JSON-RPC envelope and the LSP 3.17 messages Glyph sends or reads,
//! in the specification's field names. Reading is lenient: unknown fields
//! are ignored and unknown enum numbers are kept.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

pub const METHOD_NOT_FOUND: i64 = -32601;

/// A request id: a number or a string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Id {
    Number(i64),
    String(String),
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::String(s) => write!(f, "{s:?}"),
        }
    }
}

/// Any incoming message. The payloads stay undecoded until the method,
/// or the request an answer belongs to, says what they are.
#[derive(Debug, Deserialize)]
pub struct Message {
    #[serde(default)]
    pub id: Option<Id>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub params: Option<Box<RawValue>>,
    #[serde(default)]
    pub result: Option<Box<RawValue>>,
    #[serde(default)]
    pub error: Option<ResponseError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseError {
    pub code: i64,
    pub message: String,
}

#[derive(Serialize)]
struct Outgoing<'a, P> {
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<&'a Id>,
    method: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    params: Option<&'a P>,
}

#[derive(Serialize)]
struct Answer<'a> {
    jsonrpc: &'static str,
    id: &'a Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a ResponseError>,
}

/// The body of a request.
#[must_use]
pub fn request<P: Serialize>(id: &Id, method: &str, params: &P) -> Vec<u8> {
    encode(&Outgoing {
        jsonrpc: "2.0",
        id: Some(id),
        method,
        params: Some(params),
    })
}

/// The body of a notification; `None` leaves `params` out.
#[must_use]
pub fn notification<P: Serialize>(method: &str, params: Option<&P>) -> Vec<u8> {
    encode(&Outgoing {
        jsonrpc: "2.0",
        id: None,
        method,
        params,
    })
}

/// The body of an answer to a server's request.
#[must_use]
pub fn response(id: &Id, result: &Result<Value, ResponseError>) -> Vec<u8> {
    let (result, error) = match result {
        Ok(value) => (Some(value), None),
        Err(error) => (None, Some(error)),
    };
    encode(&Answer {
        jsonrpc: "2.0",
        id,
        result: result.or(error.is_none().then_some(&Value::Null)),
        error,
    })
}

fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}

/// A JSON string's body, escaped and without its quotes.
pub(crate) fn push_escaped(out: &mut Vec<u8>, text: &str) {
    let quoted = encode(&text);
    if let Some(inner) = quoted.get(1..quoted.len().saturating_sub(1)) {
        out.extend_from_slice(inner);
    }
}

pub(crate) fn push_string(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&encode(&text));
}

/// Zero-based line and column in the negotiated encoding's code units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

impl Position {
    #[must_use]
    pub const fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub process_id: Option<u32>,
    pub client_info: ClientInfo,
    pub root_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initialization_options: Option<Value>,
    pub capabilities: ClientCapabilities,
    pub workspace_folders: Option<Vec<WorkspaceFolder>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClientInfo {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceFolder {
    pub uri: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientCapabilities {
    pub general: GeneralClientCapabilities,
    pub text_document: TextDocumentClientCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneralClientCapabilities {
    pub position_encodings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocumentClientCapabilities {
    pub synchronization: SynchronizationCapabilities,
    pub publish_diagnostics: PublishDiagnosticsCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SynchronizationCapabilities {
    pub did_save: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishDiagnosticsCapabilities {
    pub version_support: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TextDocumentIdentifier {
    pub uri: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionedTextDocumentIdentifier {
    pub uri: String,
    pub version: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DidChangeTextDocumentParams {
    pub text_document: VersionedTextDocumentIdentifier,
    pub content_changes: Vec<TextDocumentContentChangeEvent>,
}

/// Without `range` the text replaces the whole document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TextDocumentContentChangeEvent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DidSaveTextDocumentParams {
    pub text_document: TextDocumentIdentifier,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DidCloseTextDocumentParams {
    pub text_document: TextDocumentIdentifier,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub capabilities: ServerCapabilities,
    #[serde(default)]
    pub server_info: Option<ServerInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerCapabilities {
    #[serde(default)]
    pub position_encoding: Option<String>,
    #[serde(default)]
    pub text_document_sync: Option<TextDocumentSync>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
}

/// A `TextDocumentSyncKind` alone, or the options.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum TextDocumentSync {
    Kind(SyncKind),
    Options(TextDocumentSyncOptions),
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocumentSyncOptions {
    #[serde(default)]
    pub open_close: Option<bool>,
    #[serde(default)]
    pub change: Option<SyncKind>,
    #[serde(default)]
    pub save: Option<SaveOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SaveOption {
    Bool(bool),
    Options(SaveOptions),
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveOptions {
    #[serde(default)]
    pub include_text: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(from = "i64")]
pub enum SyncKind {
    None,
    Full,
    Incremental,
    Other(i64),
}

impl From<i64> for SyncKind {
    fn from(n: i64) -> Self {
        match n {
            0 => Self::None,
            1 => Self::Full,
            2 => Self::Incremental,
            n => Self::Other(n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PublishDiagnosticsParams {
    pub uri: String,
    #[serde(default)]
    pub version: Option<i32>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Diagnostic {
    pub range: Range,
    #[serde(default)]
    pub severity: Option<Severity>,
    #[serde(default)]
    pub code: Option<Code>,
    #[serde(default)]
    pub source: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(from = "i64")]
pub enum Severity {
    Error,
    Warning,
    Information,
    Hint,
    Other(i64),
}

impl From<i64> for Severity {
    fn from(n: i64) -> Self {
        match n {
            1 => Self::Error,
            2 => Self::Warning,
            3 => Self::Information,
            4 => Self::Hint,
            n => Self::Other(n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(untagged)]
pub enum Code {
    Number(i64),
    String(String),
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::String(s) => f.write_str(s),
        }
    }
}

/// `window/logMessage` and `window/showMessage`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MessageParams {
    #[serde(rename = "type")]
    pub kind: MessageType,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(from = "i64")]
pub enum MessageType {
    Error,
    Warning,
    Info,
    Log,
    Debug,
    Other(i64),
}

impl From<i64> for MessageType {
    fn from(n: i64) -> Self {
        match n {
            1 => Self::Error,
            2 => Self::Warning,
            3 => Self::Info,
            4 => Self::Log,
            5 => Self::Debug,
            n => Self::Other(n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ConfigurationParams {
    pub items: Vec<Value>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn value(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).unwrap_or_else(|err| panic!("{err}"))
    }

    fn decode<'a, T: Deserialize<'a>>(text: &'a str) -> T {
        serde_json::from_str(text).unwrap_or_else(|err| panic!("{err}: {text}"))
    }

    fn position(line: u32, character: u32) -> Position {
        Position::new(line, character)
    }

    #[test]
    fn envelopes_have_the_spec_shape() {
        let id = Id::Number(1);
        assert_eq!(
            value(&request(&id, "shutdown", &Value::Null)),
            json!({"jsonrpc": "2.0", "id": 1, "method": "shutdown", "params": null})
        );
        assert_eq!(
            value(&notification::<Value>("exit", None)),
            json!({"jsonrpc": "2.0", "method": "exit"})
        );
        assert_eq!(
            value(&notification("initialized", Some(&json!({})))),
            json!({"jsonrpc": "2.0", "method": "initialized", "params": {}})
        );
        assert_eq!(
            value(&response(&Id::String("a".to_owned()), &Ok(Value::Null))),
            json!({"jsonrpc": "2.0", "id": "a", "result": null})
        );
        let error = ResponseError {
            code: METHOD_NOT_FOUND,
            message: "x".to_owned(),
        };
        assert_eq!(
            value(&response(&Id::Number(3), &Err(error))),
            json!({"jsonrpc": "2.0", "id": 3, "error": {"code": -32601, "message": "x"}})
        );
        assert_eq!(Id::Number(4).to_string(), "4");
        assert_eq!(Id::String("b".to_owned()).to_string(), "\"b\"");
    }

    #[test]
    fn initialize_params_serialise_in_spec_names() {
        let params = InitializeParams {
            process_id: Some(7),
            client_info: ClientInfo {
                name: "glyph".to_owned(),
                version: Some("0.1".to_owned()),
            },
            root_uri: Some("file:///p".to_owned()),
            initialization_options: None,
            capabilities: ClientCapabilities {
                general: GeneralClientCapabilities {
                    position_encodings: vec!["utf-8".to_owned()],
                },
                text_document: TextDocumentClientCapabilities {
                    synchronization: SynchronizationCapabilities { did_save: true },
                    publish_diagnostics: PublishDiagnosticsCapabilities {
                        version_support: true,
                    },
                },
            },
            workspace_folders: Some(vec![WorkspaceFolder {
                uri: "file:///p".to_owned(),
                name: "p".to_owned(),
            }]),
        };
        assert_eq!(
            serde_json::to_value(&params).ok(),
            Some(json!({
                "processId": 7,
                "clientInfo": {"name": "glyph", "version": "0.1"},
                "rootUri": "file:///p",
                "capabilities": {
                    "general": {"positionEncodings": ["utf-8"]},
                    "textDocument": {
                        "synchronization": {"didSave": true},
                        "publishDiagnostics": {"versionSupport": true}
                    }
                },
                "workspaceFolders": [{"uri": "file:///p", "name": "p"}]
            }))
        );
        let bare = InitializeParams {
            process_id: None,
            root_uri: None,
            initialization_options: Some(json!({"a": 1})),
            workspace_folders: None,
            ..params
        };
        let bare = serde_json::to_value(&bare).ok();
        assert_eq!(bare.as_ref().map(|v| v["processId"].is_null()), Some(true));
        assert_eq!(bare.as_ref().map(|v| v["rootUri"].is_null()), Some(true));
        assert_eq!(
            bare.as_ref().map(|v| v["initializationOptions"].clone()),
            Some(json!({"a": 1}))
        );
    }

    #[test]
    fn document_notifications_serialise_in_spec_names() {
        let change = DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier {
                uri: "file:///a".to_owned(),
                version: 2,
            },
            content_changes: vec![
                TextDocumentContentChangeEvent {
                    range: Some(Range {
                        start: position(0, 1),
                        end: position(0, 3),
                    }),
                    text: "x".to_owned(),
                },
                TextDocumentContentChangeEvent {
                    range: None,
                    text: "all".to_owned(),
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&change).ok(),
            Some(json!({
                "textDocument": {"uri": "file:///a", "version": 2},
                "contentChanges": [
                    {"range": {"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 3}}, "text": "x"},
                    {"text": "all"}
                ]
            }))
        );
        let id = TextDocumentIdentifier {
            uri: "file:///a".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(DidSaveTextDocumentParams {
                text_document: id.clone()
            })
            .ok(),
            Some(json!({"textDocument": {"uri": "file:///a"}}))
        );
        assert_eq!(
            serde_json::to_value(DidCloseTextDocumentParams { text_document: id }).ok(),
            Some(json!({"textDocument": {"uri": "file:///a"}}))
        );
    }

    #[test]
    fn escaped_strings_keep_json_escapes() {
        let mut out = Vec::new();
        push_escaped(&mut out, "a\"b\\\n\u{1}é");
        assert_eq!(out, b"a\\\"b\\\\\\n\\u0001\xc3\xa9");
        let mut quoted = Vec::new();
        push_string(&mut quoted, "q");
        assert_eq!(quoted, b"\"q\"");
    }

    #[test]
    fn messages_decode_with_payloads_left_raw() {
        let message: Message = decode(
            r#"{"jsonrpc":"2.0","id":"x1","method":"workspace/configuration","params":{"items":[{},{}]},"extra":true}"#,
        );
        assert_eq!(message.id, Some(Id::String("x1".to_owned())));
        assert_eq!(message.method.as_deref(), Some("workspace/configuration"));
        let params: Option<ConfigurationParams> = message
            .params
            .as_ref()
            .and_then(|raw| serde_json::from_str(raw.get()).ok());
        assert_eq!(params.map(|p| p.items.len()), Some(2));
        let answer: Message = decode(r#"{"jsonrpc":"2.0","id":1,"result":null}"#);
        assert_eq!(answer.id, Some(Id::Number(1)));
        assert!(answer.result.is_none() && answer.error.is_none() && answer.method.is_none());
        let failed: Message = decode(
            r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error","data":[1]}}"#,
        );
        assert_eq!(failed.id, None);
        assert_eq!(
            failed.error,
            Some(ResponseError {
                code: -32700,
                message: "Parse error".to_owned()
            })
        );
    }

    #[test]
    fn initialize_results_decode_sync_as_number_or_options() {
        let result: InitializeResult = decode(
            r#"{"capabilities":{"positionEncoding":"utf-8","textDocumentSync":{"openClose":true,"change":2,"save":{}},"hoverProvider":true},"serverInfo":{"name":"rust-analyzer","version":"1.99.0"}}"#,
        );
        assert_eq!(
            result.capabilities.position_encoding.as_deref(),
            Some("utf-8")
        );
        assert_eq!(
            result.capabilities.text_document_sync,
            Some(TextDocumentSync::Options(TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(SyncKind::Incremental),
                save: Some(SaveOption::Options(SaveOptions::default())),
            }))
        );
        assert_eq!(
            result.server_info.map(|info| (info.name, info.version)),
            Some(("rust-analyzer".to_owned(), Some("1.99.0".to_owned())))
        );
        let number: InitializeResult = decode(r#"{"capabilities":{"textDocumentSync":1}}"#);
        assert_eq!(
            number.capabilities.text_document_sync,
            Some(TextDocumentSync::Kind(SyncKind::Full))
        );
        let save: InitializeResult =
            decode(r#"{"capabilities":{"textDocumentSync":{"save":true,"change":7}}}"#);
        assert_eq!(
            save.capabilities.text_document_sync,
            Some(TextDocumentSync::Options(TextDocumentSyncOptions {
                open_close: None,
                change: Some(SyncKind::Other(7)),
                save: Some(SaveOption::Bool(true)),
            }))
        );
        let empty: InitializeResult = decode(r#"{"capabilities":{}}"#);
        assert_eq!(empty.capabilities, ServerCapabilities::default());
        assert_eq!(SyncKind::from(0), SyncKind::None);
    }

    #[test]
    fn diagnostics_decode_from_rust_analyzer_output() {
        let params: PublishDiagnosticsParams = decode(
            r#"{"uri":"file:///w/src/main.rs","diagnostics":[{"range":{"start":{"line":1,"character":8},"end":{"line":1,"character":9}},"severity":1,"code":"E0308","codeDescription":{"href":"https://doc.rust-lang.org/error-index.html#E0308"},"source":"rustc","message":"mismatched types\nexpected `u32`, found `&str`","relatedInformation":[],"data":{"rendered":"x"}},{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"severity":2,"code":"dead_code","source":"rustc","message":"function `main` is never used","tags":[1]}],"version":4}"#,
        );
        assert_eq!(params.uri, "file:///w/src/main.rs");
        assert_eq!(params.version, Some(4));
        assert_eq!(
            params.diagnostics[0],
            Diagnostic {
                range: Range {
                    start: position(1, 8),
                    end: position(1, 9)
                },
                severity: Some(Severity::Error),
                code: Some(Code::String("E0308".to_owned())),
                source: Some("rustc".to_owned()),
                message: "mismatched types\nexpected `u32`, found `&str`".to_owned(),
            }
        );
        assert_eq!(params.diagnostics[1].severity, Some(Severity::Warning));
        let bare: PublishDiagnosticsParams = decode(
            r#"{"uri":"file:///a","diagnostics":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"message":"m","code":42,"severity":9}]}"#,
        );
        assert_eq!(bare.version, None);
        let only = &bare.diagnostics[0];
        assert_eq!(only.severity, Some(Severity::Other(9)));
        assert_eq!(only.code, Some(Code::Number(42)));
        assert_eq!(
            only.code.as_ref().map(ToString::to_string),
            Some("42".to_owned())
        );
        assert_eq!(Code::String("E1".to_owned()).to_string(), "E1".to_owned());
        assert!(
            serde_json::from_str::<PublishDiagnosticsParams>(r#"{"uri":"file:///a"}"#).is_err()
        );
        assert_eq!(
            [3, 4].map(Severity::from),
            [Severity::Information, Severity::Hint]
        );
    }

    #[test]
    fn messages_of_every_type_decode() {
        for (n, kind) in [
            (1, MessageType::Error),
            (2, MessageType::Warning),
            (3, MessageType::Info),
            (4, MessageType::Log),
            (5, MessageType::Debug),
            (6, MessageType::Other(6)),
        ] {
            let params: MessageParams = decode(&format!(r#"{{"type":{n},"message":"m"}}"#));
            assert_eq!(params.kind, kind);
            assert_eq!(params.message, "m");
        }
    }
}
