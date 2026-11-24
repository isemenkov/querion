use std::time::Instant;

use glyph_config::{Experiments, Key, KeyCode, Modifiers};
use glyph_editor::remote::{EXPERIMENT, RemoteStatus};
use glyph_editor::{Answer, Editor, EditorError, Invocation, KeyPress, PromptKind, Request};

fn editor(on: bool) -> Editor {
    let mut editor = Editor::with_builtin_commands();
    let mut experiments = Experiments::default();
    assert!(experiments.set(EXPERIMENT, on));
    editor.set_experiments(experiments);
    editor.take_requests();
    editor
}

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

#[test]
fn the_commands_need_the_experiment() {
    let mut editor = editor(false);
    for name in ["exp_ssh_connect", "exp_ssh_reconnect"] {
        assert_eq!(
            run(&mut editor, name),
            Err(EditorError::ExperimentOff("ssh".to_owned()))
        );
    }
}

#[test]
fn connect_asks_for_a_target_and_keeps_it_in_its_history() {
    let mut editor = editor(true);
    assert_eq!(run(&mut editor, "exp_ssh_connect"), Ok(()));
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::SshTarget)
    );
    assert_eq!(
        editor.prompt().map(glyph_editor::Prompt::input),
        Some("ssh://")
    );
    type_text(&mut editor, "me@box/srv");
    key(&mut editor, "ret");
    assert_eq!(
        editor.take_requests(),
        [Request::SshConnect {
            target: "ssh://me@box/srv".to_owned()
        }]
    );
    assert_eq!(run(&mut editor, "exp_ssh_connect"), Ok(()));
    key(&mut editor, "up");
    assert_eq!(
        editor.prompt().map(glyph_editor::Prompt::input),
        Some("ssh://me@box/srv")
    );
    assert_eq!(editor.history().count(), 0);
}

#[test]
fn reconnect_is_for_a_remote_glyph_that_is_down() {
    let mut editor = editor(true);
    assert_eq!(run(&mut editor, "exp_ssh_reconnect"), Ok(()));
    assert_eq!(editor.message(), Some("not connected over ssh"));
    editor.set_remote(Some("box".to_owned()));
    editor.set_remote_status(RemoteStatus::Connected);
    assert_eq!(run(&mut editor, "exp_ssh_reconnect"), Ok(()));
    assert_eq!(editor.message(), Some("connected to box"));
    assert_eq!(editor.take_requests(), Vec::<Request>::new());
    editor.set_remote_status(RemoteStatus::Down);
    assert_eq!(run(&mut editor, "exp_ssh_reconnect"), Ok(()));
    assert_eq!(editor.take_requests(), [Request::SshReconnect]);
}

#[test]
fn ssh_questions_are_answered_as_remote_answers_and_end_with_the_attempt() {
    let mut editor = editor(true);
    editor.ssh_ask(
        3,
        "Enter passphrase for key '/home/me/.ssh/id': ".to_owned(),
    );
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::Secret)
    );
    type_text(&mut editor, "pw");
    key(&mut editor, "ret");
    assert_eq!(
        editor.take_requests(),
        [Request::RemoteAnswer {
            ask: 3,
            answer: Some(Answer::new("pw".to_owned())),
        }]
    );
    editor.ssh_ask(
        4,
        "Are you sure you want to continue connecting (yes/no/[fingerprint])? ".to_owned(),
    );
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::Answer)
    );
    editor.ssh_questions_end();
    assert_eq!(editor.prompt(), None);
}
