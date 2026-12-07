use std::fmt::Write as _;

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Params, Row, Value};
use querion_db_protocol::{
    CATALOG_COLUMNS, CatalogColumn, CatalogTable, ColumnInfo, Constraints, Definable, EntryKind,
    Error, FUNCTION_LIMIT, ForeignKey, Function, KeyKind, Keyword, Names, Objects, Part, Reference,
    SchemaEntry, SchemaRead, catalog,
};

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

const ROUTINE_FUNCTIONS: &str = "SELECT r.ROUTINE_NAME, \
    COALESCE((SELECT GROUP_CONCAT(CONCAT_WS(' ', p.PARAMETER_NAME, p.DTD_IDENTIFIER) \
        ORDER BY p.ORDINAL_POSITION SEPARATOR ', ') \
        FROM information_schema.PARAMETERS p WHERE p.SPECIFIC_SCHEMA = r.ROUTINE_SCHEMA \
        AND p.SPECIFIC_NAME = r.SPECIFIC_NAME AND p.ORDINAL_POSITION > 0), ''), \
    r.DTD_IDENTIFIER, r.ROUTINE_COMMENT \
    FROM information_schema.ROUTINES r \
    WHERE r.ROUTINE_SCHEMA = DATABASE() AND r.ROUTINE_TYPE = 'FUNCTION' \
    ORDER BY r.ROUTINE_NAME";

/// Each table and view of a schema with its columns, in order.
const CATALOG: &str = "SELECT t.TABLE_NAME, t.TABLE_TYPE = 'VIEW', t.TABLE_COMMENT, \
    c.COLUMN_NAME, c.COLUMN_TYPE, c.COLUMN_KEY = 'PRI', c.COLUMN_COMMENT \
    FROM information_schema.TABLES t \
    JOIN information_schema.COLUMNS c \
        ON c.TABLE_SCHEMA = t.TABLE_SCHEMA AND c.TABLE_NAME = t.TABLE_NAME \
    WHERE t.TABLE_SCHEMA = ? AND (? IS NULL OR t.TABLE_NAME = ?) \
    ORDER BY t.TABLE_NAME, c.ORDINAL_POSITION LIMIT ?";

const FOREIGN_KEYS: &str = "SELECT TABLE_NAME, CONSTRAINT_NAME, COLUMN_NAME, \
    REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
    FROM information_schema.KEY_COLUMN_USAGE \
    WHERE TABLE_SCHEMA = ? AND (? IS NULL OR TABLE_NAME = ?) \
    AND REFERENCED_TABLE_NAME IS NOT NULL \
    ORDER BY TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION";

/// MySQL's functions, which no catalog lists.
const BUILTIN_FUNCTIONS: &str = "abs acos adddate addtime aes_decrypt aes_encrypt any_value \
    ascii asin atan atan2 avg benchmark bin bit_and bit_count bit_length bit_or bit_xor cast \
    ceil ceiling char char_length character_length charset coalesce collation compress concat \
    concat_ws connection_id conv convert convert_tz cos cot count crc32 cume_dist curdate \
    current_date current_role current_time current_timestamp current_user curtime database \
    date date_add date_format date_sub datediff day dayname dayofmonth dayofweek dayofyear \
    default degrees dense_rank elt exp export_set extract field find_in_set first_value floor \
    format format_bytes found_rows from_base64 from_days from_unixtime get_format get_lock \
    greatest group_concat hex hour if ifnull inet6_aton inet6_ntoa inet_aton inet_ntoa insert \
    instr is_free_lock is_ipv4 is_ipv6 is_used_lock is_uuid isnull json_array json_arrayagg \
    json_contains json_contains_path json_depth json_extract json_insert json_keys \
    json_length json_merge_patch json_merge_preserve json_object json_objectagg \
    json_overlaps json_pretty json_quote json_remove json_replace json_schema_valid \
    json_search json_set json_storage_size json_table json_type json_unquote json_valid \
    json_value lag last_day last_insert_id last_value lcase lead least left length ln \
    load_file localtime localtimestamp locate log log10 log2 lower lpad ltrim make_set \
    makedate maketime max md5 member microsecond mid min minute mod month monthname now \
    nth_value ntile nullif oct octet_length ord percent_rank period_add period_diff pi \
    position pow power quarter quote radians rand random_bytes rank regexp_instr regexp_like \
    regexp_replace regexp_substr release_all_locks release_lock repeat replace reverse right \
    round row_count row_number rpad rtrim schema sec_to_time second session_user sha1 sha2 \
    sign sin sleep soundex space sqrt std stddev stddev_pop stddev_samp str_to_date strcmp \
    subdate substr substring substring_index subtime sum sysdate system_user tan time \
    time_format time_to_sec timediff timestamp timestampadd timestampdiff to_base64 to_days \
    to_seconds trim truncate ucase uncompress uncompressed_length unhex unix_timestamp upper \
    user utc_date utc_time utc_timestamp uuid uuid_short uuid_to_bin bin_to_uuid values \
    var_pop var_samp variance version week weekday weekofyear weight_string year yearweek";

/// MySQL 8.4's reserved words, for servers without `KEYWORDS`.
const RESERVED: &str = "accessible add all alter analyze and as asc asensitive before between \
    bigint binary blob both by call cascade case change char character check collate column \
    condition constraint continue convert create cross cube cume_dist current_date \
    current_time current_timestamp current_user cursor database databases day_hour \
    day_microsecond day_minute day_second dec decimal declare default delayed delete \
    dense_rank desc describe deterministic distinct distinctrow div double drop dual each \
    else elseif empty enclosed escaped except exists exit explain false fetch first_value \
    float float4 float8 for force foreign from fulltext function generated get grant group \
    grouping groups having high_priority hour_microsecond hour_minute hour_second if ignore \
    in index infile inner inout insensitive insert int int1 int2 int3 int4 int8 integer \
    intersect interval into io_after_gtids io_before_gtids is iterate join json_table key \
    keys kill lag last_value lateral lead leading leave left like limit linear lines load \
    localtime localtimestamp lock long longblob longtext loop low_priority \
    master_bind master_ssl_verify_server_cert match maxvalue mediumblob mediumint \
    mediumtext middleint minute_microsecond minute_second mod modifies natural not \
    no_write_to_binlog nth_value ntile null numeric of on optimize optimizer_costs option \
    optionally or order out outer outfile over partition percent_rank precision primary \
    procedure purge range rank read reads read_write real recursive references regexp \
    release rename repeat replace require resignal restrict return revoke right rlike row \
    rows row_number schema schemas second_microsecond select sensitive separator set show \
    signal smallint spatial specific sql sqlexception sqlstate sqlwarning sql_big_result \
    sql_calc_found_rows sql_small_result ssl starting stored straight_join system table \
    terminated then tinyblob tinyint tinytext to trailing trigger true undo union unique \
    unlock unsigned update usage use using utc_date utc_time utc_timestamp values varbinary \
    varchar varcharacter varying virtual when where while window with write xor year_month \
    zerofill";

pub(crate) async fn read(conn: &mut Conn, read: &SchemaRead) -> Result<Found, Error> {
    if matches!(read, SchemaRead::Names) {
        return Ok(Found::Names(names(conn).await?));
    }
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
        | SchemaRead::Definition { schema, .. }
        | SchemaRead::Catalog { schema, .. } => schema.clone(),
        SchemaRead::Schemas { .. } | SchemaRead::Names => None,
    };
    let Some(schema) = schema else {
        return Err(Error::new("no database is named"));
    };
    Ok(match read {
        SchemaRead::Schemas { .. } | SchemaRead::Names => Found::Entries(Vec::new()),
        SchemaRead::Catalog { table, .. } => {
            Found::Catalog(catalog_of(conn, &schema, table.as_deref()).await?)
        }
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

async fn names(conn: &mut Conn) -> Result<Names, Error> {
    let search_path = rows(conn, "SELECT DATABASE()", Vec::new())
        .await?
        .first()
        .and_then(|row| value(row, 0))
        .into_iter()
        .collect();
    let schemas = rows(conn, SCHEMAS, vec![Value::from(false)])
        .await?
        .iter()
        .map(|row| text(row, 0))
        .collect();
    let mut functions: Vec<Function> = rows(conn, ROUTINE_FUNCTIONS, Vec::new())
        .await?
        .iter()
        .map(|row| Function {
            name: text(row, 0),
            arguments: text(row, 1),
            result: text(row, 2),
            comment: value(row, 3).filter(|comment| !comment.is_empty()),
        })
        .collect();
    functions.extend(BUILTIN_FUNCTIONS.split_whitespace().map(|name| Function {
        name: name.to_owned(),
        arguments: String::new(),
        result: String::new(),
        comment: None,
    }));
    functions.sort_by(|a, b| a.name.cmp(&b.name));
    functions.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    functions.truncate(FUNCTION_LIMIT);
    let listed = rows(
        conn,
        "SELECT WORD, RESERVED FROM information_schema.KEYWORDS",
        Vec::new(),
    )
    .await;
    let keywords = match listed {
        Ok(listed) => listed
            .iter()
            .map(|row| Keyword {
                word: text(row, 0).to_ascii_lowercase(),
                reserved: truth(row, 1),
            })
            .collect(),
        Err(_) => RESERVED
            .split_whitespace()
            .map(|word| Keyword {
                word: word.to_owned(),
                reserved: true,
            })
            .collect(),
    };
    Ok(Names {
        search_path,
        schemas,
        functions,
        keywords,
    })
}

async fn catalog_of(
    conn: &mut Conn,
    schema: &str,
    table: Option<&str>,
) -> Result<querion_db_protocol::Catalog, Error> {
    let table = table.map_or(Value::NULL, Value::from);
    let limit = Value::from(u64::try_from(CATALOG_COLUMNS + 1).unwrap_or(u64::MAX));
    let params = vec![Value::from(schema), table.clone(), table.clone(), limit];
    let mut tables: Vec<CatalogTable> = Vec::new();
    for row in rows(conn, CATALOG, params).await? {
        let name = text(&row, 0);
        if tables.last().is_none_or(|last| last.name != name) {
            let view = truth(&row, 1);
            tables.push(CatalogTable {
                name,
                view,
                comment: value(&row, 2).filter(|comment| !comment.is_empty() && !view),
                columns: Vec::new(),
                foreign: Vec::new(),
            });
        }
        if let Some(last) = tables.last_mut() {
            last.columns.push(CatalogColumn {
                name: text(&row, 3),
                type_name: text(&row, 4),
                primary: truth(&row, 5),
                comment: value(&row, 6).filter(|comment| !comment.is_empty()),
            });
        }
    }
    let full = tables.iter().map(|t| t.columns.len()).sum::<usize>() <= CATALOG_COLUMNS;
    if !full {
        tables.pop();
    }
    let params = vec![Value::from(schema), table.clone(), table];
    let mut last: Option<(String, String)> = None;
    for row in rows(conn, FOREIGN_KEYS, params).await? {
        let key = (text(&row, 0), text(&row, 1));
        let Some(at) = tables.iter().position(|t| t.name == key.0) else {
            continue;
        };
        let foreign = &mut tables[at].foreign;
        if last.as_ref() != Some(&key) || foreign.is_empty() {
            foreign.push(ForeignKey {
                columns: Vec::new(),
                schema: value(&row, 3),
                table: text(&row, 4),
                references: Vec::new(),
            });
        }
        if let Some(key) = foreign.last_mut() {
            key.columns.push(text(&row, 2));
            key.references.push(text(&row, 5));
        }
        last = Some(key);
    }
    let mut found = catalog(tables);
    found.truncated |= !full;
    Ok(found)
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
                    default: if generated {
                        value(row, 6)
                    } else {
                        value(row, 3)
                    },
                    generated,
                    constraints: Constraints {
                        not_null: text(row, 2) == "NO",
                        primary: text(row, 5) == "PRI",
                        foreign: truth(row, 7),
                    },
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
