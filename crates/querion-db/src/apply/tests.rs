use querion_db_protocol::{Apply, Change, Class, Datum, EditColumn, Engine, Set, Table, Value};

use super::*;

fn column(name: &str, type_name: &str, class: Class, key: bool) -> EditColumn {
    EditColumn {
        name: name.to_owned(),
        type_name: type_name.to_owned(),
        class,
        key,
    }
}

fn text(value: &str) -> Datum {
    Datum(value.to_owned())
}

fn orders(changes: Vec<Change>) -> Apply {
    Apply {
        table: Table {
            schema: Some("shop".to_owned()),
            name: "orders".to_owned(),
        },
        columns: vec![
            column("id", "integer", Class::Number, true),
            column("note", "text", Class::Text, false),
            column("price", "double precision", Class::Number, false),
        ],
        changes,
        inside: false,
    }
}

fn sql(engine: Engine, apply: &Apply) -> Vec<(String, Vec<String>)> {
    statements(engine, apply)
        .unwrap_or_else(|err| panic!("{}", err.message))
        .into_iter()
        .map(|statement| (statement.sql, statement.params))
        .collect()
}

fn update(key: &str, column: u32, old: Option<&str>, new: Value) -> Change {
    Change::Update {
        key: vec![text(key)],
        set: vec![Set {
            column,
            old: old.map(text),
            new,
        }],
    }
}

#[test]
fn deletes_go_first_then_updates_then_inserts() {
    let apply = orders(vec![
        Change::Insert {
            values: vec![(1, Value::Text(text("new")))],
        },
        update("2", 1, Some("old"), Value::Text(text("x"))),
        Change::Delete {
            key: vec![text("3")],
        },
    ]);
    let kinds: Vec<(Kind, u32)> = statements(Engine::Postgres, &apply)
        .unwrap_or_else(|err| panic!("{}", err.message))
        .iter()
        .map(|statement| (statement.kind, statement.change))
        .collect();
    assert_eq!(
        kinds,
        [(Kind::Delete, 2), (Kind::Update, 1), (Kind::Insert, 0)]
    );
}

#[test]
fn an_update_finds_its_row_by_the_key_and_the_old_value() {
    let apply = orders(vec![update("2", 1, Some("it's"), Value::Text(text("x")))]);
    let returned = "CASE WHEN pg_catalog.num_nulls(\"id\") = 1 THEN NULL \
                    ELSE pg_catalog.format('%s', \"id\") END";
    let [(postgres, params)] = sql(Engine::Postgres, &apply)
        .try_into()
        .unwrap_or_else(|got| panic!("{got:?}"));
    assert!(
        postgres.starts_with(
            "UPDATE \"shop\".\"orders\" SET \"note\" = $1 WHERE \"id\" = $2 \
             AND \"note\" IS NOT DISTINCT FROM $3 RETURNING "
        ),
        "{postgres}"
    );
    assert!(postgres.contains(returned), "{postgres}");
    assert_eq!(params, ["x", "2", "it's"]);
    assert_eq!(
        sql(Engine::Mysql, &apply),
        [(
            "UPDATE `shop`.`orders` SET `note` = ? WHERE `id` = ? AND `note` <=> ?".to_owned(),
            vec!["x".to_owned(), "2".to_owned(), "it's".to_owned()],
        )]
    );
    let [(sqlite, _)] = sql(Engine::Sqlite, &apply)
        .try_into()
        .unwrap_or_else(|got| panic!("{got:?}"));
    assert!(
        sqlite.starts_with(
            "UPDATE \"shop\".\"orders\" SET \"note\" = ? WHERE \"id\" = ? \
             AND CAST(\"note\" AS TEXT) IS ? RETURNING \"id\", \"note\", \"price\""
        ),
        "{sqlite}"
    );
}

#[test]
fn null_is_written_and_never_bound() {
    let apply = orders(vec![update("2", 1, None, Value::Null)]);
    assert_eq!(
        sql(Engine::Mysql, &apply),
        [(
            "UPDATE `shop`.`orders` SET `note` = NULL WHERE `id` = ? AND `note` IS NULL".to_owned(),
            vec!["2".to_owned()],
        )]
    );
}

#[test]
fn a_float_is_found_by_the_key_alone_and_said_so() {
    let apply = orders(vec![update("2", 2, Some("1.5"), Value::Text(text("2")))]);
    let found = statements(Engine::Mysql, &apply).unwrap_or_else(|err| panic!("{}", err.message));
    assert_eq!(
        found[0].sql,
        "UPDATE `shop`.`orders` SET `price` = ? WHERE `id` = ?"
    );
    assert_eq!(found[0].loose, ["price"]);
    let review = review(Engine::Mysql, &apply).unwrap_or_else(|err| panic!("{}", err.message));
    assert!(review.contains("`price` is not compared"), "{review}");
}

#[test]
fn a_changed_key_is_found_by_its_old_value_and_read_back_by_its_new() {
    let apply = orders(vec![update("2", 0, Some("2"), Value::Text(text("7")))]);
    let found =
        statements(Engine::Postgres, &apply).unwrap_or_else(|err| panic!("{}", err.message));
    assert!(
        found[0]
            .sql
            .starts_with("UPDATE \"shop\".\"orders\" SET \"id\" = $1 WHERE \"id\" = $2 RETURNING"),
        "{}",
        found[0].sql
    );
    assert_eq!(found[0].key_after, [Some("7".to_owned())]);
}

#[test]
fn an_insert_leaves_defaults_out() {
    let apply = orders(vec![
        Change::Insert {
            values: vec![(0, Value::Default), (1, Value::Text(text("n")))],
        },
        Change::Insert {
            values: vec![(0, Value::Default)],
        },
    ]);
    let found = sql(Engine::Mysql, &apply);
    assert_eq!(
        found[0].0,
        "INSERT INTO `shop`.`orders` (`note`) VALUES (?)"
    );
    assert_eq!(found[1].0, "INSERT INTO `shop`.`orders` () VALUES ()");
    let found = sql(Engine::Postgres, &apply);
    assert!(
        found[1]
            .0
            .starts_with("INSERT INTO \"shop\".\"orders\" DEFAULT VALUES RETURNING"),
        "{}",
        found[1].0
    );
}

#[test]
fn sqlite_cannot_set_a_default_in_an_update() {
    let apply = orders(vec![update("2", 1, None, Value::Default)]);
    assert!(statements(Engine::Sqlite, &apply).is_err());
    assert!(statements(Engine::Postgres, &apply).is_ok());
}

#[test]
fn an_untyped_sqlite_key_compares_as_text() {
    let mut apply = orders(vec![Change::Delete {
        key: vec![text("5")],
    }]);
    apply.columns[0].type_name = String::new();
    assert_eq!(
        sql(Engine::Sqlite, &apply)[0].0,
        "DELETE FROM \"shop\".\"orders\" WHERE CAST(\"id\" AS TEXT) = ?"
    );
}

#[test]
fn odd_names_are_quoted() {
    let mut apply = orders(vec![Change::Delete {
        key: vec![text("1")],
    }]);
    apply.table.name = "or\"d`ers".to_owned();
    apply.columns[0].name = "i\"d".to_owned();
    assert_eq!(
        sql(Engine::Postgres, &apply)[0].0,
        "DELETE FROM \"shop\".\"or\"\"d`ers\" WHERE \"i\"\"d\" = $1"
    );
    assert_eq!(
        sql(Engine::Mysql, &apply)[0].0,
        "DELETE FROM `shop`.`or\"d``ers` WHERE `i\"d` = ?"
    );
}

#[test]
fn no_value_is_in_a_statement() {
    let value = "'); DROP TABLE orders; --";
    let apply = orders(vec![
        update(value, 1, Some(value), Value::Text(text(value))),
        Change::Insert {
            values: vec![(1, Value::Text(text(value)))],
        },
        Change::Delete {
            key: vec![text(value)],
        },
    ]);
    for engine in [Engine::Postgres, Engine::Mysql, Engine::Sqlite] {
        for (sql, params) in sql(engine, &apply) {
            assert!(!sql.contains("DROP"), "{sql}");
            assert!(params.iter().all(|param| param == value));
        }
    }
}

#[test]
fn a_change_that_does_not_fit_the_table_is_refused() {
    let wrong_key = orders(vec![Change::Delete { key: Vec::new() }]);
    assert!(statements(Engine::Postgres, &wrong_key).is_err());
    let no_column = orders(vec![update("1", 9, None, Value::Null)]);
    assert!(statements(Engine::Postgres, &no_column).is_err());
    let nothing_set = orders(vec![Change::Update {
        key: vec![text("1")],
        set: Vec::new(),
    }]);
    assert!(statements(Engine::Postgres, &nothing_set).is_err());
}

#[test]
fn the_review_shows_each_statement_with_its_values() {
    let mut apply = orders(vec![
        update("2", 1, Some("a\nb"), Value::Text(text("it's"))),
        Change::Delete {
            key: vec![text("3")],
        },
    ]);
    apply.inside = true;
    let review = review(Engine::Postgres, &apply).unwrap_or_else(|err| panic!("{}", err.message));
    let lines: Vec<&str> = review.lines().collect();
    assert_eq!(
        lines[0],
        "-- 1 update, 1 delete to \"shop\".\"orders\", under savepoint querion_apply of the open \
         transaction, which stays open; each must change exactly one row"
    );
    assert!(lines.contains(&"DELETE FROM \"shop\".\"orders\" WHERE \"id\" = $1;"));
    assert!(lines.contains(&"-- $1 = '3'"));
    assert!(
        lines.contains(&"-- $1 = 'it''s', $2 = '2', $3 = 'a⏎b'"),
        "{review}"
    );
}

#[test]
fn a_statement_must_change_one_row() {
    let apply = orders(vec![Change::Delete {
        key: vec![text("1")],
    }]);
    let found =
        statements(Engine::Postgres, &apply).unwrap_or_else(|err| panic!("{}", err.message));
    assert_eq!(one_row(&found[0], 1), Ok(()));
    assert_eq!(
        one_row(&found[0], 0).map_err(|failure| failure.error.message),
        Err(CONFLICT.to_owned())
    );
    assert!(one_row(&found[0], 2).is_err());
}

#[test]
fn changes_are_refused_by_the_transaction_they_would_meet() {
    let mut apply = orders(Vec::new());
    assert!(refusal(&apply, true, Transaction::Idle).is_some());
    assert!(refusal(&apply, false, Transaction::Idle).is_none());
    assert!(refusal(&apply, false, Transaction::Open).is_some());
    apply.inside = true;
    assert!(refusal(&apply, false, Transaction::Open).is_none());
    assert!(refusal(&apply, false, Transaction::Idle).is_some());
    assert!(refusal(&apply, false, Transaction::Failed).is_some());
}

#[test]
fn which_types_compare_by_their_text() {
    let exact_of =
        |engine, type_name: &str, class| exact(engine, &column("c", type_name, class, false));
    assert!(exact_of(Engine::Postgres, "integer", Class::Number));
    assert!(!exact_of(Engine::Postgres, "real", Class::Number));
    assert!(!exact_of(Engine::Postgres, "json", Class::Json));
    assert!(exact_of(Engine::Postgres, "jsonb", Class::Json));
    assert!(!exact_of(Engine::Postgres, "xml", Class::Text));
    assert!(exact_of(Engine::Postgres, "uuid", Class::Other));
    assert!(exact_of(Engine::Postgres, "bit(3)", Class::Other));
    assert!(!exact_of(Engine::Postgres, "integer[]", Class::Other));
    assert!(!exact_of(Engine::Mysql, "double", Class::Number));
    assert!(exact_of(Engine::Mysql, "decimal", Class::Number));
    assert!(!exact_of(Engine::Sqlite, "REAL", Class::Number));
    assert!(exact_of(Engine::Sqlite, "", Class::Other));
}
