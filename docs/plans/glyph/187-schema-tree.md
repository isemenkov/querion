# Change 187 Implementation Plan — Schema tree (S56)

A `Database` panel in a dock: connections, schemas, tables, views,
columns, indexes and keys, read as they are opened, with a table's rows
one key away. The schema it reads is the cache completion uses later
(change [189](189-schema-completion.md)).

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [080](080-panels.md) (docks and panels),
[182](182-database-postgres.md), [183](183-database-mysql.md),
[184](184-result-grid.md) and [186](186-sql-console.md).

## Scope recap

In scope:

- **Panel** `PanelKind::Database`, in the left dock by default
  (`[panels] database = "left"` in `config.toml`). Its
  roots are the connections [196](196-project-connections.md) offers in
  this project; `database_tree_all` toggles all of them. With none: `No
  connections; database_add adds one`.
- **Tree**, any depth: connection → schema (database on MySQL, none on
  SQLite) → `tables`, `views`, `routines` → table → columns, indexes,
  keys, triggers. A column shows its type, `not null`, its default and
  key marks; a foreign key the table it points to; a view its kind.
  System schemas are left out unless `database_tree_system` toggles
  them.
- **Lazy loading**: opening a node asks `Schema { session, path }`, the
  node showing `loading…`; an answer for a node closed or refreshed
  since is dropped. A level lists at most 5 000 entries, then `and <n>
  more`. A failed read shows its error as the node's only row.
- **Own session**: the tree uses a read-only session of its own per
  connection, opened on expanding one, closed after 10 idle minutes, so
  it never waits on or joins a console's transaction.
- **Keys of the list**: the `[panel]` layer's motions, folds and filter.
  The filter matches loaded nodes, their parents shown as context.
  Every action is a command: `database_tree` (open or focus the
  panel), `database_tree_rows` (the table's rows in a grid:
  `SELECT * FROM <table>` in a session of the grid's own, closed with it,
  so a result being read never blocks the tree), `database_tree_console`
  (console of the connection), `database_tree_copy_name` (quoted for
  the dialect where needed), `database_tree_ddl` (the object's
  definition in a read-only SQL document), `database_tree_refresh`.
- **Managing**: `database_add`, `database_edit`, `database_remove` and
  `database_bind` (196) act on the selected row's connection.
- **Keys**: a layer `[database-tree]`, looked up before `[panel]` while
  the panel is focused, and `space q t`, as in 078's table.
- **Definitions**: `SHOW CREATE` on MySQL, `sqlite_schema.sql` on
  SQLite; on PostgreSQL `pg_get_viewdef`, `pg_get_functiondef`,
  `pg_get_indexdef`, and for a table a `CREATE TABLE` put together from
  the catalogs, headed by the comment that it is reconstructed.
- **Schema cache**: `SchemaCache` per connection in `glyph-editor`, filled
  by what the tree read. `database_tree_refresh` drops the node's
  part; a DDL statement run from a Glyph console marks its connection's
  part stale, read again when next shown.
- **Introspection** in the helper per engine (`pg_catalog`,
  `information_schema`, `sqlite_schema` and `pragma_*` functions), names
  passed as parameters, never put into SQL text.

Out of scope: creating, renaming or dropping objects, users and grants,
row counts, ER diagrams, the tree in the session file.

## Sources of truth

- PostgreSQL "System Catalogs"; MySQL and MariaDB `information_schema`;
  SQLite `pragma_table_xinfo`, `pragma_index_list`,
  `pragma_foreign_key_list`.
- `crates/glyph-editor/src/panel.rs`, `panels.rs`, `dock.rs`,
  `picker/tree.rs`; `crates/glyph-ui/src/dock_pane.rs`.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Tree component | A panel list with folds at any depth, not the tree of 073 as 078 says | 073 landed as one directory's rows in the picker's box, not a tree; the picker's tree (161) is fixed once built. A dock panel stays beside the code as PhpStorm's does. `PanelList` has two levels today; its rows already carry a depth and a chevron |
| How it fits `Panel` | `Panel` holds `PanelBody::List` or `PanelBody::Tree`; scrolling, selection by identity, filter line and drawing are shared | Problems and Locations stay as they are; a second list widget would drift |
| Own read-only session | Yes | Catalog reads must not fail inside an aborted transaction or hold its locks |
| Reading | Level by level | A schema with thousands of tables opens at once |
| Cache in the editor | Yes, shared with 189 | One copy; completion needs it without the helper |
| PostgreSQL table definition | Reconstructed, labelled | The server has no `SHOW CREATE TABLE`; `pg_dump` may not be installed or match |
| Dock setting | `[panels] database`, beside `problems` and `locations` | The place of a panel is one setting for all panels |
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph-editor/src/database_tree.rs`,
`schema.rs` (cache), `crates/glyph-db/src/introspect/` (`postgres.rs`,
`mysql.rs`, `sqlite.rs`), `crates/glyph-editor/tests/database_tree.rs`.

Modified: `crates/glyph-db-protocol/src/message.rs`,
`crates/glyph-editor/src/` (`panel.rs`, `panels.rs`, `database.rs`,
`commands.rs`), `crates/glyph-config/src/config.rs`, `crates/glyph-config/src/keymap.rs`,
`crates/glyph-editor/src/keymap.rs`,
`crates/glyph-ui/src/` (`dock_pane.rs`, `icons.rs`),
`crates/glyph/src/database.rs`, `docs/keymap.md`, `docs/architecture/`
(`database.md`, `editing-model.md`, `ui.md`, `config.md`),
`crates/glyph-config/src/default_keymap.toml`, `docs/roadmap.md`,
`CHANGELOG.md`.

## Phase A — Introspection

1. Protocol messages and one module per engine.

## Phase B — Panel body

1. `PanelBody`, Problems and Locations moved on it without a change in
   their tests, the tree body.

## Phase C — Tree

1. Nodes, loading, cache, commands, grids, definitions, icons.
2. Docs, changelog, version, roadmap, status.

## Tests

- Introspection per engine: schemas, quoted and odd names (quotes,
  spaces, upper case, `%`, Unicode), generated columns, partial and
  expression indexes, composite keys, foreign keys across schemas,
  partitions, a name that is an SQL injection attempt.
- Panel: Problems and Locations snapshots unchanged; folds, selection
  and scroll kept over a refresh; filter with context rows; a stale
  answer dropped; errors as rows; 5 000 entries.
- A definition runs back: the DDL document of every SQLite and MySQL
  fixture recreates it in an empty database; PostgreSQL's for the
  supported features, others named in a comment.
- Scene snapshots of the panel. `make ci`, `make test-mysql`.

## Definition of done

- The panel lists the three engines' objects, opens rows and
  definitions, and refreshes.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- Moving the existing panels onto `PanelBody` touches core features; it
  is its own phase with no behaviour change.
- Servers where the user may not read parts of the catalogs: partial
  lists, not errors.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `Panel` holds `PanelBody` | `PanelList` holds it, beside the folds, selection and filter | Selection by identity, scrolling and the filter live in `PanelList`; `Panel` keeps its id, kind and title |
| Catalog reads take parameters | MySQL's `SHOW CREATE` statements carry the name quoted with backticks, doubled inside | `SHOW CREATE` takes no parameters; the quoted name cannot leave the identifier (tested with a name that is an injection attempt) |
| `tables`, `views`, `routines` folders everywhere | SQLite has no `routines` folder; asking for its routines is the error `SQLite has no routines` | SQLite has none |
| `crates/glyph-config/src/keymap.rs` modified | Unchanged | It reads any table name; the layer is known to `glyph-editor`'s keymap |
| Problems and Locations tests unchanged | Tests that put Problems in the left dock now pin the Database panel to the bottom; the empty-dock test uses the right dock; three palette snapshots count 8 more commands | The left dock holds the Database panel by default |
| `make ci` passes | Left to the `CI` workflow; locally the crates' tests, `make test-mysql` (MariaDB, MySQL 8.4) and `make lint` | Project rule: no local `make ci` unless asked |

## Status

Planned 2026-11-24. Done 2026-12-03 in 0.12.26 (untagged).

| Deferred | Why | Where it would go |
|---|---|---|
| Creating and altering objects from the tree | Not asked for | Later change if asked |
| `glyph --db` starting in the tree | Open item of 078 | Later change |
