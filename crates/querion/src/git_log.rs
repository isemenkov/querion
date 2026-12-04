//! The git log's jobs: a load reading `git log` in batches, laid out
//! into the load's graph and sent as asked for; the refs; one commit's
//! details, its changed files and the text of one of them.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};

use log::{debug, warn};
use querion_editor::{
    CommitFile, CommitText, Editor, LOG_BATCH, LogBatch, LogRow, LogStart, ObjectId, RefsFor,
    RefsState, Repo, Request, SharedGraph,
};
use querion_git::{
    ChangedFile, Commit, Details, HEAD_ARGS, HEAD_CHAIN_ARGS, IdReader, LogReader, Order,
    REFS_ARGS, Scope, log_args, parse_head, parse_ref_list, parse_show, show_args,
};

use crate::activity::{Guard, Loader};
use crate::git::{GitError, RunError, Runner, discover, discover_in, kill, message};
use crate::git_commit_files::{read_commit_file, read_commit_files};
use crate::workers::{Spawner, Workers};

/// Refs and commit details past this are not read.
const MAX_ANSWER: usize = 16 * 1024 * 1024;
const READ_CHUNK: usize = 64 * 1024;
const NOT_REPO: &str = "not a git repository";

/// A finished git log job.
#[derive(Debug)]
pub(crate) enum LogDone {
    Batch {
        load: u64,
        batch: LogBatch,
    },
    Failed {
        load: u64,
        message: String,
    },
    /// A load stopped or read to its end.
    Ended,
    Refs {
        load: u64,
        purpose: RefsFor,
        result: Result<RefsState, String>,
    },
    Details {
        load: u64,
        id: ObjectId,
        result: Result<Details, String>,
    },
    CommitFiles {
        seq: u64,
        result: Result<Vec<ChangedFile>, String>,
    },
    CommitFile {
        seq: u64,
        file: Box<CommitFile>,
        result: Result<CommitText, String>,
    },
}

/// The running load: where to ask for its next batch and how to stop it.
#[derive(Debug)]
struct Running {
    load: u64,
    more: SyncSender<()>,
    stop: Arc<AtomicBool>,
    /// The process group of its `git log`, 0 before it starts.
    pid: Arc<AtomicI32>,
}

impl Running {
    fn stop(self) {
        self.stop.store(true, Ordering::Release);
        let pid = self.pid.load(Ordering::Acquire);
        if pid > 0 {
            kill(pid);
        }
    }
}

/// The git log's side of the binary: at most one load runs.
#[derive(Debug)]
pub(crate) struct GitLogJobs {
    runner: Runner,
    running: Option<Running>,
    batch: usize,
    loader: Loader,
}

impl GitLogJobs {
    pub(crate) fn new(runner: Runner) -> Self {
        Self {
            runner,
            running: None,
            batch: LOG_BATCH,
            loader: Loader::default(),
        }
    }

    /// Shows what runs in `loader`.
    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.loader = loader;
    }

    #[cfg(test)]
    pub(crate) const fn with_batch(mut self, batch: usize) -> Self {
        self.batch = batch;
        self
    }

    fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            running.stop();
        }
    }

    /// The `GitLog…` requests; others are ignored.
    pub(crate) fn request<T>(&mut self, workers: &Workers<T>, request: Request)
    where
        T: From<LogDone> + Send + 'static,
    {
        let shown = matches!(
            request,
            Request::GitLogRefs { .. }
                | Request::GitLogShow { .. }
                | Request::GitCommitFiles { .. }
                | Request::GitCommitFile { .. }
        )
        .then(|| self.loader.of(&request))
        .flatten();
        match request {
            Request::GitLogLoad {
                load,
                start,
                order,
                scope,
                graph,
            } => self.load(workers, load, start, order, scope, graph),
            Request::GitLogMore { load } => {
                if let Some(running) = self.running.as_ref().filter(|r| r.load == load) {
                    running.more.try_send(()).ok();
                }
            }
            Request::GitLogStop { load } => {
                if self.running.as_ref().is_some_and(|r| r.load == load) {
                    self.stop();
                }
            }
            Request::GitLogRefs {
                load,
                repo,
                purpose,
            } => {
                let runner = self.runner.clone();
                let started = workers.blocking_held(
                    shown,
                    move || {
                        T::from(LogDone::Refs {
                            load,
                            purpose,
                            result: read_refs(&runner, &repo).map_err(|err| message(&err)),
                        })
                    },
                    move |message| {
                        T::from(LogDone::Refs {
                            load,
                            purpose,
                            result: Err(message),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            Request::GitLogShow { load, repo, id } => {
                let runner = self.runner.clone();
                let panicked = id.clone();
                let started = workers.blocking_held(
                    shown,
                    move || {
                        let result = read_details(&runner, &repo, &id);
                        T::from(LogDone::Details { load, id, result })
                    },
                    move |message| {
                        T::from(LogDone::Details {
                            load,
                            id: panicked,
                            result: Err(message),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            request @ (Request::GitCommitFiles { .. } | Request::GitCommitFile { .. }) => {
                self.read_commit(workers, shown, request);
            }
            _ => {}
        }
    }

    /// Reads the files of a commit, or the text of one, for the editor.
    fn read_commit<T>(&self, workers: &Workers<T>, shown: Option<Guard>, request: Request)
    where
        T: From<LogDone> + Send + 'static,
    {
        match request {
            Request::GitCommitFiles {
                seq,
                root,
                id,
                parent,
            } => {
                let runner = self.runner.clone();
                let started = workers.blocking_held(
                    shown,
                    move || {
                        let result = read_commit_files(&runner, &root, &id, parent.as_ref());
                        T::from(LogDone::CommitFiles { seq, result })
                    },
                    move |message| {
                        T::from(LogDone::CommitFiles {
                            seq,
                            result: Err(message),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            Request::GitCommitFile { seq, file } => {
                let runner = self.runner.clone();
                let panicked = file.clone();
                let started = workers.blocking_held(
                    shown,
                    move || {
                        let result = read_commit_file(&runner, &file);
                        T::from(LogDone::CommitFile { seq, file, result })
                    },
                    move |message| {
                        T::from(LogDone::CommitFile {
                            seq,
                            file: panicked,
                            result: Err(message),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            _ => {}
        }
    }

    /// Starts load `load`, stopping the one running.
    fn load<T>(
        &mut self,
        workers: &Workers<T>,
        load: u64,
        start: LogStart,
        order: Order,
        scope: Option<String>,
        graph: SharedGraph,
    ) where
        T: From<LogDone> + Send + 'static,
    {
        self.stop();
        let (more, asked) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let pid = Arc::new(AtomicI32::new(0));
        let job = LoadJob {
            load,
            start,
            order,
            scope,
            graph,
            batch: self.batch,
            asked,
            stop: Arc::clone(&stop),
            pid: Arc::clone(&pid),
        };
        let runner = self.runner.clone();
        let spawner = workers.spawner();
        let shown = self.loader.start("loading the log");
        let started = workers.blocking(
            move || T::from(job.run(&runner, &spawner, Some(shown))),
            move |message| {
                T::from(LogDone::Failed {
                    load,
                    message: format!("git log failed: {message}"),
                })
            },
        );
        match started {
            Ok(()) => {
                self.running = Some(Running {
                    load,
                    more,
                    stop,
                    pid,
                });
            }
            Err(message) => warn!("{message}"),
        }
    }

    /// Hands a finished job to the editor.
    pub(crate) fn finished(&mut self, editor: &mut Editor, done: LogDone) {
        match done {
            LogDone::Batch { load, batch } => {
                let done = batch.done;
                editor.git_log_batch(load, batch);
                if done && self.running.as_ref().is_some_and(|r| r.load == load) {
                    self.running = None;
                }
            }
            LogDone::Failed { load, message } => {
                if self.running.as_ref().is_some_and(|r| r.load == load) {
                    self.running = None;
                }
                editor.git_log_failed(load, &message);
            }
            LogDone::Ended => {}
            LogDone::Refs {
                load,
                purpose,
                result,
            } => {
                editor.git_log_refs(load, purpose, result);
            }
            LogDone::Details { load, id, result } => {
                editor.git_log_details(load, &id, result);
            }
            LogDone::CommitFiles { seq, result } => {
                editor.git_commit_files(seq, result);
            }
            LogDone::CommitFile { seq, file, result } => {
                editor.git_commit_file(seq, &file, result);
            }
        }
    }
}

/// The refs and `HEAD` of `repo`.
fn read_refs(runner: &Runner, repo: &Repo) -> Result<RefsState, GitError> {
    let out = runner.run(&repo.root, REFS_ARGS, None, MAX_ANSWER)?;
    let refs = parse_ref_list(&out);
    let head = match runner.run(&repo.root, HEAD_ARGS, None, MAX_ANSWER) {
        Ok(out) => parse_head(&out),
        Err(RunError::Failed(_)) => None,
        Err(err) => return Err(err.into()),
    };
    Ok(RefsState { refs, head })
}

fn read_details(runner: &Runner, repo: &Repo, id: &ObjectId) -> Result<Details, String> {
    let out = runner
        .run(&repo.root, &show_args(id), None, MAX_ANSWER)
        .map_err(|err| format!("git show failed: {}", message(&err.into())))?;
    parse_show(&out).ok_or_else(|| "git show gave unreadable output".to_owned())
}

fn failure(err: &GitError) -> String {
    match err {
        GitError::Missing | GitError::Dubious(_) => message(err),
        GitError::Failed(line) => format!("git log failed: {line}"),
    }
}

struct LoadJob {
    load: u64,
    start: LogStart,
    order: Order,
    scope: Option<String>,
    graph: SharedGraph,
    batch: usize,
    asked: Receiver<()>,
    stop: Arc<AtomicBool>,
    pid: Arc<AtomicI32>,
}

impl LoadJob {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn failed(&self, message: String) -> LogDone {
        LogDone::Failed {
            load: self.load,
            message,
        }
    }

    fn repo(&self, runner: &Runner) -> Result<Repo, String> {
        match &self.start {
            LogStart::Repo(repo) => Ok(repo.clone()),
            LogStart::Discover { path, dir } => {
                let found = match path {
                    Some(path) => discover(runner, path).map_err(|err| failure(&err))?,
                    None => None,
                };
                match found {
                    Some(repo) => Ok(repo),
                    None => discover_in(runner, dir)
                        .map_err(|err| failure(&err))?
                        .ok_or_else(|| NOT_REPO.to_owned()),
                }
            }
        }
    }

    /// The first-parent chain the layout keeps in lane 0: `HEAD` alone
    /// for every ref, which the log shows before its parents; the whole
    /// chain for one ref, whose log may not show `HEAD`.
    fn chain(
        &self,
        runner: &Runner,
        root: &Path,
        head: Option<&ObjectId>,
    ) -> Result<Vec<ObjectId>, String> {
        let Some(head) = head else {
            return Ok(Vec::new());
        };
        if self.scope.is_none() {
            return Ok(vec![head.clone()]);
        }
        let mut stream = runner
            .stream(root, HEAD_CHAIN_ARGS)
            .map_err(|err| failure(&err.into()))?;
        let mut reader = IdReader::new();
        let mut ids = Vec::new();
        let mut buf = vec![0; READ_CHUNK];
        loop {
            if self.stopped() {
                return Ok(ids);
            }
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => ids.extend(reader.feed(&buf[..n])),
                Err(err) => return Err(format!("git log failed: {err}")),
            }
        }
        ids.extend(reader.finish());
        stream.finish().map_err(|err| failure(&err.into()))?;
        Ok(ids)
    }

    /// Reads and sends the log; `shown` ends with the first batch.
    fn run<T>(self, runner: &Runner, spawner: &Spawner<T>, mut shown: Option<Guard>) -> LogDone
    where
        T: From<LogDone> + Send + 'static,
    {
        let repo = match self.repo(runner) {
            Ok(repo) => repo,
            Err(message) => return self.failed(message),
        };
        let refs = match read_refs(runner, &repo) {
            Ok(refs) => refs,
            Err(err) => return self.failed(failure(&err)),
        };
        let chain = match self.chain(runner, &repo.root, refs.head.as_ref()) {
            Ok(chain) => chain,
            Err(message) => return self.failed(message),
        };
        self.graph.lock().extend_head_chain(chain);
        let scope = match &self.scope {
            Some(name) => Scope::Ref(name),
            None => Scope::All,
        };
        let mut stream = match runner.stream(&repo.root, &log_args(self.order, scope)) {
            Ok(stream) => stream,
            Err(err) => return self.failed(failure(&err.into())),
        };
        self.pid.store(stream.pid(), Ordering::Release);
        if self.stopped() {
            return LogDone::Ended;
        }
        let mut first = Some((repo, refs));
        let mut reader = LogReader::new();
        let mut read: Vec<Commit> = Vec::new();
        let mut waiting: VecDeque<Commit> = VecDeque::new();
        let mut buf = vec![0; READ_CHUNK];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => read.extend(reader.feed(&buf[..n])),
                Err(err) => {
                    debug!("git log stopped: {err}");
                    break;
                }
            }
            if self.stopped() {
                return LogDone::Ended;
            }
            while read.len() >= self.batch {
                let rest = read.split_off(self.batch);
                let commits = std::mem::replace(&mut read, rest);
                let rows = self.lay(&commits, &mut waiting, false);
                let (repo, refs) = first.take().unzip();
                spawner.deliver(T::from(LogDone::Batch {
                    load: self.load,
                    batch: LogBatch {
                        repo,
                        refs,
                        rows,
                        done: false,
                    },
                }));
                drop(shown.take());
                if self.asked.recv().is_err() || self.stopped() {
                    return LogDone::Ended;
                }
            }
        }
        if self.stopped() {
            return LogDone::Ended;
        }
        read.extend(reader.finish());
        if reader.skipped() > 0 {
            warn!("git log: {} records could not be read", reader.skipped());
        }
        if let Err(err) = stream.finish() {
            let err: GitError = err.into();
            if first.is_some() {
                return self.failed(failure(&err));
            }
            warn!("{}", failure(&err));
        }
        let rows = self.lay(&read, &mut waiting, true);
        let (repo, refs) = first.take().unzip();
        LogDone::Batch {
            load: self.load,
            batch: LogBatch {
                repo,
                refs,
                rows,
                done: true,
            },
        }
    }

    /// Lays `commits` out; the rows the layout gives final go out with
    /// the commits waiting for them, all of them with `last`.
    fn lay(&self, commits: &[Commit], waiting: &mut VecDeque<Commit>, last: bool) -> Vec<LogRow> {
        waiting.extend(commits.iter().cloned());
        let rows = {
            let mut graph = self.graph.lock();
            let mut rows = graph.push(commits);
            if last {
                rows.extend(graph.finish());
            }
            rows
        };
        rows.into_iter()
            .filter_map(|graph| {
                let commit = waiting.pop_front()?;
                Some(LogRow { commit, graph })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    use querion_editor::{Invocation, LOG_NAME, PickerKind};

    use super::*;
    use crate::activity::tests::Recorder;
    use crate::lsp::Groups;
    use crate::test_dir::TestDir;
    use crate::workers::WakeFn;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "init.defaultBranch=main",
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

    /// A repository at `<dir>/r` with `commits` commits on `main` and a
    /// branch `side` off the first.
    fn repo_dir(name: &str, commits: usize) -> (TestDir, PathBuf) {
        let dir = TestDir::new(name);
        let root = fs::canonicalize(dir.path())
            .unwrap_or_else(|err| panic!("{err}"))
            .join("r");
        fs::create_dir_all(&root).unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["init", "-q"]);
        for n in 0..commits {
            git(
                &root,
                &["commit", "-q", "--allow-empty", "-m", &format!("c{n}")],
            );
            if n == 0 {
                git(&root, &["branch", "side"]);
            }
        }
        (dir, root)
    }

    struct Harness {
        jobs: GitLogJobs,
        editor: Editor,
        workers: Workers<LogDone>,
    }

    impl Harness {
        fn new(root: &Path, batch: usize) -> Self {
            let mut editor = Editor::with_builtin_commands();
            editor.set_directories(root.to_path_buf(), root.to_path_buf());
            let wake: WakeFn = Arc::new(|| {});
            Self {
                jobs: GitLogJobs::new(Runner::new(Groups::default())).with_batch(batch),
                editor,
                workers: Workers::new(1, wake).unwrap_or_else(|err| panic!("{err}")),
            }
        }

        fn run(&mut self, command: &str) {
            self.editor
                .run(command, Invocation::new(Instant::now()))
                .unwrap_or_else(|err| panic!("{command}: {err}"));
        }

        fn until(&mut self, done: impl Fn(&Editor) -> bool) -> bool {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                for request in self.editor.take_requests() {
                    self.jobs.request(&self.workers, request);
                }
                if done(&self.editor) {
                    return true;
                }
                if Instant::now() > deadline {
                    return false;
                }
                for out in self.workers.take() {
                    self.jobs.finished(&mut self.editor, out);
                }
                thread::sleep(Duration::from_millis(10));
            }
        }

        fn lines(&self) -> usize {
            self.editor
                .git_log_document()
                .and_then(|doc| self.editor.document(doc).ok())
                .map_or(0, |doc| doc.text().len_lines())
        }
    }

    #[test]
    fn the_log_loads_in_batches_as_the_view_nears_the_end() {
        let (_dir, root) = repo_dir("git-log-batches", 7);
        let mut harness = Harness::new(&root, 2);
        harness.run("git_log");
        assert!(harness.until(|editor| editor.git_log_document().is_some()));
        let doc = harness
            .editor
            .git_log_document()
            .unwrap_or_else(|| panic!());
        assert_eq!(harness.editor.focused_view().document(), doc);
        let document = harness
            .editor
            .document(doc)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(document.name(), LOG_NAME);
        assert!(document.read_only().is_some());
        assert!(
            harness.until(|editor| { editor.git_log_view(doc).is_some_and(|log| log.len() == 7) })
        );
        assert_eq!(harness.lines(), 7);
        let first = harness
            .editor
            .git_log_view(doc)
            .and_then(|log| log.commit(0).cloned());
        assert_eq!(first.map(|c| c.subject), Some("c6".to_owned()));
    }

    #[test]
    fn a_new_commit_reloads_on_refresh_and_a_filter_shows_one_branch() {
        let (_dir, root) = repo_dir("git-log-refresh", 3);
        let mut harness = Harness::new(&root, 2_000);
        harness.run("git_log");
        assert!(harness.until(|editor| editor.git_log_document().is_some()));
        assert!(harness.until(|editor| {
            editor
                .git_log_document()
                .and_then(|doc| editor.git_log_view(doc))
                .is_some_and(|log| log.len() == 3)
        }));
        git(&root, &["commit", "-q", "--allow-empty", "-m", "new"]);
        harness.run("git_log_refresh");
        let wait = |editor: &Editor| {
            editor
                .git_log_document()
                .and_then(|doc| editor.git_log_view(doc))
                .is_some_and(|log| log.len() == 4)
        };
        assert!(harness.until(wait));
        harness.run("git_log_filter");
        assert!(harness.until(|editor| {
            editor
                .picker()
                .is_some_and(|picker| !picker.walking() && picker.len() == 3)
        }));
        assert_eq!(
            harness.editor.picker().map(|p| p.kind().clone()),
            Some(PickerKind::Refs {
                mode: querion_editor::RefsMode::Filter
            })
        );
        for key in ["down", "down", "ret"] {
            let key = querion_config::Key::parse(key).unwrap_or_else(|err| panic!("{err}"));
            let press = querion_editor::KeyPress::new(key);
            harness
                .editor
                .key(&press, Instant::now())
                .unwrap_or_else(|err| panic!("{err}"));
        }
        assert!(harness.until(|editor| {
            editor
                .git_log_document()
                .and_then(|doc| editor.git_log_view(doc))
                .is_some_and(|log| log.len() == 1)
        }));
        let doc = harness
            .editor
            .git_log_document()
            .unwrap_or_else(|| panic!());
        assert_eq!(
            harness
                .editor
                .document(doc)
                .map(querion_editor::Document::name)
                .ok(),
            Some(format!("{LOG_NAME}: side"))
        );
    }

    #[test]
    fn outside_a_repository_the_log_says_so() {
        let dir = TestDir::new("git-log-none");
        let root = fs::canonicalize(dir.path()).unwrap_or_else(|err| panic!("{err}"));
        let mut harness = Harness::new(&root, 2);
        harness.run("git_log");
        assert!(harness.until(|editor| editor.message() == Some(NOT_REPO)));
        assert_eq!(harness.editor.git_log_document(), None);
    }

    #[test]
    fn a_load_shows_until_its_first_batch_not_while_held() {
        let (_dir, root) = repo_dir("git-log-shown", 5);
        let (loader, recorder) = Recorder::new();
        let mut harness = Harness::new(&root, 2);
        harness.jobs.set_loader(loader);
        harness.run("git_log");
        for request in harness.editor.take_requests() {
            harness.jobs.request(&harness.workers, request);
        }
        assert_eq!(recorder.said(), ["loading the log"]);
        let ended = recorder.clone();
        assert!(harness.until(move |_| ended.running().is_empty()));
        assert!(
            harness.jobs.running.is_some(),
            "the load waits to be asked for more"
        );
    }
}
