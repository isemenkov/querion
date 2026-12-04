//! What the language servers said, what failed and the state each one is
//! in, kept while Querion runs: the minibuffer texts, the status bar's mark
//! and the list of messages come from here.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_core::Rope;

use crate::command::{Command, Context, Scope};
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::picker::{Cell, CellStyle, Item, Items, PickerKind, Target};
use crate::register::CLIPBOARD;

pub(crate) const BUILTIN: [Command; 1] = [Command {
    name: "lsp_messages",
    doc: "List the language servers, their states and their messages.",
    run: lsp_messages,
    scope: Scope::Global,
}];

/// Messages kept for each server command and root.
pub const MESSAGES_KEPT: usize = 200;
/// Bytes of a message's text kept.
pub const MESSAGE_BYTES: usize = 16 * 1024;

/// Never reused, and larger for a newer message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MessageId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MessageLevel {
    Error,
    Warning,
    Info,
    Log,
}

impl MessageLevel {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Log => "log",
        }
    }

    const fn style(self) -> CellStyle {
        match self {
            Self::Error => CellStyle::Error,
            Self::Warning => CellStyle::Warning,
            Self::Info => CellStyle::Info,
            Self::Log => CellStyle::Dim,
        }
    }
}

/// One message of a server, or about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerMessage {
    pub id: MessageId,
    pub level: MessageLevel,
    pub text: String,
    /// How often it came in a row.
    pub count: usize,
    /// Unix seconds when it came last.
    pub at: u64,
    /// Whether it marks the status bar until the list is opened.
    marks: bool,
}

/// A server: the command's name and the root it runs in.
type Server = (String, PathBuf);

/// The messages of every server, the newest of each kept.
#[derive(Debug, Default)]
pub struct ServerMessages {
    kept: BTreeMap<Server, VecDeque<ServerMessage>>,
    next: u64,
}

impl ServerMessages {
    /// Keeps a message, cleaned and cut; one equal to the server's newest
    /// is counted with it and gets a new id.
    pub fn push(
        &mut self,
        server: &str,
        root: &Path,
        level: MessageLevel,
        text: &str,
        at: u64,
    ) -> MessageId {
        self.next += 1;
        let id = MessageId(self.next);
        let text = cleaned(text);
        let kept = self
            .kept
            .entry((server.to_owned(), root.to_path_buf()))
            .or_default();
        if let Some(last) = kept.back_mut()
            && last.level == level
            && last.text == text
        {
            last.count += 1;
            last.at = at;
            last.id = id;
            return id;
        }
        kept.push_back(ServerMessage {
            id,
            level,
            text,
            count: 1,
            at,
            marks: false,
        });
        if kept.len() > MESSAGES_KEPT {
            kept.pop_front();
        }
        id
    }

    /// The message marks the status bar until the list is opened.
    pub fn mark(&mut self, id: MessageId) {
        if let Some(message) = self
            .kept
            .values_mut()
            .flatten()
            .find(|message| message.id == id)
        {
            message.marks = true;
        }
    }

    /// Whether the server has a message that marks the status bar.
    #[must_use]
    pub fn unseen(&self, server: &str, root: &Path) -> bool {
        self.kept
            .iter()
            .filter(|((name, at), _)| name == server && at == root)
            .any(|(_, kept)| kept.iter().any(|message| message.marks))
    }

    /// Every message is seen: none marks the status bar.
    pub fn see(&mut self) {
        for message in self.kept.values_mut().flatten() {
            message.marks = false;
        }
    }

    /// Each server's name and root with its messages, the newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = (&str, &Path, &ServerMessage)> {
        let mut all: Vec<_> = self
            .kept
            .iter()
            .flat_map(|((server, root), kept)| {
                kept.iter()
                    .map(move |message| (server.as_str(), root.as_path(), message))
            })
            .collect();
        all.sort_by_key(|(_, _, message)| std::cmp::Reverse(message.id));
        all.into_iter()
    }
}

/// A server's text without escape sequences and control characters other
/// than line breaks, a tab as a space, cut after `MESSAGE_BYTES`.
#[must_use]
pub fn cleaned(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.trim_end().chars().peekable();
    while let Some(c) = chars.next() {
        let c = match c {
            '\u{1b}' => {
                if chars.next_if_eq(&'[').is_some() {
                    while chars.next_if(|c| !('@'..='~').contains(c)).is_some() {}
                    chars.next();
                }
                continue;
            }
            '\t' => ' ',
            '\n' => '\n',
            c if c.is_control() => continue,
            c => c,
        };
        if out.len() + c.len_utf8() > MESSAGE_BYTES {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

/// The first line of a cleaned text that is not blank, as rows and the
/// minibuffer show it.
#[must_use]
pub fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// Why a command of the user's got no answer: the text to show, and the
/// message of the server it is about, which marks the status bar once
/// shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFailure {
    pub text: String,
    pub message: Option<MessageId>,
}

impl From<String> for ServerFailure {
    fn from(text: String) -> Self {
        Self {
            text,
            message: None,
        }
    }
}

impl From<&str> for ServerFailure {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

/// Where a server is between start and end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    /// `again` after a crash.
    Starting {
        again: bool,
    },
    Running,
    /// Its command does not exist.
    Missing,
    /// It refused to start.
    Failed(String),
    /// It starts again at `until`.
    Crashed {
        until: Instant,
    },
    /// It crashed too often, or ended and does not start again.
    Stopped {
        crashes: usize,
    },
}

/// A server of a document and its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStatus {
    /// The command as configured.
    pub command: String,
    /// The command's file name, as messages name it.
    pub name: String,
    pub root: PathBuf,
    pub state: ServerState,
}

impl ServerStatus {
    /// Whether the status bar marks it.
    #[must_use]
    pub const fn troubled(&self) -> bool {
        match self.state {
            ServerState::Starting { again } => again,
            ServerState::Running => false,
            ServerState::Missing
            | ServerState::Failed(_)
            | ServerState::Crashed { .. }
            | ServerState::Stopped { .. } => true,
        }
    }

    /// Why it answers nothing now; `None` for a running server.
    #[must_use]
    pub fn why_not(&self, now: Instant) -> Option<String> {
        let name = &self.name;
        Some(match &self.state {
            ServerState::Running => return None,
            ServerState::Starting { .. } => format!("{name} is starting"),
            ServerState::Missing => format!("{} not found", self.command),
            ServerState::Failed(reason) => {
                format!("{name} failed to start: {}", first_line(&cleaned(reason)))
            }
            ServerState::Crashed { until } => {
                let left = until.saturating_duration_since(now).as_millis();
                format!(
                    "{name} crashed, starting again in {} s",
                    left.div_ceil(1000)
                )
            }
            ServerState::Stopped { crashes: 0 } => {
                format!("{name} stopped, :lsp-restart starts it")
            }
            ServerState::Stopped { crashes } => {
                format!("{name} stopped after {crashes} crashes, :lsp-restart starts it")
            }
        })
    }

    /// Its row in the list: what is said of it there.
    fn row(&self, now: Instant) -> String {
        match &self.state {
            ServerState::Running => "running".to_owned(),
            ServerState::Starting { .. } => "starting".to_owned(),
            ServerState::Missing => "not found".to_owned(),
            ServerState::Failed(reason) => {
                format!("failed to start: {}", first_line(&cleaned(reason)))
            }
            ServerState::Crashed { .. } | ServerState::Stopped { .. } => self
                .why_not(now)
                .and_then(|text| {
                    text.strip_prefix(&format!("{} ", self.name))
                        .map(str::to_owned)
                })
                .unwrap_or_default(),
        }
    }
}

#[allow(clippy::unnecessary_wraps)]
fn lsp_messages(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().open_server_messages();
    Ok(())
}

impl Editor {
    #[must_use]
    pub const fn server_messages(&self) -> &ServerMessages {
        &self.server_messages
    }

    /// Keeps a message of the server `name` running in `root`.
    pub fn note_server_message(
        &mut self,
        name: &str,
        root: &Path,
        level: MessageLevel,
        text: &str,
    ) -> MessageId {
        let at = (self.pickers.clock)();
        self.server_messages.push(name, root, level, text, at)
    }

    /// The kept message marks the status bar until the list is opened.
    pub fn mark_server_message(&mut self, id: MessageId) {
        self.server_messages.mark(id);
    }

    /// `text` in the minibuffer unless a message of the user's commands
    /// is there.
    pub fn say_of_server(&mut self, text: impl Into<String>) {
        if self.window.message.is_some() && !self.window.message_of_server {
            return;
        }
        self.window.message = Some(text.into());
        self.window.message_of_server = true;
    }

    /// Why a command of the user's got no answer, in the minibuffer; the
    /// message behind it marks the status bar.
    pub fn show_failure(&mut self, failure: ServerFailure) {
        if let Some(id) = failure.message {
            self.server_messages.mark(id);
        }
        self.set_message(failure.text);
    }

    /// The states of the document's servers, in priority order; none for
    /// a document without.
    pub fn set_server_states(&mut self, document: DocumentId, states: Vec<ServerStatus>) {
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.server_states = states;
        }
    }

    /// Every server, for the list.
    pub fn set_servers(&mut self, servers: Vec<ServerStatus>) {
        self.servers = servers;
    }

    /// Whether a server of the document is in trouble, or has an error
    /// the list did not show yet.
    #[must_use]
    pub fn server_trouble(&self, document: DocumentId) -> bool {
        self.documents.get(&document).is_some_and(|doc| {
            doc.server_states.iter().any(|status| {
                status.troubled() || self.server_messages.unseen(&status.name, &status.root)
            })
        })
    }

    /// Why no server of the document answers: one that starts is named
    /// before the others. `None` for a document without servers.
    pub(crate) fn no_server(&self, document: DocumentId) -> Option<String> {
        let states = &self.documents.get(&document)?.server_states;
        let now = Instant::now();
        states
            .iter()
            .filter(|status| matches!(status.state, ServerState::Starting { .. }))
            .chain(states)
            .find_map(|status| status.why_not(now))
    }

    /// Opens the list of the servers and their messages, which are seen
    /// then.
    pub(crate) fn open_server_messages(&mut self) {
        let items = self.server_message_items();
        if items.is_empty() {
            self.set_message("no language server messages");
            return;
        }
        if self
            .open_picker(PickerKind::ServerMessages, items, false)
            .is_some()
        {
            self.server_messages.see();
        }
    }

    /// The servers with their states, then the messages, newest first.
    pub(crate) fn server_message_items(&self) -> Items {
        let now = Instant::now();
        let servers = self.servers.iter().map(|status| {
            let state = status.row(now);
            let style = if status.troubled() {
                CellStyle::Error
            } else {
                CellStyle::Dim
            };
            let root = self.project_label(&crate::projects::ProjectAt::local(status.root.clone()));
            Item::new(
                [
                    Cell::styled("", CellStyle::Dim),
                    Cell::new("server", style, true),
                    Cell::matched(status.name.as_str()),
                    Cell::matched(format!("{state} · {root}")),
                    Cell::styled("", CellStyle::Dim),
                ],
                Target::ServerMessage {
                    title: status.name.clone(),
                    text: format!(
                        "{state}\n\ncommand: {}\nroot: {}",
                        status.command,
                        status.root.display()
                    ),
                },
            )
        });
        let messages = self
            .server_messages
            .newest_first()
            .map(|(server, root, message)| {
                let count = if message.count > 1 {
                    format!("×{}", message.count)
                } else {
                    String::new()
                };
                let time = clock_time(message.at);
                Item::new(
                    [
                        Cell::styled(time.as_str(), CellStyle::Dim),
                        Cell::new(message.level.name(), message.level.style(), true),
                        Cell::matched(server),
                        Cell::matched(first_line(&message.text)),
                        Cell::styled(count, CellStyle::Dim),
                    ],
                    Target::ServerMessage {
                        title: format!("{time} {server} {}", root.display()),
                        text: message.text.clone(),
                    },
                )
            });
        servers.chain(messages).collect()
    }

    pub(crate) fn copy_server_message(&mut self, text: &str) {
        self.write_register(CLIPBOARD, vec![Rope::from(text)]);
        self.set_message("copied message");
    }
}

/// `HH:MM:SS` of the Unix seconds in the local time zone.
fn clock_time(at: u64) -> String {
    let Some(time) = i64::try_from(at)
        .ok()
        .and_then(|at| jiff::Timestamp::from_second(at).ok())
    else {
        return String::new();
    };
    let local = time.to_zoned_datetime(jiff::tz::TimeZone::system());
    format!(
        "{:02}:{:02}:{:02}",
        local.hour(),
        local.minute(),
        local.second()
    )
}
