use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::framer::frame;
use crate::protocol::{
    self, ClientCapabilities, ClientInfo, ConfigurationParams, DidChangeTextDocumentParams,
    DidCloseTextDocumentParams, DidSaveTextDocumentParams, GeneralClientCapabilities, Id,
    InitializeParams, InitializeResult, METHOD_NOT_FOUND, Message, MessageParams, MessageType,
    PublishDiagnosticsCapabilities, PublishDiagnosticsParams, ResponseError, SaveOption, SyncKind,
    SynchronizationCapabilities, TextDocumentClientCapabilities, TextDocumentContentChangeEvent,
    TextDocumentIdentifier, TextDocumentSync, VersionedTextDocumentIdentifier, WorkspaceFolder,
};

use crate::protocol::{Diagnostic, Range};

/// The code unit positions are counted in, as the server chose it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionEncoding {
    Utf8,
    Utf16,
    Utf32,
}

impl PositionEncoding {
    /// The `PositionEncodingKind` name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16 => "utf-16",
            Self::Utf32 => "utf-32",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Self::Utf8, Self::Utf16, Self::Utf32]
            .into_iter()
            .find(|encoding| encoding.name() == name)
    }
}

/// How the server wants document changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sync {
    /// No `didChange` at all.
    None,
    /// The whole text in each `didChange`.
    Full,
    Incremental,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

/// What the server said, for the caller to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The handshake is done; document notifications go out from now on.
    Ready {
        encoding: PositionEncoding,
        sync: Sync,
        /// The server's name and version, as it gave them.
        server: Option<String>,
    },
    Diagnostics {
        uri: String,
        version: Option<i32>,
        items: Vec<Diagnostic>,
    },
    Log {
        level: Level,
        text: String,
    },
    /// The server refused `initialize`.
    Failed(String),
    /// `exit` is sent; the server should end now.
    Exited,
}

/// A change in text where the earlier changes of the same list are
/// applied; without `range` the text replaces the whole document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextChange {
    pub range: Option<Range>,
    pub text: String,
}

/// What `initialize` tells the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Init {
    pub process_id: Option<u32>,
    pub client_name: String,
    pub client_version: Option<String>,
    /// The workspace root, also the one workspace folder.
    pub root_uri: String,
    pub root_name: String,
    pub initialization_options: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Initializing,
    Ready,
    ShuttingDown,
    Exited,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Initialize,
    Shutdown,
}

/// One server's side of the conversation: message bodies in, framed
/// bytes and events out. It does no I/O.
#[derive(Debug)]
pub struct Client {
    state: State,
    out: Vec<u8>,
    /// Document notifications made before the handshake ended.
    held: Vec<Vec<u8>>,
    next_id: i64,
    pending: BTreeMap<i64, Pending>,
    encoding: PositionEncoding,
    sync: Sync,
    save: bool,
}

const ENCODINGS: [PositionEncoding; 2] = [PositionEncoding::Utf8, PositionEncoding::Utf16];

impl Client {
    /// Queues `initialize`.
    #[must_use]
    pub fn new(init: Init) -> Self {
        let mut client = Self {
            state: State::Initializing,
            out: Vec::new(),
            held: Vec::new(),
            next_id: 1,
            pending: BTreeMap::new(),
            encoding: PositionEncoding::Utf16,
            sync: Sync::Full,
            save: true,
        };
        let params = InitializeParams {
            process_id: init.process_id,
            client_info: ClientInfo {
                name: init.client_name,
                version: init.client_version,
            },
            root_uri: Some(init.root_uri.clone()),
            initialization_options: init.initialization_options,
            capabilities: ClientCapabilities {
                general: GeneralClientCapabilities {
                    position_encodings: ENCODINGS
                        .iter()
                        .map(|encoding| encoding.name().to_owned())
                        .collect(),
                },
                text_document: TextDocumentClientCapabilities {
                    synchronization: SynchronizationCapabilities { did_save: true },
                    publish_diagnostics: PublishDiagnosticsCapabilities {
                        version_support: true,
                    },
                },
            },
            workspace_folders: Some(vec![WorkspaceFolder {
                uri: init.root_uri,
                name: init.root_name,
            }]),
        };
        client.request(Pending::Initialize, "initialize", &params);
        client
    }

    /// The framed bytes to write to the server; empties the queue.
    pub fn outgoing(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.state == State::Ready
    }

    /// UTF-16 until the server names another.
    #[must_use]
    pub const fn encoding(&self) -> PositionEncoding {
        self.encoding
    }

    #[must_use]
    pub const fn sync(&self) -> Sync {
        self.sync
    }

    /// `text` comes in pieces, such as a rope's chunks, and is escaped
    /// piece by piece.
    pub fn did_open<'a>(
        &mut self,
        uri: &str,
        language_id: &str,
        version: i32,
        text: impl IntoIterator<Item = &'a str>,
    ) {
        let mut body =
            br#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"#
                .to_vec();
        protocol::push_string(&mut body, uri);
        body.extend_from_slice(br#","languageId":"#);
        protocol::push_string(&mut body, language_id);
        body.extend_from_slice(format!(r#","version":{version},"text":""#).as_bytes());
        for chunk in text {
            protocol::push_escaped(&mut body, chunk);
        }
        body.extend_from_slice(br#""}}}"#);
        self.document(body);
    }

    /// Nothing when the server takes no changes; with full sync, send
    /// `did_change_full` instead.
    pub fn did_change(&mut self, uri: &str, version: i32, changes: Vec<TextChange>) {
        if self.sync == Sync::None || changes.is_empty() {
            return;
        }
        let params = DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier {
                uri: uri.to_owned(),
                version,
            },
            content_changes: changes
                .into_iter()
                .map(|change| TextDocumentContentChangeEvent {
                    range: change.range,
                    text: change.text,
                })
                .collect(),
        };
        let body = protocol::notification("textDocument/didChange", Some(&params));
        self.document(body);
    }

    /// The whole text, in pieces as `did_open` takes it.
    pub fn did_change_full<'a>(
        &mut self,
        uri: &str,
        version: i32,
        text: impl IntoIterator<Item = &'a str>,
    ) {
        if self.sync == Sync::None {
            return;
        }
        let mut body = br#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"#.to_vec();
        protocol::push_string(&mut body, uri);
        body.extend_from_slice(
            format!(r#","version":{version}}},"contentChanges":[{{"text":""#).as_bytes(),
        );
        for chunk in text {
            protocol::push_escaped(&mut body, chunk);
        }
        body.extend_from_slice(br#""}]}}"#);
        self.document(body);
    }

    /// Nothing when the server asked for no save notifications.
    pub fn did_save(&mut self, uri: &str) {
        if !self.save {
            return;
        }
        let params = DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
        };
        let body = protocol::notification("textDocument/didSave", Some(&params));
        self.document(body);
    }

    pub fn did_close(&mut self, uri: &str) {
        let params = DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
        };
        let body = protocol::notification("textDocument/didClose", Some(&params));
        self.document(body);
    }

    /// Queues `shutdown`, then `exit` once it is answered. A server still
    /// in the handshake or one that failed it gets `exit` at once.
    pub fn shutdown(&mut self) -> Vec<Event> {
        match self.state {
            State::Ready => {
                self.state = State::ShuttingDown;
                self.request(Pending::Shutdown, "shutdown", &Value::Null);
                Vec::new()
            }
            State::Initializing | State::Failed => self.exit(),
            State::ShuttingDown | State::Exited => Vec::new(),
        }
    }

    /// One message body from the server.
    pub fn receive(&mut self, body: &[u8]) -> Vec<Event> {
        let message: Message = match serde_json::from_slice(body) {
            Ok(message) => message,
            Err(err) => return vec![log(Level::Warn, format!("unreadable message: {err}"))],
        };
        match (message.id, message.method) {
            (Some(id), Some(method)) => {
                self.answer_request(&id, &method, message.params.as_deref());
                Vec::new()
            }
            (None, Some(method)) => Self::notification(&method, message.params.as_deref())
                .into_iter()
                .collect(),
            (id, None) => self.response(id.as_ref(), message.result.as_deref(), message.error),
        }
    }

    fn request<P: serde::Serialize>(&mut self, kind: Pending, method: &str, params: &P) {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, kind);
        self.out
            .extend(frame(&protocol::request(&Id::Number(id), method, params)));
    }

    fn document(&mut self, body: Vec<u8>) {
        match self.state {
            State::Initializing => self.held.push(body),
            State::Ready => self.out.extend(frame(&body)),
            State::ShuttingDown | State::Exited | State::Failed => {}
        }
    }

    fn exit(&mut self) -> Vec<Event> {
        self.state = State::Exited;
        self.held.clear();
        self.pending.clear();
        self.out
            .extend(frame(&protocol::notification::<Value>("exit", None)));
        vec![Event::Exited]
    }

    fn answer_request(
        &mut self,
        id: &Id,
        method: &str,
        params: Option<&serde_json::value::RawValue>,
    ) {
        let result = match method {
            "window/workDoneProgress/create" | "client/registerCapability" => Ok(Value::Null),
            "workspace/configuration" => {
                let items = params
                    .and_then(|raw| decode::<ConfigurationParams>(raw).ok())
                    .map_or(0, |params| params.items.len());
                Ok(Value::Array(vec![Value::Null; items]))
            }
            _ => Err(ResponseError {
                code: METHOD_NOT_FOUND,
                message: format!("{method} is not supported"),
            }),
        };
        self.out.extend(frame(&protocol::response(id, &result)));
    }

    fn notification(method: &str, params: Option<&serde_json::value::RawValue>) -> Option<Event> {
        let params = params?;
        match method {
            "textDocument/publishDiagnostics" => match decode::<PublishDiagnosticsParams>(params) {
                Ok(params) => Some(Event::Diagnostics {
                    uri: params.uri,
                    version: params.version,
                    items: params.diagnostics,
                }),
                Err(err) => Some(skipped(method, &err)),
            },
            "window/logMessage" | "window/showMessage" => match decode::<MessageParams>(params) {
                Ok(params) => Some(log(level_of(params.kind), params.message)),
                Err(err) => Some(skipped(method, &err)),
            },
            _ => None,
        }
    }

    fn response(
        &mut self,
        id: Option<&Id>,
        result: Option<&serde_json::value::RawValue>,
        error: Option<ResponseError>,
    ) -> Vec<Event> {
        let kind = match id {
            Some(Id::Number(n)) => self.pending.remove(n),
            _ => None,
        };
        let Some(kind) = kind else {
            let id = id.map_or_else(|| "null".to_owned(), ToString::to_string);
            return vec![log(Level::Debug, format!("answer to unknown request {id}"))];
        };
        match (kind, error) {
            (Pending::Initialize, Some(error)) => {
                self.state = State::Failed;
                self.held.clear();
                vec![Event::Failed(error.message)]
            }
            (Pending::Initialize, None) => {
                let parsed = result.map_or_else(
                    || Err("initialize answered with null".to_owned()),
                    |raw| decode::<InitializeResult>(raw).map_err(|err| err.to_string()),
                );
                match parsed {
                    Ok(result) => vec![self.ready(&result)],
                    Err(err) => {
                        self.state = State::Failed;
                        self.held.clear();
                        vec![Event::Failed(format!(
                            "unreadable initialize answer: {err}"
                        ))]
                    }
                }
            }
            (Pending::Shutdown, error) => {
                let mut events = Vec::new();
                if let Some(error) = error {
                    events.push(log(
                        Level::Warn,
                        format!("shutdown failed: {}", error.message),
                    ));
                }
                events.extend(self.exit());
                events
            }
        }
    }

    fn ready(&mut self, result: &InitializeResult) -> Event {
        let capabilities = &result.capabilities;
        self.encoding = capabilities
            .position_encoding
            .as_deref()
            .and_then(PositionEncoding::from_name)
            .unwrap_or(PositionEncoding::Utf16);
        let (sync, save) = match &capabilities.text_document_sync {
            None => (Sync::None, false),
            Some(TextDocumentSync::Kind(kind)) => (sync_of(*kind), true),
            Some(TextDocumentSync::Options(options)) => (
                options.change.map_or(Sync::None, sync_of),
                match options.save {
                    None | Some(SaveOption::Bool(false)) => false,
                    Some(SaveOption::Bool(true) | SaveOption::Options(_)) => true,
                },
            ),
        };
        self.sync = sync;
        self.save = save;
        self.state = State::Ready;
        self.out.extend(frame(&protocol::notification(
            "initialized",
            Some(&serde_json::json!({})),
        )));
        let held = std::mem::take(&mut self.held);
        for body in held {
            self.document(body);
        }
        Event::Ready {
            encoding: self.encoding,
            sync,
            server: result.server_info.as_ref().map(|info| match &info.version {
                Some(version) => format!("{} {version}", info.name),
                None => info.name.clone(),
            }),
        }
    }
}

const fn sync_of(kind: SyncKind) -> Sync {
    match kind {
        SyncKind::Full => Sync::Full,
        SyncKind::Incremental => Sync::Incremental,
        SyncKind::None | SyncKind::Other(_) => Sync::None,
    }
}

const fn level_of(kind: MessageType) -> Level {
    match kind {
        MessageType::Error => Level::Error,
        MessageType::Warning => Level::Warn,
        MessageType::Info => Level::Info,
        MessageType::Log | MessageType::Debug | MessageType::Other(_) => Level::Debug,
    }
}

fn decode<'a, T: Deserialize<'a>>(
    raw: &'a serde_json::value::RawValue,
) -> Result<T, serde_json::Error> {
    serde_json::from_str(raw.get())
}

fn log(level: Level, text: String) -> Event {
    Event::Log { level, text }
}

fn skipped(method: &str, err: &serde_json::Error) -> Event {
    log(Level::Warn, format!("skipped {method}: {err}"))
}

#[cfg(test)]
mod tests;
