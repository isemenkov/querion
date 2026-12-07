//! Exports, read whole from each engine and written to files.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use querion_db_protocol::{Export, Format, RunId, Sql, Table, ToHelper};
use rusqlite::Connection;
use rusqlite::types::Value as Sqlite;

use crate::common::{Helper, TestDir};
use crate::server::{Mysql, Postgres};

/// The most the helper may hold while it exports a million rows.
const MEMORY: u64 = 64 * 1024 * 1024;
const MILLION: u64 = 1_000_000;

fn export(sql: &str, format: Format, path: &Path) -> Export {
    Export {
        sql: Sql(sql.to_owned()),
        format,
        path: path.to_path_buf(),
        replace: false,
        table: None,
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

/// The names in `dir` besides `keep`.
fn others(dir: &Path, keep: &[&str]) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("{err}"))
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !keep.contains(&name.as_str()))
        .collect()
}

fn written(helper: &mut Helper, export: Export) -> (u64, u64) {
    let run = helper.export(export);
    helper
        .exported(run)
        .unwrap_or_else(|error| panic!("{}", error.message))
}

fn refused(helper: &mut Helper, export: Export) -> String {
    let run = helper.export(export);
    match helper.exported(run) {
        Ok(done) => panic!("exported {done:?}"),
        Err(error) => error.message,
    }
}

/// Runs `export`, calls `during` once it has told how far it is, and
/// checks it was told at least once.
fn exported_while(
    helper: &mut Helper,
    export: Export,
    mut during: impl FnMut(&mut Helper, RunId),
) -> Result<(u64, u64), String> {
    let run = helper.export(export);
    let mut told = false;
    let ended = helper.exported_with(run, |helper, _| {
        if !told {
            told = true;
            during(helper, run);
        }
    });
    assert!(told, "ended before it said how far it was");
    ended.map_err(|error| error.message)
}

const SQLITE_TABLE: &str = "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, price REAL, \
     data BLOB, doc JSON, total INTEGER GENERATED ALWAYS AS (id * 2) VIRTUAL); \
     INSERT INTO t (id, name, price, data, doc) VALUES \
     (1, 'a \"q\",b', 1.5, x'cafe', '{\"k\": [1, 2]}'), (2, '', NULL, NULL, NULL);";

#[test]
fn sqlite_writes_every_format() {
    let dir = TestDir::new();
    let mut helper = Helper::on(&dir.database("a.db", SQLITE_TABLE));
    let path = |name: &str| dir.path().join(name);
    let sql = "SELECT * FROM t ORDER BY id";
    for (format, name, expected) in [
        (
            Format::Csv,
            "t.csv",
            "id,name,price,data,doc,total\r\n1,\"a \"\"q\"\",b\",1.5,\\xcafe,\"{\"\"k\"\": [1, 2]}\",2\r\n2,\"\",,,,4\r\n",
        ),
        (
            Format::Tsv,
            "t.tsv",
            "id\tname\tprice\tdata\tdoc\ttotal\n1\ta \"q\",b\t1.5\t\\\\xcafe\t{\"k\": [1, 2]}\t2\n2\t\t\\N\t\\N\t\\N\t4\n",
        ),
        (
            Format::Jsonl,
            "t.jsonl",
            "{\"id\":1,\"name\":\"a \\\"q\\\",b\",\"price\":1.5,\"data\":\"yv4=\",\"doc\":{\"k\":[1,2]},\"total\":2}\n\
             {\"id\":2,\"name\":\"\",\"price\":null,\"data\":null,\"doc\":null,\"total\":4}\n",
        ),
        (
            Format::Sql,
            "t.sql",
            "INSERT INTO \"t\" (\"id\", \"name\", \"price\", \"data\", \"doc\") VALUES\n\
             (1, 'a \"q\",b', 1.5, X'cafe', '{\"k\": [1, 2]}'),\n(2, '', NULL, NULL, NULL);\n",
        ),
    ] {
        let (rows, bytes) = written(&mut helper, export(sql, format, &path(name)));
        assert_eq!(rows, 2, "{name}");
        assert_eq!(read(&path(name)), expected, "{name}");
        assert_eq!(bytes, expected.len() as u64, "{name}");
    }
    let table = Table {
        schema: Some("main".to_owned()),
        name: "t".to_owned(),
    };
    let from_tree = Export {
        table: Some(table),
        ..export("SELECT * FROM \"t\"", Format::Sql, &path("tree.sql"))
    };
    written(&mut helper, from_tree);
    assert!(read(&path("tree.sql")).starts_with("INSERT INTO \"t\" (\"id\", \"name\""));
}

#[test]
fn sqlite_sql_runs_back_into_an_empty_table() {
    let dir = TestDir::new();
    let schema = "CREATE TABLE t (id INTEGER PRIMARY KEY, v);";
    let rows = "INSERT INTO t (v) VALUES \
        (NULL), (''), ('it''s'), ('line\nbreak\r\n'), ('ä😀'), (9223372036854775807), \
        (-9223372036854775808), (-1.5), (1e300), (2.5e-300), (0.1), (x''), (x'00ff'), \
        ('a\\b;'), (char(1, 26));";
    let mut helper = Helper::on(&dir.database("a.db", &format!("{schema}{rows}")));
    let path = dir.path().join("t.sql");
    written(
        &mut helper,
        export("SELECT id, v FROM t", Format::Sql, &path),
    );
    let copy = dir.database("b.db", schema);
    let connection = Connection::open(&copy).unwrap_or_else(|err| panic!("{err}"));
    connection
        .execute_batch(&read(&path))
        .unwrap_or_else(|err| panic!("{err}"));
    let all = |path: &Path| -> Vec<(i64, Sqlite)> {
        let connection = Connection::open(path).unwrap_or_else(|err| panic!("{err}"));
        let mut statement = connection
            .prepare("SELECT id, v FROM t ORDER BY id")
            .unwrap_or_else(|err| panic!("{err}"));
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .and_then(Iterator::collect)
            .unwrap_or_else(|err| panic!("{err}"))
    };
    let original = all(&dir.path().join("a.db"));
    assert_eq!(original.len(), 15);
    assert_eq!(all(&copy), original);
}

#[test]
fn sqlite_writes_a_value_over_64_kib_whole() {
    let dir = TestDir::new();
    let mut helper = Helper::on(&dir.database(
        "a.db",
        "CREATE TABLE t (s TEXT, b BLOB); \
         INSERT INTO t VALUES (printf('%.*c', 100000, 'x') || 'end', zeroblob(100000));",
    ));
    let path = dir.path().join("t.jsonl");
    written(
        &mut helper,
        export("SELECT s, b FROM t", Format::Jsonl, &path),
    );
    let row: serde_json::Value =
        serde_json::from_str(&read(&path)).unwrap_or_else(|err| panic!("{err}"));
    let text = row["s"].as_str().unwrap_or_default();
    assert_eq!(text.len(), 100_003);
    assert!(text.ends_with("end"));
    assert_eq!(row["b"].as_str().map(str::len), Some(133_336));
}

#[test]
fn sqlite_exports_only_queries() {
    let dir = TestDir::new();
    let mut helper = Helper::on(&dir.database("a.db", SQLITE_TABLE));
    let path = dir.path().join("x.csv");
    for sql in [
        "DELETE FROM t",
        "PRAGMA table_info(t)",
        "SELECT 1; SELECT 2",
    ] {
        assert_eq!(
            refused(&mut helper, export(sql, Format::Csv, &path)),
            "only queries can be exported",
            "{sql}"
        );
    }
    assert_eq!(
        refused(
            &mut helper,
            export("SELECT id, 1 FROM t", Format::Sql, &path)
        ),
        "SQL export needs every column from one table; CSV, TSV and JSON take any query"
    );
    assert_eq!(
        refused(
            &mut helper,
            export("SELECT id, id FROM t", Format::Json, &path)
        ),
        "the column name id is repeated; JSON needs each name once"
    );
    assert_eq!(others(dir.path(), &["a.db"]), Vec::<String>::new());
}

#[test]
fn sqlite_replaces_a_file_only_when_told_and_keeps_its_mode() {
    let dir = TestDir::new();
    let mut helper = Helper::on(&dir.database("a.db", SQLITE_TABLE));
    let path = dir.path().join("t.csv");
    fs::write(&path, "old").unwrap_or_else(|err| panic!("{err}"));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        refused(&mut helper, export("SELECT id FROM t", Format::Csv, &path)),
        "t.csv was made meanwhile; export again to replace it"
    );
    assert_eq!(read(&path), "old");
    let replace = Export {
        replace: true,
        ..export("SELECT id FROM t", Format::Csv, &path)
    };
    written(&mut helper, replace);
    assert_eq!(read(&path), "id\r\n1\r\n2\r\n");
    let mode = fs::metadata(&path).map(|meta| meta.permissions().mode() & 0o7777);
    assert_eq!(mode.ok(), Some(0o640));
    assert_eq!(others(dir.path(), &["a.db", "t.csv"]), Vec::<String>::new());
}

const SQLITE_MILLION: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n \
     WHERE i < 1000000) SELECT i, 'row ' || i AS name, i * 0.5 AS half, randomblob(8) AS b FROM n";

#[test]
fn sqlite_exports_a_million_rows_in_each_format_in_flat_memory() {
    let dir = TestDir::new();
    let mut helper = Helper::on(&dir.database("a.db", "CREATE TABLE t (x)"));
    for format in [Format::Csv, Format::Tsv, Format::Json, Format::Jsonl] {
        let path = dir.path().join(format!("m.{}", format.extension()));
        assert_eq!(
            written(&mut helper, export(SQLITE_MILLION, format, &path)).0,
            MILLION
        );
    }
    let sql = Export {
        table: Some(Table {
            schema: None,
            name: "m".to_owned(),
        }),
        ..export(SQLITE_MILLION, Format::Sql, &dir.path().join("m.sql"))
    };
    assert_eq!(written(&mut helper, sql).0, MILLION);
    let lines = read(&dir.path().join("m.csv")).lines().count();
    assert_eq!(lines as u64, MILLION + 1);
    let peak = helper.peak_memory();
    assert!(peak < MEMORY, "{peak} bytes");
}

#[test]
fn sqlite_a_cancelled_export_leaves_no_file() {
    let dir = TestDir::new();
    let mut helper = Helper::on(&dir.database("a.db", "CREATE TABLE t (x)"));
    let path = dir.path().join("m.csv");
    let ended = exported_while(
        &mut helper,
        export(SQLITE_MILLION, Format::Csv, &path),
        |helper, run| {
            helper.send(&ToHelper::Cancel { run });
        },
    );
    assert_eq!(ended, Err("cancelled".to_owned()));
    assert_eq!(others(dir.path(), &["a.db"]), Vec::<String>::new());
}

/// The rows of `table`, as psql shows them.
fn psql_rows(postgres: &Postgres, table: &str) -> String {
    postgres.psql(&format!("SELECT * FROM {table} ORDER BY 1"))
}

const POSTGRES_TABLE: &str = "CREATE TABLE public.t (\
     id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, big bigint, num numeric, f float8, \
     txt text, raw bytea, ok bool, doc jsonb, at timestamptz, tags int[], \
     twice bigint GENERATED ALWAYS AS (big * 2) STORED); \
     INSERT INTO t (big, num, f, txt, raw, ok, doc, at, tags) VALUES \
     (9007199254740993, 12345678901234567890.123456789, 0.1, 'it''s \\ a \"test\"', '\\xdeadbeef', \
     true, '{\"a\": [1, 2.50], \"b\": null}', '2024-02-29 12:34:56.789+00', '{1,NULL,3}'), \
     (-1, 'NaN', 'Infinity', E'line\\nbreak\\ttab,comma', '\\x', false, '\"s\"', NULL, '{}'), \
     (NULL, NULL, NULL, '', NULL, NULL, NULL, NULL, NULL), \
     (0, 0, -0.0, 'ä😀', '\\x00', NULL, '[]', '-infinity', NULL)";

#[test]
fn postgres_sql_runs_back_and_csv_and_tsv_go_through_copy() {
    let (postgres, home, mut helper) = crate::postgres::session();
    postgres.psql(POSTGRES_TABLE);
    let before = psql_rows(&postgres, "t");
    assert_eq!(postgres.psql("SELECT count(*) FROM t"), "4\n");
    let path = |name: &str| home.path().join(name);
    let all = "SELECT * FROM t ORDER BY id";
    assert_eq!(
        written(&mut helper, export(all, Format::Sql, &path("t.sql"))).0,
        4
    );
    let sql = read(&path("t.sql"));
    assert!(
        sql.starts_with(
            "INSERT INTO \"public\".\"t\" (\"id\", \"big\", \"num\", \"f\", \"txt\", \"raw\", \
             \"ok\", \"doc\", \"at\", \"tags\") OVERRIDING SYSTEM VALUE VALUES\n"
        ),
        "{sql}"
    );
    postgres.psql("TRUNCATE t");
    postgres.psql(&sql);
    assert_eq!(psql_rows(&postgres, "t"), before);
    let columns = "big, num, f, txt, raw, ok, doc, at, tags";
    let some = format!("SELECT {columns} FROM t ORDER BY id");
    for (format, name, options) in [
        (Format::Csv, "t.csv", "FORMAT csv, HEADER"),
        (Format::Tsv, "t.tsv", "FORMAT text, HEADER"),
    ] {
        written(&mut helper, export(&some, format, &path(name)));
        let copy = format!("c_{}", format.extension());
        postgres.psql(&format!(
            "CREATE TABLE {copy} (n serial, big bigint, num numeric, f float8, txt text, \
             raw bytea, ok bool, doc jsonb, at timestamptz, tags int[]); \
             COPY {copy} ({columns}) FROM '{}' WITH ({options})",
            path(name).display()
        ));
        assert_eq!(
            postgres.psql(&format!("SELECT {columns} FROM {copy} ORDER BY n")),
            postgres.psql(&format!("SELECT {columns} FROM t ORDER BY id")),
            "{name}"
        );
    }
    written(&mut helper, export(&some, Format::Jsonl, &path("t.jsonl")));
    let first: serde_json::Value = read(&path("t.jsonl"))
        .lines()
        .next()
        .and_then(|line| serde_json::from_str(line).ok())
        .unwrap_or_default();
    assert_eq!(first["big"], "9007199254740993");
    assert_eq!(first["num"], "12345678901234567890.123456789");
    assert_eq!(first["f"], 0.1);
    assert_eq!(first["raw"], "3q2+7w==");
    assert_eq!(first["ok"], true);
    assert_eq!(first["doc"], serde_json::json!({"a": [1, 2.50], "b": null}));
    assert_eq!(first["tags"], "{1,NULL,3}");
}

#[test]
fn postgres_exports_only_queries() {
    let (postgres, home, mut helper) = crate::postgres::session();
    postgres.psql("CREATE TABLE w (x int)");
    let path = home.path().join("x.csv");
    for sql in ["INSERT INTO w VALUES (1) RETURNING x", "COPY w TO STDOUT"] {
        let message = refused(&mut helper, export(sql, Format::Csv, &path));
        assert!(
            message == "only queries can be exported" || message.starts_with("COPY"),
            "{sql}: {message}"
        );
    }
    assert_eq!(postgres.psql("SELECT count(*) FROM w"), "0\n");
    let select = helper.select("SELECT 1");
    assert_eq!(select.1.len(), 1);
}

#[test]
fn postgres_exports_a_million_rows_of_one_snapshot_in_flat_memory() {
    let (postgres, home, mut helper) = crate::postgres::session();
    postgres.psql(
        "CREATE TABLE m AS SELECT i, md5(i::text) AS s, i * 0.5 AS half \
         FROM generate_series(1, 1000000) i",
    );
    let path = home.path().join("m.csv");
    let ended = exported_while(
        &mut helper,
        export("SELECT * FROM m", Format::Csv, &path),
        |_, _| {
            postgres.psql("DELETE FROM m WHERE i <= 1000; INSERT INTO m VALUES (0, 'new', 0)");
        },
    );
    assert_eq!(ended.map(|(rows, _)| rows), Ok(MILLION));
    assert_eq!(read(&path).lines().count() as u64, MILLION + 1);
    let peak = helper.peak_memory();
    assert!(peak < MEMORY, "{peak} bytes");
}

#[test]
fn postgres_a_cancelled_export_leaves_no_file_and_the_session_goes_on() {
    let (_postgres, home, mut helper) = crate::postgres::session();
    let path = home.path().join("m.csv");
    // In the select list, so that the rows are not all made at the first
    // fetch.
    let sql = "SELECT i, md5(i::text) FROM (SELECT generate_series(1, 100000000) AS i) n";
    let ended = exported_while(
        &mut helper,
        export(sql, Format::Csv, &path),
        |helper, run| {
            helper.send(&ToHelper::Cancel { run });
        },
    );
    assert_eq!(ended, Err("cancelled".to_owned()));
    assert_eq!(others(home.path(), &[]), Vec::<String>::new());
    let select = helper.select("SELECT 1");
    assert_eq!(select.1.len(), 1);
}

fn mysql_sql_runs_back(my: &Mysql) {
    let (home, mut helper) = crate::mysql::session(my);
    let db = &my.database;
    my.admin(&format!(
        "CREATE TABLE {db}.t (id int PRIMARY KEY AUTO_INCREMENT, d decimal(30,10), f double, \
         s varchar(100), b blob, bits bit(8), j json, at datetime(6), \
         g int AS (char_length(s)) VIRTUAL) ENGINE = InnoDB"
    ));
    my.admin(&format!(
        "INSERT INTO {db}.t (d, f, s, b, bits, j, at) VALUES \
         (12345678901234567890.0123456789, 0.1, 'it''s \\\\ a \\0 test', x'00ff', b'101', \
         '{{\"a\": [1, 2]}}', '2024-02-29 12:34:56.789'), \
         (NULL, -1e300, '', x'', b'0', NULL, NULL), (0, 1.5, 'ä😀', NULL, NULL, '[]', NULL)"
    ));
    let rows = || my.admin(&format!("SELECT * FROM {db}.t ORDER BY id"));
    let before = rows();
    assert_eq!(before.len(), 3);
    let path = home.path().join("t.sql");
    assert_eq!(
        written(
            &mut helper,
            export("SELECT * FROM t ORDER BY id", Format::Sql, &path)
        )
        .0,
        3
    );
    let sql = read(&path);
    assert!(
        sql.starts_with("INSERT INTO `t` (`id`, `d`, `f`, `s`, `b`, `bits`, `j`, `at`) VALUES\n"),
        "{sql}"
    );
    my.admin(&format!("DELETE FROM {db}.t"));
    my.admin(&sql.replacen("INSERT INTO `t`", &format!("INSERT INTO `{db}`.`t`"), 1));
    assert_eq!(rows(), before);
}

fn mysql_exports_a_million_rows_of_one_snapshot_in_flat_memory(my: &Mysql) {
    let (home, mut helper) = crate::mysql::session(my);
    let db = &my.database;
    my.admin(&format!(
        "CREATE TABLE {db}.m (i int PRIMARY KEY, s varchar(40)) ENGINE = InnoDB"
    ));
    my.admin(&format!(
        "INSERT INTO {db}.m WITH RECURSIVE n(i) AS \
         (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 999) \
         SELECT a.i * 1000 + b.i, md5(a.i * 1000 + b.i) FROM n a, n b"
    ));
    let path = home.path().join("m.csv");
    let ended = exported_while(
        &mut helper,
        export("SELECT * FROM m", Format::Csv, &path),
        |_, _| {
            my.admin(&format!("DELETE FROM {db}.m WHERE i < 1000"));
            my.admin(&format!("INSERT INTO {db}.m VALUES (-1, 'new')"));
        },
    );
    assert_eq!(ended.map(|(rows, _)| rows), Ok(MILLION));
    assert_eq!(read(&path).lines().count() as u64, MILLION + 1);
    let peak = helper.peak_memory();
    assert!(peak < MEMORY, "{peak} bytes");
}

fn mysql_a_cancelled_export_leaves_no_file(my: &Mysql) {
    let (home, mut helper) = crate::mysql::session(my);
    let path = home.path().join("m.csv");
    let sql = "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 999) \
               SELECT a.i, b.i, c.i FROM n a, n b, n c";
    let ended = exported_while(
        &mut helper,
        export(sql, Format::Csv, &path),
        |helper, run| {
            helper.send(&ToHelper::Cancel { run });
        },
    );
    assert_eq!(ended, Err("cancelled".to_owned()));
    assert_eq!(others(home.path(), &[]), Vec::<String>::new());
    let select = helper.select("SELECT 1");
    assert_eq!(select.1.len(), 1);
}

mod mariadb {
    use super::*;

    #[test]
    fn sql_runs_back() {
        mysql_sql_runs_back(&Mysql::start());
    }

    #[test]
    fn a_million_rows_of_one_snapshot_in_flat_memory() {
        mysql_exports_a_million_rows_of_one_snapshot_in_flat_memory(&Mysql::start());
    }

    #[test]
    fn a_cancelled_export_leaves_no_file() {
        mysql_a_cancelled_export_leaves_no_file(&Mysql::start());
    }
}

mod mysql84 {
    use super::*;

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn sql_runs_back() {
        mysql_sql_runs_back(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_million_rows_of_one_snapshot_in_flat_memory() {
        mysql_exports_a_million_rows_of_one_snapshot_in_flat_memory(&Mysql::remote());
    }

    #[test]
    #[ignore = "needs the MySQL of make test-mysql"]
    fn a_cancelled_export_leaves_no_file() {
        mysql_a_cancelled_export_leaves_no_file(&Mysql::remote());
    }
}
