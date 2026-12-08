//! PostgreSQL. On a read-only connection a statement runs in a read-only
//! transaction of its own; on a read-write one in the transaction that is
//! open, one begun for it in manual commit mode. A query runs through a
//! cursor, and its values are the server's text.

mod connect;
mod stream;

use std::future::{Future, pending, ready};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::BytesMut;
use futures_util::StreamExt;
use querion_db_protocol::{
    Access, Apply, Cell, Class, Column, Commit, Error, Export, FromHelper, Origin, PAGE_ROWS,
    PAGE_WEIGHT, ReadBack, RunId, Server, Sql, Table, fit_row, row_weight,
};
use querion_sql::{Action, Dialect, action, controls_transaction, statements};
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::time::{sleep_until, timeout};
use tokio_postgres::error::SqlState;
use tokio_postgres::types::{Format, IsNull, Kind, ToSql, Type, to_sql_checked};
use tokio_postgres::{Client, SimpleQueryMessage, SimpleQueryStream};

use crate::answers::{After, Answers, Ended, Wait};
use crate::apply::{self as changes, Failure, Kind as Change, Statement};
use crate::engine::{Event, ServerSession, Start, serve_with};
use crate::export::{self, Generated, Insert, ONLY_QUERIES, Stop, Value};
use crate::secret::{self, Account, Engine, Files, Opened, Password, Refused};
use crate::session::{IDLE, Look, Mailbox};
use crate::sqlite::{OPEN, OUTSIDE};
use crate::ways;
use connect::{Live, error_of};
use stream::Transaction;

/// The snapshot, which the query takes, keeps the transaction read-only
/// for good; the encoding is the one the driver reads.
const BEGIN: &str = "BEGIN READ ONLY; SET LOCAL client_encoding = 'UTF8'; SELECT 1";
const CURSOR: &str = "\"querion cursor\"";
/// An export's transaction: the rows and the table's columns are read in
/// one snapshot, and `bytea` comes as hex.
const EXPORT_BEGIN: &str = "BEGIN READ ONLY ISOLATION LEVEL REPEATABLE READ; \
     SET LOCAL client_encoding = 'UTF8'; SET LOCAL bytea_output = 'hex'; SELECT 1";
/// Rows an export fetches at once, fewer when they are heavy.
const EXPORT_FETCH: usize = 1000;
/// The bytes of values an export's fetch is kept near.
const EXPORT_WEIGHT: usize = 8 * 1024 * 1024;
/// How long the end of a transaction is waited for.
const END_WAIT: Duration = Duration::from_secs(30);
/// How long a statement being stopped holds up a closing session, and a
/// closed connection its end.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
const LEFT: &str = "the statement left its read-only transaction; the connection was closed";
/// `active_sql_transaction`: the statement cannot run in a transaction.
const IN_TRANSACTION: &str = "25001";

pub(crate) fn serve(server: &Server, access: Access, mailbox: &Mailbox) {
    serve_with::<Session<'_>>(server, access, mailbox, Files::from_env(), IDLE);
}

struct Session<'a> {
    server: &'a Server,
    access: Access,
    account: Account,
    files: Files,
    mailbox: &'a Mailbox,
    runtime: Runtime,
    /// Told of each post.
    posted: Arc<Notify>,
    /// Told when the running statement is to stop.
    stopped: Arc<Notify>,
    idle: Duration,
    /// `None` while the session is lost.
    live: Option<Live>,
    password: Option<Password>,
}

/// How far the transaction of a run is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Begun {
    No,
    Sent,
    Yes,
}

/// How a run ended, before its transaction does.
struct Ran {
    ended: Ended,
    begun: Begun,
    /// Whether what the statement set for the session is kept.
    commit: bool,
    /// What was not read to its end.
    rows: Option<Rows>,
    /// Why the connection is gone, when it is.
    lost: Option<String>,
    /// Whether the cursor was declared.
    declared: bool,
}

/// How the transaction of a run ended.
enum Finished {
    Ok,
    Refused(Error),
    /// It was not the one that was begun.
    Left,
    Lost(String),
}

impl<'a> ServerSession<'a> for Session<'a> {
    const ENGINE: Engine = Engine::Postgres;

    fn start(start: Start<'a>) -> Self {
        let Start {
            server,
            access,
            account,
            files,
            mailbox,
            runtime,
            posted,
            stopped,
            idle,
        } = start;
        Self {
            server,
            access,
            account,
            files,
            mailbox,
            runtime,
            posted,
            stopped,
            idle,
            live: None,
            password: None,
        }
    }

    /// Opens the session; false when it did not.
    fn open(&mut self) -> bool {
        let opened = secret::open(&self.account, &self.files, self.mailbox, |password| {
            self.connect(password)
        });
        self.up(opened)
    }

    fn next_event(&mut self) -> Event {
        self.next(None)
    }

    /// Runs a statement and serves its pages until it ends.
    fn execute(&mut self, run: RunId, sql: &Sql) -> After {
        let mailbox = self.mailbox;
        let mut answers = Answers::new(mailbox, run);
        let tell = |(message, after): Ended| {
            if let Some(message) = message {
                mailbox.end(run, &message);
            }
            after
        };
        let read_only = self.access.read_only;
        if let Some(error) = refusal(&sql.0, read_only) {
            return tell(answers.failed(error));
        }
        if answers.timed(|| ()).is_none() {
            return tell(answers.cancelled());
        }
        match self.reconnect(run) {
            Ok(true) => {}
            Ok(false) => return After::Next,
            Err(()) => return After::Close,
        }
        let own = !read_only && self.own_transaction(&sql.0);
        let begin = if read_only {
            Some(BEGIN)
        } else {
            own.then_some("BEGIN")
        };
        let Ran {
            ended,
            begun,
            commit,
            rows,
            lost,
            declared,
        } = self.run(&mut answers, &sql.0, begin);
        let kept = !matches!(
            ended.0,
            Some(FromHelper::Failed { .. } | FromHelper::Cancelled { .. })
        );
        let finished = match lost {
            Some(reason) => Finished::Lost(reason),
            None if read_only => self.finish(begun, commit, rows),
            None => {
                let ending = Ending {
                    own: own && begun != Begun::No,
                    commit: self.access.commit,
                    kept,
                    declared,
                };
                self.finish_writing(ending, rows)
            }
        };
        let ended = match ended {
            (Some(FromHelper::Failed { of, mut error }), after)
                if own && error.code.as_deref() == Some(IN_TRANSACTION) =>
            {
                error.hint.get_or_insert_with(|| OUTSIDE.to_owned());
                (Some(FromHelper::Failed { of, error }), after)
            }
            ended => ended,
        };
        if !matches!(finished, Finished::Lost(_) | Finished::Left) {
            self.report();
        }
        match finished {
            Finished::Ok => tell(ended),
            Finished::Refused(error) => tell(answers.failed(error)),
            Finished::Left => {
                // What the transaction guards against may have happened.
                tell(answers.failed(Error::new(LEFT)));
                self.live = None;
                mailbox.closed(LEFT.to_owned());
                After::Close
            }
            Finished::Lost(reason) => {
                let after = tell(if commit {
                    answers.failed(Error::new(&reason))
                } else {
                    ended
                });
                self.lose(reason);
                after
            }
        }
    }

    /// Reads part of the schema; false when the session closes.
    fn schema(&mut self, run: RunId, read: &querion_db_protocol::SchemaRead) -> bool {
        match self.reconnect(run) {
            Ok(true) => {}
            Ok(false) => return true,
            Err(()) => return false,
        }
        let Some(live) = &self.live else {
            return true;
        };
        let found = self
            .runtime
            .block_on(crate::introspect::postgres::read(&live.client, read));
        crate::introspect::answer(self.mailbox, run, found);
        true
    }

    /// Writes a query's rows to the export's file, in a read-only
    /// transaction of its own.
    fn export(&mut self, run: RunId, export: &Export) -> After {
        let mailbox = self.mailbox;
        let mut answers = Answers::new(mailbox, run);
        let tell = |(message, after): Ended| {
            if let Some(message) = message {
                mailbox.end(run, &message);
            }
            after
        };
        let sql = export.sql.0.as_str();
        if let Some(error) = refusal(sql, true) {
            return tell(answers.failed(error));
        }
        if action(sql) != Action::Query {
            return tell(answers.failed(Error::new(ONLY_QUERIES)));
        }
        if answers.timed(|| ()).is_none() {
            return tell(answers.cancelled());
        }
        match self.reconnect(run) {
            Ok(true) => {}
            Ok(false) => return After::Next,
            Err(()) => return After::Close,
        }
        let mut begun = Begun::No;
        let written = self.timed(&mut answers, async |client| {
            begun = Begun::Sent;
            client
                .batch_execute(EXPORT_BEGIN)
                .await
                .map_err(|err| Fault::of(&err, 0))?;
            begun = Begun::Yes;
            write_export(client, mailbox, run, export).await
        });
        let ended = match written {
            Ok(written) => answers.exported(written),
            Err(ended) => *ended,
        };
        match self.finish(begun, false, None) {
            Finished::Ok | Finished::Refused(_) => tell(ended),
            Finished::Left => {
                tell(answers.failed(Error::new(LEFT)));
                self.live = None;
                mailbox.closed(LEFT.to_owned());
                After::Close
            }
            Finished::Lost(reason) => {
                let after = tell(ended);
                self.lose(reason);
                after
            }
        }
    }

    /// Applies changes of a table's rows, all or none: in a transaction
    /// of their own, or under a savepoint of the one open.
    fn apply(&mut self, run: RunId, apply: &Apply) -> After {
        let mailbox = self.mailbox;
        let mut answers = Answers::new(mailbox, run);
        let tell = |(message, after): Ended| {
            if let Some(message) = message {
                mailbox.end(run, &message);
            }
            after
        };
        let engine = querion_db_protocol::Engine::Postgres;
        let statements = match changes::statements(engine, apply) {
            Ok(statements) => statements,
            Err(error) => return tell(answers.failed(error)),
        };
        if answers.timed(|| ()).is_none() {
            return tell(answers.cancelled());
        }
        match self.reconnect(run) {
            Ok(true) => {}
            Ok(false) => return After::Next,
            Err(()) => return After::Close,
        }
        if let Some(error) = changes::refusal(apply, self.access.read_only, self.transaction()) {
            return tell(answers.failed(error));
        }
        let frame = changes::frame(apply.inside, engine);
        let mut begun = false;
        let done = self.timed(&mut answers, async |client| {
            client
                .batch_execute(frame.begin)
                .await
                .map_err(|err| Fault::of(&err, 0))?;
            begun = true;
            let applied = match apply_all(client, &statements).await? {
                Ok(rows) => rows,
                Err(failure) => return Ok(Err(failure)),
            };
            match client.batch_execute(frame.keep).await {
                Ok(()) => {
                    begun = false;
                    Ok(Ok(applied))
                }
                Err(err) if err.as_db_error().is_some() && !apply.inside => {
                    begun = false;
                    Ok(Err(Failure::around(error_of(&err, 0))))
                }
                Err(err) => Err(Fault::of(&err, 0)),
            }
        });
        if begun && let Some(live) = &self.live {
            let client = &live.client;
            let undo = async {
                for sql in frame.undo {
                    client.batch_execute(sql).await?;
                }
                Ok::<(), tokio_postgres::Error>(())
            };
            self.runtime
                .block_on(async { timeout(END_WAIT, undo).await })
                .ok();
        }
        let ended = match done {
            Ok(Ok(rows)) => answers.applied(rows),
            Ok(Err(Failure { change, error })) => answers.not_applied(change, error),
            Err(ended) => *ended,
        };
        if self
            .live
            .as_ref()
            .is_some_and(|live| live.client.is_closed())
        {
            let after = tell(ended);
            self.lose("the connection was lost; nothing was applied".to_owned());
            return after;
        }
        self.report();
        tell(ended)
    }

    fn set_commit(&mut self, to: Commit) {
        if self.access.read_only {
            return;
        }
        let open = self.transaction() != querion_db_protocol::Transaction::Idle;
        if open && to != self.access.commit {
            self.mailbox.notice(OPEN.to_owned());
        } else {
            self.access.commit = to;
        }
        self.report();
    }

    fn is_live(&self) -> bool {
        self.live.is_some()
    }

    fn lose(&mut self, reason: String) {
        self.live = None;
        self.mailbox.lost(reason);
    }

    /// Says goodbye to the server.
    fn close(&mut self) {
        if let Some(Live { client, driver, .. }) = self.live.take() {
            drop(client);
            let wait = async { timeout(CLOSE_WAIT, driver).await };
            self.runtime.block_on(wait).ok();
        }
    }
}

impl Session<'_> {
    fn up(&mut self, opened: Option<Opened<Live>>) -> bool {
        let Some(Opened {
            connection,
            password,
        }) = opened
        else {
            return false;
        };
        self.live = Some(connection);
        self.password = password;
        true
    }

    fn connect(&self, password: Option<&Password>) -> Result<(Live, String), Refused> {
        let notices = self.mailbox.notices();
        let read_only = self.access.read_only;
        let server = ways::current(self.server, self.mailbox.ways());
        self.runtime.block_on(async {
            let connected = connect::connect(&server, &self.account, password, &notices, read_only);
            tokio::select! {
                connected = connected => connected,
                () = self.closing() => Err(Refused::Other(Error::new("cancelled"))),
            }
        })
    }

    /// Ends when the session closes.
    async fn closing(&self) {
        while !self.mailbox.canceller().is_closing() {
            self.posted.notified().await;
        }
    }

    /// The transaction the server is in, as Querion is told it.
    fn transaction(&self) -> querion_db_protocol::Transaction {
        use querion_db_protocol::Transaction as Told;
        match self.live.as_ref().map(|live| live.state.get()) {
            Some(Transaction::Open) => Told::Open,
            Some(Transaction::Failed) => Told::Failed,
            _ => Told::Idle,
        }
    }

    fn report(&self) {
        if !self.access.read_only {
            self.mailbox.state(self.transaction(), self.access.commit);
        }
    }

    /// Whether a statement of a read-write session gets a transaction
    /// begun for it: none is open, and it is in manual mode or a query,
    /// whose cursor needs one.
    fn own_transaction(&self, sql: &str) -> bool {
        let idle = self
            .live
            .as_ref()
            .is_some_and(|live| live.state.get() == Transaction::Idle);
        idle && !controls_transaction(sql, Dialect::Postgres)
            && (self.access.commit == Commit::Manual || action(sql) == Action::Query)
    }

    /// Waits for mail, the connection being served meanwhile.
    fn next(&mut self, until: Option<Instant>) -> Event {
        let Self {
            mailbox,
            runtime,
            posted,
            live,
            ..
        } = self;
        runtime.block_on(async {
            loop {
                match mailbox.look() {
                    Look::Mail(mail) => return Event::Mail(mail),
                    Look::Closed => return Event::Closed,
                    Look::Nothing => {}
                }
                let lost = async {
                    match live {
                        Some(live) => gone((&mut live.driver).await),
                        None => pending().await,
                    }
                };
                let idle = async {
                    match until {
                        Some(until) => sleep_until(until.into()).await,
                        None => pending().await,
                    }
                };
                tokio::select! {
                    () = posted.notified() => {}
                    reason = lost => return Event::Lost(reason),
                    () = idle => return Event::Idle,
                }
            }
        })
    }

    /// Connects a lost session again for `run`; false when the run ended
    /// without, `Err` when the session closes.
    fn reconnect(&mut self, run: RunId) -> Result<bool, ()> {
        if self.live.is_some() {
            return Ok(true);
        }
        let mailbox = self.mailbox;
        mailbox.connecting();
        let kept = self.password.clone();
        let connect = |password: Option<&Password>| self.connect(password);
        match secret::reopen(&self.account, &self.files, mailbox, kept.as_ref(), connect) {
            Ok(opened) => {
                if self.up(opened) {
                    Ok(true)
                } else {
                    Err(())
                }
            }
            Err(error) => {
                let reason = error.message.clone();
                let of = querion_db_protocol::Of::Run(run);
                mailbox.end(run, &FromHelper::Failed { of, error });
                self.lose(reason);
                Ok(false)
            }
        }
    }

    /// Runs a statement, after `opening` when there is one.
    fn run(&mut self, answers: &mut Answers<'_>, sql: &str, opening: Option<&str>) -> Ran {
        let mut begun = Begun::No;
        let started = self.timed(answers, async |client| {
            if let Some(begin) = opening {
                begun = Begun::Sent;
                client
                    .batch_execute(begin)
                    .await
                    .map_err(|err| Fault::of(&err, 0))?;
                begun = Begun::Yes;
            }
            start(client, sql).await
        });
        let mut declared = false;
        let ran = |ended, rows, lost, declared| Ran {
            ended,
            begun,
            commit: false,
            rows,
            lost,
            declared,
        };
        let (columns, mut rows, mut page) = match started {
            Ok(started) => started,
            Err(ended) => return ran(*ended, None, None, declared),
        };
        declared = rows.cursor;
        // A transaction of auto mode, for a cursor, is never the user's.
        if opening.is_none() || self.access.commit == Commit::Manual {
            self.report();
        }
        let run = answers.run;
        let shown = !columns.is_empty();
        if shown {
            self.mailbox.send(&FromHelper::Columns { run, columns });
        }
        loop {
            if !shown {
                break;
            }
            let more = page.more;
            self.mailbox.send(&FromHelper::Rows {
                run,
                rows: page.rows,
                more,
            });
            if !more {
                break;
            }
            match self.wait(answers) {
                Waited::More => {}
                Waited::Ended(ended) => return ran(*ended, Some(rows), None, declared),
                Waited::Lost(reason) => {
                    let failed = answers.failed(Error::new(&reason));
                    return ran(failed, None, Some(reason), declared);
                }
            }
            page = match self.timed(answers, async |client| rows.page(client).await) {
                Ok(page) => page,
                Err(ended) => return ran(*ended, None, None, declared),
            };
        }
        let affected = changes_rows(sql).then_some(rows.affected).flatten();
        Ran {
            commit: true,
            ..ran(answers.done(affected), None, None, declared)
        }
    }

    /// Runs `work` on the connection and stops it when the run is
    /// cancelled; how the run ended when it did not succeed.
    fn timed<T>(
        &mut self,
        answers: &mut Answers<'_>,
        work: impl AsyncFnOnce(&Client) -> Result<T, Fault>,
    ) -> Result<T, Box<Ended>> {
        let Some(live) = &self.live else {
            return Err(Box::new(
                answers.failed(Error::new("the connection is closed")),
            ));
        };
        // One told after the last work was done.
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                () = self.stopped.notified() => {}
                () = ready(()) => {}
            }
        });
        live.reset_notices();
        let guard = Guard {
            live,
            stopped: &self.stopped,
            mailbox: self.mailbox,
        };
        let runtime = &self.runtime;
        let done = answers.timed(|| runtime.block_on(guard.run(work(&live.client))));
        match done {
            None => Err(Box::new(answers.cancelled())),
            Some(Some(Ok(done))) => Ok(done),
            Some(Some(Err(Fault { error, stopped }))) => {
                let cancelled = stopped && self.mailbox.canceller().was_cancelled(answers.run);
                Err(Box::new(if cancelled {
                    answers.cancelled()
                } else {
                    answers.failed(error)
                }))
            }
            Some(None) => {
                self.live = None;
                Err(Box::new((None, After::Close)))
            }
        }
    }

    /// Waits until the next page is asked for or the result is closed.
    fn wait(&mut self, answers: &Answers<'_>) -> Waited {
        let until = Instant::now() + self.idle;
        loop {
            return match self.next(Some(until)) {
                Event::Mail(mail) => match answers.take(mail) {
                    Some(Wait::More) => Waited::More,
                    Some(Wait::Ended(ended)) => Waited::Ended(ended),
                    None => continue,
                },
                Event::Closed => Waited::Ended(Box::new((None, After::Close))),
                Event::Idle => Waited::Ended(Box::new(answers.idle())),
                Event::Lost(reason) => {
                    self.live = None;
                    Waited::Lost(reason)
                }
            };
        }
    }

    /// Ends the transaction of a run.
    fn finish(&mut self, begun: Begun, commit: bool, rows: Option<Rows>) -> Finished {
        let Self { runtime, live, .. } = self;
        let Some(live) = live else {
            return Finished::Ok;
        };
        if begun == Begun::No {
            return Finished::Ok;
        }
        let finished = runtime.block_on(async {
            let end = end(live, begun, commit, rows);
            timeout(END_WAIT, end).await
        });
        match finished {
            Ok(Some(finished)) => finished,
            Ok(None) => {
                let ended = runtime.block_on(async { timeout(CLOSE_WAIT, &mut live.driver).await });
                Finished::Lost(ended.map_or_else(|_| "the connection failed".to_owned(), gone))
            }
            Err(_) => Finished::Lost("the server does not answer".to_owned()),
        }
    }
}

/// How a run of a read-write session ends.
#[derive(Clone, Copy)]
struct Ending {
    /// A transaction was begun for it.
    own: bool,
    commit: Commit,
    /// It neither failed nor was cancelled.
    kept: bool,
    /// Its cursor was declared.
    declared: bool,
}

impl Session<'_> {
    /// Ends a run of a read-write session: what is left of its rows read,
    /// the transaction begun for it committed in auto mode when the run
    /// was kept, else rolled back, or in manual mode rolled back when it
    /// was not kept; in a transaction that goes on, its cursor closed.
    fn finish_writing(&mut self, ending: Ending, rows: Option<Rows>) -> Finished {
        let Self { runtime, live, .. } = self;
        let Some(live) = live else {
            return Finished::Ok;
        };
        let finished = runtime.block_on(async {
            let end = end_writing(live, ending, rows);
            timeout(END_WAIT, end).await
        });
        match finished {
            Ok(Some(finished)) => finished,
            Ok(None) => {
                let ended = runtime.block_on(async { timeout(CLOSE_WAIT, &mut live.driver).await });
                Finished::Lost(ended.map_or_else(|_| "the connection failed".to_owned(), gone))
            }
            Err(_) => Finished::Lost("the server does not answer".to_owned()),
        }
    }
}

/// `Session::finish_writing` on the connection; `None` when it is gone.
async fn end_writing(live: &Live, ending: Ending, rows: Option<Rows>) -> Option<Finished> {
    let Ending {
        own,
        commit,
        kept,
        declared,
    } = ending;
    let auto = commit == Commit::Auto;
    let client = &live.client;
    // Stopping the statement would fail the transaction it is in.
    if let Some(mut rows) = rows {
        rows.drain().await;
    }
    if !kept {
        client.batch_execute("").await.ok()?;
    }
    let open = live.state.get() == Transaction::Open;
    let end = match (own, auto) {
        (true, true) if kept && open => Some("COMMIT"),
        (true, true) => Some("ROLLBACK"),
        (true, false) if !kept => Some("ROLLBACK"),
        _ => None,
    };
    if let Some(sql) = end {
        return match client.batch_execute(sql).await {
            Ok(()) => Some(Finished::Ok),
            Err(err) if err.as_db_error().is_some() && sql == "COMMIT" => {
                Some(Finished::Refused(error_of(&err, 0)))
            }
            Err(_) => None,
        };
    }
    if declared && open {
        let close = format!("CLOSE {CURSOR}");
        match client.batch_execute(&close).await {
            Err(err) if err.as_db_error().is_none() => return None,
            _ => {}
        }
    }
    Some(Finished::Ok)
}

/// Ends the transaction of a run; `None` when the connection is gone.
async fn end(live: &Live, begun: Begun, commit: bool, rows: Option<Rows>) -> Option<Finished> {
    let client = &live.client;
    if rows.as_ref().is_some_and(|rows| !rows.is_read()) {
        live.cancel().send().await.ok();
    }
    drop(rows);
    if !commit {
        // The state of a statement that failed or was dropped is known
        // once the server answers the next one.
        client.batch_execute("").await.ok()?;
    }
    match (live.state.get(), begun) {
        (Transaction::Open | Transaction::Failed, _) => {}
        (Transaction::Idle, Begun::Sent) => return Some(Finished::Ok),
        _ if client.is_closed() => return None,
        _ => return Some(Finished::Left),
    }
    let sql = if commit { "COMMIT" } else { "ROLLBACK" };
    match client.batch_execute(sql).await {
        Ok(()) if live.state.get() == Transaction::Idle => Some(Finished::Ok),
        Ok(()) => Some(Finished::Left),
        Err(err) if commit && err.as_db_error().is_some() => {
            Some(Finished::Refused(error_of(&err, 0)))
        }
        Err(_) => None,
    }
}

enum Waited {
    More,
    Ended(Box<Ended>),
    Lost(String),
}

/// Why a connection ended.
fn gone(ended: Result<String, tokio::task::JoinError>) -> String {
    ended.unwrap_or_else(|_| "the database driver failed".to_owned())
}

/// Stops the work on a connection when its run is cancelled.
struct Guard<'a> {
    live: &'a Live,
    stopped: &'a Notify,
    mailbox: &'a Mailbox,
}

impl Guard<'_> {
    /// `None` when the session closes and the work does not stop.
    async fn run<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut work = pin!(work);
        loop {
            tokio::select! {
                biased;
                done = &mut work => return Some(done),
                () = self.stopped.notified() => {}
            }
            let closing = self.mailbox.canceller().is_closing();
            let mut stop = pin!(self.live.cancel().send());
            let stopped = tokio::select! {
                done = &mut work => {
                    stop.await.ok();
                    return Some(done);
                }
                stopped = &mut stop => stopped,
            };
            if closing {
                return timeout(CLOSE_WAIT, work).await.ok();
            }
            if let Err(error) = stopped {
                let text = format!("cannot cancel the statement: {}", error.message);
                self.mailbox.notice(text);
            }
        }
    }
}

/// Why work on a connection failed.
struct Fault {
    error: Error,
    /// The server stopped it.
    stopped: bool,
}

impl Fault {
    /// Of a statement sent after `prefix` characters of Querion's.
    fn of(err: &tokio_postgres::Error, prefix: usize) -> Self {
        Self {
            error: error_of(err, prefix),
            stopped: err.code() == Some(&SqlState::QUERY_CANCELED),
        }
    }

    const fn own(error: Error) -> Self {
        Self {
            error,
            stopped: false,
        }
    }
}

impl Fault {
    fn stop(stop: Stop) -> Self {
        match stop {
            Stop::Cancelled => Self {
                error: Error::new("cancelled"),
                stopped: true,
            },
            Stop::Failed(error) => Self::own(error),
        }
    }
}

/// Reads a query's rows through a cursor, a fetch at a time, into the
/// export's file; the rows and bytes written.
async fn write_export(
    client: &Client,
    mailbox: &Mailbox,
    run: RunId,
    export: &Export,
) -> Result<(u64, u64), Fault> {
    let sql = export.sql.0.as_str();
    let statement = client
        .prepare(sql)
        .await
        .map_err(|err| Fault::of(&err, 0))?;
    if !statement.params().is_empty() {
        let error = "the statement has parameters without values";
        return Err(Fault::own(Error::new(error)));
    }
    let columns = columns(client, statement.columns()).await?;
    drop(statement);
    if columns.is_empty() {
        return Err(Fault::own(Error::new(ONLY_QUERIES)));
    }
    let table = export::table(export, &columns).map_err(Fault::own)?;
    let generated = match &table {
        Some(table) => generated(client, table).await?,
        None => Generated::default(),
    };
    let into = Insert {
        table: table.as_ref(),
        generated: &generated,
        dialect: Dialect::Postgres,
    };
    let mut writing =
        export::Run::start(mailbox, run, export, &columns, into).map_err(Fault::own)?;
    let declare = format!("DECLARE {CURSOR} NO SCROLL CURSOR FOR ");
    client
        .batch_execute(&format!("{declare}{sql}"))
        .await
        .map_err(|err| Fault::of(&err, declare.len()))?;
    let classes: Vec<Class> = columns.iter().map(|column| column.class).collect();
    let mut count = EXPORT_FETCH;
    loop {
        let stream = client
            .simple_query_raw(&fetch(count))
            .await
            .map_err(|err| Fault::of(&err, 0))?;
        let mut stream = pin!(stream);
        let (mut got, mut weight) = (0, 0);
        while let Some(message) = stream.next().await {
            let SimpleQueryMessage::Row(row) = message.map_err(|err| Fault::of(&err, 0))? else {
                continue;
            };
            got += 1;
            let values = classes
                .iter()
                .enumerate()
                .map(|(n, class)| {
                    let text = row.try_get(n)?;
                    weight += text.map_or(0, str::len);
                    Ok(export_value(text, *class))
                })
                .collect::<Result<Vec<Value<'_>>, tokio_postgres::Error>>()
                .map_err(|err| Fault::of(&err, 0))?;
            writing.row(&values).map_err(Fault::stop)?;
        }
        writing.look().map_err(Fault::stop)?;
        if got < count {
            break;
        }
        count = (EXPORT_WEIGHT / (weight / got).max(1)).clamp(1, EXPORT_FETCH);
    }
    writing.finish().map_err(Fault::own)
}

/// A value of the server's text, as its column's class reads it.
fn export_value(text: Option<&str>, class: Class) -> Value<'_> {
    let Some(text) = text else {
        return Value::Null;
    };
    match (class, text) {
        (Class::Number, _) => Value::Number(text.into()),
        (Class::Bool, "t") => Value::Bool(true),
        (Class::Bool, "f") => Value::Bool(false),
        (Class::Json, _) => Value::Json(text.into()),
        (Class::Binary, _) => export::hex_bytes(text).map_or_else(
            || Value::Text(text.into()),
            |bytes| Value::Bytes(bytes.into()),
        ),
        _ => Value::Text(text.into()),
    }
}

/// The columns of a table an `INSERT` cannot give values: generated
/// ones from PostgreSQL 12, identities always generated from 10.
async fn generated(client: &Client, table: &Table) -> Result<Generated, Fault> {
    let fault = |err: tokio_postgres::Error| Fault::of(&err, 0);
    let version: i32 = client
        .query_one(
            "SELECT pg_catalog.current_setting('server_version_num')::pg_catalog.int4",
            &[],
        )
        .await
        .map_err(fault)?
        .get(0);
    let generated = if version >= 120_000 {
        "a.attgenerated OPERATOR(pg_catalog.<>) ''"
    } else {
        "false"
    };
    let identity = if version >= 100_000 {
        "a.attidentity OPERATOR(pg_catalog.=) 'a'"
    } else {
        "false"
    };
    let sql = format!(
        "SELECT a.attname::pg_catalog.text, {generated}, {identity} \
         FROM pg_catalog.pg_attribute a \
         WHERE a.attrelid OPERATOR(pg_catalog.=) (CASE WHEN $1::pg_catalog.text IS NULL \
         THEN pg_catalog.quote_ident($2::pg_catalog.text) \
         ELSE pg_catalog.format('%I.%I', $1::pg_catalog.text, $2::pg_catalog.text) END\
         )::pg_catalog.regclass \
         AND a.attnum OPERATOR(pg_catalog.>) 0 AND NOT a.attisdropped"
    );
    let rows = client
        .query(&sql, &[&table.schema, &table.name])
        .await
        .map_err(fault)?;
    let mut found = Generated::default();
    for row in rows {
        let name: String = row.try_get(0).map_err(fault)?;
        if row.try_get(1).map_err(fault)? {
            found.generated.insert(name.clone());
        }
        if row.try_get(2).map_err(fault)? {
            found.identity.insert(name);
        }
    }
    Ok(found)
}

/// Why a statement is not sent.
fn refusal(sql: &str, read_only: bool) -> Option<Error> {
    if sql.contains('\0') {
        return Some(Error::new("the statement has a NUL character"));
    }
    if statements(sql, Dialect::Postgres).is_empty() {
        return Some(Error::new("no statement"));
    }
    let why = match action(sql) {
        Action::Query | Action::Other => return None,
        Action::Transaction if !read_only => return None,
        Action::Transaction => "transaction control is not available on a read-only connection",
        Action::Copy => "COPY is not available",
        Action::Deallocate => {
            "not available: it would deallocate the connection's own statements too"
        }
    };
    Some(Error::new(why))
}

/// Whether a statement's count is of rows it changed.
fn changes_rows(sql: &str) -> bool {
    let first = statements(sql, Dialect::Postgres).into_iter().next();
    let keyword = first.and_then(|first| first.keyword);
    keyword.is_some_and(|range| {
        ["insert", "update", "delete", "merge", "with"]
            .iter()
            .any(|word| sql[range.clone()].eq_ignore_ascii_case(word))
    })
}

/// Starts a statement in its transaction, up to its first page; without
/// columns up to its end.
async fn start(client: &Client, sql: &str) -> Result<(Vec<Column>, Rows, Page), Fault> {
    let statement = client
        .prepare(sql)
        .await
        .map_err(|err| Fault::of(&err, 0))?;
    if !statement.params().is_empty() {
        let error = "the statement has parameters without values";
        return Err(Fault::own(Error::new(error)));
    }
    let columns = columns(client, statement.columns()).await?;
    drop(statement);
    let mut rows = if action(sql) == Action::Query && !columns.is_empty() {
        let declare = format!("DECLARE {CURSOR} NO SCROLL CURSOR FOR ");
        client
            .batch_execute(&format!("{declare}{sql}"))
            .await
            .map_err(|err| Fault::of(&err, declare.len()))?;
        Rows::of_cursor(client).await?
    } else {
        Rows::of(client, sql).await?
    };
    let page = if columns.is_empty() {
        while rows.row(client).await?.is_some() {}
        Page::default()
    } else {
        rows.page(client).await?
    };
    Ok((columns, rows, page))
}

/// The columns of a prepared statement, with their types' names and the
/// columns of tables they are.
async fn columns(
    client: &Client,
    columns: &[tokio_postgres::Column],
) -> Result<Vec<Column>, Fault> {
    if columns.is_empty() {
        return Ok(Vec::new());
    }
    let values: Vec<String> = columns
        .iter()
        .enumerate()
        .map(|(n, column)| {
            format!(
                "({n}, {}, {}, {}, {})",
                column.type_().oid(),
                column.type_modifier(),
                column.table_oid().unwrap_or(0),
                column.column_id().unwrap_or(0),
            )
        })
        .collect();
    // Names with their schemas: `search_path` is the user's. The key is
    // the primary one, else the first unique key of `NOT NULL` columns,
    // without a predicate or expressions.
    let sql = format!(
        "SELECT pg_catalog.format_type(v.type::pg_catalog.oid, v.modifier), \
         n.nspname, c.relname, a.attname, \
         a.attnum OPERATOR(pg_catalog.=) ANY (k.columns), \
         pg_catalog.cardinality(k.columns) \
         FROM (VALUES {}) AS v (n, type, modifier, relation, number) \
         LEFT JOIN pg_catalog.pg_class c ON c.oid OPERATOR(pg_catalog.=) v.relation::pg_catalog.oid \
         LEFT JOIN pg_catalog.pg_namespace n ON n.oid OPERATOR(pg_catalog.=) c.relnamespace \
         LEFT JOIN pg_catalog.pg_attribute a ON a.attrelid OPERATOR(pg_catalog.=) c.oid \
         AND a.attnum OPERATOR(pg_catalog.=) v.number \
         LEFT JOIN LATERAL (SELECT ARRAY(SELECT u.x \
         FROM pg_catalog.unnest(i.indkey) WITH ORDINALITY AS u (x, o) \
         WHERE u.o OPERATOR(pg_catalog.<=) i.indnkeyatts) AS columns \
         FROM pg_catalog.pg_index i \
         WHERE i.indrelid OPERATOR(pg_catalog.=) c.oid AND i.indisunique AND i.indisvalid \
         AND i.indpred IS NULL AND i.indexprs IS NULL \
         AND (i.indisprimary OR NOT EXISTS (SELECT \
         FROM pg_catalog.unnest(i.indkey) WITH ORDINALITY AS u (x, o) \
         JOIN pg_catalog.pg_attribute b ON b.attrelid OPERATOR(pg_catalog.=) c.oid \
         AND b.attnum OPERATOR(pg_catalog.=) u.x \
         WHERE u.o OPERATOR(pg_catalog.<=) i.indnkeyatts AND NOT b.attnotnull)) \
         ORDER BY i.indisprimary DESC, i.indnkeyatts, i.indexrelid LIMIT 1) k ON true \
         ORDER BY v.n",
        values.join(", ")
    );
    let found = client
        .simple_query(&sql)
        .await
        .map_err(|err| Fault::of(&err, 0))?;
    let mut found = found.into_iter().filter_map(|message| match message {
        SimpleQueryMessage::Row(row) => Some(row),
        _ => None,
    });
    Ok(columns
        .iter()
        .map(|column| {
            let row = found.next();
            let text = |n: usize| {
                let row = row.as_ref()?;
                row.try_get(n).ok().flatten().map(str::to_owned)
            };
            let origin = match (text(1), text(2), text(3)) {
                (Some(schema), Some(table), Some(column)) => Some(Origin {
                    schema,
                    table,
                    column,
                    key: text(4).as_deref() == Some("t"),
                    key_size: text(5).and_then(|size| size.parse().ok()).unwrap_or(0),
                }),
                _ => None,
            };
            let name = text(0).unwrap_or_else(|| column.type_().name().to_owned());
            Column::new(column.name(), &name, class_of(column.type_()), origin)
        })
        .collect())
}

fn class_of(of: &Type) -> Class {
    match of.kind() {
        Kind::Domain(of) => return class_of(of),
        Kind::Enum(_) => return Class::Text,
        Kind::Simple => {}
        _ => return Class::Other,
    }
    match *of {
        Type::INT2
        | Type::INT4
        | Type::INT8
        | Type::FLOAT4
        | Type::FLOAT8
        | Type::NUMERIC
        | Type::OID
        | Type::MONEY => Class::Number,
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::CHAR | Type::NAME | Type::XML => {
            Class::Text
        }
        Type::BOOL => Class::Bool,
        Type::DATE
        | Type::TIME
        | Type::TIMETZ
        | Type::TIMESTAMP
        | Type::TIMESTAMPTZ
        | Type::INTERVAL => Class::Time,
        Type::BYTEA => Class::Binary,
        Type::JSON | Type::JSONB => Class::Json,
        _ if of.name() == "citext" => Class::Text,
        _ => Class::Other,
    }
}

/// One page of rows.
#[derive(Default)]
struct Page {
    rows: Vec<Vec<Cell>>,
    more: bool,
}

/// The rows of a statement, read a page at a time.
struct Rows {
    /// `None` once it is read.
    stream: Option<Pin<Box<SimpleQueryStream>>>,
    /// Read through the cursor.
    cursor: bool,
    /// The rows the last fetch asked for, of a cursor.
    asked: Option<usize>,
    got: usize,
    /// The row after the last page, which told that there is one.
    held: Option<Vec<Cell>>,
    affected: Option<u64>,
}

impl Rows {
    async fn of(client: &Client, sql: &str) -> Result<Self, Fault> {
        let stream = client
            .simple_query_raw(sql)
            .await
            .map_err(|err| Fault::of(&err, 0))?;
        Ok(Self {
            stream: Some(Box::pin(stream)),
            cursor: false,
            asked: None,
            got: 0,
            held: None,
            affected: None,
        })
    }

    async fn of_cursor(client: &Client) -> Result<Self, Fault> {
        // The row past the page tells whether there is another.
        let first = PAGE_ROWS + 1;
        Ok(Self {
            asked: Some(first),
            cursor: true,
            ..Self::of(client, &fetch(first)).await?
        })
    }

    /// Whether the server has nothing more to send.
    const fn is_read(&self) -> bool {
        self.stream.is_none()
    }

    /// Reads what the server still sends, without asking for more.
    async fn drain(&mut self) {
        while let Some(stream) = &mut self.stream {
            match stream.next().await {
                Some(Ok(_)) => {}
                Some(Err(_)) | None => self.stream = None,
            }
        }
    }

    async fn row(&mut self, client: &Client) -> Result<Option<Vec<Cell>>, Fault> {
        loop {
            let Some(stream) = &mut self.stream else {
                if self.asked != Some(self.got) {
                    return Ok(None);
                }
                let next = Self::of(client, &fetch(PAGE_ROWS)).await?;
                self.stream = next.stream;
                self.asked = Some(PAGE_ROWS);
                self.got = 0;
                continue;
            };
            let row = match stream.next().await {
                None => {
                    self.stream = None;
                    continue;
                }
                Some(Err(err)) => {
                    self.stream = None;
                    self.asked = None;
                    return Err(Fault::of(&err, 0));
                }
                Some(Ok(SimpleQueryMessage::CommandComplete(count))) => {
                    self.affected = Some(count);
                    continue;
                }
                Some(Ok(SimpleQueryMessage::Row(row))) => row,
                Some(Ok(_)) => continue,
            };
            self.got += 1;
            let mut cells = (0..row.len())
                .map(|n| {
                    let value = row.try_get(n)?;
                    Ok(value.map_or(Cell::Null, |value| Cell::text(value.as_bytes())))
                })
                .collect::<Result<Vec<Cell>, tokio_postgres::Error>>()
                .map_err(|err| Fault::of(&err, 0))?;
            fit_row(&mut cells);
            if self.asked == Some(self.got) {
                // The end of a whole fetch: nothing is then left to stop.
                while let Some(stream) = &mut self.stream {
                    match stream.next().await {
                        Some(Ok(_)) => {}
                        Some(Err(err)) => return Err(Fault::of(&err, 0)),
                        None => self.stream = None,
                    }
                }
            }
            return Ok(Some(cells));
        }
    }

    async fn page(&mut self, client: &Client) -> Result<Page, Fault> {
        let mut next = match self.held.take() {
            Some(row) => Some(row),
            None => self.row(client).await?,
        };
        let mut rows = Vec::new();
        let mut weight = 0;
        while let Some(row) = next.take() {
            if rows.len() == PAGE_ROWS || weight >= PAGE_WEIGHT {
                next = Some(row);
                break;
            }
            weight += row_weight(&row);
            rows.push(row);
            next = self.row(client).await?;
        }
        let more = next.is_some();
        self.held = next;
        Ok(Page { rows, more })
    }
}

/// A value sent as text, which the server reads as the type it gives the
/// parameter.
#[derive(Debug)]
struct Text<'a>(&'a str);

impl ToSql for Text<'_> {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        out.extend_from_slice(self.0.as_bytes());
        Ok(IsNull::No)
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    fn encode_format(&self, _: &Type) -> Format {
        Format::Text
    }

    to_sql_checked!();
}

/// Runs the statements of changes in order, each changing one row; the
/// rows they return. A statement the server refuses is the failure of
/// its change; a cancel or a broken connection is a fault.
async fn apply_all(
    client: &Client,
    statements: &[Statement],
) -> Result<Result<Vec<ReadBack>, Failure>, Fault> {
    let failed = |statement: &Statement, err: &tokio_postgres::Error| {
        let fault = Fault::of(err, 0);
        if err.as_db_error().is_none() || fault.stopped {
            Err(fault)
        } else {
            Ok(Err(Failure::of(statement.change, fault.error)))
        }
    };
    let mut read = Vec::new();
    for statement in statements {
        let prepared = match client.prepare(&statement.sql).await {
            Ok(prepared) => prepared,
            Err(err) => return failed(statement, &err),
        };
        let params: Vec<Text<'_>> = statement.params.iter().map(|p| Text(p)).collect();
        let bound: Vec<&(dyn ToSql + Sync)> = params
            .iter()
            .map(|param| param as &(dyn ToSql + Sync))
            .collect();
        if statement.kind == Change::Delete {
            let count = match client.execute(&prepared, &bound).await {
                Ok(count) => count,
                Err(err) => return failed(statement, &err),
            };
            if let Err(failure) = changes::one_row(statement, count) {
                return Ok(Err(failure));
            }
            continue;
        }
        let rows = match client.query(&prepared, &bound).await {
            Ok(rows) => rows,
            Err(err) => return failed(statement, &err),
        };
        if let Err(failure) = changes::one_row(statement, rows.len() as u64) {
            return Ok(Err(failure));
        }
        let Some(row) = rows.first() else {
            continue;
        };
        let mut cells = (0..row.len())
            .map(|n| {
                let value: Option<&str> = row.try_get(n)?;
                Ok(value.map_or(Cell::Null, |value| Cell::text(value.as_bytes())))
            })
            .collect::<Result<Vec<Cell>, tokio_postgres::Error>>()
            .map_err(|err| Fault::of(&err, 0))?;
        fit_row(&mut cells);
        read.push(ReadBack {
            change: statement.change,
            cells,
        });
    }
    Ok(Ok(read))
}

fn fetch(count: usize) -> String {
    format!("FETCH {count} FROM {CURSOR}")
}

#[cfg(test)]
mod tests;
