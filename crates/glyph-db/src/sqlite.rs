//! SQLite files, opened read-only.

use std::fs;
use std::path::{self, Path};
use std::time::{Duration, Instant};

use glyph_db_protocol::{
    Cell, Class, Column, Error, FromHelper, Of, Origin, PAGE_ROWS, PAGE_WEIGHT, RunId, Sql, Target,
    fit_row, row_weight,
};
use rusqlite::config::DbConfig;
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, ErrorCode, OpenFlags, Row, Rows, Statement};

use crate::session::{Idle, Mail, Mailbox, idle_deadline};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn serve(target: &Target, mailbox: &Mailbox) {
    let Target::Sqlite { path } = target;
    let (connection, text) = match open(path) {
        Ok(opened) => opened,
        Err(error) => return mailbox.not_opened(error),
    };
    let interrupt = connection.get_interrupt_handle();
    mailbox
        .canceller()
        .interrupt_with(move || interrupt.interrupt());
    mailbox.opened(format!("SQLite {}", rusqlite::version()));
    let mut next = mailbox.next();
    while let Some(mail) = next {
        next = match mail {
            Mail::Execute { run, sql } => {
                // Told once the statement, and the snapshot it held, is gone.
                let (message, after) = execute(&connection, &text, mailbox, run, &sql);
                if let Some(message) = message {
                    mailbox.end(run, &message);
                }
                match after {
                    After::Next => mailbox.next(),
                    After::Take(mail) => Some(mail),
                    After::Close => None,
                }
            }
            Mail::More(_) | Mail::Cancel(_) | Mail::CloseRun(_) | Mail::Close => mailbox.next(),
        };
    }
}

/// What a session does after a run.
enum After {
    Next,
    Take(Mail),
    Close,
}

/// The message that ends a run, none when its session closes, and what
/// is next.
type Ended = (Option<FromHelper>, After);

/// The file's connection, and a database in memory whose casts give a
/// float the text SQLite gives it.
fn open(path: &Path) -> Result<(Connection, Connection), Error> {
    // A name such as `file:x` or `:memory:` would not mean a file.
    let path = path::absolute(path).map_err(|err| Error::new(err.to_string()))?;
    // SQLite would wait for the writer of a pipe.
    let meta = fs::metadata(&path).map_err(|err| Error::new(err.to_string()))?;
    if !meta.is_file() {
        return Err(Error::new("not a file"));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let opened = || {
        let connection = Connection::open_with_flags(&path, flags)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        // `VACUUM INTO` writes a new file from a read-only connection; it
        // attaches that file first.
        connection.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
        connection.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
        Ok((connection, Connection::open_in_memory()?))
    };
    opened().map_err(|err| error_of(&err, ""))
}

/// Runs a statement and serves its pages until it ends.
fn execute(
    connection: &Connection,
    text: &Connection,
    mailbox: &Mailbox,
    run: RunId,
    sql: &Sql,
) -> Ended {
    let mut answers = Answers {
        mailbox,
        run,
        spent: Duration::ZERO,
    };
    let prepared = answers.timed(|| prepare(connection, &sql.0));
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
        Some(Err(err)) => return answers.failed_by(&err, &sql.0),
        None => return answers.cancelled(),
    };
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
            Wait::Ended(ended) => return ended,
        }
        page = match answers.timed(|| pages.page()) {
            Some(Ok(page)) => page,
            Some(Err(err)) => return answers.failed_by(&err, &sql.0),
            None => return answers.cancelled(),
        };
    }
}

enum Wait {
    More,
    Ended(Ended),
}

/// The answers of one run.
struct Answers<'a> {
    mailbox: &'a Mailbox,
    run: RunId,
    spent: Duration,
}

impl Answers<'_> {
    /// `None` when the run was cancelled before.
    fn timed<R>(&mut self, work: impl FnOnce() -> R) -> Option<R> {
        let started = Instant::now();
        let result = self.mailbox.canceller().busy(self.run, work);
        self.spent += started.elapsed();
        result
    }

    /// Waits until the next page is asked for or the result is closed.
    fn wait(&self) -> Wait {
        let until = idle_deadline();
        let ended = loop {
            match self.mailbox.next_until(until) {
                Ok(Some(Mail::More(run))) if run == self.run => return Wait::More,
                Ok(Some(Mail::Cancel(run))) if run == self.run => break self.cancelled(),
                Ok(Some(Mail::CloseRun(run))) if run == self.run => {
                    break self.closed("the result was closed", After::Next);
                }
                Ok(Some(mail @ Mail::Execute { .. })) => {
                    let reason = "the result was closed by a later statement";
                    break self.closed(reason, After::Take(mail));
                }
                Ok(Some(_)) => {}
                Ok(None) => break (None, After::Close),
                Err(Idle) => {
                    break self.closed("the result was closed after 5 minutes", After::Next);
                }
            }
        };
        Wait::Ended(ended)
    }

    fn closed(&self, reason: &str, after: After) -> Ended {
        let message = FromHelper::RunClosed {
            run: self.run,
            reason: reason.to_owned(),
        };
        (Some(message), after)
    }

    const fn cancelled(&self) -> Ended {
        (Some(FromHelper::Cancelled { run: self.run }), After::Next)
    }

    const fn failed(&self, error: Error) -> Ended {
        let of = Of::Run(self.run);
        (Some(FromHelper::Failed { of, error }), After::Next)
    }

    fn failed_by(&self, err: &rusqlite::Error, sql: &str) -> Ended {
        if is_interrupt(err) {
            return self.cancelled();
        }
        self.failed(error_of(err, sql))
    }

    fn done(&self, affected: Option<u64>) -> Ended {
        let message = FromHelper::Done {
            run: self.run,
            affected,
            elapsed_us: u64::try_from(self.spent.as_micros()).unwrap_or(u64::MAX),
        };
        (Some(message), After::Next)
    }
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
        .map(|(column, declared)| {
            let origin = match (
                column.database_name(),
                column.table_name(),
                column.origin_name(),
            ) {
                (Some(schema), Some(table), Some(name)) => Some(Origin {
                    schema: schema.to_owned(),
                    table: table.to_owned(),
                    column: name.to_owned(),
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
