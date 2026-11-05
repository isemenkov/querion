//! Language servers: one process per (language, root), each driven by one
//! async task on the workers that owns its `glyph_lsp::Client`. The UI
//! thread sends ropes and change lists and gets typed events back; all
//! JSON is encoded and decoded in the task.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glyph_config::{Language, LanguageServer};
use glyph_core::position::{Encoding, line_content_len};
use glyph_core::{Rope, RopeSlice};
use glyph_editor::{Diagnostic, DocumentId, Editor, Request, Severity, TextChange};
use glyph_lsp::{Client, Event, Framer, Init, Level, Position, PositionEncoding, Sync};
use log::{debug, info, log, warn};
use rustix::process::{Pid, Signal, kill_process_group};
use smol::channel::{self, Receiver, Sender};
use smol::future::{self, FutureExt};
use smol::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::workers::{Spawner, Workers};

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
const READ_CHUNK: usize = 64 * 1024;
const MARKER_STOP: &str = ".git";

/// The process groups of the running servers, for killing them on quit
/// and from the panic hook.
#[derive(Debug, Clone, Default)]
pub(crate) struct Groups(Arc<Mutex<BTreeSet<i32>>>);

impl Groups {
    fn add(&self, pid: i32) {
        if let Ok(mut groups) = self.0.lock() {
            groups.insert(pid);
        }
    }

    fn remove(&self, pid: i32) {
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
    fn pids(&self) -> Vec<i32> {
        self.0
            .lock()
            .map(|groups| groups.iter().copied().collect())
            .unwrap_or_default()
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ServerKey {
    language: String,
    root: PathBuf,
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
        changes: Vec<glyph_lsp::TextChange>,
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
    Shutdown,
}

/// How a server's task ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ended {
    /// After `shutdown` and `exit`.
    Clean,
    Crashed(String),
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
    },
    Event {
        key: ServerKey,
        generation: u64,
        event: Event,
    },
    Ended {
        key: ServerKey,
        generation: u64,
        ended: Ended,
    },
}

#[derive(Debug)]
enum State {
    Running {
        commands: Sender<Command>,
        ready: Option<(Encoding, Sync)>,
    },
    Waiting {
        until: Instant,
    },
    Stopped,
}

#[derive(Debug)]
struct Server {
    config: LanguageServer,
    generation: u64,
    state: State,
    crashes: VecDeque<Instant>,
    told_missing: bool,
}

#[derive(Debug)]
struct Doc {
    key: ServerKey,
    uri: String,
    path: PathBuf,
    language: String,
    /// The version of the last `didOpen` or `didChange`.
    version: i32,
    open: bool,
}

/// Every server and the documents each one has.
#[derive(Debug, Default)]
pub(crate) struct Lsp {
    servers: BTreeMap<ServerKey, Server>,
    documents: BTreeMap<DocumentId, Doc>,
    groups: Groups,
    quitting: bool,
}

impl Lsp {
    pub(crate) fn new(groups: Groups) -> Self {
        Self {
            groups,
            ..Self::default()
        }
    }

    /// Carries out a language server request of the editor; the others
    /// are ignored.
    pub(crate) fn request<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, request: Request)
    where
        T: From<LspDone> + Send + 'static,
    {
        match request {
            Request::LanguageServer {
                document,
                path,
                language,
            } => {
                let job_path = path.clone();
                let started = workers.blocking(
                    move || {
                        let root = find_root(&job_path, &language.roots);
                        T::from(LspDone::Root {
                            document,
                            path: job_path,
                            language,
                            root,
                        })
                    },
                    move |message| {
                        warn!(
                            "cannot find the project root of {}: {message}",
                            path.display()
                        );
                        T::from(LspDone::Ended {
                            key: ServerKey {
                                language: String::new(),
                                root: PathBuf::new(),
                            },
                            generation: 0,
                            ended: Ended::NotStarted(message),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            Request::DidChange {
                document,
                changes,
                text,
                ..
            } => self.change(document, changes, text),
            Request::DidSave { document } => {
                if let Some(doc) = self.documents.get(&document).filter(|doc| doc.open) {
                    let uri = doc.uri.clone();
                    self.send(&doc.key.clone(), Command::Save { uri });
                }
            }
            Request::DidClose { document } => {
                if let Some(doc) = self.documents.remove(&document)
                    && doc.open
                {
                    self.send(&doc.key, Command::Close { uri: doc.uri });
                }
            }
            Request::RestartLanguageServer { document } => {
                let Some(key) = self.documents.get(&document).map(|doc| doc.key.clone()) else {
                    editor.set_message("the language server has not started yet");
                    return;
                };
                self.restart(editor, workers, &key);
            }
            _ => {}
        }
    }

    /// Takes a result of a job this started.
    pub(crate) fn finished<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, done: LspDone)
    where
        T: From<LspDone> + Send + 'static,
    {
        match done {
            LspDone::Root {
                document,
                path,
                language,
                root,
            } => self.attach(editor, workers, document, &path, language, root),
            LspDone::Event {
                key,
                generation,
                event,
            } => {
                if self.current(&key, generation) {
                    self.event(editor, &key, event);
                }
            }
            LspDone::Ended {
                key,
                generation,
                ended,
            } => {
                if self.current(&key, generation) {
                    self.ended(editor, &key, &ended);
                }
            }
        }
    }

    /// When the next waiting server is due to start again.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.servers
            .values()
            .filter_map(|server| match server.state {
                State::Waiting { until } => Some(until),
                State::Running { .. } | State::Stopped => None,
            })
            .min()
    }

    /// Starts the waiting servers whose time has come.
    pub(crate) fn tick<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, now: Instant)
    where
        T: From<LspDone> + Send + 'static,
    {
        let due: Vec<ServerKey> = self
            .servers
            .iter()
            .filter(|(_, server)| matches!(server.state, State::Waiting { until } if until <= now))
            .map(|(key, _)| key.clone())
            .collect();
        for key in due {
            self.start(editor, workers, &key);
        }
    }

    /// Asks every server to shut down; nothing restarts after this.
    pub(crate) fn shutdown(&mut self) {
        self.quitting = true;
        for server in self.servers.values_mut() {
            match &server.state {
                State::Running { commands, .. } => {
                    commands.try_send(Command::Shutdown).ok();
                }
                State::Waiting { .. } => server.state = State::Stopped,
                State::Stopped => {}
            }
        }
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
        language: Language,
        root: PathBuf,
    ) where
        T: From<LspDone> + Send + 'static,
    {
        let wanted = editor
            .document(document)
            .is_ok_and(|doc| doc.has_language_server() && doc.path() == Some(path));
        let (Some(config), Some(uri)) = (
            language.language_server.clone(),
            glyph_lsp::uri_from_path(path),
        ) else {
            return;
        };
        if !wanted || self.quitting {
            return;
        }
        let key = ServerKey {
            language: language.name.clone(),
            root,
        };
        self.documents.insert(
            document,
            Doc {
                key: key.clone(),
                uri,
                path: path.to_path_buf(),
                language: language.name,
                version: 0,
                open: false,
            },
        );
        match self.servers.get(&key).map(|server| &server.state) {
            None => {
                self.servers.insert(
                    key.clone(),
                    Server {
                        config,
                        generation: 0,
                        state: State::Stopped,
                        crashes: VecDeque::new(),
                        told_missing: false,
                    },
                );
                self.start(editor, workers, &key);
            }
            Some(State::Running {
                ready: Some(ready), ..
            }) => {
                let ready = *ready;
                self.open_waiting(editor, &key, ready);
            }
            Some(_) => {}
        }
    }

    fn start<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, key: &ServerKey)
    where
        T: From<LspDone> + Send + 'static,
    {
        self.forget_documents(editor, key);
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        server.generation += 1;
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
                ended: Ended::Crashed(format!("panicked: {message}")),
            })
        });
    }

    fn restart<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, key: &ServerKey)
    where
        T: From<LspDone> + Send + 'static,
    {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        if let State::Running { commands, .. } = &server.state {
            commands.try_send(Command::Shutdown).ok();
        }
        server.crashes.clear();
        server.told_missing = false;
        let command = server.config.command.clone();
        self.start(editor, workers, key);
        editor.set_message(format!("restarting {command}"));
    }

    /// The server's documents are closed for it: diagnostics cleared,
    /// changes no longer kept.
    fn forget_documents(&mut self, editor: &mut Editor, key: &ServerKey) {
        for (&id, doc) in &mut self.documents {
            if &doc.key == key {
                doc.open = false;
                editor.unsync(id);
                editor.set_diagnostics(id, Vec::new()).ok();
            }
        }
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
            } => {
                let ready = (core_encoding(encoding), sync);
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
                }
            }
            Event::Diagnostics {
                uri,
                version,
                items,
            } => self.diagnostics(editor, key, &uri, version, &items),
            Event::Log { level, text } => {
                log!(target: "glyph::lsp", log_level(level), "{command}: {text}");
            }
            Event::Failed(reason) => {
                warn!("{command} failed to start: {reason}");
                editor.set_message(format!("{command} failed to start: {reason}"));
                if let State::Running { commands, .. } = &server.state {
                    commands.try_send(Command::Shutdown).ok();
                }
                server.state = State::Stopped;
                self.forget_documents(editor, key);
            }
            Event::Exited => {}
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
        for (&id, doc) in &mut self.documents {
            if &doc.key != key || doc.open {
                continue;
            }
            let Ok(text) = editor.document(id).map(|d| d.text().clone()) else {
                continue;
            };
            if sync != Sync::None {
                editor.sync(id, encoding).ok();
            }
            doc.open = true;
            doc.version += 1;
            opens.push(Command::Open {
                uri: doc.uri.clone(),
                language: doc.language.clone(),
                version: doc.version,
                text,
            });
        }
        for open in opens {
            self.send(key, open);
        }
    }

    fn change(&mut self, document: DocumentId, changes: Vec<TextChange>, text: Rope) {
        let Some(doc) = self.documents.get_mut(&document).filter(|doc| doc.open) else {
            return;
        };
        let Some(State::Running {
            ready: Some((_, sync)),
            ..
        }) = self.servers.get(&doc.key).map(|server| &server.state)
        else {
            return;
        };
        doc.version += 1;
        let (uri, version) = (doc.uri.clone(), doc.version);
        let command = match sync {
            Sync::None => return,
            Sync::Full => Command::ChangeFull { uri, version, text },
            Sync::Incremental => Command::Change {
                uri,
                version,
                changes: changes.into_iter().map(lsp_change).collect(),
            },
        };
        let key = doc.key.clone();
        self.send(&key, command);
    }

    fn diagnostics(
        &self,
        editor: &mut Editor,
        key: &ServerKey,
        uri: &str,
        version: Option<i32>,
        items: &[glyph_lsp::Diagnostic],
    ) {
        let Some(path) = glyph_lsp::path_from_uri(uri) else {
            debug!("diagnostics for {uri}, not a file");
            return;
        };
        let Some((&id, doc)) = self
            .documents
            .iter()
            .find(|(_, doc)| &doc.key == key && doc.open && doc.path == path)
        else {
            return;
        };
        if version.is_some_and(|version| version < doc.version) {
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
        editor.set_diagnostics(id, converted).ok();
    }

    fn ended(&mut self, editor: &mut Editor, key: &ServerKey, ended: &Ended) {
        self.forget_documents(editor, key);
        let quitting = self.quitting;
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let command = server.config.command.clone();
        let was_running = matches!(server.state, State::Running { .. });
        server.state = State::Stopped;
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
                editor.set_message(format!("{command} not found"));
            }
            Ended::Crashed(reason) | Ended::NotStarted(reason) => {
                let now = Instant::now();
                server.crashes.push_back(now);
                while server
                    .crashes
                    .front()
                    .is_some_and(|&at| now.duration_since(at) > CRASH_WINDOW)
                {
                    server.crashes.pop_front();
                }
                let crashes = server.crashes.len();
                if let Some(&delay) = BACKOFF.get(crashes - 1) {
                    warn!(
                        "{command} ended: {reason}; starting it again in {} s",
                        delay.as_secs()
                    );
                    server.state = State::Waiting { until: now + delay };
                } else {
                    warn!(
                        "{command} ended: {reason}; stopped after {} crashes",
                        BACKOFF.len()
                    );
                    editor
                        .set_message(format!("{command} stopped after {} crashes", BACKOFF.len()));
                }
            }
        }
    }

    fn send(&self, key: &ServerKey, command: Command) {
        if let Some(Server {
            state: State::Running { commands, .. },
            ..
        }) = self.servers.get(key)
        {
            commands.try_send(command).ok();
        }
    }
}

/// The highest directory from the file's up to the nearest one holding
/// `.git` that holds one of `markers`; the file's directory without one.
pub(crate) fn find_root(path: &Path, markers: &[String]) -> PathBuf {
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
    top.unwrap_or(dir).to_path_buf()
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

fn lsp_change(change: TextChange) -> glyph_lsp::TextChange {
    glyph_lsp::TextChange {
        range: Some(glyph_lsp::Range {
            start: lsp_position(change.start.line, change.start.col),
            end: lsp_position(change.end.line, change.end.col),
        }),
        text: change.text,
    }
}

/// The char at an LSP position: a line past the end is the end of the
/// text, a column past the line's end its end, a column inside a char
/// that char's start.
pub(crate) fn char_at(text: RopeSlice<'_>, pos: Position, encoding: Encoding) -> usize {
    let line = pos.line as usize;
    if line >= text.len_lines() {
        return text.len_chars();
    }
    let start = text.line_to_char(line);
    let end = start + line_content_len(text, line).unwrap_or_default();
    let col = pos.character as usize;
    match encoding {
        Encoding::Utf8 => {
            let byte = text.char_to_byte(start).saturating_add(col);
            text.byte_to_char(byte.min(text.char_to_byte(end)))
        }
        Encoding::Utf16 => {
            let unit = text.char_to_utf16_cu(start).saturating_add(col);
            text.utf16_cu_to_char(unit.min(text.char_to_utf16_cu(end)))
        }
        Encoding::Utf32 => start.saturating_add(col).min(end),
    }
}

fn diagnostic(text: RopeSlice<'_>, item: &glyph_lsp::Diagnostic, encoding: Encoding) -> Diagnostic {
    let severity = match item.severity {
        None | Some(glyph_lsp::Severity::Error) => Severity::Error,
        Some(glyph_lsp::Severity::Warning) => Severity::Warning,
        Some(glyph_lsp::Severity::Hint) => Severity::Hint,
        Some(glyph_lsp::Severity::Information | glyph_lsp::Severity::Other(_)) => Severity::Info,
    };
    Diagnostic {
        start: char_at(text, item.range.start, encoding),
        end: char_at(text, item.range.end, encoding),
        severity,
        message: item.message.clone(),
        source: item.source.clone(),
        code: item.code.as_ref().map(ToString::to_string),
    }
}

/// One server process and its conversation, run on the workers.
struct Task<T> {
    key: ServerKey,
    generation: u64,
    config: LanguageServer,
    commands: Receiver<Command>,
    events: Spawner<T>,
    groups: Groups,
}

enum Step {
    Body(Option<Vec<u8>>),
    Command(Option<Command>),
}

impl<T: From<LspDone> + Send + 'static> Task<T> {
    async fn run(self) -> T {
        let ended = self.serve().await;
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

    async fn serve(&self) -> Ended {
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
        let errors = async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Some(Ok(line)) = smol::stream::StreamExt::next(&mut lines).await {
                debug!(target: "glyph::lsp", "{name}: {line}");
            }
        };
        let io = async move {
            future::zip(reader, errors).await;
            future::pending::<Result<bool, String>>().await
        };
        let talk = self.talk(stdin, received);
        let result = talk.or(io).await;
        let exit = async { Some(child.status().await) };
        let status = exit
            .or(async {
                smol::Timer::after(EXIT_WAIT).await;
                None
            })
            .await;
        kill_group(pid);
        self.groups.remove(pid);
        let status = match status {
            Some(Ok(status)) => status.to_string(),
            Some(Err(err)) => err.to_string(),
            None => "did not exit".to_owned(),
        };
        match result {
            Ok(true) => Ended::Clean,
            Ok(false) => Ended::Crashed(status),
            Err(err) => Ended::Crashed(format!("{err}; {status}")),
        }
    }

    /// The client's side until `exit` is sent (`true`) or the server's
    /// output ends (`false`).
    async fn talk(
        &self,
        mut stdin: smol::process::ChildStdin,
        bodies: Receiver<Vec<u8>>,
    ) -> Result<bool, String> {
        let mut client = Client::new(Init {
            process_id: Some(std::process::id()),
            client_name: "glyph".to_owned(),
            client_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            root_uri: glyph_lsp::uri_from_path(&self.key.root).unwrap_or_default(),
            root_name: self.key.root.file_name().map_or_else(
                || "/".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            ),
            initialization_options: self.config.initialization_options.clone(),
        });
        let mut exited = false;
        loop {
            let out = client.outgoing();
            if !out.is_empty() {
                stdin
                    .write_all(&out)
                    .await
                    .and(stdin.flush().await)
                    .map_err(|err| format!("cannot write to the server: {err}"))?;
            }
            if exited {
                return Ok(true);
            }
            let body = async { Step::Body(bodies.recv().await.ok()) };
            let command = async { Step::Command(self.commands.recv().await.ok()) };
            let events = match body.or(command).await {
                Step::Body(None) => return Ok(false),
                Step::Body(Some(body)) => client.receive(&body),
                Step::Command(None | Some(Command::Shutdown)) => client.shutdown(),
                Step::Command(Some(command)) => {
                    apply(&mut client, command);
                    Vec::new()
                }
            };
            for event in events {
                exited |= event == Event::Exited;
                self.deliver(event);
            }
        }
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
                Err(err) => warn!(target: "glyph::lsp", "{name}: {err}"),
            }
        }
    }
}

fn apply(client: &mut Client, command: Command) {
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
        Command::Close { uri } => client.did_close(&uri),
        Command::Shutdown => {}
    }
}

#[cfg(test)]
mod tests;
