use std::fmt::Write as _;

use std::collections::BTreeMap;

use querion_db_protocol::{
    CATALOG_COLUMNS, CatalogColumn, CatalogTable, ColumnInfo, Constraints, Definable, EntryKind,
    Error, FUNCTION_LIMIT, ForeignKey, Function, KeyKind, Keyword, Names, Objects, Part, Reference,
    SchemaEntry, SchemaRead, catalog,
};
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Row};

use super::Found;

const RECONSTRUCTED: &str =
    "-- Reconstructed from the catalogs: PostgreSQL has no SHOW CREATE TABLE.";

const SCHEMAS: &str = "SELECT nspname FROM pg_catalog.pg_namespace \
    WHERE $1 OR (nspname NOT IN ('pg_catalog', 'information_schema') \
    AND nspname NOT LIKE 'pg\\_toast%' AND nspname NOT LIKE 'pg\\_temp\\_%') \
    ORDER BY nspname";

const RELATION: &str = "FROM pg_catalog.pg_class c \
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    WHERE n.nspname = $1 AND c.relname = $2";

const TABLES: &str = "SELECT c.relname, c.relkind::text, c.relispartition \
    FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f') ORDER BY c.relname";

const VIEWS: &str = "SELECT c.relname, c.relkind::text \
    FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    WHERE n.nspname = $1 AND c.relkind IN ('v', 'm') ORDER BY c.relname";

const ROUTINES: &str = "SELECT p.proname, p.prokind::text, \
    pg_catalog.pg_get_function_identity_arguments(p.oid), p.oid::text \
    FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
    WHERE n.nspname = $1 AND p.prokind IN ('f', 'p', 'w') ORDER BY 1, 3";

const COLUMNS: &str = "SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), \
    a.attnotnull, pg_catalog.pg_get_expr(d.adbin, d.adrelid, true), a.attgenerated::text <> '', \
    EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k \
        WHERE k.conrelid = c.oid AND k.contype = 'p' AND a.attnum = ANY (k.conkey)), \
    EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k \
        WHERE k.conrelid = c.oid AND k.contype = 'f' AND a.attnum = ANY (k.conkey)), \
    a.attidentity::text \
    FROM pg_catalog.pg_attribute a \
    JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
    WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped \
    ORDER BY a.attnum";

const INDEXES: &str = "SELECT i.relname, \
    array_to_string(ARRAY(SELECT pg_catalog.pg_get_indexdef(x.indexrelid, k, true) \
        FROM generate_series(1, x.indnkeyatts) k ORDER BY k), ', ') \
    || coalesce(' where ' || pg_catalog.pg_get_expr(x.indpred, x.indrelid, true), ''), \
    x.indisunique, x.indisprimary \
    FROM pg_catalog.pg_index x \
    JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid \
    JOIN pg_catalog.pg_class c ON c.oid = x.indrelid \
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    WHERE n.nspname = $1 AND c.relname = $2 ORDER BY i.relname";

const KEY_COLUMNS: &str = "coalesce(array_to_string(ARRAY(SELECT a.attname \
    FROM unnest(k.conkey) WITH ORDINALITY u(n, o) \
    JOIN pg_catalog.pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.n \
    ORDER BY u.o), ', '), '')";

const REFERENCED_COLUMNS: &str = "coalesce(array_to_string(ARRAY(SELECT a.attname \
    FROM unnest(k.confkey) WITH ORDINALITY u(n, o) \
    JOIN pg_catalog.pg_attribute a ON a.attrelid = k.confrelid AND a.attnum = u.n \
    ORDER BY u.o), ', '), '')";

const TRIGGERS: &str = "SELECT t.tgname, \
    CASE WHEN t.tgtype::int & 2 <> 0 THEN 'before' \
         WHEN t.tgtype::int & 64 <> 0 THEN 'instead of' ELSE 'after' END \
    || ' ' || concat_ws(' or ', \
        CASE WHEN t.tgtype::int & 4 <> 0 THEN 'insert' END, \
        CASE WHEN t.tgtype::int & 16 <> 0 THEN 'update' END, \
        CASE WHEN t.tgtype::int & 8 <> 0 THEN 'delete' END, \
        CASE WHEN t.tgtype::int & 32 <> 0 THEN 'truncate' END) \
    FROM pg_catalog.pg_trigger t \
    JOIN pg_catalog.pg_class c ON c.oid = t.tgrelid \
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    WHERE n.nspname = $1 AND c.relname = $2 AND NOT t.tgisinternal ORDER BY t.tgname";

const FUNCTIONS: &str = "SELECT DISTINCT ON (p.proname) p.proname::text, \
    pg_catalog.pg_get_function_arguments(p.oid), pg_catalog.pg_get_function_result(p.oid), \
    pg_catalog.obj_description(p.oid, 'pg_proc') \
    FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
    WHERE n.nspname = ANY (pg_catalog.current_schemas(true)) AND p.prokind IN ('f', 'a', 'w') \
    AND p.proname !~ '^_' \
    AND p.prorettype NOT IN ('internal'::regtype, 'cstring'::regtype, 'trigger'::regtype, \
        'event_trigger'::regtype, 'language_handler'::regtype, 'fdw_handler'::regtype, \
        'index_am_handler'::regtype, 'tsm_handler'::regtype, 'table_am_handler'::regtype) \
    AND NOT (p.proargtypes::oid[] && ARRAY['internal'::regtype, 'cstring'::regtype]::oid[]) \
    ORDER BY p.proname, n.nspname = 'pg_catalog', p.pronargs LIMIT $1";

/// Each table and view of a schema with its columns, in order.
const CATALOG: &str = "SELECT c.relname::text, c.relkind IN ('v', 'm'), \
    pg_catalog.obj_description(c.oid, 'pg_class'), a.attname::text, \
    pg_catalog.format_type(a.atttypid, a.atttypmod), \
    coalesce(a.attnum = ANY (k.conkey), false), pg_catalog.col_description(c.oid, a.attnum) \
    FROM pg_catalog.pg_class c \
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
    LEFT JOIN pg_catalog.pg_constraint k ON k.conrelid = c.oid AND k.contype = 'p' \
    WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f', 'v', 'm') \
    AND ($2::text IS NULL OR c.relname = $2) \
    ORDER BY c.relname, a.attnum LIMIT $3";

const FOREIGN_KEYS: &str = "SELECT c.relname::text, \
    ARRAY(SELECT a.attname::text FROM unnest(k.conkey) WITH ORDINALITY u(n, o) \
        JOIN pg_catalog.pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.n \
        ORDER BY u.o), \
    fn.nspname::text, fc.relname::text, \
    ARRAY(SELECT a.attname::text FROM unnest(k.confkey) WITH ORDINALITY u(n, o) \
        JOIN pg_catalog.pg_attribute a ON a.attrelid = k.confrelid AND a.attnum = u.n \
        ORDER BY u.o) \
    FROM pg_catalog.pg_constraint k \
    JOIN pg_catalog.pg_class c ON c.oid = k.conrelid \
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
    JOIN pg_catalog.pg_class fc ON fc.oid = k.confrelid \
    JOIN pg_catalog.pg_namespace fn ON fn.oid = fc.relnamespace \
    WHERE n.nspname = $1 AND k.contype = 'f' AND ($2::text IS NULL OR c.relname = $2) \
    ORDER BY c.relname, k.conname";

pub(crate) async fn read(client: &Client, read: &SchemaRead) -> Result<Found, Error> {
    Ok(match read {
        SchemaRead::Schemas { system } => Found::Entries(
            rows(client, SCHEMAS, &[system])
                .await?
                .iter()
                .map(|row| SchemaEntry {
                    name: row.get(0),
                    kind: EntryKind::Schema,
                })
                .collect(),
        ),
        SchemaRead::Objects {
            schema, objects, ..
        } => Found::Entries(objects_of(client, schema_of(schema.as_ref()), *objects).await?),
        SchemaRead::Parts {
            schema,
            table,
            part,
        } => {
            let schema = schema_of(schema.as_ref());
            Found::Entries(match part {
                Part::Columns => columns(client, schema, table).await?,
                Part::Indexes => indexes(client, schema, table).await?,
                Part::Keys => keys(client, schema, table).await?,
                Part::Triggers => triggers(client, schema, table).await?,
            })
        }
        SchemaRead::Definition { schema, object } => {
            Found::Definition(definition(client, schema_of(schema.as_ref()), object).await?)
        }
        SchemaRead::Names => Found::Names(names(client).await?),
        SchemaRead::Catalog { schema, table } => {
            Found::Catalog(catalog_of(client, schema_of(schema.as_ref()), table.as_deref()).await?)
        }
    })
}

async fn names(client: &Client) -> Result<Names, Error> {
    let search_path: Vec<String> = rows(
        client,
        "SELECT pg_catalog.current_schemas(false)::text[]",
        &[],
    )
    .await?
    .first()
    .map_or_default(|row| row.get(0));
    let schemas = rows(client, SCHEMAS, &[&false])
        .await?
        .iter()
        .map(|row| row.get(0))
        .collect();
    let limit = i64::try_from(FUNCTION_LIMIT).unwrap_or(i64::MAX);
    let functions = rows(client, FUNCTIONS, &[&limit])
        .await?
        .iter()
        .map(|row| Function {
            name: row.get(0),
            arguments: row.get(1),
            result: row.get::<_, Option<String>>(2).unwrap_or_default(),
            comment: row.get(3),
        })
        .collect();
    let keywords = rows(
        client,
        "SELECT word, catcode::text FROM pg_catalog.pg_get_keywords()",
        &[],
    )
    .await?
    .iter()
    .map(|row| Keyword {
        word: row.get(0),
        reserved: row.get::<_, String>(1) != "U",
    })
    .collect();
    Ok(Names {
        search_path,
        schemas,
        functions,
        keywords,
    })
}

async fn catalog_of(
    client: &Client,
    schema: &str,
    table: Option<&str>,
) -> Result<querion_db_protocol::Catalog, Error> {
    let limit = i64::try_from(CATALOG_COLUMNS + 1).unwrap_or(i64::MAX);
    let mut tables: Vec<CatalogTable> = Vec::new();
    for row in rows(client, CATALOG, &[&schema, &table, &limit]).await? {
        let name: String = row.get(0);
        if tables.last().is_none_or(|last| last.name != name) {
            tables.push(CatalogTable {
                name,
                view: row.get(1),
                comment: row.get(2),
                columns: Vec::new(),
                foreign: Vec::new(),
            });
        }
        if let Some(last) = tables.last_mut() {
            last.columns.push(CatalogColumn {
                name: row.get(3),
                type_name: row.get(4),
                primary: row.get(5),
                comment: row.get(6),
            });
        }
    }
    let full = tables.iter().map(|t| t.columns.len()).sum::<usize>() <= CATALOG_COLUMNS;
    if !full {
        tables.pop();
    }
    let at: BTreeMap<String, usize> = tables
        .iter()
        .enumerate()
        .map(|(n, table)| (table.name.clone(), n))
        .collect();
    for row in rows(client, FOREIGN_KEYS, &[&schema, &table]).await? {
        let Some(&n) = at.get(&row.get::<_, String>(0)) else {
            continue;
        };
        tables[n].foreign.push(ForeignKey {
            columns: row.get(1),
            schema: row.get(2),
            table: row.get(3),
            references: row.get(4),
        });
    }
    let mut found = catalog(tables);
    found.truncated |= !full;
    Ok(found)
}

fn schema_of(schema: Option<&String>) -> &str {
    schema.map_or("public", String::as_str)
}

async fn rows(
    client: &Client,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> Result<Vec<Row>, Error> {
    client.query(sql, params).await.map_err(|err| {
        err.as_db_error().map_or_else(
            || Error::new(err.to_string()),
            |db| Error::new(db.message()).with_code(db.code().code()),
        )
    })
}

async fn objects_of(
    client: &Client,
    schema: &str,
    objects: Objects,
) -> Result<Vec<SchemaEntry>, Error> {
    Ok(match objects {
        Objects::Tables => rows(client, TABLES, &[&schema])
            .await?
            .iter()
            .map(|row| {
                let kind: String = row.get(1);
                let partition: bool = row.get(2);
                let detail = match kind.as_str() {
                    "p" => "partitioned",
                    "f" => "foreign",
                    _ if partition => "partition",
                    _ => "",
                };
                SchemaEntry {
                    name: row.get(0),
                    kind: EntryKind::Table {
                        detail: detail.to_owned(),
                    },
                }
            })
            .collect(),
        Objects::Views => rows(client, VIEWS, &[&schema])
            .await?
            .iter()
            .map(|row| {
                let kind: String = row.get(1);
                SchemaEntry {
                    name: row.get(0),
                    kind: EntryKind::View {
                        detail: if kind == "m" { "materialized" } else { "" }.to_owned(),
                    },
                }
            })
            .collect(),
        Objects::Routines => rows(client, ROUTINES, &[&schema])
            .await?
            .iter()
            .map(|row| {
                let kind: String = row.get(1);
                SchemaEntry {
                    name: row.get(0),
                    kind: EntryKind::Routine {
                        procedure: kind == "p",
                        arguments: row.get(2),
                        id: row.get(3),
                    },
                }
            })
            .collect(),
    })
}

async fn columns(client: &Client, schema: &str, table: &str) -> Result<Vec<SchemaEntry>, Error> {
    Ok(rows(client, COLUMNS, &[&schema, &table])
        .await?
        .iter()
        .map(|row| SchemaEntry {
            name: row.get(0),
            kind: EntryKind::Column(ColumnInfo {
                type_name: row.get(1),
                default: row.get(3),
                generated: row.get(4),
                constraints: Constraints {
                    not_null: row.get(2),
                    primary: row.get(5),
                    foreign: row.get(6),
                },
            }),
        })
        .collect())
}

async fn indexes(client: &Client, schema: &str, table: &str) -> Result<Vec<SchemaEntry>, Error> {
    Ok(rows(client, INDEXES, &[&schema, &table])
        .await?
        .iter()
        .map(|row| SchemaEntry {
            name: row.get(0),
            kind: EntryKind::Index {
                columns: row.get(1),
                unique: row.get(2),
                primary: row.get(3),
            },
        })
        .collect())
}

async fn keys(client: &Client, schema: &str, table: &str) -> Result<Vec<SchemaEntry>, Error> {
    let sql = format!(
        "SELECT k.conname, k.contype::text, {KEY_COLUMNS}, fn.nspname, fc.relname, \
         {REFERENCED_COLUMNS}, pg_catalog.pg_get_constraintdef(k.oid, true) \
         FROM pg_catalog.pg_constraint k \
         JOIN pg_catalog.pg_class c ON c.oid = k.conrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         LEFT JOIN pg_catalog.pg_class fc ON fc.oid = k.confrelid \
         LEFT JOIN pg_catalog.pg_namespace fn ON fn.oid = fc.relnamespace \
         WHERE n.nspname = $1 AND c.relname = $2 AND k.contype IN ('p', 'f', 'u', 'c') \
         ORDER BY position(k.contype::text in 'pufc'), k.conname"
    );
    Ok(rows(client, &sql, &[&schema, &table])
        .await?
        .iter()
        .map(|row| {
            let kind: String = row.get(1);
            let key = match kind.as_str() {
                "p" => KeyKind::Primary,
                "f" => KeyKind::Foreign,
                "u" => KeyKind::Unique,
                _ => KeyKind::Check,
            };
            let references = row.get::<_, Option<String>>(4).map(|table| Reference {
                schema: row.get(3),
                table,
                columns: row.get(5),
            });
            SchemaEntry {
                name: row.get(0),
                kind: EntryKind::Key {
                    key,
                    columns: if key == KeyKind::Check {
                        row.get(6)
                    } else {
                        row.get(2)
                    },
                    references,
                },
            }
        })
        .collect())
}

async fn triggers(client: &Client, schema: &str, table: &str) -> Result<Vec<SchemaEntry>, Error> {
    Ok(rows(client, TRIGGERS, &[&schema, &table])
        .await?
        .iter()
        .map(|row| SchemaEntry {
            name: row.get(0),
            kind: EntryKind::Trigger { timing: row.get(1) },
        })
        .collect())
}

async fn one(
    client: &Client,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
    name: &str,
) -> Result<String, Error> {
    rows(client, sql, params)
        .await?
        .first()
        .and_then(|row| row.get::<_, Option<String>>(0))
        .ok_or_else(|| Error::new(format!("{name} is not in the database")))
}

async fn definition(client: &Client, schema: &str, object: &Definable) -> Result<String, Error> {
    match object {
        Definable::Table(name) => table_definition(client, schema, name).await,
        Definable::View(name) => {
            let sql = format!(
                "SELECT CASE WHEN c.relkind = 'm' THEN 'CREATE MATERIALIZED VIEW ' \
                 ELSE 'CREATE OR REPLACE VIEW ' END \
                 || quote_ident(n.nspname) || '.' || quote_ident(c.relname) || ' AS' || E'\\n' \
                 || pg_catalog.pg_get_viewdef(c.oid, true) || E'\\n' \
                 {RELATION} AND c.relkind IN ('v', 'm')"
            );
            one(client, &sql, &[&schema, name], name).await
        }
        Definable::Routine { name, id } => {
            let sql = "SELECT pg_catalog.pg_get_functiondef(($1::text)::oid) || ';' || E'\\n'";
            one(client, sql, &[id], name).await
        }
        Definable::Index { name, .. } => {
            let sql = format!(
                "SELECT pg_catalog.pg_get_indexdef(c.oid) || ';' || E'\\n' {RELATION} \
                 AND c.relkind IN ('i', 'I')"
            );
            one(client, &sql, &[&schema, name], name).await
        }
        Definable::Trigger { table, name } => {
            let sql = "SELECT pg_catalog.pg_get_triggerdef(t.oid, true) || ';' || E'\\n' \
                FROM pg_catalog.pg_trigger t \
                JOIN pg_catalog.pg_class c ON c.oid = t.tgrelid \
                JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                WHERE n.nspname = $1 AND c.relname = $2 AND t.tgname = $3";
            one(client, sql, &[&schema, table, name], name).await
        }
    }
}

/// A `CREATE TABLE` put together from the catalogs: columns with their
/// types, defaults, identity and generation, the constraints, the
/// partition key or bound, then the indexes no constraint makes.
async fn table_definition(client: &Client, schema: &str, table: &str) -> Result<String, Error> {
    let head = format!(
        "SELECT quote_ident(n.nspname) || '.' || quote_ident(c.relname), c.relkind::text, \
         CASE WHEN c.relkind = 'p' THEN pg_catalog.pg_get_partkeydef(c.oid) END, \
         CASE WHEN c.relispartition THEN \
           (SELECT quote_ident(pn.nspname) || '.' || quote_ident(p.relname) \
            FROM pg_catalog.pg_inherits i JOIN pg_catalog.pg_class p ON p.oid = i.inhparent \
            JOIN pg_catalog.pg_namespace pn ON pn.oid = p.relnamespace WHERE i.inhrelid = c.oid) END, \
         pg_catalog.pg_get_expr(c.relpartbound, c.oid, true), c.relpersistence::text \
         {RELATION} AND c.relkind IN ('r', 'p', 'f')"
    );
    let found = rows(client, &head, &[&schema, &table]).await?;
    let Some(head) = found.first() else {
        return Err(Error::new(format!("{table} is not in the database")));
    };
    let qualified: String = head.get(0);
    let kind: String = head.get(1);
    let partition_key: Option<String> = head.get(2);
    let parent: Option<String> = head.get(3);
    let bound: Option<String> = head.get(4);
    let persistence: String = head.get(5);
    let mut parts = if parent.is_none() {
        column_lines(client, schema, table).await?
    } else {
        Vec::new()
    };
    let constraints = "SELECT quote_ident(k.conname), pg_catalog.pg_get_constraintdef(k.oid, true) \
         FROM pg_catalog.pg_constraint k \
         JOIN pg_catalog.pg_class c ON c.oid = k.conrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relname = $2 AND k.contype IN ('p', 'u', 'f', 'c', 'x') \
         AND (k.conislocal OR NOT c.relispartition) \
         ORDER BY position(k.contype::text in 'pucxf'), k.conname";
    for row in rows(client, constraints, &[&schema, &table]).await? {
        parts.push(format!(
            "    CONSTRAINT {} {}",
            row.get::<_, String>(0),
            row.get::<_, String>(1)
        ));
    }
    let unlogged = if persistence == "u" { "UNLOGGED " } else { "" };
    let foreign = if kind == "f" { "FOREIGN " } else { "" };
    let mut sql = format!("{RECONSTRUCTED}\nCREATE {unlogged}{foreign}TABLE {qualified}");
    if let Some(parent) = &parent {
        write!(sql, " PARTITION OF {parent}").ok();
    }
    if !parts.is_empty() {
        write!(sql, " (\n{}\n)", parts.join(",\n")).ok();
    } else if parent.is_none() {
        sql.push_str(" ()");
    }
    if let Some(bound) = bound {
        write!(sql, " {bound}").ok();
    }
    if let Some(key) = partition_key {
        write!(sql, " PARTITION BY {key}").ok();
    }
    sql.push_str(";\n");
    let indexes = "SELECT pg_catalog.pg_get_indexdef(x.indexrelid) FROM pg_catalog.pg_index x \
         JOIN pg_catalog.pg_class c ON c.oid = x.indrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid \
         WHERE n.nspname = $1 AND c.relname = $2 \
         AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k WHERE k.conindid = x.indexrelid) \
         AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits h WHERE h.inhrelid = x.indexrelid) \
         ORDER BY i.relname";
    for row in rows(client, indexes, &[&schema, &table]).await? {
        writeln!(sql, "{};", row.get::<_, String>(0)).ok();
    }
    Ok(sql)
}

/// The column lines of a table's `CREATE TABLE`.
async fn column_lines(client: &Client, schema: &str, table: &str) -> Result<Vec<String>, Error> {
    let columns = "SELECT quote_ident(a.attname), pg_catalog.format_type(a.atttypid, a.atttypmod), \
         a.attnotnull, pg_catalog.pg_get_expr(d.adbin, d.adrelid, true), a.attgenerated::text, \
         a.attidentity::text, \
         CASE WHEN a.attcollation <> t.typcollation THEN quote_ident(co.collname) END \
         FROM pg_catalog.pg_attribute a \
         JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_catalog.pg_type t ON t.oid = a.atttypid \
         LEFT JOIN pg_catalog.pg_collation co ON co.oid = a.attcollation \
         LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped \
         AND (NOT c.relispartition OR a.attislocal) ORDER BY a.attnum";
    let mut parts = Vec::new();
    for row in rows(client, columns, &[&schema, &table]).await? {
        let mut line = format!(
            "    {} {}",
            row.get::<_, String>(0),
            row.get::<_, String>(1)
        );
        if let Some(collation) = row.get::<_, Option<String>>(6) {
            write!(line, " COLLATE {collation}").ok();
        }
        let default: Option<String> = row.get(3);
        let generated: String = row.get(4);
        let identity: String = row.get(5);
        match (generated.as_str(), identity.as_str(), default) {
            ("s", _, Some(expr)) => write!(line, " GENERATED ALWAYS AS ({expr}) STORED").ok(),
            (_, "a", _) => write!(line, " GENERATED ALWAYS AS IDENTITY").ok(),
            (_, "d", _) => write!(line, " GENERATED BY DEFAULT AS IDENTITY").ok(),
            (_, _, Some(expr)) => write!(line, " DEFAULT {expr}").ok(),
            _ => None,
        };
        if row.get::<_, bool>(2) {
            line.push_str(" NOT NULL");
        }
        parts.push(line);
    }
    Ok(parts)
}
