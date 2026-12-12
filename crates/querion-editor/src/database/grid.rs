//! The result grid: the rows of a result as a generated document, one
//! line per row, each cell padded to its column's width and joined by
//! ` │ `, with the values and where each cell lies kept beside the text.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::{Range, RangeInclusive};

use querion_config::Color;
use querion_core::{Rope, RopeBuilder, RopeSlice, Selection};
use querion_db_protocol::{BYTES_LIMIT, Cell, Class, Column, TEXT_LIMIT};
use unicode_width::UnicodeWidthChar;

use crate::command::{Command, Context, Handler, Scope};
use crate::cursor::cursor_position;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::markup::{Markup, Role};
use crate::register::CLIPBOARD;
use crate::view::ViewId;

/// Cells a column takes at most as the first page sets it.
pub const MAX_WIDTH: usize = 40;
/// Cells a column takes at least.
pub const MIN_WIDTH: usize = 3;
/// Cells `database_column_fit` gives a column at most.
pub const FIT_WIDTH: usize = 200;
/// Cells `database_column_widen` and `_narrow` change a column by.
pub const WIDTH_STEP: usize = 4;
pub const SEPARATOR: &str = " │ ";
const SEPARATOR_CHARS: usize = 3;
/// Rows a grid reads at most.
pub const ROW_CAP: usize = 200_000;
/// Bytes of cells a grid holds at most.
pub const BYTE_CAP: usize = 256 << 20;
/// Bytes a cell weighs beside its value.
const CELL_WEIGHT: usize = 32;
/// Rows before the end where the next page is asked for.
pub const GRID_AHEAD: usize = 200;
/// Bytes of a binary value its cell shows.
const SHOWN_BYTES: usize = 16;
pub const NULL: &str = "NULL";
/// What a cell set to its column's default shows.
pub const DEFAULT: &str = "DEFAULT";
/// Cells the key mark and its space take before a key column's name.
pub const KEY_MARK: usize = 2;
/// Selections `database_column_select` makes at most.
pub const MAX_SELECTIONS: usize = 10_000;
const NOT_IN_GRID: &str = "not in a result";
const NO_ROWS: &str = "the result has no rows";

pub(crate) const BUILTIN: [Command; 14] = [
    Command {
        name: "database_cell_next",
        doc: "Select the next cell of the result, on to the next row.",
        run: Handler::Fallible(database_cell_next),
        scope: Scope::Text,
    },
    Command {
        name: "database_cell_prev",
        doc: "Select the previous cell of the result, back to the row before.",
        run: Handler::Fallible(database_cell_prev),
        scope: Scope::Text,
    },
    Command {
        name: "database_cell_down",
        doc: "Select the cell below in the result.",
        run: Handler::Fallible(database_cell_down),
        scope: Scope::Text,
    },
    Command {
        name: "database_cell_up",
        doc: "Select the cell above in the result.",
        run: Handler::Fallible(database_cell_up),
        scope: Scope::Text,
    },
    Command {
        name: "database_row_select",
        doc: "Select the rows of the result the selections are on.",
        run: Handler::Fallible(database_row_select),
        scope: Scope::Text,
    },
    Command {
        name: "database_column_select",
        doc: "Select the cursor's column in every read row of the result.",
        run: Handler::Fallible(database_column_select),
        scope: Scope::Text,
    },
    Command {
        name: "database_copy_tsv",
        doc: "Copy the cells the selections touch as tab-separated values.",
        run: Handler::Plain(database_copy_tsv),
        scope: Scope::Text,
    },
    Command {
        name: "database_copy_csv",
        doc: "Copy the cells the selections touch as comma-separated values.",
        run: Handler::Plain(database_copy_csv),
        scope: Scope::Text,
    },
    Command {
        name: "database_copy_tsv_with_header",
        doc: "Copy the cells the selections touch as tab-separated values, the column names first.",
        run: Handler::Plain(database_copy_tsv_with_header),
        scope: Scope::Text,
    },
    Command {
        name: "database_copy_csv_with_header",
        doc: "Copy the cells the selections touch as comma-separated values, the column names first.",
        run: Handler::Plain(database_copy_csv_with_header),
        scope: Scope::Text,
    },
    Command {
        name: "database_show_cell",
        doc: "Show the whole value of the cell under the cursor.",
        run: Handler::Plain(database_show_cell),
        scope: Scope::Text,
    },
    Command {
        name: "database_column_fit",
        doc: "Fit the cursor's column to its read values.",
        run: Handler::Plain(database_column_fit),
        scope: Scope::Text,
    },
    Command {
        name: "database_column_widen",
        doc: "Widen the cursor's column by 4 cells, times the count.",
        run: Handler::Plain(database_column_widen),
        scope: Scope::Text,
    },
    Command {
        name: "database_column_narrow",
        doc: "Narrow the cursor's column by 4 cells, times the count.",
        run: Handler::Plain(database_column_narrow),
        scope: Scope::Text,
    },
];

/// Where the cells of a row lie in its line: each cell's first char,
/// then the line's length.
type Offsets = Box<[u32]>;

/// A row's changes waiting to be submitted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Pending {
    /// The row as read; `None` for a row added.
    pub(crate) read: Option<Vec<Cell>>,
    /// The columns set to their default.
    pub(crate) defaults: BTreeSet<usize>,
    pub(crate) deleted: bool,
}

impl Pending {
    /// Whether column `n` of `cells`, the row now, differs from the row
    /// read.
    fn changed(&self, cells: &[Cell], n: usize) -> bool {
        match &self.read {
            None => true,
            Some(read) => self.defaults.contains(&n) || read.get(n) != cells.get(n),
        }
    }
}

/// What a row of a grid waits to become.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    Read,
    Changed,
    Added,
    Deleted,
}

/// A result's columns and the rows read of it, with how its lines are
/// laid out, and the changes of its rows not submitted yet.
#[derive(Debug, Clone)]
pub struct Grid {
    columns: Vec<Column>,
    rows: Vec<Vec<Cell>>,
    widths: Vec<usize>,
    /// The offsets of a plain row: one whose every cell shows as many
    /// chars as it takes cells.
    plain: Offsets,
    /// The offsets of each row that is not plain.
    offsets: Vec<Option<Offsets>>,
    bytes: usize,
    /// Each row's changes.
    pending: Vec<Option<Box<Pending>>>,
    added: usize,
    /// Raised each time rows are added or go, so that a row's number
    /// kept elsewhere is known to be stale.
    pub(crate) shape: u64,
    /// The connection of the session its rows came from, whose color
    /// tints it as `databases.toml` has it now.
    pub(crate) connection: Option<String>,
}

impl Grid {
    /// A grid of `columns` sized to them and `rows`, the first page,
    /// with its text and whether a cap was reached.
    #[must_use]
    pub fn new(columns: Vec<Column>, rows: Vec<Vec<Cell>>) -> (Self, String, bool) {
        let widths = columns
            .iter()
            .enumerate()
            .map(|(n, column)| {
                let widest = rows
                    .iter()
                    .filter_map(|row| row.get(n))
                    .map(|cell| width_of(&shown(cell)))
                    .chain([header_width(column)])
                    .max()
                    .unwrap_or(0);
                widest.clamp(MIN_WIDTH, MAX_WIDTH)
            })
            .collect();
        let mut grid = Self {
            plain: plain_offsets(&[]),
            columns,
            rows: Vec::new(),
            widths,
            offsets: Vec::new(),
            bytes: 0,
            pending: Vec::new(),
            added: 0,
            shape: 0,
            connection: None,
        };
        grid.plain = plain_offsets(&grid.widths);
        let (text, capped) = grid.append(rows);
        (grid, text, capped)
    }

    /// Appends the rows the caps leave room for; the text to append to
    /// the document and whether a cap was reached.
    pub fn append(&mut self, rows: Vec<Vec<Cell>>) -> (String, bool) {
        let mut text = String::with_capacity(self.plain_bytes(rows.len()));
        let mut starts = Vec::with_capacity(self.columns.len() + 1);
        let mut capped = false;
        for row in rows {
            if self.rows.len() >= ROW_CAP || self.bytes >= BYTE_CAP {
                capped = true;
                break;
            }
            if !self.rows.is_empty() {
                text.push('\n');
            }
            let offsets = self.push_line(&mut text, &row, None, &mut starts);
            self.bytes += row.iter().map(weight).sum::<usize>();
            self.offsets.push(offsets);
            self.rows.push(row);
            self.pending.push(None);
        }
        capped |= self.rows.len() >= ROW_CAP || self.bytes >= BYTE_CAP;
        (text, capped)
    }

    /// Pushes the row's line, giving its offsets when it is not plain;
    /// `starts` is room for them, kept between rows.
    fn push_line(
        &self,
        text: &mut String,
        row: &[Cell],
        defaults: Option<&BTreeSet<usize>>,
        starts: &mut Vec<u32>,
    ) -> Option<Offsets> {
        starts.clear();
        let mut at = 0;
        let mut plain = true;
        for (n, column) in self.columns.iter().enumerate() {
            if n > 0 {
                text.push_str(SEPARATOR);
                at += SEPARATOR_CHARS;
            }
            starts.push(to_u32(at));
            let cell = row.get(n).unwrap_or(&Cell::Null);
            let width = self.widths[n];
            let value = if defaults.is_some_and(|defaults| defaults.contains(&n)) {
                Cow::Borrowed(DEFAULT)
            } else {
                shown(cell)
            };
            let chars = push_fitted(text, &value, width, column.class == Class::Number);
            plain &= chars == width;
            at += chars;
        }
        starts.push(to_u32(at));
        (!plain).then(|| starts.as_slice().into())
    }

    /// Bytes `rows` plain lines and their breaks take.
    fn plain_bytes(&self, rows: usize) -> usize {
        let chars = self.plain.last().map_or(0, |&end| end as usize);
        let separators = self.columns.len().saturating_sub(1);
        rows.saturating_mul(chars + separators * (SEPARATOR.len() - SEPARATOR_CHARS) + 1)
    }

    /// The whole text, every row laid out at the current widths.
    #[must_use]
    pub fn text(&mut self) -> String {
        self.lines(0..self.rows.len())
    }

    /// The whole text as a rope, built line by line.
    fn rope(&mut self) -> Rope {
        let mut builder = RopeBuilder::new();
        let mut line = String::new();
        let mut starts = Vec::with_capacity(self.columns.len() + 1);
        for row in 0..self.rows.len() {
            line.clear();
            if row > 0 {
                line.push('\n');
            }
            let offsets =
                self.push_line(&mut line, &self.rows[row], self.defaults(row), &mut starts);
            self.offsets[row] = offsets;
            builder.append(&line);
        }
        builder.finish()
    }

    /// The lines of `rows` laid out at the current widths, joined by
    /// line breaks, their offsets kept.
    fn lines(&mut self, rows: Range<usize>) -> String {
        let mut text = String::with_capacity(self.plain_bytes(rows.len()));
        let mut starts = Vec::with_capacity(self.columns.len() + 1);
        let first = rows.start;
        for row in rows {
            if row > first {
                text.push('\n');
            }
            let offsets =
                self.push_line(&mut text, &self.rows[row], self.defaults(row), &mut starts);
            self.offsets[row] = offsets;
        }
        text
    }

    #[must_use]
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    #[must_use]
    pub fn widths(&self) -> &[usize] {
        &self.widths
    }

    /// Rows shown: those read and those added.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Rows read of the result.
    #[must_use]
    pub fn read_len(&self) -> usize {
        self.rows.len() - self.added
    }

    fn defaults(&self, row: usize) -> Option<&BTreeSet<usize>> {
        Some(&self.pending.get(row)?.as_deref()?.defaults)
    }

    pub(crate) fn pending(&self, row: usize) -> Option<&Pending> {
        self.pending.get(row)?.as_deref()
    }

    /// The rows with changes, in order.
    pub(crate) fn changed_rows(&self) -> impl Iterator<Item = (usize, &Pending)> {
        self.pending
            .iter()
            .enumerate()
            .filter_map(|(row, pending)| Some((row, pending.as_deref()?)))
    }

    /// Whether any row waits to be submitted.
    #[must_use]
    pub fn has_changes(&self) -> bool {
        self.pending.iter().any(Option::is_some)
    }

    /// What the row waits to become.
    #[must_use]
    pub fn row_state(&self, row: usize) -> RowState {
        match self.pending(row) {
            None => RowState::Read,
            Some(pending) if pending.read.is_none() => RowState::Added,
            Some(pending) if pending.deleted => RowState::Deleted,
            Some(_) => RowState::Changed,
        }
    }

    /// The chars of the line of a changed row that show its changed
    /// cells, padding in.
    #[must_use]
    pub fn changed_cells(&self, row: usize) -> Vec<Range<usize>> {
        let (Some(pending), Some(cells)) = (self.pending(row), self.rows.get(row)) else {
            return Vec::new();
        };
        (0..self.columns.len())
            .filter(|&n| pending.changed(cells, n))
            .filter_map(|n| self.cell_span(row, n))
            .collect()
    }

    /// Sets the cell to `cell`, or to its column's default with
    /// `default`; its line is laid out by `text`.
    pub(crate) fn set_cell(&mut self, row: usize, column: usize, cell: Cell, default: bool) {
        let Some(cells) = self.rows.get_mut(row) else {
            return;
        };
        if column >= cells.len() {
            return;
        }
        let pending = self.pending[row].get_or_insert_with(|| {
            Box::new(Pending {
                read: Some(cells.clone()),
                ..Pending::default()
            })
        });
        cells[column] = cell;
        if default {
            pending.defaults.insert(column);
        } else {
            pending.defaults.remove(&column);
        }
        self.settle(row);
    }

    /// Drops the row's changes when it is a read row back as it was.
    fn settle(&mut self, row: usize) {
        let (Some(Some(pending)), Some(cells)) = (self.pending.get(row), self.rows.get(row)) else {
            return;
        };
        let same = pending
            .read
            .as_ref()
            .is_some_and(|read| !pending.deleted && pending.defaults.is_empty() && read == cells);
        if same {
            self.pending[row] = None;
        }
    }

    /// Adds a row at `at` whose cells are `cells`, the columns of
    /// `defaults` set to their default.
    pub(crate) fn insert_row(&mut self, at: usize, cells: Vec<Cell>, defaults: BTreeSet<usize>) {
        let at = at.min(self.rows.len());
        self.shape += 1;
        self.rows.insert(at, cells);
        self.offsets.insert(at, None);
        self.pending.insert(
            at,
            Some(Box::new(Pending {
                read: None,
                defaults,
                deleted: false,
            })),
        );
        self.added += 1;
    }

    fn remove_row(&mut self, row: usize) {
        if row >= self.rows.len() {
            return;
        }
        self.shape += 1;
        self.rows.remove(row);
        self.offsets.remove(row);
        if self.pending.remove(row).is_some_and(|p| p.read.is_none()) {
            self.added -= 1;
        }
    }

    /// Deletes a read row, or keeps it again; an added row goes. True
    /// when the row went.
    pub(crate) fn toggle_delete(&mut self, row: usize) -> bool {
        if self.row_state(row) == RowState::Added {
            self.remove_row(row);
            return true;
        }
        let Some(cells) = self.rows.get(row) else {
            return false;
        };
        let pending = self.pending[row].get_or_insert_with(|| {
            Box::new(Pending {
                read: Some(cells.clone()),
                ..Pending::default()
            })
        });
        pending.deleted = !pending.deleted;
        self.settle(row);
        false
    }

    /// Drops the row's changes: an added row goes, a read row is as it
    /// was read. True when the row went.
    pub(crate) fn revert(&mut self, row: usize) -> bool {
        let Some(pending) = self.pending.get_mut(row).and_then(Option::take) else {
            return false;
        };
        match pending.read {
            None => {
                self.pending[row] = Some(pending);
                self.remove_row(row);
                true
            }
            Some(read) => {
                self.rows[row] = read;
                false
            }
        }
    }

    /// The changes were applied: each row of `read` takes the cells read
    /// back, the deleted rows go and no change is left. Where each row
    /// went, the rows that had changes among those left.
    pub(crate) fn submitted(&mut self, read: Vec<(usize, Vec<Cell>)>) -> Changed {
        let mut lines = BTreeSet::new();
        for (row, cells) in read {
            if let Some(old) = self.rows.get_mut(row) {
                *old = cells;
                lines.insert(row);
            }
        }
        self.shape += 1;
        let mut kept = Vec::with_capacity(self.rows.len());
        let mut at = 0;
        let pending = std::mem::take(&mut self.pending);
        let rows = std::mem::take(&mut self.rows);
        let offsets = std::mem::take(&mut self.offsets);
        let mut changed = BTreeSet::new();
        for (row, ((cells, offset), pending)) in
            rows.into_iter().zip(offsets).zip(pending).enumerate()
        {
            if let Some(pending) = pending {
                if pending.deleted && pending.read.is_some() {
                    kept.push(None);
                    continue;
                }
                changed.insert(at);
            } else if lines.contains(&row) {
                changed.insert(at);
            }
            kept.push(Some(at));
            at += 1;
            self.rows.push(cells);
            self.offsets.push(offset);
            self.pending.push(None);
        }
        self.added = 0;
        Changed::rows(Moved::Map(kept), changed)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    #[must_use]
    pub fn cell(&self, row: usize, column: usize) -> Option<&Cell> {
        self.rows.get(row)?.get(column)
    }

    fn offsets(&self, row: usize) -> Option<&[u32]> {
        let own = self.offsets.get(row)?;
        Some(own.as_deref().unwrap_or(&self.plain))
    }

    /// The chars of the line of `row` that show the cell, padding in.
    #[must_use]
    pub fn cell_span(&self, row: usize, column: usize) -> Option<Range<usize>> {
        let offsets = self.offsets(row)?;
        let start = *offsets.get(column)? as usize;
        let next = *offsets.get(column + 1)? as usize;
        let end = if column + 2 == offsets.len() {
            next
        } else {
            next - SEPARATOR_CHARS
        };
        Some(start..end)
    }

    /// The column whose cell or the separator after it holds `char` of
    /// the line of `row`; past the line the last one.
    #[must_use]
    pub fn column_at(&self, row: usize, char: usize) -> Option<usize> {
        let offsets = self.offsets(row)?;
        let cells = offsets.len().checked_sub(1).filter(|&n| n > 0)?;
        let char = to_u32(char);
        let after = offsets[1..cells].partition_point(|&start| start <= char);
        Some(after)
    }

    /// The chars of the line of `row` showing `NULL` or `DEFAULT`, in
    /// order.
    #[must_use]
    pub fn nulls(&self, row: usize) -> Vec<Range<usize>> {
        let Some(cells) = self.rows.get(row) else {
            return Vec::new();
        };
        let defaults = self.defaults(row);
        (0..self.columns.len())
            .filter_map(|column| {
                let len = if defaults.is_some_and(|defaults| defaults.contains(&column)) {
                    DEFAULT.len()
                } else if matches!(cells.get(column), None | Some(Cell::Null)) {
                    NULL.len()
                } else {
                    return None;
                };
                let span = self.cell_span(row, column)?;
                Some(trimmed(span, len, self.right(column)))
            })
            .collect()
    }

    fn right(&self, column: usize) -> bool {
        self.columns
            .get(column)
            .is_some_and(|column| column.class == Class::Number)
    }

    /// Whether the column is part of its table's primary key.
    #[must_use]
    pub fn is_key(&self, column: usize) -> bool {
        self.columns
            .get(column)
            .is_some_and(|column| column.origin.as_ref().is_some_and(|origin| origin.key))
    }

    /// The header's text of a column: its name cut to its width, less
    /// the key mark's cells on a key column.
    #[must_use]
    pub fn header(&self, column: usize) -> Option<String> {
        let name = &self.columns.get(column)?.name;
        let reserve = if self.is_key(column) { KEY_MARK } else { 0 };
        let mut text = String::new();
        push_cut(
            &mut text,
            &one_line(name),
            self.widths[column].saturating_sub(reserve).max(1),
        );
        Some(text)
    }

    /// The width that shows every read value of `column` whole, its
    /// name's in, between `MIN_WIDTH` and `FIT_WIDTH`.
    #[must_use]
    pub fn fit_width(&self, column: usize) -> Option<usize> {
        let header = header_width(self.columns.get(column)?);
        let widest = self
            .rows
            .iter()
            .filter_map(|row| row.get(column))
            .map(|cell| width_of(&shown(cell)))
            .chain([header])
            .max()
            .unwrap_or(0);
        Some(widest.clamp(MIN_WIDTH, FIT_WIDTH))
    }

    /// Sets the column's width, between `MIN_WIDTH` and `FIT_WIDTH`;
    /// false when it was that already. `text` lays the lines out again.
    pub fn set_width(&mut self, column: usize, width: usize) -> bool {
        let width = width.clamp(MIN_WIDTH, FIT_WIDTH);
        let Some(old) = self.widths.get_mut(column) else {
            return false;
        };
        if *old == width {
            return false;
        }
        *old = width;
        self.plain = plain_offsets(&self.widths);
        true
    }

    /// The cell's whole value as copied: text as held, bytes as hex,
    /// `None` for `NULL`; an error naming the column when the helper cut
    /// it.
    ///
    /// # Errors
    ///
    /// The message for a value the helper cut.
    pub fn value(&self, row: usize, column: usize) -> Result<Option<String>, String> {
        let name = self
            .columns
            .get(column)
            .map_or("", |column| column.name.as_str());
        match self.cell(row, column) {
            None | Some(Cell::Null) => Ok(None),
            Some(Cell::Text { full: Some(_), .. }) => Err(too_long(name, TEXT_LIMIT)),
            Some(Cell::Bytes { full: Some(_), .. }) => Err(too_long(name, BYTES_LIMIT)),
            Some(Cell::Text { text, full: None }) => Ok(Some(text.clone())),
            Some(Cell::Bytes { head, full: None }) => Ok(Some(hex(head))),
        }
    }
}

/// `1 200 000`.
#[must_use]
pub fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::with_capacity(digits.len() * 4 / 3);
    for (n, digit) in digits.chars().enumerate() {
        if n > 0 && (digits.len() - n).is_multiple_of(3) {
            text.push(' ');
        }
        text.push(digit);
    }
    text
}

/// Cells the header of a column takes: its name, after the key mark on
/// a key column.
fn header_width(column: &Column) -> usize {
    let key = column.origin.as_ref().is_some_and(|origin| origin.key);
    width_of(&one_line(&column.name)) + if key { KEY_MARK } else { 0 }
}

fn too_long(name: &str, limit: usize) -> String {
    format!(
        "{} is longer than {} KiB; export it",
        one_line(name),
        limit / 1024
    )
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 + 2 * bytes.len());
    text.push_str("0x");
    for byte in bytes {
        write!(text, "{byte:02x}").ok();
    }
    text
}

fn to_u32(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

fn plain_offsets(widths: &[usize]) -> Offsets {
    let mut offsets = Vec::with_capacity(widths.len() + 1);
    let mut at = 0;
    for (n, width) in widths.iter().enumerate() {
        if n > 0 {
            at += SEPARATOR_CHARS;
        }
        offsets.push(to_u32(at));
        at += width;
    }
    offsets.push(to_u32(at));
    offsets.into()
}

fn weight(cell: &Cell) -> usize {
    CELL_WEIGHT
        + match cell {
            Cell::Null => 0,
            Cell::Text { text, .. } => text.len(),
            Cell::Bytes { head, .. } => head.len(),
        }
}

/// The `chars` of a span that hold `len` chars of text at its right
/// end, else at its left.
fn trimmed(span: Range<usize>, len: usize, right: bool) -> Range<usize> {
    let len = len.min(span.len());
    if right {
        span.end - len..span.end
    } else {
        span.start..span.start + len
    }
}

/// The text with line breaks, tabs and other control chars shown as
/// `⏎`, `→` and `·`; borrowed when it has none.
#[must_use]
pub fn one_line(text: &str) -> Cow<'_, str> {
    if may_have_control(text) && text.chars().any(char::is_control) {
        Cow::Owned(replace_controls(text))
    } else {
        Cow::Borrowed(text)
    }
}

fn replace_controls(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        line.push(match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                '⏎'
            }
            '\n' => '⏎',
            '\t' => '→',
            c if c.is_control() => '·',
            c => c,
        });
    }
    line
}

/// Whether `text` holds a byte of a control char: C0 and DEL, or the
/// lead byte of a C1 char, U+0080 to U+009F, which a few other chars
/// share. Without a branch per byte, which the compiler can vectorize.
#[expect(
    clippy::needless_bitwise_bool,
    reason = "no branch per byte, so the loop can be vectorized"
)]
fn may_have_control(text: &str) -> bool {
    text.bytes().fold(false, |found, b| {
        found | (b < 0x20) | (b == 0x7f) | (b == 0xc2)
    })
}

/// What a cell shows before it is fitted to its column; borrowed for
/// `NULL` and for text whole and on one line.
#[must_use]
pub fn shown(cell: &Cell) -> Cow<'_, str> {
    match cell {
        Cell::Null => Cow::Borrowed(NULL),
        Cell::Text { text, full: None } => one_line(text),
        Cell::Text {
            text,
            full: Some(_),
        } => {
            let mut line = one_line(text).into_owned();
            line.push('…');
            Cow::Owned(line)
        }
        Cell::Bytes { head, full } => {
            let mut line = hex(&head[..head.len().min(SHOWN_BYTES)]);
            let len = full.unwrap_or(head.len() as u64);
            if len > SHOWN_BYTES as u64 {
                write!(line, "… ({len} bytes)").ok();
            }
            Cow::Owned(line)
        }
    }
}

fn char_width(c: char) -> usize {
    c.width().unwrap_or(0)
}

/// Display cells of a line of shown text.
#[must_use]
pub fn width_of(text: &str) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    text.chars().map(char_width).sum()
}

/// Pushes `text` cut to `width` cells, `…` ending a cut one, marks of
/// width zero kept with their char; the cells and chars pushed.
fn push_cut(out: &mut String, text: &str, width: usize) -> (usize, usize) {
    if width_of(text) <= width {
        out.push_str(text);
        return (width_of(text), text.chars().count());
    }
    let room = width.saturating_sub(1);
    let (mut cells, mut chars) = (0, 0);
    for c in text.chars() {
        let w = char_width(c);
        if cells + w > room {
            break;
        }
        out.push(c);
        cells += w;
        chars += 1;
    }
    if width > 0 {
        out.push('…');
        cells += 1;
        chars += 1;
    }
    (cells, chars)
}

/// Pushes `text` cut and padded to `width` cells, at the right with
/// `right`; the chars pushed.
fn push_fitted(out: &mut String, text: &str, width: usize, right: bool) -> usize {
    if text.is_ascii() && text.len() <= width {
        push_padded(out, text, width - text.len(), right);
        return width;
    }
    let cells = width_of(text);
    if cells <= width {
        push_padded(out, text, width - cells, right);
        return text.chars().count() + width - cells;
    }
    let mut cut = String::new();
    let (cells, chars) = push_cut(&mut cut, text, width);
    let pad = width.saturating_sub(cells);
    push_padded(out, &cut, pad, right);
    chars + pad
}

fn push_padded(out: &mut String, text: &str, pad: usize, right: bool) {
    if right {
        push_spaces(out, pad);
        out.push_str(text);
    } else {
        out.push_str(text);
        push_spaces(out, pad);
    }
}

fn push_spaces(out: &mut String, mut count: usize) {
    const SPACES: &str = "                                                                ";
    while count > 0 {
        let now = count.min(SPACES.len());
        out.push_str(&SPACES[..now]);
        count -= now;
    }
}

/// How copied cells are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyFormat {
    /// Tab-separated, a value with a tab, line break or `"` quoted.
    Tsv,
    /// RFC 4180: comma-separated, CRLF between rows, a value with a
    /// comma, line break or `"` quoted.
    Csv,
}

impl CopyFormat {
    const fn separator(self) -> char {
        match self {
            Self::Tsv => '\t',
            Self::Csv => ',',
        }
    }

    const fn row_end(self) -> &'static str {
        match self {
            Self::Tsv => "\n",
            Self::Csv => "\r\n",
        }
    }

    fn push(self, out: &mut String, value: &str) {
        let quoted = value
            .chars()
            .any(|c| c == self.separator() || matches!(c, '"' | '\n' | '\r'));
        if quoted {
            out.push('"');
            out.push_str(&value.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(value);
        }
    }
}

/// The cells of `rows` and `columns`, both ascending, those `touched`
/// says written whole and the others empty, `NULL` empty, with the
/// columns' names first when `header`.
///
/// # Errors
///
/// The message for the first touched value the helper cut.
pub fn copy(
    grid: &Grid,
    rows: &[usize],
    columns: &[usize],
    touched: impl Fn(usize, usize) -> bool,
    format: CopyFormat,
    header: bool,
) -> Result<String, String> {
    let mut out = String::new();
    let line = |out: &mut String, values: &mut dyn Iterator<Item = Result<String, String>>| {
        for (n, value) in values.enumerate() {
            if n > 0 {
                out.push(format.separator());
            }
            format.push(out, &value?);
        }
        out.push_str(format.row_end());
        Ok::<(), String>(())
    };
    if header {
        let mut names = columns.iter().map(|&column| {
            Ok(grid
                .columns
                .get(column)
                .map_or_else(String::new, |column| column.name.clone()))
        });
        line(&mut out, &mut names)?;
    }
    for &row in rows {
        let mut values = columns.iter().map(|&column| {
            if touched(row, column) {
                Ok(grid.value(row, column)?.unwrap_or_default())
            } else {
                Ok(String::new())
            }
        });
        line(&mut out, &mut values)?;
    }
    let end = format.row_end();
    if out.ends_with(end) {
        out.truncate(out.len() - end.len());
    }
    Ok(out)
}

/// A JSON object or array indented by two spaces, strings and numbers
/// as written; `None` for any other text.
#[must_use]
pub fn indent_json(text: &str) -> Option<String> {
    let text = text.trim();
    if !text.starts_with(['{', '[']) {
        return None;
    }
    let mut out = String::with_capacity(text.len() * 2);
    let mut open: Vec<char> = Vec::new();
    let mut chars = text.chars().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', 2 * depth));
    };
    while let Some(c) = chars.next() {
        if open.is_empty() && !out.is_empty() {
            return None;
        }
        match c {
            '"' => {
                out.push('"');
                loop {
                    let c = chars.next()?;
                    out.push(c);
                    if c == '\\' {
                        out.push(chars.next()?);
                    } else if c == '"' {
                        break;
                    }
                }
            }
            '{' | '[' => {
                out.push(c);
                open.push(if c == '{' { '}' } else { ']' });
                while chars.next_if(|c| c.is_whitespace()).is_some() {}
                if chars.peek() == open.last() {
                    out.push(chars.next()?);
                    open.pop();
                } else {
                    newline(&mut out, open.len());
                }
            }
            '}' | ']' => {
                if open.pop() != Some(c) {
                    return None;
                }
                newline(&mut out, open.len());
                out.push(c);
            }
            ',' => {
                out.push(',');
                newline(&mut out, open.len());
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    open.is_empty().then_some(out)
}

/// A position kept across a width change: row, column, chars into
/// the cell, and whether it is past the cell's end.
type CellAt = (usize, usize, usize, bool);

/// A view's ranges as kept positions, with its primary index.
type KeptView = (ViewId, Vec<[Option<CellAt>; 2]>, usize);

/// Where a cell command goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Next,
    Prev,
    Down,
    Up,
}

/// The row and column of the char `pos` of a grid's text.
pub(super) fn place_of(grid: &Grid, text: RopeSlice<'_>, pos: usize) -> Option<(usize, usize)> {
    let row = text.char_to_line(pos.min(text.len_chars()));
    let column = grid.column_at(row, pos - text.line_to_char(row))?;
    Some((row, column))
}

/// The rows and columns a range touches: from its first char's cell to
/// its last char's, as a block.
pub(super) fn block_of(
    grid: &Grid,
    text: RopeSlice<'_>,
    range: querion_core::Range,
) -> Option<(RangeInclusive<usize>, RangeInclusive<usize>)> {
    let first = range.from();
    let last = if range.is_empty() {
        first
    } else {
        range.to() - 1
    };
    let (r0, c0) = place_of(grid, text, first)?;
    let (r1, c1) = place_of(grid, text, last).unwrap_or((r0, c0));
    Some((r0..=r1.max(r0), c0.min(c1)..=c0.max(c1)))
}

/// The selection range over a cell: its first char to past its last.
fn cell_range(
    grid: &Grid,
    text: RopeSlice<'_>,
    row: usize,
    column: usize,
) -> Option<querion_core::Range> {
    let span = grid.cell_span(row, column)?;
    let start = text.line_to_char(row);
    let end = if span.is_empty() {
        span.end + 1
    } else {
        span.end
    };
    Some(querion_core::Range::new(
        start + span.start,
        start
            + end.min(
                querion_core::position::line_content_len(text, row)
                    .unwrap_or_default()
                    .max(1),
            ),
    ))
}

impl Editor {
    /// The grid of a result document.
    #[must_use]
    pub fn database_grid(&self, document: DocumentId) -> Option<&Grid> {
        self.database.grids.get(&document)
    }

    /// The grid the view shows.
    #[must_use]
    pub fn grid_of_view(&self, view: ViewId) -> Option<&Grid> {
        self.database_grid(self.store.view(view)?.document)
    }

    /// The tint of the grid the view shows: its connection's color.
    #[must_use]
    pub fn grid_tint(&self, view: ViewId) -> Option<Color> {
        let name = self.grid_of_view(view)?.connection.as_deref()?;
        Some(self.database.connections.get(name)?.color?.tint)
    }

    /// The column of the view's primary cursor in the grid it shows.
    #[must_use]
    pub fn grid_column(&self, view: ViewId) -> Option<usize> {
        let v = self.store.view(view)?;
        let grid = self.database.grids.get(&v.document)?;
        let text = self.store.document(v.document)?.rope.slice(..);
        if grid.is_empty() {
            return (!grid.columns().is_empty()).then_some(0);
        }
        place_of(grid, text, cursor_position(text, v.selection.primary())).map(|(_, column)| column)
    }

    /// The focused view's grid and its text.
    pub(super) fn focused_grid(&self) -> Option<(DocumentId, &Grid, RopeSlice<'_>)> {
        let document = self.focused_view().document;
        let grid = self.database.grids.get(&document)?;
        Some((
            document,
            grid,
            self.store.document(document)?.rope.slice(..),
        ))
    }

    fn move_cells(&mut self, step: Step, count: usize) -> Result<(), EditorError> {
        let Some((_, grid, text)) = self.focused_grid() else {
            self.set_message(NOT_IN_GRID);
            return Ok(());
        };
        let (rows, columns) = (grid.len(), grid.columns().len());
        if rows == 0 || columns == 0 {
            self.set_message(NO_ROWS);
            return Ok(());
        }
        let selection = &self.focused_view().selection;
        let mut ranges = Vec::with_capacity(selection.len());
        for range in selection {
            let Some((row, column)) = place_of(grid, text, cursor_position(text, *range)) else {
                continue;
            };
            let at = row * columns + column;
            let last = rows * columns - 1;
            let (row, column) = match step {
                Step::Next => {
                    let at = at.saturating_add(count).min(last);
                    (at / columns, at % columns)
                }
                Step::Prev => {
                    let at = at.saturating_sub(count);
                    (at / columns, at % columns)
                }
                Step::Down => (row.saturating_add(count).min(rows - 1), column),
                Step::Up => (row.saturating_sub(count), column),
            };
            if let Some(range) = cell_range(grid, text, row, column) {
                ranges.push(range);
            }
        }
        let primary = selection
            .primary_index()
            .min(ranges.len().saturating_sub(1));
        let Ok(selection) = Selection::new(ranges, primary) else {
            return Ok(());
        };
        let view = self.window.focused;
        self.set_selection(view, selection)
    }

    fn select_rows(&mut self) -> Result<(), EditorError> {
        let Some((_, grid, text)) = self.focused_grid() else {
            self.set_message(NOT_IN_GRID);
            return Ok(());
        };
        if grid.is_empty() {
            self.set_message(NO_ROWS);
            return Ok(());
        }
        let selection = &self.focused_view().selection;
        let primary_row = text.char_to_line(cursor_position(text, selection.primary()));
        let mut rows: Vec<usize> = selection
            .iter()
            .filter_map(|&range| block_of(grid, text, range).map(|(rows, _)| rows))
            .flatten()
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows.truncate(MAX_SELECTIONS);
        let primary = rows.iter().position(|&row| row == primary_row).unwrap_or(0);
        let ranges = rows
            .iter()
            .map(|&row| {
                let start = text.line_to_char(row);
                let len = querion_core::position::line_content_len(text, row).unwrap_or_default();
                querion_core::Range::new(start, start + len.max(1))
            })
            .collect();
        let Ok(selection) = Selection::new(ranges, primary) else {
            return Ok(());
        };
        let view = self.window.focused;
        self.set_selection(view, selection)
    }

    fn select_column(&mut self) -> Result<(), EditorError> {
        let Some((_, grid, text)) = self.focused_grid() else {
            self.set_message(NOT_IN_GRID);
            return Ok(());
        };
        if grid.is_empty() {
            self.set_message(NO_ROWS);
            return Ok(());
        }
        let primary = cursor_position(text, self.focused_view().selection.primary());
        let Some((row, column)) = place_of(grid, text, primary) else {
            return Ok(());
        };
        let rows = grid.len();
        let first = if rows > MAX_SELECTIONS {
            row.saturating_sub(MAX_SELECTIONS / 2)
                .min(rows - MAX_SELECTIONS)
        } else {
            0
        };
        let shown = first..rows.min(first + MAX_SELECTIONS);
        let ranges: Vec<_> = shown
            .clone()
            .filter_map(|row| cell_range(grid, text, row, column))
            .collect();
        let message = (rows > MAX_SELECTIONS).then(|| {
            format!(
                "selected rows {} to {} of {}",
                thousands(shown.start + 1),
                thousands(shown.end),
                thousands(rows)
            )
        });
        let Ok(selection) = Selection::new(ranges, row - first) else {
            return Ok(());
        };
        let view = self.window.focused;
        self.set_selection(view, selection)?;
        if let Some(message) = message {
            self.set_message(message);
        }
        Ok(())
    }

    fn copy_cells(&mut self, format: CopyFormat, header: bool) {
        let Some((_, grid, text)) = self.focused_grid() else {
            self.set_message(NOT_IN_GRID);
            return;
        };
        if grid.is_empty() || grid.columns().is_empty() {
            self.set_message(NO_ROWS);
            return;
        }
        let mut touched: BTreeMap<usize, Vec<RangeInclusive<usize>>> = BTreeMap::new();
        let mut columns = Vec::new();
        for &range in &self.focused_view().selection {
            let Some((rows, cols)) = block_of(grid, text, range) else {
                continue;
            };
            columns.extend(cols.clone());
            for row in rows {
                touched.entry(row).or_default().push(cols.clone());
            }
        }
        columns.sort_unstable();
        columns.dedup();
        let rows: Vec<usize> = touched.keys().copied().collect();
        let cells: usize = touched
            .values()
            .map(|blocks| {
                let mut cols: Vec<usize> = blocks.iter().cloned().flatten().collect();
                cols.sort_unstable();
                cols.dedup();
                cols.len()
            })
            .sum();
        let is_touched = |row: usize, column: usize| {
            touched
                .get(&row)
                .is_some_and(|blocks| blocks.iter().any(|block| block.contains(&column)))
        };
        let copied = copy(grid, &rows, &columns, is_touched, format, header);
        match copied {
            Ok(copied) => {
                self.write_register(CLIPBOARD, vec![Rope::from(copied.as_str())]);
                let what = if cells == 1 { "cell" } else { "cells" };
                self.set_message(format!("copied {} {what}", thousands(cells)));
            }
            Err(message) => self.set_message(message),
        }
    }

    fn show_cell(&mut self) {
        let Some((document, grid, text)) = self.focused_grid() else {
            self.set_message(NOT_IN_GRID);
            return;
        };
        let pos = cursor_position(text, self.focused_view().selection.primary());
        let Some((row, column)) = place_of(grid, text, pos) else {
            self.set_message(NO_ROWS);
            return;
        };
        let (Some(cell), Some(span)) = (grid.cell(row, column), grid.cell_span(row, column)) else {
            self.set_message(NO_ROWS);
            return;
        };
        let class = grid.columns()[column].class;
        let anchor = text.line_to_char(row) + span.start;
        let markup = cell_markup(cell, class);
        let view = self.window.focused;
        self.open_info_popup(view, document, anchor, markup);
    }

    fn change_width(&mut self, width: impl FnOnce(&Grid, usize) -> Option<usize>) {
        let document = self.focused_view().document;
        let Some(column) = self.grid_column(self.window.focused) else {
            self.set_message(NOT_IN_GRID);
            return;
        };
        let Some(grid) = self.database.grids.get(&document) else {
            return;
        };
        let Some(width) = width(grid, column) else {
            return;
        };
        let changed = self.lay_out_grid(document, |grid| {
            grid.set_width(column, width).then_some(Changed::all())
        });
        if changed {
            self.set_message(format!("{} cells wide", width.clamp(MIN_WIDTH, FIT_WIDTH)));
        }
    }

    /// Changes the grid by `change`, then lays out the lines it changed,
    /// each cursor kept on its cell; a cursor on a row that went goes to
    /// the row now there. False when `change` changed nothing.
    pub(crate) fn lay_out_grid(
        &mut self,
        document: DocumentId,
        change: impl FnOnce(&mut Grid) -> Option<Changed>,
    ) -> bool {
        let (Some(grid), Some(doc)) = (
            self.database.grids.get(&document),
            self.store.document(document),
        ) else {
            return false;
        };
        let old = doc.rope.slice(..);
        let keep = |pos: usize| {
            let pos = pos.min(old.len_chars());
            let row = old.char_to_line(pos);
            let at = pos - old.line_to_char(row);
            let column = grid.column_at(row, at)?;
            let span = grid.cell_span(row, column)?;
            Some((row, column, at.saturating_sub(span.start), at >= span.end))
        };
        let mut kept: Vec<KeptView> = Vec::new();
        for (id, view) in self.store.views() {
            if view.document == document {
                let ranges = view
                    .selection
                    .iter()
                    .map(|range| [keep(range.anchor), keep(range.head)])
                    .collect();
                kept.push((id, ranges, view.selection.primary_index()));
            }
        }
        let old_rope = doc.rope.clone();
        let old_rows = grid.len();
        let Some(grid) = self.database.grids.get_mut(&document) else {
            return false;
        };
        let Some(Changed { moved, rows }) = change(grid) else {
            return false;
        };
        let rope = relaid(grid, old_rope, old_rows, &moved, rows);
        let grid = &self.database.grids[&document];
        let new = rope.slice(..);
        let last = grid.len().saturating_sub(1);
        let put = |at: Option<CellAt>| {
            let (row, column, offset, past) = at?;
            let row = moved.row(row).unwrap_or(row).min(last);
            let span = grid.cell_span(row, column).unwrap_or(0..0);
            let start = new.line_to_char(row.min(new.len_lines().saturating_sub(1)));
            let offset = if past {
                span.len()
            } else {
                offset.min(span.len().saturating_sub(1))
            };
            Some(start + span.start + offset)
        };
        let mut selections = Vec::new();
        for (view, ranges, primary) in kept {
            let ranges: Vec<_> = ranges
                .into_iter()
                .filter_map(|[anchor, head]| {
                    Some(querion_core::Range::new(put(anchor)?, put(head)?))
                })
                .collect();
            let selection = Selection::new(ranges, primary)
                .or_else(|_| Selection::new(vec![querion_core::Range::point(0)], 0));
            if let Ok(selection) = selection {
                selections.push((view, selection));
            }
        }
        if let Some(doc) = self.store.document_mut(document) {
            doc.replace_generated(rope);
            doc.left = None;
        }
        self.clear_hits();
        for (view, selection) in selections {
            if let Some(v) = self.store.view_mut(view) {
                v.selection = selection;
                v.sticky = None;
                v.expansions = None;
            }
        }
        self.scroll_to_cursor(self.window.focused);
        true
    }
}

/// Rows a change lays out alone: one in `FULL_LAYOUT_SHARE` of the
/// grid's at most; past that the whole text is laid out again. Measured
/// on 100 000 rows of 30 columns, one cell set in every fifth row took
/// 281 ms by line edits and 352 ms whole, in every fourth both about
/// 385 ms, in every third 449 and 418 ms.
const FULL_LAYOUT_SHARE: usize = 4;

/// What a change of a grid did: where its rows went and which lines
/// show something new.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Changed {
    moved: Moved,
    /// The rows, numbered as after the change, whose lines changed;
    /// `None` for every row.
    rows: Option<BTreeSet<usize>>,
}

impl Changed {
    /// Every line changed, no row moved.
    pub(crate) const fn all() -> Self {
        Self {
            moved: Moved::Same,
            rows: None,
        }
    }

    /// The lines of `rows` changed, and a row `moved` adds.
    pub(crate) const fn rows(moved: Moved, rows: BTreeSet<usize>) -> Self {
        Self {
            moved,
            rows: Some(rows),
        }
    }
}

/// The text of `grid` after a change: `old`, the text of its
/// `old_rows` rows before, with the lines of rows gone removed, the line
/// of a row added put in and the changed lines laid out again; the whole
/// text laid out again past one changed line in `FULL_LAYOUT_SHARE`.
fn relaid(
    grid: &mut Grid,
    mut old: Rope,
    old_rows: usize,
    moved: &Moved,
    rows: Option<BTreeSet<usize>>,
) -> Rope {
    let len = grid.len();
    let Some(mut rows) = rows else {
        return grid.rope();
    };
    if let Moved::Inserted(at) = *moved {
        rows.insert(at);
    }
    rows.retain(|&row| row < len);
    if rows.len().saturating_mul(FULL_LAYOUT_SHARE) > len {
        return grid.rope();
    }
    match moved {
        Moved::Same => {}
        Moved::Inserted(at) => {
            if old_rows > 0 {
                let char = if *at < old_rows {
                    old.line_to_char(*at)
                } else {
                    old.len_chars()
                };
                old.insert_char(char, '\n');
            }
        }
        Moved::Map(map) => {
            for gone in runs(
                map.iter()
                    .enumerate()
                    .filter(|(_, row)| row.is_none())
                    .map(|(row, _)| row),
            )
            .rev()
            {
                remove_lines(&mut old, gone);
            }
        }
    }
    debug_assert_eq!(
        old.len_lines(),
        len.max(1),
        "lines of rows that went or came"
    );
    if old.len_lines() != len.max(1) {
        return grid.rope();
    }
    for run in runs(rows.into_iter()).rev() {
        let start = old.line_to_char(*run.start());
        let end = if run.end() + 1 < old.len_lines() {
            old.line_to_char(run.end() + 1) - 1
        } else {
            old.len_chars()
        };
        old.remove(start..end);
        old.insert(start, &grid.lines(*run.start()..run.end() + 1));
    }
    old
}

/// Ascending numbers as runs of neighbours.
fn runs(numbers: impl Iterator<Item = usize>) -> std::vec::IntoIter<RangeInclusive<usize>> {
    let mut runs: Vec<RangeInclusive<usize>> = Vec::new();
    for n in numbers {
        match runs.last_mut() {
            Some(run) if *run.end() + 1 == n => *run = *run.start()..=n,
            _ => runs.push(n..=n),
        }
    }
    runs.into_iter()
}

/// Removes the lines `lines` of `text` with one line break beside them.
fn remove_lines(text: &mut Rope, lines: RangeInclusive<usize>) {
    let (first, last) = (*lines.start(), *lines.end());
    let count = text.len_lines();
    if last >= count {
        return;
    }
    let range = if last + 1 < count {
        text.line_to_char(first)..text.line_to_char(last + 1)
    } else if first > 0 {
        text.line_to_char(first) - 1..text.len_chars()
    } else {
        0..text.len_chars()
    };
    text.remove(range);
}

/// Where the rows of a grid went in a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Moved {
    Same,
    /// A row was put at this row, those from it on one down.
    Inserted(usize),
    /// Each former row's new row, `None` for one that went.
    Map(Vec<Option<usize>>),
}

impl Moved {
    /// The new row of former row `row`; `None` when it went.
    fn row(&self, row: usize) -> Option<usize> {
        match self {
            Self::Inserted(at) if row >= *at => Some(row + 1),
            Self::Same | Self::Inserted(_) => Some(row),
            Self::Map(map) => map.get(row).copied().flatten(),
        }
    }
}

/// What the popup of a cell shows: how much of a cut value it is, then
/// the value, JSON indented.
fn cell_markup(cell: &Cell, class: Class) -> Markup {
    let mut markup = Markup::default();
    let size = |held: usize, full: u64| format!("first {} of {}", size(held as u64), size(full));
    match cell {
        Cell::Null => markup.push_paragraph(vec![(NULL.to_owned(), Role::Dim)]),
        Cell::Text { text, full } => {
            if let Some(full) = full {
                markup.push_paragraph(vec![(size(text.len(), *full), Role::Dim)]);
            }
            let json = (class == Class::Json || full.is_none())
                .then(|| indent_json(text))
                .flatten();
            match json {
                Some(json) => {
                    markup.append(Markup::code(&json, Some(querion_syntax::Grammar::Json)));
                }
                None if text.is_empty() => {
                    markup.push_paragraph(vec![("empty text".to_owned(), Role::Dim)]);
                }
                None => markup.push_plain(text),
            }
        }
        Cell::Bytes { head, full } => {
            let len = full.unwrap_or(head.len() as u64);
            match full {
                Some(full) => markup.push_paragraph(vec![(size(head.len(), *full), Role::Dim)]),
                None => markup.push_paragraph(vec![(format!("{len} bytes"), Role::Dim)]),
            }
            let lines: Vec<String> = head
                .chunks(32)
                .map(|chunk| {
                    chunk.iter().fold(String::new(), |mut line, byte| {
                        write!(line, "{byte:02x}").ok();
                        line
                    })
                })
                .collect();
            markup.push_plain(&lines.join("\n"));
        }
    }
    markup
}

/// `12 bytes`, `64 KiB`, `3.5 MiB`.
pub(crate) fn size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    match bytes {
        0..KIB => format!("{bytes} bytes"),
        KIB..0x10_0000 => format!("{} KiB", bytes / KIB),
        _ => {
            let tenths = bytes * 10 / 0x10_0000;
            if tenths.is_multiple_of(10) {
                format!("{} MiB", tenths / 10)
            } else {
                format!("{}.{} MiB", tenths / 10, tenths % 10)
            }
        }
    }
}

fn grid_command(ctx: &mut Context<'_>, step: Step) -> Result<(), EditorError> {
    let count = ctx.count();
    ctx.editor_mut().move_cells(step, count)
}

fn database_cell_next(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    grid_command(ctx, Step::Next)
}

fn database_cell_prev(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    grid_command(ctx, Step::Prev)
}

fn database_cell_down(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    grid_command(ctx, Step::Down)
}

fn database_cell_up(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    grid_command(ctx, Step::Up)
}

fn database_row_select(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().select_rows()
}

fn database_column_select(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().select_column()
}

fn database_copy_tsv(ctx: &mut Context<'_>) {
    ctx.editor_mut().copy_cells(CopyFormat::Tsv, false);
}

fn database_copy_csv(ctx: &mut Context<'_>) {
    ctx.editor_mut().copy_cells(CopyFormat::Csv, false);
}

fn database_copy_tsv_with_header(ctx: &mut Context<'_>) {
    ctx.editor_mut().copy_cells(CopyFormat::Tsv, true);
}

fn database_copy_csv_with_header(ctx: &mut Context<'_>) {
    ctx.editor_mut().copy_cells(CopyFormat::Csv, true);
}

fn database_show_cell(ctx: &mut Context<'_>) {
    ctx.editor_mut().show_cell();
}

fn database_column_fit(ctx: &mut Context<'_>) {
    ctx.editor_mut().change_width(Grid::fit_width);
}

fn database_column_widen(ctx: &mut Context<'_>) {
    let by = ctx.count().saturating_mul(WIDTH_STEP);
    ctx.editor_mut()
        .change_width(|grid, column| Some(grid.widths()[column].saturating_add(by)));
}

fn database_column_narrow(ctx: &mut Context<'_>) {
    let by = ctx.count().saturating_mul(WIDTH_STEP);
    ctx.editor_mut()
        .change_width(|grid, column| Some(grid.widths()[column].saturating_sub(by)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, class: Class) -> Column {
        Column::new(name, "", class, None)
    }

    fn cell(cell: &Cell) -> String {
        shown(cell).into_owned()
    }

    #[test]
    fn cells_stay_on_their_line() {
        assert_eq!(cell(&Cell::Null), "NULL");
        assert_eq!(cell(&Cell::text(b"")), "");
        assert_eq!(cell(&Cell::text(b"a\nb\r\nc\rd\te\x01f")), "a⏎b⏎c⏎d→e·f");
        assert_eq!(
            cell(&Cell::Text {
                text: "ab".to_owned(),
                full: Some(9),
            }),
            "ab…"
        );
        assert_eq!(cell(&Cell::bytes(&[])), "0x");
        assert_eq!(cell(&Cell::bytes(&[0, 255])), "0x00ff");
        assert_eq!(
            cell(&Cell::bytes(&[1; 16])),
            "0x01010101010101010101010101010101"
        );
        assert_eq!(
            cell(&Cell::bytes(&[1; 17])),
            "0x01010101010101010101010101010101… (17 bytes)"
        );
        assert_eq!(
            cell(&Cell::Bytes {
                head: vec![2; 16],
                full: Some(5000),
            }),
            "0x02020202020202020202020202020202… (5000 bytes)"
        );
    }

    #[test]
    fn plain_values_are_shown_without_a_copy() {
        for value in [
            &Cell::Null,
            &Cell::text(b"ab"),
            &Cell::text("жé日".as_bytes()),
        ] {
            assert!(matches!(shown(value), Cow::Borrowed(_)), "{value:?}");
        }
        assert!(matches!(one_line("a b"), Cow::Borrowed("a b")));
        assert!(matches!(one_line("a\tb"), Cow::Owned(line) if line == "a→b"));
        let cut = Cell::Text {
            text: "ab".to_owned(),
            full: Some(9),
        };
        assert!(matches!(shown(&cut), Cow::Owned(_)));
    }

    #[test]
    fn every_control_char_is_found_at_any_place() {
        for c in (0..0x800).filter_map(char::from_u32) {
            for before in 0..10 {
                let text = format!("{}{c}é", "a".repeat(before));
                assert!(
                    may_have_control(&text) || !c.is_control(),
                    "{c:?} after {before}"
                );
            }
        }
        for text in [
            "",
            "value 12 of 30",
            "日本語のテキスト",
            "жЖé\u{301}🦀",
            "~ é",
        ] {
            assert!(!may_have_control(text), "{text:?}");
        }
    }

    #[test]
    fn json_is_indented_and_its_strings_kept() {
        assert_eq!(
            indent_json(r#"{"a": [1, 2], "b": {}, "c": "x, {y}"}"#).as_deref(),
            Some("{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {},\n  \"c\": \"x, {y}\"\n}")
        );
        assert_eq!(indent_json("[]").as_deref(), Some("[]"));
        assert_eq!(
            indent_json(r#"[" \" ]"]"#).as_deref(),
            Some("[\n  \" \\\" ]\"\n]")
        );
        for text in ["12", "not json", "{", "[1] [2]", "[1}", r#"["a"#] {
            assert_eq!(indent_json(text), None, "{text}");
        }
    }

    #[test]
    fn a_json_cell_shows_indented_and_highlighted() {
        let cell = Cell::text(br#"{"a": [1, "b"]}"#);
        let markup = cell_markup(&cell, Class::Json);
        let rows = markup.rows(40);
        let shown: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(
            shown,
            ["{", "  \"a\": [", "    1,", "    \"b\"", "  ]", "}"]
        );
        assert!(
            rows.iter()
                .flat_map(|row| &row.spans)
                .any(|span| matches!(span.role, Role::Syntax(_))),
            "{rows:?}"
        );
    }

    #[test]
    fn plain_rows_share_their_offsets() {
        let (grid, text, _) = Grid::new(
            vec![column("a", Class::Text), column("b", Class::Number)],
            vec![
                vec![Cell::text(b"x"), Cell::text(b"12")],
                vec![Cell::text("é".as_bytes()), Cell::Null],
            ],
        );
        assert_eq!(text, "x   │   12\né   │ NULL");
        assert!(grid.offsets.iter().all(Option::is_none));
    }
}
