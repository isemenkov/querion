//! CSV by RFC 4180, with a header: NULL an empty field, empty text `""`.
//! TSV in PostgreSQL's `COPY` text form: NULL `\N`, tab, line breaks and
//! backslash escaped.

use std::io::{self, Write};

use super::{Value, write_hex};

pub(super) fn csv_head(out: &mut impl Write, names: &[&str]) -> io::Result<()> {
    for (n, name) in names.iter().enumerate() {
        if n > 0 {
            out.write_all(b",")?;
        }
        csv_text(out, name)?;
    }
    out.write_all(b"\r\n")
}

pub(super) fn csv_row(out: &mut impl Write, values: &[&Value<'_>]) -> io::Result<()> {
    for (n, value) in values.iter().enumerate() {
        if n > 0 {
            out.write_all(b",")?;
        }
        match value {
            Value::Null => {}
            Value::Text(text) | Value::Json(text) | Value::Number(text) => csv_text(out, text)?,
            Value::Bool(true) => out.write_all(b"true")?,
            Value::Bool(false) => out.write_all(b"false")?,
            Value::Bytes(bytes) => {
                out.write_all(b"\\x")?;
                write_hex(out, bytes)?;
            }
        }
    }
    out.write_all(b"\r\n")
}

/// Quoted when empty, so that it is not NULL, or when it holds what ends
/// a field.
fn csv_text(out: &mut impl Write, text: &str) -> io::Result<()> {
    let quoted = text.is_empty() || text.contains([',', '"', '\r', '\n']);
    if !quoted {
        return out.write_all(text.as_bytes());
    }
    out.write_all(b"\"")?;
    let mut parts = text.split('"');
    if let Some(first) = parts.next() {
        out.write_all(first.as_bytes())?;
    }
    for part in parts {
        out.write_all(b"\"\"")?;
        out.write_all(part.as_bytes())?;
    }
    out.write_all(b"\"")
}

pub(super) fn tsv_head(out: &mut impl Write, names: &[&str]) -> io::Result<()> {
    for (n, name) in names.iter().enumerate() {
        if n > 0 {
            out.write_all(b"\t")?;
        }
        tsv_text(out, name)?;
    }
    out.write_all(b"\n")
}

pub(super) fn tsv_row(out: &mut impl Write, values: &[&Value<'_>]) -> io::Result<()> {
    for (n, value) in values.iter().enumerate() {
        if n > 0 {
            out.write_all(b"\t")?;
        }
        match value {
            Value::Null => out.write_all(b"\\N")?,
            Value::Text(text) | Value::Json(text) | Value::Number(text) => tsv_text(out, text)?,
            Value::Bool(true) => out.write_all(b"true")?,
            Value::Bool(false) => out.write_all(b"false")?,
            Value::Bytes(bytes) => {
                out.write_all(b"\\\\x")?;
                write_hex(out, bytes)?;
            }
        }
    }
    out.write_all(b"\n")
}

fn tsv_text(out: &mut impl Write, text: &str) -> io::Result<()> {
    let mut start = 0;
    for (at, c) in text.bytes().enumerate() {
        let escape: &[u8] = match c {
            b'\\' => b"\\\\",
            b'\t' => b"\\t",
            b'\n' => b"\\n",
            b'\r' => b"\\r",
            _ => continue,
        };
        out.write_all(&text.as_bytes()[start..at])?;
        out.write_all(escape)?;
        start = at + 1;
    }
    out.write_all(&text.as_bytes()[start..])
}
