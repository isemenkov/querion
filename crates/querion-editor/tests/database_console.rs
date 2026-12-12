use std::path::PathBuf;
use std::time::Instant;

use querion_config::{Key, KeyCode, Modifiers};
use querion_core::{Rope, Selection};
use querion_db_protocol::{
    Cell, Class, Column, Commit, Error, FromHelper, Of, RunId, SchemaRead, SessionId, Sql,
    Transaction,
};
use querion_editor::{
    DocumentId, Editor, FileText, Invocation, KeyPress, Mode, Place, PromptKind, Request,
    RollbackThen,
};

const CONNECTIONS: &str = "[connections.shop]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     [connections.orders]\n\
     engine = \"mysql\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     [connections.ro]\n\
     engine = \"postgres\"\n\
     host = \"db\"\n\
     user = \"me\"\n\
     read-only = true\n";
const CONSOLES: &str = "/state/consoles";
const SESSION: SessionId = SessionId(1);
const NONE: [Request; 0] = [];
const NO_RUNS: [(RunId, String); 0] = [];
const NO_DIAGNOSTICS: [querion_editor::Diagnostic; 0] = [];
const SCRIPT: &str = "select 1;\nselect 2;\n\nupdate t set a = 1 where b;\n";

fn editor() -> Editor {
    let mut editor = Editor::with_builtin_commands();
    editor.set_working_dir(PathBuf::from("/w"));
    let databases = querion_config::Databases::parse(CONNECTIONS, std::path::Path::new("/c"))
        .unwrap_or_else(|err| panic!("{err:?}"));
    editor.set_databases(databases);
    editor.set_consoles_dir(PathBuf::from(CONSOLES));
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

/// Picks the connection `name` in the connection picker, rows in file
/// order.
fn pick(editor: &mut Editor, name: &str) {
    let at = ["shop", "orders", "ro"]
        .iter()
        .position(|one| *one == name)
        .unwrap_or_else(|| panic!("{name}"));
    for _ in 0..at {
        key(editor, "down");
    }
    key(editor, "ret");
}

/// The connections the requests open, with their sessions, without
/// the one completion reads the schema in.
fn connects(requests: &[Request]) -> Vec<(SessionId, String)> {
    let completion: Vec<SessionId> = requests
        .iter()
        .filter_map(|request| match request {
            Request::DatabaseSchema {
                session,
                read: SchemaRead::Names,
                ..
            } => Some(*session),
            _ => None,
        })
        .collect();
    requests
        .iter()
        .filter_map(|request| match request {
            Request::DatabaseConnect {
                session,
                connection,
            } if !completion.contains(session) => Some((*session, connection.name.clone())),
            _ => None,
        })
        .collect()
}

/// The run of a console's `n`th statement, after completion's read of
/// the schema.
const fn statement_run(n: u64) -> RunId {
    RunId(n + 1)
}

/// The console of `name` opened by `database_console` with `text`.
fn console(editor: &mut Editor, name: &str, text: &str) -> DocumentId {
    run(editor, "database_console");
    pick(editor, name);
    let path = PathBuf::from(format!("{CONSOLES}/{name}.sql"));
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseConsole { path: path.clone() }]
    );
    editor.open_file(path, FileText::new(Rope::from_str(text)), Place::Focused)
}

/// The shop console open and connected as `SESSION`.
fn shop(text: &str) -> (Editor, DocumentId) {
    let mut editor = editor();
    let document = console(&mut editor, "shop", text);
    assert_eq!(
        connects(&editor.take_requests()),
        [(SESSION, "shop".to_owned())]
    );
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "PostgreSQL 17".to_owned(),
    });
    (editor, document)
}

/// Types `text` at char `at`, in insert mode.
fn insert_at(editor: &mut Editor, at: usize, text: &str) {
    let view = editor.focused();
    editor
        .set_selection(view, Selection::point(at))
        .unwrap_or_else(|err| panic!("{err}"));
    editor.set_mode(Mode::Insert);
    assert_eq!(editor.insert_text(text, Instant::now()), Ok(true));
    editor.set_mode(Mode::Normal);
}

fn cursor_at(editor: &mut Editor, at: usize) {
    let view = editor.focused();
    editor
        .set_selection(view, Selection::single(at, at + 1))
        .unwrap_or_else(|err| panic!("{err}"));
}

/// The statements the requests run, with their runs.
fn ran(requests: &[Request]) -> Vec<(RunId, String)> {
    requests
        .iter()
        .filter_map(|request| match request {
            Request::DatabaseRun { run, sql, .. } => Some((*run, sql.0.clone())),
            _ => None,
        })
        .collect()
}

fn done(run: RunId, affected: Option<u64>) -> FromHelper {
    FromHelper::Done {
        run,
        affected,
        elapsed_us: 3_000,
    }
}

fn rows(editor: &mut Editor, run: RunId, value: &str) {
    editor.database_message(FromHelper::Columns {
        run,
        columns: vec![Column::new("a", "", Class::Other, None)],
    });
    editor.database_message(FromHelper::Rows {
        run,
        rows: vec![vec![Cell::text(value.as_bytes())]],
        more: false,
    });
}

fn state(editor: &mut Editor, transaction: Transaction) {
    editor.database_message(FromHelper::State {
        session: SESSION,
        transaction,
        commit: Commit::Manual,
    });
}

fn label(editor: &Editor) -> Option<String> {
    editor.prompt().map(|prompt| prompt.label().to_owned())
}

fn grids(editor: &Editor) -> Vec<String> {
    editor
        .documents()
        .map(|(_, doc)| doc.name())
        .filter(|name| name.starts_with("result"))
        .collect()
}

#[test]
fn a_console_is_a_file_of_its_connection_connected_once_open() {
    let (editor, document) = shop("select 1");
    let doc = editor
        .document(document)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        doc.path(),
        Some(PathBuf::from("/state/consoles/shop.sql").as_path())
    );
    assert_eq!(
        editor.database_status(document),
        Some(("shop".to_owned(), false))
    );
}

#[test]
fn the_cursor_runs_its_statement() {
    let (mut editor, _) = shop(SCRIPT);
    cursor_at(&mut editor, 12);
    run(&mut editor, "database_run");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseRun {
            session: SESSION,
            run: statement_run(1),
            sql: Sql("select 2".to_owned()),
        }]
    );
}

#[test]
fn run_all_goes_one_statement_at_a_time_and_stops_at_an_error() {
    let (mut editor, document) = shop(SCRIPT);
    run(&mut editor, "database_run_all");
    assert_eq!(
        ran(&editor.take_requests()),
        [(statement_run(1), "select 1".to_owned())]
    );
    run(&mut editor, "database_run");
    assert_eq!(
        editor.message(),
        Some("shop is running a statement; database_cancel stops it")
    );
    rows(&mut editor, statement_run(1), "1");
    assert_eq!(
        ran(&editor.take_requests()),
        [(statement_run(2), "select 2".to_owned())],
        "the next once the first page came"
    );
    editor.database_message(FromHelper::Failed {
        of: Of::Run(statement_run(2)),
        error: Error::new("no").at("select 2", 7),
    });
    assert_eq!(ran(&editor.take_requests()), NO_RUNS, "stopped");
    let doc = editor
        .document(document)
        .unwrap_or_else(|err| panic!("{err}"));
    let marked: Vec<(usize, usize, Option<&str>)> = doc
        .diagnostics()
        .iter()
        .map(|item| (item.start, item.end, item.source.as_deref()))
        .collect();
    assert_eq!(marked, [(17, 18, Some("database"))], "at the 2");
    assert_eq!(editor.message(), Some("no at char 8"));
}

#[test]
fn several_selections_run_in_order() {
    let (mut editor, _) = shop(SCRIPT);
    let view = editor.focused();
    let selection = Selection::new(
        vec![
            querion_core::Range::new(0, 8),
            querion_core::Range::new(25, 26),
        ],
        1,
    )
    .unwrap_or_else(|err| panic!("{err:?}"));
    editor
        .set_selection(view, selection)
        .unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "database_run");
    assert_eq!(
        ran(&editor.take_requests()),
        [(statement_run(1), "select 1".to_owned())]
    );
    editor.database_message(done(statement_run(1), None));
    assert_eq!(
        ran(&editor.take_requests()),
        [(statement_run(2), "update t set a = 1 where b".to_owned())],
        "the selection, then the statement under the cursor"
    );
}

#[test]
fn results_open_below_the_console_and_replace_the_last_run_s_unless_pinned() {
    let (mut editor, document) = shop(SCRIPT);
    let console_view = editor.focused();
    run(&mut editor, "database_run");
    editor.take_requests();
    rows(&mut editor, statement_run(1), "1");
    assert_eq!(editor.focused(), console_view, "focus stays");
    assert_eq!(editor.views().count(), 2);
    let below: Vec<DocumentId> = editor
        .views()
        .filter(|(id, _)| *id != console_view)
        .map(|(_, view)| view.document())
        .collect();
    assert_eq!(below.len(), 1);
    assert_eq!(grids(&editor).len(), 1);
    run(&mut editor, "database_pin");
    assert_eq!(editor.message(), Some("result pinned; later runs leave it"));
    run(&mut editor, "database_run");
    editor.take_requests();
    rows(&mut editor, statement_run(2), "2");
    assert_eq!(editor.views().count(), 2, "the same view below");
    assert_eq!(grids(&editor).len(), 2, "the pinned one stays");
    run(&mut editor, "database_run");
    editor.take_requests();
    rows(&mut editor, statement_run(3), "3");
    assert_eq!(grids(&editor).len(), 2, "the unpinned one went");
    assert!(editor.document(document).is_ok());
}

#[test]
fn an_error_is_marked_where_the_statement_was_and_an_edit_in_it_clears_it() {
    let (mut editor, document) = shop("select 1;\nselect x;\n");
    cursor_at(&mut editor, 12);
    run(&mut editor, "database_run");
    editor.take_requests();
    insert_at(&mut editor, 0, "-- a\n");
    editor.database_message(FromHelper::Failed {
        of: Of::Run(statement_run(1)),
        error: Error {
            detail: Some("no column".to_owned()),
            hint: Some("look".to_owned()),
            ..Error::new("column \"x\" does not exist").at("select x", 7)
        },
    });
    let doc = editor
        .document(document)
        .unwrap_or_else(|err| panic!("{err}"));
    let marked: Vec<(usize, usize, &str)> = doc
        .diagnostics()
        .iter()
        .map(|item| (item.start, item.end, item.message.as_str()))
        .collect();
    assert_eq!(
        marked,
        [(22, 23, "column \"x\" does not exist\nno column\nhint: look")],
        "moved with the edit before it"
    );
    insert_at(&mut editor, 22, "y");
    let doc = editor
        .document(document)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        doc.diagnostics(),
        NO_DIAGNOSTICS,
        "the statement was edited"
    );
}

#[test]
fn an_edit_in_a_running_statement_drops_its_mark() {
    let (mut editor, document) = shop("select x;\n");
    run(&mut editor, "database_run");
    editor.take_requests();
    insert_at(&mut editor, 7, "z");
    editor.database_message(FromHelper::Failed {
        of: Of::Run(statement_run(1)),
        error: Error::new("no").at("select x", 7),
    });
    let doc = editor
        .document(document)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(doc.diagnostics(), NO_DIAGNOSTICS);
    assert_eq!(editor.message(), Some("no at char 8"));
}

#[test]
fn a_dangerous_statement_asks_first() {
    let (mut editor, _) = shop("delete from orders;\n");
    run(&mut editor, "database_run");
    assert_eq!(
        label(&editor).as_deref(),
        Some("shop: \"delete from orders\" has no WHERE and changes every row; run it? y/n")
    );
    assert_eq!(editor.take_requests(), NONE, "nothing sent before");
    key(&mut editor, "n");
    assert_eq!(editor.take_requests(), NONE);
    assert_eq!(editor.message(), Some("nothing was run"));
    run(&mut editor, "database_run");
    key(&mut editor, "y");
    assert_eq!(
        ran(&editor.take_requests()),
        [(statement_run(1), "delete from orders".to_owned())]
    );
}

#[test]
fn the_statement_prompt_runs_in_the_console_s_session_and_asks_too() {
    let (mut editor, _) = shop("");
    run(&mut editor, "database_statement");
    assert_eq!(label(&editor).as_deref(), Some("shop: "));
    type_text(&mut editor, "drop table t");
    key(&mut editor, "ret");
    assert_eq!(
        label(&editor).as_deref(),
        Some("shop: run \"drop table t\"? y/n")
    );
    key(&mut editor, "y");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseRun {
            session: SESSION,
            run: statement_run(1),
            sql: Sql("drop table t".to_owned()),
        }]
    );
}

#[test]
fn mysql_asks_before_a_statement_that_commits_the_open_transaction() {
    let mut editor = editor();
    console(
        &mut editor,
        "orders",
        "insert into t values (1);\ncreate table u (a int);\n",
    );
    editor.take_requests();
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "MariaDB 11".to_owned(),
    });
    run(&mut editor, "database_run_all");
    assert_eq!(
        label(&editor).as_deref(),
        Some("orders: \"create table u (a int)\" commits the open transaction; run it? y/n")
    );
}

#[test]
fn the_transaction_shows_and_ends_only_when_asked() {
    let (mut editor, document) = shop("insert into t values (1);\n");
    run(&mut editor, "database_commit");
    assert_eq!(editor.message(), Some("shop: no transaction is open"));
    run(&mut editor, "database_run");
    editor.take_requests();
    state(&mut editor, Transaction::Open);
    editor.database_message(done(statement_run(1), Some(1)));
    assert_eq!(editor.message(), Some("inserted 1 row in 3 ms"));
    assert_eq!(
        editor.database_status(document),
        Some(("shop: transaction open".to_owned(), false))
    );
    run(&mut editor, "database_commit_mode");
    assert_eq!(
        editor.message(),
        Some("shop: a transaction is open; commit or roll it back first")
    );
    assert_eq!(editor.take_requests(), NONE);
    run(&mut editor, "database_commit");
    assert_eq!(
        ran(&editor.take_requests()),
        [(statement_run(2), "COMMIT".to_owned())]
    );
    state(&mut editor, Transaction::Idle);
    editor.database_message(done(statement_run(2), None));
    assert_eq!(editor.message(), Some("shop: committed"));
    assert_eq!(
        editor.database_status(document),
        Some(("shop".to_owned(), false))
    );
    run(&mut editor, "database_commit_mode");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseSetCommit {
            session: SESSION,
            commit: Commit::Auto,
        }]
    );
    assert_eq!(
        editor.database_status(document),
        Some(("shop: auto".to_owned(), false))
    );
}

#[test]
fn a_failed_transaction_takes_only_a_rollback() {
    let (mut editor, document) = shop("select 1/0;\n");
    state(&mut editor, Transaction::Failed);
    assert_eq!(
        editor.database_status(document),
        Some(("shop: transaction failed".to_owned(), true))
    );
    run(&mut editor, "database_commit");
    assert_eq!(
        editor.message(),
        Some("shop: the transaction failed; only database_rollback ends it")
    );
    run(&mut editor, "database_rollback");
    assert_eq!(
        ran(&editor.take_requests()),
        [(statement_run(1), "ROLLBACK".to_owned())]
    );
    state(&mut editor, Transaction::Idle);
    editor.database_message(done(statement_run(1), None));
    assert_eq!(editor.message(), Some("shop: rolled back"));
}

#[test]
fn closing_a_console_with_an_open_transaction_asks_and_never_commits() {
    let (mut editor, document) = shop("select 1;\n");
    state(&mut editor, Transaction::Open);
    run(&mut editor, "buffer_close");
    assert_eq!(
        label(&editor).as_deref(),
        Some("uncommitted changes on shop; roll back? y/n")
    );
    assert_eq!(
        editor.prompt().map(|prompt| prompt.kind().clone()),
        Some(PromptKind::DatabaseRollback(RollbackThen::Close(document)))
    );
    key(&mut editor, "n");
    assert!(editor.document(document).is_ok(), "kept");
    assert_eq!(editor.take_requests(), NONE);
    run(&mut editor, "buffer_close");
    key(&mut editor, "y");
    assert!(editor.document(document).is_err(), "closed");
    let requests = editor.take_requests();
    assert!(
        requests.contains(&Request::DatabaseClose { session: SESSION }),
        "{requests:?}"
    );
    assert_eq!(ran(&requests), NO_RUNS, "no commit");
}

#[test]
fn a_closed_console_closes_its_session_and_its_grids_keep_their_rows() {
    let (mut editor, document) = shop("select 1;\n");
    run(&mut editor, "database_run");
    editor.take_requests();
    editor.database_message(FromHelper::Columns {
        run: statement_run(1),
        columns: vec![Column::new("a", "", Class::Other, None)],
    });
    editor.database_message(FromHelper::Rows {
        run: statement_run(1),
        rows: vec![vec![Cell::text(b"1")]],
        more: true,
    });
    editor
        .close_document(document)
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(
        editor
            .take_requests()
            .contains(&Request::DatabaseClose { session: SESSION })
    );
    assert_eq!(grids(&editor).len(), 1);
}

#[test]
fn quitting_and_disconnecting_with_an_open_transaction_ask() {
    let (mut editor, _) = shop("select 1;\n");
    state(&mut editor, Transaction::Open);
    run(&mut editor, "database_disconnect");
    assert_eq!(
        label(&editor).as_deref(),
        Some("uncommitted changes on shop; roll back? y/n")
    );
    key(&mut editor, "esc");
    assert_eq!(editor.take_requests(), NONE);
    run(&mut editor, "command_mode");
    type_text(&mut editor, "qa");
    key(&mut editor, "ret");
    assert_eq!(
        label(&editor).as_deref(),
        Some("uncommitted changes on shop; roll back? y/n")
    );
    key(&mut editor, "y");
    let requests = editor.take_requests();
    assert!(
        requests.contains(&Request::DatabaseClose { session: SESSION }),
        "{requests:?}"
    );
    assert!(
        requests.contains(&Request::Quit { force: false }),
        "{requests:?}"
    );
}

#[test]
fn a_lost_session_says_its_transaction_was_rolled_back() {
    let (mut editor, document) = shop("select 1;\n");
    state(&mut editor, Transaction::Open);
    editor.database_message(FromHelper::Lost {
        session: SESSION,
        reason: "gone".to_owned(),
    });
    assert_eq!(
        editor.message(),
        Some("shop was lost; its transaction was rolled back: gone")
    );
    assert_eq!(
        editor.database_status(document),
        Some(("shop disconnected".to_owned(), true))
    );
}

#[test]
fn a_server_notice_is_said_and_logged_on_one_line() {
    let (mut editor, _) = shop("select 1;\n");
    editor.database_message(FromHelper::Notice {
        session: SESSION,
        text: "table \"t\" does not exist,\nskipping".to_owned(),
    });
    let said = "shop: table \"t\" does not exist, skipping";
    assert_eq!(editor.message(), Some(said));
    let log = editor
        .documents()
        .find(|(_, doc)| doc.name() == "database messages")
        .map(|(_, doc)| doc.text().to_string());
    assert_eq!(log, Some(format!("{said}\n")));
}

#[test]
fn a_notice_of_a_closed_session_is_dropped() {
    let (mut editor, _) = shop("select 1;\n");
    let before = editor.message().map(str::to_owned);
    editor.database_message(FromHelper::Notice {
        session: SessionId(99),
        text: "late".to_owned(),
    });
    assert_eq!(editor.message().map(str::to_owned), before);
    assert!(
        editor
            .documents()
            .all(|(_, doc)| doc.name() != "database messages")
    );
}

#[test]
fn two_consoles_of_one_connection_have_a_session_each() {
    let (mut editor, first) = shop("select 1;\n");
    let scratch = editor.open_document(Rope::from_str("select 2;\n"), None);
    editor
        .show_document(scratch)
        .unwrap_or_else(|err| panic!("{err}"));
    run(&mut editor, "database_attach");
    pick(&mut editor, "shop");
    assert_eq!(
        connects(&editor.take_requests()),
        [(SessionId(3), "shop".to_owned())]
    );
    run(&mut editor, "database_run");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseRun {
            session: SessionId(3),
            run: statement_run(1),
            sql: Sql("select 2".to_owned()),
        }]
    );
    assert_eq!(
        editor.database_status(first),
        Some(("shop".to_owned(), false))
    );
}

#[test]
fn a_document_without_a_binding_says_how_to_bind_it() {
    let mut editor = editor();
    run(&mut editor, "database_run");
    assert_eq!(
        editor.message(),
        Some("this document is not bound to a database; database_attach binds it")
    );
}

#[test]
fn cancel_stops_the_console_s_run_and_drops_the_rest() {
    let (mut editor, _) = shop(SCRIPT);
    run(&mut editor, "database_run_all");
    editor.take_requests();
    run(&mut editor, "database_cancel");
    assert_eq!(
        editor.take_requests(),
        [Request::DatabaseCancel {
            run: statement_run(1)
        }]
    );
    editor.database_message(FromHelper::Cancelled {
        run: statement_run(1),
    });
    assert_eq!(editor.take_requests(), NONE, "the rest dropped");
}

#[test]
fn a_read_only_connection_says_so() {
    let mut editor = editor();
    let document = console(&mut editor, "ro", "delete from t;\n");
    editor.take_requests();
    editor.database_message(FromHelper::Opened {
        session: SESSION,
        server: "PostgreSQL 17".to_owned(),
    });
    assert_eq!(
        editor.database_status(document),
        Some(("ro RO".to_owned(), false))
    );
    run(&mut editor, "database_run");
    assert!(
        editor.prompt().is_none(),
        "nothing to ask: nothing is written"
    );
    run(&mut editor, "database_commit");
    assert_eq!(editor.message(), Some("ro is read-only"));
}

#[test]
fn a_statement_not_answered_keeps_the_console_and_its_session_busy() {
    let (mut editor, _) = shop("insert into t values (1);\n");
    run(&mut editor, "database_run");
    assert_eq!(ran(&editor.take_requests()).len(), 1);
    state(&mut editor, Transaction::Open);
    let busy = Some("shop is running a statement; database_cancel stops it");
    run(&mut editor, "database_run");
    assert_eq!(editor.message(), busy);
    run(&mut editor, "database_commit");
    assert_eq!(editor.message(), busy);
    assert_eq!(editor.take_requests(), NONE);
    editor.database_message(done(statement_run(1), Some(1)));
    run(&mut editor, "database_commit");
    assert_eq!(
        ran(&editor.take_requests()),
        [(statement_run(2), "COMMIT".to_owned())]
    );
}
