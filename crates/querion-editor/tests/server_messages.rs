use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use querion_core::Selection;
use querion_editor::{
    DocumentId, Editor, Location, MESSAGE_BYTES, MESSAGES_KEPT, MessageLevel, Mode, PickerKind,
    PreviewBody, Request, ServerFailure, ServerFeatures, ServerMessages, ServerState, ServerStatus,
    cleaned, first_line,
};

use crate::popups::{features, keys, served, typed};

const ROOT: &str = "/w";

fn status(name: &str, state: ServerState) -> ServerStatus {
    ServerStatus {
        command: format!("/opt/{name}"),
        name: name.to_owned(),
        root: PathBuf::from(ROOT),
        state,
    }
}

fn texts(messages: &ServerMessages) -> Vec<(String, usize)> {
    messages
        .newest_first()
        .map(|(server, _, message)| (format!("{server}: {}", message.text), message.count))
        .collect()
}

fn pushed(messages: &mut ServerMessages, server: &str, text: &str) {
    messages.push(server, Path::new(ROOT), MessageLevel::Error, text, 0);
}

#[test]
fn messages_are_kept_newest_first_and_repeats_counted() {
    let mut messages = ServerMessages::default();
    pushed(&mut messages, "a", "one");
    pushed(&mut messages, "b", "two");
    pushed(&mut messages, "a", "one");
    pushed(&mut messages, "a", "three");
    pushed(&mut messages, "a", "one");
    messages.push("a", Path::new(ROOT), MessageLevel::Info, "one", 0);
    let kept = texts(&messages);
    let shown: Vec<(&str, usize)> = kept.iter().map(|(text, n)| (text.as_str(), *n)).collect();
    assert_eq!(
        shown,
        [
            ("a: one", 1),
            ("a: one", 1),
            ("a: three", 1),
            ("a: one", 2),
            ("b: two", 1)
        ]
    );
}

#[test]
fn a_server_keeps_its_newest_messages() {
    let mut messages = ServerMessages::default();
    pushed(&mut messages, "quiet", "kept");
    for n in 0..=MESSAGES_KEPT {
        pushed(&mut messages, "chatty", &n.to_string());
    }
    let kept = texts(&messages);
    assert_eq!(kept.len(), MESSAGES_KEPT + 1);
    assert!(kept.contains(&("quiet: kept".to_owned(), 1)));
    assert!(!kept.contains(&("chatty: 0".to_owned(), 1)));
    assert!(kept.contains(&("chatty: 1".to_owned(), 1)));
}

#[test]
fn one_command_in_two_roots_is_two_servers() {
    let mut messages = ServerMessages::default();
    let (a, b) = (Path::new("/a"), Path::new("/b"));
    let in_a = messages.push("vls", a, MessageLevel::Error, "x", 0);
    messages.push("vls", b, MessageLevel::Error, "x", 0);
    assert_eq!(texts(&messages).len(), 2);
    messages.mark(in_a);
    assert!(messages.unseen("vls", a));
    assert!(!messages.unseen("vls", b));
    assert!(!messages.unseen("other", a));
    messages.see();
    assert!(!messages.unseen("vls", a));
}

#[test]
fn a_mark_stays_on_a_repeated_message() {
    let mut messages = ServerMessages::default();
    let root = Path::new(ROOT);
    let first = messages.push("vls", root, MessageLevel::Error, "x", 0);
    messages.mark(first);
    let second = messages.push("vls", root, MessageLevel::Error, "x", 0);
    assert!(second > first);
    assert!(messages.unseen("vls", root));
    messages.see();
    messages.mark(first);
    assert!(!messages.unseen("vls", root), "the id is gone");
    messages.mark(second);
    assert!(messages.unseen("vls", root));
}

#[test]
fn texts_are_cleaned_and_cut() {
    assert_eq!(
        cleaned("\u{1b}[31mred\u{1b}[0m\ta\u{7}b\r\nnext\n\n"),
        "red ab\nnext"
    );
    assert_eq!(cleaned("\u{1b}[1"), "");
    assert_eq!(first_line("\n  \n  second \nthird"), "second");
    assert_eq!(first_line(""), "");
    let long = cleaned(&"é".repeat(MESSAGE_BYTES));
    assert_eq!(long.len(), MESSAGE_BYTES + '…'.len_utf8());
    assert!(long.ends_with('…'));
    let exact = "a".repeat(MESSAGE_BYTES);
    assert_eq!(cleaned(&exact), exact);
}

#[test]
fn a_state_says_why_the_server_does_not_answer() {
    let now = Instant::now();
    let text = |state| status("vls", state).why_not(now);
    let some = |text: &str| Some(text.to_owned());
    assert_eq!(text(ServerState::Running), None);
    for again in [false, true] {
        assert_eq!(
            text(ServerState::Starting { again }),
            some("vls is starting")
        );
    }
    assert_eq!(text(ServerState::Missing), some("/opt/vls not found"));
    assert_eq!(
        text(ServerState::Failed("no typescript\nat x".to_owned())),
        some("vls failed to start: no typescript")
    );
    for (left, shown) in [(3001, 4), (3000, 3), (1, 1), (0, 0)] {
        let until = now + Duration::from_millis(left);
        assert_eq!(
            text(ServerState::Crashed { until }),
            Some(format!("vls crashed, starting again in {shown} s"))
        );
    }
    assert_eq!(
        text(ServerState::Stopped { crashes: 5 }),
        some("vls stopped after 5 crashes, :lsp-restart starts it")
    );
    assert_eq!(
        text(ServerState::Stopped { crashes: 0 }),
        some("vls stopped, :lsp-restart starts it")
    );
}

#[test]
fn only_a_server_in_trouble_is_marked() {
    let (mut editor, doc) = served("ab\n", 0, None);
    let until = Instant::now();
    for (state, marked) in [
        (ServerState::Running, false),
        (ServerState::Starting { again: false }, false),
        (ServerState::Starting { again: true }, true),
        (ServerState::Missing, true),
        (ServerState::Failed(String::new()), true),
        (ServerState::Crashed { until }, true),
        (ServerState::Stopped { crashes: 5 }, true),
    ] {
        let states = vec![
            status("ok", ServerState::Running),
            status("vls", state.clone()),
        ];
        editor.set_server_states(doc, states);
        assert_eq!(editor.server_trouble(doc), marked, "{state:?}");
    }
    editor.set_server_states(doc, Vec::new());
    assert!(!editor.server_trouble(doc));
}

fn run(editor: &mut Editor, command: &str) {
    editor
        .run(command, querion_editor::Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{command}: {err}"));
}

#[test]
fn commands_say_what_the_server_does_instead_of_answering() {
    let commands = [
        "goto_definition",
        "goto_references",
        "rename_symbol",
        "code_action",
        "hover",
        "workspace_symbol_picker",
        "format",
        "format_selections",
        "signature_help",
    ];
    for command in commands {
        let (mut editor, doc) = served("ab\n", 0, None);
        if command == "signature_help" {
            editor.set_mode(Mode::Insert);
        }
        run(&mut editor, command);
        let without = editor.message().map(str::to_owned);
        assert!(
            without
                .as_deref()
                .is_some_and(|text| text.starts_with("no ")),
            "{command}: {without:?}"
        );
        editor.set_server_states(doc, vec![status("vls", ServerState::Missing)]);
        run(&mut editor, command);
        assert_eq!(editor.message(), Some("/opt/vls not found"), "{command}");
        editor.set_server_states(
            doc,
            vec![
                status("vls", ServerState::Missing),
                status("tsls", ServerState::Starting { again: false }),
            ],
        );
        run(&mut editor, command);
        assert_eq!(editor.message(), Some("tsls is starting"), "{command}");
        editor
            .sync(doc, querion_core::position::Encoding::Utf16)
            .unwrap_or_else(|err| panic!("{err}"));
        editor
            .set_server_features(doc, ServerFeatures::default())
            .unwrap_or_else(|err| panic!("{err}"));
        editor.set_message("");
        run(&mut editor, command);
        assert_ne!(
            editor.message(),
            Some("tsls is starting"),
            "{command}: another server runs"
        );
    }
}

#[test]
fn an_outline_without_a_tree_says_what_the_server_does() {
    let (mut editor, _) = served("ab\n", 0, None);
    let doc = editor.open_document("ab\n".into(), Some(PathBuf::from("/w/a.unknown")));
    editor
        .show_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "symbol_picker");
    assert_eq!(editor.message(), Some("no symbols for this file"));
    editor.set_server_states(doc, vec![status("vls", ServerState::Missing)]);
    run(&mut editor, "symbol_picker");
    assert_eq!(editor.message(), Some("/opt/vls not found"));

    editor
        .sync(doc, querion_core::position::Encoding::Utf16)
        .unwrap_or_else(|err| panic!("{err}"));
    let symbols = ServerFeatures {
        document_symbols: true,
        ..ServerFeatures::default()
    };
    editor
        .set_server_features(doc, symbols)
        .unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "symbol_picker");
    let seq = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::DocumentSymbols { seq, .. } => Some(seq),
            _ => None,
        })
        .unwrap_or_default();
    assert!(editor.document_symbols_result(seq, Err("vls: document symbols failed".into())));
    assert_eq!(editor.message(), Some("vls: document symbols failed"));
    assert!(editor.picker().is_some_and(|picker| !picker.walking()));
}

#[test]
fn a_servers_message_does_not_replace_a_commands() {
    let (mut editor, _) = served("ab\n", 0, None);
    editor.say_of_server("vls: one");
    assert_eq!(editor.message(), Some("vls: one"));
    editor.say_of_server("vls: two");
    assert_eq!(editor.message(), Some("vls: two"));
    editor.set_message("written");
    editor.say_of_server("vls: three");
    assert_eq!(editor.message(), Some("written"));
    keys(&mut editor, "l", Instant::now());
    editor.say_of_server("vls: four");
    assert_eq!(editor.message(), Some("vls: four"));
    editor.show_failure("vls: hover failed".into());
    assert_eq!(editor.message(), Some("vls: hover failed"));
    editor.say_of_server("vls: five");
    assert_eq!(editor.message(), Some("vls: hover failed"));
}

/// A failure of the served document's server, kept as its message.
fn failure(editor: &mut Editor) -> ServerFailure {
    let id = editor.note_server_message(
        "vls",
        Path::new(ROOT),
        MessageLevel::Error,
        "hover failed: x",
    );
    ServerFailure {
        text: "vls: hover failed: x".to_owned(),
        message: Some(id),
    }
}

fn running(text: &str, cursor: usize) -> (Editor, DocumentId) {
    let (mut editor, doc) = served(text, cursor, Some(features()));
    editor.set_server_states(doc, vec![status("vls", ServerState::Running)]);
    (editor, doc)
}

fn last_seq(editor: &mut Editor) -> u64 {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::Hover { seq, .. }
            | Request::Completion { seq, .. }
            | Request::SignatureHelp { seq, .. }
            | Request::Goto { seq, .. } => Some(seq),
            _ => None,
        })
        .next_back()
        .unwrap_or_else(|| panic!("nothing asked"))
}

#[test]
fn a_failed_hover_is_said_and_marked_until_the_list_is_opened() {
    let (mut editor, doc) = running("ab\n", 0);
    run(&mut editor, "hover");
    let seq = last_seq(&mut editor);
    let failed = failure(&mut editor);
    assert!(!editor.server_trouble(doc), "kept is not shown");
    assert!(!editor.hover_failed(doc, seq + 1, failed.clone()));
    assert!(editor.hover_failed(doc, seq, failed.clone()));
    assert_eq!(editor.message(), Some("vls: hover failed: x"));
    assert!(editor.server_trouble(doc));
    assert!(!editor.hover_failed(doc, seq, failed));
    keys(&mut editor, "l", Instant::now());
    assert!(editor.server_trouble(doc), "keys keep the mark");
    keys(&mut editor, "space L", Instant::now());
    assert!(!editor.server_trouble(doc));
}

#[test]
fn an_automatic_completion_fails_in_silence_and_a_commanded_one_says_so() {
    let now = Instant::now();
    let (mut editor, doc) = running("ab\n", 1);
    editor.set_mode(Mode::Insert);
    typed(&mut editor, ".", now);
    let seq = last_seq(&mut editor);
    let failed = failure(&mut editor);
    assert!(editor.completion_failed(doc, seq, failed.clone(), now));
    assert_eq!(editor.message(), None);
    assert!(!editor.server_trouble(doc));
    keys(&mut editor, "C-x", now);
    let seq = last_seq(&mut editor);
    assert!(editor.completion_failed(doc, seq, failed, now));
    assert_eq!(editor.message(), Some("vls: hover failed: x"));
    assert!(editor.server_trouble(doc));
}

#[test]
fn an_automatic_signature_fails_in_silence_and_a_commanded_one_says_so() {
    let now = Instant::now();
    let (mut editor, doc) = running("ab\n", 1);
    editor.set_mode(Mode::Insert);
    typed(&mut editor, "(", now);
    let seq = last_seq(&mut editor);
    let failed = failure(&mut editor);
    assert!(editor.signature_failed(doc, seq, failed.clone()));
    assert_eq!(editor.message(), None);
    run(&mut editor, "signature_help");
    let seq = last_seq(&mut editor);
    assert!(editor.signature_failed(doc, seq, failed));
    assert_eq!(editor.message(), Some("vls: hover failed: x"));
}

fn definitions() -> ServerFeatures {
    ServerFeatures {
        definition: true,
        references: true,
        ..features()
    }
}

/// What a definition asked at 0 and answered after `passed` says, the
/// cursor moved meanwhile when `moved`, and where the cursor is.
fn late(
    passed: u64,
    moved: bool,
    answer: impl FnOnce(Location) -> Result<Vec<Location>, ServerFailure>,
) -> (Option<String>, usize) {
    let now = Instant::now();
    let (mut editor, doc) = served("ab cd\n", 0, Some(definitions()));
    keys(&mut editor, "g d", now);
    let seq = last_seq(&mut editor);
    if moved {
        editor
            .set_selection(editor.focused(), Selection::point(1))
            .unwrap_or_else(|err| panic!("{err}"));
    }
    let text = querion_core::Rope::from_str("ab cd\n");
    let place = Location::in_text(PathBuf::from("/w/a.rs"), Some(doc), text.slice(..), 3, 3);
    editor.goto_result(seq, answer(place), now + Duration::from_millis(passed));
    let head = editor.focused_view().selection().primary().from();
    (editor.message().map(str::to_owned), head)
}

#[test]
fn a_definition_that_comes_late_says_so_and_never_jumps() {
    let found = |place| Ok(vec![place]);
    let said = |text: &str| Some(text.to_owned());
    assert_eq!(late(900, true, found), (None, 1));
    assert_eq!(
        late(1000, true, found),
        (said("the definition came after the cursor moved"), 1)
    );
    assert_eq!(late(5000, false, found), (None, 3));
    assert_eq!(
        late(1000, true, |_| Ok(Vec::new())),
        (said("no definition found"), 1)
    );
    assert_eq!(
        late(1000, true, |_| Err("vls ended before answering".into())),
        (said("vls ended before answering"), 1)
    );
    assert_eq!(
        late(900, true, |_| Err("vls ended before answering".into())),
        (None, 1)
    );
}

#[test]
fn a_superseded_or_closed_definition_stays_silent() {
    let now = Instant::now();
    let later = now + Duration::from_secs(9);
    let (mut editor, doc) = served("ab cd\n", 0, Some(definitions()));
    keys(&mut editor, "g d", now);
    let old = last_seq(&mut editor);
    keys(&mut editor, "g d", now);
    let seq = last_seq(&mut editor);
    assert!(!editor.goto_result(old, Err("old".into()), later));
    assert_eq!(editor.message(), None);
    let other = editor.open_document("x\n".into(), None);
    editor
        .show_document(other)
        .unwrap_or_else(|err| panic!("{err}"));
    editor
        .close_document(doc)
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(!editor.goto_result(seq, Err("closed".into()), later));
    assert_eq!(editor.message(), None);
}

fn rows(editor: &Editor) -> Vec<Vec<String>> {
    let Some(picker) = editor.picker() else {
        return Vec::new();
    };
    (0..picker.len())
        .filter_map(|n| picker.row(n))
        .map(|(item, _)| {
            item.cells
                .iter()
                .map(|cell| cell.text.to_string())
                .collect()
        })
        .collect()
}

#[test]
fn the_list_shows_servers_then_messages_and_copies_one() {
    let now = Instant::now();
    let (mut editor, _) = served("ab\n", 0, None);
    keys(&mut editor, "space L", now);
    assert_eq!(editor.message(), Some("no language server messages"));
    assert!(editor.picker().is_none());

    editor.set_servers(vec![
        status("tsls", ServerState::Running),
        status("vls", ServerState::Stopped { crashes: 5 }),
    ]);
    let root = Path::new(ROOT);
    editor.note_server_message("tsls", root, MessageLevel::Info, "hello");
    editor.note_server_message("vls", root, MessageLevel::Error, "crashed\n\nat x.js:1");
    editor.note_server_message("vls", root, MessageLevel::Error, "crashed\n\nat x.js:1");
    editor
        .run_typed("lsp-messages", now)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::ServerMessages)
    );
    let mut rows = rows(&editor);
    for row in &mut rows[2..] {
        assert_eq!(std::mem::take(&mut row[0]).len(), "00:00:00".len());
    }
    assert_eq!(
        rows,
        [
            ["", "server", "tsls", "running · /w", ""],
            [
                "",
                "server",
                "vls",
                "stopped after 5 crashes, :lsp-restart starts it · /w",
                ""
            ],
            ["", "error", "vls", "crashed", "×2"],
            ["", "info", "tsls", "hello", ""],
        ]
    );
    editor.set_picker_room(10, Some(10));
    keys(&mut editor, "down down", now);
    let shown = editor.picker_preview().map(|pane| match pane.body {
        PreviewBody::Plain(text) => text,
        other => panic!("{other:?}"),
    });
    assert_eq!(shown.as_deref(), Some("crashed\n\nat x.js:1"));
    keys(&mut editor, "ret", now);
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("copied message"));
    let copied: Vec<String> = editor
        .registers()
        .get('+')
        .unwrap_or_default()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(copied, ["crashed\n\nat x.js:1"]);

    keys(&mut editor, "space .", now);
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::ServerMessages)
    );
}
