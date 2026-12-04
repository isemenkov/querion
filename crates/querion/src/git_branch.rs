//! Branch jobs: the refs for the switch picker, `git switch` and the
//! creation of a branch, each refused while a sync runs in the
//! repository.

use std::path::{Path, PathBuf};

use log::warn;
use querion_editor::{BranchOutcome, Editor, RefKind, Request, StatusAt, SwitchRef};
use querion_git::SwitchTo;

use crate::activity::Loader;
use crate::git::{GitError, RunError, Runner, message};
use crate::git_commit::read_or_none;
use crate::git_status::repo_at;
use crate::git_sync::BusyRoots;
use crate::workers::Workers;

/// Refs past this are not read.
const MAX_REFS: usize = 16 * 1024 * 1024;

/// A finished branch job.
#[derive(Debug)]
pub(crate) enum BranchDone {
    Refs { seq: u64, outcome: BranchOutcome },
    Finished(BranchOutcome),
}

#[derive(Debug)]
pub(crate) struct BranchJobs {
    runner: Runner,
    busy: BusyRoots,
    loader: Loader,
}

impl BranchJobs {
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

    /// `GitSwitchRefs`, `GitSwitch` and `GitBranchCreate`; others are
    /// ignored.
    pub(crate) fn request<T>(&self, workers: &Workers<T>, request: Request)
    where
        T: From<BranchDone> + Send + 'static,
    {
        let runner = self.runner.clone();
        let busy = self.busy.clone();
        let shown = self.loader.of(&request);
        let started = match request {
            Request::GitSwitchRefs { seq, at, modified } => workers.blocking_held(
                shown,
                move || {
                    let outcome = refs(&runner, &busy, &at, &modified);
                    T::from(BranchDone::Refs { seq, outcome })
                },
                move |why| {
                    T::from(BranchDone::Refs {
                        seq,
                        outcome: BranchOutcome::Failed(why),
                    })
                },
            ),
            Request::GitSwitch { root, to, modified } => workers.blocking_held(
                shown,
                move || {
                    T::from(BranchDone::Finished(switch(
                        &runner, &busy, &root, &to, &modified,
                    )))
                },
                |why| T::from(BranchDone::Finished(BranchOutcome::Failed(why))),
            ),
            Request::GitBranchCreate { at, name } => workers.blocking_held(
                shown,
                move || T::from(BranchDone::Finished(create(&runner, &busy, &at, &name))),
                |why| T::from(BranchDone::Finished(BranchOutcome::Failed(why))),
            ),
            _ => return,
        };
        if let Err(why) = started {
            warn!("{why}");
        }
    }

    /// Hands `done` to the editor; true when a switch or create ran,
    /// which moves `HEAD` and may change the files.
    pub(crate) fn finished(editor: &mut Editor, done: BranchDone) -> bool {
        match done {
            BranchDone::Refs { seq, outcome } => {
                editor.git_switch_refs(seq, outcome);
                false
            }
            BranchDone::Finished(outcome) => {
                let ran = matches!(
                    outcome,
                    BranchOutcome::Switched(_)
                        | BranchOutcome::Created(_)
                        | BranchOutcome::SwitchFailed(_)
                );
                editor.git_branch_done(outcome);
                ran
            }
        }
    }
}

/// Why the repository at `root` refuses a switch now.
fn refused(busy: &BusyRoots, root: &Path, modified: Option<&[PathBuf]>) -> Option<BranchOutcome> {
    let running = busy
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(root)
        .copied();
    if let Some(running) = running {
        return Some(BranchOutcome::Busy(running));
    }
    modified
        .is_some_and(|paths| paths.iter().any(|path| path.starts_with(root)))
        .then_some(BranchOutcome::Unsaved)
}

fn failed(err: &GitError) -> BranchOutcome {
    BranchOutcome::Failed(message(err))
}

fn refs(runner: &Runner, busy: &BusyRoots, at: &StatusAt, modified: &[PathBuf]) -> BranchOutcome {
    let repo = match repo_at(runner, at) {
        Ok(Some(repo)) => repo,
        Ok(None) => return BranchOutcome::NotRepo,
        Err(err) => return failed(&err),
    };
    if let Some(refused) = refused(busy, &repo.root, Some(modified)) {
        return refused;
    }
    match runner.run(&repo.root, querion_git::REFS_ARGS, None, MAX_REFS) {
        Ok(out) => BranchOutcome::Refs {
            root: repo.root,
            refs: querion_git::parse_ref_list(&out),
        },
        Err(err) => failed(&err.into()),
    }
}

fn args(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}

/// Whether the local branch `name` exists.
fn exists(runner: &Runner, root: &Path, name: &str) -> Result<bool, GitError> {
    let line = querion_git::branch_exists_args(name);
    Ok(read_or_none(runner, root, &args(&line))?.is_some())
}

/// Where a switch to `to` goes: a remote branch with a local one of its
/// name switches to that, else to a new one tracking it.
fn target(runner: &Runner, root: &Path, to: &SwitchRef) -> Result<SwitchTo, GitError> {
    let (kind, name) = match to {
        SwitchRef::Ref { kind, name } => (*kind, name),
        SwitchRef::Commit(id) => return Ok(SwitchTo::Commit(id.clone())),
    };
    Ok(match kind {
        RefKind::Local | RefKind::Head => SwitchTo::Local(name.clone()),
        RefKind::Tag => SwitchTo::Detach(name.clone()),
        RefKind::Remote => {
            let remotes = read_or_none(runner, root, querion_git::REMOTES_ARGS)?
                .map_or_default(|out| querion_git::parse_remotes(&out));
            let names: Vec<&str> = remotes.iter().map(|remote| remote.name.as_str()).collect();
            let Some((remote, branch)) = querion_git::split_remote(name, &names) else {
                return Err(GitError::Failed(format!("{name} names no branch")));
            };
            if exists(runner, root, branch)? {
                SwitchTo::Local(branch.to_owned())
            } else {
                SwitchTo::Track {
                    remote: remote.to_owned(),
                    branch: branch.to_owned(),
                }
            }
        }
    })
}

/// `git switch` to `to`; `done` names the outcome of a success.
fn run_switch(
    runner: &Runner,
    root: &Path,
    to: &SwitchTo,
    done: fn(String) -> BranchOutcome,
) -> BranchOutcome {
    match runner.write(root, &querion_git::switch_args(to), None) {
        Ok(_) => done(to.name().to_owned()),
        Err(RunError::Failed(stderr)) => {
            let line = querion_git::switch_error(&stderr);
            warn!(
                "git switch failed: {}",
                String::from_utf8_lossy(&stderr).trim_end()
            );
            BranchOutcome::SwitchFailed(line)
        }
        Err(err) => failed(&err.into()),
    }
}

fn switch(
    runner: &Runner,
    busy: &BusyRoots,
    root: &Path,
    to: &SwitchRef,
    modified: &[PathBuf],
) -> BranchOutcome {
    if let Some(refused) = refused(busy, root, Some(modified)) {
        return refused;
    }
    let to = match target(runner, root, to) {
        Ok(to) => to,
        Err(err) => return failed(&err),
    };
    if let SwitchTo::Local(name) = &to {
        match read_or_none(runner, root, querion_git::BRANCH_ARGS) {
            Ok(Some(out)) if String::from_utf8_lossy(&out).trim_end() == name => {
                return BranchOutcome::AlreadyOn(name.clone());
            }
            Ok(_) => {}
            Err(err) => return failed(&err),
        }
    }
    run_switch(runner, root, &to, BranchOutcome::Switched)
}

fn create(runner: &Runner, busy: &BusyRoots, at: &StatusAt, name: &str) -> BranchOutcome {
    let repo = match repo_at(runner, at) {
        Ok(Some(repo)) => repo,
        Ok(None) => return BranchOutcome::NotRepo,
        Err(err) => return failed(&err),
    };
    let root = &repo.root;
    if let Some(refused) = refused(busy, root, None) {
        return refused;
    }
    if name.starts_with('-') {
        return BranchOutcome::Invalid;
    }
    let line = querion_git::check_branch_args(name);
    match runner.run(root, &line, None, MAX_REFS) {
        Ok(out) if querion_git::valid_branch(name, &out) => {}
        Ok(_) | Err(RunError::Failed(_)) => return BranchOutcome::Invalid,
        Err(err) => return failed(&err.into()),
    }
    match exists(runner, root, name) {
        Ok(true) => return BranchOutcome::Exists(name.to_owned()),
        Ok(false) => {}
        Err(err) => return failed(&err),
    }
    run_switch(
        runner,
        root,
        &SwitchTo::Create(name.to_owned()),
        BranchOutcome::Created,
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use querion_core::Rope;
    use querion_editor::RefEntry;

    use super::*;
    use crate::disk::{self, Disk};
    use crate::git::tests::{git, runner, write};
    use crate::test_dir::TestDir;

    /// A clone of a bare `origin` holding `main`, `feature/x` and the tag
    /// `v1`, with `a.txt` on each and `b.txt` only on `feature/x`.
    fn cloned(name: &str) -> (TestDir, PathBuf) {
        let dir = TestDir::new(name);
        let base = fs::canonicalize(dir.path()).unwrap_or_else(|err| panic!("{err}"));
        let origin = base.join("origin.git");
        fs::create_dir_all(&origin).unwrap_or_else(|err| panic!("{err}"));
        git(&origin, &["init", "-q", "--bare"]);
        let seed = base.join("seed");
        fs::create_dir_all(&seed).unwrap_or_else(|err| panic!("{err}"));
        git(&seed, &["init", "-q"]);
        write(&seed.join("a.txt"), "main\n");
        git(&seed, &["add", "a.txt"]);
        git(&seed, &["commit", "-qm", "first"]);
        git(&seed, &["tag", "-a", "v1", "-m", "v1"]);
        git(&seed, &["switch", "-q", "-c", "feature/x"]);
        write(&seed.join("a.txt"), "feature\n");
        write(&seed.join("b.txt"), "b\n");
        git(&seed, &["add", "a.txt", "b.txt"]);
        git(&seed, &["commit", "-qm", "feature"]);
        git(
            &seed,
            &["remote", "add", "origin", &origin.to_string_lossy()],
        );
        git(&seed, &["push", "-q", "--all", "origin"]);
        git(&seed, &["push", "-q", "--tags", "origin"]);
        git(
            &base,
            &[
                "clone",
                "-q",
                "-b",
                "main",
                &origin.to_string_lossy(),
                "mine",
            ],
        );
        (dir, base.join("mine"))
    }

    fn at(root: &Path) -> StatusAt {
        StatusAt {
            path: None,
            dir: root.to_path_buf(),
        }
    }

    fn to(kind: RefKind, name: &str) -> SwitchRef {
        SwitchRef::Ref {
            kind,
            name: name.to_owned(),
        }
    }

    fn branch(root: &Path) -> String {
        git(root, &["rev-parse", "--abbrev-ref", "HEAD"])
            .trim_end()
            .to_owned()
    }

    fn names(outcome: &BranchOutcome) -> Vec<(RefKind, String, bool)> {
        match outcome {
            BranchOutcome::Refs { refs, .. } => refs
                .iter()
                .map(|r: &RefEntry| (r.kind, r.name.clone(), r.current))
                .collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_refs_are_read_for_the_picker() {
        let (_dir, root) = cloned("branch-refs");
        let busy = BusyRoots::default();
        let outcome = refs(&runner(), &busy, &at(&root), &[]);
        let mut found = names(&outcome);
        found.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(
            found,
            [
                (RefKind::Local, "main".to_owned(), true),
                (RefKind::Remote, "origin/feature/x".to_owned(), false),
                (RefKind::Remote, "origin/main".to_owned(), false),
                (RefKind::Tag, "v1".to_owned(), false),
            ]
        );
        let outside = TestDir::new("branch-outside");
        assert_eq!(
            refs(&runner(), &busy, &at(outside.path()), &[]),
            BranchOutcome::NotRepo
        );
    }

    #[test]
    fn a_remote_branch_is_tracked_then_switched_to_by_its_local_name() {
        let (_dir, root) = cloned("branch-remote");
        let (runner, busy) = (runner().untimed(), BusyRoots::default());
        assert_eq!(
            switch(
                &runner,
                &busy,
                &root,
                &to(RefKind::Remote, "origin/feature/x"),
                &[]
            ),
            BranchOutcome::Switched("feature/x".to_owned())
        );
        assert_eq!(branch(&root), "feature/x");
        assert_eq!(
            git(
                &root,
                &["rev-parse", "--abbrev-ref", "feature/x@{upstream}"]
            )
            .trim_end(),
            "origin/feature/x"
        );
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).unwrap_or_default(),
            "feature\n"
        );
        assert_eq!(
            switch(&runner, &busy, &root, &to(RefKind::Local, "main"), &[]),
            BranchOutcome::Switched("main".to_owned())
        );
        assert_eq!(
            switch(
                &runner,
                &busy,
                &root,
                &to(RefKind::Remote, "origin/feature/x"),
                &[]
            ),
            BranchOutcome::Switched("feature/x".to_owned())
        );
        assert_eq!(branch(&root), "feature/x");
    }

    #[test]
    fn a_tag_is_switched_to_detached() {
        let (_dir, root) = cloned("branch-tag");
        let (runner, busy) = (runner().untimed(), BusyRoots::default());
        assert_eq!(
            switch(&runner, &busy, &root, &to(RefKind::Tag, "v1"), &[]),
            BranchOutcome::Switched("v1".to_owned())
        );
        assert_eq!(branch(&root), "HEAD");
        assert_eq!(
            crate::git::read_head(&runner, &root)
                .ok()
                .flatten()
                .map(|head| head.label().len()),
            Some(9)
        );
    }

    #[test]
    fn a_commit_is_switched_to_detached() {
        let (_dir, root) = cloned("branch-commit");
        let (runner, busy) = (runner().untimed(), BusyRoots::default());
        let first = git(&root, &["rev-parse", "v1^{commit}"])
            .trim_end()
            .to_owned();
        let id = querion_git::ObjectId::parse(&first).unwrap_or_else(|| panic!("{first}"));
        assert_eq!(
            switch(&runner, &busy, &root, &SwitchRef::Commit(id), &[]),
            BranchOutcome::Switched(first[..7].to_owned())
        );
        assert_eq!(branch(&root), "HEAD");
        assert_eq!(git(&root, &["rev-parse", "HEAD"]).trim_end(), first);
    }

    #[test]
    fn the_remote_of_the_current_branch_is_already_on_it() {
        let (_dir, root) = cloned("branch-already");
        let (runner, busy) = (runner().untimed(), BusyRoots::default());
        assert_eq!(
            switch(
                &runner,
                &busy,
                &root,
                &to(RefKind::Remote, "origin/main"),
                &[]
            ),
            BranchOutcome::AlreadyOn("main".to_owned())
        );
        assert_eq!(branch(&root), "main");
    }

    #[test]
    fn local_changes_in_the_way_block_the_switch_with_gits_line() {
        let (_dir, root) = cloned("branch-blocked");
        let (runner, busy) = (runner().untimed(), BusyRoots::default());
        write(&root.join("a.txt"), "edited\n");
        assert_eq!(
            switch(
                &runner,
                &busy,
                &root,
                &to(RefKind::Remote, "origin/feature/x"),
                &[]
            ),
            BranchOutcome::SwitchFailed(
                "Your local changes to the following files would be overwritten by checkout:"
                    .to_owned()
            )
        );
        assert_eq!(branch(&root), "main");
    }

    #[test]
    fn unsaved_documents_and_a_running_sync_refuse() {
        let (_dir, root) = cloned("branch-refused");
        let (runner, busy) = (runner().untimed(), BusyRoots::default());
        let modified = [root.join("a.txt")];
        assert_eq!(
            refs(&runner, &busy, &at(&root), &modified),
            BranchOutcome::Unsaved
        );
        assert_eq!(
            switch(&runner, &busy, &root, &to(RefKind::Tag, "v1"), &modified),
            BranchOutcome::Unsaved
        );
        let elsewhere = [PathBuf::from("/elsewhere/a.txt")];
        assert!(matches!(
            refs(&runner, &busy, &at(&root), &elsewhere),
            BranchOutcome::Refs { .. }
        ));
        busy.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(root.clone(), querion_git::SyncCommand::Pull);
        assert_eq!(
            switch(&runner, &busy, &root, &to(RefKind::Tag, "v1"), &[]),
            BranchOutcome::Busy(querion_git::SyncCommand::Pull)
        );
        assert_eq!(
            create(&runner, &busy, &at(&root), "new"),
            BranchOutcome::Busy(querion_git::SyncCommand::Pull)
        );
        assert_eq!(branch(&root), "main");
    }

    #[test]
    fn create_checks_the_name_and_keeps_local_changes() {
        let (_dir, root) = cloned("branch-create");
        let (runner, busy) = (runner().untimed(), BusyRoots::default());
        write(&root.join("a.txt"), "edited\n");
        for bad in ["a..b", "-x", "@{-1}", "a b", "x.lock"] {
            assert_eq!(
                create(&runner, &busy, &at(&root), bad),
                BranchOutcome::Invalid,
                "{bad}"
            );
        }
        assert_eq!(
            create(&runner, &busy, &at(&root), "main"),
            BranchOutcome::Exists("main".to_owned())
        );
        assert_eq!(
            create(&runner, &busy, &at(&root), "topic/new"),
            BranchOutcome::Created("topic/new".to_owned())
        );
        assert_eq!(branch(&root), "topic/new");
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).unwrap_or_default(),
            "edited\n"
        );
    }

    #[test]
    fn the_files_of_the_other_branch_reload_and_gone_ones_show_deleted() {
        let (_dir, root) = cloned("branch-reload");
        let (runner, busy) = (runner().untimed(), BusyRoots::default());
        assert!(matches!(
            switch(
                &runner,
                &busy,
                &root,
                &to(RefKind::Remote, "origin/feature/x"),
                &[]
            ),
            BranchOutcome::Switched(_)
        ));
        let mut editor = Editor::with_builtin_commands();
        let open = |editor: &mut Editor, file: &str| {
            let path = root.join(file);
            let text = fs::read_to_string(&path).unwrap_or_default();
            editor.open_document(Rope::from_str(&text), Some(path))
        };
        let a = open(&mut editor, "a.txt");
        let b = open(&mut editor, "b.txt");
        assert_eq!(
            switch(&runner, &busy, &root, &to(RefKind::Local, "main"), &[]),
            BranchOutcome::Switched("main".to_owned())
        );
        let mut disk = Disk::default();
        // Opened without the disk: any stamp makes the check compare them.
        for id in [a, b] {
            disk.set_stamp(
                id,
                Some(crate::file::Stamp::of(
                    &fs::metadata(&root).unwrap_or_else(|err| panic!("{err}")),
                )),
            );
        }
        let checks = disk.checks(&editor);
        disk.checked(&mut editor, disk::check(checks));
        let text = |id| {
            editor
                .document(id)
                .map_or_default(|doc| doc.text().to_string())
        };
        assert_eq!(text(a), "main\n");
        assert_eq!(text(b), "b\n");
        let modified = |id| {
            editor
                .document(id)
                .is_ok_and(querion_editor::Document::is_modified)
        };
        assert!(!modified(a));
        assert!(
            modified(b),
            "a document whose file is gone reads as modified"
        );
    }
}
