# Change 186 Implementation Plan — SQL console (S55b)

SQL documents bound to a connection: run the statement under the cursor
or the selection, see results in a grid below, read errors at their
place, cancel, and commit only when asked.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [182](182-database-postgres.md) (sessions,
`glyph-sql`), [183](183-database-mysql.md), [184](184-result-grid.md),
[185](185-sql-language.md) and [039](039-splits.md).

## Scope recap

In scope:

- **Console**: `database_console` opens the console file of a
  connection (`<state dir>/consoles/<name>.sql`, dir `0700`, file
  `0600`), connecting it. A console is an ordinary document: saved,
  restored and recovered as any. In a remote Glyph (076) it is a scratch
  document, since documents there live on the host.
  With one connection bound to the project (196) it opens that one's
  without a picker. Renaming a connection in the form of 196 renames its
  console file, refused when one of the new name exists.
- **Attach**: `database_attach` binds any document to a connection
  for this run; the status bar shows the binding. Each bound document
  has its own session, so transactions of two consoles do not mix.
- **Run**: `database_run` runs the non-empty primary selection, else
  the statement under the cursor; with several selections, each in
  order. Text between two statements takes the one before on the same
  line, else the next. `database_run_all` runs the whole document,
  stopping at the first error. Statements of a run go one at a time.
- **Splitting** by `glyph-sql`'s lexer in the connection's dialect, over
  the document's text.
- **Results**: each statement with rows opens a grid, the run's grids as
  tabs of one split below the console (made on the first result, reused
  after). A grid of an earlier run of the console is replaced unless
  `database_pin` pinned it. Statements without rows give a message
  (`updated 3 rows in 12 ms`); notices go to the message and the log
  document `database messages`.
- **Errors** mark the failing range as a diagnostic of the document (source
  `database`), cleared by the next run or an edit in the statement, and
  show the message with detail and hint in hover.
- **Cancel**: `database_cancel` for the focused console or grid.
- **Commit**: manual by default. PostgreSQL gets `BEGIN` before the
  first statement when the session is idle and the statement is not
  transaction control itself; MySQL `SET autocommit=0`; SQLite `BEGIN`. `database_commit`, `database_rollback`,
  `database_commit_mode` (manual or auto, for the session; switching
  with an open transaction is refused). `commit = "auto"` per connection
  in `databases.toml`.
- **State** in the status bar: `shop: transaction open`, `shop:
  transaction failed` (PostgreSQL's aborted state, in
  `diagnostic-error`; only rollback helps), `shop: auto`.
- **Questions** (`y/n` in the minibuffer, before anything is sent):
  `UPDATE` or `DELETE` without a `WHERE` at its own paren level, wherever
  it stands in the statement (a CTE included; `FOR UPDATE`, `ON UPDATE`
  and `DO UPDATE` are not one), `DROP`, `TRUNCATE`, `ALTER … DROP`; on MySQL in manual mode every
  statement that commits implicitly while a transaction is open. The
  question names the connection and shows the statement's first line.
  Statements hidden in a `DO` block or procedure are not seen, and the
  docs say so.
- **Closing** a console, disconnecting or quitting with an open
  transaction asks `uncommitted changes on <name>; roll back? y/n`.
  Nothing on these paths ever commits.
- **Grids and the session**: a commit or rollback closes the cursors of
  grids still being read, a closed console closes its grids' runs; they
  keep their loaded rows (184).
- **Read-only lifted**: connections without `read-only` open read-write
  from here on.
- **Keys**: 078's table.
- **Session lost** with a transaction open: `<name> was lost; its
  transaction was rolled back`.

Out of scope: parameters and variables in scripts, `EXPLAIN` views,
history (open item), per-console schema search path UI, script client
commands (`\d`, `.tables`, `DELIMITER` apart).

## Sources of truth

- `psqlscan.l`, `sqlite3_complete`, the `mysql` client's delimiter rule.
- PostgreSQL "cannot run inside a transaction block" statements; MySQL
  "Statements That Cause an Implicit Commit"; SQLite `BEGIN`.
- DataGrip: console per data source, transaction modes, statement under
  the caret.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Finding the statement | The dialect lexer, not the Tree-sitter tree 078 names | The tree is wrong exactly when it matters: a statement the grammar does not know gives error nodes that swallow the next one, and running the wrong range is the worst mistake here. The engines' own clients use a lexer; `;` in strings, comments, `$$` and trigger bodies is handled. The tree stays for highlighting |
| Console storage | One file per connection in the state dir | Saving, sessions, recovery and undo exist for files; a scratch would be lost |
| A session per document | Yes | A shared session would mix two consoles' transactions |
| Manual commit on statements that refuse a transaction | The server's error, with `use database_commit_mode` added | Running them outside silently would commit, against 078 |
| Savepoint per statement | No | Changes locking and surprises procedures; the failed state is shown instead |
| Quitting | Rolls back, after asking | No commit without the user asking |
| Destructive check | By keywords from the lexer, each with the paren level it stands at | Covers what is typed by hand; a full parser per dialect does not exist |
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Version bump | Next minor, untagged, with a **Breaking:** entry | A connection without `read-only` opened read-only before and opens read-write now: a changed default behaviour |
| `database_statement` of 180 | Kept, now in the focused console's session when there is one, with the same commit mode and questions | Core commands are not renamed or dropped without need; one statement without opening a console stays useful |

## Files created / modified

Created: `crates/glyph-editor/src/database_console.rs`,
`crates/glyph-sql/src/danger.rs`, `crates/glyph-editor/tests/database_console.rs`.

Modified: `crates/glyph-sql/src/`, `crates/glyph-db/src/` (`session.rs`,
`sqlite.rs`, `postgres.rs`, `mysql.rs`),
`crates/glyph-db-protocol/src/message.rs`,
`crates/glyph-config/src/databases.rs`, `crates/glyph-editor/src/`
(`database.rs`, `database_grid.rs`, `diagnostic.rs`, `prompt.rs`,
`commands.rs`, `editor.rs`), `crates/glyph-ui/src/status_bar.rs`,
`crates/glyph/src/` (`database.rs`, `app.rs`, `app/ssh.rs`, `paths.rs`),
`docs/keymap.md`, `docs/architecture/` (`database.md`,
`editing-model.md`, `files.md`, `config.md`),
`crates/glyph-config/src/default_keymap.toml`, `docs/roadmap.md`,
`CHANGELOG.md`.

## Phase A — Statements

1. Statement at a char, the statements of a range, dangers.

## Phase B — Sessions and commit

1. Session per document, commit modes, states, SQLite read-write, the
   close, quit and loss paths.

## Phase C — Console

1. Console files, attach, run commands, result split, tabs, pin.
2. Error diagnostics, messages, questions.
3. Docs, changelog, version, roadmap, status.

## Tests

- Statements: cursor in, between, on `;`, in a comment, after the last;
  selection parts; each dialect's bodies; `DELIMITER`.
- Dangers: `WHERE` in a subquery only, in a CTE, upper and lower case,
  comments between words, a `DELETE` in a CTE, `DELETE … USING`,
  multi-table MySQL deletes, `FOR UPDATE` and upserts ask nothing;
  statements in strings ask nothing.
- Commit, per engine: a write is not seen by a second connection before
  `database_commit`; every exit (close, quit, disconnect, helper
  killed, server killed) leaves it unwritten; auto mode commits; a failed
  PostgreSQL transaction refuses commit; MySQL DDL asks first.
- Console: results as tabs, pin, errors at the right range after an
  earlier statement, edits while a run is out (positions mapped or
  dropped), cancel, two consoles on one connection, remote Glyph.
- `make ci`, `make test-mysql`.

## Definition of done

- On the three engines a console runs statements, shows results and
  errors, cancels, and commits only on the command.
- Version, changelog (**Breaking:** under **Changed**, and **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- The transaction state of MySQL is a guess on the safe side (183); the
  status text says `transaction open` for a session that has none.
- A console left in manual mode holds locks; the status bar is the only
  reminder.
- Closing and quitting have many paths; each gets its test before the
  command exists.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| With one connection bound to the project, `database_console` opens its console without a picker | Always the picker | Binding connections to projects is change 196, not landed yet; 196 adds it |
| Renaming a connection in 196's form renames its console file | Not done | Same: the form is 196's |
| Not a statement: `FOR UPDATE`, `ON UPDATE`, `DO UPDATE` | Also after `KEY` (upserts, `FOR NO KEY UPDATE`), `THEN` (`MERGE`), `BEFORE`, `AFTER`, `OF`, `OR` (triggers), `GRANT`, `REVOKE` and a comma (privileges) | Each is a word that makes the `UPDATE` or `DELETE` part of another statement; asking there would be noise |
| A failed statement leaves PostgreSQL's failed transaction, shown in the status bar | So in a transaction the user had; one Glyph began for that statement alone, in manual mode, is rolled back when it fails or is cancelled | Nothing else is in it, so the rollback loses nothing, and a typo does not leave a transaction only a rollback ends |
| — | PostgreSQL read-write: a result closed early is read to its end instead of cancelled; a cursor in a transaction that goes on is closed | A cancel fails the transaction it is in; the next query declares the cursor again |
| — | MySQL read-write: a statement the server cannot prepare (`CREATE PROCEDURE`) runs as it is; `SET autocommit` and `completion_type` are refused | Routines are written in consoles; the commit mode is `database_commit_mode`'s, which a `SET` would leave out of step |
| Connections without `read-only` open read-write | `database_open`'s files too, in manual mode | A file opened by path has no `read-only` key; manual commit keeps it unwritten until asked |
| — | `State` is told once a statement started and before its run ends, only when it changed | The status bar shows a transaction a query opened while its rows are still read; existing read-only tests see no new messages |

## Status

Planned 2026-11-24. Implemented 2026-11-28 as 0.12.0 (untagged): every
phase; `make ci` (3912 tests) and `make test-mysql` (MySQL 8.4) pass.

| Deferred | Why | Where it would go |
|---|---|---|
| The console of the one connection bound to the project without a picker; renaming the console file with its connection | They need change 196 | 196 |
| SQL highlighting in a remote Glyph's scratch console | A scratch has no path to pick the language by | Later change if missed |
| Parameters (`:id`, `?`) asked before a run | Not asked for | Later change if asked |
| Query history | Open item of 078 | Later change |
| Attachments kept in the session file | Needs a session format change | Later change if missed |
