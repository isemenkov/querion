use querion_db_protocol::{
    CATALOG_COLUMNS, CatalogColumn, CatalogTable, ColumnInfo, Constraints, Definable, EntryKind,
    Error, FUNCTION_LIMIT, ForeignKey, Function, KeyKind, Keyword, Names, Objects, Part, Reference,
    SchemaEntry, SchemaRead, catalog,
};
use rusqlite::{Connection, Params, Row, params};

use super::{Found, trigger_timing};

const SYSTEM: &str = "(?1 OR name NOT LIKE 'sqlite\\_%' ESCAPE '\\')";

/// SQLite's keywords, as `sqlite3_keyword_name` lists them.
const KEYWORDS: &str = "abort action add after all alter always analyze and as asc attach \
    autoincrement before begin between by cascade case cast check collate column commit \
    conflict constraint create cross current current_date current_time current_timestamp \
    database default deferrable deferred delete desc detach distinct do drop each else end \
    escape except exclude exclusive exists explain fail filter first following for foreign \
    from full generated glob group groups having if ignore immediate in index indexed \
    initially inner insert instead intersect into is isnull join key last left like limit \
    match materialized natural no not nothing notnull null nulls of offset on or order others \
    outer over partition plan pragma preceding primary query raise range recursive \
    references regexp reindex release rename replace restrict returning right rollback row \
    rows savepoint select set table temp temporary then ties to transaction trigger unbounded \
    union unique update using vacuum values view virtual when where window with without";

/// SQLite's core functions, for builds that do not list theirs.
const FUNCTIONS: &str = "abs avg changes char coalesce concat concat_ws count date datetime \
    format glob group_concat hex ifnull iif instr json json_array json_array_length \
    json_each json_extract json_group_array json_group_object json_insert json_object \
    json_patch json_remove json_replace json_set json_tree json_type json_valid julianday \
    last_insert_rowid length like likelihood likely lower ltrim max min nullif octet_length \
    printf quote random randomblob replace round rtrim sign soundex sqlite_version \
    string_agg strftime substr substring sum time timediff total total_changes trim typeof \
    unhex unicode unixepoch unlikely upper zeroblob";

const CATALOG: &str = "SELECT m.name, m.type = 'view', p.name, p.type, p.pk \
    FROM sqlite_schema m JOIN pragma_table_xinfo(m.name) p \
    WHERE m.type IN ('table', 'view') AND p.hidden <> 1 AND m.name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
    AND (?1 IS NULL OR m.name = ?1) ORDER BY m.name, p.cid LIMIT ?2";

const FOREIGN_KEYS: &str = "SELECT m.name, f.id, f.\"from\", f.\"table\", f.\"to\" \
    FROM sqlite_schema m JOIN pragma_foreign_key_list(m.name) f \
    WHERE m.type = 'table' AND (?1 IS NULL OR m.name = ?1) ORDER BY m.name, f.id, f.seq";

pub(crate) fn read(connection: &Connection, read: &SchemaRead) -> Result<Found, Error> {
    let found = match read {
        SchemaRead::Schemas { .. } => Found::Entries(Vec::new()),
        SchemaRead::Objects {
            objects, system, ..
        } => Found::Entries(objects_of(connection, *objects, *system)?),
        SchemaRead::Parts { table, part, .. } => Found::Entries(match part {
            Part::Columns => columns(connection, table)?,
            Part::Indexes => indexes(connection, table)?,
            Part::Keys => keys(connection, table)?,
            Part::Triggers => triggers(connection, table)?,
        }),
        SchemaRead::Definition { object, .. } => Found::Definition(definition(connection, object)?),
        SchemaRead::Names => Found::Names(names(connection)),
        SchemaRead::Catalog { table, .. } => {
            Found::Catalog(catalog_of(connection, table.as_deref())?)
        }
    };
    Ok(found)
}

fn names(connection: &Connection) -> Names {
    let listed = all(
        connection,
        "SELECT DISTINCT name FROM pragma_function_list ORDER BY name",
        [],
        |row| row.get::<_, String>(0),
    );
    let mut names: Vec<String> =
        listed.unwrap_or_else(|_| FUNCTIONS.split_whitespace().map(str::to_owned).collect());
    names.retain(|name| !name.starts_with("sqlite_") || name == "sqlite_version");
    names.truncate(FUNCTION_LIMIT);
    Names {
        search_path: Vec::new(),
        schemas: Vec::new(),
        functions: names
            .into_iter()
            .map(|name| Function {
                name,
                arguments: String::new(),
                result: String::new(),
                comment: None,
            })
            .collect(),
        keywords: KEYWORDS
            .split_whitespace()
            .map(|word| Keyword {
                word: word.to_owned(),
                reserved: true,
            })
            .collect(),
    }
}

fn catalog_of(
    connection: &Connection,
    table: Option<&str>,
) -> Result<querion_db_protocol::Catalog, Error> {
    let limit = i64::try_from(CATALOG_COLUMNS + 1).unwrap_or(i64::MAX);
    let found = all(connection, CATALOG, params![table, limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, bool>(1)?,
            CatalogColumn {
                name: row.get(2)?,
                type_name: row.get(3)?,
                primary: row.get::<_, i64>(4)? > 0,
                comment: None,
            },
        ))
    })?;
    let mut tables: Vec<CatalogTable> = Vec::new();
    for (name, view, column) in found {
        if tables.last().is_none_or(|last| last.name != name) {
            tables.push(CatalogTable {
                name,
                view,
                comment: None,
                columns: Vec::new(),
                foreign: Vec::new(),
            });
        }
        if let Some(last) = tables.last_mut() {
            last.columns.push(column);
        }
    }
    let full = tables.iter().map(|t| t.columns.len()).sum::<usize>() <= CATALOG_COLUMNS;
    if !full {
        tables.pop();
    }
    let keys = all(connection, FOREIGN_KEYS, params![table], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
        ))
    })?;
    let mut last: Option<(String, i64)> = None;
    for (name, id, from, to_table, to) in keys {
        let Some(at) = tables.iter().position(|t| t.name == name) else {
            continue;
        };
        let foreign = &mut tables[at].foreign;
        let key = (name, id);
        if last.as_ref() != Some(&key) || foreign.is_empty() {
            foreign.push(ForeignKey {
                columns: Vec::new(),
                schema: None,
                table: to_table,
                references: Vec::new(),
            });
        }
        if let Some(foreign) = foreign.last_mut() {
            foreign.columns.push(from);
            if let Some(to) = to {
                foreign.references.push(to);
            }
        }
        last = Some(key);
    }
    let mut found = catalog(tables);
    found.truncated |= !full;
    Ok(found)
}

fn error(err: &rusqlite::Error) -> Error {
    Error::new(err.to_string())
}

fn all<T>(
    connection: &Connection,
    sql: &str,
    params: impl Params,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, Error> {
    let mut statement = connection.prepare(sql).map_err(|err| error(&err))?;
    let rows = statement
        .query_map(params, map)
        .map_err(|err| error(&err))?;
    rows.collect::<rusqlite::Result<Vec<T>>>()
        .map_err(|err| error(&err))
}

fn objects_of(
    connection: &Connection,
    objects: Objects,
    system: bool,
) -> Result<Vec<SchemaEntry>, Error> {
    let kind = match objects {
        Objects::Tables => "table",
        Objects::Views => "view",
        Objects::Routines => return Ok(Vec::new()),
    };
    let sql = format!(
        "SELECT name, coalesce(sql, '') LIKE 'CREATE VIRTUAL%' FROM sqlite_schema \
         WHERE type = ?2 AND {SYSTEM} ORDER BY name"
    );
    all(connection, &sql, params![system, kind], |row| {
        let name: String = row.get(0)?;
        let virtual_: bool = row.get(1)?;
        let detail = if virtual_ { "virtual" } else { "" }.to_owned();
        Ok(SchemaEntry {
            name,
            kind: match objects {
                Objects::Views => EntryKind::View { detail },
                _ => EntryKind::Table { detail },
            },
        })
    })
}

fn columns(connection: &Connection, table: &str) -> Result<Vec<SchemaEntry>, Error> {
    let sql = "SELECT x.name, x.type, x.\"notnull\", x.dflt_value, x.pk, x.hidden, \
               EXISTS (SELECT 1 FROM pragma_foreign_key_list(?1) f WHERE f.\"from\" = x.name), \
               (SELECT s.sql FROM sqlite_schema s WHERE s.name = ?1) \
               FROM pragma_table_xinfo(?1) x WHERE x.hidden <> 1 ORDER BY x.cid";
    all(connection, sql, params![table], |row| {
        let name: String = row.get(0)?;
        let hidden: i64 = row.get(5)?;
        let generated = matches!(hidden, 2 | 3);
        let create: Option<String> = row.get(7)?;
        let default = if generated {
            create.as_deref().and_then(|sql| generation(sql, &name))
        } else {
            row.get(3)?
        };
        Ok(SchemaEntry {
            name,
            kind: EntryKind::Column(ColumnInfo {
                type_name: row.get(1)?,
                default,
                generated,
                constraints: Constraints {
                    not_null: row.get(2)?,
                    primary: row.get::<_, i64>(4)? > 0,
                    foreign: row.get(6)?,
                },
            }),
        })
    })
}

/// The expression of the generated column `name` in its table's text:
/// what the parentheses after `AS` that follow the name hold.
fn generation(sql: &str, name: &str) -> Option<String> {
    let lower = sql.to_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find(&name.to_lowercase()) {
        let after = from + at + name.len();
        from = after;
        let rest = &lower[after..];
        let Some(as_at) = rest.find(" as") else {
            continue;
        };
        let head = &rest[..as_at];
        if head.contains(',') {
            continue;
        }
        let open = after + as_at + rest[as_at..].find('(')?;
        let mut depth = 0;
        for (n, c) in sql[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(sql[open + 1..open + n].trim().to_owned());
                    }
                }
                _ => {}
            }
        }
        return None;
    }
    None
}

fn indexes(connection: &Connection, table: &str) -> Result<Vec<SchemaEntry>, Error> {
    let sql = "SELECT il.name, il.\"unique\", il.origin = 'pk', \
               (SELECT group_concat(n, ', ') FROM (SELECT coalesce(ii.name, '(expression)') AS n \
                FROM pragma_index_xinfo(il.name) ii WHERE ii.key ORDER BY ii.seqno)) \
               FROM pragma_index_list(?1) il ORDER BY il.name";
    all(connection, sql, params![table], |row| {
        Ok(SchemaEntry {
            name: row.get(0)?,
            kind: EntryKind::Index {
                columns: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                unique: row.get(1)?,
                primary: row.get(2)?,
            },
        })
    })
}

fn keys(connection: &Connection, table: &str) -> Result<Vec<SchemaEntry>, Error> {
    let mut keys = Vec::new();
    let primary = all(
        connection,
        "SELECT group_concat(name, ', ') FROM (SELECT name FROM pragma_table_xinfo(?1) \
         WHERE pk > 0 ORDER BY pk)",
        params![table],
        |row| row.get::<_, Option<String>>(0),
    )?;
    if let Some(columns) = primary.into_iter().flatten().next() {
        keys.push(SchemaEntry {
            name: "primary key".to_owned(),
            kind: EntryKind::Key {
                key: KeyKind::Primary,
                columns,
                references: None,
            },
        });
    }
    let unique = all(
        connection,
        "SELECT il.name, (SELECT group_concat(n, ', ') FROM (SELECT ii.name AS n \
         FROM pragma_index_info(il.name) ii ORDER BY ii.seqno)) \
         FROM pragma_index_list(?1) il WHERE il.origin = 'u' ORDER BY il.name",
        params![table],
        |row| {
            Ok(SchemaEntry {
                name: row.get(0)?,
                kind: EntryKind::Key {
                    key: KeyKind::Unique,
                    columns: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    references: None,
                },
            })
        },
    )?;
    keys.extend(unique);
    let foreign = all(
        connection,
        "SELECT id, \"table\", group_concat(\"from\", ', '), group_concat(coalesce(\"to\", ''), ', ') \
         FROM (SELECT * FROM pragma_foreign_key_list(?1) ORDER BY id, seq) GROUP BY id ORDER BY id",
        params![table],
        |row| {
            let columns: String = row.get(2)?;
            Ok(SchemaEntry {
                name: format!("foreign key ({columns})"),
                kind: EntryKind::Key {
                    key: KeyKind::Foreign,
                    columns,
                    references: Some(Reference {
                        schema: None,
                        table: row.get(1)?,
                        columns: row.get(3)?,
                    }),
                },
            })
        },
    )?;
    keys.extend(foreign);
    Ok(keys)
}

fn triggers(connection: &Connection, table: &str) -> Result<Vec<SchemaEntry>, Error> {
    all(
        connection,
        "SELECT name, coalesce(sql, '') FROM sqlite_schema WHERE type = 'trigger' AND tbl_name = ?1 \
         ORDER BY name",
        params![table],
        |row| {
            let sql: String = row.get(1)?;
            Ok(SchemaEntry {
                name: row.get(0)?,
                kind: EntryKind::Trigger {
                    timing: trigger_timing(&sql),
                },
            })
        },
    )
}

fn definition(connection: &Connection, object: &Definable) -> Result<String, Error> {
    let (kind, name) = match object {
        Definable::Table(name) => ("table", name),
        Definable::View(name) => ("view", name),
        Definable::Index { name, .. } => ("index", name),
        Definable::Trigger { name, .. } => ("trigger", name),
        Definable::Routine { .. } => return Err(Error::new("SQLite has no routines")),
    };
    let found = all(
        connection,
        "SELECT sql FROM sqlite_schema WHERE type = ?1 AND name = ?2",
        params![kind, name],
        |row| row.get::<_, Option<String>>(0),
    )?;
    match found.into_iter().next() {
        Some(Some(sql)) => Ok(format!("{sql};\n")),
        Some(None) => Err(Error::new(format!("{name} is made by SQLite itself"))),
        None => Err(Error::new(format!("{name} is not in the database"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generation_of_a_column_is_found() {
        let sql = "CREATE TABLE t(a INT, \"b c\" INT AS (a * (2 + 1)) STORED, d TEXT)";
        assert_eq!(generation(sql, "\"b c\""), Some("a * (2 + 1)".to_owned()));
        assert_eq!(generation(sql, "b c"), Some("a * (2 + 1)".to_owned()));
    }
}
