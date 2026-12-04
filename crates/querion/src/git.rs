//! The repository and the `HEAD` and index text of every open file, read
//! through the `git` CLI on workers and kept current on open, save,
//! focus and changes in the git dir.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use log::{debug, warn};
use querion_core::Rope;
use querion_editor::{
    Base, DocumentId, Editor, IndexWrite, ObjectId, Repo, Request, Side, WHOLE_FILE_LIMIT,
};
use querion_git::{CHECK_ARGS, Check, DISCOVER_ARGS, Failure, Head, Operation, Rev};
use rustix::process::{Pid, Signal, kill_process_group};

use crate::activity::Loader;
use crate::find::Latest;
use crate::git_commit::read_or_none;
use crate::git_diff::{DiffDone, DiffJob, Diffs};
use crate::lsp::Groups;
use crate::watch::{self, Changed, Dir, Spec, Watcher};
use crate::workers::Workers;

/// How long one `git` call may take.
pub(crate) const GIT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_STDERR: u64 = 64 * 1024;
/// Discovery and batch-check answers past this are not read.
pub(crate) const MAX_ANSWER: usize = 16 * 1024 * 1024;
pub(crate) const MISSING_MESSAGE: &str = "git not found: no git changes are shown";

/// Runs `git` in its own process group, with the environment of
/// `querion_git::ENV`.
#[derive(Debug, Clone)]
pub(crate) struct Runner {
    program: OsString,
    groups: Groups,
    timeout: Duration,
}

/// Why a call gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunError {
    /// No `git` program.
    Missing,
    /// It ran and failed; its stderr.
    Failed(Vec<u8>),
    /// It could not start, timed out or wrote too much.
    Other(String),
}

impl Runner {
    pub(crate) fn new(groups: Groups) -> Self {
        Self {
            program: OsString::from("git"),
            groups,
            timeout: GIT_TIMEOUT,
        }
    }

    /// The same runner without a time limit.
    pub(crate) fn untimed(&self) -> Self {
        Self {
            timeout: Duration::MAX,
            ..self.clone()
        }
    }

    /// Stdout of `git <args>` in `dir`, at most `limit + 1` bytes read;
    /// `stdin` written to it, else stdin is null.
    pub(crate) fn run<A: AsRef<OsStr>>(
        &self,
        dir: &Path,
        args: &[A],
        stdin: Option<Vec<u8>>,
        limit: usize,
    ) -> Result<Vec<u8>, RunError> {
        self.call(querion_git::ENV, dir, args, stdin, limit)
    }

    /// As `run`, with `env` in place of `querion_git::ENV`.
    pub(crate) fn run_with<A: AsRef<OsStr>>(
        &self,
        env: &[(&str, &str)],
        dir: &Path,
        args: &[A],
        limit: usize,
    ) -> Result<Vec<u8>, RunError> {
        self.call(env, dir, args, None, limit)
    }

    /// As `run_with`, `stdin` written to it.
    pub(crate) fn run_input<A: AsRef<OsStr>, V: AsRef<OsStr>>(
        &self,
        env: &[(&str, V)],
        dir: &Path,
        args: &[A],
        stdin: Vec<u8>,
    ) -> Result<Vec<u8>, RunError> {
        self.call(env, dir, args, Some(stdin), MAX_ANSWER)
    }

    /// As `run`, for a call that writes the index: it takes
    /// `index.lock` as any `git add` does.
    pub(crate) fn write<A: AsRef<OsStr>>(
        &self,
        dir: &Path,
        args: &[A],
        stdin: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, RunError> {
        self.call(querion_git::WRITE_ENV, dir, args, stdin, MAX_ANSWER)
    }

    /// `git <args>` in `dir` in its own process group with `env` set and
    /// `querion_git::ENV_REMOVE` removed; stdio left to the caller.
    pub(crate) fn command<A: AsRef<OsStr>, V: AsRef<OsStr>>(
        &self,
        env: &[(&str, V)],
        dir: &Path,
        args: &[A],
    ) -> Command {
        let mut command = Command::new(&self.program);
        command.args(args).current_dir(dir).process_group(0);
        for (name, value) in env {
            command.env(name, value);
        }
        for name in querion_git::ENV_REMOVE {
            command.env_remove(name);
        }
        command
    }

    /// The process groups the calls are added to while they run.
    pub(crate) const fn groups(&self) -> &Groups {
        &self.groups
    }

    fn call<A: AsRef<OsStr>, V: AsRef<OsStr>>(
        &self,
        env: &[(&str, V)],
        dir: &Path,
        args: &[A],
        stdin: Option<Vec<u8>>,
        limit: usize,
    ) -> Result<Vec<u8>, RunError> {
        let mut command = self.command(env, dir, args);
        command
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => RunError::Missing,
            _ => RunError::Other(format!("git failed to start: {err}")),
        })?;
        let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
        self.groups.add(pid);
        let input = child.stdin.take();
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            kill(pid);
            self.groups.remove(pid);
            child.wait().ok();
            return Err(RunError::Other("git failed to start: no pipes".to_owned()));
        };
        let writer = input.zip(stdin).map(|(mut pipe, bytes)| {
            thread::spawn(move || {
                pipe.write_all(&bytes).ok();
            })
        });
        let errors = thread::spawn(move || drain(stderr));
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut out = Vec::new();
            let read = stdout.take(limit as u64 + 1).read_to_end(&mut out);
            sender.send(read.map(|_| out)).ok();
        });
        let output = receiver.recv_timeout(self.timeout);
        if output.is_err() {
            kill(pid);
        }
        let status = child.wait();
        kill(pid);
        self.groups.remove(pid);
        if let Some(writer) = writer {
            writer.join().ok();
        }
        let errors = errors.join().unwrap_or_default();
        let output = output
            .map_err(|_| RunError::Other("git timed out".to_owned()))?
            .map_err(|err| RunError::Other(format!("git output unreadable: {err}")))?;
        let status = status.map_err(|err| RunError::Other(format!("git failed: {err}")))?;
        if !status.success() {
            return Err(RunError::Failed(errors));
        }
        Ok(output)
    }
}

/// A running `git` whose stdout is read as it comes; dropped, its
/// process group is killed.
#[derive(Debug)]
pub(crate) struct Stream {
    child: Option<Child>,
    pid: i32,
    groups: Groups,
    stdout: Option<ChildStdout>,
    errors: Option<thread::JoinHandle<Vec<u8>>>,
}

impl Stream {
    pub(crate) const fn pid(&self) -> i32 {
        self.pid
    }

    pub(crate) fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.stdout {
            Some(stdout) => stdout.read(buf),
            None => Ok(0),
        }
    }

    /// Waits for `git` to exit after its output ended.
    ///
    /// # Errors
    ///
    /// `Failed` with its stderr when it failed.
    pub(crate) fn finish(mut self) -> Result<(), RunError> {
        self.stdout = None;
        let status = self.child.take().map(|mut child| child.wait());
        let errors = self
            .errors
            .take()
            .and_then(|errors| errors.join().ok())
            .unwrap_or_default();
        match status {
            Some(Ok(status)) if status.success() => Ok(()),
            Some(Ok(_)) => Err(RunError::Failed(errors)),
            Some(Err(err)) => Err(RunError::Other(format!("git failed: {err}"))),
            None => Err(RunError::Other("git failed: no process".to_owned())),
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            kill(self.pid);
            self.stdout = None;
            child.wait().ok();
        }
        self.groups.remove(self.pid);
    }
}

impl Runner {
    /// `git <args>` in `dir` with its stdout to read as it comes and no
    /// time limit; stdin is null.
    ///
    /// # Errors
    ///
    /// `Missing` without `git`, `Other` when it cannot start.
    pub(crate) fn stream<A: AsRef<OsStr>>(
        &self,
        dir: &Path,
        args: &[A],
    ) -> Result<Stream, RunError> {
        let mut command = self.command(querion_git::ENV, dir, args);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => RunError::Missing,
            _ => RunError::Other(format!("git failed to start: {err}")),
        })?;
        let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
        self.groups.add(pid);
        let stdout = child.stdout.take();
        let errors = child
            .stderr
            .take()
            .map(|stderr| thread::spawn(move || drain(stderr)));
        Ok(Stream {
            child: Some(child),
            pid,
            groups: self.groups.clone(),
            stdout,
            errors,
        })
    }
}

/// The first `MAX_STDERR` bytes of `stderr`, the rest read and
/// dropped, so a call writing more is not stopped by a full pipe.
fn drain(mut stderr: impl Read) -> Vec<u8> {
    let mut out = Vec::new();
    (&mut stderr).take(MAX_STDERR).read_to_end(&mut out).ok();
    io::copy(&mut stderr, &mut io::sink()).ok();
    out
}

pub(crate) fn kill(pid: i32) {
    if let Some(pid) = Pid::from_raw(pid) {
        kill_process_group(pid, Signal::KILL).ok();
    }
}

/// Why a job gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GitError {
    Missing,
    /// The repository at this directory belongs to another user.
    Dubious(PathBuf),
    Failed(String),
}

impl From<RunError> for GitError {
    fn from(err: RunError) -> Self {
        match err {
            RunError::Missing => Self::Missing,
            RunError::Failed(stderr) => {
                let text = String::from_utf8_lossy(&stderr);
                let first = text.lines().map(str::trim).find(|line| !line.is_empty());
                Self::Failed(first.unwrap_or("no message").to_owned())
            }
            RunError::Other(message) => Self::Failed(message),
        }
    }
}

/// A finished git job.
#[derive(Debug)]
pub(crate) enum GitDone {
    Discovered {
        document: DocumentId,
        path: PathBuf,
        result: Result<Option<Repo>, GitError>,
    },
    Refreshed {
        git_dir: PathBuf,
        refresh: u64,
        result: Result<RefreshRead, GitError>,
    },
    Diffed(DiffDone),
    Written(Written),
    /// The repository holding the project root and its `HEAD`.
    ProjectHead {
        seq: u64,
        root: PathBuf,
        result: Result<Option<(Repo, Option<Head>)>, GitError>,
    },
}

/// A finished index write and the document's base read after it.
#[derive(Debug)]
pub(crate) struct Written {
    document: DocumentId,
    path: PathBuf,
    git_dir: PathBuf,
    refresh: u64,
    unstage: bool,
    count: usize,
    result: Result<(), WriteError>,
    /// Empty when the write or the read after it failed.
    files: Vec<FileDone>,
}

/// Why an index write did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WriteError {
    Conflicted,
    /// The entry is no longer the one the text was built on.
    Moved,
    Failed(GitError),
}

/// Writes `write` as the index entry of `path` in `repo` when the entry
/// is still the blob of `base`'s index side, none without one.
///
/// # Errors
///
/// `Conflicted`, `Moved`, or a call failing.
pub(crate) fn write_index(
    runner: &Runner,
    repo: &Repo,
    path: &Path,
    base: &Base,
    write: &IndexWrite,
) -> Result<(), WriteError> {
    let rel = relative(repo, path).ok_or_else(|| {
        WriteError::Failed(GitError::Failed(
            "the file is not in the repository".to_owned(),
        ))
    })?;
    let failed = |err: RunError| WriteError::Failed(err.into());
    let out = runner
        .run(
            &repo.root,
            &querion_git::entries_args(&rel),
            None,
            MAX_ANSWER,
        )
        .map_err(failed)?;
    let entries = querion_git::parse_entries(&out, &rel).ok_or_else(|| {
        WriteError::Failed(GitError::Failed(
            "git ls-files gave unreadable output".to_owned(),
        ))
    })?;
    if entries.iter().any(|entry| entry.stage != 0) {
        return Err(WriteError::Conflicted);
    }
    let entry = entries.first();
    if entry.map(|entry| &entry.oid) != base.index.as_ref().map(|side| &side.oid) {
        return Err(WriteError::Moved);
    }
    match write {
        IndexWrite::Remove => {
            runner
                .write(&repo.root, &querion_git::remove_args(&rel), None)
                .map_err(failed)?;
        }
        IndexWrite::Blob(bytes) => {
            let out = runner
                .write(
                    &repo.root,
                    &querion_git::hash_args(&rel),
                    Some(bytes.clone()),
                )
                .map_err(failed)?;
            let oid = querion_git::parse_hash(&out).ok_or_else(|| {
                WriteError::Failed(GitError::Failed(
                    "git hash-object gave unreadable output".to_owned(),
                ))
            })?;
            let executable =
                fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o100 != 0);
            let mode = entry.map_or(
                if executable {
                    querion_git::MODE_EXECUTABLE
                } else {
                    querion_git::MODE_FILE
                },
                |entry| entry.mode.as_str(),
            );
            runner
                .write(
                    &repo.root,
                    &querion_git::update_args(mode, &oid, &rel),
                    None,
                )
                .map_err(failed)?;
        }
    }
    Ok(())
}

/// An index write waiting for its document's running one.
#[derive(Debug, Clone)]
struct WriteJob {
    path: PathBuf,
    base: Base,
    write: IndexWrite,
    unstage: bool,
    count: usize,
}

/// The message after an index write.
fn written_message(unstage: bool, count: usize, result: &Result<(), WriteError>) -> String {
    let verb = if unstage { "unstage" } else { "stage" };
    match result {
        Ok(()) => {
            let noun = if count == 1 { "change" } else { "changes" };
            format!("{verb}d {count} {noun}")
        }
        Err(WriteError::Conflicted) => format!("cannot {verb} a conflicted file"),
        Err(WriteError::Moved) => "index changed, try again".to_owned(),
        Err(WriteError::Failed(err)) => format!("cannot {verb}: {}", message(err)),
    }
}

/// The repository holding `path`; `None` outside one, inside a git dir,
/// and for a symlink, whose tracked text is the link, not the file.
///
/// # Errors
///
/// `git` missing or failing, or a repository of another user.
pub(crate) fn discover(runner: &Runner, path: &Path) -> Result<Option<Repo>, GitError> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Ok(None);
    }
    let Some(dir) = path.ancestors().skip(1).find(|dir| dir.is_dir()) else {
        return Ok(None);
    };
    discover_in(runner, dir)
}

/// The repository holding the directory `dir`; `None` outside one and
/// inside a git dir.
///
/// # Errors
///
/// As `discover`.
pub(crate) fn discover_in(runner: &Runner, dir: &Path) -> Result<Option<Repo>, GitError> {
    let out = match runner.run(dir, DISCOVER_ARGS, None, MAX_ANSWER) {
        Ok(out) => out,
        Err(RunError::Failed(stderr)) => {
            return match querion_git::classify(&stderr) {
                Failure::NotRepo => Ok(None),
                Failure::Dubious => Err(GitError::Dubious(dir.to_path_buf())),
                Failure::Other(line) => Err(GitError::Failed(line)),
            };
        }
        Err(err) => return Err(err.into()),
    };
    let Some(mut repo) = querion_git::parse_discover(dir, &out) else {
        return Err(GitError::Failed(
            "git rev-parse gave unreadable output".to_owned(),
        ));
    };
    if let Ok(common) = fs::canonicalize(&repo.common_dir) {
        repo.common_dir = common;
    }
    let real = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if real.starts_with(&repo.git_dir) || real.starts_with(&repo.common_dir) {
        return Ok(None);
    }
    Ok(Some(repo))
}

/// The path git knows `path` by in `repo`, the directories resolved as
/// git resolves the root.
fn relative(repo: &Repo, path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    let dir = fs::canonicalize(path.parent()?).ok()?;
    dir.join(name)
        .strip_prefix(&repo.root)
        .ok()
        .map(Path::to_path_buf)
}

/// What a refresh read: the bases, `HEAD`, the operation stopped and
/// the unmerged files.
#[derive(Debug, Clone, Default)]
pub(crate) struct RefreshRead {
    pub(crate) files: Vec<FileDone>,
    pub(crate) head: Option<Head>,
    pub(crate) operation: Option<Operation>,
    /// The documents whose files are unmerged, with the paths git knows
    /// them by.
    pub(crate) unmerged: Vec<(DocumentId, PathBuf)>,
}

/// The merge, rebase, cherry-pick or revert stopped in `repo`.
pub(crate) fn read_operation(repo: &Repo) -> Option<Operation> {
    querion_git::read_operation(
        |path| repo.git_dir.join(path).exists(),
        |path| fs::read_to_string(repo.git_dir.join(path)).ok(),
    )
}

/// The unmerged files of `repo`, relative to its root.
///
/// # Errors
///
/// `git` missing or failing.
pub(crate) fn read_conflicted(runner: &Runner, repo: &Repo) -> Result<Vec<PathBuf>, GitError> {
    let out = runner.run(&repo.root, querion_git::CONFLICTED_ARGS, None, MAX_ANSWER)?;
    Ok(querion_git::parse_paths(&out))
}

/// Which of `docs` are unmerged in `repo`, with the paths git knows them
/// by.
fn unmerged_of(
    runner: &Runner,
    repo: &Repo,
    docs: Vec<(DocumentId, PathBuf)>,
) -> Result<Vec<(DocumentId, PathBuf)>, GitError> {
    let conflicted: BTreeSet<PathBuf> = read_conflicted(runner, repo)?.into_iter().collect();
    if conflicted.is_empty() {
        return Ok(Vec::new());
    }
    Ok(docs
        .into_iter()
        .filter_map(|(document, path)| {
            let rel = relative(repo, &path)?;
            conflicted.contains(&rel).then_some((document, rel))
        })
        .collect())
}

/// The repository holding the directory `root` and where its `HEAD` is;
/// `None` outside one.
///
/// # Errors
///
/// As `discover_in` and `read_head`.
pub(crate) fn read_project_head(
    runner: &Runner,
    root: &Path,
) -> Result<Option<(Repo, Option<Head>)>, GitError> {
    let Some(repo) = discover_in(runner, root)? else {
        return Ok(None);
    };
    let head = read_head(runner, &repo.root)?;
    Ok(Some((repo, head)))
}

/// Where `HEAD` of the repository at `root` is; `None` when neither a
/// branch nor a commit is found.
///
/// # Errors
///
/// `git` missing or failing otherwise.
pub(crate) fn read_head(runner: &Runner, root: &Path) -> Result<Option<Head>, GitError> {
    let branch = read_or_none(runner, root, querion_git::BRANCH_ARGS)?;
    let short = read_or_none(runner, root, querion_git::SHORT_HEAD_ARGS)?;
    Ok(querion_git::parse_head_state(
        branch.as_deref(),
        short.as_deref(),
    ))
}

/// One file of a refresh and what was read for it.
#[derive(Debug, Clone)]
pub(crate) struct FileDone {
    pub(crate) document: DocumentId,
    pub(crate) path: PathBuf,
    pub(crate) read: BaseRead,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BaseRead {
    /// `None` for no base: untracked, a symlink, a path git cannot name.
    Base(Option<Base>),
    /// Reading failed; the document keeps the base it has.
    Failed,
}

/// One file of a refresh and the base it has.
#[derive(Debug, Clone)]
pub(crate) struct FileJob {
    pub(crate) document: DocumentId,
    pub(crate) path: PathBuf,
    pub(crate) old: Option<Base>,
}

/// The bases of `files`, all in `repo`: one batch-check for every
/// `HEAD` and index side, then one filtered read per blob not read
/// before.
///
/// # Errors
///
/// `git` missing, or the batch-check failing.
pub(crate) fn read_bases(
    runner: &Runner,
    repo: &Repo,
    files: Vec<FileJob>,
) -> Result<Vec<FileDone>, GitError> {
    let mut asked = Vec::new();
    let mut input = Vec::new();
    let mut done = Vec::new();
    for file in files {
        let plain =
            fs::symlink_metadata(&file.path).is_ok_and(|meta| !meta.file_type().is_symlink());
        let lines = relative(repo, &file.path)
            .filter(|_| plain)
            .and_then(|rel| {
                let head = querion_git::check_line(Rev::Head, &rel)?;
                let index = querion_git::check_line(Rev::Index, &rel)?;
                Some((rel, head, index))
            });
        match lines {
            Some((rel, head, index)) => {
                input.extend(head);
                input.extend(index);
                asked.push((file, rel));
            }
            None => done.push(FileDone {
                document: file.document,
                path: file.path,
                read: BaseRead::Base(None),
            }),
        }
    }
    if asked.is_empty() {
        return Ok(done);
    }
    let out = runner.run(&repo.root, CHECK_ARGS, Some(input), MAX_ANSWER)?;
    let Some(answers) = querion_git::parse_check(&out, asked.len() * 2) else {
        return Err(GitError::Failed(
            "git cat-file gave unreadable output".to_owned(),
        ));
    };
    let mut read: BTreeMap<ObjectId, Option<Rope>> = BTreeMap::new();
    for ((file, rel), pair) in asked.into_iter().zip(answers.chunks(2)) {
        let old = file.old.as_ref();
        let head = side(
            runner,
            repo,
            &rel,
            &pair[0],
            old.and_then(|base| base.head.as_ref()),
            &mut read,
        );
        let index = side(
            runner,
            repo,
            &rel,
            &pair[1],
            old.and_then(|base| base.index.as_ref()),
            &mut read,
        );
        let read = match (head, index) {
            (Ok(head), Ok(index)) => BaseRead::Base(
                Some(Base { head, index })
                    .filter(|base| base.head.is_some() || base.index.is_some()),
            ),
            (Err(err), _) | (_, Err(err)) => {
                warn!(
                    "cannot read the git base of {}: {}",
                    file.path.display(),
                    message(&err)
                );
                BaseRead::Failed
            }
        };
        done.push(FileDone {
            document: file.document,
            path: file.path,
            read,
        });
    }
    Ok(done)
}

fn side(
    runner: &Runner,
    repo: &Repo,
    rel: &Path,
    check: &Check,
    old: Option<&Side>,
    read: &mut BTreeMap<ObjectId, Option<Rope>>,
) -> Result<Option<Side>, GitError> {
    let Check::Blob { oid, size } = check else {
        return Ok(None);
    };
    if let Some(old) = old.filter(|old| old.oid == *oid) {
        return Ok(Some(old.clone()));
    }
    if let Some(text) = read.get(oid) {
        return Ok(Some(Side {
            oid: oid.clone(),
            text: text.clone(),
        }));
    }
    let fits = usize::try_from(*size).is_ok_and(|size| size <= WHOLE_FILE_LIMIT);
    let text = if fits {
        let bytes = runner.run(
            &repo.root,
            &querion_git::read_args(oid, rel),
            None,
            WHOLE_FILE_LIMIT,
        )?;
        Some(bytes)
            .filter(|bytes| bytes.len() <= WHOLE_FILE_LIMIT)
            .as_deref()
            .and_then(querion_git::text)
            .map(Rope::from_str)
    } else {
        None
    };
    read.insert(oid.clone(), text.clone());
    Ok(Some(Side {
        oid: oid.clone(),
        text,
    }))
}

pub(crate) fn message(err: &GitError) -> String {
    match err {
        GitError::Missing => "git not found".to_owned(),
        GitError::Dubious(dir) => format!("{} belongs to another user", dir.display()),
        GitError::Failed(line) => line.clone(),
    }
}

/// Git paths whose change does not move `HEAD`, the index or a ref.
fn ignored(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    Path::new(name).extension().is_some_and(|ext| ext == "lock")
        || matches!(name, "objects" | "logs")
}

/// What git dirs to watch for `repo`: `HEAD`, the index and the
/// operation files in the git dir, `packed-refs` in the common dir and
/// every directory under `refs/`.
fn spec(repo: &Repo) -> Spec {
    let mut dirs = vec![Dir {
        path: repo.git_dir.clone(),
        recursive: false,
    }];
    if repo.common_dir != repo.git_dir {
        dirs.push(Dir {
            path: repo.common_dir.clone(),
            recursive: false,
        });
    }
    dirs.push(Dir {
        path: repo.common_dir.join("refs"),
        recursive: true,
    });
    Spec {
        dirs,
        ignore: ignored,
    }
}

#[derive(Debug)]
struct Tracked {
    path: PathBuf,
    /// The git dir of its repository, once found.
    repo: Option<PathBuf>,
}

#[derive(Debug)]
struct RepoState {
    repo: Repo,
    refreshes: Latest<u64>,
}

/// What a git dir is watched for besides the open documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watched {
    Log,
    Explorer,
    /// The project's repository, while a dashboard shows its branch.
    Project,
    /// The open commit message's repository, for its heading and staged
    /// files.
    Commit,
}

const WATCHED: [Watched; 4] = [
    Watched::Log,
    Watched::Explorer,
    Watched::Project,
    Watched::Commit,
];

/// Which of the git log's, the explorer's and the dashboard's
/// repositories a watched change was in.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Touched {
    pub(crate) log: bool,
    pub(crate) explorer: bool,
    pub(crate) project: bool,
    pub(crate) commit: bool,
}

/// The git side of the open documents.
#[derive(Debug)]
pub(crate) struct Git {
    missing: bool,
    runner: Runner,
    docs: BTreeMap<DocumentId, Tracked>,
    /// By git dir.
    repos: BTreeMap<PathBuf, RepoState>,
    refresh: u64,
    dubious: BTreeSet<PathBuf>,
    watcher: Option<Watcher<PathBuf>>,
    watcher_tried: bool,
    /// The git dir of the open git log's repository, watched for it.
    log_dir: Option<PathBuf>,
    /// The git dir of the explorer's repository, watched for its marks.
    explorer_dir: Option<PathBuf>,
    /// The git dir of the project's repository, watched for the
    /// dashboard's branch.
    project_dir: Option<PathBuf>,
    /// The git dir of the open commit message's repository.
    commit_dir: Option<PathBuf>,
    diffs: Diffs,
    /// Index writes by document, one running at a time.
    writes: BTreeMap<DocumentId, Latest<WriteJob>>,
    loader: Loader,
}

impl Git {
    pub(crate) fn new(groups: Groups) -> Self {
        Self {
            missing: false,
            runner: Runner::new(groups),
            docs: BTreeMap::new(),
            repos: BTreeMap::new(),
            refresh: 0,
            dubious: BTreeSet::new(),
            watcher: None,
            watcher_tried: false,
            log_dir: None,
            explorer_dir: None,
            project_dir: None,
            commit_dir: None,
            diffs: Diffs::default(),
            writes: BTreeMap::new(),
            loader: Loader::default(),
        }
    }

    /// Shows index writes in `loader`.
    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.loader = loader;
    }

    /// Watches the git log's repository, `None` once the log closed.
    pub(crate) fn watch_log<T>(&mut self, workers: &Workers<T>, repo: Option<&Repo>)
    where
        T: From<GitDone> + From<Changed<PathBuf>> + Send + 'static,
    {
        self.watch_for(workers, Watched::Log, repo);
    }

    /// Watches the explorer's repository, `None` once the explorer closed
    /// or shows none.
    pub(crate) fn watch_explorer<T>(&mut self, workers: &Workers<T>, repo: Option<&Repo>)
    where
        T: From<GitDone> + From<Changed<PathBuf>> + Send + 'static,
    {
        self.watch_for(workers, Watched::Explorer, repo);
    }

    /// Watches the project's repository while a dashboard shows it, `None`
    /// once none does.
    pub(crate) fn watch_project<T>(&mut self, workers: &Workers<T>, repo: Option<&Repo>)
    where
        T: From<GitDone> + From<Changed<PathBuf>> + Send + 'static,
    {
        self.watch_for(workers, Watched::Project, repo);
    }

    /// Watches the open commit message's repository, `None` once none is
    /// open.
    pub(crate) fn watch_commit<T>(&mut self, workers: &Workers<T>, repo: Option<&Repo>)
    where
        T: From<GitDone> + From<Changed<PathBuf>> + Send + 'static,
    {
        self.watch_for(workers, Watched::Commit, repo);
    }

    fn slot(&self, watched: Watched) -> Option<&PathBuf> {
        match watched {
            Watched::Log => self.log_dir.as_ref(),
            Watched::Explorer => self.explorer_dir.as_ref(),
            Watched::Project => self.project_dir.as_ref(),
            Watched::Commit => self.commit_dir.as_ref(),
        }
    }

    fn watch_for<T>(&mut self, workers: &Workers<T>, watched: Watched, repo: Option<&Repo>)
    where
        T: From<GitDone> + From<Changed<PathBuf>> + Send + 'static,
    {
        let slot = match watched {
            Watched::Log => &mut self.log_dir,
            Watched::Explorer => &mut self.explorer_dir,
            Watched::Project => &mut self.project_dir,
            Watched::Commit => &mut self.commit_dir,
        };
        if slot.as_ref() == repo.map(|repo| &repo.git_dir) {
            return;
        }
        let old = slot.take();
        *slot = repo.map(|repo| repo.git_dir.clone());
        if let Some(old) = old
            && !self.kept(&old)
            && let Some(watcher) = &self.watcher
        {
            watcher.unwatch(old);
        }
        if let Some(repo) = repo
            && !self.repos.contains_key(&repo.git_dir)
            && !WATCHED
                .into_iter()
                .filter(|&other| other != watched)
                .any(|other| self.slot(other) == Some(&repo.git_dir))
        {
            self.watch(workers, repo);
        }
    }

    /// Whether the git dir is still watched for a document, the git log,
    /// the explorer, the dashboard or the commit message.
    fn kept(&self, git_dir: &Path) -> bool {
        self.repos.contains_key(git_dir)
            || WATCHED
                .into_iter()
                .any(|watched| self.slot(watched).map(PathBuf::as_path) == Some(git_dir))
    }

    fn live(&self) -> bool {
        !self.missing
    }

    /// `GitRepo`, `GitForget`, `GitDiff`, `GitWriteIndex` and
    /// `ProjectHead`.
    pub(crate) fn request<T>(&mut self, workers: &Workers<T>, request: Request)
    where
        T: From<GitDone> + Send + 'static,
    {
        match request {
            Request::GitRepo { document, path } => {
                self.forget(document);
                if !self.live() {
                    return;
                }
                self.docs.insert(
                    document,
                    Tracked {
                        path: path.clone(),
                        repo: None,
                    },
                );
                let runner = self.runner.clone();
                let panicked = path.clone();
                let started = workers.blocking(
                    move || {
                        let result = discover(&runner, &path);
                        T::from(GitDone::Discovered {
                            document,
                            path,
                            result,
                        })
                    },
                    move |message| {
                        T::from(GitDone::Discovered {
                            document,
                            path: panicked,
                            result: Err(GitError::Failed(message)),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            Request::GitForget { document } => self.forget(document),
            Request::ProjectHead { seq, root } => {
                if !self.live() {
                    return;
                }
                let runner = self.runner.clone();
                let panicked = root.clone();
                let started = workers.blocking(
                    move || {
                        let result = read_project_head(&runner, &root);
                        T::from(GitDone::ProjectHead { seq, root, result })
                    },
                    move |message| {
                        T::from(GitDone::ProjectHead {
                            seq,
                            root: panicked,
                            result: Err(GitError::Failed(message)),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            Request::GitDiff {
                document,
                version,
                generation,
                base,
                text,
            } => {
                let job = DiffJob {
                    document,
                    version,
                    generation,
                    base,
                    text,
                };
                if let Some(job) = self.diffs.request(job) {
                    self.start_diff(workers, job);
                }
            }
            Request::GitWriteIndex {
                document,
                path,
                base,
                write,
                unstage,
                count,
            } => {
                let job = WriteJob {
                    path,
                    base,
                    write,
                    unstage,
                    count,
                };
                if let Some(job) = self.writes.entry(document).or_default().request(job) {
                    self.start_write(workers, document, job);
                }
            }
            _ => {}
        }
    }

    /// Diffs on a worker; one that cannot start lets the document's
    /// waiting one try.
    fn start_diff<T>(&mut self, workers: &Workers<T>, job: DiffJob)
    where
        T: From<GitDone> + Send + 'static,
    {
        let mut next = Some(job);
        while let Some(job) = next.take() {
            let document = job.document;
            let panicked = job.clone();
            let started = workers.blocking(
                move || T::from(GitDone::Diffed(job.run())),
                move |message| T::from(GitDone::Diffed(panicked.done(Err(message)))),
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.diffs.finished(document);
                }
            }
        }
    }

    /// Hands the changes to the editor and starts the document's waiting
    /// diff.
    fn diffed<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, done: DiffDone)
    where
        T: From<GitDone> + Send + 'static,
    {
        match done.changes {
            Ok(changes) => {
                editor.set_git_changes(done.document, done.version, done.generation, changes);
            }
            Err(message) => warn!("cannot diff document {}: {message}", done.document),
        }
        if let Some(next) = self.diffs.finished(done.document) {
            self.start_diff(workers, next);
        }
    }

    /// Writes the index on a worker, then reads the document's base with
    /// a refresh number of its own; a write that cannot start lets the
    /// waiting one try.
    fn start_write<T>(&mut self, workers: &Workers<T>, document: DocumentId, job: WriteJob)
    where
        T: From<GitDone> + Send + 'static,
    {
        let mut next = Some(job);
        while let Some(job) = next.take() {
            let repo = self
                .docs
                .get(&document)
                .filter(|tracked| tracked.path == job.path && self.live())
                .and_then(|tracked| tracked.repo.as_ref())
                .and_then(|git_dir| self.repos.get(git_dir))
                .map(|state| state.repo.clone());
            let Some(repo) = repo else {
                debug!("index write of document {document} dropped: not in a repository now");
                next = self.writes.get_mut(&document).and_then(Latest::finished);
                continue;
            };
            self.refresh += 1;
            let refresh = self.refresh;
            let runner = self.runner.clone();
            let (path, git_dir) = (job.path.clone(), repo.git_dir.clone());
            let (unstage, count) = (job.unstage, job.count);
            let done = move |result: Result<(), WriteError>, files: Vec<FileDone>| Written {
                document,
                path: path.clone(),
                git_dir: git_dir.clone(),
                refresh,
                unstage,
                count,
                result,
                files,
            };
            let panicked = done.clone();
            let label = if unstage { "unstaging" } else { "staging" };
            let started = workers.blocking_held(
                self.loader.start(label),
                move || {
                    let result = write_index(&runner, &repo, &job.path, &job.base, &job.write);
                    let files = if result.is_ok() {
                        let file = FileJob {
                            document,
                            path: job.path.clone(),
                            old: Some(job.base.clone()),
                        };
                        read_bases(&runner, &repo, vec![file]).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    T::from(GitDone::Written(done(result, files)))
                },
                move |message| {
                    T::from(GitDone::Written(panicked(
                        Err(WriteError::Failed(GitError::Failed(message))),
                        Vec::new(),
                    )))
                },
            );
            match started {
                Ok(()) => return,
                Err(message) => {
                    warn!("{message}");
                    next = self.writes.get_mut(&document).and_then(Latest::finished);
                }
            }
        }
        self.writes.remove(&document);
    }

    /// Hands the base read after an index write to the editor, says how
    /// it went and starts the document's waiting write.
    fn written<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, done: Written)
    where
        T: From<GitDone> + Send + 'static,
    {
        let current = self.docs.get(&done.document).is_some_and(|tracked| {
            tracked.path == done.path && tracked.repo.as_ref() == Some(&done.git_dir)
        });
        let mut read = false;
        if current {
            for file in done.files {
                if let BaseRead::Base(base) = file.read {
                    read = true;
                    editor.set_git_base(file.document, done.refresh, base);
                }
            }
        }
        match &done.result {
            Err(WriteError::Failed(GitError::Missing)) => {
                self.failed(editor, &GitError::Missing);
            }
            result => {
                let text = written_message(done.unstage, done.count, result);
                if result.is_err() {
                    warn!("index write of {}: {text}", done.path.display());
                }
                editor.set_message(text);
            }
        }
        if current && !read {
            self.refresh_repo(editor, workers, &done.git_dir);
        }
        let next = self
            .writes
            .get_mut(&done.document)
            .and_then(Latest::finished);
        match next {
            Some(next) => self.start_write(workers, done.document, next),
            None => {
                self.writes.remove(&done.document);
            }
        }
    }

    fn forget(&mut self, document: DocumentId) {
        let Some(tracked) = self.docs.remove(&document) else {
            return;
        };
        let Some(git_dir) = tracked.repo else {
            return;
        };
        let used = self
            .docs
            .values()
            .any(|other| other.repo.as_ref() == Some(&git_dir));
        if !used {
            self.repos.remove(&git_dir);
            if self.kept(&git_dir) {
                return;
            }
            if let Some(watcher) = &self.watcher {
                watcher.unwatch(git_dir);
            }
        }
    }

    pub(crate) fn finished<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, done: GitDone)
    where
        T: From<GitDone> + From<Changed<PathBuf>> + Send + 'static,
    {
        match done {
            GitDone::Discovered {
                document,
                path,
                result,
            } => self.discovered(editor, workers, document, &path, result),
            GitDone::Refreshed {
                git_dir,
                refresh,
                result,
            } => self.refreshed(editor, workers, &git_dir, refresh, result),
            GitDone::Diffed(done) => self.diffed(editor, workers, done),
            GitDone::Written(done) => self.written(editor, workers, done),
            GitDone::ProjectHead { seq, root, result } => {
                let read = match result {
                    Ok(read) => read,
                    Err(GitError::Missing) => {
                        self.failed(editor, &GitError::Missing);
                        None
                    }
                    Err(err) => {
                        debug!(
                            "no branch for the project at {}: {}",
                            root.display(),
                            message(&err)
                        );
                        None
                    }
                };
                if editor.set_project_head(seq, &root, read) {
                    let repo = editor.project_repo().cloned();
                    self.watch_project(workers, repo.as_ref());
                }
            }
        }
    }

    fn discovered<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        document: DocumentId,
        path: &Path,
        result: Result<Option<Repo>, GitError>,
    ) where
        T: From<GitDone> + From<Changed<PathBuf>> + Send + 'static,
    {
        if self
            .docs
            .get(&document)
            .is_none_or(|tracked| tracked.path != path)
        {
            return;
        }
        let repo = match result {
            Ok(repo) => repo,
            Err(err) => {
                self.failed(editor, &err);
                None
            }
        };
        if !editor.set_git_repo(document, path, repo.clone()) {
            return;
        }
        let Some(repo) = repo else {
            return;
        };
        debug!(
            "{} is in the repository at {}",
            path.display(),
            repo.root.display()
        );
        let git_dir = repo.git_dir.clone();
        if let Some(tracked) = self.docs.get_mut(&document) {
            tracked.repo = Some(git_dir.clone());
        }
        if !self.repos.contains_key(&git_dir) {
            self.watch(workers, &repo);
            self.repos.insert(
                git_dir.clone(),
                RepoState {
                    repo,
                    refreshes: Latest::default(),
                },
            );
        }
        self.refresh_repo(editor, workers, &git_dir);
    }

    fn watch<T>(&mut self, workers: &Workers<T>, repo: &Repo)
    where
        T: From<GitDone> + From<Changed<PathBuf>> + Send + 'static,
    {
        if !self.watcher_tried {
            self.watcher_tried = true;
            let spawner = workers.spawner();
            let sink: watch::Sink<PathBuf> =
                Arc::new(move |changed| spawner.deliver(T::from(changed)));
            match Watcher::start(sink) {
                Ok((watcher, task)) => {
                    workers.spawn(
                        async move {
                            task.await;
                            T::from(Changed::Stopped)
                        },
                        |_| T::from(Changed::Stopped),
                    );
                    self.watcher = Some(watcher);
                }
                Err(err) => warn!("cannot watch git dirs, git changes show on focus: {err}"),
            }
        }
        if let Some(watcher) = &self.watcher {
            watcher.watch(repo.git_dir.clone(), spec(repo));
        }
    }

    fn failed(&mut self, editor: &mut Editor, err: &GitError) {
        match err {
            GitError::Missing => {
                if !self.missing {
                    self.missing = true;
                    warn!("{MISSING_MESSAGE}");
                    editor.set_message(MISSING_MESSAGE);
                }
            }
            GitError::Dubious(dir) => {
                if self.dubious.insert(dir.clone()) {
                    warn!(
                        "git: the repository holding {} belongs to another user and is not in safe.directory, its changes are not shown",
                        dir.display()
                    );
                }
            }
            GitError::Failed(line) => warn!("git failed: {line}"),
        }
    }

    /// Reads the bases of every document of the repository again, now or
    /// once the refresh running finishes.
    fn refresh_repo<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, git_dir: &Path)
    where
        T: From<GitDone> + Send + 'static,
    {
        if !self.live() {
            return;
        }
        self.refresh += 1;
        let refresh = self.refresh;
        let Some(state) = self.repos.get_mut(git_dir) else {
            return;
        };
        if let Some(refresh) = state.refreshes.request(refresh) {
            self.start(editor, workers, git_dir, refresh);
        }
    }

    fn start<T>(&mut self, editor: &mut Editor, workers: &Workers<T>, git_dir: &Path, refresh: u64)
    where
        T: From<GitDone> + Send + 'static,
    {
        let Some(state) = self.repos.get(git_dir) else {
            return;
        };
        let files: Vec<FileJob> = self
            .docs
            .iter()
            .filter(|(_, tracked)| tracked.repo.as_deref() == Some(git_dir))
            .map(|(&document, tracked)| FileJob {
                document,
                path: tracked.path.clone(),
                old: editor
                    .document(document)
                    .ok()
                    .and_then(|doc| doc.git_base().cloned()),
            })
            .collect();
        let runner = self.runner.clone();
        let repo = state.repo.clone();
        let docs: Vec<(DocumentId, PathBuf)> = self
            .docs
            .iter()
            .filter(|(_, tracked)| tracked.repo.as_deref() == Some(git_dir))
            .map(|(&document, tracked)| (document, tracked.path.clone()))
            .collect();
        let (key, panicked) = (git_dir.to_path_buf(), git_dir.to_path_buf());
        let started = workers.blocking(
            move || {
                let result = read_bases(&runner, &repo, files).and_then(|files| {
                    Ok(RefreshRead {
                        files,
                        head: read_head(&runner, &repo.root)?,
                        operation: read_operation(&repo),
                        unmerged: unmerged_of(&runner, &repo, docs)?,
                    })
                });
                T::from(GitDone::Refreshed {
                    git_dir: key,
                    refresh,
                    result,
                })
            },
            move |message| {
                T::from(GitDone::Refreshed {
                    git_dir: panicked,
                    refresh,
                    result: Err(GitError::Failed(message)),
                })
            },
        );
        if let Err(message) = started {
            warn!("{message}");
            if let Some(state) = self.repos.get_mut(git_dir) {
                state.refreshes.finished();
            }
        }
    }

    fn refreshed<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        git_dir: &Path,
        refresh: u64,
        result: Result<RefreshRead, GitError>,
    ) where
        T: From<GitDone> + Send + 'static,
    {
        let next = self
            .repos
            .get_mut(git_dir)
            .and_then(|state| state.refreshes.finished());
        match result {
            Ok(RefreshRead {
                files,
                head,
                operation,
                unmerged,
            }) => {
                for (&document, tracked) in &self.docs {
                    if tracked.repo.as_deref() == Some(git_dir) {
                        editor.set_git_head(document, refresh, head.clone());
                        let path = unmerged
                            .iter()
                            .find(|(id, _)| *id == document)
                            .map(|(_, path)| path.clone());
                        editor.set_git_merge(document, refresh, operation, path);
                    }
                }
                for FileDone {
                    document,
                    path,
                    read,
                } in files
                {
                    let current = self.docs.get(&document).is_some_and(|tracked| {
                        tracked.path == path && tracked.repo.as_deref() == Some(git_dir)
                    });
                    if current && let BaseRead::Base(base) = read {
                        editor.set_git_base(document, refresh, base);
                    }
                }
            }
            Err(err) => self.failed(editor, &err),
        }
        if let Some(next) = next {
            self.start(editor, workers, git_dir, next);
        }
    }

    /// After a save of `document`: hooks may have moved the index or
    /// `HEAD`.
    pub(crate) fn saved<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        document: DocumentId,
    ) where
        T: From<GitDone> + Send + 'static,
    {
        let git_dir = self
            .docs
            .get(&document)
            .and_then(|tracked| tracked.repo.clone());
        if let Some(git_dir) = git_dir {
            self.refresh_repo(editor, workers, &git_dir);
        }
    }

    /// On focus gained, after git commands and when the watcher lost
    /// events; a shown dashboard reads the project's `HEAD` too, and an
    /// open commit message its heading and staged files.
    pub(crate) fn refresh_all<T>(&mut self, editor: &mut Editor, workers: &Workers<T>)
    where
        T: From<GitDone> + Send + 'static,
    {
        let dirs: Vec<PathBuf> = self.repos.keys().cloned().collect();
        for git_dir in dirs {
            self.refresh_repo(editor, workers, &git_dir);
        }
        if self.live() {
            editor.refresh_project_head();
            editor.refresh_commit_comments();
        }
    }

    /// A change in a watched git dir: whether it is the git log's, the
    /// explorer's, the dashboard's and the commit message's, whose
    /// comment lines are asked for again.
    pub(crate) fn watched<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        changed: Changed<PathBuf>,
    ) -> Touched
    where
        T: From<GitDone> + Send + 'static,
    {
        match changed {
            Changed::Paths(git_dir, paths) => {
                debug!("git dir {} changed: {paths:?}", git_dir.display());
                self.refresh_repo(editor, workers, &git_dir);
                let commit = self.commit_dir.as_ref() == Some(&git_dir);
                if commit && self.live() {
                    editor.refresh_commit_comments();
                }
                Touched {
                    log: self.log_dir.as_ref() == Some(&git_dir),
                    explorer: self.explorer_dir.as_ref() == Some(&git_dir),
                    project: self.project_dir.as_ref() == Some(&git_dir),
                    commit,
                }
            }
            Changed::Overflow => {
                self.refresh_all(editor, workers);
                Touched {
                    log: self.log_dir.is_some(),
                    explorer: self.explorer_dir.is_some(),
                    project: self.project_dir.is_some(),
                    commit: self.commit_dir.is_some(),
                }
            }
            Changed::Stopped => {
                if self.watcher.take().is_some() {
                    warn!("watching git dirs stopped, git changes show on focus");
                }
                Touched::default()
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::symlink;
    use std::time::Instant;

    use super::*;
    use crate::test_dir::TestDir;
    use crate::watch::tests::started;
    use crate::workers::WakeFn;

    pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "init.defaultBranch=main",
                "-c",
                "protocol.file.allow=always",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap_or_else(|err| panic!("git {args:?}: {err}"));
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    pub(crate) fn write(path: &Path, text: &str) {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).unwrap_or_else(|err| panic!("{err}"));
        }
        fs::write(path, text).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    }

    /// A repository at `<dir>/r` with `a.txt` committed.
    pub(crate) fn repo_dir(name: &str) -> (TestDir, PathBuf) {
        let dir = TestDir::new(name);
        let root = fs::canonicalize(dir.path())
            .unwrap_or_else(|err| panic!("{err}"))
            .join("r");
        fs::create_dir_all(&root).unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["init", "-q"]);
        write(&root.join("a.txt"), "one\ntwo\n");
        git(&root, &["add", "a.txt"]);
        git(&root, &["commit", "-qm", "first"]);
        (dir, root)
    }

    pub(crate) fn runner() -> Runner {
        Runner::new(Groups::default())
    }

    fn found(path: &Path) -> Repo {
        discover(&runner(), path)
            .unwrap_or_else(|err| panic!("{err:?}"))
            .unwrap_or_else(|| panic!("no repository for {}", path.display()))
    }

    fn texts(base: Option<&Base>) -> (Option<String>, Option<String>) {
        (
            base.and_then(Base::head_text).map(Rope::to_string),
            base.and_then(|base| base.index_text())
                .map(|(text, _)| text.to_string()),
        )
    }

    fn read_one(repo: &Repo, path: &Path, old: Option<Base>) -> BaseRead {
        let files = vec![FileJob {
            document: Editor::new().focused_view().document(),
            path: path.to_path_buf(),
            old,
        }];
        let mut done = read_bases(&runner(), repo, files).unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(done.len(), 1);
        done.remove(0).read
    }

    fn base_of(repo: &Repo, path: &Path) -> Option<Base> {
        match read_one(repo, path, None) {
            BaseRead::Base(base) => base,
            BaseRead::Failed => panic!("read failed for {}", path.display()),
        }
    }

    fn own(text: &str) -> String {
        text.to_owned()
    }

    #[test]
    fn a_committed_file_has_equal_head_and_index_text() {
        let (_dir, root) = repo_dir("git-committed");
        let repo = found(&root.join("a.txt"));
        assert_eq!(repo.root, root);
        assert_eq!(repo.git_dir, root.join(".git"));
        assert_eq!(repo.common_dir, root.join(".git"));
        let base = base_of(&repo, &root.join("a.txt"));
        assert_eq!(
            texts(base.as_ref()),
            (Some(own("one\ntwo\n")), Some(own("one\ntwo\n")))
        );
        let base = base.unwrap_or_else(|| panic!("no base"));
        assert_eq!(
            base.head.map(|side| side.oid.to_string()),
            Some(git(&root, &["rev-parse", "HEAD:a.txt"]).trim().to_owned())
        );
    }

    #[test]
    fn a_staged_change_gives_another_index_text() {
        let (_dir, root) = repo_dir("git-staged");
        write(&root.join("a.txt"), "one\nTWO\n");
        git(&root, &["add", "a.txt"]);
        write(&root.join("a.txt"), "worktree\n");
        let repo = found(&root.join("a.txt"));
        let base = base_of(&repo, &root.join("a.txt"));
        assert_eq!(
            texts(base.as_ref()),
            (Some(own("one\ntwo\n")), Some(own("one\nTWO\n")))
        );
        let index = base
            .and_then(|base| base.index)
            .map(|side| side.oid.to_string());
        assert_eq!(
            index,
            Some(git(&root, &["rev-parse", ":0:a.txt"]).trim().to_owned())
        );
    }

    #[test]
    fn untracked_ignored_and_new_files_have_no_base() {
        let (_dir, root) = repo_dir("git-untracked");
        write(&root.join(".gitignore"), "*.log\n");
        write(&root.join("b.txt"), "b\n");
        write(&root.join("c.log"), "c\n");
        let repo = found(&root.join("b.txt"));
        assert_eq!(base_of(&repo, &root.join("b.txt")), None);
        assert_eq!(base_of(&repo, &root.join("c.log")), None);
        assert_eq!(found(&root.join("new/dir/d.txt")).root, root);
        assert_eq!(base_of(&repo, &root.join("new/dir/d.txt")), None);
        write(&root.join("b.txt"), "b\n");
        git(&root, &["add", "b.txt"]);
        assert_eq!(
            texts(base_of(&repo, &root.join("b.txt")).as_ref()),
            (None, Some(own("b\n")))
        );
    }

    #[test]
    fn a_repository_without_commits_has_only_the_index() {
        let dir = TestDir::new("git-empty");
        git(dir.path(), &["init", "-q"]);
        write(&dir.path().join("a"), "a\n");
        git(dir.path(), &["add", "a"]);
        let repo = found(&dir.path().join("a"));
        assert_eq!(
            texts(base_of(&repo, &dir.path().join("a")).as_ref()),
            (None, Some(own("a\n")))
        );
    }

    #[test]
    fn crlf_worktree_text_comes_back_crlf() {
        let (_dir, root) = repo_dir("git-crlf");
        git(&root, &["config", "core.autocrlf", "true"]);
        let repo = found(&root.join("a.txt"));
        assert_eq!(
            texts(base_of(&repo, &root.join("a.txt")).as_ref()),
            (Some(own("one\r\ntwo\r\n")), Some(own("one\r\ntwo\r\n")))
        );
    }

    #[test]
    fn paths_with_spaces_and_subdirectories_are_read() {
        let (_dir, root) = repo_dir("git-spaces");
        write(&root.join("d e/f g.txt"), "x\n");
        git(&root, &["add", "."]);
        let repo = found(&root.join("d e/f g.txt"));
        assert_eq!(
            texts(base_of(&repo, &root.join("d e/f g.txt")).as_ref()),
            (None, Some(own("x\n")))
        );
    }

    #[test]
    fn binary_and_bom_blobs_follow_the_open_rules() {
        let (_dir, root) = repo_dir("git-binary");
        fs::write(root.join("bin"), b"a\0b").unwrap_or_else(|err| panic!("{err}"));
        fs::write(root.join("bom"), b"\xEF\xBB\xBFtext\n").unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["add", "."]);
        let repo = found(&root.join("bin"));
        let base = base_of(&repo, &root.join("bin")).unwrap_or_else(|| panic!("no base"));
        assert!(base.index.as_ref().is_some_and(|side| side.text.is_none()));
        assert_eq!(base.index_text(), None);
        assert_eq!(
            texts(base_of(&repo, &root.join("bom")).as_ref()),
            (None, Some(own("text\n")))
        );
    }

    #[test]
    fn a_blob_read_before_is_not_read_again() {
        let (_dir, root) = repo_dir("git-cached");
        let repo = found(&root.join("a.txt"));
        let mut old = base_of(&repo, &root.join("a.txt")).unwrap_or_else(|| panic!("no base"));
        if let Some(side) = &mut old.head {
            side.text = Some(Rope::from_str("kept\n"));
        }
        let BaseRead::Base(base) = read_one(&repo, &root.join("a.txt"), Some(old)) else {
            panic!("read failed");
        };
        assert_eq!(
            texts(base.as_ref()),
            (Some(own("kept\n")), Some(own("one\ntwo\n")))
        );
    }

    #[test]
    fn linked_worktrees_and_submodules_find_their_own_repository() {
        let (dir, root) = repo_dir("git-linked");
        let linked = root.parent().unwrap_or(&root).join("linked");
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "side",
                linked.to_str().unwrap_or(""),
            ],
        );
        let repo = found(&linked.join("a.txt"));
        assert_eq!(repo.root, linked);
        assert_eq!(repo.git_dir, root.join(".git/worktrees/linked"));
        assert_eq!(repo.common_dir, root.join(".git"));
        assert_eq!(
            texts(base_of(&repo, &linked.join("a.txt")).as_ref()),
            (Some(own("one\ntwo\n")), Some(own("one\ntwo\n")))
        );
        let other = dir.path().join("other");
        fs::create_dir_all(&other).unwrap_or_else(|err| panic!("{err}"));
        git(&other, &["init", "-q"]);
        write(&other.join("s.txt"), "sub\n");
        git(&other, &["add", "."]);
        git(&other, &["commit", "-qm", "s"]);
        git(
            &root,
            &[
                "submodule",
                "add",
                "-q",
                other.to_str().unwrap_or(""),
                "sub",
            ],
        );
        let repo = found(&root.join("sub/s.txt"));
        assert_eq!(repo.root, root.join("sub"));
        assert_eq!(repo.git_dir, root.join(".git/modules/sub"));
        assert_eq!(
            texts(base_of(&repo, &root.join("sub/s.txt")).as_ref()),
            (Some(own("sub\n")), Some(own("sub\n")))
        );
        let outer = found(&root.join("a.txt"));
        assert_eq!(base_of(&outer, &root.join("sub")), None);
    }

    #[test]
    fn symlinks_git_dirs_and_outside_have_no_repository() {
        let (dir, root) = repo_dir("git-none");
        symlink("a.txt", root.join("link")).unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["add", "link"]);
        assert_eq!(discover(&runner(), &root.join("link")), Ok(None));
        let repo = found(&root.join("a.txt"));
        assert_eq!(base_of(&repo, &root.join("link")), None);
        assert_eq!(discover(&runner(), &root.join(".git/config")), Ok(None));
        let outside = dir.path().join("plain/x.txt");
        write(&outside, "x\n");
        assert_eq!(discover(&runner(), &outside), Ok(None));
    }

    #[test]
    fn a_missing_git_is_told_apart() {
        let mut missing = runner();
        missing.program = OsString::from("querion-no-such-git");
        assert_eq!(
            discover(&missing, &std::env::temp_dir().join("x")),
            Err(GitError::Missing)
        );
    }

    #[test]
    fn every_call_gets_the_read_only_environment() {
        let mut env = runner();
        env.program = OsString::from("env");
        let printed = env
            .run(&std::env::temp_dir(), &[] as &[&str], None, MAX_ANSWER)
            .unwrap_or_else(|err| panic!("{err:?}"));
        let printed = String::from_utf8_lossy(&printed);
        for (name, value) in querion_git::ENV {
            assert!(
                printed
                    .lines()
                    .any(|line| line == format!("{name}={value}")),
                "{name}"
            );
        }
        for name in querion_git::ENV_REMOVE {
            assert!(
                !printed
                    .lines()
                    .any(|line| line.starts_with(&format!("{name}="))),
                "{name}"
            );
        }
    }

    #[test]
    fn index_writes_may_take_the_lock() {
        let mut env = runner();
        env.program = OsString::from("env");
        let printed = env
            .write(&std::env::temp_dir(), &[] as &[&str], None)
            .unwrap_or_else(|err| panic!("{err:?}"));
        let printed = String::from_utf8_lossy(&printed);
        assert!(
            !printed
                .lines()
                .any(|line| line.starts_with("GIT_OPTIONAL_LOCKS="))
        );
        assert!(printed.lines().any(|line| line == "GIT_TERMINAL_PROMPT=0"));
        for name in querion_git::ENV_REMOVE {
            assert!(
                !printed
                    .lines()
                    .any(|line| line.starts_with(&format!("{name}=")))
            );
        }
    }

    #[test]
    fn a_hung_call_is_killed() {
        let mut hung = runner();
        hung.program = OsString::from("sh");
        hung.timeout = Duration::from_millis(300);
        let started = Instant::now();
        assert_eq!(
            hung.run(&std::env::temp_dir(), &["-c", "sleep 30"], None, MAX_ANSWER),
            Err(RunError::Other("git timed out".to_owned()))
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(hung.groups.pids(), Vec::<i32>::new());
    }

    #[test]
    fn a_large_stdin_and_stdout_do_not_block() {
        let mut cat = runner();
        cat.program = OsString::from("cat");
        let input = vec![b'x'; 4 * 1024 * 1024];
        let out = cat
            .run(
                &std::env::temp_dir(),
                &[] as &[&str],
                Some(input.clone()),
                MAX_ANSWER,
            )
            .unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(out, input);
    }

    #[derive(Debug)]
    enum Out {
        Git(GitDone),
        Watched(Changed<PathBuf>),
    }

    impl From<GitDone> for Out {
        fn from(done: GitDone) -> Self {
            Self::Git(done)
        }
    }

    impl From<Changed<PathBuf>> for Out {
        fn from(changed: Changed<PathBuf>) -> Self {
            Self::Watched(changed)
        }
    }

    struct Harness {
        git: Git,
        editor: Editor,
        workers: Workers<Out>,
        jobs: usize,
    }

    impl Harness {
        fn new() -> Self {
            let editor = Editor::with_builtin_commands();
            let wake: WakeFn = Arc::new(|| {});
            let git = Git::new(Groups::default());
            Self {
                git,
                editor,
                workers: Workers::new(1, wake).unwrap_or_else(|err| panic!("{err}")),
                jobs: 0,
            }
        }

        fn requests(&mut self) {
            for request in self.editor.take_requests() {
                if matches!(
                    request,
                    Request::GitRepo { .. }
                        | Request::GitForget { .. }
                        | Request::ProjectHead { .. }
                ) {
                    self.git.request(&self.workers, request);
                }
            }
        }

        /// Takes results until `done` holds; false after ten seconds.
        fn until(&mut self, done: impl Fn(&Editor) -> bool) -> bool {
            self.take_for(Duration::from_secs(10), done)
        }

        /// Takes results for `wait`.
        fn drain(&mut self, wait: Duration) {
            self.take_for(wait, |_| false);
        }

        fn take_for(&mut self, wait: Duration, done: impl Fn(&Editor) -> bool) -> bool {
            let deadline = Instant::now() + wait;
            loop {
                self.requests();
                if done(&self.editor) {
                    return true;
                }
                if Instant::now() > deadline {
                    return false;
                }
                for out in self.workers.take() {
                    self.jobs += 1;
                    match out {
                        Out::Git(done) => self.git.finished(&mut self.editor, &self.workers, done),
                        Out::Watched(changed) => {
                            let _ = self.git.watched(&mut self.editor, &self.workers, changed);
                        }
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
        }

        fn open(&mut self, path: &Path) -> DocumentId {
            let text = fs::read_to_string(path).unwrap_or_default();
            self.editor
                .open_document(Rope::from_str(&text), Some(path.to_path_buf()))
        }

        fn generation(&self, doc: DocumentId) -> u64 {
            self.editor
                .document(doc)
                .map_or(0, querion_editor::Document::git_base_generation)
        }

        fn texts(&self, doc: DocumentId) -> (Option<String>, Option<String>) {
            texts(
                self.editor
                    .document(doc)
                    .ok()
                    .and_then(|doc| doc.git_base()),
            )
        }
    }

    fn head(harness: &Harness, doc: DocumentId) -> Option<String> {
        harness.editor.git_head_label(doc)
    }

    #[test]
    fn the_branch_is_read() {
        let (_dir, root) = repo_dir("git-head");
        let mut harness = Harness::new();
        let doc = harness.open(&root.join("a.txt"));
        assert!(harness.until(|editor| editor.git_head_label(doc).is_some()));
        assert_eq!(head(&harness, doc), Some("main".to_owned()));
        git(&root, &["switch", "-q", "-c", "feature/x"]);
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        assert!(
            harness.until(|editor| { editor.git_head_label(doc).as_deref() == Some("feature/x") })
        );
        let short = git(&root, &["rev-parse", "--short=7", "HEAD"]);
        git(&root, &["switch", "-q", "--detach"]);
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        let detached = format!("({})", short.trim_end());
        assert!(
            harness.until(|editor| {
                editor.git_head_label(doc).as_deref() == Some(detached.as_str())
            })
        );
        git(&root, &["switch", "-q", "--orphan", "fresh"]);
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        assert!(
            harness
                .until(|editor| { editor.git_head_label(doc).as_deref() == Some("(no commits)") })
        );
    }

    fn project_head(editor: &Editor) -> Option<String> {
        editor.current_project()?.head.map(|head| head.label())
    }

    /// The dashboard shown over `root` as the project.
    fn dashboard_at(harness: &mut Harness, root: &Path) {
        harness
            .editor
            .set_directories(root.to_path_buf(), root.to_path_buf());
        harness.editor.show_dashboard();
    }

    #[test]
    fn the_projects_branch_is_read_for_the_dashboard() {
        let (_dir, root) = repo_dir("git-project-head");
        let mut harness = Harness::new();
        dashboard_at(&mut harness, &root);
        assert!(harness.until(|editor| project_head(editor).as_deref() == Some("main")));
        assert_eq!(
            harness.editor.project_repo().map(|repo| repo.root.clone()),
            Some(root.clone())
        );
        git(&root, &["switch", "-q", "-c", "feature/x"]);
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        assert!(harness.until(|editor| project_head(editor).as_deref() == Some("feature/x")));
        let short = git(&root, &["rev-parse", "--short=7", "HEAD"]);
        git(&root, &["switch", "-q", "--detach"]);
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        let detached = format!("({})", short.trim_end());
        assert!(harness.until(|editor| project_head(editor) == Some(detached.clone())));
        git(&root, &["switch", "-q", "--orphan", "fresh"]);
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        assert!(harness.until(|editor| project_head(editor).as_deref() == Some("(no commits)")));
    }

    #[test]
    fn a_project_outside_any_repository_has_no_branch() {
        let dir = TestDir::new("git-project-plain");
        let root = fs::canonicalize(dir.path()).unwrap_or_else(|err| panic!("{err}"));
        let mut harness = Harness::new();
        dashboard_at(&mut harness, &root);
        let jobs = harness.jobs;
        let deadline = Instant::now() + Duration::from_secs(10);
        while harness.jobs == jobs && Instant::now() < deadline {
            harness.drain(Duration::from_millis(20));
        }
        assert!(harness.jobs > jobs);
        assert!(harness.editor.current_project().is_some());
        assert_eq!(project_head(&harness.editor), None);
        assert_eq!(harness.editor.project_repo(), None);
        assert_eq!(harness.git.project_dir, None);
    }

    #[test]
    fn the_projects_repository_is_watched_while_a_dashboard_shows_it() {
        let (_dir, root) = repo_dir("git-project-watch");
        let mut harness = Harness::new();
        dashboard_at(&mut harness, &root);
        assert!(harness.until(|editor| project_head(editor).as_deref() == Some("main")));
        let git_dir = harness
            .editor
            .project_repo()
            .map(|repo| repo.git_dir.clone());
        assert!(git_dir.is_some());
        assert_eq!(harness.git.project_dir, git_dir);
        git(&root, &["switch", "-q", "-c", "other"]);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut read = false;
        while !read && Instant::now() < deadline {
            git(&root, &["commit", "--allow-empty", "-qm", "again"]);
            thread::sleep(watch::DEBOUNCE * 3);
            for out in harness.workers.take() {
                match out {
                    Out::Git(done) => {
                        harness
                            .git
                            .finished(&mut harness.editor, &harness.workers, done);
                    }
                    Out::Watched(changed) => {
                        let touched =
                            harness
                                .git
                                .watched(&mut harness.editor, &harness.workers, changed);
                        if touched.project {
                            harness.editor.refresh_project_head();
                            read = true;
                        }
                    }
                }
            }
        }
        assert!(read);
        assert!(harness.until(|editor| project_head(editor).as_deref() == Some("other")));
        harness.editor.close_dashboard();
        let repo = harness.editor.project_repo().cloned();
        harness.git.watch_project(&harness.workers, repo.as_ref());
        assert_eq!(harness.git.project_dir, None);
        let kept = git_dir.is_some_and(|git_dir| harness.git.kept(&git_dir));
        assert!(!kept);
        harness.editor.refresh_project_head();
        assert!(
            !harness
                .editor
                .take_requests()
                .iter()
                .any(|request| matches!(request, Request::ProjectHead { .. }))
        );
    }

    #[test]
    fn the_operation_and_unmerged_files_are_read() {
        let (_dir, root) = repo_dir("git-merge-state");
        git(&root, &["switch", "-qc", "feature"]);
        write(&root.join("a.txt"), "theirs\n");
        git(&root, &["commit", "-qam", "theirs"]);
        git(&root, &["switch", "-q", "main"]);
        write(&root.join("a.txt"), "ours\n");
        git(&root, &["commit", "-qam", "ours"]);
        let merged = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "merge",
                "feature",
            ])
            .current_dir(&root)
            .output()
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(!merged.status.success());
        write(&root.join("b.txt"), "<<<<<<< a\n=======\n>>>>>>> b\n");
        let mut harness = Harness::new();
        let doc = harness.open(&root.join("a.txt"));
        let other = harness.open(&root.join("b.txt"));
        assert!(harness.until(|editor| editor.git_conflicts(doc).len() == 1));
        assert_eq!(
            harness.editor.git_operation_label(doc).as_deref(),
            Some("MERGING")
        );
        let unmerged = harness
            .editor
            .document(doc)
            .ok()
            .and_then(|doc| doc.git_unmerged().map(Path::to_path_buf));
        assert_eq!(unmerged, Some(PathBuf::from("a.txt")));
        assert!(harness.until(|editor| editor.git_operation_label(other).is_some()));
        assert_eq!(harness.editor.git_conflicts(other).len(), 0);
        write(&root.join("a.txt"), "both\n");
        git(&root, &["add", "a.txt"]);
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        assert!(harness.until(|editor| {
            editor
                .document(doc)
                .is_ok_and(|doc| doc.git_unmerged().is_none())
        }));
        assert_eq!(harness.editor.git_conflicts(doc).len(), 0);
        assert!(harness.editor.git_operation_label(doc).is_some());
        git(&root, &["commit", "-qm", "merged"]);
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        assert!(harness.until(|editor| editor.git_operation_label(doc).is_none()));
    }

    #[test]
    fn opening_reads_the_base_and_focus_reads_it_again() {
        let (_dir, root) = repo_dir("git-harness");
        let mut harness = Harness::new();
        let doc = harness.open(&root.join("a.txt"));
        assert!(harness.until(|editor| {
            editor
                .document(doc)
                .is_ok_and(|doc| doc.git_base().is_some())
        }));
        assert_eq!(
            harness.texts(doc),
            (Some(own("one\ntwo\n")), Some(own("one\ntwo\n")))
        );
        write(&root.join("a.txt"), "three\n");
        git(&root, &["add", "a.txt"]);
        let before = harness.generation(doc);
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        assert!(harness.until(|editor| {
            editor
                .document(doc)
                .is_ok_and(|doc| doc.git_base_generation() > before)
        }));
        assert_eq!(
            harness.texts(doc),
            (Some(own("one\ntwo\n")), Some(own("three\n")))
        );
    }

    #[test]
    fn git_commands_outside_refresh_through_the_watcher() {
        let (_dir, root) = repo_dir("git-watched");
        let mut harness = Harness::new();
        let doc = harness.open(&root.join("a.txt"));
        assert!(harness.until(|editor| {
            editor
                .document(doc)
                .is_ok_and(|doc| doc.git_base().is_some())
        }));
        write(&root.join("a.txt"), "staged\n");
        git(&root, &["add", "a.txt"]);
        assert!(harness.until(|editor| {
            editor
                .document(doc)
                .ok()
                .and_then(|doc| {
                    doc.git_base()?
                        .index_text()
                        .map(|(text, _)| text.to_string())
                })
                .as_deref()
                == Some("staged\n")
        }));
        git(&root, &["commit", "-qm", "second"]);
        assert!(harness.until(|editor| {
            editor
                .document(doc)
                .ok()
                .and_then(|doc| doc.git_base()?.head_text().map(Rope::to_string))
                .as_deref()
                == Some("staged\n")
        }));
        git(&root, &["checkout", "-q", "HEAD~1", "--", "a.txt"]);
        assert!(harness.until(|editor| {
            editor
                .document(doc)
                .ok()
                .and_then(|doc| {
                    doc.git_base()?
                        .index_text()
                        .map(|(text, _)| text.to_string())
                })
                .as_deref()
                == Some("one\ntwo\n")
        }));
    }

    #[test]
    fn the_explorers_repository_is_watched_while_it_shows_it() {
        let (_dir, root) = repo_dir("git-watch-explorer");
        let mut harness = Harness::new();
        let repo = found(&root.join("a.txt"));
        harness.git.watch_explorer(&harness.workers, Some(&repo));
        assert_eq!(harness.git.explorer_dir.as_ref(), Some(&repo.git_dir));
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut touched = Touched::default();
        while !touched.explorer && Instant::now() < deadline {
            git(&root, &["commit", "--allow-empty", "-qm", "again"]);
            thread::sleep(watch::DEBOUNCE * 3);
            for out in harness.workers.take() {
                if let Out::Watched(changed) = out {
                    let now = harness
                        .git
                        .watched(&mut harness.editor, &harness.workers, changed);
                    touched.explorer |= now.explorer;
                    touched.log |= now.log;
                }
            }
        }
        assert!(touched.explorer);
        assert!(!touched.log);
        harness.git.watch_explorer(&harness.workers, None);
        assert_eq!(harness.git.explorer_dir, None);
        assert!(!harness.git.kept(&repo.git_dir));
    }

    #[test]
    fn closing_the_last_document_forgets_the_repository() {
        let (_dir, root) = repo_dir("git-forget");
        let mut harness = Harness::new();
        let doc = harness.open(&root.join("a.txt"));
        assert!(harness.until(|editor| {
            editor
                .document(doc)
                .is_ok_and(|doc| doc.git_base().is_some())
        }));
        assert_eq!(harness.git.repos.len(), 1);
        assert!(harness.editor.close_document(doc).is_ok());
        harness.requests();
        assert!(harness.git.repos.is_empty());
        assert!(harness.git.docs.is_empty());
    }

    #[test]
    fn a_missing_git_says_so_once_and_stops_asking() {
        let (_dir, root) = repo_dir("git-missing");
        let mut harness = Harness::new();
        harness.git.runner.program = OsString::from("querion-no-such-git");
        let doc = harness.open(&root.join("a.txt"));
        assert!(harness.until(|editor| editor.message() == Some(MISSING_MESSAGE)));
        assert!(harness.git.missing);
        harness.editor.set_message("other");
        let jobs = harness.jobs;
        harness.open(&root.join("a.txt"));
        harness
            .git
            .refresh_all(&mut harness.editor, &harness.workers);
        harness.drain(Duration::from_millis(300));
        assert_eq!(harness.jobs, jobs);
        assert_eq!(harness.editor.message(), Some("other"));
        let document = harness
            .editor
            .document(doc)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(document.git_base(), None);
    }

    fn changes(received: &mpsc::Receiver<Changed<u32>>) -> usize {
        let mut count = 0;
        while received.recv_timeout(watch::DEBOUNCE * 3).is_ok() {
            count += 1;
        }
        count
    }

    #[test]
    fn git_commands_change_the_watched_dirs() {
        let (_dir, root) = repo_dir("git-watch-spec");
        let repo = found(&root.join("a.txt"));
        let (watcher, received) = started();
        watcher.watch(1, spec(&repo));
        thread::sleep(Duration::from_millis(50));
        let steps: [&[&str]; 5] = [
            &["add", "a.txt"],
            &["commit", "-qm", "c", "--allow-empty"],
            &["checkout", "-qb", "feature"],
            &["update-ref", "refs/heads/deep/nested/x", "HEAD"],
            &["gc", "-q"],
        ];
        write(&root.join("a.txt"), "changed\n");
        for step in steps {
            git(&root, step);
            assert!(changes(&received) >= 1, "{step:?}");
        }
        git(&root, &["status"]);
        assert!(changes(&received) <= 1);
    }

    #[test]
    fn a_linked_worktree_hears_commits_through_the_common_dir() {
        let (_dir, root) = repo_dir("git-watch-linked");
        let linked = root.parent().unwrap_or(&root).join("linked");
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "side",
                linked.to_str().unwrap_or(""),
            ],
        );
        let repo = found(&linked.join("a.txt"));
        let (watcher, received) = started();
        watcher.watch(1, spec(&repo));
        thread::sleep(Duration::from_millis(50));
        git(&root, &["update-ref", "refs/heads/side", "HEAD"]);
        git(&root, &["commit", "-qm", "main moves", "--allow-empty"]);
        assert!(changes(&received) >= 1);
    }

    fn staged_diff(root: &Path) -> String {
        git(root, &["diff", "--cached", "--no-color", "-U0"])
            .lines()
            .filter(|line| {
                (line.starts_with('+') || line.starts_with('-'))
                    && !line.starts_with("+++")
                    && !line.starts_with("---")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn write_to(root: &Path, file: &str, write: &IndexWrite) -> Result<(), WriteError> {
        let path = root.join(file);
        let repo = found(&path);
        let base = base_of(&repo, &path).unwrap_or_else(|| panic!("no base"));
        write_index(&runner(), &repo, &path, &base, write)
    }

    fn blob(text: &str) -> IndexWrite {
        IndexWrite::Blob(text.as_bytes().to_vec())
    }

    #[test]
    fn staging_writes_the_text_given_and_unstaging_puts_head_back() {
        let (_dir, root) = repo_dir("git-stage");
        write(&root.join("a.txt"), "ONE\nTWO\n");
        assert_eq!(write_to(&root, "a.txt", &blob("ONE\ntwo\n")), Ok(()));
        assert_eq!(staged_diff(&root), "-one\n+ONE");
        assert_eq!(git(&root, &["diff", "--name-only"]), "a.txt\n");
        assert_eq!(write_to(&root, "a.txt", &blob("one\ntwo\n")), Ok(()));
        assert_eq!(staged_diff(&root), "");
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).ok().as_deref(),
            Some("ONE\nTWO\n")
        );
    }

    #[test]
    fn a_crlf_file_with_autocrlf_stages_lf() {
        let (_dir, root) = repo_dir("git-stage-crlf");
        git(&root, &["config", "core.autocrlf", "true"]);
        write(&root.join("a.txt"), "one\r\nTWO\r\n");
        assert_eq!(write_to(&root, "a.txt", &blob("one\r\nTWO\r\n")), Ok(()));
        assert_eq!(git(&root, &["cat-file", "-p", ":0:a.txt"]), "one\nTWO\n");
    }

    #[test]
    fn an_index_moved_since_the_base_is_left_alone() {
        let (_dir, root) = repo_dir("git-stage-moved");
        let path = root.join("a.txt");
        let repo = found(&path);
        let base = base_of(&repo, &path).unwrap_or_else(|| panic!("no base"));
        write(&path, "outside\n");
        git(&root, &["add", "a.txt"]);
        let result = write_index(&runner(), &repo, &path, &base, &blob("mine\n"));
        assert_eq!(result, Err(WriteError::Moved));
        assert_eq!(git(&root, &["cat-file", "-p", ":0:a.txt"]), "outside\n");
        assert_eq!(
            written_message(false, 1, &result),
            "index changed, try again"
        );
    }

    #[test]
    fn a_held_index_lock_gives_gits_message() {
        let (_dir, root) = repo_dir("git-stage-lock");
        write(&root.join(".git/index.lock"), "");
        let result = write_to(&root, "a.txt", &blob("x\n"));
        let Err(WriteError::Failed(GitError::Failed(line))) = &result else {
            panic!("{result:?}");
        };
        assert!(line.contains("index.lock"), "{line}");
        assert!(
            written_message(false, 1, &result).starts_with("cannot stage: fatal: Unable to create"),
            "{}",
            written_message(false, 1, &result)
        );
        assert_eq!(git(&root, &["cat-file", "-p", ":0:a.txt"]), "one\ntwo\n");
    }

    #[test]
    fn a_new_file_is_staged_and_removed_and_keeps_its_executable_bit() {
        let (_dir, root) = repo_dir("git-stage-new");
        let path = root.join("run.sh");
        write(&path, "#!/bin/sh\necho\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["add", "run.sh"]);
        git(&root, &["commit", "-qm", "script"]);
        git(&root, &["rm", "-q", "--cached", "run.sh"]);
        assert_eq!(write_to(&root, "run.sh", &blob("#!/bin/sh\n")), Ok(()));
        let entry = git(&root, &["ls-files", "-s", "run.sh"]);
        assert!(entry.starts_with("100755 "), "{entry}");
        let fresh = root.join("b.txt");
        write(&fresh, "b\n");
        git(&root, &["add", "b.txt"]);
        assert_eq!(write_to(&root, "b.txt", &IndexWrite::Remove), Ok(()));
        assert_eq!(git(&root, &["ls-files", "b.txt"]), "");
        assert!(fresh.exists());
        git(&root, &["add", "b.txt"]);
        assert_eq!(write_to(&root, "b.txt", &blob("b\nc\n")), Ok(()));
        let entry = git(&root, &["ls-files", "-s", "b.txt"]);
        assert!(entry.starts_with("100644 "), "{entry}");
    }

    #[test]
    fn a_conflicted_file_is_refused() {
        let (_dir, root) = repo_dir("git-stage-conflict");
        git(&root, &["checkout", "-qb", "side"]);
        write(&root.join("a.txt"), "side\n");
        git(&root, &["commit", "-qam", "side"]);
        git(&root, &["checkout", "-q", "main"]);
        write(&root.join("a.txt"), "main\n");
        git(&root, &["commit", "-qam", "main"]);
        let merge = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "merge",
                "-q",
                "side",
            ])
            .current_dir(&root)
            .output()
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(!merge.status.success());
        let path = root.join("a.txt");
        let repo = found(&path);
        let base = base_of(&repo, &path).unwrap_or_else(|| panic!("no base"));
        assert_eq!(base.index, None);
        let result = write_index(&runner(), &repo, &path, &base, &blob("x\n"));
        assert_eq!(result, Err(WriteError::Conflicted));
        assert_eq!(
            written_message(true, 1, &result),
            "cannot unstage a conflicted file"
        );
    }

    #[test]
    fn a_write_through_the_job_reads_the_base_and_says_so() {
        let (_dir, root) = repo_dir("git-stage-job");
        let path = root.join("a.txt");
        write(&path, "ONE\ntwo\n");
        let mut harness = Harness::new();
        let doc = harness.open(&path);
        assert!(harness.until(|editor| {
            editor
                .document(doc)
                .is_ok_and(|doc| doc.git_base().is_some())
        }));
        let base = harness
            .editor
            .document(doc)
            .ok()
            .and_then(|doc| doc.git_base().cloned())
            .unwrap_or_else(|| panic!("no base"));
        harness.git.request(
            &harness.workers,
            Request::GitWriteIndex {
                document: doc,
                path: path.clone(),
                base,
                write: blob("ONE\ntwo\n"),
                unstage: false,
                count: 1,
            },
        );
        assert!(harness.until(|editor| editor.message() == Some("staged 1 change")));
        assert_eq!(
            harness.texts(doc),
            (Some(own("one\ntwo\n")), Some(own("ONE\ntwo\n")))
        );
        assert!(harness.git.writes.is_empty());
    }

    #[test]
    fn lock_objects_and_logs_change_nothing() {
        assert!(ignored(Path::new("/r/.git/index.lock")));
        assert!(ignored(Path::new("/r/.git/objects")));
        assert!(ignored(Path::new("/r/.git/logs")));
        assert!(!ignored(Path::new("/r/.git/index")));
        assert!(!ignored(Path::new("/r/.git/HEAD")));
        assert!(!ignored(Path::new("/r/.git/refs/heads/lock")));
    }
}
