//! Continuing and aborting the merge, rebase, cherry-pick or revert
//! stopped in a repository, each refused while a sync runs there.

use std::path::{Path, PathBuf};

use log::warn;
use querion_editor::{Editor, OperationOutcome, OperationStep, Repo, Request, StatusAt};
use querion_git::Operation;

use crate::activity::{Guard, Handle, Loader};
use crate::git::{
    GitError, MAX_ANSWER, RunError, Runner, message, read_conflicted, read_operation,
};
use crate::git_status::repo_at;
use crate::git_sync::BusyRoots;
use crate::workers::Workers;

#[derive(Debug)]
pub(crate) struct OperationJobs {
    runner: Runner,
    busy: BusyRoots,
    loader: Loader,
}

impl OperationJobs {
    /// Jobs running `git` through `runner`, refused while `busy` holds
    /// their repository.
    pub(crate) fn new(runner: Runner, busy: BusyRoots) -> Self {
        Self {
            runner,
            busy,
            loader: Loader::default(),
        }
    }

    /// Shows what runs in `loader`.
    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.loader = loader;
    }

    /// `GitOperation`; others are ignored.
    pub(crate) fn request<T>(&self, workers: &Workers<T>, request: Request)
    where
        T: From<OperationOutcome> + Send + 'static,
    {
        let shown = self.loader.of(&request);
        let Request::GitOperation { step, at, modified } = request else {
            return;
        };
        let runner = self.runner.clone();
        let busy = self.busy.clone();
        let says = shown.as_ref().map(Guard::handle);
        let started = workers.blocking_held(
            shown,
            move || T::from(run(&runner, &busy, step, &at, &modified, says.as_ref())),
            |why| T::from(OperationOutcome::Failed(why)),
        );
        if let Err(why) = started {
            warn!("{why}");
        }
    }

    /// Hands `outcome` to the editor; true when git ran, which may have
    /// moved `HEAD`, the index and the files.
    pub(crate) fn finished(editor: &mut Editor, outcome: OperationOutcome) -> bool {
        let ran = outcome.ran();
        editor.git_operation_done(outcome);
        ran
    }
}

fn failed(err: &GitError) -> OperationOutcome {
    OperationOutcome::Failed(message(err))
}

fn unsaved(root: &Path, modified: &[PathBuf]) -> bool {
    modified.iter().any(|path| path.starts_with(root))
}

fn run(
    runner: &Runner,
    busy: &BusyRoots,
    step: OperationStep,
    at: &StatusAt,
    modified: &[PathBuf],
    says: Option<&Handle>,
) -> OperationOutcome {
    let repo = match repo_at(runner, at) {
        Ok(Some(repo)) => repo,
        Ok(None) => return OperationOutcome::NotRepo,
        Err(err) => return failed(&err),
    };
    let running = busy
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&repo.root)
        .copied();
    if let Some(running) = running {
        return OperationOutcome::Busy(running);
    }
    let Some(operation) = read_operation(&repo) else {
        return OperationOutcome::Nothing;
    };
    if let Some(says) = says {
        let doing = match step {
            OperationStep::Continue => "continuing",
            OperationStep::CheckAbort | OperationStep::Abort => "aborting",
        };
        says.progress(format!("{doing} the {}", operation.name()));
    }
    if step == OperationStep::Continue {
        return continue_operation(runner, &repo, operation, modified);
    }
    if unsaved(&repo.root, modified) {
        return OperationOutcome::Unsaved;
    }
    if step == OperationStep::CheckAbort {
        return OperationOutcome::AskAbort {
            root: repo.root,
            operation,
        };
    }
    abort(runner, &repo, operation)
}

/// A merge, cherry-pick or revert goes on to its commit; a rebase runs
/// `git rebase --continue`, keeping each message.
fn continue_operation(
    runner: &Runner,
    repo: &Repo,
    operation: Operation,
    modified: &[PathBuf],
) -> OperationOutcome {
    match read_conflicted(runner, repo) {
        Ok(paths) => {
            if let Some(path) = paths.into_iter().next() {
                return OperationOutcome::Conflicted(path);
            }
        }
        Err(err) => return failed(&err),
    }
    if !matches!(operation, Operation::Rebase { .. }) {
        return OperationOutcome::Commit;
    }
    if unsaved(&repo.root, modified) {
        return OperationOutcome::Unsaved;
    }
    let result = runner.untimed().run_with(
        querion_git::REBASE_ENV,
        &repo.root,
        querion_git::REBASE_CONTINUE_ARGS,
        MAX_ANSWER,
    );
    let stderr = match result {
        Ok(_) => None,
        Err(RunError::Failed(stderr)) => Some(stderr),
        Err(err) => return failed(&err.into()),
    };
    if let Some(stderr) = &stderr {
        warn!(
            "git rebase --continue stopped in {}:\n{}",
            repo.root.display(),
            String::from_utf8_lossy(stderr).trim_end()
        );
    }
    if read_operation(repo).is_none() {
        return match stderr {
            None => OperationOutcome::Rebased,
            Some(stderr) => OperationOutcome::Failed(querion_git::operation_error(&stderr)),
        };
    }
    match read_conflicted(runner, repo) {
        Ok(paths) if !paths.is_empty() => OperationOutcome::RebaseStopped(paths.len()),
        Ok(_) => OperationOutcome::RebaseHalted(stderr.map_or_else(
            || "at an edit step".to_owned(),
            |stderr| querion_git::operation_error(&stderr),
        )),
        Err(err) => failed(&err),
    }
}

fn abort(runner: &Runner, repo: &Repo, operation: Operation) -> OperationOutcome {
    match runner.write(&repo.root, &operation.abort_args(), None) {
        Ok(_) => OperationOutcome::Aborted(operation),
        Err(RunError::Failed(stderr)) => {
            warn!(
                "git {} --abort failed: {}",
                operation.name(),
                String::from_utf8_lossy(&stderr).trim_end()
            );
            OperationOutcome::Failed(format!(
                "cannot abort the {}: {}",
                operation.name(),
                querion_git::operation_error(&stderr)
            ))
        }
        Err(err) => failed(&err.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use querion_editor::CommitMessage;

    use super::*;
    use crate::activity::tests::Recorder;
    use crate::git::tests::{git, repo_dir, runner, write};
    use crate::test_dir::TestDir;

    /// `repo_dir` with an identity of its own, for the commits the runner
    /// makes.
    fn repo(name: &str) -> (TestDir, PathBuf) {
        let (dir, root) = repo_dir(name);
        git(&root, &["config", "user.name", "t"]);
        git(&root, &["config", "user.email", "t@t"]);
        git(&root, &["config", "commit.gpgsign", "false"]);
        git(&root, &["config", "merge.conflictStyle", "merge"]);
        (dir, root)
    }

    /// `git <args>` that may fail, as a merge with conflicts does.
    fn git_failing(root: &Path, args: &[&str]) -> bool {
        Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_EDITOR", "true")
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap_or_else(|err| panic!("git {args:?}: {err}"))
            .status
            .success()
    }

    fn commit_file(root: &Path, text: &str, subject: &str) {
        write(&root.join("a.txt"), text);
        git(root, &["commit", "-qam", subject]);
    }

    /// A merge of `feature` into `main` stopped on `a.txt`.
    fn merging(name: &str) -> (TestDir, PathBuf) {
        let (dir, root) = repo(name);
        git(&root, &["switch", "-qc", "feature"]);
        commit_file(&root, "theirs\n", "theirs");
        git(&root, &["switch", "-q", "main"]);
        commit_file(&root, "ours\n", "ours");
        assert!(!git_failing(&root, &["merge", "feature"]));
        (dir, root)
    }

    fn at(root: &Path) -> StatusAt {
        StatusAt {
            path: None,
            dir: root.to_path_buf(),
        }
    }

    fn step(root: &Path, step: OperationStep, modified: &[PathBuf]) -> OperationOutcome {
        run(
            &runner(),
            &BusyRoots::default(),
            step,
            &at(root),
            modified,
            None,
        )
    }

    fn found(root: &Path) -> Repo {
        crate::git::discover_in(&runner(), root)
            .unwrap_or_else(|err| panic!("{err:?}"))
            .unwrap_or_else(|| panic!("no repository"))
    }

    #[test]
    fn a_merge_continues_to_its_commit_once_resolved() {
        let (_dir, root) = merging("conflict-merge");
        let repo = found(&root);
        assert_eq!(read_operation(&repo), Some(Operation::Merge));
        let conflicted = read_conflicted(&runner(), &repo).unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(conflicted, [PathBuf::from("a.txt")]);
        let text = fs::read_to_string(root.join("a.txt")).unwrap_or_default();
        let conflicts =
            querion_editor::parse_conflicts(querion_core::Rope::from_str(&text).slice(..));
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].labels.ours, "HEAD");
        assert_eq!(conflicts[0].labels.theirs, "feature");
        assert_eq!(
            step(&root, OperationStep::Continue, &[]),
            OperationOutcome::Conflicted(PathBuf::from("a.txt"))
        );
        write(&root.join("a.txt"), "both\n");
        git(&root, &["add", "a.txt"]);
        assert_eq!(
            step(&root, OperationStep::Continue, &[root.join("a.txt")]),
            OperationOutcome::Commit
        );
        let message = crate::git_commit::write_message(&runner(), &at(&root), false, &[])
            .unwrap_or_else(|err| panic!("{err:?}"));
        let CommitMessage::Ready { path, .. } = message else {
            panic!("{message:?}");
        };
        let draft = fs::read_to_string(path).unwrap_or_default();
        assert!(draft.starts_with("Merge branch 'feature'"), "{draft}");
    }

    #[test]
    fn abort_asks_refuses_unsaved_files_and_restores_the_branch() {
        let (_dir, root) = merging("conflict-abort");
        let unsaved = [root.join("a.txt")];
        assert_eq!(
            step(&root, OperationStep::CheckAbort, &unsaved),
            OperationOutcome::Unsaved
        );
        assert_eq!(
            step(
                &root,
                OperationStep::CheckAbort,
                &[root.with_file_name("b.txt")]
            ),
            OperationOutcome::AskAbort {
                root: root.clone(),
                operation: Operation::Merge
            }
        );
        assert_eq!(
            step(&root, OperationStep::Abort, &unsaved),
            OperationOutcome::Unsaved
        );
        assert_eq!(
            step(&root, OperationStep::Abort, &[]),
            OperationOutcome::Aborted(Operation::Merge)
        );
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).ok().as_deref(),
            Some("ours\n")
        );
        assert_eq!(read_operation(&found(&root)), None);
        assert_eq!(
            step(&root, OperationStep::Continue, &[]),
            OperationOutcome::Nothing
        );
    }

    #[test]
    fn a_rebase_continues_through_each_conflicting_step() {
        let (_dir, root) = repo("conflict-rebase");
        git(&root, &["switch", "-qc", "topic"]);
        commit_file(&root, "t1\n", "first topic");
        commit_file(&root, "t2\n", "second topic");
        git(&root, &["switch", "-q", "main"]);
        commit_file(&root, "m\n", "main");
        git(&root, &["switch", "-q", "topic"]);
        assert!(!git_failing(&root, &["rebase", "main"]));
        let repo = found(&root);
        assert_eq!(
            read_operation(&repo),
            Some(Operation::Rebase { step: Some((1, 2)) })
        );
        write(&root.join("a.txt"), "r1\n");
        assert_eq!(
            step(&root, OperationStep::Continue, &[root.join("a.txt")]),
            OperationOutcome::Conflicted(PathBuf::from("a.txt"))
        );
        git(&root, &["add", "a.txt"]);
        assert_eq!(
            step(&root, OperationStep::Continue, &[root.join("a.txt")]),
            OperationOutcome::Unsaved
        );
        assert_eq!(
            step(&root, OperationStep::Continue, &[]),
            OperationOutcome::RebaseStopped(1)
        );
        assert_eq!(
            read_operation(&repo),
            Some(Operation::Rebase { step: Some((2, 2)) })
        );
        write(&root.join("a.txt"), "r2\n");
        git(&root, &["add", "a.txt"]);
        assert_eq!(
            step(&root, OperationStep::Continue, &[]),
            OperationOutcome::Rebased
        );
        let log = git(&root, &["log", "--format=%s"]);
        assert_eq!(log, "second topic\nfirst topic\nmain\nfirst\n");
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).ok().as_deref(),
            Some("r2\n")
        );
    }

    #[test]
    fn a_rebase_aborts_back_to_its_branch() {
        let (_dir, root) = repo("conflict-rebase-abort");
        git(&root, &["switch", "-qc", "topic"]);
        commit_file(&root, "t\n", "topic");
        git(&root, &["switch", "-q", "main"]);
        commit_file(&root, "m\n", "main");
        git(&root, &["switch", "-q", "topic"]);
        assert!(!git_failing(&root, &["rebase", "main"]));
        assert_eq!(
            step(&root, OperationStep::Abort, &[]),
            OperationOutcome::Aborted(Operation::Rebase { step: Some((1, 1)) })
        );
        let branch = git(&root, &["symbolic-ref", "--short", "HEAD"]);
        assert_eq!(branch, "topic\n");
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).ok().as_deref(),
            Some("t\n")
        );
    }

    #[test]
    fn a_sync_running_refuses_both() {
        let (_dir, root) = merging("conflict-busy");
        let busy = BusyRoots::default();
        busy.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(root.clone(), querion_editor::SyncCommand::Fetch);
        let outcome = run(
            &runner(),
            &busy,
            OperationStep::Continue,
            &at(&root),
            &[],
            None,
        );
        assert_eq!(
            outcome,
            OperationOutcome::Busy(querion_editor::SyncCommand::Fetch)
        );
        let outside = TestDir::new("conflict-none");
        assert_eq!(
            run(
                &runner(),
                &BusyRoots::default(),
                OperationStep::Continue,
                &at(outside.path()),
                &[],
                None
            ),
            OperationOutcome::NotRepo
        );
    }

    #[test]
    fn the_loader_names_the_operation_once_known() {
        let (_dir, root) = merging("conflict-shown");
        let (loader, recorder) = Recorder::new();
        let mut jobs = OperationJobs::new(runner(), BusyRoots::default());
        jobs.set_loader(loader);
        let workers: Workers<OperationOutcome> =
            Workers::new(1, std::sync::Arc::new(|| {})).unwrap_or_else(|err| panic!("{err}"));
        jobs.request(
            &workers,
            Request::GitOperation {
                step: OperationStep::Abort,
                at: at(&root),
                modified: Vec::new(),
            },
        );
        assert_eq!(recorder.said()[0], "aborting");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut outcome = None;
        while outcome.is_none() || !recorder.running().is_empty() {
            assert!(std::time::Instant::now() < deadline, "{outcome:?}");
            outcome = workers.take().pop().or(outcome);
            std::thread::yield_now();
        }
        assert_eq!(outcome, Some(OperationOutcome::Aborted(Operation::Merge)));
        assert_eq!(recorder.said(), ["aborting", "aborting the merge"]);
    }
}
