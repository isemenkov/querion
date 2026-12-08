use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use querion_db_protocol::{
    Access, Apply, Catalog, Cell, Column, Commit, Error, Export, Framer, FromHelper, Names, Of,
    ReadBack, RunId, SchemaEntry, SchemaRead, SessionId, Sql, Target, ToHelper, Transaction,
    decode, encode,
};
use rusqlite::Connection;

pub(crate) const LIMIT: Duration = Duration::from_secs(20);
/// How long nothing is waited for.
pub(crate) const QUIET: Duration = Duration::from_millis(200);
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) const SESSION: SessionId = SessionId(1);

pub(crate) struct TestDir(PathBuf);

impl TestDir {
    pub(crate) fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "querion-db-test-{}-{}",
            process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        Self(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// A database file made by `sql`.
    pub(crate) fn database(&self, name: &str, sql: &str) -> PathBuf {
        let path = self.0.join(name);
        Connection::open(&path)
            .and_then(|connection| connection.execute_batch(sql))
            .unwrap_or_else(|err| panic!("{err}"));
        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

pub(crate) struct Helper {
    pub(crate) child: Child,
    pub(crate) stdin: Option<ChildStdin>,
    messages: Receiver<FromHelper>,
    runs: u64,
}

impl Helper {
    /// A helper that has had nothing said to it.
    pub(crate) fn silent() -> Self {
        Self::spawn(|_| {})
    }

    /// A helper started as `setup` changes its command, that has had
    /// nothing said to it.
    fn spawn(setup: impl FnOnce(&mut Command)) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_querion-db"));
        setup(&mut command);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|err| panic!("{err}"));
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take().unwrap_or_else(|| panic!("no stdout"));
        let (sender, messages) = channel();
        thread::spawn(move || {
            let mut framer = Framer::new();
            let mut buffer = vec![0; 64 * 1024];
            while let Ok(n @ 1..) = stdout.read(&mut buffer) {
                framer.feed(&buffer[..n]);
                while let Some(payload) = framer.next_frame().unwrap_or_else(|err| panic!("{err}"))
                {
                    let message = decode(&payload).unwrap_or_else(|err| panic!("{err}"));
                    if sender.send(message).is_err() {
                        return;
                    }
                }
            }
        });
        Self {
            child,
            stdin,
            messages,
            runs: 0,
        }
    }

    pub(crate) fn new() -> Self {
        Self::with(|_| {})
    }

    /// A helper said hello to, started as `setup` changes its command.
    pub(crate) fn with(setup: impl FnOnce(&mut Command)) -> Self {
        let mut helper = Self::spawn(setup);
        helper.send(&ToHelper::Hello {
            version: VERSION.to_owned(),
        });
        assert_eq!(
            helper.next(),
            FromHelper::Hello {
                version: VERSION.to_owned()
            }
        );
        helper
    }

    /// A helper with `path` open as `SESSION`.
    pub(crate) fn on(path: &Path) -> Self {
        let mut helper = Self::new();
        helper.open(SESSION, path);
        match helper.next() {
            FromHelper::Opened { session, server } => {
                assert_eq!(session, SESSION);
                assert!(server.starts_with("SQLite 3."), "{server}");
            }
            other => panic!("{other:?}"),
        }
        helper
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) {
        self.stdin
            .as_mut()
            .unwrap_or_else(|| panic!("stdin is closed"))
            .write_all(bytes)
            .unwrap_or_else(|err| panic!("{err}"));
    }

    pub(crate) fn send(&mut self, message: &ToHelper) {
        let frame = encode(message).unwrap_or_else(|err| panic!("{err}"));
        self.write(&frame);
    }

    pub(crate) fn open(&mut self, session: SessionId, path: &Path) {
        self.open_target(
            session,
            Target::Sqlite {
                path: path.to_path_buf(),
            },
        );
    }

    pub(crate) fn open_target(&mut self, session: SessionId, target: Target) {
        self.open_with(
            session,
            target,
            Access {
                read_only: true,
                ..Access::default()
            },
        );
    }

    pub(crate) fn open_with(&mut self, session: SessionId, target: Target, access: Access) {
        self.send(&ToHelper::Open {
            session,
            target,
            access,
        });
    }

    pub(crate) fn execute_in(&mut self, session: SessionId, sql: &str) -> RunId {
        self.runs += 1;
        let run = RunId(self.runs);
        self.send(&ToHelper::Execute {
            session,
            run,
            sql: Sql(sql.to_owned()),
        });
        run
    }

    pub(crate) fn execute(&mut self, sql: &str) -> RunId {
        self.execute_in(SESSION, sql)
    }

    /// Sends changes to apply in `SESSION`; its run.
    pub(crate) fn apply(&mut self, apply: Apply) -> RunId {
        self.runs += 1;
        let run = RunId(self.runs);
        self.send(&ToHelper::Apply {
            session: SESSION,
            run,
            apply: Box::new(apply),
        });
        run
    }

    /// How the changes of `run` ended, the session's states and notices
    /// skipped.
    pub(crate) fn applied(&mut self, run: RunId) -> Applied {
        loop {
            match self.next() {
                FromHelper::Applied { run: of, rows } if of == run => return Applied::Rows(rows),
                FromHelper::NotApplied {
                    run: of,
                    change,
                    error,
                } if of == run => return Applied::Not(change, error.message),
                FromHelper::Failed {
                    of: Of::Run(of),
                    error,
                } if of == run => return Applied::Failed(error.message),
                FromHelper::State { .. } | FromHelper::Notice { .. } => {}
                other => panic!("{other:?}"),
            }
        }
    }

    /// Sends an export of `SESSION`; its run.
    pub(crate) fn export(&mut self, export: Export) -> RunId {
        self.runs += 1;
        let run = RunId(self.runs);
        self.send(&ToHelper::Export {
            session: SESSION,
            run,
            export,
        });
        run
    }

    /// How the export `run` ended: its rows and bytes, or its error;
    /// `on_progress` is called at each `Exporting`.
    pub(crate) fn exported_with(
        &mut self,
        run: RunId,
        mut on_progress: impl FnMut(&mut Self, u64),
    ) -> Result<(u64, u64), Error> {
        loop {
            match self.next() {
                FromHelper::Exporting { run: of, rows, .. } if of == run => on_progress(self, rows),
                FromHelper::Exported {
                    run: of,
                    rows,
                    bytes,
                    ..
                } if of == run => return Ok((rows, bytes)),
                FromHelper::Failed {
                    of: Of::Run(of),
                    error,
                } if of == run => return Err(error),
                FromHelper::Cancelled { run: of } if of == run => {
                    return Err(Error::new("cancelled"));
                }
                FromHelper::Notice { .. } | FromHelper::State { .. } => {}
                other => panic!("{other:?}"),
            }
        }
    }

    pub(crate) fn exported(&mut self, run: RunId) -> Result<(u64, u64), Error> {
        self.exported_with(run, |_, _| {})
    }

    /// The most memory the helper has held, in bytes.
    pub(crate) fn peak_memory(&self) -> u64 {
        let status = fs::read_to_string(format!("/proc/{}/status", self.child.id()))
            .unwrap_or_else(|err| panic!("{err}"));
        let line = status
            .lines()
            .find(|line| line.starts_with("VmHWM:"))
            .unwrap_or_else(|| panic!("no VmHWM"));
        let kib: u64 = line["VmHWM:".len()..]
            .trim()
            .trim_end_matches("kB")
            .trim()
            .parse()
            .unwrap_or_else(|err| panic!("{err}"));
        kib * 1024
    }

    /// Sends a schema read of `session`; its run.
    pub(crate) fn read_schema_in(&mut self, session: SessionId, read: SchemaRead) -> RunId {
        self.runs += 1;
        let run = RunId(self.runs);
        self.send(&ToHelper::Schema { session, run, read });
        run
    }

    /// The entries `read` lists and the count left out, notices skipped.
    pub(crate) fn schema(&mut self, read: SchemaRead) -> (Vec<SchemaEntry>, u64) {
        let run = self.read_schema_in(SESSION, read);
        loop {
            match self.next() {
                FromHelper::Schema {
                    run: of,
                    entries,
                    more,
                } => {
                    assert_eq!(of, run);
                    return (entries, more);
                }
                FromHelper::Notice { .. } => {}
                FromHelper::Failed { error, .. } => panic!("{}", error.message),
                other => panic!("{other:?}"),
            }
        }
    }

    /// What a `Names` read finds, notices skipped.
    pub(crate) fn completion_names(&mut self) -> Names {
        let run = self.read_schema_in(SESSION, SchemaRead::Names);
        loop {
            match self.next() {
                FromHelper::Names { run: of, names } => {
                    assert_eq!(of, run);
                    return names;
                }
                FromHelper::Notice { .. } => {}
                FromHelper::Failed { error, .. } => panic!("{}", error.message),
                other => panic!("{other:?}"),
            }
        }
    }

    /// What a `Catalog` read of `schema`, or of its `table`, finds.
    pub(crate) fn catalog(&mut self, schema: Option<&str>, table: Option<&str>) -> Catalog {
        let read = SchemaRead::Catalog {
            schema: schema.map(str::to_owned),
            table: table.map(str::to_owned),
        };
        let run = self.read_schema_in(SESSION, read);
        loop {
            match self.next() {
                FromHelper::Catalog { run: of, catalog } => {
                    assert_eq!(of, run);
                    return catalog;
                }
                FromHelper::Notice { .. } => {}
                FromHelper::Failed { error, .. } => panic!("{}", error.message),
                other => panic!("{other:?}"),
            }
        }
    }

    /// The names of the entries `read` lists.
    pub(crate) fn names(&mut self, read: SchemaRead) -> Vec<String> {
        self.schema(read).0.into_iter().map(|e| e.name).collect()
    }

    /// The definition `read` gives, or its error's message.
    pub(crate) fn definition(&mut self, read: SchemaRead) -> Result<String, String> {
        let run = self.read_schema_in(SESSION, read);
        loop {
            match self.next() {
                FromHelper::Definition { run: of, sql } => {
                    assert_eq!(of, run);
                    return Ok(sql);
                }
                FromHelper::Failed { error, .. } => return Err(error.message),
                FromHelper::Notice { .. } => {}
                other => panic!("{other:?}"),
            }
        }
    }

    pub(crate) fn next(&mut self) -> FromHelper {
        self.messages
            .recv_timeout(LIMIT)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    pub(crate) fn quiet(&mut self) {
        match self.messages.recv_timeout(QUIET) {
            Err(RecvTimeoutError::Timeout) => {}
            other => panic!("{other:?}"),
        }
    }

    pub(crate) fn columns(&mut self, run: RunId) -> Vec<Column> {
        match self.next() {
            FromHelper::Columns { run: of, columns } => {
                assert_eq!(of, run);
                columns
            }
            FromHelper::Failed { error, .. } => panic!("{}", error.message),
            other => panic!("{other:?}"),
        }
    }

    pub(crate) fn rows(&mut self, run: RunId) -> (Vec<Vec<Cell>>, bool) {
        match self.next() {
            FromHelper::Rows {
                run: of,
                rows,
                more,
            } => {
                assert_eq!(of, run);
                (rows, more)
            }
            other => panic!("{other:?}"),
        }
    }

    pub(crate) fn done(&mut self, run: RunId) -> Option<u64> {
        match self.next() {
            FromHelper::Done {
                run: of, affected, ..
            } => {
                assert_eq!(of, run);
                affected
            }
            other => panic!("{other:?}"),
        }
    }

    /// The session's transaction and mode, as the next message tells them.
    pub(crate) fn state(&mut self) -> (Transaction, Commit) {
        match self.next() {
            FromHelper::State {
                session,
                transaction,
                commit,
            } => {
                assert_eq!(session, SESSION);
                (transaction, commit)
            }
            other => panic!("{other:?}"),
        }
    }

    /// Runs `sql`, which changes the transaction to `transaction`, to its
    /// end; what it changed.
    pub(crate) fn change(&mut self, sql: &str, transaction: Transaction) -> Option<u64> {
        let run = self.execute(sql);
        assert_eq!(self.state().0, transaction, "{sql}");
        self.done(run)
    }

    pub(crate) fn set_commit(&mut self, commit: Commit) {
        self.send(&ToHelper::SetCommit {
            session: SESSION,
            commit,
        });
    }

    pub(crate) fn failed(&mut self, of: Of) -> Error {
        match self.next() {
            FromHelper::Failed { of: what, error } => {
                assert_eq!(what, of);
                error
            }
            other => panic!("{other:?}"),
        }
    }

    /// The columns and the rows of a statement with one page.
    pub(crate) fn select(&mut self, sql: &str) -> (Vec<Column>, Vec<Vec<Cell>>) {
        let run = self.execute(sql);
        let columns = self.columns(run);
        let (rows, more) = self.rows(run);
        assert!(!more);
        assert_eq!(self.done(run), None);
        (columns, rows)
    }

    /// As `select`, of a statement that opens a transaction, which is
    /// told before its run ends.
    pub(crate) fn select_in_transaction(&mut self, sql: &str) -> (Vec<Column>, Vec<Vec<Cell>>) {
        let run = self.execute(sql);
        let (mut columns, mut rows, mut told) = (Vec::new(), Vec::new(), None);
        loop {
            match self.next() {
                FromHelper::State { transaction, .. } => told = Some(transaction),
                FromHelper::Columns { columns: got, .. } => columns = got,
                FromHelper::Rows {
                    rows: got, more, ..
                } => {
                    assert!(!more);
                    rows = got;
                }
                FromHelper::Done { run: of, .. } => break assert_eq!(of, run),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(told, Some(Transaction::Open), "{sql}");
        (columns, rows)
    }

    /// Whether the process ends in time, and its exit code.
    pub(crate) fn exit(&mut self) -> Option<i32> {
        let deadline = Instant::now() + LIMIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap_or_else(|err| panic!("{err}")) {
                return status.code();
            }
            assert!(Instant::now() < deadline, "the helper still runs");
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn stderr(&mut self) -> String {
        let mut text = String::new();
        if let Some(mut stderr) = self.child.stderr.take() {
            stderr.read_to_string(&mut text).ok();
        }
        text
    }
}

impl Drop for Helper {
    // The helper exits at the end of its stdin; a kill would lose its
    // coverage profile, which is written on exit.
    fn drop(&mut self) {
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(2);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

/// How changes ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    Rows(Vec<ReadBack>),
    /// Not applied, as the change or what was around them failed.
    Not(Option<u32>, String),
    Failed(String),
}

pub(crate) fn text(value: &str) -> Cell {
    Cell::Text {
        text: value.to_owned(),
        full: None,
    }
}
