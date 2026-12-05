# Change 078 Implementation Plan — Phase 6: Databases (docs)

Add a phase 6 "Databases": working with databases from inside Glyph,
local and remote, in the way of PhpStorm's database tools. Saved
connections, a SQL console with the statement under the cursor run
against a connection, results in a grid, a schema tree, schema-aware
completion, cell editing with a reviewed commit, export, and remote
databases reached through an SSH tunnel. The UI lives in the editor;
the database drivers run in a separate helper process, `glyph-db`.
Credentials are their own step and change. This change only writes the
phase into the docs; every step is its own change with a plan.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [scope.md](../../architecture/scope.md),
[implementation-plan.md](../../implementation-plan.md),
[concurrency.md](../../architecture/concurrency.md) (workers, stale
results), [lsp.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/lsp.md) (a child process spoken to
over stdio), and changes [054](054-dashboard-core.md) (start screen),
[059](059-git-log-view.md) (a generated document drawn its own way),
[080](080-panels.md) (docks and panels), [076](076-ssh-remote.md) (OpenSSH, askpass) and
[069](069-git-sync.md) (askpass design).

## Scope recap

In scope:

- `docs/roadmap.md`: phase 6 "Databases" in the phase list; row for
  this change.
- `docs/implementation-plan.md`: a "Phase 6 — Databases" section with
  steps S51–S61 and a list of open items.
- `docs/architecture/scope.md`: **Could** gains "Database tools
  (connections local and over SSH, SQL console, result grid, schema
  tree)"; **Not** gains "a separate database client application".

Out of scope:

- Any code: each step is its own change with a plan.
- The steps themselves; their plans are changes
  [180](180-database-helper.md) to [191](191-database-export.md),
  [195](195-database-docker.md) and
  [196](196-project-connections.md), each approved on its own, in order.
- Engines other than PostgreSQL, MySQL / MariaDB and SQLite (see
  Deferred).
- Query plans (`EXPLAIN` view), schema diff and migrations, ER
  diagrams, user and permission management: not asked for.

## Sources of truth

- Maintainer's discussion, 2026-11-07: "working with databases,
  include remote, like in the PhpStorm"; credentials are a plan of
  their own; the database explorer stays in the editor rather than
  being an independent tool.
- PhpStorm / DataGrip database tools: data sources, SSH tunnel per
  data source, query console bound to a data source, result grid with
  in-place editing and submit, database explorer tree, schema-aware
  SQL completion, read-only data sources, manual transaction mode,
  export.
- OpenSSH `ssh(1)`: `-L local_socket:host:hostport` (Unix socket local
  forwarding), `-N`, `ExitOnForwardFailure`, `ControlMaster`.
- Drivers considered for the helper: `tokio-postgres` (any
  `AsyncRead + AsyncWrite` stream, cancel tokens, rustls through
  `tokio-postgres-rustls`), `mysql_async`, `rusqlite` (bundled
  SQLite). `sqlx` and wrapping `psql` / `mysql` / `sqlite3` rejected
  (Decisions).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Phase name and place | Phase 6 "Databases", after phase 5 "Git" | Next free phase; independent of phase 5's steps |
| In the editor or a separate tool | In the editor; a separate database client application goes under **Not** | The SQL console is text editing (modal keys, selections, Tree-sitter, undo, splits); schema completion pays where code is written; results sit in a split beside code; one keymap, theme, config, session and SSH connection. A separate tool would duplicate most of Glyph or fork its crates. Maintainer agreed |
| Where drivers run | A helper process `glyph-db`, started by Glyph and spoken to over stdio (length-prefixed JSON, change 180) | Crash isolation (a driver panic or a huge result cannot take the editor down); the drivers' `tokio` stays out of the editor process, which keeps its one `smol` runtime |
| Drivers | Per engine, native: `tokio-postgres`, `mysql_async`, `rusqlite`; their plans fix versions and record the costs (`tokio` from S53 on, helper only; duplicates) | Real types, server-side cancel, cursors for paging, metadata queries. `sqlx` adds compile-time query machinery a client does not use and ties runtimes; parsing CLI client output loses types and metadata and breaks on locale and formatting |
| Large results | Paged: the helper keeps a server-side cursor (portal, streamed result, SQLite statement) and sends rows a page at a time as the grid scrolls | A million-row `SELECT` never crosses the pipe or sits in memory at once |
| Engines first | PostgreSQL, MySQL / MariaDB, SQLite | The ones PHP and Rust projects use most; SQLite first (S51) needs no network or credentials |
| Credentials | Own step S52 and change, before any networked engine; config never holds a password | Maintainer's choice. Databases only (change 181): git and ssh have their own credential helpers and agent |
| Remote databases | SSH tunnel through the system OpenSSH: a private master (`-M -S`) and `-O forward -L <socket>:dbhost:dbport`, socket in `$XDG_RUNTIME_DIR/glyph/` (directory `0700`), prompts through the askpass of 076 / 069; with a remote project (076) the tunnel reuses its connection once `ControlMaster` exists there | Nothing installed on the server, the user's `~/.ssh/config` and keys apply; a Unix socket has no port race and no other local user can reach it; both PostgreSQL and MySQL clients connect through a socket |
| TLS | rustls in the helper, system roots, `sslmode`-like setting per connection (S53 decides names) | No OpenSSL in the tree |
| Safety | Manual commit by default; per-connection `read_only`; confirmation before `UPDATE` / `DELETE` without `WHERE`, `DROP`, `TRUNCATE`; a running statement can be cancelled | PhpStorm's protections; a console against production must not commit by accident |
| Statement under the cursor | Found with a lexer per dialect (`glyph-sql`, S53a), selection wins when not empty | The engines' own clients do this. A grammar's error nodes swallow the next statement exactly when the SQL is unusual, and a wrong range run is the worst mistake; plain splitting on `;` breaks on strings, comments, `$$` bodies |
| Completion source | Glyph's own, from the schema the helper reads (S58), not an external SQL language server | One connection and credential setup; works for all three engines; an external server needs its own connection config and password |
| Tree | A dock panel with folds at any depth, on the panels of 080 | 073 landed as one directory's rows, not a tree |
| Config file | `databases.toml`, not `config.toml` | Connections name hosts and users of one person and machine, and `config.toml` is what people publish; a mistake in one connection must not set the whole config back |
| Experiment or core | Core, every step (maintainer, 2026-11-24): commands `database_<action>`, always registered, with the default keys below; no `glyph-db` process before the first one is used | Asked for; the helper keeps the cost at nothing for those who do not use it |
| Stability while steps land | Commands and config keys keep their names and meanings from the step that adds them; 186 makes connections read-write and is a minor with a **Breaking:** entry | Core features are inside the compatibility promise from the first step; until 186 every engine is read-only, so nothing is written by a half-built tool |
| Default keys | Prefix `space q` (query) for what works from anywhere, layers `[database-grid]` and `[database-tree]` for the rest; each step adds the keys of its commands | Rule 4 of `docs/keymap.md`: every core command has a key. One table here keeps the steps from taking each other's. `space q` is free; `space d` is diagnostics |
| When the phase is done | Daily use shows: queries and edits against PostgreSQL, MySQL and SQLite, local, over SSH and in Docker, give the same results as the engines' own clients; scrolling a large result stays smooth; no commit happens without the user asking; a helper crash never loses editor state | Part of the phase exit |
| Version bump | None | Docs-only change (Markdown alone); skips bump and changelog |

## Phase 6 steps (text that goes into the implementation plan)

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S51 | Database helper and protocol, SQLite | New pure `glyph-db-protocol`, new binary `glyph-db`, `glyph` (process, restart), `rusqlite` | Change [180](180-database-helper.md): Glyph starts `glyph-db` on demand, opens a SQLite file read-only, runs a statement, pages rows, cancels; a helper crash gives one message and a restart, no editor state lost |
| S52 | Credentials | Helper, `glyph-editor`, `secret-service` | Change [181](181-database-credentials.md): Passwords from `~/.pgpass`, `~/.my.cnf`, the keyring when turned on, else asked as secrets; config holds none; databases only |
| S53a | Connections, PostgreSQL | New pure `glyph-sql`, `glyph-config` (`databases.toml`), helper, `tokio`, `tokio-postgres`, rustls | Change [182](182-database-postgres.md): Named connections, TLS, `read-only` enforced by the server, state in the status bar; tests against PostgreSQL in the dev container |
| S53b | MySQL and MariaDB | Helper, `mysql_async` | Change [183](183-database-mysql.md): The same for MySQL and MariaDB; MariaDB in `make ci`, MySQL in `make test-mysql` |
| S53c | Project connections | `glyph-config`, `glyph-editor`, helper | Change [196](196-project-connections.md): Connections bound to projects and offered there first; added, edited, tested and removed in a form, filled from a URL or `.env`; passwords kept in the keyring on a yes |
| S54 | Result grid | `glyph-editor`, `glyph-ui` | Change [184](184-result-grid.md): A generated document as a table: header kept in place, `NULL` apart, column widths, pages as it scrolls, cell and row selection, copy as TSV / CSV |
| S55a | SQL language | `glyph-syntax` (`tree-sitter-sequel`) | Change [185](185-sql-language.md): `.sql` files highlighted, indented, outlined; size and build-time gate kept |
| S55b | SQL console | `glyph-sql`, `glyph-editor`, helper, `glyph` | Change [186](186-sql-console.md): A SQL document bound to a connection; statement under the cursor or selection, results as grids, errors at their place, cancel, manual commit, questions before dangerous statements |
| S56 | Schema tree | Helper (introspection), `glyph-editor`, `glyph-ui` | Change [187](187-schema-tree.md): A dock panel of connections, schemas, tables, views, columns, indexes, keys, loaded lazily; rows in a grid; definitions; refresh |
| S57 | SSH tunnel | `glyph`, `glyph-remote`, helper | Change [188](188-database-ssh-tunnel.md): A connection with `ssh` opens a Unix-socket forward, prompts through askpass, reconnects after a drop, closes with the connection; no password in clear past the ssh host |
| S58 | Schema-aware completion | `glyph-sql`, `glyph-editor`, helper | Change [189](189-schema-completion.md): Tables, columns, functions and keywords in bound SQL documents from the schema cache; aliases resolved |
| S59 | Editing cells | `glyph-editor`, `glyph-ui`, helper | Change [190](../changes/003-grid-editing.md): Edit, add, delete rows; changes held, reviewed, applied in one transaction on submit; refused when read-only or without a key |
| S60 | Export | Helper, `glyph` | Change [191](191-database-export.md): A result or table to CSV, TSV, JSON or SQL, streamed page by page to a file |
| S61 | Docker | `glyph`, `glyph-config`, helper | Change [195](195-database-docker.md): A container or compose service as a connection, published or not, here or through `ssh`; a picker of running ones; after S57, independent of S58–S60 |

Depends on: S12 (workers), S20 (Tree-sitter, themes), S22 (child
process over stdio, as LSP), S23 (pickers), S25 (splits), S32
(completion popup), changes 059 (generated document), 080 (panels), 076
(OpenSSH, askpass).

Open items (no step ids yet):

- `glyph --db [connection]`: starting Glyph straight in the schema
  tree, from the start screen of 054.
- Running SQL found in string literals of other languages (PHP, Rust).
- More engines: MSSQL (`tiberius`), Oracle, ClickHouse, Redis.
- Query history per connection.

Phase 6 exit: full mutation run when the maintainer asks for it; risk
review; the checks of "When the phase is done".

## Default keys (text that goes into `docs/keymap.md` step by step)

`space q`, in normal and select mode:

| Keys | Command | Step |
|---|---|---|
| `space q f` | `database_open` | 180 |
| `space q i` | `database_statement` | 180 |
| `space q n` | `database_more` | 180 |
| `space q x` | `database_cancel` | 180 |
| `space q X` | `database_restart` | 180 |
| `space q d` | `database_disconnect` | 180 |
| `space q k` | `database_forget_password` | 181 |
| `space q c` | `database_connect` | 182 |
| `space q ,` | `database_config` | 182 |
| `space q N` | `database_add` | 196 |
| `space q C` | `database_edit` | 196 |
| `space q D` | `database_remove` | 196 |
| `space q b` | `database_bind` | 196 |
| `space q q` | `database_console` | 186 |
| `space q a` | `database_attach` | 186 |
| `space q r` | `database_run` | 186 |
| `space q R` | `database_run_all` | 186 |
| `space q p` | `database_pin` | 186 |
| `space q w` | `database_commit` | 186 |
| `space q u` | `database_rollback` | 186 |
| `space q m` | `database_commit_mode` | 186 |
| `space q t` | `database_tree` | 187 |
| `space q v` | `database_changes` | 190 |
| `space q s` | `database_submit` | 190 |
| `space q e` | `database_export` | 191 |
| `space q o` | `database_docker` | 195 |
| `space q O` | `database_docker_save` | 195 |

`[database-grid]`, looked up first while the focused view shows a grid:

| Keys | Command | Step |
|---|---|---|
| `tab` / `S-tab` | `database_cell_next` / `database_cell_prev` | 184 |
| `J` / `K` | `database_cell_down` / `database_cell_up` | 184 |
| `x` / `X` | `database_row_select` / `database_column_select` | 184 |
| `y` / `Y` | `database_copy_tsv` / `database_copy_csv` | 184 |
| `A-y` / `A-Y` | `database_copy_tsv_with_header` / `database_copy_csv_with_header` | 184 |
| `ret` | `database_show_cell` | 184 |
| `=` | `database_column_fit` | 184 |
| `>` / `<` | `database_column_widen` / `database_column_narrow` | 184 |
| `c` | `database_cell_edit` | 190 |
| `r` / `R` | `database_cell_null` / `database_cell_default` | 190 |
| `o` / `O` | `database_row_add` / `database_row_copy` | 190 |
| `d` | `database_row_delete` | 190 |
| `u` / `U` | `database_revert` / `database_revert_all` | 190 |

The edit keys only change what waits for `database_submit`; nothing is
sent by one key.

`[database-tree]`, looked up before `[panel]` in the Database panel:

| Keys | Command | Step |
|---|---|---|
| `o` | `database_tree_rows` | 187 |
| `c` | `database_tree_console` | 187 |
| `y` | `database_tree_copy_name` | 187 |
| `d` | `database_tree_ddl` | 187 |
| `r` | `database_tree_refresh` | 187 |
| `s` | `database_tree_system` | 187 |
| `A` | `database_tree_all` | 187 |
| `a` / `e` | `database_add` / `database_edit` | 187 |
| `D` / `B` | `database_remove` / `database_bind` | 187 |

## Files created / modified

Created:

- `docs/plans/changes/078-phase-6-databases.md` (this file)

Modified:

- `docs/roadmap.md`: phase 6 in the phase list; row for 078.
- `docs/implementation-plan.md`: "Phase 6 — Databases" section after
  phase 5.
- `docs/architecture/scope.md`: **Could** and **Not** entries.

## Phase A — Docs

1. Add phase 6 to the phase list in `roadmap.md`; the row for 078.
2. Add the phase 6 section to `implementation-plan.md`.
3. Update the feature tiers in `scope.md`.
4. Fill this plan's status, set the roadmap row to `landed`.
5. Check every relative link in touched docs resolves.

## Tests

No code, so no tests, no build, no `make ci`. Check: relative links in
the touched docs and this plan resolve.

## Definition of done

- Roadmap, implementation plan and scope agree on phase 6, its steps
  and its open items.
- No version bump and no `CHANGELOG.md` entry (docs-only).
- Plan status filled, roadmap row `landed`.

## Open risks to watch during implementation

- `tokio` and its dependencies enter the workspace with S53a though only
  the helper uses them; `deny.toml` keeps them out of the editor.
- The SQL Tree-sitter grammar differs from each dialect in places; only
  highlighting depends on it.
- Later step plans were written before the earlier steps landed; each is
  checked against the code before its approval.
- Step ids S51–S61 assume no other phase takes them first.

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Planned 2026-11-07. Revised 2026-11-24, before approval, against what
landed since (055, 059, 072, 073, 076, 080) and the step plans 180–191;
S61 (195) and S53c (196) added and every step made core the same day,
with default keys. Landed 2026-11-25: phase 6 in the roadmap, the
implementation plan and the scope; relative links of the touched docs
checked. Docs only: no build, no version.

| Deferred | Why | Where it would go |
|---|---|---|
| Steps for the open items | Not asked for yet | Later docs change |
| Engines past PostgreSQL, MySQL, SQLite | Most used first | One change per engine behind the helper protocol |
| `EXPLAIN` view, schema diff, migrations, ER diagrams, user management | Not asked for | Later changes if asked |
