# Change 180 Implementation Plan — Database helper, protocol and SQLite (S51)

The base of phase 6: a helper process `glyph-db` that holds the database
drivers, a pure protocol crate both sides speak, and the process
handling in Glyph (start on demand, loss, restart). SQLite is the first
engine, opened read-only, since manual commit and the confirmations
land with the console (change [186](186-sql-console.md)). Results show
as plain text until the grid (change [184](184-result-grid.md)).

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on change [078](078-phase-6-databases.md),
[concurrency.md](../../architecture/concurrency.md) (workers),
[lsp.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/lsp.md#servers-in-the-binary) (a child over
stdio, `Groups`), [editing-model.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/editing-model.md#git-log)
(generated documents), [workspace.md](../../architecture/workspace.md).

## Scope recap

In scope:

- **Core**: the commands are always there. Nothing of it runs before the
  first one is used: no helper, no thread, no start-up cost.
- **`glyph-db-protocol`** (pure): messages with `serde`, the framer, a
  hello with the version.
  - Frame: `u32` big-endian length, then that many bytes of JSON; over
    64 MiB is a protocol error (both sides). The helper keeps a row under
    4 MiB by cutting its longest cells further, so even a wide row of
    escaped text fits a frame.
  - To the helper: `Hello`, `Open { session, target }`, `Execute {
    session, run, sql }`, `More { run }`, `Cancel { run }`, `CloseRun {
    run }`, `CloseSession { session }`.
  - From the helper: `Hello`, `Opened { session, server }`, `Columns {
    run, columns }`, `Rows { run, rows, more }`, `Done { run, affected,
    elapsed_us }`, `Cancelled { run }`, `Notice { session, text }`,
    `Failed { of, error }`, `SessionClosed { session, reason }`.
  - `Column { name, type_name, class, origin }`, `class` one of number,
    text, bool, time, binary, json, other; `origin` the schema, table
    and column when the engine names them (used by 190).
  - `Cell`: `Null`, `Text { text, full }`, `Bytes { head, full }`. Text
    is cut at 64 KiB on a char boundary, bytes at 4 KiB; `full` is the
    whole length when cut. Text is the engine's own rendering.
  - `Error { message, code, position, detail, hint }`, `position` a
    char offset in the SQL as sent.
  - `Debug` of `Execute` prints the length of the SQL only, and cells
    print no text, so neither can reach a log.
- **Paging by credit**: after `Columns` the helper sends one page
  (200 rows or 1 MiB, whichever first), then nothing until `More`.
- **`glyph-db`** (binary): a stdin reader thread, one writer thread, one
  thread per session with a mailbox. A panic in a session thread closes
  that session with `SessionClosed` and leaves the others. EOF on stdin
  exits the process at once, a session busy in a driver or not. The
  helper installs no logger (the drivers log SQL) and its panic hook
  prints the place only.
- **SQLite** (`rusqlite`, bundled): `SQLITE_OPEN_READ_ONLY`, no create,
  `trusted_schema` off, extension loading not compiled in, busy timeout
  5 s. A statement stays open between pages, for
  5 minutes without a `More`: it holds a read snapshot, which stops a
  WAL file from shrinking. `Cancel` goes to the
  connection's `InterruptHandle` from the reader thread, so it works
  while the session thread is busy; `interrupt` on an idle connection
  is not sent.
- **In Glyph** (`crates/glyph/src/database.rs`): the helper is found
  beside the running executable (`current_exe`), started on the first
  database request as one async task on the workers (as a language
  server: own process group in `Groups`, stdout framed, stdin written,
  stderr logged at `debug`). Requests name a generation; messages of a
  replaced helper are dropped.
  - Not found: `glyph-db is not installed beside glyph`. Other version:
    `glyph-db is version <a>, glyph is <b>; reinstall glyph`.
  - Lost: every run and session ends, one message `the database helper
    stopped; connections closed`, the last stderr line logged at
    `warn`. The next request starts a new one; three losses within 60 s
    stop that until `database_restart`.
  - Quit drops stdin, waits 500 ms, then the group is killed.
- **Commands**: `database_open` (prompt for a file, path completion
  as `:open`), `database_statement` (prompt for one statement,
  run on the session opened last), `database_more`, `database_cancel`,
  `database_disconnect`, `database_restart`.
- **Keys**: the `space q` prefix and the keys of these commands from
  078's table; each later step adds its own.
- **Result**: a generated document `result: <file name>`, a header line
  and one tab-separated line per row, pages appended as the git log
  appends batches; line breaks and tabs in a cell shown as `⏎` and `→`.
- **Remote Glyph** (change [076](076-ssh-remote.md)): `route` gets the
  new requests; opening a file says `sqlite files are not available
  over ssh`.
- **Install**: `make release`, `install-files`, the uninstall targets and
  the PKGBUILD build and place `glyph-db` beside `glyph`.

Out of scope: writing to SQLite (186), credentials (181), networked
engines (182, 183), the grid (184), statement splitting (182, 186).

## Sources of truth

- `sqlite3_open_v2`, `sqlite3_interrupt`, `sqlite3_column_table_name`,
  `sqlite3_error_offset`, `SQLITE_DBCONFIG_TRUSTED_SCHEMA` at
  sqlite.org.
- `rusqlite` 0.43.0 source (features `bundled`, `column_metadata`,
  `column_decltype`; `get_interrupt_handle`).
- `crates/glyph/src/lsp.rs` (process task, `Groups`, generations),
  `crates/glyph-remote/src/framer.rs` (length-prefixed framing),
  `crates/glyph-editor/src/git_log.rs` (generated document, batches).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078). A helper started on first use costs nothing to those who never use it |
| Framing | `u32` length and JSON, not `Content-Length` JSON-RPC as 078 proposed | Both ends are ours: no headers, ids or batch rules to carry, paging is credit-based rather than request and response, and messages are still readable in a debugger |
| Cells on the wire | The engine's text, plus a class for alignment | Typed values would need a lossless mapping per engine type; the engine's own text is what its client prints |
| `tokio` in this step | Not yet; threads only. It enters with 182 | SQLite is a blocking library; 078 placed it here, but nothing uses it before PostgreSQL. A thread per session stays the model: 182 runs a current-thread runtime on its own session thread |
| Separate binary | `glyph-db`, found only beside `glyph` | 078. Never searched on `PATH`, so an older install or another program of that name cannot be started; the version check catches a half-updated install |
| Read-only until the console | SQLite here and the engines of 182 and 183 open read-only, whatever their config says, until 186 | `database_statement` would autocommit; 078 wants manual commit by default, and that comes with 186 |
| Crates | `glyph-db-protocol` pure and mutation-tested; `glyph-editor` and `glyph` depend on it, as on `glyph-git` | Rows and columns are editor state from 184 on |
| New dependency | `rusqlite` 0.43.0 (MIT), default features off | Bundled SQLite needs no system library and gives one version everywhere; cost: the C build of SQLite in the helper only |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph-db-protocol/` (`lib.rs`, `message.rs`,
`framer.rs`, `tests/`), `crates/glyph-db/` (`main.rs`, `session.rs`,
`sqlite.rs`, `tests/`), `crates/glyph-editor/src/database.rs`,
`crates/glyph/src/database.rs`, `docs/architecture/database.md`.

Modified: `Cargo.toml`, `Cargo.lock`,
`crates/glyph-config/src/default_keymap.toml`, `docs/keymap.md`,
`crates/glyph-editor/` (`lib.rs`, `request.rs`, `commands.rs`,
`prompt.rs`), `crates/glyph/` (`app.rs`, `app/ssh.rs`, `main.rs`),
`Makefile`, `packaging/arch/PKGBUILD`, `docker/arch/pkg.sh`,
`docker/mutants.sh` (the pure crate list),
`docs/architecture/` (`README.md`, `workspace.md`, `concurrency.md`,
`config.md`, `editing-model.md`, `testing.md`), `docs/roadmap.md`,
`CHANGELOG.md`.

## Phase A — Protocol

1. Messages, framer, limits, `Debug` without SQL or values; unit and
   property tests.

## Phase B — Helper and SQLite

1. Threads, hello, sessions, paging, close, panic isolation.
2. SQLite session: open, prepare, columns, pages, errors with offset,
   cancel.

## Phase C — Glyph

1. Process task, loss, restart limit, generations, routing in a remote
   Glyph.
2. Commands, prompts, result document.

## Phase D — Install and docs

1. Makefile, PKGBUILD, `make pkg`.
2. `database.md`, the other docs, changelog, version, roadmap, status.

## Tests

- Protocol: every message round-trips; split and joined frames;
  oversize frame refused; `proptest` over random messages and chunk
  boundaries; `Debug` of SQL and cells holds none of their text.
- Helper (process tests over pipes): hello and version mismatch; open a
  missing file, a non-database, a file; columns and types; 0, 1, 200 and
  201 rows; nothing sent without `More`; a recursive CTE cancelled in
  under 1 s; a write refused; NULL, empty text, text over 64 KiB, a
  blob, invalid UTF-8 text; two sessions at once; a panicking session
  (test-only message) leaves the other; EOF ends the process.
- Glyph: helper missing, killed mid-run (one message, documents and undo
  untouched, next request starts again), three losses stop it,
  `database_restart`; stale generation dropped; no helper
  process before the first database command; remote Glyph refuses.
- `make ci`, `make pkg`.

## Definition of done

- A SQLite file opens, a statement runs, rows
  page in, a long one is cancelled, and killing `glyph-db` costs one
  message.
- Version bumped one patch, `CHANGELOG.md` section with an
  entry under **Added**, docs, roadmap row and status filled, `make ci` passes.

## Open risks to watch during implementation

- 078 lands first; this plan follows its steps table.
- One huge value (PostgreSQL allows 1 GB) is read whole by a driver
  before it is cut: the helper's memory, not the editor's.
- A second binary in every install; `make install` from an older
  checkout leaves a stale `glyph-db`, which the hello reports.
- Under 10 GiB free on `/` (5.2 GiB on 2026-11-24): the process rule
  stops `make ci`; the cache has to be cleared first.
- The bundled SQLite's advisories arrive through `libsqlite3-sys`.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Path completion as `:open` | `tab` / `S-tab` in the `database_open` prompt; `:open` unchanged | `:open` completes nothing. Asked 2026-11-25: take the best option |
| `SQLITE_OPEN_READ_ONLY` refuses writes | Also `SQLITE_LIMIT_ATTACHED` 0, feature `limits` of `rusqlite` | Measured: `VACUUM INTO` creates a file from a read-only connection. Asked 2026-11-25: take the best option |
| Not said: a statement while a result is still read | It closes that result | `sqlite3_interrupt` stops every open statement of a connection; 182 ends PostgreSQL's cursors the same way. Asked 2026-11-25: take the best option |
| Extension loading not compiled in | `rusqlite`'s API is not; the SQL function is off at run time, with a test | `libsqlite3-sys` builds SQLite with `SQLITE_ENABLE_LOAD_EXTENSION`. Asked 2026-11-25: take the best option |
| Ten messages from the helper's list | `RunClosed { run, reason }` besides | A result closed by idling or a later statement is neither done, cancelled nor failed |
| A test-only message that panics | A stand-in driver in a unit test of the sessions | The shipped program has no way to panic on request |
| `Debug` without SQL and cells | Errors print code and position only, too | Engines quote the statement in their messages |
| Classes from the column | A column without a declared type takes its first row's | `count(*)` would not align as a number |
| A result replaces the view | Shown where it was asked for; a tab when typing or on another document since | A slow statement would take the view from under the typing |
| `database_more` | Takes a count of pages | 182 names it |
| `git_log.rs` untouched | Uses `Document::append_generated`, shared with results | The same append |
| `config.md` modified | Not | Nothing in it changes: the keys are in `keymap.md` |
| `make run` as it was | `make run` and `make profile` build `glyph-db` too | It is looked for beside the running `glyph` |

## Status

Planned 2026-11-24, done 2026-11-25, version 0.11.42. `make ci` passes:
3487 tests, 3 skipped. The run before it failed on three palette
snapshots (the count of commands, 235 to 241, updated) and on
`rust_analyzer_reports_and_clears_a_type_error`, which timed out after
60 s waiting for the error to clear, in the run right after a clean
build; it passed alone three times (6 s) and in the next run. Its cause
was not found and nothing was changed for it.

Open: `make pkg`, which builds the committed `HEAD` and needs the commit
first; `make release` was not run. Not tried in a window. Not covered by
a test: the close after 5 minutes.

Measured: a running recursive CTE is cancelled in under a second; the
debug `glyph-db` is 8 MB.

| Deferred | Why | Where it would go |
|---|---|---|
| SQLite files on a remote host | Needs a helper there or SFTP VFS | Later change if asked |
| `ATTACH`, encrypted SQLite (SQLCipher) | Not asked for | Later change if asked |
