use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use glyph_config::{Experiments, Languages};
use glyph_core::Rope;
use glyph_editor::{
    CommitMessage, CommitOutcome, DocumentId, Editor, EditorError, FileText, GIT, Invocation,
    Place, Repo, Request, StatusAt,
};

use crate::picker::{ROOT, editor};

const FILE: &str = "/w/.git/COMMIT_EDITMSG";

fn on() -> Editor {
    let mut editor = editor();
    let mut experiments = Experiments::default();
    assert!(experiments.set(GIT, true));
    editor.set_experiments(experiments);
    editor
}

fn repo() -> Repo {
    Repo {
        root: PathBuf::from(ROOT),
        git_dir: PathBuf::from("/w/.git"),
        common_dir: PathBuf::from("/w/.git"),
    }
}

fn run(editor: &mut Editor, name: &str) -> Result<(), EditorError> {
    editor.run(name, Invocation::new(Instant::now()))
}

/// The message asked for, as `(seq, at, amend, open)`.
fn asked(editor: &mut Editor) -> (u64, StatusAt, bool, Vec<PathBuf>) {
    let mut asked: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitCommitMessage {
                seq,
                at,
                amend,
                open,
            } => Some((seq, at, amend, open)),
            _ => None,
        })
        .collect();
    assert_eq!(asked.len(), 1, "{asked:?}");
    asked.remove(0)
}

fn ready() -> CommitMessage {
    CommitMessage::Ready {
        repo: repo(),
        path: PathBuf::from(FILE),
        comment: ";".to_owned(),
    }
}

/// Runs `name`, answers it ready and opens the file as the binary does.
fn opened(editor: &mut Editor, name: &str) -> DocumentId {
    run(editor, name).unwrap_or_else(|err| panic!("{err}"));
    let (seq, _, _, _) = asked(editor);
    assert!(editor.git_commit_message(seq, Ok(ready())));
    let requests = editor.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            Request::Open { path, place: Place::Focused } if path == Path::new(FILE)
        )),
        "{requests:?}"
    );
    let text = FileText::new(Rope::from_str("\n; Committing on main\n"));
    editor.open_file(PathBuf::from(FILE), text, Place::Focused)
}

fn commits(editor: &mut Editor) -> Vec<(Repo, PathBuf, String, bool)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitCommit {
                repo,
                file,
                comment,
                amend,
            } => Some((repo, file, comment, amend)),
            _ => None,
        })
        .collect()
}

#[test]
fn commands_are_off_without_the_experiment() {
    let mut editor = editor();
    for name in ["exp_git_commit", "exp_git_commit_amend"] {
        assert_eq!(
            run(&mut editor, name),
            Err(EditorError::ExperimentOff(GIT.to_owned()))
        );
    }
}

#[test]
fn commit_asks_for_the_message_of_the_working_directory() {
    let mut editor = on();
    run(&mut editor, "exp_git_commit").unwrap_or_else(|err| panic!("{err}"));
    let (_, at, amend, open) = asked(&mut editor);
    assert_eq!(at.dir, PathBuf::from(ROOT));
    assert!(!amend);
    assert_eq!(open, Vec::<PathBuf>::new());
    run(&mut editor, "exp_git_commit_amend").unwrap_or_else(|err| panic!("{err}"));
    assert!(asked(&mut editor).2);
}

#[test]
fn refusals_become_the_message() {
    let mut editor = on();
    for (answer, message) in [
        (Ok(CommitMessage::NothingStaged), "nothing staged"),
        (Ok(CommitMessage::NoCommit), "no commit to amend"),
        (Ok(CommitMessage::NotRepo), "not a git repository"),
        (
            Err("git not found".to_owned()),
            "cannot start a commit: git not found",
        ),
    ] {
        run(&mut editor, "exp_git_commit").unwrap_or_else(|err| panic!("{err}"));
        let (seq, _, _, _) = asked(&mut editor);
        assert!(editor.git_commit_message(seq, answer));
        assert_eq!(editor.message(), Some(message));
        assert_eq!(editor.take_requests(), []);
    }
}

#[test]
fn only_the_newest_answer_is_taken() {
    let mut editor = on();
    run(&mut editor, "exp_git_commit").unwrap_or_else(|err| panic!("{err}"));
    let (old, _, _, _) = asked(&mut editor);
    run(&mut editor, "exp_git_commit").unwrap_or_else(|err| panic!("{err}"));
    let (new, _, _, _) = asked(&mut editor);
    assert!(!editor.git_commit_message(old, Ok(ready())));
    assert!(editor.git_commit_message(new, Ok(ready())));
}

#[test]
fn saving_the_message_commits_and_other_saves_do_not() {
    let mut editor = on();
    let other = editor.open_file(
        PathBuf::from("/w/a.txt"),
        FileText::new(Rope::from_str("a\n")),
        Place::Focused,
    );
    let message = opened(&mut editor, "exp_git_commit_amend");
    assert!(editor.is_commit_message(message));
    assert!(!editor.is_commit_message(other));
    editor.commit_saved(other, Instant::now());
    assert_eq!(commits(&mut editor), []);
    editor.commit_saved(message, Instant::now());
    assert_eq!(
        commits(&mut editor),
        [(repo(), PathBuf::from(FILE), ";".to_owned(), true)]
    );
}

#[test]
fn a_running_commit_says_so_after_a_moment() {
    let mut editor = on();
    let message = opened(&mut editor, "exp_git_commit");
    let now = Instant::now();
    editor.commit_saved(message, now);
    let due = editor.deadline().unwrap_or_else(|| panic!("no deadline"));
    assert!(due <= now + Duration::from_millis(200));
    editor.tick(now);
    assert_ne!(editor.message(), Some("committing…"));
    editor.tick(now + Duration::from_millis(200));
    assert_eq!(editor.message(), Some("committing…"));
    assert_eq!(editor.deadline(), None);
}

#[test]
fn a_commit_closes_the_message_and_says_what_it_made() {
    let mut editor = on();
    let message = opened(&mut editor, "exp_git_commit");
    editor.commit_saved(message, Instant::now());
    editor.git_committed(CommitOutcome::Committed {
        hash: "abc1234".to_owned(),
        subject: "Fix it".to_owned(),
    });
    assert_eq!(editor.message(), Some("committed abc1234 Fix it"));
    assert!(editor.document(message).is_err());
    assert!(!editor.is_commit_message(message));
}

#[test]
fn a_failed_commit_keeps_the_message_open() {
    let mut editor = on();
    let message = opened(&mut editor, "exp_git_commit");
    for (outcome, said) in [
        (CommitOutcome::Empty, "empty message, not committed"),
        (
            CommitOutcome::Failed("lint failed".to_owned()),
            "commit failed: lint failed",
        ),
        (
            CommitOutcome::Conflicted(PathBuf::from("src/a.rs")),
            "resolve conflicts first: src/a.rs",
        ),
    ] {
        editor.commit_saved(message, Instant::now());
        editor.git_committed(outcome);
        assert_eq!(editor.message(), Some(said));
        assert!(editor.is_commit_message(message));
        assert_eq!(editor.focused_view().document(), message);
    }
}

#[test]
fn an_open_message_is_named_to_the_job_and_kept() {
    let mut editor = on();
    let message = opened(&mut editor, "exp_git_commit");
    run(&mut editor, "exp_git_commit_amend").unwrap_or_else(|err| panic!("{err}"));
    let (seq, _, _, open) = asked(&mut editor);
    assert_eq!(open, [PathBuf::from(FILE)]);
    let answer = CommitMessage::Ready {
        repo: repo(),
        path: PathBuf::from(FILE),
        comment: "#".to_owned(),
    };
    assert!(editor.git_commit_message(seq, Ok(answer)));
    editor.take_requests();
    editor.commit_saved(message, Instant::now());
    assert_eq!(
        commits(&mut editor),
        [(repo(), PathBuf::from(FILE), ";".to_owned(), true)]
    );
}

#[test]
fn the_message_takes_the_git_commit_language_when_configured() {
    let mut editor = on();
    let user = Languages::parse(
        "[[language]]\nname = \"git-commit\"\ngrammar = \"toml\"\nfile-types = [\"gitcommit\"]\n",
        Path::new("languages.toml"),
        &["json", "rust", "toml"],
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_languages(Languages::builtin().merged(&user));
    let message = opened(&mut editor, "exp_git_commit");
    let language = editor
        .document(message)
        .map(|doc| doc.language().map(str::to_owned));
    assert_eq!(language, Ok(Some("git-commit".to_owned())));
}

#[test]
fn the_message_is_plain_without_the_language() {
    let mut editor = on();
    let message = opened(&mut editor, "exp_git_commit");
    let language = editor
        .document(message)
        .map(|doc| doc.language().map(str::to_owned));
    assert_eq!(language, Ok(None));
}

#[test]
fn saves_with_the_experiment_off_commit_nothing() {
    let mut editor = on();
    let message = opened(&mut editor, "exp_git_commit");
    editor.set_experiments(Experiments::default());
    editor.commit_saved(message, Instant::now());
    assert_eq!(commits(&mut editor), []);
}
