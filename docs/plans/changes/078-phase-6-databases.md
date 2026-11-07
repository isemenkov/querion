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
results), [lsp.md](../../architecture/lsp.md) (a child process spoken to
over stdio), and changes [043](043-experimental-features.md)
(experiments), [054](054-dashboard-core.md) (start screen),
[072](072-hex-view.md) (a non-text view), [073](073-file-explorer.md)
(tree), [076](076-ssh-remote.md) (OpenSSH, askpass) and
[069](069-git-sync.md) (askpass design).

## Scope recap

In scope:

- `docs/roadmap.md`: phase 6 "Databases" in the phase list; row for
  this change.
- `docs/implementation-plan.md`: a "Phase 6 — Databases" section with
  steps S51–S60 and a list of open items.
- `docs/architecture/scope.md`: **Could** gains "Database tools
  (connections local and over SSH, SQL console, result grid, schema
  tree)"; **Not** gains "a separate database client application".

Out of scope:

- Any code: each step is its own change with a plan.
- Plans for the steps; they are written one at a time, S51 first.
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
| Where drivers run | A helper process `glyph-db`, started by Glyph and spoken to over stdio (S51 decides the framing; JSON-RPC as for LSP is the proposal) | Crash isolation (a driver panic or a huge result cannot take the editor down); the drivers' `tokio` stays out of the editor process, which keeps its one `smol` runtime |
| Drivers | Per engine, native: `tokio-postgres`, `mysql_async`, `rusqlite`; S51 and S53 fix versions and record the costs (`tokio` in the workspace, duplicates) | Real types, server-side cancel, cursors for paging, metadata queries. `sqlx` adds compile-time query machinery a client does not use and ties runtimes; parsing CLI client output loses types and metadata and breaks on locale and formatting |
| Large results | Paged: the helper keeps a server-side cursor (portal, streamed result, SQLite statement) and sends rows a page at a time as the grid scrolls | A million-row `SELECT` never crosses the pipe or sits in memory at once |
| Engines first | PostgreSQL, MySQL / MariaDB, SQLite | The ones PHP and Rust projects use most; SQLite first (S51) needs no network or credentials |
| Credentials | Own step S52 and change, before any networked engine; config never holds a password | Maintainer's choice. Whether S52 covers databases only or is shared with git sync (069) and SSH (076) is decided in S52's plan |
| Remote databases | SSH tunnel through the system OpenSSH: `ssh -N -o ExitOnForwardFailure=yes -L <socket>:dbhost:dbport host`, socket in `$XDG_RUNTIME_DIR/glyph/` (directory `0700`), prompts through the askpass of 076 / 069; with a remote project (076) the tunnel reuses its connection once `ControlMaster` exists there | Nothing installed on the server, the user's `~/.ssh/config` and keys apply; a Unix socket has no port race and no other local user can reach it; both PostgreSQL and MySQL clients connect through a socket |
| TLS | rustls in the helper, system roots, `sslmode`-like setting per connection (S53 decides names) | No OpenSSL in the tree |
| Safety | Manual commit by default; per-connection `read_only`; confirmation before `UPDATE` / `DELETE` without `WHERE`, `DROP`, `TRUNCATE`; a running statement can be cancelled | PhpStorm's protections; a console against production must not commit by accident |
| Statement under the cursor | Found with a Tree-sitter SQL grammar (S55 picks it), selection wins when not empty | Same parser as highlighting; splitting on `;` breaks on strings, comments, `$$` bodies |
| Completion source | Glyph's own, from the schema the helper reads (S58), not an external SQL language server | One connection and credential setup; works for all three engines; an external server needs its own connection config and password |
| Tree | Reuses the tree of the file explorer (073) | One tree component, one set of keys |
| Experiment | Every step lands behind `[experimental] database = true`, off by default; commands `exp_database_<action>`, bound by no default key; with it off no `glyph-db` process starts | Process rule for features being tried |
| What decides keeping it | A change promotes it after daily use shows: queries and edits against PostgreSQL, MySQL and SQLite, local and over SSH, give the same results as the engines' own clients; scrolling a large result stays smooth; no commit happens without the user asking; a helper crash never loses editor state | Process rule: the plan names what decides |
| Version bump | None | Docs-only change (Markdown alone); skips bump and changelog |

## Phase 6 steps (text that goes into the implementation plan)

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S51 | Database helper and protocol, SQLite | New pure protocol crate (messages, paging, cancel), new binary `glyph-db`, `glyph` (process, restart), `rusqlite`, `tokio` in the helper only | Glyph starts `glyph-db` on demand, opens a SQLite file, runs a statement, pages rows, cancels; a helper crash gives one message and a restart, no editor state lost; protocol round-trip tests |
| S52 | Credentials | Decided in its plan | Passwords asked in the minibuffer as secrets, read from `~/.pgpass` and `~/.my.cnf`, optionally kept in the desktop keyring (Secret Service) when the user turns it on; config holds none; scope (databases only or shared with 069 / 076) settled |
| S53 | Connections, PostgreSQL and MySQL | `glyph-config` (`[[database.connection]]`, names decided there), helper, `tokio-postgres`, `mysql_async`, rustls | Named connections from config, TLS, `read_only`, connect / disconnect commands, connection state in the status bar; tests against the engines in the dev container |
| S54 | Result grid | `glyph-editor`, `glyph-ui` | A table view (as the hex view is a non-text view): typed cells, `NULL` shown apart, column widths, virtual scrolling over pages, cell and row selection, copy as TSV / CSV; scene snapshots |
| S55 | SQL console | `glyph-syntax` (SQL grammar), `glyph-editor`, `glyph` | A SQL buffer bound to a connection; run the statement under the cursor or the selection, results in a grid split, several results as tabs, errors with position; cancel; manual commit, commit / rollback commands, transaction state in the status bar; confirmation for the dangerous statements |
| S56 | Schema tree | Helper (introspection), `glyph-editor`, `glyph-ui` | Connections, schemas, tables, views, columns, indexes, keys, loaded lazily; open a table's rows in a grid; refresh |
| S57 | SSH tunnel | `glyph`, `glyph-remote` (076) | A connection with `ssh = "host"` opens a Unix-socket forward, prompts through askpass, reconnects after a drop, closes with the connection; tests against an sshd in the dev container |
| S58 | Schema-aware completion | `glyph-editor`, helper | Tables, columns, functions and keywords in SQL consoles and `.sql` files bound to a connection, from a cached schema refreshed by S56; aliases resolved in the statement |
| S59 | Editing cells | `glyph-editor`, `glyph-ui`, helper | Edit, add, delete rows in a table grid; changes held as pending statements, shown for review, applied in one transaction on submit, revert before submit; refused on `read_only` and on results without a key |
| S60 | Export | Helper, `glyph` | A result or table to CSV, JSON or SQL `INSERT`s, streamed page by page to a file |

Depends on: S12 (workers), S20 (Tree-sitter, themes), S22 (child
process over stdio, as LSP), S23 (pickers), S25 (splits), S32
(completion popup), changes 072 (non-text view), 073 (tree), 076
(OpenSSH, askpass).

Open items (no step ids yet):

- `glyph --db [connection]`: starting Glyph straight in the schema
  tree, from the start screen of 054.
- Running SQL found in string literals of other languages (PHP, Rust).
- More engines: MSSQL (`tiberius`), Oracle, ClickHouse, Redis.
- Query history per connection.

Phase 6 exit: full mutation run; risk review.

## Files created / modified

Created:

- `docs/plans/changes/078-phase-6-databases.md` (this file)

Modified:

- `docs/roadmap.md`: phase 6 in the phase list; row for 078.
- `docs/implementation-plan.md`: "Phase 6 — Databases" section after
  phase 5 (or after phase 4 while 055 has not landed).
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

- 055 (phase 5) has not landed; if 078 lands first, phase 6 sits after
  phase 4 and 055 inserts phase 5 before it.
- S56 depends on the tree of 073 and S57 on the SSH plumbing of 076,
  both only planned; their order may force S56 / S57 later.
- `tokio` and its dependencies enter the workspace with S51 even though
  only the helper uses them; S51's plan names that cost.
- The SQL Tree-sitter grammars differ in dialect coverage; S55 may need
  one grammar per engine.
- Step ids S51–S60 assume no other phase takes them first.

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Planned 2026-11-07.

| Deferred | Why | Where it would go |
|---|---|---|
| Steps for the open items | Not asked for yet | Later docs change |
| Engines past PostgreSQL, MySQL, SQLite | Most used first | One change per engine behind the helper protocol |
| `EXPLAIN` view, schema diff, migrations, ER diagrams, user management | Not asked for | Later changes if asked |
