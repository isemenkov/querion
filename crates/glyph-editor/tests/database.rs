use std::path::PathBuf;
use std::time::Instant;

use glyph_config::{Key, KeyCode, Modifiers};
use glyph_core::Rope;
use glyph_db_protocol::{
    AskId, Cell, Class, Column, Error, FromHelper, KeyringItem, Of, RunId, SessionId, Sql,
};
use glyph_editor::{
    Answer, DirEntry, DocumentId, Editor, EntryKind, Invocation, KeyPress, Mode, PickerKind,
    PromptKind, ReadOnly, Request, SelectionTarget, SyncOutcome,
};
use glyph_remote::Target;

const SESSION: SessionId = SessionId(1);
const RUN: RunId = RunId(1);

fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    editor.set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
    editor.set_home(Some(PathBuf::from("/home/u")));
    editor.take_requests();
    editor
}

fn run(editor: &mut Editor, name: &str) {
    editor
        .run(name, Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{name}: {err}"));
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

fn input(editor: &Editor) -> &str {
    editor
        .prompt()
        .map_or_else(|| panic!("no prompt"), glyph_editor::Prompt::input)
}

fn open(editor: &mut Editor, path: &str) -> Vec<Request> {
    run(editor, "database_open");
    type_text(editor, path);
    key(editor, "ret");
    editor.take_requests()
}

fn statement(editor: &mut Editor, sql: &str) -> Vec<Request> {
    run(editor, "database_statement");
    type_text(editor, sql);
    key(editor, "ret");
    editor.take_requests()
}

fn column(name: &str) -> Column {
    Column::new(name, "", Class::Other, None)
}

fn rows(run: RunId, values: &[&str], more: bool) -> FromHelper {
    FromHelper::Rows {
        run,
        rows: values
            .iter()
            .map(|value| vec![Cell::text(value.as_bytes()), Cell::Null])
            .collect(),
        more,
    }
}

fn columns(run: RunId) -> FromHelper {
    FromHelper::Columns {
        run,
        columns: vec![column("id"), column("a\tb")],
    }
}

fn done(run: RunId, affected: Option<u64>) -> FromHelper {
    FromHelper::Done {
        run,
        affected,
        elapsed_us: 3_000,
    }
}

/// A database open and a statement run on it, nothing answered.
fn asked() -> Editor {
    let mut editor = editor();
    open(&mut editor, "shop.db");
    statement(&mut editor, "select 1");
    editor
}

/// With the first page of its result shown, more waiting.
fn paged() -> (Editor, DocumentId) {
    let mut editor = asked();
    editor.database_message(columns(RUN));
    editor.database_message(rows(RUN, &["1"], true));
    let document = editor.focused_view().document();
    (editor, document)
}

fn text(editor: &Editor, document: DocumentId) -> String {
    editor
        .document(document)
        .map_or_else(|err| panic!("{err}"), |doc| doc.text().to_string())
}

#[test]
fn a_file_is_asked_for_and_opened() {
    let mut editor = editor();
    run(&mut editor, "database_open");
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::DatabaseFile)
    );
    key(&mut editor, "ret");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(
        open(&mut editor, " ~/a dir/shop.db "),
        [Request::DatabaseOpen {
            session: SESSION,
            path: "~/a dir/shop.db".into(),
        }]
    );
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "SQLite 3".to_owned(),
    });
    assert_eq!(editor.message(), Some("opened shop.db, SQLite 3"));
    run(&mut editor, "database_open");
    key(&mut editor, "up");
    assert_eq!(input(&editor), "~/a dir/shop.db");
    assert_eq!(editor.history().count(), 0);
}

#[test]
fn a_file_that_does_not_open_says_why() {
    let mut editor = editor();
    open(&mut editor, "shop.db");
    editor.database_message(FromHelper::Failed {
        of: Of::Session(SESSION),
        error: Error::new("file is not a database"),
    });
    assert_eq!(
        editor.message(),
        Some("cannot open shop.db: file is not a database")
    );
    run(&mut editor, "database_statement");
    assert_eq!(
        editor.message(),
        Some("no database is open; database_open opens one")
    );
    assert!(editor.prompt().is_none());
}

#[test]
fn a_statement_runs_on_the_database_opened_last() {
    let mut editor = editor();
    open(&mut editor, "a.db");
    open(&mut editor, "b.db");
    run(&mut editor, "database_statement");
    assert_eq!(
        editor.prompt().map(glyph_editor::Prompt::label),
        Some("b.db: ")
    );
    key(&mut editor, "esc");
    assert_eq!(
        statement(&mut editor, "select 'x!'"),
        [Request::DatabaseRun {
            session: SessionId(2),
            run: RUN,
            sql: Sql("select 'x!'".to_owned()),
        }]
    );
    run(&mut editor, "database_statement");
    key(&mut editor, "tab");
    assert_eq!(input(&editor), "");
    key(&mut editor, "up");
    assert_eq!(input(&editor), "select 'x!'");
    assert_eq!(editor.history().count(), 0);
    key(&mut editor, "esc");
    assert_eq!(statement(&mut editor, "  "), []);
}

#[test]
fn no_request_shows_its_statement_in_debug() {
    let mut editor = editor();
    open(&mut editor, "a.db");
    let requests = format!("{:?}", statement(&mut editor, "select hunter2"));
    assert!(!requests.contains("hunter2"), "{requests}");
}

#[test]
fn a_result_is_a_read_only_grid() {
    let (editor, document) = paged();
    let doc = editor
        .document(document)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(doc.name(), "result: shop.db");
    assert_eq!(doc.read_only(), Some(ReadOnly::Generated));
    assert!(doc.is_generated() && !doc.is_modified());
    assert_eq!(text(&editor, document), "1   │ NULL");
    let grid = editor.database_grid(document);
    assert_eq!(grid.map(|grid| grid.widths().to_vec()), Some(vec![3, 4]));
    assert_eq!(editor.message(), None);
    assert_eq!(editor.grid_rows_label(document).as_deref(), Some("1+ rows"));
}

#[test]
fn pages_are_read_as_the_view_nears_the_end() {
    let (mut editor, document) = paged();
    assert_eq!(editor.take_requests(), [Request::DatabaseMore { run: RUN }]);
    assert_eq!(editor.take_requests(), [], "asked once");
    run(&mut editor, "database_more");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(editor.message(), Some("reading rows"));
    editor.database_message(rows(RUN, &["2", "3"], false));
    editor.database_message(done(RUN, None));
    assert_eq!(
        text(&editor, document),
        "1   │ NULL\n2   │ NULL\n3   │ NULL"
    );
    assert_eq!(editor.message(), Some("3 rows in 3 ms"));
    assert_eq!(editor.grid_rows_label(document).as_deref(), Some("3 rows"));
    assert!(editor.document(document).is_ok_and(|d| !d.is_modified()));
    run(&mut editor, "database_more");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(editor.message(), Some("no more rows"));
}

fn values(count: usize) -> Vec<String> {
    (0..count).map(|n| n.to_string()).collect()
}

/// A first page of `count` rows, more waiting, the cursor on the first.
fn paged_with(count: usize) -> (Editor, DocumentId) {
    let mut editor = asked();
    editor.database_message(columns(RUN));
    let values = values(count);
    let values: Vec<&str> = values.iter().map(String::as_str).collect();
    editor.database_message(rows(RUN, &values, true));
    let document = editor.focused_view().document();
    (editor, document)
}

#[test]
fn a_count_reads_that_many_pages() {
    let (mut editor, _) = paged_with(1_000);
    assert_eq!(editor.take_requests(), [], "far from the end");
    let mut invocation = Invocation::new(Instant::now());
    invocation.count = std::num::NonZeroUsize::new(3);
    editor
        .run("database_more", invocation)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(editor.take_requests(), [Request::DatabaseMore { run: RUN }]);
    for _ in 0..2 {
        editor.database_message(rows(RUN, &["2"], true));
        assert_eq!(editor.take_requests(), [Request::DatabaseMore { run: RUN }]);
    }
    editor.database_message(rows(RUN, &["3"], true));
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn an_empty_result_has_its_header_and_no_rows() {
    let mut editor = asked();
    editor.database_message(columns(RUN));
    editor.database_message(rows(RUN, &[], false));
    editor.database_message(done(RUN, None));
    let document = editor.focused_view().document();
    assert_eq!(text(&editor, document), "");
    let grid = editor.database_grid(document);
    assert_eq!(
        grid.map(|grid| (grid.len(), grid.columns().len())),
        Some((0, 2))
    );
    assert_eq!(editor.message(), Some("0 rows in 3 ms"));
}

#[test]
fn a_statement_without_rows_opens_no_document() {
    for (affected, message) in [
        (None, "done in 3 ms"),
        (Some(1), "1 row changed in 3 ms"),
        (Some(2), "2 rows changed in 3 ms"),
    ] {
        let mut editor = asked();
        let before = editor.focused_view().document();
        editor.database_message(done(RUN, affected));
        assert_eq!(editor.focused_view().document(), before);
        assert_eq!(editor.message(), Some(message));
        run(&mut editor, "database_more");
        assert_eq!(editor.message(), Some("no result is open"));
    }
}

#[test]
fn an_error_ends_its_run_alone() {
    let (mut editor, document) = paged();
    editor.database_message(FromHelper::Failed {
        of: Of::Run(RUN),
        error: Error::new("no such column: x").at("select x", 7),
    });
    assert_eq!(editor.message(), Some("no such column: x at char 8"));
    assert_eq!(text(&editor, document), "1   │ NULL");
    run(&mut editor, "database_more");
    assert_eq!(editor.message(), Some("no such column: x at char 8"));
    assert_eq!(statement(&mut editor, "select 2").len(), 1);
}

#[test]
fn a_closed_result_says_so_only_when_asked() {
    let (mut editor, _) = paged();
    editor.database_message(FromHelper::RunClosed {
        run: RUN,
        reason: "the result was closed after 5 minutes".to_owned(),
    });
    assert_eq!(editor.message(), None);
    run(&mut editor, "database_more");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(
        editor.message(),
        Some("the result was closed after 5 minutes")
    );
}

#[test]
fn cancel_is_for_the_focused_result_or_the_busy_run() {
    let mut editor = asked();
    run(&mut editor, "database_cancel");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseCancel { run: RUN }]
    );
    editor.database_message(FromHelper::Cancelled { run: RUN });
    assert_eq!(editor.message(), Some("the statement was cancelled"));
    run(&mut editor, "database_cancel");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(editor.message(), Some("no statement is running"));
    let (mut editor, document) = paged();
    statement(&mut editor, "select 2");
    run(&mut editor, "database_cancel");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseCancel { run: RUN }],
        "the focused one waits"
    );
    let scratch = editor.open_document(Rope::new(), None);
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "database_cancel");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseCancel { run: RunId(2) }]
    );
    assert!(editor.document(document).is_ok());
}

#[test]
fn closing_a_result_closes_its_run() {
    let (mut editor, _) = paged();
    run(&mut editor, "buffer_close");
    assert!(
        editor
            .take_requests()
            .contains(&Request::DatabaseCloseRun { run: RUN })
    );
    editor.database_message(rows(RUN, &["2"], false));
    editor.database_message(done(RUN, None));
    run(&mut editor, "database_more");
    assert_eq!(editor.message(), Some("no result is open"));
    let (mut editor, _) = paged();
    editor.database_message(done(RUN, None));
    run(&mut editor, "buffer_close");
    assert!(
        !editor
            .take_requests()
            .contains(&Request::DatabaseCloseRun { run: RUN })
    );
}

#[test]
fn disconnect_is_for_the_focused_result_s_database() {
    let (mut editor, document) = paged();
    open(&mut editor, "other.db");
    run(&mut editor, "database_disconnect");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseClose { session: SESSION }]
    );
    assert_eq!(editor.message(), Some("disconnected from shop.db"));
    assert_eq!(text(&editor, document), "1   │ NULL");
    run(&mut editor, "database_more");
    assert_eq!(editor.message(), Some("disconnected from shop.db"));
    run(&mut editor, "database_disconnect");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseClose {
            session: SessionId(2)
        }]
    );
    run(&mut editor, "database_disconnect");
    assert_eq!(
        editor.message(),
        Some("no database is open; database_open opens one")
    );
}

#[test]
fn a_session_that_ends_takes_its_runs() {
    let (mut editor, _) = paged();
    statement(&mut editor, "select 2");
    editor.database_message(FromHelper::SessionClosed {
        session: SESSION,
        reason: "the database driver failed".to_owned(),
    });
    assert_eq!(
        editor.message(),
        Some("shop.db: the database driver failed")
    );
    run(&mut editor, "database_more");
    assert_eq!(editor.message(), Some("the database driver failed"));
    run(&mut editor, "database_cancel");
    assert_eq!(editor.message(), Some("no statement is running"));
}

#[test]
fn a_lost_helper_is_one_message_and_no_text() {
    let (mut editor, document) = paged();
    open(&mut editor, "other.db");
    statement(&mut editor, "select 2");
    let before = editor
        .document(document)
        .map_or_else(|err| panic!("{err}"), glyph_editor::Document::version);
    editor.database_ended("the database helper stopped; connections closed");
    assert_eq!(
        editor.message(),
        Some("the database helper stopped; connections closed")
    );
    assert_eq!(
        editor
            .document(document)
            .map(glyph_editor::Document::version),
        Ok(before)
    );
    assert_eq!(editor.take_requests(), []);
    editor.database_message(rows(RunId(2), &["9"], false));
    assert_eq!(editor.focused_view().document(), document);
    assert_eq!(
        open(&mut editor, "shop.db"),
        [Request::DatabaseOpen {
            session: SessionId(3),
            path: "shop.db".into(),
        }]
    );
}

#[test]
fn restart_closes_every_connection() {
    let (mut editor, _) = paged();
    run(&mut editor, "database_restart");
    assert_eq!(editor.take_requests(), [Request::DatabaseRestart]);
    run(&mut editor, "database_statement");
    assert!(editor.prompt().is_none());
}

#[test]
fn a_result_does_not_take_the_view_from_typing_or_another_document() {
    let mut editor = asked();
    let here = editor.focused_view().document();
    run(&mut editor, "insert_mode");
    assert_eq!(editor.mode(), Mode::Insert);
    editor.database_message(columns(RUN));
    editor.database_message(rows(RUN, &["1"], false));
    assert_eq!(editor.focused_view().document(), here);
    let mut editor = asked();
    let other = editor.open_document(Rope::new(), None);
    editor
        .show_document(other)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.database_message(columns(RUN));
    editor.database_message(rows(RUN, &["1"], false));
    assert_eq!(editor.focused_view().document(), other);
}

#[test]
fn leaving_the_project_closes_the_connections() {
    let (mut editor, _) = paged();
    editor.leave_project();
    let requests = editor.take_requests();
    assert!(requests.contains(&Request::DatabaseClose { session: SESSION }));
    run(&mut editor, "database_statement");
    assert!(editor.prompt().is_none());
}

#[test]
fn a_remote_glyph_opens_no_file() {
    let mut editor = editor();
    let target = Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
    editor.set_remote(Some(&target));
    run(&mut editor, "database_open");
    assert_eq!(
        editor.message(),
        Some("sqlite files are not available over ssh")
    );
    assert!(editor.prompt().is_none());
}

fn entry(name: &str, kind: EntryKind) -> DirEntry {
    DirEntry {
        name: name.to_owned(),
        kind,
        link: None,
    }
}

fn listed(editor: &mut Editor, dir: &str, entries: &[DirEntry]) {
    let requests = editor.take_requests();
    let [Request::ListPathDir { seq, dir: asked }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    assert_eq!(asked, &PathBuf::from(dir));
    assert!(editor.path_dir_result(*seq, entries.to_vec(), Instant::now()));
}

#[test]
fn tab_completes_the_path_a_directory_at_a_time() {
    let mut editor = editor();
    run(&mut editor, "database_open");
    type_text(&mut editor, "~/da");
    key(&mut editor, "tab");
    listed(
        &mut editor,
        "/home/u",
        &[
            entry("data dir", EntryKind::Dir),
            entry("other", EntryKind::Dir),
            entry(".dark", EntryKind::Dir),
        ],
    );
    assert_eq!(input(&editor), "~/data dir/");
    key(&mut editor, "tab");
    listed(
        &mut editor,
        "/home/u/data dir",
        &[
            entry("a.db", EntryKind::File),
            entry("b.db", EntryKind::File),
            entry(".hidden", EntryKind::File),
        ],
    );
    assert_eq!(input(&editor), "~/data dir/a.db");
    key(&mut editor, "tab");
    assert_eq!(input(&editor), "~/data dir/b.db");
    key(&mut editor, "S-tab");
    assert_eq!(input(&editor), "~/data dir/a.db");
    key(&mut editor, "C-w");
    key(&mut editor, "C-u");
    type_text(&mut editor, "~/data dir/.h");
    key(&mut editor, "tab");
    assert_eq!(input(&editor), "~/data dir/.hidden");
    assert_eq!(editor.take_requests(), [], "listed already");
}

#[test]
fn a_listing_that_comes_after_more_was_typed_changes_nothing() {
    let mut editor = editor();
    run(&mut editor, "database_open");
    type_text(&mut editor, "a");
    key(&mut editor, "tab");
    type_text(&mut editor, "b");
    listed(&mut editor, "/w", &[entry("alpha", EntryKind::File)]);
    assert_eq!(input(&editor), "ab");
}

const ASK: AskId = AskId(4);

fn secret(session: SessionId, ask: AskId) -> FromHelper {
    FromHelper::Secret {
        ask,
        session,
        prompt: "password for me@shop:\n".to_owned(),
    }
}

fn keep(session: SessionId, ask: AskId) -> FromHelper {
    FromHelper::Keep { ask, session }
}

/// `shop.db` being opened, nothing answered.
fn opening() -> Editor {
    let mut editor = editor();
    open(&mut editor, "shop.db");
    editor
}

fn kind(editor: &Editor) -> Option<PromptKind> {
    editor.prompt().map(|prompt| prompt.kind().clone())
}

fn answered(text: &str) -> Request {
    Request::DatabaseAnswer {
        ask: ASK,
        answer: Some(Answer::new(text.to_owned())),
    }
}

#[test]
fn a_password_is_asked_for_and_answered() {
    let mut editor = opening();
    editor.database_message(secret(SESSION, ASK));
    assert_eq!(kind(&editor), Some(PromptKind::Secret));
    assert_eq!(
        editor.prompt().map(glyph_editor::Prompt::label),
        Some("password for me@shop: ")
    );
    type_text(&mut editor, "hunter2 ");
    key(&mut editor, "ret");
    let requests = editor.take_requests();
    assert_eq!(requests, [answered("hunter2 ")]);
    assert!(!format!("{requests:?}").contains("hunter2"));
    assert_eq!(editor.prompt(), None);
    assert_eq!(editor.message(), None);
}

#[test]
fn a_pasted_password_is_the_answer() {
    let mut editor = opening();
    editor.set_clipboard_available(true);
    editor.database_message(secret(SESSION, ASK));
    editor.take_requests();
    key(&mut editor, "C-v");
    editor
        .paste_result(
            0,
            SelectionTarget::Clipboard,
            Ok("hunter2\n".to_owned()),
            Instant::now(),
        )
        .unwrap_or_else(|err| panic!("{err}"));
    key(&mut editor, "ret");
    assert!(editor.take_requests().contains(&answered("hunter2")));
}

#[test]
fn a_password_is_in_no_history_and_no_register() {
    let mut editor = opening();
    editor.database_message(secret(SESSION, ASK));
    let before = editor.history_state();
    type_text(&mut editor, "hunter2");
    key(&mut editor, "ret");
    assert_eq!(editor.history_state(), before);
    editor.take_requests();
    for command in ["command_mode", "database_open", "database_statement"] {
        run(&mut editor, command);
        for _ in 0..3 {
            key(&mut editor, "up");
            assert!(!input(&editor).contains("hunter2"), "{command}");
        }
        key(&mut editor, "esc");
    }
    let paste = editor.run("paste_after", Invocation::new(Instant::now()));
    assert!(paste.is_err(), "the register is empty");
}

#[test]
fn a_refused_password_is_no_answer() {
    for refuse in ["esc", "C-c"] {
        let mut editor = opening();
        editor.database_message(secret(SESSION, ASK));
        type_text(&mut editor, "hunter2");
        key(&mut editor, refuse);
        assert_eq!(
            editor.take_requests(),
            [Request::DatabaseAnswer {
                ask: ASK,
                answer: None,
            }],
            "{refuse}"
        );
        assert_eq!(editor.prompt(), None);
    }
}

#[test]
fn the_question_waits_for_what_is_open() {
    let mut editor = opening();
    run(&mut editor, "command_mode");
    editor.database_message(secret(SESSION, ASK));
    assert_eq!(kind(&editor), Some(PromptKind::Command));
    key(&mut editor, "esc");
    assert_eq!(kind(&editor), Some(PromptKind::Secret));
    run(&mut editor, "command_mode");
    key(&mut editor, "esc");
    assert_eq!(kind(&editor), Some(PromptKind::Secret), "put back");
}

#[test]
fn what_ends_a_session_drops_its_questions() {
    let ends: [fn(&mut Editor); 5] = [
        |editor| run(editor, "database_disconnect"),
        |editor| run(editor, "database_restart"),
        |editor| editor.database_ended("lost"),
        |editor| {
            editor.database_message(FromHelper::Failed {
                of: Of::Session(SESSION),
                error: Error::new("gone"),
            });
        },
        |editor| {
            editor.database_message(FromHelper::SessionClosed {
                session: SESSION,
                reason: "gone".to_owned(),
            });
        },
    ];
    for (n, end) in ends.into_iter().enumerate() {
        let mut editor = opening();
        editor.database_message(secret(SESSION, ASK));
        assert_eq!(kind(&editor), Some(PromptKind::Secret));
        end(&mut editor);
        assert_eq!(editor.prompt(), None, "shown, {n}");

        let mut editor = opening();
        run(&mut editor, "command_mode");
        editor.database_message(secret(SESSION, ASK));
        editor.database_message(keep(SESSION, AskId(5)));
        end(&mut editor);
        key(&mut editor, "esc");
        assert_eq!(editor.prompt(), None, "queued, {n}");
    }
}

#[test]
fn another_session_keeps_its_question() {
    let mut editor = opening();
    open(&mut editor, "other.db");
    editor.database_message(secret(SESSION, ASK));
    editor.database_message(secret(SessionId(2), AskId(5)));
    editor.database_message(FromHelper::Failed {
        of: Of::Session(SESSION),
        error: Error::new("gone"),
    });
    assert_eq!(kind(&editor), Some(PromptKind::Secret));
    key(&mut editor, "esc");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseAnswer {
            ask: AskId(5),
            answer: None,
        }]
    );
}

#[test]
fn a_question_of_a_session_that_is_gone_is_dropped() {
    let mut editor = editor();
    editor.database_message(secret(SESSION, ASK));
    editor.database_message(keep(SESSION, ASK));
    assert_eq!(editor.prompt(), None);
    assert_eq!(editor.take_requests(), Vec::<Request>::new());
}

#[test]
fn keeping_a_password_is_asked_for() {
    for (answer, keeps) in [("y", true), ("n", false), ("esc", false), ("C-c", false)] {
        let mut editor = opening();
        editor.database_message(keep(SESSION, ASK));
        assert_eq!(kind(&editor), Some(PromptKind::KeepPassword));
        assert_eq!(
            editor.prompt().map(glyph_editor::Prompt::label),
            Some("keep the password of shop.db in the keyring? y/n")
        );
        for ignored in ["x", "ret", "C-y"] {
            key(&mut editor, ignored);
        }
        assert_eq!(editor.take_requests(), Vec::<Request>::new());
        key(&mut editor, answer);
        assert_eq!(
            editor.take_requests(),
            [Request::DatabaseKeep {
                ask: ASK,
                keep: keeps,
            }],
            "{answer}"
        );
        assert_eq!(editor.prompt(), None);
    }
}

#[test]
fn a_second_question_waits_while_another_window_shows_one() {
    let mut editor = opening();
    let first = editor.active_window();
    run(&mut editor, "new_window");
    let second = *editor
        .windows()
        .iter()
        .find(|&&id| id != first)
        .unwrap_or_else(|| panic!("no window"));
    editor
        .show_window(second)
        .unwrap_or_else(|err| panic!("{err}"));
    let to = |editor: &mut Editor, window| {
        editor
            .activate(window)
            .unwrap_or_else(|err| panic!("{err}"));
    };
    to(&mut editor, first);
    editor.take_requests();
    editor.database_message(secret(SESSION, ASK));
    type_text(&mut editor, "one");
    to(&mut editor, second);
    editor.database_message(secret(SESSION, AskId(5)));
    assert_eq!(editor.prompt(), None, "the first window shows one");
    to(&mut editor, first);
    key(&mut editor, "ret");
    assert_eq!(editor.take_requests(), [answered("one")]);
    assert_eq!(kind(&editor), Some(PromptKind::Secret), "the second");
    to(&mut editor, second);
    editor.database_ended("lost");
    to(&mut editor, first);
    assert_eq!(editor.prompt(), None, "closed in the other window");
}

#[test]
fn the_question_of_a_closed_window_opens_again() {
    let mut editor = opening();
    let first = editor.active_window();
    run(&mut editor, "new_window");
    let second = *editor
        .windows()
        .iter()
        .find(|&&id| id != first)
        .unwrap_or_else(|| panic!("no window"));
    editor
        .show_window(second)
        .and_then(|()| editor.activate(second))
        .unwrap_or_else(|err| panic!("{err}"));
    editor.database_message(secret(SESSION, ASK));
    assert_eq!(kind(&editor), Some(PromptKind::Secret));
    editor
        .close_window(second)
        .unwrap_or_else(|err| panic!("{err}"));
    editor.activate(first).unwrap_or_else(|err| panic!("{err}"));
    editor.take_requests();
    run(&mut editor, "command_mode");
    key(&mut editor, "esc");
    assert_eq!(kind(&editor), Some(PromptKind::Secret));
    key(&mut editor, "esc");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseAnswer {
            ask: ASK,
            answer: None,
        }]
    );
}

#[test]
fn a_git_question_and_a_password_take_turns() {
    let mut editor = opening();
    run(&mut editor, "git_fetch");
    let job = editor
        .take_requests()
        .into_iter()
        .find_map(|request| match request {
            Request::GitSync { job, .. } => Some(job),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no sync"));
    editor.git_sync_ask(job, 1, "Password: ".to_owned());
    editor.database_message(secret(SESSION, ASK));
    type_text(&mut editor, "git");
    key(&mut editor, "ret");
    type_text(&mut editor, "db");
    editor.git_sync_done(job, SyncOutcome::Cancelled);
    key(&mut editor, "ret");
    assert_eq!(
        editor.take_requests(),
        [
            Request::GitSyncAnswer {
                ask: 1,
                answer: Some(Answer::new("git".to_owned())),
            },
            answered("db"),
        ]
    );
}

fn item(name: &str, ssh: &str) -> KeyringItem {
    KeyringItem {
        label: format!("Glyph: {name}"),
        engine: "postgres".to_owned(),
        host: "db".to_owned(),
        port: "5432".to_owned(),
        user: "me".to_owned(),
        ssh: ssh.to_owned(),
    }
}

#[test]
fn a_password_is_picked_and_forgotten() {
    let mut editor = editor();
    run(&mut editor, "database_forget_password");
    assert_eq!(editor.take_requests(), [Request::DatabasePasswords]);
    editor.database_message(FromHelper::Passwords {
        items: vec![item("a\nb", ""), item("shop", "box")],
    });
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(*picker.kind(), PickerKind::Passwords);
    let rows: Vec<String> = picker
        .items()
        .iter()
        .map(glyph_editor::Item::label)
        .collect();
    assert_eq!(rows.len(), 2);
    assert!(rows[1].contains("me@db:5432 through box"), "{rows:?}");
    key(&mut editor, "down");
    key(&mut editor, "ret");
    assert_eq!(
        kind(&editor),
        Some(PromptKind::ForgetPassword(item("shop", "box")))
    );
    assert_eq!(
        editor.prompt().map(glyph_editor::Prompt::label),
        Some("forget the password of shop? y/n")
    );
    key(&mut editor, "y");
    let forget = Request::DatabaseForget {
        item: item("shop", "box"),
    };
    assert!(editor.take_requests().contains(&forget));
    editor.database_message(FromHelper::Forgotten {
        item: item("shop", "box"),
    });
    assert_eq!(editor.message(), Some("forgot the password of shop"));
    run(&mut editor, "picker_resume");
    assert_eq!(editor.message(), Some("nothing to resume"));
}

#[test]
fn another_key_keeps_the_password() {
    let mut editor = editor();
    run(&mut editor, "database_forget_password");
    editor.database_message(FromHelper::Passwords {
        items: vec![item("shop", "")],
    });
    key(&mut editor, "ret");
    editor.take_requests();
    key(&mut editor, "n");
    assert_eq!(editor.prompt(), None);
    assert_eq!(editor.take_requests(), Vec::<Request>::new());
}

#[test]
fn a_keyring_without_passwords_or_that_fails_says_so() {
    let mut editor = editor();
    editor.database_message(FromHelper::Passwords {
        items: vec![item("shop", "")],
    });
    assert!(editor.picker().is_none(), "nobody asked");
    run(&mut editor, "database_forget_password");
    editor.database_message(FromHelper::Passwords { items: Vec::new() });
    assert!(editor.picker().is_none());
    assert_eq!(
        editor.message(),
        Some("the keyring has no database password")
    );
    run(&mut editor, "database_forget_password");
    editor.database_message(FromHelper::KeyringFailed {
        error: Error::new("no keyring is running"),
    });
    assert_eq!(editor.message(), Some("no keyring is running"));
}

const CONNECTIONS: &str = "[connections.shop]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     database = \"shop\"\n\
     [connections.local]\n\
     engine = \"sqlite\"\n\
     path = \"~/local.db\"\n";

fn connected() -> Editor {
    let mut editor = editor();
    let databases = glyph_config::Databases::parse(CONNECTIONS, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(databases);
    editor
}

fn picked_rows(editor: &Editor) -> Vec<String> {
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(*picker.kind(), PickerKind::Connections);
    picker
        .items()
        .iter()
        .map(glyph_editor::Item::label)
        .collect()
}

#[test]
fn without_connections_the_config_is_named() {
    let mut editor = editor();
    run(&mut editor, "database_connect");
    assert!(editor.picker().is_none());
    assert_eq!(
        editor.message(),
        Some("databases.toml has no connections; database_config opens it")
    );
    run(&mut editor, "database_config");
    assert_eq!(editor.take_requests(), [Request::DatabaseConfig]);
}

#[test]
fn a_connection_is_picked_opened_and_picked_again() {
    let mut editor = connected();
    run(&mut editor, "database_connect");
    let rows = picked_rows(&editor);
    assert_eq!(rows.len(), 2);
    assert!(rows[0].contains("shop") && rows[0].contains("postgres"));
    assert!(rows[0].contains("me@db:5432/shop"), "{rows:?}");
    assert!(rows[1].contains("~/local.db"), "{rows:?}");
    key(&mut editor, "ret");
    let connection = editor
        .databases()
        .get("shop")
        .cloned()
        .unwrap_or_else(|| panic!("no shop"));
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseConnect {
            session: SESSION,
            connection,
        }]
    );
    run(&mut editor, "database_connect");
    assert!(picked_rows(&editor)[0].contains("connecting"));
    key(&mut editor, "esc");
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "PostgreSQL 17".to_owned(),
    });
    assert_eq!(editor.message(), Some("opened shop, PostgreSQL 17"));
    run(&mut editor, "database_connect");
    assert!(picked_rows(&editor)[0].contains("open"));
    key(&mut editor, "ret");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(editor.message(), Some("statements run in shop"));
}

#[test]
fn a_lost_session_shows_and_connects_on_its_next_statement() {
    let mut editor = connected();
    run(&mut editor, "database_connect");
    key(&mut editor, "ret");
    editor.take_requests();
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "PostgreSQL 17".to_owned(),
    });
    let before = editor.focused_view().document();
    statement(&mut editor, "select 1");
    editor.database_message(columns(RUN));
    editor.database_message(rows(RUN, &["1"], false));
    let result = editor.focused_view().document();
    let status = |editor: &Editor| editor.database_status(result);
    assert_eq!(
        status(&editor),
        Some(("shop RO".to_owned(), glyph_editor::DatabaseLink::Up))
    );
    editor.database_message(FromHelper::Lost {
        session: SESSION,
        reason: "the server\nis gone".to_owned(),
    });
    assert_eq!(
        status(&editor),
        Some((
            "shop disconnected".to_owned(),
            glyph_editor::DatabaseLink::Lost
        ))
    );
    assert_eq!(
        editor.message(),
        Some("shop disconnected: the server is gone; the next statement connects again")
    );
    assert_eq!(
        statement(&mut editor, "select 2"),
        [Request::DatabaseRun {
            session: SESSION,
            run: RunId(2),
            sql: Sql("select 2".to_owned()),
        }]
    );
    editor.database_message(FromHelper::Connecting { session: SESSION });
    assert_eq!(
        status(&editor).map(|(text, _)| text).as_deref(),
        Some("connecting to shop…")
    );
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "PostgreSQL 17".to_owned(),
    });
    assert_eq!(editor.message(), Some("connected again to shop"));
    assert_eq!(
        status(&editor).map(|(text, _)| text).as_deref(),
        Some("shop RO")
    );
    assert_eq!(editor.database_status(before), None);
}
