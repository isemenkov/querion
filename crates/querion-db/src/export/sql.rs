//! `INSERT` statements of 100 rows in the connection's dialect, every name
//! quoted.

use std::io::{self, Write};

use querion_db_protocol::Table;
use querion_sql::Dialect;

use super::{Value, is_number, write_hex};

/// Rows an `INSERT` holds at most.
pub(super) const STATEMENT_ROWS: usize = 100;

#[derive(Debug)]
pub(super) struct Sql {
    dialect: Dialect,
    /// `INSERT INTO … VALUES`.
    insert: Vec<u8>,
    /// Rows of the statement not ended yet.
    open: usize,
}

impl Sql {
    pub(super) fn new(dialect: Dialect, table: &Table, names: &[&str], identity: bool) -> Self {
        let mut insert = String::from("INSERT INTO ");
        insert.push_str(&target(table, dialect));
        insert.push_str(" (");
        for (n, name) in names.iter().enumerate() {
            if n > 0 {
                insert.push_str(", ");
            }
            insert.push_str(&quoted(name, dialect));
        }
        insert.push(')');
        if identity && dialect == Dialect::Postgres {
            insert.push_str(" OVERRIDING SYSTEM VALUE");
        }
        insert.push_str(" VALUES");
        Self {
            dialect,
            insert: insert.into_bytes(),
            open: 0,
        }
    }

    pub(super) fn row(&mut self, out: &mut impl Write, values: &[&Value<'_>]) -> io::Result<()> {
        if self.open == 0 {
            out.write_all(&self.insert)?;
            out.write_all(b"\n(")?;
        } else {
            out.write_all(b",\n(")?;
        }
        for (n, value) in values.iter().enumerate() {
            if n > 0 {
                out.write_all(b", ")?;
            }
            self.literal(out, value)?;
        }
        out.write_all(b")")?;
        self.open += 1;
        if self.open == STATEMENT_ROWS {
            self.open = 0;
            out.write_all(b";\n")?;
        }
        Ok(())
    }

    pub(super) fn tail(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.open > 0 {
            self.open = 0;
            out.write_all(b";\n")?;
        }
        Ok(())
    }

    fn literal(&self, out: &mut impl Write, value: &Value<'_>) -> io::Result<()> {
        match (value, self.dialect) {
            (Value::Null, _) => out.write_all(b"NULL"),
            // A negative zero as a number is an integer's zero.
            (Value::Number(text), _) if is_number(text) && !is_negative_zero(text) => {
                out.write_all(text.as_bytes())
            }
            (Value::Number(text) | Value::Text(text) | Value::Json(text), _) => {
                string(out, text, self.dialect)
            }
            (Value::Bool(yes), Dialect::Sqlite) => out.write_all(if *yes { b"1" } else { b"0" }),
            (Value::Bool(yes), _) => out.write_all(if *yes { b"TRUE" } else { b"FALSE" }),
            (Value::Bytes(bytes), Dialect::Postgres) => {
                out.write_all(b"'\\x")?;
                write_hex(out, bytes)?;
                out.write_all(b"'::bytea")
            }
            (Value::Bytes(bytes), _) => {
                out.write_all(b"X'")?;
                write_hex(out, bytes)?;
                out.write_all(b"'")
            }
        }
    }
}

fn is_negative_zero(text: &str) -> bool {
    text.strip_prefix('-').is_some_and(|rest| {
        rest.split(['e', 'E'])
            .next()
            .is_some_and(|digits| digits.bytes().all(|byte| byte == b'0' || byte == b'.'))
    })
}

/// The table's name as the `INSERT` gives it: with its schema in
/// PostgreSQL, and in SQLite when it is not of the main file; a MySQL
/// file goes into whichever database is chosen.
fn target(table: &Table, dialect: Dialect) -> String {
    let schema = table.schema.as_deref().filter(|schema| match dialect {
        Dialect::Postgres => true,
        Dialect::Sqlite => *schema != "main",
        Dialect::Mysql => false,
    });
    match schema {
        Some(schema) => format!(
            "{}.{}",
            quoted(schema, dialect),
            quoted(&table.name, dialect)
        ),
        None => quoted(&table.name, dialect),
    }
}

fn quoted(name: &str, dialect: Dialect) -> String {
    let quote = if dialect == Dialect::Mysql { '`' } else { '"' };
    let mut text = String::with_capacity(name.len() + 2);
    text.push(quote);
    for c in name.chars() {
        if c == quote {
            text.push(quote);
        }
        text.push(c);
    }
    text.push(quote);
    text
}

/// A string literal: quotes doubled; in MySQL, which reads backslash
/// escapes by default, backslash, NUL and Ctrl-Z escaped as `mysqldump`
/// does.
fn string(out: &mut impl Write, text: &str, dialect: Dialect) -> io::Result<()> {
    out.write_all(b"'")?;
    let mut start = 0;
    for (at, c) in text.bytes().enumerate() {
        let escape: &[u8] = match (c, dialect) {
            (b'\'', _) => b"''",
            (b'\\', Dialect::Mysql) => b"\\\\",
            (0, Dialect::Mysql) => b"\\0",
            (0x1a, Dialect::Mysql) => b"\\Z",
            _ => continue,
        };
        out.write_all(&text.as_bytes()[start..at])?;
        out.write_all(escape)?;
        start = at + 1;
    }
    out.write_all(&text.as_bytes()[start..])?;
    out.write_all(b"'")
}
