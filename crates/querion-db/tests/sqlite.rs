use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use querion_db_protocol::{
    Access, BYTES_LIMIT, Catalog, Cell, Class, ColumnInfo, Commit, Constraints, Definable,
    EntryKind, ForeignKey, FromHelper, KeyKind, LEVEL_LIMIT, Objects, Of, Origin, PAGE_ROWS, Part,
    Reference, SchemaEntry, SchemaRead, SessionId, TEXT_LIMIT, Target, ToHelper, Transaction,
    row_weight,
};
use rusqlite::Connection;

use crate::common::{Helper, SESSION, TestDir, text};

const NUMBERS: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)";

fn numbers(count: usize) -> String {
    format!("{NUMBERS} SELECT i FROM n LIMIT {count}")
}

fn empty() -> (TestDir, Helper) {
    let dir = TestDir::new();
    let path = dir.database("a.db", "CREATE TABLE t(x)");
    let helper = Helper::on(&path);
    (dir, helper)
}

fn not_opened(path: &Path) -> String {
    let mut helper = Helper::new();
    helper.open(SESSION, path);
    helper.failed(Of::Session(SESSION)).message
}

#[test]
fn what_is_no_database_does_not_open() {
    let dir = TestDir::new();
    let missing = dir.path().join("missing.db");
    assert_eq!(
        not_opened(&missing),
        "No such file or directory (os error 2)"
    );
    assert!(!missing.exists());
    assert_eq!(not_opened(dir.path()), "not a file");
    let other = dir.path().join("a.txt");
    fs::write(
        &other,
        "a text file, longer than the header of a database".repeat(9),
    )
    .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(not_opened(&other), "file is not a database");
}

#[test]
fn an_odd_name_is_a_file() {
    let dir = TestDir::new();
    let path = dir.database("plain.db", "CREATE TABLE t(x); INSERT INTO t VALUES ('y')");
    let odd = dir.path().join("file:a?mode=memory");
    fs::rename(path, &odd).unwrap_or_else(|err| panic!("{err}"));
    let mut helper = Helper::on(&odd);
    assert_eq!(helper.select("SELECT x FROM t").1, [[text("y")]]);
}

#[test]
fn columns_carry_types_classes_and_origins() {
    let dir = TestDir::new();
    let path = dir.database(
        "a.db",
        "CREATE TABLE t(id INTEGER PRIMARY KEY, name VARCHAR(9), price REAL, at DATETIME, \
         body JSON, on_ BOOLEAN, raw BLOB, any)",
    );
    let mut helper = Helper::on(&path);
    let (columns, rows) = helper.select("SELECT *, id + 1 AS next FROM t AS other");
    assert_eq!(rows, Vec::<Vec<Cell>>::new());
    let got: Vec<(&str, &str, Class)> = columns
        .iter()
        .map(|c| (c.name.as_str(), c.type_name.as_str(), c.class))
        .collect();
    assert_eq!(
        got,
        [
            ("id", "INTEGER", Class::Number),
            ("name", "VARCHAR(9)", Class::Text),
            ("price", "REAL", Class::Number),
            ("at", "DATETIME", Class::Time),
            ("body", "JSON", Class::Json),
            ("on_", "BOOLEAN", Class::Bool),
            ("raw", "BLOB", Class::Binary),
            ("any", "", Class::Other),
            ("next", "", Class::Other),
        ]
    );
    assert_eq!(
        columns[1].origin,
        Some(Origin {
            schema: "main".to_owned(),
            table: "t".to_owned(),
            column: "name".to_owned(),
            key: false,
            key_size: 1,
        })
    );
    assert!(columns[0].origin.as_ref().is_some_and(|origin| origin.key));
    assert_eq!(columns[8].origin, None);
}

#[test]
fn a_column_without_a_type_takes_its_first_value_s_class() {
    let (_dir, mut helper) = empty();
    let (columns, _) = helper.select("SELECT 1, 1.5, 'a', x'00', NULL");
    let classes: Vec<Class> = columns.iter().map(|c| c.class).collect();
    assert_eq!(
        classes,
        [
            Class::Number,
            Class::Number,
            Class::Text,
            Class::Binary,
            Class::Other
        ]
    );
}

#[test]
fn values_read_as_sqlite_writes_them() {
    let (_dir, mut helper) = empty();
    let (_, rows) = helper.select(
        "SELECT NULL, '', 'a' || char(10) || 'b', 1, -9223372036854775808, 1.0, 1e20, 0.1, \
         9e999, x'00ff', CAST(x'61ff62' AS TEXT), 'NULL'",
    );
    assert_eq!(
        rows,
        [[
            Cell::Null,
            text(""),
            text("a\nb"),
            text("1"),
            text("-9223372036854775808"),
            text("1.0"),
            text("1.0e+20"),
            text("0.1"),
            text("Inf"),
            Cell::bytes(&[0, 255]),
            text("a\u{fffd}b"),
            text("NULL"),
        ]]
    );
}

#[test]
fn long_values_are_cut_with_their_length() {
    let (_dir, mut helper) = empty();
    let (_, rows) = helper.select(&format!(
        "SELECT printf('%.{}c', 'x'), zeroblob({})",
        TEXT_LIMIT + 1,
        BYTES_LIMIT + 1
    ));
    assert_eq!(
        rows,
        [[
            Cell::Text {
                text: "x".repeat(TEXT_LIMIT),
                full: Some(TEXT_LIMIT as u64 + 1),
            },
            Cell::Bytes {
                head: vec![0; BYTES_LIMIT],
                full: Some(BYTES_LIMIT as u64 + 1),
            },
        ]]
    );
}

#[test]
fn a_page_is_200_rows_and_the_next_waits_to_be_asked_for() {
    let (_dir, mut helper) = empty();
    for (count, first, more) in [
        (0, 0, false),
        (1, 1, false),
        (PAGE_ROWS, PAGE_ROWS, false),
        (PAGE_ROWS + 1, PAGE_ROWS, true),
    ] {
        let run = helper.execute(&numbers(count));
        helper.columns(run);
        let (rows, waits) = helper.rows(run);
        assert_eq!((rows.len(), waits), (first, more), "{count}");
        if more {
            helper.quiet();
            helper.send(&ToHelper::More { run });
            let (rows, waits) = helper.rows(run);
            assert_eq!(rows, [[text("201")]]);
            assert!(!waits);
        }
        helper.done(run);
    }
    helper.quiet();
}

#[test]
fn a_page_of_heavy_rows_is_short() {
    let (_dir, mut helper) = empty();
    let run = helper.execute(&format!(
        "{NUMBERS} SELECT printf('%.65536c', 'x') FROM n LIMIT 40"
    ));
    helper.columns(run);
    let (rows, more) = helper.rows(run);
    assert!(more);
    assert_eq!(rows.len(), 16);
    helper.send(&ToHelper::CloseRun { run });
}

#[test]
fn a_wide_row_fits() {
    let (_dir, mut helper) = empty();
    let cells = vec!["printf('%.65536c', char(1))"; 500].join(", ");
    let (_, rows) = helper.select(&format!("SELECT {cells}"));
    assert_eq!(rows[0].len(), 500);
    assert!(row_weight(&rows[0]) <= querion_db_protocol::ROW_WEIGHT);
}

#[test]
fn a_statement_without_rows_says_what_it_changed() {
    let (_dir, mut helper) = empty();
    let run = helper.execute("CREATE TEMP TABLE here(x)");
    helper.done(run);
    let run = helper.execute("INSERT INTO here VALUES (1), (2)");
    assert_eq!(helper.done(run), Some(2));
    let run = helper.execute("BEGIN");
    assert_eq!(helper.done(run), None);
}

#[test]
fn errors_say_where_in_the_statement() {
    let (_dir, mut helper) = empty();
    for (sql, message, position) in [
        ("SELECT 'ä' FRM t", "near \"t\": syntax error", Some(15)),
        ("SELECT nope FROM t", "no such column: nope", Some(7)),
        ("SELECT 1; SELECT nope", "no such column: nope", Some(17)),
        ("SELECT 1; SELECT 2", "more than one statement", None),
        ("-- nothing", "no statement", None),
        ("", "no statement", None),
        (
            "SELECT ?1",
            "the statement has parameters without values",
            None,
        ),
        ("SELECT 1\0, 2", "the statement has a NUL character", None),
    ] {
        let run = helper.execute(sql);
        let error = helper.failed(Of::Run(run));
        assert_eq!(
            (error.message.as_str(), error.position),
            (message, position),
            "{sql}"
        );
    }
    assert_eq!(helper.select("SELECT 1 ; -- done").1, [[text("1")]]);
}

#[test]
fn an_error_after_some_rows_ends_the_run() {
    let (_dir, mut helper) = empty();
    let run = helper.execute(&format!(
        "{NUMBERS} SELECT json(CASE WHEN i < 300 THEN '1' ELSE '{{' END) FROM n LIMIT 400"
    ));
    helper.columns(run);
    assert!(helper.rows(run).1);
    helper.send(&ToHelper::More { run });
    assert_eq!(helper.failed(Of::Run(run)).message, "malformed JSON");
    assert_eq!(helper.select("SELECT 1").1, [[text("1")]]);
}

#[test]
fn nothing_is_written() {
    let dir = TestDir::new();
    let path = dir.database("a.db", "CREATE TABLE t(x); INSERT INTO t VALUES (1)");
    let before = fs::read(&path).unwrap_or_else(|err| panic!("{err}"));
    let out = dir.path().join("out.db");
    let out_name = out.display();
    let mut helper = Helper::on(&path);
    for sql in [
        "INSERT INTO t VALUES (2)",
        "UPDATE t SET x = 2",
        "DELETE FROM t",
        "DROP TABLE t",
        "CREATE TABLE u(x)",
        "PRAGMA user_version = 3",
        "VACUUM",
    ] {
        let run = helper.execute(sql);
        let error = helper.failed(Of::Run(run));
        assert!(!error.message.is_empty(), "{sql}");
    }
    for sql in [
        format!("VACUUM INTO '{out_name}'"),
        format!("ATTACH '{out_name}' AS other"),
        format!("ATTACH 'file:{out_name}?mode=rwc' AS other"),
    ] {
        let run = helper.execute(&sql);
        assert_eq!(
            helper.failed(Of::Run(run)).message,
            "ATTACH and VACUUM INTO are not available on a read-only connection",
            "{sql}"
        );
    }
    assert!(!out.exists());
    assert_eq!(fs::read(&path).ok(), Some(before));
}

#[test]
fn no_code_is_loaded() {
    let (_dir, mut helper) = empty();
    let run = helper.execute("SELECT load_extension('/tmp/x')");
    assert_eq!(helper.failed(Of::Run(run)).message, "not authorized");
}

#[test]
fn a_running_statement_is_cancelled_in_under_a_second() {
    let (_dir, mut helper) = empty();
    let run = helper.execute(&format!("{NUMBERS} SELECT count(*) FROM n"));
    helper.quiet();
    let started = Instant::now();
    helper.send(&ToHelper::Cancel { run });
    assert_eq!(helper.next(), FromHelper::Cancelled { run });
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(helper.select("SELECT 1").1, [[text("1")]]);
}

#[test]
fn a_waiting_result_is_cancelled_and_closed() {
    let (_dir, mut helper) = empty();
    let run = helper.execute(&numbers(1000));
    helper.columns(run);
    helper.rows(run);
    helper.send(&ToHelper::Cancel { run });
    assert_eq!(helper.next(), FromHelper::Cancelled { run });
    let run = helper.execute(&numbers(1000));
    helper.columns(run);
    helper.rows(run);
    helper.send(&ToHelper::CloseRun { run });
    assert_eq!(
        helper.next(),
        FromHelper::RunClosed {
            run,
            reason: "the result was closed".to_owned()
        }
    );
    assert_eq!(helper.select("SELECT 1").1, [[text("1")]]);
}

#[test]
fn a_queued_statement_is_cancelled_before_it_runs() {
    let (_dir, mut helper) = empty();
    let busy = helper.execute(&format!("{NUMBERS} SELECT count(*) FROM n"));
    let queued = helper.execute("SELECT 1");
    helper.send(&ToHelper::Cancel { run: queued });
    helper.quiet();
    helper.send(&ToHelper::Cancel { run: busy });
    assert_eq!(helper.next(), FromHelper::Cancelled { run: busy });
    assert_eq!(helper.next(), FromHelper::Cancelled { run: queued });
    helper.quiet();
}

#[test]
fn a_later_statement_closes_a_waiting_result() {
    let (_dir, mut helper) = empty();
    let run = helper.execute(&numbers(1000));
    helper.columns(run);
    helper.rows(run);
    let next = helper.execute("SELECT 1");
    assert_eq!(
        helper.next(),
        FromHelper::RunClosed {
            run,
            reason: "the result was closed by a later statement".to_owned()
        }
    );
    helper.columns(next);
    assert_eq!(helper.rows(next), (vec![vec![text("1")]], false));
    helper.done(next);
    helper.send(&ToHelper::More { run });
    helper.quiet();
}

#[test]
fn a_waiting_result_sees_its_snapshot() {
    let dir = TestDir::new();
    let path = dir.database(
        "a.db",
        &format!(
            "PRAGMA journal_mode = wal; CREATE TABLE t(x); \
             INSERT INTO t {}",
            numbers(300)
        ),
    );
    let mut helper = Helper::on(&path);
    let run = helper.execute("SELECT x FROM t");
    helper.columns(run);
    assert_eq!(helper.rows(run).0.len(), PAGE_ROWS);
    Connection::open(&path)
        .and_then(|writer| writer.execute_batch("DELETE FROM t"))
        .unwrap_or_else(|err| panic!("{err}"));
    helper.send(&ToHelper::More { run });
    assert_eq!(helper.rows(run).0.len(), 100);
    helper.done(run);
    assert_eq!(helper.select("SELECT count(*) FROM t").1, [[text("0")]]);
}

#[test]
fn an_ended_result_holds_no_snapshot() {
    let dir = TestDir::new();
    let path = dir.database(
        "a.db",
        &format!(
            "PRAGMA journal_mode = wal; CREATE TABLE t(x); INSERT INTO t {}",
            numbers(300)
        ),
    );
    let mut helper = Helper::on(&path);
    let writer = Connection::open(&path).unwrap_or_else(|err| panic!("{err}"));
    writer
        .busy_timeout(Duration::ZERO)
        .unwrap_or_else(|err| panic!("{err}"));
    let checkpoint = || {
        writer
            .execute_batch("INSERT INTO t VALUES (1)")
            .and_then(|()| {
                writer.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    row.get::<_, i64>(0)
                })
            })
            .unwrap_or_else(|err| panic!("{err}"))
    };
    for cancel in [true, false] {
        let run = helper.execute("SELECT x FROM t");
        helper.columns(run);
        helper.rows(run);
        assert_eq!(checkpoint(), 1, "held while it waits");
        helper.send(&if cancel {
            ToHelper::Cancel { run }
        } else {
            ToHelper::CloseRun { run }
        });
        helper.next();
        assert_eq!(checkpoint(), 0, "cancelled: {cancel}");
    }
}

#[test]
fn a_closed_session_lets_another_open() {
    let (dir, mut helper) = empty();
    helper.send(&ToHelper::CloseSession { session: SESSION });
    let other = SessionId(2);
    helper.open(other, &dir.path().join("a.db"));
    assert!(matches!(
        helper.next(),
        FromHelper::Opened { session, .. } if session == other
    ));
}

const OUTSIDE: &str = "use database_commit_mode to run it outside a transaction";

/// A file with an empty table `t` open read-write as `SESSION`.
fn writing(commit: Commit) -> (TestDir, PathBuf, Helper) {
    let dir = TestDir::new();
    let path = dir.database("w.db", "CREATE TABLE t(x)");
    let mut helper = Helper::new();
    let target = Target::Sqlite { path: path.clone() };
    let access = Access {
        read_only: false,
        commit,
    };
    helper.open_with(SESSION, target, access);
    assert!(matches!(helper.next(), FromHelper::Opened { .. }));
    (dir, path, helper)
}

/// The rows of `t` another connection sees.
fn count(path: &Path) -> i64 {
    let connection = Connection::open(path).unwrap_or_else(|err| panic!("{err}"));
    connection
        .busy_timeout(Duration::from_secs(5))
        .unwrap_or_else(|err| panic!("{err}"));
    connection
        .query_row("SELECT count(*) FROM t", [], |row| row.get(0))
        .unwrap_or_else(|err| panic!("{err}"))
}

/// Whether another connection can write: no transaction holds the file.
fn writes_after(path: &Path) {
    let connection = Connection::open(path).unwrap_or_else(|err| panic!("{err}"));
    connection
        .busy_timeout(Duration::from_secs(5))
        .unwrap_or_else(|err| panic!("{err}"));
    connection
        .execute("INSERT INTO t VALUES ('other')", [])
        .unwrap_or_else(|err| panic!("{err}"));
}

#[test]
fn a_write_is_seen_once_committed() {
    let (_dir, path, mut helper) = writing(Commit::Manual);
    assert_eq!(
        helper.change("INSERT INTO t VALUES (1)", Transaction::Open),
        Some(1)
    );
    assert_eq!(count(&path), 0);
    assert_eq!(helper.change("COMMIT", Transaction::Idle), None);
    assert_eq!(count(&path), 1);
}

#[test]
fn every_way_out_leaves_the_write_unwritten() {
    let (_dir, path, mut helper) = writing(Commit::Manual);
    helper.change("INSERT INTO t VALUES (1)", Transaction::Open);
    assert_eq!(helper.change("ROLLBACK", Transaction::Idle), None);
    assert_eq!(count(&path), 0);
    helper.change("INSERT INTO t VALUES (1)", Transaction::Open);
    helper.send(&ToHelper::CloseSession { session: SESSION });
    writes_after(&path);
    assert_eq!(count(&path), 1, "only the other's");
    let target = Target::Sqlite { path: path.clone() };
    helper.open_with(SessionId(2), target, Access::default());
    assert!(matches!(helper.next(), FromHelper::Opened { .. }));
    let run = helper.execute_in(SessionId(2), "INSERT INTO t VALUES (2)");
    assert!(matches!(helper.next(), FromHelper::State { .. }));
    assert_eq!(helper.done(run), Some(1));
    drop(helper);
    writes_after(&path);
    assert_eq!(count(&path), 2, "the other's two");
}

#[test]
fn auto_mode_commits_each_statement() {
    let (_dir, path, mut helper) = writing(Commit::Auto);
    let run = helper.execute("INSERT INTO t VALUES (1)");
    assert_eq!(helper.done(run), Some(1));
    assert_eq!(count(&path), 1);
    helper.change("BEGIN", Transaction::Open);
    let run = helper.execute("INSERT INTO t VALUES (2)");
    assert_eq!(helper.done(run), Some(1));
    helper.change("ROLLBACK", Transaction::Idle);
    assert_eq!(count(&path), 1);
}

#[test]
fn the_mode_changes_only_without_a_transaction() {
    let (_dir, path, mut helper) = writing(Commit::Manual);
    helper.set_commit(Commit::Auto);
    assert_eq!(helper.state(), (Transaction::Idle, Commit::Auto));
    let run = helper.execute("INSERT INTO t VALUES (1)");
    assert_eq!(helper.done(run), Some(1));
    helper.set_commit(Commit::Manual);
    assert_eq!(helper.state(), (Transaction::Idle, Commit::Manual));
    helper.change("INSERT INTO t VALUES (2)", Transaction::Open);
    helper.set_commit(Commit::Auto);
    assert_eq!(
        helper.next(),
        FromHelper::Notice {
            session: SESSION,
            text: "a transaction is open; commit or roll it back first".to_owned(),
        }
    );
    helper.quiet();
    helper.change("COMMIT", Transaction::Idle);
    assert_eq!(count(&path), 2);
}

#[test]
fn a_statement_that_fails_leaves_no_transaction_begun_for_it() {
    let (_dir, path, mut helper) = writing(Commit::Manual);
    let run = helper.execute("INSERT INTO t VALUES (abs(-9223372036854775808))");
    assert_eq!(helper.failed(Of::Run(run)).message, "integer overflow");
    let run = helper.execute("VACUUM");
    let error = helper.failed(Of::Run(run));
    assert_eq!(error.message, "cannot VACUUM from within a transaction");
    assert_eq!(error.hint.as_deref(), Some(OUTSIDE));
    writes_after(&path);
    helper.set_commit(Commit::Auto);
    helper.state();
    let run = helper.execute("VACUUM");
    assert_eq!(helper.done(run), Some(0));
}

#[test]
fn a_read_only_file_stays_read_only() {
    let (_dir, mut helper) = empty();
    let run = helper.execute("INSERT INTO t VALUES (1)");
    assert_eq!(
        helper.failed(Of::Run(run)).message,
        "attempt to write a readonly database"
    );
    helper.set_commit(Commit::Auto);
    helper.quiet();
}

const ODD: &str = "Odd \"Name\" %ü";
const INJECTION: &str = "x'); DROP TABLE plain; --";

/// Tables, views, indexes and triggers with names that need quoting.
const SCHEMA: &str = "CREATE TABLE plain(id INTEGER PRIMARY KEY, label TEXT NOT NULL DEFAULT 'none');\
    CREATE TABLE \"Odd \"\"Name\"\" %ü\"(\
        a INT, \"B c\" TEXT, total INT AS (a * 2) STORED, parent INT,\
        PRIMARY KEY (a, \"B c\"), UNIQUE (total),\
        FOREIGN KEY (parent) REFERENCES plain(id));\
    CREATE INDEX odd_partial ON \"Odd \"\"Name\"\" %ü\"(a) WHERE a > 0;\
    CREATE INDEX odd_expression ON \"Odd \"\"Name\"\" %ü\"(lower(\"B c\"), a);\
    CREATE TABLE \"x'); DROP TABLE plain; --\"(y);\
    CREATE VIEW labels AS SELECT label FROM plain;\
    CREATE TRIGGER stamp BEFORE UPDATE ON plain BEGIN SELECT 1; END;";

fn schema_helper() -> (TestDir, Helper) {
    let dir = TestDir::new();
    let path = dir.database("schema.db", SCHEMA);
    let helper = Helper::on(&path);
    (dir, helper)
}

fn objects(objects: Objects, system: bool) -> SchemaRead {
    SchemaRead::Objects {
        schema: None,
        objects,
        system,
    }
}

fn parts(table: &str, part: Part) -> SchemaRead {
    SchemaRead::Parts {
        schema: None,
        table: table.to_owned(),
        part,
    }
}

#[test]
fn the_schema_lists_objects_with_odd_names() {
    let (_dir, mut helper) = schema_helper();
    assert_eq!(
        helper.names(SchemaRead::Schemas { system: false }),
        Vec::<String>::new()
    );
    assert_eq!(
        helper.names(objects(Objects::Tables, false)),
        [ODD, "plain", INJECTION]
    );
    assert_eq!(helper.names(objects(Objects::Views, false)), ["labels"]);
    assert_eq!(
        helper.names(objects(Objects::Routines, false)),
        Vec::<String>::new()
    );
    let (columns, more) = helper.schema(parts(ODD, Part::Columns));
    assert_eq!(more, 0);
    let got: Vec<(String, ColumnInfo)> = columns
        .into_iter()
        .map(|entry| match entry.kind {
            EntryKind::Column(info) => (entry.name, info),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(got[0].0, "a");
    assert!(got[0].1.constraints.primary);
    assert_eq!(got[2].0, "total");
    assert!(got[2].1.generated);
    assert_eq!(got[2].1.default.as_deref(), Some("a * 2"));
    assert!(got[3].1.constraints.foreign);
    let (plain, _) = helper.schema(parts("plain", Part::Columns));
    assert_eq!(
        plain[1].kind,
        EntryKind::Column(ColumnInfo {
            type_name: "TEXT".to_owned(),
            default: Some("'none'".to_owned()),
            generated: false,
            constraints: Constraints {
                not_null: true,
                primary: false,
                foreign: false,
            },
        })
    );
    assert_eq!(helper.names(parts(INJECTION, Part::Columns)), ["y"]);
    assert_eq!(helper.names(parts("plain", Part::Columns)), ["id", "label"]);
}

#[test]
fn indexes_keys_and_triggers_are_listed() {
    let (_dir, mut helper) = schema_helper();
    let (indexes, _) = helper.schema(parts(ODD, Part::Indexes));
    let shown: Vec<(&str, &EntryKind)> =
        indexes.iter().map(|e| (e.name.as_str(), &e.kind)).collect();
    assert!(shown.contains(&(
        "odd_expression",
        &EntryKind::Index {
            columns: "(expression), a".to_owned(),
            unique: false,
            primary: false,
        }
    )));
    assert!(shown.iter().any(|(name, _)| *name == "odd_partial"));
    let (keys, _) = helper.schema(parts(ODD, Part::Keys));
    let kinds: Vec<KeyKind> = keys
        .iter()
        .map(|key| match &key.kind {
            EntryKind::Key { key, .. } => *key,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(kinds, [KeyKind::Primary, KeyKind::Unique, KeyKind::Foreign]);
    assert_eq!(
        keys[0].kind,
        EntryKind::Key {
            key: KeyKind::Primary,
            columns: "a, B c".to_owned(),
            references: None,
        }
    );
    assert_eq!(
        keys[2].kind,
        EntryKind::Key {
            key: KeyKind::Foreign,
            columns: "parent".to_owned(),
            references: Some(Reference {
                schema: None,
                table: "plain".to_owned(),
                columns: "id".to_owned(),
            }),
        }
    );
    let (triggers, _) = helper.schema(parts("plain", Part::Triggers));
    assert_eq!(
        triggers,
        [SchemaEntry {
            name: "stamp".to_owned(),
            kind: EntryKind::Trigger {
                timing: "before update".to_owned(),
            },
        }]
    );
}

#[test]
fn system_tables_show_when_asked() {
    let dir = TestDir::new();
    let path = dir.database("a.db", "CREATE TABLE t(x); ANALYZE;");
    let mut helper = Helper::on(&path);
    assert_eq!(helper.names(objects(Objects::Tables, false)), ["t"]);
    let all = helper.names(objects(Objects::Tables, true));
    assert!(all.iter().any(|name| name == "sqlite_stat1"), "{all:?}");
    assert_eq!(all.last().map(String::as_str), Some("t"));
}

#[test]
fn a_level_is_cut_at_its_limit() {
    let dir = TestDir::new();
    let mut tables = String::new();
    for n in 0..LEVEL_LIMIT + 7 {
        let _ = write!(tables, "CREATE TABLE t{n:05}(x);");
    }
    let path = dir.database("many.db", &format!("BEGIN;{tables}COMMIT;"));
    let mut helper = Helper::on(&path);
    let (entries, more) = helper.schema(objects(Objects::Tables, false));
    assert_eq!((entries.len(), more), (LEVEL_LIMIT, 7));
    assert_eq!(entries[0].name, "t00000");
}

#[test]
fn definitions_run_back_into_an_empty_database() {
    let (dir, mut helper) = schema_helper();
    let mut objects = vec![
        Definable::Table("plain".to_owned()),
        Definable::Table(ODD.to_owned()),
        Definable::Table(INJECTION.to_owned()),
        Definable::View("labels".to_owned()),
        Definable::Index {
            table: ODD.to_owned(),
            name: "odd_partial".to_owned(),
        },
        Definable::Index {
            table: ODD.to_owned(),
            name: "odd_expression".to_owned(),
        },
    ];
    objects.push(Definable::Trigger {
        table: "plain".to_owned(),
        name: "stamp".to_owned(),
    });
    let copy = Connection::open(dir.path().join("copy.db")).unwrap_or_else(|err| panic!("{err}"));
    for object in objects {
        let sql = helper
            .definition(SchemaRead::Definition {
                schema: None,
                object,
            })
            .unwrap_or_else(|err| panic!("{err}"));
        copy.execute_batch(&sql)
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let listed = |connection: &Connection| -> Vec<(String, Option<String>)> {
        let mut statement = connection
            .prepare("SELECT name, sql FROM sqlite_schema ORDER BY name")
            .unwrap_or_else(|err| panic!("{err}"));
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .and_then(Iterator::collect)
            .unwrap_or_else(|err| panic!("{err}"))
    };
    let original =
        Connection::open(dir.path().join("schema.db")).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(listed(&copy), listed(&original));
    let missing = helper.definition(SchemaRead::Definition {
        schema: None,
        object: Definable::Table("gone".to_owned()),
    });
    assert_eq!(missing, Err("gone is not in the database".to_owned()));
    assert_eq!(helper.names(objects_read()), ["labels"]);
}

fn objects_read() -> SchemaRead {
    objects(Objects::Views, false)
}

#[test]
fn a_schema_read_of_a_closed_session_fails() {
    let (_dir, mut helper) = empty();
    let run = helper.read_schema_in(SessionId(9), SchemaRead::Schemas { system: false });
    assert_eq!(
        helper.failed(Of::Run(run)).message,
        "the connection is closed"
    );
}

/// Each table of `catalog` with its columns, as `table: a, b`.
fn tables_of(catalog: &Catalog) -> Vec<String> {
    catalog
        .tables
        .iter()
        .map(|table| {
            let columns: Vec<&str> = table.columns.iter().map(|c| c.name.as_str()).collect();
            format!("{}: {}", table.name, columns.join(", "))
        })
        .collect()
}

#[test]
fn completion_reads_every_table_with_its_columns_and_keys() {
    let (_dir, mut helper) = schema_helper();
    let catalog = helper.catalog(None, None);
    assert!(!catalog.truncated);
    assert_eq!(
        tables_of(&catalog),
        [
            format!("{ODD}: a, B c, total, parent"),
            "labels: label".to_owned(),
            "plain: id, label".to_owned(),
            format!("{INJECTION}: y"),
        ]
    );
    let odd = &catalog.tables[0];
    assert!(odd.columns[0].primary && odd.columns[1].primary && !odd.columns[2].primary);
    assert_eq!(odd.columns[0].type_name, "INT");
    assert_eq!(
        odd.foreign,
        [ForeignKey {
            columns: vec!["parent".to_owned()],
            schema: None,
            table: "plain".to_owned(),
            references: vec!["id".to_owned()],
        }]
    );
    assert!(catalog.tables[1].view && !odd.view);
    assert_eq!(
        tables_of(&helper.catalog(None, Some("plain"))),
        ["plain: id, label"]
    );
    assert_eq!(
        tables_of(&helper.catalog(None, Some("gone"))),
        Vec::<String>::new()
    );
    let names = helper.completion_names();
    assert!(names.search_path.is_empty() && names.schemas.is_empty());
    assert!(names.functions.iter().any(|f| f.name == "count"));
    assert!(
        names
            .keywords
            .iter()
            .any(|k| k.word == "select" && k.reserved)
    );
    let keyword = |name: &str| {
        names
            .keywords
            .iter()
            .any(|k| k.reserved && k.word.eq_ignore_ascii_case(name))
    };
    for table in &catalog.tables {
        let columns: Vec<String> = table
            .columns
            .iter()
            .map(|c| {
                querion_sql::quote_name(&c.name, querion_sql::Dialect::Sqlite, keyword(&c.name))
            })
            .collect();
        let sql = format!(
            "SELECT {} FROM {}",
            columns.join(", "),
            querion_sql::quote_name(
                &table.name,
                querion_sql::Dialect::Sqlite,
                keyword(&table.name)
            )
        );
        helper.select(&sql);
    }
}
