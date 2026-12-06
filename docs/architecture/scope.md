# Scope

Querion is a graphical database client for PostgreSQL, MySQL / MariaDB
and SQLite: connections local, over SSH and in Docker, an SQL console,
result grids, a schema tree, schema-aware completion, export and cell
editing. It is a custom-drawn desktop application: own window
(`winit`), GPU rendering (`wgpu`), own text pipeline (`cosmic-text`).
It does not run in a terminal or a browser. Wayland only, Linux only;
the compositor it is built for and tested on is
[Locus](https://github.com/isemenkov/locus) (protocol list in
[render.md](render.md#locus-protocols)).

Querion starts as the code of Glyph, a modal text editor, at 0.12.30
(change [001](../plans/changes/001-import-from-glyph.md)). The editor
core stays: the SQL console, `.sql` scripts, scratch documents for
long values and the config files are edited with Helix-style
selection-first modal editing. What only a code editor needed (git,
language servers, global search, remote projects, the hex view and
markdown preview, grammars other than SQL, JSON and TOML) left in
change [002](../plans/changes/002-database-client-trim.md). Change
[006](../plans/changes/006-database-only-trim.md) removed the rest a
database client does not need: the file explorer and file operations,
a second window, symbols, outline and breadcrumbs, label jumps, color
swatches and inline hints, code-block tinting, word and in-document
path completion, the Problems and Locations panels, marks, place
pickers, picker previews and frecency, the in-app profiler, injected
languages and the file icons of other languages.

## Feature priorities

- **Must:** saved connections (`databases.toml`, every one shown
  everywhere since change [005](../plans/changes/005-no-projects.md)),
  credentials outside the config (`~/.pgpass`, `~/.my.cnf`,
  keyring, prompt), PostgreSQL, MySQL / MariaDB and SQLite, TLS,
  read-only connections, SQL console with manual commit and questions
  before dangerous statements, result grids, schema tree.
- **Should:** SSH tunnels, servers in Docker containers (also over
  ssh), schema-aware completion, export to CSV, TSV, JSON and SQL, cell
  editing reviewed and applied in one transaction (change
  [003](../plans/changes/003-grid-editing.md)), external SQL
  formatters.
- **Could:** a layout made for a database client (connections at the
  start, schema and results first), more engines.
- **Not:** a code editor's tools (git, language servers, global
  search, remote projects over SFTP), scripting or plugin runtime,
  embedded AI tools, ER diagrams, user and permission management.

## Drivers in a helper process

Database drivers run in `querion-db`, a process of their own spoken to
over its pipes ([database.md](database.md)): a driver that blocks or
crashes does not take the window with it, and the async runtime the
drivers need (`tokio`) stays out of the UI process, which keeps `smol`
workers and one thread owning the state
([concurrency.md](concurrency.md)).

Settled: no scripting; configuration is static TOML
([config.md](config.md)).
