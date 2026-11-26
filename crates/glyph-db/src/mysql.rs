//! MySQL and MariaDB. A statement runs in a read-only transaction of its
//! own over the text protocol, and its rows are read off the connection a
//! page at a time: the server waits while they are not read.

use std::future::{Future, ready};
use std::pin::pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glyph_db_protocol::{
    Cell, Class, Column, Error, FromHelper, Origin, PAGE_ROWS, PAGE_WEIGHT, RunId, Server, Sql,
    TlsMode, fit_row, row_weight,
};
use glyph_sql::{Dialect, MysqlAction, mysql_action, statements};
use mysql_async::consts::{ColumnFlags, ColumnType};
use mysql_async::prelude::Queryable;
use mysql_async::{
    ClientIdentity, Conn, DriverError, Opts, OptsBuilder, QueryResult, SslOpts, TextProtocol, Value,
};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::Notify;
use tokio::time::timeout;

use crate::answers::{After, Answers, Ended, Wait};
use crate::secret::{self, Account, Engine, Files, Opened, Password, Refused};
use crate::session::{IDLE, Idle, Mail, Mailbox, Notices};
use crate::tls;

const BEGIN: &str = "START TRANSACTION READ ONLY";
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
/// The character set number of binary data.
const BINARY: u16 = 63;
/// The `sql_mode`s that change how statements are read.
const READING_MODES: [&str; 2] = ["ANSI_QUOTES", "NO_BACKSLASH_ESCAPES"];

pub(crate) fn serve(server: &Server, mailbox: &Mailbox) {
    serve_with(server, mailbox, Files::from_env(), IDLE);
}

fn serve_with(server: &Server, mailbox: &Mailbox, files: Files, idle: Duration) {
    let runtime = match Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(err) => return mailbox.not_opened(Error::new(err.to_string())),
    };
    let posted = Arc::new(Notify::new());
    let wake = Arc::clone(&posted);
    mailbox.wake_with(move || wake.notify_one());
    let stopped = Arc::new(Notify::new());
    let stop = Arc::clone(&stopped);
    mailbox
        .canceller()
        .interrupt_with(move || stop.notify_one());
    let mut session = Session {
        server,
        account: account(server),
        files,
        mailbox,
        runtime,
        posted,
        stopped,
        idle,
        live: None,
        password: None,
    };
    if session.open() {
        session.serve();
        session.close();
    }
}

fn account(server: &Server) -> Account {
    Account {
        name: server.name.clone(),
        engine: Engine::Mysql,
        host: server.host.clone(),
        port: server.port,
        user: server.user.clone(),
        database: server.database.clone().unwrap_or_default(),
        ssh: None,
        keyring: server.keyring,
    }
}

/// A connection and how to stop what it runs.
struct Live {
    conn: Conn,
    kill: Kill,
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

impl Session<'_> {
    /// Opens the session; false when it did not.
    fn open(&mut self) -> bool {
        let opened = secret::open(&self.account, &self.files, self.mailbox, |password| {
            self.connect(password)
        });
        self.up(opened)
    }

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
        self.runtime.block_on(async {
            let connected = connect(self.server, &self.account, password, &notices);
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

    fn serve(&mut self) {
        let mut next = None;
        loop {
            let mail = match next.take() {
                Some(mail) => mail,
                None => match self.mailbox.next() {
                    Some(mail) => mail,
                    None => return,
                },
            };
            if let Mail::Execute { run, sql } = mail {
                match self.execute(run, &sql) {
                    After::Next => {}
                    After::Take(mail) => next = Some(mail),
                    After::Close => return,
                }
            }
        }
    }

    /// Says goodbye to the server.
    fn close(&mut self) {
        if let Some(live) = self.live.take() {
            let wait = async { timeout(CLOSE_WAIT, live.conn.disconnect()).await };
            self.runtime.block_on(wait).ok();
        }
    }

    fn lose(&mut self, reason: String) {
        self.live = None;
        self.mailbox.lost(reason);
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
        if let Some(error) = refusal(&sql.0) {
            return tell(answers.failed(error));
        }
        if answers.timed(|| ()).is_none() {
            return tell(answers.cancelled());
        }
        if self.live.is_none() {
            mailbox.connecting();
            let kept = self.password.clone();
            let connect = |password: Option<&Password>| self.connect(password);
            match secret::reopen(&self.account, &self.files, mailbox, kept.as_ref(), connect) {
                Ok(opened) => {
                    if !self.up(opened) {
                        return After::Close;
                    }
                }
                Err(error) => {
                    let reason = error.message.clone();
                    let after = tell(answers.failed(error));
                    self.lose(reason);
                    return after;
                }
            }
        }
        let Ran {
            halt,
            begun,
            ok,
            unread,
        } = self.run(&mut answers, sent(&sql.0));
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
        let started = self.timed(answers, async |live| {
            settle(live).await?;
            live.conn
                .query_drop(BEGIN)
                .await
                .map_err(|err| Fault::of(&err))?;
            begun = true;
            start(live, sql).await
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
                    Some(Wait::Ended(ended)) => return Some(ended),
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
/// runs it up to its first page; without columns up to its end.
async fn start(live: &mut Live, sql: &str) -> Result<(Vec<Column>, Rows, Page), Fault> {
    let statement = live.conn.prep(sql).await.map_err(|err| Fault::of(&err))?;
    let params = statement.num_params();
    live.conn
        .close(statement)
        .await
        .map_err(|err| Fault::of(&err))?;
    if params > 0 {
        let error = "the statement has parameters without values";
        return Err(Fault::own(Error::new(error)));
    }
    let result = live
        .conn
        .query_iter(sql)
        .await
        .map_err(|err| Fault::of(&err))?;
    let described = result.columns();
    drop(result);
    let described = described.as_deref().unwrap_or(&[]);
    let columns: Vec<Column> = described.iter().map(column).collect();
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
        let mut cells: Vec<Cell> = (0..row.len())
            .map(|n| {
                let binary = self.binary.get(n).copied().unwrap_or(false);
                match row.as_ref(n) {
                    None | Some(Value::NULL) => Cell::Null,
                    Some(Value::Bytes(bytes)) if binary => Cell::bytes(bytes),
                    Some(Value::Bytes(bytes)) => Cell::text(bytes),
                    Some(value) => Cell::text(value.as_sql(false).as_bytes()),
                }
            })
            .collect();
        fit_row(&mut cells);
        Ok(Some(cells))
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
        return Finished::Ok;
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
fn refusal(sql: &str) -> Option<Error> {
    if sql.contains('\0') {
        return Some(Error::new("the statement has a NUL character"));
    }
    if statements(sql, Dialect::Mysql).is_empty() {
        return Some(Error::new("no statement"));
    }
    let why = match mysql_action(sent(sql)) {
        MysqlAction::Other => return None,
        MysqlAction::Transaction => {
            "transaction control is not available on a read-only connection"
        }
        MysqlAction::Mode => {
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
) -> Result<(Live, String), Refused> {
    let work = connect_now(server, account, password, notices);
    timeout(CONNECT_TIMEOUT, work).await.unwrap_or_else(|_| {
        Err(Refused::Other(Error::new(format!(
            "cannot connect to {}, port {}: timed out",
            server.host, server.port
        ))))
    })
}

async fn connect_now(
    server: &Server,
    account: &Account,
    password: Option<&Password>,
    notices: &Notices,
) -> Result<(Live, String), Refused> {
    let mode = tls::mode(server, account.is_loopback());
    let pass = password
        .map(|password| String::from_utf8(password.bytes().to_vec()))
        .transpose()
        .map_err(|_| {
            Refused::Other(Error::new(
                "the password is not UTF-8, which the MySQL driver needs",
            ))
        })?;
    let host = server.host.trim_start_matches('[').trim_end_matches(']');
    let mut builder = OptsBuilder::default()
        .user(Some(server.user.as_str()))
        .pass(pass)
        .db_name(server.database.as_deref())
        .prefer_socket(false)
        .stmt_cache_size(0_usize)
        .tcp_nodelay(true)
        .tcp_keepalive(Some(KEEPALIVE))
        .enable_cleartext_plugin(false)
        .connect_attribute("program_name", "glyph");
    builder = if host.starts_with('/') {
        builder.socket(Some(host))
    } else {
        builder.ip_or_hostname(host).tcp_port(server.port)
    };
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
    for setup in [
        "SET SESSION TRANSACTION READ ONLY".to_owned(),
        format!("SET SESSION net_write_timeout = {NET_WRITE_TIMEOUT}"),
    ] {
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
        mariadb,
        killed: false,
    };
    Ok((live, format!("{engine} {number}{encrypted}")))
}

fn ssl_opts(server: &Server, mode: TlsMode) -> Result<SslOpts, Error> {
    let mut ssl = SslOpts::default();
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
