use std::path::PathBuf;
use std::time::Instant;

use glyph_config::{Key, KeyCode, Modifiers};
use glyph_editor::{
    Answer, Editor, EditorError, Invocation, KeyPress, PickerKind, PromptKind, Remote, Request,
    SelectionTarget, StatusAt, SyncCommand, SyncOutcome,
};

use crate::picker::{ROOT, editor, open, rows};

fn run(editor: &mut Editor, name: &str) -> Result<(), EditorError> {
    editor.run(name, Invocation::new(Instant::now()))
}

fn key(editor: &mut Editor, text: &str) {
    let key = Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
    editor
        .key(&KeyPress::new(key), Instant::now())
        .unwrap_or_else(|err| panic!("{text}: {err}"));
}

fn type_text(editor: &mut Editor, text: &str) {
    for c in text.chars() {
        let press = KeyPress {
            key: Key::new(KeyCode::Char(c), Modifiers::NONE),
            fallback: None,
            text: Some(c.to_string()),
        };
        editor
            .key(&press, Instant::now())
            .unwrap_or_else(|err| panic!("{c}: {err}"));
    }
}

/// A sync asked for: `(job, command, at, remote, modified)`.
type Asked = (u64, SyncCommand, StatusAt, Option<String>, Vec<PathBuf>);

/// The syncs asked for.
fn syncs(editor: &mut Editor) -> Vec<Asked> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::GitSync {
                job,
                command,
                at,
                remote,
                modified,
            } => Some((job, command, at, remote, modified)),
            _ => None,
        })
        .collect()
}

/// Runs `name` and gives the job it asked for.
fn started(editor: &mut Editor, name: &str) -> u64 {
    run(editor, name).unwrap_or_else(|err| panic!("{err}"));
    let asked = syncs(editor);
    assert_eq!(asked.len(), 1, "{asked:?}");
    asked[0].0
}

fn answers(editor: &mut Editor) -> Vec<Request> {
    editor
        .take_requests()
        .into_iter()
        .filter(|request| {
            matches!(
                request,
                Request::GitSyncAnswer { .. } | Request::GitSyncCancel { .. }
            )
        })
        .collect()
}

fn prompt_kind(editor: &Editor) -> Option<PromptKind> {
    editor.prompt().map(|prompt| prompt.kind().clone())
}

#[test]
fn each_command_asks_in_the_working_directory_and_pull_names_modified_files() {
    let mut editor = editor();
    let doc = open(&mut editor, "/w/a.txt", "a\n");
    run(&mut editor, "git_fetch").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.message(), Some("fetch…"));
    let fetch = syncs(&mut editor);
    assert_eq!(fetch[0].1, SyncCommand::Fetch);
    assert_eq!(
        fetch[0].2,
        StatusAt {
            path: Some(PathBuf::from("/w/a.txt")),
            dir: PathBuf::from(ROOT),
        }
    );
    assert_eq!(fetch[0].3, None);
    key(&mut editor, "i");
    type_text(&mut editor, "x");
    key(&mut editor, "esc");
    assert!(
        editor
            .document(doc)
            .is_ok_and(glyph_editor::Document::is_modified)
    );
    run(&mut editor, "git_pull").unwrap_or_else(|err| panic!("{err}"));
    let pull = syncs(&mut editor);
    assert_eq!(pull[0].1, SyncCommand::Pull);
    assert_eq!(pull[0].4, [PathBuf::from("/w/a.txt")]);
    assert!(pull[0].0 > fetch[0].0, "jobs are numbered");
    run(&mut editor, "git_push").unwrap_or_else(|err| panic!("{err}"));
    let push = syncs(&mut editor);
    assert_eq!(push[0].1, SyncCommand::Push);
    assert_eq!(push[0].4, Vec::<PathBuf>::new());
    assert!(editor.git_syncing());
}

#[test]
fn progress_shows_with_the_command_name() {
    let mut editor = editor();
    let job = started(&mut editor, "git_fetch");
    editor.git_sync_progress(job, "receiving objects 45%");
    assert_eq!(editor.message(), Some("fetch: receiving objects 45%"));
    editor.git_sync_progress(job + 1, "other 1%");
    assert_eq!(editor.message(), Some("fetch: receiving objects 45%"));
}

#[test]
fn outcomes_become_the_message() {
    let cases = [
        ("git_fetch", SyncOutcome::Fetched, "fetched"),
        ("git_pull", SyncOutcome::Pulled(0), "already up to date"),
        ("git_pull", SyncOutcome::Pulled(1), "pulled 1 commit"),
        ("git_pull", SyncOutcome::Pulled(3), "pulled 3 commits"),
        (
            "git_push",
            SyncOutcome::Pushed("origin/main".to_owned()),
            "pushed to origin/main",
        ),
        ("git_push", SyncOutcome::PushedNothing, "already up to date"),
        ("git_push", SyncOutcome::NotRepo, "not a git repository"),
        (
            "git_fetch",
            SyncOutcome::Busy(SyncCommand::Push),
            "push is running",
        ),
        (
            "git_pull",
            SyncOutcome::Unsaved,
            "save or close modified files first",
        ),
        (
            "git_pull",
            SyncOutcome::NoUpstream("topic".to_owned()),
            "no upstream for topic",
        ),
        (
            "git_pull",
            SyncOutcome::Diverged("origin/main".to_owned()),
            "cannot fast-forward: the branch and origin/main diverged",
        ),
        (
            "git_push",
            SyncOutcome::Rejected,
            "push rejected: pull first",
        ),
        ("git_push", SyncOutcome::Detached, "not on a branch"),
        ("git_push", SyncOutcome::NoRemote, "no remote to push to"),
        ("git_pull", SyncOutcome::Cancelled, "pull cancelled"),
        (
            "git_fetch",
            SyncOutcome::Failed("could not read from remote".to_owned()),
            "fetch failed: could not read from remote",
        ),
    ];
    let mut editor = editor();
    for (name, outcome, message) in cases {
        let job = started(&mut editor, name);
        editor.git_sync_done(job, outcome);
        assert_eq!(editor.message(), Some(message), "{name}");
    }
    assert!(!editor.git_syncing());
}

#[test]
fn a_password_is_asked_hidden_and_kept_in_no_history() {
    let mut editor = editor();
    let job = started(&mut editor, "git_push");
    editor.git_sync_ask(job, 7, "Password for 'https://me@h': ".to_owned());
    assert_eq!(prompt_kind(&editor), Some(PromptKind::Secret));
    assert_eq!(
        editor.prompt().map(|prompt| prompt.label().to_owned()),
        Some("Password for 'https://me@h': ".to_owned())
    );
    type_text(&mut editor, "hunter2");
    key(&mut editor, "backspace");
    key(&mut editor, "ret");
    assert_eq!(editor.prompt(), None);
    assert_eq!(
        answers(&mut editor),
        [Request::GitSyncAnswer {
            ask: 7,
            answer: Some(Answer::new("hunter".to_owned())),
        }]
    );
    assert_eq!(editor.history().count(), 0);
    assert_eq!(
        format!("{:?}", Answer::new("hunter".to_owned())),
        "Answer(..)"
    );
}

#[test]
fn a_username_is_asked_plain_and_esc_refuses_it() {
    let mut editor = editor();
    let job = started(&mut editor, "git_fetch");
    editor.git_sync_ask(job, 1, "Username for 'https://h': ".to_owned());
    assert_eq!(prompt_kind(&editor), Some(PromptKind::Answer));
    type_text(&mut editor, "me");
    assert_eq!(editor.prompt().map(glyph_editor::Prompt::input), Some("me"));
    key(&mut editor, "esc");
    assert_eq!(editor.prompt(), None);
    assert_eq!(
        answers(&mut editor),
        [Request::GitSyncAnswer {
            ask: 1,
            answer: None
        }]
    );
}

#[test]
fn ctrl_c_in_a_question_stops_its_job() {
    let mut editor = editor();
    let job = started(&mut editor, "git_pull");
    editor.git_sync_ask(job, 2, "Enter passphrase for key 'k': ".to_owned());
    key(&mut editor, "C-c");
    assert_eq!(editor.prompt(), None);
    assert_eq!(
        answers(&mut editor),
        [
            Request::GitSyncAnswer {
                ask: 2,
                answer: None
            },
            Request::GitSyncCancel { jobs: vec![job] },
        ]
    );
}

#[test]
fn questions_wait_their_turn_and_for_an_open_picker() {
    let mut editor = editor();
    let job = started(&mut editor, "git_push");
    run(&mut editor, "buffer_picker").unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.picker().is_some());
    editor.git_sync_ask(job, 1, "Username: ".to_owned());
    editor.git_sync_ask(job, 2, "Password: ".to_owned());
    assert_eq!(editor.prompt(), None);
    key(&mut editor, "esc");
    assert_eq!(prompt_kind(&editor), Some(PromptKind::Answer));
    key(&mut editor, "ret");
    assert_eq!(prompt_kind(&editor), Some(PromptKind::Secret));
}

#[test]
fn a_question_taken_over_by_a_picker_comes_back() {
    let mut editor = editor();
    let push = started(&mut editor, "git_push");
    let other = started(&mut editor, "git_push");
    editor.git_sync_ask(push, 1, "Password: ".to_owned());
    editor.git_sync_done(
        other,
        SyncOutcome::Remotes {
            root: PathBuf::from("/r"),
            branch: "topic".to_owned(),
            remotes: vec![
                Remote {
                    name: "origin".to_owned(),
                    url: "git@h:a".to_owned(),
                },
                Remote {
                    name: "fork".to_owned(),
                    url: "https://h/b".to_owned(),
                },
            ],
        },
    );
    assert!(editor.picker().is_some());
    assert_eq!(editor.prompt(), None);
    key(&mut editor, "esc");
    assert_eq!(prompt_kind(&editor), Some(PromptKind::Secret));
}

#[test]
fn a_job_ending_closes_its_question_and_late_ones_are_refused() {
    let mut editor = editor();
    let job = started(&mut editor, "git_fetch");
    editor.git_sync_ask(job, 1, "Password: ".to_owned());
    editor.git_sync_done(job, SyncOutcome::Cancelled);
    assert_eq!(editor.prompt(), None);
    assert_eq!(editor.message(), Some("fetch cancelled"));
    editor.git_sync_ask(job, 2, "Password: ".to_owned());
    assert_eq!(editor.prompt(), None);
    assert_eq!(
        answers(&mut editor),
        [Request::GitSyncAnswer {
            ask: 2,
            answer: None
        }]
    );
}

#[test]
fn a_first_push_picks_a_remote_and_is_not_resumed() {
    let mut editor = editor();
    let job = started(&mut editor, "git_push");
    editor.git_sync_done(
        job,
        SyncOutcome::Remotes {
            root: PathBuf::from("/r"),
            branch: "topic".to_owned(),
            remotes: vec![
                Remote {
                    name: "origin".to_owned(),
                    url: "git@h:a".to_owned(),
                },
                Remote {
                    name: "fork".to_owned(),
                    url: "https://h/b".to_owned(),
                },
            ],
        },
    );
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::Remotes {
            root: PathBuf::from("/r"),
            branch: "topic".to_owned(),
        })
    );
    assert_eq!(rows(&editor), ["origin  git@h:a", "fork  https://h/b"]);
    key(&mut editor, "down");
    key(&mut editor, "ret");
    let pushed = syncs(&mut editor);
    assert_eq!(pushed.len(), 1);
    assert_eq!(pushed[0].1, SyncCommand::Push);
    assert_eq!(pushed[0].2.dir, PathBuf::from("/r"));
    assert_eq!(pushed[0].3.as_deref(), Some("fork"));
    run(&mut editor, "picker_resume").unwrap_or_else(|err| panic!("{err}"));
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("nothing to resume"));
}

#[test]
fn cancel_stops_every_running_sync() {
    let mut editor = editor();
    run(&mut editor, "git_cancel").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.message(), Some("nothing to cancel"));
    let a = started(&mut editor, "git_fetch");
    let b = started(&mut editor, "git_push");
    run(&mut editor, "git_cancel").unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        answers(&mut editor),
        [Request::GitSyncCancel { jobs: vec![a, b] }]
    );
}

#[test]
fn a_pasted_secret_is_the_answer() {
    let mut editor = editor();
    editor.set_clipboard_available(true);
    let job = started(&mut editor, "git_push");
    editor.git_sync_ask(job, 7, "Password: ".to_owned());
    editor.take_requests();
    key(&mut editor, "C-v");
    let token = "t".repeat(1000);
    editor
        .paste_result(
            0,
            SelectionTarget::Clipboard,
            Ok(format!("{token}\n")),
            Instant::now(),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    key(&mut editor, "ret");
    assert_eq!(
        answers(&mut editor),
        [Request::GitSyncAnswer {
            ask: 7,
            answer: Some(Answer::new(token)),
        }]
    );
}

#[test]
fn a_paste_for_a_question_its_job_closed_is_dropped() {
    let mut editor = editor();
    editor.set_clipboard_available(true);
    let job = started(&mut editor, "git_fetch");
    editor.git_sync_ask(job, 1, "Username: ".to_owned());
    key(&mut editor, "C-v");
    type_text(&mut editor, "l");
    editor.git_sync_done(job, SyncOutcome::Cancelled);
    assert_eq!(editor.prompt(), None);
    let second = started(&mut editor, "git_fetch");
    editor.git_sync_ask(second, 2, "Username: ".to_owned());
    assert_eq!(
        editor.paste_result(
            0,
            SelectionTarget::Clipboard,
            Ok("me".to_owned()),
            Instant::now()
        ),
        Ok(())
    );
    assert_eq!(editor.waiting_paste(), None);
    assert_eq!(
        editor.prompt().map(|prompt| prompt.input().to_owned()),
        Some("l".to_owned())
    );
}
