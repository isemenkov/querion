use serde::{Deserialize, Serialize};

/// Entries one schema read lists at most; the rest are only counted.
pub const LEVEL_LIMIT: usize = 5000;

/// What a schema read asks for. Names are passed to the engine as
/// parameters, except where a statement takes none (MySQL's `SHOW
/// CREATE`), which quotes them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SchemaRead {
    /// PostgreSQL's schemas, MySQL's databases; SQLite has none. System
    /// ones only with `system`.
    Schemas { system: bool },
    /// The tables, views or routines of `schema`, `None` on SQLite.
    Objects {
        schema: Option<String>,
        objects: Objects,
        system: bool,
    },
    /// The columns, indexes, keys or triggers of a table or view.
    Parts {
        schema: Option<String>,
        table: String,
        part: Part,
    },
    /// The statement that makes an object.
    Definition {
        schema: Option<String>,
        object: Definable,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Objects {
    Tables,
    Views,
    Routines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Part {
    Columns,
    Indexes,
    Keys,
    Triggers,
}

/// An object whose definition can be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Definable {
    Table(String),
    View(String),
    /// `id` as a routine entry gave it.
    Routine {
        name: String,
        id: String,
    },
    Index {
        table: String,
        name: String,
    },
    Trigger {
        table: String,
        name: String,
    },
}

/// One object a schema read lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaEntry {
    pub name: String,
    pub kind: EntryKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryKind {
    Schema,
    /// `detail` such as `partitioned`, empty for a plain table.
    Table {
        detail: String,
    },
    /// `detail` such as `materialized`, empty for a plain view.
    View {
        detail: String,
    },
    /// `id` tells overloads apart, for reading the definition.
    Routine {
        procedure: bool,
        arguments: String,
        id: String,
    },
    Column(ColumnInfo),
    Index {
        columns: String,
        unique: bool,
        primary: bool,
    },
    Key {
        key: KeyKind,
        /// The columns; a check's expression.
        columns: String,
        references: Option<Reference>,
    },
    /// `timing` such as `before insert or update`.
    Trigger {
        timing: String,
    },
}

#[allow(clippy::struct_excessive_bools, reason = "the catalogs' own flags")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnInfo {
    pub type_name: String,
    pub not_null: bool,
    /// A generated column's expression, when `generated`.
    pub default: Option<String>,
    pub generated: bool,
    pub primary: bool,
    pub foreign: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyKind {
    Primary,
    Foreign,
    Unique,
    Check,
}

/// The table and columns a foreign key points to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    pub schema: Option<String>,
    pub table: String,
    pub columns: String,
}

/// The entries of a read, cut at [`LEVEL_LIMIT`]; `more` counts the
/// ones left out.
#[must_use]
pub fn limited(mut entries: Vec<SchemaEntry>) -> (Vec<SchemaEntry>, u64) {
    let more = entries.len().saturating_sub(LEVEL_LIMIT) as u64;
    entries.truncate(LEVEL_LIMIT);
    (entries, more)
}
