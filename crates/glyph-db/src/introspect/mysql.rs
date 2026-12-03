use std::fmt::Write as _;

use glyph_db_protocol::{
    ColumnInfo, Definable, EntryKind, Error, KeyKind, Objects, Part, Reference, SchemaEntry,
    SchemaRead,
};
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Params, Row, Value};

use super::{Found, quoted};

const SCHEMAS: &str = "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA \
    WHERE ? OR SCHEMA_NAME NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys') \
    ORDER BY SCHEMA_NAME";

const TABLES: &str = "SELECT TABLE_NAME, TABLE_TYPE, COALESCE(CREATE_OPTIONS, '') \
    FROM information_schema.TABLES \
    WHERE TABLE_SCHEMA = ? AND TABLE_TYPE IN ('BASE TABLE', 'SYSTEM VERSIONED') \
    ORDER BY TABLE_NAME";

const VIEWS: &str = "SELECT TABLE_NAME FROM information_schema.VIEWS \
    WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME";

const ROUTINES: &str = "SELECT r.ROUTINE_NAME, r.ROUTINE_TYPE, \
    COALESCE((SELECT GROUP_CONCAT(CONCAT_WS(' ', p.PARAMETER_MODE, p.PARAMETER_NAME, \
        p.DTD_IDENTIFIER) ORDER BY p.ORDINAL_POSITION SEPARATOR ', ') \
        FROM information_schema.PARAMETERS p WHERE p.SPECIFIC_SCHEMA = r.ROUTINE_SCHEMA \
        AND p.SPECIFIC_NAME = r.SPECIFIC_NAME AND p.ORDINAL_POSITION > 0), '') \
    FROM information_schema.ROUTINES r WHERE r.ROUTINE_SCHEMA = ? ORDER BY r.ROUTINE_NAME";

const COLUMNS: &str = "SELECT c.COLUMN_NAME, c.COLUMN_TYPE, c.IS_NULLABLE, c.COLUMN_DEFAULT, \
    c.EXTRA, c.COLUMN_KEY, c.GENERATION_EXPRESSION, \
    EXISTS (SELECT 1 FROM information_schema.KEY_COLUMN_USAGE k \
        WHERE k.TABLE_SCHEMA = c.TABLE_SCHEMA AND k.TABLE_NAME = c.TABLE_NAME \
        AND k.COLUMN_NAME = c.COLUMN_NAME AND k.REFERENCED_TABLE_NAME IS NOT NULL) \
    FROM information_schema.COLUMNS c \
    WHERE c.TABLE_SCHEMA = ? AND c.TABLE_NAME = ? ORDER BY c.ORDINAL_POSITION";

const INDEXES: &str = "SELECT INDEX_NAME, \
    GROUP_CONCAT(COALESCE(COLUMN_NAME, '(expression)') ORDER BY SEQ_IN_INDEX SEPARATOR ', '), \
    MIN(NON_UNIQUE) \
    FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
    GROUP BY INDEX_NAME ORDER BY INDEX_NAME";

const KEYS: &str = "SELECT tc.CONSTRAINT_NAME, tc.CONSTRAINT_TYPE, \
    COALESCE((SELECT GROUP_CONCAT(k.COLUMN_NAME ORDER BY k.ORDINAL_POSITION SEPARATOR ', ') \
        FROM information_schema.KEY_COLUMN_USAGE k WHERE k.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA \
        AND k.CONSTRAINT_NAME = tc.CONSTRAINT_NAME AND k.TABLE_NAME = tc.TABLE_NAME), ''), \
    (SELECT MIN(k.REFERENCED_TABLE_SCHEMA) FROM information_schema.KEY_COLUMN_USAGE k \
        WHERE k.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA AND k.CONSTRAINT_NAME = tc.CONSTRAINT_NAME \
        AND k.TABLE_NAME = tc.TABLE_NAME), \
    (SELECT MIN(k.REFERENCED_TABLE_NAME) FROM information_schema.KEY_COLUMN_USAGE k \
        WHERE k.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA AND k.CONSTRAINT_NAME = tc.CONSTRAINT_NAME \
        AND k.TABLE_NAME = tc.TABLE_NAME), \
    COALESCE((SELECT GROUP_CONCAT(k.REFERENCED_COLUMN_NAME ORDER BY k.ORDINAL_POSITION SEPARATOR ', ') \
        FROM information_schema.KEY_COLUMN_USAGE k WHERE k.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA \
        AND k.CONSTRAINT_NAME = tc.CONSTRAINT_NAME AND k.TABLE_NAME = tc.TABLE_NAME), '') \
    FROM information_schema.TABLE_CONSTRAINTS tc \
    WHERE tc.TABLE_SCHEMA = ? AND tc.TABLE_NAME = ? \
    ORDER BY FIELD(tc.CONSTRAINT_TYPE, 'PRIMARY KEY', 'UNIQUE', 'CHECK', 'FOREIGN KEY'), \
    tc.CONSTRAINT_NAME";

const TRIGGERS: &str = "SELECT TRIGGER_NAME, \
    CONCAT(LOWER(ACTION_TIMING), ' ', LOWER(EVENT_MANIPULATION)) \
    FROM information_schema.TRIGGERS WHERE EVENT_OBJECT_SCHEMA = ? AND EVENT_OBJECT_TABLE = ? \
    ORDER BY TRIGGER_NAME";

pub(crate) async fn read(conn: &mut Conn, read: &SchemaRead) -> Result<Found, Error> {
    if let SchemaRead::Schemas { system } = read {
        let rows = rows(conn, SCHEMAS, vec![Value::from(*system)]).await?;
        return Ok(Found::Entries(
            rows.iter()
                .map(|row| SchemaEntry {
                    name: text(row, 0),
                    kind: EntryKind::Schema,
                })
                .collect(),
        ));
    }
    let schema = match read {
        SchemaRead::Objects { schema, .. }
        | SchemaRead::Parts { schema, .. }
        | SchemaRead::Definition { schema, .. } => schema.clone(),
        SchemaRead::Schemas { .. } => None,
    };
    let Some(schema) = schema else {
        return Err(Error::new("no database is named"));
    };
    Ok(match read {
        SchemaRead::Schemas { .. } => Found::Entries(Vec::new()),
        SchemaRead::Objects { objects, .. } => {
            Found::Entries(objects_of(conn, &schema, *objects).await?)
        }
        SchemaRead::Parts { table, part, .. } => {
            let params = vec![Value::from(&schema), Value::from(table)];
            Found::Entries(match part {
                Part::Columns => columns(conn, params).await?,
                Part::Indexes => indexes(conn, params).await?,
                Part::Keys => keys(conn, params).await?,
                Part::Triggers => triggers(conn, params).await?,
            })
        }
        SchemaRead::Definition { object, .. } => {
            Found::Definition(definition(conn, &schema, object).await?)
        }
    })
}

fn error(err: &mysql_async::Error) -> Error {
    match err {
        mysql_async::Error::Server(err) => Error::new(&err.message).with_code(err.code.to_string()),
        err => Error::new(err.to_string()),
    }
}

async fn rows(conn: &mut Conn, sql: &str, params: Vec<Value>) -> Result<Vec<Row>, Error> {
    let params = if params.is_empty() {
        Params::Empty
    } else {
        Params::Positional(params)
    };
    conn.exec(sql, params).await.map_err(|err| error(&err))
}

/// The value as text; numbers in their digits, NULL as nothing.
fn value(row: &Row, n: usize) -> Option<String> {
    match row.as_ref(n)? {
        Value::NULL => None,
        Value::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Value::Int(value) => Some(value.to_string()),
        Value::UInt(value) => Some(value.to_string()),
        Value::Float(value) => Some(value.to_string()),
        Value::Double(value) => Some(value.to_string()),
        other => Some(other.as_sql(true)),
    }
}

fn text(row: &Row, n: usize) -> String {
    value(row, n).unwrap_or_default()
}

fn truth(row: &Row, n: usize) -> bool {
    value(row, n).is_some_and(|value| value != "0")
}

async fn objects_of(
    conn: &mut Conn,
    schema: &str,
    objects: Objects,
) -> Result<Vec<SchemaEntry>, Error> {
    let params = vec![Value::from(schema)];
    Ok(match objects {
        Objects::Tables => rows(conn, TABLES, params)
            .await?
            .iter()
            .map(|row| {
                let versioned = text(row, 1) == "SYSTEM VERSIONED";
                let partitioned = text(row, 2).contains("partitioned");
                let detail = match (partitioned, versioned) {
                    (true, _) => "partitioned",
                    (_, true) => "system versioned",
                    _ => "",
                };
                SchemaEntry {
                    name: text(row, 0),
                    kind: EntryKind::Table {
                        detail: detail.to_owned(),
                    },
                }
            })
            .collect(),
        Objects::Views => rows(conn, VIEWS, params)
            .await?
            .iter()
            .map(|row| SchemaEntry {
                name: text(row, 0),
                kind: EntryKind::View {
                    detail: String::new(),
                },
            })
            .collect(),
        Objects::Routines => rows(conn, ROUTINES, params)
            .await?
            .iter()
            .map(|row| {
                let kind = text(row, 1);
                SchemaEntry {
                    name: text(row, 0),
                    kind: EntryKind::Routine {
                        procedure: kind == "PROCEDURE",
                        arguments: text(row, 2),
                        id: kind,
                    },
                }
            })
            .collect(),
    })
}

async fn columns(conn: &mut Conn, params: Vec<Value>) -> Result<Vec<SchemaEntry>, Error> {
    Ok(rows(conn, COLUMNS, params)
        .await?
        .iter()
        .map(|row| {
            let extra = text(row, 4).to_ascii_uppercase();
            let generated = extra.contains("GENERATED") && !text(row, 6).is_empty();
            SchemaEntry {
                name: text(row, 0),
                kind: EntryKind::Column(ColumnInfo {
                    type_name: text(row, 1),
                    not_null: text(row, 2) == "NO",
                    default: if generated {
                        value(row, 6)
                    } else {
                        value(row, 3)
                    },
                    generated,
                    primary: text(row, 5) == "PRI",
                    foreign: truth(row, 7),
                }),
            }
        })
        .collect())
}

async fn indexes(conn: &mut Conn, params: Vec<Value>) -> Result<Vec<SchemaEntry>, Error> {
    Ok(rows(conn, INDEXES, params)
        .await?
        .iter()
        .map(|row| {
            let name = text(row, 0);
            SchemaEntry {
                kind: EntryKind::Index {
                    columns: text(row, 1),
                    unique: !truth(row, 2),
                    primary: name == "PRIMARY",
                },
                name,
            }
        })
        .collect())
}

async fn keys(conn: &mut Conn, params: Vec<Value>) -> Result<Vec<SchemaEntry>, Error> {
    Ok(rows(conn, KEYS, params)
        .await?
        .iter()
        .map(|row| {
            let key = match text(row, 1).as_str() {
                "PRIMARY KEY" => KeyKind::Primary,
                "FOREIGN KEY" => KeyKind::Foreign,
                "UNIQUE" => KeyKind::Unique,
                _ => KeyKind::Check,
            };
            let references = value(row, 4).map(|table| Reference {
                schema: value(row, 3),
                table,
                columns: text(row, 5),
            });
            SchemaEntry {
                name: text(row, 0),
                kind: EntryKind::Key {
                    key,
                    columns: text(row, 2),
                    references,
                },
            }
        })
        .collect())
}

async fn triggers(conn: &mut Conn, params: Vec<Value>) -> Result<Vec<SchemaEntry>, Error> {
    Ok(rows(conn, TRIGGERS, params)
        .await?
        .iter()
        .map(|row| SchemaEntry {
            name: text(row, 0),
            kind: EntryKind::Trigger {
                timing: text(row, 1),
            },
        })
        .collect())
}

/// `SHOW CREATE` takes no parameters, so the names are quoted.
async fn definition(conn: &mut Conn, schema: &str, object: &Definable) -> Result<String, Error> {
    let name = |name: &str| format!("{}.{}", quoted(schema, '`'), quoted(name, '`'));
    let (sql, column) = match object {
        Definable::Table(table) => (format!("SHOW CREATE TABLE {}", name(table)), 1),
        Definable::View(view) => (format!("SHOW CREATE VIEW {}", name(view)), 1),
        Definable::Routine { name: routine, id } => {
            let kind = if id == "PROCEDURE" {
                "PROCEDURE"
            } else {
                "FUNCTION"
            };
            (format!("SHOW CREATE {kind} {}", name(routine)), 2)
        }
        Definable::Trigger { name: trigger, .. } => {
            (format!("SHOW CREATE TRIGGER {}", name(trigger)), 2)
        }
        Definable::Index { table, name: index } => {
            return index_definition(conn, schema, table, index).await;
        }
    };
    let found = rows(conn, &sql, Vec::new()).await?;
    let body = found
        .first()
        .and_then(|row| value(row, column))
        .ok_or_else(|| {
            Error::new("the server did not show the definition; it may not be allowed")
        })?;
    Ok(match object {
        Definable::Routine { .. } | Definable::Trigger { .. } => {
            format!("DELIMITER ;;\n{body};;\nDELIMITER ;\n")
        }
        _ => format!("{body};\n"),
    })
}

async fn index_definition(
    conn: &mut Conn,
    schema: &str,
    table: &str,
    index: &str,
) -> Result<String, Error> {
    let sql = "SELECT COLUMN_NAME, SUB_PART, NON_UNIQUE, INDEX_TYPE, COLLATION \
        FROM information_schema.STATISTICS \
        WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND INDEX_NAME = ? ORDER BY SEQ_IN_INDEX";
    let params = vec![Value::from(schema), Value::from(table), Value::from(index)];
    let found = rows(conn, sql, params).await?;
    let Some(first) = found.first() else {
        return Err(Error::new(format!("{index} is not in the database")));
    };
    let mut columns = Vec::new();
    for row in &found {
        let Some(column) = value(row, 0) else {
            return Err(Error::new(format!(
                "{index} has an expression; database_tree_ddl on its table shows it"
            )));
        };
        let mut part = quoted(&column, '`');
        if let Some(length) = value(row, 1) {
            write!(part, "({length})").ok();
        }
        if text(row, 4) == "D" {
            part.push_str(" DESC");
        }
        columns.push(part);
    }
    let table = format!("{}.{}", quoted(schema, '`'), quoted(table, '`'));
    let columns = columns.join(", ");
    if index == "PRIMARY" {
        return Ok(format!(
            "ALTER TABLE {table} ADD PRIMARY KEY ({columns});\n"
        ));
    }
    let kind = match text(first, 3).as_str() {
        "FULLTEXT" => "FULLTEXT ",
        "SPATIAL" => "SPATIAL ",
        _ if !truth(first, 2) => "UNIQUE ",
        _ => "",
    };
    Ok(format!(
        "CREATE {kind}INDEX {} ON {table} ({columns});\n",
        quoted(index, '`')
    ))
}
