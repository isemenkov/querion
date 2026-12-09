use std::ffi::OsString;
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::answer::Answer;
use crate::schema::{Catalog, Names, SchemaEntry, SchemaRead};

/// Rows a page holds at most.
pub const PAGE_ROWS: usize = 200;
/// The weight a page is sent at, however few rows it holds.
pub const PAGE_WEIGHT: usize = 1024 * 1024;
/// The weight a row is kept under by cutting its longest cells.
pub const ROW_WEIGHT: usize = 4 * 1024 * 1024;
/// Bytes of text a cell holds at most.
pub const TEXT_LIMIT: usize = 64 * 1024;
/// Bytes of a binary value a cell holds at most.
pub const BYTES_LIMIT: usize = 4 * 1024;
/// Bytes a column's, table's or schema's name has at most.
pub const NAME_LIMIT: usize = 1024;
/// Bytes a type's name has at most.
pub const TYPE_LIMIT: usize = 256;
/// Bytes each text of an error has at most.
pub const ERROR_LIMIT: usize = 64 * 1024;

/// What a cell weighs besides its value: about its JSON around it.
const CELL_WEIGHT: usize = 40;

/// A connection to a database, numbered by Querion and never reused.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct SessionId(pub u64);

/// A statement run in a session, numbered by Querion and never reused.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct RunId(pub u64);

/// A question the helper asks, numbered by it and never reused while it
/// runs.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct AskId(pub u64);

/// What a password Querion stored in the keyring is for; `ssh` is empty
/// without a tunnel. A server in a container has `docker`, and `host`
/// empty then.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub struct KeyringItem {
    pub label: String,
    pub engine: String,
    pub host: String,
    pub port: String,
    pub user: String,
    pub ssh: String,
    #[serde(default)]
    pub docker: Option<Box<KeyringDocker>>,
}

/// The container of a keyring item; an item of another connection has
/// neither of these attributes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub struct KeyringDocker {
    /// The container or `project/service`.
    pub container: String,
    /// Empty for the docker command's own.
    pub context: String,
}

/// The text of a statement; its `Debug` says its length only, so no log
/// shows it.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Sql(pub String);

impl fmt::Debug for Sql {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sql({} bytes)", self.0.len())
    }
}

/// What a session connects to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Sqlite {
        #[serde(with = "path_bytes")]
        path: PathBuf,
    },
    Postgres(Server),
    /// MySQL or MariaDB.
    Mysql(Server),
}

/// A server and how to connect to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    /// The connection's name.
    pub name: String,
    /// A name, an address or a socket: PostgreSQL's directory, MySQL's
    /// file.
    pub host: String,
    pub port: u16,
    pub user: String,
    /// `None` for the server's default.
    pub database: Option<String>,
    /// `None` for the default of its host.
    pub tls: Option<TlsMode>,
    /// The certificates to check the server's by, instead of the
    /// system's.
    pub ca: Option<FilePath>,
    pub client: Option<ClientCertificate>,
    /// Whether the keyring is looked in and offered.
    pub keyring: bool,
    /// The ssh tunnel `host` and `port` are reached through; a socket
    /// `host` is then a path on the ssh host.
    pub tunnel: Option<Tunnel>,
    /// The container the server runs in; `host` is its service's or its
    /// own name then, for TLS and password files.
    pub docker: Option<Docker>,
}

/// A server in a container and the ways into it, found by Querion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Docker {
    /// The container or `project/service`, as the connection names it.
    pub container: String,
    /// The docker context, as the connection names it.
    pub context: Option<String>,
    /// Tried in order: the next one when a way refuses, is silent, or
    /// closes before the server's first byte. The last is the answer.
    pub ways: Vec<Way>,
    /// Whether `ContainerPassword` is asked before the other sources.
    pub password: bool,
    /// Docker's own traffic crosses a network unencrypted.
    pub network: bool,
}

/// One way into a container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Way {
    /// What it is, as logged.
    pub label: String,
    pub address: Address,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Address {
    Tcp {
        host: String,
        port: u16,
    },
    /// A socket of Querion's that leads in.
    Unix(#[serde(with = "path_bytes")] PathBuf),
}

/// A forward Querion holds open to a server through ssh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tunnel {
    /// The ssh host, as the connection names it.
    pub ssh: String,
    /// The socket that leads to the server's `host` and `port`, or to its
    /// socket on the ssh host.
    #[serde(with = "path_bytes")]
    pub socket: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TlsMode {
    Off,
    /// Encrypted when the server can, unchecked.
    Prefer,
    /// Encrypted, unchecked.
    Require,
    /// Encrypted, the server's certificate and name checked.
    Verify,
}

/// The files of a client's certificate and its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientCertificate {
    pub cert: FilePath,
    pub key: FilePath,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FilePath(#[serde(with = "path_bytes")] pub PathBuf);

/// Paths as bytes, since JSON has no form for one that is not UTF-8.
mod path_bytes {
    use super::{OsStrExt, OsString, OsStringExt, Path, PathBuf};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Form {
        Text(String),
        Bytes(Vec<u8>),
    }

    pub(super) fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        let form = match path.to_str() {
            Some(text) => Form::Text(text.to_owned()),
            None => Form::Bytes(path.as_os_str().as_bytes().to_vec()),
        };
        form.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PathBuf, D::Error> {
        Ok(match Form::deserialize(deserializer)? {
            Form::Text(text) => PathBuf::from(text),
            Form::Bytes(bytes) => PathBuf::from(OsString::from_vec(bytes)),
        })
    }
}

/// How a session's transactions end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Commit {
    /// Only when told: a transaction is begun before the first statement
    /// that needs one.
    #[default]
    Manual,
    /// Each statement commits by itself.
    Auto,
}

/// What a session may do, and how its transactions end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Access {
    /// Each statement in a read-only transaction of its own, transaction
    /// control refused; `commit` is not used then.
    pub read_only: bool,
    pub commit: Commit,
}

/// The transaction a session is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Transaction {
    #[default]
    Idle,
    Open,
    /// Failed in PostgreSQL's way: only a rollback ends it.
    Failed,
}

/// The form of the file an export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Format {
    Csv,
    Tsv,
    /// One array of objects.
    Json,
    /// One object per line.
    Jsonl,
    /// `INSERT` statements.
    Sql,
}

impl Format {
    pub const ALL: [Self; 5] = [Self::Csv, Self::Tsv, Self::Json, Self::Jsonl, Self::Sql];

    /// The file name extension, also the format's name.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Json => "json",
            Self::Jsonl => "jsonl",
            Self::Sql => "sql",
        }
    }
}

/// A table, as the `INSERT`s of an export name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    pub schema: Option<String>,
    pub name: String,
}

/// A query's rows, read to their end and written to a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Export {
    pub sql: Sql,
    pub format: Format,
    /// Absolute.
    #[serde(with = "path_bytes")]
    pub path: PathBuf,
    /// Whether a file at `path` is replaced; without, one found there at
    /// the end fails the export.
    pub replace: bool,
    /// The table the `INSERT`s name; without, the one every column is of.
    pub table: Option<Table>,
}

/// The engine statements are built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Engine {
    Sqlite,
    Postgres,
    /// MySQL or MariaDB.
    Mysql,
}

/// A value held for a change; its `Debug` says its length only, so no
/// log shows it.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Datum(pub String);

impl fmt::Debug for Datum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Datum({} bytes)", self.0.len())
    }
}

/// What a change sets a column to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value {
    Null,
    /// Text the server reads as the column's type.
    Text(Datum),
    /// The column's default.
    Default,
}

/// A column of the table changes are applied to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditColumn {
    pub name: String,
    /// The type as the engine names it, empty when it has none.
    pub type_name: String,
    pub class: Class,
    /// Part of the key rows are found by.
    pub key: bool,
}

/// A column an update sets, with the value it was read with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Set {
    /// Of `Apply::columns`.
    pub column: u32,
    /// `None` for `NULL`.
    pub old: Option<Datum>,
    pub new: Value,
}

/// A change of one row. `key` holds the values of the key columns, in
/// the order `Apply::columns` has them, as the row was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Delete {
        key: Vec<Datum>,
    },
    Update {
        key: Vec<Datum>,
        set: Vec<Set>,
    },
    /// Columns not given take their defaults.
    Insert {
        values: Vec<(u32, Value)>,
    },
}

/// Changes of one table's rows, applied together or not at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apply {
    pub table: Table,
    pub columns: Vec<EditColumn>,
    pub changes: Vec<Change>,
    /// Applied under a savepoint of the transaction that is open, which
    /// stays open; else in a transaction of their own, committed.
    pub inside: bool,
}

/// A row read back after it was changed or added, its cells in the order
/// of `Apply::columns`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadBack {
    /// Of `Apply::changes`.
    pub change: u32,
    pub cells: Vec<Cell>,
}

/// What Querion tells the helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToHelper {
    /// The first message. Never changes, so any two versions can tell
    /// each other apart.
    Hello {
        version: String,
    },
    Open {
        session: SessionId,
        target: Target,
        access: Access,
    },
    /// Run one statement; a result still being read in the session is
    /// closed.
    Execute {
        session: SessionId,
        run: RunId,
        sql: Sql,
    },
    /// Write the rows of a query to a file as `run`, in a session that
    /// runs nothing else meanwhile; answered with `Exporting` while it
    /// goes on, then `Exported`, `Failed` or `Cancelled`.
    Export {
        session: SessionId,
        run: RunId,
        export: Export,
    },
    /// The next page of the run's rows.
    More {
        run: RunId,
    },
    Cancel {
        run: RunId,
    },
    /// No more pages of the run are wanted.
    CloseRun {
        run: RunId,
    },
    CloseSession {
        session: SessionId,
    },
    /// The session's connection is gone with its ssh tunnel: it is closed
    /// and `Lost` says `reason`; the next statement connects anew.
    Lose {
        session: SessionId,
        reason: String,
    },
    /// How the session's transactions end from now on; refused with a
    /// notice while one is open. `State` answers.
    SetCommit {
        session: SessionId,
        commit: Commit,
    },
    /// The answer to a `Secret`; none refuses it.
    Answer {
        ask: AskId,
        answer: Option<Answer>,
    },
    /// The answer to a `Keep`.
    Kept {
        ask: AskId,
        keep: bool,
    },
    /// List the passwords kept in the keyring; answered with `Passwords`
    /// or `KeyringFailed`.
    Passwords,
    /// Delete a password from the keyring; answered with `Forgotten` or
    /// `KeyringFailed`.
    Forget {
        item: KeyringItem,
    },
    /// Keep `password` in the keyring as `item`, replacing one kept for
    /// its account; answered with `Stored`.
    Store {
        item: KeyringItem,
        password: Answer,
    },
    /// Whether the keyring has a password for `item`'s account, asked
    /// without unlocking it; answered with `Has`.
    Has {
        item: KeyringItem,
    },
    /// Read part of the schema as `run`; answered with `Schema`,
    /// `Definition`, `Names`, `Catalog` or `Failed`.
    Schema {
        session: SessionId,
        run: RunId,
        read: SchemaRead,
    },
    /// The ways into the container of a lost session, looked up anew;
    /// its next connect uses them.
    Ways {
        session: SessionId,
        ways: Vec<Way>,
    },
    /// Apply changes as `run`, each statement changing exactly one row;
    /// answered with `Applied`, `NotApplied`, `Cancelled` or `Failed`.
    Apply {
        session: SessionId,
        run: RunId,
        apply: Box<Apply>,
    },
    /// The statements `Apply` would run, as text; answered with `Review`
    /// or `Failed`, without a session.
    Review {
        run: RunId,
        engine: Engine,
        apply: Box<Apply>,
    },
}

/// What the helper tells Querion. A run ends with one of `Done`,
/// `Exported`, `Cancelled`, `Failed` and `RunClosed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromHelper {
    /// The answer to `Hello`, with the helper's own version.
    Hello {
        version: String,
    },
    /// `server` names the engine and its version. Sent again when a lost
    /// session connected anew.
    Opened {
        session: SessionId,
        server: String,
    },
    /// The columns of the rows that follow; not sent for a statement
    /// without rows.
    Columns {
        run: RunId,
        columns: Vec<Column>,
    },
    /// One page; `more` while the run waits for `More`.
    Rows {
        run: RunId,
        rows: Vec<Vec<Cell>>,
        more: bool,
    },
    Done {
        run: RunId,
        /// Rows changed, for a statement that changes rows.
        affected: Option<u64>,
        /// Time spent running the statement, waits for `More` apart.
        elapsed_us: u64,
    },
    Cancelled {
        run: RunId,
    },
    /// How far an export is, every half second while it runs.
    Exporting {
        run: RunId,
        rows: u64,
        bytes: u64,
        /// Since the export began.
        elapsed_us: u64,
    },
    /// The export's file is complete and in its place.
    Exported {
        run: RunId,
        rows: u64,
        bytes: u64,
        elapsed_us: u64,
    },
    /// The run's result was closed before its last row was read.
    RunClosed {
        run: RunId,
        reason: String,
    },
    Notice {
        session: SessionId,
        text: String,
    },
    /// The session's transaction and commit mode, when either changed;
    /// before the end of the run that changed it. A session opens idle,
    /// in the mode it was opened with.
    State {
        session: SessionId,
        transaction: Transaction,
        commit: Commit,
    },
    Failed {
        of: Of,
        error: Error,
    },
    /// The session ended on its own, with its runs.
    SessionClosed {
        session: SessionId,
        reason: String,
    },
    /// The session lost its server or could not connect to it anew; its
    /// next statement connects once.
    Lost {
        session: SessionId,
        reason: String,
    },
    /// A lost session connects anew; `Opened` or `Lost` follows.
    Connecting {
        session: SessionId,
    },
    /// The session opens once this password is answered.
    Secret {
        ask: AskId,
        session: SessionId,
        prompt: String,
    },
    /// The password the container's variables give `user`, asked of
    /// Querion; `Answer` gives it, or none.
    ContainerPassword {
        ask: AskId,
        session: SessionId,
        user: String,
    },
    /// Whether to keep the password the session was opened with in the
    /// keyring.
    Keep {
        ask: AskId,
        session: SessionId,
    },
    Passwords {
        items: Vec<KeyringItem>,
    },
    Forgotten {
        item: KeyringItem,
    },
    /// Listing or forgetting passwords failed.
    KeyringFailed {
        error: Error,
    },
    /// The answer to `Store`: `error` says why it was not kept.
    Stored {
        item: KeyringItem,
        error: Option<String>,
    },
    /// The answer to `Has`; `kept` is `None` when the keyring did not
    /// answer.
    Has {
        item: KeyringItem,
        kept: Option<bool>,
    },
    /// The entries a `Schema` read listed; `more` were left out.
    Schema {
        run: RunId,
        entries: Vec<SchemaEntry>,
        more: u64,
    },
    /// The definition a `Schema` read asked for.
    Definition {
        run: RunId,
        sql: String,
    },
    /// What a `Names` read found.
    Names {
        run: RunId,
        names: Names,
    },
    /// What a `Catalog` read found.
    Catalog {
        run: RunId,
        catalog: Catalog,
    },
    /// Every change was applied; the rows changed and added as read back.
    Applied {
        run: RunId,
        rows: Vec<ReadBack>,
    },
    /// Nothing was applied: `change` failed, or what was around them.
    NotApplied {
        run: RunId,
        change: Option<u32>,
        error: Error,
    },
    /// The statements of a `Review`.
    Review {
        run: RunId,
        sql: String,
    },
}

/// What failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Of {
    Session(SessionId),
    Run(RunId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    /// The type as the engine names it, empty when it has none.
    pub type_name: String,
    pub class: Class,
    /// The column of a table it reads, when it is just that.
    pub origin: Option<Origin>,
}

impl Column {
    /// Over-long names cut, an origin with one dropped.
    #[must_use]
    pub fn new(name: &str, type_name: &str, class: Class, origin: Option<Origin>) -> Self {
        Self {
            name: cut(name, NAME_LIMIT).to_owned(),
            type_name: cut(type_name, TYPE_LIMIT).to_owned(),
            class,
            origin: origin.filter(|origin| {
                [&origin.schema, &origin.table, &origin.column]
                    .into_iter()
                    .all(|name| name.len() <= NAME_LIMIT)
            }),
        }
    }
}

/// What kind of values a column holds, for showing them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Class {
    Number,
    Text,
    Bool,
    Time,
    Binary,
    Json,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub schema: String,
    pub table: String,
    pub column: String,
    /// Part of the key rows are found by: the primary key, else the
    /// first unique key of `NOT NULL` columns.
    pub key: bool,
    /// The columns of that key; 0 when the table has none.
    #[serde(default)]
    pub key_size: u16,
}

/// One value; its `Debug` says its length only, so no log shows it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cell {
    Null,
    /// The engine's own rendering; `full` is the whole length in bytes
    /// when the text was cut.
    Text {
        text: String,
        full: Option<u64>,
    },
    /// `full` is the whole length when the bytes were cut.
    Bytes {
        head: Vec<u8>,
        full: Option<u64>,
    },
}

impl fmt::Debug for Cell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, len, full) = match self {
            Self::Null => return f.write_str("Null"),
            Self::Text { text, full } => ("Text", text.len(), full),
            Self::Bytes { head, full } => ("Bytes", head.len(), full),
        };
        match full {
            None => write!(f, "{kind}({len} bytes)"),
            Some(full) => write!(f, "{kind}({len} of {full} bytes)"),
        }
    }
}

/// `text` up to `limit` bytes, cut on a char boundary.
fn cut(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

impl Cell {
    /// A text value, cut at [`TEXT_LIMIT`]; bytes that are not UTF-8 read
    /// as U+FFFD.
    #[must_use]
    pub fn text(value: &[u8]) -> Self {
        let mut end = value.len().min(TEXT_LIMIT);
        if end < value.len() {
            let inside = |&at: &usize| value[at] & 0b1100_0000 == 0b1000_0000;
            end -= (0..3).take_while(|n| inside(&(end - n))).count();
        }
        let text = String::from_utf8_lossy(&value[..end]);
        let kept = cut(&text, TEXT_LIMIT);
        let whole = end == value.len() && kept.len() == text.len();
        Self::Text {
            text: kept.to_owned(),
            full: (!whole).then_some(value.len() as u64),
        }
    }

    /// A binary value, cut at [`BYTES_LIMIT`].
    #[must_use]
    pub fn bytes(value: &[u8]) -> Self {
        let head = &value[..value.len().min(BYTES_LIMIT)];
        Self::Bytes {
            head: head.to_vec(),
            full: (head.len() < value.len()).then_some(value.len() as u64),
        }
    }

    const fn len(&self) -> usize {
        match self {
            Self::Null => 0,
            Self::Text { text, .. } => text.len(),
            Self::Bytes { head, .. } => head.len(),
        }
    }

    /// Cuts the value to `limit` bytes, keeping its whole length.
    fn shorten(&mut self, limit: usize) {
        if self.len() <= limit {
            return;
        }
        match self {
            Self::Null => {}
            Self::Text { text, full } => {
                *full = Some(full.unwrap_or(text.len() as u64));
                text.truncate(text.floor_char_boundary(limit));
            }
            Self::Bytes { head, full } => {
                *full = Some(full.unwrap_or(head.len() as u64));
                head.truncate(limit);
            }
        }
    }
}

/// What the row counts towards [`PAGE_WEIGHT`] and [`ROW_WEIGHT`].
#[must_use]
pub fn row_weight(row: &[Cell]) -> usize {
    row.iter().map(|cell| cell.len() + CELL_WEIGHT).sum()
}

/// Cuts the row's longest cells to one length, the greatest that brings
/// the row to [`ROW_WEIGHT`]. With it no page is over a frame, though
/// JSON escapes a control char as six.
pub fn fit_row(row: &mut [Cell]) {
    if row_weight(row) <= ROW_WEIGHT {
        return;
    }
    let fits = |limit: usize| {
        let weight: usize = row
            .iter()
            .map(|cell| cell.len().min(limit) + CELL_WEIGHT)
            .sum();
        weight <= ROW_WEIGHT
    };
    let (mut low, mut high) = (0, TEXT_LIMIT);
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        if fits(middle) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    for cell in row {
        cell.shorten(low);
    }
}

/// Why something failed, in the engine's words. Its `Debug` leaves them
/// out, as they may quote the statement or its values.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Error {
    pub message: String,
    pub code: Option<String>,
    /// Where in the statement as sent, in chars.
    pub position: Option<usize>,
    pub detail: Option<String>,
    pub hint: Option<String>,
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("code", &self.code)
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl Error {
    #[must_use]
    pub fn new(message: impl AsRef<str>) -> Self {
        Self {
            message: cut(message.as_ref(), ERROR_LIMIT).to_owned(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_code(self, code: impl Into<String>) -> Self {
        Self {
            code: Some(code.into()),
            ..self
        }
    }

    /// At byte `offset` of `sql`.
    #[must_use]
    pub fn at(self, sql: &str, offset: usize) -> Self {
        Self {
            position: Some(cut(sql, offset).chars().count()),
            ..self
        }
    }
}
