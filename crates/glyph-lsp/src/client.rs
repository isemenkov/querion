use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Deserialize;
use serde_json::Value;

use crate::file_ops::FileOperations;
use crate::framer::frame;
use crate::protocol::{
    self, CONTENT_MODIFIED, CancelParams, ClientCapabilities, ClientInfo, CompletionCapabilities,
    CompletionContext, CompletionItem, CompletionItemCapabilities, CompletionListCapabilities,
    CompletionParams, CompletionResponse, ConfigurationParams, DidChangeTextDocumentParams,
    DidCloseTextDocumentParams, DidSaveTextDocumentParams, EditRange, GeneralClientCapabilities,
    HoverCapabilities, HoverContents, HoverResult, Id, InitializeParams, InitializeResult,
    InsertReplaceEdit, METHOD_NOT_FOUND, MarkedString, Message, MessageParams, MessageType,
    ParameterInformationCapabilities, Position, ProgressParams, PublishDiagnosticsCapabilities,
    REQUEST_CANCELLED, ResolveSupport, ResponseError, SERVER_CANCELLED, SaveOption,
    ServerCapabilities, SignatureHelp, SignatureHelpCapabilities, SignatureHelpContext,
    SignatureHelpParams, SignatureInformationCapabilities, SyncKind, SynchronizationCapabilities,
    TextDocumentClientCapabilities, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentPositionParams, TextDocumentSync, TextEdit, ValueSet,
    VersionedTextDocumentIdentifier, WindowClientCapabilities, WorkDoneProgress,
    WorkDoneProgressCreateParams, WorkspaceFolder,
};

use crate::protocol::{
    ApplyWorkspaceEditParams, ApplyWorkspaceEditResult, CODE_ACTION_KINDS, CodeAction,
    CodeActionCapabilities, CodeActionContext, CodeActionItem, CodeActionLiteralSupport,
    CodeActionParams, Command, CompletionTextEdit, Diagnostic, DocumentFormattingParams,
    DocumentRangeFormattingParams, Empty, ExecuteCommandParams, FormattingOptions, GotoResponse,
    KindSet, LinkCapabilities, Location, PrepareRenameResponse, Range, RawJson,
    RawPublishDiagnostics, ReferenceContext, ReferenceParams, RenameCapabilities, RenameParams,
    WorkspaceClientCapabilities, WorkspaceEdit, WorkspaceEditCapabilities,
};
use crate::protocol::{
    ColorInformation, DocumentColorParams, DocumentSymbol, DocumentSymbolCapabilities,
    DocumentSymbolParams, DocumentSymbolResponse, FileOperationsCapabilities, FileRename, FileUri,
    FilesParams, RenameFilesParams, SymbolInformation, SymbolKindSet, WorkspaceSymbol,
    WorkspaceSymbolCapabilities, WorkspaceSymbolParams, WorkspaceSymbolResponse,
};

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

/// The id of a request the client made, for telling its answer apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(pub i64);

/// What the server offers beyond document sync and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Features {
    pub hover: bool,
    pub completion: Option<CompletionFeature>,
    pub signature: Option<SignatureFeature>,
    pub definition: bool,
    pub declaration: bool,
    pub type_definition: bool,
    pub implementation: bool,
    pub references: bool,
    pub rename: Option<RenameFeature>,
    pub code_action: Option<CodeActionFeature>,
    /// The commands `workspace/executeCommand` runs.
    pub commands: Vec<String>,
    pub formatting: bool,
    pub range_formatting: bool,
    /// Whether `textDocument/documentSymbol` is answered.
    pub document_symbols: bool,
    /// Whether `workspace/symbol` is answered.
    pub workspace_symbols: bool,
    /// Whether `textDocument/documentColor` is answered.
    pub document_colors: bool,
    /// The file operations the server hears of.
    pub file_operations: FileOperations,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RenameFeature {
    /// Whether `textDocument/prepareRename` is answered.
    pub prepare: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CodeActionFeature {
    /// Whether `codeAction/resolve` is answered.
    pub resolve: bool,
}

/// Where a go-to request goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Goto {
    Definition,
    Declaration,
    TypeDefinition,
    Implementation,
}

impl Goto {
    const fn method(self) -> &'static str {
        match self {
            Self::Definition => "textDocument/definition",
            Self::Declaration => "textDocument/declaration",
            Self::TypeDefinition => "textDocument/typeDefinition",
            Self::Implementation => "textDocument/implementation",
        }
    }

    const fn offered(self, features: &Features) -> bool {
        match self {
            Self::Definition => features.definition,
            Self::Declaration => features.declaration,
            Self::TypeDefinition => features.type_definition,
            Self::Implementation => features.implementation,
        }
    }
}

/// What `textDocument/prepareRename` found at the position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prepared {
    /// The range to rename, with the text to offer when the server gave
    /// one.
    Range {
        range: Range,
        placeholder: Option<String>,
    },
    /// The server leaves the range to the client.
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompletionFeature {
    /// Typing one of these asks at once.
    pub triggers: Vec<String>,
    /// Whether `completionItem/resolve` is answered.
    pub resolve: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SignatureFeature {
    pub triggers: Vec<String>,
    /// Typing one of these asks again while the help is shown.
    pub retriggers: Vec<String>,
}

/// Hover text or documentation: markdown, or plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Markup {
    pub markdown: bool,
    pub text: String,
}

/// Why completion is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionTrigger {
    Invoked,
    Character(String),
    /// Again, for a list the server marked incomplete.
    Incomplete,
}

/// Why signature help is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureTrigger {
    Invoked,
    Character(String),
    ContentChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

/// How a request failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Failure {
    Failed,
    /// The document changed under it.
    ContentModified,
    /// The server gave it up though the client did not cancel it.
    Cancelled,
}

impl Failure {
    const fn of_code(code: i64) -> Self {
        match code {
            CONTENT_MODIFIED => Self::ContentModified,
            REQUEST_CANCELLED | SERVER_CANCELLED => Self::Cancelled,
            _ => Self::Failed,
        }
    }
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
        features: Features,
    },
    /// `None` when the server has nothing there.
    Hover {
        id: RequestId,
        contents: Option<Markup>,
    },
    /// Every item has its list's `itemDefaults` filled in.
    Completion {
        id: RequestId,
        incomplete: bool,
        items: Vec<CompletionItem>,
    },
    Resolved {
        id: RequestId,
        item: Box<CompletionItem>,
    },
    SignatureHelp {
        id: RequestId,
        help: Option<SignatureHelp>,
    },
    /// The answer to a go-to or references request: equal locations
    /// once, a link as its target's selection range.
    Locations {
        id: RequestId,
        locations: Vec<Location>,
    },
    /// `None`: nothing to rename there.
    PrepareRename {
        id: RequestId,
        prepared: Option<Prepared>,
    },
    /// The answer to `textDocument/rename`; `None` for null.
    Rename {
        id: RequestId,
        edit: Option<WorkspaceEdit>,
    },
    CodeActions {
        id: RequestId,
        actions: Vec<CodeActionItem>,
    },
    ResolvedAction {
        id: RequestId,
        action: Box<CodeAction>,
    },
    /// `workspace/executeCommand` answered.
    Executed { id: RequestId },
    /// Formatting edits, empty for null.
    Formatting { id: RequestId, edits: Vec<TextEdit> },
    /// The answer to `textDocument/documentSymbol`, nested; empty for
    /// null.
    DocumentSymbols {
        id: RequestId,
        symbols: Vec<DocumentSymbol>,
    },
    /// The answer to `textDocument/documentColor`; empty for null.
    DocumentColors {
        id: RequestId,
        colors: Vec<ColorInformation>,
    },
    /// The answer to `workspace/symbol`; empty for null.
    WorkspaceSymbols {
        id: RequestId,
        symbols: Vec<WorkspaceSymbol>,
    },
    /// The answer to `workspace/willRenameFiles`; `None` for null.
    WillRename {
        id: RequestId,
        edit: Option<WorkspaceEdit>,
    },
    /// Volar's `tsserver/request`: a TypeScript server request for the
    /// client to run on the document's TypeScript language server, the
    /// answer sent back with `tsserver_response` under `id`.
    TsserverRequest {
        id: RawJson,
        command: String,
        args: RawJson,
    },
    /// The answer to `tsserver_request`: the TypeScript server's `body`,
    /// `None` when it had none, or why it failed.
    TsserverAnswer {
        id: RequestId,
        result: Result<Option<RawJson>, String>,
    },
    /// The answer to `request`, as the server wrote it.
    Answered { id: RequestId, result: RawJson },
    /// `workspace/applyEdit`; answer it with `answer_apply_edit`.
    ApplyEdit { id: Id, edit: WorkspaceEdit },
    /// The server answered a request with an error. One the client
    /// cancelled gives none.
    RequestFailed {
        id: RequestId,
        failure: Failure,
        message: String,
    },
    /// `raw` holds each item as the server wrote it.
    Diagnostics {
        uri: String,
        version: Option<i32>,
        items: Vec<Diagnostic>,
        raw: Vec<RawJson>,
    },
    /// Work of a token the server created. A token is known until its
    /// `End`, which comes at most once.
    Progress {
        token: Id,
        progress: WorkDoneProgress,
    },
    /// `window/showMessage`, or the text of a
    /// `window/showMessageRequest`, which is answered with no action
    /// chosen.
    Message { level: Level, text: String },
    /// `window/logMessage`, and what the client has to say itself.
    Log { level: Level, text: String },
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
    /// Whether completion items may come as snippets.
    pub snippet_support: bool,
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
    Hover,
    Completion,
    Resolve,
    SignatureHelp,
    Locations,
    PrepareRename,
    Rename,
    CodeActions,
    ResolveAction,
    Execute,
    Formatting,
    DocumentSymbols,
    DocumentColors,
    WorkspaceSymbols,
    WillRename,
    Tsserver,
    Raw,
}

impl Pending {
    /// Whether the answer goes to the caller as an event.
    const fn answered(self) -> bool {
        !matches!(self, Self::Initialize | Self::Shutdown)
    }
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
    features: Features,
    /// `workspace/applyEdit` requests not answered yet.
    applying: Vec<Id>,
    /// The progress tokens the server created and did not end.
    tokens: BTreeSet<Id>,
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
            features: Features::default(),
            applying: Vec::new(),
            tokens: BTreeSet::new(),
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
                text_document: text_document_capabilities(init.snippet_support),
                workspace: workspace_capabilities(),
                window: WindowClientCapabilities {
                    work_done_progress: true,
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

    /// Nothing until the handshake is done.
    #[must_use]
    pub const fn features(&self) -> &Features {
        &self.features
    }

    /// `textDocument/hover`; `None` before the handshake or when the
    /// server has no hover.
    pub fn hover(&mut self, uri: &str, position: Position) -> Option<RequestId> {
        if !self.is_ready() || !self.features.hover {
            return None;
        }
        let params = TextDocumentPositionParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
            position,
        };
        Some(self.request(Pending::Hover, "textDocument/hover", &params))
    }

    /// `textDocument/completion`; `None` before the handshake or when the
    /// server has no completion.
    pub fn completion(
        &mut self,
        uri: &str,
        position: Position,
        trigger: CompletionTrigger,
    ) -> Option<RequestId> {
        if !self.is_ready() || self.features.completion.is_none() {
            return None;
        }
        let (trigger_kind, trigger_character) = match trigger {
            CompletionTrigger::Invoked => (1, None),
            CompletionTrigger::Character(c) => (2, Some(c)),
            CompletionTrigger::Incomplete => (3, None),
        };
        let params = CompletionParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
            position,
            context: CompletionContext {
                trigger_kind,
                trigger_character,
            },
        };
        Some(self.request(Pending::Completion, "textDocument/completion", &params))
    }

    /// `completionItem/resolve` with the item as the server gave it;
    /// `None` when the server does not resolve.
    pub fn resolve(&mut self, item: &CompletionItem) -> Option<RequestId> {
        let resolves = self
            .features
            .completion
            .as_ref()
            .is_some_and(|completion| completion.resolve);
        if !self.is_ready() || !resolves {
            return None;
        }
        Some(self.request(Pending::Resolve, "completionItem/resolve", item))
    }

    /// `textDocument/signatureHelp`; `active` is the help shown now, for a
    /// retrigger. `None` before the handshake or without signature help.
    pub fn signature_help(
        &mut self,
        uri: &str,
        position: Position,
        trigger: SignatureTrigger,
        active: Option<SignatureHelp>,
    ) -> Option<RequestId> {
        if !self.is_ready() || self.features.signature.is_none() {
            return None;
        }
        let (trigger_kind, trigger_character) = match trigger {
            SignatureTrigger::Invoked => (1, None),
            SignatureTrigger::Character(c) => (2, Some(c)),
            SignatureTrigger::ContentChange => (3, None),
        };
        let params = SignatureHelpParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
            position,
            context: SignatureHelpContext {
                trigger_kind,
                trigger_character,
                is_retrigger: active.is_some(),
                active_signature_help: active,
            },
        };
        Some(self.request(
            Pending::SignatureHelp,
            "textDocument/signatureHelp",
            &params,
        ))
    }

    /// `kind`'s request at `position`; `None` before the handshake or
    /// when the server lacks it.
    pub fn goto(&mut self, kind: Goto, uri: &str, position: Position) -> Option<RequestId> {
        if !self.is_ready() || !kind.offered(&self.features) {
            return None;
        }
        let params = position_params(uri, position);
        Some(self.request(Pending::Locations, kind.method(), &params))
    }

    /// `textDocument/references` with the declaration included.
    pub fn references(&mut self, uri: &str, position: Position) -> Option<RequestId> {
        if !self.is_ready() || !self.features.references {
            return None;
        }
        let params = ReferenceParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
            position,
            context: ReferenceContext {
                include_declaration: true,
            },
        };
        Some(self.request(Pending::Locations, "textDocument/references", &params))
    }

    /// `textDocument/prepareRename`; `None` when the server renames
    /// without it.
    pub fn prepare_rename(&mut self, uri: &str, position: Position) -> Option<RequestId> {
        let prepares = self.features.rename.is_some_and(|rename| rename.prepare);
        if !self.is_ready() || !prepares {
            return None;
        }
        let params = position_params(uri, position);
        Some(self.request(
            Pending::PrepareRename,
            "textDocument/prepareRename",
            &params,
        ))
    }

    pub fn rename(&mut self, uri: &str, position: Position, new_name: &str) -> Option<RequestId> {
        if !self.is_ready() || self.features.rename.is_none() {
            return None;
        }
        let params = RenameParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
            position,
            new_name: new_name.to_owned(),
        };
        Some(self.request(Pending::Rename, "textDocument/rename", &params))
    }

    /// `textDocument/codeAction`, invoked, with `diagnostics` as the
    /// server published them.
    pub fn code_action(
        &mut self,
        uri: &str,
        range: Range,
        diagnostics: Vec<RawJson>,
    ) -> Option<RequestId> {
        if !self.is_ready() || self.features.code_action.is_none() {
            return None;
        }
        let params = CodeActionParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
            range,
            context: CodeActionContext {
                diagnostics,
                trigger_kind: 1,
            },
        };
        Some(self.request(Pending::CodeActions, "textDocument/codeAction", &params))
    }

    /// `codeAction/resolve` with the action as the server wrote it;
    /// `None` when the server does not resolve.
    pub fn resolve_code_action(&mut self, raw: &RawJson) -> Option<RequestId> {
        let resolves = self
            .features
            .code_action
            .is_some_and(|action| action.resolve);
        if !self.is_ready() || !resolves {
            return None;
        }
        Some(self.request(Pending::ResolveAction, "codeAction/resolve", raw))
    }

    /// `workspace/executeCommand`; `None` for a command the server does
    /// not list.
    pub fn execute_command(&mut self, command: &Command) -> Option<RequestId> {
        if !self.is_ready() || !self.features.commands.contains(&command.command) {
            return None;
        }
        let params = ExecuteCommandParams {
            command: command.command.clone(),
            arguments: command.arguments.clone(),
        };
        Some(self.request(Pending::Execute, "workspace/executeCommand", &params))
    }

    /// `workspace/executeCommand` `typescript.tsserverRequest`, as
    /// `typescript-language-server` runs a TypeScript server request for
    /// Volar; answered as `Event::TsserverAnswer`, failed or not. `None`
    /// when the server does not list the command.
    pub fn tsserver_request(&mut self, command: &str, args: &RawJson) -> Option<RequestId> {
        if !self.is_ready() || !self.features.commands.iter().any(|c| c == TSSERVER_REQUEST) {
            return None;
        }
        let params = ExecuteCommandParams {
            command: TSSERVER_REQUEST.to_owned(),
            arguments: Some(RawJson(format!(
                r#"[{},{},{{"isAsync":true,"lowPriority":true}}]"#,
                Value::String(command.to_owned()),
                args.0
            ))),
        };
        Some(self.request(Pending::Tsserver, "workspace/executeCommand", &params))
    }

    /// A request the client knows nothing of, such as a server's own
    /// method, answered as `Event::Answered` or `Event::RequestFailed`;
    /// `None` before the handshake.
    pub fn request_raw(&mut self, method: &str, params: &Value) -> Option<RequestId> {
        if !self.is_ready() {
            return None;
        }
        Some(self.request(Pending::Raw, method, params))
    }

    /// Volar's `tsserver/response` for its request `id`.
    pub fn tsserver_response(&mut self, id: &RawJson, body: Option<&RawJson>) {
        let null = RawJson("null".to_owned());
        let params = [[id, body.unwrap_or(&null)]];
        let body = protocol::notification("tsserver/response", Some(&params));
        self.document(body);
    }

    pub fn formatting(&mut self, uri: &str, options: FormattingOptions) -> Option<RequestId> {
        if !self.is_ready() || !self.features.formatting {
            return None;
        }
        let params = DocumentFormattingParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
            options,
        };
        Some(self.request(Pending::Formatting, "textDocument/formatting", &params))
    }

    pub fn range_formatting(
        &mut self,
        uri: &str,
        range: Range,
        options: FormattingOptions,
    ) -> Option<RequestId> {
        if !self.is_ready() || !self.features.range_formatting {
            return None;
        }
        let params = DocumentRangeFormattingParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
            range,
            options,
        };
        Some(self.request(Pending::Formatting, "textDocument/rangeFormatting", &params))
    }

    /// `textDocument/documentSymbol`; `None` before the handshake or
    /// when the server lacks it.
    pub fn document_symbols(&mut self, uri: &str) -> Option<RequestId> {
        if !self.is_ready() || !self.features.document_symbols {
            return None;
        }
        let params = DocumentSymbolParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
        };
        Some(self.request(
            Pending::DocumentSymbols,
            "textDocument/documentSymbol",
            &params,
        ))
    }

    /// `textDocument/documentColor`; `None` before the handshake or when
    /// the server lacks it.
    pub fn document_colors(&mut self, uri: &str) -> Option<RequestId> {
        if !self.is_ready() || !self.features.document_colors {
            return None;
        }
        let params = DocumentColorParams {
            text_document: TextDocumentIdentifier {
                uri: uri.to_owned(),
            },
        };
        Some(self.request(
            Pending::DocumentColors,
            "textDocument/documentColor",
            &params,
        ))
    }

    /// `workspace/symbol` for `query`, which may be empty.
    pub fn workspace_symbols(&mut self, query: &str) -> Option<RequestId> {
        if !self.is_ready() || !self.features.workspace_symbols {
            return None;
        }
        let params = WorkspaceSymbolParams {
            query: query.to_owned(),
        };
        Some(self.request(Pending::WorkspaceSymbols, "workspace/symbol", &params))
    }

    /// `workspace/willRenameFiles`; `None` before the handshake or for
    /// no files.
    pub fn will_rename_files(&mut self, files: Vec<FileRename>) -> Option<RequestId> {
        if !self.is_ready() || files.is_empty() {
            return None;
        }
        let params = RenameFilesParams { files };
        Some(self.request(Pending::WillRename, "workspace/willRenameFiles", &params))
    }

    pub fn did_rename_files(&mut self, files: Vec<FileRename>) {
        if files.is_empty() {
            return;
        }
        let params = RenameFilesParams { files };
        let body = protocol::notification("workspace/didRenameFiles", Some(&params));
        self.document(body);
    }

    pub fn did_create_files(&mut self, uris: Vec<String>) {
        self.files_notification("workspace/didCreateFiles", uris);
    }

    pub fn did_delete_files(&mut self, uris: Vec<String>) {
        self.files_notification("workspace/didDeleteFiles", uris);
    }

    fn files_notification(&mut self, method: &str, uris: Vec<String>) {
        if uris.is_empty() {
            return;
        }
        let params = FilesParams {
            files: uris.into_iter().map(|uri| FileUri { uri }).collect(),
        };
        let body = protocol::notification(method, Some(&params));
        self.document(body);
    }

    /// Answers a `workspace/applyEdit` given as `Event::ApplyEdit`;
    /// nothing for one answered already.
    pub fn answer_apply_edit(&mut self, id: &Id, result: Result<(), String>) {
        let Some(at) = self.applying.iter().position(|waiting| waiting == id) else {
            return;
        };
        self.applying.remove(at);
        let answer = match result {
            Ok(()) => ApplyWorkspaceEditResult {
                applied: true,
                failure_reason: None,
            },
            Err(reason) => ApplyWorkspaceEditResult {
                applied: false,
                failure_reason: Some(reason),
            },
        };
        let value = serde_json::to_value(answer).unwrap_or(Value::Null);
        self.out.extend(frame(&protocol::response(id, &Ok(value))));
    }

    /// `$/cancelRequest` for a request still waiting; its answer, if one
    /// still comes, gives no event.
    pub fn cancel(&mut self, id: RequestId) {
        if self.pending.remove(&id.0).is_some() && self.is_ready() {
            self.out.extend(frame(&protocol::notification(
                "$/cancelRequest",
                Some(&CancelParams { id: id.0 }),
            )));
        }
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
        for id in self.applying.clone() {
            self.answer_apply_edit(&id, Err("the client is shutting down".to_owned()));
        }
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
            (Some(id), Some(method)) => self
                .answer_request(&id, &method, message.params.as_deref())
                .into_iter()
                .collect(),
            (None, Some(method)) => self
                .notification(&method, message.params.as_deref())
                .into_iter()
                .collect(),
            (id, None) => self.response(id.as_ref(), message.result.as_deref(), message.error),
        }
    }

    fn request<P: serde::Serialize>(
        &mut self,
        kind: Pending,
        method: &str,
        params: &P,
    ) -> RequestId {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, kind);
        self.out
            .extend(frame(&protocol::request(&Id::Number(id), method, params)));
        RequestId(id)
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
    ) -> Option<Event> {
        if method == "workspace/applyEdit" {
            let decoded = params.map_or_else(
                || serde_json::from_str::<ApplyWorkspaceEditParams>("null"),
                decode::<ApplyWorkspaceEditParams>,
            );
            self.applying.push(id.clone());
            return match decoded {
                Ok(params) => Some(Event::ApplyEdit {
                    id: id.clone(),
                    edit: params.edit,
                }),
                Err(err) => {
                    self.answer_apply_edit(id, Err(format!("unreadable edit: {err}")));
                    Some(skipped(method, &err))
                }
            };
        }
        let mut event = None;
        let result = match method {
            "window/workDoneProgress/create" => {
                match params.map(decode::<WorkDoneProgressCreateParams>) {
                    Some(Ok(params)) => {
                        self.tokens.insert(params.token);
                    }
                    Some(Err(err)) => event = Some(dropped(method, &err)),
                    None => {}
                }
                Ok(Value::Null)
            }
            "client/registerCapability" => Ok(Value::Null),
            "window/showMessageRequest" => {
                event = params.map(|params| message_of(method, params));
                Ok(Value::Null)
            }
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
        event
    }

    fn notification(
        &mut self,
        method: &str,
        params: Option<&serde_json::value::RawValue>,
    ) -> Option<Event> {
        let params = params?;
        match method {
            "textDocument/publishDiagnostics" => match diagnostics_of(params) {
                Ok(event) => Some(event),
                Err(err) => Some(skipped(method, &err)),
            },
            "tsserver/request" => match tsserver_request_of(params) {
                Ok(event) => Some(event),
                Err(err) => Some(skipped(method, &err)),
            },
            "$/progress" => self.progress(method, params),
            "window/showMessage" => Some(message_of(method, params)),
            "window/logMessage" => match decode::<MessageParams>(params) {
                Ok(params) => Some(log(level_of(params.kind), params.message)),
                Err(err) => Some(skipped(method, &err)),
            },
            _ => None,
        }
    }

    fn progress(&mut self, method: &str, params: &serde_json::value::RawValue) -> Option<Event> {
        if !matches!(self.state, State::Initializing | State::Ready) {
            return None;
        }
        let ProgressParams { token, value } = match decode(params) {
            Ok(params) => params,
            Err(err) => return Some(dropped(method, &err)),
        };
        if !self.tokens.contains(&token) {
            return Some(dropped(method, &format!("unknown token {token}")));
        }
        let progress = match decode(&value) {
            Ok(progress) => progress,
            Err(err) => return Some(dropped(method, &err)),
        };
        if progress == WorkDoneProgress::End {
            self.tokens.remove(&token);
        }
        Some(Event::Progress { token, progress })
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
        if let (true, Some(Id::Number(n))) = (kind.answered(), id) {
            return answer(kind, RequestId(*n), result, error.as_ref())
                .into_iter()
                .collect();
        }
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
            (_, _) => Vec::new(),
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
        self.features = features_of(capabilities);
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
            features: self.features.clone(),
        }
    }
}

/// The command `typescript-language-server` runs TypeScript server
/// requests with.
pub const TSSERVER_REQUEST: &str = "typescript.tsserverRequest";

/// A TypeScript server response; only its body goes back to Volar.
#[derive(Debug, serde::Deserialize)]
struct TsserverResult {
    success: Option<bool>,
    message: Option<String>,
    body: Option<RawJson>,
}

/// The answer to a TypeScript server request: the response's body, or
/// why it failed. Null and a request given up are answers without a body.
fn tsserver_answer(
    result: Option<&serde_json::value::RawValue>,
    error: Option<&ResponseError>,
) -> Result<Option<RawJson>, String> {
    if let Some(error) = error {
        return match Failure::of_code(error.code) {
            Failure::Failed => Err(error.message.clone()),
            Failure::ContentModified | Failure::Cancelled => Ok(None),
        };
    }
    let raw = result.map_or("null", serde_json::value::RawValue::get);
    let answer: Option<TsserverResult> =
        serde_json::from_str(raw).map_err(|err| format!("unreadable answer: {err}"))?;
    match answer {
        Some(answer) if answer.success == Some(false) => Err(answer.message.unwrap_or_default()),
        Some(answer) => Ok(answer.body),
        None => Ok(None),
    }
}

/// `tsserver/request` params: `[[id, command, args]]` as Volar 3 sends
/// them, or the same without the outer array.
fn tsserver_request_of(params: &serde_json::value::RawValue) -> Result<Event, serde_json::Error> {
    let value: Value = decode(params)?;
    let one = match value {
        Value::Array(mut outer) if outer.len() == 1 && outer[0].is_array() => outer.remove(0),
        bare => bare,
    };
    let (id, command, args): (Value, String, Option<Value>) = serde_json::from_value(one)?;
    Ok(Event::TsserverRequest {
        id: RawJson(id.to_string()),
        command,
        args: RawJson(args.unwrap_or(Value::Null).to_string()),
    })
}

/// What the client offers for documents; snippets in completion items
/// with `snippets`.
#[must_use]
pub fn text_document_capabilities(snippets: bool) -> TextDocumentClientCapabilities {
    let formats = || vec!["markdown".to_owned(), "plaintext".to_owned()];
    TextDocumentClientCapabilities {
        synchronization: SynchronizationCapabilities { did_save: true },
        publish_diagnostics: PublishDiagnosticsCapabilities {
            version_support: true,
            code_description_support: true,
        },
        hover: HoverCapabilities {
            content_format: formats(),
        },
        completion: CompletionCapabilities {
            completion_item: CompletionItemCapabilities {
                snippet_support: snippets,
                documentation_format: formats(),
                deprecated_support: true,
                preselect_support: true,
                tag_support: ValueSet { value_set: vec![1] },
                insert_replace_support: true,
                label_details_support: true,
                resolve_support: ResolveSupport {
                    properties: vec!["documentation".to_owned(), "detail".to_owned()],
                },
            },
            context_support: true,
            completion_list: CompletionListCapabilities {
                item_defaults: vec![
                    "editRange".to_owned(),
                    "insertTextFormat".to_owned(),
                    "data".to_owned(),
                ],
            },
        },
        signature_help: SignatureHelpCapabilities {
            signature_information: SignatureInformationCapabilities {
                documentation_format: formats(),
                parameter_information: ParameterInformationCapabilities {
                    label_offset_support: true,
                },
                active_parameter_support: true,
            },
            context_support: true,
        },
        definition: LinkCapabilities { link_support: true },
        declaration: LinkCapabilities { link_support: true },
        type_definition: LinkCapabilities { link_support: true },
        implementation: LinkCapabilities { link_support: true },
        references: Empty {},
        rename: RenameCapabilities {
            prepare_support: true,
        },
        code_action: CodeActionCapabilities {
            code_action_literal_support: CodeActionLiteralSupport {
                code_action_kind: KindSet {
                    value_set: CODE_ACTION_KINDS.map(str::to_owned).to_vec(),
                },
            },
            is_preferred_support: true,
            disabled_support: true,
            data_support: true,
            resolve_support: ResolveSupport {
                properties: vec!["edit".to_owned()],
            },
        },
        formatting: Empty {},
        range_formatting: Empty {},
        document_symbol: DocumentSymbolCapabilities {
            hierarchical_document_symbol_support: true,
            symbol_kind: symbol_kinds(),
            tag_support: ValueSet {
                value_set: vec![i64::from(protocol::DEPRECATED_TAG)],
            },
            label_support: false,
        },
        color_provider: Empty {},
    }
}

fn symbol_kinds() -> SymbolKindSet {
    SymbolKindSet {
        value_set: (1..=26).collect(),
    }
}

/// What the client offers for the workspace: edits it applies when
/// asked, all or nothing and without file operations, commands, and the
/// file operation messages.
#[must_use]
pub fn workspace_capabilities() -> WorkspaceClientCapabilities {
    WorkspaceClientCapabilities {
        apply_edit: true,
        workspace_edit: WorkspaceEditCapabilities {
            document_changes: true,
            resource_operations: Vec::new(),
            failure_handling: "transactional".to_owned(),
        },
        execute_command: Empty {},
        file_operations: FileOperationsCapabilities {
            dynamic_registration: false,
            did_create: true,
            will_rename: true,
            did_rename: true,
            did_delete: true,
        },
        symbol: WorkspaceSymbolCapabilities {
            symbol_kind: symbol_kinds(),
            tag_support: ValueSet {
                value_set: vec![i64::from(protocol::DEPRECATED_TAG)],
            },
        },
    }
}

/// Whether a provider is offered: `true` or options, not `false`.
fn offered(provider: Option<&Value>) -> bool {
    provider.is_some_and(|value| !matches!(value, Value::Bool(false) | Value::Null))
}

/// A boolean option of a provider given as options; false for `true`.
fn option(provider: Option<&Value>, name: &str) -> bool {
    provider
        .and_then(|value| value.get(name))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn position_params(uri: &str, position: Position) -> TextDocumentPositionParams {
    TextDocumentPositionParams {
        text_document: TextDocumentIdentifier {
            uri: uri.to_owned(),
        },
        position,
    }
}

fn diagnostics_of(params: &serde_json::value::RawValue) -> Result<Event, serde_json::Error> {
    let params: RawPublishDiagnostics = decode(params)?;
    let items = params
        .diagnostics
        .iter()
        .map(|item| decode::<Diagnostic>(item))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Event::Diagnostics {
        uri: params.uri,
        version: params.version,
        items,
        raw: params
            .diagnostics
            .iter()
            .map(|item| RawJson(item.get().to_owned()))
            .collect(),
    })
}

fn features_of(capabilities: &ServerCapabilities) -> Features {
    let strings = |list: Option<&Vec<String>>| list.cloned().unwrap_or_default();
    let rename = capabilities.rename_provider.as_ref();
    let code_action = capabilities.code_action_provider.as_ref();
    Features {
        hover: offered(capabilities.hover_provider.as_ref()),
        definition: offered(capabilities.definition_provider.as_ref()),
        declaration: offered(capabilities.declaration_provider.as_ref()),
        type_definition: offered(capabilities.type_definition_provider.as_ref()),
        implementation: offered(capabilities.implementation_provider.as_ref()),
        references: offered(capabilities.references_provider.as_ref()),
        rename: offered(rename).then(|| RenameFeature {
            prepare: option(rename, "prepareProvider"),
        }),
        code_action: offered(code_action).then(|| CodeActionFeature {
            resolve: option(code_action, "resolveProvider"),
        }),
        commands: capabilities
            .execute_command_provider
            .as_ref()
            .map_or_default(|options| options.commands.clone()),
        file_operations: FileOperations::of(
            capabilities
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.file_operations.as_ref()),
        ),
        formatting: offered(capabilities.document_formatting_provider.as_ref()),
        range_formatting: offered(capabilities.document_range_formatting_provider.as_ref()),
        document_symbols: offered(capabilities.document_symbol_provider.as_ref()),
        workspace_symbols: offered(capabilities.workspace_symbol_provider.as_ref()),
        document_colors: offered(capabilities.color_provider.as_ref()),
        completion: capabilities
            .completion_provider
            .as_ref()
            .map(|options| CompletionFeature {
                triggers: strings(options.trigger_characters.as_ref()),
                resolve: options.resolve_provider.unwrap_or(false),
            }),
        signature: capabilities
            .signature_help_provider
            .as_ref()
            .map(|options| SignatureFeature {
                triggers: strings(options.trigger_characters.as_ref()),
                retriggers: strings(options.retrigger_characters.as_ref()),
            }),
    }
}

/// The event for an answer to a request made for the caller; `None` for
/// the client's own requests.
fn answer(
    kind: Pending,
    id: RequestId,
    result: Option<&serde_json::value::RawValue>,
    error: Option<&ResponseError>,
) -> Option<Event> {
    if kind == Pending::Tsserver {
        return Some(Event::TsserverAnswer {
            id,
            result: tsserver_answer(result, error),
        });
    }
    if let Some(error) = error {
        return Some(Event::RequestFailed {
            id,
            failure: Failure::of_code(error.code),
            message: error.message.clone(),
        });
    }
    let raw = result.map_or("null", serde_json::value::RawValue::get);
    let failed = |err: &serde_json::Error| Event::RequestFailed {
        id,
        failure: Failure::Failed,
        message: format!("unreadable answer: {err}"),
    };
    Some(match kind {
        Pending::Hover => match serde_json::from_str::<Option<HoverResult>>(raw) {
            Ok(hover) => Event::Hover {
                id,
                contents: hover.and_then(|hover| hover_markup(hover.contents)),
            },
            Err(err) => failed(&err),
        },
        Pending::Completion => match CompletionResponse::decode(raw) {
            Ok(None) => Event::Completion {
                id,
                incomplete: false,
                items: Vec::new(),
            },
            Ok(Some(CompletionResponse::Items(items))) => Event::Completion {
                id,
                incomplete: false,
                items,
            },
            Ok(Some(CompletionResponse::List(list))) => {
                let defaults = list.item_defaults.unwrap_or_default();
                Event::Completion {
                    id,
                    incomplete: list.is_incomplete,
                    items: list
                        .items
                        .into_iter()
                        .map(|item| with_defaults(item, &defaults))
                        .collect(),
                }
            }
            Err(err) => failed(&err),
        },
        Pending::Resolve => match serde_json::from_str::<CompletionItem>(raw) {
            Ok(item) => Event::Resolved {
                id,
                item: Box::new(item),
            },
            Err(err) => failed(&err),
        },
        Pending::SignatureHelp => match serde_json::from_str::<Option<SignatureHelp>>(raw) {
            Ok(help) => Event::SignatureHelp {
                id,
                help: help.filter(|help| !help.signatures.is_empty()),
            },
            Err(err) => failed(&err),
        },
        Pending::Initialize | Pending::Shutdown => return None,
        kind => return edit_answer(kind, id, raw),
    })
}

/// The event for an answer to a navigation, edit or formatting request.
fn edit_answer(kind: Pending, id: RequestId, raw: &str) -> Option<Event> {
    let failed = |err: &serde_json::Error| Event::RequestFailed {
        id,
        failure: Failure::Failed,
        message: format!("unreadable answer: {err}"),
    };
    Some(match kind {
        Pending::Locations => match serde_json::from_str::<Option<GotoResponse>>(raw) {
            Ok(response) => Event::Locations {
                id,
                locations: response.map_or_default(GotoResponse::locations),
            },
            Err(err) => failed(&err),
        },
        Pending::PrepareRename => {
            match serde_json::from_str::<Option<PrepareRenameResponse>>(raw) {
                Ok(response) => Event::PrepareRename {
                    id,
                    prepared: response.and_then(|response| match response {
                        PrepareRenameResponse::Range(range) => Some(Prepared::Range {
                            range,
                            placeholder: None,
                        }),
                        PrepareRenameResponse::Placeholder { range, placeholder } => {
                            Some(Prepared::Range {
                                range,
                                placeholder: Some(placeholder),
                            })
                        }
                        PrepareRenameResponse::Default { default_behavior } => {
                            default_behavior.then_some(Prepared::Default)
                        }
                    }),
                },
                Err(err) => failed(&err),
            }
        }
        Pending::Rename => match serde_json::from_str::<Option<WorkspaceEdit>>(raw) {
            Ok(edit) => Event::Rename { id, edit },
            Err(err) => failed(&err),
        },
        Pending::CodeActions => match protocol::decode_code_actions(raw) {
            Ok(actions) => Event::CodeActions { id, actions },
            Err(err) => failed(&err),
        },
        Pending::ResolveAction => match serde_json::from_str::<CodeAction>(raw) {
            Ok(action) => Event::ResolvedAction {
                id,
                action: Box::new(action),
            },
            Err(err) => failed(&err),
        },
        Pending::Execute => Event::Executed { id },
        Pending::Raw => Event::Answered {
            id,
            result: RawJson(raw.to_owned()),
        },
        Pending::WillRename => match serde_json::from_str::<Option<WorkspaceEdit>>(raw) {
            Ok(edit) => Event::WillRename { id, edit },
            Err(err) => failed(&err),
        },
        Pending::Formatting => match serde_json::from_str::<Option<Vec<TextEdit>>>(raw) {
            Ok(edits) => Event::Formatting {
                id,
                edits: edits.unwrap_or_default(),
            },
            Err(err) => failed(&err),
        },
        Pending::DocumentSymbols => {
            match serde_json::from_str::<Option<DocumentSymbolResponse>>(raw) {
                Ok(response) => Event::DocumentSymbols {
                    id,
                    symbols: match response {
                        None => Vec::new(),
                        Some(DocumentSymbolResponse::Nested(symbols)) => symbols,
                        Some(DocumentSymbolResponse::Flat(items)) => nest(items),
                    },
                },
                Err(err) => failed(&err),
            }
        }
        Pending::DocumentColors => match protocol::decode_colors(raw) {
            Ok(colors) => Event::DocumentColors { id, colors },
            Err(err) => failed(&err),
        },
        Pending::WorkspaceSymbols => {
            match serde_json::from_str::<Option<WorkspaceSymbolResponse>>(raw) {
                Ok(response) => Event::WorkspaceSymbols {
                    id,
                    symbols: response.map_or_default(WorkspaceSymbolResponse::symbols),
                },
                Err(err) => failed(&err),
            }
        }
        _ => return None,
    })
}

/// Whether `outer` holds `inner`, ends included.
fn holds(outer: &Range, inner: &Range) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// A flat list as a tree: each symbol inside the smallest one whose
/// range holds its range, siblings in the server's order. Of symbols
/// with equal ranges the one another's `containerName` names holds it,
/// else the earlier one holds the later.
#[must_use]
fn nest(items: Vec<SymbolInformation>) -> Vec<DocumentSymbol> {
    let ranges: Vec<Range> = items.iter().map(|item| item.location.range).collect();
    let rank = tie_ranks(&items);
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| {
        let (ra, rb) = (&ranges[a], &ranges[b]);
        ra.start
            .cmp(&rb.start)
            .then(rb.end.cmp(&ra.end))
            .then(rank[a].cmp(&rank[b]))
            .then(a.cmp(&b))
    });
    let mut parent: Vec<Option<usize>> = vec![None; items.len()];
    let mut stack: Vec<usize> = Vec::new();
    for &n in &order {
        while let Some(&top) = stack.last() {
            if holds(&ranges[top], &ranges[n]) {
                break;
            }
            stack.pop();
        }
        parent[n] = stack.last().copied();
        stack.push(n);
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); items.len()];
    let mut roots = Vec::new();
    for (n, up) in parent.iter().enumerate() {
        match up {
            Some(up) => children[*up].push(n),
            None => roots.push(n),
        }
    }
    let mut slots: Vec<Option<SymbolInformation>> = items.into_iter().map(Some).collect();
    roots
        .into_iter()
        .filter_map(|n| built(n, &children, &mut slots))
        .collect()
}

fn built(
    n: usize,
    children: &[Vec<usize>],
    slots: &mut [Option<SymbolInformation>],
) -> Option<DocumentSymbol> {
    let item = slots.get_mut(n)?.take()?;
    let kids: Vec<DocumentSymbol> = children[n]
        .iter()
        .filter_map(|&kid| built(kid, children, slots))
        .collect();
    Some(DocumentSymbol {
        name: item.name,
        detail: None,
        kind: item.kind,
        tags: item.tags,
        deprecated: item.deprecated,
        range: item.location.range,
        selection_range: item.location.range,
        children: (!kids.is_empty()).then_some(kids),
    })
}

/// Among symbols of equal ranges, how deep each sits by the
/// `containerName`s naming one another: one named as the container of
/// another ranks before it. A cycle of names is cut where it closes.
fn tie_ranks(items: &[SymbolInformation]) -> Vec<usize> {
    let mut named: HashMap<(&str, Range), usize> = HashMap::new();
    for (n, item) in items.iter().enumerate() {
        named
            .entry((item.name.as_str(), item.location.range))
            .or_insert(n);
    }
    let mut rank = vec![0; items.len()];
    for (n, slot) in rank.iter_mut().enumerate() {
        let mut seen = vec![n];
        let mut at = n;
        while let Some(container) = items[at].container_name.as_deref() {
            let Some(&up) = named.get(&(container, items[at].location.range)) else {
                break;
            };
            if seen.contains(&up) {
                break;
            }
            seen.push(up);
            at = up;
        }
        *slot = seen.len() - 1;
    }
    rank
}

/// Hover contents as one text: every `MarkedString` as markdown, code in
/// a fence, the parts between rules. `None` when empty.
fn hover_markup(contents: HoverContents) -> Option<Markup> {
    let marked = |part: MarkedString| match part {
        MarkedString::Markdown(text) => text,
        MarkedString::Code { language, value } => format!("```{language}\n{value}\n```"),
    };
    let markup = match contents {
        HoverContents::Markup(content) => Markup {
            markdown: content.kind != "plaintext",
            text: content.value,
        },
        HoverContents::Marked(part) => Markup {
            markdown: true,
            text: marked(part),
        },
        HoverContents::Many(parts) => Markup {
            markdown: true,
            text: parts
                .into_iter()
                .map(marked)
                .filter(|part| !part.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n---\n\n"),
        },
    };
    (!markup.text.trim().is_empty()).then_some(markup)
}

/// The list's defaults where the item has no value of its own.
fn with_defaults(
    mut item: CompletionItem,
    defaults: &protocol::CompletionItemDefaults,
) -> CompletionItem {
    if item.text_edit.is_none()
        && let Some(range) = &defaults.edit_range
    {
        let new_text = item
            .text_edit_text
            .clone()
            .unwrap_or_else(|| item.label.clone());
        item.text_edit = Some(match *range {
            EditRange::Range(range) => CompletionTextEdit::Edit(TextEdit { range, new_text }),
            EditRange::InsertReplace { insert, replace } => {
                CompletionTextEdit::InsertReplace(InsertReplaceEdit {
                    new_text,
                    insert,
                    replace,
                })
            }
        });
    }
    if item.insert_text_format.is_none() {
        item.insert_text_format = defaults.insert_text_format;
    }
    if item.data.is_none() {
        item.data.clone_from(&defaults.data);
    }
    item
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

/// What a `showMessage` or `showMessageRequest` says.
fn message_of(method: &str, params: &serde_json::value::RawValue) -> Event {
    match decode::<MessageParams>(params) {
        Ok(params) => Event::Message {
            level: level_of(params.kind),
            text: params.message,
        },
        Err(err) => skipped(method, &err),
    }
}

fn log(level: Level, text: String) -> Event {
    Event::Log { level, text }
}

/// As `skipped`, for what is not worth a warning.
fn dropped(method: &str, why: &dyn std::fmt::Display) -> Event {
    log(Level::Debug, format!("skipped {method}: {why}"))
}

fn skipped(method: &str, err: &serde_json::Error) -> Event {
    log(Level::Warn, format!("skipped {method}: {err}"))
}

#[cfg(test)]
mod tests;
