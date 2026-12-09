use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use proptest::prelude::*;
use querion_db_protocol::{
    Access, Class, Column, Error, Export, Format, FromHelper, Of, Origin, RunId, SessionId, Sql,
    Table, Target, ToHelper, decode,
};
use querion_sql::Dialect;
use tempfile::NamedTempFile;

use super::json::is_exact;
use super::*;
use crate::secret::keyring::{Desktop, Keyring};
use crate::session::{Mail, Out, Sessions};

const NO_TABLE: Generated = Generated {
    generated: BTreeSet::new(),
    identity: BTreeSet::new(),
};

fn text(text: &str) -> Value<'static> {
    Value::Text(text.to_owned().into())
}

fn number(text: &str) -> Value<'static> {
    Value::Number(text.to_owned().into())
}

fn column(name: &str) -> Column {
    Column::new(name, "", Class::Other, None)
}

fn of_table(name: &str, table: &str) -> Column {
    let origin = Origin {
        schema: "public".to_owned(),
        table: table.to_owned(),
        column: name.to_owned(),
        key: false,
        key_size: 0,
    };
    Column::new(name, "", Class::Other, Some(origin))
}

fn orders() -> Table {
    Table {
        schema: Some("public".to_owned()),
        name: "orders".to_owned(),
    }
}

fn written(
    format: Format,
    columns: &[Column],
    into: Insert<'_>,
    rows: &[Vec<Value<'_>>],
) -> String {
    let mut writer =
        Writer::new(Vec::new(), format, columns, into).unwrap_or_else(|err| panic!("{err:?}"));
    for row in rows {
        writer.row(row).unwrap_or_else(|err| panic!("{err}"));
    }
    let (out, count, bytes) = writer.finish().unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(count, rows.len() as u64);
    assert_eq!(bytes, out.len() as u64);
    String::from_utf8(out).unwrap_or_else(|err| panic!("{err}"))
}

fn plain(format: Format, names: &[&str], rows: &[Vec<Value<'_>>]) -> String {
    let columns: Vec<Column> = names.iter().map(|name| column(name)).collect();
    let into = Insert {
        table: None,
        generated: &NO_TABLE,
        dialect: Dialect::Postgres,
    };
    written(format, &columns, into, rows)
}

fn sql(
    dialect: Dialect,
    columns: &[Column],
    generated: &Generated,
    rows: &[Vec<Value<'_>>],
) -> String {
    let table = orders();
    let into = Insert {
        table: Some(&table),
        generated,
        dialect,
    };
    written(Format::Sql, columns, into, rows)
}

fn refused(format: Format, columns: &[Column]) -> String {
    let table = orders();
    let into = Insert {
        table: (format == Format::Sql).then_some(&table),
        generated: &NO_TABLE,
        dialect: Dialect::Postgres,
    };
    match Writer::new(Vec::new(), format, columns, into) {
        Err(WriteError::Refused(error)) => error.message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn csv_quotes_what_ends_a_field_and_tells_null_from_empty() {
    let rows = [
        vec![Value::Null, text(""), text("a,b"), text("say \"hi\"")],
        vec![
            text("line\nbreak"),
            text("cr\r"),
            text("ä😀"),
            number("1.5"),
        ],
        vec![
            Value::Bool(true),
            Value::Bytes(vec![0xde, 0xad].into()),
            Value::Json("{\"a\": 1}".to_owned().into()),
            Value::Bool(false),
        ],
    ];
    assert_eq!(
        plain(Format::Csv, &["id", "", "x,y", "q\""], &rows),
        "id,\"\",\"x,y\",\"q\"\"\"\r\n\
         ,\"\",\"a,b\",\"say \"\"hi\"\"\"\r\n\
         \"line\nbreak\",\"cr\r\",ä😀,1.5\r\n\
         true,\\xdead,\"{\"\"a\"\": 1}\",false\r\n"
    );
}

#[test]
fn tsv_escapes_as_copy_reads_it() {
    let rows = [vec![
        Value::Null,
        text(""),
        text("a\tb\nc\rd\\e"),
        Value::Bytes(vec![1, 255].into()),
    ]];
    assert_eq!(
        plain(Format::Tsv, &["a\tb", "c", "d", "e"], &rows),
        "a\\tb\tc\td\te\n\\N\t\ta\\tb\\nc\\rd\\\\e\t\\\\x01ff\n"
    );
}

#[test]
fn json_is_an_array_or_one_object_per_line() {
    let rows = [
        vec![number("1"), text("a\"\n"), Value::Null],
        vec![number("2"), text("é"), Value::Bool(true)],
    ];
    assert_eq!(
        plain(Format::Json, &["id", "name", "ok"], &rows),
        "[\n{\"id\":1,\"name\":\"a\\\"\\n\",\"ok\":null},\n{\"id\":2,\"name\":\"é\",\"ok\":true}\n]\n"
    );
    assert_eq!(
        plain(Format::Jsonl, &["id", "name", "ok"], &rows),
        "{\"id\":1,\"name\":\"a\\\"\\n\",\"ok\":null}\n{\"id\":2,\"name\":\"é\",\"ok\":true}\n"
    );
    assert_eq!(plain(Format::Json, &["id"], &[]), "[]\n");
    assert_eq!(plain(Format::Jsonl, &["id"], &[]), "");
}

#[test]
fn json_keeps_a_number_only_when_a_double_reads_it_exactly() {
    for exact in [
        "0",
        "-0",
        "9007199254740992",
        "-9007199254740992",
        "0.1",
        "123.450",
        "1e20",
        "1.5E-7",
        "0.30000000000000004",
    ] {
        assert!(is_exact(exact), "{exact}");
    }
    for inexact in [
        "9007199254740993",
        "9007199254740994",
        "-11260189431508764",
        "18446744073709551615",
        "0.1000000000000000000001",
        "1e400",
        "NaN",
        "Infinity",
        "$1.00",
        "01",
        "1.",
        ".5",
        "",
    ] {
        assert!(!is_exact(inexact), "{inexact}");
    }
    let rows = [vec![
        number("9007199254740993"),
        number("12.5"),
        number("NaN"),
    ]];
    assert_eq!(
        plain(Format::Jsonl, &["a", "b", "c"], &rows),
        "{\"a\":\"9007199254740993\",\"b\":12.5,\"c\":\"NaN\"}\n"
    );
}

#[test]
fn json_columns_nest_on_one_line_and_binary_is_base64() {
    let rows = [vec![
        Value::Json(
            "{ \"a\" : [1, 2],\n \"b\": \"x y\\\" z\" }"
                .to_owned()
                .into(),
        ),
        Value::Json("not json".to_owned().into()),
        Value::Bytes(vec![0, 1, 2, 255].into()),
    ]];
    assert_eq!(
        plain(Format::Jsonl, &["j", "k", "b"], &rows),
        "{\"j\":{\"a\":[1,2],\"b\":\"x y\\\" z\"},\"k\":\"not json\",\"b\":\"AAEC/w==\"}\n"
    );
}

#[test]
fn a_repeated_name_is_refused_where_names_are_keys() {
    let columns = [column("id"), column("id")];
    assert_eq!(
        refused(Format::Json, &columns),
        "the column name id is repeated; JSON needs each name once"
    );
    assert_eq!(
        refused(Format::Jsonl, &columns),
        "the column name id is repeated; JSON needs each name once"
    );
    assert_eq!(
        refused(Format::Sql, &columns),
        "the column name id is repeated; SQL needs each name once"
    );
    let rows = [vec![number("1"), number("2")]];
    assert_eq!(plain(Format::Csv, &["id", "id"], &rows), "id,id\r\n1,2\r\n");
    assert_eq!(plain(Format::Tsv, &["id", "id"], &rows), "id\tid\n1\t2\n");
}

#[test]
fn sql_inserts_a_hundred_rows_a_statement() {
    let columns = [column("id")];
    let rows: Vec<Vec<Value<'_>>> = (0..201).map(|n| vec![number(&n.to_string())]).collect();
    let out = sql(Dialect::Postgres, &columns, &NO_TABLE, &rows);
    assert_eq!(
        out.matches("INSERT INTO \"public\".\"orders\" (\"id\") VALUES\n")
            .count(),
        3
    );
    assert_eq!(out.matches(";\n").count(), 3);
    assert!(out.starts_with("INSERT INTO \"public\".\"orders\" (\"id\") VALUES\n(0),\n(1),\n"));
    assert!(out.ends_with("(199);\nINSERT INTO \"public\".\"orders\" (\"id\") VALUES\n(200);\n"));
    assert_eq!(sql(Dialect::Postgres, &columns, &NO_TABLE, &[]), "");
}

#[test]
fn sql_literals_follow_the_dialect() {
    let columns = [
        column("n"),
        column("t"),
        column("b"),
        column("x"),
        column("z"),
        column("q"),
    ];
    let row = vec![
        number("-1.5e3"),
        text("it's a \\ \0 \u{1a} test"),
        Value::Bool(true),
        Value::Bytes(vec![0xca, 0xfe].into()),
        Value::Null,
        number("NaN"),
    ];
    let rows = [row];
    assert_eq!(
        sql(Dialect::Postgres, &columns, &NO_TABLE, &rows),
        "INSERT INTO \"public\".\"orders\" (\"n\", \"t\", \"b\", \"x\", \"z\", \"q\") VALUES\n\
         (-1.5e3, 'it''s a \\ \0 \u{1a} test', TRUE, '\\xcafe'::bytea, NULL, 'NaN');\n"
    );
    assert_eq!(
        sql(Dialect::Mysql, &columns, &NO_TABLE, &rows),
        "INSERT INTO `orders` (`n`, `t`, `b`, `x`, `z`, `q`) VALUES\n\
         (-1.5e3, 'it''s a \\\\ \\0 \\Z test', TRUE, X'cafe', NULL, 'NaN');\n"
    );
    assert_eq!(
        sql(Dialect::Sqlite, &columns, &NO_TABLE, &rows),
        "INSERT INTO \"public\".\"orders\" (\"n\", \"t\", \"b\", \"x\", \"z\", \"q\") VALUES\n\
         (-1.5e3, 'it''s a \\ \0 \u{1a} test', 1, X'cafe', NULL, 'NaN');\n"
    );
}

#[test]
fn a_negative_zero_keeps_its_sign_in_sql() {
    let rows = [vec![
        number("-0"),
        number("-0.0e5"),
        number("0"),
        number("-0.1"),
    ]];
    let columns = [column("a"), column("b"), column("c"), column("d")];
    let out = sql(Dialect::Postgres, &columns, &NO_TABLE, &rows);
    assert!(out.ends_with("('-0', '-0.0e5', 0, -0.1);\n"), "{out}");
}

#[test]
fn sql_names_are_quoted_and_the_schema_kept_where_it_tells() {
    let table = |schema: &str| Table {
        schema: Some(schema.to_owned()),
        name: "my \"t\"".to_owned(),
    };
    let head = |dialect, schema: &str| {
        let table = table(schema);
        let into = Insert {
            table: Some(&table),
            generated: &NO_TABLE,
            dialect,
        };
        let out = written(Format::Sql, &[column("a`b")], into, &[vec![Value::Null]]);
        out.lines().next().unwrap_or_default().to_owned()
    };
    assert_eq!(
        head(Dialect::Postgres, "s"),
        "INSERT INTO \"s\".\"my \"\"t\"\"\" (\"a`b\") VALUES"
    );
    assert_eq!(
        head(Dialect::Sqlite, "main"),
        "INSERT INTO \"my \"\"t\"\"\" (\"a`b\") VALUES"
    );
    assert_eq!(
        head(Dialect::Sqlite, "other"),
        "INSERT INTO \"other\".\"my \"\"t\"\"\" (\"a`b\") VALUES"
    );
    assert_eq!(
        head(Dialect::Mysql, "shop"),
        "INSERT INTO `my \"t\"` (`a``b`) VALUES"
    );
}

#[test]
fn generated_columns_are_left_out_and_identities_overridden() {
    let columns = [
        of_table("id", "orders"),
        of_table("total", "orders"),
        of_table("total", "lines"),
    ];
    let generated = Generated {
        generated: BTreeSet::from(["total".to_owned()]),
        identity: BTreeSet::from(["id".to_owned()]),
    };
    let rows = [vec![number("1"), number("2"), number("3")]];
    assert_eq!(
        sql(Dialect::Postgres, &columns, &generated, &rows),
        "INSERT INTO \"public\".\"orders\" (\"id\", \"total\") OVERRIDING SYSTEM VALUE VALUES\n(1, 3);\n"
    );
    assert_eq!(
        sql(Dialect::Mysql, &columns, &generated, &rows),
        "INSERT INTO `orders` (`id`, `total`) VALUES\n(1, 3);\n"
    );
    let csv = Insert {
        table: None,
        generated: &generated,
        dialect: Dialect::Postgres,
    };
    assert_eq!(
        written(Format::Csv, &columns, csv, &rows),
        "id,total,total\r\n1,2,3\r\n"
    );
}

#[test]
fn sql_takes_the_table_every_column_is_of() {
    let export = |format, table| Export {
        sql: Sql("select".to_owned()),
        format,
        path: PathBuf::from("/x"),
        replace: false,
        table,
    };
    let same = [of_table("a", "orders"), of_table("b", "orders")];
    assert_eq!(table(&export(Format::Sql, None), &same), Ok(Some(orders())));
    assert_eq!(table(&export(Format::Csv, None), &same), Ok(None));
    let given = Table {
        schema: None,
        name: "given".to_owned(),
    };
    assert_eq!(
        table(&export(Format::Sql, Some(given.clone())), &[column("x")]),
        Ok(Some(given))
    );
    for mixed in [
        vec![of_table("a", "orders"), of_table("b", "lines")],
        vec![of_table("a", "orders"), column("count")],
        vec![column("count")],
    ] {
        assert_eq!(
            table(&export(Format::Sql, None), &mixed).map_err(|error| error.message),
            Err(
                "SQL export needs every column from one table; CSV, TSV and JSON take any query"
                    .to_owned()
            )
        );
    }
}

#[test]
fn only_one_statement_that_reads_rows_is_a_query() {
    for query in [
        "select 1",
        "WITH a AS (SELECT 1) SELECT * FROM a",
        "(select 1)",
        "values (1)",
        "table t;",
    ] {
        assert!(is_query(query, Dialect::Postgres), "{query}");
    }
    for other in [
        "update t set a = 1",
        "select 1; select 2",
        "",
        "-- select",
        "show tables",
    ] {
        assert!(!is_query(other, Dialect::Mysql), "{other}");
    }
}

#[test]
fn hex_text_reads_back_as_bytes() {
    assert_eq!(hex_bytes("\\x00ffAb"), Some(vec![0, 255, 0xab]));
    assert_eq!(hex_bytes("\\x"), Some(Vec::new()));
    for bad in ["00ff", "\\x0", "\\xzz", "\\x0g"] {
        assert_eq!(hex_bytes(bad), None, "{bad}");
    }
}

fn csv_cell(value: &Value<'_>) -> String {
    match value {
        Value::Null => String::new(),
        Value::Text(text) | Value::Number(text) | Value::Json(text) => text.to_string(),
        Value::Bool(yes) => yes.to_string(),
        Value::Bytes(bytes) => format!("\\x{}", hex(bytes)),
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = Vec::new();
    write_hex(&mut out, bytes).unwrap_or_else(|err| panic!("{err}"));
    String::from_utf8(out).unwrap_or_default()
}

fn tsv_unescape(field: &str) -> Option<String> {
    if field == "\\N" {
        return None;
    }
    let mut out = String::new();
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next() {
            Some('t') => '\t',
            Some('n') => '\n',
            Some('r') => '\r',
            Some('\\') => '\\',
            other => panic!("{other:?}"),
        });
    }
    Some(out)
}

fn any_value() -> impl Strategy<Value = Value<'static>> {
    prop_oneof![
        Just(Value::Null),
        "(?s).{0,12}".prop_map(|text| Value::Text(text.into())),
        "[\"',\t\r\n\\\\a ]{0,6}".prop_map(|text| Value::Text(text.into())),
        any::<i64>().prop_map(|n| Value::Number(n.to_string().into())),
        any::<bool>().prop_map(Value::Bool),
        proptest::collection::vec(any::<u8>(), 0..8).prop_map(|bytes| Value::Bytes(bytes.into())),
    ]
}

fn any_rows() -> impl Strategy<Value = Vec<Vec<Value<'static>>>> {
    (1_usize..4).prop_flat_map(|width| {
        proptest::collection::vec(proptest::collection::vec(any_value(), width), 0..6)
    })
}

fn names(width: usize) -> Vec<String> {
    (0..width).map(|n| format!("c{n}")).collect()
}

proptest! {
    #[test]
    fn csv_reads_back_as_written(rows in any_rows()) {
        let width = rows.first().map_or(1, Vec::len);
        let names = names(width);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let out = plain(Format::Csv, &names, &rows);
        let mut reader = ::csv::ReaderBuilder::new().has_headers(true).from_reader(out.as_bytes());
        let read: Vec<Vec<String>> = reader
            .records()
            .map(|record| record.map(|record| record.iter().map(str::to_owned).collect()))
            .collect::<Result<_, _>>()
            .unwrap_or_else(|err| panic!("{err}"));
        // A lone NULL is an empty line, which COPY reads as NULL and the
        // csv crate skips.
        let expected: Vec<Vec<String>> = rows
            .iter()
            .filter(|row| row.as_slice() != [Value::Null])
            .map(|row| row.iter().map(csv_cell).collect())
            .collect();
        prop_assert_eq!(read, expected);
        for row in rows.iter().filter(|row| row.len() == 1) {
            let alone = plain(Format::Csv, &names, std::slice::from_ref(row));
            let record = alone.strip_prefix("c0\r\n").unwrap_or(&alone);
            prop_assert_eq!(record == "\"\"\r\n", row[0] == text(""));
        }
    }

    #[test]
    fn tsv_reads_back_as_written(rows in any_rows()) {
        let width = rows.first().map_or(1, Vec::len);
        let names = names(width);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let out = plain(Format::Tsv, &names, &rows);
        let read: Vec<Vec<Option<String>>> = out
            .lines()
            .skip(1)
            .map(|line| line.split('\t').map(tsv_unescape).collect())
            .collect();
        let expected: Vec<Vec<Option<String>>> = rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|value| match value {
                        Value::Null => None,
                        Value::Bytes(bytes) => Some(format!("\\x{}", hex(bytes))),
                        value => Some(csv_cell(value)),
                    })
                    .collect()
            })
            .collect();
        prop_assert_eq!(read, expected);
    }

    #[test]
    fn json_reads_back_as_written(rows in any_rows(), lines in any::<bool>()) {
        use base64::Engine as _;

        let width = rows.first().map_or(1, Vec::len);
        let names = names(width);
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let format = if lines { Format::Jsonl } else { Format::Json };
        let out = plain(format, &name_refs, &rows);
        let read: Vec<serde_json::Value> = if lines {
            out.lines()
                .map(|line| serde_json::from_str(line).unwrap_or_else(|err| panic!("{err}")))
                .collect()
        } else {
            serde_json::from_str(&out).unwrap_or_else(|err| panic!("{err}"))
        };
        let expected: Vec<serde_json::Value> = rows
            .iter()
            .map(|row| {
                let object = names.iter().zip(row).map(|(name, value)| {
                    let value = match value {
                        Value::Null => serde_json::Value::Null,
                        Value::Bool(yes) => serde_json::Value::Bool(*yes),
                        Value::Number(text) => match text.parse::<i64>() {
                            Ok(n) if n.unsigned_abs() <= 1 << 53 => n.into(),
                            _ => serde_json::Value::String(text.to_string()),
                        },
                        Value::Bytes(bytes) => base64::engine::general_purpose::STANDARD
                            .encode(bytes)
                            .into(),
                        Value::Text(text) | Value::Json(text) => text.to_string().into(),
                    };
                    (name.clone(), value)
                });
                serde_json::Value::Object(object.collect())
            })
            .collect();
        prop_assert_eq!(read, expected);
    }
}

/// A file that fills its disk after `room` bytes.
struct Full {
    file: NamedTempFile,
    room: usize,
}

impl Write for Full {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > self.room {
            return Err(io::Error::from_raw_os_error(28));
        }
        self.room -= buf.len();
        self.file.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Sink for Full {
    fn place(self, path: &Path, replace: bool) -> Result<(), Error> {
        self.file.place(path, replace)
    }
}

/// Exports rows of 1 KiB into a disk with room for 100 KiB.
fn serve_full(target: &Target, _: Access, mailbox: &Mailbox) {
    let Target::Sqlite { path: dir } = target else {
        return;
    };
    mailbox.opened("full".to_owned());
    while let Some(mail) = mailbox.next() {
        let Mail::Export { run, export } = mail else {
            continue;
        };
        let columns = [column("value")];
        let into = Insert {
            table: None,
            generated: &NO_TABLE,
            dialect: Dialect::Sqlite,
        };
        let full = |path: &Path| {
            assert_eq!(path.parent(), Some(dir.as_path()));
            Ok(Full {
                file: temporary(path)?,
                room: 100 * 1024,
            })
        };
        let ended = match Run::start_with(mailbox, run, &export, (&columns, into), full) {
            Err(error) => error,
            Ok(mut writing) => {
                let value = text(&"x".repeat(1024));
                let stopped =
                    (0..10_000).find_map(|_| writing.row(std::slice::from_ref(&value)).err());
                match stopped {
                    Some(Stop::Failed(error)) => error,
                    other => panic!("{other:?}"),
                }
            }
        };
        mailbox.end(
            run,
            &FromHelper::Failed {
                of: Of::Run(run),
                error: ended,
            },
        );
    }
}

fn got(frames: &Receiver<Vec<u8>>) -> FromHelper {
    let frame = frames
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|err| panic!("{err}"));
    decode(&frame[4..]).unwrap_or_else(|err| panic!("{err}"))
}

#[test]
fn a_full_disk_ends_the_export_and_leaves_no_file() {
    let dir = tempfile::tempdir().unwrap_or_else(|err| panic!("{err}"));
    let (sender, frames) = channel();
    let mut sessions = Sessions::new(Out::new(sender), Keyring::new(Desktop), serve_full);
    let session = SessionId(1);
    sessions.take(ToHelper::Open {
        session,
        target: Target::Sqlite {
            path: dir.path().to_owned(),
        },
        access: Access::default(),
    });
    assert!(matches!(got(&frames), FromHelper::Opened { .. }));
    let run = RunId(1);
    sessions.take(ToHelper::Export {
        session,
        run,
        export: Export {
            sql: Sql("select".to_owned()),
            format: Format::Csv,
            path: dir.path().join("orders.csv"),
            replace: false,
            table: None,
        },
    });
    let message = loop {
        match got(&frames) {
            FromHelper::Exporting { .. } => {}
            FromHelper::Failed {
                of: Of::Run(of),
                error,
            } if of == run => break error.message,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(
        message,
        format!(
            "cannot write orders.csv: {}",
            io::Error::from_raw_os_error(28)
        )
    );
    let left: Vec<_> = fs::read_dir(dir.path())
        .unwrap_or_else(|err| panic!("{err}"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

fn exported(dir: &Path, replace: bool) -> Result<(), Error> {
    let path = dir.join("out.csv");
    let mut file = temporary(&path).map_err(|err| Error::new(err.to_string()))?;
    let mode = fs::metadata(file.path()).map_or(0, |meta| meta.permissions().mode() & 0o777);
    assert_eq!(mode, 0o600, "while written");
    file.write_all(b"new")
        .map_err(|err| Error::new(err.to_string()))?;
    file.place(&path, replace)
}

#[test]
fn a_replaced_file_keeps_its_mode_and_a_new_one_takes_the_umask_s() {
    let dir = tempfile::tempdir().unwrap_or_else(|err| panic!("{err}"));
    let path = dir.path().join("out.csv");
    assert_eq!(exported(dir.path(), false), Ok(()));
    let mode =
        |path: &Path| fs::metadata(path).map_or(0, |meta| meta.permissions().mode() & 0o7777);
    assert_eq!(mode(&path), 0o666 & !umask());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640))
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(exported(dir.path(), true), Ok(()));
    assert_eq!(mode(&path), 0o640);
    assert_eq!(fs::read(&path).unwrap_or_default(), b"new");
    assert_eq!(
        exported(dir.path(), false).map_err(|error| error.message),
        Err("out.csv was made meanwhile; export again to replace it".to_owned())
    );
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap_or_else(|err| panic!("{err}"))
        .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
        .collect();
    assert_eq!(names, ["out.csv"]);
}

#[test]
fn the_umask_is_read_without_changing_it() {
    let first = umask();
    assert_eq!(umask(), first);
    assert_eq!(first & !0o777, 0);
}
