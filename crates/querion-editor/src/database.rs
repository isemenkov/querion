//! Databases: the connections the helper process holds, the statements
//! run in them and their results, shown as grids.

pub(crate) mod docker;
mod form;
mod passwords;

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use querion_config::{
    Belongs, CommitMode, Connection, DatabaseEdit, Databases, Engine, Here, Place,
};
use querion_core::{Rope, Selection};
use querion_db_protocol::{
    Access, Cell, Column, Commit, Error, FromHelper, KeyringDocker, KeyringItem, Of, RunId,
    SessionId, Sql, Transaction,
};
use querion_sql::Dialect;

use crate::command::{Command, Context, Scope};
use crate::cursor::cursor_position;
use crate::database_console::{ConsoleState, RollbackThen};
use crate::database_grid::{GRID_AHEAD, Grid, thousands};
use crate::document::{DocumentId, ReadOnly};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::explorer::{DirEntry, EntryKind};
use crate::input::KeyPress;
use crate::mode::Mode;
use crate::picker::{self, ActionId, CellStyle, ConnectionPick, Item, PickerKind, Target};
use crate::prompt::{self, Prompt, PromptKind};
use crate::request::Request;
use crate::view::ViewId;
use crate::window::WindowId;

pub use form::ConnectionField;
pub(crate) use form::Form;
use passwords::{FormTest, KeyringWaits};

/// The picker history list the files opened go to.
const FILE_HISTORY: &str = "database";
const NOT_OPEN: &str = "no database is open; database_open opens one";

pub(crate) const BUILTIN: [Command; 15] = [
    Command {
        name: "database_open",
        doc: "Open a SQLite file.",
        run: database_open,
        scope: Scope::Global,
    },
    Command {
        name: "database_connect",
        doc: "Pick a connection of databases.toml to open.",
        run: database_connect,
        scope: Scope::Global,
    },
    Command {
        name: "database_bind",
        doc: "Pick a connection to bind to this project, or unbind from it.",
        run: database_bind,
        scope: Scope::Global,
    },
    Command {
        name: "database_docker",
        doc: "Pick a running container that holds a database and connect to it.",
        run: database_docker,
        scope: Scope::Global,
    },
    Command {
        name: "database_docker_save",
        doc: "Open the connection made by database_docker in the form, bound to this project.",
        run: database_docker_save,
        scope: Scope::Global,
    },
    Command {
        name: "database_add",
        doc: "Add a connection to databases.toml, bound to this project, in a form.",
        run: database_add,
        scope: Scope::Global,
    },
    Command {
        name: "database_edit",
        doc: "Pick a connection to change in a form.",
        run: database_edit,
        scope: Scope::Global,
    },
    Command {
        name: "database_remove",
        doc: "Pick a connection to remove from databases.toml or from this project.",
        run: database_remove,
        scope: Scope::Global,
    },
    Command {
        name: "database_config",
        doc: "Open databases.toml, made with a commented example when missing.",
        run: database_config,
        scope: Scope::Global,
    },
    Command {
        name: "database_statement",
        doc: "Run one SQL statement in the focused console's database, else the one opened last.",
        run: database_statement,
        scope: Scope::Global,
    },
    Command {
        name: "database_more",
        doc: "Read the next page of the result, or count pages.",
        run: database_more,
        scope: Scope::Global,
    },
    Command {
        name: "database_cancel",
        doc: "Cancel the statement of the focused console or result, else the newest running one.",
        run: database_cancel,
        scope: Scope::Global,
    },
    Command {
        name: "database_disconnect",
        doc: "Close the database of the focused console or result, else the one opened last.",
        run: database_disconnect,
        scope: Scope::Global,
    },
    Command {
        name: "database_restart",
        doc: "Stop the database helper, closing every connection; the next open starts it again.",
        run: database_restart,
        scope: Scope::Global,
    },
    Command {
        name: "database_forget_password",
        doc: "Pick a database password in the keyring to delete.",
        run: database_forget_password,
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
    /// The statement, for the grid's breadcrumbs.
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
    /// The windows `.env` is read for, by id.
    env_reads: BTreeMap<u64, WindowId>,
    next_env: u64,
    pub(crate) console: ConsoleState,
    pub(crate) tree: crate::database_tree::TreeState,
    pub(crate) complete: crate::schema_complete::CompleteState,
    pub(crate) docker: docker::DockerState,
    pub(crate) export: crate::database_export::ExportState,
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
    Nothing,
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

/// The projects a connection belongs to, as written.
fn projects_of(connection: &Connection) -> String {
    match connection.projects.as_deref() {
        None => "every project".to_owned(),
        Some([]) => "no project".to_owned(),
        Some(entries) => entries
            .iter()
            .map(|entry| entry.written.as_str())
            .collect::<Vec<_>>()
            .join(", "),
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

    /// The connections of `databases.toml`.
    #[must_use]
    pub const fn databases(&self) -> &Databases {
        &self.database.connections
    }

    /// Sessions open keep the connection they were opened with; an open
    /// picker of the connections lists them again.
    pub fn set_databases(&mut self, databases: Databases) {
        self.database.connections = databases;
        let listing = self.window.picker.as_ref().is_some_and(|picker| {
            matches!(
                picker.kind(),
                PickerKind::Connections { .. }
                    | PickerKind::Bind
                    | PickerKind::ConnectionForm { .. }
            )
        });
        if listing {
            self.rebuild_picker();
        }
        self.tree_connections_changed();
        self.settle_tree();
    }

    /// `database_connect`: the picker of the connections.
    fn connect_picker(&mut self) {
        self.connections_picker(crate::database_console::Picking::Connect);
    }

    /// The picker of the connections, for what `picking` does with one.
    pub(crate) fn connections_picker(&mut self, picking: crate::database_console::Picking) {
        self.database.console.picking = Some((self.window.id, picking));
        self.pick_connection(ConnectionPick::Open);
    }

    /// The picker of the connections, for `pick`.
    fn pick_connection(&mut self, pick: ConnectionPick) {
        let rows = self.connection_rows(false);
        self.open_picker(PickerKind::Connections { all: false, pick }, rows, false);
    }

    /// The connections picker's rows; with none to list, the one that
    /// adds a connection.
    pub(crate) fn connection_rows(&self, all: bool) -> picker::Items {
        let rows = self.connection_items(all);
        if !rows.is_empty() {
            return rows;
        }
        std::iter::once(Item::new(
            [picker::Cell::matched("Add a connection")],
            Target::NewConnection,
        ))
        .collect()
    }

    /// How `connection` stands to this Querion's project.
    pub(crate) fn belongs(&self, connection: &Connection) -> Belongs {
        self.with_here(|here| connection.belongs(here))
    }

    /// `f` of this Querion's project, `None` without one.
    fn with_here<T>(&self, f: impl FnOnce(Option<&Here<'_>>) -> T) -> T {
        let at = self.current_project_at();
        let home = match &self.remote {
            Some(remote) => remote.home.as_deref(),
            None => self.home.as_deref(),
        };
        let here = Here {
            authority: at.target.as_deref(),
            root: &at.root,
            home,
        };
        let project = self.project_name().is_some();
        f(project.then_some(&here))
    }

    /// `database_bind`: every connection, to bind to this project or
    /// unbind.
    fn bind_picker(&mut self) {
        if self.database.connections.is_empty() {
            self.set_message("databases.toml has no connections; database_config opens it");
            return;
        }
        let rows = self.connection_items(true);
        self.open_picker(PickerKind::Bind, rows, false);
    }

    /// Binds connection `name` to this project, or unbinds it from the
    /// entries that cover the project; a shared one is asked about first.
    pub(crate) fn toggle_binding(&mut self, name: &str) {
        if self.project_name().is_none() {
            self.set_message("no project here");
            return;
        }
        let Some(connection) = self.database.connections.get(name) else {
            self.set_message(format!("databases.toml has no connection {name}"));
            return;
        };
        match self.belongs(connection) {
            Belongs::Shared => {
                let label = format!("{name} is in every project; only in this one? y/n");
                self.open_prompt(Prompt::new(PromptKind::BindOnly(name.to_owned()), label));
            }
            Belongs::Project => self.unbind_here(name),
            Belongs::Other => self.bind_here(name),
        }
    }

    /// The entries of `connection` that cover this project, and the
    /// others.
    fn entries_here(&self, connection: &Connection) -> (Vec<String>, Vec<String>) {
        self.with_here(|here| {
            connection
                .projects
                .iter()
                .flatten()
                .map(|entry| {
                    (
                        here.is_some_and(|here| entry.covers(here)),
                        entry.written.clone(),
                    )
                })
                .fold(
                    (Vec::new(), Vec::new()),
                    |(mut here, mut others), (covers, written)| {
                        if covers {
                            here.push(written);
                        } else {
                            others.push(written);
                        }
                        (here, others)
                    },
                )
        })
    }

    /// Takes the entries that cover this project from connection `name`.
    fn unbind_here(&mut self, name: &str) {
        let Some(connection) = self.database.connections.get(name) else {
            return;
        };
        let (entries, _) = self.entries_here(connection);
        let done = format!("{name} unbound from {}", entries.join(", "));
        self.edit_databases(
            DatabaseEdit::Unbind {
                name: name.to_owned(),
                entries,
            },
            done,
        );
    }

    /// Adds this project to the projects of connection `name`.
    pub(crate) fn bind_here(&mut self, name: &str) {
        let at = self.current_project_at();
        if at.root.to_str().is_none() {
            self.set_message("this project's path is not UTF-8; databases.toml cannot name it");
            return;
        }
        let entry = self.project_label(&at);
        let done = format!("{name} bound to {entry}");
        self.edit_databases(
            DatabaseEdit::Bind {
                name: name.to_owned(),
                entry,
            },
            done,
        );
    }

    /// Changes `databases.toml`; `done` is said once it is written.
    fn edit_databases(&mut self, edit: DatabaseEdit, done: String) {
        self.edit_databases_then(edit, done, AfterEdit::Nothing);
    }

    fn edit_databases_then(&mut self, edit: DatabaseEdit, done: String, after: AfterEdit) {
        self.database.next_edit += 1;
        let id = self.database.next_edit;
        self.database.edits.insert(
            id,
            PendingEdit {
                window: self.window.id,
                after,
            },
        );
        self.requests.push(Request::DatabaseEdit { id, edit, done });
    }

    /// Change `id` to `databases.toml` was written and the file read as
    /// `databases`, or not, as `message` says.
    pub fn database_edited(&mut self, id: u64, databases: Option<Databases>, message: String) {
        let pending = self.database.edits.remove(&id);
        let written = databases.is_some();
        if let Some(databases) = databases {
            self.set_databases(databases);
        }
        let Some(PendingEdit { window, after }) = pending else {
            self.set_message(message);
            return;
        };
        match after {
            AfterEdit::CloseForm { forget } => {
                self.in_window(window, |editor| {
                    let Some(form) = &mut editor.window.form else {
                        return;
                    };
                    if !form.saving {
                        return;
                    }
                    if !written {
                        form.saving = false;
                        return;
                    }
                    editor.end_form_test();
                    editor.window.form = None;
                    let open = editor.window.picker.as_ref().is_some_and(|picker| {
                        matches!(picker.kind(), PickerKind::ConnectionForm { .. })
                    });
                    if open {
                        editor.close_picker();
                    }
                    if let Some((name, item)) = forget {
                        let label = format!("forget the old password of {name}? y/n");
                        editor.open_prompt(Prompt::new(PromptKind::ForgetPassword(item), label));
                    }
                });
            }
            AfterEdit::Removed { name, password } if written => {
                self.close_sessions_of(&name);
                let shared = password.as_ref().is_some_and(|password| {
                    self.database
                        .connections
                        .iter()
                        .filter_map(identity)
                        .any(|other| same_account(&other, password))
                });
                if let Some(password) = password.filter(|_| !shared) {
                    self.forget_password(password);
                }
            }
            AfterEdit::Nothing | AfterEdit::Removed { .. } => {}
        }
        self.say_in(window, message);
    }

    /// Closes every session of connection `name`, rolling back what it
    /// did not commit.
    fn close_sessions_of(&mut self, name: &str) {
        let ids: Vec<SessionId> = self
            .database
            .sessions
            .iter()
            .filter(|session| session.connection.as_deref() == Some(name))
            .map(|session| session.id)
            .collect();
        for id in ids {
            self.database
                .end_session(id, &format!("{name} was removed"));
            self.database_questions_end(Some(id));
            self.requests.push(Request::DatabaseClose { session: id });
        }
    }

    /// A connection chosen in a connections picker, for its pick.
    pub(crate) fn connection_chosen(&mut self, kind: &PickerKind, name: &str) {
        self.close_picker();
        match kind {
            PickerKind::Connections {
                pick: ConnectionPick::Edit,
                ..
            } => self.edit_connection(name),
            PickerKind::Connections {
                pick: ConnectionPick::Remove,
                ..
            } => self.ask_to_remove(name),
            _ => self.connection_picked(name),
        }
    }

    /// `ret` on the row that adds a connection or on a form's field.
    pub(crate) fn form_target(&mut self, target: &Target) {
        match *target {
            Target::NewConnection => {
                self.close_picker();
                self.add_connection();
            }
            Target::FormField(field) => self.change_field(field),
            _ => {}
        }
    }

    /// The connections picker's and the form's actions that act on no
    /// row; whether `id` was one.
    pub(crate) fn connections_action(&mut self, id: ActionId, kind: &PickerKind) -> bool {
        match (id, kind) {
            (ActionId::AllConnections, PickerKind::Connections { all, pick }) => {
                let kind = PickerKind::Connections {
                    all: !*all,
                    pick: *pick,
                };
                if let Some(picker) = &mut self.window.picker {
                    picker.set_kind(kind);
                }
                self.rebuild_picker();
            }
            (ActionId::AddConnection, _) => {
                self.close_picker();
                self.add_connection();
            }
            (ActionId::SaveConnection, _) => self.save_form(),
            (ActionId::GivePassword, _) => self.ask_form_password(),
            (ActionId::TestConnection, _) => self.test_form(),
            (ActionId::FillFromUrl, _) => self.ask_form_url(),
            (ActionId::FillFromEnv, _) => self.fill_form_from_env(),
            _ => return false,
        }
        true
    }

    /// `database_add`, `A-n`: the form of a new connection, bound to
    /// this project and named after it.
    pub(crate) fn add_connection(&mut self) {
        if self.window.mode == Mode::Insert {
            return;
        }
        let at = self.current_project_at();
        let project = self.project_name();
        let projects = project.is_some().then(|| vec![self.project_label(&at)]);
        let name = form::free_name(
            project.as_deref().unwrap_or("db"),
            &self.database.connections,
        );
        self.window.form = Some(Form::new(name, projects));
        self.show_form();
    }

    /// The form of connection `name`.
    pub(crate) fn edit_connection(&mut self, name: &str) {
        if self.window.mode == Mode::Insert {
            return;
        }
        let Some(connection) = self.database.connections.get(name) else {
            self.set_message(format!("databases.toml has no connection {name}"));
            return;
        };
        self.window.form = Some(Form::of(connection));
        self.show_form();
        self.ask_kept();
    }

    /// Opens the picker of the form again, at the field it was left on.
    pub(crate) fn show_form(&mut self) {
        let Some(form) = &self.window.form else {
            return;
        };
        let kind = PickerKind::ConnectionForm {
            title: form.title(),
        };
        let field = form.field;
        let rows = self.form_items();
        if self.open_picker(kind, rows, false).is_some()
            && let Some(picker) = &mut self.window.picker
        {
            picker.restore(Some(Target::FormField(field)), Vec::new());
        }
    }

    /// The form's rows, each field's problem with it.
    pub(crate) fn form_items(&self) -> picker::Items {
        let Some(form) = &self.window.form else {
            return picker::Items::default();
        };
        let problems = form
            .check(&self.database.connections)
            .err()
            .unwrap_or_default();
        form.items(&problems)
    }

    /// `ret` on a field: a choice steps, any other asks for its value.
    pub(crate) fn change_field(&mut self, field: ConnectionField) {
        let Some(form) = &mut self.window.form else {
            return;
        };
        if form.saving {
            let message = format!("{} is being saved", form.name());
            self.set_message(message);
            return;
        }
        if form.step(field) {
            return;
        }
        form.field = field;
        let input = form.input(field);
        let prompt = Prompt::with_input(PromptKind::FormField(field), Form::label(field), input);
        self.open_prompt(prompt);
        if field == ConnectionField::Ssh {
            self.read_ssh_hosts();
        }
    }

    /// The value typed for `field`; the form comes back.
    pub(crate) fn accept_field(&mut self, field: ConnectionField, line: &str) {
        if let Some(form) = &mut self.window.form {
            form.set(field, line);
        }
        self.show_form();
    }

    /// `esc` on the form: a changed one asks first.
    pub(crate) fn leave_form(&mut self) {
        let changed = self
            .window
            .form
            .as_ref()
            .is_some_and(|form| form.is_changed() && !form.saving);
        if changed {
            self.take_picker();
            self.open_prompt(Prompt::new(PromptKind::DiscardForm, "discard changes? y/n"));
            return;
        }
        self.end_form_test();
        self.window.form = None;
        self.close_picker();
    }

    /// `A-s` on the form: written into `databases.toml` when every value
    /// is good; the form closes once it is. A password given goes to the
    /// keyring first, asked about when the form does not keep it there.
    pub(crate) fn save_form(&mut self) {
        let Some(form) = &self.window.form else {
            return;
        };
        if form.saving {
            self.set_message(format!("{} is being saved", form.name()));
            return;
        }
        let connection = match form.check(&self.database.connections) {
            Ok(connection) => connection,
            Err(problems) => {
                self.set_message(not_saved(&problems));
                return;
            }
        };
        if let Some(original) = form.original()
            && !form.is_changed()
        {
            let message = format!("{original} is unchanged");
            self.end_form_test();
            self.window.form = None;
            self.close_picker();
            self.set_message(message);
            return;
        }
        if form.is_server()
            && let Some(password) = form.password().cloned()
        {
            if !form.keyring() {
                let label = format!(
                    "keep the password of {} in the keyring? y/n",
                    connection.name
                );
                self.take_picker();
                self.open_prompt(Prompt::new(PromptKind::KeepFormPassword, label));
                return;
            }
            if let Some(item) = identity(&connection) {
                self.store_then_save(item, password);
                return;
            }
        }
        self.write_form(true);
    }

    /// Writes the form's connection into `databases.toml`; `stored` is
    /// false when the keyring did not keep its password.
    pub(crate) fn write_form(&mut self, stored: bool) {
        let Some(form) = &self.window.form else {
            return;
        };
        let connection = match form.check(&self.database.connections) {
            Ok(connection) => connection,
            Err(problems) => {
                self.set_message(not_saved(&problems));
                return;
            }
        };
        let name = connection.name.clone();
        let forget = self.old_identity(form, &connection);
        let (edit, mut done) = match form.original() {
            None => (DatabaseEdit::Add(connection), format!("{name} added")),
            Some(original) => (
                DatabaseEdit::Change {
                    name: original.to_owned(),
                    connection,
                },
                format!("{name} saved"),
            ),
        };
        if !stored {
            done.push_str("; the keyring is not available, its password will be asked");
        }
        if let Some(form) = &mut self.window.form {
            form.saving = true;
        }
        self.edit_databases_then(edit, done, AfterEdit::CloseForm { forget });
    }

    /// The keyring item of the connection the form changes, when its
    /// identity changes and no other connection has it: its password is
    /// not moved, only offered to be forgotten.
    fn old_identity(&self, form: &Form, connection: &Connection) -> Option<(String, KeyringItem)> {
        let original = form.original()?;
        let old = self
            .database
            .connections
            .get(original)
            .filter(|old| matches!(&old.place, Place::Server(server) if server.keyring))
            .and_then(identity)?;
        let same = identity(connection).is_some_and(|new| same_account(&new, &old));
        let shared = self
            .database
            .connections
            .iter()
            .filter(|other| other.name != original)
            .filter_map(identity)
            .any(|other| same_account(&other, &old));
        (!same && !shared && form.kept != Some(false)).then(|| (connection.name.clone(), old))
    }

    /// A key in a question about a connection, a password or the form.
    pub(crate) fn connection_prompt_key(&mut self, kind: &PromptKind, press: &KeyPress) {
        if let PromptKind::FormSecret(which) = kind {
            self.form_secret_key(*which, press);
            return;
        }
        self.window.prompt = None;
        let yes = crate::editor::yes_key(press);
        match kind {
            PromptKind::KeepFormPassword => self.answer_keep_form_password(press),
            PromptKind::ForgetPassword(item) if yes => self.forget_password(item.clone()),
            PromptKind::BindOnly(name) if yes => self.bind_here(name),
            PromptKind::DiscardForm if yes => {
                self.end_form_test();
                self.window.form = None;
            }
            PromptKind::DiscardForm => self.show_form(),
            PromptKind::RemoveConnection { name, here } => self.answer_remove(name, *here, press),
            _ => {}
        }
    }

    /// Asks whether to remove connection `name`: from this project or
    /// everywhere when other projects have it too.
    pub(crate) fn ask_to_remove(&mut self, name: &str) {
        let Some(connection) = self.database.connections.get(name) else {
            self.set_message(format!("databases.toml has no connection {name}"));
            return;
        };
        let here = self.belongs(connection) == Belongs::Project
            && !self.entries_here(connection).1.is_empty();
        let label = if here {
            format!("remove {name} from this project or everywhere? p/e")
        } else {
            format!("remove {name}? y/n")
        };
        let kind = PromptKind::RemoveConnection {
            name: name.to_owned(),
            here,
        };
        self.open_prompt(Prompt::new(kind, label));
    }

    /// The answer to the remove question.
    pub(crate) fn answer_remove(&mut self, name: &str, here: bool, press: &KeyPress) {
        if here && pressed(press, 'p') {
            self.unbind_here(name);
        } else if (here && pressed(press, 'e')) || (!here && pressed(press, 'y')) {
            self.remove_connection(name);
        }
    }

    /// Removes connection `name` from `databases.toml`; once written its
    /// sessions close and its password goes.
    fn remove_connection(&mut self, name: &str) {
        let password = self
            .database
            .connections
            .get(name)
            .filter(
                |connection| matches!(&connection.place, Place::Server(server) if server.keyring),
            )
            .and_then(identity);
        self.edit_databases_then(
            DatabaseEdit::Remove {
                name: name.to_owned(),
            },
            format!("{name} removed"),
            AfterEdit::Removed {
                name: name.to_owned(),
                password,
            },
        );
    }

    /// The rows of the connections picker: the project's connections, then
    /// the shared ones, each in file order; with `all` the others after
    /// them, every row with the projects it belongs to.
    pub(crate) fn connection_items(&self, all: bool) -> picker::Items {
        let mut listed: Vec<(Belongs, &Connection)> = self
            .database
            .connections
            .iter()
            .map(|connection| (self.belongs(connection), connection))
            .filter(|(belongs, _)| all || *belongs != Belongs::Other)
            .collect();
        listed.sort_by_key(|(belongs, _)| *belongs);
        listed
            .into_iter()
            .map(|(_, connection)| {
                let state = self
                    .database
                    .of_connection(&connection.name)
                    .map_or("", |session| link_name(session.link));
                let mut cells = vec![
                    picker::Cell::matched(shown_name(&connection.name, &connection.place)),
                    picker::Cell::new(connection.place.engine(), CellStyle::Dim, true),
                    picker::Cell::new(one_line(&place_of(connection)), CellStyle::Dim, true),
                    picker::Cell::new(state, CellStyle::Dim, false),
                ];
                if all {
                    let projects = projects_of(connection);
                    cells.push(picker::Cell::new(one_line(&projects), CellStyle::Dim, true));
                }
                Item::new(cells, Target::Connection(connection.name.clone()))
            })
            .collect()
    }

    /// A connection chosen in the picker, for what it was opened for.
    pub(crate) fn connection_picked(&mut self, name: &str) {
        use crate::database_console::Picking;
        let picking = self
            .database
            .console
            .picking
            .take()
            .filter(|(window, _)| *window == self.window.id)
            .map_or(Picking::Connect, |(_, picking)| picking);
        match picking {
            Picking::Connect => self.connect(name),
            Picking::Console => self.open_console(name),
            Picking::Attach(document) => self.attach(document, name),
        }
    }

    /// A connection chosen to connect to: opened, or made the one
    /// statements run in when it is open.
    pub(crate) fn connect(&mut self, name: &str) {
        if let Some(at) = self.database.sessions.iter().position(|session| {
            session.connection.as_deref() == Some(name)
                && session.owner.is_none()
                && session.purpose == Purpose::User
        }) {
            let session = self.database.sessions.remove(at);
            let message = match session.link {
                Link::Lost => format!("{name} is disconnected; its next statement connects"),
                _ => format!("statements run in {name}"),
            };
            self.database.sessions.push(session);
            self.set_message(message);
            return;
        }
        let Some(connection) = self.database.connections.get(name).cloned() else {
            self.set_message(format!("databases.toml has no connection {name}"));
            return;
        };
        self.open_session(&connection, None);
    }

    /// A session of `connection`, owned by `owner`, asked to open.
    pub(crate) fn open_session(
        &mut self,
        connection: &Connection,
        owner: Option<DocumentId>,
    ) -> SessionId {
        self.open_session_for(connection, owner, Purpose::User, access_of(connection))
    }

    /// A session of `connection` for `purpose`, asked to open.
    pub(crate) fn open_session_for(
        &mut self,
        connection: &Connection,
        owner: Option<DocumentId>,
        purpose: Purpose,
        access: Access,
    ) -> SessionId {
        let session = self.database.add_session(NewSession {
            name: connection.name.clone(),
            window: self.window.id,
            connection: Some(connection.name.clone()),
            owner,
            access,
            dialect: dialect_of(connection),
            purpose,
        });
        self.requests.push(Request::DatabaseConnect {
            session,
            connection: connection.clone(),
        });
        session
    }

    /// The segment the status line shows for the session of the result
    /// or bound document `document`, and whether it is shown as an
    /// error: lost, or in a failed transaction.
    #[must_use]
    pub fn database_status(&self, document: DocumentId) -> Option<(String, bool)> {
        let binding = self.database.console.bindings.get(&document);
        let session = match binding {
            Some(binding) => binding.session,
            None => Some(
                self.database
                    .runs
                    .get(&self.database.run_of(document)?)?
                    .session,
            ),
        };
        let Some(session) = session.and_then(|id| self.database.session(id)) else {
            return binding.map(|binding| (binding.connection.name.clone(), false));
        };
        let changed = session.place.is_some()
            && session.connection.is_some()
            && session
                .connection
                .as_deref()
                .and_then(|name| self.database.connections.get(name))
                .map(|connection| &connection.place)
                != session.place.as_ref();
        let shown = match &session.place {
            Some(place) => shown_name(&session.name, place),
            None => session.name.clone(),
        };
        let name = &if changed {
            format!("{shown} (changed)")
        } else {
            shown
        };
        Some(match session.link {
            Link::Connecting { .. } => (format!("connecting to {name}…"), false),
            Link::Lost => (format!("{name} disconnected"), true),
            Link::Up if session.access.read_only => (format!("{name} RO"), false),
            Link::Up => match (session.transaction, session.access.commit) {
                (Transaction::Open, _) => (format!("{name}: transaction open"), false),
                (Transaction::Failed, _) => (format!("{name}: transaction failed"), true),
                (Transaction::Idle, Commit::Auto) => (format!("{name}: auto"), false),
                (Transaction::Idle, Commit::Manual) => (name.clone(), false),
            },
        })
    }

    /// `database_statement`: asks for the statement, run in the focused
    /// console's session, else the one opened last.
    fn database_statement_prompt(&mut self) {
        let document = self.focused_view().document;
        if self.binding_of(document).is_some() {
            self.console_session(document);
        }
        let Some(session) = self
            .database
            .session_for(document)
            .and_then(|id| self.database.session(id))
        else {
            self.set_message(NOT_OPEN);
            return;
        };
        let label = format!("{}: ", session.name);
        let kind = PromptKind::Statement(session.id);
        self.open_prompt(Prompt::new(kind, label));
    }

    /// The statement prompt's line: run in `session` after the questions
    /// its dangers ask.
    pub(crate) fn accept_statement(&mut self, session: SessionId, line: &str) {
        let sql = line.trim();
        if sql.is_empty() {
            return;
        }
        prompt::remember(&mut self.database.statements, sql);
        if self.database.session(session).is_none() {
            self.set_message("the connection is closed");
            return;
        }
        self.ask_and_run(
            crate::database_console::RunIn::Session(session),
            vec![crate::database_console::Piece {
                sql: sql.to_owned(),
                mark: None,
            }],
        );
    }

    /// Runs `sql` in `session` as a statement of its own.
    pub(crate) fn run_in_session(&mut self, session: SessionId, sql: String, kind: RunKind) {
        let Some(open) = self.database.session(session) else {
            self.set_message("the connection is closed");
            return;
        };
        let from = (self.window.focused, self.focused_view().document);
        let run = Run {
            kind,
            ..Run::new(open, from, sql.clone())
        };
        self.database.next_run += 1;
        let id = RunId(self.database.next_run);
        self.database.runs.insert(id, run);
        self.requests.push(Request::DatabaseRun {
            session,
            run: id,
            sql: Sql(sql),
        });
    }

    /// The lines typed before in the open database prompt, oldest first.
    pub(crate) fn database_prompt_history(&self) -> Option<VecDeque<String>> {
        match self.window.prompt.as_ref()?.kind() {
            PromptKind::DatabaseFile => Some(
                self.pickers
                    .history
                    .get(FILE_HISTORY)
                    .cloned()
                    .unwrap_or_default(),
            ),
            PromptKind::Statement(_) => Some(self.database.statements.clone()),
            _ => None,
        }
    }

    /// The run of the focused result.
    fn focused_run(&self) -> Option<RunId> {
        self.database.run_of(self.focused_view().document)
    }

    /// `database_more`: the focused result's next `count` pages, else the
    /// newest result's.
    fn read_more(&mut self, count: usize) {
        let newest = || {
            let shown = |run: &&Run| run.document.is_some();
            let mut runs = self.database.runs.iter().rev();
            runs.find(|(_, run)| shown(run)).map(|(&id, _)| id)
        };
        let Some(id) = self.focused_run().or_else(newest) else {
            self.set_message("no result is open");
            return;
        };
        let Some(run) = self.database.runs.get_mut(&id) else {
            return;
        };
        let message = match &run.state {
            State::Waiting => {
                run.state = State::Reading;
                run.pages = count.saturating_sub(1);
                self.requests.push(Request::DatabaseMore { run: id });
                return;
            }
            State::Reading => "reading rows".to_owned(),
            State::Done => "no more rows".to_owned(),
            State::Closed(reason) => reason.clone(),
        };
        self.set_message(message);
    }

    /// `database_cancel`: the run of the focused console, its waiting
    /// statements dropped, or of the focused result, else the newest one
    /// that is busy.
    fn cancel_statement(&mut self) {
        if let Some(run) = self.export_to_cancel(true) {
            self.requests.push(Request::DatabaseCancel { run });
            return;
        }
        let document = self.focused_view().document;
        if let Some(binding) = self.database.console.bindings.get_mut(&document) {
            let dropped = std::mem::take(&mut binding.queue).len();
            let out = self
                .database
                .runs
                .iter()
                .rev()
                .find(|(_, run)| run.console == Some(document) && run.state.is_open())
                .map(|(&id, _)| id);
            match out {
                Some(run) => self.requests.push(Request::DatabaseCancel { run }),
                None if dropped > 0 => self.set_message("the statements left were dropped"),
                None => self.nothing_to_cancel(),
            }
            return;
        }
        let runs = &self.database.runs;
        let focused = self
            .focused_run()
            .filter(|id| runs.get(id).is_some_and(|run| run.state.is_open()));
        let busy = || {
            let mut runs = runs.iter().rev();
            runs.find(|(_, run)| run.state == State::Reading)
                .map(|(&id, _)| id)
        };
        match focused.or_else(busy) {
            Some(run) => self.requests.push(Request::DatabaseCancel { run }),
            None => self.nothing_to_cancel(),
        }
    }

    /// No statement runs: the newest export of the window stops, if any.
    fn nothing_to_cancel(&mut self) {
        match self.export_to_cancel(false) {
            Some(run) => self.requests.push(Request::DatabaseCancel { run }),
            None => self.set_message("no statement is running"),
        }
    }

    /// `database_disconnect`: the session of the focused console or
    /// result, else the one opened last; one with an open transaction
    /// asks first.
    fn disconnect(&mut self) {
        let document = self.focused_view().document;
        let owned = self
            .database
            .console
            .bindings
            .get(&document)
            .and_then(|binding| binding.session);
        let of_result = || {
            self.focused_run()
                .and_then(|id| self.database.runs.get(&id))
                .map(|run| run.session)
        };
        let last = || {
            self.database
                .sessions
                .iter()
                .rev()
                .find(|session| session.purpose == Purpose::User)
                .map(|session| session.id)
        };
        let Some(id) = owned
            .or_else(of_result)
            .filter(|&id| self.database.session(id).is_some())
            .or_else(last)
        else {
            self.set_message(NOT_OPEN);
            return;
        };
        if !self.ask_to_roll_back(&[id], RollbackThen::Disconnect(id)) {
            self.disconnect_now(id);
        }
    }

    /// Closes the session, rolling back what it did not commit.
    pub(crate) fn disconnect_now(&mut self, id: SessionId) {
        let Some(name) = self.database.session(id).map(|s| s.name.clone()) else {
            return;
        };
        let message = format!("disconnected from {name}");
        self.database.end_session(id, &message);
        self.database_questions_end(Some(id));
        self.requests.push(Request::DatabaseClose { session: id });
        self.set_message(message);
    }

    /// `database_restart`.
    fn restart_database(&mut self) {
        self.exports_ended("the database helper was stopped");
        self.database.end_all("the database helper was stopped");
        self.tree_reset();
        self.database_questions_end(None);
        self.database.passwords_for = None;
        self.requests.push(Request::DatabaseRestart);
        self.set_message("connections closed; database_open starts the helper again");
    }

    /// Every connection closes as the project is left.
    pub(crate) fn leave_databases(&mut self) {
        self.window.form = None;
        self.exports_ended("the project was left");
        for session in self.database.end_all("the project was left") {
            self.requests.push(Request::DatabaseClose {
                session: session.id,
            });
        }
        self.database_questions_end(None);
        self.database.runs.clear();
        self.database.listing = None;
        self.database.passwords_for = None;
        self.tree_reset();
    }

    /// The helper ended: every connection and run ends with `message`.
    pub fn database_ended(&mut self, message: &str) {
        self.keyring_ended();
        self.exports_ended(message);
        self.database.end_all(message);
        self.tree_reset();
        self.database_questions_end(None);
        self.database.passwords_for = None;
        self.set_message(message);
        self.open_offer();
    }

    /// `document` closed: its run needs no more pages; a console's
    /// session closes, its transaction rolled back.
    pub(crate) fn database_result_closed(&mut self, document: DocumentId) {
        self.console_closed(document);
        self.database.grids.remove(&document);
        if let Some(id) = self.database.run_of(document)
            && let Some(run) = self.database.runs.remove(&id)
        {
            if run.state.is_open() {
                self.requests.push(Request::DatabaseCloseRun { run: id });
            }
            self.close_rows_session(run.session);
        }
    }

    /// A message of the helper. What it says of a connection or run that
    /// is gone is dropped.
    pub fn database_message(&mut self, message: FromHelper) {
        if let Some(message) = self.completion_message(message) {
            self.helper_message(message);
        }
    }

    fn helper_message(&mut self, message: FromHelper) {
        if self.test_message(&message)
            || self.tree_message(&message)
            || self.export_message(&message)
        {
            return;
        }
        match message {
            FromHelper::Hello { .. }
            | FromHelper::Schema { .. }
            | FromHelper::Definition { .. }
            | FromHelper::Names { .. }
            | FromHelper::Catalog { .. }
            | FromHelper::ContainerPassword { .. }
            | FromHelper::Exporting { .. }
            | FromHelper::Exported { .. } => {}
            FromHelper::Opened { session, server } => self.session_opened(session, &server),
            FromHelper::Lost { session, reason } => self.session_lost(session, &reason),
            FromHelper::State {
                session,
                transaction,
                commit,
            } => {
                if let Some(open) = self.database.session_mut(session) {
                    open.transaction = transaction;
                    open.access.commit = commit;
                }
            }
            FromHelper::Connecting { session } => {
                if let Some(open) = self.database.session_mut(session) {
                    open.link = Link::Connecting { again: true };
                }
            }
            FromHelper::Notice { session, text } => self.session_notice(session, &text),
            FromHelper::Failed {
                of: Of::Session(session),
                error,
            } => {
                let text = error_text(&error);
                self.session_ended(session, &text, |name| format!("cannot open {name}: {text}"));
            }
            FromHelper::SessionClosed { session, reason } => {
                let reason = one_line(&reason);
                self.session_ended(session, &reason, |name| format!("{name}: {reason}"));
            }
            FromHelper::Columns { run, columns } => {
                if let Some(run) = self.database.runs.get_mut(&run) {
                    run.columns = Some(columns);
                }
            }
            FromHelper::Rows { run, rows, more } => self.take_rows(run, rows, more),
            FromHelper::Done {
                run,
                affected,
                elapsed_us,
            } => self.run_done(run, affected, elapsed_us),
            FromHelper::Cancelled { run } => {
                self.console_stopped(run, None);
                self.run_ended(run, "the statement was cancelled");
            }
            FromHelper::Failed {
                of: Of::Run(run),
                error,
            } => {
                self.console_stopped(run, Some(&error));
                self.run_ended(run, &error_text(&error));
            }
            FromHelper::RunClosed { run, reason } => {
                if let Some(run) = self.database.runs.get_mut(&run) {
                    run.state = State::Closed(one_line(&reason));
                    run.to_end = false;
                }
            }
            FromHelper::Secret {
                ask,
                session,
                prompt,
            } => {
                if self.database.session(session).is_some() {
                    self.database_ask(session, ask, one_line(&prompt));
                }
            }
            FromHelper::Keep { ask, session } => {
                if let Some(open) = self.database.session(session) {
                    let label = format!("keep the password of {} in the keyring? y/n", open.name);
                    self.database_ask_to_keep(session, ask, label);
                }
            }
            FromHelper::Passwords { items } => self.pick_password(items),
            FromHelper::Forgotten { item } => {
                self.set_message(format!("forgot the password of {}", connection(&item)));
            }
            FromHelper::KeyringFailed { error } => {
                self.database.passwords_for = None;
                self.set_message(error_text(&error));
            }
            FromHelper::Stored { item, error } => self.stored(&item, error.is_none()),
            FromHelper::Has { item, kept } => self.kept_answered(&item, kept),
        }
    }

    /// The session is gone for `reason`; `said` of its name is said in
    /// its window.
    fn session_ended(
        &mut self,
        session: SessionId,
        reason: &str,
        said: impl FnOnce(&str) -> String,
    ) {
        self.tree_session_ended(session, reason);
        if let Some(open) = self.database.end_session(session, reason) {
            self.database_questions_end(Some(session));
            self.say_in(open.window, said(&open.name));
            self.open_offer();
        }
    }

    fn session_opened(&mut self, session: SessionId, server: &str) {
        let text = |name: &str, link| match link {
            Link::Connecting { again: true } => format!("connected again to {name}"),
            _ => format!("opened {name}, {}", one_line(server)),
        };
        if let Some(open) = self.database.session_mut(session) {
            open.transaction = Transaction::Idle;
        }
        let again = self.database.session(session).and_then(|open| {
            (open.link == Link::Connecting { again: true })
                .then(|| open.connection_name().map(str::to_owned))
                .flatten()
        });
        if let Some(connection) = again {
            self.reload_completion(&connection);
        }
        self.link_to(session, Link::Up, text);
    }

    /// What the server said, in the message and the log.
    fn session_notice(&mut self, session: SessionId, text: &str) {
        if let Some(open) = self.database.session(session) {
            let text = format!("{}: {}", open.name, one_line(text));
            let window = open.window;
            self.log_database(&text);
            self.say_in(window, text);
        }
    }

    /// The session lost its server, and with it any transaction.
    fn session_lost(&mut self, session: SessionId, reason: &str) {
        let rolled_back = self.database.session_mut(session).is_some_and(|open| {
            let was = open.transaction != Transaction::Idle;
            open.transaction = Transaction::Idle;
            was
        });
        let text = |name: &str, _| {
            let reason = one_line(reason);
            if rolled_back {
                format!("{name} was lost; its transaction was rolled back: {reason}")
            } else {
                format!("{name} disconnected: {reason}; the next statement connects again")
            }
        };
        self.link_to(session, Link::Lost, text);
    }

    /// The session is now `link`; `text` of its name and former link is
    /// said in its window.
    fn link_to(&mut self, id: SessionId, link: Link, text: impl FnOnce(&str, Link) -> String) {
        if let Some(session) = self.database.session_mut(id) {
            let text = text(&session.name, session.link);
            session.link = link;
            let window = session.window;
            self.say_in(window, text);
        }
    }

    /// `database_forget_password`: asks the helper for the passwords.
    fn forget_password_picker(&mut self) {
        self.database.passwords_for = Some(self.window.id);
        self.requests.push(Request::DatabasePasswords);
    }

    /// The picker of the passwords in the keyring.
    fn pick_password(&mut self, items: Vec<KeyringItem>) {
        let Some(window) = self.database.passwords_for.take() else {
            return;
        };
        if items.is_empty() {
            self.say_in(window, "the keyring has no database password".to_owned());
            return;
        }
        let rows: picker::Items = items
            .into_iter()
            .map(|item| {
                let mut place = format!("{}@{}:{}", item.user, item.host, item.port);
                if !item.ssh.is_empty() {
                    write!(place, " through {}", item.ssh).ok();
                }
                Item::new(
                    [
                        picker::Cell::matched(one_line(connection(&item))),
                        picker::Cell::new(one_line(&item.engine), CellStyle::Dim, true),
                        picker::Cell::new(one_line(&place), CellStyle::Dim, true),
                    ],
                    Target::Password(item),
                )
            })
            .collect();
        self.in_window(window, |editor| {
            editor.open_picker(PickerKind::Passwords, rows, false);
        });
    }

    /// A password chosen in the picker.
    pub(crate) fn ask_to_forget(&mut self, item: KeyringItem) {
        let label = format!("forget the password of {}? y/n", connection(&item));
        self.open_prompt(Prompt::new(PromptKind::ForgetPassword(item), label));
    }

    pub(crate) fn forget_password(&mut self, item: KeyringItem) {
        self.requests.push(Request::DatabaseForget { item });
    }

    /// A message in the window, or the active one once that is closed.
    pub(crate) fn say_in(&mut self, window: WindowId, text: String) {
        if self
            .in_window(window, |editor| editor.set_message(text.clone()))
            .is_none()
        {
            self.set_message(text);
        }
    }

    fn run_ended(&mut self, id: RunId, reason: &str) {
        let Some(run) = self.database.runs.get_mut(&id) else {
            return;
        };
        let window = run.window;
        run.to_end = false;
        if run.document.is_some() {
            run.state = State::Closed(reason.to_owned());
        } else {
            let session = run.session;
            self.database.runs.remove(&id);
            self.close_rows_session(session);
        }
        self.say_in(window, reason.to_owned());
    }

    fn run_done(&mut self, id: RunId, affected: Option<u64>, elapsed_us: u64) {
        let Some(run) = self.database.runs.get_mut(&id) else {
            return;
        };
        let window = run.window;
        run.to_end = false;
        if matches!(run.state, State::Closed(_)) {
            self.console_continue(id);
            return;
        }
        let text = if run.document.is_some() {
            run.state = State::Done;
            format!(
                "{} in {}",
                counted(run.rows as u64, "row"),
                elapsed(elapsed_us)
            )
        } else {
            let session = run.session;
            let dialect = self
                .database
                .session(session)
                .map_or(Dialect::Postgres, |session| session.dialect);
            let Some(run) = self.database.runs.get(&id) else {
                return;
            };
            match run.kind {
                RunKind::Commit => format!("{}: committed", run.name),
                RunKind::Rollback => format!("{}: rolled back", run.name),
                RunKind::Statement => crate::database_console::done_text(
                    &run.sql,
                    dialect,
                    affected,
                    &elapsed(elapsed_us),
                ),
            }
        };
        if let Some(run) = self.database.runs.get(&id)
            && run.kind == RunKind::Statement
        {
            let (session, sql) = (run.session, run.sql.clone());
            self.tree_statement_ran(session, &sql);
        }
        self.console_continue(id);
        if let Some(run) = self.database.remove_run_without_document(id) {
            self.close_rows_session(run.session);
        }
        self.say_in(window, text);
    }

    /// A page of a result: the first one opens its grid. Rows past the
    /// cap are dropped and the run closed.
    fn take_rows(&mut self, id: RunId, rows: Vec<Vec<Cell>>, more: bool) {
        let Some(run) = self.database.runs.get_mut(&id) else {
            return;
        };
        if !run.state.is_open() {
            return;
        }
        let (window, from) = (run.window, run.from);
        if let Some(document) = run.document {
            let Some(grid) = self.database.grids.get_mut(&document) else {
                return;
            };
            let offered = grid.len() + rows.len();
            let (text, capped) = grid.append(rows);
            let count = grid.len();
            let capped = capped && (more || count < offered);
            let last = self.last_grid_line(document);
            if let Some(doc) = self.documents.get_mut(&document)
                && !text.is_empty()
            {
                doc.append_generated(&text);
            }
            self.follow_grid_end(document, last);
            self.paged(id, count, more, capped);
            return;
        }
        let columns = run.columns.take().unwrap_or_default();
        let offered = rows.len();
        let (grid, text, capped) = Grid::new(columns, rows, &run.sql);
        let capped = capped && (more || grid.len() < offered);
        let name = format!("result: {}", run.name);
        let document = self.open_document(Rope::from(text.as_str()), None);
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.read_only = Some(ReadOnly::Generated);
            doc.generated = Some(name);
        }
        let count = grid.len();
        self.database.grids.insert(document, grid);
        let console = self.database.runs.get_mut(&id).and_then(|run| {
            run.document = Some(document);
            run.console
        });
        self.paged(id, count, more, capped);
        match console {
            Some(console) => self.show_console_result(console, document, window),
            None => {
                self.in_window(window, |editor| editor.show_result(document, from));
            }
        }
        self.console_continue(id);
    }

    /// A page was taken: the next one asked for when wanted, the run
    /// closed when `capped`, the cap reached with rows left.
    fn paged(&mut self, id: RunId, count: usize, more: bool, capped: bool) {
        let Some(run) = self.database.runs.get_mut(&id) else {
            return;
        };
        run.rows = count;
        let window = run.window;
        if capped {
            let text = format!(
                "stopped at {} rows; export reads them all",
                thousands(count)
            );
            run.state = State::Closed(text.clone());
            run.to_end = false;
            self.requests.push(Request::DatabaseCloseRun { run: id });
            self.say_in(window, text);
            return;
        }
        if !more {
            return;
        }
        if run.pages > 0 || run.to_end {
            run.pages = run.pages.saturating_sub(1);
            self.requests.push(Request::DatabaseMore { run: id });
        } else {
            run.state = State::Waiting;
        }
    }

    /// The last line of the grid `document`.
    fn last_grid_line(&self, document: DocumentId) -> usize {
        self.documents
            .get(&document)
            .map_or(0, |doc| doc.rope.len_lines().saturating_sub(1))
    }

    /// While the run reads to the end, cursors that were on `last`, the
    /// former last line, go to the new last line, keeping their cell.
    fn follow_grid_end(&mut self, document: DocumentId, last: usize) {
        let following = self
            .database
            .run_of(document)
            .and_then(|id| self.database.runs.get(&id))
            .is_some_and(|run| run.to_end);
        let new_last = self.last_grid_line(document);
        if !following || new_last == last {
            return;
        }
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let text = doc.rope.slice(..);
        let moved: Vec<(ViewId, usize)> = self
            .views
            .iter()
            .filter(|(_, view)| view.document == document)
            .filter_map(|(&id, view)| {
                let pos = cursor_position(text, view.selection.primary());
                (text.char_to_line(pos) == last).then(|| (id, pos - text.line_to_char(last)))
            })
            .collect();
        for (view, column) in moved {
            self.put_grid_cursor(view, document, new_last, column);
        }
    }

    /// Puts the view's cursor on `line` at char `column` of its cell
    /// layout, kept inside the line.
    fn put_grid_cursor(&mut self, view: ViewId, document: DocumentId, line: usize, column: usize) {
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let text = doc.rope.slice(..);
        let start = text.line_to_char(line);
        let len = querion_core::position::line_content_len(text, line).unwrap_or_default();
        let pos = start + column.min(len.saturating_sub(1));
        let range = crate::cursor::place(text, pos, self.window.mode);
        if let Some(v) = self.views.get_mut(&view) {
            v.selection = Selection::single(range.anchor, range.head);
            v.sticky = None;
        }
        self.scroll_to_cursor(view);
    }

    /// The name of the connection the result `document` was read from.
    pub(crate) fn result_session(&self, document: DocumentId) -> Option<String> {
        let id = self.database.run_of(document)?;
        Some(self.database.runs.get(&id)?.name.clone())
    }

    /// The row count the status line shows for the grid `document`:
    /// `1 200+ rows` while more can be read.
    #[must_use]
    pub fn grid_rows_label(&self, document: DocumentId) -> Option<String> {
        let grid = self.database.grids.get(&document)?;
        let count = thousands(grid.len());
        let s = if grid.len() == 1 { "" } else { "s" };
        let run = self
            .database
            .run_of(document)
            .and_then(|id| self.database.runs.get(&id));
        Some(match run.map(|run| &run.state) {
            Some(State::Reading | State::Waiting) => format!("{count}+ rows"),
            Some(State::Closed(_)) => format!("{count} row{s}; more rows were not read"),
            Some(State::Done) | None => format!("{count} row{s}"),
        })
    }

    /// After `name` ran in the focused grid: going to its last row reads
    /// on to the end of the result.
    pub(crate) fn grid_moved(&mut self, name: &str) {
        if !matches!(name, "goto_last_line" | "goto_line") {
            return;
        }
        let document = self.focused_view().document;
        let Some(doc) = self.documents.get(&document) else {
            return;
        };
        let text = doc.rope.slice(..);
        let line = text.char_to_line(cursor_position(
            text,
            self.focused_view().selection.primary(),
        ));
        if line + 1 < text.len_lines() {
            return;
        }
        let Some(id) = self.database.run_of(document) else {
            return;
        };
        let Some(run) = self.database.runs.get_mut(&id) else {
            return;
        };
        match run.state {
            State::Waiting => {
                run.to_end = true;
                run.state = State::Reading;
                self.requests.push(Request::DatabaseMore { run: id });
                self.set_message("reading to the end; esc stops");
            }
            State::Reading => {
                run.to_end = true;
                self.set_message("reading to the end; esc stops");
            }
            State::Done | State::Closed(_) => {}
        }
    }

    /// `Esc` stops reading the focused grid to its end.
    pub(crate) fn grid_key(&mut self, press: &KeyPress) -> Option<Result<(), EditorError>> {
        let esc = press.key
            == querion_config::Key::new(
                querion_config::KeyCode::Esc,
                querion_config::Modifiers::NONE,
            );
        if !esc {
            return None;
        }
        let id = self.focused_run()?;
        let run = self.database.runs.get_mut(&id)?;
        if !run.to_end {
            return None;
        }
        run.to_end = false;
        self.set_message("stopped reading");
        Some(Ok(()))
    }

    /// Asks for the next page of a grid when a view on it comes within
    /// `GRID_AHEAD` rows of its end.
    pub(crate) fn queue_grid_more(&mut self) {
        let mut asked = Vec::new();
        for (&id, run) in &self.database.runs {
            if run.state != State::Waiting {
                continue;
            }
            let Some(document) = run.document else {
                continue;
            };
            let (Some(doc), Some(grid)) = (
                self.documents.get(&document),
                self.database.grids.get(&document),
            ) else {
                continue;
            };
            let text = doc.rope.slice(..);
            let near = self
                .views
                .values()
                .filter(|view| view.document == document)
                .any(|view| {
                    let cursor = text.char_to_line(cursor_position(text, view.selection.primary()));
                    let bottom = view.top.line + view.height;
                    cursor.max(bottom) + GRID_AHEAD >= grid.len()
                });
            if near {
                asked.push(id);
            }
        }
        for id in asked {
            if let Some(run) = self.database.runs.get_mut(&id) {
                run.state = State::Reading;
            }
            self.requests.push(Request::DatabaseMore { run: id });
        }
    }

    /// Shows a result where it was asked for; typing or another document
    /// shown since keeps its place, the result being a tab.
    fn show_result(&mut self, document: DocumentId, from: (ViewId, DocumentId)) {
        let here = (self.window.focused, self.focused_view().document);
        let shows_result = self.database.run_of(here.1).is_some();
        if self.window.mode != Mode::Insert
            && here.0 == from.0
            && (here.1 == from.1 || shows_result)
        {
            self.show_document(document).ok();
        }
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

#[allow(clippy::unnecessary_wraps)]
fn database_open(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().database_open_prompt();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_connect(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().connect_picker();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_bind(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    match editor.tree_selected_connection() {
        Some(name) => editor.toggle_binding(&name),
        None => editor.bind_picker(),
    }
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_docker(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().docker_picker();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_docker_save(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().save_docker();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_add(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().add_connection();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_edit(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    match editor.tree_selected_connection() {
        Some(name) => editor.edit_connection(&name),
        None => editor.pick_connection(ConnectionPick::Edit),
    }
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_remove(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    match editor.tree_selected_connection() {
        Some(name) => editor.ask_to_remove(&name),
        None => editor.pick_connection(ConnectionPick::Remove),
    }
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_config(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.request(Request::DatabaseConfig);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_statement(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().database_statement_prompt();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_more(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let count = ctx.count();
    ctx.editor_mut().read_more(count);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_cancel(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().cancel_statement();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_disconnect(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().disconnect();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_restart(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().restart_database();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_forget_password(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().forget_password_picker();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_in_their_unit() {
        for (us, text) in [
            (0, "0 µs"),
            (999, "999 µs"),
            (1_000, "1 ms"),
            (999_999, "999 ms"),
            (1_000_000, "1.0 s"),
            (61_250_000, "61.2 s"),
        ] {
            assert_eq!(elapsed(us), text);
        }
    }

    #[test]
    fn errors_are_one_line_with_their_place() {
        let error = Error {
            detail: Some("a\nb".to_owned()),
            hint: Some("try".to_owned()),
            ..Error::new("near\n\"x\"").at("select x", 7)
        };
        assert_eq!(error_text(&error), "near \"x\" at char 8; a b; try");
    }

    #[test]
    fn typed_directories_start_at_home_the_root_or_here() {
        let (here, home) = (Path::new("/w"), Path::new("/home/u"));
        for (typed, dir) in [
            ("", "/w"),
            ("a/", "/w/a"),
            ("/a/", "/a"),
            ("~/a/", "/home/u/a"),
            ("~/", "/home/u"),
        ] {
            assert_eq!(
                typed_dir(typed, here, Some(home)).as_deref(),
                Some(Path::new(dir)),
                "{typed}"
            );
        }
        assert_eq!(typed_dir("~/", here, None), None);
    }
}
