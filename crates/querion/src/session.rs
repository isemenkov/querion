//! The session files in the state dir: one workspace per project under
//! `sessions/`, one `history.json` and one `projects.json` for every
//! run. Read once at start, written when idle after input and at quit.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use log::{debug, warn};
use querion_editor::frecency::unwritten;
use querion_editor::{
    Editor, History, RecentProjects, RunHistory, RunProjects, Versioned, Visit, Workspace,
};
use serde::de::DeserializeOwned;

use crate::paths::{Paths, create_private_dir};
use crate::recovery;

/// The FNV-1a 64-bit hash of the root's bytes in 16 hex digits.
#[cfg(test)]
pub(crate) fn key(root: &Path) -> String {
    key_in(None, root)
}

/// As `key`, for a root on the host of `target`, an `ssh://` authority:
/// it never equals a local root's key.
pub(crate) fn key_in(target: Option<&str>, root: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let prefix = target.map(|target| [target.as_bytes(), b"\0"].concat());
    for &byte in prefix.iter().flatten().chain(root.as_os_str().as_bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The files this run reads and writes: always the history and the
/// recent projects; the workspace of `root` too when it is restored and
/// kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Files {
    pub(crate) history: PathBuf,
    pub(crate) projects: PathBuf,
    /// The workspace file and the project root it must name.
    pub(crate) workspace: Option<(PathBuf, PathBuf)>,
    /// The workspace file this run would keep with `restore-session` on.
    keepable: Option<(PathBuf, PathBuf)>,
    /// Where the workspaces are.
    sessions: PathBuf,
    /// The `ssh://` authority of a remote Querion's workspaces.
    target: Option<String>,
}

impl Files {
    /// The workspace is kept with `restore` on, no file given and a known
    /// project root.
    pub(crate) fn new(paths: &Paths, root: Option<&Path>, restore: bool, file_given: bool) -> Self {
        let sessions = paths.sessions_dir();
        let keepable = root
            .filter(|_| !file_given)
            .map(|root| workspace_of(&sessions, None, root));
        Self {
            history: paths.history_file(),
            projects: paths.projects_file(),
            workspace: keepable.clone().filter(|_| restore),
            keepable,
            sessions,
            target: None,
        }
    }

    /// The same files, workspaces kept per root on `target`'s host, or
    /// locally for `None`.
    pub(crate) fn on_target(self, target: Option<String>) -> Self {
        Self { target, ..self }
    }

    /// The same files for a run in `root` started without a file.
    pub(crate) fn with_root(&self, root: &Path, restore: bool) -> Self {
        let keepable = Some(workspace_of(&self.sessions, self.target.as_deref(), root));
        Self {
            history: self.history.clone(),
            projects: self.projects.clone(),
            workspace: keepable.clone().filter(|_| restore),
            keepable,
            sessions: self.sessions.clone(),
            target: self.target.clone(),
        }
    }

    /// Whether writes from now on keep the workspace.
    pub(crate) fn set_restore(&mut self, restore: bool) {
        self.workspace = self.keepable.clone().filter(|_| restore);
    }
}

/// The workspace file of `root` in `sessions`, and the root it names.
fn workspace_of(sessions: &Path, target: Option<&str>, root: &Path) -> (PathBuf, PathBuf) {
    let file = sessions.join(format!("{}.json", key_in(target, root)));
    (file, root.to_path_buf())
}

/// What the files held, and what could not be read, as messages.
#[derive(Debug, Default)]
pub(crate) struct Loaded {
    pub(crate) history: Option<History>,
    pub(crate) projects: Option<RecentProjects>,
    pub(crate) workspace: Option<Workspace>,
    pub(crate) problems: Vec<String>,
}

/// Reads the files; a missing one is no problem, a workspace of another
/// root is none.
pub(crate) fn load(files: &Files) -> Loaded {
    let mut loaded = Loaded::default();
    match read::<History>(&files.history) {
        Ok(history) => loaded.history = history,
        Err(err) => {
            warn!("cannot read {}: {err}", files.history.display());
            loaded
                .problems
                .push(format!("cannot read the saved history: {err}"));
        }
    }
    match read::<RecentProjects>(&files.projects) {
        Ok(projects) => loaded.projects = projects,
        Err(err) => {
            warn!("cannot read {}: {err}", files.projects.display());
            loaded
                .problems
                .push(format!("cannot read the recent projects: {err}"));
        }
    }
    match load_workspace(files) {
        Ok(workspace) => loaded.workspace = workspace,
        Err(problem) => loaded.problems.push(problem),
    }
    loaded
}

/// Reads the workspace file alone; none without one, or when it names
/// another root.
///
/// # Errors
///
/// What could not be read, as a message.
pub(crate) fn load_workspace(files: &Files) -> Result<Option<Workspace>, String> {
    let Some((file, root)) = &files.workspace else {
        return Ok(None);
    };
    match read::<Workspace>(file) {
        Ok(Some(workspace)) if workspace.root == *root => {
            debug!("restoring the session in {}", file.display());
            Ok(Some(workspace))
        }
        Ok(Some(workspace)) => {
            debug!(
                "{} is the session of {}, not {}",
                file.display(),
                workspace.root.display(),
                root.display()
            );
            Ok(None)
        }
        Ok(None) => Ok(None),
        Err(err) => {
            warn!("cannot read {}: {err}", file.display());
            Err(format!("cannot read the saved session: {err}"))
        }
    }
}

/// The file's value; `None` when there is no file.
fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    let versioned: Versioned = serde_json::from_slice(&bytes).map_err(|err| err.to_string())?;
    versioned.check().map_err(|err| err.to_string())?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|err| err.to_string())
}

/// `.<name>.<pid>` next to `file`, written, synced and renamed over it,
/// mode `0600` in a `0700` dir; the temp goes on failure.
fn write_atomic(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return Err(io::Error::other("no directory to write in"));
    };
    create_private_dir(dir)?;
    let temp = dir.join(format!(".{}.{}", name.to_string_lossy(), process::id()));
    fs::remove_file(&temp).ok();
    let written = (|| {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        fs::rename(&temp, file)?;
        File::open(dir)?.sync_all()
    })();
    if written.is_err() {
        fs::remove_file(&temp).ok();
    }
    written
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// What a write does to the workspace file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Plan {
    Leave,
    Remove,
    Write(Vec<u8>),
}

/// What one write puts on disk.
#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    workspace: Plan,
    history: RunHistory,
    projects: RunProjects,
}

/// What this run's writes have put on disk so far.
#[derive(Debug, Default)]
struct Written {
    /// The newest written sequence number.
    seq: u64,
    /// This run's file visits as last written.
    visits: Vec<Visit>,
}

/// One write of the files. Jobs share a lock holding what was written, so
/// an older job that runs late writes nothing and a visit is added to the
/// file once.
#[derive(Debug, Clone)]
pub(crate) struct SessionWrite {
    written: Arc<Mutex<Written>>,
    seq: u64,
    history_file: PathBuf,
    history: RunHistory,
    projects_file: PathBuf,
    projects: RunProjects,
    workspace: Option<(PathBuf, Plan)>,
}

impl SessionWrite {
    /// The history and the projects are merged with the files' as they
    /// are now; the projects file is written only when that changes it.
    pub(crate) fn run(&self) -> io::Result<()> {
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if written.seq >= self.seq {
            return Ok(());
        }
        match &self.workspace {
            Some((file, Plan::Write(bytes))) => write_atomic(file, bytes)?,
            Some((file, Plan::Remove)) => remove(file)?,
            Some((_, Plan::Leave)) | None => {}
        }
        let on_disk = read::<History>(&self.history_file).ok().flatten();
        let mut history = self.history.clone();
        history.history.frecency = unwritten(&self.history.history.frecency, &written.visits);
        let merged = history.merge(on_disk.as_ref());
        let bytes = serde_json::to_vec_pretty(&merged).map_err(io::Error::other)?;
        write_atomic(&self.history_file, &bytes)?;
        written.visits.clone_from(&self.history.history.frecency);
        let on_disk = read::<RecentProjects>(&self.projects_file);
        let merged = self
            .projects
            .merge(on_disk.as_ref().ok().and_then(Option::as_ref));
        let unchanged = match &on_disk {
            Ok(Some(file)) => *file == merged,
            Ok(None) => merged.projects.is_empty(),
            Err(_) => false,
        };
        if !unchanged {
            let bytes = serde_json::to_vec_pretty(&merged).map_err(io::Error::other)?;
            write_atomic(&self.projects_file, &bytes)?;
        }
        written.seq = self.seq;
        Ok(())
    }
}

/// When the session is written while Querion runs: at the recovery
/// deadline after input, only when it changed, one job at a time; a
/// failure is told once.
#[derive(Debug)]
pub(crate) struct Saver {
    files: Option<Files>,
    written: Arc<Mutex<Written>>,
    seq: u64,
    last_input: Option<Instant>,
    /// The first input since the last job started.
    first: Option<Instant>,
    running: Option<Snapshot>,
    done: Option<Snapshot>,
    told: bool,
}

impl Saver {
    /// Without files nothing is ever written.
    pub(crate) fn new(files: Option<Files>) -> Self {
        Self {
            files,
            written: Arc::default(),
            seq: 0,
            last_input: None,
            first: None,
            running: None,
            done: None,
            told: false,
        }
    }

    /// `restore-session` changed: whether writes keep the workspace.
    pub(crate) fn set_restore(&mut self, restore: bool) {
        if let Some(files) = &mut self.files {
            files.set_restore(restore);
        }
    }

    pub(crate) fn input(&mut self, now: Instant) {
        if self.files.is_some() {
            self.last_input = Some(now);
            self.first.get_or_insert(now);
        }
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        recovery::due(self.last_input, self.first, self.running.is_some(), false)
    }

    /// The idle write due at `now`, unless the session is as last
    /// written.
    pub(crate) fn start(&mut self, editor: &Editor, now: Instant) -> Option<SessionWrite> {
        if self.deadline().is_none_or(|at| at > now) {
            return None;
        }
        self.first = None;
        let snapshot = self.snapshot(editor)?;
        if self.done.as_ref() == Some(&snapshot) {
            return None;
        }
        self.job(snapshot)
    }

    /// The write at quit, run after every other job.
    pub(crate) fn quit(&mut self, editor: &Editor) -> Option<SessionWrite> {
        let snapshot = self.snapshot(editor)?;
        self.job(snapshot)
    }

    /// The files of the project being switched to, or none without files.
    pub(crate) fn files_for(&self, root: &Path, restore: bool) -> Option<Files> {
        self.files
            .as_ref()
            .map(|files| files.with_root(root, restore))
    }

    /// The write of the project left, to run before any other, and
    /// `files` from then on. A job of the left project still running
    /// when it is done writes nothing.
    pub(crate) fn switch(&mut self, editor: &Editor, files: Option<Files>) -> Option<SessionWrite> {
        let left = self.snapshot(editor).and_then(|snapshot| {
            let running = self.running.take();
            let job = self.job(snapshot);
            self.running = running;
            job
        });
        self.files = files;
        self.done = None;
        left
    }

    fn snapshot(&self, editor: &Editor) -> Option<Snapshot> {
        let files = self.files.as_ref()?;
        let workspace = match files.workspace.as_ref().map(|_| editor.session()) {
            None => Plan::Leave,
            Some(None) => Plan::Remove,
            Some(Some(workspace)) => match serde_json::to_vec_pretty(&workspace) {
                Ok(bytes) => Plan::Write(bytes),
                Err(err) => {
                    warn!("cannot write the session: {err}");
                    Plan::Leave
                }
            },
        };
        Some(Snapshot {
            workspace,
            history: editor.history_state(),
            projects: editor.projects_state(),
        })
    }

    fn job(&mut self, snapshot: Snapshot) -> Option<SessionWrite> {
        let files = self.files.as_ref()?;
        self.seq += 1;
        let workspace = files
            .workspace
            .as_ref()
            .map(|(file, _)| (file.clone(), snapshot.workspace.clone()));
        let job = SessionWrite {
            written: Arc::clone(&self.written),
            seq: self.seq,
            history_file: files.history.clone(),
            history: snapshot.history.clone(),
            projects_file: files.projects.clone(),
            projects: snapshot.projects.clone(),
            workspace,
        };
        self.running = Some(snapshot);
        Some(job)
    }

    /// The running job ended; a message the first time one fails.
    pub(crate) fn finish(&mut self, result: Result<(), String>) -> Option<String> {
        let snapshot = self.running.take();
        match result {
            Ok(()) => {
                self.done = snapshot;
                None
            }
            Err(err) => {
                warn!("cannot save the session: {err}");
                (!std::mem::replace(&mut self.told, true))
                    .then(|| format!("cannot save the session: {err}"))
            }
        }
    }
}

#[cfg(test)]
mod tests;
