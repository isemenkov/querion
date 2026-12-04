//! The Database panel: the connections of the project as a tree of
//! schemas, tables, views, routines and their parts, each level read
//! when its node is first expanded, in a read-only session of the
//! tree's own per connection.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use querion_config::{Belongs, Connection};
use querion_core::Rope;
use querion_db_protocol::{
    Access, ColumnInfo, Definable, EntryKind, FromHelper, KeyKind, Objects, Of, Part, Reference,
    RunId, SchemaEntry, SessionId,
};
use querion_sql::Dialect;
use querion_syntax::Grammar;

use crate::command::{Command, Context, Scope};
use crate::database::{Purpose, RunKind, dialect_of, error_text, one_line};
use crate::document::ReadOnly;
use crate::editor::Editor;
use crate::error::EditorError;
use crate::panel::{Node, PanelKind, TreeIcon};
use crate::request::Request;
use crate::schema::{Level, Listing, SchemaCache, changes_schema};
use crate::window::WindowId;

/// How long the tree's session stays open without a read.
pub(crate) const TREE_IDLE: Duration = Duration::from_secs(600);
const LOADING: &str = "loading…";
const SEPARATOR: char = '\u{1f}';
const NO_TREE: &str = "the Database panel is not focused";

pub(crate) const BUILTIN: [Command; 8] = [
    command(
        "database_tree",
        "Show the Database panel: the connections' schemas as a tree.",
        database_tree,
    ),
    command(
        "database_tree_rows",
        "Show the rows of the selected table or view in a grid.",
        database_tree_rows,
    ),
    command(
        "database_tree_console",
        "Open the console of the selected row's connection.",
        database_tree_console,
    ),
    command(
        "database_tree_copy_name",
        "Copy the selected object's name, quoted where its database needs it.",
        database_tree_copy_name,
    ),
    command(
        "database_tree_ddl",
        "Show the statement that makes the selected object.",
        database_tree_ddl,
    ),
    command(
        "database_tree_refresh",
        "Read the selected node's part of the schema again.",
        database_tree_refresh,
    ),
    command(
        "database_tree_system",
        "Show or hide the system schemas and tables.",
        database_tree_system,
    ),
    command(
        "database_tree_all",
        "Show every connection, or only this project's.",
        database_tree_all,
    ),
];

const fn command(
    name: &'static str,
    doc: &'static str,
    run: fn(&mut Context<'_>) -> Result<(), EditorError>,
) -> Command {
    Command {
        name,
        doc,
        run,
        scope: Scope::Global,
    }
}

/// What a tree node stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum What {
    Connection(String),
    Schema {
        connection: String,
        schema: String,
    },
    Folder {
        connection: String,
        schema: Option<String>,
        objects: Objects,
    },
    Object {
        connection: String,
        schema: Option<String>,
        objects: Objects,
        entry: SchemaEntry,
    },
    Parts {
        connection: String,
        schema: Option<String>,
        table: String,
        part: Part,
    },
    Part {
        connection: String,
        schema: Option<String>,
        table: String,
        part: Part,
        entry: SchemaEntry,
    },
    /// Loading, an error or how many more: of its parent's level.
    Note(String),
}

impl What {
    fn connection(&self) -> Option<&str> {
        match self {
            Self::Connection(connection)
            | Self::Schema { connection, .. }
            | Self::Folder { connection, .. }
            | Self::Object { connection, .. }
            | Self::Parts { connection, .. }
            | Self::Part { connection, .. } => Some(connection),
            Self::Note(_) => None,
        }
    }

    /// The level its children are, when they are read.
    fn children(&self, dialect: Dialect) -> Option<Level> {
        match self.clone() {
            Self::Connection(_) if dialect != Dialect::Sqlite => Some(Level::Schemas),
            Self::Folder {
                schema, objects, ..
            } => Some(Level::Objects { schema, objects }),
            Self::Parts {
                schema,
                table,
                part,
                ..
            } => Some(Level::Parts {
                schema,
                table,
                part,
            }),
            _ => None,
        }
    }

    /// The level a refresh of it reads again; `None` for all of the
    /// connection.
    fn scope(&self) -> Option<Level> {
        match self.clone() {
            Self::Schema { schema, .. } => Some(Level::Objects {
                schema: Some(schema),
                objects: Objects::Tables,
            }),
            Self::Object {
                schema,
                entry,
                objects: Objects::Tables | Objects::Views,
                ..
            } => Some(Level::Parts {
                schema,
                table: entry.name,
                part: Part::Columns,
            }),
            Self::Folder {
                schema, objects, ..
            }
            | Self::Object {
                schema, objects, ..
            } => Some(Level::Objects { schema, objects }),
            Self::Parts {
                schema,
                table,
                part,
                ..
            }
            | Self::Part {
                schema,
                table,
                part,
                ..
            } => Some(Level::Parts {
                schema,
                table,
                part,
            }),
            Self::Connection(_) | Self::Note(_) => None,
        }
    }
}

/// A read the tree waits for.
#[derive(Debug, Clone)]
enum Pending {
    Level {
        connection: String,
        level: Level,
        session: SessionId,
    },
    Definition {
        window: WindowId,
        title: String,
        session: SessionId,
    },
}

impl Pending {
    const fn session(&self) -> SessionId {
        match self {
            Self::Level { session, .. } | Self::Definition { session, .. } => *session,
        }
    }
}

/// The tree's state, shared by the windows; each panel keeps its own
/// folds.
#[derive(Debug, Clone, Default)]
pub(crate) struct TreeState {
    pub(crate) cache: SchemaCache,
    reads: BTreeMap<RunId, Pending>,
    /// The levels whose read failed, with why.
    failed: BTreeMap<(String, Level), String>,
    /// The tree's own session per connection, and its last read.
    sessions: BTreeMap<String, (SessionId, Instant)>,
    system: bool,
    all: bool,
    /// What each node of the last build stands for, by key.
    whats: BTreeMap<String, What>,
    /// Raised by each change the nodes show.
    serial: u64,
    built: u64,
}

impl TreeState {
    fn changed(&mut self) {
        self.serial += 1;
    }

    fn is_pending(&self, connection: &str, level: &Level) -> bool {
        self.reads.values().any(|pending| {
            matches!(pending, Pending::Level { connection: c, level: l, .. }
                if c == connection && l == level)
        })
    }

    fn drop_pending(&mut self, connection: &str, level: &Level) {
        self.reads.retain(|_, pending| {
            !matches!(pending, Pending::Level { connection: c, level: l, .. }
                if c == connection && l == level)
        });
    }
}

fn key(parts: &[&str]) -> String {
    let mut key = String::new();
    for (n, part) in parts.iter().enumerate() {
        if n > 0 {
            key.push(SEPARATOR);
        }
        key.push_str(part);
    }
    key
}

const fn objects_name(objects: Objects) -> &'static str {
    match objects {
        Objects::Tables => "tables",
        Objects::Views => "views",
        Objects::Routines => "routines",
    }
}

const fn part_name(part: Part) -> &'static str {
    match part {
        Part::Columns => "columns",
        Part::Indexes => "indexes",
        Part::Keys => "keys",
        Part::Triggers => "triggers",
    }
}

/// The folders a schema, or a SQLite file, holds.
const fn folders(dialect: Dialect) -> &'static [Objects] {
    match dialect {
        Dialect::Sqlite => &[Objects::Tables, Objects::Views],
        _ => &[Objects::Tables, Objects::Views, Objects::Routines],
    }
}

/// The part folders of a table or view.
const fn parts_of(objects: Objects) -> &'static [Part] {
    match objects {
        Objects::Tables => &[Part::Columns, Part::Indexes, Part::Keys, Part::Triggers],
        Objects::Views => &[Part::Columns],
        Objects::Routines => &[],
    }
}

/// A column as the tree shows it: `integer not null = 0`.
fn column_detail(info: &ColumnInfo) -> String {
    let mut detail = info.type_name.clone();
    if info.not_null {
        detail.push_str(" not null");
    }
    match (&info.default, info.generated) {
        (Some(expr), true) => {
            detail.push_str(" as ");
            detail.push_str(expr);
        }
        (Some(default), false) => {
            detail.push_str(" = ");
            detail.push_str(default);
        }
        (None, _) => {}
    }
    one_line(&detail)
}

fn key_marks(info: &ColumnInfo) -> String {
    match (info.primary, info.foreign) {
        (true, true) => "PK FK",
        (true, false) => "PK",
        (false, true) => "FK",
        (false, false) => "",
    }
    .to_owned()
}

fn reference_text(reference: &Reference) -> String {
    let table = match &reference.schema {
        Some(schema) => format!("{schema}.{}", reference.table),
        None => reference.table.clone(),
    };
    format!("→ {table} ({})", reference.columns)
}

/// The detail, right column and icon of an entry's row.
fn entry_row(entry: &SchemaEntry) -> (String, String, String, TreeIcon) {
    let label = entry.name.clone();
    match &entry.kind {
        EntryKind::Schema => (label, String::new(), String::new(), TreeIcon::Schema),
        EntryKind::Table { detail } => (label, detail.clone(), String::new(), TreeIcon::Table),
        EntryKind::View { detail } => (label, detail.clone(), String::new(), TreeIcon::View),
        EntryKind::Routine {
            procedure,
            arguments,
            ..
        } => (
            format!("{label}({arguments})"),
            if *procedure { "procedure" } else { "function" }.to_owned(),
            String::new(),
            TreeIcon::Routine,
        ),
        EntryKind::Column(info) => (
            label,
            column_detail(info),
            key_marks(info),
            TreeIcon::Column,
        ),
        EntryKind::Index {
            columns,
            unique,
            primary,
        } => {
            let mut detail = format!("({columns})");
            if *primary {
                detail.push_str(" primary");
            } else if *unique {
                detail.push_str(" unique");
            }
            (label, one_line(&detail), String::new(), TreeIcon::Index)
        }
        EntryKind::Key {
            key,
            columns,
            references,
        } => {
            let detail = match key {
                KeyKind::Primary => format!("primary key ({columns})"),
                KeyKind::Unique => format!("unique ({columns})"),
                KeyKind::Check => columns.clone(),
                KeyKind::Foreign => match references {
                    Some(reference) => {
                        format!("foreign key ({columns}) {}", reference_text(reference))
                    }
                    None => format!("foreign key ({columns})"),
                },
            };
            (label, one_line(&detail), String::new(), TreeIcon::Key)
        }
        EntryKind::Trigger { timing } => (label, timing.clone(), String::new(), TreeIcon::Trigger),
    }
}

/// `name` quoted for `dialect` unless it is a plain name.
pub(crate) fn quoted_name(name: &str, dialect: Dialect) -> String {
    let plain = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| match dialect {
            Dialect::Postgres => c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_',
            _ => c.is_ascii_alphanumeric() || c == '_',
        });
    if plain {
        return name.to_owned();
    }
    let quote = if dialect == Dialect::Mysql { '`' } else { '"' };
    let mut text = String::from(quote);
    for c in name.chars() {
        if c == quote {
            text.push(quote);
        }
        text.push(c);
    }
    text.push(quote);
    text
}

/// `schema.name` or `name`, quoted where needed.
pub(crate) fn qualified(schema: Option<&str>, name: &str, dialect: Dialect) -> String {
    match schema {
        Some(schema) => format!(
            "{}.{}",
            quoted_name(schema, dialect),
            quoted_name(name, dialect)
        ),
        None => quoted_name(name, dialect),
    }
}

/// Builds the nodes of every root in depth-first order.
struct Builder<'a> {
    tree: &'a TreeState,
    nodes: Vec<Node>,
    whats: BTreeMap<String, What>,
}

impl Builder<'_> {
    fn push(&mut self, node: Node, what: What) {
        self.whats.insert(node.key.clone(), what);
        self.nodes.push(node);
    }

    fn note(&mut self, parent: &str, depth: u8, text: &str) {
        let key = key(&[parent, "note"]);
        self.push(
            Node {
                key,
                depth,
                label: text.to_owned(),
                detail: String::new(),
                right: String::new(),
                icon: None,
                branch: false,
                note: true,
            },
            What::Note(text.to_owned()),
        );
    }

    /// The children of a node whose level is read: its entries, else
    /// why there are none yet.
    fn level(
        &mut self,
        connection: &str,
        level: &Level,
        parent: &str,
        depth: u8,
        mut child: impl FnMut(&mut Self, &SchemaEntry),
    ) {
        let tree = self.tree;
        if let Some(Listing { entries, more }) = tree.cache.get(connection, level) {
            if entries.is_empty() && *more == 0 {
                self.note(parent, depth, "none");
            }
            for entry in entries {
                child(self, entry);
            }
            if *more > 0 {
                self.note(parent, depth, &format!("and {more} more"));
            }
        } else if let Some(error) = tree.failed.get(&(connection.to_owned(), level.clone())) {
            self.note(parent, depth, error);
        } else if tree.is_pending(connection, level) {
            self.note(parent, depth, LOADING);
        }
    }

    fn count(&self, connection: &str, level: &Level) -> String {
        self.tree
            .cache
            .get(connection, level)
            .map_or_default(|listing| (listing.entries.len() as u64 + listing.more).to_string())
    }

    fn connection(&mut self, connection: &Connection) {
        let name = &connection.name;
        let parent = key(&["c", name]);
        let dialect = dialect_of(connection);
        self.push(
            Node {
                key: parent.clone(),
                depth: 0,
                label: name.clone(),
                detail: connection.place.engine().to_owned(),
                right: if connection.read_only {
                    "RO".to_owned()
                } else {
                    String::new()
                },
                icon: Some(TreeIcon::Connection),
                branch: true,
                note: false,
            },
            What::Connection(name.clone()),
        );
        if dialect == Dialect::Sqlite {
            self.folders(name, None, &parent, 1, dialect);
            return;
        }
        self.level(name, &Level::Schemas, &parent, 1, |builder, entry| {
            let schema_key = key(&[&parent, "s", &entry.name]);
            builder.push(
                Node {
                    key: schema_key.clone(),
                    depth: 1,
                    label: entry.name.clone(),
                    detail: String::new(),
                    right: String::new(),
                    icon: Some(TreeIcon::Schema),
                    branch: true,
                    note: false,
                },
                What::Schema {
                    connection: name.clone(),
                    schema: entry.name.clone(),
                },
            );
            builder.folders(name, Some(&entry.name), &schema_key, 2, dialect);
        });
    }

    fn folders(
        &mut self,
        connection: &str,
        schema: Option<&String>,
        parent: &str,
        depth: u8,
        dialect: Dialect,
    ) {
        for &objects in folders(dialect) {
            let folder = key(&[parent, objects_name(objects)]);
            let level = Level::Objects {
                schema: schema.cloned(),
                objects,
            };
            let right = self.count(connection, &level);
            self.push(
                Node {
                    key: folder.clone(),
                    depth,
                    label: objects_name(objects).to_owned(),
                    detail: String::new(),
                    right,
                    icon: Some(TreeIcon::Folder),
                    branch: true,
                    note: false,
                },
                What::Folder {
                    connection: connection.to_owned(),
                    schema: schema.cloned(),
                    objects,
                },
            );
            self.level(connection, &level, &folder, depth + 1, |builder, entry| {
                builder.object(connection, schema, objects, entry, &folder, depth + 1);
            });
        }
    }

    fn object(
        &mut self,
        connection: &str,
        schema: Option<&String>,
        objects: Objects,
        entry: &SchemaEntry,
        parent: &str,
        depth: u8,
    ) {
        let id = match &entry.kind {
            EntryKind::Routine { id, .. } => id.as_str(),
            _ => "",
        };
        let object = key(&[parent, &entry.name, id]);
        let (label, detail, right, icon) = entry_row(entry);
        let parts = parts_of(objects);
        self.push(
            Node {
                key: object.clone(),
                depth,
                label,
                detail,
                right,
                icon: Some(icon),
                branch: !parts.is_empty(),
                note: false,
            },
            What::Object {
                connection: connection.to_owned(),
                schema: schema.cloned(),
                objects,
                entry: entry.clone(),
            },
        );
        for &part in parts {
            let folder = key(&[&object, part_name(part)]);
            let level = Level::Parts {
                schema: schema.cloned(),
                table: entry.name.clone(),
                part,
            };
            let right = self.count(connection, &level);
            self.push(
                Node {
                    key: folder.clone(),
                    depth: depth + 1,
                    label: part_name(part).to_owned(),
                    detail: String::new(),
                    right,
                    icon: Some(TreeIcon::Folder),
                    branch: true,
                    note: false,
                },
                What::Parts {
                    connection: connection.to_owned(),
                    schema: schema.cloned(),
                    table: entry.name.clone(),
                    part,
                },
            );
            self.level(connection, &level, &folder, depth + 2, |builder, child| {
                let (label, detail, right, icon) = entry_row(child);
                builder.push(
                    Node {
                        key: key(&[&folder, &child.name]),
                        depth: depth + 2,
                        label,
                        detail,
                        right,
                        icon: Some(icon),
                        branch: false,
                        note: false,
                    },
                    What::Part {
                        connection: connection.to_owned(),
                        schema: schema.cloned(),
                        table: entry.name.clone(),
                        part,
                        entry: child.clone(),
                    },
                );
            });
        }
    }
}

impl Editor {
    /// The connections the tree shows: this project's, or all.
    fn tree_roots(&self) -> Vec<Connection> {
        let all = self.database.tree.all;
        let mut listed: Vec<(Belongs, &Connection)> = self
            .database
            .connections
            .iter()
            .map(|connection| (self.belongs(connection), connection))
            .filter(|(belongs, _)| all || *belongs != Belongs::Other)
            .collect();
        listed.sort_by_key(|(belongs, _)| *belongs);
        listed.into_iter().map(|(_, c)| c.clone()).collect()
    }

    fn tree_dialect(&self, connection: &str) -> Dialect {
        self.database
            .connections
            .get(connection)
            .map_or(Dialect::Postgres, dialect_of)
    }

    /// The tree's nodes changed: every panel shows them anew.
    pub(crate) fn tree_changed(&mut self) {
        self.database.tree.changed();
    }

    /// Rebuilds the nodes when they changed and hands them to every
    /// window's Database panel.
    pub(crate) fn build_tree(&mut self) {
        if self.database.tree.built == self.database.tree.serial
            && !self.database.tree.whats.is_empty()
        {
            return;
        }
        let roots = self.tree_roots();
        let mut builder = Builder {
            tree: &self.database.tree,
            nodes: Vec::new(),
            whats: BTreeMap::new(),
        };
        for connection in &roots {
            builder.connection(connection);
        }
        let Builder { nodes, whats, .. } = builder;
        self.database.tree.whats = whats;
        self.database.tree.built = self.database.tree.serial;
        for window in self.all_windows_mut() {
            if let Some(panel) = window
                .panels
                .values_mut()
                .find(|panel| panel.kind == PanelKind::Database)
            {
                panel.list.set_nodes(nodes.clone());
            }
        }
    }

    /// The levels some window's tree shows expanded, by connection.
    fn wanted_levels(&self) -> BTreeSet<(String, Level)> {
        let mut wanted = BTreeSet::new();
        for window in self.all_windows() {
            let Some(panel) = window
                .panels
                .values()
                .find(|panel| panel.kind == PanelKind::Database)
            else {
                continue;
            };
            for key in panel.list.expanded() {
                let Some(what) = self.database.tree.whats.get(key) else {
                    continue;
                };
                let Some(connection) = what.connection() else {
                    continue;
                };
                if let Some(level) = what.children(self.tree_dialect(connection)) {
                    wanted.insert((connection.to_owned(), level));
                }
            }
        }
        wanted
    }

    /// Whether some window shows its Database panel.
    fn tree_shown(&self) -> bool {
        self.all_windows().any(|window| {
            window
                .panels
                .values()
                .find(|panel| panel.kind == PanelKind::Database)
                .is_some_and(|panel| {
                    window.docks.side_of(panel.id).is_some_and(|side| {
                        let dock = window.docks.get(side);
                        dock.is_shown() && dock.active() == Some(panel.id)
                    })
                })
        })
    }

    /// Reads what expanded nodes need, drops what no node waits for, and
    /// shows the result.
    pub(crate) fn settle_tree(&mut self) {
        self.build_tree();
        let sessions: BTreeSet<SessionId> = self
            .database
            .sessions
            .iter()
            .map(|session| session.id)
            .collect();
        let tree = &mut self.database.tree;
        tree.sessions.retain(|_, (id, _)| sessions.contains(id));
        let before = tree.reads.len();
        tree.reads
            .retain(|_, pending| sessions.contains(&pending.session()));
        if tree.reads.len() != before {
            tree.changed();
        }
        if self.tree_shown() {
            for connection in self.database.tree.cache.take_stale() {
                self.reload_tree(&connection, None);
            }
        }
        let wanted = self.wanted_levels();
        let tree = &mut self.database.tree;
        let before = (tree.reads.len(), tree.failed.len());
        tree.reads.retain(|_, pending| match pending {
            Pending::Level {
                connection, level, ..
            } => wanted.contains(&(connection.clone(), level.clone())),
            Pending::Definition { .. } => true,
        });
        tree.failed.retain(|at, _| wanted.contains(at));
        if (tree.reads.len(), tree.failed.len()) != before {
            tree.changed();
        }
        for (connection, level) in wanted {
            let tree = &self.database.tree;
            let known = tree.cache.get(&connection, &level).is_some()
                || tree.is_pending(&connection, &level)
                || tree
                    .failed
                    .contains_key(&(connection.clone(), level.clone()));
            if !known {
                self.read_level(&connection, level);
            }
        }
        self.build_tree();
    }

    /// The tree's session of `connection`, opened when there is none.
    pub(crate) fn tree_session(&mut self, connection: &str, now: Instant) -> Option<SessionId> {
        let kept = self
            .database
            .tree
            .sessions
            .get(connection)
            .map(|(id, _)| *id);
        if let Some(id) = kept.filter(|&id| self.database.session(id).is_some()) {
            self.database
                .tree
                .sessions
                .insert(connection.to_owned(), (id, now));
            return Some(id);
        }
        let mut found = self.database.connections.get(connection).cloned()?;
        found.read_only = true;
        let access = Access {
            read_only: true,
            ..Access::default()
        };
        let id = self.open_session_for(&found, None, Purpose::Tree, access);
        self.database
            .tree
            .sessions
            .insert(connection.to_owned(), (id, now));
        Some(id)
    }

    pub(crate) fn next_run(&mut self) -> RunId {
        self.database.next_run += 1;
        RunId(self.database.next_run)
    }

    /// Asks for a level of `connection`; a read of it already sent is
    /// forgotten.
    fn read_level(&mut self, connection: &str, level: Level) {
        let Some(session) = self.tree_session(connection, Instant::now()) else {
            return;
        };
        let run = self.next_run();
        let read = level.read(self.database.tree.system);
        let tree = &mut self.database.tree;
        tree.drop_pending(connection, &level);
        tree.failed.remove(&(connection.to_owned(), level.clone()));
        tree.reads.insert(
            run,
            Pending::Level {
                connection: connection.to_owned(),
                level,
                session,
            },
        );
        tree.changed();
        self.requests
            .push(Request::DatabaseSchema { session, run, read });
    }

    /// Reads again the levels of `connection` under `scope`, all without
    /// one: those shown are asked for, the others forgotten.
    fn reload_tree(&mut self, connection: &str, scope: Option<&Level>) {
        let wanted = self.wanted_levels();
        let tree = &mut self.database.tree;
        tree.failed
            .retain(|(c, level), _| c != connection || scope.is_some_and(|s| !level.is_under(s)));
        let levels = tree.cache.levels_under(connection, scope);
        for level in levels {
            if wanted.contains(&(connection.to_owned(), level.clone())) {
                self.read_level(connection, level);
            } else {
                self.database.tree.cache.remove(connection, &level);
            }
        }
        self.tree_changed();
    }

    /// A helper message of a tree read; false when it is not one.
    pub(crate) fn tree_message(&mut self, message: &FromHelper) -> bool {
        let run = match message {
            FromHelper::Schema { run, .. }
            | FromHelper::Definition { run, .. }
            | FromHelper::Failed {
                of: Of::Run(run), ..
            } => *run,
            _ => return false,
        };
        let Some(pending) = self.database.tree.reads.remove(&run) else {
            return matches!(
                message,
                FromHelper::Schema { .. } | FromHelper::Definition { .. }
            );
        };
        match (pending, message) {
            (
                Pending::Level {
                    connection, level, ..
                },
                FromHelper::Schema { entries, more, .. },
            ) => {
                let listing = Listing {
                    entries: entries.clone(),
                    more: *more,
                };
                self.database.tree.cache.put(&connection, level, listing);
            }
            (
                Pending::Level {
                    connection, level, ..
                },
                FromHelper::Failed { error, .. },
            ) => {
                self.database
                    .tree
                    .failed
                    .insert((connection, level), error_text(error));
            }
            (Pending::Definition { window, title, .. }, FromHelper::Definition { sql, .. }) => {
                self.in_window(window, |editor| editor.show_definition(&title, sql));
            }
            (Pending::Definition { window, title, .. }, FromHelper::Failed { error, .. }) => {
                let text = format!("{title}: {}", error_text(error));
                self.in_window(window, |editor| editor.set_message(text));
            }
            _ => {}
        }
        self.tree_changed();
        self.settle_tree();
        true
    }

    /// The tree's session ended: what it was reading fails with `reason`.
    pub(crate) fn tree_session_ended(&mut self, session: SessionId, reason: &str) {
        let tree = &mut self.database.tree;
        let ended: Vec<RunId> = tree
            .reads
            .iter()
            .filter(|(_, pending)| pending.session() == session)
            .map(|(&run, _)| run)
            .collect();
        for run in ended {
            if let Some(Pending::Level {
                connection, level, ..
            }) = tree.reads.remove(&run)
            {
                tree.failed.insert((connection, level), reason.to_owned());
            }
        }
        tree.sessions.retain(|_, (id, _)| *id != session);
        tree.changed();
        self.completion_session_ended(session);
    }

    /// Every tree read and session is gone, with the helper or the
    /// project.
    pub(crate) fn tree_reset(&mut self) {
        let tree = &mut self.database.tree;
        tree.reads.clear();
        tree.failed.clear();
        tree.sessions.clear();
        tree.cache.forget_all();
        tree.changed();
        self.completion_reset();
    }

    /// The connections changed: what is cached of the gone ones goes.
    pub(crate) fn tree_connections_changed(&mut self) {
        let names: BTreeSet<String> = self
            .database
            .connections
            .iter()
            .map(|connection| connection.name.clone())
            .collect();
        self.database.tree.cache.retain(|name| names.contains(name));
        self.tree_changed();
    }

    /// A statement ran in `session`: one that changes the schema marks
    /// its connection's stale.
    pub(crate) fn tree_statement_ran(&mut self, session: SessionId, sql: &str) {
        let Some(open) = self.database.session(session) else {
            return;
        };
        if open.purpose != Purpose::User || !changes_schema(sql, open.dialect) {
            return;
        }
        if let Some(name) = open.connection_name().map(str::to_owned) {
            self.database.tree.cache.mark_stale(&name);
            self.tree_changed();
            self.reload_completion(&name);
        }
    }

    /// Closes the tree's sessions idle for `TREE_IDLE`; true when one
    /// closed.
    pub(crate) fn close_idle_tree_sessions(&mut self, now: Instant) -> bool {
        let busy: BTreeSet<SessionId> = self
            .database
            .tree
            .reads
            .values()
            .map(Pending::session)
            .chain(self.database.complete.busy())
            .collect();
        let idle: Vec<SessionId> = self
            .database
            .tree
            .sessions
            .values()
            .filter(|(id, used)| !busy.contains(id) && now.duration_since(*used) >= TREE_IDLE)
            .map(|(id, _)| *id)
            .collect();
        for &id in &idle {
            self.database.tree.sessions.retain(|_, (of, _)| *of != id);
            self.database
                .end_session(id, "closed after 10 idle minutes");
            self.requests.push(Request::DatabaseClose { session: id });
        }
        !idle.is_empty()
    }

    /// When the next idle tree session closes.
    pub(crate) fn tree_deadline(&self) -> Option<Instant> {
        self.database
            .tree
            .sessions
            .values()
            .map(|(_, used)| *used + TREE_IDLE)
            .min()
    }

    /// What the focused Database panel's selected row stands for.
    fn selected_what(&self) -> Option<What> {
        let id = self.window.panel_focus?;
        let panel = self.window.panels.get(&id)?;
        if panel.kind != PanelKind::Database {
            return None;
        }
        let key = panel.list.selected_key()?;
        self.database.tree.whats.get(key).cloned()
    }

    /// The connection of the focused Database panel's selected row.
    pub(crate) fn tree_selected_connection(&self) -> Option<String> {
        self.selected_what()?.connection().map(str::to_owned)
    }

    fn tree_refresh(&mut self) {
        let Some(what) = self.selected_what() else {
            self.set_message(NO_TREE);
            return;
        };
        let Some(connection) = what.connection().map(str::to_owned) else {
            return;
        };
        self.reload_completion(&connection);
        let scope = what.scope();
        let scope = match (&what, scope) {
            (What::Schema { schema, .. }, _) => {
                for objects in folders(self.tree_dialect(&connection)) {
                    let level = Level::Objects {
                        schema: Some(schema.clone()),
                        objects: *objects,
                    };
                    self.reload_tree(&connection, Some(&level));
                }
                self.settle_tree();
                return;
            }
            (
                What::Object {
                    schema,
                    entry,
                    objects: Objects::Tables | Objects::Views,
                    ..
                },
                _,
            ) => {
                for part in [Part::Columns, Part::Indexes, Part::Keys, Part::Triggers] {
                    let level = Level::Parts {
                        schema: schema.clone(),
                        table: entry.name.clone(),
                        part,
                    };
                    self.reload_tree(&connection, Some(&level));
                }
                self.settle_tree();
                return;
            }
            (_, scope) => scope,
        };
        self.reload_tree(&connection, scope.as_ref());
        self.settle_tree();
    }

    fn toggle_tree_system(&mut self) {
        let system = !self.database.tree.system;
        self.database.tree.system = system;
        let connections: Vec<String> = self
            .database
            .connections
            .iter()
            .map(|connection| connection.name.clone())
            .collect();
        for connection in connections {
            let levels = self.database.tree.cache.levels_under(&connection, None);
            for level in levels.into_iter().filter(Level::has_system) {
                self.database.tree.cache.remove(&connection, &level);
                self.database.tree.drop_pending(&connection, &level);
            }
        }
        self.tree_changed();
        self.settle_tree();
        self.set_message(if system {
            "system schemas shown"
        } else {
            "system schemas hidden"
        });
    }

    fn toggle_tree_all(&mut self) {
        self.database.tree.all = !self.database.tree.all;
        self.tree_changed();
        self.settle_tree();
        self.set_message(if self.database.tree.all {
            "every connection shown"
        } else {
            "this project's connections shown"
        });
    }

    /// The table or view of the focused Database panel's selected row,
    /// with its connection and schema.
    pub(crate) fn tree_selected_table(&self) -> Option<(String, Option<String>, String)> {
        self.selected_table()
    }

    /// The table or view of the selected row, with its connection and
    /// schema.
    fn selected_table(&self) -> Option<(String, Option<String>, String)> {
        match self.selected_what()? {
            What::Object {
                connection,
                schema,
                objects: Objects::Tables | Objects::Views,
                entry,
            } => Some((connection, schema, entry.name)),
            What::Parts {
                connection,
                schema,
                table,
                ..
            }
            | What::Part {
                connection,
                schema,
                table,
                ..
            } => Some((connection, schema, table)),
            _ => None,
        }
    }

    /// `database_tree_rows`: the table's rows in a grid, read in a
    /// session of the grid's own.
    fn tree_rows(&mut self) {
        let Some((connection, schema, table)) = self.selected_table() else {
            self.set_message("select a table or view");
            return;
        };
        let Some(mut found) = self.database.connections.get(&connection).cloned() else {
            return;
        };
        found.read_only = true;
        let dialect = dialect_of(&found);
        let sql = format!(
            "SELECT * FROM {}",
            qualified(schema.as_deref(), &table, dialect)
        );
        let access = Access {
            read_only: true,
            ..Access::default()
        };
        let session = self.open_session_for(&found, None, Purpose::Rows, access);
        self.leave_panel();
        self.run_in_session(session, sql, RunKind::Statement);
    }

    /// A run of a rows session ended without a grid, or its grid closed:
    /// the session closes.
    pub(crate) fn close_rows_session(&mut self, session: SessionId) {
        if self
            .database
            .session(session)
            .is_some_and(|open| open.purpose == Purpose::Rows)
        {
            self.database.end_session(session, "the grid was closed");
            self.requests.push(Request::DatabaseClose { session });
        }
    }

    fn tree_console(&mut self) {
        let Some(connection) = self.tree_selected_connection() else {
            self.set_message(NO_TREE);
            return;
        };
        self.leave_panel();
        self.open_console(&connection);
    }

    fn tree_copy_name(&mut self) {
        let Some(what) = self.selected_what() else {
            self.set_message(NO_TREE);
            return;
        };
        let Some(connection) = what.connection().map(str::to_owned) else {
            return;
        };
        let dialect = self.tree_dialect(&connection);
        let name = match &what {
            What::Connection(name) => name.clone(),
            What::Schema { schema, .. } => quoted_name(schema, dialect),
            What::Object { schema, entry, .. } => {
                qualified(schema.as_deref(), &entry.name, dialect)
            }
            What::Parts { schema, table, .. } => qualified(schema.as_deref(), table, dialect),
            What::Part { entry, .. } => quoted_name(&entry.name, dialect),
            What::Folder { .. } | What::Note(_) => {
                self.set_message("select an object");
                return;
            }
        };
        self.write_register(crate::register::CLIPBOARD, vec![Rope::from(name.as_str())]);
        self.set_message(format!("copied {name}"));
    }

    fn tree_ddl(&mut self) {
        let Some(what) = self.selected_what() else {
            self.set_message(NO_TREE);
            return;
        };
        let (connection, schema, object, title) = match what {
            What::Object {
                connection,
                schema,
                entry,
                objects,
            } => {
                let object = match (objects, &entry.kind) {
                    (_, EntryKind::Routine { id, .. }) => Definable::Routine {
                        name: entry.name.clone(),
                        id: id.clone(),
                    },
                    (Objects::Views, _) => Definable::View(entry.name.clone()),
                    _ => Definable::Table(entry.name.clone()),
                };
                (connection, schema, object, entry.name)
            }
            What::Part {
                connection,
                schema,
                table,
                part: Part::Indexes,
                entry,
            } => (
                connection,
                schema,
                Definable::Index {
                    table,
                    name: entry.name.clone(),
                },
                entry.name,
            ),
            What::Part {
                connection,
                schema,
                table,
                part: Part::Triggers,
                entry,
            } => (
                connection,
                schema,
                Definable::Trigger {
                    table,
                    name: entry.name.clone(),
                },
                entry.name,
            ),
            What::Parts {
                connection,
                schema,
                table,
                ..
            }
            | What::Part {
                connection,
                schema,
                table,
                ..
            } => {
                let object = Definable::Table(table.clone());
                (connection, schema, object, table)
            }
            _ => {
                self.set_message("select a table, view, routine, index or trigger");
                return;
            }
        };
        let Some(session) = self.tree_session(&connection, Instant::now()) else {
            return;
        };
        let run = self.next_run();
        self.database.tree.reads.insert(
            run,
            Pending::Definition {
                window: self.window.id,
                title: format!("{connection}: {title}"),
                session,
            },
        );
        self.requests.push(Request::DatabaseSchema {
            session,
            run,
            read: querion_db_protocol::SchemaRead::Definition { schema, object },
        });
    }

    /// Opens `sql` in a read-only SQL document named after `title`.
    fn show_definition(&mut self, title: &str, sql: &str) {
        self.leave_panel();
        let document = self.open_document(Rope::from(sql), None);
        let language = self
            .languages
            .iter()
            .find(|language| language.name == "sql")
            .cloned();
        if let Some(doc) = self.documents.get_mut(&document) {
            doc.read_only = Some(ReadOnly::Generated);
            doc.generated = Some(format!("definition: {title}"));
            if let Some(language) = language {
                doc.set_grammar(Grammar::from_name(&language.grammar));
                doc.language = Some(language.name);
            }
        }
        if let Err(err) = self.show_document(document) {
            self.set_message(err.to_string());
        }
    }
}

#[allow(clippy::unnecessary_wraps)]
fn database_tree(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    let editor = ctx.editor_mut();
    editor.open_panel(PanelKind::Database);
    editor.settle_tree();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_tree_rows(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().tree_rows();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_tree_console(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().tree_console();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_tree_copy_name(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().tree_copy_name();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_tree_ddl(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().tree_ddl();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_tree_refresh(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().tree_refresh();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_tree_system(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().toggle_tree_system();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn database_tree_all(ctx: &mut Context<'_>) -> Result<(), EditorError> {
    ctx.editor_mut().toggle_tree_all();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_quoted_where_their_database_needs_it() {
        assert_eq!(quoted_name("users", Dialect::Postgres), "users");
        assert_eq!(quoted_name("Users", Dialect::Postgres), "\"Users\"");
        assert_eq!(quoted_name("Users", Dialect::Mysql), "Users");
        assert_eq!(quoted_name("a`b", Dialect::Mysql), "`a``b`");
        assert_eq!(quoted_name("a \"b\"", Dialect::Sqlite), "\"a \"\"b\"\"\"");
        assert_eq!(quoted_name("1st", Dialect::Sqlite), "\"1st\"");
        assert_eq!(
            qualified(Some("Odd S"), "t", Dialect::Postgres),
            "\"Odd S\".t"
        );
    }

    #[test]
    fn a_column_shows_its_type_null_default_and_keys() {
        let info = ColumnInfo {
            type_name: "integer".to_owned(),
            not_null: true,
            default: Some("0".to_owned()),
            generated: false,
            primary: true,
            foreign: true,
        };
        assert_eq!(column_detail(&info), "integer not null = 0");
        assert_eq!(key_marks(&info), "PK FK");
        let generated = ColumnInfo {
            default: Some("a * 2".to_owned()),
            generated: true,
            not_null: false,
            ..info
        };
        assert_eq!(column_detail(&generated), "integer as a * 2");
    }
}
