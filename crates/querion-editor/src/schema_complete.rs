//! Completion from a connection's schema: the tables, columns, functions
//! and keywords its catalog reads gave, offered by the place in the
//! statement under the cursor. The menu takes what is known at once and
//! is filled again as more is read.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher};
use querion_core::RopeSlice;
use querion_db_protocol::{
    Catalog, CatalogColumn, CatalogTable, FromHelper, Names, Of, RunId, SchemaRead, SessionId,
};
use querion_sql::{Context, Dialect, Output, Place, Relation, Source as Read, context, quote_name};

use crate::completion::{CompletionItem, Source, haystack};
use crate::database::dialect_of;
use crate::document::DocumentId;
use crate::editor::Editor;
use crate::popup::Doc;
use crate::request::Request;

/// Items of the database a menu holds at most.
pub const DATABASE_ITEMS: usize = 200;
/// Bytes of a document read for the statement under the cursor at
/// most; a larger one is read this far around it.
const WHOLE: usize = 1024 * 1024;
const AROUND: usize = 256 * 1024;

const FUNCTION: u32 = 3;
const FIELD: u32 = 5;
const CLASS: u32 = 7;
const MODULE: u32 = 9;
const KEYWORD: u32 = 14;
const SNIPPET: u32 = 15;

/// Columns of queries further out than this share its tier.
const OUTER_TIER: u8 = 50;
const SCHEMA_TIER: u8 = 1;
const FUNCTION_TIER: u8 = 60;
const KEYWORD_TIER: u8 = 61;

/// A read completion wants: the tables of a schema, only `table` with one.
pub type Ask = (Option<String>, Option<String>);

/// The tables of one schema that were read.
#[derive(Debug, Clone, Default)]
struct Tables {
    list: Vec<CatalogTable>,
    /// Each table's place in `list` by its folded name.
    by_name: HashMap<String, usize>,
    /// Read whole, not table by table.
    whole: bool,
    truncated: bool,
}

/// What completion knows of one connection's schema.
#[derive(Debug, Clone)]
pub struct Catalogs {
    dialect: Dialect,
    names: Option<Names>,
    reserved: HashSet<String>,
    /// By folded schema; SQLite's under `None`.
    schemas: BTreeMap<Option<String>, Tables>,
    /// The reads asked for, so each is asked once.
    pub(crate) asked: BTreeSet<Ask>,
    tables: Arc<[CompletionItem]>,
    schema_items: Arc<[CompletionItem]>,
    functions: Arc<[CompletionItem]>,
    keywords: Arc<[CompletionItem]>,
}

/// The items a menu picks from: those made for it, and lists kept with
/// the cache.
#[derive(Debug, Clone, Default)]
pub struct Pool {
    own: Vec<CompletionItem>,
    shared: Vec<Arc<[CompletionItem]>>,
}

fn doc(comment: Option<&String>) -> Option<Doc> {
    comment.filter(|text| !text.is_empty()).map(|text| Doc {
        markdown: false,
        text: text.clone(),
    })
}

fn item(label: String, kind: u32, tier: u8) -> CompletionItem {
    CompletionItem {
        source: Source::Database,
        label,
        kind: Some(kind),
        tier,
        ..CompletionItem::default()
    }
}

/// A column of a source, with where it is from.
#[derive(Debug, Clone)]
struct Column<'a> {
    name: &'a str,
    type_name: &'a str,
    comment: Option<&'a String>,
}

impl<'a> From<&'a CatalogColumn> for Column<'a> {
    fn from(column: &'a CatalogColumn) -> Self {
        Self {
            name: &column.name,
            type_name: &column.type_name,
            comment: column.comment.as_ref(),
        }
    }
}

impl Catalogs {
    #[must_use]
    pub fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            names: None,
            reserved: HashSet::new(),
            schemas: BTreeMap::new(),
            asked: BTreeSet::new(),
            tables: Arc::new([]),
            schema_items: Arc::new([]),
            functions: Arc::new([]),
            keywords: Arc::new([]),
        }
    }

    #[must_use]
    pub const fn dialect(&self) -> Dialect {
        self.dialect
    }

    #[must_use]
    pub const fn has_names(&self) -> bool {
        self.names.is_some()
    }

    /// A name as the cache keys it: as it is on PostgreSQL, else in
    /// lower case.
    fn fold(&self, name: &str) -> String {
        match self.dialect {
            Dialect::Postgres => name.to_owned(),
            Dialect::Mysql | Dialect::Sqlite => name.to_lowercase(),
        }
    }

    fn schema_key(&self, schema: Option<&str>) -> Option<String> {
        match self.dialect {
            Dialect::Sqlite => None,
            Dialect::Postgres | Dialect::Mysql => schema.map(|schema| self.fold(schema)),
        }
    }

    /// The schemas unqualified names are looked up in, in order.
    #[must_use]
    pub fn search_path(&self) -> Vec<Option<String>> {
        match (self.dialect, &self.names) {
            (Dialect::Sqlite, _) => vec![None],
            (_, Some(names)) => names.search_path.iter().cloned().map(Some).collect(),
            (_, None) => Vec::new(),
        }
    }

    fn quote(&self, name: &str) -> String {
        quote_name(
            name,
            self.dialect,
            self.reserved.contains(&name.to_lowercase()),
        )
    }

    pub fn set_names(&mut self, names: Names) {
        self.reserved = names
            .keywords
            .iter()
            .filter(|keyword| keyword.reserved)
            .map(|keyword| keyword.word.to_lowercase())
            .collect();
        let functions: Vec<CompletionItem> = names
            .functions
            .iter()
            .map(|function| {
                let mut found = item(function.name.clone(), FUNCTION, FUNCTION_TIER);
                if !function.arguments.is_empty() || !function.result.is_empty() {
                    found.label_detail = Some(format!("({})", function.arguments));
                }
                found.label_description =
                    Some(function.result.clone()).filter(|result| !result.is_empty());
                found.documentation = doc(function.comment.as_ref());
                found.insert_text = Some(format!(
                    "{}($0)",
                    quote_name(&function.name, self.dialect, false)
                ));
                found.snippet = true;
                found
            })
            .collect();
        let mut words: Vec<String> = names
            .keywords
            .iter()
            .map(|keyword| keyword.word.to_uppercase())
            .collect();
        words.sort();
        words.dedup();
        let keywords: Vec<CompletionItem> = words
            .into_iter()
            .map(|word| item(word, KEYWORD, KEYWORD_TIER))
            .collect();
        let schemas: Vec<CompletionItem> = names
            .schemas
            .iter()
            .map(|schema| {
                let mut found = item(schema.clone(), MODULE, SCHEMA_TIER);
                found.detail = Some("schema".to_owned());
                found.insert_text = Some(self.quote(schema));
                found
            })
            .collect();
        self.functions = functions.into();
        self.keywords = keywords.into();
        self.schema_items = schemas.into();
        self.names = Some(names);
        self.list_tables();
    }

    /// What a catalog read of `schema`, or of its `table`, found.
    pub fn put(&mut self, schema: Option<&str>, table: Option<&str>, catalog: Catalog) {
        let key = self.schema_key(schema);
        let folded: Vec<String> = catalog
            .tables
            .iter()
            .map(|table| self.fold(&table.name))
            .collect();
        let dialect = self.dialect;
        let tables = self.schemas.entry(key).or_default();
        if table.is_none() {
            tables.list = catalog.tables;
            tables.whole = true;
            tables.truncated = catalog.truncated;
        } else {
            for (found, name) in catalog.tables.into_iter().zip(&folded) {
                match tables.by_name.get(name) {
                    Some(&at) => tables.list[at] = found,
                    None => tables.list.push(found),
                }
            }
        }
        let fold = |name: &str| match dialect {
            Dialect::Postgres => name.to_owned(),
            Dialect::Mysql | Dialect::Sqlite => name.to_lowercase(),
        };
        tables.by_name = tables
            .list
            .iter()
            .enumerate()
            .map(|(at, table)| (fold(&table.name), at))
            .collect();
        self.list_tables();
    }

    /// The tables of every schema read, those of the search path
    /// unqualified unless one before holds the same name.
    fn list_tables(&mut self) {
        let path: Vec<Option<String>> = self
            .search_path()
            .iter()
            .map(|schema| self.schema_key(schema.as_deref()))
            .collect();
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        let mut order: Vec<&Option<String>> = path.iter().collect();
        order.extend(self.schemas.keys().filter(|key| !path.contains(key)));
        for key in order {
            let Some(tables) = self.schemas.get(key) else {
                continue;
            };
            let in_path = path.contains(key);
            let schema = self.schema_name(key.as_deref());
            for table in &tables.list {
                let mut found = item(table.name.clone(), CLASS, 0);
                let quoted = self.quote(&table.name);
                let plain = in_path && seen.insert(self.fold(&table.name));
                found.insert_text = Some(match (&schema, plain) {
                    (Some(schema), false) => format!("{}.{quoted}", self.quote(schema)),
                    _ => quoted,
                });
                found.detail = schema
                    .clone()
                    .or_else(|| table.view.then(|| "view".to_owned()));
                if table.view && schema.is_some() {
                    found.label_description = Some("view".to_owned());
                }
                found.documentation = doc(table.comment.as_ref());
                items.push(found);
            }
        }
        self.tables = items.into();
    }

    /// The schema's name as the engine spells it.
    fn schema_name(&self, key: Option<&str>) -> Option<String> {
        let key = key?;
        let names = self.names.as_ref();
        let spelled = names.and_then(|names| {
            names
                .search_path
                .iter()
                .chain(&names.schemas)
                .find(|schema| self.fold(schema) == key)
        });
        Some(spelled.cloned().unwrap_or_else(|| key.to_owned()))
    }

    /// The table `parts` name, with reads to ask for when it may be one
    /// not read yet.
    fn find_table(&self, parts: &[String], asks: &mut Vec<Ask>) -> Option<&CatalogTable> {
        let (schema, name) = match parts {
            [] => return None,
            [name] => (None, name),
            [.., schema, name] => (Some(schema.as_str()), name),
        };
        let folded = self.fold(name);
        let schema = schema.filter(|_| self.dialect != Dialect::Sqlite);
        if let Some(schema) = schema {
            let tables = self.schemas.get(&self.schema_key(Some(schema)));
            if let Some(found) = tables.and_then(|t| t.by_name.get(&folded).map(|&at| &t.list[at]))
            {
                return Some(found);
            }
            if tables.is_none_or(|t| !t.whole || t.truncated) {
                asks.push((Some(schema.to_owned()), Some(name.clone())));
            }
            return None;
        }
        let path = self.search_path();
        for schema in &path {
            if let Some(found) = self
                .schemas
                .get(&self.schema_key(schema.as_deref()))
                .and_then(|t| t.by_name.get(&folded).map(|&at| &t.list[at]))
            {
                return Some(found);
            }
        }
        for schema in path {
            if let Some(tables) = self.schemas.get(&self.schema_key(schema.as_deref()))
                && (!tables.whole || tables.truncated)
            {
                asks.push((schema, Some(name.clone())));
            }
        }
        None
    }

    /// The columns a source gives.
    fn columns<'a>(&'a self, source: &'a Read, asks: &mut Vec<Ask>) -> Vec<Column<'a>> {
        match &source.relation {
            Relation::Table(parts) => self
                .find_table(parts, asks)
                .map_or_default(|table| table.columns.iter().map(Column::from).collect()),
            Relation::Derived {
                columns, sources, ..
            } => {
                let mut found = Vec::new();
                for output in columns {
                    match output {
                        Output::Name(name) => {
                            let typed = sources
                                .iter()
                                .flat_map(|inner| self.columns(inner, &mut Vec::new()))
                                .find(|column| self.fold(column.name) == self.fold(name));
                            found.push(Column {
                                name,
                                type_name: typed.as_ref().map_or("", |column| column.type_name),
                                comment: typed.and_then(|column| column.comment),
                            });
                        }
                        Output::All(None) => {
                            for inner in sources {
                                found.extend(self.columns(inner, asks));
                            }
                        }
                        Output::All(Some(qualifier)) => {
                            let named = sources.iter().find(|inner| {
                                inner
                                    .name()
                                    .is_some_and(|name| self.fold(name) == self.fold(qualifier))
                            });
                            if let Some(inner) = named {
                                found.extend(self.columns(inner, asks));
                            }
                        }
                    }
                }
                found
            }
        }
    }

    fn column_item(
        &self,
        column: &Column<'_>,
        qualifier: Option<&str>,
        tier: u8,
    ) -> CompletionItem {
        let quoted = self.quote(column.name);
        let (label, insert) = match qualifier {
            Some(qualifier) => (
                format!("{qualifier}.{}", column.name),
                format!("{}.{quoted}", self.quote(qualifier)),
            ),
            None => (column.name.to_owned(), quoted),
        };
        let mut found = item(label, FIELD, tier);
        found.insert_text = Some(insert);
        found.detail = Some(column.type_name.to_owned()).filter(|detail| !detail.is_empty());
        found.documentation = doc(column.comment);
        found
    }

    /// The tables of `schema`, inserted without it.
    fn schema_tables(&self, schema: &str, pool: &mut Pool, asks: &mut Vec<Ask>) {
        let key = self.schema_key(Some(schema));
        match self.schemas.get(&key) {
            Some(tables) => pool.own.extend(tables.list.iter().map(|table| {
                let mut found = item(table.name.clone(), CLASS, 0);
                found.insert_text = Some(self.quote(&table.name));
                found.detail = table.view.then(|| "view".to_owned());
                found.documentation = doc(table.comment.as_ref());
                found
            })),
            None => asks.push((Some(schema.to_owned()), None)),
        }
    }

    /// The condition joining `joined` to one table before it, when one
    /// foreign key alone fits.
    fn join_item(
        &self,
        sources: &[Read],
        joined: usize,
        asks: &mut Vec<Ask>,
    ) -> Option<CompletionItem> {
        let table_of = |source: &Read, asks: &mut Vec<Ask>| match &source.relation {
            Relation::Table(parts) => self.find_table(parts, asks),
            Relation::Derived { .. } => None,
        };
        let right = sources.get(joined)?;
        let right_table = table_of(right, asks)?;
        let mut found = Vec::new();
        for left in sources[..joined].iter().filter(|source| source.depth == 0) {
            let Some(left_table) = table_of(left, asks) else {
                continue;
            };
            for (from, from_table, to, to_table) in [
                (right, right_table, left, left_table),
                (left, left_table, right, right_table),
            ] {
                for key in &from_table.foreign {
                    let same_schema = key.schema.as_deref().is_none_or(|schema| {
                        Some(self.fold(schema))
                            == self.table_schema(to_table).map(|s| self.fold(&s))
                            || self.dialect == Dialect::Sqlite
                    });
                    if self.fold(&key.table) != self.fold(&to_table.name) || !same_schema {
                        continue;
                    }
                    let references = if key.references.is_empty() {
                        to_table
                            .columns
                            .iter()
                            .filter(|column| column.primary)
                            .map(|column| column.name.clone())
                            .collect()
                    } else {
                        key.references.clone()
                    };
                    if references.len() != key.columns.len() {
                        continue;
                    }
                    found.push((from, &key.columns, to, references));
                }
            }
        }
        let [(from, columns, to, references)] = found.as_slice() else {
            return None;
        };
        let name = |source: &Read| source.name().map(|name| self.quote(name));
        let (from, to) = (name(from)?, name(to)?);
        let text = columns
            .iter()
            .zip(references)
            .map(|(column, reference)| {
                format!(
                    "{from}.{} = {to}.{}",
                    self.quote(column),
                    self.quote(reference)
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        let mut join = item(text, SNIPPET, 0);
        join.detail = Some("foreign key".to_owned());
        join.preselect = true;
        Some(join)
    }

    /// The schema `table` is in, among those read.
    fn table_schema(&self, table: &CatalogTable) -> Option<String> {
        self.schemas
            .iter()
            .find(|(_, tables)| tables.list.iter().any(|t| std::ptr::eq(t, table)))
            .and_then(|(key, _)| self.schema_name(key.as_deref()))
    }

    /// The items for a cursor at byte `at` of `sql`, with the reads that
    /// may give more.
    #[must_use]
    pub fn pool(&self, sql: &str, at: usize) -> (Pool, Vec<Ask>) {
        let context = context(sql, self.dialect, at);
        self.pool_of(&context)
    }

    fn pool_of(&self, context: &Context) -> (Pool, Vec<Ask>) {
        let mut pool = Pool::default();
        let mut asks = Vec::new();
        let sources = &context.sources;
        match &context.place {
            Place::Nothing => {}
            Place::Keyword => pool.shared.push(self.keywords.clone()),
            Place::Table => {
                pool.own.extend(context.ctes.iter().map(|cte| {
                    let mut found = item(cte.clone(), CLASS, 0);
                    found.insert_text = Some(self.quote(cte));
                    found.detail = Some("cte".to_owned());
                    found
                }));
                pool.shared.push(self.tables.clone());
                pool.shared.push(self.schema_items.clone());
            }
            Place::Member {
                qualifier,
                table: true,
            } => {
                if let Some(schema) = qualifier.last() {
                    self.schema_tables(schema, &mut pool, &mut asks);
                }
            }
            Place::Member {
                qualifier,
                table: false,
            } => {
                let source = match qualifier.as_slice() {
                    [name] => sources.iter().find(|source| {
                        source
                            .name()
                            .is_some_and(|own| self.fold(own) == self.fold(name))
                    }),
                    _ => None,
                };
                match (source, qualifier.as_slice()) {
                    (Some(source), _) => {
                        let columns = self.columns(source, &mut asks);
                        pool.own.extend(
                            columns
                                .iter()
                                .map(|column| self.column_item(column, None, 0)),
                        );
                    }
                    (None, [schema]) => self.schema_tables(schema, &mut pool, &mut asks),
                    (None, parts) => {
                        if let Some(table) = self.find_table(parts, &mut asks) {
                            pool.own.extend(
                                table
                                    .columns
                                    .iter()
                                    .map(|column| self.column_item(&column.into(), None, 0)),
                            );
                        }
                    }
                }
            }
            Place::Expression { join } => {
                if let Some(joined) = join
                    && let Some(item) = self.join_item(sources, *joined, &mut asks)
                {
                    pool.own.push(item);
                }
                self.expression_columns(sources, &mut pool, &mut asks);
                pool.shared.push(self.functions.clone());
                pool.shared.push(self.keywords.clone());
            }
            Place::Columns { table, listed } => {
                if let Some(source) = sources.get(*table) {
                    let columns = self.columns(source, &mut asks);
                    pool.own.extend(
                        columns
                            .iter()
                            .filter(|column| {
                                !listed
                                    .iter()
                                    .any(|name| self.fold(name) == self.fold(column.name))
                            })
                            .map(|column| self.column_item(column, None, 0)),
                    );
                }
            }
        }
        (pool, asks)
    }

    /// The columns of every source, those of the innermost query first;
    /// a name more than one source gives is qualified.
    fn expression_columns(&self, sources: &[Read], pool: &mut Pool, asks: &mut Vec<Ask>) {
        let listed: Vec<(&Read, Vec<Column<'_>>)> = sources
            .iter()
            .map(|source| (source, self.columns(source, asks)))
            .collect();
        let mut seen: HashMap<String, (usize, usize)> = HashMap::new();
        for (source, columns) in &listed {
            for column in columns {
                let entry = seen
                    .entry(self.fold(column.name))
                    .or_insert((source.depth, 0));
                if entry.0 == source.depth {
                    entry.1 += 1;
                }
            }
        }
        for (source, columns) in &listed {
            let tier = u8::try_from(source.depth)
                .unwrap_or(OUTER_TIER)
                .min(OUTER_TIER);
            for column in columns {
                let (depth, count) = seen.get(&self.fold(column.name)).copied().unwrap_or((0, 1));
                let ambiguous = depth < source.depth || count > 1;
                let qualifier = source.name().filter(|_| ambiguous);
                pool.own.push(self.column_item(column, qualifier, tier));
            }
        }
    }
}

impl Pool {
    /// Whether it has nothing to offer.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.own.is_empty() && self.shared.iter().all(|list| list.is_empty())
    }

    /// The best `limit` items for `query`, by tier then score then order,
    /// and whether every match was kept. Keywords are spelled in the case
    /// the query is typed in.
    #[must_use]
    pub fn pick(&self, query: &str, limit: usize) -> (Vec<CompletionItem>, bool) {
        let pattern = Pattern::new(
            query,
            CaseMatching::Smart,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut buf = Vec::new();
        let mut scored: Vec<(u8, Reverse<u32>, usize, &CompletionItem)> = Vec::new();
        let lists = std::iter::once(self.own.as_slice()).chain(self.shared.iter().map(|l| &**l));
        for (order, item) in lists.flatten().enumerate() {
            let score = if query.is_empty() {
                0
            } else {
                let label = item.filter_text.as_deref().unwrap_or(&item.label);
                match pattern.score(haystack(label, &mut buf), &mut matcher) {
                    Some(score) => score,
                    None => continue,
                }
            };
            scored.push((item.tier, Reverse(score), order, item));
        }
        let full = scored.len() <= limit;
        let key = |entry: &(u8, Reverse<u32>, usize, &CompletionItem)| (entry.0, entry.1, entry.2);
        if !full && limit > 0 {
            scored.select_nth_unstable_by_key(limit - 1, key);
        }
        scored.truncate(limit);
        scored.sort_unstable_by_key(key);
        let lower = query.chars().any(char::is_lowercase) && !query.chars().any(char::is_uppercase);
        let items = scored
            .into_iter()
            .map(|(_, _, _, item)| {
                let mut item = item.clone();
                if item.kind == Some(KEYWORD) && lower {
                    item.insert_text = Some(item.label.to_lowercase());
                }
                item
            })
            .collect();
        (items, full)
    }
}

/// A read for completion.
#[derive(Debug, Clone)]
enum Asked {
    Names,
    Catalog(Ask),
}

#[derive(Debug, Clone)]
struct Reading {
    connection: String,
    session: SessionId,
    asked: Asked,
}

/// The reads completion waits for.
#[derive(Debug, Clone, Default)]
pub(crate) struct CompleteState {
    reads: BTreeMap<RunId, Reading>,
}

impl CompleteState {
    /// The sessions a read is waited for in.
    pub(crate) fn busy(&self) -> impl Iterator<Item = SessionId> + '_ {
        self.reads.values().map(|reading| reading.session)
    }

    fn reading(&self, connection: &str) -> bool {
        self.reads
            .values()
            .any(|reading| reading.connection == connection)
    }
}

/// The text a statement is looked for in, and the cursor's byte in it.
fn around(text: RopeSlice<'_>, pos: usize) -> (String, usize) {
    let byte = text.char_to_byte(pos);
    if text.len_bytes() <= WHOLE {
        return (text.to_string(), byte);
    }
    let from = text.byte_to_line(byte.saturating_sub(AROUND));
    let to = text.byte_to_line((byte + AROUND).min(text.len_bytes()));
    let start = text.line_to_byte(from);
    let end = text.line_to_byte((to + 1).min(text.len_lines()));
    (text.byte_slice(start..end).to_string(), byte - start)
}

impl Editor {
    /// The connection the document is bound to.
    pub(crate) fn bound_connection(&mut self, document: DocumentId) -> Option<String> {
        self.binding_of(document)
            .map(|binding| binding.connection.name.clone())
    }

    /// Starts reading what completion needs of `connection`, unless it
    /// is known or being read.
    pub(crate) fn load_completion(&mut self, connection: &str) {
        if self.database.tree.cache.completion(connection).is_some() {
            return;
        }
        let Some(found) = self.database.connections.get(connection) else {
            return;
        };
        let catalogs = Catalogs::new(dialect_of(found));
        self.database
            .tree
            .cache
            .set_completion(connection, catalogs);
        self.read_for_completion(connection, Asked::Names);
    }

    fn read_for_completion(&mut self, connection: &str, asked: Asked) {
        let Some(session) = self.tree_session(connection, Instant::now()) else {
            return;
        };
        let run = self.next_run();
        let read = match &asked {
            Asked::Names => SchemaRead::Names,
            Asked::Catalog((schema, table)) => SchemaRead::Catalog {
                schema: schema.clone(),
                table: table.clone(),
            },
        };
        self.database.complete.reads.insert(
            run,
            Reading {
                connection: connection.to_owned(),
                session,
                asked,
            },
        );
        self.requests
            .push(Request::DatabaseSchema { session, run, read });
    }

    /// Asks for each of `asks` not asked before.
    fn ask_catalogs(&mut self, connection: &str, asks: Vec<Ask>) {
        for ask in asks {
            let Some(known) = self.database.tree.cache.completion_mut(connection) else {
                return;
            };
            if known.asked.insert(ask.clone()) {
                self.read_for_completion(connection, Asked::Catalog(ask));
            }
        }
    }

    /// Takes the answer of a completion read; any other message is given
    /// back.
    pub(crate) fn completion_message(&mut self, message: FromHelper) -> Option<FromHelper> {
        let run = match &message {
            FromHelper::Names { run, .. }
            | FromHelper::Catalog { run, .. }
            | FromHelper::Failed {
                of: Of::Run(run), ..
            } => *run,
            _ => return Some(message),
        };
        let Some(reading) = self.database.complete.reads.remove(&run) else {
            return match message {
                FromHelper::Names { .. } | FromHelper::Catalog { .. } => None,
                other => Some(other),
            };
        };
        let connection = reading.connection;
        let known = self.database.tree.cache.completion_mut(&connection)?;
        match (reading.asked, message) {
            (Asked::Names, FromHelper::Names { names, .. }) => {
                known.set_names(names);
                let asks = known
                    .search_path()
                    .into_iter()
                    .map(|schema| (schema, None))
                    .collect();
                self.ask_catalogs(&connection, asks);
            }
            (Asked::Names, _) => known.set_names(Names::default()),
            (Asked::Catalog((schema, table)), FromHelper::Catalog { catalog, .. }) => {
                known.put(schema.as_deref(), table.as_deref(), catalog);
            }
            (Asked::Catalog(_), _) => {}
        }
        self.database_answered(&connection);
        None
    }

    /// Forgets what completion read of `connection` and reads it again
    /// when a document is bound to it; reads under way are cancelled.
    pub(crate) fn reload_completion(&mut self, connection: &str) {
        if !self.database.tree.cache.forget_completion(connection) {
            return;
        }
        self.cancel_completion_reads(connection);
        let bound = self
            .database
            .console
            .bindings
            .values()
            .any(|binding| binding.connection.name == connection);
        if bound {
            self.load_completion(connection);
        }
    }

    fn cancel_completion_reads(&mut self, connection: &str) {
        let runs: Vec<RunId> = self
            .database
            .complete
            .reads
            .iter()
            .filter(|(_, reading)| reading.connection == connection)
            .map(|(&run, _)| run)
            .collect();
        for run in runs {
            self.database.complete.reads.remove(&run);
            self.requests.push(Request::DatabaseCancel { run });
        }
    }

    /// The tree's session ended: what completion was reading in it is
    /// read again when next wanted.
    pub(crate) fn completion_session_ended(&mut self, session: SessionId) {
        let ended: Vec<RunId> = self
            .database
            .complete
            .reads
            .iter()
            .filter(|(_, reading)| reading.session == session)
            .map(|(&run, _)| run)
            .collect();
        for run in ended {
            let Some(reading) = self.database.complete.reads.remove(&run) else {
                continue;
            };
            match reading.asked {
                Asked::Names => {
                    self.database
                        .tree
                        .cache
                        .forget_completion(&reading.connection);
                }
                Asked::Catalog(ask) => {
                    if let Some(known) =
                        self.database.tree.cache.completion_mut(&reading.connection)
                    {
                        known.asked.remove(&ask);
                    }
                }
            }
        }
    }

    /// The bound document closed: reads no other bound document wants
    /// are cancelled.
    pub(crate) fn completion_document_closed(&mut self, connection: &str) {
        let wanted = self
            .database
            .console
            .bindings
            .values()
            .any(|binding| binding.connection.name == connection);
        if !wanted {
            self.cancel_completion_reads(connection);
            if self
                .database
                .tree
                .cache
                .completion(connection)
                .is_some_and(|known| !known.has_names())
            {
                self.database.tree.cache.forget_completion(connection);
            }
        }
    }

    /// Every completion read is gone, with the helper or the project.
    pub(crate) fn completion_reset(&mut self) {
        self.database.complete.reads.clear();
    }

    /// The database's items at the primary cursor of the focused
    /// document; `None` when it is bound to no connection. The second is
    /// true while reads that may add items are under way.
    pub(crate) fn database_pool(&mut self) -> Option<(Pool, bool)> {
        let document = self.focused_view().document();
        let connection = self.bound_connection(document)?;
        self.load_completion(&connection);
        let pos = self.primary_cursor();
        let (sql, at) = around(self.focused_document().text().slice(..), pos);
        let known = self.database.tree.cache.completion(&connection)?;
        let (pool, asks) = known.pool(&sql, at);
        self.ask_catalogs(&connection, asks);
        let loading = self.database.complete.reading(&connection);
        Some((pool, loading))
    }
}
