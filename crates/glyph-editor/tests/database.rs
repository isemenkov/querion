use std::path::PathBuf;
use std::time::Instant;

use glyph_config::{Key, KeyCode, Modifiers};
use glyph_core::Rope;
use glyph_db_protocol::{Cell, Class, Column, Error, FromHelper, Of, RunId, SessionId, Sql};
use glyph_editor::{
    DirEntry, DocumentId, Editor, EntryKind, Invocation, KeyPress, Mode, PromptKind, ReadOnly,
    Request,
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
fn a_result_is_a_read_only_document_of_tab_separated_rows() {
    let (editor, document) = paged();
    let doc = editor
        .document(document)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(doc.name(), "result: shop.db");
    assert_eq!(doc.read_only(), Some(ReadOnly::Generated));
    assert!(doc.is_generated() && !doc.is_modified());
    assert_eq!(text(&editor, document), "id\ta→b\n1\tNULL");
    assert_eq!(editor.message(), Some("1 row; database_more reads on"));
}

#[test]
fn pages_are_appended_as_asked_for() {
    let (mut editor, document) = paged();
    run(&mut editor, "database_more");
    assert_eq!(editor.take_requests(), [Request::DatabaseMore { run: RUN }]);
    run(&mut editor, "database_more");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(editor.message(), Some("reading rows"));
    editor.database_message(rows(RUN, &["2", "3"], false));
    editor.database_message(done(RUN, None));
    assert_eq!(
        text(&editor, document),
        "id\ta→b\n1\tNULL\n2\tNULL\n3\tNULL"
    );
    assert_eq!(editor.message(), Some("3 rows in 3 ms"));
    assert!(editor.document(document).is_ok_and(|d| !d.is_modified()));
    run(&mut editor, "database_more");
    assert_eq!(editor.take_requests(), []);
    assert_eq!(editor.message(), Some("no more rows"));
}

#[test]
fn a_count_reads_that_many_pages() {
    let (mut editor, _) = paged();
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
    assert_eq!(editor.message(), Some("4 rows; database_more reads on"));
}

#[test]
fn an_empty_result_has_its_header_and_no_rows() {
    let mut editor = asked();
    editor.database_message(columns(RUN));
    editor.database_message(rows(RUN, &[], false));
    editor.database_message(done(RUN, None));
    let document = editor.focused_view().document();
    assert_eq!(text(&editor, document), "id\ta→b");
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
    assert_eq!(text(&editor, document), "id\ta→b\n1\tNULL");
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
    assert_eq!(editor.message(), Some("1 row; database_more reads on"));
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
    assert_eq!(text(&editor, document), "id\ta→b\n1\tNULL");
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
