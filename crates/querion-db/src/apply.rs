//! Changes of a table's rows as statements, built once for both a review
//! and a run, so what is shown is what runs. No statement text holds a
//! value: each is a parameter, bound as text the server reads as its
//! column's type.

use std::fmt::Write as _;

use querion_db_protocol::{
    Apply, Change, Class, Datum, EditColumn, Engine, Error, Set, Transaction, Value,
};
use querion_sql::{Dialect, quote_name};

/// Said of a statement that changed no row.
pub(crate) const CONFLICT: &str = "row changed or deleted on the server since it was read";
/// The savepoint changes go under inside an open transaction.
pub(crate) const SAVEPOINT: &str = "querion_apply";
/// Chars of a value the review shows.
const SHOWN: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Delete,
    Update,
    Insert,
}

/// One statement of an apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Statement {
    pub(crate) sql: String,
    /// In the order of their placeholders.
    pub(crate) params: Vec<String>,
    /// Of `Apply::changes`.
    pub(crate) change: u32,
    pub(crate) kind: Kind,
    /// The columns an update finds its row by the key alone for.
    pub(crate) loose: Vec<String>,
    /// The key's values once it ran, in the order of the key columns;
    /// `None` for one an insert leaves to its default.
    pub(crate) key_after: Vec<Option<String>>,
}

pub(crate) const fn dialect(engine: Engine) -> Dialect {
    match engine {
        Engine::Sqlite => Dialect::Sqlite,
        Engine::Postgres => Dialect::Postgres,
        Engine::Mysql => Dialect::Mysql,
    }
}

pub(crate) fn quoted(name: &str, engine: Engine) -> String {
    quote_name(name, dialect(engine), true)
}

/// The table's name with its schema.
pub(crate) fn table(apply: &Apply, engine: Engine) -> String {
    let name = quoted(&apply.table.name, engine);
    match &apply.table.schema {
        Some(schema) => format!("{}.{name}", quoted(schema, engine)),
        None => name,
    }
}

/// The key columns, in order, by their index.
pub(crate) fn key_columns(apply: &Apply) -> Vec<usize> {
    (0..apply.columns.len())
        .filter(|&n| apply.columns[n].key)
        .collect()
}

/// Whether a value of the column read as text and bound back compares
/// equal to the stored one.
fn exact(engine: Engine, column: &EditColumn) -> bool {
    let name = column.type_name.to_ascii_lowercase();
    match engine {
        Engine::Postgres => match column.class {
            Class::Number => !matches!(name.as_str(), "real" | "double precision"),
            Class::Text => name != "xml",
            Class::Bool | Class::Time => true,
            Class::Json => name == "jsonb",
            Class::Other => {
                ["uuid", "inet", "cidr", "macaddr", "bit"]
                    .iter()
                    .any(|plain| name == *plain || name.starts_with(&format!("{plain}(")))
                    || name.starts_with("bit varying")
            }
            Class::Binary => false,
        },
        Engine::Mysql => match column.class {
            Class::Number => !name.starts_with("float") && !name.starts_with("double"),
            Class::Text | Class::Bool | Class::Time => true,
            Class::Json | Class::Other | Class::Binary => false,
        },
        Engine::Sqlite => !matches!(sqlite_affinity(&name), Affinity::Real),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Affinity {
    Integer,
    Text,
    Blob,
    Real,
    Numeric,
}

/// SQLite's rules of type affinity, for a declared type in lower case.
fn sqlite_affinity(declared: &str) -> Affinity {
    let has = |words: &[&str]| words.iter().any(|word| declared.contains(word));
    if has(&["int"]) {
        Affinity::Integer
    } else if has(&["char", "clob", "text"]) {
        Affinity::Text
    } else if declared.is_empty() || has(&["blob"]) {
        Affinity::Blob
    } else if has(&["real", "floa", "doub"]) {
        Affinity::Real
    } else {
        Affinity::Numeric
    }
}

/// Places parameters in a statement.
struct Params {
    engine: Engine,
    values: Vec<String>,
}

impl Params {
    const fn new(engine: Engine) -> Self {
        Self {
            engine,
            values: Vec::new(),
        }
    }

    fn bind(&mut self, value: &str) -> String {
        self.values.push(value.to_owned());
        match self.engine {
            Engine::Postgres => format!("${}", self.values.len()),
            Engine::Mysql | Engine::Sqlite => "?".to_owned(),
        }
    }
}

/// `"id" = $1`: the column of a key equals the value.
fn key_equals(engine: Engine, column: &EditColumn, place: &str) -> String {
    let name = quoted(&column.name, engine);
    if engine == Engine::Sqlite
        && sqlite_affinity(&column.type_name.to_ascii_lowercase()) == Affinity::Blob
    {
        return format!("CAST({name} AS TEXT) = {place}");
    }
    format!("{name} = {place}")
}

/// The column still holds `old`.
fn still_holds(
    engine: Engine,
    column: &EditColumn,
    old: Option<&Datum>,
    params: &mut Params,
) -> String {
    let name = quoted(&column.name, engine);
    let Some(old) = old else {
        return format!("{name} IS NULL");
    };
    let place = params.bind(&old.0);
    match engine {
        Engine::Postgres => format!("{name} IS NOT DISTINCT FROM {place}"),
        Engine::Mysql => format!("{name} <=> {place}"),
        Engine::Sqlite => format!("CAST({name} AS TEXT) IS {place}"),
    }
}

fn value_sql(value: &Value, params: &mut Params) -> String {
    match value {
        Value::Null => "NULL".to_owned(),
        Value::Default => "DEFAULT".to_owned(),
        Value::Text(text) => params.bind(&text.0),
    }
}

/// What PostgreSQL and SQLite return of a changed row: each column as
/// the grid reads it, PostgreSQL's through its type's output function.
fn returning(apply: &Apply, engine: Engine) -> String {
    let columns: Vec<String> = apply
        .columns
        .iter()
        .map(|column| {
            let name = quoted(&column.name, engine);
            match engine {
                Engine::Postgres => format!(
                    "CASE WHEN pg_catalog.num_nulls({name}) = 1 THEN NULL \
                     ELSE pg_catalog.format('%s', {name}) END"
                ),
                Engine::Mysql | Engine::Sqlite => name,
            }
        })
        .collect();
    format!(" RETURNING {}", columns.join(", "))
}

fn column_of(apply: &Apply, column: u32) -> Result<&EditColumn, Error> {
    usize::try_from(column)
        .ok()
        .and_then(|n| apply.columns.get(n))
        .ok_or_else(|| Error::new("a change names a column the table has not"))
}

/// The `WHERE` that finds a row by its key, the key's values given.
fn by_key(
    engine: Engine,
    apply: &Apply,
    key: &[Datum],
    params: &mut Params,
) -> Result<Vec<String>, Error> {
    let columns = key_columns(apply);
    if columns.is_empty() {
        return Err(Error::new("the table has no key"));
    }
    if columns.len() != key.len() {
        return Err(Error::new("a change does not give the whole key"));
    }
    Ok(columns
        .iter()
        .zip(key)
        .map(|(&n, value)| {
            let place = params.bind(&value.0);
            key_equals(engine, &apply.columns[n], &place)
        })
        .collect())
}

/// The statements of `apply` in the order they run: deletes, updates,
/// inserts.
///
/// # Errors
///
/// A change that does not fit the table, or one the engine cannot run.
pub(crate) fn statements(engine: Engine, apply: &Apply) -> Result<Vec<Statement>, Error> {
    let target = table(apply, engine);
    let returns = engine != Engine::Mysql;
    let mut out = Vec::with_capacity(apply.changes.len());
    for kind in [Kind::Delete, Kind::Update, Kind::Insert] {
        for (n, change) in apply.changes.iter().enumerate() {
            let change_id = u32::try_from(n).unwrap_or(u32::MAX);
            let mut params = Params::new(engine);
            let statement = match (kind, change) {
                (Kind::Delete, Change::Delete { key }) => {
                    let found = by_key(engine, apply, key, &mut params)?;
                    Statement {
                        sql: format!("DELETE FROM {target} WHERE {}", found.join(" AND ")),
                        params: Vec::new(),
                        change: change_id,
                        kind,
                        loose: Vec::new(),
                        key_after: Vec::new(),
                    }
                }
                (Kind::Update, Change::Update { key, set }) => update(
                    engine,
                    apply,
                    &target,
                    key,
                    set,
                    &mut params,
                    returns,
                    change_id,
                )?,
                (Kind::Insert, Change::Insert { values }) => insert(
                    engine,
                    apply,
                    &target,
                    values,
                    &mut params,
                    returns,
                    change_id,
                )?,
                _ => continue,
            };
            out.push(Statement {
                params: params.values,
                ..statement
            });
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn update(
    engine: Engine,
    apply: &Apply,
    target: &str,
    key: &[Datum],
    set: &[Set],
    params: &mut Params,
    returns: bool,
    change: u32,
) -> Result<Statement, Error> {
    if set.is_empty() {
        return Err(Error::new("an update sets no column"));
    }
    let mut assignments = Vec::with_capacity(set.len());
    for one in set {
        let column = column_of(apply, one.column)?;
        if engine == Engine::Sqlite && one.new == Value::Default {
            return Err(Error::new(format!(
                "SQLite cannot set {} to its default in a row that exists",
                column.name
            )));
        }
        let value = value_sql(&one.new, params);
        assignments.push(format!("{} = {value}", quoted(&column.name, engine)));
    }
    let mut found = by_key(engine, apply, key, params)?;
    let mut loose = Vec::new();
    for one in set {
        let column = column_of(apply, one.column)?;
        if column.key {
            continue;
        }
        if exact(engine, column) {
            found.push(still_holds(engine, column, one.old.as_ref(), params));
        } else {
            loose.push(column.name.clone());
        }
    }
    let key_after = key_columns(apply)
        .iter()
        .zip(key)
        .map(|(&n, old)| {
            let changed = set.iter().find(|one| usize::try_from(one.column) == Ok(n));
            match changed.map(|one| &one.new) {
                Some(Value::Text(text)) => Some(text.0.clone()),
                Some(Value::Null | Value::Default) => None,
                None => Some(old.0.clone()),
            }
        })
        .collect();
    let mut sql = format!(
        "UPDATE {target} SET {} WHERE {}",
        assignments.join(", "),
        found.join(" AND ")
    );
    if returns {
        sql.push_str(&returning(apply, engine));
    }
    Ok(Statement {
        sql,
        params: Vec::new(),
        change,
        kind: Kind::Update,
        loose,
        key_after,
    })
}

fn insert(
    engine: Engine,
    apply: &Apply,
    target: &str,
    values: &[(u32, Value)],
    params: &mut Params,
    returns: bool,
    change: u32,
) -> Result<Statement, Error> {
    let mut names = Vec::new();
    let mut places = Vec::new();
    for (column, value) in values {
        let column = column_of(apply, *column)?;
        if *value == Value::Default {
            continue;
        }
        names.push(quoted(&column.name, engine));
        places.push(value_sql(value, params));
    }
    let mut sql = if names.is_empty() {
        match engine {
            Engine::Mysql => format!("INSERT INTO {target} () VALUES ()"),
            Engine::Postgres | Engine::Sqlite => format!("INSERT INTO {target} DEFAULT VALUES"),
        }
    } else {
        format!(
            "INSERT INTO {target} ({}) VALUES ({})",
            names.join(", "),
            places.join(", ")
        )
    };
    if returns {
        sql.push_str(&returning(apply, engine));
    }
    let key_after = key_columns(apply)
        .iter()
        .map(|&n| {
            values
                .iter()
                .find(|(column, _)| usize::try_from(*column) == Ok(n))
                .and_then(|(_, value)| match value {
                    Value::Text(text) => Some(text.0.clone()),
                    Value::Null | Value::Default => None,
                })
        })
        .collect();
    Ok(Statement {
        sql,
        params: Vec::new(),
        change,
        kind: Kind::Insert,
        loose: Vec::new(),
        key_after,
    })
}

/// Why changes were not applied: the change that failed, if one did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) change: Option<u32>,
    pub(crate) error: Error,
}

impl Failure {
    pub(crate) const fn of(change: u32, error: Error) -> Self {
        Self {
            change: Some(change),
            error,
        }
    }

    pub(crate) const fn around(error: Error) -> Self {
        Self {
            change: None,
            error,
        }
    }
}

/// A statement changed `count` rows: one is right.
///
/// # Errors
///
/// For any other count, said of the statement's change.
pub(crate) fn one_row(statement: &Statement, count: u64) -> Result<(), Failure> {
    match count {
        1 => Ok(()),
        0 => Err(Failure::of(statement.change, Error::new(CONFLICT))),
        n => Err(Failure::of(
            statement.change,
            Error::new(format!("{n} rows have this row's key; nothing was applied")),
        )),
    }
}

/// Why changes are refused before they start, as the session is: read
/// only, or in a transaction that does not fit `inside`.
pub(crate) fn refusal(apply: &Apply, read_only: bool, open: Transaction) -> Option<Error> {
    let why = match (read_only, apply.inside, open) {
        (true, _, _) => "the connection is read-only",
        (false, _, Transaction::Failed) => "the transaction failed; roll it back first",
        (false, true, Transaction::Idle) => "the transaction was ended; submit again",
        (false, false, Transaction::Open) => "a transaction is open; commit or roll it back first",
        (false, true, Transaction::Open) | (false, false, Transaction::Idle) => return None,
    };
    Some(Error::new(why))
}

/// What begins changes, and what ends them kept or undone.
pub(crate) struct Frame {
    pub(crate) begin: &'static str,
    pub(crate) keep: &'static str,
    pub(crate) undo: &'static [&'static str],
}

pub(crate) const fn frame(inside: bool, engine: Engine) -> Frame {
    if inside {
        Frame {
            begin: "SAVEPOINT querion_apply",
            keep: "RELEASE SAVEPOINT querion_apply",
            undo: &[
                "ROLLBACK TO SAVEPOINT querion_apply",
                "RELEASE SAVEPOINT querion_apply",
            ],
        }
    } else {
        Frame {
            begin: match engine {
                Engine::Mysql => "START TRANSACTION",
                Engine::Postgres | Engine::Sqlite => "BEGIN",
            },
            keep: "COMMIT",
            undo: &["ROLLBACK"],
        }
    }
}

/// A value as the review shows it: quoted, on one line, cut.
fn shown(value: &str) -> String {
    let mut text = String::with_capacity(value.len().min(SHOWN) + 2);
    text.push('\'');
    for (n, c) in value.chars().enumerate() {
        if n == SHOWN {
            text.push('…');
            break;
        }
        match c {
            '\'' => text.push_str("''"),
            '\n' | '\r' => text.push('⏎'),
            '\t' => text.push('→'),
            c if c.is_control() => text.push('·'),
            c => text.push(c),
        }
    }
    text.push('\'');
    text
}

fn counted(count: usize, what: &str) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{count} {what}{s}")
}

/// What `apply` runs, as a SQL document: a heading comment, then each
/// statement with its values in a comment under it.
///
/// # Errors
///
/// As `statements`.
pub(crate) fn review(engine: Engine, apply: &Apply) -> Result<String, Error> {
    let statements = statements(engine, apply)?;
    let count = |kind: Kind| statements.iter().filter(|s| s.kind == kind).count();
    let mut parts = Vec::new();
    for (kind, what) in [
        (Kind::Update, "update"),
        (Kind::Delete, "delete"),
        (Kind::Insert, "insert"),
    ] {
        let n = count(kind);
        if n > 0 {
            parts.push(counted(n, what));
        }
    }
    let how = if apply.inside {
        format!("under savepoint {SAVEPOINT} of the open transaction, which stays open")
    } else {
        "in one transaction, committed at the end".to_owned()
    };
    let mut text = format!(
        "-- {} to {}, {how}; each must change exactly one row\n",
        parts.join(", "),
        table(apply, engine)
    );
    if engine == Engine::Mysql {
        text.push_str("-- the rows changed and added are read back by their key after\n");
    }
    for statement in &statements {
        text.push('\n');
        text.push_str(&statement.sql);
        text.push_str(";\n");
        if !statement.params.is_empty() {
            let values: Vec<String> = statement
                .params
                .iter()
                .enumerate()
                .map(|(n, value)| match engine {
                    Engine::Postgres => format!("${} = {}", n + 1, shown(value)),
                    Engine::Mysql | Engine::Sqlite => shown(value),
                })
                .collect();
            writeln!(text, "-- {}", values.join(", ")).ok();
        }
        for name in &statement.loose {
            writeln!(
                text,
                "-- {} is not compared: its text may not equal its value",
                quoted(name, engine)
            )
            .ok();
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests;
