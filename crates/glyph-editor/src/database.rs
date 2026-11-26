//! Databases: the connections the helper process holds, the statements
//! run in them and their results, shown as grids.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use glyph_config::{Connection, Databases, Place};
use glyph_core::{Rope, Selection};
use glyph_db_protocol::{Cell, Column, Error, FromHelper, KeyringItem, Of, RunId, SessionId, Sql};

use crate::command::{Command, Context, Scope};
use crate::cursor::cursor_position;
use crate::database_grid::{GRID_AHEAD, Grid, thousands};
use crate::document::{DocumentId, ReadOnly};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::explorer::{DirEntry, EntryKind};
use crate::input::KeyPress;
use crate::mode::Mode;
use crate::picker::{self, CellStyle, Item, PickerKind, Target};
use crate::prompt::{self, Prompt, PromptKind};
use crate::request::Request;
use crate::view::ViewId;
use crate::window::WindowId;

/// The picker history list the files opened go to.
const FILE_HISTORY: &str = "database";
const NOT_OPEN: &str = "no database is open; database_open opens one";

pub(crate) const BUILTIN: [Command; 9] = [
    Command {
        name: "database_open",
        doc: "Open a SQLite file, read-only.",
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
        name: "database_config",
        doc: "Open databases.toml, made with a commented example when missing.",
        run: database_config,
        scope: Scope::Global,
    },
    Command {
        name: "database_statement",
        doc: "Run one SQL statement on the database opened last.",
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
        doc: "Cancel the running statement.",
        run: database_cancel,
        scope: Scope::Global,
    },
    Command {
        name: "database_disconnect",
        doc: "Close the database of the focused result, else the one opened last.",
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

/// A connection to a database.
#[derive(Debug, Clone)]
struct Session {
    id: SessionId,
    name: String,
    window: WindowId,
    /// The connection of `databases.toml` it was opened from.
    connection: Option<String>,
    link: Link,
}

/// Where a run's result is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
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

/// A statement and its result.
#[derive(Debug, Clone)]
struct Run {
    session: SessionId,
    name: String,
    window: WindowId,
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
    connections: Databases,
    /// In the order they were opened or picked.
    sessions: Vec<Session>,
    runs: BTreeMap<RunId, Run>,
    /// The grid of each result document.
    pub(crate) grids: BTreeMap<DocumentId, Grid>,
    next_session: u64,
    next_run: u64,
    /// Statements run, oldest first; kept in memory only, as they may
    /// hold values.
    statements: VecDeque<String>,
    listing: Option<Listing>,
    /// The window `database_forget_password` was run in, until answered.
    passwords_for: Option<WindowId>,
}

impl DatabaseState {
    fn session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|session| session.id == id)
    }

    fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|session| session.id == id)
    }

    /// The open session of the connection named `name`.
    fn of_connection(&self, name: &str) -> Option<&Session> {
        self.sessions
            .iter()
            .find(|session| session.connection.as_deref() == Some(name))
    }

    fn add_session(
        &mut self,
        name: String,
        window: WindowId,
        connection: Option<String>,
    ) -> SessionId {
        self.next_session += 1;
        let id = SessionId(self.next_session);
        self.sessions.push(Session {
            id,
            name,
            window,
            connection,
            link: Link::Connecting { again: false },
        });
        id
    }

    fn run_of(&self, document: DocumentId) -> Option<RunId> {
        self.runs
            .iter()
            .find(|(_, run)| run.document == Some(document))
            .map(|(&id, _)| id)
    }

    /// Ends the runs `of` picks: those with a result shown keep `reason`,
    /// the others go.
    fn close_runs(&mut self, of: impl Fn(&Run) -> bool, reason: &str) {
        for run in self.runs.values_mut().filter(|run| of(run)) {
            if run.state.is_open() {
                run.state = State::Closed(reason.to_owned());
            }
            run.to_end = false;
        }
        self.runs
            .retain(|_, run| run.state.is_open() || run.document.is_some());
    }

    /// Removes the session and ends its runs.
    fn end_session(&mut self, id: SessionId, reason: &str) -> Option<Session> {
        self.close_runs(|run| run.session == id, reason);
        let at = self.sessions.iter().position(|session| session.id == id)?;
        Some(self.sessions.remove(at))
    }

    /// Removes every session and ends every run.
    fn end_all(&mut self, reason: &str) -> Vec<Session> {
        self.close_runs(|_| true, reason);
        std::mem::take(&mut self.sessions)
    }
}

const fn link_name(link: Link) -> &'static str {
    match link {
        Link::Connecting { .. } => "connecting",
        Link::Up => "open",
        Link::Lost => "disconnected",
    }
}

/// `user@host:port/database`, or the file.
fn place_of(connection: &Connection) -> String {
    match &connection.place {
        Place::Sqlite { path } => path.clone(),
        Place::Server(server) => {
            let mut place = format!("{}@{}:{}", server.user, server.host, server.port);
            if let Some(database) = &server.database {
                write!(place, "/{database}").ok();
            }
            place
        }
    }
}

/// The connection a password is kept for, as its label says.
fn connection(item: &KeyringItem) -> &str {
    item.label.strip_prefix("Glyph: ").unwrap_or(&item.label)
}

fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn error_text(error: &Error) -> String {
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
fn elapsed(us: u64) -> String {
    match us {
        0..1_000 => format!("{us} µs"),
        1_000..1_000_000 => format!("{} ms", us / 1_000),
        _ => format!("{}.{} s", us / 1_000_000, us % 1_000_000 / 100_000),
    }
}

fn counted(count: u64, what: &str) -> String {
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
        let session = self.database.add_session(name, self.window.id, None);
        self.requests.push(Request::DatabaseOpen { session, path });
    }

    /// The connections of `databases.toml`.
    #[must_use]
    pub const fn databases(&self) -> &Databases {
        &self.database.connections
    }

    /// Sessions open keep the connection they were opened with.
    pub fn set_databases(&mut self, databases: Databases) {
        self.database.connections = databases;
    }

    /// `database_connect`: the picker of the connections.
    fn connect_picker(&mut self) {
        if self.database.connections.is_empty() {
            self.set_message("databases.toml has no connections; database_config opens it");
            return;
        }
        let rows: picker::Items = self
            .database
            .connections
            .iter()
            .map(|connection| {
                let state = self
                    .database
                    .of_connection(&connection.name)
                    .map_or("", |session| link_name(session.link));
                Item::new(
                    [
                        picker::Cell::matched(connection.name.clone()),
                        picker::Cell::new(connection.place.engine(), CellStyle::Dim, true),
                        picker::Cell::new(one_line(&place_of(connection)), CellStyle::Dim, true),
                        picker::Cell::new(state, CellStyle::Dim, false),
                    ],
                    Target::Connection(connection.name.clone()),
                )
            })
            .collect();
        self.open_picker(PickerKind::Connections, rows, false);
    }

    /// A connection chosen in the picker: opened, or made the one
    /// statements run in when it is open.
    pub(crate) fn connect(&mut self, name: &str) {
        if let Some(at) = self
            .database
            .sessions
            .iter()
            .position(|session| session.connection.as_deref() == Some(name))
        {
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
        let session =
            self.database
                .add_session(name.to_owned(), self.window.id, Some(name.to_owned()));
        self.requests.push(Request::DatabaseConnect {
            session,
            connection,
        });
    }

    /// The segment the status line shows for the session of the result
    /// `document`, and how it is linked.
    #[must_use]
    pub fn database_status(&self, document: DocumentId) -> Option<(String, Link)> {
        let id = self.database.run_of(document)?;
        let session = self
            .database
            .session(self.database.runs.get(&id)?.session)?;
        let name = &session.name;
        let text = match session.link {
            // Every session is read-only until writing transactions land.
            Link::Up => format!("{name} RO"),
            Link::Connecting { .. } => format!("connecting to {name}…"),
            Link::Lost => format!("{name} disconnected"),
        };
        Some((text, session.link))
    }

    /// `database_statement`: asks for the statement.
    fn database_statement_prompt(&mut self) {
        let Some(session) = self.database.sessions.last() else {
            self.set_message(NOT_OPEN);
            return;
        };
        let label = format!("{}: ", session.name);
        let kind = PromptKind::Statement(session.id);
        self.open_prompt(Prompt::new(kind, label));
    }

    /// The statement prompt's line: run in `session`.
    pub(crate) fn accept_statement(&mut self, session: SessionId, line: &str) {
        let sql = line.trim();
        if sql.is_empty() {
            return;
        }
        prompt::remember(&mut self.database.statements, sql);
        let Some(Session { name, .. }) = self.database.session(session) else {
            self.set_message("the connection is closed");
            return;
        };
        let name = name.clone();
        self.database.next_run += 1;
        let id = RunId(self.database.next_run);
        self.database.runs.insert(
            id,
            Run {
                session,
                name,
                window: self.window.id,
                from: (self.window.focused, self.focused_view().document),
                columns: None,
                document: None,
                rows: 0,
                state: State::Reading,
                pages: 0,
                sql: sql.to_owned(),
                to_end: false,
            },
        );
        self.requests.push(Request::DatabaseRun {
            session,
            run: id,
            sql: Sql(sql.to_owned()),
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

    /// `database_cancel`: the focused result's run, else the newest one
    /// that is busy.
    fn cancel_statement(&mut self) {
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
            None => self.set_message("no statement is running"),
        }
    }

    /// `database_disconnect`.
    fn disconnect(&mut self) {
        let of_result = self
            .focused_run()
            .and_then(|id| self.database.runs.get(&id))
            .map(|run| run.session)
            .filter(|&id| self.database.session(id).is_some());
        let last = || self.database.sessions.last().map(|session| session.id);
        let Some(id) = of_result.or_else(last) else {
            self.set_message(NOT_OPEN);
            return;
        };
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
        self.database.end_all("the database helper was stopped");
        self.database_questions_end(None);
        self.database.passwords_for = None;
        self.requests.push(Request::DatabaseRestart);
        self.set_message("connections closed; database_open starts the helper again");
    }

    /// Every connection closes as the project is left.
    pub(crate) fn leave_databases(&mut self) {
        for session in self.database.end_all("the project was left") {
            self.requests.push(Request::DatabaseClose {
                session: session.id,
            });
        }
        self.database_questions_end(None);
        self.database.runs.clear();
        self.database.listing = None;
        self.database.passwords_for = None;
    }

    /// The helper ended: every connection and run ends with `message`.
    pub fn database_ended(&mut self, message: &str) {
        self.database.end_all(message);
        self.database_questions_end(None);
        self.database.passwords_for = None;
        self.set_message(message);
        self.open_offer();
    }

    /// `document` closed: its run needs no more pages.
    pub(crate) fn database_result_closed(&mut self, document: DocumentId) {
        self.database.grids.remove(&document);
        if let Some(id) = self.database.run_of(document)
            && let Some(run) = self.database.runs.remove(&id)
            && run.state.is_open()
        {
            self.requests.push(Request::DatabaseCloseRun { run: id });
        }
    }

    /// A message of the helper. What it says of a connection or run that
    /// is gone is dropped.
    pub fn database_message(&mut self, message: FromHelper) {
        match message {
            FromHelper::Hello { .. } => {}
            FromHelper::Opened { session, server } => {
                let text = |name: &str, link| match link {
                    Link::Connecting { again: true } => format!("connected again to {name}"),
                    _ => format!("opened {name}, {}", one_line(&server)),
                };
                self.link_to(session, Link::Up, text);
            }
            FromHelper::Lost { session, reason } => {
                let text = |name: &str, _| {
                    let reason = one_line(&reason);
                    format!("{name} disconnected: {reason}; the next statement connects again")
                };
                self.link_to(session, Link::Lost, text);
            }
            FromHelper::Connecting { session } => {
                if let Some(open) = self.database.session_mut(session) {
                    open.link = Link::Connecting { again: true };
                }
            }
            FromHelper::Notice { session, text } => {
                if let Some(open) = self.database.session(session) {
                    let text = format!("{}: {}", open.name, one_line(&text));
                    self.say_in(open.window, text);
                }
            }
            FromHelper::Failed {
                of: Of::Session(session),
                error,
            } => {
                let text = error_text(&error);
                if let Some(open) = self.database.end_session(session, &text) {
                    self.database_questions_end(Some(session));
                    self.say_in(open.window, format!("cannot open {}: {text}", open.name));
                    self.open_offer();
                }
            }
            FromHelper::SessionClosed { session, reason } => {
                let reason = one_line(&reason);
                if let Some(open) = self.database.end_session(session, &reason) {
                    self.database_questions_end(Some(session));
                    self.say_in(open.window, format!("{}: {reason}", open.name));
                    self.open_offer();
                }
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
            FromHelper::Cancelled { run } => self.run_ended(run, "the statement was cancelled"),
            FromHelper::Failed {
                of: Of::Run(run),
                error,
            } => self.run_ended(run, &error_text(&error)),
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
        }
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
    fn say_in(&mut self, window: WindowId, text: String) {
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
            self.database.runs.remove(&id);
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
            return;
        }
        let what = if run.document.is_some() {
            run.state = State::Done;
            counted(run.rows as u64, "row")
        } else {
            self.database.runs.remove(&id);
            match affected {
                Some(count) => format!("{} changed", counted(count, "row")),
                None => "done".to_owned(),
            }
        };
        self.say_in(window, format!("{what} in {}", elapsed(elapsed_us)));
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
        if let Some(run) = self.database.runs.get_mut(&id) {
            run.document = Some(document);
        }
        self.paged(id, count, more, capped);
        self.in_window(window, |editor| editor.show_result(document, from));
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
        let len = glyph_core::position::line_content_len(text, line).unwrap_or_default();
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
            == glyph_config::Key::new(glyph_config::KeyCode::Esc, glyph_config::Modifiers::NONE);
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
