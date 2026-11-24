//! File operations of the explorer: create, rename, copy,
//! move and trash files and directories. The binary carries out a batch
//! with `Request::FileOp`; here are the name rules, the batch's way
//! through language server edits and the question before a delete, and
//! the open documents following their files.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use crate::document::DocumentId;
use crate::editor::Editor;
use crate::prompt::{Prompt, PromptKind};
use crate::request::{Place, Request};
use crate::window::WindowId;
use crate::workspace_edit::WorkspaceEdit;

/// The most bytes one name may have.
pub const NAME_MAX: usize = 255;
/// Names a delete question lists before `and <n> more`.
const LISTED: usize = 3;

/// One change on disk; nothing is ever overwritten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOp {
    /// An empty file, or a directory; missing parents are made.
    Create {
        path: PathBuf,
        dir: bool,
    },
    /// A move within the directory, said as a rename.
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Copy {
        from: PathBuf,
        to: PathBuf,
    },
    Move {
        from: PathBuf,
        to: PathBuf,
    },
    Trash {
        path: PathBuf,
    },
    /// Deleted for good, asked for only when no trash takes the entry.
    Remove {
        path: PathBuf,
    },
}

impl FileOp {
    /// What the operation takes from: the moved, copied or deleted path.
    #[must_use]
    pub fn source(&self) -> Option<&Path> {
        match self {
            Self::Create { .. } => None,
            Self::Rename { from, .. } | Self::Copy { from, .. } | Self::Move { from, .. } => {
                Some(from)
            }
            Self::Trash { path } | Self::Remove { path } => Some(path),
        }
    }

    /// The old and new path of a rename or move.
    #[must_use]
    pub fn moved(&self) -> Option<(&Path, &Path)> {
        match self {
            Self::Rename { from, to } | Self::Move { from, to } => Some((from, to)),
            _ => None,
        }
    }

    /// The path the operation leaves behind: made, copied or moved to, or
    /// deleted.
    #[must_use]
    pub fn target(&self) -> &Path {
        match self {
            Self::Create { path, .. } | Self::Trash { path } | Self::Remove { path } => path,
            Self::Rename { to, .. } | Self::Copy { to, .. } | Self::Move { to, .. } => to,
        }
    }

    const fn doing(&self) -> &'static str {
        match self {
            Self::Create { .. } => "creating",
            Self::Rename { .. } => "renaming",
            Self::Copy { .. } => "copying",
            Self::Move { .. } => "moving",
            Self::Trash { .. } => "trashing",
            Self::Remove { .. } => "deleting",
        }
    }

    const fn verb(&self) -> Verb {
        match self {
            Self::Create { .. } => Verb::Create,
            Self::Rename { .. } => Verb::Rename,
            Self::Copy { .. } => Verb::Copy,
            Self::Move { .. } => Verb::Move,
            Self::Trash { .. } => Verb::Trash,
            Self::Remove { .. } => Verb::Remove,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    Create,
    Rename,
    Copy,
    Move,
    Trash,
    Remove,
}

impl Verb {
    const fn present(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Rename => "rename",
            Self::Copy => "copy",
            Self::Move => "move",
            Self::Trash => "trash",
            Self::Remove => "delete",
        }
    }

    const fn past(self) -> &'static str {
        match self {
            Self::Create => "created",
            Self::Rename => "renamed",
            Self::Copy => "copied",
            Self::Move => "moved",
            Self::Trash => "trashed",
            Self::Remove => "deleted",
        }
    }
}

/// How a batch went: the operations done, in order and with the paths
/// they took, then the error that stopped the rest.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileOpsOutcome {
    pub done: Vec<FileOp>,
    /// Sockets, devices and pipes a copy left out.
    pub skipped: Vec<PathBuf>,
    pub failed: Option<FileOpFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOpFailure {
    pub message: String,
    /// No trash can take the entry; deleting it for good is asked.
    pub no_trash: bool,
}

impl FileOpFailure {
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            no_trash: false,
        }
    }
}

/// What a batch with `done` operations done is doing: the next one and
/// its place among them, or its name when it is the only one.
#[must_use]
pub fn progress(ops: &[FileOp], done: usize) -> String {
    let at = done.min(ops.len().saturating_sub(1));
    let Some(op) = ops.get(at) else {
        return String::new();
    };
    if let [only] = ops {
        let path = only.source().unwrap_or_else(|| only.target());
        return format!("{} {}", only.doing(), name_of(path));
    }
    format!("{} {}/{}", op.doing(), at + 1, ops.len())
}

/// Why `name`, as typed for a new or renamed entry, cannot be one: a
/// trailing `/` makes a directory, a `/` inside goes into directories.
///
/// # Errors
///
/// The reason, as the status bar says it.
pub fn check_name(name: &str) -> Result<(), String> {
    let parts = name.strip_suffix('/').unwrap_or(name);
    if parts.is_empty() {
        return Err("the name is empty".to_owned());
    }
    if parts.starts_with('/') {
        return Err("a name cannot start with /".to_owned());
    }
    for part in parts.split('/') {
        match part {
            "" => return Err("a name cannot hold //".to_owned()),
            "." | ".." => return Err(format!("{part} cannot be a name")),
            _ if part.contains('\0') => return Err("a name cannot hold a NUL".to_owned()),
            _ if part.len() > NAME_MAX => {
                return Err(format!("a name is at most {NAME_MAX} bytes"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The char index where the name's extension starts, at its last `.`
/// unless that is the first char; the end without one.
#[must_use]
pub fn extension_start(name: &str) -> usize {
    match name.char_indices().rev().find(|&(_, c)| c == '.') {
        Some((byte, _)) if byte > 0 => name[..byte].chars().count(),
        _ => name.chars().count(),
    }
}

/// `<stem> (<n>)<ext>`, or `<name> (<n>)` for a directory.
#[must_use]
pub fn suffixed(name: &str, n: usize, dir: bool) -> String {
    let split = if dir {
        name.len()
    } else {
        name.char_indices()
            .nth(extension_start(name))
            .map_or(name.len(), |(byte, _)| byte)
    };
    let (stem, ext) = name.split_at(split);
    format!("{stem} ({n}){ext}")
}

/// `name` with the first suffix `taken` does not hold.
#[must_use]
pub fn free_name(name: &str, dir: bool, taken: impl Fn(&str) -> bool) -> String {
    (1..=usize::MAX)
        .map(|n| suffixed(name, n, dir))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| name.to_owned())
}

/// Where `path` goes when `from` moves to `to`: `to` for `from` itself,
/// the same place under `to` for a path below it; `None` otherwise.
#[must_use]
pub fn rewrite(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    })
}

/// `path` with `.` and `..` taken out by the text alone, links not
/// resolved.
#[must_use]
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Where a batch is on its way.
#[derive(Debug, Clone)]
enum Stage {
    /// Directory targets of a `:` command are being looked up.
    Resolving,
    /// The language servers are asked about the renames.
    Servers,
    /// Their edits are applied one after another.
    Edits(VecDeque<WorkspaceEdit>),
    Running,
}

/// A batch of operations from one key or command.
#[derive(Debug, Clone)]
pub(crate) struct Batch {
    id: u64,
    ops: Vec<FileOp>,
    stage: Stage,
    /// Said after the count, as `lib.rs as lib (1).rs`.
    notes: Vec<String>,
    /// The explorer row selected once done.
    select: Option<PathBuf>,
    /// Opened once done: `explorer-new`'s file.
    open: Option<PathBuf>,
    /// A target of a `:` command that is a directory takes the source's
    /// name inside it.
    into_dirs: bool,
    /// Files the servers' edits changed.
    updated: usize,
}

/// A batch waiting for the answer to its question.
#[derive(Debug, Clone)]
pub(crate) struct Asked {
    batch: Batch,
    /// Whether the question shows in the explorer's hint row.
    explorer: bool,
}

/// The batch running and the one asked about.
#[derive(Debug, Default)]
pub(crate) struct FileOps {
    next: u64,
    running: Option<Batch>,
    asked: Option<Asked>,
    /// The window the running batch was started in.
    window: Option<WindowId>,
}

impl FileOps {
    /// Emptied for another project; batch numbers go on.
    pub(crate) fn leave(&mut self) {
        *self = Self {
            next: self.next,
            ..Self::default()
        };
    }
}

/// What the open documents did when a batch ended, for the binary's
/// stamps and recovery files.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Followed {
    /// Documents that took a new path.
    pub moved: Vec<(DocumentId, PathBuf)>,
    /// Documents whose file was deleted.
    pub removed: Vec<DocumentId>,
}

/// What a new batch is for.
#[derive(Debug, Clone, Default)]
pub(crate) struct Plan {
    pub(crate) ops: Vec<FileOp>,
    pub(crate) notes: Vec<String>,
    pub(crate) select: Option<PathBuf>,
    pub(crate) open: Option<PathBuf>,
    pub(crate) into_dirs: bool,
}

impl Editor {
    /// Whether a batch runs or waits for servers.
    #[must_use]
    pub fn file_ops_running(&self) -> bool {
        self.file_ops.running.is_some()
    }

    /// The batch running and what it does, until it says how far it is.
    #[must_use]
    pub fn file_ops_label(&self) -> Option<(u64, String)> {
        let batch = self.file_ops.running.as_ref()?;
        Some((batch.id, progress(&batch.ops, 0)))
    }

    /// The question waiting for `y` in the explorer's hint row.
    #[must_use]
    pub fn file_question(&self) -> Option<&str> {
        self.window
            .explorer
            .as_ref()
            .and_then(|explorer| explorer.question())
    }

    /// Starts a batch: its directory targets looked up, then the servers
    /// asked about renames, then the operations. One batch at a time.
    /// The window the running batch was started in, while it is open.
    fn file_ops_window(&self) -> WindowId {
        self.file_ops
            .window
            .filter(|id| self.window_number(*id).is_some())
            .unwrap_or(self.window.id)
    }

    pub(crate) fn start_file_ops(&mut self, plan: Plan) {
        if plan.ops.is_empty() {
            return;
        }
        if self.file_ops.running.is_some() {
            self.set_message("another file operation is running");
            return;
        }
        if let Some(refused) = refusal(&plan.ops).filter(|_| !plan.into_dirs) {
            self.set_message(refused);
            return;
        }
        self.file_ops.next += 1;
        self.file_ops.window = Some(self.window.id);
        let batch = Batch {
            id: self.file_ops.next,
            ops: plan.ops,
            stage: Stage::Resolving,
            notes: plan.notes,
            select: plan.select,
            open: plan.open,
            into_dirs: plan.into_dirs,
            updated: 0,
        };
        let resolve = batch.into_dirs.then(|| Request::ResolveFileOps {
            op: batch.id,
            ops: batch.ops.clone(),
        });
        self.file_ops.running = Some(batch);
        match resolve {
            Some(request) => self.requests.push(request),
            None => self.ask_servers(),
        }
    }

    /// The batch's operations with each directory target of a `:`
    /// command taken as the place inside it.
    pub fn file_ops_resolved(&mut self, op: u64, ops: Vec<FileOp>) {
        let id = self.file_ops_window();
        self.in_window(id, |editor| editor.file_ops_resolved_here(op, ops));
    }

    fn file_ops_resolved_here(&mut self, op: u64, ops: Vec<FileOp>) {
        let Some(batch) = self
            .file_ops
            .running
            .as_mut()
            .filter(|batch| batch.id == op && matches!(batch.stage, Stage::Resolving))
        else {
            return;
        };
        batch.ops = ops;
        if let Some(refused) = refusal(&batch.ops) {
            self.file_ops.running = None;
            self.set_message(refused);
            return;
        }
        self.ask_servers();
    }

    fn ask_servers(&mut self) {
        let Some(batch) = &mut self.file_ops.running else {
            return;
        };
        let files: Vec<(PathBuf, PathBuf)> = batch
            .ops
            .iter()
            .filter_map(FileOp::moved)
            .map(|(from, to)| (from.to_path_buf(), to.to_path_buf()))
            .collect();
        if files.is_empty() {
            self.send_file_ops();
            return;
        }
        batch.stage = Stage::Servers;
        let op = batch.id;
        self.requests.push(Request::WillRenameFiles { op, files });
    }

    /// The servers' edits for the renames of batch `op`, applied before
    /// the files move; empty when no server answered in time.
    pub fn will_rename_result(&mut self, op: u64, edits: Vec<WorkspaceEdit>) {
        let id = self.file_ops_window();
        self.in_window(id, |editor| editor.will_rename_result_here(op, edits));
    }

    fn will_rename_result_here(&mut self, op: u64, edits: Vec<WorkspaceEdit>) {
        let Some(batch) = self
            .file_ops
            .running
            .as_mut()
            .filter(|batch| batch.id == op && matches!(batch.stage, Stage::Servers))
        else {
            return;
        };
        batch.stage = Stage::Edits(edits.into());
        self.next_file_edit();
    }

    fn next_file_edit(&mut self) {
        let Some(batch) = &mut self.file_ops.running else {
            return;
        };
        let Stage::Edits(edits) = &mut batch.stage else {
            return;
        };
        match edits.pop_front() {
            Some(edit) => self.begin_file_edit(edit),
            None => self.send_file_ops(),
        }
    }

    /// A server edit of the batch was applied, changing `files`, or
    /// refused; the next one starts.
    pub(crate) fn file_edit_done(&mut self, files: usize) {
        if let Some(batch) = &mut self.file_ops.running {
            batch.updated += files;
        }
        self.next_file_edit();
    }

    fn send_file_ops(&mut self) {
        let Some(batch) = &mut self.file_ops.running else {
            return;
        };
        batch.stage = Stage::Running;
        let request = Request::FileOp {
            op: batch.id,
            ops: batch.ops.clone(),
        };
        self.requests.push(request);
    }

    /// Batch `op` ended: the open documents follow, the explorer lists
    /// again and the message says what was done. A batch stopped where no
    /// trash takes an entry asks to delete it for good.
    pub fn file_ops_done(&mut self, op: u64, outcome: FileOpsOutcome) -> Followed {
        let id = self.file_ops_window();
        self.in_window(id, |editor| editor.file_ops_done_here(op, outcome))
            .unwrap_or_default()
    }

    fn file_ops_done_here(&mut self, op: u64, outcome: FileOpsOutcome) -> Followed {
        let Some(batch) = self.file_ops.running.take_if(|batch| batch.id == op) else {
            return Followed::default();
        };
        let mut followed = Followed::default();
        for done in &outcome.done {
            match done {
                FileOp::Rename { from, to } | FileOp::Move { from, to } => {
                    followed.moved.extend(self.files_moved(from, to));
                }
                FileOp::Trash { path } | FileOp::Remove { path } => {
                    followed.removed.extend(self.files_removed(path));
                }
                FileOp::Create { .. } | FileOp::Copy { .. } => {}
            }
        }
        self.after_file_ops(&batch, &outcome);
        let message = outcome_message(&batch, &outcome, |path| self.relative(path));
        let failed_at = outcome.done.len();
        match outcome.failed {
            Some(failure) if failure.no_trash => {
                let Some(FileOp::Trash { path }) = batch.ops.get(failed_at) else {
                    self.set_message(message);
                    return followed;
                };
                let mut ops = vec![FileOp::Remove { path: path.clone() }];
                ops.extend(batch.ops[failed_at + 1..].iter().cloned());
                let question = format!(
                    "cannot trash {}: {}; delete it for good?  y / n",
                    name_of(path),
                    failure.message
                );
                self.ask_file_question(
                    Batch {
                        ops,
                        stage: Stage::Resolving,
                        updated: 0,
                        ..batch
                    },
                    question,
                );
            }
            _ => {
                self.set_message(message);
                if let Some(open) = &batch.open
                    && outcome.failed.is_none()
                {
                    let place = Place::Focused;
                    if let Err(err) = self.open_path(open.clone(), place) {
                        self.set_message(err.to_string());
                    }
                }
            }
        }
        followed
    }

    fn after_file_ops(&mut self, batch: &Batch, outcome: &FileOpsOutcome) {
        let here = self.window.id;
        for id in self.windows() {
            if id != here {
                self.in_window(id, |editor| {
                    editor.refresh_explorer_here();
                    editor.refresh_explorer_git_here();
                });
            }
        }
        let select = batch
            .select
            .clone()
            .filter(|_| outcome.failed.is_none())
            .or_else(|| outcome.done.last().map(|op| op.target().to_path_buf()));
        let Some(explorer) = &mut self.window.explorer else {
            return;
        };
        if explorer.deep() {
            return;
        }
        explorer.clear_marks_of(outcome.done.iter().filter_map(FileOp::source));
        let request = explorer.relist_on(select);
        let git = explorer.read_git();
        self.requests.push(request);
        self.requests.push(git);
        self.forget_previews();
    }

    /// Every document at `from` or below it takes its path under `to`,
    /// with its language, server, jumps and marks; spots of closed
    /// documents there follow too.
    pub(crate) fn files_moved(&mut self, from: &Path, to: &Path) -> Vec<(DocumentId, PathBuf)> {
        let moved: Vec<(DocumentId, PathBuf)> = self
            .documents
            .iter()
            .filter_map(|(&id, doc)| Some((id, rewrite(doc.path()?, from, to)?)))
            .collect();
        for (id, path) in &moved {
            self.set_path(*id, path.clone()).ok();
        }
        let spots = self
            .views
            .values_mut()
            .flat_map(|view| view.jumps.spots_mut())
            .chain(self.marks.spots_mut());
        for spot in spots {
            if let crate::jump::Where::Closed { path, .. } = &mut spot.at
                && let Some(new) = rewrite(path, from, to)
            {
                *path = new;
            }
        }
        moved
    }

    /// Every document at `path` or below it reads as deleted on disk: it
    /// stays open and modified, and its next save makes the file again.
    pub(crate) fn files_removed(&mut self, path: &Path) -> Vec<DocumentId> {
        let removed: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, doc)| doc.path().is_some_and(|own| own.starts_with(path)))
            .map(|(&id, _)| id)
            .collect();
        for &id in &removed {
            self.mark_unsaved(id).ok();
        }
        removed
    }

    /// The question before `paths` go to the trash: their names, and the
    /// first one with unsaved changes.
    fn delete_question(&self, paths: &[PathBuf]) -> String {
        let names: Vec<String> = paths.iter().map(|path| name_of(path)).collect();
        let listed = names
            .iter()
            .take(LISTED)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let more = match names.len().saturating_sub(LISTED) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        let what = match names.len() {
            1 => listed,
            n => format!("{n} items: {listed}{more}"),
        };
        let unsaved = self
            .documents
            .values()
            .filter(|doc| doc.is_modified())
            .find(|doc| {
                doc.path()
                    .is_some_and(|own| paths.iter().any(|path| own.starts_with(path)))
            })
            .map_or_default(|doc| format!(" {} has unsaved changes", doc.name()));
        format!("trash {what}?{unsaved}  y / n")
    }

    /// Asks before trashing `paths`.
    pub(crate) fn ask_trash(&mut self, paths: Vec<PathBuf>, select: Option<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let question = self.delete_question(&paths);
        let ops = paths
            .into_iter()
            .map(|path| FileOp::Trash { path })
            .collect();
        self.ask_file_question(
            Batch {
                id: 0,
                ops,
                stage: Stage::Resolving,
                notes: Vec::new(),
                select,
                open: None,
                into_dirs: false,
                updated: 0,
            },
            question,
        );
    }

    fn ask_file_question(&mut self, batch: Batch, question: String) {
        let explorer = self.window.explorer.is_some();
        match &mut self.window.explorer {
            Some(open) => open.set_question(Some(question)),
            None => self.open_prompt(Prompt::new(PromptKind::FileQuestion, question)),
        }
        self.file_ops.asked = Some(Asked { batch, explorer });
    }

    /// The answer to the question: `y` runs the batch asked about, any
    /// other key drops it.
    pub(crate) fn answer_file_question(&mut self, yes: bool) {
        let Some(asked) = self.file_ops.asked.take() else {
            return;
        };
        if asked.explorer
            && let Some(explorer) = &mut self.window.explorer
        {
            explorer.set_question(None);
        }
        if !yes {
            self.set_message("nothing deleted");
            return;
        }
        let Batch {
            ops, notes, select, ..
        } = asked.batch;
        self.start_file_ops(Plan {
            ops,
            notes,
            select,
            open: None,
            into_dirs: false,
        });
    }

    /// `explorer-move` and `explorer-copy`: the focused document's
    /// file to `typed`, into it when it is a directory. A copy takes the
    /// file as saved.
    pub(crate) fn move_focused_file(&mut self, typed: &str, copy: bool) {
        let doc = self.focused_document();
        let Some(from) = doc.path().map(Path::to_path_buf) else {
            self.set_message("no file name");
            return;
        };
        let modified = doc.is_modified();
        let mut to = self.typed_path(typed);
        if typed.ends_with('/')
            && let Some(name) = from.file_name()
        {
            to.push(name);
        }
        let mut notes = Vec::new();
        if copy && modified {
            notes.push("saving first is needed to copy the changes".to_owned());
        }
        let op = if copy {
            FileOp::Copy { from, to }
        } else {
            FileOp::Move { from, to }
        };
        self.start_file_ops(Plan {
            ops: vec![op],
            notes,
            into_dirs: true,
            ..Plan::default()
        });
    }

    /// `explorer-delete`: asks, then trashes the focused document's
    /// file; the document stays open.
    pub(crate) fn delete_focused_file(&mut self) {
        let Some(path) = self.focused_document().path().map(Path::to_path_buf) else {
            self.set_message("no file name");
            return;
        };
        if self.file_ops_running() {
            self.set_message("another file operation is running");
            return;
        }
        self.ask_trash(vec![path], None);
    }

    /// `explorer-new`: an empty file, opened once made, or a
    /// directory for a path ending in `/`.
    pub(crate) fn new_file(&mut self, typed: &str) {
        let dir = typed.ends_with('/');
        let path = self.typed_path(typed);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if let Err(reason) = check_name(name) {
            self.set_message(reason);
            return;
        }
        self.start_file_ops(Plan {
            ops: vec![FileOp::Create {
                path: path.clone(),
                dir,
            }],
            open: (!dir).then_some(path),
            ..Plan::default()
        });
    }

    /// The `:` line the palette opens for typed command `name`: the move
    /// and copy commands hold the focused document's path to edit.
    pub(crate) fn typed_prefill(&self, name: &str) -> String {
        let path = self.focused_document().path();
        match path {
            Some(path) if matches!(name, "explorer-move" | "explorer-copy") => {
                format!("{name} {}", self.relative(path))
            }
            _ => format!("{name} "),
        }
    }

    /// A path typed for a `:` command: `~/` under the home directory,
    /// relative ones under the working directory.
    pub(crate) fn typed_path(&self, typed: &str) -> PathBuf {
        let path = Path::new(typed);
        let expanded = match (path.strip_prefix("~"), &self.home) {
            (Ok(rest), Some(home)) if rest.as_os_str().is_empty() => home.clone(),
            (Ok(rest), Some(home)) => home.join(rest),
            _ => path.to_path_buf(),
        };
        normalize(&self.working_dir.join(expanded))
    }
}

/// Why a batch must not run: a directory into itself or below it, or a
/// move into the directory it is in.
fn refusal(ops: &[FileOp]) -> Option<String> {
    ops.iter().find_map(|op| match op {
        FileOp::Copy { from, to } | FileOp::Move { from, to } | FileOp::Rename { from, to }
            if to.starts_with(from) =>
        {
            Some(if to == from {
                format!("{} is already there", name_of(from))
            } else {
                format!("cannot put {} inside itself", name_of(from))
            })
        }
        _ => None,
    })
}

fn outcome_message(
    batch: &Batch,
    outcome: &FileOpsOutcome,
    relative: impl Fn(&Path) -> String,
) -> String {
    let total = batch.ops.len();
    let done = outcome.done.len();
    let verb = batch.ops.first().map_or(Verb::Create, FileOp::verb);
    let mut message = match (&outcome.done[..], &outcome.failed) {
        ([], _) => String::new(),
        ([single], None) if total == 1 => match single {
            FileOp::Rename { from, to } => {
                format!("renamed {} to {}", name_of(from), name_of(to))
            }
            FileOp::Copy { from, to } | FileOp::Move { from, to } => format!(
                "{} {} to {}",
                single.verb().past(),
                name_of(from),
                relative(to)
            ),
            FileOp::Create { path, .. } => format!("created {}", relative(path)),
            FileOp::Trash { path } => format!("trashed {}", name_of(path)),
            FileOp::Remove { path } => format!("deleted {} for good", name_of(path)),
        },
        (_, None) => format!("{} {done}", verb.past()),
        (_, Some(_)) => format!("{} {done} of {total}", verb.past()),
    };
    if !batch.notes.is_empty() && outcome.failed.is_none() {
        message.push_str(", ");
        message.push_str(&batch.notes.join(", "));
    }
    if batch.updated > 0 && done > 0 {
        let files = if batch.updated == 1 { "file" } else { "files" };
        let _ = write!(message, ", {} {files} updated", batch.updated);
    }
    if !outcome.skipped.is_empty() {
        let names: Vec<String> = outcome.skipped.iter().map(|path| name_of(path)).collect();
        let what = if names.len() == 1 {
            "special file"
        } else {
            "special files"
        };
        if !message.is_empty() {
            message.push_str("; ");
        }
        let _ = write!(
            message,
            "skipped {} {what}: {}",
            names.len(),
            names.join(", ")
        );
    }
    if let Some(failure) = &outcome.failed {
        let failed = batch.ops.get(done);
        let what = failed.map_or_else(String::new, |op| {
            let name = op.source().map_or_else(|| op.target(), |source| source);
            format!("cannot {} {}: ", op.verb().present(), name_of(name))
        });
        if !message.is_empty() {
            message.push_str("; ");
        }
        message.push_str(&what);
        message.push_str(&failure.message);
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_checked() {
        assert_eq!(check_name("a.rs"), Ok(()));
        assert_eq!(check_name("dir/"), Ok(()));
        assert_eq!(check_name("a/b/c.rs"), Ok(()));
        assert_eq!(check_name(""), Err("the name is empty".to_owned()));
        assert_eq!(check_name("/"), Err("the name is empty".to_owned()));
        assert_eq!(check_name("."), Err(". cannot be a name".to_owned()));
        assert_eq!(check_name("a/../b"), Err(".. cannot be a name".to_owned()));
        assert_eq!(
            check_name("a\0b"),
            Err("a name cannot hold a NUL".to_owned())
        );
        assert_eq!(check_name("a//b"), Err("a name cannot hold //".to_owned()));
        assert_eq!(
            check_name("/a"),
            Err("a name cannot start with /".to_owned())
        );
        assert!(check_name(&"x".repeat(NAME_MAX)).is_ok());
        assert_eq!(
            check_name(&"x".repeat(NAME_MAX + 1)),
            Err("a name is at most 255 bytes".to_owned())
        );
    }

    #[test]
    fn extensions_start_at_the_last_dot_not_the_first_char() {
        assert_eq!(extension_start("lib.rs"), 3);
        assert_eq!(extension_start("a.tar.gz"), 5);
        assert_eq!(extension_start(".gitignore"), 10);
        assert_eq!(extension_start("Makefile"), 8);
        assert_eq!(extension_start("é.rs"), 1);
    }

    #[test]
    fn suffixes_go_before_the_extension() {
        assert_eq!(suffixed("lib.rs", 1, false), "lib (1).rs");
        assert_eq!(suffixed("src", 2, true), "src (2)");
        assert_eq!(suffixed("v1.0", 1, true), "v1.0 (1)");
        assert_eq!(suffixed(".env", 1, false), ".env (1)");
        let taken = ["lib (1).rs", "lib (2).rs"];
        assert_eq!(
            free_name("lib.rs", false, |name| taken.contains(&name)),
            "lib (3).rs"
        );
    }

    #[test]
    fn paths_at_or_below_the_source_are_rewritten() {
        let (from, to) = (Path::new("/w/src"), Path::new("/w/lib"));
        assert_eq!(
            rewrite(Path::new("/w/src"), from, to),
            Some(PathBuf::from("/w/lib"))
        );
        assert_eq!(
            rewrite(Path::new("/w/src/a/b.rs"), from, to),
            Some(PathBuf::from("/w/lib/a/b.rs"))
        );
        assert_eq!(rewrite(Path::new("/w/srcx/a.rs"), from, to), None);
        assert_eq!(rewrite(Path::new("/w/a.rs"), from, to), None);
    }

    #[test]
    fn paths_are_normalized_by_their_text() {
        assert_eq!(normalize(Path::new("/w/./a/../b")), PathBuf::from("/w/b"));
        assert_eq!(normalize(Path::new("/w/a/")), PathBuf::from("/w/a"));
    }

    #[test]
    fn a_directory_cannot_go_inside_itself() {
        let copy = |from: &str, to: &str| FileOp::Copy {
            from: PathBuf::from(from),
            to: PathBuf::from(to),
        };
        assert_eq!(
            refusal(&[copy("/w/src", "/w/src/sub/src")]),
            Some("cannot put src inside itself".to_owned())
        );
        assert_eq!(
            refusal(&[copy("/w/src", "/w/src")]),
            Some("src is already there".to_owned())
        );
        assert_eq!(refusal(&[copy("/w/src", "/w/srcs")]), None);
    }
}
