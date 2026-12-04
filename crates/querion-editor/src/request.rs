use std::error::Error;
use std::fmt;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use querion_config::Language;
use querion_core::position::LineCol;
use querion_core::{Revision, Rope};
use querion_db_protocol::{Access, AskId, Export, KeyringItem, RunId, SessionId, Sql};
use querion_git::{ObjectId, Order, Repo, SyncCommand};
use querion_syntax::{Grammar, Tree};

use crate::document::DocumentId;
use crate::file_ops::FileOp;
use crate::format::FormatSource;
use crate::git::{Base, IndexWrite};
use crate::git_branch::SwitchRef;
use crate::git_commit_files::CommitFile;
use crate::git_conflict::OperationStep;
use crate::git_diff::ChangesBase;
use crate::git_log::{LogStart, RefsFor, SharedGraph};
use crate::git_reword::Reword;
use crate::git_status::{StageFile, StatusAt};
use crate::git_sync::Answer;
use crate::layout::Axis;
use crate::navigate::GotoKind;
use crate::picker::{GrepOptions, Items, Narrow, PickerId, PickerKind};
use crate::popup::{CompletionTrigger, SignatureTrigger};
use crate::projects::ProjectAt;
use crate::register::{ClipText, SelectionTarget};
use crate::sync::TextChange;
use crate::view::ViewId;
use crate::window::WindowId;

/// How a picked project opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectOpen {
    /// This Querion changes to the project in its window.
    Switch,
    /// The project opens in a window of its own; this Querion stays.
    NewWindow,
}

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
    /// The file of the document at `version`, read again as its hex dump
    /// with `hex`, else as text; the text goes to `Editor::replace_file`.
    Reread {
        document: DocumentId,
        version: u64,
        path: PathBuf,
        hex: bool,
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
    /// Open an OS window for the editor window just made.
    NewWindow {
        window: WindowId,
    },
    /// Close the OS window of an editor window that is gone.
    CloseWindow {
        window: WindowId,
    },
    OpenLog,
    /// Report the session's frame and job timings, then start over.
    ProfileReport,
    /// Read the `Host` names of the ssh client config; the answer goes
    /// to `Editor::set_ssh_hosts` with `seq`.
    SshHosts {
        seq: u64,
    },
    /// Go to the recent project `project`, `how` it was picked.
    OpenProject {
        project: ProjectAt,
        how: ProjectOpen,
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
    /// Find how to show `path`: relative to its repository's root, else
    /// to the working directory when under it, else absolute; the answer
    /// goes to `Editor::location_result` with `lines`, 1-based.
    CopyLocation {
        path: PathBuf,
        lines: Vec<RangeInclusive<usize>>,
    },
    /// Open the `http` or `https` link `url` in the browser.
    OpenUrl {
        url: String,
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
    /// The words of `text`, the document's text at `version`; the answer
    /// goes to `Editor::words_result`.
    IndexWords {
        document: DocumentId,
        version: u64,
        text: Rope,
    },
    /// The entries of `dir`, which a path before the cursor names, at
    /// most `PATH_ENTRIES`; the answer goes to `Editor::path_dir_result`
    /// with `seq`, empty when the directory cannot be read.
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
    /// Parse `text`, the document's `side` text at base `generation`,
    /// for the old lines of the inline changes; the answer goes to
    /// `Editor::base_parse_result`.
    ParseBase {
        document: DocumentId,
        side: ChangesBase,
        generation: u64,
        grammar: Grammar,
        text: Rope,
    },
    /// The document at `path` wants `language`'s server; once it runs,
    /// `Editor::sync` starts the changes.
    LanguageServer {
        document: DocumentId,
        path: PathBuf,
        language: Box<Language>,
    },
    /// The edits since the last `DidChange`, in order; `text` is the
    /// document's text at `version`, after them.
    DidChange {
        document: DocumentId,
        version: u64,
        changes: Vec<TextChange>,
        text: Rope,
    },
    DidSave {
        document: DocumentId,
    },
    /// The document closed, or its path or language changed.
    DidClose {
        document: DocumentId,
    },
    /// The document has `path`, new or changed; find
    /// its repository and read its base.
    GitRepo {
        document: DocumentId,
        path: PathBuf,
    },
    /// The document closed or lost its path; forget it.
    GitForget {
        document: DocumentId,
    },
    /// Compute the changes of `text`, the document at `version`, against
    /// `base` of `generation`; the answer goes to
    /// `Editor::set_git_changes`.
    GitDiff {
        document: DocumentId,
        version: u64,
        generation: u64,
        base: Base,
        text: Rope,
    },
    /// Write `write` as the index entry of the document's file at
    /// `path` if the entry is still the blob of `base`'s index side
    /// (none without one), then read the base again; `unstage` and
    /// `count` name what is done in the message.
    GitWriteIndex {
        document: DocumentId,
        path: PathBuf,
        base: Base,
        write: IndexWrite,
        unstage: bool,
        count: usize,
    },
    /// `git status` of the repository `at` names; with
    /// `glob`, only the files git's `:(glob)` pathspec matches from the
    /// root. The answer goes to `Editor::git_status_result` with `seq`.
    GitStatus {
        seq: u64,
        at: StatusAt,
        glob: Option<String>,
    },
    /// `HEAD` of the repository holding the project root `root`, for the
    /// dashboard; the answer goes to `Editor::set_project_head` with
    /// `seq`.
    ProjectHead {
        seq: u64,
        root: PathBuf,
    },
    /// `git status` of the repository holding `dir` for the explorer
    /// `explorer`; the answer goes to `Editor::explorer_git_status` with
    /// `explorer` and `generation`.
    ExplorerGitStatus {
        explorer: PickerId,
        generation: u64,
        dir: PathBuf,
    },
    /// Stage, or unstage, `files` of `repo`, one call for those without
    /// a text; `head` is whether `HEAD` names a commit. The open bases are
    /// read again and the outcome goes to `Editor::git_files_staged`.
    GitStageFiles {
        repo: Repo,
        head: bool,
        unstage: bool,
        files: Vec<StageFile>,
        /// The name of the conflicted file staged as resolved, said so in
        /// the message.
        resolve: Option<String>,
    },
    /// Continue or abort the merge, rebase, cherry-pick
    /// or revert stopped in the repository `at` names; continuing a
    /// rebase and aborting are refused when `modified`, the paths of the
    /// modified documents, has one in the repository. The outcome goes to
    /// `Editor::git_operation_done`.
    GitOperation {
        step: OperationStep,
        at: StatusAt,
        modified: Vec<PathBuf>,
    },
    /// Write the commit message document of the
    /// repository `at` names, for a new commit or, with `amend`, for
    /// amending `HEAD`; left as it is when `open` holds its path, the
    /// paths of the open message files. The answer goes to
    /// `Editor::git_commit_message` with `seq`.
    GitCommitMessage {
        seq: u64,
        at: StatusAt,
        amend: bool,
        open: Vec<PathBuf>,
    },
    /// Read the heading and staged files of the open commit message of
    /// `repo` again, for a new commit or, with `amend`, for amending
    /// `HEAD`, as comment lines starting with `comment`. The answer goes
    /// to `Editor::git_commit_comments` with `seq`.
    GitCommitComments {
        seq: u64,
        repo: Repo,
        comment: String,
        amend: bool,
    },
    /// `git commit` in `repo` with the message in `file`, lines starting
    /// with `comment` dropped, amending `HEAD` with `amend`; the outcome
    /// goes to `Editor::git_committed`. A second one waiting while one
    /// runs is dropped when that one commits.
    GitCommit {
        repo: Repo,
        file: PathBuf,
        comment: String,
        amend: bool,
    },
    /// Write the message document of commit `id` of `repo` for a reword,
    /// unless it is refused; with `confirmed` also for a commit a remote
    /// branch contains. The answer goes to `Editor::git_reword_message`
    /// with `seq`.
    GitRewordMessage {
        seq: u64,
        repo: Repo,
        id: ObjectId,
        confirmed: bool,
    },
    /// Give a commit the message in its file, rewriting the commits after
    /// it; the outcome goes to `Editor::git_reworded`. A second one
    /// waiting while one of its repository runs is dropped when that one
    /// rewords.
    GitReword(Box<Reword>),
    /// The refs of the repository `at` names for the
    /// switch picker, refused when `modified`, the paths of the modified
    /// documents, has one in it, or a sync runs there; the outcome goes
    /// to `Editor::git_switch_refs` with `seq`.
    GitSwitchRefs {
        seq: u64,
        at: StatusAt,
        modified: Vec<PathBuf>,
    },
    /// `git switch` to `to` in the repository at `root`,
    /// refused as `GitSwitchRefs` is; the outcome goes to
    /// `Editor::git_branch_done`.
    GitSwitch {
        root: PathBuf,
        to: SwitchRef,
        modified: Vec<PathBuf>,
    },
    /// A new branch `name` at `HEAD` of the repository
    /// `at` names, switched to; the outcome goes to
    /// `Editor::git_branch_done`.
    GitBranchCreate {
        at: StatusAt,
        name: String,
    },
    /// `git fetch`, `pull` or `push` in the repository
    /// `at` names, a push with `remote` pushing there and setting the
    /// upstream; a pull is refused when `modified`, the paths of the
    /// modified documents, has one in the repository. Questions and
    /// the outcome go to `Editor::git_sync_ask` and `git_sync_done` with
    /// `job`, progress to the loader.
    GitSync {
        job: u64,
        command: SyncCommand,
        at: StatusAt,
        remote: Option<String>,
        modified: Vec<PathBuf>,
    },
    /// Start a Querion on the `ssh://` target `target`.
    SshConnect {
        target: String,
    },
    /// Connect a remote Querion again.
    SshReconnect,
    /// The answer to question `ask` of the connection's ssh; `None`
    /// refuses it.
    RemoteAnswer {
        ask: u64,
        answer: Option<Answer>,
    },
    /// The answer to question `ask` of a sync; `None` refuses it.
    GitSyncAnswer {
        ask: u64,
        answer: Option<Answer>,
    },
    /// Stop the syncs `jobs`: their process groups are killed.
    GitSyncCancel {
        jobs: Vec<u64>,
    },
    /// Load the git log from its top, in batches of `LOG_BATCH`
    /// commits laid out into `graph`; a load running stops.
    GitLogLoad {
        load: u64,
        start: LogStart,
        order: Order,
        /// One ref's history, else every ref's.
        scope: Option<String>,
        graph: SharedGraph,
    },
    /// The next batch of load `load`.
    GitLogMore {
        load: u64,
    },
    /// Stop load `load`: the log closed.
    GitLogStop {
        load: u64,
    },
    /// Read the refs and `HEAD` of the log's repository.
    GitLogRefs {
        load: u64,
        repo: Repo,
        purpose: RefsFor,
    },
    /// Read one commit's details for the details popup.
    GitLogShow {
        load: u64,
        repo: Repo,
        id: ObjectId,
    },
    /// Read the files commit `id` of the repository at `root` changed
    /// against `parent`, or against the empty tree for a root commit;
    /// the answer goes to `Editor::git_commit_files` with `seq`.
    GitCommitFiles {
        seq: u64,
        root: PathBuf,
        id: ObjectId,
        parent: Option<ObjectId>,
    },
    /// Read the text of a file of a commit and of its parent's version;
    /// the answer goes to `Editor::git_commit_file` with `seq`.
    GitCommitFile {
        seq: u64,
        file: Box<CommitFile>,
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
    /// Read the user and database the variables of container `id` name
    /// for `engine`; answered with `Editor::database_docker_account`.
    DatabaseDockerAccount {
        job: u64,
        id: String,
        engine: querion_config::Engine,
        ssh: Option<String>,
    },
    /// Read the project's `.env` at `path`, through the project's
    /// backend; the text goes to `Editor::database_env_read` with `id`.
    DatabaseEnv {
        id: u64,
        path: PathBuf,
    },
    /// Start the document's server again, crashed or not.
    RestartLanguageServer {
        document: DocumentId,
    },
    /// The command `command`, which the binary registered, ran with
    /// `document` in the focused view; the binary carries it out.
    Run {
        command: &'static str,
        document: DocumentId,
    },
    /// Hover at `position`, in code units of the synced encoding, in
    /// `text`, the document's text at `version`; the answer goes to
    /// `Editor::hover_result` with `seq`. A newer request of the same
    /// kind replaces this one.
    Hover {
        document: DocumentId,
        version: u64,
        seq: u64,
        position: LineCol,
        text: Rope,
    },
    /// Completion as `Hover`; ranges in the answer are chars of `text`.
    /// The answer goes to `Editor::completion_result`.
    Completion {
        document: DocumentId,
        version: u64,
        seq: u64,
        position: LineCol,
        text: Rope,
        trigger: CompletionTrigger,
    },
    /// The detail and documentation of item `item` of the completion
    /// answer `list`; the answer goes to `Editor::resolve_result`.
    Resolve {
        document: DocumentId,
        seq: u64,
        list: u64,
        item: usize,
    },
    /// Signature help as `Hover`; `retrigger` while help is shown, which
    /// the server gets back. The answer goes to `Editor::signature_result`.
    SignatureHelp {
        document: DocumentId,
        version: u64,
        seq: u64,
        position: LineCol,
        text: Rope,
        trigger: SignatureTrigger,
        retrigger: bool,
    },
    /// `textDocument/documentSymbol` for `document`, its changes sent
    /// first; the answer goes to `Editor::document_symbols_result` with
    /// `seq`, its ranges in chars of the text the request was made on.
    DocumentSymbols {
        document: DocumentId,
        seq: u64,
    },
    /// `textDocument/documentColor` for `document`, its changes sent
    /// first; the answer goes to `Editor::document_colors_result` with
    /// `seq`, its colors' starts in chars of `text`.
    DocumentColors {
        document: DocumentId,
        seq: u64,
        text: Rope,
    },
    /// The outline of `text` from `tree`, the document's tree as it is,
    /// edited to the text when not parsed again yet; the answer goes to
    /// `Editor::syntax_symbols_result` with `seq`.
    SyntaxSymbols {
        document: DocumentId,
        seq: u64,
        grammar: Grammar,
        tree: Tree,
        text: Rope,
    },
    /// `workspace/symbol` for `query` through `document`'s server; the
    /// answer goes to `Editor::workspace_symbols_result` with `seq`, its
    /// places read as go-to locations are.
    WorkspaceSymbols {
        document: DocumentId,
        seq: u64,
        query: String,
    },
    /// Go to or list `kind` at `position` as `Hover` asks; the answer
    /// goes to `Editor::goto_result` with `seq`.
    Goto {
        document: DocumentId,
        version: u64,
        seq: u64,
        kind: GotoKind,
        position: LineCol,
    },
    /// `textDocument/prepareRename` as `Hover` asks; the answer goes to
    /// `Editor::prepare_rename_result`, its range in chars of the
    /// document's text at `version`.
    PrepareRename {
        document: DocumentId,
        version: u64,
        seq: u64,
        position: LineCol,
    },
    /// The answer goes to `Editor::rename_result`.
    Rename {
        document: DocumentId,
        version: u64,
        seq: u64,
        position: LineCol,
        new_name: String,
    },
    /// The code actions for `start..end`; the answer goes to
    /// `Editor::code_actions_result`.
    CodeActions {
        document: DocumentId,
        version: u64,
        seq: u64,
        start: LineCol,
        end: LineCol,
    },
    /// Run action `index` of the list `seq`: its edit goes to
    /// `Editor::action_edit`, then its command runs.
    ChooseAction {
        document: DocumentId,
        seq: u64,
        index: usize,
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
    /// The workspace edit given `token` was applied, or refused for the
    /// reason given.
    EditDone {
        token: u64,
        result: Result<(), String>,
    },
    /// The files under `root` for the file picker, as paths relative to
    /// it; the answers go to `Editor::picker_items` and
    /// `Editor::picker_error` with `picker`.
    ListFiles {
        picker: PickerId,
        root: PathBuf,
    },
    /// The lines matching `pattern` with `options` in the files under
    /// `root` the file picker lists, at most `GREP_CAP` matches; the
    /// files of `documents` searched in their text, not on disk; binary
    /// files skipped. Stops the search running. The answers go to
    /// `Editor::grep_result` with `picker` and `search`.
    Grep {
        picker: PickerId,
        search: u64,
        root: PathBuf,
        pattern: String,
        options: GrepOptions,
        documents: Vec<(PathBuf, Rope)>,
    },
    /// Stop the search running for `picker`.
    CancelGrep {
        picker: PickerId,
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
    /// The entries of `dir` for the explorer `explorer`, sorted with
    /// `explorer::sort_entries`, hidden and ignored ones left out unless
    /// `hidden`; the answers go to `Editor::explorer_listed` and
    /// `Editor::explorer_list_failed` with `explorer` and `generation`.
    ListDir {
        explorer: PickerId,
        generation: u64,
        dir: PathBuf,
        hidden: bool,
    },
    /// The entries of the directory `path` for the explorer's preview,
    /// one name per line; the answer goes to `Editor::preview_result` as
    /// `PreviewFile::Listing`.
    PreviewDir {
        picker: PickerId,
        generation: u64,
        path: PathBuf,
        hidden: bool,
    },
    /// The operations of batch `op` with each target that is a directory
    /// taken as the place in it under the source's name; the answer goes
    /// to `Editor::file_ops_resolved`.
    ResolveFileOps {
        op: u64,
        ops: Vec<FileOp>,
    },
    /// Ask the language servers whose filters match about the renames of
    /// batch `op`, as `(from, to)`; their edits go to
    /// `Editor::will_rename_result`, without the servers that did not
    /// answer in time.
    WillRenameFiles {
        op: u64,
        files: Vec<(PathBuf, PathBuf)>,
    },
    /// Carry out batch `op` in order, stopping at the first error, never
    /// writing over an entry; the outcome goes to `Editor::file_ops_done`
    /// and the matching language servers hear of what was done.
    FileOp {
        op: u64,
        ops: Vec<FileOp>,
    },
    /// The closed file at `path` for the preview of `picker`'s selected
    /// row; the text goes to `Editor::preview_result` with `picker` and
    /// `generation` and, when `wants_colors` says so, its parse with
    /// `grammar` then to `Editor::preview_colors`.
    Preview {
        picker: PickerId,
        generation: u64,
        path: PathBuf,
        grammar: Option<Grammar>,
    },
    /// The diff of `path` in the repository at `root` for the preview of
    /// `picker`'s selected row, `old` the path before a rename: staged
    /// when `staged`, else of the work tree. The text goes to
    /// `Editor::preview_result` with `picker` and `generation`.
    PreviewDiff {
        picker: PickerId,
        generation: u64,
        root: PathBuf,
        path: PathBuf,
        old: Option<PathBuf>,
        staged: bool,
    },
    /// The file `path` (absolute) of the repository at `root` as the
    /// object `blob` holds it, `None` for a submodule, for the preview of
    /// `picker`'s selected row; the text goes to `Editor::preview_result`
    /// with `picker` and `generation`, then its parse with `grammar` to
    /// `Editor::preview_colors`.
    PreviewCommit {
        picker: PickerId,
        generation: u64,
        root: PathBuf,
        path: PathBuf,
        blob: Option<ObjectId>,
        grammar: Option<Grammar>,
    },
    /// The parse with `grammar` of `text`, the kept preview of `path`
    /// whose earlier parse was stopped; the answer goes to
    /// `Editor::preview_colors` with `picker` and `generation`.
    PreviewColors {
        picker: PickerId,
        generation: u64,
        path: PathBuf,
        grammar: Grammar,
        text: Rope,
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
    /// In no view, for a workspace edit; a file that cannot be opened
    /// goes to `Editor::hidden_open_failed`.
    Hidden,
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
