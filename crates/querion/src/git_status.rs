//! The git status picker's jobs: reading the repository's status,
//! for the picker and for the explorer's marks, and staging or
//! unstaging files, one write at a time.

use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use log::{debug, warn};
use querion_editor::{Editor, PickerId, Repo, Request, StageFile, StageOutcome, StatusAt};
use querion_git::{ADD_ARGS, REMOVE_CACHED_ARGS, RESTORE_ARGS, Status};

use crate::activity::Loader;
use crate::git::{GitError, MAX_ANSWER, RunError, Runner, discover, discover_in, message};
use crate::workers::Workers;

/// A finished status job.
#[derive(Debug)]
pub(crate) enum StatusDone {
    Read {
        seq: u64,
        result: Result<Option<(Repo, Status)>, String>,
    },
    Staged {
        unstage: bool,
        resolve: Option<String>,
        outcome: StageOutcome,
    },
    Explorer {
        read: ExplorerRead,
        result: Result<Option<(Repo, Status)>, String>,
    },
}

/// A status read for the explorer's marks.
#[derive(Debug, Clone)]
pub(crate) struct ExplorerRead {
    explorer: PickerId,
    generation: u64,
    dir: PathBuf,
}

/// A stage or unstage waiting for the running one.
#[derive(Debug, Clone)]
struct StageJob {
    repo: Repo,
    head: bool,
    unstage: bool,
    files: Vec<StageFile>,
    resolve: Option<String>,
}

#[derive(Debug)]
pub(crate) struct StatusJobs {
    runner: Runner,
    writing: bool,
    queue: VecDeque<StageJob>,
    /// Whether an explorer read runs, and the newest one waiting for it.
    exploring: bool,
    explore_next: Option<ExplorerRead>,
    loader: Loader,
}

impl StatusJobs {
    pub(crate) fn new(runner: Runner) -> Self {
        Self {
            runner,
            writing: false,
            queue: VecDeque::new(),
            exploring: false,
            explore_next: None,
            loader: Loader::default(),
        }
    }

    /// Shows what runs in `loader`.
    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.loader = loader;
    }

    pub(crate) const fn runner(&self) -> &Runner {
        &self.runner
    }

    /// `GitStatus`, `ExplorerGitStatus` and `GitStageFiles`; others are
    /// ignored.
    pub(crate) fn request<T>(&mut self, workers: &Workers<T>, request: Request)
    where
        T: From<StatusDone> + Send + 'static,
    {
        match request {
            Request::GitStatus { seq, at, glob } => {
                let runner = self.runner.clone();
                let started = workers.blocking(
                    move || {
                        let result =
                            read_status(&runner, &at, glob.as_deref()).map_err(|err| message(&err));
                        T::from(StatusDone::Read { seq, result })
                    },
                    move |message| {
                        T::from(StatusDone::Read {
                            seq,
                            result: Err(message),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            Request::GitStageFiles {
                repo,
                head,
                unstage,
                files,
                resolve,
            } => {
                self.queue.push_back(StageJob {
                    repo,
                    head,
                    unstage,
                    files,
                    resolve,
                });
                self.start(workers);
            }
            Request::ExplorerGitStatus {
                explorer,
                generation,
                dir,
            } => {
                self.explore_next = Some(ExplorerRead {
                    explorer,
                    generation,
                    dir,
                });
                self.explore(workers);
            }
            _ => {}
        }
    }

    /// Starts the waiting explorer read unless one runs.
    fn explore<T>(&mut self, workers: &Workers<T>)
    where
        T: From<StatusDone> + Send + 'static,
    {
        if self.exploring {
            return;
        }
        let Some(read) = self.explore_next.take() else {
            return;
        };
        let runner = self.runner.clone();
        let panicked = read.clone();
        let started = workers.blocking(
            move || {
                let at = StatusAt {
                    path: None,
                    dir: read.dir.clone(),
                };
                let result = read_status(&runner, &at, None).map_err(|err| message(&err));
                T::from(StatusDone::Explorer { read, result })
            },
            move |message| {
                T::from(StatusDone::Explorer {
                    read: panicked,
                    result: Err(message),
                })
            },
        );
        match started {
            Ok(()) => self.exploring = true,
            Err(message) => warn!("{message}"),
        }
    }

    /// Starts the next waiting write unless one runs.
    fn start<T>(&mut self, workers: &Workers<T>)
    where
        T: From<StatusDone> + Send + 'static,
    {
        while !self.writing {
            let Some(job) = self.queue.pop_front() else {
                return;
            };
            let runner = self.runner.clone();
            let (unstage, failed) = (job.unstage, failed_all(&job.files));
            let (resolve, panicked) = (job.resolve.clone(), job.resolve.clone());
            let label = if unstage { "unstaging" } else { "staging" };
            let started = workers.blocking_held(
                self.loader.start(label),
                move || {
                    T::from(StatusDone::Staged {
                        unstage,
                        resolve,
                        outcome: stage(&runner, &job),
                    })
                },
                move |why| {
                    T::from(StatusDone::Staged {
                        unstage,
                        resolve: panicked,
                        outcome: failed(&why),
                    })
                },
            );
            match started {
                Ok(()) => self.writing = true,
                Err(message) => warn!("{message}"),
            }
        }
    }

    /// Hands a finished job to the editor and starts the next write;
    /// true after a write, which moved the index.
    pub(crate) fn finished<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        done: StatusDone,
    ) -> bool
    where
        T: From<StatusDone> + Send + 'static,
    {
        match done {
            StatusDone::Read { seq, result } => {
                editor.git_status_result(seq, result);
                false
            }
            StatusDone::Staged {
                unstage,
                resolve,
                outcome,
            } => {
                for (path, why) in &outcome.failed {
                    warn!("git: cannot stage or unstage {}: {why}", path.display());
                }
                editor.git_files_staged(unstage, resolve.as_deref(), &outcome);
                self.writing = false;
                self.start(workers);
                true
            }
            StatusDone::Explorer { read, result } => {
                self.exploring = false;
                self.explore(workers);
                let status = match result {
                    Ok(Some(found)) => Some(found),
                    Ok(None) => {
                        debug!("explorer: no git repository at {}", read.dir.display());
                        None
                    }
                    Err(why) => {
                        debug!("explorer: cannot read the git status: {why}");
                        None
                    }
                };
                editor.explorer_git_status(read.explorer, read.generation, status);
                false
            }
        }
    }
}

/// Every file of a write that could not run, failed with `why`.
fn failed_all(files: &[StageFile]) -> impl FnOnce(&str) -> StageOutcome + Send + 'static {
    let paths: Vec<_> = files.iter().map(|file| file.path.clone()).collect();
    move |why| StageOutcome {
        done: 0,
        failed: paths
            .into_iter()
            .map(|path| (path, why.to_owned()))
            .collect(),
    }
}

/// The repository `at` names and its status, filtered by `glob`; `None`
/// outside a repository.
///
/// # Errors
///
/// `git` missing or failing.
pub(crate) fn read_status(
    runner: &Runner,
    at: &StatusAt,
    glob: Option<&str>,
) -> Result<Option<(Repo, Status)>, GitError> {
    let Some(repo) = repo_at(runner, at)? else {
        return Ok(None);
    };
    let env = if glob.is_some() {
        querion_git::GLOB_ENV
    } else {
        querion_git::ENV
    };
    let out = runner.run_with(env, &repo.root, &querion_git::status_args(glob), MAX_ANSWER)?;
    let status = querion_git::parse_status(&out)
        .ok_or_else(|| GitError::Failed("git status gave unreadable output".to_owned()))?;
    Ok(Some((repo, status)))
}

/// The repository holding `at.path`, else the one holding `at.dir`.
///
/// # Errors
///
/// `git` missing or failing.
pub(crate) fn repo_at(runner: &Runner, at: &StatusAt) -> Result<Option<Repo>, GitError> {
    let found = match &at.path {
        Some(path) => discover(runner, path)?,
        None => None,
    };
    match found {
        Some(repo) => Ok(Some(repo)),
        None => discover_in(runner, &at.dir),
    }
}

/// Stages or unstages the job's files: those without a text in one call,
/// each alone when it fails to name the ones failing; those with a text
/// as a blob of it.
fn stage(runner: &Runner, job: &StageJob) -> StageOutcome {
    let mut outcome = StageOutcome::default();
    let (plain, texts): (Vec<&StageFile>, Vec<&StageFile>) =
        job.files.iter().partition(|file| file.text.is_none());
    let args = match (job.unstage, job.head) {
        (false, _) => ADD_ARGS,
        (true, true) => RESTORE_ARGS,
        (true, false) => REMOVE_CACHED_ARGS,
    };
    let root = &job.repo.root;
    let run = |files: &[&StageFile]| {
        let paths = files
            .iter()
            .flat_map(|file| std::iter::once(&file.path).chain(&file.old))
            .map(std::path::PathBuf::as_path);
        runner.write(root, args, Some(querion_git::pathspec_input(paths)))
    };
    if !plain.is_empty() {
        match run(&plain) {
            Ok(_) => outcome.done += plain.len(),
            Err(err) if plain.len() == 1 || err == RunError::Missing => {
                let why = message(&err.into());
                outcome
                    .failed
                    .extend(plain.iter().map(|file| (file.path.clone(), why.clone())));
            }
            Err(_) => {
                for file in plain {
                    match run(&[file]) {
                        Ok(_) => outcome.done += 1,
                        Err(err) => outcome
                            .failed
                            .push((file.path.clone(), message(&err.into()))),
                    }
                }
            }
        }
    }
    for file in texts {
        let text = file.text.clone().unwrap_or_default();
        match stage_text(runner, root, &file.path, text) {
            Ok(()) => outcome.done += 1,
            Err(err) => outcome.failed.push((file.path.clone(), message(&err))),
        }
    }
    outcome
}

/// Points the index entry of `rel` at a blob of `text`, cleaned as
/// `git add` would clean the file, keeping the entry's mode; a
/// conflicted file is resolved to it.
fn stage_text(runner: &Runner, root: &Path, rel: &Path, text: Vec<u8>) -> Result<(), GitError> {
    let out = runner.run(root, &querion_git::entries_args(rel), None, MAX_ANSWER)?;
    let entries = querion_git::parse_entries(&out, rel)
        .ok_or_else(|| GitError::Failed("git ls-files gave unreadable output".to_owned()))?;
    let out = runner.write(root, &querion_git::hash_args(rel), Some(text))?;
    let oid = querion_git::parse_hash(&out)
        .ok_or_else(|| GitError::Failed("git hash-object gave unreadable output".to_owned()))?;
    let kept = [0, 2]
        .iter()
        .find_map(|&stage| entries.iter().find(|entry| entry.stage == stage))
        .or_else(|| entries.first());
    let executable =
        fs::metadata(root.join(rel)).is_ok_and(|meta| meta.permissions().mode() & 0o100 != 0);
    let mode = kept.map_or(
        if executable {
            querion_git::MODE_EXECUTABLE
        } else {
            querion_git::MODE_FILE
        },
        |entry| entry.mode.as_str(),
    );
    runner.write(root, &querion_git::update_args(mode, &oid, rel), None)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;

    use querion_editor::PreviewFile;

    use super::*;
    use crate::git::tests::{git, repo_dir, runner, write};
    use crate::test_dir::TestDir;

    fn status_of(root: &Path, glob: Option<&str>) -> Status {
        let at = StatusAt {
            path: None,
            dir: root.to_path_buf(),
        };
        read_status(&runner(), &at, glob)
            .unwrap_or_else(|err| panic!("{err:?}"))
            .unwrap_or_else(|| panic!("no repository"))
            .1
    }

    /// Each entry as `XY path`, `.` for no change.
    fn short(status: &Status) -> Vec<String> {
        let letter = |letter: Option<char>| letter.unwrap_or('.');
        status
            .entries
            .iter()
            .map(|entry| {
                let old = entry
                    .old
                    .as_ref()
                    .map_or_default(|old| format!(" <- {}", old.display()));
                format!(
                    "{}{} {}{old}",
                    letter(entry.index),
                    letter(entry.worktree),
                    entry.path.display()
                )
            })
            .collect()
    }

    fn file(path: &str) -> StageFile {
        StageFile {
            path: PathBuf::from(path),
            old: None,
            text: None,
        }
    }

    fn job(root: &Path, head: bool, unstage: bool, files: Vec<StageFile>) -> StageJob {
        StageJob {
            repo: Repo {
                root: root.to_path_buf(),
                git_dir: root.join(".git"),
                common_dir: root.join(".git"),
            },
            head,
            unstage,
            files,
            resolve: None,
        }
    }

    /// A repository with one file of each kind of change: `a.txt`
    /// modified, `b.txt` deleted, `c.txt` renamed to `d.txt` and staged,
    /// `new file.txt` untracked and `x.txt` conflicted.
    fn changed_repo() -> (TestDir, PathBuf) {
        let (dir, root) = repo_dir("git-status");
        for name in ["b.txt", "c.txt", "x.txt"] {
            write(&root.join(name), &format!("{name}\n"));
        }
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "more"]);
        git(&root, &["checkout", "-qb", "other"]);
        write(&root.join("x.txt"), "theirs\n");
        git(&root, &["commit", "-qam", "theirs"]);
        git(&root, &["checkout", "-q", "main"]);
        write(&root.join("x.txt"), "ours\n");
        git(&root, &["commit", "-qam", "ours"]);
        let merged = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "merge",
                "-q",
                "other",
            ])
            .current_dir(&root)
            .output()
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(!merged.status.success());
        write(&root.join("a.txt"), "changed\n");
        fs::remove_file(root.join("b.txt")).unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["mv", "c.txt", "d.txt"]);
        write(&root.join("new file.txt"), "new\n");
        (dir, root)
    }

    #[test]
    fn the_status_lists_every_kind_of_change() {
        let (_dir, root) = changed_repo();
        let status = status_of(&root, None);
        assert!(status.head);
        let mut listed = short(&status);
        listed.sort();
        assert_eq!(
            listed,
            [
                ".D b.txt",
                ".M a.txt",
                "?? new file.txt",
                "R. d.txt <- c.txt",
                "UU x.txt"
            ]
        );
        let at = StatusAt {
            path: Some(root.join("a.txt")),
            dir: PathBuf::from("/"),
        };
        let found = read_status(&runner(), &at, None).unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(found.map(|(repo, _)| repo.root), Some(root.clone()));
        let outside = TestDir::new("git-status-outside");
        let at = StatusAt {
            path: None,
            dir: outside.path().to_path_buf(),
        };
        assert_eq!(read_status(&runner(), &at, None), Ok(None));
    }

    #[test]
    fn a_directory_inside_the_repository_reads_its_whole_status() {
        let (_dir, root) = repo_dir("git-status-explorer");
        write(&root.join("sub/kept.txt"), "kept\n");
        write(&root.join("sub/gone.txt"), "gone\n");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "sub"]);
        write(&root.join("sub/kept.txt"), "changed\n");
        fs::remove_file(root.join("sub/gone.txt")).unwrap_or_else(|err| panic!("{err}"));
        write(&root.join("sub/staged.txt"), "staged\n");
        git(&root, &["add", "sub/staged.txt"]);
        write(&root.join("sub/deep/new.txt"), "new\n");
        let at = StatusAt {
            path: None,
            dir: root.join("sub/deep"),
        };
        let (repo, status) = read_status(&runner(), &at, None)
            .unwrap_or_else(|err| panic!("{err:?}"))
            .unwrap_or_else(|| panic!("no repository"));
        assert_eq!(repo.root, root);
        let mut listed = short(&status);
        listed.sort();
        assert_eq!(
            listed,
            [
                ".D sub/gone.txt",
                ".M sub/kept.txt",
                "?? sub/deep/new.txt",
                "A. sub/staged.txt"
            ]
        );
    }

    #[test]
    fn every_kind_stages_and_unstages() {
        let (_dir, root) = changed_repo();
        let mut renamed = file("d.txt");
        let files = vec![
            file("a.txt"),
            file("b.txt"),
            renamed.clone(),
            file("new file.txt"),
            file("x.txt"),
        ];
        let outcome = stage(&runner(), &job(&root, true, false, files));
        assert_eq!(
            outcome,
            StageOutcome {
                done: 5,
                failed: Vec::new()
            }
        );
        let mut listed = short(&status_of(&root, None));
        listed.sort();
        assert_eq!(
            listed,
            [
                "A. new file.txt",
                "D. b.txt",
                "M. a.txt",
                "M. x.txt",
                "R. d.txt <- c.txt"
            ]
        );
        renamed.old = Some(PathBuf::from("c.txt"));
        let files = vec![file("a.txt"), file("b.txt"), renamed, file("new file.txt")];
        let outcome = stage(&runner(), &job(&root, true, true, files));
        assert_eq!(outcome.done, 4);
        let mut listed = short(&status_of(&root, None));
        listed.sort();
        assert_eq!(
            listed,
            [
                ".D b.txt",
                ".D c.txt",
                ".M a.txt",
                "?? d.txt",
                "?? new file.txt",
                "M. x.txt"
            ]
        );
    }

    #[test]
    fn a_failing_file_is_named_and_the_others_still_stage() {
        let (_dir, root) = changed_repo();
        let files = vec![file("a.txt"), file("nothing.txt"), file("new file.txt")];
        let outcome = stage(&runner(), &job(&root, true, false, files));
        assert_eq!(outcome.done, 2);
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, PathBuf::from("nothing.txt"));
        assert!(
            outcome.failed[0].1.contains("did not match"),
            "{:?}",
            outcome.failed
        );
    }

    #[test]
    fn a_text_is_staged_in_place_of_the_file_keeping_its_mode() {
        let (_dir, root) = changed_repo();
        let script = root.join("run.sh");
        write(&script, "old\n");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["add", "run.sh"]);
        let shown = |path: &str| StageFile {
            path: PathBuf::from(path),
            old: None,
            text: Some(format!("shown {path}\n").into_bytes()),
        };
        let files = vec![
            shown("a.txt"),
            shown("run.sh"),
            shown("x.txt"),
            shown("brand new.txt"),
        ];
        let outcome = stage(&runner(), &job(&root, true, false, files));
        assert_eq!(
            outcome,
            StageOutcome {
                done: 4,
                failed: Vec::new()
            }
        );
        for path in ["a.txt", "run.sh", "x.txt", "brand new.txt"] {
            assert_eq!(
                git(&root, &["show", &format!(":{path}")]),
                format!("shown {path}\n")
            );
        }
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).unwrap_or_default(),
            "changed\n"
        );
        let modes = git(&root, &["ls-files", "-s", "run.sh", "x.txt"]);
        assert!(modes.starts_with("100755 "), "{modes}");
        assert_eq!(modes.lines().count(), 2, "{modes}");
    }

    #[test]
    fn a_repository_without_commits_stages_and_unstages() {
        let dir = TestDir::new("git-status-unborn");
        let root = fs::canonicalize(dir.path()).unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["init", "-q"]);
        write(&root.join("a.txt"), "a\n");
        write(&root.join("b.txt"), "b\n");
        let status = status_of(&root, None);
        assert!(!status.head);
        assert_eq!(short(&status), ["?? a.txt", "?? b.txt"]);
        let both = vec![file("a.txt"), file("b.txt")];
        assert_eq!(stage(&runner(), &job(&root, false, false, both)).done, 2);
        write(&root.join("a.txt"), "a again\n");
        assert_eq!(short(&status_of(&root, None)), ["AM a.txt", "A. b.txt"]);
        let outcome = stage(&runner(), &job(&root, false, true, vec![file("a.txt")]));
        assert_eq!(
            outcome,
            StageOutcome {
                done: 1,
                failed: Vec::new()
            }
        );
        assert_eq!(short(&status_of(&root, None)), ["A. b.txt", "?? a.txt"]);
    }

    #[test]
    fn globs_match_from_the_root() {
        let (_dir, root) = repo_dir("git-status-glob");
        for name in [
            "a.md",
            "docs/b.md",
            "docs/sub/c.md",
            "docs/x.txt",
            "src/d.rs",
        ] {
            write(&root.join(name), "x\n");
        }
        let matched = |glob: &str| {
            let mut paths = short(&status_of(&root, Some(glob)));
            paths.sort();
            paths
        };
        assert_eq!(
            matched("**/*.md"),
            ["?? a.md", "?? docs/b.md", "?? docs/sub/c.md"]
        );
        assert_eq!(matched("docs/*"), ["?? docs/b.md", "?? docs/x.txt"]);
        assert_eq!(matched("*.txt"), Vec::<String>::new());
        assert_eq!(short(&status_of(&root, None)).len(), 5);
    }

    #[test]
    fn the_preview_diff_is_staged_or_of_the_work_tree() {
        let (_dir, root) = repo_dir("git-status-diff");
        let path = root.join("a.txt");
        let text = |file: PreviewFile| match file {
            PreviewFile::Text { text, .. } => text.to_string(),
            PreviewFile::Message(message) => format!("message: {message}"),
            PreviewFile::Listing(_) => String::new(),
        };
        let diff = |staged| text(crate::preview::diff(&runner(), &root, &path, None, staged));
        assert_eq!(diff(false), "message: no changes");
        write(&path, "one\nthree\n");
        let worktree = diff(false);
        assert!(worktree.contains("\n-two\n+three\n"), "{worktree}");
        assert_eq!(diff(true), "message: no changes");
        git(&root, &["add", "a.txt"]);
        assert!(diff(true).contains("\n+three\n"));
        git(&root, &["commit", "-qm", "three"]);
        git(&root, &["mv", "a.txt", "b.txt"]);
        let renamed = text(crate::preview::diff(
            &runner(),
            &root,
            &root.join("b.txt"),
            Some(&path),
            true,
        ));
        assert!(renamed.contains("rename from a.txt"), "{renamed}");
    }
}
