//! Changes of a table's rows applied on each engine: all or none, each
//! statement changing exactly one row, the rows read back as the grid
//! reads them.

use std::path::PathBuf;

use querion_db_protocol::{
    Access, Apply, Cell, Change, Class, Commit, Datum, EditColumn, Engine, FromHelper, ReadBack,
    RunId, Set, Table, Target, ToHelper, Transaction, Value,
};
use rusqlite::Connection;

use crate::common::{Applied, Helper, SESSION, TestDir, text};
use crate::server::{Mysql, Postgres, SUPERUSER};

const CONFLICT: &str = "row changed or deleted on the server since it was read";
const WRITE: Access = Access {
    read_only: false,
    commit: Commit::Auto,
};

/// A database of a test's own with `items` in it.
enum Db {
    Postgres(Postgres),
    Mysql(Mysql),
    Sqlite { _dir: TestDir, path: PathBuf },
}

impl Db {
    fn postgres() -> Self {
        let postgres = Postgres::start();
        postgres.psql(
            "CREATE TABLE items (id serial PRIMARY KEY, name text NOT NULL UNIQUE, \
             note text, n integer DEFAULT 7)",
        );
        Self::Postgres(postgres)
    }

    fn mysql(my: Mysql) -> Self {
        my.admin(&format!(
            "CREATE TABLE {}.items (id INT AUTO_INCREMENT PRIMARY KEY, \
             name VARCHAR(20) NOT NULL UNIQUE, note TEXT, n INT DEFAULT 7)",
            my.database
        ));
        Self::Mysql(my)
    }

    fn sqlite() -> Self {
        let dir = TestDir::new();
        let path = dir.database(
            "a.db",
            "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, \
             name TEXT NOT NULL UNIQUE, note TEXT, n INTEGER DEFAULT 7)",
        );
        Self::Sqlite { _dir: dir, path }
    }

    fn schema(&self) -> String {
        match self {
            Self::Postgres(_) => "public".to_owned(),
            Self::Mysql(my) => my.database.clone(),
            Self::Sqlite { .. } => "main".to_owned(),
        }
    }

    /// `sql` run outside the helper, on `items` of the test's database:
    /// its rows, `NULL` as `None`.
    fn rows(&self, sql: &str) -> Vec<Vec<Option<String>>> {
        match self {
            Self::Postgres(postgres) => postgres
                .psql(sql)
                .lines()
                .map(|line| {
                    line.split('\u{1f}')
                        .map(|field| (field != "NULL").then(|| field.to_owned()))
                        .collect()
                })
                .collect(),
            Self::Mysql(my) => {
                my.admin(&format!("USE {}", my.database));
                my.admin(&sql.replace("items", &format!("{}.items", my.database)))
            }
            Self::Sqlite { path, .. } => {
                let connection = Connection::open(path).unwrap_or_else(|err| panic!("{err}"));
                let mut statement = connection
                    .prepare(sql)
                    .unwrap_or_else(|err| panic!("{err}"));
                let width = statement.column_count();
                statement
                    .query_map([], |row| {
                        (0..width)
                            .map(|n| {
                                Ok(match row.get_ref(n)? {
                                    rusqlite::types::ValueRef::Null => None,
                                    rusqlite::types::ValueRef::Integer(n) => Some(n.to_string()),
                                    rusqlite::types::ValueRef::Text(text) => {
                                        Some(String::from_utf8_lossy(text).into_owned())
                                    }
                                    other => Some(format!("{other:?}")),
                                })
                            })
                            .collect()
                    })
                    .and_then(Iterator::collect)
                    .unwrap_or_else(|err| panic!("{err}"))
            }
        }
    }

    fn run(&self, sql: &str) {
        match self {
            Self::Postgres(postgres) => {
                postgres.psql(sql);
            }
            Self::Mysql(my) => {
                my.admin(&sql.replace("items", &format!("{}.items", my.database)));
            }
            Self::Sqlite { path, .. } => Connection::open(path)
                .and_then(|connection| connection.execute_batch(sql))
                .unwrap_or_else(|err| panic!("{err}")),
        }
    }

    /// A helper with a read-write session open as `SESSION`.
    fn helper(&self, access: Access) -> (TestDir, Helper) {
        let home = TestDir::new();
        let mut helper = crate::mysql::helper_in(home.path());
        let target = match self {
            Self::Postgres(postgres) => Target::Postgres(postgres.server(SUPERUSER)),
            Self::Mysql(my) => {
                let user = my.user("querion", crate::mysql::PASSWORD, "");
                Target::Mysql(my.server(&user))
            }
            Self::Sqlite { path, .. } => Target::Sqlite { path: path.clone() },
        };
        helper.open_with(SESSION, target, access);
        if let Self::Mysql(_) = self {
            crate::mysql::answer(&mut helper, crate::mysql::PASSWORD);
        }
        loop {
            match helper.next() {
                FromHelper::Opened { .. } => break,
                FromHelper::Notice { .. } | FromHelper::Keep { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        (home, helper)
    }

    fn items(&self) -> Vec<Vec<Option<String>>> {
        self.rows("SELECT id, name, replace(note, '\n', '⏎'), n FROM items ORDER BY id")
    }

    fn fill(&self) {
        self.run(
            "INSERT INTO items (id, name, note, n) VALUES \
             (1, 'a', 'x', 1), (2, 'b', NULL, 2), (3, 'c', '', 3), (4, 'd', 'y', 4)",
        );
        if let Self::Postgres(_) = self {
            self.run("SELECT pg_catalog.setval('items_id_seq', 4)");
        }
    }

    fn apply(&self, changes: Vec<Change>) -> Apply {
        let column = |name: &str, type_name: &str, class, key| EditColumn {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            class,
            key,
        };
        let (int, txt) = match self {
            Self::Postgres(_) => ("integer", "text"),
            Self::Mysql(_) => ("int", "varchar"),
            Self::Sqlite { .. } => ("INTEGER", "TEXT"),
        };
        Apply {
            table: Table {
                schema: Some(self.schema()),
                name: "items".to_owned(),
            },
            columns: vec![
                column("id", int, Class::Number, true),
                column("name", txt, Class::Text, false),
                column("note", txt, Class::Text, false),
                column("n", int, Class::Number, false),
            ],
            changes,
            inside: false,
        }
    }
}

fn datum(value: &str) -> Datum {
    Datum(value.to_owned())
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "a value of a row, which may be null"
)]
fn some(value: &str) -> Option<String> {
    Some(value.to_owned())
}

fn set(column: u32, old: Option<&str>, new: Value) -> Set {
    Set {
        column,
        old: old.map(datum),
        new,
    }
}

fn update(key: &str, sets: Vec<Set>) -> Change {
    Change::Update {
        key: vec![datum(key)],
        set: sets,
    }
}

fn delete(key: &str) -> Change {
    Change::Delete {
        key: vec![datum(key)],
    }
}

fn value(text: &str) -> Value {
    Value::Text(datum(text))
}

fn rows_of(applied: Applied) -> Vec<ReadBack> {
    match applied {
        Applied::Rows(rows) => rows,
        other => panic!("{other:?}"),
    }
}

fn updates_inserts_and_deletes_are_applied_and_read_back(db: &Db) {
    db.fill();
    let (_home, mut helper) = db.helper(WRITE);
    let quoted = "it's \"q\"\n";
    let run = helper.apply(db.apply(vec![
        update("1", vec![set(2, Some("x"), Value::Null)]),
        update("2", vec![set(2, None, value(quoted))]),
        update("3", vec![set(2, Some(""), value("z"))]),
        delete("4"),
        Change::Insert {
            values: vec![(0, Value::Default), (1, value("e")), (3, Value::Default)],
        },
    ]));
    let rows = rows_of(helper.applied(run));
    let back: Vec<(u32, Vec<Cell>)> = rows.into_iter().map(|r| (r.change, r.cells)).collect();
    assert_eq!(
        back,
        [
            (0, vec![text("1"), text("a"), Cell::Null, text("1")]),
            (1, vec![text("2"), text("b"), text(quoted), text("2")]),
            (2, vec![text("3"), text("c"), text("z"), text("3")]),
            (4, vec![text("5"), text("e"), Cell::Null, text("7")]),
        ]
    );
    assert_eq!(
        db.items(),
        [
            vec![some("1"), some("a"), None, some("1")],
            vec![some("2"), some("b"), some("it's \"q\"⏎"), some("2")],
            vec![some("3"), some("c"), some("z"), some("3")],
            vec![some("5"), some("e"), None, some("7")],
        ]
    );
}

fn a_row_changed_elsewhere_applies_nothing(db: &Db) {
    db.fill();
    let (_home, mut helper) = db.helper(WRITE);
    db.run("UPDATE items SET note = 'elsewhere' WHERE id = 1");
    let run = helper.apply(db.apply(vec![
        delete("4"),
        update("1", vec![set(2, Some("x"), value("mine"))]),
    ]));
    assert_eq!(
        helper.applied(run),
        Applied::Not(Some(1), CONFLICT.to_owned())
    );
    assert_eq!(db.items().len(), 4, "the delete was undone");
    assert_eq!(db.items()[0][2], some("elsewhere"));
}

fn a_row_deleted_elsewhere_applies_nothing(db: &Db) {
    db.fill();
    let (_home, mut helper) = db.helper(WRITE);
    db.run("DELETE FROM items WHERE id = 2");
    let run = helper.apply(db.apply(vec![
        update("1", vec![set(2, Some("x"), value("mine"))]),
        delete("2"),
    ]));
    assert_eq!(
        helper.applied(run),
        Applied::Not(Some(1), CONFLICT.to_owned())
    );
    assert_eq!(db.items()[0][2], some("x"));
}

fn a_constraint_error_in_the_third_statement_applies_nothing(db: &Db) {
    db.fill();
    let (_home, mut helper) = db.helper(WRITE);
    let run = helper.apply(db.apply(vec![
        update("1", vec![set(2, Some("x"), value("one"))]),
        update("2", vec![set(2, None, value("two"))]),
        Change::Insert {
            values: vec![(1, value("a"))],
        },
    ]));
    match helper.applied(run) {
        Applied::Not(Some(2), message) => assert_ne!(message, ""),
        other => panic!("{other:?}"),
    }
    assert_eq!(db.items()[0][2], some("x"));
    assert_eq!(db.items()[1][2], None);
}

fn a_changed_key_is_read_back_by_its_new_value(db: &Db) {
    db.fill();
    let (_home, mut helper) = db.helper(WRITE);
    let run = helper.apply(db.apply(vec![update(
        "1",
        vec![
            set(0, Some("1"), value("10")),
            set(2, Some("x"), value("moved")),
        ],
    )]));
    let rows = rows_of(helper.applied(run));
    assert_eq!(
        rows[0].cells,
        [text("10"), text("a"), text("moved"), text("1")]
    );
}

/// Inside the session's open transaction changes go under a savepoint:
/// a failure keeps the work before, and nothing is committed.
fn a_savepoint_keeps_earlier_work_and_commits_nothing(db: &Db) {
    db.fill();
    let (_home, mut helper) = db.helper(WRITE);
    let begin = helper.execute("BEGIN");
    assert_eq!(helper.state().0, Transaction::Open);
    helper.done(begin);
    let insert = helper.execute("INSERT INTO items (id, name) VALUES (9, 'mine')");
    loop {
        match helper.next() {
            FromHelper::Done { run, .. } if run == insert => break,
            FromHelper::State { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    let mut inside = db.apply(vec![update("1", vec![set(2, Some("wrong"), value("no"))])]);
    inside.inside = true;
    let run = helper.apply(inside.clone());
    assert_eq!(
        helper.applied(run),
        Applied::Not(Some(0), CONFLICT.to_owned())
    );
    inside.changes = vec![update("1", vec![set(2, Some("x"), value("yes"))])];
    let run = helper.apply(inside);
    rows_of(helper.applied(run));
    let (_, rows) = helper.select("SELECT note FROM items WHERE id IN (1, 9) ORDER BY id");
    assert_eq!(rows, [vec![text("yes")], vec![Cell::Null]]);
    assert_eq!(db.items().len(), 4, "nothing was committed");
    assert_eq!(db.items()[0][2], some("x"));
    let mut own = db.apply(vec![delete("2")]);
    own.inside = false;
    let run = helper.apply(own);
    assert!(matches!(helper.applied(run), Applied::Failed(_)));
}

fn odd_names_and_values_are_kept(db: &Db) {
    let (table, create) = match db {
        Db::Postgres(_) => (
            "we\"ird",
            "CREATE TABLE \"we\"\"ird\" (\"i d\" integer PRIMARY KEY, \"na'me\" text)",
        ),
        Db::Mysql(my) => (
            "we`ird",
            &*format!(
                "CREATE TABLE {}.`we``ird` (`i d` INT PRIMARY KEY, `na'me` TEXT)",
                my.database
            )
            .leak(),
        ),
        Db::Sqlite { .. } => (
            "we\"ird",
            "CREATE TABLE \"we\"\"ird\" (\"i d\" INTEGER PRIMARY KEY, \"na'me\" TEXT)",
        ),
    };
    db.run(create);
    let (_home, mut helper) = db.helper(WRITE);
    let mut apply = db.apply(vec![Change::Insert {
        values: vec![(0, value("1")), (1, value("'); DROP TABLE items; --"))],
    }]);
    table.clone_into(&mut apply.table.name);
    apply.columns.truncate(2);
    "i d".clone_into(&mut apply.columns[0].name);
    "na'me".clone_into(&mut apply.columns[1].name);
    let run = helper.apply(apply);
    let rows = rows_of(helper.applied(run));
    assert_eq!(rows[0].cells, [text("1"), text("'); DROP TABLE items; --")]);
    assert_eq!(db.items().len(), 0, "items is still there");
}

fn a_read_only_session_applies_nothing(db: &Db) {
    db.fill();
    let (_home, mut helper) = db.helper(Access {
        read_only: true,
        ..WRITE
    });
    let run = helper.apply(db.apply(vec![delete("1")]));
    assert_eq!(
        helper.applied(run),
        Applied::Failed("the connection is read-only".to_owned())
    );
    assert_eq!(db.items().len(), 4);
}

mod postgres {
    use super::*;

    #[test]
    fn updates_inserts_and_deletes() {
        updates_inserts_and_deletes_are_applied_and_read_back(&Db::postgres());
    }

    #[test]
    fn changed_elsewhere() {
        a_row_changed_elsewhere_applies_nothing(&Db::postgres());
    }

    #[test]
    fn deleted_elsewhere() {
        a_row_deleted_elsewhere_applies_nothing(&Db::postgres());
    }

    #[test]
    fn constraint_error() {
        a_constraint_error_in_the_third_statement_applies_nothing(&Db::postgres());
    }

    #[test]
    fn changed_key() {
        a_changed_key_is_read_back_by_its_new_value(&Db::postgres());
    }

    #[test]
    fn savepoint() {
        a_savepoint_keeps_earlier_work_and_commits_nothing(&Db::postgres());
    }

    #[test]
    fn odd_names() {
        odd_names_and_values_are_kept(&Db::postgres());
    }

    #[test]
    fn read_only() {
        a_read_only_session_applies_nothing(&Db::postgres());
    }

    #[test]
    fn types_round_trip_through_their_text() {
        let postgres = Postgres::start();
        postgres.psql(
            "CREATE TABLE typed (id integer PRIMARY KEY, at timestamptz, a integer[], \
             b bit(3), j jsonb, f boolean)",
        );
        postgres.psql(
            "INSERT INTO typed VALUES (1, '2024-01-02 03:04:05.5+02', '{1,NULL}', \
             B'101', '{\"a\": 1}', true)",
        );
        let db = Db::Postgres(postgres);
        let (_home, mut helper) = db.helper(WRITE);
        let (_, read) = helper.select("SELECT * FROM typed");
        let column = |name: &str, type_name: &str, class| EditColumn {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            class,
            key: name == "id",
        };
        let columns = vec![
            column("id", "integer", Class::Number),
            column("at", "timestamp with time zone", Class::Time),
            column("a", "integer[]", Class::Other),
            column("b", "bit(3)", Class::Other),
            column("j", "jsonb", Class::Json),
            column("f", "boolean", Class::Bool),
        ];
        let shown = |n: usize| match &read[0][n] {
            Cell::Text { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        };
        let sets = (1..6)
            .map(|n| {
                set(
                    u32::try_from(n).unwrap_or(0),
                    Some(&shown(n)),
                    value(&shown(n)),
                )
            })
            .collect();
        let run = helper.apply(Apply {
            table: Table {
                schema: Some("public".to_owned()),
                name: "typed".to_owned(),
            },
            columns,
            changes: vec![update("1", sets)],
            inside: false,
        });
        let rows = rows_of(helper.applied(run));
        assert_eq!(rows[0].cells, read[0]);
    }

    #[test]
    fn the_review_is_what_runs() {
        let db = Db::postgres();
        db.fill();
        let Db::Postgres(postgres) = &db else {
            unreachable!()
        };
        postgres.psql("ALTER SYSTEM SET log_statement = 'all'");
        postgres.psql("SELECT pg_reload_conf()");
        let (_home, mut helper) = db.helper(WRITE);
        let apply = db.apply(vec![
            update("1", vec![set(2, Some("x"), value("one"))]),
            delete("4"),
            Change::Insert {
                values: vec![(1, value("e"))],
            },
        ]);
        helper.send(&ToHelper::Review {
            run: RunId(100),
            engine: Engine::Postgres,
            apply: Box::new(apply.clone()),
        });
        let review = match helper.next() {
            FromHelper::Review { sql, .. } => sql,
            other => panic!("{other:?}"),
        };
        let run = helper.apply(apply);
        rows_of(helper.applied(run));
        let log = postgres.log();
        let statements: Vec<&str> = review
            .lines()
            .filter(|line| !line.starts_with("--") && !line.is_empty())
            .map(|line| line.trim_end_matches(';'))
            .collect();
        assert_eq!(statements.len(), 3, "{review}");
        for statement in statements {
            assert!(log.contains(statement), "{statement} not in {log}");
        }
    }
}

mod mariadb {
    use super::*;

    fn db() -> Db {
        Db::mysql(Mysql::start())
    }

    #[test]
    fn updates_inserts_and_deletes() {
        updates_inserts_and_deletes_are_applied_and_read_back(&db());
    }

    #[test]
    fn changed_elsewhere() {
        a_row_changed_elsewhere_applies_nothing(&db());
    }

    #[test]
    fn deleted_elsewhere() {
        a_row_deleted_elsewhere_applies_nothing(&db());
    }

    #[test]
    fn constraint_error() {
        a_constraint_error_in_the_third_statement_applies_nothing(&db());
    }

    #[test]
    fn changed_key() {
        a_changed_key_is_read_back_by_its_new_value(&db());
    }

    #[test]
    fn savepoint() {
        a_savepoint_keeps_earlier_work_and_commits_nothing(&db());
    }

    #[test]
    fn odd_names() {
        odd_names_and_values_are_kept(&db());
    }

    #[test]
    fn read_only() {
        a_read_only_session_applies_nothing(&db());
    }

    #[test]
    fn a_value_set_to_itself_finds_its_row() {
        let db = db();
        db.fill();
        let (_home, mut helper) = db.helper(WRITE);
        let run = helper.apply(db.apply(vec![update("1", vec![set(2, Some("x"), value("x"))])]));
        rows_of(helper.applied(run));
    }
}

mod mysql84 {
    use super::*;

    fn db() -> Db {
        Db::mysql(Mysql::remote())
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn updates_inserts_and_deletes() {
        updates_inserts_and_deletes_are_applied_and_read_back(&db());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn changed_elsewhere() {
        a_row_changed_elsewhere_applies_nothing(&db());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn constraint_error() {
        a_constraint_error_in_the_third_statement_applies_nothing(&db());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn savepoint() {
        a_savepoint_keeps_earlier_work_and_commits_nothing(&db());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn odd_names() {
        odd_names_and_values_are_kept(&db());
    }
}

mod sqlite {
    use super::*;

    #[test]
    fn updates_inserts_and_deletes() {
        updates_inserts_and_deletes_are_applied_and_read_back(&Db::sqlite());
    }

    #[test]
    fn changed_elsewhere() {
        a_row_changed_elsewhere_applies_nothing(&Db::sqlite());
    }

    #[test]
    fn deleted_elsewhere() {
        a_row_deleted_elsewhere_applies_nothing(&Db::sqlite());
    }

    #[test]
    fn constraint_error() {
        a_constraint_error_in_the_third_statement_applies_nothing(&Db::sqlite());
    }

    #[test]
    fn changed_key() {
        a_changed_key_is_read_back_by_its_new_value(&Db::sqlite());
    }

    #[test]
    fn savepoint() {
        a_savepoint_keeps_earlier_work_and_commits_nothing(&Db::sqlite());
    }

    #[test]
    fn odd_names() {
        odd_names_and_values_are_kept(&Db::sqlite());
    }

    #[test]
    fn read_only() {
        a_read_only_session_applies_nothing(&Db::sqlite());
    }
}
