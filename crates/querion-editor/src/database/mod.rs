//! Databases: the connections the helper process holds, the statements
//! run in them and their results, shown as grids.

pub mod complete;
mod connections;
pub(crate) mod console;
pub(crate) mod discover;
pub(crate) mod docker;
pub(crate) mod edit;
pub(crate) mod export;
mod form;
pub mod grid;
mod passwords;
mod runs;
pub(crate) mod schema;
pub(crate) mod tree;

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use querion_config::{CommitMode, Connection, Databases, Engine, Place};
use querion_db_protocol::{
    Access, Column, Commit, Error, KeyringDocker, KeyringItem, RunId, SessionId, Transaction,
};
use querion_sql::Dialect;

use crate::command::{Command, Context, Handler, Scope};
use crate::dir_entry::{DirEntry, EntryKind};
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::input::KeyPress;
use crate::picker::ConnectionPick;
use crate::prompt::{self, Prompt, PromptKind};
use crate::request::Request;
use crate::view::ViewId;
use crate::window::WindowId;
use console::ConsoleState;
use grid::Grid;

pub use form::ConnectionField;
pub(crate) use form::Form;
use passwords::{FormTest, KeyringWaits};

/// The picker history list the files opened go to.
const FILE_HISTORY: &str = "database";
const NOT_OPEN: &str = "no database is open; database_open opens one";

pub(crate) const BUILTIN: [Command; 14] = [
    Command {
        name: "database_open",
        doc: "Open a SQLite file.",
        run: Handler::Plain(database_open),
        scope: Scope::Global,
    },
    Command {
        name: "database_connect",
        doc: "Pick a connection of databases.toml to open.",
        run: Handler::Plain(database_connect),
        scope: Scope::Global,
    },
    Command {
        name: "database_docker",
        doc: "Pick a running container that holds a database and connect to it.",
        run: Handler::Plain(database_docker),
        scope: Scope::Global,
    },
    Command {
        name: "database_docker_save",
        doc: "Open the connection made by database_docker in the form, to save it.",
        run: Handler::Plain(database_docker_save),
        scope: Scope::Global,
    },
    Command {
        name: "database_add",
        doc: "Add a connection to databases.toml in a form.",
        run: Handler::Plain(database_add),
        scope: Scope::Global,
    },
    Command {
        name: "database_edit",
        doc: "Pick a connection to change in a form.",
        run: Handler::Plain(database_edit),
        scope: Scope::Global,
    },
    Command {
        name: "database_remove",
        doc: "Pick a connection to remove from databases.toml.",
        run: Handler::Plain(database_remove),
        scope: Scope::Global,
    },
    Command {
        name: "database_config",
        doc: "Open databases.toml, made with a commented example when missing.",
        run: Handler::Plain(database_config),
        scope: Scope::Global,
    },
    Command {
        name: "database_statement",
        doc: "Run one SQL statement in the focused console's database, else the one opened last.",
        run: Handler::Plain(database_statement),
        scope: Scope::Global,
    },
    Command {
        name: "database_more",
        doc: "Read the next page of the result, or count pages.",
        run: Handler::Plain(database_more),
        scope: Scope::Global,
    },
    Command {
        name: "database_cancel",
        doc: "Cancel the statement of the focused console or result, else the newest running one.",
        run: Handler::Plain(database_cancel),
        scope: Scope::Global,
    },
    Command {
        name: "database_disconnect",
        doc: "Close the database of the focused console or result, else the one opened last.",
        run: Handler::Plain(database_disconnect),
        scope: Scope::Global,
    },
    Command {
        name: "database_restart",
        doc: "Stop the database helper, closing every connection; the next open starts it again.",
        run: Handler::Plain(database_restart),
        scope: Scope::Global,
    },
    Command {
        name: "database_forget_password",
        doc: "Pick a database password in the keyring to delete.",
        run: Handler::Plain(database_forget_password),
        scope: Scope::Global,
    },
];

/// How a session is linked to its database; a closed one is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// Opening, or `again` after it was lost.
    Connecting {
        again: bool,
    },
    Up,
    /// Its next statement connects once.
    Lost,
}

/// What a session is opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// The user's: statements and consoles run in it.
    User,
    /// The schema tree's own, read-only.
    Tree,
    /// A table's rows the tree opened in a grid, closed with it.
    Rows,
    /// An export's own, read-only, closed when it ends.
    Export,
    /// A submit of a grid's changes, closed when it ends.
    Submit,
}

/// A connection to a database.
#[derive(Debug, Clone)]
pub(crate) struct Session {
    pub(crate) id: SessionId,
    pub(crate) name: String,
    pub(crate) window: WindowId,
    /// The connection of `databases.toml` it was opened from.
    connection: Option<String>,
    pub(crate) link: Link,
    /// The document it runs the statements of: a console or one attached.
    pub(crate) owner: Option<DocumentId>,
    pub(crate) access: Access,
    pub(crate) transaction: Transaction,
    pub(crate) dialect: Dialect,
    /// Where its connection was when it opened.
    place: Option<Place>,
    pub(crate) purpose: Purpose,
    /// The SQLite file it was opened by path from.
    pub(crate) file: Option<PathBuf>,
}

impl Session {
    pub(crate) fn connection_name(&self) -> Option<&str> {
        self.connection.as_deref()
    }

    /// Whether its transaction holds changes that a close would roll back.
    pub(crate) fn is_in_transaction(&self) -> bool {
        self.transaction != Transaction::Idle && self.link != Link::Lost
    }
}

/// How a connection's sessions open.
pub(crate) fn access_of(connection: &Connection) -> Access {
    Access {
        read_only: connection.read_only,
        commit: match connection.commit {
            CommitMode::Manual => Commit::Manual,
            CommitMode::Auto => Commit::Auto,
        },
    }
}

/// The rules its statements are read by.
pub(crate) const fn dialect_of(connection: &Connection) -> Dialect {
    match &connection.place {
        Place::Sqlite { .. } => Dialect::Sqlite,
        Place::Server(server) => match server.engine {
            Engine::Postgres => Dialect::Postgres,
            Engine::Mysql => Dialect::Mysql,
        },
    }
}

/// Where a run's result is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    /// A page is waited for.
    Reading,
    /// More rows can be asked for.
    Waiting,
    Done,
    /// Ended before its last row, for this reason.
    Closed(String),
}

impl State {
    const fn is_open(&self) -> bool {
        matches!(self, Self::Reading | Self::Waiting)
    }
}

/// What a run is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunKind {
    Statement,
    /// `database_commit`'s.
    Commit,
    /// `database_rollback`'s.
    Rollback,
}

/// A statement and its result.
#[derive(Debug, Clone)]
pub(crate) struct Run {
    pub(crate) session: SessionId,
    pub(crate) name: String,
    pub(crate) window: WindowId,
    /// The view and document focused when it was asked for.
    from: (ViewId, DocumentId),
    columns: Option<Vec<Column>>,
    document: Option<DocumentId>,
    rows: usize,
    state: State,
    /// Pages to read without being asked again.
    pages: usize,
    /// The statement, for an export of its rows.
    sql: String,
    /// Pages are read on to the end, the views at the last row following.
    to_end: bool,
    pub(crate) kind: RunKind,
    /// The console whose run it is part of.
    pub(crate) console: Option<DocumentId>,
    /// The mark of its statement in the console.
    pub(crate) mark: Option<u64>,
    /// The console's next statement was sent after it.
    pub(crate) continued: bool,
    /// Its session's connection, file and dialect, which outlive it.
    pub(crate) connection: Option<String>,
    pub(crate) file: Option<PathBuf>,
    pub(crate) dialect: Dialect,
}

impl Run {
    pub(crate) fn new(session: &Session, from: (ViewId, DocumentId), sql: String) -> Self {
        Self {
            session: session.id,
            name: session.name.clone(),
            window: session.window,
            from,
            columns: None,
            document: None,
            rows: 0,
            state: State::Reading,
            pages: 0,
            sql,
            to_end: false,
            kind: RunKind::Statement,
            console: None,
            mark: None,
            continued: false,
            connection: session.connection.clone(),
            file: session.file.clone(),
            dialect: session.dialect,
        }
    }

    /// Of the console `document`, its statement at `mark`.
    pub(crate) fn of_console(self, document: DocumentId, mark: Option<u64>) -> Self {
        Self {
            console: Some(document),
            mark,
            ..self
        }
    }

    /// Whether its statement still runs: no page and no end came.
    pub(crate) fn is_busy(&self) -> bool {
        self.state == State::Reading && self.document.is_none()
    }

    pub(crate) fn sql(&self) -> &str {
        &self.sql
    }

    /// The table every column of the result is of, when there is one.
    pub(crate) fn common_table(&self) -> Option<String> {
        let columns = self.columns.as_ref()?;
        let first = columns.first()?.origin.as_ref()?;
        columns
            .iter()
            .all(|column| {
                column.origin.as_ref().is_some_and(|origin| {
                    origin.schema == first.schema && origin.table == first.table
                })
            })
            .then(|| first.table.clone())
    }
}

/// The directory `tab` listed for the file prompt.
#[derive(Debug, Clone)]
struct Listing {
    seq: u64,
    prompt: u64,
    dir: PathBuf,
    /// The input `tab` was pressed on.
    input: String,
    back: bool,
    entries: Option<Vec<DirEntry>>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct DatabaseState {
    /// The connections of `databases.toml`.
    pub(crate) connections: Databases,
    /// In the order they were opened or picked.
    pub(crate) sessions: Vec<Session>,
    pub(crate) runs: BTreeMap<RunId, Run>,
    /// The grid of each result document.
    pub(crate) grids: BTreeMap<DocumentId, Grid>,
    next_session: u64,
    pub(crate) next_run: u64,
    /// Statements run, oldest first; kept in memory only, as they may
    /// hold values.
    statements: VecDeque<String>,
    listing: Option<Listing>,
    /// The window `database_forget_password` was run in, until answered.
    passwords_for: Option<WindowId>,
    /// The changes to `databases.toml` being written, by id.
    edits: BTreeMap<u64, PendingEdit>,
    next_edit: u64,
    /// The sessions testing a form's values.
    tests: BTreeMap<SessionId, FormTest>,
    keyring: KeyringWaits,
    /// The windows `.env` is read for, by id, with the directory of
    /// the file.
    env_reads: BTreeMap<u64, (WindowId, PathBuf)>,
    next_env: u64,
    pub(crate) console: ConsoleState,
    pub(crate) tree: tree::TreeState,
    pub(crate) complete: complete::CompleteState,
    pub(crate) docker: docker::DockerState,
    pub(crate) discover: discover::DiscoverState,
    pub(crate) export: export::ExportState,
    pub(crate) edit: edit::EditState,
}

/// A change to `databases.toml` being written.
#[derive(Debug, Clone)]
struct PendingEdit {
    /// Where it was asked for, to say how it went.
    window: WindowId,
    after: AfterEdit,
}

/// What follows a change once written.
#[derive(Debug, Clone)]
enum AfterEdit {
    /// The form saved closes; `forget` asks whether to forget the old
    /// password of the connection named, kept for an identity it has no
    /// more.
    CloseForm {
        forget: Option<(String, KeyringItem)>,
    },
    /// The sessions of the connection removed close, and its password
    /// goes unless another connection has the same identity.
    Removed {
        name: String,
        password: Option<KeyringItem>,
    },
}

/// What a new session is.
pub(crate) struct NewSession {
    pub(crate) name: String,
    pub(crate) window: WindowId,
    pub(crate) connection: Option<String>,
    pub(crate) owner: Option<DocumentId>,
    pub(crate) access: Access,
    pub(crate) dialect: Dialect,
    pub(crate) purpose: Purpose,
}

impl DatabaseState {
    pub(crate) fn session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|session| session.id == id)
    }

    pub(crate) fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|session| session.id == id)
    }

    /// The open session of the connection named `name` that no document
    /// owns.
    fn of_connection(&self, name: &str) -> Option<&Session> {
        self.sessions.iter().find(|session| {
            session.connection.as_deref() == Some(name)
                && session.owner.is_none()
                && session.purpose == Purpose::User
        })
    }

    /// A session number never used.
    pub(crate) fn new_session_id(&mut self) -> SessionId {
        self.next_session += 1;
        SessionId(self.next_session)
    }

    pub(crate) fn add_session(&mut self, new: NewSession) -> SessionId {
        let id = self.new_session_id();
        let place = new
            .connection
            .as_deref()
            .and_then(|name| self.connections.get(name))
            .map(|connection| connection.place.clone());
        self.sessions.push(Session {
            id,
            name: new.name,
            window: new.window,
            connection: new.connection,
            link: Link::Connecting { again: false },
            owner: new.owner,
            access: new.access,
            transaction: Transaction::Idle,
            dialect: new.dialect,
            place,
            purpose: new.purpose,
            file: None,
        });
        id
    }

    /// Removes run `id` unless it shows a result.
    pub(crate) fn remove_run_without_document(&mut self, id: RunId) -> Option<Run> {
        if self.runs.get(&id)?.document.is_some() {
            return None;
        }
        self.runs.remove(&id)
    }

    pub(crate) fn run_of(&self, document: DocumentId) -> Option<RunId> {
        self.runs
            .iter()
            .find(|(_, run)| run.document == Some(document))
            .map(|(&id, _)| id)
    }

    /// Ends the runs `of` picks: those with a result shown keep `reason`,
    /// the others go.
    pub(crate) fn close_runs(&mut self, of: impl Fn(&Run) -> bool, reason: &str) {
        for run in self.runs.values_mut().filter(|run| of(run)) {
            if run.state.is_open() {
                run.state = State::Closed(reason.to_owned());
            }
            run.to_end = false;
        }
        self.runs
            .retain(|_, run| run.state.is_open() || run.document.is_some());
    }

    /// Removes the session and ends its runs; its document's statements
    /// waiting go.
    pub(crate) fn end_session(&mut self, id: SessionId, reason: &str) -> Option<Session> {
        self.close_runs(|run| run.session == id, reason);
        self.docker.forget(id);
        let at = self.sessions.iter().position(|session| session.id == id)?;
        let session = self.sessions.remove(at);
        if let Some(binding) = session
            .owner
            .and_then(|owner| self.console.bindings.get_mut(&owner))
        {
            binding.session = None;
            binding.queue.clear();
        }
        Some(session)
    }

    /// Removes every session and ends every run.
    fn end_all(&mut self, reason: &str) -> Vec<Session> {
        self.close_runs(|_| true, reason);
        for binding in self.console.bindings.values_mut() {
            binding.session = None;
            binding.queue.clear();
        }
        self.docker.forget_all();
        std::mem::take(&mut self.sessions)
    }

    /// The session statements of the focused document run in: its own,
    /// that of the result, else the one opened last.
    pub(crate) fn session_for(&self, document: DocumentId) -> Option<SessionId> {
        let owned = self
            .console
            .bindings
            .get(&document)
            .and_then(|binding| binding.session);
        let of_result = || Some(self.runs.get(&self.run_of(document)?)?.session);
        let last = || {
            self.sessions
                .iter()
                .rev()
                .find(|session| session.owner.is_none() && session.purpose == Purpose::User)
                .map(|session| session.id)
        };
        owned
            .or_else(of_result)
            .filter(|&id| self.session(id).is_some())
            .or_else(last)
    }
}

const fn link_name(link: Link) -> &'static str {
    match link {
        Link::Connecting { .. } => "connecting",
        Link::Up => "open",
        Link::Lost => "disconnected",
    }
}

/// A connection's name as pickers and the status line show it: marked
/// when its server is in a container.
fn shown_name(name: &str, place: &Place) -> String {
    if docker::in_docker(place) {
        format!("{name} (docker)")
    } else {
        name.to_owned()
    }
}

/// `user@host:port/database`, or the file.
fn place_of(connection: &Connection) -> String {
    match &connection.place {
        Place::Sqlite { path } => path.clone(),
        Place::Server(server) => {
            let host = server.docker.as_ref().map_or_else(
                || server.host.clone(),
                |docker| docker.container.to_string(),
            );
            let mut place = format!("{}@{host}:{}", server.user, server.port);
            if let Some(database) = &server.database {
                write!(place, "/{database}").ok();
            }
            place
        }
    }
}

/// The keyring item a connection's password is kept in; `None` for a
/// file.
fn identity(connection: &Connection) -> Option<KeyringItem> {
    let Place::Server(server) = &connection.place else {
        return None;
    };
    let docker = server.docker.as_ref().map(|docker| {
        Box::new(KeyringDocker {
            container: docker.container.to_string(),
            context: docker.context.clone().unwrap_or_default(),
        })
    });
    Some(KeyringItem {
        label: format!("Querion: {}", connection.name),
        engine: server.engine.name().to_owned(),
        host: if docker.is_some() {
            String::new()
        } else {
            server.host.clone()
        },
        port: server.port.to_string(),
        user: server.user.clone(),
        ssh: String::new(),
        docker,
    })
}

/// Whether two items are of one account, whatever their labels.
fn same_account(a: &KeyringItem, b: &KeyringItem) -> bool {
    (&a.engine, &a.host, &a.port, &a.user, &a.ssh, &a.docker)
        == (&b.engine, &b.host, &b.port, &b.user, &b.ssh, &b.docker)
}

/// The message of a form not saved for its first problem.
fn not_saved(problems: &[form::Problem]) -> String {
    match problems.first() {
        Some(problem) => format!("{}: {}; not saved", problem.field.key(), problem.text),
        None => "not saved".to_owned(),
    }
}

/// Whether `press` is the plain key `c`.
fn pressed(press: &KeyPress, c: char) -> bool {
    std::iter::once(press.key)
        .chain(press.fallback)
        .any(|key| key.code == querion_config::KeyCode::Char(c) && key.mods.is_empty())
}

/// The connection a password is kept for, as its label says.
fn connection(item: &KeyringItem) -> &str {
    item.label.strip_prefix("Querion: ").unwrap_or(&item.label)
}

pub(crate) fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(crate) fn error_text(error: &Error) -> String {
    let mut text = one_line(&error.message);
    if let Some(position) = error.position {
        write!(text, " at char {}", position + 1).ok();
    }
    for more in [&error.detail, &error.hint].into_iter().flatten() {
        write!(text, "; {}", one_line(more)).ok();
    }
    text
}

/// `12 µs`, `3 ms`, `1.5 s`.
pub(crate) fn elapsed(us: u64) -> String {
    match us {
        0..1_000 => format!("{us} µs"),
        1_000..1_000_000 => format!("{} ms", us / 1_000),
        _ => format!("{}.{} s", us / 1_000_000, us % 1_000_000 / 100_000),
    }
}

pub(crate) fn counted(count: u64, what: &str) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{count} {what}{s}")
}

impl Editor {
    /// `database_open`: asks for the file.
    fn database_open_prompt(&mut self) {
        self.open_prompt(Prompt::new(PromptKind::DatabaseFile, "open database: "));
    }

    /// The file prompt's line: opened by the helper.
    pub(crate) fn accept_database_file(&mut self, line: &str) {
        self.database.listing = None;
        let typed = line.trim();
        if typed.is_empty() {
            return;
        }
        prompt::remember(
            self.pickers
                .history
                .entry(FILE_HISTORY.to_owned())
                .or_default(),
            typed,
        );
        let path = PathBuf::from(typed);
        let name = path.file_name().map_or_else(
            || typed.to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let session = self.database.add_session(NewSession {
            name,
            window: self.window.id,
            connection: None,
            owner: None,
            access: Access::default(),
            dialect: Dialect::Sqlite,
            purpose: Purpose::User,
        });
        if let Some(open) = self.database.session_mut(session) {
            open.file = Some(path.clone());
        }
        self.requests.push(Request::DatabaseOpen {
            session,
            path,
            access: Access::default(),
        });
    }

    /// `tab` (`S-tab` when `back`) in the file prompt: the entry of the
    /// directory typed so far completed, once it is listed.
    pub(crate) fn complete_database_file(&mut self, back: bool) {
        let Some(prompt) = &mut self.window.prompt else {
            return;
        };
        prompt.finish_single_completion();
        let (id, input) = (prompt.id(), prompt.input().to_owned());
        let at = input.rfind('/').map_or(0, |slash| slash + 1);
        let Some(dir) = typed_dir(&input[..at], &self.working_dir, self.home.as_deref()) else {
            return;
        };
        let listed = self
            .database
            .listing
            .as_ref()
            .is_some_and(|l| l.prompt == id && l.dir == dir && l.entries.is_some());
        if listed {
            self.complete_listed(at, back);
            return;
        }
        let seq = self.next_popup_seq();
        self.database.listing = Some(Listing {
            seq,
            prompt: id,
            dir: dir.clone(),
            input,
            back,
            entries: None,
        });
        self.requests.push(Request::ListPathDir { seq, dir });
    }

    /// The answer to the file prompt's `Request::ListPathDir`; true when
    /// it was asked for.
    pub(crate) fn database_dir_listed(&mut self, seq: u64, entries: &[DirEntry]) -> bool {
        let Some(listing) = self
            .database
            .listing
            .as_mut()
            .filter(|listing| listing.seq == seq)
        else {
            return false;
        };
        listing.entries = Some(entries.to_vec());
        let (id, input, back) = (listing.prompt, listing.input.clone(), listing.back);
        let window = self
            .all_windows()
            .find(|window| {
                window
                    .prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.id() == id && prompt.input() == input)
            })
            .map(|window| window.id);
        if let Some(window) = window {
            let at = input.rfind('/').map_or(0, |slash| slash + 1);
            self.in_window(window, |editor| editor.complete_listed(at, back));
        }
        true
    }

    fn complete_listed(&mut self, at: usize, back: bool) {
        let (Some(prompt), Some(entries)) = (
            &mut self.window.prompt,
            self.database
                .listing
                .as_ref()
                .and_then(|listing| listing.entries.as_ref()),
        ) else {
            return;
        };
        let hidden = prompt.input()[at..].starts_with('.');
        let names: Vec<String> = entries
            .iter()
            .filter(|entry| hidden || !entry.name.starts_with('.'))
            .map(|entry| match entry.kind {
                EntryKind::Dir => format!("{}/", entry.name),
                _ => entry.name.clone(),
            })
            .collect();
        prompt.complete_path(at, names.iter().map(String::as_str), back);
    }
}

/// The directory typed as `dir`, up to its last `/`; `None` for `~/`
/// without a home.
fn typed_dir(dir: &str, working_dir: &Path, home: Option<&Path>) -> Option<PathBuf> {
    Some(match dir.strip_prefix("~/") {
        Some(rest) => home?.join(rest),
        None => working_dir.join(dir),
    })
}

fn database_open(ctx: &mut Context<'_>) {
    ctx.editor_mut().database_open_prompt();
}

fn database_connect(ctx: &mut Context<'_>) {
    ctx.editor_mut().connect_picker();
}

fn database_docker(ctx: &mut Context<'_>) {
    ctx.editor_mut().docker_picker();
}

fn database_docker_save(ctx: &mut Context<'_>) {
    ctx.editor_mut().save_docker();
}

fn database_add(ctx: &mut Context<'_>) {
    ctx.editor_mut().add_connection();
}

fn database_edit(ctx: &mut Context<'_>) {
    let editor = ctx.editor_mut();
    match editor.tree_selected_connection() {
        Some(name) => editor.edit_connection(&name),
        None => editor.pick_connection(ConnectionPick::Edit),
    }
}

fn database_remove(ctx: &mut Context<'_>) {
    let editor = ctx.editor_mut();
    match editor.tree_selected_connection() {
        Some(name) => editor.ask_to_remove(&name),
        None => editor.pick_connection(ConnectionPick::Remove),
    }
}

fn database_config(ctx: &mut Context<'_>) {
    ctx.request(Request::DatabaseConfig);
}

fn database_statement(ctx: &mut Context<'_>) {
    ctx.editor_mut().database_statement_prompt();
}

fn database_more(ctx: &mut Context<'_>) {
    let count = ctx.count();
    ctx.editor_mut().read_more(count);
}

fn database_cancel(ctx: &mut Context<'_>) {
    ctx.editor_mut().cancel_statement();
}

fn database_disconnect(ctx: &mut Context<'_>) {
    ctx.editor_mut().disconnect();
}

fn database_restart(ctx: &mut Context<'_>) {
    ctx.editor_mut().restart_database();
}

fn database_forget_password(ctx: &mut Context<'_>) {
    ctx.editor_mut().forget_password_picker();
}

#[cfg(test)]
mod tests;
