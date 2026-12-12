use serde::{Deserialize, Serialize};

/// Entries one schema read lists at most; the rest are only counted.
pub const LEVEL_LIMIT: usize = 5000;
/// Columns a catalog read gives at most.
pub const CATALOG_COLUMNS: usize = 50_000;
/// Functions a names read gives at most.
pub const FUNCTION_LIMIT: usize = 5000;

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
    /// What completion needs of the session: answered with
    /// `FromHelper::Names`.
    Names,
    /// The tables and views of `schema` with their columns and foreign
    /// keys, only `table` with one; answered with `FromHelper::Catalog`.
    Catalog {
        schema: Option<String>,
        table: Option<String>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnInfo {
    pub type_name: String,
    /// A generated column's expression, when `generated`.
    pub default: Option<String>,
    pub generated: bool,
    /// Sent as fields of the column itself.
    #[serde(flatten)]
    pub constraints: Constraints,
}

/// What a column's constraints make it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Constraints {
    pub not_null: bool,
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

/// The names a session knows beside its tables: what completion offers
/// in expressions and how it quotes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Names {
    /// The schemas unqualified names are looked up in, in order: PostgreSQL's
    /// `search_path`, MySQL's current database; empty on SQLite.
    pub search_path: Vec<String>,
    /// The schemas that are not the system's.
    pub schemas: Vec<String>,
    /// One per name, at most [`FUNCTION_LIMIT`].
    pub functions: Vec<Function>,
    pub keywords: Vec<Keyword>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Function {
    pub name: String,
    /// Empty when the engine does not say.
    pub arguments: String,
    pub result: String,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keyword {
    pub word: String,
    /// A name spelled as it must be quoted.
    pub reserved: bool,
}

/// The tables of a schema as completion reads them, in one go.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub tables: Vec<CatalogTable>,
    /// Tables were left out past [`CATALOG_COLUMNS`] columns.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogTable {
    pub name: String,
    pub view: bool,
    pub comment: Option<String>,
    pub columns: Vec<CatalogColumn>,
    pub foreign: Vec<ForeignKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogColumn {
    pub name: String,
    pub type_name: String,
    pub primary: bool,
    pub comment: Option<String>,
}

/// A table's columns that point to another's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignKey {
    pub columns: Vec<String>,
    pub schema: Option<String>,
    pub table: String,
    /// Empty when the key points to the other table's primary key
    /// without naming it, as SQLite allows.
    pub references: Vec<String>,
}

/// `tables` in name order, each with columns, cut whole before
/// [`CATALOG_COLUMNS`] columns.
#[must_use]
pub fn catalog(tables: Vec<CatalogTable>) -> Catalog {
    let mut columns = 0;
    let mut kept = Vec::with_capacity(tables.len());
    let mut truncated = false;
    for table in tables {
        columns += table.columns.len();
        if columns > CATALOG_COLUMNS {
            truncated = true;
            break;
        }
        kept.push(table);
    }
    Catalog {
        tables: kept,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(count: usize) -> Vec<SchemaEntry> {
        (0..count)
            .map(|n| SchemaEntry {
                name: format!("t{n}"),
                kind: EntryKind::Schema,
            })
            .collect()
    }

    fn table(name: &str, columns: usize) -> CatalogTable {
        CatalogTable {
            name: name.to_owned(),
            view: false,
            comment: None,
            columns: (0..columns)
                .map(|n| CatalogColumn {
                    name: format!("c{n}"),
                    type_name: "int".to_owned(),
                    primary: false,
                    comment: None,
                })
                .collect(),
            foreign: Vec::new(),
        }
    }

    #[test]
    fn a_level_keeps_5000_entries_and_counts_the_rest() {
        let (kept, more) = limited(entries(5_000));
        assert_eq!((kept.len(), more), (5_000, 0));
        assert_eq!(kept.last().map(|entry| entry.name.as_str()), Some("t4999"));
        let (kept, more) = limited(entries(5_001));
        assert_eq!((kept.len(), more), (5_000, 1));
        assert_eq!(limited(entries(3)).0, entries(3));
    }

    #[test]
    fn a_catalog_keeps_50_000_columns_and_cuts_whole_tables() {
        let full = catalog(vec![table("a", 20_000), table("b", 30_000)]);
        assert_eq!(full.tables.len(), 2);
        assert!(!full.truncated);
        let over = catalog(vec![
            table("a", 20_000),
            table("b", 30_000),
            table("c", 1),
            table("d", 0),
        ]);
        assert_eq!(over.tables.len(), 2);
        assert_eq!(over.tables[1].name, "b");
        assert!(over.truncated);
        let first = catalog(vec![table("a", 50_001)]);
        assert_eq!(first.tables, []);
        assert!(first.truncated);
    }
}
