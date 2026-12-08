use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use querion_db_protocol::{
    Access, Answer, AskId, Cell, Class, ClientCertificate, Commit, Definable, EntryKind, FilePath,
    FromHelper, KeyKind, Objects, Of, Origin, PAGE_ROWS, Part, Reference, RunId, SchemaEntry,
    SchemaRead, Server, SessionId, Target, TlsMode, ToHelper, Transaction,
};

use crate::common::{Helper, SESSION, TestDir, text};
use crate::server::{Postgres, SUPERUSER, Setup, certificates};

const PASSWORD: &str = "s3cret";

/// A helper whose home is `home`, so that no password file of the
/// machine is read.
pub(crate) fn helper_in(home: &Path) -> Helper {
    Helper::with(|command| {
        command.env("HOME", home).env_remove("PGPASSFILE");
    })
}

/// The server's greeting once `server` opened as `SESSION`.
fn opened(helper: &mut Helper, server: Server) -> String {
    helper.open_target(SESSION, Target::Postgres(server));
    match helper.next() {
        FromHelper::Opened { session, server } => {
            assert_eq!(session, SESSION);
            server
        }
        other => panic!("{other:?}"),
    }
}

/// A server, a helper and a session open as the superuser on the socket.
pub(crate) fn session() -> (Postgres, TestDir, Helper) {
    let postgres = Postgres::start();
    let home = TestDir::new();
    let mut helper = helper_in(home.path());
    let greeting = opened(&mut helper, postgres.server(SUPERUSER));
    assert!(greeting.starts_with("PostgreSQL 1"), "{greeting}");
    assert!(!greeting.ends_with("TLS"), "{greeting}");
    (postgres, home, helper)
}

fn values(rows: &[Vec<Cell>]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|cell| match cell {
                    Cell::Null => "NULL".to_owned(),
                    Cell::Text { text, full: None } => text.clone(),
                    other => panic!("{other:?}"),
                })
                .collect()
        })
        .collect()
}

fn psql_values(output: &str) -> Vec<Vec<String>> {
    output
        .lines()
        .map(|line| line.split('\u{1f}').map(str::to_owned).collect())
        .collect()
}

fn error(helper: &mut Helper, sql: &str) -> String {
    let run = helper.execute(sql);
    helper.failed(Of::Run(run)).message
}

const SETUP: &str = "CREATE TYPE mood AS ENUM ('sad', 'ok');\
    CREATE DOMAIN positive AS integer CHECK (VALUE > 0);\
    CREATE TYPE pair AS (a integer, b text);\
    CREATE TABLE t (id integer PRIMARY KEY, name varchar(10), m mood, p positive);\
    INSERT INTO t VALUES (1, 'one', 'ok', 5), (2, NULL, 'sad', 7);\
    CREATE PROCEDURE finish() LANGUAGE plpgsql AS $$ BEGIN COMMIT; END $$;";

const VALUES: &str = "SELECT 1::int2, 2::int4, 3::int8, 1.5::float4, 2.25::float8, \
    12.340::numeric, '1.5'::money, true, false, 'x'::text, 'ab'::varchar(5), 'a'::char(3), \
    'n'::name, '2024-01-02'::date, '03:04:05'::time, '03:04:05+02'::timetz, \
    '2024-01-02 03:04:05.5'::timestamp, '2024-01-02 03:04:05+00'::timestamptz, \
    '1 day 02:03:04'::interval, '\\xdeadbeef'::bytea, '{\"a\": [1, 2]}'::json, \
    '{\"a\": [1, 2]}'::jsonb, 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'::uuid, \
    '192.168.0.1/24'::inet, '10.0.0.0/8'::cidr, '08:00:2b:01:02:03'::macaddr, \
    B'101'::bit(3), '(1,2)'::point, '[1,5)'::int4range, 'a & b'::tsquery, 'a b'::tsvector, \
    '<x>y</x>'::xml, ARRAY[1, 2, NULL], ARRAY['a b', 'c\"d', ''], ARRAY[[1, 2], [3, 4]], \
    ROW(1, 'x y')::pair, 'ok'::mood, 5::positive, NULL::text, 'pg_class'::regclass, \
    42::oid, 'NaN'::float8, '-infinity'::timestamp, E'tab\\there'";

#[test]
fn every_type_reads_as_psql_prints_it() {
    let (postgres, _home, mut helper) = session();
    postgres.psql(SETUP);
    let (columns, rows) = helper.select(VALUES);
    assert_eq!(values(&rows), psql_values(&postgres.psql(VALUES)));
    let types: Vec<(&str, Class)> = columns
        .iter()
        .map(|column| (column.type_name.as_str(), column.class))
        .collect();
    for expected in [
        ("smallint", Class::Number),
        ("numeric", Class::Number),
        ("money", Class::Number),
        ("boolean", Class::Bool),
        ("character varying(5)", Class::Text),
        ("character(3)", Class::Text),
        ("timestamp with time zone", Class::Time),
        ("bytea", Class::Binary),
        ("jsonb", Class::Json),
        ("integer[]", Class::Other),
        ("pair", Class::Other),
        ("mood", Class::Text),
    ] {
        assert!(types.contains(&expected), "{expected:?} in {types:?}");
    }
}

#[test]
fn columns_of_a_table_name_it() {
    let (postgres, _home, mut helper) = session();
    postgres.psql(SETUP);
    let (columns, rows) = helper.select("SELECT id, name, id + 1 AS next FROM t ORDER BY id");
    let origin = |column: &str| {
        Some(Origin {
            schema: "public".to_owned(),
            table: "t".to_owned(),
            column: column.to_owned(),
            key: column == "id",
            key_size: 1,
        })
    };
    let described: Vec<_> = columns
        .iter()
        .map(|column| {
            (
                column.name.as_str(),
                column.type_name.as_str(),
                column.origin.clone(),
            )
        })
        .collect();
    assert_eq!(
        described,
        [
            ("id", "integer", origin("id")),
            ("name", "character varying(10)", origin("name")),
            ("next", "integer", None),
        ]
    );
    assert_eq!(
        rows,
        [
            vec![text("1"), text("one"), text("2")],
            vec![text("2"), Cell::Null, text("3")],
        ]
    );
}

#[test]
fn the_session_names_itself_and_is_read_only() {
    let (_postgres, _home, mut helper) = session();
    let (_, rows) = helper.select(
        "SELECT current_setting('application_name'), \
         current_setting('default_transaction_read_only'), \
         current_setting('transaction_read_only')",
    );
    assert_eq!(rows, [[text("querion"), text("on"), text("on")]]);
}

#[test]
fn queries_page_through_a_cursor() {
    let (_postgres, _home, mut helper) = session();
    let run = helper.execute("SELECT i FROM generate_series(1, 450) AS i");
    assert_eq!(helper.columns(run).len(), 1);
    let mut read = Vec::new();
    loop {
        let (rows, more) = helper.rows(run);
        read.push(rows.len());
        if !more {
            break;
        }
        helper.send(&ToHelper::More { run });
    }
    assert_eq!(read, [PAGE_ROWS, PAGE_ROWS, 450 - 2 * PAGE_ROWS]);
    assert_eq!(helper.done(run), None);
    let (_, rows) = helper.select("SELECT name FROM pg_cursors");
    assert_eq!(
        rows,
        [[text("querion cursor")]],
        "only the one of this query"
    );
}

#[test]
fn a_new_statement_closes_the_result_being_read() {
    let (_postgres, _home, mut helper) = session();
    let run = helper.execute("SELECT i FROM generate_series(1, 450) AS i");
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
}

#[test]
fn other_statements_run_directly() {
    let (postgres, _home, mut helper) = session();
    postgres.psql(SETUP);
    let (columns, rows) = helper.select("SHOW application_name");
    assert_eq!(columns[0].name, "application_name");
    assert_eq!(rows, [[text("querion")]]);
    let (_, rows) = helper.select("EXPLAIN (COSTS OFF) SELECT * FROM t");
    assert_eq!(rows, [[text("Seq Scan on t")]]);
    let run = helper.execute("SET search_path = pg_catalog, public");
    assert_eq!(helper.done(run), None);
    let (_, rows) = helper.select("SHOW search_path");
    assert_eq!(rows, [[text("pg_catalog, public")]], "kept for the session");
}

#[test]
fn writes_are_refused() {
    let (postgres, _home, mut helper) = session();
    postgres.psql(SETUP);
    let read_only = |what: &str| format!("cannot execute {what} in a read-only transaction");
    for (sql, message) in [
        ("INSERT INTO t VALUES (3)", read_only("INSERT")),
        ("UPDATE t SET name = 'x' RETURNING id", read_only("UPDATE")),
        (
            "WITH gone AS (DELETE FROM t RETURNING id) SELECT * FROM gone",
            read_only("SELECT"),
        ),
        ("CREATE TABLE u (x int)", read_only("CREATE TABLE")),
        (
            "SET transaction_read_only = off",
            "transaction read-write mode must be set before any query".to_owned(),
        ),
        (
            "SELECT set_config('transaction_read_only', 'off', true)",
            "transaction read-write mode must be set before any query".to_owned(),
        ),
        (
            "VACUUM t",
            "VACUUM cannot run inside a transaction block".to_owned(),
        ),
        (
            "CALL finish()",
            "invalid transaction termination".to_owned(),
        ),
        (
            "DO $$ BEGIN COMMIT; END $$",
            "invalid transaction termination".to_owned(),
        ),
        (
            "SELECT 1; SELECT 2",
            "cannot insert multiple commands into a prepared statement".to_owned(),
        ),
    ] {
        assert_eq!(error(&mut helper, sql), message, "{sql}");
    }
    for sql in [
        "COMMIT",
        "begin",
        "ROLLBACK",
        "START TRANSACTION",
        "SAVEPOINT a",
    ] {
        assert_eq!(
            error(&mut helper, sql),
            "transaction control is not available on a read-only connection",
            "{sql}"
        );
    }
    assert_eq!(
        error(&mut helper, "COPY t TO STDOUT"),
        "COPY is not available"
    );
    assert_eq!(
        error(&mut helper, "DISCARD ALL"),
        "not available: it would deallocate the connection's own statements too"
    );
    let run = helper.execute("RESET ALL");
    assert_eq!(helper.done(run), None);
    assert_eq!(
        error(&mut helper, "INSERT INTO t VALUES (3)"),
        read_only("INSERT")
    );
    assert_eq!(postgres.psql("SELECT count(*) FROM t"), "2\n");
}

#[test]
fn errors_have_their_place_and_leave_the_session_usable() {
    let (_postgres, _home, mut helper) = session();
    let run = helper.execute("SELECT 1 +");
    let failed = helper.failed(Of::Run(run));
    assert_eq!(failed.message, "syntax error at end of input");
    assert_eq!(failed.code.as_deref(), Some("42601"));
    assert_eq!(failed.position, Some(10));
    let run = helper.execute("SELECT 1/0");
    assert_eq!(helper.failed(Of::Run(run)).message, "division by zero");
    let (_, rows) = helper.select("SELECT 2");
    assert_eq!(rows, [[text("2")]]);
}

#[test]
fn notices_are_passed_on() {
    let (_postgres, _home, mut helper) = session();
    let run = helper.execute("DO $$ BEGIN RAISE NOTICE 'hello %', 1; END $$");
    assert_eq!(
        helper.next(),
        FromHelper::Notice {
            session: SESSION,
            text: "NOTICE: hello 1".to_owned(),
        }
    );
    assert_eq!(helper.done(run), None);
}

#[test]
fn a_sleeping_statement_is_cancelled() {
    let (_postgres, _home, mut helper) = session();
    let started = Instant::now();
    let run = helper.execute("SELECT pg_sleep(60)");
    std::thread::sleep(Duration::from_millis(300));
    helper.send(&ToHelper::Cancel { run });
    assert_eq!(helper.next(), FromHelper::Cancelled { run });
    assert!(started.elapsed() < Duration::from_secs(20));
    let (_, rows) = helper.select("SELECT 3");
    assert_eq!(rows, [[text("3")]]);
}

#[test]
fn a_killed_server_connection_is_lost_then_connected_again() {
    let (postgres, _home, mut helper) = session();
    let run = helper.execute("SELECT i FROM generate_series(1, 450) AS i");
    helper.columns(run);
    assert!(helper.rows(run).1);
    postgres.psql(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
         WHERE application_name = 'querion'",
    );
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
            FromHelper::Notice { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    let next = helper.execute("SELECT 4");
    assert_eq!(helper.next(), FromHelper::Connecting { session: SESSION });
    match helper.next() {
        FromHelper::Opened { session, .. } => assert_eq!(session, SESSION),
        other => panic!("{other:?}"),
    }
    helper.columns(next);
    assert_eq!(helper.rows(next), (vec![vec![text("4")]], false));
}

fn with_password() -> (Postgres, TestDir) {
    let postgres = Postgres::start();
    postgres.psql(&format!(
        "SET password_encryption = 'scram-sha-256'; \
         CREATE ROLE shop LOGIN PASSWORD '{PASSWORD}'"
    ));
    (postgres, TestDir::new())
}

/// Answers the question for the password of `SESSION`.
fn answer(helper: &mut Helper, password: &str) -> AskId {
    let ask = match helper.next() {
        FromHelper::Secret { ask, session, .. } => {
            assert_eq!(session, SESSION);
            ask
        }
        other => panic!("{other:?}"),
    };
    helper.send(&ToHelper::Answer {
        ask,
        answer: Some(Answer::new(zeroize::Zeroizing::new(
            password.as_bytes().to_vec(),
        ))),
    });
    ask
}

#[test]
fn a_scram_password_is_asked_for_and_a_wrong_one_again() {
    let (postgres, home) = with_password();
    let mut helper = helper_in(home.path());
    helper.open_target(SESSION, Target::Postgres(postgres.tcp("127.0.0.1", "shop")));
    answer(&mut helper, "wrong");
    answer(&mut helper, PASSWORD);
    match helper.next() {
        FromHelper::Opened { server, .. } => assert!(server.starts_with("PostgreSQL"), "{server}"),
        other => panic!("{other:?}"),
    }
    let (_, rows) = helper.select("SELECT current_user");
    assert_eq!(rows, [[text("shop")]]);
}

#[test]
fn refusing_to_answer_does_not_open() {
    let (postgres, home) = with_password();
    let mut helper = helper_in(home.path());
    helper.open_target(SESSION, Target::Postgres(postgres.tcp("127.0.0.1", "shop")));
    let ask = match helper.next() {
        FromHelper::Secret { ask, .. } => ask,
        other => panic!("{other:?}"),
    };
    helper.send(&ToHelper::Answer { ask, answer: None });
    helper.failed(Of::Session(SESSION));
}

#[test]
fn the_password_file_is_used_without_asking() {
    let (postgres, home) = with_password();
    let pgpass = home.path().join(".pgpass");
    fs::write(
        &pgpass,
        format!("127.0.0.1:{}:*:shop:{PASSWORD}\n", postgres.port),
    )
    .unwrap_or_else(|err| panic!("{err}"));
    fs::set_permissions(&pgpass, fs::Permissions::from_mode(0o600))
        .unwrap_or_else(|err| panic!("{err}"));
    let mut helper = helper_in(home.path());
    let greeting = opened(&mut helper, postgres.tcp("127.0.0.1", "shop"));
    assert!(greeting.starts_with("PostgreSQL"), "{greeting}");
}

fn tls_server(hba: &str) -> (Postgres, TestDir, [std::path::PathBuf; 5]) {
    let files = TestDir::new();
    let made = certificates(files.path(), "shop");
    let setup = Setup {
        hba: hba.to_owned(),
        tls: Some((made[1].clone(), made[2].clone(), made[0].clone())),
    };
    let postgres = Postgres::with(&setup);
    postgres.psql(&format!("CREATE ROLE shop LOGIN PASSWORD '{PASSWORD}'"));
    (postgres, files, made)
}

const HOST_TRUST: &str = "local all all trust\nhost all all 127.0.0.1/32 trust\n";

#[test]
fn tls_is_verified_against_the_ca_and_the_name() {
    let (postgres, home, made) = tls_server(HOST_TRUST);
    let ca = Some(FilePath(made[0].clone()));
    let verify = |host: &str, ca: Option<FilePath>| Server {
        tls: Some(TlsMode::Verify),
        ca,
        ..postgres.tcp(host, "shop")
    };
    let mut helper = helper_in(home.path());
    let greeting = opened(&mut helper, verify("localhost", ca.clone()));
    assert!(greeting.ends_with(", TLS"), "{greeting}");
    let (_, rows) = helper.select("SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()");
    assert_eq!(rows, [[text("t")]]);

    for server in [verify("127.0.0.1", ca), verify("localhost", None)] {
        let mut helper = helper_in(home.path());
        helper.open_target(SESSION, Target::Postgres(server));
        let message = helper.failed(Of::Session(SESSION)).message;
        assert!(message.contains("certificate"), "{message}");
    }

    let mut helper = helper_in(home.path());
    let require = Server {
        tls: Some(TlsMode::Require),
        ..postgres.tcp("127.0.0.1", "shop")
    };
    helper.open_target(SESSION, Target::Postgres(require));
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
    let (postgres, home, made) =
        tls_server("local all all trust\nhostssl all all 127.0.0.1/32 cert\n");
    let mut helper = helper_in(home.path());
    let server = Server {
        tls: Some(TlsMode::Verify),
        ca: Some(FilePath(made[0].clone())),
        client: Some(ClientCertificate {
            cert: FilePath(made[3].clone()),
            key: FilePath(made[4].clone()),
        }),
        ..postgres.tcp("localhost", "shop")
    };
    let greeting = opened(&mut helper, server);
    assert!(greeting.ends_with(", TLS"), "{greeting}");
    let (_, rows) = helper.select("SELECT current_user");
    assert_eq!(rows, [[text("shop")]]);
}

#[test]
fn a_server_without_tls_under_each_mode() {
    let postgres = Postgres::with(&Setup {
        hba: HOST_TRUST.to_owned(),
        tls: None,
    });
    postgres.psql("CREATE ROLE shop LOGIN");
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
            ..postgres.tcp("127.0.0.1", "shop")
        };
        helper.open_target(SESSION, Target::Postgres(server));
        match helper.next() {
            FromHelper::Opened { server, .. } if opens => {
                assert!(!server.ends_with("TLS"), "{mode:?}: {server}");
            }
            FromHelper::Failed { of, .. } if !opens => assert_eq!(of, Of::Session(SESSION)),
            other => panic!("{mode:?}: {other:?}"),
        }
    }
}

#[test]
fn two_sessions_run_apart() {
    let (postgres, _home, mut helper) = session();
    let other = SessionId(2);
    helper.open_target(other, Target::Postgres(postgres.server(SUPERUSER)));
    match helper.next() {
        FromHelper::Opened { session, .. } => assert_eq!(session, other),
        bad => panic!("{bad:?}"),
    }
    let slow = helper.execute("SELECT pg_sleep(1), 'slow'");
    let fast = helper.execute_in(other, "SELECT 'fast'");
    let mut order: Vec<RunId> = Vec::new();
    while order.len() < 2 {
        if let FromHelper::Done { run, .. } = helper.next() {
            order.push(run);
        }
    }
    assert_eq!(order, [fast, slow]);
}

const OUTSIDE: &str = "use database_commit_mode to run it outside a transaction";

/// A server with an empty table `w`, a helper and a read-write session in
/// `commit` mode.
fn writing(commit: Commit) -> (Postgres, TestDir, Helper) {
    let postgres = Postgres::start();
    postgres.psql("CREATE TABLE w (x integer)");
    let home = TestDir::new();
    let mut helper = helper_in(home.path());
    let access = Access {
        read_only: false,
        commit,
    };
    let target = Target::Postgres(postgres.server(SUPERUSER));
    helper.open_with(SESSION, target, access);
    assert!(matches!(helper.next(), FromHelper::Opened { .. }));
    (postgres, home, helper)
}

fn count(postgres: &Postgres) -> String {
    postgres.psql("SELECT count(*) FROM w")
}

/// Waits until no connection of Querion's is left.
fn gone(postgres: &Postgres) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while postgres.psql("SELECT count(*) FROM pg_stat_activity WHERE application_name = 'querion'")
        != "0\n"
    {
        assert!(Instant::now() < deadline, "the connection stays");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_write_is_seen_once_committed() {
    let (postgres, _home, mut helper) = writing(Commit::Manual);
    let (_, rows) = {
        let run = helper.execute("SHOW transaction_read_only");
        assert_eq!(helper.state().0, Transaction::Open);
        let columns = helper.columns(run);
        let (rows, _) = helper.rows(run);
        helper.done(run);
        (columns, rows)
    };
    assert_eq!(rows, [[text("off")]]);
    let run = helper.execute("INSERT INTO w VALUES (1), (2)");
    assert_eq!(helper.done(run), Some(2));
    let run = helper.execute("UPDATE w SET x = 3 WHERE x = 2");
    assert_eq!(helper.done(run), Some(1));
    assert_eq!(count(&postgres), "0\n");
    assert_eq!(helper.change("COMMIT", Transaction::Idle), None);
    assert_eq!(count(&postgres), "2\n");
}

#[test]
fn a_failed_transaction_takes_only_a_rollback() {
    let (postgres, _home, mut helper) = writing(Commit::Manual);
    helper.change("INSERT INTO w VALUES (1)", Transaction::Open);
    let run = helper.execute("SELECT 1/0");
    assert_eq!(helper.state().0, Transaction::Failed);
    assert_eq!(helper.failed(Of::Run(run)).message, "division by zero");
    let run = helper.execute("SELECT 1");
    assert_eq!(
        helper.failed(Of::Run(run)).message,
        "current transaction is aborted, commands ignored until end of transaction block"
    );
    helper.change("ROLLBACK", Transaction::Idle);
    assert_eq!(count(&postgres), "0\n");
}

#[test]
fn a_statement_that_fails_leaves_no_transaction_begun_for_it() {
    let (postgres, _home, mut helper) = writing(Commit::Manual);
    let run = helper.execute("SELECT 1/0");
    assert_eq!(helper.failed(Of::Run(run)).message, "division by zero");
    let run = helper.execute("VACUUM w");
    let error = helper.failed(Of::Run(run));
    assert_eq!(
        error.message,
        "VACUUM cannot run inside a transaction block"
    );
    assert_eq!(error.hint.as_deref(), Some(OUTSIDE));
    helper.set_commit(Commit::Auto);
    assert_eq!(helper.state(), (Transaction::Idle, Commit::Auto));
    let run = helper.execute("VACUUM w");
    assert_eq!(helper.done(run), None);
    let idle =
        postgres.psql("SELECT state FROM pg_stat_activity WHERE application_name = 'querion'");
    assert_eq!(idle, "idle\n");
}

#[test]
fn queries_in_a_transaction_close_their_cursor() {
    let (_postgres, _home, mut helper) = writing(Commit::Manual);
    let run = helper.execute("SELECT i FROM generate_series(1, 450) AS i");
    assert_eq!(helper.state().0, Transaction::Open);
    helper.columns(run);
    assert!(helper.rows(run).1);
    let next = helper.execute("SELECT name FROM pg_cursors");
    assert!(matches!(helper.next(), FromHelper::RunClosed { .. }));
    helper.columns(next);
    assert_eq!(
        helper.rows(next),
        (vec![vec![text("querion cursor")]], false)
    );
    assert_eq!(helper.done(next), None);
    let (_, rows) = helper.select("SELECT count(*) FROM pg_cursors");
    assert_eq!(rows, [[text("1")]], "only the one of this query");
    let run = helper.execute("INSERT INTO w VALUES (1) RETURNING x");
    helper.columns(run);
    helper.rows(run);
    assert_eq!(helper.done(run), Some(1));
}

#[test]
fn auto_mode_commits_each_statement() {
    let (postgres, _home, mut helper) = writing(Commit::Auto);
    let run = helper.execute("INSERT INTO w VALUES (1)");
    assert_eq!(helper.done(run), Some(1));
    assert_eq!(count(&postgres), "1\n");
    let run = helper.execute("SELECT i FROM generate_series(1, 450) AS i");
    helper.columns(run);
    assert!(helper.rows(run).1);
    helper.send(&ToHelper::CloseRun { run });
    assert!(matches!(helper.next(), FromHelper::RunClosed { .. }));
    helper.change("BEGIN", Transaction::Open);
    let run = helper.execute("INSERT INTO w VALUES (2)");
    assert_eq!(helper.done(run), Some(1));
    assert_eq!(count(&postgres), "1\n");
    helper.change("COMMIT", Transaction::Idle);
    assert_eq!(count(&postgres), "2\n");
}

#[test]
fn every_way_out_leaves_the_write_unwritten() {
    let (postgres, home, mut helper) = writing(Commit::Manual);
    helper.change("INSERT INTO w VALUES (1)", Transaction::Open);
    helper.send(&ToHelper::CloseSession { session: SESSION });
    gone(&postgres);
    assert_eq!(count(&postgres), "0\n");
    let access = Access::default();
    let target = Target::Postgres(postgres.server(SUPERUSER));
    helper.open_with(SessionId(2), target.clone(), access);
    assert!(matches!(helper.next(), FromHelper::Opened { .. }));
    let run = helper.execute_in(SessionId(2), "INSERT INTO w VALUES (1)");
    assert!(matches!(helper.next(), FromHelper::State { .. }));
    helper.done(run);
    drop(helper);
    gone(&postgres);
    assert_eq!(count(&postgres), "0\n");
    let mut helper = helper_in(home.path());
    helper.open_with(SESSION, target, access);
    assert!(matches!(helper.next(), FromHelper::Opened { .. }));
    helper.change("INSERT INTO w VALUES (1)", Transaction::Open);
    postgres.psql(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
         WHERE application_name = 'querion'",
    );
    loop {
        match helper.next() {
            FromHelper::Lost { session, .. } => break assert_eq!(session, SESSION),
            FromHelper::Notice { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(count(&postgres), "0\n");
}

#[test]
fn a_read_only_connection_keeps_refusing_transactions() {
    let (_postgres, _home, mut helper) = session();
    assert_eq!(
        error(&mut helper, "BEGIN"),
        "transaction control is not available on a read-only connection"
    );
    helper.set_commit(Commit::Auto);
    helper.quiet();
}

const ODD_SCHEMA: &str = "Odd \"S\" %ü";
const INJECTION: &str = "x'); DROP TABLE public.parent; --";

const SCHEMA: &str = "CREATE SCHEMA \"Odd \"\"S\"\" %ü\";\
    CREATE TABLE public.parent (id integer CONSTRAINT parent_pkey PRIMARY KEY, code text);\
    CREATE TABLE \"Odd \"\"S\"\" %ü\".\"Child Table\" (\
        a integer, b text COLLATE \"C\", total integer GENERATED ALWAYS AS (a * 2) STORED,\
        n integer GENERATED BY DEFAULT AS IDENTITY, parent_id integer,\
        CONSTRAINT \"Child Table_pkey\" PRIMARY KEY (a, b),\
        CONSTRAINT child_parent FOREIGN KEY (parent_id) REFERENCES public.parent (id),\
        CONSTRAINT positive CHECK (a > 0));\
    CREATE INDEX child_partial ON \"Odd \"\"S\"\" %ü\".\"Child Table\" (a) WHERE a > 10;\
    CREATE INDEX child_expression ON \"Odd \"\"S\"\" %ü\".\"Child Table\" (lower(b));\
    CREATE TABLE public.events (at date NOT NULL, kind text) PARTITION BY RANGE (at);\
    CREATE TABLE public.events_2026 PARTITION OF public.events \
        FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');\
    CREATE VIEW public.codes AS SELECT code FROM public.parent;\
    CREATE MATERIALIZED VIEW public.counts AS SELECT count(*) AS n FROM public.parent;\
    CREATE FUNCTION public.twice(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x * 2';\
    CREATE FUNCTION public.twice(x text) RETURNS text LANGUAGE sql AS 'SELECT x || x';\
    CREATE FUNCTION public.stamp() RETURNS trigger LANGUAGE plpgsql \
        AS $$ BEGIN RETURN NEW; END $$;\
    CREATE TRIGGER stamp BEFORE INSERT OR UPDATE ON public.parent \
        FOR EACH ROW EXECUTE FUNCTION public.stamp();\
    CREATE TABLE public.\"x'); DROP TABLE public.parent; --\" (y integer);";

fn schema_session() -> (Postgres, TestDir, Helper) {
    let (postgres, home, helper) = session();
    postgres.psql(SCHEMA);
    (postgres, home, helper)
}

fn objects_in(schema: &str, objects: Objects) -> SchemaRead {
    SchemaRead::Objects {
        schema: Some(schema.to_owned()),
        objects,
        system: false,
    }
}

fn parts_of(schema: &str, table: &str, part: Part) -> SchemaRead {
    SchemaRead::Parts {
        schema: Some(schema.to_owned()),
        table: table.to_owned(),
        part,
    }
}

fn kinds(entries: Vec<SchemaEntry>) -> Vec<(String, EntryKind)> {
    entries.into_iter().map(|e| (e.name, e.kind)).collect()
}

#[test]
fn the_schema_lists_schemas_objects_and_parts() {
    let (_postgres, _home, mut helper) = schema_session();
    assert_eq!(
        helper.names(SchemaRead::Schemas { system: false }),
        [ODD_SCHEMA, "public"]
    );
    let all = helper.names(SchemaRead::Schemas { system: true });
    assert!(all.iter().any(|name| name == "pg_catalog"), "{all:?}");
    let table = |detail: &str| EntryKind::Table {
        detail: detail.to_owned(),
    };
    assert_eq!(
        kinds(helper.schema(objects_in("public", Objects::Tables)).0),
        [
            ("events".to_owned(), table("partitioned")),
            ("events_2026".to_owned(), table("partition")),
            ("parent".to_owned(), table("")),
            (INJECTION.to_owned(), table("")),
        ]
    );
    let view = |detail: &str| EntryKind::View {
        detail: detail.to_owned(),
    };
    assert_eq!(
        kinds(helper.schema(objects_in("public", Objects::Views)).0),
        [
            ("codes".to_owned(), view("")),
            ("counts".to_owned(), view("materialized")),
        ]
    );
    let routines = helper.schema(objects_in("public", Objects::Routines)).0;
    let arguments: Vec<(String, String)> = routines
        .into_iter()
        .map(|entry| match entry.kind {
            EntryKind::Routine { arguments, .. } => (entry.name, arguments),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        arguments,
        [
            ("stamp".to_owned(), String::new()),
            ("twice".to_owned(), "x integer".to_owned()),
            ("twice".to_owned(), "x text".to_owned()),
        ]
    );
    let columns = kinds(
        helper
            .schema(parts_of(ODD_SCHEMA, "Child Table", Part::Columns))
            .0,
    );
    let names: Vec<&str> = columns.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["a", "b", "total", "n", "parent_id"]);
    let EntryKind::Column(total) = &columns[2].1 else {
        panic!("{columns:?}");
    };
    assert!(total.generated);
    assert_eq!(total.default.as_deref(), Some("a * 2"));
    let EntryKind::Column(a) = &columns[0].1 else {
        panic!("{columns:?}");
    };
    assert!(a.constraints.primary && a.constraints.not_null && !a.constraints.foreign);
    let EntryKind::Column(parent) = &columns[4].1 else {
        panic!("{columns:?}");
    };
    assert!(parent.constraints.foreign && !parent.constraints.primary);
    assert_eq!(
        helper.names(parts_of("public", INJECTION, Part::Columns)),
        ["y"]
    );
}

#[test]
fn indexes_keys_and_triggers_are_listed() {
    let (_postgres, _home, mut helper) = schema_session();
    assert_eq!(
        kinds(
            helper
                .schema(parts_of(ODD_SCHEMA, "Child Table", Part::Indexes))
                .0
        ),
        [
            (
                "Child Table_pkey".to_owned(),
                EntryKind::Index {
                    columns: "a, b".to_owned(),
                    unique: true,
                    primary: true,
                }
            ),
            (
                "child_expression".to_owned(),
                EntryKind::Index {
                    columns: "lower(b)".to_owned(),
                    unique: false,
                    primary: false,
                }
            ),
            (
                "child_partial".to_owned(),
                EntryKind::Index {
                    columns: "a where a > 10".to_owned(),
                    unique: false,
                    primary: false,
                }
            ),
        ]
    );
    assert_eq!(
        kinds(
            helper
                .schema(parts_of(ODD_SCHEMA, "Child Table", Part::Keys))
                .0
        ),
        [
            (
                "Child Table_pkey".to_owned(),
                EntryKind::Key {
                    key: KeyKind::Primary,
                    columns: "a, b".to_owned(),
                    references: None,
                }
            ),
            (
                "child_parent".to_owned(),
                EntryKind::Key {
                    key: KeyKind::Foreign,
                    columns: "parent_id".to_owned(),
                    references: Some(Reference {
                        schema: Some("public".to_owned()),
                        table: "parent".to_owned(),
                        columns: "id".to_owned(),
                    }),
                }
            ),
            (
                "positive".to_owned(),
                EntryKind::Key {
                    key: KeyKind::Check,
                    columns: "CHECK (a > 0)".to_owned(),
                    references: None,
                }
            ),
        ]
    );
    assert_eq!(
        kinds(
            helper
                .schema(parts_of("public", "parent", Part::Triggers))
                .0
        ),
        [(
            "stamp".to_owned(),
            EntryKind::Trigger {
                timing: "before insert or update".to_owned(),
            }
        )]
    );
}

#[test]
fn definitions_run_back_into_an_empty_schema() {
    let (postgres, _home, mut helper) = schema_session();
    let routines = helper.schema(objects_in("public", Objects::Routines)).0;
    let mut objects: Vec<(&str, Definable)> = vec![
        ("public", Definable::Table("parent".to_owned())),
        (ODD_SCHEMA, Definable::Table("Child Table".to_owned())),
        ("public", Definable::Table("events".to_owned())),
        ("public", Definable::Table("events_2026".to_owned())),
        ("public", Definable::Table(INJECTION.to_owned())),
        ("public", Definable::View("codes".to_owned())),
        ("public", Definable::View("counts".to_owned())),
    ];
    for routine in routines {
        if let EntryKind::Routine { id, .. } = routine.kind {
            objects.push((
                "public",
                Definable::Routine {
                    name: routine.name,
                    id,
                },
            ));
        }
    }
    objects.push((
        "public",
        Definable::Trigger {
            table: "parent".to_owned(),
            name: "stamp".to_owned(),
        },
    ));
    let read = |helper: &mut Helper, objects: &[(&str, Definable)]| -> Vec<String> {
        objects
            .iter()
            .map(|(schema, object)| {
                helper
                    .definition(SchemaRead::Definition {
                        schema: Some((*schema).to_owned()),
                        object: object.clone(),
                    })
                    .unwrap_or_else(|err| panic!("{err}"))
            })
            .collect()
    };
    let before = read(&mut helper, &objects);
    assert!(before[0].starts_with("-- Reconstructed"), "{}", before[0]);
    assert!(
        before[1].contains("CREATE INDEX child_partial"),
        "{}",
        before[1]
    );
    postgres.psql(
        "DROP SCHEMA public CASCADE; CREATE SCHEMA public; \
         DROP SCHEMA \"Odd \"\"S\"\" %ü\" CASCADE; CREATE SCHEMA \"Odd \"\"S\"\" %ü\";",
    );
    for (sql, (_, object)) in before.iter().zip(&objects) {
        if matches!(object, Definable::Trigger { .. }) {
            continue;
        }
        postgres.psql(sql);
    }
    postgres.psql(before.last().map_or("", String::as_str));
    let routines = helper.schema(objects_in("public", Objects::Routines)).0;
    for (entry, (_, object)) in routines.into_iter().zip(
        objects
            .iter_mut()
            .filter(|(_, o)| matches!(o, Definable::Routine { .. })),
    ) {
        if let (EntryKind::Routine { id, .. }, Definable::Routine { id: old, .. }) =
            (entry.kind, object)
        {
            *old = id;
        }
    }
    assert_eq!(read(&mut helper, &objects), before);
}

fn tables_of(catalog: &querion_db_protocol::Catalog) -> Vec<String> {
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
    let (_postgres, _home, mut helper) = schema_session();
    let public = helper.catalog(Some("public"), None);
    assert!(!public.truncated);
    assert_eq!(
        tables_of(&public),
        [
            "codes: code",
            "counts: n",
            "events: at, kind",
            "events_2026: at, kind",
            "parent: id, code",
            "x'); DROP TABLE public.parent; --: y",
        ]
    );
    assert!(public.tables[0].view && public.tables[1].view && !public.tables[4].view);
    assert!(public.tables[4].columns[0].primary);
    assert_eq!(public.tables[4].columns[0].type_name, "integer");
    let odd = helper.catalog(Some(ODD_SCHEMA), None);
    assert_eq!(tables_of(&odd), ["Child Table: a, b, total, n, parent_id"]);
    assert_eq!(
        odd.tables[0].foreign,
        [querion_db_protocol::ForeignKey {
            columns: vec!["parent_id".to_owned()],
            schema: Some("public".to_owned()),
            table: "parent".to_owned(),
            references: vec!["id".to_owned()],
        }]
    );
    assert_eq!(
        tables_of(&helper.catalog(Some("public"), Some("parent"))),
        ["parent: id, code"]
    );
    let names = helper.completion_names();
    assert_eq!(names.search_path, ["public"]);
    assert!(names.schemas.iter().any(|s| s == ODD_SCHEMA));
    let functions: Vec<&str> = names.functions.iter().map(|f| f.name.as_str()).collect();
    assert!(functions.contains(&"twice") && functions.contains(&"count"));
    assert!(!functions.contains(&"stamp"), "stamp");
    assert!(!functions.contains(&"int4in"), "int4in");
    let twice = names.functions.iter().find(|f| f.name == "twice");
    assert_eq!(twice.map(|f| f.result.as_str()), Some("integer"));
    let reserved = |word: &str| names.keywords.iter().any(|k| k.word == word && k.reserved);
    assert!(reserved("select") && reserved("user") && !reserved("name"));
    for (schema, catalog) in [("public", &public), (ODD_SCHEMA, &odd)] {
        for table in &catalog.tables {
            let quote = |name: &str| {
                querion_sql::quote_name(name, querion_sql::Dialect::Postgres, reserved(name))
            };
            let columns: Vec<String> = table.columns.iter().map(|c| quote(&c.name)).collect();
            let sql = format!(
                "SELECT {} FROM {}.{}",
                columns.join(", "),
                quote(schema),
                quote(&table.name)
            );
            helper.select(&sql);
        }
    }
}
