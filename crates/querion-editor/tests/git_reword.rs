use std::path::{Path, PathBuf};

use querion_config::Languages;
use querion_core::Rope;
use querion_editor::{
    Commit, DocumentId, Editor, FileText, LogStart, Place, PromptKind, RefsFor, RefsState, Request,
    Reword, RewordHead, RewordMessage, RewordOutcome, RewordRefusal, SharedGraph, SyncCommand,
};
use querion_git::{ObjectId, Operation};

use crate::git_log::{Feed, chain, cursor_line, id, keyed, opened, repo, run, type_keys};

const FILE: &str = "/r/.git/REWORD_EDITMSG";

/// The log of `c2`, `c1`, `c0` (ids 3, 2, 1), `HEAD` on `c2`.
fn log() -> (Editor, u64) {
    let mut editor = keyed("");
    let (load, graph) = opened(&mut editor);
    Feed::new(graph).send(&mut editor, load, &chain(3), true);
    editor.take_requests();
    (editor, load)
}

/// The message asked for, as `(seq, id, confirmed)`.
fn asked(editor: &mut Editor) -> (u64, ObjectId, bool) {
    let mut asked: Vec<_> = editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitRewordMessage {
                seq,
                repo: of,
                id,
                confirmed,
            } => {
                assert_eq!(of, repo());
                Some((seq, id, confirmed))
            }
            _ => None,
        })
        .collect();
    assert_eq!(asked.len(), 1, "{asked:?}");
    asked.remove(0)
}

fn reword(of: usize) -> Reword {
    Reword {
        repo: repo(),
        id: id(of),
        file: PathBuf::from(FILE),
        comment: "#".to_owned(),
        head: RewordHead {
            id: id(3),
            branch: Some("refs/heads/main".to_owned()),
        },
    }
}

/// Answers the message asked for and opens its file as the binary does.
fn answer(editor: &mut Editor) -> DocumentId {
    let (seq, of, _) = asked(editor);
    let message = RewordMessage::Ready(Reword {
        id: of,
        ..reword(1)
    });
    assert!(editor.git_reword_message(seq, Ok(message)));
    let requests = editor.take_requests();
    assert!(
        requests.iter().any(|request| matches!(
            request,
            Request::Open { path, place: Place::Focused } if path == Path::new(FILE)
        )),
        "{requests:?}"
    );
    let text = FileText::new(Rope::from_str("c1\n\n# Rewording 0000000 on main\n"));
    editor.open_file(PathBuf::from(FILE), text, Place::Focused)
}

/// The log with the message of `c1` open over it.
fn message() -> (Editor, u64, DocumentId) {
    let (mut editor, load) = log();
    type_keys(&mut editor, "j R");
    let document = answer(&mut editor);
    (editor, load, document)
}

fn rewords(editor: &mut Editor) -> Vec<Reword> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitReword(reword) => Some(*reword),
            _ => None,
        })
        .collect()
}

/// `c1` and `c2` became the commits 12 and 13.
fn reworded() -> RewordOutcome {
    RewordOutcome::Reworded {
        subject: "Better".to_owned(),
        moved: vec![(id(2), id(12)), (id(3), id(13))],
    }
}

/// The log after `reworded`.
fn rewritten() -> Vec<Commit> {
    let mut commits = chain(3);
    commits[0].id = id(13);
    commits[0].parents = vec![id(12)];
    commits[1].id = id(12);
    commits
}

fn refs(head: usize) -> RefsState {
    RefsState {
        refs: Vec::new(),
        head: Some(id(head)),
    }
}

/// Reads the refs again with `HEAD` at `head`; the reload it asks for.
fn refreshed(editor: &mut Editor, load: u64, head: usize) -> (u64, SharedGraph) {
    editor.refresh_git_log();
    editor.take_requests();
    assert!(editor.git_log_refs(load, RefsFor::Refresh, Ok(refs(head))));
    editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitLogLoad {
                load,
                start: LogStart::Repo(_),
                graph,
                ..
            } => Some((load, graph)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no reload"))
}

fn shows_log(editor: &Editor) -> bool {
    Some(editor.focused_view().document()) == editor.git_log_document()
}

#[test]
fn the_commit_under_the_cursor_is_asked_for() {
    let (mut editor, _) = log();
    type_keys(&mut editor, "j R");
    let (_, of, confirmed) = asked(&mut editor);
    assert_eq!(of, id(2));
    assert!(!confirmed);
}

#[test]
fn refusals_become_the_message() {
    let mut editor = keyed("");
    run(&mut editor, "git_log_reword").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.message(), Some("not in the git log"));
    let (mut editor, _) = log();
    let refused = |refusal| Ok(RewordMessage::Refused(refusal));
    for (answer, said) in [
        (
            refused(RewordRefusal::NotOnBranch),
            "0000000 is not on the current branch",
        ),
        (
            refused(RewordRefusal::Operation(Operation::CherryPick)),
            "finish the cherry-pick first",
        ),
        (
            refused(RewordRefusal::Busy(SyncCommand::Pull)),
            "pull is running",
        ),
        (
            Err("git not found".to_owned()),
            "cannot start a reword: git not found",
        ),
    ] {
        type_keys(&mut editor, "R");
        let (seq, _, _) = asked(&mut editor);
        assert!(editor.git_reword_message(seq, answer));
        assert_eq!(editor.message(), Some(said));
        assert_eq!(editor.take_requests(), []);
    }
}

#[test]
fn only_the_newest_answer_is_taken() {
    let (mut editor, _) = log();
    type_keys(&mut editor, "R");
    let (old, _, _) = asked(&mut editor);
    type_keys(&mut editor, "j R");
    let (new, _, _) = asked(&mut editor);
    let ready = || Ok(RewordMessage::Ready(reword(2)));
    assert!(!editor.git_reword_message(old, ready()));
    assert!(editor.git_reword_message(new, ready()));
    assert!(!editor.git_reword_message(new, ready()), "taken once");
}

#[test]
fn a_pushed_commit_asks_before_its_message_opens() {
    let (mut editor, _) = log();
    let ask = |editor: &mut Editor| {
        type_keys(editor, "R");
        let (seq, _, _) = asked(editor);
        assert!(editor.git_reword_message(seq, Ok(RewordMessage::Pushed)));
    };
    ask(&mut editor);
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::GitReword {
            repo: repo(),
            id: id(3),
        })
    );
    assert_eq!(
        editor.prompt().map(querion_editor::Prompt::label),
        Some("0000000 is already pushed; rewrite it? (y/n)")
    );
    type_keys(&mut editor, "n");
    assert_eq!(editor.prompt(), None);
    assert_eq!(editor.take_requests(), []);
    ask(&mut editor);
    type_keys(&mut editor, "y");
    let (_, of, confirmed) = asked(&mut editor);
    assert_eq!(of, id(3));
    assert!(confirmed);
}

#[test]
fn an_open_message_is_shown_again_not_written() {
    let (mut editor, _, document) = message();
    let log = editor.git_log_document().unwrap_or_else(|| panic!());
    editor
        .show_document(log)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(cursor_line(&editor), 1);
    type_keys(&mut editor, "R");
    assert_eq!(editor.focused_view().document(), document);
    assert_eq!(editor.message(), None);
    editor
        .show_document(log)
        .unwrap_or_else(|err| panic!("{err}"));
    type_keys(&mut editor, "j R");
    assert_eq!(editor.focused_view().document(), document);
    assert_eq!(editor.message(), Some("already rewording 0000000"));
    assert!(
        !editor
            .take_requests()
            .iter()
            .any(|request| matches!(request, Request::GitRewordMessage { .. }))
    );
}

#[test]
fn a_left_over_message_file_is_closed_unless_it_was_edited() {
    let (mut editor, _) = log();
    let log = editor.git_log_document().unwrap_or_else(|| panic!());
    let open = |editor: &mut Editor| {
        let text = FileText::new(Rope::from_str("old\n"));
        let id = editor.open_file(PathBuf::from(FILE), text, Place::Focused);
        assert!(!editor.is_reword_message(id));
        id
    };
    let left = open(&mut editor);
    editor
        .show_document(log)
        .unwrap_or_else(|err| panic!("{err}"));
    type_keys(&mut editor, "R");
    asked(&mut editor);
    assert!(editor.document(left).is_err());
    open(&mut editor);
    type_keys(&mut editor, "i x esc");
    editor
        .show_document(log)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    type_keys(&mut editor, "R");
    assert_eq!(editor.message(), Some("save or close REWORD_EDITMSG first"));
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn saving_the_message_rewords_and_other_saves_do_not() {
    let (mut editor, _, document) = message();
    assert!(editor.is_reword_message(document));
    assert!(!editor.is_commit_message(document));
    assert_eq!(editor.git_message_name(document), Some("reword"));
    let other = editor.open_file(
        PathBuf::from("/r/a.txt"),
        FileText::new(Rope::from_str("a\n")),
        Place::Focused,
    );
    assert_eq!(editor.git_message_name(other), None);
    editor.commit_saved(other);
    assert_eq!(rewords(&mut editor), []);
    editor.commit_saved(document);
    let requests = editor.take_requests();
    assert!(
        !requests
            .iter()
            .any(|request| matches!(request, Request::GitCommit { .. })),
        "{requests:?}"
    );
    assert!(requests.contains(&Request::GitReword(Box::new(reword(2)))));
}

#[test]
fn a_failed_reword_keeps_the_message_open() {
    let (mut editor, _, document) = message();
    for (outcome, said) in [
        (RewordOutcome::Empty, "empty message, not reworded"),
        (RewordOutcome::Unchanged, "message unchanged"),
        (RewordOutcome::Moved, "the branch moved, reword again"),
        (
            RewordOutcome::Failed("bad message".to_owned()),
            "reword failed: bad message",
        ),
        (
            RewordOutcome::Refused(RewordRefusal::Operation(Operation::Merge)),
            "finish the merge first",
        ),
    ] {
        editor.commit_saved(document);
        editor.git_reworded(Path::new(FILE), outcome);
        assert_eq!(editor.message(), Some(said));
        assert!(editor.is_reword_message(document));
        assert_eq!(editor.focused_view().document(), document);
    }
}

#[test]
fn a_reword_closes_the_message_and_the_log_goes_to_the_new_commit() {
    let (mut editor, load, document) = message();
    editor.commit_saved(document);
    editor.take_requests();
    editor.git_reworded(Path::new(FILE), reworded());
    assert_eq!(
        editor.message(),
        Some("reworded 0000000, 2 commits rewritten")
    );
    assert!(editor.document(document).is_err());
    assert!(shows_log(&editor));
    assert_eq!(cursor_line(&editor), 1);
    let (load, graph) = refreshed(&mut editor, load, 13);
    let mut commits = rewritten();
    commits.insert(
        0,
        Commit {
            id: id(20),
            parents: vec![id(13)],
            ..commits[0].clone()
        },
    );
    Feed::new(graph)
        .with_refs(refs(13))
        .send(&mut editor, load, &commits, true);
    assert_eq!(cursor_line(&editor), 2);
}

#[test]
fn a_head_reword_says_its_subject() {
    let (mut editor, _, _) = message();
    editor.git_reworded(
        Path::new(FILE),
        RewordOutcome::Reworded {
            subject: "Better".to_owned(),
            moved: vec![(id(3), id(13))],
        },
    );
    assert_eq!(editor.message(), Some("reworded 0000000 Better"));
}

#[test]
fn a_log_loaded_again_before_the_outcome_finds_the_new_commit_too() {
    let (mut editor, load, document) = message();
    editor.commit_saved(document);
    let (load, graph) = refreshed(&mut editor, load, 13);
    Feed::new(graph)
        .with_refs(refs(13))
        .send(&mut editor, load, &rewritten(), true);
    editor.git_reworded(Path::new(FILE), reworded());
    assert!(shows_log(&editor));
    assert_eq!(cursor_line(&editor), 1);
}

#[test]
fn a_log_loading_as_the_outcome_comes_finds_the_new_commit_too() {
    let (mut editor, load, document) = message();
    editor.commit_saved(document);
    let (load, graph) = refreshed(&mut editor, load, 13);
    editor.git_reworded(Path::new(FILE), reworded());
    assert!(shows_log(&editor));
    Feed::new(graph)
        .with_refs(refs(13))
        .send(&mut editor, load, &rewritten(), true);
    assert_eq!(cursor_line(&editor), 1);
}

#[test]
fn a_split_on_a_later_commit_follows_it() {
    let (mut editor, load, document) = message();
    let log = editor.git_log_document().unwrap_or_else(|| panic!());
    run(&mut editor, "vsplit").unwrap_or_else(|err| panic!("{err}"));
    editor
        .show_document(log)
        .unwrap_or_else(|err| panic!("{err}"));
    type_keys(&mut editor, "k");
    let view = editor.focused();
    assert_eq!(cursor_line(&editor), 0);
    editor.commit_saved(document);
    editor.git_reworded(Path::new(FILE), reworded());
    let (load, graph) = refreshed(&mut editor, load, 13);
    let mut commits = rewritten();
    commits.insert(
        0,
        Commit {
            id: id(20),
            parents: vec![id(13)],
            ..commits[0].clone()
        },
    );
    Feed::new(graph)
        .with_refs(refs(13))
        .send(&mut editor, load, &commits, true);
    assert_eq!(editor.focused(), view);
    assert_eq!(cursor_line(&editor), 1);
}

#[test]
fn edits_since_the_save_keep_the_message_rewording_the_new_commit() {
    let (mut editor, _, document) = message();
    editor.commit_saved(document);
    assert_eq!(rewords(&mut editor), [reword(2)]);
    type_keys(&mut editor, "i x esc");
    editor.git_reworded(Path::new(FILE), reworded());
    assert!(editor.is_reword_message(document));
    editor.commit_saved(document);
    let mut again = reword(12);
    again.head.id = id(13);
    assert_eq!(rewords(&mut editor), [again]);
}

#[test]
fn the_message_takes_the_git_commit_language_when_configured() {
    let (mut editor, _) = log();
    let user = Languages::parse(
        "[[language]]\nname = \"git-commit\"\ngrammar = \"toml\"\nfile-types = [\"gitcommit\"]\n",
        Path::new("languages.toml"),
        &["json", "rust", "toml"],
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_languages(Languages::builtin().merged(&user));
    type_keys(&mut editor, "R");
    let document = answer(&mut editor);
    let language = editor
        .document(document)
        .map(|doc| doc.language().map(str::to_owned));
    assert_eq!(language, Ok(Some("git-commit".to_owned())));
}
