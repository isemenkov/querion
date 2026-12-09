use std::error::Error;
use std::fmt;
use std::path::PathBuf;

use querion_core::{Revision, Rope};
use querion_db_protocol::{
    Access, Apply, AskId, Engine, Export, KeyringItem, RunId, SessionId, Sql,
};
use querion_syntax::{Grammar, Tree};

use crate::document::DocumentId;
use crate::format::FormatSource;
use crate::layout::Axis;
use crate::picker::{Items, Narrow, PickerId, PickerKind};
use crate::question::Answer;
use crate::register::{ClipText, SelectionTarget};
use crate::view::ViewId;

/// An effect that needs I/O; the binary carries it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// `path` as typed: absolute, relative to the working directory or
    /// starting with `~/`; the text goes to `Editor::open_file` with
    /// `place`.
    Open {
        path: PathBuf,
        place: Place,
    },
    /// `version` and `revision` are the document's version and history
    /// revision `text` was taken at; the history is sealed then, so later
    /// edits start a new revision. `force` writes over a file changed on
    /// disk. `rename` saves to `path` as typed, which the document takes on
    /// success; an existing file there is kept unless `force`.
    Save {
        document: DocumentId,
        version: u64,
        revision: Revision,
        path: PathBuf,
        text: Rope,
        force: bool,
        rename: bool,
    },
    /// Exit once running saves finish, unless `force` is false and a
    /// document is still modified then.
    Quit {
        force: bool,
    },
    OpenLog,
    /// Read the `Host` names of the ssh client config; the answer goes
    /// to `Editor::set_ssh_hosts` with `seq`.
    SshHosts {
        seq: u64,
    },
    /// Offer `text` to other apps as `target`.
    SetSelection {
        target: SelectionTarget,
        text: ClipText,
    },
    /// Read `target`'s text; the answer goes to `Editor::paste_result`
    /// with `seq`, and input waits until then.
    Paste {
        target: SelectionTarget,
        seq: u64,
    },
    /// Look for documents crashed sessions left and offer them.
    ScanRecovery,
    /// Read the config files again and apply what changed.
    ReloadConfig,
    /// Use the theme `name` until the next config reload.
    SetTheme {
        name: String,
    },
    /// The answer to the recovery offer: restore the documents, or
    /// discard them.
    Recover {
        restore: bool,
    },
    /// Every match of `pattern` in `text`, the document's text at
    /// `version`, at most `HIT_CAP`; the answer goes to
    /// `Editor::search_result` with `generation`.
    FindAll {
        document: DocumentId,
        version: u64,
        generation: u64,
        pattern: String,
        text: Rope,
    },
    /// The entries of `dir`, for the database file prompt's completion;
    /// the answer goes to `Editor::path_dir_result` with `seq`, empty
    /// when the directory cannot be read.
    ListPathDir {
        seq: u64,
        dir: PathBuf,
    },
    /// A parse of `text`, the document's text at `version`, reusing
    /// `old`, the document's tree edited to that text; the answer goes
    /// to `Editor::parse_result`.
    Parse {
        document: DocumentId,
        version: u64,
        grammar: Grammar,
        text: Rope,
        old: Option<Tree>,
    },
    /// Open the SQLite file at `path`, as typed, in the database helper;
    /// what it says goes to `Editor::database_message`, as for the next
    /// ones.
    DatabaseOpen {
        session: SessionId,
        path: PathBuf,
        access: Access,
    },
    /// Open a connection of `databases.toml` in the database helper.
    DatabaseConnect {
        session: SessionId,
        connection: querion_config::Connection,
    },
    /// Open `databases.toml`, made with a commented example when missing.
    DatabaseConfig,
    /// Change `databases.toml` and apply it; `done` is the message once
    /// written. Answered with `Editor::database_edited` and `id`.
    DatabaseEdit {
        id: u64,
        edit: querion_config::DatabaseEdit,
        done: String,
    },
    /// Open the console file at `path`, made (its directory `0700`, the
    /// file `0600`) when missing.
    DatabaseConsole {
        path: PathBuf,
    },
    /// How the session's transactions end from now on.
    DatabaseSetCommit {
        session: SessionId,
        commit: querion_db_protocol::Commit,
    },
    /// Run a statement.
    DatabaseRun {
        session: SessionId,
        run: RunId,
        sql: Sql,
    },
    /// Read part of the session's schema as `run`; answered with
    /// `FromHelper::Schema`, `Definition` or `Failed`.
    DatabaseSchema {
        session: SessionId,
        run: RunId,
        read: querion_db_protocol::SchemaRead,
    },
    /// Write the rows of a query to a file, in a session that runs
    /// nothing else; answered with `FromHelper::Exporting`, then
    /// `Exported`, `Failed` or `Cancelled`.
    DatabaseExport {
        session: SessionId,
        run: RunId,
        export: Export,
    },
    /// Where on this machine the file an export is typed to goes: `~`
    /// read, a relative path from `base`, else from home. Answered with
    /// `Editor::export_path_checked` and `id`.
    DatabaseExportPath {
        id: u64,
        path: PathBuf,
        base: Option<PathBuf>,
    },
    /// Apply changes of a table's rows in the session; answered with
    /// `FromHelper::Applied`, `NotApplied` or `Failed`.
    DatabaseApply {
        session: SessionId,
        run: RunId,
        apply: Box<Apply>,
    },
    /// The statements changes would run, as `run`; answered with
    /// `FromHelper::Review` or `Failed`.
    DatabaseReview {
        run: RunId,
        engine: Engine,
        apply: Box<Apply>,
    },
    /// Read the run's next page.
    DatabaseMore {
        run: RunId,
    },
    DatabaseCancel {
        run: RunId,
    },
    /// The run's result is not shown any more.
    DatabaseCloseRun {
        run: RunId,
    },
    DatabaseClose {
        session: SessionId,
    },
    /// Stop the database helper; the next open starts it.
    DatabaseRestart,
    /// The answer to the helper's question `ask`; `None` refuses it.
    DatabaseAnswer {
        ask: AskId,
        answer: Option<Answer>,
    },
    /// The answer to question `ask` of a database's ssh tunnel; `None`
    /// refuses it.
    DatabaseSshAnswer {
        ask: u64,
        answer: Option<Answer>,
    },
    /// Whether to keep the password the helper's question `ask` is about.
    DatabaseKeep {
        ask: AskId,
        keep: bool,
    },
    /// List the database passwords in the keyring.
    DatabasePasswords,
    /// Delete a database's password from the keyring.
    DatabaseForget {
        item: KeyringItem,
    },
    /// Keep a password given in the connection form in the keyring;
    /// answered with `FromHelper::Stored`.
    DatabaseStore {
        item: KeyringItem,
        password: Answer,
    },
    /// Whether the keyring has a password for `item`'s account;
    /// answered with `FromHelper::Has`.
    DatabaseHas {
        item: KeyringItem,
    },
    /// List the running containers that hold a database, on the ssh host
    /// `ssh` when given; answered with `Editor::database_docker_listed`.
    DatabaseDockerList {
        job: u64,
        ssh: Option<String>,
    },
    /// Find the database servers listening on the ssh host `ssh`, or on
    /// this machine; answered with `Editor::database_listening`.
    DatabaseListening {
        job: u64,
        ssh: Option<String>,
    },
    /// Read the user and database the variables of container `id` name
    /// for `engine`; answered with `Editor::database_docker_account`.
    DatabaseDockerAccount {
        job: u64,
        id: String,
        engine: querion_config::Engine,
        ssh: Option<String>,
    },
    /// Read the `.env` file at `path`; the text goes to
    /// `Editor::database_env_read` with `id`.
    DatabaseEnv {
        id: u64,
        path: PathBuf,
    },
    /// `text`, the document's text at `version`, formatted by `source`;
    /// the answer, a change from `text`, goes to `Editor::format_result`.
    Format {
        document: DocumentId,
        version: u64,
        seq: u64,
        text: Rope,
        source: FormatSource,
    },
    /// The files under `root` for the file picker, as paths relative to
    /// it; the answers go to `Editor::picker_items` and
    /// `Editor::picker_error` with `picker`.
    ListFiles {
        picker: PickerId,
        root: PathBuf,
    },
    /// `picker::rank_after` of `items` for `query` after `narrow`, the
    /// ranking shown; the answer goes to `Editor::picker_ranked` with
    /// `picker` and `generation`.
    RankPicker {
        picker: PickerId,
        generation: u64,
        query: String,
        kind: PickerKind,
        items: Items,
        narrow: Option<Narrow>,
    },
}

/// Where an opened document is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Focused,
    /// In a new view split off `from`, or off the focused view once
    /// `from` is gone.
    Split {
        from: ViewId,
        axis: Axis,
    },
    /// In the views a restored session left waiting for this path, at
    /// their saved selections; focus stays and no jump is added. A file
    /// that cannot be opened closes those views instead of opening empty.
    Restored,
    /// In no view, as a tab; a file that cannot be opened says so as for
    /// `Focused`.
    Tab,
}

/// Why a system paste brought no text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteError {
    NoText,
    NotUtf8,
    TooLarge,
    Unavailable,
    TimedOut,
    Failed(String),
}

impl fmt::Display for PasteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoText => f.write_str("clipboard has no text"),
            Self::NotUtf8 => f.write_str("clipboard text is not UTF-8"),
            Self::TooLarge => f.write_str("clipboard text too large"),
            Self::Unavailable => f.write_str("system clipboard not available"),
            Self::TimedOut => f.write_str("clipboard did not answer"),
            Self::Failed(why) => write!(f, "cannot read the clipboard: {why}"),
        }
    }
}

impl Error for PasteError {}
