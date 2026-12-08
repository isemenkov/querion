//! MySQL and MariaDB: a MariaDB of each test's own in `make ci`, and the
//! MySQL 8.4 of `make test-mysql`, which runs the ignored ones.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use querion_db_protocol::{
    Access, Answer, Cell, Class, ClientCertificate, ColumnInfo, Commit, Definable, EntryKind,
    FilePath, FromHelper, KeyKind, Objects, Of, Origin, PAGE_ROWS, Part, Reference, RunId,
    SchemaEntry, SchemaRead, Server, Target, TlsMode, ToHelper, Transaction,
};

use crate::common::{Helper, SESSION, TestDir, text};
use crate::server::{Mysql, MysqlSetup, certificates};

pub(crate) const PASSWORD: &str = "s3cret";
/// Rows by the thousand, from a recursive query both engines take.
const MANY: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000) \
    SELECT a.i, REPEAT('x', 200) FROM n a, n b";
const READ_ONLY: &str = "1792";

/// A helper whose home is `home`, so that no password file of the
/// machine is read.
pub(crate) fn helper_in(home: &Path) -> Helper {
    Helper::with(|command| {
        command.env("HOME", home).env_remove("PGPASSFILE");
    })
}

/// The server's greeting once `server` opened as `SESSION`.
fn opened(helper: &mut Helper, server: Server) -> String {
    helper.open_target(SESSION, Target::Mysql(server));
    loop {
        match helper.next() {
            FromHelper::Opened { session, server } => {
                assert_eq!(session, SESSION);
                return server;
            }
            FromHelper::Notice { .. } => {}
            other => panic!("{other:?}"),
        }
    }
}

/// A helper and a session open as a user of the test's own with the
/// test's database.
pub(crate) fn session(my: &Mysql) -> (TestDir, Helper) {
    session_as(my, &my.user("querion", PASSWORD, ""))
}

/// A helper and a session open as `user`, whose password is `PASSWORD`.
fn session_as(my: &Mysql, user: &str) -> (TestDir, Helper) {
    let home = TestDir::new();
    let mut helper = helper_in(home.path());
    let mut server = my.server(user);
    if !my.is_mariadb() {
        server.tls = Some(TlsMode::Require);
    }
    helper.open_target(SESSION, Target::Mysql(server));
    answer(&mut helper, PASSWORD);
    let greeting = loop {
        match helper.next() {
            FromHelper::Opened { server, .. } => break server,
            FromHelper::Notice { .. } | FromHelper::Keep { .. } => {}
            other => panic!("{other:?}"),
        }
    };
    let engine = if my.is_mariadb() {
        "MariaDB 1"
    } else {
        "MySQL 8."
    };
    assert!(greeting.starts_with(engine), "{greeting}");
    (home, helper)
}

/// Answers the question for the password of `SESSION`.
pub(crate) fn answer(helper: &mut Helper, password: &str) {
    let ask = loop {
        match helper.next() {
            FromHelper::Secret { ask, session, .. } => {
                assert_eq!(session, SESSION);
                break ask;
            }
            FromHelper::Notice { .. } => {}
            other => panic!("{other:?}"),
        }
    };
    helper.send(&ToHelper::Answer {
        ask,
        answer: Some(Answer::new(zeroize::Zeroizing::new(
            password.as_bytes().to_vec(),
        ))),
    });
}

fn error(helper: &mut Helper, sql: &str) -> querion_db_protocol::Error {
    let run = helper.execute(sql);
    helper.failed(Of::Run(run))
}

/// Pages of `run` until its last, their sizes.
fn pages(helper: &mut Helper, run: RunId) -> Vec<usize> {
    let mut read = Vec::new();
    loop {
        let (rows, more) = helper.rows(run);
        read.push(rows.len());
        if !more {
            return read;
        }
        helper.send(&ToHelper::More { run });
    }
}

fn the_session_is_read_only_and_utf8mb4(my: &Mysql) {
    let (_home, mut helper) = session(my);
    let read_only = if my.is_mariadb() {
        "@@tx_read_only"
    } else {
        "@@transaction_read_only"
    };
    let (_, rows) = helper.select(&format!(
        "SELECT {read_only}, @@character_set_results, @@net_write_timeout, 'é'"
    ));
    assert_eq!(rows, [[text("1"), text("utf8mb4"), text("600"), text("é")]]);
}

fn queries_page_as_the_rows_are_read(my: &Mysql) {
    let (_home, mut helper) = session(my);
    let run = helper.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 450) \
         SELECT i FROM n",
    );
    assert_eq!(helper.columns(run).len(), 1);
    assert_eq!(
        pages(&mut helper, run),
        [PAGE_ROWS, PAGE_ROWS, 450 - 2 * PAGE_ROWS]
    );
    assert_eq!(helper.done(run), None);
}

fn a_new_statement_stops_the_result_being_read(my: &Mysql) {
    let (_home, mut helper) = session(my);
    let started = Instant::now();
    let run = helper.execute(MANY);
    helper.columns(run);
    assert!(helper.rows(run).1);
    let next = helper.execute("SELECT 1");
    match helper.next() {
        FromHelper::RunClosed { run: closed, .. } => assert_eq!(closed, run),
        other => panic!("{other:?}"),
    }
    helper.columns(next);
    assert_eq!(helper.rows(next), (vec![vec![text("1")]], false));
    assert_eq!(helper.done(next), None);
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "the million rows were not read"
    );
}

/// A result whose rows are all sent is stopped too; the stop must not
/// reach the statement after it.
fn a_stop_after_the_last_row_hits_nothing(my: &Mysql) {
    let (_home, mut helper) = session(my);
    for n in 0..40 {
        let run = helper.execute(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {}) \
             SELECT i FROM n",
            PAGE_ROWS + 1 + n % 3
        ));
        helper.columns(run);
        assert!(helper.rows(run).1);
        let next = helper.execute("SELECT 2");
        assert!(matches!(helper.next(), FromHelper::RunClosed { .. }));
        helper.columns(next);
        assert_eq!(helper.rows(next), (vec![vec![text("2")]], false), "{n}");
        assert_eq!(helper.done(next), None);
    }
}

fn a_sleeping_statement_is_cancelled(my: &Mysql) {
    let (_home, mut helper) = session(my);
    let started = Instant::now();
    let run = helper.execute("SELECT SLEEP(60)");
    std::thread::sleep(Duration::from_millis(300));
    helper.send(&ToHelper::Cancel { run });
    assert_eq!(helper.next(), FromHelper::Cancelled { run });
    assert!(started.elapsed() < Duration::from_secs(20));
    let (_, rows) = helper.select("SELECT 3");
    assert_eq!(rows, [[text("3")]]);
}

fn writes_and_ways_out_are_refused(my: &Mysql) {
    let (_home, mut helper) = session(my);
    let db = &my.database;
    my.admin(&format!(
        "CREATE TABLE {db}.t (id INT PRIMARY KEY, name VARCHAR(10)); \
         INSERT INTO {db}.t VALUES (1, 'one'), (2, NULL)"
    ));
    for sql in [
        "INSERT INTO t VALUES (3, 'x')",
        "UPDATE t SET name = 'x'",
        "DELETE FROM t",
        "CREATE TABLE u (x INT)",
        "DROP TABLE t",
    ] {
        assert_eq!(
            error(&mut helper, sql).code.as_deref(),
            Some(READ_ONLY),
            "{sql}"
        );
    }
    for sql in [
        "COMMIT",
        "begin",
        "ROLLBACK",
        "START TRANSACTION READ WRITE",
        "SAVEPOINT a",
        "LOCK TABLES t WRITE",
        "XA START 'a'",
    ] {
        assert_eq!(
            error(&mut helper, sql).message,
            "transaction control is not available on a read-only connection",
            "{sql}"
        );
    }
    for sql in [
        "SET autocommit = 0",
        "SET SESSION TRANSACTION READ WRITE",
        "SET @@session.transaction_read_only = 0",
    ] {
        assert_eq!(
            error(&mut helper, sql).message,
            "not available on a read-only connection: it sets how transactions begin and end",
            "{sql}"
        );
    }
    assert_eq!(
        error(&mut helper, "/*!40101 INSERT INTO t VALUES (4, 'y') */").message,
        "not available on a read-only connection: it starts with an executable comment"
    );
    let two = error(&mut helper, "SELECT 1; INSERT INTO t VALUES (5, 'z')");
    assert_eq!(two.code.as_deref(), Some("1064"), "{}", two.message);
    let local = error(
        &mut helper,
        "LOAD DATA LOCAL INFILE '/etc/passwd' INTO TABLE t",
    );
    assert!(local.code.is_some(), "{}", local.message);
    assert_eq!(
        my.value(&format!("SELECT COUNT(*) FROM {db}.t")).as_deref(),
        Some("2")
    );
    assert_eq!(
        my.value(&format!(
            "SELECT COUNT(*) FROM information_schema.tables \
             WHERE table_schema = '{db}' AND table_name = 'u'"
        ))
        .as_deref(),
        Some("0")
    );
    let (_, rows) = helper.select("SELECT name FROM t ORDER BY id");
    assert_eq!(rows, [vec![text("one")], vec![Cell::Null]]);
}

fn errors_leave_the_session_usable(my: &Mysql) {
    let (_home, mut helper) = session(my);
    let failed = error(&mut helper, "SELECT 1 +");
    assert_eq!(failed.code.as_deref(), Some("1064"));
    assert!(failed.message.contains("syntax"), "{}", failed.message);
    let failed = error(&mut helper, "SELECT * FROM missing");
    assert_eq!(failed.code.as_deref(), Some("1146"));
    assert_eq!(error(&mut helper, " -- a").message, "no statement");
    assert_eq!(
        error(&mut helper, "SELECT ?").message,
        "the statement has parameters without values"
    );
    let (_, rows) = helper.select("SELECT 2");
    assert_eq!(rows, [[text("2")]]);
}

fn a_killed_connection_is_lost_then_connected_again(my: &Mysql) {
    let (_home, mut helper) = session(my);
    let (_, rows) = helper.select("SELECT CONNECTION_ID()");
    let Cell::Text { text: id, .. } = &rows[0][0] else {
        panic!("{rows:?}");
    };
    let id = id.clone();
    let run = helper.execute(MANY);
    helper.columns(run);
    assert!(helper.rows(run).1);
    my.admin(&format!("KILL {id}"));
    helper.send(&ToHelper::More { run });
    let mut lost = false;
    let mut ended = false;
    while !(lost && ended) {
        match helper.next() {
            FromHelper::Lost { session, .. } => {
                assert_eq!(session, SESSION);
                lost = true;
            }
            FromHelper::Failed { of, .. } => {
                assert_eq!(of, Of::Run(run));
                ended = true;
            }
            FromHelper::Rows { run: of, more, .. } => {
                assert_eq!(of, run);
                assert!(more);
                helper.send(&ToHelper::More { run });
            }
            FromHelper::Notice { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    let next = helper.execute("SELECT 4");
    assert_eq!(helper.next(), FromHelper::Connecting { session: SESSION });
    loop {
        match helper.next() {
            FromHelper::Opened { session, .. } => break assert_eq!(session, SESSION),
            FromHelper::Notice { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    helper.columns(next);
    assert_eq!(helper.rows(next), (vec![vec![text("4")]], false));
}

/// The server drops a client that does not read for longer than its
/// `net_write_timeout`.
fn a_result_left_unread_too_long_loses_the_connection(my: &Mysql) {
    let (_home, mut helper) = session(my);
    let run = helper.execute("SET SESSION net_write_timeout = 2");
    assert_eq!(helper.done(run), None);
    let run = helper.execute(MANY);
    helper.columns(run);
    assert!(helper.rows(run).1);
    std::thread::sleep(Duration::from_secs(5));
    let deadline = Instant::now() + Duration::from_secs(60);
    helper.send(&ToHelper::More { run });
    loop {
        assert!(Instant::now() < deadline, "the connection stayed");
        match helper.next() {
            FromHelper::Rows { .. } => helper.send(&ToHelper::More { run }),
            FromHelper::Failed { of, .. } => {
                assert_eq!(of, Of::Run(run));
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(matches!(helper.next(), FromHelper::Lost { .. }));
}

fn a_password_is_asked_for_and_a_wrong_one_again(my: &Mysql, plugin: &str) {
    let user = my.user("shop", PASSWORD, plugin);
    let home = TestDir::new();
    let mut helper = helper_in(home.path());
    let mut server = my.tcp(&my.host, &user);
    server.tls = Some(TlsMode::Require);
    helper.open_target(SESSION, Target::Mysql(server));
    answer(&mut helper, "wrong");
    answer(&mut helper, PASSWORD);
    loop {
        match helper.next() {
            FromHelper::Opened { server, .. } => {
                assert!(server.ends_with(", TLS"), "{server}");
                break;
            }
            FromHelper::Notice { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    let (_, rows) = helper.select("SELECT CURRENT_USER()");
    assert_eq!(rows, [[text(&format!("{user}@%"))]]);
}

fn the_option_file_is_used_without_asking(my: &Mysql) {
    let user = my.user("shop", PASSWORD, "");
    let home = TestDir::new();
    let file = home.path().join(".my.cnf");
    fs::write(&file, format!("[client]\npassword = \"{PASSWORD}\"\n"))
        .unwrap_or_else(|err| panic!("{err}"));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))
        .unwrap_or_else(|err| panic!("{err}"));
    let mut helper = helper_in(home.path());
    let greeting = opened(&mut helper, my.server(&user));
    assert!(greeting.starts_with('M'), "{greeting}");
}

/// A helper and a read-write session in `commit` mode, with an empty
/// table `w`.
fn writing(my: &Mysql, commit: Commit) -> (TestDir, Helper) {
    let (home, helper, _) = writing_as(my, commit);
    (home, helper)
}

/// As `writing`, with the user's name.
fn writing_as(my: &Mysql, commit: Commit) -> (TestDir, Helper, String) {
    my.admin(&format!(
        "CREATE TABLE {}.w (x int) ENGINE = InnoDB",
        my.database
    ));
    let home = TestDir::new();
    let mut helper = helper_in(home.path());
    let user = my.user("querion", PASSWORD, "");
    let access = Access {
        read_only: false,
        commit,
    };
    helper.open_with(SESSION, Target::Mysql(my.server(&user)), access);
    answer(&mut helper, PASSWORD);
    loop {
        match helper.next() {
            FromHelper::Opened { .. } => break,
            FromHelper::Notice { .. } | FromHelper::Keep { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    (home, helper, user)
}

fn count(my: &Mysql) -> Option<String> {
    my.value(&format!("SELECT count(*) FROM {}.w", my.database))
}

fn a_write_is_seen_once_committed(my: &Mysql) {
    let (_home, mut helper) = writing(my, Commit::Manual);
    let (_, rows) = helper.select_in_transaction("SELECT count(*) FROM w");
    assert_eq!(rows, [[text("0")]]);
    let (_, rows) = helper.select("SELECT @@autocommit");
    assert_eq!(rows, [[text("0")]]);
    let run = helper.execute("INSERT INTO w VALUES (1), (2)");
    assert_eq!(helper.done(run), Some(2));
    assert_eq!(count(my).as_deref(), Some("0"));
    assert_eq!(helper.change("COMMIT", Transaction::Idle), None);
    assert_eq!(count(my).as_deref(), Some("2"));
}

fn a_statement_that_commits_ends_the_transaction(my: &Mysql) {
    let (_home, mut helper) = writing(my, Commit::Manual);
    helper.change("INSERT INTO w VALUES (1)", Transaction::Open);
    helper.change("CREATE TABLE v (y int)", Transaction::Idle);
    assert_eq!(count(my).as_deref(), Some("1"));
    let run = helper.execute("CREATE PROCEDURE p() BEGIN INSERT INTO w VALUES (2); SELECT 1; END");
    assert_eq!(helper.done(run), None, "routines are not prepared");
    let (_, rows) = helper.select_in_transaction("CALL p()");
    assert_eq!(rows, [[text("1")]]);
    assert_eq!(helper.change("ROLLBACK", Transaction::Idle), None);
    assert_eq!(count(my).as_deref(), Some("1"));
}

fn auto_mode_commits_each_statement(my: &Mysql) {
    let (_home, mut helper) = writing(my, Commit::Manual);
    helper.set_commit(Commit::Auto);
    assert_eq!(helper.state(), (Transaction::Idle, Commit::Auto));
    let run = helper.execute("INSERT INTO w VALUES (1)");
    assert_eq!(helper.done(run), Some(1));
    assert_eq!(count(my).as_deref(), Some("1"));
    helper.change("START TRANSACTION", Transaction::Open);
    helper.set_commit(Commit::Manual);
    assert_eq!(
        helper.next(),
        FromHelper::Notice {
            session: querion_db_protocol::SessionId(1),
            text: "a transaction is open; commit or roll it back first".to_owned(),
        }
    );
    let run = helper.execute("INSERT INTO w VALUES (2)");
    assert_eq!(helper.done(run), Some(1));
    helper.change("ROLLBACK", Transaction::Idle);
    assert_eq!(count(my).as_deref(), Some("1"));
    let run = helper.execute("SET autocommit = 0");
    assert_eq!(
        helper.failed(Of::Run(run)).message,
        "not available: database_commit_mode sets how transactions end"
    );
}

fn a_closed_session_leaves_the_write_unwritten(my: &Mysql) {
    let (_home, mut helper, user) = writing_as(my, Commit::Manual);
    helper.change("INSERT INTO w VALUES (1)", Transaction::Open);
    helper.send(&ToHelper::CloseSession {
        session: querion_db_protocol::SessionId(1),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let connected =
        format!("SELECT count(*) FROM information_schema.processlist WHERE user = '{user}'");
    while my.value(&connected).as_deref() != Some("0") {
        assert!(Instant::now() < deadline, "the transaction stays");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(count(my).as_deref(), Some("0"));
}

const ODD: &str = "Odd `N` %ü";
const INJECTION: &str = "x'); DROP TABLE parent; --";

/// The test's database with objects of odd names, the statements run one
/// by one as `root`.
fn schema_fixture(my: &Mysql) {
    let db = &my.database;
    for sql in [
        format!("CREATE TABLE {db}.parent (id int PRIMARY KEY, code varchar(10)) ENGINE = InnoDB"),
        format!(
            "CREATE TABLE {db}.`Odd ``N`` %ü` (a int NOT NULL, b varchar(20) NOT NULL DEFAULT 'x', \
             total int AS (a * 2) STORED, parent_id int, PRIMARY KEY (a, b), \
             UNIQUE KEY odd_total (total), KEY odd_prefix (b(5)), \
             CONSTRAINT odd_fk FOREIGN KEY (parent_id) REFERENCES {db}.parent (id)) ENGINE = InnoDB"
        ),
        format!("CREATE VIEW {db}.codes AS SELECT code FROM {db}.parent"),
        format!("CREATE FUNCTION {db}.twice(x int) RETURNS int DETERMINISTIC RETURN x * 2"),
        format!("CREATE PROCEDURE {db}.noop() BEGIN END"),
        format!(
            "CREATE TRIGGER {db}.stamp BEFORE INSERT ON {db}.parent \
             FOR EACH ROW SET NEW.code = NEW.code"
        ),
        format!("CREATE TABLE {db}.`x'); DROP TABLE parent; --` (y int)"),
    ] {
        my.admin(&sql);
    }
}

fn read_in(my: &Mysql, objects: Objects) -> SchemaRead {
    SchemaRead::Objects {
        schema: Some(my.database.clone()),
        objects,
        system: false,
    }
}

fn parts_in(my: &Mysql, table: &str, part: Part) -> SchemaRead {
    SchemaRead::Parts {
        schema: Some(my.database.clone()),
        table: table.to_owned(),
        part,
    }
}

fn the_schema_lists_objects_and_parts(my: &Mysql) {
    schema_fixture(my);
    let (_home, mut helper) = session(my);
    let schemas = helper.names(SchemaRead::Schemas { system: false });
    assert!(schemas.contains(&my.database), "{schemas:?}");
    assert!(!schemas.iter().any(|name| name == "mysql"), "{schemas:?}");
    assert_eq!(
        helper.names(read_in(my, Objects::Tables)),
        [ODD, "parent", INJECTION]
    );
    assert_eq!(helper.names(read_in(my, Objects::Views)), ["codes"]);
    let routines: Vec<(String, bool, String)> = helper
        .schema(read_in(my, Objects::Routines))
        .0
        .into_iter()
        .map(|entry| match entry.kind {
            EntryKind::Routine {
                procedure,
                arguments,
                ..
            } => (entry.name, procedure, arguments),
            other => panic!("{other:?}"),
        })
        .collect();
    let names: Vec<(&str, bool)> = routines.iter().map(|(n, p, _)| (n.as_str(), *p)).collect();
    assert_eq!(names, [("noop", true), ("twice", false)]);
    assert!(routines[1].2.contains("x int"), "{routines:?}");
    let columns = helper.schema(parts_in(my, ODD, Part::Columns)).0;
    let info: Vec<(&str, &ColumnInfo)> = columns
        .iter()
        .map(|entry| match &entry.kind {
            EntryKind::Column(info) => (entry.name.as_str(), info),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        info.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        ["a", "b", "total", "parent_id"]
    );
    assert!(info[0].1.constraints.primary && info[0].1.constraints.not_null);
    assert!(info[2].1.generated);
    assert!(info[3].1.constraints.foreign);
    let indexes = helper.names(parts_in(my, ODD, Part::Indexes));
    for name in ["PRIMARY", "odd_prefix", "odd_total"] {
        assert!(indexes.iter().any(|index| index == name), "{indexes:?}");
    }
    let keys = helper.schema(parts_in(my, ODD, Part::Keys)).0;
    let foreign = keys
        .iter()
        .find(|key| key.name == "odd_fk")
        .unwrap_or_else(|| panic!("{keys:?}"));
    assert_eq!(
        foreign.kind,
        EntryKind::Key {
            key: KeyKind::Foreign,
            columns: "parent_id".to_owned(),
            references: Some(Reference {
                schema: Some(my.database.clone()),
                table: "parent".to_owned(),
                columns: "id".to_owned(),
            }),
        }
    );
    assert_eq!(
        helper.schema(parts_in(my, "parent", Part::Triggers)).0,
        [SchemaEntry {
            name: "stamp".to_owned(),
            kind: EntryKind::Trigger {
                timing: "before insert".to_owned(),
            },
        }]
    );
    assert_eq!(helper.names(parts_in(my, INJECTION, Part::Columns)), ["y"]);
}

fn definitions_run_back(my: &Mysql) {
    schema_fixture(my);
    let user = my.user("querion", PASSWORD, "");
    if !my.is_mariadb() {
        my.admin(&format!("GRANT SHOW_ROUTINE ON *.* TO '{user}'@'%'"));
    }
    let (_home, mut helper) = session_as(my, &user);
    let objects = [
        Definable::Table("parent".to_owned()),
        Definable::Table(ODD.to_owned()),
        Definable::Table(INJECTION.to_owned()),
        Definable::View("codes".to_owned()),
        Definable::Routine {
            name: "twice".to_owned(),
            id: "FUNCTION".to_owned(),
        },
        Definable::Routine {
            name: "noop".to_owned(),
            id: "PROCEDURE".to_owned(),
        },
        Definable::Trigger {
            table: "parent".to_owned(),
            name: "stamp".to_owned(),
        },
    ];
    let read = |helper: &mut Helper| -> Vec<String> {
        objects
            .iter()
            .map(|object| {
                helper
                    .definition(SchemaRead::Definition {
                        schema: Some(my.database.clone()),
                        object: object.clone(),
                    })
                    .unwrap_or_else(|err| panic!("{err}"))
            })
            .collect()
    };
    let before = read(&mut helper);
    let index = helper.definition(SchemaRead::Definition {
        schema: Some(my.database.clone()),
        object: Definable::Index {
            table: ODD.to_owned(),
            name: "odd_prefix".to_owned(),
        },
    });
    assert_eq!(
        index.as_deref(),
        Ok(format!(
            "CREATE INDEX `odd_prefix` ON `{}`.`Odd ``N`` %ü` (`b`(5));\n",
            my.database
        )
        .as_str())
    );
    let db = &my.database;
    my.admin(&format!("DROP DATABASE {db}"));
    my.admin(&format!("CREATE DATABASE {db}"));
    for sql in &before {
        let body = sql
            .trim_start_matches("DELIMITER ;;\n")
            .trim_end_matches("DELIMITER ;\n")
            .trim_end()
            .trim_end_matches(';');
        my.admin(&format!("USE {db}; {body}"));
    }
    assert_eq!(read(&mut helper), before);
}

/// MySQL shows a routine's body only to its definer or a user with
/// `SHOW_ROUTINE`; to others `SHOW CREATE` gives `NULL`.
fn a_routine_body_not_shown_is_an_error(my: &Mysql) {
    schema_fixture(my);
    let (_home, mut helper) = session(my);
    let definition = |helper: &mut Helper, object: Definable| {
        helper.definition(SchemaRead::Definition {
            schema: Some(my.database.clone()),
            object,
        })
    };
    assert_eq!(
        definition(
            &mut helper,
            Definable::Routine {
                name: "twice".to_owned(),
                id: "FUNCTION".to_owned(),
            }
        ),
        Err("the server did not show the definition; it may not be allowed".to_owned())
    );
    let table = definition(&mut helper, Definable::Table("parent".to_owned()))
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(table.starts_with("CREATE TABLE `parent`"), "{table}");
}

fn completion_reads_every_table_with_its_columns_and_keys(my: &Mysql) {
    schema_fixture(my);
    let (_home, mut helper) = session(my);
    let db = my.database.clone();
    let catalog = helper.catalog(Some(&db), None);
    assert!(!catalog.truncated);
    let mut tables: Vec<String> = catalog
        .tables
        .iter()
        .map(|table| {
            let columns: Vec<&str> = table.columns.iter().map(|c| c.name.as_str()).collect();
            format!("{}: {}", table.name, columns.join(", "))
        })
        .collect();
    tables.sort();
    assert_eq!(
        tables,
        [
            format!("{ODD}: a, b, total, parent_id"),
            "codes: code".to_owned(),
            "parent: id, code".to_owned(),
            format!("{INJECTION}: y"),
        ]
    );
    let odd = catalog
        .tables
        .iter()
        .find(|table| table.name == ODD)
        .unwrap_or_else(|| panic!("no {ODD}"));
    assert!(odd.columns[0].primary && odd.columns[1].primary && !odd.columns[2].primary);
    assert_eq!(
        odd.foreign,
        [querion_db_protocol::ForeignKey {
            columns: vec!["parent_id".to_owned()],
            schema: Some(db.clone()),
            table: "parent".to_owned(),
            references: vec!["id".to_owned()],
        }]
    );
    assert!(catalog.tables.iter().any(|t| t.name == "codes" && t.view));
    let one = helper.catalog(Some(&db), Some("parent"));
    assert_eq!(one.tables.len(), 1);
    let names = helper.completion_names();
    assert_eq!(names.search_path, std::slice::from_ref(&db));
    let functions: Vec<&str> = names.functions.iter().map(|f| f.name.as_str()).collect();
    assert!(functions.contains(&"twice") && functions.contains(&"concat"));
    let reserved = |word: &str| {
        names
            .keywords
            .iter()
            .any(|k| k.reserved && k.word.eq_ignore_ascii_case(word))
    };
    assert!(reserved("select"));
    for table in &catalog.tables {
        let quote =
            |name: &str| querion_sql::quote_name(name, querion_sql::Dialect::Mysql, reserved(name));
        let columns: Vec<String> = table.columns.iter().map(|c| quote(&c.name)).collect();
        let sql = format!(
            "SELECT {} FROM {}.{}",
            columns.join(", "),
            quote(&db),
            quote(&table.name)
        );
        helper.select(&sql);
    }
}

mod mariadb {
    use super::*;

    #[test]
    fn completion_reads_every_table_with_its_columns_and_keys() {
        super::completion_reads_every_table_with_its_columns_and_keys(&Mysql::start());
    }

    #[test]
    fn the_schema_lists_objects_and_parts() {
        super::the_schema_lists_objects_and_parts(&Mysql::start());
    }

    #[test]
    fn definitions_run_back() {
        super::definitions_run_back(&Mysql::start());
    }

    #[test]
    fn a_write_is_seen_once_committed() {
        super::a_write_is_seen_once_committed(&Mysql::start());
    }

    #[test]
    fn a_statement_that_commits_ends_the_transaction() {
        super::a_statement_that_commits_ends_the_transaction(&Mysql::start());
    }

    #[test]
    fn auto_mode_commits_each_statement() {
        super::auto_mode_commits_each_statement(&Mysql::start());
    }

    #[test]
    fn a_closed_session_leaves_the_write_unwritten() {
        super::a_closed_session_leaves_the_write_unwritten(&Mysql::start());
    }

    #[test]
    fn the_session_is_read_only_and_utf8mb4() {
        super::the_session_is_read_only_and_utf8mb4(&Mysql::start());
    }

    #[test]
    fn queries_page_as_the_rows_are_read() {
        super::queries_page_as_the_rows_are_read(&Mysql::start());
    }

    #[test]
    fn a_new_statement_stops_the_result_being_read() {
        super::a_new_statement_stops_the_result_being_read(&Mysql::start());
    }

    #[test]
    fn a_stop_after_the_last_row_hits_nothing() {
        super::a_stop_after_the_last_row_hits_nothing(&Mysql::start());
    }

    #[test]
    fn a_sleeping_statement_is_cancelled() {
        super::a_sleeping_statement_is_cancelled(&Mysql::start());
    }

    #[test]
    fn writes_and_ways_out_are_refused() {
        super::writes_and_ways_out_are_refused(&Mysql::start());
    }

    #[test]
    fn errors_leave_the_session_usable() {
        super::errors_leave_the_session_usable(&Mysql::start());
    }

    #[test]
    fn a_killed_connection_is_lost_then_connected_again() {
        super::a_killed_connection_is_lost_then_connected_again(&Mysql::start());
    }

    #[test]
    fn a_result_left_unread_too_long_loses_the_connection() {
        super::a_result_left_unread_too_long_loses_the_connection(&Mysql::start());
    }

    #[test]
    fn the_option_file_is_used_without_asking() {
        super::the_option_file_is_used_without_asking(&Mysql::start());
    }

    #[test]
    fn a_native_password_is_asked_for_and_a_wrong_one_again() {
        let my = Mysql::with(&tls_setup().1);
        super::a_password_is_asked_for_and_a_wrong_one_again(&my, "mysql_native_password");
    }

    #[test]
    fn an_ed25519_password_logs_in() {
        let my = Mysql::with(&tls_setup().1);
        super::a_password_is_asked_for_and_a_wrong_one_again(&my, "ed25519");
    }

    /// The certificates, which live as long as the directory, and the
    /// setup of a server with them.
    fn tls_setup() -> ((TestDir, [PathBuf; 5]), MysqlSetup) {
        let files = TestDir::new();
        let made = certificates(files.path(), "cert");
        let setup = MysqlSetup {
            tls: Some((made[1].clone(), made[2].clone(), made[0].clone())),
        };
        ((files, made), setup)
    }

    fn bytes(cell: &Cell) -> Vec<u8> {
        match cell {
            Cell::Null => b"NULL".to_vec(),
            Cell::Text { text, full: None } => text.as_bytes().to_vec(),
            Cell::Bytes { head, full: None } => head.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn every_type_reads_as_the_client_prints_it() {
        let my = Mysql::start();
        my.admin(
            "CREATE TABLE querion.types (\
             a TINYINT, b SMALLINT UNSIGNED, c MEDIUMINT, d INT, e BIGINT UNSIGNED, \
             f DECIMAL(10,3), g FLOAT, h DOUBLE, i BIT(8), j DATE, k DATETIME(3), \
             l TIMESTAMP NULL, m TIME, n YEAR, o CHAR(3), p VARCHAR(10) COLLATE utf8mb4_bin, \
             q BINARY(4), r VARBINARY(4), s TINYTEXT, t TEXT, u BLOB, v ENUM('a', 'b'), \
             w SET('x', 'y'), x JSON, y DATE, z POINT, aa VARCHAR(5))",
        );
        my.admin(
            "INSERT INTO querion.types VALUES (-1, 65535, -8388608, 2147483647, \
             18446744073709551615, 12.340, 1.5, 2.25, b'10101010', '2024-01-02', \
             '2024-01-02 03:04:05.5', '2024-01-02 03:04:05', '-838:59:59', 2024, 'ab', \
             'Größe', x'deadbeef', x'00ff', 'tiny', 'text', x'cafe', 'b', 'x,y', \
             '{\"a\": [1, 2]}', '0000-00-00', POINT(1, 2), NULL)",
        );
        let (_home, mut helper) = session(&my);
        let (columns, rows) = helper.select("SELECT * FROM types");
        let printed = my.client("SELECT * FROM types");
        let expected: Vec<Vec<u8>> = printed
            .strip_suffix(b"\n")
            .unwrap_or_else(|| panic!("{printed:?}"))
            .split(|&byte| byte == b'\t')
            .map(<[u8]>::to_vec)
            .collect();
        let got: Vec<Vec<u8>> = rows[0].iter().map(bytes).collect();
        assert_eq!(got, expected);
        let types: Vec<(&str, Class)> = columns
            .iter()
            .map(|column| (column.type_name.as_str(), column.class))
            .collect();
        for expected in [
            ("tinyint", Class::Number),
            ("smallint unsigned", Class::Number),
            ("bigint unsigned", Class::Number),
            ("decimal", Class::Number),
            ("bit", Class::Binary),
            ("datetime", Class::Time),
            ("time", Class::Time),
            ("char", Class::Text),
            ("varchar", Class::Text),
            ("binary", Class::Binary),
            ("varbinary", Class::Binary),
            ("text", Class::Text),
            ("blob", Class::Binary),
            ("enum", Class::Text),
            ("set", Class::Text),
            ("geometry", Class::Binary),
        ] {
            assert!(types.contains(&expected), "{expected:?} in {types:?}");
        }
        assert_eq!(
            columns[0].origin,
            Some(Origin {
                schema: "querion".to_owned(),
                table: "types".to_owned(),
                column: "a".to_owned(),
                key: false,
                key_size: 0,
            })
        );
        let (columns, _) = helper.select("SELECT a + 1 AS next FROM types");
        assert_eq!(columns[0].origin, None);
        my.admin("CREATE TABLE querion.keyed (id INT PRIMARY KEY, name TEXT)");
        let (columns, _) = helper.select("SELECT id, name FROM keyed");
        let keys: Vec<bool> = columns
            .iter()
            .map(|column| column.origin.as_ref().is_some_and(|origin| origin.key))
            .collect();
        assert_eq!(keys, [true, false]);
    }

    #[test]
    fn a_procedure_that_commits_closes_the_session() {
        let my = Mysql::start();
        my.admin("CREATE PROCEDURE querion.finish() BEGIN COMMIT; END");
        let (_home, mut helper) = session(&my);
        let left = "the statement left its read-only transaction; the connection was closed";
        let run = helper.execute("CALL finish()");
        assert_eq!(helper.failed(Of::Run(run)).message, left);
        assert_eq!(
            helper.next(),
            FromHelper::SessionClosed {
                session: SESSION,
                reason: left.to_owned(),
            }
        );
    }

    #[test]
    fn tls_is_verified_against_the_ca_and_the_name() {
        let ((_files, made), setup) = tls_setup();
        let my = Mysql::with(&setup);
        let user = my.user("shop", PASSWORD, "");
        let home = TestDir::new();
        let ca = Some(FilePath(made[0].clone()));
        let verify = |host: &str, ca: Option<FilePath>| Server {
            tls: Some(TlsMode::Verify),
            ca,
            ..my.tcp(host, &user)
        };
        let mut helper = helper_in(home.path());
        helper.open_target(SESSION, Target::Mysql(verify("localhost", ca.clone())));
        answer(&mut helper, PASSWORD);
        match helper.next() {
            FromHelper::Opened { server, .. } => assert!(server.ends_with(", TLS"), "{server}"),
            other => panic!("{other:?}"),
        }
        let (_, rows) = helper.select("SHOW SESSION STATUS LIKE 'Ssl_version'");
        assert!(matches!(&rows[0][1], Cell::Text { text, .. } if text.starts_with("TLS")));
        for server in [verify("127.0.0.1", ca), verify("localhost", None)] {
            let mut helper = helper_in(home.path());
            helper.open_target(SESSION, Target::Mysql(server));
            let message = helper.failed(Of::Session(SESSION)).message;
            assert!(message.to_lowercase().contains("certificate"), "{message}");
        }
        let mut helper = helper_in(home.path());
        let require = Server {
            tls: Some(TlsMode::Require),
            ..my.tcp("127.0.0.1", &user)
        };
        helper.open_target(SESSION, Target::Mysql(require));
        answer(&mut helper, PASSWORD);
        assert_eq!(
            helper.next(),
            FromHelper::Notice {
                session: SESSION,
                text: "the server's certificate is not checked".to_owned(),
            }
        );
        match helper.next() {
            FromHelper::Opened { server, .. } => assert!(server.ends_with(", TLS"), "{server}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_client_certificate_logs_in() {
        let ((_files, made), setup) = tls_setup();
        let my = Mysql::with(&setup);
        my.admin("CREATE USER 'cert'@'%' REQUIRE SUBJECT '/CN=cert'");
        my.admin("GRANT ALL ON querion.* TO 'cert'@'%'");
        let home = TestDir::new();
        let mut helper = helper_in(home.path());
        let server = Server {
            tls: Some(TlsMode::Verify),
            ca: Some(FilePath(made[0].clone())),
            client: Some(ClientCertificate {
                cert: FilePath(made[3].clone()),
                key: FilePath(made[4].clone()),
            }),
            ..my.tcp("localhost", "cert")
        };
        let greeting = opened(&mut helper, server);
        assert!(greeting.ends_with(", TLS"), "{greeting}");
        let (_, rows) = helper.select("SELECT CURRENT_USER()");
        assert_eq!(rows, [[text("cert@%")]]);
    }

    #[test]
    fn a_server_without_tls_under_each_mode() {
        let my = Mysql::start();
        my.admin("CREATE USER 'plain'@'%'");
        let home = TestDir::new();
        for (mode, opens) in [
            (Some(TlsMode::Off), true),
            (Some(TlsMode::Prefer), true),
            (None, true),
            (Some(TlsMode::Require), false),
            (Some(TlsMode::Verify), false),
        ] {
            let mut helper = helper_in(home.path());
            let server = Server {
                tls: mode,
                database: None,
                ..my.tcp("127.0.0.1", "plain")
            };
            helper.open_target(SESSION, Target::Mysql(server));
            match helper.next() {
                FromHelper::Opened { server, .. } if opens => {
                    assert!(!server.ends_with("TLS"), "{mode:?}: {server}");
                }
                FromHelper::Failed { of, .. } if !opens => assert_eq!(of, Of::Session(SESSION)),
                other => panic!("{mode:?}: {other:?}"),
            }
        }
    }
}

/// Against the MySQL of `make test-mysql`.
mod mysql84 {
    use super::*;

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn completion_reads_every_table_with_its_columns_and_keys() {
        super::completion_reads_every_table_with_its_columns_and_keys(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn the_schema_lists_objects_and_parts() {
        super::the_schema_lists_objects_and_parts(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn definitions_run_back() {
        super::definitions_run_back(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_routine_body_not_shown_is_an_error() {
        super::a_routine_body_not_shown_is_an_error(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_write_is_seen_once_committed() {
        super::a_write_is_seen_once_committed(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_statement_that_commits_ends_the_transaction() {
        super::a_statement_that_commits_ends_the_transaction(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn auto_mode_commits_each_statement() {
        super::auto_mode_commits_each_statement(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_closed_session_leaves_the_write_unwritten() {
        super::a_closed_session_leaves_the_write_unwritten(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn the_session_is_read_only_and_utf8mb4() {
        super::the_session_is_read_only_and_utf8mb4(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn queries_page_as_the_rows_are_read() {
        super::queries_page_as_the_rows_are_read(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_new_statement_stops_the_result_being_read() {
        super::a_new_statement_stops_the_result_being_read(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_stop_after_the_last_row_hits_nothing() {
        super::a_stop_after_the_last_row_hits_nothing(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_sleeping_statement_is_cancelled() {
        super::a_sleeping_statement_is_cancelled(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn writes_and_ways_out_are_refused() {
        super::writes_and_ways_out_are_refused(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn errors_leave_the_session_usable() {
        super::errors_leave_the_session_usable(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_killed_connection_is_lost_then_connected_again() {
        super::a_killed_connection_is_lost_then_connected_again(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_result_left_unread_too_long_loses_the_connection() {
        super::a_result_left_unread_too_long_loses_the_connection(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_caching_sha2_password_is_asked_for_and_a_wrong_one_again() {
        super::a_password_is_asked_for_and_a_wrong_one_again(
            &Mysql::remote(),
            "caching_sha2_password",
        );
    }

    /// Full authentication sends the password: in clear over TLS, else
    /// encrypted by the server's RSA key; after it the server has it
    /// cached, and a hash is enough.
    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn caching_sha2_with_and_without_tls_full_and_cached() {
        let my = Mysql::remote();
        let user = my.user("sha2", PASSWORD, "caching_sha2_password");
        let home = TestDir::new();
        for tls in [
            TlsMode::Off,
            TlsMode::Off,
            TlsMode::Require,
            TlsMode::Require,
        ] {
            my.admin("FLUSH PRIVILEGES");
            for _ in 0..2 {
                let mut helper = helper_in(home.path());
                let server = Server {
                    tls: Some(tls),
                    ..my.tcp(&my.host, &user)
                };
                helper.open_target(SESSION, Target::Mysql(server));
                answer(&mut helper, PASSWORD);
                loop {
                    match helper.next() {
                        FromHelper::Opened { server, .. } => {
                            assert_eq!(server.ends_with(", TLS"), tls != TlsMode::Off, "{server}");
                            break;
                        }
                        FromHelper::Notice { .. } => {}
                        other => panic!("{tls:?}: {other:?}"),
                    }
                }
                let (_, rows) = helper.select("SELECT CURRENT_USER()");
                assert_eq!(rows, [[text(&format!("{user}@%"))]]);
                if tls == TlsMode::Off {
                    // Over TLS the server takes the capabilities of the
                    // driver's TLS request, which has no attributes.
                    let (_, rows) = helper.select(
                        "SELECT ATTR_VALUE FROM performance_schema.session_account_connect_attrs \
                         WHERE PROCESSLIST_ID = CONNECTION_ID() AND ATTR_NAME = 'program_name'",
                    );
                    assert_eq!(rows, [[text("querion")]]);
                }
            }
        }
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn the_option_file_is_used_without_asking() {
        super::the_option_file_is_used_without_asking(&Mysql::remote());
    }
}
