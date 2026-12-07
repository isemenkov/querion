//! What is known of each connection's schema: the levels the schema
//! tree read, kept for completion too.

use std::collections::BTreeMap;

use querion_db_protocol::{Objects, Part, SchemaEntry, SchemaRead};
use querion_sql::{Dialect, Kind, Token, tokens};

use crate::database::complete::Catalogs;

/// What one schema read lists.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Level {
    Schemas,
    Objects {
        schema: Option<String>,
        objects: Objects,
    },
    Parts {
        schema: Option<String>,
        table: String,
        part: Part,
    },
}

impl Level {
    /// The read that lists it; system objects with `system`.
    pub(crate) fn read(&self, system: bool) -> SchemaRead {
        match self.clone() {
            Self::Schemas => SchemaRead::Schemas { system },
            Self::Objects { schema, objects } => SchemaRead::Objects {
                schema,
                objects,
                system,
            },
            Self::Parts {
                schema,
                table,
                part,
            } => SchemaRead::Parts {
                schema,
                table,
                part,
            },
        }
    }

    /// Whether it is `scope` or lies under it.
    pub(crate) fn is_under(&self, scope: &Self) -> bool {
        match (scope, self) {
            (Self::Schemas, _) => true,
            (Self::Objects { schema, .. }, Self::Parts { schema: of, .. }) => schema == of,
            _ => self == scope,
        }
    }

    /// Whether `system` changes what it lists.
    pub(crate) const fn has_system(&self) -> bool {
        matches!(self, Self::Schemas | Self::Objects { .. })
    }
}

/// The entries of a level and how many more were left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listing {
    pub(crate) entries: Vec<SchemaEntry>,
    pub(crate) more: u64,
}

/// One connection's levels.
#[derive(Debug, Clone, Default)]
struct Known {
    levels: BTreeMap<Level, Listing>,
    /// A statement may have changed the schema since it was read.
    stale: bool,
}

/// The levels read per connection, and what completion read.
#[derive(Debug, Clone, Default)]
pub(crate) struct SchemaCache {
    connections: BTreeMap<String, Known>,
    completions: BTreeMap<String, Catalogs>,
}

impl SchemaCache {
    pub(crate) fn get(&self, connection: &str, level: &Level) -> Option<&Listing> {
        self.connections.get(connection)?.levels.get(level)
    }

    pub(crate) fn put(&mut self, connection: &str, level: Level, listing: Listing) {
        self.connections
            .entry(connection.to_owned())
            .or_default()
            .levels
            .insert(level, listing);
    }

    /// The levels of `connection` under `scope`, all without one.
    pub(crate) fn levels_under(&self, connection: &str, scope: Option<&Level>) -> Vec<Level> {
        self.connections.get(connection).map_or_default(|known| {
            known
                .levels
                .keys()
                .filter(|level| scope.is_none_or(|scope| level.is_under(scope)))
                .cloned()
                .collect()
        })
    }

    pub(crate) fn remove(&mut self, connection: &str, level: &Level) {
        if let Some(known) = self.connections.get_mut(connection) {
            known.levels.remove(level);
        }
    }

    /// Forgets the connections `keep` refuses.
    pub(crate) fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.connections.retain(|name, _| keep(name));
        self.completions.retain(|name, _| keep(name));
    }

    pub(crate) fn forget_all(&mut self) {
        self.connections.clear();
        self.completions.clear();
    }

    pub(crate) fn completion(&self, connection: &str) -> Option<&Catalogs> {
        self.completions.get(connection)
    }

    pub(crate) fn completion_mut(&mut self, connection: &str) -> Option<&mut Catalogs> {
        self.completions.get_mut(connection)
    }

    pub(crate) fn set_completion(&mut self, connection: &str, catalogs: Catalogs) {
        self.completions.insert(connection.to_owned(), catalogs);
    }

    pub(crate) fn forget_completion(&mut self, connection: &str) -> bool {
        self.completions.remove(connection).is_some()
    }

    pub(crate) fn mark_stale(&mut self, connection: &str) {
        if let Some(known) = self.connections.get_mut(connection) {
            known.stale = true;
        }
    }

    /// The connections marked stale, no longer marked.
    pub(crate) fn take_stale(&mut self) -> Vec<String> {
        self.connections
            .iter_mut()
            .filter_map(|(name, known)| std::mem::take(&mut known.stale).then(|| name.clone()))
            .collect()
    }
}

/// Whether `sql` creates, changes or drops an object, by its first word.
pub(crate) fn changes_schema(sql: &str, dialect: Dialect) -> bool {
    let first = tokens(sql, dialect)
        .filter(Token::counts)
        .find(|token| token.kind != Kind::Open);
    first.is_some_and(|token| {
        token.kind == Kind::Word
            && ["create", "alter", "drop", "rename", "truncate", "comment"]
                .iter()
                .any(|word| sql[token.range.clone()].eq_ignore_ascii_case(word))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_that_change_the_schema() {
        for sql in [
            "CREATE TABLE t (x int)",
            "  alter table t add y int",
            "DROP VIEW v",
        ] {
            assert!(changes_schema(sql, Dialect::Postgres), "{sql}");
        }
        for sql in [
            "SELECT 1",
            "insert into t values (1)",
            "-- drop\nSELECT 2",
            "",
        ] {
            assert!(!changes_schema(sql, Dialect::Mysql), "{sql}");
        }
    }

    #[test]
    fn a_scope_holds_its_levels() {
        let schema = Some("s".to_owned());
        let tables = Level::Objects {
            schema: schema.clone(),
            objects: Objects::Tables,
        };
        let columns = Level::Parts {
            schema,
            table: "t".to_owned(),
            part: Part::Columns,
        };
        assert!(columns.is_under(&Level::Schemas));
        assert!(columns.is_under(&tables));
        assert!(!tables.is_under(&columns));
        assert!(tables.is_under(&tables));
    }
}
