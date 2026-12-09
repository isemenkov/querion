use std::collections::VecDeque;
use std::fmt::Write as _;

use querion_core::{Rope, Selection};
use querion_db_protocol::{
    Cell, Commit, FromHelper, KeyringItem, Of, RunId, SessionId, Sql, Transaction,
};
use querion_sql::Dialect;

use super::console::RollbackThen;
use super::grid::{GRID_AHEAD, Grid, thousands};
use super::{
    FILE_HISTORY, Link, NOT_OPEN, Purpose, Run, RunKind, State, connection, console, counted,
    elapsed, error_text, one_line, shown_name,
};
use crate::cursor::cursor_position;
use crate::document::{DocumentId, ReadOnly};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::input::KeyPress;
use crate::mode::Mode;
use crate::picker::{self, CellStyle, Item, PickerKind, Target};
use crate::prompt::{self, Prompt, PromptKind};
use crate::request::Request;
use crate::view::ViewId;
use crate::window::WindowId;

impl Editor {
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
    pub(super) fn database_statement_prompt(&mut self) {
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
            console::RunIn::Session(session),
            vec![console::Piece {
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
    pub(super) fn focused_run(&self) -> Option<RunId> {
        self.database.run_of(self.focused_view().document)
    }

    /// `database_more`: the focused result's next `count` pages, else the
    /// newest result's.
    pub(super) fn read_more(&mut self, count: usize) {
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
    pub(super) fn cancel_statement(&mut self) {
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
    pub(super) fn nothing_to_cancel(&mut self) {
        match self.export_to_cancel(false) {
            Some(run) => self.requests.push(Request::DatabaseCancel { run }),
            None => self.set_message("no statement is running"),
        }
    }

    /// `database_disconnect`: the session of the focused console or
    /// result, else the one opened last; one with an open transaction
    /// asks first.
    pub(super) fn disconnect(&mut self) {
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
    pub(super) fn restart_database(&mut self) {
        self.exports_ended("the database helper was stopped");
        self.edits_ended("the database helper was stopped");
        self.database.end_all("the database helper was stopped");
        self.tree_reset();
        self.database_questions_end(None);
        self.database.passwords_for = None;
        self.requests.push(Request::DatabaseRestart);
        self.set_message("connections closed; database_open starts the helper again");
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
        self.edits_ended(message);
        self.open_offer();
    }

    /// `document` closed: its run needs no more pages; a console's
    /// session closes, its transaction rolled back.
    pub(crate) fn database_result_closed(&mut self, document: DocumentId) {
        self.console_closed(document);
        self.edit_document_closed(document);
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

    pub(super) fn helper_message(&mut self, message: FromHelper) {
        if self.test_message(&message)
            || self.tree_message(&message)
            || self.export_message(&message)
            || self.edit_message(&message)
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
            | FromHelper::Exported { .. }
            | FromHelper::Applied { .. }
            | FromHelper::NotApplied { .. }
            | FromHelper::Review { .. } => {}
            FromHelper::Opened { session, server } => self.session_opened(session, &server),
            FromHelper::Lost { session, reason } => self.session_lost(session, &reason),
            FromHelper::State {
                session,
                transaction,
                commit,
            } => self.session_state(session, transaction, commit),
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

    fn session_state(&mut self, session: SessionId, transaction: Transaction, commit: Commit) {
        if let Some(open) = self.database.session_mut(session) {
            open.transaction = transaction;
            open.access.commit = commit;
        }
    }

    /// The session is gone for `reason`; `said` of its name is said in
    /// its window.
    pub(super) fn session_ended(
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

    pub(super) fn session_opened(&mut self, session: SessionId, server: &str) {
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
    pub(super) fn session_notice(&mut self, session: SessionId, text: &str) {
        if let Some(open) = self.database.session(session) {
            let text = format!("{}: {}", open.name, one_line(text));
            let window = open.window;
            self.log_database(&text);
            self.say_in(window, text);
        }
    }

    /// The session lost its server, and with it any transaction.
    pub(super) fn session_lost(&mut self, session: SessionId, reason: &str) {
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
    pub(super) fn link_to(
        &mut self,
        id: SessionId,
        link: Link,
        text: impl FnOnce(&str, Link) -> String,
    ) {
        if let Some(session) = self.database.session_mut(id) {
            let text = text(&session.name, session.link);
            session.link = link;
            let window = session.window;
            self.say_in(window, text);
        }
    }

    /// `database_forget_password`: asks the helper for the passwords.
    pub(super) fn forget_password_picker(&mut self) {
        self.database.passwords_for = Some(self.window.id);
        self.requests.push(Request::DatabasePasswords);
    }

    /// The picker of the passwords in the keyring.
    pub(super) fn pick_password(&mut self, items: Vec<KeyringItem>) {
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

    pub(super) fn run_ended(&mut self, id: RunId, reason: &str) {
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

    pub(super) fn run_done(&mut self, id: RunId, affected: Option<u64>, elapsed_us: u64) {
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
                RunKind::Statement => {
                    console::done_text(&run.sql, dialect, affected, &elapsed(elapsed_us))
                }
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
    pub(super) fn take_rows(&mut self, id: RunId, rows: Vec<Vec<Cell>>, more: bool) {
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
            if let Some(doc) = self.store.document_mut(document)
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
        let (mut grid, text, capped) = Grid::new(columns, rows);
        grid.connection.clone_from(&run.connection);
        let capped = capped && (more || grid.len() < offered);
        let name = format!("result: {}", run.name);
        let document = self.open_document(Rope::from(text.as_str()), None);
        if let Some(doc) = self.store.document_mut(document) {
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
    pub(super) fn paged(&mut self, id: RunId, count: usize, more: bool, capped: bool) {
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
    pub(super) fn last_grid_line(&self, document: DocumentId) -> usize {
        self.store
            .document(document)
            .map_or(0, |doc| doc.rope.len_lines().saturating_sub(1))
    }

    /// While the run reads to the end, cursors that were on `last`, the
    /// former last line, go to the new last line, keeping their cell.
    pub(super) fn follow_grid_end(&mut self, document: DocumentId, last: usize) {
        let following = self
            .database
            .run_of(document)
            .and_then(|id| self.database.runs.get(&id))
            .is_some_and(|run| run.to_end);
        let new_last = self.last_grid_line(document);
        if !following || new_last == last {
            return;
        }
        let Some(doc) = self.store.document(document) else {
            return;
        };
        let text = doc.rope.slice(..);
        let moved: Vec<(ViewId, usize)> = self
            .store
            .views_of(document)
            .filter_map(|(id, view)| {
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
    pub(super) fn put_grid_cursor(
        &mut self,
        view: ViewId,
        document: DocumentId,
        line: usize,
        column: usize,
    ) {
        let Some(doc) = self.store.document(document) else {
            return;
        };
        let text = doc.rope.slice(..);
        let start = text.line_to_char(line);
        let len = querion_core::position::line_content_len(text, line).unwrap_or_default();
        let pos = start + column.min(len.saturating_sub(1));
        let range = crate::cursor::place(text, pos, self.window.mode);
        if let Some(v) = self.store.view_mut(view) {
            v.selection = Selection::single(range.anchor, range.head);
            v.sticky = None;
        }
        self.scroll_to_cursor(view);
    }

    /// The row count the status line shows for the grid `document`:
    /// `1 200+ rows` while more can be read.
    #[must_use]
    pub fn grid_rows_label(&self, document: DocumentId) -> Option<String> {
        let grid = self.database.grids.get(&document)?;
        let count = thousands(grid.read_len());
        let s = if grid.read_len() == 1 { "" } else { "s" };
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
        let Some(doc) = self.store.document(document) else {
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
                self.store.document(document),
                self.database.grids.get(&document),
            ) else {
                continue;
            };
            let text = doc.rope.slice(..);
            let near = self.store.views_of(document).any(|(_, view)| {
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
    pub(super) fn show_result(&mut self, document: DocumentId, from: (ViewId, DocumentId)) {
        let here = (self.window.focused, self.focused_view().document);
        let shows_result = self.database.run_of(here.1).is_some();
        if self.window.mode != Mode::Insert
            && here.0 == from.0
            && (here.1 == from.1 || shows_result)
        {
            self.show_document(document).ok();
        }
    }
}
