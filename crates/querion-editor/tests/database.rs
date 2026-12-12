use std::path::PathBuf;
use std::time::Instant;

use querion_config::{Key, KeyCode, Modifiers};
use querion_core::Rope;
use querion_db_protocol::{
    Access, AskId, Cell, Class, Column, Error, Export, Format, FromHelper, KeyringItem, Of, RunId,
    SessionId, Sql,
};
use querion_editor::{
    Answer, DirEntry, DocumentId, Editor, EntryKind, Invocation, KeyPress, Mode, PickerKind,
    PromptKind, ReadOnly, Request, SelectionTarget,
};

const SESSION: SessionId = SessionId(1);
const RUN: RunId = RunId(1);

fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    editor.set_working_dir(PathBuf::from("/w"));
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
        .map_or_else(|| panic!("no prompt"), querion_editor::Prompt::input)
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
            access: Access::default(),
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
fn a_grid_of_a_file_opened_by_path_has_no_tint() {
    let (editor, _) = paged();
    let view = editor.focused();
    assert!(editor.grid_of_view(view).is_some());
    assert_eq!(editor.grid_tint(view), None);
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
        editor.prompt().map(querion_editor::Prompt::label),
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
        .map_or_else(|err| panic!("{err}"), querion_editor::Document::version);
    editor.database_ended("the database helper stopped; connections closed");
    assert_eq!(
        editor.message(),
        Some("the database helper stopped; connections closed")
    );
    assert_eq!(
        editor
            .document(document)
            .map(querion_editor::Document::version),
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
            access: Access::default(),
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
    assert!(editor.path_dir_result(*seq, entries));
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
        editor.prompt().map(querion_editor::Prompt::label),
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
            editor.prompt().map(querion_editor::Prompt::label),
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

fn item(name: &str, ssh: &str) -> KeyringItem {
    KeyringItem {
        label: format!("Querion: {name}"),
        engine: "postgres".to_owned(),
        host: "db".to_owned(),
        port: "5432".to_owned(),
        user: "me".to_owned(),
        ssh: ssh.to_owned(),
        docker: None,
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
        .map(querion_editor::Item::label)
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
        editor.prompt().map(querion_editor::Prompt::label),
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
    let databases = querion_config::Databases::parse(CONNECTIONS, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(databases);
    editor
}

fn picked_rows(editor: &Editor) -> Vec<String> {
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert_eq!(
        *picker.kind(),
        PickerKind::Connections {
            pick: querion_editor::picker::ConnectionPick::Open
        }
    );
    picker
        .items()
        .iter()
        .map(querion_editor::Item::label)
        .collect()
}

#[test]
fn without_connections_the_picker_offers_to_add_one() {
    let mut editor = editor();
    run(&mut editor, "database_connect");
    assert_eq!(picked_rows(&editor), ["Add a connection"]);
    key(&mut editor, "ret");
    assert!(matches!(
        editor.picker().map(querion_editor::Picker::kind),
        Some(PickerKind::ConnectionForm { title }) if title == "New connection"
    ));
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
    assert_eq!(status(&editor), Some(("shop".to_owned(), false)));
    editor.database_message(FromHelper::Lost {
        session: SESSION,
        reason: "the server\nis gone".to_owned(),
    });
    assert_eq!(
        status(&editor),
        Some(("shop disconnected".to_owned(), true))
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
        Some("shop")
    );
    assert_eq!(editor.database_status(before), None);
}

const LISTED: &str = "[connections.shared]\n\
     engine = \"sqlite\"\n\
     path = \"/s.db\"\n\
     [connections.blog]\n\
     engine = \"sqlite\"\n\
     path = \"/b.db\"\n\
     projects = [\"/blog\"]\n\
     [connections.nobody]\n\
     engine = \"sqlite\"\n\
     path = \"/n.db\"\n\
     projects = []\n\
     [connections.shop]\n\
     engine = \"sqlite\"\n\
     path = \"/w.db\"\n";

fn configured(dir: &str) -> Editor {
    let mut editor = editor();
    editor.set_working_dir(PathBuf::from(dir));
    let databases = querion_config::Databases::parse(LISTED, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(databases);
    editor
}

fn names(editor: &Editor) -> Vec<String> {
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    picker
        .items()
        .iter()
        .map(|item| item.cells[0].text.to_string())
        .collect()
}

#[test]
fn every_connection_is_listed_in_file_order_from_any_directory() {
    for dir in ["/w/api", "/blog", "/home/u", "/"] {
        let mut editor = configured(dir);
        run(&mut editor, "database_connect");
        assert_eq!(
            names(&editor),
            ["shared", "blog", "nobody", "shop"],
            "{dir}"
        );
        assert_eq!(
            editor.picker().map(querion_editor::Picker::hints),
            Some("ret connect  A-n add  A-e edit  A-d remove".to_owned())
        );
    }
}

#[test]
fn the_open_connections_picker_follows_a_changed_file() {
    let mut editor = configured("/w");
    run(&mut editor, "database_connect");
    let fewer = LISTED.replace(
        "[connections.nobody]\n\
     engine = \"sqlite\"\n\
     path = \"/n.db\"\n\
     projects = []\n",
        "",
    );
    let databases = querion_config::Databases::parse(&fewer, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(databases);
    assert_eq!(names(&editor), ["shared", "blog", "shop"]);
    select(&mut editor, "blog");
    key(&mut editor, "ret");
    let opened = editor.take_requests();
    assert!(
        opened.iter().any(|request| matches!(
            request,
            Request::DatabaseConnect { connection, .. } if connection.name == "blog"
        )),
        "{opened:?}"
    );
}

fn select(editor: &mut Editor, name: &str) {
    let at = names(editor)
        .iter()
        .position(|row| row == name)
        .unwrap_or_else(|| panic!("no row {name}"));
    for _ in 0..at {
        key(editor, "down");
    }
}

fn form_rows(editor: &Editor) -> Vec<String> {
    let picker = editor.picker().unwrap_or_else(|| panic!("no picker"));
    assert!(
        matches!(picker.kind(), PickerKind::ConnectionForm { .. }),
        "{:?}",
        picker.kind()
    );
    picker
        .items()
        .iter()
        .map(querion_editor::Item::label)
        .collect()
}

fn selected_field(editor: &Editor) -> Option<String> {
    editor
        .picker()
        .and_then(querion_editor::Picker::selected_item)
        .map(|item| item.cells[0].text.to_string())
}

fn select_field(editor: &mut Editor, field: &str) {
    let at = form_rows(editor)
        .iter()
        .position(|row| row.split("  ").next() == Some(field))
        .unwrap_or_else(|| panic!("no field {field}"));
    let now = editor
        .picker()
        .and_then(|picker| {
            picker
                .items()
                .iter()
                .position(|item| Some(item) == picker.selected_item())
        })
        .unwrap_or(0);
    for _ in now..at {
        key(editor, "down");
    }
    for _ in at..now {
        key(editor, "up");
    }
}

fn type_field(editor: &mut Editor, field: &str, value: &str) {
    select_field(editor, field);
    key(editor, "ret");
    assert!(
        matches!(
            editor.prompt().map(querion_editor::Prompt::kind),
            Some(PromptKind::FormField(_))
        ),
        "{:?}",
        editor.prompt()
    );
    key(editor, "C-u");
    type_text(editor, value);
    key(editor, "ret");
}

fn edit_ids(editor: &mut Editor) -> Vec<(u64, querion_config::DatabaseEdit, String)> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(|request| match request {
            Request::DatabaseEdit { id, edit, done } => Some((id, edit, done)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_new_connection_is_named_db() {
    let mut editor = configured("/w");
    run(&mut editor, "database_add");
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::ConnectionForm {
            title: "New connection".to_owned()
        })
    );
    assert_eq!(
        editor.picker().map(querion_editor::Picker::hints),
        Some(
            "ret change  A-s save  A-t test  A-k password  A-u URL  A-v .env  A-f find".to_owned()
        )
    );
    assert_eq!(
        form_rows(&editor),
        [
            "name  db",
            "engine  postgres",
            "host  missing",
            "port  5432",
            "docker  none",
            "compose  none",
            "ssh  none, this machine",
            "user  missing",
            "database  the user's name",
            "tls  verify; prefer for this machine",
            "ca  the system's",
            "client-cert  none",
            "client-key  none",
            "password  ask",
            "read-only  no",
            "commit  manual",
            "color  none",
        ]
    );
    assert_eq!(selected_field(&editor).as_deref(), Some("host"));
    key(&mut editor, "A-s");
    assert_eq!(editor.message(), Some("host: missing; not saved"));
    assert_eq!(edit_ids(&mut editor), []);
    type_field(&mut editor, "host", "db.example.com");
    assert_eq!(selected_field(&editor).as_deref(), Some("host"));
    type_field(&mut editor, "user", "shop_ro");
    key(&mut editor, "A-s");
    let edits = edit_ids(&mut editor);
    let [(id, querion_config::DatabaseEdit::Add(connection), done)] = edits.as_slice() else {
        panic!("{edits:?}");
    };
    assert_eq!(done, "db added");
    assert_eq!(connection.name, "db");
    assert!(editor.picker().is_some(), "open until written");
    editor.database_edited(
        *id,
        Some(querion_config::Databases::default()),
        done.clone(),
    );
    assert!(editor.picker().is_none());
    assert_eq!(editor.message(), Some("db added"));
}

#[test]
fn a_cancelled_value_and_a_choice_come_back_to_their_field() {
    let mut editor = configured("/w");
    run(&mut editor, "database_add");
    select_field(&mut editor, "port");
    key(&mut editor, "ret");
    type_text(&mut editor, "99");
    key(&mut editor, "esc");
    assert_eq!(selected_field(&editor).as_deref(), Some("port"));
    assert!(form_rows(&editor).contains(&"port  5432".to_owned()));
    select_field(&mut editor, "engine");
    key(&mut editor, "ret");
    assert_eq!(selected_field(&editor).as_deref(), Some("engine"));
    assert!(form_rows(&editor).contains(&"socket  none".to_owned()));
    key(&mut editor, "ret");
    assert_eq!(form_rows(&editor)[2], "path  missing");
}

#[test]
fn esc_on_a_changed_form_asks_before_dropping_it() {
    let mut editor = configured("/w");
    run(&mut editor, "database_add");
    key(&mut editor, "esc");
    assert!(editor.picker().is_none() && editor.prompt().is_none());
    run(&mut editor, "database_add");
    type_field(&mut editor, "host", "db");
    key(&mut editor, "esc");
    assert_eq!(
        editor.prompt().map(querion_editor::Prompt::label),
        Some("discard changes? y/n")
    );
    key(&mut editor, "n");
    assert!(form_rows(&editor).contains(&"host  db".to_owned()));
    key(&mut editor, "esc");
    key(&mut editor, "y");
    assert!(editor.picker().is_none() && editor.prompt().is_none());
}

#[test]
fn an_edit_changes_the_connection_and_a_bad_value_refuses_saving() {
    let mut editor = configured("/w");
    run(&mut editor, "database_edit");
    assert_eq!(
        editor.picker().map(querion_editor::Picker::hints),
        Some("ret edit  A-n add  A-e edit  A-d remove".to_owned())
    );
    key(&mut editor, "ret");
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::ConnectionForm {
            title: "Connection shared".to_owned()
        })
    );
    key(&mut editor, "A-s");
    assert_eq!(editor.message(), Some("shared is unchanged"));
    assert!(editor.picker().is_none());
    assert_eq!(edit_ids(&mut editor), []);
    run(&mut editor, "database_edit");
    key(&mut editor, "A-e");
    type_field(&mut editor, "name", "blog");
    assert!(form_rows(&editor).contains(&"name  blog  blog is taken".to_owned()));
    key(&mut editor, "A-s");
    assert_eq!(editor.message(), Some("name: blog is taken; not saved"));
    type_field(&mut editor, "name", "store");
    type_field(&mut editor, "path", "/store.db");
    key(&mut editor, "A-s");
    let edits = edit_ids(&mut editor);
    let [(id, querion_config::DatabaseEdit::Change { name, connection }, done)] = edits.as_slice()
    else {
        panic!("{edits:?}");
    };
    assert_eq!(
        (name.as_str(), connection.name.as_str()),
        ("shared", "store")
    );
    assert_eq!(done, "store saved");
    key(&mut editor, "A-s");
    assert_eq!(editor.message(), Some("store is being saved"));
    editor.database_edited(
        *id,
        None,
        "databases.toml has errors; fix them first".to_owned(),
    );
    assert!(form_rows(&editor).contains(&"name  store".to_owned()));
    assert_eq!(
        editor.message(),
        Some("databases.toml has errors; fix them first")
    );
    key(&mut editor, "A-s");
    assert_eq!(edit_ids(&mut editor).len(), 1);
}

#[test]
fn alt_n_and_alt_e_open_the_form_from_the_connections_picker() {
    let mut editor = configured("/w");
    run(&mut editor, "database_connect");
    select(&mut editor, "shared");
    key(&mut editor, "A-e");
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::ConnectionForm {
            title: "Connection shared".to_owned()
        })
    );
    key(&mut editor, "esc");
    run(&mut editor, "database_connect");
    key(&mut editor, "A-n");
    assert_eq!(form_rows(&editor)[0], "name  db");
}

const SERVERS: &str = "[connections.a]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     keyring = true\n\
     [connections.b]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     [connections.c]\n\
     engine = \"mysql\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     keyring = true\n";

fn servers(source: &str) -> querion_config::Databases {
    querion_config::Databases::parse(source, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"))
}

#[test]
fn removing_asks_yes_or_no() {
    let mut editor = editor();
    editor.set_databases(servers(SERVERS));
    run(&mut editor, "database_remove");
    assert_eq!(names(&editor), ["a", "b", "c"]);
    key(&mut editor, "ret");
    assert_eq!(
        editor.prompt().map(querion_editor::Prompt::label),
        Some("remove a? y/n")
    );
    key(&mut editor, "n");
    assert_eq!(edit_ids(&mut editor), []);
    run(&mut editor, "database_remove");
    select(&mut editor, "c");
    key(&mut editor, "ret");
    key(&mut editor, "y");
    assert!(matches!(
        edit_ids(&mut editor).as_slice(),
        [(_, querion_config::DatabaseEdit::Remove { name }, done)]
            if name == "c" && done == "c removed"
    ));
}

#[test]
fn removing_closes_its_sessions_and_forgets_a_password_of_its_own() {
    let mut editor = editor();
    editor.set_databases(servers(SERVERS));
    run(&mut editor, "database_connect");
    select(&mut editor, "c");
    key(&mut editor, "ret");
    editor.take_requests();
    run(&mut editor, "database_connect");
    key(&mut editor, "A-d");
    key(&mut editor, "y");
    let edits = edit_ids(&mut editor);
    let [(id, querion_config::DatabaseEdit::Remove { name }, done)] = edits.as_slice() else {
        panic!("{edits:?}");
    };
    assert_eq!((name.as_str(), done.as_str()), ("a", "a removed"));
    let without_a = SERVERS.replacen(
        "[connections.a]\nengine = \"postgres\"\nhost = \"db\"\nuser = \"me\"\nkeyring = true\n",
        "",
        1,
    );
    editor.database_edited(*id, Some(servers(&without_a)), done.clone());
    assert_eq!(editor.take_requests(), [], "b has the same account");
    assert_eq!(editor.message(), Some("a removed"));
    run(&mut editor, "database_remove");
    select(&mut editor, "c");
    key(&mut editor, "ret");
    key(&mut editor, "y");
    let edits = edit_ids(&mut editor);
    let [(id, _, done)] = edits.as_slice() else {
        panic!("{edits:?}");
    };
    editor.database_edited(*id, Some(servers("")), done.clone());
    let requests = editor.take_requests();
    assert_eq!(
        requests,
        [
            Request::DatabaseClose { session: SESSION },
            Request::DatabaseForget {
                item: KeyringItem {
                    label: "Querion: c".to_owned(),
                    engine: "mysql".to_owned(),
                    host: "db".to_owned(),
                    port: "3306".to_owned(),
                    user: "me".to_owned(),
                    ssh: String::new(),
                    docker: None,
                },
            },
        ]
    );
}

fn requests_of<T>(editor: &mut Editor, pick: impl Fn(Request) -> Option<T>) -> Vec<T> {
    editor
        .take_requests()
        .into_iter()
        .filter_map(pick)
        .collect()
}

fn item_of(name: &str, engine: &str, host: &str, port: &str) -> KeyringItem {
    KeyringItem {
        label: format!("Querion: {name}"),
        engine: engine.to_owned(),
        host: host.to_owned(),
        port: port.to_owned(),
        user: "me".to_owned(),
        ssh: String::new(),
        docker: None,
    }
}

/// The form of a new connection, its host and user typed.
fn new_server() -> Editor {
    let mut editor = editor();
    run(&mut editor, "database_add");
    type_field(&mut editor, "host", "db");
    type_field(&mut editor, "user", "me");
    editor.take_requests();
    editor
}

fn give_password(editor: &mut Editor, password: &str) {
    key(editor, "A-k");
    assert_eq!(
        kind(editor),
        Some(PromptKind::FormSecret(querion_editor::FormSecret::Password))
    );
    type_text(editor, password);
    key(editor, "ret");
}

#[test]
fn a_password_given_is_drawn_as_given_and_kept_nowhere() {
    let mut editor = new_server();
    let before = editor.history_state();
    give_password(&mut editor, "hunter2");
    assert!(form_rows(&editor).contains(&"password  ask; given".to_owned()));
    assert_eq!(selected_field(&editor).as_deref(), Some("password"));
    assert_eq!(editor.history_state(), before);
    assert!(!format!("{:?}", editor.take_requests()).contains("hunter2"));
    key(&mut editor, "A-k");
    key(&mut editor, "esc");
    assert!(form_rows(&editor).contains(&"password  ask; given".to_owned()));
    key(&mut editor, "A-k");
    key(&mut editor, "ret");
    assert!(form_rows(&editor).contains(&"password  ask".to_owned()));
}

#[test]
fn saving_a_password_asks_to_keep_it_and_stores_it_before_writing() {
    let mut editor = new_server();
    give_password(&mut editor, "hunter2");
    key(&mut editor, "A-s");
    assert_eq!(
        editor.prompt().map(querion_editor::Prompt::label),
        Some("keep the password of db in the keyring? y/n")
    );
    key(&mut editor, "y");
    let item = item_of("db", "postgres", "db", "5432");
    let asked = requests_of(&mut editor, |request| match request {
        Request::DatabaseStore { item, password } => Some((item, password)),
        _ => None,
    });
    let [(to_keep, password)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!((to_keep, password.as_str()), (&item, "hunter2"));
    key(&mut editor, "A-s");
    assert_eq!(editor.message(), Some("db is being saved"));
    editor.database_message(FromHelper::Stored {
        item: item.clone(),
        error: None,
    });
    let edits = edit_ids(&mut editor);
    let [(_, querion_config::DatabaseEdit::Add(connection), done)] = edits.as_slice() else {
        panic!("{edits:?}");
    };
    assert_eq!(done, "db added");
    assert!(matches!(&connection.place, querion_config::Place::Server(server) if server.keyring));
    assert!(!format!("{connection:?}{edits:?}").contains("hunter2"));
}

#[test]
fn no_keyring_saves_without_the_password_and_says_so() {
    let mut editor = new_server();
    give_password(&mut editor, "pw");
    select_field(&mut editor, "password");
    key(&mut editor, "ret");
    assert!(form_rows(&editor).contains(&"password  keep in the keyring; given".to_owned()));
    key(&mut editor, "A-s");
    assert_eq!(editor.prompt(), None, "kept already: no question");
    editor.take_requests();
    editor.database_message(FromHelper::Stored {
        item: item_of("db", "postgres", "db", "5432"),
        error: Some("no keyring is running".to_owned()),
    });
    let edits = edit_ids(&mut editor);
    let [(_, querion_config::DatabaseEdit::Add(connection), done)] = edits.as_slice() else {
        panic!("{edits:?}");
    };
    assert_eq!(
        done,
        "db added; the keyring is not available, its password will be asked"
    );
    assert!(matches!(&connection.place, querion_config::Place::Server(server) if !server.keyring));
}

#[test]
fn no_to_keeping_saves_without_the_password() {
    let mut editor = new_server();
    give_password(&mut editor, "pw");
    key(&mut editor, "A-s");
    key(&mut editor, "n");
    let requests = editor.take_requests();
    assert!(
        !requests
            .iter()
            .any(|request| matches!(request, Request::DatabaseStore { .. }))
    );
    assert!(
        requests
            .iter()
            .any(|request| matches!(request, Request::DatabaseEdit { .. }))
    );
    let mut editor = new_server();
    give_password(&mut editor, "pw");
    key(&mut editor, "A-s");
    key(&mut editor, "esc");
    assert!(form_rows(&editor).contains(&"password  ask; given".to_owned()));
    assert_eq!(edit_ids(&mut editor), []);
}

fn test_session(editor: &mut Editor) -> (SessionId, querion_config::Connection) {
    let opened = requests_of(editor, |request| match request {
        Request::DatabaseConnect {
            session,
            connection,
        } => Some((session, connection)),
        _ => None,
    });
    let [(session, connection)] = opened.as_slice() else {
        panic!("{opened:?}");
    };
    (*session, connection.clone())
}

#[test]
fn a_test_offers_the_password_given_and_says_the_server() {
    let mut editor = new_server();
    give_password(&mut editor, "pw");
    key(&mut editor, "A-t");
    assert_eq!(editor.message(), Some("testing db…"));
    let (session, connection) = test_session(&mut editor);
    assert!(connection.read_only, "a test changes nothing");
    editor.database_message(secret(session, ASK));
    assert_eq!(editor.take_requests(), [answered("pw")]);
    assert!(editor.prompt().is_none());
    editor.database_message(keep(session, ASK));
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseKeep {
            ask: ASK,
            keep: false
        }]
    );
    editor.database_message(FromHelper::Opened {
        session,
        server: "PostgreSQL 17.2, TLS".to_owned(),
    });
    assert_eq!(editor.message(), Some("connected: PostgreSQL 17.2, TLS"));
    assert_eq!(editor.take_requests(), [Request::DatabaseClose { session }]);
    assert!(form_rows(&editor).contains(&"password  ask; given".to_owned()));
}

#[test]
fn a_password_typed_for_a_test_stays_in_the_form() {
    let mut editor = new_server();
    key(&mut editor, "A-t");
    let (session, _) = test_session(&mut editor);
    editor.database_message(secret(session, ASK));
    assert_eq!(
        kind(&editor),
        Some(PromptKind::Secret),
        "the form steps aside"
    );
    type_text(&mut editor, "typed");
    key(&mut editor, "ret");
    assert_eq!(editor.take_requests(), [answered("typed")]);
    assert!(form_rows(&editor).contains(&"password  ask".to_owned()));
    editor.database_message(FromHelper::Opened {
        session,
        server: "PostgreSQL 17.2".to_owned(),
    });
    assert!(form_rows(&editor).contains(&"password  ask; given".to_owned()));
}

#[test]
fn a_failed_test_says_the_error_and_keeps_no_password() {
    let mut editor = new_server();
    key(&mut editor, "A-t");
    let (session, _) = test_session(&mut editor);
    editor.database_message(secret(session, ASK));
    type_text(&mut editor, "wrong");
    key(&mut editor, "ret");
    editor.take_requests();
    editor.database_message(FromHelper::Failed {
        of: Of::Session(session),
        error: Error::new("password authentication failed"),
    });
    assert_eq!(
        editor.message(),
        Some("cannot connect: password authentication failed")
    );
    assert!(form_rows(&editor).contains(&"password  ask".to_owned()));
    assert_eq!(editor.take_requests(), [Request::DatabaseClose { session }]);
}

#[test]
fn a_bad_value_is_not_tested() {
    let mut editor = editor();
    run(&mut editor, "database_add");
    key(&mut editor, "A-t");
    assert_eq!(editor.message(), Some("host: missing; not tested"));
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn a_url_is_asked_in_secret_and_fills_the_form() {
    let mut editor = new_server();
    let before = editor.history_state();
    key(&mut editor, "A-u");
    assert_eq!(
        kind(&editor),
        Some(PromptKind::FormSecret(querion_editor::FormSecret::Url))
    );
    type_text(
        &mut editor,
        "mysql://app:s3cr%23t@db.example.com:3307/shop?sslmode=verify-ca&charset=utf8",
    );
    key(&mut editor, "ret");
    assert_eq!(
        editor.message(),
        Some(
            "filled from URL, password given; verify-ca is taken as verify, which checks the name too; not taken: charset"
        )
    );
    let rows = form_rows(&editor);
    for row in [
        "engine  mysql",
        "host  db.example.com",
        "port  3307",
        "user  app",
        "database  shop",
        "tls  verify",
        "password  ask; given",
    ] {
        assert!(rows.contains(&row.to_owned()), "{row} in {rows:?}");
    }
    assert!(!format!("{rows:?}{:?}", editor.take_requests()).contains("s3cr"));
    assert_eq!(editor.history_state(), before);
    key(&mut editor, "A-u");
    type_text(&mut editor, "ftp://x");
    key(&mut editor, "ret");
    assert_eq!(
        editor.message(),
        Some(
            "URL not taken: the URL's scheme is not taken; postgres, mysql, mariadb and sqlite are"
        )
    );
}

#[test]
fn tab_in_the_form_s_ssh_completes_the_host_after_the_user() {
    let mut editor = new_server();
    select_field(&mut editor, "ssh");
    let _ = editor.take_requests();
    key(&mut editor, "ret");
    let seq = requests_of(&mut editor, |request| match request {
        Request::SshHosts { seq } => Some(seq),
        _ => None,
    });
    editor.set_ssh_hosts(seq[0], vec!["bastion".to_owned(), "db1".to_owned()]);
    type_text(&mut editor, "deploy@ba");
    key(&mut editor, "tab");
    key(&mut editor, "ret");
    assert!(
        form_rows(&editor).contains(&"ssh  deploy@bastion".to_owned()),
        "{:?}",
        form_rows(&editor)
    );
}

#[test]
fn alt_v_asks_for_the_working_directory_s_env_and_fills_the_form() {
    let mut editor = new_server();
    key(&mut editor, "A-v");
    assert_eq!(kind(&editor), Some(PromptKind::EnvFile));
    assert_eq!(
        editor
            .prompt()
            .map(|prompt| (prompt.label().to_owned(), prompt.input().to_owned())),
        Some((".env file: ".to_owned(), ".env".to_owned()))
    );
    key(&mut editor, "ret");
    assert!(editor.prompt().is_none());
    let reads = requests_of(&mut editor, |request| match request {
        Request::DatabaseEnv { id, path } => Some((id, path)),
        _ => None,
    });
    let [(id, path)] = reads.as_slice() else {
        panic!("{reads:?}");
    };
    assert_eq!(path, &PathBuf::from("/w/.env"));
    editor.database_env_read(
        *id,
        Ok(Answer::new(
            "DB_CONNECTION=sqlite\nDB_DATABASE=database/app.sqlite\n".to_owned(),
        )),
    );
    assert_eq!(editor.message(), Some("filled from .env"));
    assert!(form_rows(&editor).contains(&"path  /w/database/app.sqlite".to_owned()));
    assert!(
        editor
            .take_requests()
            .iter()
            .all(|request| !matches!(request, Request::DatabaseConnect { .. })),
        "reading .env connects nowhere"
    );
    key(&mut editor, "A-v");
    key(&mut editor, "ret");
    let id = requests_of(&mut editor, |request| match request {
        Request::DatabaseEnv { id, .. } => Some(id),
        _ => None,
    });
    editor.database_env_read(id[0], Err("no such file".to_owned()));
    assert_eq!(editor.message(), Some(".env not taken: no such file"));
}

#[test]
fn the_env_prompt_takes_a_path_from_the_working_directory_or_home() {
    let mut editor = new_server();
    let env_paths = |editor: &mut Editor, typed: &str| {
        key(editor, "A-v");
        key(editor, "C-u");
        type_text(editor, typed);
        key(editor, "ret");
        requests_of(editor, |request| match request {
            Request::DatabaseEnv { path, .. } => Some(path),
            _ => None,
        })
    };
    assert_eq!(
        env_paths(&mut editor, "api/.env.local"),
        [PathBuf::from("/w/api/.env.local")]
    );
    assert_eq!(
        env_paths(&mut editor, "~/shop/.env"),
        [PathBuf::from("/home/u/shop/.env")]
    );
    assert_eq!(
        env_paths(&mut editor, "/x/.env"),
        [PathBuf::from("/x/.env")]
    );
    key(&mut editor, "A-v");
    key(&mut editor, "esc");
    assert!(editor.prompt().is_none());
    assert!(form_rows(&editor).contains(&"host  db".to_owned()));
    assert_eq!(editor.take_requests(), []);
}

#[test]
fn a_relative_sqlite_path_in_an_env_is_under_the_env_s_directory() {
    let mut editor = new_server();
    key(&mut editor, "A-v");
    key(&mut editor, "C-u");
    type_text(&mut editor, "api/.env");
    key(&mut editor, "ret");
    let id = requests_of(&mut editor, |request| match request {
        Request::DatabaseEnv { id, .. } => Some(id),
        _ => None,
    });
    editor.database_env_read(
        id[0],
        Ok(Answer::new(
            "DB_CONNECTION=sqlite\nDB_DATABASE=app.sqlite\n".to_owned(),
        )),
    );
    assert!(form_rows(&editor).contains(&"path  /w/api/app.sqlite".to_owned()));
}

const KEPT: &str = "[connections.a]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     keyring = true\n";

#[test]
fn the_form_asks_the_keyring_whether_it_has_the_password() {
    let mut editor = editor();
    editor.set_databases(servers(KEPT));
    run(&mut editor, "database_edit");
    key(&mut editor, "ret");
    let item = item_of("a", "postgres", "db", "5432");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseHas { item: item.clone() }]
    );
    assert!(form_rows(&editor).contains(&"password  keep in the keyring".to_owned()));
    editor.database_message(FromHelper::Has {
        item,
        kept: Some(true),
    });
    assert!(form_rows(&editor).contains(&"password  keep in the keyring; one is kept".to_owned()));
}

#[test]
fn a_changed_host_offers_to_forget_the_old_password_and_moves_none() {
    let mut editor = editor();
    editor.set_databases(servers(KEPT));
    run(&mut editor, "database_connect");
    key(&mut editor, "ret");
    editor.take_requests();
    run(&mut editor, "database_edit");
    key(&mut editor, "ret");
    editor.take_requests();
    type_field(&mut editor, "host", "db2");
    key(&mut editor, "A-s");
    let requests = editor.take_requests();
    assert!(
        !requests
            .iter()
            .any(|request| matches!(request, Request::DatabaseStore { .. })),
        "{requests:?}"
    );
    let [Request::DatabaseEdit { id, done, .. }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    editor.database_edited(
        *id,
        Some(servers(&KEPT.replace("\"db\"", "\"db2\""))),
        done.clone(),
    );
    assert_eq!(
        editor.prompt().map(querion_editor::Prompt::label),
        Some("forget the old password of a? y/n")
    );
    key(&mut editor, "y");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseForget {
            item: item_of("a", "postgres", "db", "5432"),
        }]
    );
}

#[test]
fn an_open_session_of_a_changed_connection_is_marked() {
    let mut editor = editor();
    editor.set_databases(servers(KEPT));
    run(&mut editor, "database_connect");
    key(&mut editor, "ret");
    editor.take_requests();
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "PostgreSQL 17".to_owned(),
    });
    let document = statement_document(&mut editor);
    assert_eq!(
        editor.database_status(document).map(|(text, _)| text),
        Some("a".to_owned())
    );
    editor.set_databases(servers(&KEPT.replace("\"db\"", "\"db2\"")));
    assert_eq!(
        editor.database_status(document).map(|(text, _)| text),
        Some("a (changed)".to_owned())
    );
}

/// The result document of a statement run in the session opened last.
fn statement_document(editor: &mut Editor) -> DocumentId {
    statement(editor, "select 1");
    editor.database_message(columns(RUN));
    editor.database_message(rows(RUN, &["1"], false));
    editor.database_message(done(RUN, None));
    editor.focused_view().document()
}

fn running(name: &str, image: &str, project: &str) -> querion_config::docker::Running {
    querion_config::docker::Running {
        id: format!("{name}-id"),
        names: name.to_owned(),
        image: image.to_owned(),
        ports: "5432/tcp".to_owned(),
        status: "Up 3 minutes (healthy)".to_owned(),
        project: project.to_owned(),
        service: if project.is_empty() {
            String::new()
        } else {
            "db".to_owned()
        },
    }
}

/// `database_docker` with `listed` answered; the job's id.
fn docker_listed(
    editor: &mut Editor,
    listed: Vec<querion_config::docker::Running>,
    context: Option<&str>,
) {
    run(editor, "database_docker");
    let requests = editor.take_requests();
    let [Request::DatabaseDockerList { job, ssh: None }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    editor.database_docker_listed(*job, Ok((listed, context.map(str::to_owned))));
}

fn picker_labels(editor: &Editor) -> Vec<String> {
    editor
        .picker()
        .unwrap_or_else(|| panic!("no picker"))
        .items()
        .iter()
        .map(querion_editor::Item::label)
        .collect()
}

/// Picks the first container, its account answered with `user`.
fn docker_connected(editor: &mut Editor, user: Option<&str>) -> querion_config::Connection {
    docker_listed(
        editor,
        vec![running("shop-db-1", "postgres:17", "shop")],
        None,
    );
    key(editor, "ret");
    let requests = editor.take_requests();
    let [
        Request::DatabaseDockerAccount {
            job,
            id,
            engine,
            ssh: None,
        },
    ] = requests.as_slice()
    else {
        panic!("{requests:?}");
    };
    assert_eq!(
        (id.as_str(), *engine),
        ("shop-db-1-id", querion_config::Engine::Postgres)
    );
    editor.database_docker_account(
        *job,
        Ok((user.map(str::to_owned), Some("orders".to_owned()))),
    );
    if user.is_none() {
        assert_eq!(
            editor.prompt().map(querion_editor::Prompt::label),
            Some("user in shop/db: ")
        );
        type_text(editor, "me");
        key(editor, "ret");
    }
    let requests = editor.take_requests();
    let [Request::DatabaseConnect { connection, .. }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    connection.clone()
}

#[test]
fn the_docker_picker_lists_containers_in_docker_s_order() {
    let mut editor = editor();
    docker_listed(
        &mut editor,
        vec![
            running("other-db-1", "mysql:8.4", "other"),
            running("shop-db-1", "postgres:17", "shop"),
            running("lone", "registry/team/postgres@sha256:00", ""),
        ],
        Some("prod"),
    );
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::Containers {
            context: Some("prod".to_owned())
        })
    );
    let rows = picker_labels(&editor);
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows[0].starts_with("other/db  mysql"), "{rows:?}");
    assert!(
        rows[1].starts_with("shop/db  postgres  postgres:17  healthy  prod"),
        "{rows:?}"
    );
    assert!(rows[2].starts_with("lone  postgres"), "{rows:?}");
}

#[test]
fn no_container_or_no_docker_is_said() {
    let mut editor = editor();
    docker_listed(&mut editor, Vec::new(), None);
    assert!(editor.picker().is_none());
    assert_eq!(
        editor.message(),
        Some("no running container holds a database")
    );
    run(&mut editor, "database_docker");
    let requests = editor.take_requests();
    let [Request::DatabaseDockerList { job, .. }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    editor.database_docker_listed(*job, Err("docker is not installed".to_owned()));
    assert_eq!(
        editor.message(),
        Some("containers not listed: docker is not installed")
    );
}

#[test]
fn a_picked_container_connects_with_the_images_account() {
    let mut editor = editor();
    let connection = docker_connected(&mut editor, Some("shop"));
    let querion_config::Place::Server(server) = &connection.place else {
        panic!("{connection:?}");
    };
    assert_eq!(connection.name, "db");
    assert_eq!(
        (
            server.host.as_str(),
            server.port,
            server.user.as_str(),
            server.database.as_deref()
        ),
        ("db", 5432, "shop", Some("orders"))
    );
    assert_eq!(
        server
            .docker
            .as_ref()
            .map(|docker| docker.container.to_string()),
        Some("shop/db".to_owned())
    );
    let mut asked = self::editor();
    let connection = docker_connected(&mut asked, None);
    let querion_config::Place::Server(server) = &connection.place else {
        panic!("{connection:?}");
    };
    assert_eq!(server.user, "me");
}

#[test]
fn a_configured_connection_on_the_container_is_used_instead() {
    let mut editor = editor();
    editor.set_databases(servers(
        "[connections.shop]\nengine = \"postgres\"\ncompose = \"shop/db\"\nuser = \"me\"\n",
    ));
    docker_listed(
        &mut editor,
        vec![running("shop-db-1", "postgres:17", "shop")],
        None,
    );
    key(&mut editor, "ret");
    let requests = editor.take_requests();
    assert!(
        matches!(requests.as_slice(), [Request::DatabaseConnect { connection, .. }] if connection.name == "shop"),
        "{requests:?}"
    );
    run(&mut editor, "database_connect");
    let rows = picked_rows(&editor);
    assert!(
        rows[0].starts_with("shop (docker)  postgres  me@shop/db:5432"),
        "{rows:?}"
    );
}

#[test]
fn a_container_connection_is_saved_through_the_form() {
    let mut editor = editor();
    run(&mut editor, "database_docker_save");
    assert_eq!(
        editor.message(),
        Some("no connection made by database_docker is open")
    );
    docker_connected(&mut editor, Some("shop"));
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "PostgreSQL 17".to_owned(),
    });
    let document = statement_document(&mut editor);
    assert_eq!(
        editor.database_status(document).map(|(text, _)| text),
        Some("db (docker)".to_owned())
    );
    run(&mut editor, "database_docker_save");
    let rows = form_rows(&editor);
    for row in [
        "name  db",
        "host  the container",
        "port  5432 in the container",
        "docker  none",
        "compose  shop/db",
        "docker-context  docker's own",
        "docker-password  read from the container's variables",
        "user  shop",
        "database  orders",
    ] {
        assert!(rows.contains(&row.to_owned()), "{row} in {rows:?}");
    }
    key(&mut editor, "A-s");
    let edits = edit_ids(&mut editor);
    let [(_, querion_config::DatabaseEdit::Add(connection), _)] = edits.as_slice() else {
        panic!("{edits:?} {:?}", editor.message());
    };
    let text = querion_config::Databases::edit(
        None,
        std::path::Path::new("/c"),
        &querion_config::DatabaseEdit::Add(connection.clone()),
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    assert!(text.contains("compose = \"shop/db\""), "{text}");
    let back = servers(&text);
    let saved = back.get("db").unwrap_or_else(|| panic!("{text}"));
    assert_eq!(saved.place, connection.place, "{text}");
}

/// The form filled from a `.env` naming host `db`, and the containers
/// docker lists for it answered with `listed`.
fn env_host_checked(listed: Vec<querion_config::docker::Running>) -> Editor {
    let mut editor = new_server();
    key(&mut editor, "A-v");
    key(&mut editor, "ret");
    let id = requests_of(&mut editor, |request| match request {
        Request::DatabaseEnv { id, .. } => Some(id),
        _ => None,
    });
    editor.database_env_read(
        id[0],
        Ok(Answer::new(
            "DB_CONNECTION=pgsql\nDB_HOST=db\nDB_USERNAME=me\n".to_owned(),
        )),
    );
    let jobs = requests_of(&mut editor, |request| match request {
        Request::DatabaseDockerList { job, ssh: None } => Some(job),
        _ => None,
    });
    let [job] = jobs.as_slice() else {
        panic!("{jobs:?}");
    };
    editor.database_docker_listed(*job, Ok((listed, None)));
    editor
}

#[test]
fn an_env_host_that_is_one_running_compose_service_becomes_compose() {
    let editor = env_host_checked(vec![
        running("shop-db-1", "postgres:17", "shop"),
        running("lone", "postgres:17", ""),
    ]);
    assert!(
        form_rows(&editor).contains(&"compose  shop/db".to_owned()),
        "{:?}",
        form_rows(&editor)
    );
    assert_eq!(
        editor.message(),
        Some("db is a compose service: compose = shop/db; empty it to keep the host")
    );
}

#[test]
fn an_env_host_of_two_compose_services_stays_the_host() {
    let editor = env_host_checked(vec![
        running("shop-db-1", "postgres:17", "shop"),
        running("blog-db-1", "postgres:17", "blog"),
    ]);
    let rows = form_rows(&editor);
    assert!(rows.contains(&"compose  none".to_owned()), "{rows:?}");
    assert!(rows.contains(&"host  db".to_owned()), "{rows:?}");
}

/// The paged grid, its requests taken.
fn grid() -> Editor {
    let (mut editor, _) = paged();
    editor.take_requests();
    editor
}

/// Picks `format` in the format picker, rows in `Format::ALL` order.
fn pick_format(editor: &mut Editor, format: Format) {
    let at = Format::ALL
        .iter()
        .position(|one| *one == format)
        .unwrap_or_else(|| panic!("{format:?}"));
    for _ in 0..at {
        key(editor, "down");
    }
    key(editor, "ret");
}

/// `database_export` of the paged grid, `format` picked and `path`
/// typed for the suggested name.
fn export_asked(editor: &mut Editor, format: Format, path: Option<&str>) -> Vec<Request> {
    run(editor, "database_export");
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::ExportFormat)
    );
    pick_format(editor, format);
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::ExportPath)
    );
    if let Some(path) = path {
        key(editor, "C-u");
        type_text(editor, path);
    }
    key(editor, "ret");
    editor.take_requests()
}

fn export_of(path: &str, format: Format, replace: bool) -> Export {
    Export {
        sql: Sql("select 1".to_owned()),
        format,
        path: path.into(),
        replace,
        table: None,
    }
}

fn read_only() -> Access {
    Access {
        read_only: true,
        ..Access::default()
    }
}

#[test]
fn a_grid_is_exported_in_a_read_only_session_of_its_own() {
    let mut editor = grid();
    run(&mut editor, "database_export");
    key(&mut editor, "esc");
    assert_eq!(editor.take_requests(), []);
    run(&mut editor, "database_export");
    pick_format(&mut editor, Format::Csv);
    assert_eq!(input(&editor), "shop.csv");
    key(&mut editor, "ret");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseExportPath {
            id: 1,
            path: "shop.csv".into(),
            base: Some("/w".into()),
        }]
    );
    editor.export_path_checked(1, Ok(("/w/shop.csv".into(), false)));
    let session = SessionId(2);
    let run = RunId(2);
    assert_eq!(
        editor.take_requests(),
        [
            Request::DatabaseOpen {
                session,
                path: "shop.db".into(),
                access: read_only(),
            },
            Request::DatabaseExport {
                session,
                run,
                export: export_of("/w/shop.csv", Format::Csv, false),
            }
        ]
    );
    assert_eq!(editor.message(), Some("exporting shop to shop.csv…"));
    editor.database_message(FromHelper::Opened {
        session,
        server: "SQLite 3".to_owned(),
    });
    assert_eq!(editor.message(), Some("exporting shop to shop.csv…"));
    editor.database_message(FromHelper::Exporting {
        run,
        rows: 120_000,
        bytes: 1,
        elapsed_us: 2_500_000,
    });
    assert_eq!(
        editor.message(),
        Some("exporting shop: 120 000 rows, 2.5 s")
    );
    editor.database_message(FromHelper::Exported {
        run,
        rows: 1_204_331,
        bytes: 212 * 1024 * 1024,
        elapsed_us: 1,
    });
    assert_eq!(
        editor.message(),
        Some("exported 1 204 331 rows to shop.csv (212 MiB)")
    );
    assert_eq!(editor.take_requests(), [Request::DatabaseClose { session }]);
}

#[test]
fn an_existing_file_is_replaced_only_on_yes() {
    let mut editor = grid();
    export_asked(&mut editor, Format::Json, Some("/tmp/out.json"));
    editor.export_path_checked(1, Ok(("/tmp/out.json".into(), true)));
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::ExportReplace)
    );
    key(&mut editor, "n");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(editor.message(), Some("nothing was exported"));
    export_asked(&mut editor, Format::Json, Some("/tmp/out.json"));
    editor.export_path_checked(2, Ok(("/tmp/out.json".into(), true)));
    key(&mut editor, "y");
    let requests = editor.take_requests();
    assert_eq!(
        requests.last(),
        Some(&Request::DatabaseExport {
            session: SessionId(2),
            run: RunId(2),
            export: export_of("/tmp/out.json", Format::Json, true),
        })
    );
}

#[test]
fn a_path_that_cannot_be_written_says_why() {
    let mut editor = grid();
    export_asked(&mut editor, Format::Sql, None);
    editor.export_path_checked(1, Err("/nope is not a directory".to_owned()));
    assert_eq!(editor.take_requests(), []);
    assert_eq!(
        editor.message(),
        Some("cannot export there: /nope is not a directory")
    );
}

#[test]
fn one_export_of_a_grid_runs_at_a_time_and_cancel_stops_it() {
    let mut editor = grid();
    export_asked(&mut editor, Format::Tsv, None);
    editor.export_path_checked(1, Ok(("/w/shop.tsv".into(), false)));
    editor.take_requests();
    run(&mut editor, "database_export");
    assert!(editor.picker().is_none());
    assert_eq!(
        editor.message(),
        Some("shop is being exported to shop.tsv; database_cancel stops it")
    );
    run(&mut editor, "database_cancel");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseCancel { run: RunId(2) }]
    );
    editor.database_message(FromHelper::Cancelled { run: RunId(2) });
    assert_eq!(editor.message(), Some("the export of shop was cancelled"));
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseClose {
            session: SessionId(2)
        }]
    );
    run(&mut editor, "database_export");
    assert!(editor.picker().is_some());
}

#[test]
fn a_failed_export_says_why_and_a_lost_helper_ends_it() {
    let mut editor = grid();
    export_asked(&mut editor, Format::Csv, None);
    editor.export_path_checked(1, Ok(("/w/shop.csv".into(), false)));
    editor.take_requests();
    editor.database_message(FromHelper::Failed {
        of: Of::Run(RunId(2)),
        error: Error::new("only queries can be exported"),
    });
    assert_eq!(
        editor.message(),
        Some("cannot export shop: only queries can be exported")
    );
    export_asked(&mut editor, Format::Csv, None);
    editor.export_path_checked(2, Ok(("/w/shop.csv".into(), false)));
    editor.database_ended("the database helper stopped");
    run(&mut editor, "database_export");
    assert_eq!(
        editor.message(),
        Some("the connection of this result is closed")
    );
}

#[test]
fn nothing_to_export_says_what_to_focus() {
    let mut editor = editor();
    run(&mut editor, "database_export");
    assert!(editor.picker().is_none());
    assert_eq!(
        editor.message(),
        Some("focus a result grid, or select a table in the Database panel")
    );
}

#[test]
fn the_end_of_a_tunnel_attempt_drops_its_questions_and_opens_the_next() {
    let mut editor = editor();
    editor.database_ssh_ask(1, 10, "Password for 'a': ".to_owned());
    editor.database_ssh_ask(1, 11, "Passphrase: ".to_owned());
    editor.database_ssh_ask(2, 20, "Password for 'b': ".to_owned());
    assert_eq!(
        editor.prompt().map(querion_editor::Prompt::label),
        Some("Password for 'a': ")
    );
    editor.database_ssh_questions_end(1);
    assert_eq!(
        editor.prompt().map(querion_editor::Prompt::label),
        Some("Password for 'b': ")
    );
    key(&mut editor, "esc");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseSshAnswer {
            ask: 20,
            answer: None,
        }]
    );
    assert_eq!(editor.prompt(), None);
}

fn listener(
    engine: querion_config::Engine,
    at: querion_config::discover::Listen,
) -> querion_config::discover::Listener {
    querion_config::discover::Listener { engine, at }
}

/// `A-f` in the form, answered with `listening` and `containers`.
fn servers_found(
    editor: &mut Editor,
    ssh: Option<&str>,
    listening: Result<Vec<querion_config::discover::Listener>, String>,
    containers: Result<Vec<querion_config::docker::Running>, String>,
) {
    editor.take_requests();
    key(editor, "A-f");
    let requests = editor.take_requests();
    let [
        Request::DatabaseListening {
            job: listen,
            ssh: listen_ssh,
        },
        Request::DatabaseDockerList {
            job: list,
            ssh: list_ssh,
        },
    ] = requests.as_slice()
    else {
        panic!("{requests:?}");
    };
    assert_eq!(listen_ssh.as_deref(), ssh);
    assert_eq!(list_ssh.as_deref(), ssh);
    editor.database_docker_listed(*list, containers.map(|running| (running, None)));
    assert!(
        matches!(
            editor.picker().map(querion_editor::Picker::kind),
            Some(PickerKind::ConnectionForm { .. })
        ),
        "waits for both"
    );
    editor.database_listening(*listen, listening);
}

fn found_servers() -> Vec<querion_config::discover::Listener> {
    use querion_config::Engine;
    use querion_config::discover::Listen;
    vec![
        listener(
            Engine::Postgres,
            Listen::Directory {
                path: "/run/postgresql".to_owned(),
                port: 5433,
            },
        ),
        listener(
            Engine::Postgres,
            Listen::Tcp {
                host: "127.0.0.1".to_owned(),
                port: 5432,
            },
        ),
        listener(
            Engine::Mysql,
            Listen::Socket("/run/mysqld/mysqld.sock".to_owned()),
        ),
    ]
}

#[test]
fn alt_f_lists_the_servers_of_the_ssh_host_and_fills_the_form() {
    let mut editor = configured("/w");
    run(&mut editor, "database_add");
    type_field(&mut editor, "ssh", "deploy@db1");
    type_field(&mut editor, "user", "me");
    type_field(&mut editor, "database", "shop");
    servers_found(
        &mut editor,
        Some("deploy@db1"),
        Ok(found_servers()),
        Ok(vec![running("shop-db-1", "postgres:17", "shop")]),
    );
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::Servers {
            host: "db1".to_owned()
        })
    );
    let rows = picker_labels(&editor);
    assert_eq!(
        rows,
        [
            "postgres  socket /run/postgresql, port 5433",
            "postgres  127.0.0.1:5432",
            "mysql  socket /run/mysqld/mysqld.sock",
            "postgres  container shop/db  postgres:17",
        ]
    );
    key(&mut editor, "ret");
    let rows = form_rows(&editor);
    for row in [
        "engine  postgres",
        "host  /run/postgresql",
        "port  5433",
        "ssh  deploy@db1",
        "user  me",
        "database  shop",
    ] {
        assert!(rows.contains(&row.to_owned()), "{row}: {rows:?}");
    }
    assert!(editor.take_requests().is_empty(), "nothing connects");
    key(&mut editor, "A-s");
    let edits = edit_ids(&mut editor);
    let [(_, querion_config::DatabaseEdit::Add(connection), _)] = edits.as_slice() else {
        panic!("{edits:?} {:?}", editor.message());
    };
    let querion_config::Place::Server(server) = &connection.place else {
        panic!("{connection:?}");
    };
    assert_eq!(
        (server.host.as_str(), server.port, server.ssh.as_deref()),
        ("/run/postgresql", 5433, Some("deploy@db1"))
    );
}

#[test]
fn a_socket_or_container_found_switches_the_engine_and_clears_the_rest() {
    let mut editor = configured("/w");
    run(&mut editor, "database_add");
    type_field(&mut editor, "host", "db.example.com");
    type_field(&mut editor, "port", "6432");
    servers_found(&mut editor, None, Ok(found_servers()), Ok(Vec::new()));
    assert_eq!(
        editor.picker().map(|picker| picker.kind().clone()),
        Some(PickerKind::Servers {
            host: "this machine".to_owned()
        })
    );
    key(&mut editor, "down");
    key(&mut editor, "down");
    key(&mut editor, "ret");
    let rows = form_rows(&editor);
    for row in [
        "engine  mysql",
        "host",
        "socket  /run/mysqld/mysqld.sock",
        "port",
    ] {
        assert!(rows.contains(&row.to_owned()), "{row}: {rows:?}");
    }
    servers_found(
        &mut editor,
        None,
        Ok(Vec::new()),
        Ok(vec![running("lone", "postgres:17", "")]),
    );
    key(&mut editor, "ret");
    let rows = form_rows(&editor);
    for row in [
        "engine  postgres",
        "host  the container",
        "docker  lone",
        "compose  none",
    ] {
        assert!(rows.contains(&row.to_owned()), "{row}: {rows:?}");
    }
    assert_eq!(selected_field(&editor).as_deref(), Some("docker"));
}

#[test]
fn nothing_found_or_a_lookup_that_fails_is_said() {
    let mut editor = configured("/w");
    run(&mut editor, "database_add");
    type_field(&mut editor, "ssh", "db1");
    servers_found(&mut editor, Some("db1"), Ok(Vec::new()), Ok(Vec::new()));
    assert!(form_rows(&editor).len() > 1, "the form stays");
    assert_eq!(editor.message(), Some("no database servers found on db1"));
    servers_found(
        &mut editor,
        Some("db1"),
        Err("db1 has no /proc/net".to_owned()),
        Ok(vec![running("shop-db-1", "postgres:17", "shop")]),
    );
    assert_eq!(picker_labels(&editor).len(), 1);
    assert_eq!(
        editor.message(),
        Some("db1 has no /proc/net; only containers are listed")
    );
    key(&mut editor, "esc");
    assert!(form_rows(&editor).len() > 1, "esc comes back to the form");
    servers_found(
        &mut editor,
        Some("db1"),
        Ok(found_servers()),
        Err("docker is not installed on db1".to_owned()),
    );
    assert_eq!(picker_labels(&editor).len(), 3);
    assert_eq!(
        editor.message(),
        Some("containers not listed: docker is not installed on db1")
    );
}

#[test]
fn a_bad_ssh_host_is_said_and_a_late_answer_without_the_form_dropped() {
    let mut editor = configured("/w");
    run(&mut editor, "database_add");
    type_field(&mut editor, "ssh", "ssh://h/srv");
    editor.take_requests();
    key(&mut editor, "A-f");
    assert_eq!(editor.take_requests(), [] as [Request; 0]);
    assert_eq!(
        editor.message(),
        Some("ssh: \"ssh://h/srv\" has a path; use host, user@host or ssh://[user@]host[:port]")
    );
    type_field(&mut editor, "ssh", "");
    editor.take_requests();
    key(&mut editor, "A-f");
    let requests = editor.take_requests();
    let [
        Request::DatabaseListening { job: listen, .. },
        Request::DatabaseDockerList { job: list, .. },
    ] = requests.as_slice()
    else {
        panic!("{requests:?}");
    };
    key(&mut editor, "esc");
    key(&mut editor, "y");
    editor.database_docker_listed(*list, Ok((Vec::new(), None)));
    editor.database_listening(*listen, Ok(found_servers()));
    assert!(editor.picker().is_none());
}

fn of_table(name: &str, schema: &str, table: &str) -> Column {
    Column::new(
        name,
        "",
        Class::Other,
        Some(querion_db_protocol::Origin {
            schema: schema.to_owned(),
            table: table.to_owned(),
            column: name.to_owned(),
            key: false,
            key_size: 0,
        }),
    )
}

/// The name `database_export` suggests for a grid of `columns`.
fn suggested(columns: Vec<Column>) -> String {
    let mut editor = asked();
    editor.database_message(FromHelper::Columns { run: RUN, columns });
    editor.database_message(rows(RUN, &["1"], true));
    editor.take_requests();
    run(&mut editor, "database_export");
    pick_format(&mut editor, Format::Csv);
    input(&editor).to_owned()
}

#[test]
fn an_export_is_named_after_the_table_of_every_column() {
    assert_eq!(
        suggested(vec![
            of_table("id", "main", "orders"),
            of_table("total", "main", "orders")
        ]),
        "orders.csv"
    );
    assert_eq!(
        suggested(vec![
            of_table("id", "main", "orders"),
            of_table("name", "main", "users")
        ]),
        "shop.csv"
    );
    assert_eq!(
        suggested(vec![
            of_table("id", "main", "orders"),
            of_table("id", "old", "orders")
        ]),
        "shop.csv"
    );
    assert_eq!(
        suggested(vec![of_table("id", "main", "orders"), column("n")]),
        "shop.csv"
    );
}
