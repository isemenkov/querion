//! Push, pull and fetch jobs: one per repository at a time, git's
//! stderr read as it comes for progress, and Querion as git's and ssh's
//! askpass program while they run.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use log::warn;
use querion_editor::{Answer, Editor, Request, StatusAt, SyncOutcome};
use querion_git::{SyncCommand, SyncOutput, Upstream};
use rustix::process::Uid;

use crate::activity::{Handle, Loader};
use crate::askpass::{self, Server};
use crate::git::{GitError, MAX_ANSWER, Runner, kill, message};
use crate::git_commit::read_or_none;
use crate::git_status::repo_at;
use crate::workers::Workers;

/// Progress shown at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// What a sync job tells the editor.
#[derive(Debug)]
pub(crate) enum SyncDone {
    Progress {
        job: u64,
        command: SyncCommand,
        text: String,
    },
    Ask {
        job: u64,
        ask: u64,
        prompt: String,
        reply: Sender<Option<Answer>>,
    },
    Finished {
        job: u64,
        outcome: SyncOutcome,
    },
}

/// A running job: its git's process group once started, and whether it
/// was cancelled.
#[derive(Debug, Default)]
struct Live {
    pid: Option<i32>,
    cancelled: bool,
}

/// Hands a job's progress and questions to the main thread.
type Deliver = Arc<dyn Fn(SyncDone) + Send + std::marker::Sync>;
type LiveJobs = Arc<Mutex<BTreeMap<u64, Live>>>;
/// The repositories a sync runs in, by root.
pub(crate) type BusyRoots = Arc<Mutex<BTreeMap<PathBuf, SyncCommand>>>;

/// What every job shares.
#[derive(Debug, Clone)]
struct Shared {
    runner: Runner,
    /// The program git and ssh run to ask; none, nothing is asked.
    askpass: Option<PathBuf>,
    /// Where the sockets go.
    sockets: Option<PathBuf>,
    uid: Uid,
    live: LiveJobs,
    busy: BusyRoots,
}

#[derive(Debug)]
pub(crate) struct SyncJobs {
    shared: Shared,
    /// The questions waiting for an answer, by id, with their job.
    replies: BTreeMap<u64, (u64, Sender<Option<Answer>>)>,
    /// What says how far each job is.
    says: BTreeMap<u64, Handle>,
    loader: Loader,
}

impl SyncJobs {
    /// Jobs running `git` through `runner`, `askpass` as the program asked
    /// for credentials, sockets in `sockets`.
    pub(crate) fn new(runner: Runner, askpass: Option<PathBuf>, sockets: Option<PathBuf>) -> Self {
        Self {
            shared: Shared {
                runner,
                askpass,
                sockets,
                uid: rustix::process::getuid(),
                live: LiveJobs::default(),
                busy: BusyRoots::default(),
            },
            replies: BTreeMap::new(),
            says: BTreeMap::new(),
            loader: Loader::default(),
        }
    }

    /// Shows what runs in `loader`.
    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.loader = loader;
    }

    /// The repositories a sync runs in.
    pub(crate) fn busy(&self) -> BusyRoots {
        Arc::clone(&self.shared.busy)
    }

    /// `GitSync`, `GitSyncAnswer` and `GitSyncCancel`; others are
    /// ignored.
    pub(crate) fn request<T>(&mut self, workers: &Workers<T>, request: Request)
    where
        T: From<SyncDone> + Send + 'static,
    {
        let shown = self.loader.of(&request);
        match request {
            Request::GitSync {
                job,
                command,
                at,
                remote,
                modified,
            } => {
                lock(&self.shared.live).insert(job, Live::default());
                let shared = self.shared.clone();
                let spawner = workers.spawner();
                let sync = Sync {
                    job,
                    command,
                    at,
                    remote,
                    modified,
                };
                if let Some(shown) = &shown {
                    self.says.insert(job, shown.handle());
                }
                let started = workers.blocking_held(
                    shown,
                    move || {
                        let deliver: Deliver = Arc::new(move |done| spawner.deliver(T::from(done)));
                        let outcome = sync.run(&shared, &deliver);
                        lock(&shared.live).remove(&job);
                        T::from(SyncDone::Finished { job, outcome })
                    },
                    move |why| {
                        T::from(SyncDone::Finished {
                            job,
                            outcome: SyncOutcome::Failed(why),
                        })
                    },
                );
                if let Err(why) = started {
                    warn!("{why}");
                    lock(&self.shared.live).remove(&job);
                    self.says.remove(&job);
                }
            }
            Request::GitSyncAnswer { ask, answer } => {
                if let Some((_, reply)) = self.replies.remove(&ask) {
                    reply.send(answer).ok();
                }
            }
            Request::GitSyncCancel { jobs } => cancel(&self.shared.live, &jobs),
            _ => {}
        }
    }

    /// Hands `done` to the editor; true when a job finished, which may
    /// have moved refs, `HEAD` and the files.
    pub(crate) fn finished(&mut self, editor: &mut Editor, done: SyncDone) -> bool {
        match done {
            SyncDone::Progress { job, command, text } => {
                if let Some(says) = self.says.get(&job) {
                    says.progress(format!("git {}: {text}", command.name()));
                }
                false
            }
            SyncDone::Ask {
                job,
                ask,
                prompt,
                reply,
            } => {
                self.replies.insert(ask, (job, reply));
                editor.git_sync_ask(job, ask, prompt);
                false
            }
            SyncDone::Finished { job, outcome } => {
                self.replies.retain(|_, (of, _)| *of != job);
                self.says.remove(&job);
                editor.git_sync_done(job, outcome);
                true
            }
        }
    }
}

/// Marks `jobs` cancelled and kills the process group of each running
/// git.
fn cancel(live: &LiveJobs, jobs: &[u64]) {
    let mut live = lock(live);
    for job in jobs {
        if let Some(live) = live.get_mut(job) {
            live.cancelled = true;
            if let Some(pid) = live.pid {
                kill(pid);
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One push, pull or fetch.
#[derive(Debug)]
struct Sync {
    job: u64,
    command: SyncCommand,
    at: StatusAt,
    remote: Option<String>,
    modified: Vec<PathBuf>,
}

/// Holds a repository busy while its sync runs.
struct BusyGuard {
    busy: BusyRoots,
    root: PathBuf,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        lock(&self.busy).remove(&self.root);
    }
}

/// Where a job's git runs and whom it tells.
#[derive(Clone, Copy)]
struct Place<'a> {
    shared: &'a Shared,
    root: &'a Path,
    deliver: &'a Deliver,
}

/// How a git run ended other than with success.
enum Ended {
    Cancelled,
    Failed(SyncOutput),
    Error(String),
}

impl Sync {
    fn run(&self, shared: &Shared, deliver: &Deliver) -> SyncOutcome {
        match self.outcome(shared, deliver) {
            Ok(outcome) => outcome,
            Err(err) => SyncOutcome::Failed(message(&err)),
        }
    }

    fn outcome(&self, shared: &Shared, deliver: &Deliver) -> Result<SyncOutcome, GitError> {
        let runner = &shared.runner;
        let Some(repo) = repo_at(runner, &self.at)? else {
            return Ok(SyncOutcome::NotRepo);
        };
        let root = repo.root.clone();
        let _guard = {
            let mut busy = lock(&shared.busy);
            if let Some(&running) = busy.get(&root) {
                return Ok(SyncOutcome::Busy(running));
            }
            busy.insert(root.clone(), self.command);
            BusyGuard {
                busy: Arc::clone(&shared.busy),
                root: root.clone(),
            }
        };
        if self.command == SyncCommand::Pull
            && self.modified.iter().any(|path| path.starts_with(&root))
        {
            return Ok(SyncOutcome::Unsaved);
        }
        let branch = read_or_none(runner, &root, querion_git::BRANCH_ARGS)?
            .map(|out| String::from_utf8_lossy(&out).trim_end().to_owned())
            .filter(|branch| !branch.is_empty());
        let upstream = match &branch {
            Some(branch) => {
                let out = runner.run(&root, querion_git::UPSTREAM_ARGS, None, MAX_ANSWER)?;
                querion_git::parse_upstream(&out, branch)
            }
            None => None,
        };
        let at = Place {
            shared,
            root: &root,
            deliver,
        };
        match self.command {
            SyncCommand::Fetch => Ok(self.fetch(&at, upstream.as_ref())),
            SyncCommand::Pull => self.pull(&at, branch, upstream),
            SyncCommand::Push => self.push(&at, branch, upstream),
        }
    }

    fn fetch(&self, at: &Place<'_>, upstream: Option<&Upstream>) -> SyncOutcome {
        let remote = upstream
            .map(|up| up.remote.as_str())
            .filter(|remote| !remote.is_empty());
        match self.git(at, &querion_git::fetch_args(remote)) {
            Ok(_) => SyncOutcome::Fetched,
            Err(ended) => Self::ended(ended, |_| None),
        }
    }

    fn pull(
        &self,
        at: &Place<'_>,
        branch: Option<String>,
        upstream: Option<Upstream>,
    ) -> Result<SyncOutcome, GitError> {
        let Some(branch) = branch else {
            return Ok(SyncOutcome::Detached);
        };
        let Some(upstream) = upstream else {
            return Ok(SyncOutcome::NoUpstream(branch));
        };
        let runner = &at.shared.runner;
        let before = head(runner, at.root)?;
        let args: Vec<String> = querion_git::PULL_ARGS
            .iter()
            .map(|&arg| arg.to_owned())
            .collect();
        if let Err(ended) = self.git(at, &args) {
            return Ok(Self::ended(ended, |output| {
                output
                    .diverged()
                    .then(|| SyncOutcome::Diverged(upstream.name.clone()))
            }));
        }
        let after = head(runner, at.root)?;
        Ok(SyncOutcome::Pulled(pulled(
            runner,
            at.root,
            before.as_deref(),
            after.as_deref(),
        )))
    }

    fn push(
        &self,
        at: &Place<'_>,
        branch: Option<String>,
        upstream: Option<Upstream>,
    ) -> Result<SyncOutcome, GitError> {
        let Some(branch) = branch else {
            return Ok(SyncOutcome::Detached);
        };
        let (args, to) = match (&self.remote, upstream) {
            (Some(remote), _) => (
                querion_git::push_args(Some((remote, &branch))),
                format!("{remote}/{branch}"),
            ),
            (None, Some(Upstream { name, .. })) => (querion_git::push_args(None), name),
            (None, None) => {
                let remotes = read_or_none(&at.shared.runner, at.root, querion_git::REMOTES_ARGS)?
                    .map_or_default(|out| querion_git::parse_remotes(&out));
                match remotes.as_slice() {
                    [] => return Ok(SyncOutcome::NoRemote),
                    [remote] => (
                        querion_git::push_args(Some((&remote.name, &branch))),
                        format!("{}/{branch}", remote.name),
                    ),
                    _ => {
                        return Ok(SyncOutcome::Remotes {
                            root: at.root.to_path_buf(),
                            branch,
                            remotes,
                        });
                    }
                }
            }
        };
        Ok(match self.git(at, &args) {
            Ok(output) if output.up_to_date() => SyncOutcome::PushedNothing,
            Ok(_) => SyncOutcome::Pushed(to),
            Err(ended) => Self::ended(ended, |output| {
                output.rejected().then_some(SyncOutcome::Rejected)
            }),
        })
    }

    /// The outcome of a run that did not succeed: `known` names a
    /// failure it recognizes, else the first error line.
    fn ended(ended: Ended, known: impl Fn(&SyncOutput) -> Option<SyncOutcome>) -> SyncOutcome {
        match ended {
            Ended::Cancelled => SyncOutcome::Cancelled,
            Ended::Error(why) => SyncOutcome::Failed(why),
            Ended::Failed(output) => {
                known(&output).unwrap_or_else(|| SyncOutcome::Failed(output.error_line()))
            }
        }
    }

    /// Runs `git <args>` in `root` with askpass set, progress delivered.
    fn git(&self, at: &Place<'_>, args: &[String]) -> Result<SyncOutput, Ended> {
        let Place {
            shared,
            root,
            deliver,
        } = *at;
        let job = self.job;
        if lock(&shared.live)
            .get(&job)
            .is_none_or(|live| live.cancelled)
        {
            return Err(Ended::Cancelled);
        }
        let mut command = shared.runner.command(querion_git::SYNC_ENV, root, args);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let server = self.askpass(shared, &mut command, deliver);
        let mut child = command.spawn().map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => Ended::Error("git not found".to_owned()),
            _ => Ended::Error(format!("git failed to start: {err}")),
        })?;
        let pid = i32::try_from(child.id()).unwrap_or(i32::MAX);
        let groups = shared.runner.groups();
        groups.add(pid);
        {
            let mut live = lock(&shared.live);
            match live.get_mut(&job) {
                Some(live) if !live.cancelled => live.pid = Some(pid),
                _ => kill(pid),
            }
        }
        let mut output = SyncOutput::default();
        if let Some(mut stderr) = child.stderr.take() {
            let mut buf = [0; 4096];
            let mut shown: Option<Instant> = None;
            let mut newest: Option<String> = None;
            loop {
                match stderr.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Some(progress) = output.feed(&buf[..n]) {
                            newest = Some(progress);
                        }
                        let due = shown.is_none_or(|at| at.elapsed() >= PROGRESS_EVERY);
                        if due && let Some(text) = newest.take() {
                            shown = Some(Instant::now());
                            deliver(SyncDone::Progress {
                                job,
                                command: self.command,
                                text,
                            });
                        }
                    }
                }
            }
        }
        output.finish();
        let status = child.wait();
        kill(pid);
        groups.remove(pid);
        drop(server);
        let cancelled = lock(&shared.live).get_mut(&job).is_none_or(|live| {
            live.pid = None;
            live.cancelled
        });
        if cancelled {
            return Err(Ended::Cancelled);
        }
        match status {
            Ok(status) if status.success() => Ok(output),
            Ok(_) => {
                warn!(
                    "git {} failed in {}:\n{}",
                    self.command.name(),
                    root.display(),
                    output.lines().join("\n")
                );
                Err(Ended::Failed(output))
            }
            Err(err) => Err(Ended::Error(format!("git failed: {err}"))),
        }
    }

    /// Starts the job's askpass socket and points git and ssh at it;
    /// none when there is no program or no socket.
    fn askpass(
        &self,
        shared: &Shared,
        command: &mut std::process::Command,
        deliver: &Deliver,
    ) -> Option<Server> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let program = shared.askpass.as_ref()?;
        let dir = shared.sockets.as_ref()?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("askpass-{}-{n}", std::process::id()));
        let job = self.job;
        let asked = {
            let deliver = Arc::clone(deliver);
            move |prompt: String| {
                let (reply, answer) = mpsc::channel();
                let ask = NEXT.fetch_add(1, Ordering::Relaxed);
                deliver(SyncDone::Ask {
                    job,
                    ask,
                    prompt,
                    reply,
                });
                answer
            }
        };
        let server = match Server::start(path, shared.uid, asked) {
            Ok(server) => server,
            Err(err) => {
                warn!("no askpass socket, nothing can be asked: {err}");
                return None;
            }
        };
        command
            .env("GIT_ASKPASS", program)
            .env("SSH_ASKPASS", program)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(askpass::SOCKET_ENV, OsString::from(server.path()));
        Some(server)
    }
}

/// `HEAD`'s commit, none before the first.
fn head(runner: &Runner, root: &Path) -> Result<Option<String>, GitError> {
    Ok(read_or_none(runner, root, querion_git::HEAD_ARGS)?
        .map(|out| String::from_utf8_lossy(&out).trim_end().to_owned()))
}

/// The commits between `before` and `after`.
fn pulled(runner: &Runner, root: &Path, before: Option<&str>, after: Option<&str>) -> usize {
    let Some(after) = after else {
        return 0;
    };
    if before == Some(after) {
        return 0;
    }
    let args = match before {
        Some(before) => querion_git::count_args(before, after),
        None => vec![
            "rev-list".to_owned(),
            "--count".to_owned(),
            after.to_owned(),
        ],
    };
    runner
        .run(root, &args, None, MAX_ANSWER)
        .ok()
        .and_then(|out| String::from_utf8_lossy(&out).trim().parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;
    use std::thread;

    use super::*;
    use crate::activity::tests::Recorder;
    use crate::git::tests::{git, runner, write};
    use crate::test_dir::TestDir;

    /// A bare `origin` with one commit on `main`, and two clones of it
    /// tracking `origin/main`.
    struct Remotes {
        dir: TestDir,
        origin: PathBuf,
        mine: PathBuf,
        theirs: PathBuf,
    }

    fn remotes(name: &str) -> Remotes {
        let dir = TestDir::new(name);
        let base = fs::canonicalize(dir.path()).unwrap_or_else(|err| panic!("{err}"));
        let origin = base.join("origin.git");
        fs::create_dir_all(&origin).unwrap_or_else(|err| panic!("{err}"));
        git(&origin, &["init", "-q", "--bare"]);
        let seed = base.join("seed");
        fs::create_dir_all(&seed).unwrap_or_else(|err| panic!("{err}"));
        git(&seed, &["init", "-q"]);
        write(&seed.join("a.txt"), "one\n");
        git(&seed, &["add", "a.txt"]);
        git(&seed, &["commit", "-qm", "first"]);
        git(
            &seed,
            &["remote", "add", "origin", &origin.to_string_lossy()],
        );
        git(&seed, &["push", "-q", "-u", "origin", "main"]);
        let clone = |name: &str| {
            git(&base, &["clone", "-q", &origin.to_string_lossy(), name]);
            base.join(name)
        };
        let (mine, theirs) = (clone("mine"), clone("theirs"));
        Remotes {
            dir,
            origin,
            mine,
            theirs,
        }
    }

    fn commit(root: &Path, file: &str, text: &str) {
        write(&root.join(file), text);
        git(root, &["add", file]);
        git(root, &["commit", "-qm", file]);
    }

    fn shared(askpass: Option<PathBuf>, sockets: Option<PathBuf>) -> Shared {
        Shared {
            runner: runner().untimed(),
            askpass,
            sockets,
            uid: rustix::process::getuid(),
            live: LiveJobs::default(),
            busy: BusyRoots::default(),
        }
    }

    fn sync(command: SyncCommand, root: &Path) -> Sync {
        Sync {
            job: 1,
            command,
            at: StatusAt {
                path: None,
                dir: root.to_path_buf(),
            },
            remote: None,
            modified: Vec::new(),
        }
    }

    /// Runs `sync` as a job would, the progress and questions it told
    /// collected.
    fn run_in(shared: &Shared, sync: &Sync) -> (SyncOutcome, Vec<SyncDone>) {
        lock(&shared.live).insert(sync.job, Live::default());
        let told = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&told);
        let deliver: Deliver = Arc::new(move |done| lock(&into).push(done));
        let outcome = sync.run(shared, &deliver);
        lock(&shared.live).remove(&sync.job);
        let told = std::mem::take(&mut *lock(&told));
        (outcome, told)
    }

    fn run(sync: &Sync) -> SyncOutcome {
        run_in(&shared(None, None), sync).0
    }

    fn rev(root: &Path, name: &str) -> String {
        git(root, &["rev-parse", name]).trim_end().to_owned()
    }

    #[test]
    fn fetch_brings_the_remotes_commits() {
        let r = remotes("sync-fetch");
        commit(&r.theirs, "b.txt", "b\n");
        git(&r.theirs, &["push", "-q"]);
        assert_eq!(
            run(&sync(SyncCommand::Fetch, &r.mine)),
            SyncOutcome::Fetched
        );
        assert_eq!(rev(&r.mine, "origin/main"), rev(&r.theirs, "main"));
    }

    #[test]
    fn fetch_prunes_and_without_upstream_fetches_all() {
        let r = remotes("sync-fetch-all");
        git(&r.theirs, &["push", "-q", "origin", "main:gone"]);
        git(&r.mine, &["fetch", "-q"]);
        git(&r.theirs, &["push", "-q", "origin", ":gone"]);
        git(&r.mine, &["checkout", "-q", "--detach"]);
        assert_eq!(
            run(&sync(SyncCommand::Fetch, &r.mine)),
            SyncOutcome::Fetched
        );
        let refs = git(&r.mine, &["branch", "-r"]);
        assert!(!refs.contains("origin/gone"), "{refs}");
    }

    #[test]
    fn pull_fast_forwards_and_counts_the_commits() {
        let r = remotes("sync-pull");
        commit(&r.theirs, "b.txt", "b\n");
        commit(&r.theirs, "c.txt", "c\n");
        git(&r.theirs, &["push", "-q"]);
        assert_eq!(
            run(&sync(SyncCommand::Pull, &r.mine)),
            SyncOutcome::Pulled(2)
        );
        assert_eq!(rev(&r.mine, "HEAD"), rev(&r.theirs, "HEAD"));
        assert!(r.mine.join("c.txt").exists());
        assert_eq!(
            run(&sync(SyncCommand::Pull, &r.mine)),
            SyncOutcome::Pulled(0)
        );
    }

    #[test]
    fn a_diverged_pull_is_refused_without_merging() {
        let r = remotes("sync-diverged");
        commit(&r.theirs, "b.txt", "b\n");
        git(&r.theirs, &["push", "-q"]);
        commit(&r.mine, "c.txt", "c\n");
        git(&r.mine, &["config", "pull.rebase", "true"]);
        let before = rev(&r.mine, "HEAD");
        assert_eq!(
            run(&sync(SyncCommand::Pull, &r.mine)),
            SyncOutcome::Diverged("origin/main".to_owned())
        );
        assert_eq!(rev(&r.mine, "HEAD"), before);
    }

    #[test]
    fn an_unsaved_document_in_the_repository_refuses_a_pull() {
        let r = remotes("sync-unsaved");
        let mut pull = sync(SyncCommand::Pull, &r.mine);
        pull.modified = vec![r.theirs.join("a.txt")];
        assert_eq!(run(&pull), SyncOutcome::Pulled(0));
        pull.modified = vec![r.mine.join("a.txt")];
        assert_eq!(run(&pull), SyncOutcome::Unsaved);
    }

    #[test]
    fn pull_needs_a_branch_and_its_upstream() {
        let r = remotes("sync-pull-refused");
        git(&r.mine, &["checkout", "-q", "-b", "topic"]);
        assert_eq!(
            run(&sync(SyncCommand::Pull, &r.mine)),
            SyncOutcome::NoUpstream("topic".to_owned())
        );
        git(&r.mine, &["checkout", "-q", "--detach"]);
        assert_eq!(
            run(&sync(SyncCommand::Pull, &r.mine)),
            SyncOutcome::Detached
        );
        assert_eq!(
            run(&sync(SyncCommand::Push, &r.mine)),
            SyncOutcome::Detached
        );
    }

    #[test]
    fn push_sends_to_the_upstream_once() {
        let r = remotes("sync-push");
        commit(&r.mine, "b.txt", "b\n");
        let (outcome, told) = run_in(&shared(None, None), &sync(SyncCommand::Push, &r.mine));
        assert_eq!(outcome, SyncOutcome::Pushed("origin/main".to_owned()));
        assert!(
            told.iter()
                .all(|done| matches!(done, SyncDone::Progress { job: 1, .. })),
            "{told:?}"
        );
        assert_eq!(rev(&r.origin, "main"), rev(&r.mine, "HEAD"));
        assert_eq!(
            run(&sync(SyncCommand::Push, &r.mine)),
            SyncOutcome::PushedNothing
        );
    }

    #[test]
    fn a_push_behind_the_remote_is_rejected() {
        let r = remotes("sync-rejected");
        commit(&r.theirs, "b.txt", "b\n");
        git(&r.theirs, &["push", "-q"]);
        commit(&r.mine, "c.txt", "c\n");
        assert_eq!(
            run(&sync(SyncCommand::Push, &r.mine)),
            SyncOutcome::Rejected
        );
    }

    #[test]
    fn a_new_branch_goes_to_the_only_remote_or_asks_for_one() {
        let r = remotes("sync-new-branch");
        git(&r.mine, &["checkout", "-q", "-b", "topic"]);
        commit(&r.mine, "b.txt", "b\n");
        assert_eq!(
            run(&sync(SyncCommand::Push, &r.mine)),
            SyncOutcome::Pushed("origin/topic".to_owned())
        );
        assert_eq!(
            git(&r.mine, &["rev-parse", "--abbrev-ref", "topic@{upstream}"]).trim_end(),
            "origin/topic"
        );
        git(&r.mine, &["checkout", "-q", "-b", "other"]);
        git(
            &r.mine,
            &["remote", "add", "fork", &r.origin.to_string_lossy()],
        );
        match run(&sync(SyncCommand::Push, &r.mine)) {
            SyncOutcome::Remotes {
                root,
                branch,
                remotes,
            } => {
                assert_eq!(root, r.mine);
                assert_eq!(branch, "other");
                let names: Vec<&str> = remotes.iter().map(|remote| remote.name.as_str()).collect();
                assert_eq!(names, ["origin", "fork"]);
            }
            other => panic!("{other:?}"),
        }
        let mut chosen = sync(SyncCommand::Push, &r.mine);
        chosen.remote = Some("fork".to_owned());
        assert_eq!(run(&chosen), SyncOutcome::Pushed("fork/other".to_owned()));
        git(&r.mine, &["remote", "remove", "fork"]);
        git(&r.mine, &["remote", "remove", "origin"]);
        git(&r.mine, &["checkout", "-q", "-b", "last"]);
        assert_eq!(
            run(&sync(SyncCommand::Push, &r.mine)),
            SyncOutcome::NoRemote
        );
    }

    #[test]
    fn one_sync_runs_per_repository() {
        let r = remotes("sync-busy");
        let shared = shared(None, None);
        lock(&shared.busy).insert(r.mine.clone(), SyncCommand::Push);
        assert_eq!(
            run_in(&shared, &sync(SyncCommand::Fetch, &r.mine)).0,
            SyncOutcome::Busy(SyncCommand::Push)
        );
        assert_eq!(
            run_in(&shared, &sync(SyncCommand::Fetch, &r.theirs)).0,
            SyncOutcome::Fetched
        );
        let dir = TestDir::new("sync-no-repo");
        assert_eq!(
            run(&sync(SyncCommand::Fetch, dir.path())),
            SyncOutcome::NotRepo
        );
    }

    /// A loopback HTTP server: each request is answered `401` asking for
    /// basic credentials, or held open without an answer with `hang`.
    fn http(hang: bool) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|err| panic!("{err}"));
        let port = listener
            .local_addr()
            .unwrap_or_else(|err| panic!("{err}"))
            .port();
        let server = thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming().take(4) {
                let Ok(mut stream) = stream else {
                    return;
                };
                let mut buf = [0; 4096];
                if stream.read(&mut buf).is_err() {
                    return;
                }
                if hang {
                    held.push(stream);
                    continue;
                }
                stream
                    .write_all(
                        b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"t\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .ok();
            }
        });
        (format!("http://127.0.0.1:{port}/r.git"), server)
    }

    #[test]
    fn credentials_are_asked_of_the_askpass_program() {
        let r = remotes("sync-askpass");
        let (url, _server) = http(false);
        git(&r.mine, &["remote", "set-url", "origin", &url]);
        git(&r.mine, &["config", "credential.helper", ""]);
        let base = r.dir.path();
        let log = base.join("prompts.log");
        let script = base.join("askpass.sh");
        write(
            &script,
            &format!(
                "#!/bin/sh\nprintf '%s|%s\\n' \"$1\" \"${{QUERION_ASKPASS:+socket}}\" >> '{}'\necho answer\n",
                log.display()
            ),
        );
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
        let sockets = base.join("sockets");
        fs::create_dir_all(&sockets).unwrap_or_else(|err| panic!("{err}"));
        let shared = shared(Some(script), Some(sockets.clone()));
        let (outcome, _) = run_in(&shared, &sync(SyncCommand::Fetch, &r.mine));
        assert!(
            matches!(&outcome, SyncOutcome::Failed(line) if line.contains("Authentication failed")),
            "{outcome:?}"
        );
        let prompts = fs::read_to_string(&log).unwrap_or_else(|err| panic!("{err}"));
        let mut lines = prompts.lines();
        assert_eq!(
            lines.next(),
            Some(format!("Username for '{}': |socket", url.trim_end_matches("/r.git")).as_str())
        );
        assert!(
            lines
                .next()
                .is_some_and(|line| line.starts_with("Password for ")),
            "{prompts}"
        );
        assert_eq!(
            fs::read_dir(&sockets).map(Iterator::count).ok(),
            Some(0),
            "socket removed"
        );
    }

    #[test]
    fn cancel_kills_a_hanging_sync() {
        let r = remotes("sync-cancel");
        let (url, _server) = http(true);
        git(&r.mine, &["remote", "set-url", "origin", &url]);
        let shared = shared(None, None);
        let live = Arc::clone(&shared.live);
        let job = thread::spawn(move || run_in(&shared, &sync(SyncCommand::Fetch, &r.mine)).0);
        let started = Instant::now();
        while lock(&live).get(&1).is_none_or(|live| live.pid.is_none()) {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "git never started"
            );
            thread::sleep(Duration::from_millis(10));
        }
        cancel(&live, &[1]);
        assert_eq!(job.join().ok(), Some(SyncOutcome::Cancelled));
    }

    #[test]
    fn a_job_cancelled_before_git_starts_runs_none() {
        let r = remotes("sync-cancel-early");
        let shared = shared(None, None);
        let fetch = sync(SyncCommand::Fetch, &r.mine);
        lock(&shared.live).insert(
            1,
            Live {
                pid: None,
                cancelled: true,
            },
        );
        let deliver: Deliver = Arc::new(|_| {});
        assert_eq!(fetch.run(&shared, &deliver), SyncOutcome::Cancelled);
    }

    /// A fetch of `root` started as the app starts it, and what its
    /// loader says.
    fn started(root: &Path) -> (SyncJobs, Workers<SyncDone>, Editor, Recorder) {
        let (loader, recorder) = Recorder::new();
        let mut jobs = SyncJobs::new(runner().untimed(), None, None);
        jobs.set_loader(loader);
        let workers = Workers::new(1, Arc::new(|| {})).unwrap_or_else(|err| panic!("{err}"));
        let mut editor = Editor::with_builtin_commands();
        editor.set_directories(root.to_path_buf(), root.to_path_buf());
        editor
            .run("git_fetch", querion_editor::Invocation::new(Instant::now()))
            .unwrap_or_else(|err| panic!("{err}"));
        for request in editor.take_requests() {
            jobs.request(&workers, request);
        }
        (jobs, workers, editor, recorder)
    }

    fn until_ended(
        jobs: &mut SyncJobs,
        workers: &Workers<SyncDone>,
        editor: &mut Editor,
        recorder: &Recorder,
    ) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !recorder.running().is_empty() || editor.git_syncing() {
            assert!(Instant::now() < deadline, "{:?}", recorder.running());
            for done in workers.take() {
                jobs.finished(editor, done);
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_loader_shows_a_sync_and_its_progress_until_it_ends() {
        let r = remotes("sync-shown");
        let (mut jobs, workers, mut editor, recorder) = started(&r.mine);
        assert_eq!(recorder.running(), ["git fetch"]);
        let progress = |job| SyncDone::Progress {
            job,
            command: SyncCommand::Fetch,
            text: "receiving objects 45%".to_owned(),
        };
        jobs.finished(&mut editor, progress(1));
        jobs.finished(&mut editor, progress(2));
        assert_eq!(
            recorder.said(),
            ["git fetch", "git fetch: receiving objects 45%"]
        );
        assert_eq!(editor.message(), None, "keys have nothing to clear");
        until_ended(&mut jobs, &workers, &mut editor, &recorder);
        assert_eq!(editor.message(), Some("fetched"));
        let said = recorder.said().len();
        jobs.finished(&mut editor, progress(1));
        assert_eq!(recorder.said().len(), said, "late progress says nothing");
    }

    #[test]
    fn a_cancelled_sync_shows_no_more() {
        let r = remotes("sync-shown-cancel");
        let (url, _server) = http(true);
        git(&r.mine, &["remote", "set-url", "origin", &url]);
        let (mut jobs, workers, mut editor, recorder) = started(&r.mine);
        assert_eq!(recorder.running(), ["git fetch"]);
        editor
            .run(
                "git_cancel",
                querion_editor::Invocation::new(Instant::now()),
            )
            .unwrap_or_else(|err| panic!("{err}"));
        for request in editor.take_requests() {
            jobs.request(&workers, request);
        }
        until_ended(&mut jobs, &workers, &mut editor, &recorder);
        assert_eq!(editor.message(), Some("fetch cancelled"));
    }
}
