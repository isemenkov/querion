//! Changes of a table's rows in its grid: kept with the grid, shown as
//! the statements the helper builds for them, applied together in one
//! transaction, or dropped.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use querion_core::Rope;
use querion_db_protocol::{
    Access, Apply, Cell, Change, Commit, Datum, EditColumn, Engine, FromHelper, Of, ReadBack,
    RunId, SessionId, Set, Table, Transaction, Value,
};
use querion_sql::Dialect;

use super::grid::{Changed, Grid, Moved, RowState, block_of, place_of};
use super::{Link, NewSession, Purpose, Run, access_of, counted, error_text, one_line};
use crate::command::{Command, Context, Handler, Scope};
use crate::cursor::cursor_position;
use crate::document::{DocumentId, ReadOnly};
use crate::editor::Editor;
use crate::error::EditorError;
use crate::prompt::{Prompt, PromptKind};
use crate::request::Request;
use crate::window::WindowId;
use querion_syntax::Grammar;

pub(crate) const BUILTIN: [Command; 10] = [
    Command {
        name: "database_cell_edit",
        doc: "Change the value of the cell under the cursor; a value of several lines opens in a \
              document, set by :w.",
        run: Handler::Plain(database_cell_edit),
        scope: Scope::Text,
    },
    Command {
        name: "database_cell_null",
        doc: "Set the cells the selections touch to NULL.",
        run: Handler::Plain(database_cell_null),
        scope: Scope::Text,
    },
    Command {
        name: "database_cell_default",
        doc: "Set the cells the selections touch to their column's default.",
        run: Handler::Plain(database_cell_default),
        scope: Scope::Text,
    },
    Command {
        name: "database_row_add",
        doc: "Add a row below the cursor's, every value its column's default.",
        run: Handler::Plain(database_row_add),
        scope: Scope::Text,
    },
    Command {
        name: "database_row_copy",
        doc: "Add a copy of the cursor's row below it, its key left to the defaults.",
        run: Handler::Plain(database_row_copy),
        scope: Scope::Text,
    },
    Command {
        name: "database_row_delete",
        doc: "Delete the rows the selections are on, or keep them again; an added row goes.",
        run: Handler::Plain(database_row_delete),
        scope: Scope::Text,
    },
    Command {
        name: "database_revert",
        doc: "Drop the changes of the rows the selections are on.",
        run: Handler::Plain(database_revert),
        scope: Scope::Text,
    },
    Command {
        name: "database_revert_all",
        doc: "Drop every change of the grid not submitted yet.",
        run: Handler::Plain(database_revert_all),
        scope: Scope::Text,
    },
    Command {
        name: "database_changes",
        doc: "Show the statements the focused grid's changes will run.",
        run: Handler::Plain(database_changes),
        scope: Scope::Global,
    },
    Command {
        name: "database_submit",
        doc: "Apply the focused grid's changes in one transaction, after a question.",
        run: Handler::Plain(database_submit),
        scope: Scope::Global,
    },
];

const NOT_IN_GRID: &str = "not in a result";
const NO_CHANGES: &str = "the grid has no changes";
const APPLYING: &str = "the changes are being applied";
const CLOSED: &str = "the connection of this result is closed";

/// A cell of a grid, while its value is typed elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellOf {
    grid: DocumentId,
    row: usize,
    column: usize,
    /// The grid's shape then: its rows moved since when it changed.
    shape: u64,
}

/// A review asked of the helper.
#[derive(Debug, Clone)]
struct Review {
    window: WindowId,
    name: String,
}

/// A submit sent to the helper.
#[derive(Debug, Clone)]
struct Submit {
    grid: DocumentId,
    session: SessionId,
    /// The session is the submit's own, closed when it ends.
    own: bool,
    /// The row of each change.
    rows: Vec<usize>,
    shape: u64,
    /// The column of the changes each grid column is.
    of_column: Vec<usize>,
    name: String,
    what: String,
    inside: bool,
    window: WindowId,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct EditState {
    /// The cell the value prompt is for.
    editing: Option<CellOf>,
    /// The documents values of several lines are typed in.
    scratch: BTreeMap<DocumentId, CellOf>,
    reviews: BTreeMap<RunId, Review>,
    submits: BTreeMap<RunId, Submit>,
}

/// What a submit or a question to close waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropThen {
    /// Closing the grid.
    Close(DocumentId),
    Quit,
}

/// The table a grid's rows are of, and how its columns are written.
#[derive(Debug, Clone)]
struct Target {
    table: Table,
    engine: Engine,
    /// The table's columns the grid shows, each once.
    columns: Vec<EditColumn>,
    /// Each grid column's place in `columns`.
    of_column: Vec<usize>,
    /// The grid columns of the key, one for each key column.
    key: Vec<usize>,
    name: String,
}

/// Changes as sent, with what they are of.
struct Built {
    target: Target,
    apply: Apply,
    rows: Vec<usize>,
    what: String,
}

const fn engine_of(dialect: Dialect) -> Engine {
    match dialect {
        Dialect::Sqlite => Engine::Sqlite,
        Dialect::Postgres => Engine::Postgres,
        Dialect::Mysql => Engine::Mysql,
    }
}

/// Whether a table of `schema` is seen by its own session alone.
fn is_temporary(engine: Engine, schema: Option<&str>) -> bool {
    match (engine, schema) {
        (Engine::Postgres, Some(schema)) => schema.starts_with("pg_temp"),
        (Engine::Sqlite, Some(schema)) => schema == "temp",
        _ => false,
    }
}

/// The value of a cell as written.
fn datum(cell: &Cell, name: &str) -> Result<Option<Datum>, String> {
    match cell {
        Cell::Null => Ok(None),
        Cell::Text { text, full: None } => Ok(Some(Datum(text.clone()))),
        Cell::Text { .. } => Err(format!("{} is cut; it cannot be edited", one_line(name))),
        Cell::Bytes { .. } => Err(format!("{} is binary; it cannot be edited", one_line(name))),
    }
}

/// `2 updates, 1 insert, 1 delete`.
fn what_of(changes: &[Change]) -> String {
    let count = |of: fn(&Change) -> bool| changes.iter().filter(|change| of(change)).count();
    let updates = count(|change| matches!(change, Change::Update { .. }));
    let inserts = count(|change| matches!(change, Change::Insert { .. }));
    let deletes = count(|change| matches!(change, Change::Delete { .. }));
    [
        (updates, "update"),
        (inserts, "insert"),
        (deletes, "delete"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| counted(n as u64, what))
    .collect::<Vec<_>>()
    .join(", ")
}

impl Target {
    /// The table every column of `grid` is of, with its whole key;
    /// otherwise why its rows cannot be changed.
    fn of(grid: &Grid, run: &Run, read_only: bool, name: &str) -> Result<Self, String> {
        let columns = grid.columns();
        let first = columns
            .first()
            .ok_or_else(|| "the result has no columns".to_owned())?;
        let origin = first
            .origin
            .as_ref()
            .ok_or_else(|| format!("{} is computed", one_line(&first.name)))?;
        let mut target = Self {
            table: Table {
                schema: Some(origin.schema.clone()).filter(|schema| !schema.is_empty()),
                name: origin.table.clone(),
            },
            engine: engine_of(run.dialect),
            columns: Vec::new(),
            of_column: Vec::new(),
            key: Vec::new(),
            name: match origin.schema.as_str() {
                "" => one_line(&origin.table),
                schema => format!("{}.{}", one_line(schema), one_line(&origin.table)),
            },
        };
        let mut key_size = 0;
        for (n, column) in columns.iter().enumerate() {
            let of = column
                .origin
                .as_ref()
                .ok_or_else(|| format!("{} is computed", one_line(&column.name)))?;
            if of.schema != origin.schema || of.table != origin.table {
                return Err("columns of two tables".to_owned());
            }
            let at = if let Some(at) = target.columns.iter().position(|c| c.name == of.column) {
                at
            } else {
                target.columns.push(EditColumn {
                    name: of.column.clone(),
                    type_name: column.type_name.clone(),
                    class: column.class,
                    key: of.key,
                });
                if of.key {
                    target.key.push(n);
                }
                target.columns.len() - 1
            };
            target.of_column.push(at);
            key_size = key_size.max(usize::from(of.key_size));
        }
        if key_size == 0 || target.key.len() != key_size {
            return Err(format!("the result has no key of {}", target.name));
        }
        if read_only {
            return Err(format!("{} is read-only", one_line(name)));
        }
        Ok(target)
    }

    /// The key of a row as read.
    fn key(&self, grid: &Grid, read: &[Cell]) -> Result<Vec<Datum>, String> {
        self.key
            .iter()
            .map(|&n| {
                let name = &grid.columns()[n].name;
                match read.get(n).map(|cell| datum(cell, name)) {
                    Some(Ok(Some(datum))) => Ok(datum),
                    _ => Err(format!(
                        "the key of a row of {} cannot be read whole",
                        self.name
                    )),
                }
            })
            .collect()
    }

    /// Every change of the grid, as sent, and the row of each.
    fn changes(&self, grid: &Grid) -> Result<(Vec<Change>, Vec<usize>), String> {
        let value_of = |cells: &[Cell], n: usize, defaults: &BTreeSet<usize>| {
            if defaults.contains(&n) {
                return Ok::<_, String>(Value::Default);
            }
            let name = &grid.columns()[n].name;
            Ok(match datum(cells.get(n).unwrap_or(&Cell::Null), name)? {
                None => Value::Null,
                Some(datum) => Value::Text(datum),
            })
        };
        let mut changes = Vec::new();
        let mut rows = Vec::new();
        for (row, pending) in grid.changed_rows() {
            let Some(cells) = (0..grid.columns().len())
                .map(|n| grid.cell(row, n).cloned())
                .collect::<Option<Vec<Cell>>>()
            else {
                continue;
            };
            let change = match &pending.read {
                None => {
                    let mut values = Vec::new();
                    for (at, _) in self.columns.iter().enumerate() {
                        let Some(n) = self.of_column.iter().position(|&of| of == at) else {
                            continue;
                        };
                        if !pending.defaults.contains(&n) {
                            let at = u32::try_from(at).unwrap_or(u32::MAX);
                            values.push((at, value_of(&cells, n, &pending.defaults)?));
                        }
                    }
                    Change::Insert { values }
                }
                Some(read) if pending.deleted => Change::Delete {
                    key: self.key(grid, read)?,
                },
                Some(read) => {
                    let mut set: Vec<Set> = Vec::new();
                    for (n, &at) in self.of_column.iter().enumerate() {
                        let column = u32::try_from(at).unwrap_or(u32::MAX);
                        let differs = pending.defaults.contains(&n) || read.get(n) != cells.get(n);
                        if !differs || set.iter().any(|set| set.column == column) {
                            continue;
                        }
                        let name = &grid.columns()[n].name;
                        set.push(Set {
                            column,
                            old: datum(read.get(n).unwrap_or(&Cell::Null), name)?,
                            new: value_of(&cells, n, &pending.defaults)?,
                        });
                    }
                    if set.is_empty() {
                        continue;
                    }
                    Change::Update {
                        key: self.key(grid, read)?,
                        set,
                    }
                }
            };
            changes.push(change);
            rows.push(row);
        }
        Ok((changes, rows))
    }
}

/// A read row's cells as read.
fn read_cells(grid: &Grid, row: usize) -> Vec<Cell> {
    match grid.pending(row).and_then(|pending| pending.read.clone()) {
        Some(read) => read,
        None => (0..grid.columns().len())
            .filter_map(|n| grid.cell(row, n).cloned())
            .collect(),
    }
}

impl Editor {
    /// The grid's changes not submitted yet, for the tab's mark.
    #[must_use]
    pub fn grid_has_changes(&self, document: DocumentId) -> bool {
        self.database
            .grids
            .get(&document)
            .is_some_and(Grid::has_changes)
    }

    /// The table of the grid `document`, or why its rows cannot change.
    fn edit_target(&self, document: DocumentId) -> Result<Target, String> {
        let grid = self.database.grids.get(&document).ok_or(NOT_IN_GRID)?;
        let run = self
            .database
            .run_of(document)
            .and_then(|id| self.database.runs.get(&id))
            .ok_or(NOT_IN_GRID)?;
        let (read_only, name) = match &run.connection {
            Some(name) => (
                self.database
                    .connections
                    .get(name)
                    .is_some_and(|connection| connection.read_only),
                name.clone(),
            ),
            None => (false, run.name.clone()),
        };
        Target::of(grid, run, read_only, &name)
    }

    /// The focused grid and its table, when its rows can change now;
    /// otherwise says why.
    fn editable_grid(&mut self) -> Option<(DocumentId, Target)> {
        let document = self.focused_view().document;
        if !self.database.grids.contains_key(&document) {
            self.set_message(NOT_IN_GRID);
            return None;
        }
        if self.is_submitting(document) {
            self.set_message(APPLYING);
            return None;
        }
        match self.edit_target(document) {
            Ok(target) => Some((document, target)),
            Err(message) => {
                self.set_message(message);
                None
            }
        }
    }

    fn is_submitting(&self, document: DocumentId) -> bool {
        self.database
            .edit
            .submits
            .values()
            .any(|submit| submit.grid == document)
    }

    /// The focused grid's row and column under the primary cursor.
    fn cursor_cell(&self, document: DocumentId) -> Option<(usize, usize)> {
        let grid = self.database.grids.get(&document)?;
        let text = self.store.document(document)?.rope.slice(..);
        let pos = cursor_position(text, self.focused_view().selection.primary());
        place_of(grid, text, pos).filter(|&(row, _)| row < grid.len())
    }

    /// The cells the focused view's selections touch, by row.
    fn selected_cells(&self, document: DocumentId) -> BTreeMap<usize, BTreeSet<usize>> {
        let mut cells: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        let (Some(grid), Some(doc)) = (
            self.database.grids.get(&document),
            self.store.document(document),
        ) else {
            return cells;
        };
        let text = doc.rope.slice(..);
        for &range in &self.focused_view().selection {
            if let Some((rows, columns)) = block_of(grid, text, range) {
                for row in rows.filter(|&row| row < grid.len()) {
                    cells.entry(row).or_default().extend(columns.clone());
                }
            }
        }
        cells
    }

    /// Why the cell cannot be changed, if it cannot.
    fn refusal(grid: &Grid, target: &Target, row: usize, column: usize) -> Option<String> {
        let state = grid.row_state(row);
        if state == RowState::Deleted {
            return Some("the row is deleted; database_revert keeps it".to_owned());
        }
        let name = &grid.columns().get(column)?.name;
        let cell = grid.cell(row, column)?;
        if let Err(message) = datum(cell, name) {
            return Some(message);
        }
        if state == RowState::Added {
            return None;
        }
        target.key(grid, &read_cells(grid, row)).err()
    }

    /// Sets each of `cells` of the grid to `cell`, or to the default,
    /// the same column shown twice with it.
    fn set_cells(
        &mut self,
        document: DocumentId,
        target: &Target,
        cells: &BTreeMap<usize, BTreeSet<usize>>,
        cell: &Cell,
        default: bool,
    ) -> bool {
        let Some(grid) = self.database.grids.get(&document) else {
            return false;
        };
        for (&row, columns) in cells {
            for &column in columns {
                if let Some(message) = Self::refusal(grid, target, row, column) {
                    self.set_message(message);
                    return false;
                }
                let read = grid.row_state(row) != RowState::Added;
                if default && read && target.engine == Engine::Sqlite {
                    self.set_message("SQLite cannot set a value to its default in an update");
                    return false;
                }
            }
        }
        self.lay_out_grid(document, |grid| {
            for (&row, columns) in cells {
                for &column in columns {
                    let at = target.of_column[column];
                    for (n, _) in target
                        .of_column
                        .iter()
                        .enumerate()
                        .filter(|(_, of)| **of == at)
                    {
                        grid.set_cell(row, n, cell.clone(), default);
                    }
                }
            }
            Some(Changed::rows(Moved::Same, cells.keys().copied().collect()))
        });
        true
    }

    /// `database_cell_edit`.
    fn cell_edit(&mut self) {
        let Some((document, target)) = self.editable_grid() else {
            return;
        };
        let Some((row, column)) = self.cursor_cell(document) else {
            self.set_message("the result has no rows");
            return;
        };
        let Some(grid) = self.database.grids.get(&document) else {
            return;
        };
        if let Some(message) = Self::refusal(grid, &target, row, column) {
            self.set_message(message);
            return;
        }
        let value = match grid.pending(row) {
            Some(pending) if pending.defaults.contains(&column) => String::new(),
            _ => grid.value(row, column).ok().flatten().unwrap_or_default(),
        };
        let name = one_line(&grid.columns()[column].name);
        let of = CellOf {
            grid: document,
            row,
            column,
            shape: grid.shape,
        };
        if value.contains(['\n', '\r']) {
            let scratch = self.open_document(Rope::from(value.as_str()), None);
            if let Some(doc) = self.store.document_mut(scratch) {
                doc.generated = Some(format!("value: {name}"));
            }
            self.database.edit.scratch.insert(scratch, of);
            match self.show_document(scratch) {
                Ok(()) => self.set_message(format!("the value of {name}; :w sets it")),
                Err(err) => self.set_message(err.to_string()),
            }
            return;
        }
        self.database.edit.editing = Some(of);
        let label = format!("{name}: ");
        self.open_prompt(Prompt::with_input(PromptKind::CellValue, label, value));
    }

    /// Sets the cell a value was typed for; false when it cannot be.
    fn set_typed(&mut self, of: CellOf, value: String) -> bool {
        let shape = self.database.grids.get(&of.grid).map(|grid| grid.shape);
        if shape != Some(of.shape) {
            self.set_message("the grid's rows changed; the value was not set");
            return false;
        }
        let target = match self.edit_target(of.grid) {
            Ok(target) => target,
            Err(message) => {
                self.set_message(message);
                return false;
            }
        };
        if self.is_submitting(of.grid) {
            self.set_message(APPLYING);
            return false;
        }
        let cells = BTreeMap::from([(of.row, BTreeSet::from([of.column]))]);
        let cell = Cell::Text {
            text: value,
            full: None,
        };
        self.set_cells(of.grid, &target, &cells, &cell, false)
    }

    /// The value prompt's line.
    pub(crate) fn accept_cell_value(&mut self, line: &str) {
        if let Some(of) = self.database.edit.editing.take() {
            self.set_typed(of, line.to_owned());
        }
    }

    /// `:w` of a document a value is typed in: the cell takes its text.
    /// False for any other document.
    pub(crate) fn save_cell_value(&mut self, document: DocumentId) -> bool {
        let Some(&of) = self.database.edit.scratch.get(&document) else {
            return false;
        };
        let Some(doc) = self.store.document_mut(document) else {
            return false;
        };
        doc.history.seal();
        let text = doc.rope.to_string();
        let revision = doc.history.current();
        if self.set_typed(of, text) {
            if let Some(doc) = self.store.document_mut(document) {
                doc.saved = Some(revision);
            }
            if let Some(name) = self
                .database
                .grids
                .get(&of.grid)
                .and_then(|grid| grid.columns().get(of.column))
            {
                let text = format!("set {}", one_line(&name.name));
                self.set_message(text);
            }
        }
        true
    }

    fn cells_to(&mut self, cell: &Cell, default: bool) {
        let Some((document, target)) = self.editable_grid() else {
            return;
        };
        let cells = self.selected_cells(document);
        if cells.is_empty() {
            self.set_message("the result has no rows");
            return;
        }
        self.set_cells(document, &target, &cells, cell, default);
    }

    /// `database_row_add` and, with `copy`, `database_row_copy`.
    fn row_add(&mut self, copy: bool) {
        let Some((document, target)) = self.editable_grid() else {
            return;
        };
        let at = self.cursor_cell(document);
        let Some(grid) = self.database.grids.get(&document) else {
            return;
        };
        let width = grid.columns().len();
        let (cells, defaults) = if copy {
            let Some((row, _)) = at else {
                self.set_message("the result has no rows");
                return;
            };
            let mut cells = Vec::with_capacity(width);
            for n in 0..width {
                let cell = grid.cell(row, n).cloned().unwrap_or(Cell::Null);
                if let Err(message) = datum(&cell, &grid.columns()[n].name) {
                    self.set_message(message);
                    return;
                }
                cells.push(cell);
            }
            let mut defaults: BTreeSet<usize> = grid
                .pending(row)
                .map_or_else(BTreeSet::new, |pending| pending.defaults.clone());
            for (n, &of) in target.of_column.iter().enumerate() {
                if target.columns[of].key {
                    defaults.insert(n);
                    cells[n] = Cell::Null;
                }
            }
            (cells, defaults)
        } else {
            (vec![Cell::Null; width], (0..width).collect())
        };
        let row = at.map_or(0, |(row, _)| row + 1);
        let column = at.map_or(0, |(_, column)| column);
        self.lay_out_grid(document, |grid| {
            grid.insert_row(row, cells, defaults);
            Some(Changed::rows(Moved::Inserted(row), BTreeSet::new()))
        });
        let span = self
            .database
            .grids
            .get(&document)
            .and_then(|grid| grid.cell_span(row, column));
        let view = self.window.focused;
        self.put_grid_cursor(view, document, row, span.map_or(0, |span| span.start));
    }

    /// Changes each row the selections are on by `change`, which says
    /// whether the row went.
    fn edit_rows(
        &mut self,
        document: DocumentId,
        rows: &[usize],
        change: fn(&mut Grid, usize) -> bool,
    ) {
        let len = self.database.grids.get(&document).map_or(0, Grid::len);
        self.lay_out_grid(document, |grid| {
            let mut gone = BTreeSet::new();
            for &row in rows.iter().rev() {
                if change(grid, row) {
                    gone.insert(row);
                }
            }
            let mut at = 0;
            let map: Vec<Option<usize>> = (0..len)
                .map(|row| {
                    if gone.contains(&row) {
                        None
                    } else {
                        at += 1;
                        Some(at - 1)
                    }
                })
                .collect();
            let changed = rows
                .iter()
                .filter_map(|&row| map.get(row).copied().flatten())
                .collect();
            Some(Changed::rows(Moved::Map(map), changed))
        });
    }

    fn rows_delete(&mut self) {
        let Some((document, target)) = self.editable_grid() else {
            return;
        };
        let rows: Vec<usize> = self.selected_cells(document).into_keys().collect();
        let Some(grid) = self.database.grids.get(&document) else {
            return;
        };
        for &row in &rows {
            if grid.row_state(row) == RowState::Added || grid.row_state(row) == RowState::Deleted {
                continue;
            }
            if let Err(message) = target.key(grid, &read_cells(grid, row)) {
                self.set_message(message);
                return;
            }
        }
        if rows.is_empty() {
            self.set_message("the result has no rows");
            return;
        }
        self.edit_rows(document, &rows, Grid::toggle_delete);
    }

    fn revert_rows(&mut self, all: bool) {
        let document = self.focused_view().document;
        let Some(grid) = self.database.grids.get(&document) else {
            self.set_message(NOT_IN_GRID);
            return;
        };
        if self.is_submitting(document) {
            self.set_message(APPLYING);
            return;
        }
        let rows: Vec<usize> = if all {
            grid.changed_rows().map(|(row, _)| row).collect()
        } else {
            self.selected_cells(document).into_keys().collect()
        };
        if rows.is_empty() || !grid.has_changes() {
            self.set_message(NO_CHANGES);
            return;
        }
        self.edit_rows(document, &rows, Grid::revert);
    }

    /// The focused grid's changes as sent; `None` after saying why
    /// there are none.
    fn built(&mut self) -> Option<(DocumentId, Built)> {
        let document = self.focused_view().document;
        let grid = self.database.grids.get(&document);
        if !grid.is_some_and(Grid::has_changes) {
            let message = if grid.is_some() {
                NO_CHANGES
            } else {
                NOT_IN_GRID
            };
            self.set_message(message);
            return None;
        }
        let (document, target) = self.editable_grid()?;
        let grid = self.database.grids.get(&document)?;
        let (changes, rows) = match target.changes(grid) {
            Ok(changes) => changes,
            Err(message) => {
                self.set_message(message);
                return None;
            }
        };
        if changes.is_empty() {
            self.set_message(NO_CHANGES);
            return None;
        }
        let inside = self
            .submit_session(document, &target)
            .is_some_and(|(_, inside)| inside);
        let what = what_of(&changes);
        let apply = Apply {
            table: target.table.clone(),
            columns: target.columns.clone(),
            changes,
            inside,
        };
        Some((
            document,
            Built {
                target,
                apply,
                rows,
                what,
            },
        ))
    }

    /// The grid's session when the changes go there, and whether its
    /// transaction is open: when it is, or the table is temporary.
    fn submit_session(&self, document: DocumentId, target: &Target) -> Option<(SessionId, bool)> {
        let run = self.database.runs.get(&self.database.run_of(document)?)?;
        let session = self.database.session(run.session)?;
        let open = session.transaction == Transaction::Open && session.link != Link::Lost;
        let temporary = is_temporary(target.engine, target.table.schema.as_deref());
        (open || temporary).then_some((session.id, open))
    }

    /// `database_changes`: the statements, from the helper.
    fn review_changes(&mut self) {
        let Some((_, built)) = self.built() else {
            return;
        };
        let run = self.next_run();
        self.database.edit.reviews.insert(
            run,
            Review {
                window: self.window.id,
                name: built.target.name,
            },
        );
        self.requests.push(Request::DatabaseReview {
            run,
            engine: built.target.engine,
            apply: Box::new(built.apply),
        });
    }

    fn show_review(&mut self, name: &str, sql: &str) {
        let document = self.open_document(Rope::from(sql), None);
        let language = self
            .languages
            .iter()
            .find(|language| language.name == "sql")
            .cloned();
        if let Some(doc) = self.store.document_mut(document) {
            doc.read_only = Some(ReadOnly::Generated);
            doc.generated = Some(format!("changes: {name}"));
            if let Some(language) = language {
                doc.set_grammar(Grammar::from_name(&language.grammar));
                doc.language = Some(language.name);
            }
        }
        if let Err(err) = self.show_document(document) {
            self.set_message(err.to_string());
        }
    }

    /// `database_submit`: asks first.
    fn ask_to_submit(&mut self) {
        let Some((document, built)) = self.built() else {
            return;
        };
        let label = if built.apply.inside {
            format!(
                "apply {} to {} in the open transaction, not committed yet? y/n",
                built.what, built.target.name
            )
        } else {
            format!(
                "apply and commit {} to {}? y/n",
                built.what, built.target.name
            )
        };
        self.open_prompt(Prompt::new(PromptKind::DatabaseSubmit(document), label));
    }

    /// `y` to the submit question.
    pub(crate) fn submit(&mut self, document: DocumentId) {
        if self.focused_view().document != document {
            return;
        }
        let Some((document, built)) = self.built() else {
            return;
        };
        let Some(run) = self
            .database
            .run_of(document)
            .and_then(|id| self.database.runs.get(&id))
            .cloned()
        else {
            return;
        };
        let (session, own) = match self.submit_session(document, &built.target) {
            Some((session, _)) => (session, false),
            None => match self.open_submit_session(&run) {
                Ok(session) => (session, true),
                Err(message) => {
                    self.set_message(message);
                    return;
                }
            },
        };
        let id = self.next_run();
        let shape = self
            .database
            .grids
            .get(&document)
            .map_or(0, |grid| grid.shape);
        self.database.edit.submits.insert(
            id,
            Submit {
                grid: document,
                session,
                own,
                rows: built.rows,
                shape,
                of_column: built.target.of_column,
                name: built.target.name.clone(),
                what: built.what.clone(),
                inside: built.apply.inside,
                window: self.window.id,
            },
        );
        self.requests.push(Request::DatabaseApply {
            session,
            run: id,
            apply: Box::new(built.apply),
        });
        self.set_message(format!("applying {} to {}…", built.what, built.target.name));
    }

    /// A session of the submit's own, of the grid's connection.
    fn open_submit_session(&mut self, run: &Run) -> Result<SessionId, String> {
        if let Some(name) = &run.connection {
            let connection = self
                .database
                .connections
                .get(name)
                .cloned()
                .ok_or_else(|| format!("databases.toml has no connection {name}"))?;
            let access = Access {
                commit: Commit::Auto,
                ..access_of(&connection)
            };
            return Ok(self.open_session_for(&connection, None, Purpose::Submit, access));
        }
        let path = run.file.clone().ok_or(CLOSED)?;
        let access = Access {
            read_only: false,
            commit: Commit::Auto,
        };
        let session = self.database.add_session(NewSession {
            name: run.name.clone(),
            window: self.window.id,
            connection: None,
            owner: None,
            access,
            dialect: Dialect::Sqlite,
            purpose: Purpose::Submit,
        });
        self.requests.push(Request::DatabaseOpen {
            session,
            path,
            access,
        });
        Ok(session)
    }

    /// What the helper says of reviews and submits; false for what is
    /// not theirs.
    pub(crate) fn edit_message(&mut self, message: &FromHelper) -> bool {
        match message {
            FromHelper::Review { run, sql } => {
                if let Some(review) = self.database.edit.reviews.remove(run) {
                    self.in_window(review.window, |editor| {
                        editor.show_review(&review.name, sql);
                    });
                }
                true
            }
            FromHelper::Applied { run, rows } => {
                if let Some(submit) = self.end_submit(*run) {
                    self.applied(&submit, rows);
                }
                true
            }
            FromHelper::NotApplied { run, change, error } => {
                if let Some(submit) = self.end_submit(*run) {
                    let row = change.and_then(|change| submit.rows.get(change as usize).copied());
                    self.not_applied(&submit, row, &error_text(error));
                }
                true
            }
            FromHelper::Failed {
                of: Of::Run(run),
                error,
            } => {
                if let Some(review) = self.database.edit.reviews.remove(run) {
                    let text = format!("{}: {}", review.name, error_text(error));
                    self.say_in(review.window, text);
                    return true;
                }
                match self.end_submit(*run) {
                    Some(submit) => {
                        self.not_applied(&submit, None, &error_text(error));
                        true
                    }
                    None => false,
                }
            }
            FromHelper::Cancelled { run } | FromHelper::RunClosed { run, .. } => {
                match self.end_submit(*run) {
                    Some(submit) => {
                        self.not_applied(&submit, None, "the submit was stopped");
                        true
                    }
                    None => false,
                }
            }
            FromHelper::Opened { session, .. } => self.submit_link(*session, Link::Up),
            FromHelper::Connecting { session } => {
                self.submit_link(*session, Link::Connecting { again: true })
            }
            FromHelper::Lost { session, .. } => self.submit_link(*session, Link::Lost),
            FromHelper::State { session, .. } | FromHelper::Notice { session, .. } => {
                self.is_submit_session(*session)
            }
            FromHelper::Failed {
                of: Of::Session(session),
                error,
            } => {
                let error = error_text(error);
                self.submit_session_ended(*session, &error)
            }
            FromHelper::SessionClosed { session, reason } => {
                let reason = one_line(reason);
                self.submit_session_ended(*session, &reason)
            }
            _ => false,
        }
    }

    fn is_submit_session(&self, session: SessionId) -> bool {
        self.database
            .session(session)
            .is_some_and(|open| open.purpose == Purpose::Submit)
    }

    fn submit_link(&mut self, session: SessionId, link: Link) -> bool {
        match self.database.session_mut(session) {
            Some(open) if open.purpose == Purpose::Submit => {
                open.link = link;
                true
            }
            _ => false,
        }
    }

    fn submit_session_ended(&mut self, session: SessionId, reason: &str) -> bool {
        if !self.is_submit_session(session) {
            return false;
        }
        let run = self
            .database
            .edit
            .submits
            .iter()
            .find(|(_, submit)| submit.session == session)
            .map(|(&run, _)| run);
        if let Some(submit) = run.and_then(|run| self.end_submit(run)) {
            self.not_applied(&submit, None, reason);
        }
        true
    }

    /// Forgets the submit and closes its own session.
    fn end_submit(&mut self, run: RunId) -> Option<Submit> {
        let submit = self.database.edit.submits.remove(&run)?;
        if submit.own
            && self
                .database
                .end_session(submit.session, "the submit ended")
                .is_some()
        {
            self.requests.push(Request::DatabaseClose {
                session: submit.session,
            });
        }
        Some(submit)
    }

    /// The changes were applied: the rows read back replace theirs.
    fn applied(&mut self, submit: &Submit, rows: &[ReadBack]) {
        let shape = self.database.grids.get(&submit.grid).map(|grid| grid.shape);
        let mut text = format!("applied {} to {}", submit.what, submit.name);
        if submit.inside {
            text.push_str("; not committed yet");
        }
        if shape == Some(submit.shape) {
            let read: Vec<(usize, Vec<Cell>)> = rows
                .iter()
                .filter_map(|read| {
                    let row = *submit.rows.get(read.change as usize)?;
                    let cells = submit
                        .of_column
                        .iter()
                        .map(|&at| read.cells.get(at).cloned().unwrap_or(Cell::Null))
                        .collect();
                    Some((row, cells))
                })
                .collect();
            self.lay_out_grid(submit.grid, |grid| Some(grid.submitted(read)));
        }
        self.say_in(submit.window, text);
    }

    /// The changes were not applied: they stay, the cursor goes to the
    /// row that failed.
    fn not_applied(&mut self, submit: &Submit, row: Option<usize>, error: &str) {
        let mut text = format!("{} not applied to {}: {error}", submit.what, submit.name);
        if let Some(row) = row {
            write!(text, " (row {})", row + 1).ok();
            let shape = self.database.grids.get(&submit.grid).map(|grid| grid.shape);
            if shape == Some(submit.shape) {
                let view = self
                    .store
                    .views_of(submit.grid)
                    .map(|(view, _)| view)
                    .find(|&view| view == self.window.focused);
                if let Some(view) = view {
                    self.put_grid_cursor(view, submit.grid, row, 0);
                }
            }
        }
        self.say_in(submit.window, text);
    }

    /// The helper ended: what it was asked of changes is not known.
    pub(crate) fn edits_ended(&mut self, reason: &str) {
        self.database.edit.reviews.clear();
        let submits = std::mem::take(&mut self.database.edit.submits);
        for submit in submits.into_values() {
            let text = format!(
                "{}: the helper ended before the changes were confirmed: {reason}",
                submit.name
            );
            self.say_in(submit.window, text);
        }
    }

    /// `document` closed: what was typed for it, or in it, is forgotten.
    pub(crate) fn edit_document_closed(&mut self, document: DocumentId) {
        let edit = &mut self.database.edit;
        edit.scratch
            .retain(|&scratch, of| scratch != document && of.grid != document);
        edit.editing.take_if(|of| of.grid == document);
    }

    /// The grids with changes not submitted, those of `only` alone when
    /// given.
    fn grids_with_changes(&self, only: Option<DocumentId>) -> Vec<DocumentId> {
        self.database
            .grids
            .iter()
            .filter(|(document, grid)| {
                only.is_none_or(|only| only == **document) && grid.has_changes()
            })
            .map(|(&document, _)| document)
            .collect()
    }

    /// Asks whether to drop the changes of the grids `then` would lose;
    /// true when it asked.
    pub(crate) fn ask_to_drop_changes(&mut self, then: DropThen) -> bool {
        let only = match then {
            DropThen::Close(document) => Some(document),
            DropThen::Quit => None,
        };
        let grids = self.grids_with_changes(only);
        let Some(&first) = grids.first() else {
            return false;
        };
        let name = self
            .edit_target(first)
            .map_or_else(|_| self.store[first].name(), |target| target.name);
        let names = match grids.len() {
            1 => name,
            n => format!("{name} and {} more", n - 1),
        };
        let label = format!("changes to {names} not submitted; drop them? y/n");
        self.open_prompt(Prompt::new(PromptKind::DropChanges(then), label));
        true
    }

    /// `y` to `ask_to_drop_changes`: the changes go and what waited goes
    /// on.
    ///
    /// # Errors
    ///
    /// As `close_buffer`.
    pub(crate) fn drop_changes_then(&mut self, then: DropThen) -> Result<(), EditorError> {
        let only = match then {
            DropThen::Close(document) => Some(document),
            DropThen::Quit => None,
        };
        for document in self.grids_with_changes(only) {
            let rows: Vec<usize> = self.database.grids[&document]
                .changed_rows()
                .map(|(row, _)| row)
                .collect();
            self.edit_rows(document, &rows, Grid::revert);
        }
        match then {
            DropThen::Close(document) => self.close_buffer_by_user(document, false),
            DropThen::Quit => {
                self.ask_quit();
                Ok(())
            }
        }
    }
}

fn database_cell_edit(ctx: &mut Context<'_>) {
    ctx.editor_mut().cell_edit();
}

fn database_cell_null(ctx: &mut Context<'_>) {
    ctx.editor_mut().cells_to(&Cell::Null, false);
}

fn database_cell_default(ctx: &mut Context<'_>) {
    ctx.editor_mut().cells_to(&Cell::Null, true);
}

fn database_row_add(ctx: &mut Context<'_>) {
    ctx.editor_mut().row_add(false);
}

fn database_row_copy(ctx: &mut Context<'_>) {
    ctx.editor_mut().row_add(true);
}

fn database_row_delete(ctx: &mut Context<'_>) {
    ctx.editor_mut().rows_delete();
}

fn database_revert(ctx: &mut Context<'_>) {
    ctx.editor_mut().revert_rows(false);
}

fn database_revert_all(ctx: &mut Context<'_>) {
    ctx.editor_mut().revert_rows(true);
}

fn database_changes(ctx: &mut Context<'_>) {
    ctx.editor_mut().review_changes();
}

fn database_submit(ctx: &mut Context<'_>) {
    ctx.editor_mut().ask_to_submit();
}
