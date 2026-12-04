//! Language servers: one process per (server settings, root), shared by
//! every language with those settings, each driven by one async task on
//! the workers that owns its `querion_lsp::Client`. The UI
//! thread sends ropes and change lists and gets typed events back; all
//! JSON is encoded and decoded in the task. A document may have several
//! servers: diagnostics, completion and code actions are merged from all
//! of them, other answers come from the first that has one, and Volar's
//! TypeScript requests are forwarded to the document's TypeScript server.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use log::{debug, info, log, warn};
use querion_config::{Color, Language, LanguageServer, Languages, ServerFeature};
use querion_core::position::{Encoding, LineCol, clamped_char};
use querion_core::{ChangeSet, Edit, Rope, RopeSlice, diff};
use querion_editor::completion::{Source, TextEdit as ItemEdit};
use querion_editor::signature::{Parameter, ParameterLabel, Signature, SignatureHelp};
use querion_editor::symbols::{SymbolNode, WorkspaceSymbolRow};
use querion_editor::{
    ActionRow, CompletionItem, CompletionTrigger, Diagnostic, Doc as PopupDoc, DocumentId, Editor,
    FileEdit, FileOp, FormatSource, GotoKind, Location as NavLocation, LspEdit, MessageLevel,
    Origin, Prepared, Request, ServerFailure, ServerFeatures, ServerId, ServerState, ServerStatus,
    Severity, SignatureTrigger, TextChange, WHOLE_FILE_LIMIT, WorkspaceEdit as EditorEdit, cleaned,
    first_line,
};
use querion_lsp::protocol::{
    self, CodeActionItem, CompletionTextEdit, DocumentChange, Documentation, FormattingOptions, Id,
    RawJson,
};
use querion_lsp::{
    Client, Event, Features, Framer, Goto, Init, Level, Markup, Position, PositionEncoding,
    RequestId, Sync,
};
use rustix::process::{Pid, Signal, kill_process_group};
use semver::Version;
use smol::channel::{self, Receiver, Sender};
use smol::future::{self, FutureExt};
use smol::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::activity::{self, Group, Loader, Part, Shown};
use crate::workers::{Spawner, Workers};
use component::VueAsk;
use fault::{Fault, Tail, Why, with_lines};
use progress::Progress;

/// Restart delays after the first, second, … crash.
const BACKOFF: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];
/// Crashes counted for the limit are those within this window.
const CRASH_WINDOW: Duration = Duration::from_secs(180);
/// How long a server's task waits for the process to end after `exit`
/// or end of output before it kills the group.
const EXIT_WAIT: Duration = Duration::from_secs(1);
/// How long the rest of a crashed server's stderr is waited for, after
/// its group is killed.
const STDERR_WAIT: Duration = Duration::from_millis(200);
const READ_CHUNK: usize = 64 * 1024;
const MARKER_STOP: &str = ".git";

/// The process groups of the running servers, for killing them on quit
/// and from the panic hook.
#[derive(Debug, Clone, Default)]
pub(crate) struct Groups(Arc<Mutex<BTreeSet<i32>>>);

impl Groups {
    pub(crate) fn add(&self, pid: i32) {
        if let Ok(mut groups) = self.0.lock() {
            groups.insert(pid);
        }
    }

    pub(crate) fn remove(&self, pid: i32) {
        if let Ok(mut groups) = self.0.lock() {
            groups.remove(&pid);
        }
    }

    /// `SIGKILL` to every group.
    pub(crate) fn kill_all(&self) {
        if let Ok(groups) = self.0.lock() {
            groups.iter().copied().for_each(kill_group);
        }
    }

    /// As `kill_all`, but nothing when another thread holds the list, as
    /// a panic hook must not block.
    pub(crate) fn try_kill_all(&self) {
        if let Ok(groups) = self.0.try_lock() {
            groups.iter().copied().for_each(kill_group);
        }
    }

    #[cfg(test)]
    pub(crate) fn pids(&self) -> Vec<i32> {
        self.0
            .lock()
            .map_or_default(|groups| groups.iter().copied().collect())
    }
}

fn kill_group(pid: i32) {
    if let Some(pid) = Pid::from_raw(pid)
        && let Err(err) = kill_process_group(pid, Signal::KILL)
        && err.kind() != io::ErrorKind::NotFound
    {
        debug!("cannot kill process group {pid}: {err}");
    }
}

/// A server process: its settings and project root. Languages whose
/// settings are equal share it in one root.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ServerKey {
    command: String,
    args: Vec<String>,
    /// `initializationOptions` as JSON with object keys sorted.
    options: Option<String>,
    root: PathBuf,
    /// Whether the server is told completion items may be snippets.
    snippets: bool,
}

impl ServerKey {
    fn new(config: &LanguageServer, root: PathBuf, snippets: bool) -> Self {
        Self {
            snippets,
            command: config.command.clone(),
            args: config.args.clone(),
            options: config
                .initialization_options
                .as_ref()
                .map(|options| sorted_keys(options).to_string()),
            root,
        }
    }
}

impl ServerKey {
    /// No server's.
    const fn unknown() -> Self {
        Self {
            command: String::new(),
            args: Vec::new(),
            options: None,
            root: PathBuf::new(),
            snippets: false,
        }
    }

    /// The command's file name, as the loader and messages name the
    /// server.
    fn name(&self) -> String {
        activity::name(Path::new(&self.command))
    }
}

/// The value with every object's keys in sorted order, so equal options
/// written in another order give one key.
fn sorted_keys(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            serde_json::Value::Object(
                keys.into_iter()
                    .map(|key| (key.clone(), sorted_keys(&map[key])))
                    .collect(),
            )
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(sorted_keys).collect())
        }
        other => other.clone(),
    }
}

/// What the UI thread sends a server's task.
#[derive(Debug)]
enum Command {
    Open {
        uri: String,
        language: String,
        version: i32,
        text: Rope,
    },
    Change {
        uri: String,
        version: i32,
        changes: Vec<querion_lsp::TextChange>,
    },
    ChangeFull {
        uri: String,
        version: i32,
        text: Rope,
    },
    Save {
        uri: String,
    },
    Close {
        uri: String,
    },
    Hover {
        document: DocumentId,
        uri: String,
        seq: u64,
        position: Position,
        text: Rope,
    },
    Completion {
        document: DocumentId,
        uri: String,
        seq: u64,
        position: Position,
        text: Rope,
        trigger: querion_lsp::CompletionTrigger,
    },
    Resolve {
        document: DocumentId,
        seq: u64,
        list: u64,
        item: usize,
    },
    Signature {
        document: DocumentId,
        uri: String,
        seq: u64,
        position: Position,
        text: Rope,
        trigger: querion_lsp::SignatureTrigger,
        retrigger: bool,
    },
    Goto {
        document: DocumentId,
        uri: String,
        seq: u64,
        kind: GotoKind,
        position: Position,
    },
    DocumentSymbols {
        document: DocumentId,
        uri: String,
        seq: u64,
        text: Rope,
    },
    WorkspaceSymbols {
        document: DocumentId,
        seq: u64,
        query: String,
    },
    DocumentColors {
        document: DocumentId,
        uri: String,
        seq: u64,
        text: Rope,
    },
    PrepareRename {
        document: DocumentId,
        uri: String,
        seq: u64,
        position: Position,
        text: Rope,
    },
    Rename {
        document: DocumentId,
        uri: String,
        seq: u64,
        position: Position,
        new_name: String,
    },
    CodeActions {
        document: DocumentId,
        uri: String,
        seq: u64,
        range: querion_lsp::Range,
    },
    ChooseAction {
        document: DocumentId,
        seq: u64,
        index: usize,
    },
    Execute {
        document: DocumentId,
        command: protocol::Command,
    },
    Format {
        document: DocumentId,
        uri: String,
        seq: u64,
        text: Rope,
        ranges: Option<Vec<querion_lsp::Range>>,
        options: FormattingOptions,
    },
    AnswerApplyEdit {
        id: Id,
        result: Result<(), String>,
    },
    /// `workspace/willRenameFiles` for those of `files` the server's
    /// filters take, answered as `Answer::WillRenamed` with `op`.
    WillRename {
        op: u64,
        files: Vec<(PathBuf, PathBuf)>,
    },
    /// The `did*` notifications for what a batch did, filtered as above.
    FileOps {
        done: Vec<FileOp>,
    },
    /// A TypeScript server request of Volar's to run here, answered as
    /// `Answer::Tsserver`.
    Tsserver {
        volar: ServerKey,
        id: RawJson,
        command: String,
        args: RawJson,
    },
    /// The answer to Volar's request `id`.
    TsserverResponse {
        id: RawJson,
        body: Option<RawJson>,
    },
    /// A request of the server's own, answered as `Answer::Raw`.
    Raw {
        document: DocumentId,
        seq: u64,
        method: String,
        params: serde_json::Value,
    },
    Shutdown,
}

/// A command and what shows while its answer is out.
#[derive(Debug)]
struct Sent {
    command: Command,
    shown: Option<Part>,
}

impl From<Command> for Sent {
    fn from(command: Command) -> Self {
        Self {
            command,
            shown: None,
        }
    }
}

/// A server's answer to a popup request, its ranges in chars of the text
/// the request was made on.
#[derive(Debug)]
pub(crate) enum Answer {
    Hover {
        document: DocumentId,
        seq: u64,
        result: Result<Option<PopupDoc>, Fault>,
    },
    /// Whether the list is incomplete, and its items.
    Completion {
        document: DocumentId,
        seq: u64,
        result: Result<(bool, Vec<CompletionItem>), Fault>,
    },
    /// The item's detail and documentation.
    Resolved {
        document: DocumentId,
        seq: u64,
        result: Result<(Option<String>, Option<PopupDoc>), Fault>,
    },
    Signature {
        document: DocumentId,
        seq: u64,
        result: Result<Option<SignatureHelp>, Fault>,
    },
    Locations {
        seq: u64,
        result: Result<Vec<protocol::Location>, Fault>,
    },
    /// The outline's symbols in chars of the text asked on.
    DocumentSymbols {
        seq: u64,
        result: Result<Vec<SymbolNode>, Fault>,
    },
    WorkspaceSymbols {
        seq: u64,
        result: Result<Vec<protocol::WorkspaceSymbol>, Fault>,
    },
    /// Each color's start in chars of the text asked on.
    DocumentColors {
        document: DocumentId,
        seq: u64,
        result: Result<Vec<(usize, Color)>, Fault>,
    },
    Prepared {
        seq: u64,
        result: Result<Option<Prepared>, Fault>,
    },
    Renamed {
        seq: u64,
        result: Result<Option<protocol::WorkspaceEdit>, Fault>,
    },
    Actions {
        seq: u64,
        result: Result<Vec<ActionRow>, Fault>,
    },
    /// The chosen code action's edit and command, resolved.
    Chosen {
        seq: u64,
        result: Result<(Option<protocol::WorkspaceEdit>, Option<protocol::Command>), Fault>,
    },
    Executed {
        result: Result<(), Fault>,
    },
    Formatted {
        document: DocumentId,
        seq: u64,
        result: Result<ChangeSet, Fault>,
    },
    /// `None` when the server has no edit or no file was for it.
    WillRenamed {
        op: u64,
        result: Result<Option<protocol::WorkspaceEdit>, Fault>,
    },
    /// The TypeScript server's answer to Volar's request `id`, or why it
    /// has none.
    Tsserver {
        volar: ServerKey,
        id: RawJson,
        result: Result<Option<RawJson>, Why>,
    },
    /// The answer to a request of the server's own, as it wrote it.
    Raw {
        seq: u64,
        result: Result<RawJson, Fault>,
    },
}

impl Answer {
    /// The answer to a request of `kind` that has none.
    fn failed(kind: Kind, document: DocumentId, seq: u64, fault: Fault) -> Self {
        match kind {
            Kind::Hover => Self::Hover {
                document,
                seq,
                result: Err(fault),
            },
            Kind::Completion => Self::Completion {
                document,
                seq,
                result: Err(fault),
            },
            Kind::Resolve => Self::Resolved {
                document,
                seq,
                result: Err(fault),
            },
            Kind::Signature => Self::Signature {
                document,
                seq,
                result: Err(fault),
            },
            Kind::Navigate => Self::Locations {
                seq,
                result: Err(fault),
            },
            Kind::PrepareRename => Self::Prepared {
                seq,
                result: Err(fault),
            },
            Kind::Rename => Self::Renamed {
                seq,
                result: Err(fault),
            },
            Kind::Actions => Self::Actions {
                seq,
                result: Err(fault),
            },
            Kind::ResolveAction => Self::Chosen {
                seq,
                result: Err(fault),
            },
            Kind::Execute => Self::Executed { result: Err(fault) },
            Kind::Format => Self::Formatted {
                document,
                seq,
                result: Err(fault),
            },
            Kind::DocumentSymbols => Self::DocumentSymbols {
                seq,
                result: Err(fault),
            },
            Kind::WorkspaceSymbols => Self::WorkspaceSymbols {
                seq,
                result: Err(fault),
            },
            Kind::DocumentColors => Self::DocumentColors {
                document,
                seq,
                result: Err(fault),
            },
            Kind::Raw => Self::Raw {
                seq,
                result: Err(fault),
            },
        }
    }

    /// The answer to a command a server ended before taking; `None` for
    /// one without an answer.
    fn ended(command: Command) -> Option<Self> {
        let (kind, document, seq) = match command {
            Command::Hover { document, seq, .. } => (Kind::Hover, document, seq),
            Command::Completion { document, seq, .. } => (Kind::Completion, document, seq),
            Command::Resolve { document, seq, .. } => (Kind::Resolve, document, seq),
            Command::Signature { document, seq, .. } => (Kind::Signature, document, seq),
            Command::Goto { document, seq, .. } => (Kind::Navigate, document, seq),
            Command::DocumentSymbols { document, seq, .. } => {
                (Kind::DocumentSymbols, document, seq)
            }
            Command::WorkspaceSymbols { document, seq, .. } => {
                (Kind::WorkspaceSymbols, document, seq)
            }
            Command::DocumentColors { document, seq, .. } => (Kind::DocumentColors, document, seq),
            Command::PrepareRename { document, seq, .. } => (Kind::PrepareRename, document, seq),
            Command::Rename { document, seq, .. } => (Kind::Rename, document, seq),
            Command::CodeActions { document, seq, .. } => (Kind::Actions, document, seq),
            Command::ChooseAction { document, seq, .. } => (Kind::ResolveAction, document, seq),
            Command::Execute { document, .. } => (Kind::Execute, document, 0),
            Command::Format { document, seq, .. } => (Kind::Format, document, seq),
            Command::Raw { document, seq, .. } => (Kind::Raw, document, seq),
            Command::WillRename { op, .. } => {
                return Some(Self::WillRenamed {
                    op,
                    result: Err(Fault::new(FILE_RENAME, Why::Ended)),
                });
            }
            Command::Tsserver { volar, id, .. } => {
                return Some(Self::Tsserver {
                    volar,
                    id,
                    result: Err(Why::Ended),
                });
            }
            Command::Open { .. }
            | Command::Change { .. }
            | Command::ChangeFull { .. }
            | Command::Save { .. }
            | Command::Close { .. }
            | Command::AnswerApplyEdit { .. }
            | Command::FileOps { .. }
            | Command::TsserverResponse { .. }
            | Command::Shutdown => return None,
        };
        let fault = Fault::new(kind.what(), Why::Ended);
        Some(Self::failed(kind, document, seq, fault))
    }

    fn fault_mut(&mut self) -> Option<&mut Fault> {
        match self {
            Self::Hover { result, .. } => result.as_mut().err(),
            Self::Completion { result, .. } => result.as_mut().err(),
            Self::Resolved { result, .. } => result.as_mut().err(),
            Self::Signature { result, .. } => result.as_mut().err(),
            Self::Locations { result, .. } => result.as_mut().err(),
            Self::DocumentSymbols { result, .. } => result.as_mut().err(),
            Self::WorkspaceSymbols { result, .. } => result.as_mut().err(),
            Self::DocumentColors { result, .. } => result.as_mut().err(),
            Self::Prepared { result, .. } => result.as_mut().err(),
            Self::Renamed { result, .. } | Self::WillRenamed { result, .. } => {
                result.as_mut().err()
            }
            Self::Actions { result, .. } => result.as_mut().err(),
            Self::Chosen { result, .. } => result.as_mut().err(),
            Self::Executed { result } => result.as_mut().err(),
            Self::Formatted { result, .. } => result.as_mut().err(),
            Self::Raw { result, .. } => result.as_mut().err(),
            Self::Tsserver { .. } => None,
        }
    }

    const fn is_failed(&self) -> bool {
        match self {
            Self::Hover { result, .. } => result.is_err(),
            Self::Completion { result, .. } => result.is_err(),
            Self::Signature { result, .. } => result.is_err(),
            Self::Locations { result, .. } => result.is_err(),
            Self::DocumentSymbols { result, .. } => result.is_err(),
            Self::WorkspaceSymbols { result, .. } => result.is_err(),
            Self::DocumentColors { result, .. } => result.is_err(),
            Self::Prepared { result, .. } => result.is_err(),
            Self::Renamed { result, .. } => result.is_err(),
            Self::Actions { result, .. } => result.is_err(),
            _ => false,
        }
    }
}

/// The servers asked about the renames of a file operation batch and the
/// edits gathered so far; the batch goes ahead at `deadline` without the
/// ones that did not answer.
#[derive(Debug)]
struct RenameWait {
    op: u64,
    left: BTreeSet<ServerKey>,
    edits: Vec<EditorEdit>,
    deadline: Instant,
}

/// How long a server may take to answer `workspace/willRenameFiles`.
const WILL_RENAME_WAIT: Duration = Duration::from_secs(1);

/// What to do once the editor applied or refused a workspace edit.
#[derive(Debug)]
struct Follow {
    key: ServerKey,
    generation: u64,
    /// A `workspace/applyEdit` to answer.
    apply: Option<Id>,
    /// A code action's command to run after its edit.
    command: Option<(DocumentId, protocol::Command)>,
}

/// How a server's task ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ended {
    /// After `shutdown` and `exit`.
    Clean,
    Crashed {
        reason: String,
        /// The last lines of its stderr.
        stderr: Vec<String>,
    },
    Missing,
    NotStarted(String),
}

/// A result for the UI thread.
#[derive(Debug)]
pub(crate) enum LspDone {
    Root {
        document: DocumentId,
        path: PathBuf,
        language: Language,
        root: PathBuf,
        /// The installed versions of the packages its servers' conditions
        /// name.
        packages: BTreeMap<String, Option<Version>>,
        server_roots: ServerRoots,
        options: ServerOptions,
    },
    Event {
        key: ServerKey,
        generation: u64,
        event: Event,
    },
    Answer {
        key: ServerKey,
        generation: u64,
        answer: Answer,
        /// The server ended before answering: taken also after another
        /// one started in its place.
        ended: bool,
    },
    /// The server refused `initialize`.
    Refused {
        key: ServerKey,
        generation: u64,
        reason: String,
        stderr: Vec<String>,
    },
    Ended {
        key: ServerKey,
        generation: u64,
        ended: Ended,
    },
    /// The locations of a go-to answer, files read where needed.
    Located {
        seq: u64,
        result: Result<Vec<NavLocation>, ServerFailure>,
    },
    /// The workspace symbols of an answer, files read where needed.
    SymbolsLocated {
        seq: u64,
        result: Result<Vec<WorkspaceSymbolRow>, ServerFailure>,
    },
    /// An external formatter's answer.
    Formatted {
        document: DocumentId,
        seq: u64,
        result: Result<ChangeSet, ServerFailure>,
    },
}

#[derive(Debug)]
enum State {
    Running {
        commands: Sender<Sent>,
        ready: Option<(Encoding, Sync)>,
    },
    Waiting {
        until: Instant,
    },
    Stopped,
}

#[derive(Debug)]
struct Server {
    id: ServerId,
    config: LanguageServer,
    /// What the running server answers, from its handshake.
    features: ServerFeatures,
    /// The commands `workspace/executeCommand` runs there.
    commands: Vec<String>,
    generation: u64,
    state: State,
    /// What a stopped one is shown as.
    halt: ServerState,
    /// Counts positions so, also after it ended.
    encoding: Option<Encoding>,
    crashes: VecDeque<Instant>,
    told_missing: bool,
    /// What was said of its TypeScript server since it started.
    bridge: Bridge,
}

/// What was said of the TypeScript server of a Volar that runs.
#[derive(Debug, Clone, Copy, Default)]
struct Bridge {
    none: bool,
    failed: bool,
}

#[derive(Debug)]
struct Doc {
    uri: String,
    path: PathBuf,
    language: String,
    root: PathBuf,
    /// The installed versions of the packages its language's server
    /// conditions name.
    packages: BTreeMap<String, Option<Version>>,
    server_roots: ServerRoots,
    options: ServerOptions,
    /// Its servers in priority order.
    servers: Vec<Attached>,
    /// The encoding the editor gives its changes in, while synced.
    encoding: Option<Encoding>,
}

/// The project root found for each marker list a server entry names,
/// `None` where no directory has one of them.
pub(crate) type ServerRoots = BTreeMap<Vec<String>, Option<PathBuf>>;

/// The initialization options `RootOptions` gave each server command in
/// a root, `None` where it gave none.
pub(crate) type ServerOptions =
    BTreeMap<(String, PathBuf), Option<serde_json::Map<String, serde_json::Value>>>;

/// Initialization options a server entry takes from its project root,
/// added to those it is configured with, which win.
pub(crate) trait RootOptions: Send + std::marker::Sync {
    /// Whether `server` takes any; asked on the UI thread.
    fn wants(&self, server: &LanguageServer) -> bool;
    /// The options of `server` in `root`; on a worker, so it may block.
    fn options(
        &self,
        server: &LanguageServer,
        root: &Path,
    ) -> Option<serde_json::Map<String, serde_json::Value>>;
    /// The next `options` for `root` are found again.
    fn forget(&self, root: &Path);
}

/// The `RootOptions` servers take, if any.
#[derive(Clone, Default)]
struct Hook(Option<Arc<dyn RootOptions>>);

impl Hook {
    fn wants(&self, server: &LanguageServer) -> bool {
        self.0.as_ref().is_some_and(|hook| hook.wants(server))
    }
}

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "Hook(set)"
        } else {
            "Hook(none)"
        })
    }
}

/// What a raw request's answer is handed to with the server's root:
/// the server's answer, or why there is none as the status bar says it.
pub(crate) type RawThen = Box<dyn FnOnce(&mut Editor, &Path, Result<RawJson, String>)>;

/// The raw requests waiting for their answers, by seq.
#[derive(Default)]
struct RawWaits(BTreeMap<u64, RawThen>);

impl std::fmt::Debug for RawWaits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

/// A document's project root, its package versions, its servers' roots
/// and their options from those roots, as found on a worker.
struct Roots {
    root: PathBuf,
    packages: BTreeMap<String, Option<Version>>,
    servers: ServerRoots,
    options: ServerOptions,
}

/// One of a document's servers.
#[derive(Debug)]
struct Attached {
    key: ServerKey,
    /// The language's entry, with its feature limits.
    config: LanguageServer,
    /// The version of the last `didOpen` or `didChange`.
    version: i32,
    /// The editor's version of the text the server has.
    editor_version: u64,
    open: bool,
    /// Opened while the editor already kept changes for another server,
    /// some of which it may have: the next change goes as the whole text.
    whole_next: bool,
}

impl Doc {
    fn attached(&self, key: &ServerKey) -> Option<(usize, &Attached)> {
        self.servers
            .iter()
            .enumerate()
            .find(|(_, attached)| &attached.key == key)
    }

    /// Whether a server has it open.
    #[cfg(test)]
    fn open(&self) -> bool {
        self.servers.iter().any(|attached| attached.open)
    }
}

/// Requests sent to several servers whose answers are combined: the
/// first that has one, or all merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Route {
    Hover,
    Signature,
    Navigate,
    PrepareRename,
    Rename,
    DocumentSymbols,
    WorkspaceSymbols,
    Colors(DocumentId),
    Completion,
    Actions,
}

impl Route {
    const fn merged(self) -> bool {
        matches!(self, Self::Completion | Self::Actions)
    }

    const fn kind(self) -> Kind {
        match self {
            Self::Hover => Kind::Hover,
            Self::Signature => Kind::Signature,
            Self::Navigate => Kind::Navigate,
            Self::PrepareRename => Kind::PrepareRename,
            Self::Rename => Kind::Rename,
            Self::DocumentSymbols => Kind::DocumentSymbols,
            Self::WorkspaceSymbols => Kind::WorkspaceSymbols,
            Self::Colors(_) => Kind::DocumentColors,
            Self::Completion => Kind::Completion,
            Self::Actions => Kind::Actions,
        }
    }
}

/// A request waiting for the answers of its servers, in priority order.
#[derive(Debug)]
struct Gather {
    seq: u64,
    document: DocumentId,
    servers: Vec<ServerKey>,
    answers: Vec<Option<(u64, Answer)>>,
    /// What kept a TypeScript server from helping one of them, which says
    /// why nothing is found.
    unhelped: Option<String>,
}

/// The server each part of a merged list came from and its length, for
/// passing an item back to it.
type Parts = Vec<(ServerKey, usize)>;

/// A Volar request waiting for, or sent to, a TypeScript server.
#[derive(Debug)]
struct Forward {
    volar: ServerKey,
    id: RawJson,
    /// The command and arguments, until sent.
    request: Option<(String, RawJson)>,
    /// The TypeScript server it was sent to.
    ts: Option<ServerKey>,
}

/// Where a Volar request can go.
enum Pick {
    Ready(ServerKey),
    Later,
    Nowhere,
}

/// Every server and the documents each one has.
#[derive(Debug, Default)]
pub(crate) struct Lsp {
    servers: BTreeMap<ServerKey, Server>,
    documents: BTreeMap<DocumentId, Doc>,
    groups: Groups,
    quitting: bool,
    follows: BTreeMap<u64, Follow>,
    next_token: u64,
    next_server: u64,
    renames: Option<RenameWait>,
    /// Whether servers start told completion items may be snippets.
    snippets: bool,
    gathers: BTreeMap<Route, Gather>,
    /// The servers of the last completion list, for resolving its items.
    completion_parts: Option<(u64, Parts)>,
    /// The servers of the last code action list, for choosing one.
    action_parts: Option<(u64, Parts)>,
    forwards: Vec<Forward>,
    /// The last go-to or references request: its seq, document, kind
    /// and position.
    goto_ask: Option<(u64, DocumentId, GotoKind, LineCol)>,
    loader: Loader,
    /// What shows the newest request of each kind that shows.
    asking: BTreeMap<Route, Group>,
    /// What the request being carried out asks, for what shows it.
    what: Option<&'static str>,
    /// The answers to what could not be sent, given once the request was
    /// carried out.
    unsent: Vec<(ServerKey, Answer)>,
    /// Whether the editor is to be told of the servers' states.
    stale: bool,
    root_options: Hook,
    raw: RawWaits,
    next_raw: u64,
}

const NOT_STARTED: &str = "the language server has not started yet";
pub(crate) const NO_SUCH_SERVER: &str = "no such language server for this file";
const FILE_RENAME: &str = "file rename";
const ACTION_GONE: &str = "the language server no longer has this code action";

impl Lsp {
    pub(crate) fn new(groups: Groups) -> Self {
        Self {
            groups,
            ..Self::default()
        }
    }

    /// Gives servers options from their project roots; `None` stops it
    /// for servers started from now on.
    pub(crate) fn set_root_options(&mut self, hook: Option<Arc<dyn RootOptions>>) {
        self.root_options = Hook(hook);
    }

    /// Sends `method` with `params` to the first server of `document`
    /// whose entry `wants`; `then` gets the answer. Says why when no
    /// such server runs.
    pub(crate) fn request_raw(
        &mut self,
        document: DocumentId,
        wants: impl Fn(&LanguageServer) -> bool,
        method: &str,
        params: serde_json::Value,
        then: RawThen,
    ) -> Result<(), &'static str> {
        let key = self
            .documents
            .get(&document)
            .and_then(|doc| doc.servers.iter().find(|attached| wants(&attached.config)))
            .map(|attached| attached.key.clone())
            .ok_or(NO_SUCH_SERVER)?;
        self.next_raw += 1;
        let seq = self.next_raw;
        let command = Command::Raw {
            document,
            seq,
            method: method.to_owned(),
            params,
        };
        if !self.send(&key, command) {
            return Err(NOT_STARTED);
        }
        self.raw.0.insert(seq, then);
        Ok(())
    }

    /// Shows servers starting and what they are asked in `loader`.
    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.loader = loader;
    }

    pub(crate) const fn snippets(&self) -> bool {
        self.snippets
    }

    /// Whether servers started from now on are told about snippets;
    /// `reconfigure` restarts the running ones.
    pub(crate) const fn set_snippets(&mut self, on: bool) {
        self.snippets = on;
    }

    /// Carries out a language server request of the editor; the others
    /// are ignored.
    pub(crate) fn request<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, request: Request)
    where
        T: From<LspDone> + Send + 'static,
    {
        self.carry_out(editor, workers, request);
        for (key, answer) in std::mem::take(&mut self.unsent) {
            self.take_answer(editor, workers, &key, 0, answer);
        }
        self.tell(editor);
    }

    fn carry_out<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, request: Request)
    where
        T: From<LspDone> + Send + 'static,
    {
        self.what = match activity::shown(&request, None) {
            Shown::Asked(what) => Some(what),
            _ => None,
        };
        match request {
            Request::LanguageServer {
                document,
                path,
                language,
            } => find_servers(
                workers,
                document,
                path,
                *language,
                self.root_options.clone(),
            ),
            Request::DidChange {
                document,
                version,
                changes,
                text,
            } => self.change(document, version, &changes, &text),
            Request::DidSave { document } => {
                if let Some(doc) = self.documents.get(&document) {
                    for attached in doc.servers.iter().filter(|attached| attached.open) {
                        let uri = doc.uri.clone();
                        self.send(&attached.key, Command::Save { uri });
                    }
                }
            }
            Request::DidClose { document } => {
                if let Some(doc) = self.documents.remove(&document) {
                    for attached in doc.servers.iter().filter(|attached| attached.open) {
                        let uri = doc.uri.clone();
                        self.send(&attached.key, Command::Close { uri });
                    }
                }
            }
            request @ (Request::Hover { .. }
            | Request::Completion { .. }
            | Request::Resolve { .. }
            | Request::SignatureHelp { .. }) => self.popup_request(request),
            Request::RestartLanguageServer { document } => {
                self.restart_document(editor, workers, document);
            }
            request @ (Request::DocumentSymbols { .. } | Request::WorkspaceSymbols { .. }) => {
                self.symbols_request(editor, request);
            }
            request @ (Request::Goto { .. }
            | Request::PrepareRename { .. }
            | Request::Rename { .. }
            | Request::CodeActions { .. }
            | Request::ChooseAction { .. }) => self.edit_request(editor, request),
            Request::Format {
                document,
                seq,
                text,
                source,
                ..
            } => {
                let name = editor
                    .document(document)
                    .map_or_else(|_| String::new(), querion_editor::Document::name);
                let label = format!("formatting {name}");
                self.format(workers, document, seq, text, source, label);
            }
            Request::EditDone { token, result } => self.edit_done(editor, token, &result),
            Request::DocumentColors {
                document,
                seq,
                text,
            } => {
                self.route(
                    Route::Colors(document),
                    document,
                    seq,
                    ServerFeature::DocumentColors,
                    |features| features.document_colors,
                    |uri| Command::DocumentColors {
                        document,
                        uri,
                        seq,
                        text: text.clone(),
                    },
                );
            }
            _ => {}
        }
    }

    /// `:lsp-restart`: the document's servers start again, those taking
    /// options from their roots with the options asked anew.
    fn restart_document<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        document: DocumentId,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        let servers: Vec<(ServerKey, bool)> = self.documents.get(&document).map_or_default(|doc| {
            doc.servers
                .iter()
                .map(|a| (a.key.clone(), self.root_options.wants(&a.config)))
                .collect()
        });
        if servers.is_empty() {
            editor.set_message(NOT_STARTED);
            return;
        }
        let (rooted, keys): (Vec<_>, Vec<_>) = servers.into_iter().partition(|(_, wants)| *wants);
        let rooted: Vec<ServerKey> = rooted.into_iter().map(|(key, _)| key).collect();
        let keys: Vec<ServerKey> = keys.into_iter().map(|(key, _)| key).collect();
        let mut commands = self.find_options_again(editor, workers, &rooted);
        commands.extend(self.restarted(editor, workers, &keys));
        if !commands.is_empty() {
            editor.say_of_server(format!("restarting {}", commands.join(", ")));
        }
    }

    /// A document or workspace symbols request, sent to the document's
    /// servers.
    fn symbols_request(&mut self, editor: &mut Editor, request: Request) {
        match request {
            Request::DocumentSymbols { document, seq } => {
                let Ok(text) = editor.document(document).map(|doc| doc.text().clone()) else {
                    editor.document_symbols_result(seq, Err(NOT_STARTED.into()));
                    return;
                };
                self.route(
                    Route::DocumentSymbols,
                    document,
                    seq,
                    ServerFeature::DocumentSymbols,
                    |features| features.document_symbols,
                    |uri| Command::DocumentSymbols {
                        document,
                        uri,
                        seq,
                        text: text.clone(),
                    },
                );
            }
            Request::WorkspaceSymbols {
                document,
                seq,
                query,
            } => {
                self.route(
                    Route::WorkspaceSymbols,
                    document,
                    seq,
                    ServerFeature::WorkspaceSymbols,
                    |features| features.workspace_symbols,
                    |_| Command::WorkspaceSymbols {
                        document,
                        seq,
                        query: query.clone(),
                    },
                );
            }
            _ => {}
        }
    }

    /// A navigation, rename or code action request, sent to the
    /// document's servers.
    fn edit_request(&mut self, editor: &Editor, request: Request) {
        match request {
            Request::Goto {
                document,
                seq,
                kind,
                position,
                ..
            } => self.goto(document, seq, kind, position),
            Request::PrepareRename {
                document,
                seq,
                position,
                ..
            } => {
                let Ok(text) = editor.document(document).map(|doc| doc.text().clone()) else {
                    return;
                };
                self.route(
                    Route::PrepareRename,
                    document,
                    seq,
                    ServerFeature::Rename,
                    |features| features.rename.is_some(),
                    |uri| Command::PrepareRename {
                        document,
                        uri,
                        seq,
                        position: lsp_position(position.line, position.col),
                        text: text.clone(),
                    },
                );
            }
            Request::Rename {
                document,
                seq,
                position,
                new_name,
                ..
            } => {
                self.route(
                    Route::Rename,
                    document,
                    seq,
                    ServerFeature::Rename,
                    |features| features.rename.is_some(),
                    |uri| Command::Rename {
                        document,
                        uri,
                        seq,
                        position: lsp_position(position.line, position.col),
                        new_name: new_name.clone(),
                    },
                );
            }
            Request::CodeActions {
                document,
                seq,
                start,
                end,
                ..
            } => {
                self.route(
                    Route::Actions,
                    document,
                    seq,
                    ServerFeature::CodeAction,
                    |features| features.code_action,
                    |uri| Command::CodeActions {
                        document,
                        uri,
                        seq,
                        range: lsp_range(start, end),
                    },
                );
            }
            Request::ChooseAction {
                document,
                seq,
                index,
            } => self.choose(document, seq, index),
            _ => {}
        }
    }

    /// Asks the server that listed it for the chosen code action.
    fn choose(&mut self, document: DocumentId, seq: u64, index: usize) {
        let Some((key, index)) = part_of(self.action_parts.as_ref(), seq, index) else {
            let fault = Fault::own(Kind::ResolveAction.what(), ACTION_GONE.to_owned());
            let answer = Answer::failed(Kind::ResolveAction, document, seq, fault);
            self.unsent.push((ServerKey::unknown(), answer));
            return;
        };
        let shown = self
            .what
            .take()
            .map(|what| self.shown(format!("{}: {what}", key.name()), what, document));
        self.ask(
            &key,
            Command::ChooseAction {
                document,
                seq,
                index,
            },
            shown,
        );
    }

    /// A go-to or references request, sent to the document's servers.
    fn goto(&mut self, document: DocumentId, seq: u64, kind: GotoKind, position: LineCol) {
        let (feature, has): (ServerFeature, fn(&ServerFeatures) -> bool) = match kind {
            GotoKind::Definition => (ServerFeature::GotoDefinition, |f| f.definition),
            GotoKind::Declaration => (ServerFeature::GotoDeclaration, |f| f.declaration),
            GotoKind::TypeDefinition => (ServerFeature::GotoTypeDefinition, |f| f.type_definition),
            GotoKind::Implementation => (ServerFeature::GotoImplementation, |f| f.implementation),
            GotoKind::References => (ServerFeature::References, |f| f.references),
        };
        self.goto_ask = Some((seq, document, kind, position));
        self.route(Route::Navigate, document, seq, feature, has, |uri| {
            Command::Goto {
                document,
                uri,
                seq,
                kind,
                position: lsp_position(position.line, position.col),
            }
        });
    }

    /// Formats through the document's server, or runs its external
    /// formatter on the workers.
    fn format<T>(
        &mut self,
        workers: &Workers<T>,
        document: DocumentId,
        seq: u64,
        text: Rope,
        source: FormatSource,
        label: String,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        match source {
            FormatSource::Server {
                ranges,
                tab_size,
                insert_spaces,
            } => {
                let whole = ranges.is_none();
                let sent = self.ask_first(
                    &label,
                    document,
                    ServerFeature::Format,
                    |features| {
                        if whole {
                            features.formatting
                        } else {
                            features.range_formatting
                        }
                    },
                    |uri| Command::Format {
                        document,
                        uri,
                        seq,
                        text,
                        ranges: ranges.map(|ranges| {
                            ranges
                                .into_iter()
                                .map(|(start, end)| lsp_range(start, end))
                                .collect()
                        }),
                        options: FormattingOptions {
                            tab_size,
                            insert_spaces,
                        },
                    },
                );
                if !sent {
                    self.not_sent(Kind::Format, document, seq);
                }
            }
            FormatSource::External { command, args, dir } => {
                let groups = self.groups.clone();
                let started = workers.blocking_held(
                    self.loader.start(label),
                    move || {
                        let result = crate::format::external(
                            &command,
                            &args,
                            &dir,
                            &text,
                            &groups,
                            crate::format::FORMAT_TIMEOUT,
                        );
                        T::from(LspDone::Formatted {
                            document,
                            seq,
                            result: result.map_err(ServerFailure::from),
                        })
                    },
                    move |message| {
                        T::from(LspDone::Formatted {
                            document,
                            seq,
                            result: Err(message.into()),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
        }
    }

    /// The editor applied or refused the edit given `token`: the server
    /// that asked for it is answered, or the code action's command runs.
    fn edit_done(&mut self, editor: &mut Editor, token: u64, result: &Result<(), String>) {
        let Some(follow) = self.follows.remove(&token) else {
            return;
        };
        if !self.current(&follow.key, follow.generation) {
            return;
        }
        if let Some(id) = follow.apply {
            self.send(
                &follow.key,
                Command::AnswerApplyEdit {
                    id,
                    result: result.clone(),
                },
            );
        }
        if result.is_ok()
            && let Some((document, command)) = follow.command
        {
            self.run_command(editor, &follow.key, document, command);
        }
    }

    /// `workspace/executeCommand` for a command the server lists; any
    /// other is said to be unsupported.
    fn run_command(
        &self,
        editor: &mut Editor,
        key: &ServerKey,
        document: DocumentId,
        command: protocol::Command,
    ) {
        let listed = self
            .servers
            .get(key)
            .is_some_and(|server| server.commands.contains(&command.command));
        if listed {
            let shown = self.shown(
                format!("{}: code action", key.name()),
                "code action",
                document,
            );
            if !self.send_shown(key, Command::Execute { document, command }, Some(shown)) {
                let fault = Fault::new(Kind::Execute.what(), Why::Ended);
                editor.set_message(fault.line(&key.name()));
            }
        } else {
            editor.set_message(format!("{} is not supported", command.command));
        }
    }

    /// Takes a result of a job this started.
    pub(crate) fn finished<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, done: LspDone)
    where
        T: From<LspDone> + Send + 'static,
    {
        self.take(editor, workers, done);
        self.tell(editor);
    }

    fn take<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, done: LspDone)
    where
        T: From<LspDone> + Send + 'static,
    {
        match done {
            LspDone::Root {
                document,
                path,
                language,
                root,
                packages,
                server_roots,
                options,
            } => self.attach(
                editor,
                workers,
                document,
                &path,
                &language,
                Roots {
                    root,
                    packages,
                    servers: server_roots,
                    options,
                },
            ),
            LspDone::Event {
                key,
                generation,
                event,
            } => {
                if self.current(&key, generation) {
                    self.event(editor, &key, event);
                }
            }
            LspDone::Answer {
                key,
                generation,
                mut answer,
                ended,
            } => {
                let gone = !self.servers.contains_key(&key);
                if !self.current(&key, generation) && (!ended || self.quitting)
                    || gone && matches!(answer, Answer::Executed { .. })
                {
                    return;
                }
                if let Some(fault) = answer.fault_mut()
                    && let Some((level, text)) = fault.message()
                {
                    let id = editor.note_server_message(&key.name(), &key.root, level, &text);
                    fault.set_kept(id);
                }
                self.take_answer(editor, workers, &key, generation, answer);
            }
            LspDone::Refused {
                key,
                generation,
                reason,
                stderr,
            } => {
                if self.current(&key, generation) {
                    self.refused(editor, &key, reason, &stderr);
                }
            }
            LspDone::Ended {
                key,
                generation,
                ended,
            } => {
                if self.current(&key, generation) {
                    self.ended(editor, &key, &ended);
                    self.drop_server(editor, workers, &key);
                }
            }
            LspDone::Located { seq, result } => {
                editor.goto_result(seq, result, Instant::now());
            }
            LspDone::SymbolsLocated { seq, result } => {
                editor.workspace_symbols_result(seq, result);
            }
            LspDone::Formatted {
                document,
                seq,
                result,
            } => {
                editor.format_result(document, seq, result, Instant::now());
            }
        }
    }

    /// A hover, completion, resolve or signature help request, sent to
    /// the document's servers.
    fn popup_request(&mut self, request: Request) {
        match request {
            Request::Hover {
                document,
                seq,
                position,
                text,
                ..
            } => {
                self.route(
                    Route::Hover,
                    document,
                    seq,
                    ServerFeature::Hover,
                    |features| features.hover,
                    |uri| Command::Hover {
                        document,
                        uri,
                        seq,
                        position: lsp_position(position.line, position.col),
                        text: text.clone(),
                    },
                );
            }
            Request::Completion {
                document,
                seq,
                position,
                text,
                trigger,
                ..
            } => {
                let trigger = completion_trigger(trigger);
                self.route(
                    Route::Completion,
                    document,
                    seq,
                    ServerFeature::Completion,
                    |features| features.completion.is_some(),
                    |uri| Command::Completion {
                        document,
                        uri,
                        seq,
                        position: lsp_position(position.line, position.col),
                        text: text.clone(),
                        trigger: trigger.clone(),
                    },
                );
            }
            Request::Resolve {
                document,
                seq,
                list,
                item,
            } => {
                if let Some((key, item)) = part_of(self.completion_parts.as_ref(), list, item) {
                    self.send(
                        &key,
                        Command::Resolve {
                            document,
                            seq,
                            list,
                            item,
                        },
                    );
                }
            }
            Request::SignatureHelp {
                document,
                seq,
                position,
                text,
                trigger,
                retrigger,
                ..
            } => {
                let trigger = signature_trigger(trigger);
                self.route(
                    Route::Signature,
                    document,
                    seq,
                    ServerFeature::SignatureHelp,
                    |features| features.signature.is_some(),
                    |uri| Command::Signature {
                        document,
                        uri,
                        seq,
                        position: lsp_position(position.line, position.col),
                        text: text.clone(),
                        trigger: trigger.clone(),
                        retrigger,
                    },
                );
            }
            _ => {}
        }
    }

    /// The document's open servers that are used for `feature` and have
    /// it, in priority order; the first open server when none does.
    fn targets(
        &self,
        document: DocumentId,
        feature: ServerFeature,
        has: impl Fn(&ServerFeatures) -> bool,
    ) -> Vec<ServerKey> {
        let Some(doc) = self.documents.get(&document) else {
            return Vec::new();
        };
        let open = || doc.servers.iter().filter(|attached| attached.open);
        let found: Vec<ServerKey> = open()
            .filter(|attached| {
                attached.config.uses(feature)
                    && self
                        .servers
                        .get(&attached.key)
                        .is_some_and(|server| has(&server.features))
            })
            .map(|attached| attached.key.clone())
            .collect();
        if found.is_empty() {
            open()
                .map(|attached| attached.key.clone())
                .take(1)
                .collect()
        } else {
            found
        }
    }

    /// Sends the command `make` builds from the document's URI to each
    /// of its servers for `feature`, their answers combined as `route`
    /// says; a server it cannot be sent to counts as ended.
    fn route(
        &mut self,
        route: Route,
        document: DocumentId,
        seq: u64,
        feature: ServerFeature,
        has: impl Fn(&ServerFeatures) -> bool,
        make: impl Fn(String) -> Command,
    ) {
        let targets = self.targets(document, feature, has);
        self.gathers.remove(&route);
        let uri = self.documents.get(&document).map(|doc| doc.uri.clone());
        let Some(uri) = uri.filter(|_| !targets.is_empty()) else {
            self.not_sent(route.kind(), document, seq);
            return;
        };
        if targets.len() > 1 {
            self.gathers.insert(
                route,
                Gather {
                    seq,
                    document,
                    servers: targets.clone(),
                    answers: targets.iter().map(|_| None).collect(),
                    unhelped: None,
                },
            );
        }
        let group = self.what.take().map(|what| {
            let origin = self.origin(document, what);
            (what, self.loader.group_from(activity::first, origin))
        });
        self.answered_route(route);
        let parts: Vec<Option<Part>> = targets
            .iter()
            .map(|key| {
                let (what, group) = group.as_ref()?;
                Some(group.part(format!("{}: {what}", key.name())))
            })
            .collect();
        if let Some((_, group)) = group {
            self.asking.insert(route, group);
        }
        for (key, part) in targets.iter().zip(parts) {
            self.ask(key, make(uri.clone()), part);
        }
    }

    /// Sends the command, its answer that the server ended when it cannot
    /// be sent.
    fn ask(&mut self, key: &ServerKey, command: Command, shown: Option<Part>) {
        if let Some(command) = self.try_send(key, command, shown)
            && let Some(answer) = Answer::ended(command)
        {
            self.unsent.push((key.clone(), answer));
        }
    }

    /// The answer to a request that has no server to go to: what the
    /// document's first server does instead.
    fn not_sent(&mut self, kind: Kind, document: DocumentId, seq: u64) {
        let now = Instant::now();
        let why = self.documents.get(&document).and_then(|doc| {
            doc.servers
                .iter()
                .filter_map(|attached| self.status(&attached.key))
                .find_map(|status| status.why_not(now))
        });
        let text = why.unwrap_or_else(|| NOT_STARTED.to_owned());
        let answer = Answer::failed(kind, document, seq, Fault::own(kind.what(), text));
        self.unsent.push((ServerKey::unknown(), answer));
    }

    /// The newest request of `route` is answered or replaced: it shows no
    /// more, whatever its servers still do.
    fn answered_route(&mut self, route: Route) {
        if let Some(group) = self.asking.remove(&route) {
            group.end();
        }
    }

    /// A request about the document, shown with the progress of its
    /// servers after `what`.
    fn origin(&self, document: DocumentId, what: &str) -> Origin {
        let servers = self.documents.get(&document).map_or_default(|doc| {
            doc.servers
                .iter()
                .filter_map(|attached| Some(self.servers.get(&attached.key)?.id))
                .collect()
        });
        Origin::Request {
            what: what.to_owned(),
            servers,
        }
    }

    /// An activity of one part, for a request about the document.
    fn shown(&self, label: String, what: &str, document: DocumentId) -> Part {
        let origin = self.origin(document, what);
        self.loader.group_from(activity::first, origin).part(label)
    }

    /// Sends the command `make` builds from the document's URI to the
    /// first of its servers for `feature`, `label` shown until it answers;
    /// false when it has none.
    fn ask_first(
        &mut self,
        label: &str,
        document: DocumentId,
        feature: ServerFeature,
        has: impl Fn(&ServerFeatures) -> bool,
        make: impl FnOnce(String) -> Command,
    ) -> bool {
        let Some(key) = self.targets(document, feature, has).into_iter().next() else {
            return false;
        };
        let Some(uri) = self.documents.get(&document).map(|doc| doc.uri.clone()) else {
            return false;
        };
        let shown = self.shown(label.to_owned(), label, document);
        self.ask(&key, make(uri), Some(shown));
        true
    }

    /// When the next waiting server is due to start again.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.servers
            .values()
            .filter_map(|server| match server.state {
                State::Waiting { until } => Some(until),
                State::Running { .. } | State::Stopped => None,
            })
            .chain(self.renames.as_ref().map(|wait| wait.deadline))
            .min()
    }

    /// Asks the ready servers about the renames of batch `op`; the
    /// editor gets their edits once all answered or the wait is over, at
    /// once when no server runs.
    pub(crate) fn will_rename(
        &mut self,
        editor: &mut Editor,
        op: u64,
        files: &[(PathBuf, PathBuf)],
        now: Instant,
    ) {
        if let Some(wait) = self.renames.take() {
            editor.will_rename_result(wait.op, wait.edits);
        }
        let left: BTreeSet<ServerKey> = self
            .servers
            .iter()
            .filter(|(_, server)| matches!(server.state, State::Running { ready: Some(_), .. }))
            .map(|(key, _)| key.clone())
            .collect();
        if left.is_empty() {
            editor.will_rename_result(op, Vec::new());
            return;
        }
        for key in &left {
            self.send(
                key,
                Command::WillRename {
                    op,
                    files: files.to_vec(),
                },
            );
        }
        self.renames = Some(RenameWait {
            op,
            left,
            edits: Vec::new(),
            deadline: now + WILL_RENAME_WAIT,
        });
    }

    /// A server answered about the renames, or is gone.
    fn renamed(
        &mut self,
        editor: &mut Editor,
        key: &ServerKey,
        op: u64,
        result: Result<Option<protocol::WorkspaceEdit>, Fault>,
    ) {
        let edit = match result {
            Ok(Some(edit)) => match self.editor_edit(editor, key, edit) {
                Ok(edit) => Some(edit),
                Err(message) => {
                    warn!("{}: rename edit not applied: {message}", key.command);
                    None
                }
            },
            Ok(None) => None,
            Err(fault) => {
                warn!("{}", fault.line(&key.name()));
                None
            }
        };
        let Some(wait) = self.renames.as_mut().filter(|wait| wait.op == op) else {
            return;
        };
        if !wait.left.remove(key) {
            return;
        }
        wait.edits.extend(edit);
        if wait.left.is_empty()
            && let Some(wait) = self.renames.take()
        {
            editor.will_rename_result(wait.op, wait.edits);
        }
    }

    /// The `did*` notifications of a finished batch to every ready
    /// server; each keeps those its filters take.
    pub(crate) fn did_file_ops(&self, done: &[FileOp]) {
        if done.is_empty() {
            return;
        }
        for (key, server) in &self.servers {
            if matches!(server.state, State::Running { ready: Some(_), .. }) {
                self.send(
                    key,
                    Command::FileOps {
                        done: done.to_vec(),
                    },
                );
            }
        }
    }

    /// Starts the waiting servers whose time has come.
    /// Also ends the wait for rename edits past its deadline; true when
    /// the editor got them.
    pub(crate) fn tick<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        now: Instant,
    ) -> bool
    where
        T: From<LspDone> + Send + 'static,
    {
        let due: Vec<ServerKey> = self
            .servers
            .iter()
            .filter(|(_, server)| matches!(server.state, State::Waiting { until } if until <= now))
            .map(|(key, _)| key.clone())
            .collect();
        let starting = self.loader.group(activity::starting);
        for key in due {
            self.start(editor, workers, &key, &starting);
        }
        if let Some(wait) = self.renames.take_if(|wait| wait.deadline <= now) {
            for key in &wait.left {
                warn!(
                    "{}: no answer to willRenameFiles in time; moving without its edit",
                    key.command
                );
            }
            editor.will_rename_result(wait.op, wait.edits);
            self.tell(editor);
            return true;
        }
        self.tell(editor);
        false
    }

    /// Asks every server to shut down; nothing restarts after this.
    pub(crate) fn shutdown(&mut self) {
        self.quitting = true;
        for server in self.servers.values_mut() {
            match &server.state {
                State::Running { commands, .. } => {
                    commands.try_send(Command::Shutdown.into()).ok();
                }
                State::Waiting { .. } => server.state = State::Stopped,
                State::Stopped => {}
            }
        }
    }

    /// Stops every server for a switch to another project; what they
    /// were asked and still answer is dropped, and servers start again as
    /// documents of the new project open.
    pub(crate) fn stop_all(&mut self, editor: &mut Editor) {
        let keys: Vec<ServerKey> = self.servers.keys().cloned().collect();
        for key in keys {
            self.stop(editor, &key);
        }
        self.documents.clear();
        self.follows.clear();
        self.renames = None;
        self.gathers.clear();
        self.completion_parts = None;
        self.action_parts = None;
        self.forwards.clear();
        for group in std::mem::take(&mut self.asking).into_values() {
            group.end();
        }
        self.stale = true;
        self.tell(editor);
    }

    /// Whether a server's task still runs.
    pub(crate) fn running(&self) -> bool {
        self.servers
            .values()
            .any(|server| matches!(server.state, State::Running { .. }))
    }

    pub(crate) fn kill_all(&self) {
        self.groups.kill_all();
    }

    fn current(&self, key: &ServerKey, generation: u64) -> bool {
        self.servers
            .get(key)
            .is_some_and(|server| server.generation == generation)
    }

    fn attach<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        document: DocumentId,
        path: &Path,
        language: &Language,
        roots: Roots,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        let Roots {
            root,
            packages,
            servers: server_roots,
            options,
        } = roots;
        let wanted = editor
            .document(document)
            .is_ok_and(|doc| doc.has_language_server() && doc.path() == Some(path));
        let Some(uri) = querion_lsp::uri_from_path(path) else {
            return;
        };
        if !wanted || self.quitting {
            return;
        }
        let servers = self.attached_servers(language, &root, &server_roots, &options, &packages);
        if servers.is_empty() {
            return;
        }
        let configs: Vec<(ServerKey, LanguageServer)> = servers
            .iter()
            .map(|attached| (attached.key.clone(), attached.config.clone()))
            .collect();
        self.documents.insert(
            document,
            Doc {
                uri,
                path: path.to_path_buf(),
                language: language.name.clone(),
                root,
                packages,
                server_roots,
                options,
                servers,
                encoding: None,
            },
        );
        self.stale = true;
        let starting = self.loader.group(activity::starting);
        for (key, config) in configs {
            self.serve(editor, workers, &key, config, &starting);
        }
    }

    /// The language's servers that run where `packages` are installed,
    /// each in the root of its own markers or else `root`, a server named
    /// twice once; one whose markers are required and not found does not
    /// run. Each takes the options its root gave it.
    fn attached_servers(
        &self,
        language: &Language,
        root: &Path,
        server_roots: &ServerRoots,
        options: &ServerOptions,
        packages: &BTreeMap<String, Option<Version>>,
    ) -> Vec<Attached> {
        let mut servers: Vec<Attached> = Vec::new();
        for config in &language.language_servers {
            if !config.applies(|name| packages.get(name).cloned().flatten()) {
                continue;
            }
            let Some(root) = entry_root(language, config, root, server_roots) else {
                continue;
            };
            let config = &with_options(
                config,
                options
                    .get(&(config.command.clone(), root.to_path_buf()))
                    .and_then(Option::as_ref),
            );
            let key = ServerKey::new(config, root.to_path_buf(), self.snippets);
            if servers.iter().any(|attached| attached.key == key) {
                continue;
            }
            servers.push(Attached {
                key,
                config: config.clone(),
                version: 0,
                editor_version: 0,
                open: false,
                whole_next: false,
            });
        }
        servers
    }

    /// Starts the key's server if there is none, or opens the documents
    /// waiting for it when it is ready.
    fn serve<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        key: &ServerKey,
        config: LanguageServer,
        starting: &Group,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        match self.servers.get(key).map(|server| &server.state) {
            None => {
                self.next_server += 1;
                self.servers.insert(
                    key.clone(),
                    Server {
                        id: ServerId(self.next_server),
                        config,
                        features: ServerFeatures::default(),
                        commands: Vec::new(),
                        generation: 0,
                        state: State::Stopped,
                        halt: ServerState::Stopped { crashes: 0 },
                        encoding: None,
                        crashes: VecDeque::new(),
                        told_missing: false,
                        bridge: Bridge::default(),
                    },
                );
                self.start(editor, workers, key, starting);
            }
            Some(State::Running {
                ready: Some(ready), ..
            }) => {
                let ready = *ready;
                self.open_waiting(editor, key, ready);
            }
            Some(_) => {}
        }
    }

    fn start<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        key: &ServerKey,
        starting: &Group,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        self.forget_documents(editor, key);
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        server.generation += 1;
        server.halt = ServerState::Stopped { crashes: 0 };
        server.bridge = Bridge::default();
        self.stale = true;
        let (commands, received) = channel::unbounded();
        server.state = State::Running {
            commands,
            ready: None,
        };
        let task = Task {
            key: key.clone(),
            generation: server.generation,
            config: server.config.clone(),
            commands: received,
            events: workers.spawner(),
            groups: self.groups.clone(),
            loader: self.loader.clone(),
            server: server.id,
            starting: Some(starting.part(key.name())),
        };
        let (key, generation) = (key.clone(), server.generation);
        info!(
            "starting {} for {}",
            server.config.command,
            key.root.display()
        );
        workers.spawn(task.run(), move |message| {
            T::from(LspDone::Ended {
                key,
                generation,
                ended: Ended::Crashed {
                    reason: format!("panicked: {message}"),
                    stderr: Vec::new(),
                },
            })
        });
    }

    /// Starts the servers of `keys` again; their commands.
    fn restarted<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        keys: &[ServerKey],
    ) -> Vec<String>
    where
        T: From<LspDone> + Send + 'static,
    {
        let starting = self.loader.group(activity::starting);
        keys.iter()
            .filter_map(|key| self.start_again(editor, workers, key, &starting))
            .collect()
    }

    /// Stops the servers of `keys`, which take options from their roots,
    /// and finds the servers of their documents again with the options
    /// asked anew; their commands.
    fn find_options_again<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        keys: &[ServerKey],
    ) -> Vec<String>
    where
        T: From<LspDone> + Send + 'static,
    {
        if keys.is_empty() {
            return Vec::new();
        }
        if let Some(hook) = &self.root_options.0 {
            for key in keys {
                hook.forget(&key.root);
            }
        }
        let ids: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, doc)| keys.iter().any(|key| doc.attached(key).is_some()))
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            let language = self
                .documents
                .get(&id)
                .and_then(|doc| editor.languages().iter().find(|l| l.name == doc.language))
                .cloned();
            self.close_everywhere(editor, id);
            let Some(doc) = self.documents.remove(&id) else {
                continue;
            };
            if let Some(language) = language {
                find_servers(workers, id, doc.path, language, self.root_options.clone());
            }
        }
        let mut commands = Vec::new();
        for key in keys {
            if let Some(server) = self.servers.get(key) {
                commands.push(server.config.command.clone());
            }
            self.stop(editor, key);
        }
        self.stale = true;
        commands
    }

    /// Stops the server if it runs and starts it with its crash count
    /// reset; its command, `None` for an unknown server.
    fn start_again<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        key: &ServerKey,
        starting: &Group,
    ) -> Option<String>
    where
        T: From<LspDone> + Send + 'static,
    {
        let server = self.servers.get_mut(key)?;
        if let State::Running { commands, .. } = &server.state {
            commands.try_send(Command::Shutdown.into()).ok();
        }
        server.crashes.clear();
        server.told_missing = false;
        let command = server.config.command.clone();
        self.start(editor, workers, key, starting);
        Some(command)
    }

    /// After the languages changed: each document goes to the servers of
    /// its language's new settings, or none when the language has no
    /// server any more; a server left without documents stops. The
    /// commands of the servers started for moved documents, in key
    /// order.
    pub(crate) fn reconfigure<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        languages: &Languages,
    ) -> Vec<String>
    where
        T: From<LspDone> + Send + 'static,
    {
        if self.quitting {
            return Vec::new();
        }
        let mut moved: BTreeMap<ServerKey, LanguageServer> = BTreeMap::new();
        let mut dropped = Vec::new();
        let mut again = Vec::new();
        let ids: Vec<DocumentId> = self.documents.keys().copied().collect();
        for id in ids {
            let Some(doc) = self.documents.get(&id) else {
                continue;
            };
            let Some(language) = languages
                .iter()
                .find(|language| language.name == doc.language)
                .filter(|language| !language.language_servers.is_empty())
            else {
                dropped.push(id);
                continue;
            };
            let unread = language
                .language_servers
                .iter()
                .flat_map(|server| server.when_package.iter().chain(&server.unless_package))
                .any(|package| !doc.packages.contains_key(&package.name))
                || language
                    .language_servers
                    .iter()
                    .filter_map(|server| server.markers(language))
                    .any(|markers| !doc.server_roots.contains_key(markers))
                || language.language_servers.iter().any(|server| {
                    self.root_options.wants(server)
                        && entry_root(language, server, &doc.root, &doc.server_roots).is_some_and(
                            |root| {
                                !doc.options
                                    .contains_key(&(server.command.clone(), root.to_path_buf()))
                            },
                        )
                });
            if unread {
                again.push((id, doc.path.clone(), language.clone()));
                dropped.push(id);
                continue;
            }
            let servers = self.attached_servers(
                language,
                &doc.root,
                &doc.server_roots,
                &doc.options,
                &doc.packages,
            );
            let same = servers.len() == doc.servers.len()
                && servers
                    .iter()
                    .zip(&doc.servers)
                    .all(|(new, old)| new.key == old.key && new.config == old.config);
            if same {
                continue;
            }
            self.close_everywhere(editor, id);
            for attached in &servers {
                moved.insert(attached.key.clone(), attached.config.clone());
            }
            if let Some(doc) = self.documents.get_mut(&id) {
                doc.servers = servers;
            }
        }
        for id in dropped {
            self.close_everywhere(editor, id);
            self.documents.remove(&id);
        }
        let unused: Vec<ServerKey> = self
            .servers
            .keys()
            .filter(|key| {
                !self
                    .documents
                    .values()
                    .any(|doc| doc.attached(key).is_some())
            })
            .cloned()
            .collect();
        for key in unused {
            self.stop(editor, &key);
        }
        let mut restarted = Vec::new();
        let starting = self.loader.group(activity::starting);
        for (key, config) in moved {
            if !self.servers.contains_key(&key) {
                restarted.push(config.command.clone());
            }
            self.serve(editor, workers, &key, config, &starting);
        }
        for (id, path, language) in again {
            find_servers(workers, id, path, language, self.root_options.clone());
        }
        self.stale = true;
        self.tell(editor);
        restarted
    }

    /// Closes the document on each server it is open on and drops what
    /// they said about it.
    fn close_everywhere(&mut self, editor: &mut Editor, document: DocumentId) {
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        for attached in &mut doc.servers {
            if attached.open
                && let Some(State::Running { commands, .. }) =
                    self.servers.get(&attached.key).map(|server| &server.state)
            {
                let close = Command::Close {
                    uri: doc.uri.clone(),
                };
                commands.try_send(close.into()).ok();
            }
            attached.open = false;
        }
        doc.encoding = None;
        editor.unsync(document);
        editor.set_diagnostics(document, Vec::new()).ok();
        editor.set_server_states(document, Vec::new());
    }

    /// Shuts the server down for good and forgets its documents.
    fn stop(&mut self, editor: &mut Editor, key: &ServerKey) {
        let Some(server) = self.servers.remove(key) else {
            return;
        };
        if let State::Running { commands, .. } = &server.state {
            commands.try_send(Command::Shutdown.into()).ok();
        }
        info!(
            "stopping {} for {}, no document uses it any more",
            server.config.command,
            key.root.display()
        );
        self.forget_documents(editor, key);
    }

    /// The server's documents are closed for it: its diagnostics
    /// cleared, changes no longer kept once no server has them.
    fn forget_documents(&mut self, editor: &mut Editor, key: &ServerKey) {
        let ids: Vec<DocumentId> = self.documents.keys().copied().collect();
        for id in ids {
            let Some(doc) = self.documents.get_mut(&id) else {
                continue;
            };
            let Some(index) = doc.servers.iter().position(|attached| &attached.key == key) else {
                continue;
            };
            doc.servers[index].open = false;
            let still = doc.servers.iter().any(|attached| attached.open);
            if !still {
                doc.encoding = None;
                editor.unsync(id);
            }
            editor.set_server_diagnostics(id, index, Vec::new()).ok();
            if still {
                let features = self.features_of(id);
                editor.set_server_features(id, features).ok();
            }
        }
    }

    /// What the document's open servers answer together, each limited
    /// to the features its entry uses; completion items are shown as the
    /// first completing server's.
    fn features_of(&self, document: DocumentId) -> ServerFeatures {
        let mut merged = ServerFeatures::default();
        let Some(doc) = self.documents.get(&document) else {
            return merged;
        };
        let mut first = None;
        for attached in doc.servers.iter().filter(|attached| attached.open) {
            let Some(server) = self.servers.get(&attached.key) else {
                continue;
            };
            first.get_or_insert_with(|| server.features.server.clone());
            merge_features(&mut merged, limited(&server.features, &attached.config));
        }
        if merged.server.is_empty() {
            merged.server = first.unwrap_or_default();
        }
        merged
    }

    fn event(&mut self, editor: &mut Editor, key: &ServerKey, event: Event) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let command = server.config.command.clone();
        match event {
            Event::Ready {
                encoding,
                sync,
                server: name,
                features,
            } => {
                server.features = server_features(&features, &command);
                server.commands.clone_from(&features.commands);
                let ready = (core_encoding(encoding), sync);
                server.encoding = Some(ready.0);
                self.stale = true;
                if let State::Running { ready: slot, .. } = &mut server.state {
                    *slot = Some(ready);
                }
                info!(
                    "{} ready for {}, positions in {}",
                    name.as_deref().unwrap_or(&command),
                    key.root.display(),
                    encoding.name()
                );
                if !self.quitting {
                    self.open_waiting(editor, key, ready);
                    self.dispatch_forwards(editor);
                }
            }
            Event::TsserverRequest { id, command, args } => {
                self.forwards.push(Forward {
                    volar: key.clone(),
                    id,
                    request: Some((command, args)),
                    ts: None,
                });
                self.dispatch_forwards(editor);
            }
            Event::Diagnostics {
                uri,
                version,
                items,
                ..
            } => self.diagnostics(editor, key, &uri, version, &items),
            Event::Log { level, text } => {
                log!(target: "querion::lsp", log_level(level), "{command}: {text}");
                Self::said(editor, key, level, &text, false);
            }
            Event::Message { level, text } => {
                log!(target: "querion::lsp", log_level(level), "{command}: {text}");
                Self::said(editor, key, level, &text, true);
            }
            Event::ApplyEdit { id, edit } => {
                let generation = server.generation;
                match self.editor_edit(editor, key, edit) {
                    Ok(mut edit) => {
                        edit.token = Some(self.follow(Follow {
                            key: key.clone(),
                            generation,
                            apply: Some(id),
                            command: None,
                        }));
                        editor.apply_edit(edit);
                    }
                    Err(message) => {
                        editor.set_message(message.clone());
                        self.send(
                            key,
                            Command::AnswerApplyEdit {
                                id,
                                result: Err(message),
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn follow(&mut self, follow: Follow) -> u64 {
        self.next_token += 1;
        self.follows.insert(self.next_token, follow);
        self.next_token
    }

    /// The server's edit for the editor: every document's edits, checked
    /// against the version the server named and the changes not sent to
    /// it yet.
    fn editor_edit(
        &self,
        editor: &Editor,
        key: &ServerKey,
        edit: protocol::WorkspaceEdit,
    ) -> Result<EditorEdit, String> {
        let Some(State::Running {
            ready: Some((encoding, _)),
            ..
        }) = self.servers.get(key).map(|server| &server.state)
        else {
            return Err("the language server is not running".to_owned());
        };
        let entries: Vec<(String, Option<i32>, Vec<protocol::TextEdit>)> =
            match (edit.document_changes, edit.changes) {
                (Some(changes), _) => changes
                    .into_iter()
                    .map(|change| match change {
                        DocumentChange::Edit(edit) => Ok((
                            edit.text_document.uri,
                            edit.text_document.version,
                            edit.edits,
                        )),
                        DocumentChange::Operation(_) => {
                            Err("file operations are not supported".to_owned())
                        }
                    })
                    .collect::<Result<_, _>>()?,
                (None, Some(changes)) => changes
                    .into_iter()
                    .map(|(uri, edits)| (uri, None, edits))
                    .collect(),
                (None, None) => Vec::new(),
            };
        let mut files: Vec<FileEdit> = Vec::new();
        for (uri, version, edits) in entries {
            let path = querion_lsp::path_from_uri(&uri)
                .ok_or_else(|| format!("cannot edit {uri}: not a file"))?;
            let open = self.documents.iter().find_map(|(&id, doc)| {
                doc.attached(key)
                    .filter(|(_, attached)| attached.open && doc.path == path)
                    .map(|(_, attached)| (id, attached))
            });
            let current = match (version, open) {
                (Some(version), Some((id, attached))) => {
                    attached.version == version && editor.is_current(id, attached.editor_version)
                }
                (Some(_), None) => false,
                (None, Some((id, attached))) => editor.is_current(id, attached.editor_version),
                (None, None) => true,
            };
            if !current {
                return Err(format!(
                    "{} changed since the server made this edit",
                    shown(editor, &path)
                ));
            }
            let edits = edits.into_iter().map(|edit| LspEdit {
                start: line_col(edit.range.start),
                end: line_col(edit.range.end),
                text: edit.new_text,
            });
            match files.iter_mut().find(|file| file.path == path) {
                Some(file) => file.edits.extend(edits),
                None => files.push(FileEdit {
                    path,
                    edits: edits.collect(),
                }),
            }
        }
        Ok(EditorEdit {
            token: None,
            encoding: *encoding,
            files,
        })
    }

    /// A server's answer handed to the editor.
    fn answered<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        key: &ServerKey,
        generation: u64,
        answer: Answer,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        let name = key.name();
        match answer {
            Answer::Locations { seq, result } => self.locate(editor, workers, key, seq, result),
            Answer::DocumentSymbols { seq, result } => {
                editor.document_symbols_result(seq, result.map_err(|fault| fault.shown(&name)));
            }
            Answer::DocumentColors {
                document,
                seq,
                result,
            } => {
                // A failed request keeps the colors shown.
                if let Ok(colors) = result {
                    editor.document_colors_result(document, seq, colors);
                }
            }
            Answer::WorkspaceSymbols { seq, result } => match result {
                Ok(symbols) => self.locate_symbols(editor, workers, key, seq, symbols),
                Err(fault) => {
                    editor.workspace_symbols_result(seq, Err(fault.shown(&name)));
                }
            },
            Answer::Prepared { seq, result } => {
                editor.prepare_rename_result(seq, result.map_err(|fault| fault.shown(&name)));
            }
            Answer::Renamed { seq, result } => {
                let result = match result {
                    Ok(Some(edit)) => self
                        .editor_edit(editor, key, edit)
                        .map(Some)
                        .map_err(ServerFailure::from),
                    Ok(None) => Ok(None),
                    Err(fault) => Err(fault.shown(&name)),
                };
                editor.rename_result(seq, result);
            }
            Answer::Actions { seq, result } => {
                editor.code_actions_result(seq, result.map_err(|fault| fault.shown(&name)));
            }
            Answer::Chosen { seq, result } => {
                let document = editor.focused_view().document();
                match result {
                    Err(fault) => {
                        editor.action_edit(seq, Err(fault.shown(&name)));
                    }
                    Ok((Some(edit), command)) => {
                        let result = self.editor_edit(editor, key, edit).map(|mut edit| {
                            edit.token = Some(self.follow(Follow {
                                key: key.clone(),
                                generation,
                                apply: None,
                                command: command.map(|command| (document, command)),
                            }));
                            edit
                        });
                        editor.action_edit(seq, result.map_err(ServerFailure::from));
                    }
                    Ok((None, Some(command))) => {
                        self.run_command(editor, key, document, command);
                    }
                    Ok((None, None)) => {}
                }
            }
            Answer::Executed { result } => {
                if let Err(fault) = result {
                    editor.show_failure(fault.shown(&name));
                }
            }
            Answer::Formatted {
                document,
                seq,
                result,
            } => {
                let result = result.map_err(|fault| fault.shown(&name));
                editor.format_result(document, seq, result, Instant::now());
            }
            Answer::WillRenamed { op, result } => self.renamed(editor, key, op, result),
            Answer::Tsserver { volar, id, result } => {
                let at = self.forwards.iter().position(|forward| {
                    forward.volar == volar && forward.id == id && forward.ts.as_ref() == Some(key)
                });
                if let Some(at) = at {
                    self.forwards.remove(at);
                    let body = match result {
                        Ok(body) => body,
                        Err(Why::Failed(why)) => {
                            self.bridge_failed(editor, key, &volar, &why);
                            None
                        }
                        Err(_) => {
                            self.bridge_ended(key, &volar);
                            None
                        }
                    };
                    self.send(&volar, Command::TsserverResponse { id, body });
                }
            }
            popup => answered(editor, &name, popup),
        }
    }

    /// An answer of one of the servers a request went to: kept until
    /// the answers it is combined with are in, handed on otherwise.
    fn take_answer<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        key: &ServerKey,
        generation: u64,
        answer: Answer,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        if let Answer::Raw { seq, result } = answer {
            if let Some(then) = self.raw.0.remove(&seq) {
                then(
                    editor,
                    &key.root,
                    result.map_err(|fault| fault.line(&key.name())),
                );
            }
            return;
        }
        if let Some((route, seq)) = route_of(&answer)
            && let Some(gather) = self.gathers.get_mut(&route)
            && gather.seq == seq
            && let Some(at) = gather.servers.iter().position(|server| server == key)
        {
            gather.answers[at] = Some((generation, answer));
            self.settle(editor, workers, route);
            return;
        }
        let newest = |parts: &Option<(u64, Parts)>, seq: u64, route: Route| {
            parts.as_ref().is_none_or(|(listed, _)| *listed <= seq)
                && !self.gathers.contains_key(&route)
        };
        match &answer {
            Answer::Completion {
                seq,
                result: Ok((_, items)),
                ..
            } if newest(&self.completion_parts, *seq, Route::Completion) => {
                self.completion_parts = Some((*seq, vec![(key.clone(), items.len())]));
            }
            Answer::Actions {
                seq,
                result: Ok(rows),
            } if newest(&self.action_parts, *seq, Route::Actions) => {
                self.action_parts = Some((*seq, vec![(key.clone(), rows.len())]));
            }
            _ => {}
        }
        self.answered(editor, workers, key, generation, answer);
    }

    /// Hands on the gathered answer once it is decided: the first server's
    /// with an answer that is not empty, else the first failure, which
    /// says why there is nothing, else the first one's, or what kept a
    /// TypeScript server from helping; a list merged from all of them.
    fn settle<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, route: Route)
    where
        T: From<LspDone> + Send + 'static,
    {
        let Some(gather) = self.gathers.get(&route) else {
            return;
        };
        if route.merged() {
            if gather.answers.iter().any(Option::is_none) {
                return;
            }
            if let Some(gather) = self.gathers.remove(&route) {
                self.answered_route(route);
                self.merge(editor, route, gather);
            }
            return;
        }
        let mut found = None;
        let mut failed = None;
        for (at, answer) in gather.answers.iter().enumerate() {
            match answer {
                None => return,
                Some((_, answer)) if !is_empty(answer) => {
                    found = Some(at);
                    break;
                }
                Some((_, answer)) if failed.is_none() && answer.is_failed() => failed = Some(at),
                Some(_) => {}
            }
        }
        let nothing = found.or(failed).is_none();
        let chosen = found.or(failed).unwrap_or(0);
        let Some(mut gather) = self.gathers.remove(&route) else {
            return;
        };
        self.answered_route(route);
        if let Some((generation, mut answer)) = gather.answers[chosen].take() {
            let key = gather.servers.swap_remove(chosen);
            if nothing && let Some(why) = gather.unhelped {
                let kind = route.kind();
                let fault = Fault::own(kind.what(), why);
                answer = Answer::failed(kind, gather.document, gather.seq, fault);
            }
            self.answered(editor, workers, &key, generation, answer);
        }
    }

    /// One completion or code action list from every server's, in their
    /// order; the first failure when there is nothing in it.
    fn merge(&mut self, editor: &mut Editor, route: Route, gather: Gather) {
        let Gather {
            seq,
            document,
            servers,
            answers,
            unhelped: _,
        } = gather;
        let mut items = Vec::new();
        let mut incomplete = false;
        let mut rows = Vec::new();
        let mut failed: Option<ServerFailure> = None;
        let mut parts = Vec::new();
        for (key, answer) in servers.into_iter().zip(answers) {
            let len = match answer.map(|(_, answer)| answer) {
                Some(Answer::Completion {
                    result: Ok((more, some)),
                    ..
                }) => {
                    incomplete |= more;
                    let len = some.len();
                    items.extend(some);
                    len
                }
                Some(Answer::Actions {
                    result: Ok(some), ..
                }) => {
                    let len = some.len();
                    rows.extend(some);
                    len
                }
                Some(
                    Answer::Actions {
                        result: Err(fault), ..
                    }
                    | Answer::Completion {
                        result: Err(fault), ..
                    },
                ) => {
                    failed.get_or_insert_with(|| fault.shown(&key.name()));
                    0
                }
                _ => 0,
            };
            parts.push((key, len));
        }
        if route == Route::Completion {
            self.completion_parts = Some((seq, parts));
            let now = Instant::now();
            match failed {
                Some(failure) if items.is_empty() => {
                    editor.completion_failed(document, seq, failure, now);
                }
                _ => {
                    editor.completion_result(document, seq, incomplete, items, now);
                }
            }
        } else {
            self.action_parts = Some((seq, parts));
            let result = match failed {
                Some(failure) if rows.is_empty() => Err(failure),
                _ => Ok(rows),
            };
            editor.code_actions_result(seq, result);
        }
    }

    /// Go-to locations in chars: open documents converted against their
    /// text now, closed files read on the workers, each once, places in
    /// files that do not exist dropped. A definition asked in a Vue
    /// document that the server could not answer is looked up by
    /// `component::definition` on the workers.
    fn locate<T>(
        &self,
        editor: &mut Editor,
        workers: &Workers<T>,
        key: &ServerKey,
        seq: u64,
        result: Result<Vec<protocol::Location>, Fault>,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        let known = self.servers.get(key).and_then(|server| server.encoding);
        let encoding = known.unwrap_or(Encoding::Utf16);
        let vue = self.vue_ask(editor, seq, encoding);
        let (locations, failed) = match result {
            Ok(locations) if known.is_some() => (locations, None),
            Ok(_) => (
                Vec::new(),
                Some(Fault::new(Kind::Navigate.what(), Why::Ended).shown(&key.name())),
            ),
            Err(fault) => (Vec::new(), Some(fault.shown(&key.name()))),
        };
        let mut found: Vec<Option<NavLocation>> = Vec::new();
        let mut closed: Vec<(usize, PathBuf, querion_lsp::Range)> = Vec::new();
        for location in locations {
            let Some(path) = querion_lsp::path_from_uri(&location.uri) else {
                continue;
            };
            if let Some(id) = editor.document_at(&path)
                && let Ok(text) = editor.document(id).map(|doc| doc.text().clone())
            {
                found.push(Some(nav_location(
                    path,
                    Some(id),
                    &text,
                    location.range,
                    encoding,
                )));
            } else {
                closed.push((found.len(), path, location.range));
                found.push(None);
            }
        }
        let answer = move |found, closed| {
            let places = read_locations(found, closed, encoding);
            failed.map_or(Ok(places), Err)
        };
        if closed.is_empty() && vue.is_none() {
            editor.goto_result(seq, answer(found, closed), Instant::now());
            return;
        }
        let started = workers.blocking(
            move || {
                let result = answer(found, closed);
                let result = match vue.and_then(|ask| component::definition(&ask, &result)) {
                    Some(location) => Ok(vec![location]),
                    None => result,
                };
                T::from(LspDone::Located { seq, result })
            },
            move |message| {
                T::from(LspDone::Located {
                    seq,
                    result: Err(format!("cannot read the locations: {message}").into()),
                })
            },
        );
        if let Err(message) = started {
            editor.goto_result(seq, Err(message.into()), Instant::now());
        }
    }

    /// What a definition asked in a Vue document needs to be looked up
    /// when its server cannot answer it.
    fn vue_ask(&self, editor: &Editor, seq: u64, encoding: Encoding) -> Option<VueAsk> {
        let (asked, document, kind, position) = self.goto_ask?;
        if asked != seq || kind != GotoKind::Definition {
            return None;
        }
        let doc = self.documents.get(&document)?;
        let language = editor.document(document).ok()?.language()?;
        let grammar = editor
            .languages()
            .iter()
            .find(|entry| entry.name == language)?
            .grammar
            .as_str();
        if querion_syntax::Grammar::from_name(grammar) != Some(querion_syntax::Grammar::Vue) {
            return None;
        }
        let text = editor.document(document).ok()?.text().clone();
        let cursor = clamped_char(
            text.slice(..),
            position.line,
            position.col,
            doc.encoding.unwrap_or(encoding),
        );
        Some(VueAsk {
            path: doc.path.clone(),
            text,
            cursor,
            root: doc.root.clone(),
        })
    }

    /// Workspace symbols at their places in chars: open documents
    /// converted against their text now, closed files read on the
    /// workers, each once. A symbol known by its file alone is at the
    /// file's start.
    fn locate_symbols<T>(
        &self,
        editor: &mut Editor,
        workers: &Workers<T>,
        key: &ServerKey,
        seq: u64,
        symbols: Vec<protocol::WorkspaceSymbol>,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        let Some(encoding) = self.servers.get(key).and_then(|server| server.encoding) else {
            let fault = Fault::new(Kind::WorkspaceSymbols.what(), Why::Ended);
            editor.workspace_symbols_result(seq, Err(fault.shown(&key.name())));
            return;
        };
        let mut found: Vec<Option<NavLocation>> = Vec::new();
        let mut closed: Vec<(usize, PathBuf, querion_lsp::Range)> = Vec::new();
        let mut kept = Vec::new();
        for symbol in symbols {
            let Some(path) = querion_lsp::path_from_uri(&symbol.uri) else {
                continue;
            };
            let range = symbol.range.unwrap_or(querion_lsp::Range {
                start: Position::new(0, 0),
                end: Position::new(0, 0),
            });
            if let Some(id) = editor.document_at(&path)
                && let Ok(text) = editor.document(id).map(|doc| doc.text().clone())
            {
                found.push(Some(nav_location(path, Some(id), &text, range, encoding)));
            } else {
                closed.push((found.len(), path, range));
                found.push(None);
            }
            kept.push(symbol);
        }
        let rows = move |found: Vec<Option<NavLocation>>| -> Vec<WorkspaceSymbolRow> {
            kept.into_iter()
                .zip(found)
                .filter_map(|(symbol, location)| {
                    Some(WorkspaceSymbolRow {
                        name: symbol.name,
                        kind: symbol.kind,
                        deprecated: symbol.deprecated,
                        container: symbol.container_name,
                        location: location?,
                    })
                })
                .collect()
        };
        if closed.is_empty() {
            editor.workspace_symbols_result(seq, Ok(rows(found)));
            return;
        }
        let started = workers.blocking(
            move || {
                T::from(LspDone::SymbolsLocated {
                    seq,
                    result: Ok(rows(read_places(found, closed, encoding))),
                })
            },
            move |message| {
                T::from(LspDone::SymbolsLocated {
                    seq,
                    result: Err(format!("cannot read the symbols' places: {message}").into()),
                })
            },
        );
        if let Err(message) = started {
            editor.workspace_symbols_result(seq, Err(message.into()));
        }
    }

    /// Opens every document of the server not open yet, with its text now.
    fn open_waiting(
        &mut self,
        editor: &mut Editor,
        key: &ServerKey,
        (encoding, sync): (Encoding, Sync),
    ) {
        let mut opens = Vec::new();
        let mut opened = Vec::new();
        for (&id, doc) in &mut self.documents {
            let Some(index) = doc
                .servers
                .iter()
                .position(|attached| &attached.key == key && !attached.open)
            else {
                continue;
            };
            let Ok(text) = editor.document(id).map(|d| d.text().clone()) else {
                continue;
            };
            let attached = &mut doc.servers[index];
            if sync != Sync::None {
                if doc.encoding.is_none() {
                    editor.sync(id, encoding).ok();
                    doc.encoding = Some(encoding);
                } else {
                    attached.whole_next = true;
                }
            }
            attached.open = true;
            attached.version += 1;
            attached.editor_version = editor
                .document(id)
                .map_or(0, querion_editor::Document::version);
            opens.push(Command::Open {
                uri: doc.uri.clone(),
                language: doc.language.clone(),
                version: attached.version,
                text,
            });
            opened.push(id);
        }
        for id in opened {
            let features = self.features_of(id);
            editor.set_server_features(id, features).ok();
        }
        for open in opens {
            self.send(key, open);
        }
    }

    /// The editor's changes to each open server: as given to one keeping
    /// them in the encoding they came in, as the whole text to the others.
    fn change(
        &mut self,
        document: DocumentId,
        editor_version: u64,
        changes: &[TextChange],
        text: &Rope,
    ) {
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        let mut sends = Vec::new();
        for attached in doc.servers.iter_mut().filter(|attached| attached.open) {
            let Some(State::Running {
                ready: Some((encoding, sync)),
                ..
            }) = self.servers.get(&attached.key).map(|server| &server.state)
            else {
                continue;
            };
            if *sync == Sync::None {
                continue;
            }
            attached.version += 1;
            attached.editor_version = editor_version;
            let (uri, version) = (doc.uri.clone(), attached.version);
            let whole =
                *sync == Sync::Full || attached.whole_next || doc.encoding != Some(*encoding);
            attached.whole_next = false;
            let command = if whole {
                Command::ChangeFull {
                    uri,
                    version,
                    text: text.clone(),
                }
            } else {
                Command::Change {
                    uri,
                    version,
                    changes: changes.iter().cloned().map(lsp_change).collect(),
                }
            };
            sends.push((attached.key.clone(), command));
        }
        for (key, command) in sends {
            self.send(&key, command);
        }
    }

    fn diagnostics(
        &self,
        editor: &mut Editor,
        key: &ServerKey,
        uri: &str,
        version: Option<i32>,
        items: &[querion_lsp::Diagnostic],
    ) {
        let Some(path) = querion_lsp::path_from_uri(uri) else {
            debug!("diagnostics for {uri}, not a file");
            return;
        };
        let Some((id, index, attached)) = self.documents.iter().find_map(|(&id, doc)| {
            doc.attached(key)
                .filter(|(_, attached)| attached.open && doc.path == path)
                .map(|(index, attached)| (id, index, attached))
        }) else {
            return;
        };
        if version.is_some_and(|version| version < attached.version)
            || !attached.config.uses(ServerFeature::Diagnostics)
        {
            return;
        }
        let Some(State::Running {
            ready: Some((encoding, _)),
            ..
        }) = self.servers.get(key).map(|server| &server.state)
        else {
            return;
        };
        let Ok(text) = editor.document(id).map(|d| d.text().clone()) else {
            return;
        };
        let converted = items
            .iter()
            .map(|item| diagnostic(text.slice(..), item, *encoding))
            .collect();
        editor.set_server_diagnostics(id, index, converted).ok();
    }

    /// After a server ended: the requests waiting for it go on without
    /// it, and Volar's requests sent to it are answered with nothing.
    fn drop_server<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, key: &ServerKey)
    where
        T: From<LspDone> + Send + 'static,
    {
        let routes: Vec<Route> = self.gathers.keys().copied().collect();
        for route in routes {
            let Some(gather) = self.gathers.get_mut(&route) else {
                continue;
            };
            let (seq, document) = (gather.seq, gather.document);
            let mut changed = false;
            for (server, answer) in gather.servers.iter().zip(&mut gather.answers) {
                if server == key && answer.is_none() {
                    let kind = route.kind();
                    let fault = Fault::new(kind.what(), Why::Ended);
                    *answer = Some((0, Answer::failed(kind, document, seq, fault)));
                    changed = true;
                }
            }
            if changed {
                self.settle(editor, workers, route);
            }
        }
        let forwards = std::mem::take(&mut self.forwards);
        for forward in forwards {
            if forward.volar == *key {
                continue;
            }
            if forward.ts.as_ref() == Some(key) {
                self.bridge_ended(key, &forward.volar);
                self.send(
                    &forward.volar,
                    Command::TsserverResponse {
                        id: forward.id,
                        body: None,
                    },
                );
                continue;
            }
            self.forwards.push(forward);
        }
        self.dispatch_forwards(editor);
    }

    /// Sends Volar's waiting requests to a ready TypeScript server of the
    /// same documents; with none and none starting, answers them with
    /// nothing so Volar does not wait.
    fn dispatch_forwards(&mut self, editor: &mut Editor) {
        let forwards = std::mem::take(&mut self.forwards);
        for mut forward in forwards {
            if forward.ts.is_some() {
                self.forwards.push(forward);
                continue;
            }
            match self.tsserver_for(&forward.volar) {
                Pick::Ready(ts) => {
                    let Some((command, args)) = forward.request.take() else {
                        continue;
                    };
                    let sent = self.send(
                        &ts,
                        Command::Tsserver {
                            volar: forward.volar.clone(),
                            id: forward.id.clone(),
                            command,
                            args,
                        },
                    );
                    if sent {
                        forward.ts = Some(ts);
                        self.forwards.push(forward);
                    } else {
                        self.send(
                            &forward.volar,
                            Command::TsserverResponse {
                                id: forward.id,
                                body: None,
                            },
                        );
                    }
                }
                Pick::Later => self.forwards.push(forward),
                Pick::Nowhere => {
                    self.no_bridge(editor, &forward.volar);
                    self.send(
                        &forward.volar,
                        Command::TsserverResponse {
                            id: forward.id,
                            body: None,
                        },
                    );
                }
            }
        }
    }

    /// The TypeScript server a Volar request goes to: another server of
    /// a document Volar has that runs `typescript.tsserverRequest`.
    fn tsserver_for(&self, volar: &ServerKey) -> Pick {
        let mut later = false;
        let others = self
            .documents
            .values()
            .filter(|doc| doc.attached(volar).is_some())
            .flat_map(|doc| doc.servers.iter())
            .filter(|attached| attached.key != *volar);
        for attached in others {
            match self
                .servers
                .get(&attached.key)
                .map(|server| (server, &server.state))
            {
                Some((server, State::Running { ready: Some(_), .. })) => {
                    if server
                        .commands
                        .iter()
                        .any(|command| command == querion_lsp::TSSERVER_REQUEST)
                    {
                        return Pick::Ready(attached.key.clone());
                    }
                }
                Some((_, State::Running { ready: None, .. } | State::Waiting { .. })) => {
                    later = true;
                }
                Some((_, State::Stopped)) | None => {}
            }
        }
        if later { Pick::Later } else { Pick::Nowhere }
    }

    fn ended(&mut self, editor: &mut Editor, key: &ServerKey, ended: &Ended) {
        if let Some(op) = self.renames.as_ref().map(|wait| wait.op) {
            self.renamed(editor, key, op, Ok(None));
        }
        self.forget_documents(editor, key);
        let quitting = self.quitting;
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let command = server.config.command.clone();
        let name = key.name();
        let was_running = matches!(server.state, State::Running { .. });
        server.state = State::Stopped;
        self.stale = true;
        if quitting || !was_running {
            return;
        }
        match ended {
            Ended::Clean => info!("{command} exited"),
            Ended::Missing => {
                if !server.told_missing {
                    server.told_missing = true;
                    warn!("{command} not found");
                }
                server.halt = ServerState::Missing;
                editor.note_server_message(&name, &key.root, MessageLevel::Error, "not found");
                editor.say_of_server(format!("{command} not found"));
            }
            Ended::Crashed { .. } | Ended::NotStarted(_) => {
                let (what, stderr) = match ended {
                    Ended::Crashed { reason, stderr } => {
                        (format!("crashed ({reason})"), stderr.as_slice())
                    }
                    Ended::NotStarted(reason) => (format!("failed to start: {reason}"), &[][..]),
                    Ended::Clean | Ended::Missing => return,
                };
                let now = Instant::now();
                server.crashes.push_back(now);
                while server
                    .crashes
                    .front()
                    .is_some_and(|&at| now.duration_since(at) > CRASH_WINDOW)
                {
                    server.crashes.pop_front();
                }
                let (text, said) = if let Some(&delay) = BACKOFF.get(server.crashes.len() - 1) {
                    server.state = State::Waiting { until: now + delay };
                    let text = format!("{what}, starting again in {} s", delay.as_secs());
                    (text.clone(), text)
                } else {
                    let crashes = BACKOFF.len();
                    server.halt = ServerState::Stopped { crashes };
                    let said = format!("stopped after {crashes} crashes");
                    (format!("{what}, {said}"), said)
                };
                warn!("{name} {text}");
                let text = with_lines(&text, stderr);
                editor.note_server_message(&name, &key.root, MessageLevel::Error, &text);
                editor.say_of_server(format!("{name} {said}"));
            }
        }
    }

    fn send(&self, key: &ServerKey, command: Command) -> bool {
        self.send_shown(key, command, None)
    }

    /// As `send`, `shown` ending with the answer.
    fn send_shown(&self, key: &ServerKey, command: Command, shown: Option<Part>) -> bool {
        self.try_send(key, command, shown).is_none()
    }

    /// The command back when the server does not take it.
    fn try_send(&self, key: &ServerKey, command: Command, shown: Option<Part>) -> Option<Command> {
        let Some(State::Running { commands, .. }) = self.servers.get(key).map(|s| &s.state) else {
            return Some(command);
        };
        commands
            .try_send(Sent { command, shown })
            .err()
            .map(|err| err.into_inner().command)
    }

    /// A server as the editor shows it.
    fn status(&self, key: &ServerKey) -> Option<ServerStatus> {
        let server = self.servers.get(key)?;
        Some(ServerStatus {
            command: key.command.clone(),
            name: key.name(),
            root: key.root.clone(),
            state: match &server.state {
                State::Running { ready: Some(_), .. } => ServerState::Running,
                State::Running { ready: None, .. } => ServerState::Starting {
                    again: !server.crashes.is_empty(),
                },
                State::Waiting { until } => ServerState::Crashed { until: *until },
                State::Stopped => server.halt.clone(),
            },
        })
    }

    /// Tells the editor the servers' states when one changed.
    fn tell(&mut self, editor: &mut Editor) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        for (&id, doc) in &self.documents {
            let states = doc
                .servers
                .iter()
                .filter_map(|attached| self.status(&attached.key))
                .collect();
            editor.set_server_states(id, states);
        }
        let all = self
            .servers
            .keys()
            .filter_map(|key| self.status(key))
            .collect();
        editor.set_servers(all);
    }

    /// The server refused `initialize`.
    fn refused(&mut self, editor: &mut Editor, key: &ServerKey, reason: String, stderr: &[String]) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let name = key.name();
        warn!("{name} failed to start: {reason}");
        if let State::Running { commands, .. } = &server.state {
            commands.try_send(Command::Shutdown.into()).ok();
        }
        let text = with_lines(&format!("failed to start: {reason}"), stderr);
        editor.note_server_message(&name, &key.root, MessageLevel::Error, &text);
        server.state = State::Stopped;
        server.halt = ServerState::Failed(reason);
        self.stale = true;
        if let Some(why) = self.status(key).and_then(|s| s.why_not(Instant::now())) {
            editor.say_of_server(why);
        }
        self.forget_documents(editor, key);
    }

    /// What a server said with `showMessage`, or told the log.
    fn said(editor: &mut Editor, key: &ServerKey, level: Level, text: &str, shown: bool) {
        let name = key.name();
        let level = match level {
            Level::Error => MessageLevel::Error,
            Level::Warn => MessageLevel::Warning,
            Level::Info => MessageLevel::Info,
            Level::Debug if shown => MessageLevel::Log,
            Level::Debug => return,
        };
        let id = editor.note_server_message(&name, &key.root, level, text);
        if !shown || level == MessageLevel::Log {
            return;
        }
        if level == MessageLevel::Error {
            editor.mark_server_message(id);
        }
        let text = cleaned(text);
        let line = first_line(&text);
        if !line.is_empty() {
            editor.say_of_server(format!("{name}: {line}"));
        }
    }

    /// Volar asked for a TypeScript server and has none, said once per
    /// its start.
    fn no_bridge(&mut self, editor: &mut Editor, volar: &ServerKey) {
        if self.quitting {
            return;
        }
        let name = volar.name();
        let text = "no TypeScript server, script features are off";
        self.unhelped(volar, &format!("{name} has {text}"));
        let Some(server) = self.servers.get_mut(volar) else {
            return;
        };
        if std::mem::replace(&mut server.bridge.none, true) {
            return;
        }
        warn!("{name} has {text}");
        let id = editor.note_server_message(&name, &volar.root, MessageLevel::Error, text);
        editor.mark_server_message(id);
        editor.say_of_server(format!("{name} has {text}"));
    }

    /// The TypeScript server could not answer Volar; kept each time, said
    /// once per Volar's start.
    fn bridge_failed(&mut self, editor: &mut Editor, ts: &ServerKey, volar: &ServerKey, why: &str) {
        let (name, asker) = (ts.name(), volar.name());
        warn!(target: "querion::lsp", "{name} cannot answer {asker}: {why}");
        let text = format!("cannot answer {asker}: {why}");
        let id = editor.note_server_message(&name, &ts.root, MessageLevel::Error, &text);
        let text = cleaned(&text);
        let said = format!("{name} {}", first_line(&text));
        self.unhelped(volar, &said);
        let Some(server) = self.servers.get_mut(volar) else {
            return;
        };
        if std::mem::replace(&mut server.bridge.failed, true) {
            return;
        }
        editor.mark_server_message(id);
        editor.say_of_server(said);
    }

    /// The TypeScript server ended before answering Volar.
    fn bridge_ended(&mut self, ts: &ServerKey, volar: &ServerKey) {
        self.unhelped(volar, &format!("{} ended before answering", ts.name()));
    }

    /// Volar got no help with what it is asked now: `why` is said in
    /// place of nothing found.
    fn unhelped(&mut self, volar: &ServerKey, why: &str) {
        for gather in self.gathers.values_mut() {
            let waits = gather
                .servers
                .iter()
                .zip(&gather.answers)
                .any(|(server, answer)| server == volar && answer.is_none());
            if waits {
                gather.unhelped.get_or_insert_with(|| why.to_owned());
            }
        }
    }
}

/// The highest directory from the file's up to the nearest one holding
/// `.git` that holds one of `markers`; the file's directory without one.
pub(crate) fn find_root(path: &Path, markers: &[String]) -> PathBuf {
    find_marker_root(path, markers).unwrap_or_else(|| path.parent().unwrap_or(path).to_path_buf())
}

/// The highest directory from the file's up to the nearest one holding
/// `.git` that holds one of `markers`, if one does.
pub(crate) fn find_marker_root(path: &Path, markers: &[String]) -> Option<PathBuf> {
    let dir = path.parent().unwrap_or(path);
    let mut top = None;
    for ancestor in dir.ancestors() {
        if markers.iter().any(|marker| ancestor.join(marker).exists()) {
            top = Some(ancestor);
        }
        if ancestor.join(MARKER_STOP).exists() {
            break;
        }
    }
    top.map(Path::to_path_buf)
}

/// The root of each marker list the language's servers name, `None` for
/// a list no directory matches.
/// Why a server ended unasked: its exit, after the write that failed
/// unless the write broke only because the server had already exited.
fn crash_reason(write: Option<&io::Error>, status: Option<io::Result<ExitStatus>>) -> String {
    let exited = matches!(status, Some(Ok(_)));
    let status = match status {
        Some(Ok(status)) => status.to_string(),
        Some(Err(err)) => err.to_string(),
        None => "did not exit".to_owned(),
    };
    match write {
        Some(err) if !(exited && err.kind() == io::ErrorKind::BrokenPipe) => {
            format!("cannot write to the server: {err}; {status}")
        }
        _ => status,
    }
}

fn server_roots(language: &Language, path: &Path) -> ServerRoots {
    language
        .language_servers
        .iter()
        .filter_map(|server| server.markers(language).cloned())
        .map(|markers| {
            let found = find_marker_root(path, &markers);
            (markers, found)
        })
        .collect()
}

/// The root a server entry runs in: of its markers, else `root`; `None`
/// when its markers are required and none was found.
fn entry_root<'a>(
    language: &Language,
    server: &LanguageServer,
    root: &'a Path,
    server_roots: &'a ServerRoots,
) -> Option<&'a Path> {
    let found = server
        .markers(language)
        .and_then(|markers| server_roots.get(markers))
        .and_then(Option::as_deref);
    match found {
        Some(found) => Some(found),
        None if server.roots_required => None,
        None => Some(root),
    }
}

/// The options the hook gives the language's servers that want them in
/// their roots.
fn root_options(
    hook: &Hook,
    language: &Language,
    root: &Path,
    server_roots: &ServerRoots,
) -> ServerOptions {
    let Some(hook) = &hook.0 else {
        return ServerOptions::new();
    };
    let mut options = ServerOptions::new();
    for server in &language.language_servers {
        if !hook.wants(server) {
            continue;
        }
        let Some(root) = entry_root(language, server, root, server_roots) else {
            continue;
        };
        let key = (server.command.clone(), root.to_path_buf());
        if let std::collections::btree_map::Entry::Vacant(entry) = options.entry(key) {
            entry.insert(hook.options(server, root));
        }
    }
    options
}

/// The entry with `extra`'s keys added to its initialization options
/// where it has none of its own.
fn with_options(
    server: &LanguageServer,
    extra: Option<&serde_json::Map<String, serde_json::Value>>,
) -> LanguageServer {
    let mut server = server.clone();
    let Some(extra) = extra else {
        return server;
    };
    match &mut server.initialization_options {
        None => server.initialization_options = Some(serde_json::Value::Object(extra.clone())),
        Some(serde_json::Value::Object(own)) => {
            for (key, value) in extra {
                own.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        Some(_) => {}
    }
    server
}

/// Finds the document's project root and the installed versions of
/// the packages its language's servers name on the workers; the
/// servers start once they are known.
fn find_servers<T>(
    workers: &Workers<T>,
    document: DocumentId,
    path: PathBuf,
    language: Language,
    hook: Hook,
) where
    T: From<LspDone> + Send + 'static,
{
    let job_path = path.clone();
    let started = workers.blocking(
        move || {
            let root = find_root(&job_path, &language.roots);
            let packages = package_versions(&language, &job_path, &root);
            let server_roots = server_roots(&language, &job_path);
            let options = root_options(&hook, &language, &root, &server_roots);
            T::from(LspDone::Root {
                document,
                path: job_path,
                language,
                root,
                packages,
                server_roots,
                options,
            })
        },
        move |message| {
            warn!(
                "cannot find the project root of {}: {message}",
                path.display()
            );
            T::from(LspDone::Ended {
                key: ServerKey::unknown(),
                generation: 0,
                ended: Ended::NotStarted(message),
            })
        },
    );
    if let Err(message) = started {
        warn!("{message}");
    }
}

fn completion_trigger(trigger: CompletionTrigger) -> querion_lsp::CompletionTrigger {
    match trigger {
        CompletionTrigger::Invoked => querion_lsp::CompletionTrigger::Invoked,
        CompletionTrigger::Character(c) => querion_lsp::CompletionTrigger::Character(c),
        CompletionTrigger::Incomplete => querion_lsp::CompletionTrigger::Incomplete,
    }
}

fn signature_trigger(trigger: SignatureTrigger) -> querion_lsp::SignatureTrigger {
    match trigger {
        SignatureTrigger::Invoked => querion_lsp::SignatureTrigger::Invoked,
        SignatureTrigger::Character(c) => querion_lsp::SignatureTrigger::Character(c),
        SignatureTrigger::ContentChange => querion_lsp::SignatureTrigger::ContentChange,
    }
}

/// The installed versions of the packages the language's servers name.
fn package_versions(
    language: &Language,
    path: &Path,
    root: &Path,
) -> BTreeMap<String, Option<Version>> {
    language
        .language_servers
        .iter()
        .flat_map(|server| server.when_package.iter().chain(&server.unless_package))
        .map(|package| package.name.clone())
        .collect::<BTreeSet<String>>()
        .into_iter()
        .map(|name| {
            let version = crate::package::installed_version(path, root, &name);
            (name, version)
        })
        .collect()
}

/// The server of item `index` of the merged list `seq`, and its index
/// in that server's own list.
fn part_of(parts: Option<&(u64, Parts)>, seq: u64, index: usize) -> Option<(ServerKey, usize)> {
    let (_, parts) = parts.filter(|(listed, _)| *listed == seq)?;
    let mut start = 0;
    for (key, len) in parts {
        if index < start + len {
            return Some((key.clone(), index - start));
        }
        start += len;
    }
    None
}

/// The route an answer is gathered under and its request's `seq`.
const fn route_of(answer: &Answer) -> Option<(Route, u64)> {
    Some(match answer {
        Answer::Hover { seq, .. } => (Route::Hover, *seq),
        Answer::Signature { seq, .. } => (Route::Signature, *seq),
        Answer::Locations { seq, .. } => (Route::Navigate, *seq),
        Answer::Prepared { seq, .. } => (Route::PrepareRename, *seq),
        Answer::Renamed { seq, .. } => (Route::Rename, *seq),
        Answer::DocumentSymbols { seq, .. } => (Route::DocumentSymbols, *seq),
        Answer::WorkspaceSymbols { seq, .. } => (Route::WorkspaceSymbols, *seq),
        Answer::DocumentColors { document, seq, .. } => (Route::Colors(*document), *seq),
        Answer::Completion { seq, .. } => (Route::Completion, *seq),
        Answer::Actions { seq, .. } => (Route::Actions, *seq),
        _ => return None,
    })
}

/// Whether an answer has nothing to show, so the next server's is
/// taken.
fn is_empty(answer: &Answer) -> bool {
    match answer {
        Answer::Hover { result, .. } => !matches!(
            result,
            Ok(Some(contents)) if !contents.text.trim().is_empty()
        ),
        Answer::Signature { result, .. } => !matches!(
            result,
            Ok(Some(help)) if !help.signatures.is_empty()
        ),
        Answer::Locations { result, .. } => !result.as_ref().is_ok_and(|found| !found.is_empty()),
        Answer::Prepared { result, .. } => !result.as_ref().is_ok_and(Option::is_some),
        Answer::Renamed { result, .. } => !result.as_ref().is_ok_and(Option::is_some),
        Answer::DocumentSymbols { result, .. } => {
            !result.as_ref().is_ok_and(|found| !found.is_empty())
        }
        Answer::WorkspaceSymbols { result, .. } => {
            !result.as_ref().is_ok_and(|found| !found.is_empty())
        }
        Answer::DocumentColors { result, .. } => {
            !result.as_ref().is_ok_and(|found| !found.is_empty())
        }
        _ => false,
    }
}

/// The features its entry uses, the others off.
fn limited(features: &ServerFeatures, config: &LanguageServer) -> ServerFeatures {
    let uses = |feature| config.uses(feature);
    ServerFeatures {
        server: features.server.clone(),
        hover: features.hover && uses(ServerFeature::Hover),
        completion: features
            .completion
            .clone()
            .filter(|_| uses(ServerFeature::Completion)),
        resolve: features.resolve && uses(ServerFeature::Completion),
        signature: features
            .signature
            .clone()
            .filter(|_| uses(ServerFeature::SignatureHelp)),
        definition: features.definition && uses(ServerFeature::GotoDefinition),
        declaration: features.declaration && uses(ServerFeature::GotoDeclaration),
        type_definition: features.type_definition && uses(ServerFeature::GotoTypeDefinition),
        implementation: features.implementation && uses(ServerFeature::GotoImplementation),
        references: features.references && uses(ServerFeature::References),
        rename: features.rename.filter(|_| uses(ServerFeature::Rename)),
        code_action: features.code_action && uses(ServerFeature::CodeAction),
        formatting: features.formatting && uses(ServerFeature::Format),
        range_formatting: features.range_formatting && uses(ServerFeature::Format),
        document_symbols: features.document_symbols && uses(ServerFeature::DocumentSymbols),
        workspace_symbols: features.workspace_symbols && uses(ServerFeature::WorkspaceSymbols),
        document_colors: features.document_colors && uses(ServerFeature::DocumentColors),
    }
}

/// `into` answering what `more` answers too; completion items are shown
/// as the first completing server's.
fn merge_features(into: &mut ServerFeatures, more: ServerFeatures) {
    fn union(into: &mut Vec<String>, more: Vec<String>) {
        for item in more {
            if !into.contains(&item) {
                into.push(item);
            }
        }
    }
    if into.completion.is_none() && more.completion.is_some() {
        into.server = more.server;
    }
    into.hover |= more.hover;
    into.completion = match (into.completion.take(), more.completion) {
        (Some(mut triggers), Some(others)) => {
            union(&mut triggers, others);
            Some(triggers)
        }
        (one, other) => one.or(other),
    };
    into.resolve |= more.resolve;
    into.signature = match (into.signature.take(), more.signature) {
        (Some((mut triggers, mut retriggers)), Some((others, more_retriggers))) => {
            union(&mut triggers, others);
            union(&mut retriggers, more_retriggers);
            Some((triggers, retriggers))
        }
        (one, other) => one.or(other),
    };
    into.definition |= more.definition;
    into.declaration |= more.declaration;
    into.type_definition |= more.type_definition;
    into.implementation |= more.implementation;
    into.references |= more.references;
    into.rename = match (into.rename, more.rename) {
        (Some(one), Some(other)) => Some(one || other),
        (one, other) => one.or(other),
    };
    into.code_action |= more.code_action;
    into.formatting |= more.formatting;
    into.range_formatting |= more.range_formatting;
    into.document_symbols |= more.document_symbols;
    into.workspace_symbols |= more.workspace_symbols;
    into.document_colors |= more.document_colors;
}

const fn core_encoding(encoding: PositionEncoding) -> Encoding {
    match encoding {
        PositionEncoding::Utf8 => Encoding::Utf8,
        PositionEncoding::Utf16 => Encoding::Utf16,
        PositionEncoding::Utf32 => Encoding::Utf32,
    }
}

const fn log_level(level: Level) -> log::Level {
    match level {
        Level::Error => log::Level::Error,
        Level::Warn => log::Level::Warn,
        Level::Info => log::Level::Info,
        Level::Debug => log::Level::Debug,
    }
}

fn lsp_position(line: usize, col: usize) -> Position {
    Position::new(
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(col).unwrap_or(u32::MAX),
    )
}

fn lsp_change(change: TextChange) -> querion_lsp::TextChange {
    querion_lsp::TextChange {
        range: Some(querion_lsp::Range {
            start: lsp_position(change.start.line, change.start.col),
            end: lsp_position(change.end.line, change.end.col),
        }),
        text: change.text,
    }
}

fn lsp_range(start: LineCol, end: LineCol) -> querion_lsp::Range {
    querion_lsp::Range {
        start: lsp_position(start.line, start.col),
        end: lsp_position(end.line, end.col),
    }
}

const fn line_col(pos: Position) -> LineCol {
    LineCol::new(pos.line as usize, pos.character as usize)
}

/// The path as messages show it: under the project root relative to it.
fn shown(editor: &Editor, path: &Path) -> String {
    path.strip_prefix(editor.project_root())
        .unwrap_or(path)
        .display()
        .to_string()
}

/// The char at an LSP position: a line past the end is the end of the
/// text, a column past the line's end its end, a column inside a char
/// that char's start.
pub(crate) fn char_at(text: RopeSlice<'_>, pos: Position, encoding: Encoding) -> usize {
    clamped_char(text, pos.line as usize, pos.character as usize, encoding)
}

fn nav_location(
    path: PathBuf,
    document: Option<DocumentId>,
    text: &Rope,
    range: querion_lsp::Range,
    encoding: Encoding,
) -> NavLocation {
    NavLocation::from_units(
        path,
        document,
        text.slice(..),
        line_col(range.start),
        line_col(range.end),
        encoding,
    )
}

/// `found` with the `closed` places filled from their files, each read
/// once; a file that does not exist drops its places, one that cannot
/// be read or is too large for whole-file features gives them by line
/// alone.
fn read_locations(
    found: Vec<Option<NavLocation>>,
    closed: Vec<(usize, PathBuf, querion_lsp::Range)>,
    encoding: Encoding,
) -> Vec<NavLocation> {
    read_places(found, closed, encoding)
        .into_iter()
        .flatten()
        .collect()
}

/// As `read_locations`, each place kept at its index.
fn read_places(
    mut found: Vec<Option<NavLocation>>,
    closed: Vec<(usize, PathBuf, querion_lsp::Range)>,
    encoding: Encoding,
) -> Vec<Option<NavLocation>> {
    let mut read: BTreeMap<PathBuf, Option<Option<Rope>>> = BTreeMap::new();
    for (at, path, range) in closed {
        let text = read.entry(path.clone()).or_insert_with(|| {
            match crate::file::read(&path, crate::file::ReadAs::Text) {
                Ok(loaded) => {
                    Some(Some(loaded.file.text).filter(|text| text.len_bytes() <= WHOLE_FILE_LIMIT))
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => None,
                Err(_) => Some(None),
            }
        });
        let Some(text) = text.as_ref() else {
            continue;
        };
        if let Some(slot) = found.get_mut(at) {
            *slot = Some(match text {
                Some(text) => nav_location(path, None, text, range, encoding),
                None => NavLocation::line_only(path, range.start.line as usize),
            });
        }
    }
    found
}

fn server_features(features: &Features, command: &str) -> ServerFeatures {
    ServerFeatures {
        server: command.to_owned(),
        hover: features.hover,
        definition: features.definition,
        declaration: features.declaration,
        type_definition: features.type_definition,
        implementation: features.implementation,
        references: features.references,
        rename: features.rename.map(|rename| rename.prepare),
        code_action: features.code_action.is_some(),
        formatting: features.formatting,
        range_formatting: features.range_formatting,
        document_symbols: features.document_symbols,
        workspace_symbols: features.workspace_symbols,
        document_colors: features.document_colors,
        completion: features
            .completion
            .as_ref()
            .map(|completion| completion.triggers.clone()),
        resolve: features
            .completion
            .as_ref()
            .is_some_and(|completion| completion.resolve),
        signature: features
            .signature
            .as_ref()
            .map(|signature| (signature.triggers.clone(), signature.retriggers.clone())),
    }
}

/// A popup answer of the server `name` handed to the editor.
fn answered(editor: &mut Editor, name: &str, answer: Answer) {
    match answer {
        Answer::Hover {
            document,
            seq,
            result,
        } => {
            match result {
                Ok(contents) => editor.hover_result(document, seq, contents),
                Err(fault) => editor.hover_failed(document, seq, fault.shown(name)),
            };
        }
        Answer::Completion {
            document,
            seq,
            result,
        } => {
            let now = Instant::now();
            match result {
                Ok((incomplete, items)) => {
                    editor.completion_result(document, seq, incomplete, items, now)
                }
                Err(fault) => editor.completion_failed(document, seq, fault.shown(name), now),
            };
        }
        Answer::Resolved {
            document,
            seq,
            result,
        } => {
            let (detail, documentation) = result.unwrap_or_default();
            editor.resolve_result(document, seq, detail, documentation);
        }
        Answer::Signature {
            document,
            seq,
            result,
        } => {
            match result {
                Ok(help) => editor.signature_result(document, seq, help),
                Err(fault) => editor.signature_failed(document, seq, fault.shown(name)),
            };
        }
        _ => {}
    }
}

fn doc_of(markup: Markup) -> PopupDoc {
    PopupDoc {
        markdown: markup.markdown,
        text: markup.text,
    }
}

fn documentation(doc: &Documentation) -> PopupDoc {
    match doc {
        Documentation::Plain(text) => PopupDoc {
            markdown: false,
            text: text.clone(),
        },
        Documentation::Markup(content) => PopupDoc {
            markdown: content.kind != "plaintext",
            text: content.value.clone(),
        },
    }
}

fn item_edit(
    text: RopeSlice<'_>,
    range: querion_lsp::Range,
    new: &str,
    encoding: Encoding,
) -> ItemEdit {
    ItemEdit {
        start: char_at(text, range.start, encoding),
        end: char_at(text, range.end, encoding),
        text: new.to_owned(),
    }
}

/// A completion item with its ranges in chars of `text`; an
/// `InsertReplaceEdit` gives its insert range.
fn completion_item(
    text: RopeSlice<'_>,
    item: &protocol::CompletionItem,
    encoding: Encoding,
) -> CompletionItem {
    let part = |part: fn(&protocol::CompletionItemLabelDetails) -> Option<&String>| {
        item.label_details
            .as_ref()
            .and_then(part)
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    CompletionItem {
        source: Source::Server,
        tier: 0,
        label: item.label.clone(),
        kind: item.kind.and_then(|kind| u32::try_from(kind).ok()),
        label_detail: part(|details| details.detail.as_ref()),
        label_description: part(|details| details.description.as_ref()),
        detail: item.detail.clone(),
        documentation: item.documentation.as_ref().map(documentation),
        deprecated: item.deprecated == Some(true)
            || item.tags.as_ref().is_some_and(|tags| tags.contains(&1)),
        preselect: item.preselect == Some(true),
        sort_text: item.sort_text.clone(),
        filter_text: item.filter_text.clone(),
        insert_text: item.insert_text.clone(),
        snippet: item.insert_text_format == Some(2),
        edit: item.text_edit.as_ref().map(|edit| match edit {
            CompletionTextEdit::Edit(edit) => item_edit(text, edit.range, &edit.new_text, encoding),
            CompletionTextEdit::InsertReplace(edit) => {
                item_edit(text, edit.insert, &edit.new_text, encoding)
            }
        }),
        additional: item
            .additional_text_edits
            .iter()
            .flatten()
            .map(|edit| item_edit(text, edit.range, &edit.new_text, encoding))
            .collect(),
    }
}

fn signature_help(help: &protocol::SignatureHelp) -> SignatureHelp {
    let index = |n: Option<u32>| n.map(|n| n as usize);
    SignatureHelp {
        signatures: help
            .signatures
            .iter()
            .map(|signature| Signature {
                label: signature.label.clone(),
                documentation: signature.documentation.as_ref().map(documentation),
                parameters: signature
                    .parameters
                    .iter()
                    .flatten()
                    .map(|parameter| Parameter {
                        label: match &parameter.label {
                            protocol::ParameterLabel::Text(text) => {
                                ParameterLabel::Text(text.clone())
                            }
                            protocol::ParameterLabel::Offsets([start, end]) => {
                                ParameterLabel::Offsets(*start, *end)
                            }
                        },
                        documentation: parameter.documentation.as_ref().map(documentation),
                    })
                    .collect(),
                active_parameter: index(signature.active_parameter),
            })
            .collect(),
        active_signature: index(help.active_signature),
        active_parameter: index(help.active_parameter),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Hover,
    Completion,
    Resolve,
    Signature,
    Navigate,
    PrepareRename,
    Rename,
    Actions,
    ResolveAction,
    Execute,
    Format,
    DocumentSymbols,
    WorkspaceSymbols,
    DocumentColors,
    Raw,
}

impl Kind {
    /// The kinds a newer request replaces share a slot; `None` for the
    /// ones that all run.
    const fn slot(self) -> Option<usize> {
        match self {
            Self::Hover => Some(0),
            Self::Completion => Some(1),
            Self::Resolve => Some(2),
            Self::Signature => Some(3),
            Self::Navigate => Some(4),
            Self::PrepareRename | Self::Rename => Some(5),
            Self::Actions => Some(6),
            Self::DocumentSymbols => Some(7),
            Self::WorkspaceSymbols => Some(8),
            Self::ResolveAction
            | Self::Execute
            | Self::Format
            | Self::DocumentColors
            | Self::Raw => None,
        }
    }

    const fn popup(self) -> bool {
        matches!(
            self,
            Self::Hover | Self::Completion | Self::Resolve | Self::Signature
        )
    }

    /// What was asked, as messages name it.
    const fn what(self) -> &'static str {
        match self {
            Self::Hover => "hover",
            Self::Completion => "completion",
            Self::Resolve => "completion documentation",
            Self::Signature => "signature help",
            Self::Navigate => "go to",
            Self::PrepareRename | Self::Rename => "rename",
            Self::Actions => "code actions",
            Self::ResolveAction | Self::Execute => "code action",
            Self::Format => "format",
            Self::DocumentSymbols => "document symbols",
            Self::WorkspaceSymbols => "workspace symbols",
            Self::DocumentColors => "document colors",
            Self::Raw => "request",
        }
    }
}

const SLOTS: usize = 9;

/// A request waiting for its answer.
#[derive(Debug)]
struct Waiting {
    kind: Kind,
    /// What was asked, as messages name it.
    what: &'static str,
    seq: u64,
    document: DocumentId,
    /// The text it was made on, for the answer's ranges.
    text: Option<Rope>,
    /// A code action's command, for one being resolved.
    command: Option<protocol::Command>,
    /// What shows until it is answered or replaced.
    shown: Option<Arc<Part>>,
}

impl Waiting {
    const fn new(kind: Kind, seq: u64, document: DocumentId, text: Option<Rope>) -> Self {
        Self {
            kind,
            what: kind.what(),
            seq,
            document,
            text,
            command: None,
            shown: None,
        }
    }
}

/// A format asked as one request per range, its edits gathered until
/// every range is answered.
#[derive(Debug)]
struct FormatGroup {
    document: DocumentId,
    text: Rope,
    left: usize,
    edits: Vec<protocol::TextEdit>,
    failed: Option<Fault>,
}

/// A server task's requests: the newest of each kind that replaces
/// older ones, the last completion list for resolving its items, the
/// help shown last, the code actions listed last and each document's
/// diagnostics as the server published them.
#[derive(Debug, Default)]
struct Asked {
    waiting: BTreeMap<RequestId, Waiting>,
    latest: [Option<RequestId>; SLOTS],
    list: Option<(u64, Vec<protocol::CompletionItem>)>,
    help: Option<protocol::SignatureHelp>,
    actions: Option<(u64, Vec<CodeActionItem>)>,
    diagnostics: BTreeMap<String, Vec<(querion_lsp::Range, RawJson)>>,
    formats: BTreeMap<u64, FormatGroup>,
    /// `willRenameFiles` requests and the batch each is for.
    renames: BTreeMap<RequestId, u64>,
    /// The color request waiting for each document; a newer one replaces
    /// it.
    colors: BTreeMap<DocumentId, RequestId>,
    /// Volar's requests run here: the Volar server and its request id.
    tsserver: BTreeMap<RequestId, (ServerKey, RawJson)>,
    /// What shows for the command being carried out.
    shown: Option<Arc<Part>>,
}

impl Asked {
    /// Remembers a new request of its kind, cancelling the one it
    /// replaces if still unanswered.
    fn sent(&mut self, client: &mut Client, id: Option<RequestId>, mut waiting: Waiting) {
        waiting.shown.clone_from(&self.shown);
        if let Some(slot) = waiting.kind.slot()
            && let Some(old) = self.latest[slot].take()
            && self.waiting.remove(&old).is_some()
        {
            client.cancel(old);
        }
        if let Some(id) = id {
            if let Some(slot) = waiting.kind.slot() {
                self.latest[slot] = Some(id);
            }
            self.waiting.insert(id, waiting);
        }
    }

    /// The published diagnostics of `uri` overlapping `range`.
    fn diagnostics_at(&self, uri: &str, range: querion_lsp::Range) -> Vec<RawJson> {
        self.diagnostics
            .get(uri)
            .into_iter()
            .flatten()
            .filter(|(at, _)| at.start <= range.end && range.start <= at.end)
            .map(|(_, raw)| raw.clone())
            .collect()
    }

    /// The editor's answer to a request answered in `event`; the event
    /// back when it is not an answer.
    #[allow(clippy::result_large_err)]
    fn answer(
        &mut self,
        event: Event,
        encoding: Encoding,
        name: &str,
    ) -> Result<Option<Answer>, Event> {
        if let Event::TsserverAnswer { id, result } = event {
            return Ok(self
                .tsserver
                .remove(&id)
                .map(|(volar, id)| Answer::Tsserver {
                    volar,
                    id,
                    result: result.map_err(Why::Failed),
                }));
        }
        match &event {
            Event::WillRename { id, .. } | Event::RequestFailed { id, .. }
                if self.renames.contains_key(id) =>
            {
                let op = self.renames.remove(id).unwrap_or_default();
                let result = match event {
                    Event::WillRename { edit, .. } => Ok(edit),
                    Event::RequestFailed {
                        failure, message, ..
                    } => Err(Fault::answered(FILE_RENAME, failure, message)),
                    _ => Ok(None),
                };
                return Ok(Some(Answer::WillRenamed { op, result }));
            }
            _ => {}
        }
        let id = match &event {
            Event::Hover { id, .. }
            | Event::Completion { id, .. }
            | Event::Resolved { id, .. }
            | Event::SignatureHelp { id, .. }
            | Event::Locations { id, .. }
            | Event::PrepareRename { id, .. }
            | Event::Rename { id, .. }
            | Event::CodeActions { id, .. }
            | Event::ResolvedAction { id, .. }
            | Event::Executed { id }
            | Event::Formatting { id, .. }
            | Event::DocumentSymbols { id, .. }
            | Event::WorkspaceSymbols { id, .. }
            | Event::DocumentColors { id, .. }
            | Event::Answered { id, .. }
            | Event::RequestFailed { id, .. } => *id,
            _ => return Err(event),
        };
        let Some(waiting) = self.waiting.remove(&id) else {
            return Ok(None);
        };
        if let Some(slot) = waiting.kind.slot()
            && self.latest[slot] == Some(id)
        {
            self.latest[slot] = None;
        }
        if waiting.kind == Kind::DocumentColors && self.colors.get(&waiting.document) == Some(&id) {
            self.colors.remove(&waiting.document);
        }
        if let Event::RequestFailed {
            failure, message, ..
        } = event
        {
            let fault = Fault::answered(waiting.what, failure, message);
            match &fault.why {
                Why::Failed(message) => {
                    warn!(target: "querion::lsp", "{name}: {} failed: {message}", fault.what);
                }
                _ => debug!(target: "querion::lsp", "{}", fault.line(name)),
            }
            return Ok(self.failed(&waiting, fault));
        }
        if waiting.kind.popup() {
            return Ok(Some(self.popup_answer(waiting, event, encoding)));
        }
        Ok(self.edit_answer(waiting, event, encoding))
    }

    /// The answer to a request that has none; `None` while a format waits
    /// for more ranges.
    fn failed(&mut self, waiting: &Waiting, fault: Fault) -> Option<Answer> {
        let &Waiting {
            kind,
            seq,
            document,
            ..
        } = waiting;
        if kind == Kind::Format {
            return self.format_answer(seq, Err(fault), Encoding::Utf16);
        }
        Some(Answer::failed(kind, document, seq, fault))
    }

    /// The answers to everything still waiting as the server ends.
    fn end(&mut self) -> Vec<Answer> {
        self.latest = [None; SLOTS];
        self.colors.clear();
        let waiting = std::mem::take(&mut self.waiting);
        let mut answers: Vec<Answer> = waiting
            .into_values()
            .filter_map(|waiting| {
                let fault = Fault::new(waiting.what, Why::Ended);
                self.failed(&waiting, fault)
            })
            .collect();
        let renames = std::mem::take(&mut self.renames);
        answers.extend(renames.into_values().map(|op| Answer::WillRenamed {
            op,
            result: Err(Fault::new(FILE_RENAME, Why::Ended)),
        }));
        let tsserver = std::mem::take(&mut self.tsserver);
        answers.extend(tsserver.into_values().map(|(volar, id)| Answer::Tsserver {
            volar,
            id,
            result: Err(Why::Ended),
        }));
        answers
    }

    /// `textDocument/documentColor` for `waiting`'s document, cancelling
    /// the request still waiting for it; the answer at once when the
    /// server has none.
    fn ask_colors(&mut self, client: &mut Client, waiting: Waiting, uri: &str) -> Option<Answer> {
        if let Some(old) = self.colors.remove(&waiting.document)
            && self.waiting.remove(&old).is_some()
        {
            client.cancel(old);
        }
        let Some(id) = client.document_colors(uri) else {
            let fault = Fault::own(
                waiting.what,
                "the language server has no document colors".to_owned(),
            );
            return self.failed(&waiting, fault);
        };
        self.colors.insert(waiting.document, id);
        self.waiting.insert(id, waiting);
        None
    }

    /// The answer to a hover, completion, resolve or signature request.
    fn popup_answer(&mut self, waiting: Waiting, event: Event, encoding: Encoding) -> Answer {
        let Waiting {
            kind,
            what,
            seq,
            document,
            text,
            ..
        } = waiting;
        match (kind, event) {
            (Kind::Hover, Event::Hover { contents, .. }) => Answer::Hover {
                document,
                seq,
                result: Ok(contents.map(doc_of)),
            },
            (
                Kind::Completion,
                Event::Completion {
                    incomplete, items, ..
                },
            ) => {
                let converted = text.map_or_else(Vec::new, |text| {
                    items
                        .iter()
                        .map(|item| completion_item(text.slice(..), item, encoding))
                        .collect()
                });
                self.list = Some((seq, items));
                Answer::Completion {
                    document,
                    seq,
                    result: Ok((incomplete, converted)),
                }
            }
            (Kind::Resolve, Event::Resolved { item, .. }) => Answer::Resolved {
                document,
                seq,
                result: Ok((
                    item.detail.clone(),
                    item.documentation.as_ref().map(documentation),
                )),
            },
            (Kind::Signature, Event::SignatureHelp { help, .. }) => {
                let converted = help.as_ref().map(signature_help);
                self.help = help;
                Answer::Signature {
                    document,
                    seq,
                    result: Ok(converted),
                }
            }
            (kind, _) => Answer::failed(kind, document, seq, unexpected(what)),
        }
    }
}

/// An answer of another kind than was asked for.
fn unexpected(what: &'static str) -> Fault {
    Fault::new(what, Why::Failed("unexpected answer".to_owned()))
}

impl Asked {
    /// The answer to a navigation, rename, code action, symbols, colors
    /// or format request; `None` while a format waits for more ranges.
    fn edit_answer(
        &mut self,
        waiting: Waiting,
        event: Event,
        encoding: Encoding,
    ) -> Option<Answer> {
        let Waiting {
            kind,
            what,
            seq,
            document,
            text,
            command,
            shown: _,
        } = waiting;
        Some(match (kind, event) {
            (Kind::Format, Event::Formatting { edits, .. }) => {
                return self.format_answer(seq, Ok(edits), encoding);
            }
            (Kind::Format, _) => {
                return self.format_answer(seq, Err(unexpected(what)), encoding);
            }
            (Kind::Navigate, Event::Locations { locations, .. }) => Answer::Locations {
                seq,
                result: Ok(locations),
            },
            (Kind::DocumentSymbols, Event::DocumentSymbols { symbols, .. }) => {
                let text = text.unwrap_or_default();
                Answer::DocumentSymbols {
                    seq,
                    result: Ok(symbols
                        .into_iter()
                        .map(|symbol| symbol_node(text.slice(..), symbol, encoding))
                        .collect()),
                }
            }
            (Kind::WorkspaceSymbols, Event::WorkspaceSymbols { symbols, .. }) => {
                Answer::WorkspaceSymbols {
                    seq,
                    result: Ok(symbols),
                }
            }
            (Kind::DocumentColors, Event::DocumentColors { colors, .. }) => {
                let text = text.unwrap_or_default();
                let text = text.slice(..);
                Answer::DocumentColors {
                    document,
                    seq,
                    result: Ok(colors
                        .iter()
                        .map(|info| {
                            let [r, g, b, a] = info.color;
                            (
                                char_at(text, info.range.start, encoding),
                                Color::rgba(r, g, b, a),
                            )
                        })
                        .collect()),
                }
            }
            (Kind::PrepareRename, Event::PrepareRename { prepared, .. }) => Answer::Prepared {
                seq,
                result: Ok(prepared.map(|prepared| match prepared {
                    querion_lsp::Prepared::Default => Prepared::Default,
                    querion_lsp::Prepared::Range { range, placeholder } => {
                        let text = text.unwrap_or_default();
                        let text = text.slice(..);
                        Prepared::Range {
                            start: char_at(text, range.start, encoding),
                            end: char_at(text, range.end, encoding),
                            placeholder,
                        }
                    }
                })),
            },
            (Kind::Rename, Event::Rename { edit, .. }) => Answer::Renamed {
                seq,
                result: Ok(edit),
            },
            (Kind::Actions, Event::CodeActions { actions, .. }) => {
                let rows = actions
                    .iter()
                    .map(|item| ActionRow {
                        title: item.action.title.clone(),
                        preferred: item.action.is_preferred == Some(true),
                        disabled: item.action.disabled.as_ref().map(|d| d.reason.clone()),
                    })
                    .collect();
                self.actions = Some((seq, actions));
                Answer::Actions {
                    seq,
                    result: Ok(rows),
                }
            }
            (Kind::ResolveAction, Event::ResolvedAction { action, .. }) => Answer::Chosen {
                seq,
                result: Ok((action.edit, action.command.or(command))),
            },
            (Kind::Execute, Event::Executed { .. }) => Answer::Executed { result: Ok(()) },
            (Kind::Raw, Event::Answered { result, .. }) => Answer::Raw {
                seq,
                result: Ok(result),
            },
            (kind, _) => Answer::failed(kind, document, seq, unexpected(what)),
        })
    }

    /// One range's formatting answer; the change once every range of
    /// the group is answered.
    fn format_answer(
        &mut self,
        seq: u64,
        answer: Result<Vec<protocol::TextEdit>, Fault>,
        encoding: Encoding,
    ) -> Option<Answer> {
        let group = self.formats.get_mut(&seq)?;
        match answer {
            Ok(edits) => group.edits.extend(edits),
            Err(fault) => {
                group.failed.get_or_insert(fault);
            }
        }
        group.left = group.left.saturating_sub(1);
        if group.left > 0 {
            return None;
        }
        let group = self.formats.remove(&seq)?;
        Some(Answer::Formatted {
            document: group.document,
            seq,
            result: match group.failed {
                Some(fault) => Err(fault),
                None => formatted(&group.text, group.edits, encoding)
                    .map_err(|message| Fault::own(Kind::Format.what(), message)),
            },
        })
    }
}

/// Formatting edits as a change from `text`: an edit of the whole text
/// is diffed against it, others applied as given.
fn formatted(
    text: &Rope,
    edits: Vec<protocol::TextEdit>,
    encoding: Encoding,
) -> Result<ChangeSet, String> {
    let slice = text.slice(..);
    let mut converted: Vec<Edit> = edits
        .into_iter()
        .map(|edit| {
            let from = char_at(slice, edit.range.start, encoding);
            let to = char_at(slice, edit.range.end, encoding).max(from);
            Edit::replace(from, to, edit.new_text)
        })
        .collect();
    if let [whole] = converted.as_slice()
        && whole.from == 0
        && whole.to == text.len_chars()
    {
        return Ok(diff::diff(
            &text.to_string(),
            whole.text.as_deref().unwrap_or_default(),
        ));
    }
    converted.sort_by_key(|edit| edit.from);
    if converted.windows(2).any(|pair| pair[1].from < pair[0].to) {
        return Err("the language server sent overlapping edits".to_owned());
    }
    ChangeSet::from_edits(text.len_chars(), converted)
        .map_err(|_| "the language server sent overlapping edits".to_owned())
}

/// Asks for a document's or the workspace's symbols; the answer at once
/// when the server has none.
fn apply_symbols_command(
    client: &mut Client,
    command: Command,
    asked: &mut Asked,
) -> Option<Answer> {
    match command {
        Command::DocumentSymbols {
            document,
            uri,
            seq,
            text,
        } => {
            let Some(id) = client.document_symbols(&uri) else {
                return Some(Answer::DocumentSymbols {
                    seq,
                    result: Err(Fault::own(
                        Kind::DocumentSymbols.what(),
                        "the language server has no document symbols".to_owned(),
                    )),
                });
            };
            let waiting = Waiting::new(Kind::DocumentSymbols, seq, document, Some(text));
            asked.sent(client, Some(id), waiting);
        }
        Command::WorkspaceSymbols {
            document,
            seq,
            query,
        } => {
            let Some(id) = client.workspace_symbols(&query) else {
                return Some(Answer::WorkspaceSymbols {
                    seq,
                    result: Err(Fault::own(
                        Kind::WorkspaceSymbols.what(),
                        "the language server has no workspace symbols".to_owned(),
                    )),
                });
            };
            let waiting = Waiting::new(Kind::WorkspaceSymbols, seq, document, None);
            asked.sent(client, Some(id), waiting);
        }
        _ => {}
    }
    None
}

/// A server's symbol in chars of `text`, the text it was asked on.
fn symbol_node(
    text: RopeSlice<'_>,
    symbol: protocol::DocumentSymbol,
    encoding: Encoding,
) -> SymbolNode {
    let chars = |range: querion_lsp::Range| {
        let start = char_at(text, range.start, encoding);
        (start, char_at(text, range.end, encoding).max(start))
    };
    SymbolNode {
        deprecated: symbol.is_deprecated(),
        range: chars(symbol.range),
        selection: chars(symbol.selection_range),
        name: symbol.name,
        kind: symbol.kind,
        detail: symbol.detail,
        children: symbol
            .children
            .unwrap_or_default()
            .into_iter()
            .map(|child| symbol_node(text, child, encoding))
            .collect(),
    }
}

/// The answer to a popup request the server has no feature for.
fn empty_answer(kind: Kind, document: DocumentId, seq: u64) -> Answer {
    match kind {
        Kind::Hover => Answer::Hover {
            document,
            seq,
            result: Ok(None),
        },
        Kind::Completion => Answer::Completion {
            document,
            seq,
            result: Ok((false, Vec::new())),
        },
        _ => Answer::Signature {
            document,
            seq,
            result: Ok(None),
        },
    }
}

fn diagnostic(
    text: RopeSlice<'_>,
    item: &querion_lsp::Diagnostic,
    encoding: Encoding,
) -> Diagnostic {
    let severity = match item.severity {
        None | Some(querion_lsp::Severity::Error) => Severity::Error,
        Some(querion_lsp::Severity::Warning) => Severity::Warning,
        Some(querion_lsp::Severity::Hint) => Severity::Hint,
        Some(querion_lsp::Severity::Information | querion_lsp::Severity::Other(_)) => {
            Severity::Info
        }
    };
    Diagnostic {
        start: char_at(text, item.range.start, encoding),
        end: char_at(text, item.range.end, encoding),
        severity,
        message: item.message.clone(),
        source: item.source.clone(),
        code: item.code.as_ref().map(ToString::to_string),
        docs: item.href.clone(),
        server: 0,
    }
}

/// One server process and its conversation, run on the workers.
struct Task<T> {
    key: ServerKey,
    generation: u64,
    config: LanguageServer,
    commands: Receiver<Sent>,
    events: Spawner<T>,
    groups: Groups,
    loader: Loader,
    server: ServerId,
    /// Shown until the server is ready.
    starting: Option<Part>,
}

enum Step {
    Body(Option<Vec<u8>>),
    Command(Option<Sent>),
    Progress,
}

impl<T: From<LspDone> + Send + 'static> Task<T> {
    async fn run(mut self) -> T {
        let starting = self.starting.take();
        let ended = self.serve(starting).await;
        T::from(LspDone::Ended {
            key: self.key,
            generation: self.generation,
            ended,
        })
    }

    fn deliver(&self, event: Event) {
        self.events.deliver(T::from(LspDone::Event {
            key: self.key.clone(),
            generation: self.generation,
            event,
        }));
    }

    fn deliver_answer(&self, answer: Answer, ended: bool) {
        self.events.deliver(T::from(LspDone::Answer {
            key: self.key.clone(),
            generation: self.generation,
            answer,
            ended,
        }));
    }

    /// Answers everything waiting as the server ends, or is told to.
    fn abandon(&self, asked: &mut Asked) {
        for answer in asked.end() {
            self.deliver_answer(answer, true);
        }
    }

    async fn serve(&self, starting: Option<Part>) -> Ended {
        let mut command = std::process::Command::new(&self.config.command);
        command
            .args(&self.config.args)
            .current_dir(&self.key.root)
            .process_group(0);
        let mut command = smol::process::Command::from(command);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ended::Missing,
            Err(err) => return Ended::NotStarted(err.to_string()),
        };
        let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
        self.groups.add(pid);
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            kill_group(pid);
            self.groups.remove(pid);
            return Ended::NotStarted("no pipes to the server".to_owned());
        };
        let name = self.config.command.clone();
        let (bodies, received) = channel::unbounded::<Vec<u8>>();
        let reader = read_bodies(stdout, bodies, name.clone());
        let tail = Tail::default();
        let mut errors = BufReader::new(stderr).split(b'\n');
        let mut asked = Asked::default();
        let result = {
            let io = async {
                future::zip(reader, read_errors(&mut errors, &name, &tail)).await;
                future::pending::<io::Result<bool>>().await
            };
            let talk = self.talk(stdin, received, starting, &mut asked, &tail);
            talk.or(io).await
        };
        self.abandon(&mut asked);
        self.commands.close();
        while let Ok(sent) = self.commands.try_recv() {
            if let Some(answer) = Answer::ended(sent.command) {
                self.deliver_answer(answer, true);
            }
        }
        let exit = async { Some(child.status().await) };
        let status = exit
            .or(async {
                smol::Timer::after(EXIT_WAIT).await;
                None
            })
            .await;
        kill_group(pid);
        self.groups.remove(pid);
        let reason = match result {
            Ok(true) => return Ended::Clean,
            Ok(false) => crash_reason(None, status),
            Err(err) => crash_reason(Some(&err), status),
        };
        let rest = read_errors(&mut errors, &name, &tail);
        let late = async {
            smol::Timer::after(STDERR_WAIT).await;
        };
        rest.or(late).await;
        Ended::Crashed {
            reason,
            stderr: tail.lines(),
        }
    }

    fn init(&self) -> Init {
        Init {
            process_id: Some(std::process::id()),
            client_name: "querion".to_owned(),
            client_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            root_uri: querion_lsp::uri_from_path(&self.key.root).unwrap_or_default(),
            root_name: self.key.root.file_name().map_or_else(
                || "/".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            ),
            initialization_options: self.config.initialization_options.clone(),
            snippet_support: self.key.snippets,
        }
    }

    /// The client's side until `exit` is sent (`true`) or the server's
    /// output ends (`false`); an error is a failed write to the server.
    async fn talk(
        &self,
        mut stdin: smol::process::ChildStdin,
        bodies: Receiver<Vec<u8>>,
        mut starting: Option<Part>,
        asked: &mut Asked,
        tail: &Tail,
    ) -> io::Result<bool> {
        let mut client = Client::new(self.init());
        let mut exited = false;
        let mut closed = false;
        let mut ending = false;
        let mut progress = Progress::new(self.loader.clone(), self.server, self.key.name());
        loop {
            let out = client.outgoing();
            if !out.is_empty() {
                stdin.write_all(&out).await.and(stdin.flush().await)?;
            }
            if exited {
                return Ok(true);
            }
            let body = async { Step::Body(bodies.recv().await.ok()) };
            // A closed channel is ready at once; polled again, it would
            // keep the server's output from being read.
            let command = async {
                if closed {
                    future::pending::<()>().await;
                }
                Step::Command(self.commands.recv().await.ok())
            };
            let due = progress.due();
            let update = async {
                match due {
                    Some(at) => smol::Timer::at(at).await,
                    None => future::pending().await,
                };
                Step::Progress
            };
            let events = match body.or(command).or(update).await {
                Step::Body(None) => return Ok(false),
                Step::Body(Some(body)) => client.receive(&body),
                Step::Command(None) => {
                    closed = true;
                    ending = true;
                    self.abandon(asked);
                    progress.end_all();
                    client.shutdown()
                }
                Step::Command(Some(Sent {
                    command: Command::Shutdown,
                    ..
                })) => {
                    drop(starting.take());
                    ending = true;
                    self.abandon(asked);
                    progress.end_all();
                    client.shutdown()
                }
                Step::Progress => {
                    progress.update(Instant::now());
                    Vec::new()
                }
                Step::Command(Some(Sent { command, .. })) if ending => {
                    if let Some(answer) = Answer::ended(command) {
                        self.deliver_answer(answer, true);
                    }
                    Vec::new()
                }
                Step::Command(Some(Sent { command, shown })) => {
                    asked.shown = shown.map(Arc::new);
                    if let Some(answer) = apply(&mut client, command, asked) {
                        self.deliver_answer(answer, false);
                    }
                    asked.shown = None;
                    Vec::new()
                }
            };
            let encoding = core_encoding(client.encoding());
            for event in events {
                exited |= event == Event::Exited;
                if matches!(event, Event::Ready { .. } | Event::Failed(_)) {
                    drop(starting.take());
                }
                self.take_event(event, encoding, asked, &mut progress, tail);
            }
        }
    }

    /// Hands on an event of the server, or the answer it is.
    fn take_event(
        &self,
        mut event: Event,
        encoding: Encoding,
        asked: &mut Asked,
        progress: &mut Progress,
        tail: &Tail,
    ) {
        match event {
            Event::Failed(reason) => {
                self.events.deliver(T::from(LspDone::Refused {
                    key: self.key.clone(),
                    generation: self.generation,
                    reason,
                    stderr: tail.lines(),
                }));
                return;
            }
            Event::Progress {
                token,
                progress: said,
            } => {
                progress.take(token, said, Instant::now());
                return;
            }
            Event::Diagnostics {
                ref uri,
                ref items,
                ref mut raw,
                ..
            } => {
                let kept = items
                    .iter()
                    .map(|item| item.range)
                    .zip(std::mem::take(raw))
                    .collect();
                asked.diagnostics.insert(uri.clone(), kept);
            }
            _ => {}
        }
        match asked.answer(event, encoding, &self.config.command) {
            Ok(Some(answer)) => self.deliver_answer(answer, false),
            Ok(None) => {}
            Err(event) => self.deliver(event),
        }
    }
}

/// The server's stderr lines into the log and `tail`, until it ends.
async fn read_errors(
    errors: &mut smol::io::Split<BufReader<smol::process::ChildStderr>>,
    name: &str,
    tail: &Tail,
) {
    while let Some(Ok(line)) = smol::stream::StreamExt::next(errors).await {
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches('\r');
        debug!(target: "querion::lsp", "{name}: {line}");
        tail.push(line);
    }
}

async fn read_bodies(
    mut stdout: smol::process::ChildStdout,
    bodies: Sender<Vec<u8>>,
    name: String,
) {
    let mut framer = Framer::new();
    let mut buffer = vec![0; READ_CHUNK];
    loop {
        let n = match stdout.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        for item in framer.feed(&buffer[..n]) {
            match item {
                Ok(body) => {
                    if bodies.send(body).await.is_err() {
                        return;
                    }
                }
                Err(err) => warn!(target: "querion::lsp", "{name}: {err}"),
            }
        }
    }
}

/// Carries out a command; an answer known at once comes back.
fn apply(client: &mut Client, command: Command, asked: &mut Asked) -> Option<Answer> {
    match command {
        Command::Open {
            uri,
            language,
            version,
            text,
        } => client.did_open(&uri, &language, version, text.chunks()),
        Command::Change {
            uri,
            version,
            changes,
        } => client.did_change(&uri, version, changes),
        Command::ChangeFull { uri, version, text } => {
            client.did_change_full(&uri, version, text.chunks());
        }
        Command::Save { uri } => client.did_save(&uri),
        Command::Close { uri } => {
            asked.diagnostics.remove(&uri);
            client.did_close(&uri);
        }
        Command::Hover {
            document,
            uri,
            seq,
            position,
            text,
        } => {
            let id = client.hover(&uri, position);
            if id.is_none() {
                return Some(empty_answer(Kind::Hover, document, seq));
            }
            let waiting = Waiting::new(Kind::Hover, seq, document, Some(text));
            asked.sent(client, id, waiting);
        }
        Command::Completion {
            document,
            uri,
            seq,
            position,
            text,
            trigger,
        } => {
            let id = client.completion(&uri, position, trigger);
            if id.is_none() {
                return Some(empty_answer(Kind::Completion, document, seq));
            }
            let waiting = Waiting::new(Kind::Completion, seq, document, Some(text));
            asked.sent(client, id, waiting);
        }
        Command::Resolve {
            document,
            seq,
            list,
            item,
        } => {
            let id = asked
                .list
                .as_ref()
                .filter(|(asked_seq, _)| *asked_seq == list)
                .and_then(|(_, items)| items.get(item))
                .and_then(|item| client.resolve(item));
            let waiting = Waiting::new(Kind::Resolve, seq, document, None);
            asked.sent(client, id, waiting);
        }
        Command::Signature {
            document,
            uri,
            seq,
            position,
            text,
            trigger,
            retrigger,
        } => {
            let active = if retrigger { asked.help.clone() } else { None };
            let id = client.signature_help(&uri, position, trigger, active);
            if id.is_none() {
                return Some(empty_answer(Kind::Signature, document, seq));
            }
            let waiting = Waiting::new(Kind::Signature, seq, document, Some(text));
            asked.sent(client, id, waiting);
        }
        Command::DocumentColors {
            document,
            uri,
            seq,
            text,
        } => {
            let waiting = Waiting::new(Kind::DocumentColors, seq, document, Some(text));
            return asked.ask_colors(client, waiting, &uri);
        }
        command => return apply_edit_command(client, command, asked),
    }
    None
}

/// The chosen code action resolved first when it has no edit and the
/// server resolves; at once otherwise.
fn choose_action(
    client: &mut Client,
    asked: &mut Asked,
    document: DocumentId,
    seq: u64,
    index: usize,
) -> Option<Answer> {
    let listed = asked
        .actions
        .as_ref()
        .filter(|(listed, _)| *listed == seq)
        .and_then(|(_, actions)| actions.get(index))
        .cloned();
    let Some(item) = listed else {
        return Some(Answer::Chosen {
            seq,
            result: Err(Fault::own(
                Kind::ResolveAction.what(),
                ACTION_GONE.to_owned(),
            )),
        });
    };
    let action = item.action;
    if action.edit.is_none()
        && let Some(raw) = &item.raw
        && let Some(id) = client.resolve_code_action(raw)
    {
        let waiting = Waiting {
            command: action.command,
            ..Waiting::new(Kind::ResolveAction, seq, document, None)
        };
        asked.sent(client, Some(id), waiting);
        return None;
    }
    Some(Answer::Chosen {
        seq,
        result: Ok((action.edit, action.command)),
    })
}

/// Waits for the formatting requests `ids` as one group.
fn format_group(
    client: &mut Client,
    asked: &mut Asked,
    document: DocumentId,
    seq: u64,
    text: Rope,
    ids: Vec<RequestId>,
) -> Option<Answer> {
    if ids.is_empty() {
        return Some(Answer::Formatted {
            document,
            seq,
            result: Err(Fault::own(
                Kind::Format.what(),
                "the language server cannot format this".to_owned(),
            )),
        });
    }
    asked.formats.insert(
        seq,
        FormatGroup {
            document,
            text,
            left: ids.len(),
            edits: Vec::new(),
            failed: None,
        },
    );
    for id in ids {
        asked.sent(
            client,
            Some(id),
            Waiting::new(Kind::Format, seq, document, None),
        );
    }
    None
}

/// Asks for a go-to or references request's locations; none at once
/// when the server cannot be asked.
fn ask_goto(
    client: &mut Client,
    asked: &mut Asked,
    document: DocumentId,
    uri: &str,
    seq: u64,
    kind: GotoKind,
    position: Position,
) -> Option<Answer> {
    let id = match kind {
        GotoKind::Definition => client.goto(Goto::Definition, uri, position),
        GotoKind::Declaration => client.goto(Goto::Declaration, uri, position),
        GotoKind::TypeDefinition => client.goto(Goto::TypeDefinition, uri, position),
        GotoKind::Implementation => client.goto(Goto::Implementation, uri, position),
        GotoKind::References => client.references(uri, position),
    };
    if id.is_none() {
        return Some(Answer::Locations {
            seq,
            result: Ok(Vec::new()),
        });
    }
    let waiting = Waiting {
        what: kind.feature(),
        ..Waiting::new(Kind::Navigate, seq, document, None)
    };
    asked.sent(client, id, waiting);
    None
}

/// Asks to prepare a rename or to rename; the answer at once when the
/// server cannot be asked.
fn ask_rename(client: &mut Client, command: Command, asked: &mut Asked) -> Option<Answer> {
    match command {
        Command::PrepareRename {
            document,
            uri,
            seq,
            position,
            text,
        } => {
            let id = client.prepare_rename(&uri, position);
            if id.is_none() {
                let renames = client.is_ready() && client.features().rename.is_some();
                return Some(Answer::Prepared {
                    seq,
                    result: Ok(renames.then_some(Prepared::Default)),
                });
            }
            let waiting = Waiting::new(Kind::PrepareRename, seq, document, Some(text));
            asked.sent(client, id, waiting);
        }
        Command::Rename {
            document,
            uri,
            seq,
            position,
            new_name,
        } => {
            let id = client.rename(&uri, position, &new_name);
            if id.is_none() {
                return Some(Answer::Renamed {
                    seq,
                    result: Ok(None),
                });
            }
            asked.sent(client, id, Waiting::new(Kind::Rename, seq, document, None));
        }
        _ => {}
    }
    None
}

/// Runs Volar's request on this TypeScript server, or answers Volar.
fn forward(client: &mut Client, command: Command, asked: &mut Asked) -> Option<Answer> {
    match command {
        Command::Tsserver {
            volar,
            id,
            command,
            args,
        } => match client.tsserver_request(&command, &args) {
            Some(request) => {
                asked.tsserver.insert(request, (volar, id));
            }
            None => {
                return Some(Answer::Tsserver {
                    volar,
                    id,
                    result: Ok(None),
                });
            }
        },
        Command::TsserverResponse { id, body } => client.tsserver_response(&id, body.as_ref()),
        _ => {}
    }
    None
}

fn apply_edit_command(client: &mut Client, command: Command, asked: &mut Asked) -> Option<Answer> {
    match command {
        Command::Goto {
            document,
            uri,
            seq,
            kind,
            position,
        } => return ask_goto(client, asked, document, &uri, seq, kind, position),
        command @ (Command::DocumentSymbols { .. } | Command::WorkspaceSymbols { .. }) => {
            return apply_symbols_command(client, command, asked);
        }
        command @ (Command::PrepareRename { .. } | Command::Rename { .. }) => {
            return ask_rename(client, command, asked);
        }
        Command::CodeActions {
            document,
            uri,
            seq,
            range,
        } => {
            let diagnostics = asked.diagnostics_at(&uri, range);
            let id = client.code_action(&uri, range, diagnostics);
            if id.is_none() {
                return Some(Answer::Actions {
                    seq,
                    result: Ok(Vec::new()),
                });
            }
            asked.sent(client, id, Waiting::new(Kind::Actions, seq, document, None));
        }
        Command::ChooseAction {
            document,
            seq,
            index,
        } => return choose_action(client, asked, document, seq, index),
        Command::Execute { document, command } => {
            let Some(id) = client.execute_command(&command) else {
                return Some(Answer::Executed {
                    result: Err(Fault::own(
                        Kind::Execute.what(),
                        format!("{} is not supported", command.command),
                    )),
                });
            };
            asked.sent(
                client,
                Some(id),
                Waiting::new(Kind::Execute, 0, document, None),
            );
        }
        Command::Raw {
            document,
            seq,
            method,
            params,
        } => {
            let Some(id) = client.request_raw(&method, &params) else {
                return Some(Answer::Raw {
                    seq,
                    result: Err(Fault::own(Kind::Raw.what(), NOT_STARTED.to_owned())),
                });
            };
            asked.sent(
                client,
                Some(id),
                Waiting::new(Kind::Raw, seq, document, None),
            );
        }
        Command::Format {
            document,
            uri,
            seq,
            text,
            ranges,
            options,
        } => {
            let ids: Vec<RequestId> = match ranges {
                None => client.formatting(&uri, options).into_iter().collect(),
                Some(ranges) => ranges
                    .into_iter()
                    .filter_map(|range| client.range_formatting(&uri, range, options))
                    .collect(),
            };
            return format_group(client, asked, document, seq, text, ids);
        }
        Command::AnswerApplyEdit { id, result } => client.answer_apply_edit(&id, result),
        command @ (Command::Tsserver { .. } | Command::TsserverResponse { .. }) => {
            return forward(client, command, asked);
        }
        Command::WillRename { op, files } => return will_rename(client, asked, op, &files),
        Command::FileOps { done } => did_file_ops(client, &done),
        _ => {}
    }
    None
}

/// The renames the server's `willRename` filters take, as URIs.
fn will_rename(
    client: &mut Client,
    asked: &mut Asked,
    op: u64,
    files: &[(PathBuf, PathBuf)],
) -> Option<Answer> {
    let filters = client.features().file_operations.will_rename.clone();
    let renames: Vec<protocol::FileRename> = files
        .iter()
        .filter(|(from, _)| matches_path(&filters, from, from.is_dir()))
        .filter_map(|(from, to)| file_rename(from, to))
        .collect();
    match client.will_rename_files(renames) {
        Some(id) => {
            asked.renames.insert(id, op);
            None
        }
        None => Some(Answer::WillRenamed {
            op,
            result: Ok(None),
        }),
    }
}

/// `didCreateFiles`, `didRenameFiles` and `didDeleteFiles` for what the
/// server's filters take; a deleted entry is matched as file and folder.
fn did_file_ops(client: &mut Client, done: &[FileOp]) {
    let operations = client.features().file_operations.clone();
    let mut created = Vec::new();
    let mut renamed = Vec::new();
    let mut deleted = Vec::new();
    for op in done {
        match op {
            FileOp::Create { path, dir } => {
                if matches_path(&operations.did_create, path, *dir) {
                    created.extend(querion_lsp::uri_from_path(path));
                }
            }
            FileOp::Rename { from, to } | FileOp::Move { from, to } => {
                if matches_path(&operations.did_rename, from, to.is_dir()) {
                    renamed.extend(file_rename(from, to));
                }
            }
            FileOp::Trash { path } | FileOp::Remove { path } => {
                let filters = &operations.did_delete;
                if matches_path(filters, path, false) || matches_path(filters, path, true) {
                    deleted.extend(querion_lsp::uri_from_path(path));
                }
            }
            FileOp::Copy { to, .. } => {
                if matches_path(&operations.did_create, to, to.is_dir()) {
                    created.extend(querion_lsp::uri_from_path(to));
                }
            }
        }
    }
    client.did_create_files(created);
    client.did_rename_files(renamed);
    client.did_delete_files(deleted);
}

fn matches_path(filters: &[querion_lsp::FileFilter], path: &Path, dir: bool) -> bool {
    path.to_str()
        .is_some_and(|path| querion_lsp::any_matches(filters, path, dir))
}

fn file_rename(from: &Path, to: &Path) -> Option<protocol::FileRename> {
    Some(protocol::FileRename {
        old_uri: querion_lsp::uri_from_path(from)?,
        new_uri: querion_lsp::uri_from_path(to)?,
    })
}

mod component;
mod fault;
mod progress;
#[cfg(test)]
mod tests;
