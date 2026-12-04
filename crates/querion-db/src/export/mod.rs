//! Exports: a query's rows read whole, to their end, and written to a
//! temporary file beside the target, which takes the target's place once
//! complete. No row crosses the pipe to Querion.

mod csv;
mod json;
mod sql;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use querion_db_protocol::{Column, Error, Export, Format, FromHelper, RunId, Table};
use querion_sql::{Dialect, statements};
use tempfile::NamedTempFile;

use crate::session::Mailbox;

/// How often `Exporting` is sent.
const PROGRESS: Duration = Duration::from_millis(500);
/// Rows between two looks at whether the export was cancelled.
const LOOK_EVERY: u64 = 64;
const WRITE_BUFFER: usize = 256 * 1024;
pub(crate) const ONLY_QUERIES: &str = "only queries can be exported";

/// One value as its engine read it, whole.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value<'a> {
    Null,
    Text(Cow<'a, str>),
    /// A number in the engine's own text.
    Number(Cow<'a, str>),
    Bool(bool),
    /// JSON text.
    Json(Cow<'a, str>),
    Bytes(Cow<'a, [u8]>),
}

/// The columns of the export's table that cannot be inserted into.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Generated {
    /// Computed from the other columns.
    pub(crate) generated: BTreeSet<String>,
    /// PostgreSQL's `GENERATED ALWAYS AS IDENTITY`, which an `INSERT`
    /// gives a value only with `OVERRIDING SYSTEM VALUE`.
    pub(crate) identity: BTreeSet<String>,
}

/// Whether the text is one statement that reads rows: its first word
/// begins a query.
pub(crate) fn is_query(sql: &str, dialect: Dialect) -> bool {
    let found = statements(sql, dialect);
    let [statement] = found.as_slice() else {
        return false;
    };
    statement.keyword.as_ref().is_some_and(|range| {
        ["select", "with", "values", "table"]
            .iter()
            .any(|word| sql[range.clone()].eq_ignore_ascii_case(word))
    })
}

/// The table the `INSERT`s of an SQL export name: the one asked for, else
/// the one every column is of. `None` for the other formats.
pub(crate) fn table(export: &Export, columns: &[Column]) -> Result<Option<Table>, Error> {
    if export.format != Format::Sql {
        return Ok(None);
    }
    if let Some(table) = &export.table {
        return Ok(Some(table.clone()));
    }
    let mut origins = columns.iter().map(|column| column.origin.as_ref());
    let first = origins.next().flatten();
    match first {
        Some(first)
            if origins.all(|origin| {
                origin.is_some_and(|origin| {
                    origin.schema == first.schema && origin.table == first.table
                })
            }) =>
        {
            Ok(Some(Table {
                schema: Some(first.schema.clone()),
                name: first.table.clone(),
            }))
        }
        _ => Err(Error::new(
            "SQL export needs every column from one table; CSV, TSV and JSON take any query",
        )),
    }
}

/// Which columns are written: in SQL those the table computes are left
/// out.
fn kept(columns: &[Column], table: Option<&Table>, generated: &Generated) -> Vec<bool> {
    columns
        .iter()
        .map(|column| table.is_none_or(|table| !of(column, table, &generated.generated)))
        .collect()
}

/// Whether the column is one of `names` of the table.
fn of(column: &Column, table: &Table, names: &BTreeSet<String>) -> bool {
    match &column.origin {
        Some(origin) => {
            origin.table == table.name
                && table
                    .schema
                    .as_ref()
                    .is_none_or(|schema| *schema == origin.schema)
                && names.contains(&origin.column)
        }
        None => names.contains(&column.name),
    }
}

/// Writes rows in one format.
#[derive(Debug)]
enum Encoder {
    Csv,
    Tsv,
    Json(json::Json),
    Sql(sql::Sql),
}

impl Encoder {
    fn head(&mut self, out: &mut impl Write, names: &[&str]) -> io::Result<()> {
        match self {
            Self::Csv => csv::csv_head(out, names),
            Self::Tsv => csv::tsv_head(out, names),
            Self::Json(json) => json.head(out),
            Self::Sql(_) => Ok(()),
        }
    }

    fn row(&mut self, out: &mut impl Write, values: &[&Value<'_>]) -> io::Result<()> {
        match self {
            Self::Csv => csv::csv_row(out, values),
            Self::Tsv => csv::tsv_row(out, values),
            Self::Json(json) => json.row(out, values),
            Self::Sql(sql) => sql.row(out, values),
        }
    }

    fn tail(&mut self, out: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Csv | Self::Tsv => Ok(()),
            Self::Json(json) => json.tail(out),
            Self::Sql(sql) => sql.tail(out),
        }
    }
}

/// Counts the bytes written through it.
#[derive(Debug)]
struct Counted<W> {
    inner: W,
    bytes: u64,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Rows written in a format, pure apart from `out`.
#[derive(Debug)]
pub(crate) struct Writer<W> {
    encoder: Encoder,
    keep: Vec<bool>,
    out: Counted<W>,
    rows: u64,
}

/// What the table an SQL export inserts into is, besides its name.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Insert<'a> {
    pub(crate) table: Option<&'a Table>,
    pub(crate) generated: &'a Generated,
    pub(crate) dialect: Dialect,
}

impl<W: Write> Writer<W> {
    /// Writes the head; a name repeated is refused where a name is a key.
    pub(crate) fn new(
        out: W,
        format: Format,
        columns: &[Column],
        into: Insert<'_>,
    ) -> Result<Self, WriteError> {
        let keep = kept(columns, into.table, into.generated);
        let names: Vec<&str> = columns
            .iter()
            .zip(&keep)
            .filter(|(_, keep)| **keep)
            .map(|(column, _)| column.name.as_str())
            .collect();
        if matches!(format, Format::Json | Format::Jsonl | Format::Sql) {
            let mut seen = BTreeSet::new();
            if let Some(name) = names.iter().find(|name| !seen.insert(**name)) {
                let what = if format == Format::Sql { "SQL" } else { "JSON" };
                return Err(WriteError::Refused(Error::new(format!(
                    "the column name {name} is repeated; {what} needs each name once"
                ))));
            }
        }
        if names.is_empty() {
            return Err(WriteError::Refused(Error::new(
                "every column of the result is generated by the table",
            )));
        }
        let mut encoder = match format {
            Format::Csv => Encoder::Csv,
            Format::Tsv => Encoder::Tsv,
            Format::Json => Encoder::Json(json::Json::new(&names, false)),
            Format::Jsonl => Encoder::Json(json::Json::new(&names, true)),
            Format::Sql => {
                let table = into.table.ok_or_else(|| {
                    WriteError::Refused(Error::new("SQL export needs a table to insert into"))
                })?;
                let identity = columns
                    .iter()
                    .zip(&keep)
                    .any(|(column, keep)| *keep && of(column, table, &into.generated.identity));
                Encoder::Sql(sql::Sql::new(into.dialect, table, &names, identity))
            }
        };
        let mut out = Counted {
            inner: out,
            bytes: 0,
        };
        encoder.head(&mut out, &names).map_err(WriteError::Io)?;
        Ok(Self {
            encoder,
            keep,
            out,
            rows: 0,
        })
    }

    pub(crate) fn row(&mut self, values: &[Value<'_>]) -> io::Result<()> {
        let kept: Vec<&Value<'_>> = values
            .iter()
            .zip(&self.keep)
            .filter(|(_, keep)| **keep)
            .map(|(value, _)| value)
            .collect();
        self.encoder.row(&mut self.out, &kept)?;
        self.rows += 1;
        Ok(())
    }

    pub(crate) const fn rows(&self) -> u64 {
        self.rows
    }

    pub(crate) const fn bytes(&self) -> u64 {
        self.out.bytes
    }

    /// Writes the tail and flushes; the writer back, with the rows and
    /// bytes written.
    pub(crate) fn finish(mut self) -> io::Result<(W, u64, u64)> {
        self.encoder.tail(&mut self.out)?;
        self.out.flush()?;
        Ok((self.out.inner, self.rows, self.out.bytes))
    }
}

/// Why writing did not start.
#[derive(Debug)]
pub(crate) enum WriteError {
    Refused(Error),
    Io(io::Error),
}

/// Why an export stopped before its end.
#[derive(Debug)]
pub(crate) enum Stop {
    Cancelled,
    Failed(Error),
}

/// Where an export's rows go until they take the target's place.
pub(crate) trait Sink: Write + Sized {
    /// Puts the complete file at `path`.
    fn place(self, path: &Path, replace: bool) -> Result<(), Error>;
}

impl Sink for NamedTempFile {
    fn place(self, path: &Path, replace: bool) -> Result<(), Error> {
        place(self, path, replace)
    }
}

/// An export being written: its file, which goes on any error, its
/// progress and its cancel.
pub(crate) struct Run<'a, S: Sink = NamedTempFile> {
    mailbox: &'a Mailbox,
    id: RunId,
    export: &'a Export,
    writer: Writer<BufWriter<S>>,
    started: Instant,
    told: Instant,
}

impl<'a> Run<'a> {
    /// Makes the temporary file beside the target and writes its head.
    pub(crate) fn start(
        mailbox: &'a Mailbox,
        run: RunId,
        export: &'a Export,
        columns: &[Column],
        into: Insert<'_>,
    ) -> Result<Self, Error> {
        Self::start_with(mailbox, run, export, (columns, into), temporary)
    }
}

impl<'a, S: Sink> Run<'a, S> {
    /// As `start`, the sink made by `make`.
    pub(crate) fn start_with(
        mailbox: &'a Mailbox,
        run: RunId,
        export: &'a Export,
        (columns, into): (&[Column], Insert<'_>),
        make: impl FnOnce(&Path) -> io::Result<S>,
    ) -> Result<Self, Error> {
        let sink = make(&export.path).map_err(|err| cannot_write(&export.path, &err))?;
        let out = BufWriter::with_capacity(WRITE_BUFFER, sink);
        let writer = match Writer::new(out, export.format, columns, into) {
            Ok(writer) => writer,
            Err(WriteError::Refused(error)) => return Err(error),
            Err(WriteError::Io(err)) => return Err(cannot_write(&export.path, &err)),
        };
        Ok(Self {
            mailbox,
            id: run,
            export,
            writer,
            started: Instant::now(),
            told: Instant::now(),
        })
    }

    pub(crate) fn row(&mut self, values: &[Value<'_>]) -> Result<(), Stop> {
        self.writer
            .row(values)
            .map_err(|err| Stop::Failed(cannot_write(&self.export.path, &err)))?;
        if self.writer.rows().is_multiple_of(LOOK_EVERY) {
            self.look()?;
        }
        Ok(())
    }

    /// Stops when the run was cancelled or its session closes; says how
    /// far it is when the time has come.
    pub(crate) fn look(&mut self) -> Result<(), Stop> {
        let canceller = self.mailbox.canceller();
        if canceller.was_cancelled(self.id) || canceller.is_closing() {
            return Err(Stop::Cancelled);
        }
        if self.told.elapsed() >= PROGRESS {
            self.told = Instant::now();
            self.mailbox.send(&FromHelper::Exporting {
                run: self.id,
                rows: self.writer.rows(),
                bytes: self.writer.bytes(),
                elapsed_us: u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX),
            });
        }
        Ok(())
    }

    /// Completes the file and puts it in its place: the rows and bytes
    /// written.
    pub(crate) fn finish(self) -> Result<(u64, u64), Error> {
        let path = &self.export.path;
        let (out, rows, bytes) = self
            .writer
            .finish()
            .map_err(|err| cannot_write(path, &err))?;
        let sink = out
            .into_inner()
            .map_err(|err| cannot_write(path, err.error()))?;
        sink.place(path, self.export.replace)?;
        Ok((rows, bytes))
    }
}

/// A file beside `path`, `0600`, removed when dropped.
pub(crate) fn temporary(path: &Path) -> io::Result<NamedTempFile> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path.file_name().map_or_else(
        || "export".into(),
        |name| name.to_string_lossy().into_owned(),
    );
    tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(".part")
        .tempfile_in(dir)
}

/// Gives the complete file the mode of the one it replaces, else the one
/// the umask leaves, and renames it to `path`.
fn place(file: NamedTempFile, path: &Path, replace: bool) -> Result<(), Error> {
    let written = |err: &io::Error| cannot_write(path, err);
    file.as_file().sync_all().map_err(|err| written(&err))?;
    let mode = match fs::metadata(path) {
        Ok(meta) if replace => meta.permissions().mode() & 0o7777,
        _ => 0o666 & !umask(),
    };
    file.as_file()
        .set_permissions(Permissions::from_mode(mode))
        .map_err(|err| written(&err))?;
    let placed = if replace {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    };
    match placed {
        Ok(_) => Ok(()),
        Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => Err(Error::new(format!(
            "{} was made meanwhile; export again to replace it",
            shown(path)
        ))),
        Err(err) => Err(written(&err.error)),
    }
}

/// The process's umask, which only Linux shows without changing it.
fn umask() -> u32 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let line = status.lines().find(|line| line.starts_with("Umask:"))?;
            u32::from_str_radix(line["Umask:".len()..].trim(), 8).ok()
        })
        .unwrap_or(0o022)
}

fn shown(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn cannot_write(path: &Path, err: &io::Error) -> Error {
    Error::new(format!("cannot write {}: {err}", shown(path)))
}

/// The bytes of PostgreSQL's hex text of a `bytea`, `\x…`.
pub(crate) fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    let digits = text.strip_prefix("\\x")?.as_bytes();
    if digits.len() % 2 != 0 {
        return None;
    }
    let digit = |c: u8| char::from(c).to_digit(16);
    digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[high, low]| u8::try_from(digit(*high)? * 16 + digit(*low)?).ok())
        .collect()
}

/// `bytes` as lowercase hex digits.
fn write_hex(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut buffer = [0; 1024];
    for chunk in bytes.chunks(buffer.len() / 2) {
        for (n, byte) in chunk.iter().enumerate() {
            buffer[2 * n] = DIGITS[usize::from(byte >> 4)];
            buffer[2 * n + 1] = DIGITS[usize::from(byte & 0xf)];
        }
        out.write_all(&buffer[..2 * chunk.len()])?;
    }
    Ok(())
}

/// Whether `text` is a number in JSON's grammar, which SQL reads too.
fn is_number(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = usize::from(bytes.first() == Some(&b'-'));
    let digits = |at: &mut usize| {
        let start = *at;
        while bytes.get(*at).is_some_and(u8::is_ascii_digit) {
            *at += 1;
        }
        *at - start
    };
    let whole = digits(&mut at);
    if whole == 0 || (whole > 1 && bytes[at - whole] == b'0') {
        return false;
    }
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        if digits(&mut at) == 0 {
            return false;
        }
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        if digits(&mut at) == 0 {
            return false;
        }
    }
    at == bytes.len()
}

#[cfg(test)]
mod tests;
