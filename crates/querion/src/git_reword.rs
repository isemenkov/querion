//! Reword jobs: writing the message document of a commit and giving
//! the commit its new message, `HEAD` by an amend, an older commit by
//! writing it and the commits after it again; one at a time, refused
//! while a sync runs in the repository.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use log::warn;
use querion_editor::{
    Editor, ObjectId, Repo, Request, Reword, RewordHead, RewordMessage, RewordOutcome,
    RewordRefusal,
};
use querion_git::{RawCommit, RewordTemplate};

use crate::activity::Loader;
use crate::git::{GitError, MAX_ANSWER, RunError, Runner, message, read_operation};
use crate::git_commit::read_or_none;
use crate::git_sync::BusyRoots;
use crate::workers::Workers;

/// Commits read by one call, so its answer stays far below `MAX_COMMITS`.
const CHUNK: usize = 256;
/// Commits past this many bytes are not read.
const MAX_COMMITS: usize = 64 * 1024 * 1024;
const BRANCHES: &str = "refs/heads/";

/// A finished reword job.
#[derive(Debug)]
pub(crate) enum RewordDone {
    Message {
        seq: u64,
        result: Result<RewordMessage, String>,
    },
    Reworded {
        file: PathBuf,
        outcome: RewordOutcome,
    },
}

#[derive(Debug)]
pub(crate) struct RewordJobs {
    runner: Runner,
    busy: BusyRoots,
    running: bool,
    /// Rewords asked for while one runs, by their file; one is dropped
    /// when the running one rewords with the same file.
    waiting: BTreeMap<PathBuf, Reword>,
    loader: Loader,
}

impl RewordJobs {
    /// Jobs running `git` through `runner`, refused while `busy` holds
    /// their repository.
    pub(crate) fn new(runner: Runner, busy: BusyRoots) -> Self {
        Self {
            runner,
            busy,
            running: false,
            waiting: BTreeMap::new(),
            loader: Loader::default(),
        }
    }

    /// Shows what runs in `loader`.
    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.loader = loader;
    }

    /// Whether a reword runs.
    pub(crate) const fn busy(&self) -> bool {
        self.running
    }

    /// `GitRewordMessage` and `GitReword`; others are ignored.
    pub(crate) fn request<T>(&mut self, workers: &Workers<T>, request: Request)
    where
        T: From<RewordDone> + Send + 'static,
    {
        match request {
            Request::GitRewordMessage { .. } => self.write(workers, request),
            Request::GitReword(reword) => {
                self.waiting.insert(reword.file.clone(), *reword);
                self.start(workers);
            }
            _ => {}
        }
    }

    fn write<T>(&self, workers: &Workers<T>, request: Request)
    where
        T: From<RewordDone> + Send + 'static,
    {
        let shown = self.loader.of(&request);
        let Request::GitRewordMessage {
            seq,
            repo,
            id,
            confirmed,
        } = request
        else {
            return;
        };
        let runner = self.runner.clone();
        let busy = self.busy.clone();
        let started = workers.blocking_held(
            shown,
            move || {
                let result =
                    write_message(&runner, &busy, repo, id, confirmed).map_err(|err| message(&err));
                T::from(RewordDone::Message { seq, result })
            },
            move |message| {
                T::from(RewordDone::Message {
                    seq,
                    result: Err(message),
                })
            },
        );
        if let Err(message) = started {
            warn!("{message}");
        }
    }

    fn start<T>(&mut self, workers: &Workers<T>)
    where
        T: From<RewordDone> + Send + 'static,
    {
        if self.running {
            return;
        }
        let Some((file, job)) = self.waiting.pop_first() else {
            return;
        };
        let runner = self.runner.clone();
        let busy = self.busy.clone();
        let panicked = file.clone();
        let started = workers.blocking_held(
            self.loader.start("rewording"),
            move || {
                let outcome = reword(&runner, &busy, &job);
                T::from(RewordDone::Reworded { file, outcome })
            },
            move |why| {
                T::from(RewordDone::Reworded {
                    file: panicked,
                    outcome: RewordOutcome::Failed(why),
                })
            },
        );
        match started {
            Ok(()) => self.running = true,
            Err(why) => {
                warn!("{why}");
                self.waiting.clear();
            }
        }
    }

    /// Hands a finished job to the editor; after a reword ran, whether
    /// the commit has the message saved.
    pub(crate) fn finished<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        done: RewordDone,
    ) -> Option<bool>
    where
        T: From<RewordDone> + Send + 'static,
    {
        match done {
            RewordDone::Message { seq, result } => {
                editor.git_reword_message(seq, result);
                None
            }
            RewordDone::Reworded { file, outcome } => {
                self.running = false;
                let done = outcome.done();
                if matches!(outcome, RewordOutcome::Reworded { .. }) {
                    self.waiting.remove(&file);
                }
                editor.git_reworded(&file, outcome);
                self.start(workers);
                Some(done)
            }
        }
    }
}

fn unreadable(command: &str) -> GitError {
    GitError::Failed(format!("git {command} gave unreadable output"))
}

/// Why `repo` takes no reword now.
fn refused(busy: &BusyRoots, repo: &Repo) -> Option<RewordRefusal> {
    if let Some(operation) = read_operation(repo) {
        return Some(RewordRefusal::Operation(operation));
    }
    let running = busy
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&repo.root)
        .copied();
    running.map(RewordRefusal::Busy)
}

/// Where `HEAD` is; `None` without a commit.
fn read_head(runner: &Runner, root: &Path) -> Result<Option<RewordHead>, GitError> {
    let Some(out) = read_or_none(runner, root, querion_git::HEAD_ARGS)? else {
        return Ok(None);
    };
    let branch = read_or_none(runner, root, querion_git::FULL_BRANCH_ARGS)?
        .map(|out| String::from_utf8_lossy(&out).trim_end().to_owned());
    Ok(querion_git::parse_head(&out).map(|id| RewordHead { id, branch }))
}

fn read_message(runner: &Runner, root: &Path, id: &ObjectId) -> Result<String, GitError> {
    let out = runner.run(root, &querion_git::message_args(id), None, MAX_ANSWER)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// The commits of `head` after `id`, parents first.
fn read_later(
    runner: &Runner,
    root: &Path,
    id: &ObjectId,
    head: &ObjectId,
) -> Result<Vec<ObjectId>, GitError> {
    if id == head {
        return Ok(Vec::new());
    }
    let out = runner.run(root, &querion_git::later_args(id, head), None, MAX_COMMITS)?;
    querion_git::parse_ids(&out).ok_or_else(|| unreadable("rev-list"))
}

/// Writes the message document of `id`, unless the reword is refused or,
/// without `confirmed`, a remote branch contains it.
fn write_message(
    runner: &Runner,
    busy: &BusyRoots,
    repo: Repo,
    id: ObjectId,
    confirmed: bool,
) -> Result<RewordMessage, GitError> {
    let root = &repo.root;
    if let Some(refusal) = refused(busy, &repo) {
        return Ok(RewordMessage::Refused(refusal));
    }
    let head = read_head(runner, root)?;
    let reached =
        head.is_some() && read_or_none(runner, root, &querion_git::ancestor_args(&id))?.is_some();
    let Some(head) = head.filter(|_| reached) else {
        return Ok(RewordMessage::Refused(RewordRefusal::NotOnBranch));
    };
    if !confirmed {
        let out = runner.run(root, &querion_git::pushed_args(&id), None, MAX_ANSWER)?;
        if !out.trim_ascii().is_empty() {
            return Ok(RewordMessage::Pushed);
        }
    }
    let later = read_later(runner, root, &id, &head.id)?.len();
    let text = read_message(runner, root, &id)?;
    let comment = read_or_none(runner, root, querion_git::COMMENT_CHAR_ARGS)?
        .map_or_default(|out| querion_git::parse_comment_char(&out))
        .prefix(&text);
    let file = repo.git_dir.join(querion_git::REWORD_FILE);
    let template = RewordTemplate {
        message: &text,
        comment: &comment,
        hash: &id.as_str()[..7],
        branch: head
            .branch
            .as_deref()
            .map(|branch| branch.strip_prefix(BRANCHES).unwrap_or(branch)),
        later,
    };
    fs::write(&file, template.text()).map_err(|err| {
        GitError::Failed(format!("cannot write {}: {err}", querion_git::REWORD_FILE))
    })?;
    Ok(RewordMessage::Ready(Reword {
        repo,
        id,
        file,
        comment,
        head,
    }))
}

fn reword(runner: &Runner, busy: &BusyRoots, job: &Reword) -> RewordOutcome {
    let root = &job.repo.root;
    match try_reword(runner, busy, job) {
        Ok(outcome) => outcome,
        Err(err) => {
            if let RunError::Failed(stderr) = &err {
                warn!(
                    "git failed to reword {} in {}:\n{}",
                    job.id,
                    root.display(),
                    String::from_utf8_lossy(stderr).trim_end()
                );
            }
            RewordOutcome::Failed(message(&err.into()))
        }
    }
}

fn other(err: GitError) -> RunError {
    match err {
        GitError::Missing => RunError::Missing,
        err => RunError::Other(message(&err)),
    }
}

/// Rewords unless the repository refuses it, `HEAD` moved since the
/// message opened, or the message has no text or is the commit's.
fn try_reword(runner: &Runner, busy: &BusyRoots, job: &Reword) -> Result<RewordOutcome, RunError> {
    let root = &job.repo.root;
    if let Some(refusal) = refused(busy, &job.repo) {
        return Ok(RewordOutcome::Refused(refusal));
    }
    if read_head(runner, root).map_err(other)?.as_ref() != Some(&job.head) {
        return Ok(RewordOutcome::Moved);
    }
    let text = fs::read_to_string(&job.file)
        .map_err(|err| RunError::Other(format!("cannot read the message: {err}")))?;
    let text = querion_git::strip(&text, &job.comment);
    if text.is_empty() {
        return Ok(RewordOutcome::Empty);
    }
    let old = read_message(runner, root, &job.id).map_err(other)?;
    if text == querion_git::strip(&old, &job.comment) {
        return Ok(RewordOutcome::Unchanged);
    }
    if job.id == job.head.id {
        return amend(runner, job);
    }
    let moved = rewrite(runner, job, &text)?;
    let subject = querion_git::subject(&text);
    let Some((_, new)) = moved.last() else {
        return Ok(RewordOutcome::Moved);
    };
    let args =
        querion_git::update_ref_args(job.head.branch.as_deref(), &subject, new, &job.head.id);
    if let Err(err) = runner.write(root, &args, None) {
        let head = read_head(runner, root).map_err(other)?;
        return if head.as_ref() == Some(&job.head) {
            Err(err)
        } else {
            Ok(RewordOutcome::Moved)
        };
    }
    Ok(RewordOutcome::Reworded { subject, moved })
}

/// Amends `HEAD` with the message alone.
fn amend(runner: &Runner, job: &Reword) -> Result<RewordOutcome, RunError> {
    let root = &job.repo.root;
    let args = querion_git::reword_head_args(&job.file, &job.comment);
    runner.run_with(querion_git::COMMIT_ENV, root, &args, MAX_ANSWER)?;
    let head = read_head(runner, root).map_err(other)?;
    let text = runner.run(root, querion_git::COMMITTED_ARGS, None, MAX_ANSWER)?;
    let subject = querion_git::parse_hash_text(&text).map_or_default(|(_, subject)| subject);
    Ok(RewordOutcome::Reworded {
        subject,
        moved: head
            .map(|head| (job.id.clone(), head.id))
            .into_iter()
            .collect(),
    })
}

/// Writes the commit with the message `text` and every commit after it
/// again, parents mapped, trees, authors and later messages kept; what
/// each became.
fn rewrite(
    runner: &Runner,
    job: &Reword,
    text: &str,
) -> Result<Vec<(ObjectId, ObjectId)>, RunError> {
    let root = &job.repo.root;
    let mut ids = vec![job.id.clone()];
    ids.extend(read_later(runner, root, &job.id, &job.head.id).map_err(other)?);
    let sign = read_or_none(runner, root, querion_git::SIGN_ARGS)
        .map_err(other)?
        .is_some_and(|out| querion_git::parse_sign(&out));
    let mut became: BTreeMap<ObjectId, ObjectId> = BTreeMap::new();
    let mut moved = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(CHUNK) {
        let input = chunk.iter().flat_map(querion_git::oid_line).collect();
        let out = runner.run(
            root,
            querion_git::RAW_COMMITS_ARGS,
            Some(input),
            MAX_COMMITS,
        )?;
        let commits = querion_git::parse_raw_commits(&out, chunk.len())
            .ok_or_else(|| other(unreadable("cat-file")))?;
        for mut commit in commits {
            if commit.id == job.id {
                reworded(runner, root, &mut commit, text)?;
            }
            let parents: Vec<ObjectId> = commit
                .parents
                .iter()
                .map(|parent| became.get(parent).unwrap_or(parent).clone())
                .collect();
            let new = write_commit(runner, root, commit, &parents, sign)?;
            became.insert(new.0.clone(), new.1.clone());
            moved.push(new);
        }
    }
    Ok(moved)
}

/// Gives `commit` the message `text`, which is UTF-8, so its author is
/// read again in UTF-8 when it was in another encoding.
fn reworded(
    runner: &Runner,
    root: &Path,
    commit: &mut RawCommit,
    text: &str,
) -> Result<(), RunError> {
    if commit.encoding.take().is_some() {
        let out = runner.run(
            root,
            &querion_git::author_args(&commit.id),
            None,
            MAX_ANSWER,
        )?;
        commit.author = querion_git::parse_author(&out).ok_or_else(|| other(unreadable("log")))?;
    }
    commit.message = text.as_bytes().to_vec();
    Ok(())
}

fn write_commit(
    runner: &Runner,
    root: &Path,
    commit: RawCommit,
    parents: &[ObjectId],
    sign: bool,
) -> Result<(ObjectId, ObjectId), RunError> {
    let args = querion_git::commit_tree_args(&commit, parents, sign);
    let mut env: Vec<(&str, std::ffi::OsString)> = querion_git::COMMIT_ENV
        .iter()
        .map(|&(name, value)| (name, value.into()))
        .collect();
    env.extend(commit.author.env());
    let out = runner.run_input(&env, root, &args, commit.message)?;
    let new = querion_git::parse_head(&out).ok_or_else(|| other(unreadable("commit-tree")))?;
    Ok((commit.id, new))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use querion_editor::SyncCommand;
    use querion_git::Operation;

    use super::*;
    use crate::git::discover_in;
    use crate::git::tests::{git, repo_dir, write};
    use crate::test_dir::TestDir;

    /// A repository with `a.txt` committed as `first` and an identity
    /// other than the commits' author, for the commits the runner makes.
    fn repo(name: &str) -> (TestDir, PathBuf) {
        let (dir, root) = repo_dir(name);
        git(&root, &["config", "user.name", "Me"]);
        git(&root, &["config", "user.email", "me@x"]);
        git(&root, &["config", "commit.gpgsign", "false"]);
        (dir, root)
    }

    fn runner() -> Runner {
        crate::git::tests::runner().untimed()
    }

    fn found(root: &Path) -> Repo {
        discover_in(&runner(), root)
            .unwrap_or_else(|err| panic!("{err:?}"))
            .unwrap_or_else(|| panic!("no repository"))
    }

    fn rev(root: &Path, rev: &str) -> ObjectId {
        let out = git(root, &["rev-parse", rev]);
        ObjectId::parse(out.trim_end()).unwrap_or_else(|| panic!("{out}"))
    }

    fn commit(root: &Path, file: &str, message: &str) -> ObjectId {
        write(&root.join(file), message);
        git(root, &["add", file]);
        git(
            root,
            &[
                "commit",
                "-qm",
                message,
                "--author",
                "Ann <ann@x>",
                "--date",
                "@1000000000 -0730",
            ],
        );
        rev(root, "HEAD")
    }

    fn asked(root: &Path, id: &ObjectId, confirmed: bool) -> RewordMessage {
        write_message(
            &runner(),
            &BusyRoots::default(),
            found(root),
            id.clone(),
            confirmed,
        )
        .unwrap_or_else(|err| panic!("{err:?}"))
    }

    fn ready(root: &Path, id: &ObjectId) -> Reword {
        match asked(root, id, true) {
            RewordMessage::Ready(reword) => reword,
            other => panic!("{other:?}"),
        }
    }

    fn saved(job: &Reword, text: &str) -> RewordOutcome {
        fs::write(&job.file, text).unwrap_or_else(|err| panic!("{err}"));
        reword(&runner(), &BusyRoots::default(), job)
    }

    fn moved(outcome: RewordOutcome) -> Vec<(ObjectId, ObjectId)> {
        match outcome {
            RewordOutcome::Reworded { moved, .. } => moved,
            other => panic!("{other:?}"),
        }
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_else(|err| panic!("{err}"))
    }

    fn format(root: &Path, rev: &str, format: &str) -> String {
        git(root, &["log", "-1", &format!("--format={format}"), rev])
            .trim_end()
            .to_owned()
    }

    /// What a rewrite keeps: trees, authors and messages, newest first.
    fn history(root: &Path) -> String {
        git(root, &["log", "--topo-order", "--format=%T %an %ae %ad %B"])
    }

    #[test]
    fn head_is_reworded_without_the_staged_changes() {
        let (_dir, root) = repo("reword-head");
        let id = commit(&root, "b.txt", "Second");
        write(&root.join("a.txt"), "staged\n");
        git(&root, &["add", "a.txt"]);
        write(&root.join("b.txt"), "unstaged\n");
        let tree = rev(&root, "HEAD^{tree}");
        let status = git(&root, &["status", "--porcelain"]);
        let job = ready(&root, &id);
        assert_eq!(
            read(&job.file),
            format!("Second\n\n# Rewording {} on main\n", &id.as_str()[..7])
        );
        let outcome = saved(&job, "Better\n\nBody\n# dropped\n");
        let head = rev(&root, "HEAD");
        assert_eq!(
            outcome,
            RewordOutcome::Reworded {
                subject: "Better".to_owned(),
                moved: vec![(id, head)],
            }
        );
        assert_eq!(format(&root, "HEAD", "%B"), "Better\n\nBody");
        assert_eq!(format(&root, "HEAD", "%an"), "Ann");
        assert_eq!(rev(&root, "HEAD^{tree}"), tree);
        assert_eq!(git(&root, &["status", "--porcelain"]), status);
    }

    #[test]
    fn an_empty_head_commit_is_reworded() {
        let (_dir, root) = repo("reword-empty-commit");
        git(&root, &["commit", "-q", "--allow-empty", "-m", "Nothing"]);
        let id = rev(&root, "HEAD");
        moved(saved(&ready(&root, &id), "Still nothing\n"));
        assert_eq!(format(&root, "HEAD", "%s"), "Still nothing");
    }

    #[test]
    fn a_merge_at_head_keeps_its_parents() {
        let (_dir, root) = merged("reword-head-merge");
        let id = rev(&root, "HEAD");
        let parents = format(&root, "HEAD", "%P");
        moved(saved(&ready(&root, &id), "Joined\n"));
        assert_eq!(format(&root, "HEAD", "%P"), parents);
        assert_eq!(format(&root, "HEAD", "%s"), "Joined");
    }

    #[test]
    fn an_older_commit_is_rewritten_with_those_after_it() {
        let (_dir, root) = repo("reword-older");
        let first = rev(&root, "HEAD");
        let id = commit(&root, "b.txt", "Second");
        let third = commit(&root, "c.txt", "Third\n\n# kept as it is");
        write(&root.join("a.txt"), "staged\n");
        git(&root, &["add", "a.txt"]);
        write(&root.join("b.txt"), "unstaged\n");
        let status = git(&root, &["status", "--porcelain"]);
        let index = fs::read(root.join(".git/index")).unwrap_or_else(|err| panic!("{err}"));
        let before = history(&root);
        let draft = root.join(".git").join(querion_git::MESSAGE_FILE);
        write(&draft, "Draft of the next commit\n");
        let job = ready(&root, &id);
        assert!(read(&job.file).ends_with("on main\n# 1 later commit gets a new id\n"));
        let outcome = saved(&job, "Better\n");
        let news = [rev(&root, "HEAD~1"), rev(&root, "HEAD")];
        assert_eq!(
            outcome,
            RewordOutcome::Reworded {
                subject: "Better".to_owned(),
                moved: vec![(id.clone(), news[0].clone()), (third, news[1].clone())],
            }
        );
        assert_eq!(rev(&root, "HEAD~2"), first);
        assert_eq!(history(&root), before.replacen("Second", "Better", 1));
        assert_eq!(format(&root, "HEAD", "%cn"), "Me");
        assert_eq!(format(&root, "HEAD", "%ad"), format(&root, "HEAD~1", "%ad"));
        assert_eq!(
            fs::read(root.join(".git/index")).unwrap_or_else(|err| panic!("{err}")),
            index
        );
        assert_eq!(git(&root, &["status", "--porcelain"]), status);
        assert_eq!(read(&root.join("b.txt")), "unstaged\n");
        assert_eq!(read(&draft), "Draft of the next commit\n");
        assert_eq!(
            git(&root, &["reflog", "-1", "--format=%gs"]).trim_end(),
            "reword: Better"
        );
        assert_eq!(
            git(&root, &["symbolic-ref", "HEAD"]).trim_end(),
            "refs/heads/main"
        );
    }

    #[test]
    fn a_root_commit_is_rewritten() {
        let (_dir, root) = repo("reword-root");
        let id = rev(&root, "HEAD");
        commit(&root, "b.txt", "Second");
        let before = history(&root);
        assert_eq!(moved(saved(&ready(&root, &id), "Start\n")).len(), 2);
        assert_eq!(history(&root), before.replacen("first", "Start", 1));
        assert_eq!(format(&root, "HEAD~1", "%P"), "");
    }

    /// `first`, then `Main` on `main` and `Side` on `side`, merged by
    /// `Join`.
    fn merged(name: &str) -> (TestDir, PathBuf) {
        let (dir, root) = repo(name);
        git(&root, &["switch", "-qc", "side"]);
        commit(&root, "s.txt", "Side");
        git(&root, &["switch", "-q", "main"]);
        commit(&root, "m.txt", "Main");
        git(&root, &["merge", "-q", "--no-ff", "-m", "Join", "side"]);
        (dir, root)
    }

    #[test]
    fn a_merge_after_the_commit_keeps_its_other_parent() {
        let (_dir, root) = merged("reword-across");
        let side = rev(&root, "side");
        let before = history(&root);
        let id = rev(&root, "HEAD^1");
        let moved = moved(saved(&ready(&root, &id), "Trunk\n"));
        assert_eq!(moved.len(), 2, "the side commit is not rewritten");
        assert_eq!(rev(&root, "HEAD^2"), side);
        assert_eq!(rev(&root, "HEAD^1"), moved[0].1);
        assert_eq!(history(&root), before.replacen("Main", "Trunk", 1));
    }

    #[test]
    fn a_commit_of_the_merged_side_is_rewritten_and_its_branch_stays() {
        let (_dir, root) = merged("reword-side");
        let side = rev(&root, "side");
        let first = rev(&root, "HEAD^1");
        moved(saved(&ready(&root, &side), "Branch\n"));
        assert_eq!(rev(&root, "HEAD^1"), first);
        assert_eq!(format(&root, "HEAD^2", "%s"), "Branch");
        assert_eq!(rev(&root, "side"), side);
    }

    #[test]
    fn a_merge_itself_is_rewritten_without_its_sides() {
        let (_dir, root) = merged("reword-merge");
        let id = rev(&root, "HEAD");
        let parents = format(&root, "HEAD", "%P");
        let last = commit(&root, "z.txt", "Last");
        let moved = moved(saved(&ready(&root, &id), "Joined\n"));
        assert_eq!(
            moved.iter().map(|(old, _)| old.clone()).collect::<Vec<_>>(),
            [id, last]
        );
        assert_eq!(format(&root, "HEAD~1", "%P"), parents);
        assert_eq!(format(&root, "HEAD~1", "%s"), "Joined");
    }

    #[test]
    fn a_detached_head_moves_alone() {
        let (_dir, root) = repo("reword-detached");
        let id = rev(&root, "HEAD");
        commit(&root, "b.txt", "Second");
        git(&root, &["switch", "-q", "--detach"]);
        let main = rev(&root, "main");
        let job = ready(&root, &id);
        assert!(read(&job.file).contains(" on a detached HEAD\n"));
        moved(saved(&job, "Start\n"));
        assert_eq!(rev(&root, "main"), main);
        assert_eq!(format(&root, "HEAD~1", "%s"), "Start");
        assert_eq!(git(&root, &["branch", "--show-current"]), "");
    }

    #[test]
    fn other_encodings_keep_their_bytes_and_the_reworded_one_becomes_utf8() {
        let (_dir, root) = repo("reword-encoding");
        let commit_raw = |message: &[u8]| {
            let file = root.join(".git/raw");
            fs::write(&file, message).unwrap_or_else(|err| panic!("{err}"));
            let status = Command::new("git")
                .args(["-c", "i18n.commitEncoding=ISO-8859-1", "commit", "-q"])
                .args(["--allow-empty", "-F"])
                .arg(&file)
                .current_dir(&root)
                .status()
                .unwrap_or_else(|err| panic!("{err}"));
            assert!(status.success());
            rev(&root, "HEAD")
        };
        let id = commit_raw(b"caf\xe9 one\n");
        commit_raw(b"caf\xe9 two\n");
        let job = ready(&root, &id);
        assert!(read(&job.file).starts_with("caf\u{e9} one\n"));
        moved(saved(&job, "th\u{e9}\n"));
        let raw = |rev: &str| {
            let out = Command::new("git")
                .args(["cat-file", "commit", rev])
                .current_dir(&root)
                .output()
                .unwrap_or_else(|err| panic!("{err}"));
            out.stdout
        };
        let later = raw("HEAD");
        assert!(later.ends_with(b"\n\ncaf\xe9 two\n"), "{later:?}");
        assert!(String::from_utf8_lossy(&later).contains("\nencoding ISO-8859-1\n"));
        let reworded = raw("HEAD~1");
        assert!(reworded.ends_with("\n\nth\u{e9}\n".as_bytes()));
        assert!(!String::from_utf8_lossy(&reworded).contains("encoding"));
    }

    #[test]
    fn commits_are_signed_when_git_signs_and_a_failure_changes_nothing() {
        let (_dir, root) = repo("reword-sign");
        let id = rev(&root, "HEAD");
        let head = commit(&root, "b.txt", "Second");
        let gpg = root.join(".git/gpg");
        let script = "#!/bin/sh\ncat >/dev/null\necho '[GNUPG:] SIG_CREATED ' >&2\necho signed\n";
        write(&gpg, script);
        fs::set_permissions(&gpg, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["config", "gpg.program", &gpg.to_string_lossy()]);
        git(&root, &["config", "commit.gpgSign", "true"]);
        let job = ready(&root, &id);
        write(&gpg, "#!/bin/sh\nexit 1\n");
        assert!(matches!(saved(&job, "Start\n"), RewordOutcome::Failed(_)));
        assert_eq!(rev(&root, "HEAD"), head);
        write(&gpg, script);
        assert_eq!(moved(saved(&job, "Start\n")).len(), 2);
        for rev in ["HEAD", "HEAD~1"] {
            assert!(git(&root, &["cat-file", "commit", rev]).contains("gpgsig signed"));
        }
    }

    #[test]
    fn a_branch_moved_since_the_message_opened_is_left() {
        let (_dir, root) = repo("reword-moved");
        let id = rev(&root, "HEAD");
        let job = ready(&root, &id);
        let head = commit(&root, "b.txt", "Second");
        assert_eq!(saved(&job, "Start\n"), RewordOutcome::Moved);
        assert_eq!(rev(&root, "HEAD"), head);
        let job = ready(&root, &id);
        git(&root, &["switch", "-qc", "other"]);
        assert_eq!(
            saved(&job, "Start\n"),
            RewordOutcome::Moved,
            "the same commit on another branch"
        );
        assert_eq!(rev(&root, "main"), head);
    }

    #[test]
    fn a_branch_moved_during_the_rewrite_is_not_overwritten() {
        let (_dir, root) = repo("reword-race");
        let id = rev(&root, "HEAD");
        let head = commit(&root, "b.txt", "Second");
        let job = ready(&root, &id);
        let other = git(
            &root,
            &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Theirs"],
        );
        let gpg = root.join(".git/gpg");
        write(
            &gpg,
            &format!(
                "#!/bin/sh\ncat >/dev/null\ngit update-ref refs/heads/main {}\n\
                 echo '[GNUPG:] SIG_CREATED ' >&2\necho signed\n",
                other.trim_end()
            ),
        );
        fs::set_permissions(&gpg, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["config", "gpg.program", &gpg.to_string_lossy()]);
        git(&root, &["config", "commit.gpgSign", "true"]);
        assert_eq!(saved(&job, "Start\n"), RewordOutcome::Moved);
        assert_eq!(rev(&root, "HEAD").as_str(), other.trim_end());
        assert_eq!(rev(&root, "HEAD~1"), head);
    }

    #[test]
    fn empty_and_unchanged_messages_run_nothing() {
        let (_dir, root) = repo("reword-unchanged");
        let id = rev(&root, "HEAD");
        let job = ready(&root, &id);
        let text = read(&job.file);
        assert_eq!(saved(&job, &text), RewordOutcome::Unchanged);
        assert_eq!(
            saved(&job, "\nfirst  \n\n\n# more\n"),
            RewordOutcome::Unchanged
        );
        assert_eq!(saved(&job, "\n# only\n"), RewordOutcome::Empty);
        assert_eq!(rev(&root, "HEAD"), id);
    }

    #[test]
    fn a_hook_refusing_the_message_fails_with_its_line() {
        let (_dir, root) = repo("reword-hook");
        let id = rev(&root, "HEAD");
        let job = ready(&root, &id);
        let hook = root.join(".git/hooks/commit-msg");
        write(&hook, "#!/bin/sh\necho 'bad message' >&2\nexit 1\n");
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            saved(&job, "Start\n"),
            RewordOutcome::Failed("bad message".to_owned())
        );
        assert_eq!(rev(&root, "HEAD"), id);
    }

    #[test]
    fn a_commit_off_the_branch_is_refused() {
        let (_dir, root) = repo("reword-off");
        git(&root, &["switch", "-qc", "side"]);
        let side = commit(&root, "s.txt", "Side");
        git(&root, &["switch", "-q", "main"]);
        assert_eq!(
            asked(&root, &side, false),
            RewordMessage::Refused(RewordRefusal::NotOnBranch)
        );
        git(&root, &["switch", "-q", "--orphan", "empty"]);
        assert_eq!(
            asked(&root, &side, false),
            RewordMessage::Refused(RewordRefusal::NotOnBranch),
            "no commit yet"
        );
    }

    #[test]
    fn a_stopped_operation_and_a_running_sync_refuse_both_times() {
        let (_dir, root) = repo("reword-refused");
        let id = rev(&root, "HEAD");
        let job = ready(&root, &id);
        let busy = BusyRoots::default();
        busy.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(job.repo.root.clone(), SyncCommand::Pull);
        let running = RewordRefusal::Busy(SyncCommand::Pull);
        assert_eq!(
            write_message(&runner(), &busy, found(&root), id.clone(), false),
            Ok(RewordMessage::Refused(running.clone()))
        );
        assert_eq!(
            reword(&runner(), &busy, &job),
            RewordOutcome::Refused(running)
        );
        write(&root.join(".git/MERGE_HEAD"), id.as_str());
        let stopped = RewordRefusal::Operation(Operation::Merge);
        assert_eq!(
            asked(&root, &id, false),
            RewordMessage::Refused(stopped.clone())
        );
        assert_eq!(saved(&job, "Start\n"), RewordOutcome::Refused(stopped));
    }

    #[test]
    fn a_pushed_commit_asks_first() {
        let (dir, root) = repo("reword-pushed");
        let origin = dir.path().join("origin.git");
        fs::create_dir_all(&origin).unwrap_or_else(|err| panic!("{err}"));
        git(&origin, &["init", "-q", "--bare"]);
        git(
            &root,
            &["remote", "add", "origin", &origin.to_string_lossy()],
        );
        git(&root, &["push", "-q", "origin", "main"]);
        let pushed = rev(&root, "HEAD");
        let mine = commit(&root, "b.txt", "Mine");
        let file = root.join(".git").join(querion_git::REWORD_FILE);
        assert_eq!(asked(&root, &pushed, false), RewordMessage::Pushed);
        assert!(!file.exists());
        assert!(matches!(
            asked(&root, &pushed, true),
            RewordMessage::Ready(_)
        ));
        assert!(matches!(
            asked(&root, &mine, false),
            RewordMessage::Ready(_)
        ));
    }

    #[test]
    fn the_comment_prefix_follows_the_config() {
        let (_dir, root) = repo("reword-prefix");
        let id = rev(&root, "HEAD");
        git(&root, &["config", "core.commentChar", "auto"]);
        assert_eq!(ready(&root, &id).comment, "#");
        moved(saved(&ready(&root, &id), "Use\n\n; semicolons\n"));
        git(&root, &["config", "core.commentChar", ";"]);
        let id = rev(&root, "HEAD");
        let job = ready(&root, &id);
        assert_eq!(job.comment, ";");
        moved(saved(&job, "Use\n\n# hash\n; dropped\n"));
        assert_eq!(format(&root, "HEAD", "%B"), "Use\n\n# hash");
    }
}
