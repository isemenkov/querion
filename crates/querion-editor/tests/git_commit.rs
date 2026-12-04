use std::path::{Path, PathBuf};
use std::time::Instant;

use querion_config::Languages;
use querion_core::Rope;
use querion_editor::{
    CommitMessage, CommitOutcome, DocumentId, Editor, EditorError, FileText, Invocation, Place,
    Repo, Request, StatusAt,
};

use crate::picker::{ROOT, editor};

const FILE: &str = "/w/.git/COMMIT_EDITMSG";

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
fn commit_asks_for_the_message_of_the_working_directory() {
    let mut editor = editor();
    run(&mut editor, "git_commit").unwrap_or_else(|err| panic!("{err}"));
    let (_, at, amend, open) = asked(&mut editor);
    assert_eq!(at.dir, PathBuf::from(ROOT));
    assert!(!amend);
    assert_eq!(open, Vec::<PathBuf>::new());
    run(&mut editor, "git_commit_amend").unwrap_or_else(|err| panic!("{err}"));
    assert!(asked(&mut editor).2);
}

#[test]
fn refusals_become_the_message() {
    let mut editor = editor();
    for (answer, message) in [
        (Ok(CommitMessage::NothingStaged), "nothing staged"),
        (Ok(CommitMessage::NoCommit), "no commit to amend"),
        (Ok(CommitMessage::NotRepo), "not a git repository"),
        (
            Err("git not found".to_owned()),
            "cannot start a commit: git not found",
        ),
    ] {
        run(&mut editor, "git_commit").unwrap_or_else(|err| panic!("{err}"));
        let (seq, _, _, _) = asked(&mut editor);
        assert!(editor.git_commit_message(seq, answer));
        assert_eq!(editor.message(), Some(message));
        assert_eq!(editor.take_requests(), []);
    }
}

#[test]
fn only_the_newest_answer_is_taken() {
    let mut editor = editor();
    run(&mut editor, "git_commit").unwrap_or_else(|err| panic!("{err}"));
    let (old, _, _, _) = asked(&mut editor);
    run(&mut editor, "git_commit").unwrap_or_else(|err| panic!("{err}"));
    let (new, _, _, _) = asked(&mut editor);
    assert!(!editor.git_commit_message(old, Ok(ready())));
    assert!(editor.git_commit_message(new, Ok(ready())));
}

#[test]
fn saving_the_message_commits_and_other_saves_do_not() {
    let mut editor = editor();
    let other = editor.open_file(
        PathBuf::from("/w/a.txt"),
        FileText::new(Rope::from_str("a\n")),
        Place::Focused,
    );
    let message = opened(&mut editor, "git_commit_amend");
    assert!(editor.is_commit_message(message));
    assert!(!editor.is_commit_message(other));
    editor.commit_saved(other);
    assert_eq!(commits(&mut editor), []);
    editor.commit_saved(message);
    assert_eq!(
        commits(&mut editor),
        [(repo(), PathBuf::from(FILE), ";".to_owned(), true)]
    );
}

#[test]
fn a_commit_closes_the_message_and_says_what_it_made() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    editor.commit_saved(message);
    editor.git_committed(CommitOutcome::Committed {
        hash: "abc1234".to_owned(),
        subject: "Fix it".to_owned(),
    });
    assert_eq!(editor.message(), Some("committed abc1234 Fix it"));
    assert!(editor.document(message).is_err());
    assert!(!editor.is_commit_message(message));
}

#[test]
fn a_commit_closing_the_last_document_shows_the_dashboard() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    assert_eq!(editor.documents().count(), 1);
    editor.commit_saved(message);
    editor.git_committed(CommitOutcome::Committed {
        hash: "abc1234".to_owned(),
        subject: "Fix it".to_owned(),
    });
    assert!(editor.dashboard().is_some());
    editor.settle_dashboard();
    assert!(editor.dashboard().is_some());
    assert_eq!(editor.message(), Some("committed abc1234 Fix it"));
}

#[test]
fn a_failed_commit_keeps_the_message_open() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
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
        editor.commit_saved(message);
        editor.git_committed(outcome);
        assert_eq!(editor.message(), Some(said));
        assert!(editor.is_commit_message(message));
        assert_eq!(editor.focused_view().document(), message);
    }
}

#[test]
fn an_open_message_is_named_to_the_job_and_kept() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    run(&mut editor, "git_commit_amend").unwrap_or_else(|err| panic!("{err}"));
    let (seq, _, _, open) = asked(&mut editor);
    assert_eq!(open, [PathBuf::from(FILE)]);
    let answer = CommitMessage::Ready {
        repo: repo(),
        path: PathBuf::from(FILE),
        comment: "#".to_owned(),
    };
    assert!(editor.git_commit_message(seq, Ok(answer)));
    editor.take_requests();
    editor.commit_saved(message);
    assert_eq!(
        commits(&mut editor),
        [(repo(), PathBuf::from(FILE), ";".to_owned(), true)]
    );
}

#[test]
fn the_message_breadcrumbs_name_the_job_without_its_path() {
    let mut editor = editor();
    opened(&mut editor, "git_commit");
    let crumbs = editor
        .breadcrumbs(editor.focused())
        .unwrap_or_else(|| panic!("no breadcrumbs"));
    assert_eq!(crumbs.file, "commit");
    assert_eq!((crumbs.dirs.len(), crumbs.icon), (0, None));
}

#[test]
fn the_message_takes_the_git_commit_language_when_configured() {
    let mut editor = editor();
    let user = Languages::parse(
        "[[language]]\nname = \"git-commit\"\ngrammar = \"toml\"\nfile-types = [\"gitcommit\"]\n",
        Path::new("languages.toml"),
        &["json", "rust", "toml"],
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_languages(Languages::builtin().merged(&user));
    let message = opened(&mut editor, "git_commit");
    let language = editor
        .document(message)
        .map(|doc| doc.language().map(str::to_owned));
    assert_eq!(language, Ok(Some("git-commit".to_owned())));
}

#[test]
fn the_message_is_plain_without_the_language() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    let language = editor
        .document(message)
        .map(|doc| doc.language().map(str::to_owned));
    assert_eq!(language, Ok(None));
}

/// The refresh asked for, as `(seq, comment, amend)`.
fn refreshed(editor: &mut Editor) -> (u64, String, bool) {
    let mut asked: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitCommitComments {
                seq,
                repo: asked,
                comment,
                amend,
            } => {
                assert_eq!(asked, repo());
                Some((seq, comment, amend))
            }
            _ => None,
        })
        .collect();
    assert_eq!(asked.len(), 1, "{asked:?}");
    asked.remove(0)
}

fn saves(requests: &[Request]) -> Vec<querion_core::Revision> {
    requests
        .iter()
        .filter_map(|request| match request {
            Request::Save { revision, .. } => Some(*revision),
            _ => None,
        })
        .collect()
}

fn text_of(editor: &Editor, document: DocumentId) -> String {
    editor
        .document(document)
        .map_or_else(|err| panic!("{err}"), |doc| doc.text().to_string())
}

fn modified(editor: &Editor, document: DocumentId) -> bool {
    editor
        .document(document)
        .map_or_else(|err| panic!("{err}"), querion_editor::Document::is_modified)
}

const DEV: &str = "; Committing on dev\n; Staged:\n;   M a.txt\n";

fn typed(editor: &mut Editor, text: &str) {
    run(editor, "insert_mode").unwrap_or_else(|err| panic!("{err}"));
    editor
        .insert_text(text, Instant::now())
        .unwrap_or_else(|err| panic!("{err}"));
    run(editor, "normal_mode").unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
}

#[test]
fn an_unmodified_message_takes_new_comments_and_is_saved_without_committing() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    editor.take_requests();
    editor.refresh_commit_comments();
    let (seq, comment, amend) = refreshed(&mut editor);
    assert_eq!((comment.as_str(), amend), (";", false));
    editor.set_message("before");
    assert!(editor.git_commit_comments(seq, Ok(DEV.to_owned())));
    assert_eq!(text_of(&editor, message), format!("\n{DEV}"));
    let requests = editor.take_requests();
    let saved = saves(&requests);
    assert_eq!(saved.len(), 1, "{requests:?}");
    editor
        .mark_saved(message, saved[0])
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_message("COMMIT_EDITMSG saved");
    editor.commit_saved(message);
    assert_eq!(commits(&mut editor), []);
    assert!(!modified(&editor, message));
    assert_eq!(editor.message(), Some("before"));
    editor.commit_saved(message);
    assert_eq!(commits(&mut editor).len(), 1);
}

#[test]
fn a_save_asked_while_the_refresh_saves_commits() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    editor.take_requests();
    editor.refresh_commit_comments();
    let (seq, _, _) = refreshed(&mut editor);
    assert!(editor.git_commit_comments(seq, Ok(DEV.to_owned())));
    editor.take_requests();
    run(&mut editor, "write").unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    editor.commit_saved(message);
    assert_eq!(commits(&mut editor).len(), 1);
}

#[test]
fn a_modified_message_takes_new_comments_and_stays_modified() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    typed(&mut editor, "Fix");
    let cursor = editor.focused_view().selection().primary();
    editor.refresh_commit_comments();
    let (seq, _, _) = refreshed(&mut editor);
    assert!(editor.git_commit_comments(seq, Ok(DEV.to_owned())));
    assert_eq!(text_of(&editor, message), format!("Fix\n{DEV}"));
    assert!(modified(&editor, message));
    assert_eq!(saves(&editor.take_requests()), []);
    assert_eq!(editor.focused_view().selection().primary(), cursor);
    run(&mut editor, "undo").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(text_of(&editor, message), "Fix\n; Committing on main\n");
}

#[test]
fn stale_and_unchanged_comments_change_nothing() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    editor.take_requests();
    editor.refresh_commit_comments();
    let (old, _, _) = refreshed(&mut editor);
    editor.refresh_commit_comments();
    let (new, _, _) = refreshed(&mut editor);
    assert!(!editor.git_commit_comments(old, Ok(DEV.to_owned())));
    let version = editor
        .document(message)
        .map_or_else(|err| panic!("{err}"), querion_editor::Document::version);
    assert!(editor.git_commit_comments(new, Ok("; Committing on main\n".to_owned())));
    assert_eq!(
        editor
            .document(message)
            .map(querion_editor::Document::version),
        Ok(version)
    );
    assert_eq!(saves(&editor.take_requests()), []);
    assert!(!modified(&editor, message));
}

#[test]
fn a_message_without_its_heading_is_left_alone() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    run(&mut editor, "select_all").unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "delete_selection").unwrap_or_else(|err| panic!("{err}"));
    typed(&mut editor, "Fix\n; mine\n");
    editor.refresh_commit_comments();
    let (seq, _, _) = refreshed(&mut editor);
    assert!(editor.git_commit_comments(seq, Ok(DEV.to_owned())));
    assert_eq!(text_of(&editor, message), "Fix\n; mine\n");
}

#[test]
fn amend_on_an_open_message_refreshes_it_as_an_amend() {
    let mut editor = editor();
    opened(&mut editor, "git_commit");
    editor.take_requests();
    run(&mut editor, "git_commit_amend").unwrap_or_else(|err| panic!("{err}"));
    let (seq, _, _, _) = asked(&mut editor);
    assert!(editor.git_commit_message(seq, Ok(ready())));
    let (_, comment, amend) = refreshed(&mut editor);
    assert_eq!((comment.as_str(), amend), (";", true));
}

#[test]
fn no_refresh_is_asked_while_the_message_commits() {
    let mut editor = editor();
    let message = opened(&mut editor, "git_commit");
    editor.take_requests();
    editor.refresh_commit_comments();
    let (seq, _, _) = refreshed(&mut editor);
    editor.commit_saved(message);
    editor.take_requests();
    assert!(editor.git_commit_comments(seq, Ok(DEV.to_owned())));
    assert_eq!(text_of(&editor, message), "\n; Committing on main\n");
    editor.refresh_commit_comments();
    assert_eq!(editor.take_requests(), []);
    editor.git_committed(CommitOutcome::Failed("hook".to_owned()));
    editor.refresh_commit_comments();
    refreshed(&mut editor);
}

#[test]
fn no_refresh_without_an_open_message() {
    let mut editor = editor();
    editor.refresh_commit_comments();
    assert_eq!(editor.take_requests(), []);
    assert_eq!(editor.commit_repo(), None);
    opened(&mut editor, "git_commit");
    assert_eq!(editor.commit_repo(), Some(&repo()));
}
