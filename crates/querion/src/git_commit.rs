//! Commit and amend jobs: writing the commit message document and
//! running `git commit` with it, one commit at a time.

use std::fs;
use std::path::{Path, PathBuf};

use log::{debug, warn};
use querion_editor::{CommitMessage, CommitOutcome, Editor, Repo, Request, StatusAt};
use querion_git::{CommentChar, Staged, Template};

use crate::activity::Loader;
use crate::git::{GitError, MAX_ANSWER, RunError, Runner, message};
use crate::git_status::repo_at;
use crate::workers::Workers;

/// A finished commit job.
#[derive(Debug)]
pub(crate) enum CommitDone {
    Message {
        seq: u64,
        result: Result<CommitMessage, String>,
    },
    Committed(CommitOutcome),
    Comments {
        seq: u64,
        result: Result<String, String>,
    },
}

/// A commit to run.
#[derive(Debug, Clone)]
struct CommitJob {
    repo: Repo,
    file: PathBuf,
    comment: String,
    amend: bool,
}

#[derive(Debug)]
pub(crate) struct CommitJobs {
    runner: Runner,
    running: bool,
    /// A commit asked for while one runs; dropped when that one commits,
    /// since its message was committed.
    waiting: Option<CommitJob>,
    loader: Loader,
}

impl CommitJobs {
    pub(crate) fn new(runner: Runner) -> Self {
        Self {
            runner,
            running: false,
            waiting: None,
            loader: Loader::default(),
        }
    }

    /// Shows what runs in `loader`.
    pub(crate) fn set_loader(&mut self, loader: Loader) {
        self.loader = loader;
    }

    /// Whether a commit runs.
    pub(crate) const fn busy(&self) -> bool {
        self.running
    }

    /// `GitCommitMessage`, `GitCommitComments` and `GitCommit`; others
    /// are ignored.
    pub(crate) fn request<T>(&mut self, workers: &Workers<T>, request: Request)
    where
        T: From<CommitDone> + Send + 'static,
    {
        let shown = matches!(request, Request::GitCommitMessage { .. })
            .then(|| self.loader.of(&request))
            .flatten();
        match request {
            Request::GitCommitMessage {
                seq,
                at,
                amend,
                open,
            } => {
                let runner = self.runner.clone();
                let started = workers.blocking_held(
                    shown,
                    move || {
                        let result =
                            write_message(&runner, &at, amend, &open).map_err(|err| message(&err));
                        T::from(CommitDone::Message { seq, result })
                    },
                    move |message| {
                        T::from(CommitDone::Message {
                            seq,
                            result: Err(message),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            Request::GitCommitComments {
                seq,
                repo,
                comment,
                amend,
            } => {
                let runner = self.runner.clone();
                let started = workers.blocking(
                    move || {
                        let result = comments(&runner, &repo, &comment, amend).map_err(|err| {
                            let message = message(&err);
                            debug!("cannot refresh the commit message: {message}");
                            message
                        });
                        T::from(CommitDone::Comments { seq, result })
                    },
                    move |message| {
                        T::from(CommitDone::Comments {
                            seq,
                            result: Err(message),
                        })
                    },
                );
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            Request::GitCommit {
                repo,
                file,
                comment,
                amend,
            } => {
                self.waiting = Some(CommitJob {
                    repo,
                    file,
                    comment,
                    amend,
                });
                self.start(workers);
            }
            _ => {}
        }
    }

    fn start<T>(&mut self, workers: &Workers<T>)
    where
        T: From<CommitDone> + Send + 'static,
    {
        if self.running {
            return;
        }
        let Some(job) = self.waiting.take() else {
            return;
        };
        let runner = self.runner.clone();
        let started = workers.blocking_held(
            self.loader.start("committing"),
            move || T::from(CommitDone::Committed(commit(&runner, &job))),
            |why| T::from(CommitDone::Committed(CommitOutcome::Failed(why))),
        );
        match started {
            Ok(()) => self.running = true,
            Err(why) => {
                warn!("{why}");
                self.waiting = None;
            }
        }
    }

    /// Hands a finished job to the editor; after a commit ran, which may
    /// have moved `HEAD`, the index and the message file, whether it
    /// committed.
    pub(crate) fn finished<T>(
        &mut self,
        editor: &mut Editor,
        workers: &Workers<T>,
        done: CommitDone,
    ) -> Option<bool>
    where
        T: From<CommitDone> + Send + 'static,
    {
        match done {
            CommitDone::Message { seq, result } => {
                editor.git_commit_message(seq, result);
                None
            }
            CommitDone::Comments { seq, result } => {
                editor.git_commit_comments(seq, result);
                None
            }
            CommitDone::Committed(outcome) => {
                self.running = false;
                let committed = matches!(outcome, CommitOutcome::Committed { .. });
                if committed {
                    self.waiting = None;
                }
                editor.git_committed(outcome);
                self.start(workers);
                Some(committed)
            }
        }
    }
}

/// Stdout of a read, `None` when it exits 1 with nothing on stderr, as
/// `git config --get` of an unset key and `rev-parse --verify --quiet`
/// of a missing ref do.
pub(crate) fn read_or_none(
    runner: &Runner,
    root: &Path,
    args: &[&str],
) -> Result<Option<Vec<u8>>, GitError> {
    match runner.run(root, args, None, MAX_ANSWER) {
        Ok(out) => Ok(Some(out)),
        Err(RunError::Failed(stderr)) if stderr.iter().all(u8::is_ascii_whitespace) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Whether a merge, cherry-pick or revert waits for its commit.
fn in_sequence(repo: &Repo) -> bool {
    querion_git::SEQUENCE_HEADS
        .iter()
        .any(|head| repo.git_dir.join(head).exists())
}

/// Writes the message document of the repository `at` names, unless
/// `open` holds its path, where it is left as it is.
///
/// # Errors
///
/// `git` missing or failing, or the file not written.
pub(crate) fn write_message(
    runner: &Runner,
    at: &StatusAt,
    amend: bool,
    open: &[PathBuf],
) -> Result<CommitMessage, GitError> {
    let Some(repo) = repo_at(runner, at)? else {
        return Ok(CommitMessage::NotRepo);
    };
    let root = repo.root.clone();
    let head = read_or_none(runner, &root, querion_git::HEAD_ARGS)?.is_some();
    if amend && !head {
        return Ok(CommitMessage::NoCommit);
    }
    let sequence = in_sequence(&repo);
    let out = runner.run(&root, querion_git::STAGED_ARGS, None, MAX_ANSWER)?;
    let staged = querion_git::parse_staged(&out)
        .ok_or_else(|| GitError::Failed("git diff gave unreadable output".to_owned()))?;
    if !amend && !sequence && staged.is_empty() {
        return Ok(CommitMessage::NothingStaged);
    }
    let comment_char = read_or_none(runner, &root, querion_git::COMMENT_CHAR_ARGS)?
        .map_or_default(|out| querion_git::parse_comment_char(&out));
    let path = repo.git_dir.join(querion_git::MESSAGE_FILE);
    if open.contains(&path) {
        let text = fs::read_to_string(&path).unwrap_or_default();
        let comment = comment_char.prefix(&querion_git::strip(&text, "#"));
        return Ok(CommitMessage::Ready {
            repo,
            path,
            comment,
        });
    }
    let (heading, last) = heading(runner, &root, head, amend)?;
    let mut known = if head {
        reflog_messages(runner, &root)
    } else {
        Vec::new()
    };
    known.extend(last.clone());
    let left = fs::read_to_string(&path).ok();
    let merge = sequence
        .then(|| fs::read_to_string(repo.git_dir.join(querion_git::MERGE_MESSAGE_FILE)).ok())
        .flatten();
    let draft = draft(
        &comment_char,
        left.as_deref(),
        merge.as_deref(),
        &known,
        last.as_deref().filter(|_| amend),
    );
    let comment = comment_char.prefix(&draft);
    let text = template_text(&draft, &comment, &heading, &staged);
    fs::write(&path, text).map_err(|err| {
        GitError::Failed(format!("cannot write {}: {err}", querion_git::MESSAGE_FILE))
    })?;
    Ok(CommitMessage::Ready {
        repo,
        path,
        comment,
    })
}

/// The heading of the message and, when `head` exists, its message.
fn heading(
    runner: &Runner,
    root: &Path,
    head: bool,
    amend: bool,
) -> Result<(String, Option<String>), GitError> {
    let last = if head {
        let out = runner.run(root, querion_git::LAST_MESSAGE_ARGS, None, MAX_ANSWER)?;
        querion_git::parse_hash_text(&out)
    } else {
        None
    };
    let branch = read_or_none(runner, root, querion_git::BRANCH_ARGS)?
        .map(|out| String::from_utf8_lossy(&out).trim_end().to_owned());
    let amending = last
        .as_ref()
        .filter(|_| amend)
        .map(|(hash, _)| hash.as_str());
    let heading = querion_git::heading(amending, branch.as_deref());
    Ok((heading, last.map(|(_, text)| text)))
}

/// The messages of the commits `HEAD` pointed to lately; none when the
/// reflog cannot be read.
fn reflog_messages(runner: &Runner, root: &Path) -> Vec<String> {
    match runner.run(root, querion_git::REFLOG_MESSAGES_ARGS, None, MAX_ANSWER) {
        Ok(out) => querion_git::parse_messages(&out),
        Err(err) => {
            debug!(
                "cannot read the reflog of {}: {}",
                root.display(),
                message(&err.into())
            );
            Vec::new()
        }
    }
}

/// The comment lines of the open message of `repo`: its heading and
/// staged files as they are now.
///
/// # Errors
///
/// `git` missing or failing.
fn comments(runner: &Runner, repo: &Repo, comment: &str, amend: bool) -> Result<String, GitError> {
    let root = &repo.root;
    let head = read_or_none(runner, root, querion_git::HEAD_ARGS)?.is_some();
    let out = runner.run(root, querion_git::STAGED_ARGS, None, MAX_ANSWER)?;
    let staged = querion_git::parse_staged(&out)
        .ok_or_else(|| GitError::Failed("git diff gave unreadable output".to_owned()))?;
    let (heading, _) = heading(runner, root, head, amend)?;
    Ok(Template {
        draft: "",
        comment,
        heading: &heading,
        staged: &staged,
    }
    .comments())
}

fn template_text(draft: &str, comment: &str, heading: &str, staged: &[Staged]) -> String {
    Template {
        draft,
        comment,
        heading,
        staged,
    }
    .text()
}

/// The text the message starts from: a draft `left` in the file by an
/// earlier attempt, kept unless it is one of the `known` messages of
/// commits `HEAD` pointed to lately, which git leaves there after each
/// commit; else the merge's message, else `amended`, the last commit's
/// message when amending, else nothing.
fn draft(
    comment_char: &CommentChar,
    left: Option<&str>,
    merge: Option<&str>,
    known: &[String],
    amended: Option<&str>,
) -> String {
    let prefix = match comment_char {
        CommentChar::Prefix(prefix) => prefix.as_str(),
        CommentChar::Auto => "#",
    };
    let left = left
        .map(|left| querion_git::strip(left, prefix))
        .filter(|left| {
            !left.is_empty()
                && !known
                    .iter()
                    .any(|known| querion_git::strip(known, prefix) == *left)
        });
    if let Some(left) = left {
        return left;
    }
    if let Some(merge) = merge {
        return merge.to_owned();
    }
    amended.unwrap_or_default().to_owned()
}

/// Runs `git commit` for `job` once no file is conflicted and the
/// message has text.
fn commit(runner: &Runner, job: &CommitJob) -> CommitOutcome {
    let root = &job.repo.root;
    match runner.run(root, querion_git::CONFLICTED_ARGS, None, MAX_ANSWER) {
        Ok(out) => {
            if let Some(path) = querion_git::parse_paths(&out).into_iter().next() {
                return CommitOutcome::Conflicted(path);
            }
        }
        Err(err) => return CommitOutcome::Failed(message(&err.into())),
    }
    let text = match fs::read_to_string(&job.file) {
        Ok(text) => text,
        Err(err) => return CommitOutcome::Failed(format!("cannot read the message: {err}")),
    };
    if querion_git::strip(&text, &job.comment).is_empty() {
        return CommitOutcome::Empty;
    }
    let args = querion_git::commit_args(&job.file, &job.comment, job.amend);
    match runner
        .untimed()
        .run_with(querion_git::COMMIT_ENV, root, &args, MAX_ANSWER)
    {
        Ok(_) => {}
        Err(RunError::Failed(stderr)) => {
            let text = String::from_utf8_lossy(&stderr);
            warn!(
                "git commit failed in {}:\n{}",
                root.display(),
                text.trim_end()
            );
            let first = text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("no message");
            return CommitOutcome::Failed(first.to_owned());
        }
        Err(err) => return CommitOutcome::Failed(message(&err.into())),
    }
    let (hash, subject) = runner
        .run(root, querion_git::COMMITTED_ARGS, None, MAX_ANSWER)
        .ok()
        .and_then(|out| querion_git::parse_hash_text(&out))
        .unwrap_or_default();
    CommitOutcome::Committed { hash, subject }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::git::tests::{git, repo_dir, runner, write};
    use crate::test_dir::TestDir;

    fn identity(root: &Path) {
        git(root, &["config", "user.name", "t"]);
        git(root, &["config", "user.email", "t@t"]);
        git(root, &["config", "commit.gpgsign", "false"]);
    }

    /// `repo_dir` with an identity of its own, for the commits the runner
    /// makes.
    fn repo(name: &str) -> (TestDir, PathBuf) {
        let (dir, root) = repo_dir(name);
        identity(&root);
        (dir, root)
    }

    fn at(root: &Path) -> StatusAt {
        StatusAt {
            path: None,
            dir: root.to_path_buf(),
        }
    }

    fn message_of(root: &Path, amend: bool) -> CommitMessage {
        write_message(&runner(), &at(root), amend, &[]).unwrap_or_else(|err| panic!("{err:?}"))
    }

    fn ready(root: &Path, amend: bool) -> (Repo, PathBuf, String) {
        match message_of(root, amend) {
            CommitMessage::Ready {
                repo,
                path,
                comment,
            } => (repo, path, comment),
            other => panic!("{other:?}"),
        }
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_else(|err| panic!("{err}"))
    }

    fn commit_with(root: &Path, text: &str, amend: bool) -> CommitOutcome {
        let (repo, file, comment) = ready(root, amend);
        fs::write(&file, text).unwrap_or_else(|err| panic!("{err}"));
        commit(
            &runner(),
            &CommitJob {
                repo,
                file,
                comment,
                amend,
            },
        )
    }

    fn hook(root: &Path, name: &str, script: &str) {
        let path = root.join(".git/hooks").join(name);
        write(&path, script);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .unwrap_or_else(|err| panic!("{err}"));
    }

    fn subject(root: &Path) -> String {
        git(root, &["log", "-1", "--format=%s"])
            .trim_end()
            .to_owned()
    }

    #[test]
    fn nothing_staged_opens_nothing() {
        let (_dir, root) = repo("commit-nothing");
        write(&root.join("a.txt"), "changed\n");
        assert_eq!(message_of(&root, false), CommitMessage::NothingStaged);
    }

    #[test]
    fn outside_a_repository_says_so() {
        let dir = TestDir::new("commit-no-repo");
        assert_eq!(message_of(dir.path(), false), CommitMessage::NotRepo);
    }

    #[test]
    fn a_new_message_lists_the_staged_files_under_the_branch() {
        let (_dir, root) = repo("commit-template");
        write(&root.join("a.txt"), "changed\n");
        write(&root.join("b.txt"), "new\n");
        git(&root, &["add", "a.txt", "b.txt"]);
        let (_, path, comment) = ready(&root, false);
        assert_eq!(comment, "#");
        assert_eq!(path, root.join(".git/COMMIT_EDITMSG"));
        let branch = git(&root, &["symbolic-ref", "--short", "HEAD"]);
        assert_eq!(
            read(&path),
            format!(
                "\n# Committing on {}\n# Staged:\n#   M a.txt\n#   A b.txt\n",
                branch.trim_end()
            )
        );
    }

    #[test]
    fn a_custom_comment_char_is_used() {
        let (_dir, root) = repo("commit-comment-char");
        git(&root, &["config", "core.commentChar", ";"]);
        write(&root.join("a.txt"), "changed\n");
        git(&root, &["add", "a.txt"]);
        let (_, path, comment) = ready(&root, false);
        assert_eq!(comment, ";");
        assert!(read(&path).contains("\n;   M a.txt\n"));
        assert_eq!(
            commit_with(&root, "Use semicolons\n\n# kept\n; dropped\n", false),
            CommitOutcome::Committed {
                hash: git(&root, &["log", "-1", "--format=%h"])
                    .trim_end()
                    .to_owned(),
                subject: "Use semicolons".to_owned(),
            }
        );
        assert_eq!(
            git(&root, &["log", "-1", "--format=%B"]).trim_end(),
            "Use semicolons\n\n# kept"
        );
    }

    #[test]
    fn a_draft_left_by_a_failed_attempt_is_kept() {
        let (_dir, root) = repo("commit-draft");
        write(&root.join("a.txt"), "changed\n");
        git(&root, &["add", "a.txt"]);
        let file = root.join(".git/COMMIT_EDITMSG");
        write(&file, "Half written\n\n# old comment\n");
        ready(&root, false);
        assert!(read(&file).starts_with("Half written\n\n# Committing on "));
    }

    #[test]
    fn the_last_commits_message_left_by_git_is_not_a_draft() {
        let (_dir, root) = repo("commit-left-by-git");
        write(&root.join("a.txt"), "changed\n");
        git(&root, &["add", "a.txt"]);
        git(&root, &["commit", "-q", "-m", "From the terminal"]);
        write(&root.join("a.txt"), "again\n");
        git(&root, &["add", "a.txt"]);
        let (_, path, _) = ready(&root, false);
        assert!(read(&path).starts_with("\n# Committing on "));
    }

    fn stage_change(root: &Path, text: &str) {
        write(&root.join("a.txt"), text);
        git(root, &["add", "a.txt"]);
    }

    fn starts_empty(root: &Path) {
        let (_, path, _) = ready(root, false);
        let text = read(&path);
        assert!(text.starts_with("\n# Committing on "), "{text:?}");
    }

    #[test]
    fn a_leftover_after_switching_to_an_older_commit_is_not_a_draft() {
        let (_dir, root) = repo("commit-left-switch");
        stage_change(&root, "changed\n");
        git(&root, &["commit", "-q", "-m", "Second"]);
        git(&root, &["checkout", "-q", "-b", "other", "HEAD~1"]);
        stage_change(&root, "other\n");
        starts_empty(&root);
        assert!(read(&root.join(".git/COMMIT_EDITMSG")).contains("# Committing on other\n"));
    }

    #[test]
    fn a_leftover_after_head_moved_without_a_commit_is_not_a_draft() {
        let (_dir, root) = repo("commit-left-moved");
        stage_change(&root, "changed\n");
        git(&root, &["commit", "-q", "-m", "Mine"]);
        let made = git(
            &root,
            &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Theirs"],
        );
        git(
            &root,
            &["update-ref", "-m", "moved", "HEAD", made.trim_end()],
        );
        assert_eq!(subject(&root), "Theirs");
        stage_change(&root, "again\n");
        starts_empty(&root);
    }

    #[test]
    fn an_earlier_commits_message_is_not_a_draft() {
        let (_dir, root) = repo("commit-left-earlier");
        stage_change(&root, "one\n");
        git(&root, &["commit", "-q", "-m", "One"]);
        stage_change(&root, "two\n");
        git(&root, &["commit", "-q", "-m", "Two"]);
        write(
            &root.join(".git/COMMIT_EDITMSG"),
            "One\n\n# Committing on main\n",
        );
        stage_change(&root, "three\n");
        starts_empty(&root);
    }

    #[test]
    fn without_a_reflog_the_last_message_is_still_not_a_draft() {
        let (_dir, root) = repo("commit-left-no-reflog");
        git(&root, &["config", "core.logAllRefUpdates", "false"]);
        fs::remove_dir_all(root.join(".git/logs")).unwrap_or_else(|err| panic!("{err}"));
        stage_change(&root, "changed\n");
        git(&root, &["commit", "-q", "-m", "Unlogged"]);
        assert!(!root.join(".git/logs/HEAD").exists());
        stage_change(&root, "again\n");
        starts_empty(&root);
    }

    fn comments_of(root: &Path, amend: bool) -> String {
        let (repo, _, comment) = ready(root, amend);
        comments(&runner(), &repo, &comment, amend).unwrap_or_else(|err| panic!("{err:?}"))
    }

    #[test]
    fn the_comments_follow_the_branch_and_the_index() {
        let (_dir, root) = repo("commit-comments");
        stage_change(&root, "changed\n");
        let (repo, _, _) = ready(&root, false);
        git(&root, &["checkout", "-q", "-b", "dev"]);
        assert_eq!(
            comments(&runner(), &repo, ";", false).unwrap_or_else(|err| panic!("{err:?}")),
            "; Committing on dev\n; Staged:\n;   M a.txt\n"
        );
        git(&root, &["reset", "-q"]);
        assert_eq!(
            comments(&runner(), &repo, "#", false).unwrap_or_else(|err| panic!("{err:?}")),
            "# Committing on dev\n# No staged changes\n"
        );
        let hash = git(&root, &["log", "-1", "--format=%h"]);
        assert_eq!(
            comments_of(&root, true),
            format!("# Amending {}\n# No staged changes\n", hash.trim_end())
        );
    }

    #[test]
    fn amend_starts_from_the_last_message_and_may_change_only_it() {
        let (_dir, root) = repo("commit-amend");
        let before = git(&root, &["rev-list", "--count", "HEAD"]);
        let (_, path, _) = ready(&root, true);
        let hash = git(&root, &["log", "-1", "--format=%h"]);
        let text = read(&path);
        assert!(
            text.starts_with(&format!(
                "{}\n\n# Amending {}\n# No staged changes\n",
                subject(&root),
                hash.trim_end()
            )),
            "{text:?}"
        );
        let outcome = commit_with(&root, "Better words\n", true);
        assert!(
            matches!(outcome, CommitOutcome::Committed { ref subject, .. } if subject == "Better words")
        );
        assert_eq!(git(&root, &["rev-list", "--count", "HEAD"]), before);
    }

    #[test]
    fn amend_takes_new_staged_changes() {
        let (_dir, root) = repo("commit-amend-staged");
        write(&root.join("b.txt"), "b\n");
        git(&root, &["add", "b.txt"]);
        assert!(matches!(
            commit_with(&root, "With b\n", true),
            CommitOutcome::Committed { .. }
        ));
        let files = git(&root, &["show", "--name-only", "--format=", "HEAD"]);
        assert!(files.lines().any(|line| line == "b.txt"), "{files}");
        assert_eq!(git(&root, &["status", "--porcelain"]), "");
    }

    #[test]
    fn an_empty_message_does_not_commit() {
        let (_dir, root) = repo("commit-empty");
        write(&root.join("a.txt"), "changed\n");
        git(&root, &["add", "a.txt"]);
        let before = git(&root, &["rev-parse", "HEAD"]);
        let (_, file, _) = ready(&root, false);
        let text = read(&file);
        assert_eq!(commit_with(&root, &text, false), CommitOutcome::Empty);
        assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
    }

    #[test]
    fn failing_hooks_give_their_first_line_and_keep_the_message() {
        let (_dir, root) = repo("commit-hooks");
        write(&root.join("a.txt"), "changed\n");
        git(&root, &["add", "a.txt"]);
        let before = git(&root, &["rev-parse", "HEAD"]);
        hook(
            &root,
            "pre-commit",
            "#!/bin/sh\necho\necho 'lint failed' >&2\necho more >&2\nexit 1\n",
        );
        assert_eq!(
            commit_with(&root, "Try\n", false),
            CommitOutcome::Failed("lint failed".to_owned())
        );
        fs::remove_file(root.join(".git/hooks/pre-commit")).unwrap_or_else(|err| panic!("{err}"));
        hook(
            &root,
            "commit-msg",
            "#!/bin/sh\necho 'bad message' >&2\nexit 1\n",
        );
        let file = root.join(".git/COMMIT_EDITMSG");
        assert_eq!(
            commit_with(&root, "Try again\n", false),
            CommitOutcome::Failed("bad message".to_owned())
        );
        assert_eq!(git(&root, &["rev-parse", "HEAD"]), before);
        assert!(read(&file).starts_with("Try again\n"));
    }

    #[test]
    fn a_hook_writing_much_does_not_block() {
        let (_dir, root) = repo("commit-loud-hook");
        write(&root.join("a.txt"), "changed\n");
        git(&root, &["add", "a.txt"]);
        hook(
            &root,
            "pre-commit",
            "#!/bin/sh\nhead -c 300000 /dev/zero | tr '\\0' x >&2\nexit 0\n",
        );
        assert!(matches!(
            commit_with(&root, "Loud\n", false),
            CommitOutcome::Committed { .. }
        ));
    }

    #[test]
    fn the_first_commit_works_and_amend_needs_one() {
        let dir = TestDir::new("commit-first");
        let root = fs::canonicalize(dir.path()).unwrap_or_else(|err| panic!("{err}"));
        git(&root, &["init", "-q"]);
        identity(&root);
        assert_eq!(message_of(&root, true), CommitMessage::NoCommit);
        write(&root.join("a.txt"), "a\n");
        git(&root, &["add", "a.txt"]);
        assert!(matches!(
            commit_with(&root, "First\n", false),
            CommitOutcome::Committed { ref subject, .. } if subject == "First"
        ));
    }

    #[test]
    fn a_merge_starts_from_its_message_and_waits_for_conflicts() {
        let (_dir, root) = repo("commit-merge");
        let main = git(&root, &["symbolic-ref", "--short", "HEAD"]);
        let main = main.trim_end();
        git(&root, &["checkout", "-q", "-b", "side"]);
        write(&root.join("a.txt"), "side\n");
        git(&root, &["commit", "-q", "-am", "Side"]);
        git(&root, &["checkout", "-q", main]);
        write(&root.join("a.txt"), "main\n");
        git(&root, &["commit", "-q", "-am", "Main"]);
        let merged = std::process::Command::new("git")
            .args(["merge", "-q", "side"])
            .current_dir(&root)
            .output()
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(!merged.status.success());
        let (_, file, _) = ready(&root, false);
        assert!(
            read(&file).starts_with("Merge branch 'side'"),
            "{}",
            read(&file)
        );
        let text = read(&file);
        assert_eq!(
            commit_with(&root, &text, false),
            CommitOutcome::Conflicted(PathBuf::from("a.txt"))
        );
        write(&root.join("a.txt"), "both\n");
        git(&root, &["add", "a.txt"]);
        let text = read(&file);
        assert!(matches!(
            commit_with(&root, &text, false),
            CommitOutcome::Committed { ref subject, .. } if subject.starts_with("Merge branch 'side'")
        ));
        assert!(!root.join(".git/MERGE_HEAD").exists());
    }

    #[test]
    fn an_open_message_is_left_as_it_is() {
        let (_dir, root) = repo("commit-open");
        write(&root.join("a.txt"), "changed\n");
        git(&root, &["add", "a.txt"]);
        let file = root.join(".git/COMMIT_EDITMSG");
        write(&file, "Typed so far");
        let found = write_message(&runner(), &at(&root), false, std::slice::from_ref(&file))
            .unwrap_or_else(|err| panic!("{err:?}"));
        assert!(matches!(found, CommitMessage::Ready { .. }));
        assert_eq!(read(&file), "Typed so far");
    }
}
