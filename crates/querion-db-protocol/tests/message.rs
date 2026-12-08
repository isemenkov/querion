use std::ffi::OsString;
use std::fmt::Debug;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use proptest::prelude::*;
use querion_db_protocol::{
    Access, Address, Answer, Apply, AskId, BYTES_LIMIT, Cell, Change, Class, ClientCertificate,
    Column, ColumnInfo, Commit, Constraints, Datum, Docker, ERROR_LIMIT, EditColumn, Engine, Error,
    Export, FilePath, Format, FromHelper, KeyringDocker, KeyringItem, MAX_FRAME, NAME_LIMIT, Of,
    Origin, PAGE_WEIGHT, ROW_WEIGHT, ReadBack, RunId, Server, SessionId, Set, Sql, TEXT_LIMIT,
    TYPE_LIMIT, Table, Target, TlsMode, ToHelper, Transaction, Tunnel, Value, Way, decode, encode,
    encode_wiped, fit_row, row_weight,
};
use zeroize::Zeroizing;

fn round_trip<T>(message: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + Debug,
{
    let frame = encode(message).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(decode::<T>(&frame[4..]).as_ref(), Ok(message));
}

fn answer(bytes: &[u8]) -> Answer {
    Answer::new(Zeroizing::new(bytes.to_vec()))
}

fn item() -> KeyringItem {
    KeyringItem {
        label: "Querion: shop".to_owned(),
        engine: "postgres".to_owned(),
        host: "127.0.0.1".to_owned(),
        port: "5432".to_owned(),
        user: "shop".to_owned(),
        ssh: "box".to_owned(),
        docker: Some(Box::new(KeyringDocker {
            container: "shop/db".to_owned(),
            context: "far".to_owned(),
        })),
    }
}

fn column() -> Column {
    Column::new(
        "id",
        "INTEGER",
        Class::Number,
        Some(Origin {
            schema: "main".to_owned(),
            table: "t".to_owned(),
            column: "id".to_owned(),
            key: true,
            key_size: 1,
        }),
    )
}

#[test]
fn every_open_round_trips() {
    let session = SessionId(1);
    let odd = PathBuf::from(OsString::from_vec(vec![b'/', 0xff, b'a']));
    for message in [
        ToHelper::Open {
            session,
            target: Target::Sqlite {
                path: "/tmp/ä.db".into(),
            },
            access: Access::default(),
        },
        ToHelper::Open {
            session,
            target: Target::Sqlite { path: odd.clone() },
            access: Access {
                read_only: true,
                commit: Commit::Auto,
            },
        },
        ToHelper::Open {
            session,
            target: Target::Postgres(Server {
                name: "shop".to_owned(),
                host: "/run".to_owned(),
                port: 1,
                user: "me".to_owned(),
                database: None,
                tls: None,
                ca: None,
                client: None,
                keyring: false,
                tunnel: None,
                docker: None,
            }),
            access: Access::default(),
        },
        ToHelper::Open {
            session,
            target: Target::Postgres(Server {
                name: "shop".to_owned(),
                host: "db".to_owned(),
                port: u16::MAX,
                user: "me".to_owned(),
                database: Some("shop".to_owned()),
                tls: Some(TlsMode::Verify),
                ca: Some(FilePath(odd.clone())),
                client: Some(ClientCertificate {
                    cert: FilePath("/a".into()),
                    key: FilePath(odd.clone()),
                }),
                keyring: true,
                tunnel: Some(Tunnel {
                    ssh: "deploy@bastion".to_owned(),
                    socket: odd.clone(),
                }),
                docker: Some(Docker {
                    container: "shop/db".to_owned(),
                    context: Some("far".to_owned()),
                    ways: vec![
                        Way {
                            label: "container address 172.18.0.2, port 5432".to_owned(),
                            address: Address::Tcp {
                                host: "172.18.0.2".to_owned(),
                                port: 5432,
                            },
                        },
                        Way {
                            label: "docker exec relay to port 5432".to_owned(),
                            address: Address::Unix(odd),
                        },
                    ],
                    password: true,
                    network: false,
                }),
            }),
            access: Access::default(),
        },
    ] {
        round_trip(&message);
    }
}

fn apply() -> Apply {
    let text = |text: &str| Datum(text.to_owned());
    Apply {
        table: Table {
            schema: Some("shop".to_owned()),
            name: "orders".to_owned(),
        },
        columns: vec![
            EditColumn {
                name: "id".to_owned(),
                type_name: "integer".to_owned(),
                class: Class::Number,
                key: true,
            },
            EditColumn {
                name: "note".to_owned(),
                type_name: "text".to_owned(),
                class: Class::Text,
                key: false,
            },
        ],
        changes: vec![
            Change::Delete {
                key: vec![text("1")],
            },
            Change::Update {
                key: vec![text("2")],
                set: vec![Set {
                    column: 1,
                    old: None,
                    new: Value::Text(text("'😀\n")),
                }],
            },
            Change::Insert {
                values: vec![(0, Value::Default), (1, Value::Null)],
            },
        ],
        inside: true,
    }
}

#[test]
fn a_datum_is_not_logged() {
    assert_eq!(
        format!("{:?}", Datum("secret".to_owned())),
        "Datum(6 bytes)"
    );
}

#[test]
fn an_origin_without_a_key_size_reads_as_none() {
    let json = r#"{"schema":"s","table":"t","column":"c","key":true}"#;
    let origin: Origin = serde_json::from_str(json).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(origin.key_size, 0);
}

#[test]
fn every_other_request_round_trips() {
    let (session, run) = (SessionId(1), RunId(u64::MAX));
    for message in [
        ToHelper::Hello {
            version: "1.2.3".to_owned(),
        },
        ToHelper::Execute {
            session,
            run,
            sql: Sql("select '😀\n\"'".to_owned()),
        },
        ToHelper::Export {
            session,
            run,
            export: Export {
                sql: Sql("select 1".to_owned()),
                format: Format::Sql,
                path: PathBuf::from(OsString::from_vec(b"/tmp/\xff.sql".to_vec())),
                replace: true,
                table: Some(Table {
                    schema: Some("public".to_owned()),
                    name: "orders".to_owned(),
                }),
            },
        },
        ToHelper::More { run },
        ToHelper::Cancel { run },
        ToHelper::CloseRun { run },
        ToHelper::CloseSession { session },
        ToHelper::Lose {
            session,
            reason: "the ssh connection to bastion ended".to_owned(),
        },
        ToHelper::SetCommit {
            session,
            commit: Commit::Auto,
        },
        ToHelper::Apply {
            session,
            run,
            apply: Box::new(apply()),
        },
        ToHelper::Review {
            run,
            engine: Engine::Mysql,
            apply: Box::new(apply()),
        },
    ] {
        round_trip(&message);
    }
}

#[test]
fn every_answer_round_trips() {
    let (session, run) = (SessionId(1), RunId(u64::MAX));
    for message in [
        FromHelper::Hello {
            version: "1.2.3".to_owned(),
        },
        FromHelper::Opened {
            session,
            server: "SQLite 3".to_owned(),
        },
        FromHelper::Columns {
            run,
            columns: vec![column(), Column::new("", "", Class::Other, None)],
        },
        FromHelper::Rows {
            run,
            rows: vec![
                vec![Cell::Null, Cell::text(b""), Cell::bytes(&[0, 255])],
                Vec::new(),
            ],
            more: true,
        },
        FromHelper::Done {
            run,
            affected: Some(3),
            elapsed_us: 12,
        },
        FromHelper::Cancelled { run },
        FromHelper::Exporting {
            run,
            rows: 1,
            bytes: 2,
            elapsed_us: 3,
        },
        FromHelper::Exported {
            run,
            rows: 3,
            bytes: 4,
            elapsed_us: 5,
        },
        FromHelper::State {
            session,
            transaction: Transaction::Failed,
            commit: Commit::Manual,
        },
        FromHelper::RunClosed {
            run,
            reason: "closed".to_owned(),
        },
        FromHelper::Notice {
            session,
            text: "note".to_owned(),
        },
        FromHelper::Failed {
            of: Of::Session(session),
            error: Error::new("no"),
        },
        FromHelper::Failed {
            of: Of::Run(run),
            error: Error {
                message: "no".to_owned(),
                code: Some("1".to_owned()),
                position: Some(4),
                detail: Some("d".to_owned()),
                hint: Some("h".to_owned()),
            },
        },
        FromHelper::SessionClosed {
            session,
            reason: "gone".to_owned(),
        },
        FromHelper::Lost {
            session,
            reason: "gone".to_owned(),
        },
        FromHelper::Connecting { session },
        FromHelper::Applied {
            run,
            rows: vec![ReadBack {
                change: 1,
                cells: vec![Cell::Null, Cell::text(b"x")],
            }],
        },
        FromHelper::NotApplied {
            run,
            change: Some(2),
            error: Error::new("row changed or deleted on the server since it was read"),
        },
        FromHelper::NotApplied {
            run,
            change: None,
            error: Error::new("no"),
        },
        FromHelper::Review {
            run,
            sql: "DELETE FROM \"t\" WHERE \"id\" = $1".to_owned(),
        },
    ] {
        round_trip(&message);
    }
}

#[test]
fn debug_shows_no_statement_and_no_value() {
    let execute = ToHelper::Execute {
        session: SessionId(1),
        run: RunId(2),
        sql: Sql("select hunter2".to_owned()),
    };
    assert_eq!(
        format!("{execute:?}"),
        "Execute { session: SessionId(1), run: RunId(2), sql: Sql(14 bytes) }"
    );
    let rows = FromHelper::Rows {
        run: RunId(2),
        rows: vec![vec![
            Cell::Null,
            Cell::text(b"hunter2"),
            Cell::bytes(&[7; BYTES_LIMIT + 1]),
        ]],
        more: false,
    };
    assert_eq!(
        format!("{rows:?}"),
        "Rows { run: RunId(2), rows: [[Null, Text(7 bytes), Bytes(4096 of 4097 bytes)]], more: false }"
    );
    let failed = FromHelper::Failed {
        of: Of::Run(RunId(2)),
        error: Error::new("no such column: hunter2").at("select hunter2", 7),
    };
    assert_eq!(
        format!("{failed:?}"),
        "Failed { of: Run(RunId(2)), error: Error { code: None, position: Some(7), .. } }"
    );
}

#[test]
fn text_is_cut_on_a_char_boundary_with_its_whole_length() {
    let whole = "a".repeat(TEXT_LIMIT);
    assert_eq!(
        Cell::text(whole.as_bytes()),
        Cell::Text {
            text: whole.clone(),
            full: None,
        }
    );
    for (tail, kept) in [
        ("b", TEXT_LIMIT),
        ("ä", TEXT_LIMIT - 1),
        ("😀", TEXT_LIMIT - 3),
    ] {
        let head = "a".repeat(kept);
        let long = format!("{head}{tail}z");
        assert_eq!(
            Cell::text(long.as_bytes()),
            Cell::Text {
                text: if tail == "b" { whole.clone() } else { head },
                full: Some(long.len() as u64),
            },
            "{tail}"
        );
    }
}

#[test]
fn text_that_is_not_utf8_stays_under_the_limit() {
    assert_eq!(
        Cell::text(b"a\xffb"),
        Cell::Text {
            text: "a\u{fffd}b".to_owned(),
            full: None,
        }
    );
    for byte in [0xff_u8, 0x80] {
        let Cell::Text { text, full } = Cell::text(&vec![byte; TEXT_LIMIT]) else {
            panic!("not text");
        };
        assert!(text.len() <= TEXT_LIMIT, "{}", text.len());
        assert!(text.chars().all(|c| c == '\u{fffd}'));
        assert_eq!(full, Some(TEXT_LIMIT as u64));
    }
}

#[test]
fn bytes_are_cut_with_their_whole_length() {
    assert_eq!(
        Cell::bytes(&[1; BYTES_LIMIT]),
        Cell::Bytes {
            head: vec![1; BYTES_LIMIT],
            full: None,
        }
    );
    assert_eq!(
        Cell::bytes(&[1; BYTES_LIMIT + 1]),
        Cell::Bytes {
            head: vec![1; BYTES_LIMIT],
            full: Some(BYTES_LIMIT as u64 + 1),
        }
    );
}

#[test]
fn a_wide_row_loses_the_ends_of_its_longest_cells() {
    let mut row = vec![Cell::text(&vec![1; TEXT_LIMIT]); 100];
    row.push(Cell::text(b"short"));
    row.push(Cell::Null);
    row.push(Cell::bytes(&[2; BYTES_LIMIT]));
    let before = row.clone();
    fit_row(&mut row);
    assert!(row_weight(&row) <= ROW_WEIGHT);
    assert!(row_weight(&row) + row.len() > ROW_WEIGHT, "cut too far");
    assert_eq!(row[100..], before[100..]);
    for cell in &row[..100] {
        let Cell::Text { text, full } = cell else {
            panic!("not text");
        };
        assert!(text.len() > BYTES_LIMIT && text.len() < TEXT_LIMIT);
        assert_eq!(*full, Some(TEXT_LIMIT as u64));
    }
    let fitted = row.clone();
    fit_row(&mut row);
    assert_eq!(row, fitted);
}

#[test]
fn a_cell_cut_twice_keeps_its_first_length() {
    let mut row = vec![Cell::text(&vec![b'a'; TEXT_LIMIT * 2]); 100];
    fit_row(&mut row);
    for cell in row {
        let Cell::Text { full, .. } = cell else {
            panic!("not text");
        };
        assert_eq!(full, Some(TEXT_LIMIT as u64 * 2));
    }
}

#[test]
fn bytes_are_cut_in_a_row_of_many() {
    let mut row = vec![Cell::bytes(&[255; BYTES_LIMIT]); 2000];
    fit_row(&mut row);
    assert!(row_weight(&row) <= ROW_WEIGHT);
    for cell in row {
        let Cell::Bytes { head, full } = cell else {
            panic!("not bytes");
        };
        assert!(head.len() < BYTES_LIMIT);
        assert_eq!(full, Some(BYTES_LIMIT as u64));
    }
}

#[test]
fn the_heaviest_page_fits_a_frame() {
    let mut row = vec![Cell::text(&vec![1; TEXT_LIMIT]); 2000];
    fit_row(&mut row);
    let filler = vec![Cell::text(&vec![1; TEXT_LIMIT]); PAGE_WEIGHT / TEXT_LIMIT];
    let page = FromHelper::Rows {
        run: RunId(u64::MAX),
        rows: vec![filler, row],
        more: true,
    };
    let frame = encode(&page).unwrap_or_else(|err| panic!("{err}"));
    assert!(frame.len() <= MAX_FRAME);
}

#[test]
fn over_long_names_are_cut_and_their_origin_dropped() {
    let long = "n".repeat(NAME_LIMIT + 1);
    let origin = |table: &str| {
        Some(Origin {
            schema: "main".to_owned(),
            table: table.to_owned(),
            column: "c".to_owned(),
            key: false,
            key_size: 0,
        })
    };
    let column = Column::new(&long, &long, Class::Text, origin(&long));
    assert_eq!(column.name.len(), NAME_LIMIT);
    assert_eq!(column.type_name.len(), TYPE_LIMIT);
    assert_eq!(column.origin, None);
    let exact = &long[..NAME_LIMIT];
    let column = Column::new(exact, "", Class::Text, origin(exact));
    assert_eq!(column.name, exact);
    assert_eq!(column.origin, origin(exact));
}

#[test]
fn the_limits_are_their_sizes() {
    assert_eq!(PAGE_WEIGHT, 1_048_576);
    let exact = |last: usize| {
        let mut row = vec![Cell::text(&vec![1; 65_496]); 63];
        row.push(Cell::text(&vec![1; last]));
        row
    };
    let mut row = exact(65_496);
    assert_eq!(row_weight(&row), 4_194_304);
    fit_row(&mut row);
    assert_eq!(row, exact(65_496));
    let mut row = exact(65_497);
    fit_row(&mut row);
    assert_eq!(row_weight(&row), 4_194_304);
    let long = Error::new("e".repeat(65_537));
    assert_eq!(long.message.len(), 65_536);
}

#[test]
fn errors_point_at_chars_and_stay_short() {
    let error = Error::new("near").with_code("1").at("sélect x", 4);
    assert_eq!(error.position, Some(3));
    assert_eq!(error.code.as_deref(), Some("1"));
    assert_eq!(Error::new("x").at("ab", 99).position, Some(2));
    let long = Error::new("e".repeat(ERROR_LIMIT + 1));
    assert_eq!(long.message.len(), ERROR_LIMIT);
}

proptest! {
    #[test]
    fn a_text_cell_is_a_prefix_within_the_limit(text in "[aä😀]{0,20}", times in 0_usize..3000) {
        let value = text.repeat(times);
        let Cell::Text { text: kept, full } = Cell::text(value.as_bytes()) else {
            panic!("not text");
        };
        prop_assert!(value.starts_with(&kept));
        prop_assert!(kept.len() <= TEXT_LIMIT);
        prop_assert!(kept.len() + 4 > TEXT_LIMIT.min(value.len()));
        prop_assert_eq!(full, (kept.len() < value.len()).then_some(value.len() as u64));
    }
}

#[test]
fn every_message_of_passwords_round_trips() {
    let session = SessionId(1);
    for message in [
        ToHelper::Answer {
            ask: AskId(3),
            answer: Some(answer(b"a\"\\\n\xff\0")),
        },
        ToHelper::Answer {
            ask: AskId(3),
            answer: Some(answer(b"")),
        },
        ToHelper::Answer {
            ask: AskId(3),
            answer: None,
        },
        ToHelper::Kept {
            ask: AskId(4),
            keep: true,
        },
        ToHelper::Passwords,
        ToHelper::Forget { item: item() },
        ToHelper::Store {
            item: item(),
            password: answer(b"p\xff"),
        },
        ToHelper::Has { item: item() },
        ToHelper::Ways {
            session,
            ways: vec![Way {
                label: "published port ::1, port 5433".to_owned(),
                address: Address::Tcp {
                    host: "::1".to_owned(),
                    port: 5433,
                },
            }],
        },
    ] {
        round_trip(&message);
    }
    for message in [
        FromHelper::Secret {
            ask: AskId(3),
            session,
            prompt: "password for shop@shop: ".to_owned(),
        },
        FromHelper::Keep {
            ask: AskId(4),
            session,
        },
        FromHelper::ContainerPassword {
            ask: AskId(5),
            session,
            user: "shop".to_owned(),
        },
        FromHelper::Passwords {
            items: vec![item(), KeyringItem::default()],
        },
        FromHelper::Forgotten { item: item() },
        FromHelper::KeyringFailed {
            error: Error::new("no"),
        },
        FromHelper::Stored {
            item: item(),
            error: None,
        },
        FromHelper::Stored {
            item: item(),
            error: Some("no keyring is running".to_owned()),
        },
        FromHelper::Has {
            item: item(),
            kept: Some(true),
        },
        FromHelper::Has {
            item: item(),
            kept: None,
        },
    ] {
        round_trip(&message);
    }
}

#[test]
fn an_answer_is_hexadecimal_and_hidden_in_debug() {
    let message = ToHelper::Answer {
        ask: AskId(1),
        answer: Some(answer(b"hunter2\xff")),
    };
    let frame = encode_wiped(&message).unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        std::str::from_utf8(&frame[4..]),
        Ok(r#"{"Answer":{"ask":1,"answer":"68756e74657232ff"}}"#)
    );
    assert_eq!(
        format!("{message:?}"),
        "Answer { ask: AskId(1), answer: Some(Answer(..)) }"
    );
    let store = ToHelper::Store {
        item: KeyringItem::default(),
        password: answer(b"hunter2"),
    };
    assert!(!format!("{store:?}").contains("hunter2"));
    assert_eq!(*answer(b"x").into_bytes(), b"x");
}

#[test]
fn what_is_not_hexadecimal_is_no_answer() {
    for text in ["\"6\"", "\"6g\"", "\"6A\"", "\"é\"", "7", "null"] {
        assert!(decode::<Answer>(text.as_bytes()).is_err(), "{text}");
    }
    let err = serde_json::from_str::<Answer>("7")
        .err()
        .map_or_default(|err| err.to_string());
    assert!(err.contains("expected an answer"), "{err}");
}

#[test]
fn each_format_is_named_by_its_extension() {
    let names: Vec<&str> = Format::ALL
        .iter()
        .map(|format| format.extension())
        .collect();
    assert_eq!(names, ["csv", "tsv", "json", "jsonl", "sql"]);
}

#[test]
fn a_columns_constraints_are_its_own_fields() {
    let info = ColumnInfo {
        type_name: "int".to_owned(),
        default: None,
        generated: false,
        constraints: Constraints {
            not_null: true,
            primary: true,
            foreign: false,
        },
    };
    assert_eq!(
        serde_json::to_string(&info).ok().as_deref(),
        Some(
            r#"{"type_name":"int","default":null,"generated":false,"not_null":true,"primary":true,"foreign":false}"#
        )
    );
}
