//! MySQL and MariaDB. On a read-only connection a statement runs in a
//! read-only transaction of its own; on a read-write one with
//! `autocommit` off in manual commit mode. Statements go over the text
//! protocol, and their rows are read off the connection a page at a
//! time: the server waits while they are not read.

use std::future::{Future, ready};
use std::net::Ipv4Addr;
use std::pin::pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mysql_async::consts::{ColumnFlags, ColumnType};
use mysql_async::prelude::Queryable;
use mysql_async::{
    ClientIdentity, Conn, DriverError, Opts, OptsBuilder, Params, QueryResult, SslOpts,
    TextProtocol, Value,
};
use querion_db_protocol::{
    Access, Apply, Cell, Class, Column, Commit, Error, Export, FromHelper, Origin, PAGE_ROWS,
    PAGE_WEIGHT, ReadBack, RunId, Server, Sql, Table, TlsMode, Transaction, Way, fit_row,
    row_weight,
};
use querion_sql::{
    Dialect, MysqlAction, begins_transaction, ends_transaction, mysql_action, mysql_commits,
    statements,
};
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::time::timeout;

use crate::answers::{After, Answers, Ended, Wait};
use crate::apply::{self as changes, Failure, Kind as Change, Statement};
use crate::bridge::Bridge;
use crate::engine::{Event, ServerSession, Start, serve_with};
use crate::export::{self, Generated, Insert, ONLY_QUERIES, Stop};
use crate::secret::{self, Account, Engine, Files, Opened, Password, Refused};
use crate::session::{IDLE, Idle, Mailbox, Notices};
use crate::sqlite::OPEN;
use crate::tls;
use crate::ways;

const BEGIN: &str = "START TRANSACTION READ ONLY";
/// An export's transaction, whose snapshot `InnoDB` takes at once.
const EXPORT_BEGIN: &str = "START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY";
/// The generated columns of a table, `?` its database and its name.
const GENERATED: &str = "SELECT COLUMN_NAME FROM information_schema.COLUMNS \
     WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ? \
     AND (EXTRA LIKE '%VIRTUAL GENERATED%' OR EXTRA LIKE '%STORED GENERATED%' \
     OR EXTRA LIKE '%PERSISTENT GENERATED%')";
/// The unique keys of a table, `?` its database and its name: the
/// primary one first, then the others by name, their columns in order.
const KEYS: &str = "SELECT s.INDEX_NAME, s.COLUMN_NAME, c.IS_NULLABLE \
     FROM information_schema.STATISTICS s \
     LEFT JOIN information_schema.COLUMNS c ON c.TABLE_SCHEMA = s.TABLE_SCHEMA \
     AND c.TABLE_NAME = s.TABLE_NAME AND c.COLUMN_NAME = s.COLUMN_NAME \
     WHERE s.TABLE_SCHEMA = ? AND s.TABLE_NAME = ? AND s.NON_UNIQUE = 0 \
     ORDER BY s.INDEX_NAME <> 'PRIMARY', s.INDEX_NAME, s.SEQ_IN_INDEX";
/// Tables of one result whose keys are looked up, at most.
const KEYED_TABLES: usize = 16;
/// How long connecting may take, the server's answers included.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const KEEPALIVE: Duration = Duration::from_secs(30);
/// How long the server waits for a client that does not read; longer
/// than a result waits for `More`.
const NET_WRITE_TIMEOUT: u32 = 600;
/// How long the end of a transaction is waited for.
const END_WAIT: Duration = Duration::from_secs(30);
/// How long a statement being stopped holds up a closing session, and a
/// closing connection its end.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
const LEFT: &str = "the statement left its read-only transaction; the connection was closed";
/// The server's `ER_ACCESS_DENIED_ERROR` and
/// `ER_ACCESS_DENIED_NO_PASSWORD_ERROR`.
const ACCESS_DENIED: [u16; 2] = [1045, 1698];
/// `ER_QUERY_INTERRUPTED`.
const INTERRUPTED: u16 = 1317;
/// `ER_NO_SUCH_THREAD`: the connection to stop has ended.
const NO_SUCH_THREAD: u16 = 1094;
/// `ER_UNSUPPORTED_PS`: the statement cannot be prepared.
const UNSUPPORTED_PS: u16 = 1295;
/// `ER_LOCK_DEADLOCK`, which rolls the transaction back.
const DEADLOCK: u16 = 1213;
/// The character set number of binary data.
const BINARY: u16 = 63;
/// The `sql_mode`s that change how statements are read.
const READING_MODES: [&str; 2] = ["ANSI_QUOTES", "NO_BACKSLASH_ESCAPES"];

pub(crate) fn serve(server: &Server, access: Access, mailbox: &Mailbox) {
    serve_with::<Session<'_>>(server, access, mailbox, Files::from_env(), IDLE);
}

/// A connection and how to stop what it runs.
struct Live {
    conn: Conn,
    kill: Kill,
    /// The port the connection and its kills go through to an ssh tunnel.
    _bridge: Option<Bridge>,
    mariadb: bool,
    /// A `KILL QUERY` was sent since the last statement, and may still
    /// stand for the next one.
    killed: bool,
}

/// Stops the statement of a connection from a second one.
#[derive(Clone)]
struct Kill {
    opts: Opts,
    id: u32,
}

impl Kill {
    /// Done once the server has taken it up, so that it stops nothing
    /// sent after.
    async fn send(&self) -> Result<(), Error> {
        let work = async {
            let mut conn = Conn::new(self.opts.clone())
                .await
                .map_err(|err| error_of(&err))?;
            let killed = conn.query_drop(format!("KILL QUERY {}", self.id)).await;
            timeout(CLOSE_WAIT, conn.disconnect()).await.ok();
            match killed {
                Err(mysql_async::Error::Server(err)) if err.code == NO_SUCH_THREAD => Ok(()),
                Err(err) => Err(error_of(&err)),
                Ok(()) => Ok(()),
            }
        };
        match timeout(CONNECT_TIMEOUT, work).await {
            Ok(sent) => sent,
            Err(_) => Err(Error::new("timed out")),
        }
    }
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

/// Why work on a connection failed.
struct Fault {
    error: Error,
    /// The server stopped it.
    stopped: bool,
    /// The connection is gone.
    lost: bool,
}

impl Fault {
    fn of(err: &mysql_async::Error) -> Self {
        let code = match err {
            mysql_async::Error::Server(err) => Some(err.code),
            _ => None,
        };
        Self {
            error: error_of(err),
            stopped: code == Some(INTERRUPTED),
            lost: err.is_fatal(),
        }
    }

    const fn own(error: Error) -> Self {
        Self {
            error,
            stopped: false,
            lost: false,
        }
    }
}

/// How work on a connection ended, when it did not succeed.
enum Halt {
    /// The run ended; the session goes on.
    Ended(Box<Ended>),
    /// The connection is gone, with why.
    Lost(String),
    /// The session closes, with why when it was not asked to.
    Close(Option<String>),
}

/// How a run went, before its result and its transaction end.
struct Ran {
    halt: Halt,
    begun: bool,
    /// Whether the statement succeeded.
    ok: bool,
    /// Whether rows of it are left on the connection.
    unread: bool,
}

/// How the transaction of a run ended.
enum Finished {
    Ok,
    Refused(Error),
    Left,
    Lost(String),
    Close(String),
}

/// One page of rows.
#[derive(Default)]
struct Page {
    rows: Vec<Vec<Cell>>,
    more: bool,
}

/// The rows of the statement's first result, read a page at a time.
struct Rows {
    binary: Vec<bool>,
    /// The row after the last page, which told that there is one.
    held: Option<Vec<Cell>>,
    /// Whether the first result was read to its end.
    read: bool,
}

impl<'a> ServerSession<'a> for Session<'a> {
    const ENGINE: Engine = Engine::Mysql;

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
        self.mailbox.next().map_or(Event::Closed, Event::Mail)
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
        let text = sent(&sql.0);
        let Ran {
            halt,
            begun,
            ok,
            unread,
        } = self.run(&mut answers, text);
        let ended = match halt {
            Halt::Ended(ended) => *ended,
            Halt::Lost(reason) => {
                let after = tell(answers.failed(Error::new(&reason)));
                self.lose(reason);
                return after;
            }
            Halt::Close(reason) => return self.close_with(&answers, reason),
        };
        let finished = self.finish(begun, ok, unread);
        if !read_only && matches!(finished, Finished::Ok | Finished::Refused(_)) {
            let code = match &ended.0 {
                Some(FromHelper::Failed { error, .. }) => {
                    error.code.as_deref().and_then(|code| code.parse().ok())
                }
                _ => None,
            };
            let transaction = self.transaction_after(text, ok, code);
            self.mailbox.state(transaction, self.access.commit);
        }
        match finished {
            Finished::Ok => tell(ended),
            Finished::Refused(error) => tell(answers.failed(error)),
            Finished::Left => self.close_with(&answers, Some(LEFT.to_owned())),
            Finished::Close(reason) => {
                tell(ended);
                self.live = None;
                mailbox.closed(reason);
                After::Close
            }
            Finished::Lost(reason) => {
                let after = tell(if ok {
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
        let Some(live) = &mut self.live else {
            return true;
        };
        let found = self
            .runtime
            .block_on(crate::introspect::mysql::read(&mut live.conn, read));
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
        if let Some(error) = refusal(&export.sql.0, true) {
            return tell(answers.failed(error));
        }
        let sql = sent(&export.sql.0);
        if !export::is_query(sql, Dialect::Mysql) {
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
        let (mut begun, mut unread) = (false, false);
        let written = self.timed(&mut answers, async |live| {
            settle(live).await?;
            live.conn
                .query_drop(EXPORT_BEGIN)
                .await
                .map_err(|err| Fault::of(&err))?;
            begun = true;
            write_export(live, (mailbox, run), export, sql, &mut unread).await
        });
        let ended = match written {
            Ok(written) => answers.exported(written),
            Err(Halt::Ended(ended)) => *ended,
            Err(Halt::Lost(reason)) => {
                let after = tell(answers.failed(Error::new(&reason)));
                self.lose(reason);
                return after;
            }
            Err(Halt::Close(reason)) => return self.close_with(&answers, reason),
        };
        let ok = matches!(ended.0, Some(FromHelper::Exported { .. }));
        match self.finish(begun, ok, unread) {
            Finished::Ok | Finished::Refused(_) => tell(ended),
            Finished::Left => self.close_with(&answers, Some(LEFT.to_owned())),
            Finished::Close(reason) => {
                tell(ended);
                self.live = None;
                mailbox.closed(reason);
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
        let engine = querion_db_protocol::Engine::Mysql;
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
        let open = mailbox.transaction();
        if let Some(error) = changes::refusal(apply, self.access.read_only, open) {
            return tell(answers.failed(error));
        }
        let frame = changes::frame(apply.inside, engine);
        let mut begun = false;
        let done = self.timed(&mut answers, async |live| {
            settle(live).await?;
            live.conn
                .query_drop(frame.begin)
                .await
                .map_err(|err| Fault::of(&err))?;
            begun = true;
            let applied = match apply_all(live, apply, &statements).await? {
                Ok(rows) => rows,
                Err(failure) => return Ok(Err(failure)),
            };
            match live.conn.query_drop(frame.keep).await {
                Ok(()) => {
                    begun = false;
                    Ok(Ok(applied))
                }
                Err(err) if !err.is_fatal() && !apply.inside => {
                    begun = false;
                    Ok(Err(Failure::around(error_of(&err))))
                }
                Err(err) => Err(Fault::of(&err)),
            }
        });
        if begun && let Some(live) = &mut self.live {
            let undo = async {
                for sql in frame.undo {
                    live.conn.query_drop(*sql).await?;
                }
                Ok::<(), mysql_async::Error>(())
            };
            self.runtime
                .block_on(async { timeout(END_WAIT, undo).await })
                .ok();
        }
        let ended = match done {
            Ok(Ok(rows)) => answers.applied(rows),
            Ok(Err(Failure { change, error })) => answers.not_applied(change, error),
            Err(Halt::Ended(ended)) => *ended,
            Err(Halt::Lost(reason)) => {
                let after = tell(answers.failed(Error::new(&reason)));
                self.lose(reason);
                return after;
            }
            Err(Halt::Close(reason)) => return self.close_with(&answers, reason),
        };
        let transaction = if apply.inside {
            Transaction::Open
        } else {
            Transaction::Idle
        };
        mailbox.state(transaction, self.access.commit);
        tell(ended)
    }

    /// Sets `autocommit` for the mode; refused while a transaction may be
    /// open, as turning it on commits.
    fn set_commit(&mut self, to: Commit) {
        if self.access.read_only {
            return;
        }
        if to != self.access.commit {
            if self.mailbox.transaction() != Transaction::Idle {
                self.mailbox.notice(OPEN.to_owned());
            } else if let Some(live) = &mut self.live {
                let on = u8::from(to == Commit::Auto);
                let set = self
                    .runtime
                    .block_on(live.conn.query_drop(format!("SET autocommit = {on}")));
                match set {
                    Ok(()) => self.access.commit = to,
                    Err(err) => self.mailbox.notice(error_of(&err).message),
                }
            } else {
                self.access.commit = to;
            }
        }
        self.mailbox
            .state(self.mailbox.transaction(), self.access.commit);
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
        if let Some(live) = self.live.take() {
            let wait = async { timeout(CLOSE_WAIT, live.conn.disconnect()).await };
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
        let access = self.access;
        let server = ways::current(self.server, self.mailbox.ways());
        self.runtime.block_on(async {
            let connected = connect(&server, &self.account, password, &notices, access);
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

    /// The transaction after `sql` ran: what MariaDB says; MySQL has no
    /// variable for it, so its own is a guess on the safe side.
    fn transaction_after(&mut self, sql: &str, ok: bool, code: Option<u16>) -> Transaction {
        let before = self.mailbox.transaction();
        if let Some(live) = self.live.as_mut().filter(|live| live.mariadb) {
            let read = self
                .runtime
                .block_on(live.conn.query_first::<i64, _>("SELECT @@in_transaction"));
            if let Ok(Some(open)) = read {
                return if open == 1 {
                    Transaction::Open
                } else {
                    Transaction::Idle
                };
            }
        }
        guessed(before, self.access.commit, sql, ok, code)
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

    /// Ends the run and the session.
    fn close_with(&mut self, answers: &Answers<'_>, reason: Option<String>) -> After {
        self.live = None;
        if let Some(reason) = reason {
            let (message, _) = answers.failed(Error::new(&reason));
            if let Some(message) = message {
                self.mailbox.end(answers.run, &message);
            }
            self.mailbox.closed(reason);
        }
        After::Close
    }

    fn run(&mut self, answers: &mut Answers<'_>, sql: &str) -> Ran {
        let mut begun = false;
        let read_only = self.access.read_only;
        let started = self.timed(answers, async |live| {
            settle(live).await?;
            if read_only {
                live.conn
                    .query_drop(BEGIN)
                    .await
                    .map_err(|err| Fault::of(&err))?;
                begun = true;
            }
            start(live, sql, read_only).await
        });
        let ran = |halt, ok, unread| Ran {
            halt,
            begun,
            ok,
            unread,
        };
        let (columns, mut rows, mut page) = match started {
            Ok(started) => started,
            Err(halt) => return ran(halt, false, false),
        };
        let mariadb = self.live.as_ref().is_some_and(|live| live.mariadb);
        // MariaDB's own word comes once the rows are read.
        if !read_only && !mariadb {
            let commit = self.access.commit;
            let before = self.mailbox.transaction();
            self.mailbox
                .state(guessed(before, commit, sql, true, None), commit);
        }
        let run = answers.run;
        if !columns.is_empty() {
            self.mailbox.send(&FromHelper::Columns { run, columns });
            loop {
                let more = page.more;
                self.mailbox.send(&FromHelper::Rows {
                    run,
                    rows: page.rows,
                    more,
                });
                if !more {
                    break;
                }
                if let Some(ended) = self.wait(answers) {
                    return ran(Halt::Ended(Box::new(ended)), false, true);
                }
                page = match self.timed(answers, async |live| rows.page(live).await) {
                    Ok(page) => page,
                    Err(halt) => return ran(halt, false, !rows.read),
                };
            }
        }
        let shown = !rows.binary.is_empty();
        let after = self.timed(answers, async |live| {
            rest(live).await?;
            Ok(changes_rows(sql, shown).then(|| live.conn.affected_rows()))
        });
        match after {
            Ok(affected) => ran(Halt::Ended(Box::new(answers.done(affected))), true, false),
            Err(halt) => ran(halt, false, false),
        }
    }

    /// Runs `work` on the connection and stops it when the run is
    /// cancelled.
    fn timed<T>(
        &mut self,
        answers: &mut Answers<'_>,
        work: impl AsyncFnOnce(&mut Live) -> Result<T, Fault>,
    ) -> Result<T, Halt> {
        let mailbox = self.mailbox;
        let Self {
            live,
            runtime,
            stopped,
            ..
        } = self;
        let Some(live) = live else {
            return Err(Halt::Lost("the connection is closed".to_owned()));
        };
        // One told after the last work was done.
        runtime.block_on(async {
            tokio::select! {
                biased;
                () = stopped.notified() => {}
                () = ready(()) => {}
            }
        });
        let kill = live.kill.clone();
        let mut sent = false;
        let done = answers
            .timed(|| runtime.block_on(guard(work(live), stopped, mailbox, &kill, &mut sent)));
        live.killed |= sent;
        match done {
            None => Err(Halt::Ended(Box::new(answers.cancelled()))),
            // A statement told to stop may end as if it was not, as a
            // `SLEEP` does.
            Some(Guarded::Done(Ok(_)))
                if sent && mailbox.canceller().was_cancelled(answers.run) =>
            {
                Err(Halt::Ended(Box::new(answers.cancelled())))
            }
            Some(Guarded::Done(Ok(done))) => Ok(done),
            Some(Guarded::Done(Err(fault))) if fault.lost => Err(Halt::Lost(fault.error.message)),
            Some(Guarded::Done(Err(Fault { error, stopped, .. }))) => {
                let cancelled = stopped && mailbox.canceller().was_cancelled(answers.run);
                Err(Halt::Ended(Box::new(if cancelled {
                    answers.cancelled()
                } else {
                    answers.failed(error)
                })))
            }
            Some(Guarded::NotStopped(error)) => Err(Halt::Close(Some(format!(
                "cannot stop the statement: {}; the connection was closed",
                error.message
            )))),
            Some(Guarded::Closing) => Err(Halt::Close(None)),
        }
    }

    /// Waits until the next page is asked for; how the run ended when it
    /// did otherwise.
    fn wait(&self, answers: &Answers<'_>) -> Option<Ended> {
        let until = Instant::now() + self.idle;
        loop {
            match self.mailbox.next_until(until) {
                Ok(Some(mail)) => match answers.take(mail) {
                    Some(Wait::More) => return None,
                    Some(Wait::Ended(ended)) => return Some(*ended),
                    None => {}
                },
                Ok(None) => return Some((None, After::Close)),
                Err(Idle) => return Some(answers.idle()),
            }
        }
    }

    /// Stops what is left of the run's rows and ends its transaction.
    fn finish(&mut self, begun: bool, ok: bool, unread: bool) -> Finished {
        let Self { runtime, live, .. } = self;
        let Some(live) = live else {
            return Finished::Ok;
        };
        let finished =
            runtime.block_on(async { timeout(END_WAIT, end(live, begun, ok, unread)).await });
        finished.unwrap_or_else(|_| Finished::Lost("the server does not answer".to_owned()))
    }
}

/// How guarded work ended.
enum Guarded<T> {
    Done(T),
    /// It could not be stopped.
    NotStopped(Error),
    /// The session closes and the work did not stop.
    Closing,
}

/// Runs `work`, and stops it by `kill` each time `stopped` is told;
/// `sent` tells whether a kill was sent.
async fn guard<T>(
    work: impl Future<Output = T>,
    stopped: &Notify,
    mailbox: &Mailbox,
    kill: &Kill,
    sent: &mut bool,
) -> Guarded<T> {
    let mut work = pin!(work);
    loop {
        tokio::select! {
            biased;
            done = &mut work => return Guarded::Done(done),
            () = stopped.notified() => {}
        }
        let closing = mailbox.canceller().is_closing();
        *sent = true;
        let mut stop = pin!(kill.send());
        let result = tokio::select! {
            done = &mut work => {
                stop.await.ok();
                return Guarded::Done(done);
            }
            result = &mut stop => result,
        };
        if closing {
            return match timeout(CLOSE_WAIT, work).await {
                Ok(done) => Guarded::Done(done),
                Err(_) => Guarded::Closing,
            };
        }
        if let Err(error) = result {
            return Guarded::NotStopped(error);
        }
    }
}

/// Takes up a `KILL QUERY` that may still stand, so that it stops no
/// statement of the user's.
async fn settle(live: &mut Live) -> Result<(), Fault> {
    if !live.killed {
        return Ok(());
    }
    live.killed = false;
    match live.conn.query_drop("DO 0").await {
        Err(err) if err.is_fatal() => Err(Fault::of(&err)),
        _ => Ok(()),
    }
}

/// Prepares the statement, which the server takes one at a time, then
/// runs it up to its first page; without columns up to its end. On a
/// read-write connection a statement the server cannot prepare, as a
/// routine being created, runs as it is.
async fn start(
    live: &mut Live,
    sql: &str,
    read_only: bool,
) -> Result<(Vec<Column>, Rows, Page), Fault> {
    let mut keys = Keys::new();
    match live.conn.prep(sql).await {
        Ok(statement) => {
            let params = statement.num_params();
            let tables = tables_of(&statement.columns());
            live.conn
                .close(statement)
                .await
                .map_err(|err| Fault::of(&err))?;
            if params > 0 {
                let error = "the statement has parameters without values";
                return Err(Fault::own(Error::new(error)));
            }
            keys = table_keys(live, tables).await?;
        }
        Err(mysql_async::Error::Server(err)) if !read_only && err.code == UNSUPPORTED_PS => {}
        Err(err) => return Err(Fault::of(&err)),
    }
    let result = live
        .conn
        .query_iter(sql)
        .await
        .map_err(|err| Fault::of(&err))?;
    let described = result.columns();
    drop(result);
    let described = described.as_deref().unwrap_or(&[]);
    let mut columns: Vec<Column> = described.iter().map(column).collect();
    with_keys(&mut columns, &keys);
    let mut rows = Rows {
        binary: described.iter().map(is_binary).collect(),
        held: None,
        read: columns.is_empty(),
    };
    let page = if columns.is_empty() {
        Page::default()
    } else {
        rows.page(live).await?
    };
    Ok((columns, rows, page))
}

impl Fault {
    fn stop(stop: Stop) -> Self {
        match stop {
            Stop::Cancelled => Self {
                error: Error::new("cancelled"),
                stopped: true,
                lost: false,
            },
            Stop::Failed(error) => Self::own(error),
        }
    }
}

/// Reads a query's rows off the connection into the export's file; the
/// rows and bytes written. `unread` tells whether rows are left on the
/// connection.
async fn write_export(
    live: &mut Live,
    (mailbox, run): (&Mailbox, RunId),
    export: &Export,
    sql: &str,
    unread: &mut bool,
) -> Result<(u64, u64), Fault> {
    let statement = live.conn.prep(sql).await.map_err(|err| Fault::of(&err))?;
    let params = statement.num_params();
    let prepared: Vec<Column> = statement.columns().iter().map(column).collect();
    live.conn
        .close(statement)
        .await
        .map_err(|err| Fault::of(&err))?;
    if params > 0 {
        let error = "the statement has parameters without values";
        return Err(Fault::own(Error::new(error)));
    }
    if prepared.is_empty() {
        return Err(Fault::own(Error::new(ONLY_QUERIES)));
    }
    // The table is read about before the rows hold the connection.
    let table = export::table(export, &prepared).map_err(Fault::own)?;
    let generated = match &table {
        Some(table) => generated(live, table).await?,
        None => Generated::default(),
    };
    let result = live
        .conn
        .query_iter(sql)
        .await
        .map_err(|err| Fault::of(&err))?;
    let described = result.columns();
    drop(result);
    let described = described.as_deref().unwrap_or(&[]);
    if described.is_empty() {
        rest(live).await?;
        return Err(Fault::own(Error::new(ONLY_QUERIES)));
    }
    *unread = true;
    let columns: Vec<Column> = described.iter().map(column).collect();
    let binary: Vec<bool> = described.iter().map(is_binary).collect();
    let into = Insert {
        table: table.as_ref(),
        generated: &generated,
        dialect: Dialect::Mysql,
    };
    let mut writing =
        export::Run::start(mailbox, run, export, &columns, into).map_err(Fault::own)?;
    loop {
        let row = match QueryResult::<TextProtocol>::new(&mut live.conn)
            .next()
            .await
        {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(err) => {
                *unread = false;
                return Err(Fault::of(&err));
            }
        };
        let values: Vec<export::Value<'_>> = (0..row.len())
            .map(|n| {
                let binary = binary.get(n).copied().unwrap_or(false);
                let class = columns.get(n).map_or(Class::Other, |column| column.class);
                export_value(row.as_ref(n), binary, class)
            })
            .collect();
        writing.row(&values).map_err(Fault::stop)?;
    }
    *unread = false;
    rest(live).await?;
    writing.look().map_err(Fault::stop)?;
    writing.finish().map_err(Fault::own)
}

/// A value of the text protocol, as its column's class reads it.
fn export_value(value: Option<&Value>, binary: bool, class: Class) -> export::Value<'_> {
    let text = match value {
        None | Some(Value::NULL) => return export::Value::Null,
        Some(Value::Bytes(bytes)) if binary => return export::Value::Bytes(bytes.into()),
        Some(Value::Bytes(bytes)) => String::from_utf8_lossy(bytes),
        Some(value) => value.as_sql(true).into(),
    };
    match class {
        Class::Number => export::Value::Number(text),
        Class::Json => export::Value::Json(text),
        _ => export::Value::Text(text),
    }
}

async fn generated(live: &mut Live, table: &Table) -> Result<Generated, Fault> {
    let names: Vec<String> = live
        .conn
        .exec(GENERATED, (table.schema.as_deref(), table.name.as_str()))
        .await
        .map_err(|err| Fault::of(&err))?;
    Ok(Generated {
        generated: names.into_iter().collect(),
        identity: std::collections::BTreeSet::new(),
    })
}

/// Reads the results after the first, which a procedure's call has.
async fn rest(live: &mut Live) -> Result<(), Fault> {
    QueryResult::<TextProtocol>::new(&mut live.conn)
        .drop_result()
        .await
        .map_err(|err| Fault::of(&err))
}

impl Rows {
    async fn row(&mut self, live: &mut Live) -> Result<Option<Vec<Cell>>, Fault> {
        if self.read {
            return Ok(None);
        }
        let row = QueryResult::<TextProtocol>::new(&mut live.conn)
            .next()
            .await
            .map_err(|err| {
                self.read = true;
                Fault::of(&err)
            })?;
        let Some(row) = row else {
            self.read = true;
            return Ok(None);
        };
        Ok(Some(text_cells(&row, &self.binary)))
    }

    async fn page(&mut self, live: &mut Live) -> Result<Page, Fault> {
        let mut next = match self.held.take() {
            Some(row) => Some(row),
            None => self.row(live).await?,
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
            next = self.row(live).await?;
        }
        let more = next.is_some();
        self.held = next;
        Ok(Page { rows, more })
    }
}

/// The cells of a row of the text protocol.
fn text_cells(row: &mysql_async::Row, binary: &[bool]) -> Vec<Cell> {
    let mut cells: Vec<Cell> = (0..row.len())
        .map(|n| {
            let binary = binary.get(n).copied().unwrap_or(false);
            match row.as_ref(n) {
                None | Some(Value::NULL) => Cell::Null,
                Some(Value::Bytes(bytes)) if binary => Cell::bytes(bytes),
                Some(Value::Bytes(bytes)) => Cell::text(bytes),
                Some(value) => Cell::text(value.as_sql(false).as_bytes()),
            }
        })
        .collect();
    fit_row(&mut cells);
    cells
}

/// The key of each table: its columns, the primary key's else those of
/// the first unique key of `NOT NULL` columns.
type Keys = std::collections::BTreeMap<(String, String), Vec<String>>;

/// The tables the columns are of, each once.
fn tables_of(columns: &[mysql_async::Column]) -> Vec<(String, String)> {
    let mut tables: Vec<(String, String)> = columns
        .iter()
        .map(|column| {
            (
                column.schema_str().into_owned(),
                column.org_table_str().into_owned(),
            )
        })
        .filter(|(schema, table)| !schema.is_empty() && !table.is_empty())
        .collect();
    tables.sort();
    tables.dedup();
    tables.truncate(KEYED_TABLES);
    tables
}

/// Looks up the key of each table; one the server will not tell has none.
async fn table_keys(live: &mut Live, tables: Vec<(String, String)>) -> Result<Keys, Fault> {
    let mut keys = Keys::new();
    for (schema, table) in tables {
        let found: Vec<(String, Option<String>, Option<String>)> = match live
            .conn
            .exec(KEYS, (schema.as_str(), table.as_str()))
            .await
        {
            Ok(found) => found,
            Err(err) if err.is_fatal() => return Err(Fault::of(&err)),
            Err(_) => continue,
        };
        if let Some(columns) = first_key(found) {
            keys.insert((schema, table), columns);
        }
    }
    Ok(keys)
}

/// The columns of the first index of `found` that can find a row: no
/// part an expression, and besides the primary key's no column nullable.
fn first_key(found: Vec<(String, Option<String>, Option<String>)>) -> Option<Vec<String>> {
    let mut indexes: Vec<(String, Vec<Option<String>>, bool)> = Vec::new();
    for (index, column, nullable) in found {
        let nullable = nullable.as_deref() != Some("NO");
        match indexes.last_mut() {
            Some((name, columns, any_null)) if *name == index => {
                columns.push(column);
                *any_null |= nullable;
            }
            _ => indexes.push((index, vec![column], nullable)),
        }
    }
    indexes
        .into_iter()
        .find(|(name, columns, nullable)| {
            columns.iter().all(Option::is_some) && (name == "PRIMARY" || !nullable)
        })
        .map(|(_, columns, _)| columns.into_iter().flatten().collect())
}

/// Marks the columns of each table's key, and its size.
fn with_keys(columns: &mut [Column], keys: &Keys) {
    for origin in columns
        .iter_mut()
        .filter_map(|column| column.origin.as_mut())
    {
        let Some(key) = keys.get(&(origin.schema.clone(), origin.table.clone())) else {
            continue;
        };
        origin.key = key
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&origin.column));
        origin.key_size = u16::try_from(key.len()).unwrap_or(u16::MAX);
    }
}

/// Runs the statements of changes in order, each changing one row, then
/// reads back the rows changed and added by their key. A statement the
/// server refuses is the failure of its change; a cancel or a broken
/// connection is a fault.
async fn apply_all(
    live: &mut Live,
    apply: &Apply,
    statements: &[Statement],
) -> Result<Result<Vec<ReadBack>, Failure>, Fault> {
    let failed = |change: Option<u32>, err: &mysql_async::Error| {
        let fault = Fault::of(err);
        if fault.lost || fault.stopped || !matches!(err, mysql_async::Error::Server(_)) {
            Err(fault)
        } else {
            Ok(Err(Failure {
                change,
                error: fault.error,
            }))
        }
    };
    let mut back = Vec::new();
    for statement in statements {
        let params = bound(statement.params.iter().map(String::as_str));
        if let Err(err) = live.conn.exec_drop(statement.sql.as_str(), params).await {
            return failed(Some(statement.change), &err);
        }
        if let Err(failure) = changes::one_row(statement, live.conn.affected_rows()) {
            return Ok(Err(failure));
        }
        if statement.kind == Change::Delete {
            continue;
        }
        let mut key = statement.key_after.clone();
        let missing: Vec<usize> = (0..key.len()).filter(|&n| key[n].is_none()).collect();
        if let ([one], Change::Insert) = (missing.as_slice(), statement.kind)
            && let Some(id) = live.conn.last_insert_id().filter(|&id| id > 0)
        {
            key[*one] = Some(id.to_string());
        }
        if let Some(key) = key.into_iter().collect::<Option<Vec<String>>>() {
            back.push((statement.change, key));
        }
    }
    let mut read = Vec::new();
    for (change, key) in back {
        match read_back(live, apply, &key).await {
            Ok(Some(cells)) => read.push(ReadBack { change, cells }),
            Ok(None) => {}
            Err(err) => return failed(None, &err),
        }
    }
    Ok(Ok(read))
}

fn bound<'a>(values: impl Iterator<Item = &'a str>) -> Params {
    let values: Vec<Value> = values
        .map(|value| Value::Bytes(value.as_bytes().to_vec()))
        .collect();
    if values.is_empty() {
        Params::Empty
    } else {
        Params::Positional(values)
    }
}

/// The row of `key` as the grid reads it, `None` when it is gone.
async fn read_back(
    live: &mut Live,
    apply: &Apply,
    key: &[String],
) -> Result<Option<Vec<Cell>>, mysql_async::Error> {
    let engine = querion_db_protocol::Engine::Mysql;
    let names: Vec<String> = apply
        .columns
        .iter()
        .map(|column| changes::quoted(&column.name, engine))
        .collect();
    let found: Vec<String> = changes::key_columns(apply)
        .into_iter()
        .map(|n| format!("{} = ?", changes::quoted(&apply.columns[n].name, engine)))
        .collect();
    let sql = format!(
        "SELECT {} FROM {} WHERE {}",
        names.join(", "),
        changes::table(apply, engine),
        found.join(" AND ")
    );
    let result = live
        .conn
        .exec_iter(sql, bound(key.iter().map(String::as_str)))
        .await?;
    let columns = result.columns();
    let rows: Vec<mysql_async::Row> = result.collect_and_drop().await?;
    let columns = columns.as_deref().unwrap_or(&[]);
    Ok(rows.first().map(|row| {
        let mut cells: Vec<Cell> = (0..row.len())
            .map(|n| {
                let column = columns.get(n);
                let binary = column.is_some_and(is_binary);
                match row.as_ref(n) {
                    None | Some(Value::NULL) => Cell::Null,
                    Some(Value::Bytes(bytes)) if binary => Cell::bytes(bytes),
                    Some(Value::Bytes(bytes)) => Cell::text(bytes),
                    Some(value) => Cell::text(as_text(value, column).as_bytes()),
                }
            })
            .collect();
        fit_row(&mut cells);
        cells
    }))
}

/// A value of the binary protocol as the text protocol writes it.
fn as_text(value: &Value, column: Option<&mysql_async::Column>) -> String {
    use ColumnType::{MYSQL_TYPE_DATE, MYSQL_TYPE_NEWDATE};

    let decimals = column.map_or(0, |column| usize::from(column.decimals()).min(6));
    let fraction = |micros: u32| {
        if decimals == 0 {
            String::new()
        } else {
            let digits = format!("{micros:06}");
            format!(".{}", &digits[..decimals])
        }
    };
    match *value {
        Value::Int(n) => n.to_string(),
        Value::UInt(n) => n.to_string(),
        Value::Float(n) => n.to_string(),
        Value::Double(n) => n.to_string(),
        Value::Date(year, month, day, hour, minute, second, micros) => {
            let date = format!("{year:04}-{month:02}-{day:02}");
            let only_date = column.is_some_and(|column| {
                matches!(column.column_type(), MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE)
            });
            if only_date {
                date
            } else {
                format!(
                    "{date} {hour:02}:{minute:02}:{second:02}{}",
                    fraction(micros)
                )
            }
        }
        Value::Time(negative, days, hours, minutes, seconds, micros) => {
            let sign = if negative { "-" } else { "" };
            let hours = u32::from(hours) + days * 24;
            format!(
                "{sign}{hours:02}:{minutes:02}:{seconds:02}{}",
                fraction(micros)
            )
        }
        Value::NULL | Value::Bytes(_) => value.as_sql(false),
    }
}

/// Stops the rows left, checks that the run kept to its read-only
/// transaction and ends that.
async fn end(live: &mut Live, begun: bool, ok: bool, unread: bool) -> Finished {
    if unread {
        // Reading a large result to its end would block: the server stops
        // it after the rows it has sent.
        if let Err(error) = live.kill.send().await {
            return Finished::Close(format!(
                "cannot stop the statement: {}; the connection was closed",
                error.message
            ));
        }
        live.killed = true;
        match rest(live).await {
            Err(fault) if fault.lost => return Finished::Lost(fault.error.message),
            _ => {}
        }
    }
    if !begun {
        return match settle(live).await {
            Err(fault) => Finished::Lost(fault.error.message),
            Ok(()) => Finished::Ok,
        };
    }
    if let Err(fault) = settle(live).await {
        return Finished::Lost(fault.error.message);
    }
    let check = if live.mariadb {
        "SELECT @@in_transaction, @@tx_read_only"
    } else {
        "SELECT 1, @@transaction_read_only"
    };
    let state: Option<(i64, i64)> = match live.conn.query_first(check).await {
        Ok(state) => state,
        Err(err) if err.is_fatal() => return Finished::Lost(error_of(&err).message),
        Err(_) => None,
    };
    let Some((in_transaction, read_only)) = state else {
        return Finished::Left;
    };
    if read_only != 1 || (ok && in_transaction != 1) {
        return Finished::Left;
    }
    let sql = if ok { "COMMIT" } else { "ROLLBACK" };
    match live.conn.query_drop(sql).await {
        Err(err) if err.is_fatal() => Finished::Lost(error_of(&err).message),
        Err(err) if ok => Finished::Refused(error_of(&err)),
        Ok(()) | Err(_) => Finished::Ok,
    }
}

/// Why a statement is not sent.
fn refusal(sql: &str, read_only: bool) -> Option<Error> {
    if sql.contains('\0') {
        return Some(Error::new("the statement has a NUL character"));
    }
    if statements(sql, Dialect::Mysql).is_empty() {
        return Some(Error::new("no statement"));
    }
    let action = mysql_action(sent(sql));
    if !read_only {
        return (action == MysqlAction::Autocommit)
            .then(|| Error::new("not available: database_commit_mode sets how transactions end"));
    }
    let why = match action {
        MysqlAction::Other => return None,
        MysqlAction::Transaction => {
            "transaction control is not available on a read-only connection"
        }
        MysqlAction::Mode | MysqlAction::Autocommit => {
            "not available on a read-only connection: it sets how transactions begin and end"
        }
        MysqlAction::Executable => {
            "not available on a read-only connection: it starts with an executable comment"
        }
    };
    Some(Error::new(why))
}

/// The text the server is sent: the statement alone when the text has one,
/// without the client's `DELIMITER` and the delimiter it set.
fn sent(sql: &str) -> &str {
    match statements(sql, Dialect::Mysql).as_slice() {
        [one] => &sql[one.range.clone()],
        _ => sql,
    }
}

/// The transaction of a MySQL session after `sql`, which MySQL does not
/// tell: on when unsure. In manual mode every statement opens one but
/// those that end one; a deadlock rolls it back.
fn guessed(
    before: Transaction,
    commit: Commit,
    sql: &str,
    ok: bool,
    code: Option<u16>,
) -> Transaction {
    if code == Some(DEADLOCK) {
        return Transaction::Idle;
    }
    if ok && begins_transaction(sql, Dialect::Mysql) {
        return Transaction::Open;
    }
    if ok && (ends_transaction(sql, Dialect::Mysql) || mysql_commits(sql)) {
        return Transaction::Idle;
    }
    match commit {
        Commit::Manual => Transaction::Open,
        Commit::Auto => before,
    }
}

/// Whether a statement's count is of rows it changed: a `WITH` changes
/// them when it has no rows to show.
fn changes_rows(sql: &str, shown: bool) -> bool {
    let first = statements(sql, Dialect::Mysql).into_iter().next();
    let keyword = first.and_then(|first| first.keyword);
    keyword.is_some_and(|range| {
        let keyword = &sql[range];
        let is = |word: &str| keyword.eq_ignore_ascii_case(word);
        is("insert") || is("update") || is("delete") || is("replace") || (is("with") && !shown)
    })
}

fn is_binary(column: &mysql_async::Column) -> bool {
    use ColumnType::{
        MYSQL_TYPE_BIT, MYSQL_TYPE_BLOB, MYSQL_TYPE_GEOMETRY, MYSQL_TYPE_LONG_BLOB,
        MYSQL_TYPE_MEDIUM_BLOB, MYSQL_TYPE_STRING, MYSQL_TYPE_TINY_BLOB, MYSQL_TYPE_VAR_STRING,
        MYSQL_TYPE_VARCHAR,
    };

    match column.column_type() {
        MYSQL_TYPE_BIT | MYSQL_TYPE_GEOMETRY => true,
        MYSQL_TYPE_STRING
        | MYSQL_TYPE_VAR_STRING
        | MYSQL_TYPE_VARCHAR
        | MYSQL_TYPE_TINY_BLOB
        | MYSQL_TYPE_MEDIUM_BLOB
        | MYSQL_TYPE_LONG_BLOB
        | MYSQL_TYPE_BLOB => column.character_set() == BINARY,
        _ => false,
    }
}

fn column(column: &mysql_async::Column) -> Column {
    use ColumnType::{
        MYSQL_TYPE_BIT, MYSQL_TYPE_BLOB, MYSQL_TYPE_DATE, MYSQL_TYPE_DATETIME,
        MYSQL_TYPE_DATETIME2, MYSQL_TYPE_DECIMAL, MYSQL_TYPE_DOUBLE, MYSQL_TYPE_ENUM,
        MYSQL_TYPE_FLOAT, MYSQL_TYPE_GEOMETRY, MYSQL_TYPE_INT24, MYSQL_TYPE_JSON, MYSQL_TYPE_LONG,
        MYSQL_TYPE_LONG_BLOB, MYSQL_TYPE_LONGLONG, MYSQL_TYPE_MEDIUM_BLOB, MYSQL_TYPE_NEWDATE,
        MYSQL_TYPE_NEWDECIMAL, MYSQL_TYPE_NULL, MYSQL_TYPE_SET, MYSQL_TYPE_SHORT,
        MYSQL_TYPE_STRING, MYSQL_TYPE_TIME, MYSQL_TYPE_TIME2, MYSQL_TYPE_TIMESTAMP,
        MYSQL_TYPE_TIMESTAMP2, MYSQL_TYPE_TINY, MYSQL_TYPE_TINY_BLOB, MYSQL_TYPE_VAR_STRING,
        MYSQL_TYPE_VARCHAR, MYSQL_TYPE_YEAR,
    };

    let flags = column.flags();
    let unsigned = flags.contains(ColumnFlags::UNSIGNED_FLAG);
    let binary = is_binary(column);
    let number = |name: &str| {
        let name = if unsigned {
            format!("{name} unsigned")
        } else {
            name.to_owned()
        };
        (name, Class::Number)
    };
    let (name, class) = match column.column_type() {
        MYSQL_TYPE_TINY => number("tinyint"),
        MYSQL_TYPE_SHORT => number("smallint"),
        MYSQL_TYPE_INT24 => number("mediumint"),
        MYSQL_TYPE_LONG => number("int"),
        MYSQL_TYPE_LONGLONG => number("bigint"),
        MYSQL_TYPE_FLOAT => number("float"),
        MYSQL_TYPE_DOUBLE => number("double"),
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => number("decimal"),
        MYSQL_TYPE_YEAR => ("year".to_owned(), Class::Time),
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => ("date".to_owned(), Class::Time),
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => ("time".to_owned(), Class::Time),
        MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 => ("datetime".to_owned(), Class::Time),
        MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => ("timestamp".to_owned(), Class::Time),
        MYSQL_TYPE_JSON => ("json".to_owned(), Class::Json),
        MYSQL_TYPE_BIT => ("bit".to_owned(), Class::Binary),
        MYSQL_TYPE_GEOMETRY => ("geometry".to_owned(), Class::Binary),
        MYSQL_TYPE_ENUM => ("enum".to_owned(), Class::Text),
        MYSQL_TYPE_SET => ("set".to_owned(), Class::Text),
        _ if flags.contains(ColumnFlags::ENUM_FLAG) => ("enum".to_owned(), Class::Text),
        _ if flags.contains(ColumnFlags::SET_FLAG) => ("set".to_owned(), Class::Text),
        MYSQL_TYPE_STRING if binary => ("binary".to_owned(), Class::Binary),
        MYSQL_TYPE_STRING => ("char".to_owned(), Class::Text),
        MYSQL_TYPE_VAR_STRING | MYSQL_TYPE_VARCHAR if binary => {
            ("varbinary".to_owned(), Class::Binary)
        }
        MYSQL_TYPE_VAR_STRING | MYSQL_TYPE_VARCHAR => ("varchar".to_owned(), Class::Text),
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB | MYSQL_TYPE_BLOB
            if binary =>
        {
            ("blob".to_owned(), Class::Binary)
        }
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB | MYSQL_TYPE_BLOB => {
            ("text".to_owned(), Class::Text)
        }
        MYSQL_TYPE_NULL => ("null".to_owned(), Class::Other),
        other => {
            let name = format!("{other:?}");
            let name = name.trim_start_matches("MYSQL_TYPE_").to_ascii_lowercase();
            (name, Class::Other)
        }
    };
    let (schema, table, of) = (
        column.schema_str(),
        column.org_table_str(),
        column.org_name_str(),
    );
    let origin = (!schema.is_empty() && !table.is_empty() && !of.is_empty()).then(|| Origin {
        schema: schema.into_owned(),
        table: table.into_owned(),
        column: of.into_owned(),
        key: flags.contains(ColumnFlags::PRI_KEY_FLAG),
        key_size: 0,
    });
    Column::new(&column.name_str(), &name, class, origin)
}

/// The error in the server's words, its number as its code.
fn error_of(err: &mysql_async::Error) -> Error {
    match err {
        mysql_async::Error::Server(err) => {
            let mut error = Error::new(&err.message);
            error.code = Some(err.code.to_string());
            error
        }
        mysql_async::Error::Driver(DriverError::ConnectionClosed) => {
            Error::new("the server closed the connection")
        }
        mysql_async::Error::Driver(DriverError::CleartextPluginDisabled) => {
            Error::new("the server asks for the password in clear text, which is refused")
        }
        mysql_async::Error::Driver(DriverError::LocalInfile(_)) => {
            Error::new("the server asked for a file of this machine, which is refused")
        }
        mysql_async::Error::Io(err) => Error::new(format!("the connection failed: {err}")),
        err => Error::new(err.to_string()),
    }
}

fn refused(err: &mysql_async::Error) -> Refused {
    match err {
        mysql_async::Error::Server(server) if ACCESS_DENIED.contains(&server.code) => {
            Refused::Password(error_of(err))
        }
        _ => Refused::Other(error_of(err)),
    }
}

/// Connects once; gives the server's name too.
async fn connect(
    server: &Server,
    account: &Account,
    password: Option<&Password>,
    notices: &Notices,
    access: Access,
) -> Result<(Live, String), Refused> {
    let work = connect_now(server, account, password, notices, access);
    timeout(CONNECT_TIMEOUT, work).await.unwrap_or_else(|_| {
        Err(Refused::Other(Error::new(format!(
            "cannot connect to {}: timed out",
            place(server)
        ))))
    })
}

/// The server as errors name it: its socket, or its host and port.
fn place(server: &Server) -> String {
    if server.host.starts_with('/') {
        server.host.clone()
    } else {
        format!("{}, port {}", server.host, server.port)
    }
}

async fn connect_now(
    server: &Server,
    account: &Account,
    password: Option<&Password>,
    notices: &Notices,
    access: Access,
) -> Result<(Live, String), Refused> {
    let through = |refused: Refused| match (&server.tunnel, refused) {
        (Some(tunnel), Refused::Other(error)) if error.code.is_none() => {
            Refused::Other(Error::new(format!(
                "cannot connect to {} through {}: {}",
                place(server),
                tunnel.ssh,
                error.message
            )))
        }
        (_, refused) => refused,
    };
    connect_with(server, account, password, notices, access)
        .await
        .map_err(through)
}

async fn connect_with(
    server: &Server,
    account: &Account,
    password: Option<&Password>,
    notices: &Notices,
    access: Access,
) -> Result<(Live, String), Refused> {
    let mode = tls::mode(server, account.is_loopback());
    let into = match &server.docker {
        Some(docker) => Some(into_container(server, &docker.ways).await?),
        None => None,
    };
    let (builder, bridge) = options(server, password, into)?;
    let ssl = match mode {
        TlsMode::Off => None,
        _ => Some(ssl_opts(server, mode).map_err(Refused::Other)?),
    };
    let first = Opts::from(builder.clone().ssl_opts(ssl.clone()));
    let (conn, opts, encrypted) = match Conn::new(first.clone()).await {
        Ok(conn) => (conn, first, ssl.is_some()),
        Err(mysql_async::Error::Driver(DriverError::NoClientSslFlagFromServer))
            if mode == TlsMode::Prefer =>
        {
            let plain = Opts::from(builder.ssl_opts(None));
            let conn = Conn::new(plain.clone())
                .await
                .map_err(|err| refused(&err))?;
            (conn, plain, false)
        }
        Err(err) => return Err(refused(&err)),
    };
    let mut conn = conn;
    let other = |err: mysql_async::Error| Refused::Other(error_of(&err));
    let transactions = match access {
        Access {
            read_only: true, ..
        } => Some("SET SESSION TRANSACTION READ ONLY"),
        Access {
            commit: Commit::Manual,
            ..
        } => Some("SET autocommit = 0"),
        Access { .. } => None,
    };
    let timeout_setup = format!("SET SESSION net_write_timeout = {NET_WRITE_TIMEOUT}");
    for setup in transactions.into_iter().chain([timeout_setup.as_str()]) {
        conn.query_drop(setup).await.map_err(other)?;
    }
    let (version, sql_mode): (String, String) = conn
        .query_first("SELECT VERSION(), @@SESSION.sql_mode")
        .await
        .map_err(other)?
        .unwrap_or_default();
    if mode == TlsMode::Require {
        notices.send("the server's certificate is not checked".to_owned());
    }
    let reading: Vec<&str> = READING_MODES
        .into_iter()
        .filter(|mode| sql_mode.split(',').any(|set| set == *mode))
        .collect();
    if !reading.is_empty() {
        notices.send(format!(
            "sql_mode has {}: statements are split as without it",
            reading.join(" and ")
        ));
    }
    let mariadb = version.contains("MariaDB");
    let number = version.split('-').next().unwrap_or(&version);
    let engine = if mariadb { "MariaDB" } else { "MySQL" };
    let encrypted = if encrypted { ", TLS" } else { "" };
    let live = Live {
        kill: Kill {
            opts,
            id: conn.id(),
        },
        conn,
        _bridge: bridge,
        mariadb,
        killed: false,
    };
    Ok((live, format!("{engine} {number}{encrypted}")))
}

/// A port that leads into the container by the first way whose server
/// greets.
async fn into_container(server: &Server, ways: &[Way]) -> Result<Bridge, Refused> {
    let host = server.host.trim_start_matches('[').trim_end_matches(']');
    let (stream, dial, way) = ways::greeted(ways).await.map_err(|err| {
        Refused::Other(Error::new(format!(
            "cannot connect to {host}, port {} by {err}",
            server.port
        )))
    })?;
    let bridge = Bridge::to(dial, Some(stream))
        .map_err(|err| Refused::Other(Error::new(format!("no port for the container: {err}"))))?;
    ways::taken(server, way);
    Ok(bridge)
}

/// The options of a connection without TLS, and the port it goes
/// through to an ssh tunnel or a container, `into` for the latter.
fn options(
    server: &Server,
    password: Option<&Password>,
    into: Option<Bridge>,
) -> Result<(OptsBuilder, Option<Bridge>), Refused> {
    let pass = password
        .map(|password| String::from_utf8(password.bytes().to_vec()))
        .transpose()
        .map_err(|_| {
            Refused::Other(Error::new(
                "the password is not UTF-8, which the MySQL driver needs",
            ))
        })?;
    let host = server.host.trim_start_matches('[').trim_end_matches(']');
    let builder = OptsBuilder::default()
        .user(Some(server.user.as_str()))
        .pass(pass)
        .db_name(server.database.as_deref())
        .prefer_socket(false)
        .stmt_cache_size(0_usize)
        .tcp_nodelay(true)
        .tcp_keepalive(Some(KEEPALIVE))
        .enable_cleartext_plugin(false)
        // A row set to the values it has counts as changed, so that each
        // statement of an apply is seen to find its row.
        .client_found_rows(true)
        .connect_attribute("program_name", "querion");
    // A socket has no TLS, so the forward of one needs no bridge: the
    // bridge only lets the driver's TLS run over a Unix socket.
    if let (None, Some(tunnel)) = (&into, &server.tunnel)
        && host.starts_with('/')
    {
        let path = tunnel.socket.to_string_lossy().into_owned();
        return Ok((builder.socket(Some(path)), None));
    }
    let bridge = match into {
        Some(bridge) => Some(bridge),
        None => server
            .tunnel
            .as_ref()
            .map(|tunnel| Bridge::open(tunnel.socket.clone()))
            .transpose()
            .map_err(|err| {
                Refused::Other(Error::new(format!("no port for the ssh tunnel: {err}")))
            })?,
    };
    let builder = match &bridge {
        Some(bridge) => builder
            .ip_or_hostname(Ipv4Addr::LOCALHOST.to_string())
            .tcp_port(bridge.port()),
        None if host.starts_with('/') => builder.socket(Some(host)),
        None => builder.ip_or_hostname(host).tcp_port(server.port),
    };
    Ok((builder, bridge))
}

/// Through a tunnel or into a container the driver connects to
/// 127.0.0.1, and the server's name is still checked against `host`.
fn ssl_opts(server: &Server, mode: TlsMode) -> Result<SslOpts, Error> {
    let mut ssl = SslOpts::default();
    if server.tunnel.is_some() || server.docker.is_some() {
        let host = server.host.trim_start_matches('[').trim_end_matches(']');
        ssl = ssl.with_danger_tls_hostname_override(Some(host.to_owned()));
    }
    if mode == TlsMode::Verify {
        let (_, roots) = tls::roots(server.ca.as_ref())?;
        let roots = roots.into_iter().map(|cert| cert.to_vec().into()).collect();
        ssl = ssl.with_root_certs(roots).with_disable_built_in_roots(true);
    } else {
        // Never consulted: every certificate is taken.
        ssl = ssl.with_danger_accept_invalid_certs(true);
    }
    if let Some(client) = &server.client {
        let (cert, key) = tls::client_pem(client)?;
        let identity = ClientIdentity::new(cert.into(), key.to_vec().into());
        ssl = ssl.with_client_identity(Some(identity));
    }
    Ok(ssl)
}

#[cfg(test)]
mod tests;
