//! SQL consoles: documents bound to a connection, each with a session of
//! its own. The statement under the cursor, the selections or the whole
//! document run one statement at a time after the questions their
//! dangers ask; results open as grids in a split below, an error marks
//! its statement, and a transaction ends only when asked.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use querion_config::Connection;
use querion_core::grapheme::next_grapheme_boundary;
use querion_core::{Assoc, ChangeSet, Operation, Rope};
use querion_db_protocol::{Commit, Error, RunId, SessionId, Transaction};
use querion_sql::{
    Danger, Dialect, danger, mysql_commits, statement_at, statements, statements_in,
};

use crate::command::{Command, Context, Scope};
use crate::cursor::cursor_position;
use crate::database::{RunKind, Session, access_of, counted, dialect_of, error_text, one_line};
use crate::diagnostic::{Diagnostic, Severity};
use crate::document::{DocumentId, ReadOnly};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::prompt::{Prompt, PromptKind};
use crate::request::Request;
use crate::view::ViewId;
use crate::window::WindowId;

pub(crate) const BUILTIN: [Command; 8] = [
    Command {
        name: "database_console",
        doc: "Pick a connection and open its console, connected.",
        run: database_console,
        scope: Scope::Global,
    },
    Command {
        name: "database_attach",
        doc: "Pick a connection for the focused document's statements to run in.",
        run: database_attach,
        scope: Scope::Global,
    },
    Command {
        name: "database_run",
        doc: "Run the selected statements, else the statement under the cursor.",
        run: database_run,
        scope: Scope::Global,
    },
    Command {
        name: "database_run_all",
        doc: "Run every statement of the document, stopping at the first error.",
        run: database_run_all,
        scope: Scope::Global,
    },
    Command {
        name: "database_pin",
        doc: "Keep the focused result when the console runs again, or no longer.",
        run: database_pin,
        scope: Scope::Global,
    },
    Command {
        name: "database_commit",
        doc: "Commit the open transaction of the focused console's database.",
        run: database_commit,
        scope: Scope::Global,
    },
    Command {
        name: "database_rollback",
        doc: "Roll back the open transaction of the focused console's database.",
        run: database_rollback,
        scope: Scope::Global,
    },
    Command {
        name: "database_commit_mode",
        doc: "Switch the focused console's database between manual and auto commit.",
        run: database_commit_mode,
        scope: Scope::Global,
    },
];

/// The place of a console's errors among a document's diagnostics, apart
/// from its servers'.
pub(crate) const DATABASE_DIAGNOSTICS: usize = usize::MAX;
const LOG_NAME: &str = "database messages";
/// Lines the log keeps; the older half goes past it.
const LOG_LINES: usize = 2000;
/// Chars of a statement a question shows.
const SHOWN: usize = 60;
const NOT_BOUND: &str = "this document is not bound to a database; database_attach binds it";

/// What the connection picker was opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Picking {
    Connect,
    Console,
    Attach(DocumentId),
}

/// What waits for a transaction to be rolled back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollbackThen {
    /// Closing the document.
    Close(DocumentId),
    Disconnect(SessionId),
    Quit,
}

/// Where statements run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunIn {
    Console(DocumentId),
    Session(SessionId),
}

/// A statement of a run.
#[derive(Debug, Clone)]
pub(crate) struct Piece {
    pub(crate) sql: String,
    /// Its mark in the console, while it has a place there.
    pub(crate) mark: Option<u64>,
}

/// A document bound to a connection.
#[derive(Debug, Clone)]
pub(crate) struct Binding {
    pub(crate) connection: Connection,
    pub(crate) session: Option<SessionId>,
    /// The view below the console its results show in.
    results: Option<ViewId>,
    /// The grids of its last run, which the next run's first replaces.
    grids: Vec<DocumentId>,
    /// The statements of its run still to go, in order.
    pub(crate) queue: VecDeque<Piece>,
    /// Whether its run gave its first grid.
    replaced: bool,
    /// The mark of the statement its error is on.
    error: Option<u64>,
}

impl Binding {
    const fn new(connection: Connection) -> Self {
        Self {
            connection,
            session: None,
            results: None,
            grids: Vec::new(),
            queue: VecDeque::new(),
            replaced: false,
            error: None,
        }
    }
}

/// Questions asked before a run.
#[derive(Debug, Clone)]
struct Asking {
    run_in: RunIn,
    pieces: Vec<Piece>,
    questions: VecDeque<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ConsoleState {
    /// Where console files are, `<state dir>/consoles`.
    consoles: Option<PathBuf>,
    pub(crate) bindings: BTreeMap<DocumentId, Binding>,
    pub(crate) picking: Option<(WindowId, Picking)>,
    asking: Option<Asking>,
    /// The console file `database_console` waits to see opened.
    opening: Option<PathBuf>,
    pinned: BTreeSet<DocumentId>,
    /// The `database messages` document.
    log: Option<DocumentId>,
}

/// Char ranges of a console's statements, moved with its edits.
#[derive(Debug, Clone, Default)]
pub(crate) struct SqlMarks {
    next: u64,
    marks: Vec<SqlMark>,
    /// An edit touched the statement an error is on.
    error_touched: bool,
}

#[derive(Debug, Clone)]
struct SqlMark {
    id: u64,
    start: usize,
    end: usize,
    /// An edit was made in it or at its ends.
    touched: bool,
    error: bool,
}

impl SqlMarks {
    fn add(&mut self, start: usize, end: usize) -> u64 {
        self.next += 1;
        self.marks.push(SqlMark {
            id: self.next,
            start,
            end,
            touched: false,
            error: false,
        });
        self.next
    }

    /// Its range, `None` once an edit touched it.
    fn untouched(&self, id: u64) -> Option<(usize, usize)> {
        self.marks
            .iter()
            .find(|mark| mark.id == id && !mark.touched)
            .map(|mark| (mark.start, mark.end))
    }

    fn remove(&mut self, id: u64) {
        self.marks.retain(|mark| mark.id != id);
    }

    fn set_error(&mut self, id: u64) {
        for mark in &mut self.marks {
            mark.error = mark.id == id;
        }
        self.error_touched = false;
    }

    /// Moves the marks with the text `changes` makes and notes those an
    /// edit touched; true when the error's statement was.
    pub(crate) fn edited(&mut self, changes: &ChangeSet) -> bool {
        if self.marks.is_empty() || changes.is_identity() {
            return false;
        }
        let mut edits = Vec::new();
        let mut pos = 0;
        for op in changes.ops() {
            match op {
                Operation::Retain(n) => pos += n,
                Operation::Delete(n) => {
                    edits.push((pos, pos + n));
                    pos += n;
                }
                Operation::Insert(_) => edits.push((pos, pos)),
            }
        }
        let mut error_touched = false;
        for mark in &mut self.marks {
            if edits
                .iter()
                .any(|&(from, to)| from <= mark.end && to >= mark.start)
            {
                mark.touched = true;
                error_touched |= mark.error;
            }
        }
        self.error_touched |= error_touched;
        let mut positions: Vec<(usize, Assoc)> = self
            .marks
            .iter()
            .flat_map(|mark| [(mark.start, Assoc::After), (mark.end, Assoc::Before)])
            .collect();
        changes.map_positions(&mut positions);
        let (pairs, _) = positions.as_chunks::<2>();
        for (mark, [(start, _), (end, _)]) in self.marks.iter_mut().zip(pairs) {
            mark.start = *start;
            mark.end = (*end).max(*start);
        }
        error_touched
    }
}

/// `inserted 3 rows in 12 ms`: what a statement without rows did, by its
/// first word.
pub(crate) fn done_text(sql: &str, dialect: Dialect, affected: Option<u64>, took: &str) -> String {
    let keyword = statements(sql, dialect)
        .into_iter()
        .next()
        .and_then(|statement| statement.keyword)
        .map(|range| sql[range].to_ascii_lowercase());
    let Some(count) = affected else {
        return format!("done in {took}");
    };
    let rows = counted(count, "row");
    let verb = match keyword.as_deref() {
        Some("insert") => "inserted",
        Some("update") => "updated",
        Some("delete") => "deleted",
        Some("merge") => "merged",
        Some("replace") => "replaced",
        _ => return format!("{rows} changed in {took}"),
    };
    format!("{verb} {rows} in {took}")
}

/// The statement's first line, cut to `SHOWN` chars.
fn first_line(sql: &str) -> String {
    let line = one_line(sql.trim().lines().next().unwrap_or_default());
    let more = sql.trim().lines().nth(1).is_some();
    if line.chars().count() > SHOWN || more {
        let cut: String = line.chars().take(SHOWN).collect();
        format!("{}…", cut.trim_end())
    } else {
        line
    }
}

/// What a run in `session` asks before `sql`, the `at`-th of its
/// statements: its danger, or on MySQL in manual mode that it commits the
/// transaction open by then.
fn question(name: &str, session: &SessionView, sql: &str, at: usize) -> Option<String> {
    if session.read_only {
        return None;
    }
    let shown = first_line(sql);
    if let Some(found) = danger(sql, session.dialect) {
        return Some(match found {
            Danger::UpdateAll | Danger::DeleteAll => {
                format!("{name}: \"{shown}\" has no WHERE and changes every row; run it? y/n")
            }
            Danger::Drop | Danger::Truncate | Danger::AlterDrop => {
                format!("{name}: run \"{shown}\"? y/n")
            }
        });
    }
    let open = session.transaction != Transaction::Idle || at > 0;
    let commits = session.dialect == Dialect::Mysql
        && session.commit == Commit::Manual
        && open
        && mysql_commits(sql);
    commits.then(|| format!("{name}: \"{shown}\" commits the open transaction; run it? y/n"))
}

/// What a question needs to know of where statements run.
struct SessionView {
    read_only: bool,
    dialect: Dialect,
    commit: Commit,
    transaction: Transaction,
}

impl SessionView {
    fn of(session: &Session) -> Self {
        Self {
            read_only: session.access.read_only,
            dialect: session.dialect,
            commit: session.access.commit,
            transaction: session.transaction,
        }
    }
}

impl Editor {
    /// Where `database_console` keeps the console files.
    pub fn set_consoles_dir(&mut self, dir: PathBuf) {
        self.database.console.consoles = Some(dir);
    }

    /// The connection a console file at `path` is of.
    fn console_name(&self, path: &Path) -> Option<String> {
        let dir = self.database.console.consoles.as_deref()?;
        if path.parent() != Some(dir) || path.extension().is_none_or(|ext| ext != "sql") {
            return None;
        }
        Some(path.file_stem()?.to_str()?.to_owned())
    }

    /// Whether the document is bound: attached, or a console file of a
    /// connection of `databases.toml`, bound now.
    pub(crate) fn bind_console(&mut self, document: DocumentId) -> bool {
        if self.database.console.bindings.contains_key(&document) {
            return true;
        }
        let Some(name) = self
            .documents
            .get(&document)
            .and_then(|doc| doc.path())
            .and_then(|path| self.console_name(path))
        else {
            return false;
        };
        let Some(connection) = self.database.connections.get(&name).cloned() else {
            return false;
        };
        self.database
            .console
            .bindings
            .insert(document, Binding::new(connection));
        true
    }

    /// The binding of the document, bound now when it is a console file.
    pub(crate) fn binding_of(&mut self, document: DocumentId) -> Option<&Binding> {
        self.bind_console(document)
            .then(|| self.database.console.bindings.get(&document))
            .flatten()
    }

    /// The session of a bound document, opened when it has none.
    pub(crate) fn console_session(&mut self, document: DocumentId) -> Option<SessionId> {
        let binding = self.database.console.bindings.get(&document)?;
        if let Some(id) = binding.session
            && self.database.session(id).is_some()
        {
            return Some(id);
        }
        let connection = binding.connection.clone();
        let id = self.open_session(&connection, Some(document));
        if let Some(binding) = self.database.console.bindings.get_mut(&document) {
            binding.session = Some(id);
        }
        Some(id)
    }

    /// Whether `path` is the console `database_console` waits for.
    pub(crate) fn console_opening(&mut self, path: &Path) -> bool {
        self.database
            .console
            .opening
            .take_if(|opening| opening == path)
            .is_some()
    }

    /// The console `database_console` asked for opened: bound and
    /// connected.
    pub(crate) fn console_opened(&mut self, document: DocumentId) {
        if self.bind_console(document) {
            self.console_session(document);
            if let Some(name) = self.bound_connection(document) {
                self.load_completion(&name);
            }
        }
    }

    /// `database_console` with the connection `name` picked: its console
    /// file opened, or in a remote Querion a scratch bound to it.
    pub(crate) fn open_console(&mut self, name: &str) {
        let Some(connection) = self.database.connections.get(name).cloned() else {
            self.set_message(format!("databases.toml has no connection {name}"));
            return;
        };
        if self.remote.is_some() {
            let document = self.open_document(Rope::new(), None);
            self.database
                .console
                .bindings
                .insert(document, Binding::new(connection));
            self.show_document(document).ok();
            self.console_session(document);
            self.load_completion(name);
            return;
        }
        let Some(dir) = self.database.console.consoles.clone() else {
            self.set_message("no state directory for consoles");
            return;
        };
        let path = dir.join(format!("{name}.sql"));
        if let Some(document) = self.document_at(&path) {
            self.show_document(document).ok();
            self.console_opened(document);
            return;
        }
        self.database.console.opening = Some(path.clone());
        self.requests.push(Request::DatabaseConsole { path });
    }

    /// `database_attach` with `name` picked: the document's statements
    /// run in a session of that connection from now on.
    pub(crate) fn attach(&mut self, document: DocumentId, name: &str) {
        let Some(connection) = self.database.connections.get(name).cloned() else {
            self.set_message(format!("databases.toml has no connection {name}"));
            return;
        };
        if !self.documents.contains_key(&document) {
            return;
        }
        if let Some(old) = self
            .database
            .console
            .bindings
            .get(&document)
            .and_then(|binding| binding.session)
            .and_then(|id| self.database.session(id))
        {
            if old.connection_name() == Some(name) {
                self.set_message(format!("this document runs in {name} already"));
                return;
            }
            if old.is_in_transaction() {
                let text = format!(
                    "{}: a transaction is open; commit or roll it back first",
                    old.name
                );
                self.set_message(text);
                return;
            }
            let id = old.id;
            self.database.end_session(id, "the document was bound anew");
            self.database_questions_end(Some(id));
            self.requests.push(Request::DatabaseClose { session: id });
        }
        self.database
            .console
            .bindings
            .insert(document, Binding::new(connection));
        self.console_session(document);
        self.load_completion(name);
        let label = self.document_label(document);
        self.set_message(format!("{label} runs in {name}"));
    }

    /// `database_run`, or `database_run_all` with `all`.
    fn run_console(&mut self, all: bool) {
        let view = self.window.focused;
        let document = self.focused_view().document;
        if self.binding_of(document).is_none() {
            self.set_message(NOT_BOUND);
            return;
        }
        if let Some(name) = self.console_busy(document) {
            self.set_message(format!(
                "{name} is running a statement; database_cancel stops it"
            ));
            return;
        }
        let pieces = self.console_pieces(document, view, all);
        if pieces.is_empty() {
            self.set_message(if all {
                "no statement in the document"
            } else {
                "no statement at the cursor"
            });
            return;
        }
        self.ask_and_run(RunIn::Console(document), pieces);
    }

    /// The connection's name when a statement of the console runs.
    fn console_busy(&self, document: DocumentId) -> Option<String> {
        let binding = self.database.console.bindings.get(&document)?;
        let busy = !binding.queue.is_empty()
            || self
                .database
                .runs
                .values()
                .any(|run| run.console == Some(document) && run.is_busy());
        busy.then(|| binding.connection.name.clone())
    }

    /// The statements a run of the console sends, each marked in it: every
    /// one with `all`, else of each selection in order, its text when it
    /// is longer than a grapheme, else the statement under its cursor.
    fn console_pieces(&mut self, document: DocumentId, view: ViewId, all: bool) -> Vec<Piece> {
        let Some(dialect) = self
            .database
            .console
            .bindings
            .get(&document)
            .map(|binding| dialect_of(&binding.connection))
        else {
            return Vec::new();
        };
        let Some(doc) = self.documents.get(&document) else {
            return Vec::new();
        };
        let rope = &doc.rope;
        let text = rope.to_string();
        let mut ranges = Vec::new();
        if all {
            ranges.extend(
                statements(&text, dialect)
                    .into_iter()
                    .map(|statement| statement.range),
            );
        } else if let Some(view) = self.views.get(&view) {
            let slice = rope.slice(..);
            let mut selected: Vec<_> = view.selection.ranges().to_vec();
            selected.sort_by_key(querion_core::Range::from);
            for range in selected {
                let (from, to) = (range.from(), range.to());
                if to > next_grapheme_boundary(slice, from) {
                    let bytes = rope.char_to_byte(from)..rope.char_to_byte(to);
                    ranges.extend(statements_in(&text, dialect, bytes));
                } else {
                    let at = rope.char_to_byte(cursor_position(slice, range));
                    ranges.extend(statement_at(&text, dialect, at).map(|found| found.range));
                }
            }
            ranges.dedup();
        }
        let pieces: Vec<(String, usize, usize)> = ranges
            .into_iter()
            .map(|range| {
                let (start, end) = (rope.byte_to_char(range.start), rope.byte_to_char(range.end));
                (text[range].to_owned(), start, end)
            })
            .collect();
        let Some(doc) = self.documents.get_mut(&document) else {
            return Vec::new();
        };
        pieces
            .into_iter()
            .map(|(sql, start, end)| Piece {
                sql,
                mark: Some(doc.sql_marks.add(start, end)),
            })
            .collect()
    }

    /// Asks the questions the statements' dangers raise, one after
    /// another; runs them once each is answered `y`.
    pub(crate) fn ask_and_run(&mut self, run_in: RunIn, pieces: Vec<Piece>) {
        let (name, view) = match run_in {
            RunIn::Session(id) => match self.database.session(id) {
                Some(session) => (session.name.clone(), SessionView::of(session)),
                None => return,
            },
            RunIn::Console(document) => {
                let Some(binding) = self.database.console.bindings.get(&document) else {
                    return;
                };
                let session = binding.session.and_then(|id| self.database.session(id));
                let view = session.map_or_else(
                    || {
                        let access = access_of(&binding.connection);
                        SessionView {
                            read_only: access.read_only,
                            dialect: dialect_of(&binding.connection),
                            commit: access.commit,
                            transaction: Transaction::Idle,
                        }
                    },
                    SessionView::of,
                );
                (binding.connection.name.clone(), view)
            }
        };
        let questions: VecDeque<String> = pieces
            .iter()
            .enumerate()
            .filter_map(|(at, piece)| question(&name, &view, &piece.sql, at))
            .collect();
        if let Some(old) = self.database.console.asking.take() {
            self.drop_pieces(old.run_in, &old.pieces);
        }
        let Some(first) = questions.front().cloned() else {
            self.run_pieces(run_in, pieces);
            return;
        };
        self.database.console.asking = Some(Asking {
            run_in,
            pieces,
            questions,
        });
        self.open_prompt(Prompt::new(PromptKind::DatabaseQuestion, first));
    }

    /// A key in a question before a run.
    pub(crate) fn answer_database_question(&mut self, yes: bool) {
        let Some(mut asking) = self.database.console.asking.take() else {
            return;
        };
        if !yes {
            self.drop_pieces(asking.run_in, &asking.pieces);
            self.set_message("nothing was run");
            return;
        }
        asking.questions.pop_front();
        if let Some(next) = asking.questions.front().cloned() {
            self.database.console.asking = Some(asking);
            self.open_prompt(Prompt::new(PromptKind::DatabaseQuestion, next));
            return;
        }
        self.run_pieces(asking.run_in, asking.pieces);
    }

    /// The marks of statements that will not run go.
    fn drop_pieces(&mut self, run_in: RunIn, pieces: &[Piece]) {
        let RunIn::Console(document) = run_in else {
            return;
        };
        if let Some(doc) = self.documents.get_mut(&document) {
            for mark in pieces.iter().filter_map(|piece| piece.mark) {
                doc.sql_marks.remove(mark);
            }
        }
    }

    fn run_pieces(&mut self, run_in: RunIn, pieces: Vec<Piece>) {
        let document = match run_in {
            RunIn::Console(document) => document,
            RunIn::Session(id) => {
                let owner = self.database.session(id).and_then(|session| session.owner);
                let Some(owner) =
                    owner.filter(|owner| self.database.console.bindings.contains_key(owner))
                else {
                    for piece in pieces {
                        self.run_in_session(id, piece.sql, RunKind::Statement);
                    }
                    return;
                };
                owner
            }
        };
        self.clear_console_error(document);
        if self.console_session(document).is_none() {
            self.drop_pieces(run_in, &pieces);
            return;
        }
        if let Some(binding) = self.database.console.bindings.get_mut(&document) {
            binding.queue = pieces.into();
            binding.replaced = false;
        }
        self.send_next(document);
    }

    /// Sends the console's next statement.
    fn send_next(&mut self, document: DocumentId) {
        let Some(binding) = self.database.console.bindings.get_mut(&document) else {
            return;
        };
        let Some(session) = binding.session else {
            return;
        };
        let Some(piece) = binding.queue.pop_front() else {
            return;
        };
        let Some(open) = self.database.session(session) else {
            return;
        };
        let from = (self.window.focused, document);
        let run = crate::database::Run::new(open, from, piece.sql.clone())
            .of_console(document, piece.mark);
        self.database.next_run += 1;
        let id = RunId(self.database.next_run);
        self.database.runs.insert(id, run);
        self.requests.push(Request::DatabaseRun {
            session,
            run: id,
            sql: querion_db_protocol::Sql(piece.sql),
        });
    }

    /// The run's statement is through, or its first page came: the
    /// console's next one goes.
    pub(crate) fn console_continue(&mut self, id: RunId) {
        let Some(run) = self.database.runs.get_mut(&id) else {
            return;
        };
        let Some(document) = run.console.filter(|_| !run.continued) else {
            return;
        };
        run.continued = true;
        if let Some(mark) = run.mark
            && let Some(doc) = self.documents.get_mut(&document)
        {
            doc.sql_marks.remove(mark);
        }
        self.send_next(document);
    }

    /// The run failed with `error`, or was cancelled: the console's
    /// statements left are dropped, the error marked at its statement.
    pub(crate) fn console_stopped(&mut self, id: RunId, error: Option<&Error>) {
        let Some(run) = self.database.runs.get_mut(&id) else {
            return;
        };
        let Some(document) = run.console else {
            return;
        };
        run.continued = true;
        let (mark, name) = (run.mark, run.name.clone());
        let dropped: Vec<Piece> = self
            .database
            .console
            .bindings
            .get_mut(&document)
            .map_or_else(Vec::new, |binding| binding.queue.drain(..).collect());
        self.drop_pieces(RunIn::Console(document), &dropped);
        if let Some(error) = error {
            let mut text = format!("{name}: {}", error_text(error));
            if !dropped.is_empty() {
                let left = counted(dropped.len() as u64, "statement");
                write!(text, "; {left} not run").ok();
            }
            self.log_database(&text);
            self.mark_console_error(document, mark, error);
        } else if let Some(mark) = mark
            && let Some(doc) = self.documents.get_mut(&document)
        {
            doc.sql_marks.remove(mark);
        }
    }

    /// The error as a diagnostic of the console: at its place in the
    /// statement, else over it. Dropped when the statement was edited
    /// since it was sent.
    fn mark_console_error(&mut self, document: DocumentId, mark: Option<u64>, error: &Error) {
        let Some(mark) = mark else {
            return;
        };
        let Some(doc) = self.documents.get_mut(&document) else {
            return;
        };
        let Some((start, end)) = doc.sql_marks.untouched(mark) else {
            doc.sql_marks.remove(mark);
            return;
        };
        let text = doc.rope.slice(..);
        let (from, to) = match error.position {
            Some(position) => {
                let at = (start + position).min(end);
                let word = |at: usize| {
                    at < end && {
                        let c = text.char(at);
                        c.is_alphanumeric() || c == '_'
                    }
                };
                let mut to = at;
                while word(to) {
                    to += 1;
                }
                (at, to.max((at + 1).min(end)))
            }
            None => (start, end),
        };
        let mut message = one_line(&error.message);
        for (label, more) in [("", &error.detail), ("hint: ", &error.hint)] {
            if let Some(more) = more {
                message.push('\n');
                message.push_str(label);
                message.push_str(more);
            }
        }
        doc.sql_marks.set_error(mark);
        let diagnostic = Diagnostic {
            start: from,
            end: to,
            severity: Severity::Error,
            message,
            source: Some("database".to_owned()),
            code: error.code.clone(),
            docs: None,
            server: DATABASE_DIAGNOSTICS,
        };
        if let Some(binding) = self.database.console.bindings.get_mut(&document) {
            binding.error = Some(mark);
        }
        self.set_server_diagnostics(document, DATABASE_DIAGNOSTICS, vec![diagnostic])
            .ok();
    }

    /// The console's error mark goes.
    fn clear_console_error(&mut self, document: DocumentId) {
        let Some(mark) = self
            .database
            .console
            .bindings
            .get_mut(&document)
            .and_then(|binding| binding.error.take())
        else {
            return;
        };
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.sql_marks.remove(mark);
            doc.sql_marks.error_touched = false;
        }
        self.set_server_diagnostics(document, DATABASE_DIAGNOSTICS, Vec::new())
            .ok();
    }

    /// Errors whose statement was edited go.
    pub(crate) fn settle_console_errors(&mut self) {
        let touched: Vec<DocumentId> = self
            .database
            .console
            .bindings
            .iter()
            .filter(|(document, binding)| {
                binding.error.is_some()
                    && self
                        .documents
                        .get(document)
                        .is_some_and(|doc| doc.sql_marks.error_touched)
            })
            .map(|(&document, _)| document)
            .collect();
        for document in touched {
            self.clear_console_error(document);
        }
    }

    /// The first page of a console's run came: its grid shows in the view
    /// below the console, which is made at the first; the first grid of a
    /// run closes the earlier run's grids that are not pinned.
    pub(crate) fn show_console_result(
        &mut self,
        console: DocumentId,
        grid: DocumentId,
        window: WindowId,
    ) {
        let Some(binding) = self.database.console.bindings.get_mut(&console) else {
            return;
        };
        let old = if binding.replaced {
            Vec::new()
        } else {
            std::mem::take(&mut binding.grids)
        };
        binding.replaced = true;
        binding.grids.push(grid);
        let results = binding.results;
        let shown = self
            .in_window(window, |editor| {
                let leaves = editor.window.layout.leaves();
                let view = results.filter(|view| leaves.contains(view)).or_else(|| {
                    let from = std::iter::once(editor.window.focused)
                        .chain(leaves.iter().copied())
                        .find(|view| {
                            editor
                                .views
                                .get(view)
                                .is_some_and(|view| view.document == console)
                        })?;
                    editor.split_below(from, grid)
                });
                if let Some(view) = view {
                    editor.show_in(view, grid);
                }
                view
            })
            .flatten();
        if let Some(binding) = self.database.console.bindings.get_mut(&console)
            && shown.is_some()
        {
            binding.results = shown;
        }
        for old in old {
            if !self.database.console.pinned.contains(&old) && self.documents.contains_key(&old) {
                self.close_buffer_of(old, true).ok();
            }
        }
    }

    /// A document closed: a console's session closes with it, its
    /// transaction rolled back, and its grids keep their rows.
    pub(crate) fn console_closed(&mut self, document: DocumentId) {
        let console = &mut self.database.console;
        console.pinned.remove(&document);
        console.log.take_if(|log| *log == document);
        for binding in console.bindings.values_mut() {
            binding.grids.retain(|grid| *grid != document);
        }
        if console
            .asking
            .as_ref()
            .is_some_and(|asking| asking.run_in == RunIn::Console(document))
        {
            console.asking = None;
        }
        let Some(binding) = console.bindings.remove(&document) else {
            return;
        };
        if let Some(session) = binding.session {
            self.database.end_session(session, "the console was closed");
            self.database_questions_end(Some(session));
            self.requests.push(Request::DatabaseClose { session });
        }
        self.completion_document_closed(&binding.connection.name);
    }

    /// Asks `uncommitted changes on <name>; roll back? y/n` when one of
    /// `sessions` has an open transaction; true when it asked.
    pub(crate) fn ask_to_roll_back(&mut self, sessions: &[SessionId], then: RollbackThen) -> bool {
        let open: Vec<&str> = sessions
            .iter()
            .filter_map(|&id| self.database.session(id))
            .filter(|session| session.is_in_transaction())
            .map(|session| session.name.as_str())
            .collect();
        let Some(first) = open.first() else {
            return false;
        };
        let names = match open.len() {
            1 => (*first).to_owned(),
            n => format!("{first} and {} more", n - 1),
        };
        let label = format!("uncommitted changes on {names}; roll back? y/n");
        self.open_prompt(Prompt::new(PromptKind::DatabaseRollback(then), label));
        true
    }

    /// The sessions with an open transaction.
    pub(crate) fn sessions_in_transaction(&self) -> Vec<SessionId> {
        self.database
            .sessions
            .iter()
            .filter(|session| session.is_in_transaction())
            .map(|session| session.id)
            .collect()
    }

    /// Whether closing the document waits for a question: its session
    /// has an open transaction.
    pub(crate) fn close_asks(&mut self, document: DocumentId) -> bool {
        let Some(session) = self
            .database
            .console
            .bindings
            .get(&document)
            .and_then(|binding| binding.session)
        else {
            return false;
        };
        self.ask_to_roll_back(&[session], RollbackThen::Close(document))
    }

    /// `y` to the question of `ask_to_roll_back`: the sessions close,
    /// which rolls them back, and what waited goes on.
    ///
    /// # Errors
    ///
    /// As `close_buffer`.
    pub(crate) fn roll_back_then(&mut self, then: RollbackThen) -> Result<(), EditorError> {
        match then {
            RollbackThen::Disconnect(id) => self.disconnect_now(id),
            RollbackThen::Close(document) => {
                if let Some(id) = self
                    .database
                    .console
                    .bindings
                    .get(&document)
                    .and_then(|binding| binding.session)
                {
                    self.close_rolled_back(id);
                }
                return self.close_buffer_by_user(document, false);
            }
            RollbackThen::Quit => {
                for id in self.sessions_in_transaction() {
                    self.close_rolled_back(id);
                }
                self.ask_quit();
            }
        }
        Ok(())
    }

    fn close_rolled_back(&mut self, id: SessionId) {
        if let Some(session) = self.database.end_session(id, "rolled back and closed") {
            self.database_questions_end(Some(id));
            self.requests.push(Request::DatabaseClose { session: id });
            self.log_database(&format!("{}: rolled back and closed", session.name));
        }
    }

    /// The session `database_commit` and its kin act on, said when none.
    fn transaction_target(&mut self) -> Option<SessionId> {
        let document = self.focused_view().document;
        let found = self.database.session_for(document);
        if found.is_none() {
            self.set_message("no database is open; database_connect opens one");
        }
        found
    }

    /// Whether a statement of the session runs or waits to.
    fn session_busy(&self, id: SessionId) -> bool {
        self.database
            .runs
            .values()
            .any(|run| run.session == id && run.is_busy())
            || self
                .database
                .console
                .bindings
                .values()
                .any(|binding| binding.session == Some(id) && !binding.queue.is_empty())
    }

    /// `database_commit`, or `database_rollback` when not `commit`.
    fn end_transaction(&mut self, commit: bool) {
        let Some(id) = self.transaction_target() else {
            return;
        };
        let Some(session) = self.database.session(id) else {
            return;
        };
        let name = session.name.clone();
        let refusal = if session.access.read_only {
            Some(format!("{name} is read-only"))
        } else {
            match session.transaction {
                Transaction::Idle => Some(format!("{name}: no transaction is open")),
                Transaction::Failed if commit => Some(format!(
                    "{name}: the transaction failed; only database_rollback ends it"
                )),
                _ if self.session_busy(id) => Some(format!(
                    "{name} is running a statement; database_cancel stops it"
                )),
                _ => None,
            }
        };
        if let Some(refusal) = refusal {
            self.set_message(refusal);
            return;
        }
        let (sql, kind) = if commit {
            ("COMMIT", RunKind::Commit)
        } else {
            ("ROLLBACK", RunKind::Rollback)
        };
        self.run_in_session(id, sql.to_owned(), kind);
    }

    /// `database_commit_mode`.
    fn switch_commit_mode(&mut self) {
        let Some(id) = self.transaction_target() else {
            return;
        };
        let Some(session) = self.database.session_mut(id) else {
            return;
        };
        let name = session.name.clone();
        if session.access.read_only {
            self.set_message(format!("{name} is read-only"));
            return;
        }
        if session.transaction != Transaction::Idle {
            self.set_message(format!(
                "{name}: a transaction is open; commit or roll it back first"
            ));
            return;
        }
        let (commit, said) = match session.access.commit {
            Commit::Manual => (Commit::Auto, "auto commit: each statement commits"),
            Commit::Auto => (Commit::Manual, "manual commit: database_commit commits"),
        };
        session.access.commit = commit;
        self.requests.push(Request::DatabaseSetCommit {
            session: id,
            commit,
        });
        self.set_message(format!("{name}: {said}"));
    }

    /// `database_pin`: the focused grid, else the one below the focused
    /// console, stays when the console runs again.
    fn pin_result(&mut self) {
        let document = self.focused_view().document;
        let grid = if self.database.grids.contains_key(&document) {
            Some(document)
        } else {
            self.database
                .console
                .bindings
                .get(&document)
                .and_then(|binding| binding.results)
                .and_then(|view| self.views.get(&view))
                .map(|view| view.document)
                .filter(|grid| self.database.grids.contains_key(grid))
        };
        let Some(grid) = grid else {
            self.set_message("no result to pin");
            return;
        };
        let pinned = &mut self.database.console.pinned;
        if pinned.remove(&grid) {
            self.set_message("result unpinned; the next run replaces it");
        } else {
            pinned.insert(grid);
            self.set_message("result pinned; later runs leave it");
        }
    }

    /// A line of the `database messages` document, made when missing.
    pub(crate) fn log_database(&mut self, line: &str) {
        let log = self
            .database
            .console
            .log
            .filter(|log| self.documents.contains_key(log));
        let log = log.unwrap_or_else(|| {
            let document = self.open_document(Rope::new(), None);
            if let Some(doc) = self.documents.get_mut(&document) {
                doc.read_only = Some(ReadOnly::Generated);
                doc.generated = Some(LOG_NAME.to_owned());
            }
            self.database.console.log = Some(document);
            document
        });
        let Some(doc) = self.documents.get_mut(&log) else {
            return;
        };
        doc.append_generated(&format!("{}\n", one_line(line)));
        let lines = doc.rope.len_lines();
        if lines > LOG_LINES {
            let kept = doc.rope.line_to_char(lines - LOG_LINES / 2);
            let rope = Rope::from(doc.rope.slice(kept..).to_string());
            doc.replace_generated(rope);
        }
    }
}

#[allow(clippy::unnecessary_wraps)]
fn database_console(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().connections_picker(Picking::Console);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_attach(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let document = ctx.view().document();
    ctx.editor_mut()
        .connections_picker(Picking::Attach(document));
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_run(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().run_console(false);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_run_all(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().run_console(true);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_pin(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().pin_result();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_commit(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().end_transaction(true);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_rollback(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().end_transaction(false);
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_commit_mode(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().switch_commit_mode();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(dialect: Dialect, commit: Commit, transaction: Transaction) -> SessionView {
        SessionView {
            read_only: false,
            dialect,
            commit,
            transaction,
        }
    }

    #[test]
    fn what_ran_is_said_by_its_first_word() {
        for (sql, affected, text) in [
            (
                "INSERT INTO t VALUES (1)",
                Some(1),
                "inserted 1 row in 3 ms",
            ),
            (
                "update t set a = 1 where b",
                Some(3),
                "updated 3 rows in 3 ms",
            ),
            (
                "/* x */ DELETE FROM t WHERE a",
                Some(0),
                "deleted 0 rows in 3 ms",
            ),
            (
                "WITH x AS (SELECT 1) UPDATE t SET a = 1",
                Some(2),
                "2 rows changed in 3 ms",
            ),
            ("CREATE TABLE t (a int)", None, "done in 3 ms"),
        ] {
            assert_eq!(done_text(sql, Dialect::Postgres, affected, "3 ms"), text);
        }
    }

    #[test]
    fn questions_name_the_connection_and_the_first_line() {
        let idle = session(Dialect::Postgres, Commit::Manual, Transaction::Idle);
        assert_eq!(
            question("shop", &idle, "DELETE FROM orders\n  -- all", 0).as_deref(),
            Some("shop: \"DELETE FROM orders…\" has no WHERE and changes every row; run it? y/n")
        );
        assert_eq!(
            question("shop", &idle, "DROP TABLE t", 0).as_deref(),
            Some("shop: run \"DROP TABLE t\"? y/n")
        );
        assert_eq!(question("shop", &idle, "SELECT 1", 0), None);
        let long = format!("UPDATE t SET a = '{}'", "x".repeat(80));
        let asked = question("shop", &idle, &long, 0).unwrap_or_default();
        assert!(
            asked.contains(&format!("\"{}…\"", &long[..SHOWN])),
            "{asked}"
        );
        let read_only = SessionView {
            read_only: true,
            ..idle
        };
        assert_eq!(question("shop", &read_only, "DROP TABLE t", 0), None);
    }

    #[test]
    fn mysql_asks_before_a_commit_of_its_own_in_manual_mode() {
        let open = session(Dialect::Mysql, Commit::Manual, Transaction::Open);
        let idle = session(Dialect::Mysql, Commit::Manual, Transaction::Idle);
        let auto = session(Dialect::Mysql, Commit::Auto, Transaction::Open);
        let commits = "shop: \"CREATE TABLE u (a int)\" commits the open transaction; run it? y/n";
        assert_eq!(
            question("shop", &open, "CREATE TABLE u (a int)", 0).as_deref(),
            Some(commits)
        );
        assert_eq!(question("shop", &idle, "CREATE TABLE u (a int)", 0), None);
        assert_eq!(
            question("shop", &idle, "CREATE TABLE u (a int)", 1).as_deref(),
            Some(commits),
            "after a statement of the same run"
        );
        assert_eq!(question("shop", &auto, "CREATE TABLE u (a int)", 1), None);
        let postgres = session(Dialect::Postgres, Commit::Manual, Transaction::Open);
        assert_eq!(
            question("shop", &postgres, "CREATE TABLE u (a int)", 1),
            None
        );
    }

    #[test]
    fn marks_move_with_edits_and_know_when_one_touched_them() {
        let mut marks = SqlMarks::default();
        let a = marks.add(0, 8);
        let b = marks.add(10, 18);
        marks.set_error(b);
        let edit = |marks: &mut SqlMarks, at: usize, text: &str| {
            let changes = ChangeSet::from_edits(30, [querion_core::Edit::insert(at, text)])
                .unwrap_or_else(|err| panic!("{err}"));
            marks.edited(&changes);
        };
        edit(&mut marks, 9, "xx");
        assert_eq!(marks.untouched(a), Some((0, 8)));
        assert_eq!(marks.untouched(b), Some((12, 20)));
        assert!(!marks.error_touched);
        edit(&mut marks, 4, "y");
        assert_eq!(marks.untouched(a), None);
        assert_eq!(marks.untouched(b), Some((13, 21)));
        assert!(!marks.error_touched);
        edit(&mut marks, 21, "z");
        assert!(marks.error_touched, "at its end");
    }
}
