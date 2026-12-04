//! SQLite files, opened read-only or read-write; in manual commit mode a
//! transaction is begun before the first statement that needs one.

use std::fs;
use std::path::{self, Path};
use std::time::Duration;

use querion_db_protocol::{
    Access, Cell, Class, Column, Commit, Error, Export, FromHelper, Origin, PAGE_ROWS, PAGE_WEIGHT,
    RunId, Sql, Table, Transaction, fit_row, row_weight,
};
use querion_sql::{Dialect, controls_transaction};
use rusqlite::config::DbConfig;
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, ErrorCode, OpenFlags, Row, Rows, Statement};

use crate::answers::{After, Answers, Ended, Wait};
use crate::export::{self, Generated, Insert, ONLY_QUERIES, Stop, Value};
use crate::session::{Mail, Mailbox};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Said with an error a statement gives inside the transaction begun
/// for it.
pub(crate) const OUTSIDE: &str = "use database_commit_mode to run it outside a transaction";
pub(crate) const OPEN: &str = "a transaction is open; commit or roll it back first";

pub(crate) fn serve(path: &Path, access: Access, mailbox: &Mailbox) {
    let (connection, text) = match open(path, access.read_only) {
        Ok(opened) => opened,
        Err(error) => return mailbox.not_opened(error),
    };
    let interrupt = connection.get_interrupt_handle();
    mailbox
        .canceller()
        .interrupt_with(move || interrupt.interrupt());
    mailbox.opened(format!("SQLite {}", rusqlite::version()));
    let mut commit = access.commit;
    let state = |commit| {
        if !access.read_only {
            mailbox.state(transaction(&connection), commit);
        }
    };
    let mut next = mailbox.next();
    while let Some(mail) = next {
        next = match mail {
            Mail::Execute { run, sql } => {
                let mode = (!access.read_only).then_some(commit);
                // Told once the statement, and the snapshot it held, is gone.
                let (message, after) = execute(&connection, &text, mailbox, run, &sql, mode);
                state(commit);
                if let Some(message) = message {
                    mailbox.end(run, &message);
                }
                match after {
                    After::Next => mailbox.next(),
                    After::Take(mail) => Some(mail),
                    After::Close => None,
                }
            }
            Mail::Commit(to) => {
                if !access.read_only {
                    if connection.is_autocommit() {
                        commit = to;
                    } else if to != commit {
                        mailbox.notice(OPEN.to_owned());
                    }
                    state(commit);
                }
                mailbox.next()
            }
            Mail::Schema { run, read } => {
                let found = crate::introspect::sqlite::read(&connection, &read);
                crate::introspect::answer(mailbox, run, found);
                mailbox.next()
            }
            Mail::Export { run, export } => {
                if let (Some(message), _) = export_rows(&connection, mailbox, run, &export) {
                    mailbox.end(run, &message);
                }
                mailbox.next()
            }
            Mail::More(_) | Mail::Cancel(_) | Mail::CloseRun(_) | Mail::Lose(_) | Mail::Close => {
                mailbox.next()
            }
        };
    }
}

fn transaction(connection: &Connection) -> Transaction {
    if connection.is_autocommit() {
        Transaction::Idle
    } else {
        Transaction::Open
    }
}

/// The file's connection, and a database in memory whose casts give a
/// float the text SQLite gives it.
fn open(path: &Path, read_only: bool) -> Result<(Connection, Connection), Error> {
    // A name such as `file:x` or `:memory:` would not mean a file.
    let path = path::absolute(path).map_err(|err| Error::new(err.to_string()))?;
    // SQLite would wait for the writer of a pipe.
    let meta = fs::metadata(&path).map_err(|err| Error::new(err.to_string()))?;
    if !meta.is_file() {
        return Err(Error::new("not a file"));
    }
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let opened = || {
        let connection = Connection::open_with_flags(&path, flags)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        if read_only {
            // `VACUUM INTO` writes a new file from a read-only connection;
            // it attaches that file first.
            connection.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
        }
        connection.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
        Ok((connection, Connection::open_in_memory()?))
    };
    opened().map_err(|err| error_of(&err, ""))
}

/// Runs a statement and serves its pages until it ends; with a `mode`, of
/// a read-write connection, the transaction is told once the statement
/// started, and in manual mode one is begun for it when none is open. One
/// begun for a statement that fails or is cancelled is rolled back, as
/// nothing else is in it.
fn execute(
    connection: &Connection,
    text: &Connection,
    mailbox: &Mailbox,
    run: RunId,
    sql: &Sql,
    mode: Option<Commit>,
) -> Ended {
    let own = mode == Some(Commit::Manual)
        && connection.is_autocommit()
        && !controls_transaction(&sql.0, Dialect::Sqlite);
    let ended = execute_in(connection, text, mailbox, run, sql, (own, mode));
    if !own || connection.is_autocommit() {
        return ended;
    }
    match ended {
        (Some(FromHelper::Failed { of, mut error }), after) => {
            connection.execute_batch("ROLLBACK").ok();
            if error.message.contains("within a transaction") {
                error.hint.get_or_insert_with(|| OUTSIDE.to_owned());
            }
            (Some(FromHelper::Failed { of, error }), after)
        }
        (Some(cancelled @ FromHelper::Cancelled { .. }), after) => {
            connection.execute_batch("ROLLBACK").ok();
            (Some(cancelled), after)
        }
        ended => ended,
    }
}

fn execute_in(
    connection: &Connection,
    text: &Connection,
    mailbox: &Mailbox,
    run: RunId,
    sql: &Sql,
    (own, commit): (bool, Option<Commit>),
) -> Ended {
    let mut answers = Answers::new(mailbox, run);
    let prepared = answers.timed(|| {
        let statement = prepare(connection, &sql.0)?;
        if own {
            connection
                .execute_batch("BEGIN")
                .map_err(|err| error_of(&err, ""))?;
        }
        Ok(statement)
    });
    let mut statement = match prepared {
        Some(Ok(statement)) => statement,
        Some(Err(error)) => return answers.failed(error),
        None => return answers.cancelled(),
    };
    let width = statement.column_count();
    let mut columns = columns(&statement);
    let writes = !statement.readonly();
    let mut pages = Pages {
        rows: statement.raw_query(),
        text,
        width,
        started: false,
        held: None,
    };
    // The first row tells the class of a column no type was declared for.
    let first = answers.timed(|| pages.page());
    let mut page = match first {
        Some(Ok(page)) => page,
        Some(Err(err)) => return failed_by(&answers, &err, &sql.0),
        None => return answers.cancelled(),
    };
    if let Some(commit) = commit {
        mailbox.state(transaction(connection), commit);
    }
    if width == 0 {
        let affected = writes.then(|| connection.changes());
        return answers.done(affected);
    }
    guess_classes(&mut columns, page.classes.take());
    mailbox.send(&FromHelper::Columns { run, columns });
    loop {
        let more = page.more;
        mailbox.send(&FromHelper::Rows {
            run,
            rows: page.rows,
            more,
        });
        if !more {
            return answers.done(None);
        }
        match answers.wait() {
            Wait::More => {}
            Wait::Ended(ended) => return *ended,
        }
        page = match answers.timed(|| pages.page()) {
            Some(Ok(page)) => page,
            Some(Err(err)) => return failed_by(&answers, &err, &sql.0),
            None => return answers.cancelled(),
        };
    }
}

/// Writes a query's rows, read in one statement, to the export's file.
fn export_rows(connection: &Connection, mailbox: &Mailbox, run: RunId, export: &Export) -> Ended {
    let mut answers = Answers::new(mailbox, run);
    let sql = export.sql.0.as_str();
    if !export::is_query(sql, Dialect::Sqlite) {
        return answers.failed(Error::new(ONLY_QUERIES));
    }
    let stop = |err: &rusqlite::Error| {
        if is_interrupt(err) {
            Stop::Cancelled
        } else {
            Stop::Failed(error_of(err, sql))
        }
    };
    let done = answers.timed(|| {
        let mut statement = prepare(connection, sql).map_err(Stop::Failed)?;
        let width = statement.column_count();
        if width == 0 || !statement.readonly() {
            return Err(Stop::Failed(Error::new(ONLY_QUERIES)));
        }
        let columns = columns(&statement);
        let table = export::table(export, &columns).map_err(Stop::Failed)?;
        let generated = match &table {
            Some(table) => generated(connection, table).map_err(|err| stop(&err))?,
            None => Generated::default(),
        };
        let into = Insert {
            table: table.as_ref(),
            generated: &generated,
            dialect: Dialect::Sqlite,
        };
        let mut writing =
            export::Run::start(mailbox, run, export, &columns, into).map_err(Stop::Failed)?;
        let classes: Vec<Class> = columns.iter().map(|column| column.class).collect();
        let mut rows = statement.raw_query();
        while let Some(row) = rows.next().map_err(|err| stop(&err))? {
            let values = classes
                .iter()
                .enumerate()
                .map(|(n, class)| Ok(value(row.get_ref(n)?, *class)))
                .collect::<rusqlite::Result<Vec<Value<'_>>>>()
                .map_err(|err| stop(&err))?;
            writing.row(&values)?;
        }
        drop(rows);
        writing.look()?;
        writing.finish().map_err(Stop::Failed)
    });
    match done {
        Some(Ok(written)) => answers.exported(written),
        Some(Err(Stop::Failed(error))) => answers.failed(error),
        Some(Err(Stop::Cancelled)) | None => answers.cancelled(),
    }
}

/// The generated columns of a table: `table_xinfo` marks them hidden as
/// 2, virtual, or 3, stored.
fn generated(connection: &Connection, table: &Table) -> rusqlite::Result<Generated> {
    let schema = table.schema.as_deref().unwrap_or("main");
    let mut statement =
        connection.prepare("SELECT name, hidden FROM pragma_table_xinfo(?1, ?2)")?;
    let found = statement.query_map((&table.name, schema), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut generated = Generated::default();
    for column in found {
        let (name, hidden) = column?;
        if matches!(hidden, 2 | 3) {
            generated.generated.insert(name);
        }
    }
    Ok(generated)
}

/// A value whole, of its own type whatever the column declares.
fn value(value: ValueRef<'_>, class: Class) -> Value<'_> {
    match (value, class) {
        (ValueRef::Null, _) => Value::Null,
        (ValueRef::Integer(0), Class::Bool) => Value::Bool(false),
        (ValueRef::Integer(1), Class::Bool) => Value::Bool(true),
        (ValueRef::Integer(value), _) => Value::Number(value.to_string().into()),
        (ValueRef::Real(value), _) => Value::Number(real_text(value).into()),
        (ValueRef::Text(text), Class::Json) => Value::Json(String::from_utf8_lossy(text)),
        (ValueRef::Text(text), _) => Value::Text(String::from_utf8_lossy(text)),
        (ValueRef::Blob(bytes), _) => Value::Bytes(bytes.into()),
    }
}

/// A float as the shortest text that reads back as it; an infinity as a
/// number too large, which SQLite reads as one.
fn real_text(value: f64) -> String {
    if value.is_infinite() {
        return if value > 0.0 { "9e999" } else { "-9e999" }.to_owned();
    }
    format!("{value:?}")
}

fn failed_by(answers: &Answers<'_>, err: &rusqlite::Error, sql: &str) -> Ended {
    if is_interrupt(err) {
        return answers.cancelled();
    }
    answers.failed(error_of(err, sql))
}

/// One page of rows.
struct Page {
    rows: Vec<Vec<Cell>>,
    more: bool,
    /// What the first row of the result holds, on the first page.
    classes: Option<Vec<Class>>,
}

/// The rows of a statement, read a page at a time.
struct Pages<'a> {
    rows: Rows<'a>,
    text: &'a Connection,
    width: usize,
    started: bool,
    /// The row after the last page, which told that there is one.
    held: Option<Vec<Cell>>,
}

impl Pages<'_> {
    fn page(&mut self) -> rusqlite::Result<Page> {
        let mut classes = None;
        let mut next = self.held.take();
        if !self.started {
            self.started = true;
            if let Some(row) = self.rows.next()? {
                classes = Some(classes_of(row, self.width)?);
                next = Some(cells(row, self.text, self.width)?);
            }
        }
        let mut rows = Vec::new();
        let mut weight = 0;
        while let Some(row) = next.take() {
            if rows.len() == PAGE_ROWS || weight >= PAGE_WEIGHT {
                next = Some(row);
                break;
            }
            weight += row_weight(&row);
            rows.push(row);
            next = match self.rows.next()? {
                Some(row) => Some(cells(row, self.text, self.width)?),
                None => None,
            };
        }
        let more = next.is_some();
        self.held = next;
        Ok(Page {
            rows,
            more,
            classes,
        })
    }
}

fn prepare<'a>(connection: &'a Connection, sql: &str) -> Result<Statement<'a>, Error> {
    if sql.contains('\0') {
        return Err(Error::new("the statement has a NUL character"));
    }
    let statement = connection.prepare(sql).map_err(|err| error_of(&err, sql))?;
    if statement.parameter_count() > 0 {
        return Err(Error::new("the statement has parameters without values"));
    }
    Ok(statement)
}

fn columns(statement: &Statement<'_>) -> Vec<Column> {
    let types: Vec<Option<String>> = statement
        .columns()
        .map(|column| column.decl_type().map(str::to_owned))
        .collect();
    statement
        .columns_with_metadata()
        .zip(types)
        .enumerate()
        .map(|(n, (column, declared))| {
            let origin = match (
                column.database_name(),
                column.table_name(),
                column.origin_name(),
            ) {
                (Some(schema), Some(table), Some(name)) => Some(Origin {
                    schema: schema.to_owned(),
                    table: table.to_owned(),
                    column: name.to_owned(),
                    key: matches!(
                        statement.column_metadata(n),
                        Ok(Some((_, _, _, _, _, _, true, _)))
                    ),
                }),
                _ => None,
            };
            let declared = declared.unwrap_or_default();
            Column::new(column.name(), &declared, class_of(&declared), origin)
        })
        .collect()
}

/// The class of a declared type, by the words SQLite users write; the
/// rules of SQLite's own type affinity come last.
fn class_of(declared: &str) -> Class {
    let name = declared.to_ascii_uppercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&["JSON"]) {
        Class::Json
    } else if has(&["BOOL"]) {
        Class::Bool
    } else if has(&["DATE", "TIME"]) {
        Class::Time
    } else if has(&["INT"]) {
        Class::Number
    } else if has(&["CHAR", "CLOB", "TEXT"]) {
        Class::Text
    } else if has(&["BLOB"]) {
        Class::Binary
    } else if has(&["REAL", "FLOA", "DOUB", "NUM", "DEC"]) {
        Class::Number
    } else {
        Class::Other
    }
}

/// Columns without a declared type take the class of the first row's
/// value.
fn guess_classes(columns: &mut [Column], first: Option<Vec<Class>>) {
    for (column, class) in columns.iter_mut().zip(first.unwrap_or_default()) {
        if column.type_name.is_empty() {
            column.class = class;
        }
    }
}

fn classes_of(row: &Row<'_>, width: usize) -> rusqlite::Result<Vec<Class>> {
    (0..width)
        .map(|n| {
            Ok(match row.get_ref(n)? {
                ValueRef::Null => Class::Other,
                ValueRef::Integer(_) | ValueRef::Real(_) => Class::Number,
                ValueRef::Text(_) => Class::Text,
                ValueRef::Blob(_) => Class::Binary,
            })
        })
        .collect()
}

fn cells(row: &Row<'_>, text: &Connection, width: usize) -> rusqlite::Result<Vec<Cell>> {
    let mut cells = (0..width)
        .map(|n| {
            Ok(match row.get_ref(n)? {
                ValueRef::Null => Cell::Null,
                ValueRef::Integer(value) => Cell::text(value.to_string().as_bytes()),
                ValueRef::Real(value) => Cell::text(real(text, value)?.as_bytes()),
                ValueRef::Text(value) => Cell::text(value),
                ValueRef::Blob(value) => Cell::bytes(value),
            })
        })
        .collect::<rusqlite::Result<Vec<Cell>>>()?;
    fit_row(&mut cells);
    Ok(cells)
}

fn real(text: &Connection, value: f64) -> rusqlite::Result<String> {
    text.query_row("SELECT CAST(?1 AS TEXT)", [value], |row| row.get(0))
}

fn is_interrupt(err: &rusqlite::Error) -> bool {
    err.sqlite_error_code() == Some(ErrorCode::OperationInterrupted)
}

fn error_of(err: &rusqlite::Error, sql: &str) -> Error {
    match err {
        rusqlite::Error::SqlInputError {
            error,
            msg,
            sql: part,
            offset,
        } => {
            // Of a second statement, only the rest of the text was read.
            let skipped = sql.len().saturating_sub(part.len());
            Error::new(msg)
                .with_code(error.extended_code.to_string())
                .at(sql, skipped + usize::try_from(*offset).unwrap_or_default())
        }
        rusqlite::Error::SqliteFailure(error, message) => {
            let said = message.clone().unwrap_or_else(|| error.to_string());
            let said = if said.starts_with("too many attached databases") {
                "ATTACH and VACUUM INTO are not available on a read-only connection".to_owned()
            } else {
                said
            };
            Error::new(said).with_code(error.extended_code.to_string())
        }
        rusqlite::Error::MultipleStatement => Error::new("more than one statement"),
        rusqlite::Error::Empty => Error::new("no statement"),
        err => Error::new(err.to_string()),
    }
}
