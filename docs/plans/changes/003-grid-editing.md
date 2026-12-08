# Change 003 Implementation Plan — Editing cells (S59)

Change, add and delete rows of a table in its grid. Changes wait, are
shown as the statements they become, and are applied together in one
transaction, or dropped.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on Glyph changes [184](../glyph/184-result-grid.md), [186](../glyph/186-sql-console.md)
(transactions, questions) and [187](../glyph/187-schema-tree.md) (keys).

## Scope recap

In scope:

- **Which grids**: one table's rows, where every column comes from one
  base table (`origin` of 180), the whole primary key (else a unique key
  of `NOT NULL` columns) is among them, and the connection is not
  read-only. Otherwise the first edit says why: `the result has no key
  of <table>`, `columns of two tables`, `<name> is read-only`,
  `<column> is computed`. SQLite tables without a key use `rowid` when
  it was selected; views and tables without a key are refused.
- **Commands** (keys: 078's table, the cell and row ones in
  `[database-grid]`): `database_cell_edit` (a prompt with the
  whole value; a value of several lines opens a scratch document, saved
  back by `:w`), `database_cell_null`, `database_cell_default`,
  `database_row_add`, `database_row_copy`,
  `database_row_delete` (toggles), `database_revert` (the
  selection's rows) and `_revert_all`.
- **Pending changes** are kept with the grid, never sent: changed cells
  drawn on `grid-changed`, added rows on `grid-added`, deleted ones on
  `grid-deleted` and struck through with a line in the text color (new
  `[ui]` theme keys, drawn by `querion-ui`'s grid); the tab shows `●`. Closing the grid,
  running the console again or quitting with pending changes asks
  first. Undo inside the grid is `database_revert`.
- **Review**: `database_changes` opens a read-only SQL document with
  the statements that will run, in order: deletes, updates, inserts.
- **Submit**: `database_submit` asks `apply 2 updates, 1 delete to
  shop.orders? y/n`, then runs them:
  - with a transaction open in the grid's session, there, under a
    savepoint, and the transaction stays open (the user commits it, and
    the question says `not committed yet`);
  - otherwise in one transaction of a session opened for the submit,
    committed at the end: the question is the request to commit, and
    says so. The grid's reading goes on meanwhile. Temporary tables,
    which other sessions do not see, use the grid's session.
  - Names are always schema-qualified from `origin`.
  - Each statement must change exactly one row. 0 rows: `row changed or
    deleted on the server since it was read`; any error or wrong count
    rolls back to the start and leaves the changes pending, the failing
    row marked.
  - After success the changed and added rows are read back by key.
- **Statements** are parameterised, values bound as text with the
  column's type cast where the engine needs it. An `UPDATE` sets changed
  columns only and its `WHERE` has the key and the old value of each
  changed column (`IS NOT DISTINCT FROM`, `<=>`, `IS`), so another
  session's change is not overwritten. Types whose text does not compare
  equal to itself (floats, `json` of PostgreSQL) compare by key only, and
  the review marks them.
- **Cut values** (over 64 KiB) and binary cells cannot be edited, nor
  rows whose key is one.
- **Protocol**: `Apply { session, run, apply }` with typed changes; the
  helper builds the statements. `Review { run, engine, apply }` is
  answered by the same builder on the helper's reader thread, without a
  session, so what is shown is what runs. A column's `Origin` says the
  size of the key it is part of, so a result with only part of the key
  is told apart.

Out of scope: editing results of joins, bulk paste, binary values,
foreign-key pickers. On MySQL a submit inside the grid's own
transaction stops the rows still being read first.

## Sources of truth

- PostgreSQL `IS NOT DISTINCT FROM`, `RETURNING`; MySQL `<=>` and
  `CLIENT_FOUND_ROWS` (matched against changed rows); SQLite `IS`,
  `rowid`, `changes()`.
- `tokio-postgres` text parameters (`query_typed` with unknown or text
  type and a cast), `mysql_async` `exec`, `rusqlite` binding.
- DataGrip: pending changes, submit, revert.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Nothing sent before submit | Yes | 078: reviewed commit |
| Old values in `WHERE` | Yes | Without it a submit silently undoes someone else's change |
| Exactly one row | Checked per statement; MySQL with `CLIENT_FOUND_ROWS` (`client_found_rows` of the driver) | A key that is not one is caught before commit. MySQL else reports 0 for a value set to itself |
| Where it commits | Own transaction unless one is open | Two submits inside a user's open transaction must not commit its other work |
| Editing in a prompt | Yes, document for several lines | The grid's text is read-only and padded; a text edit inside it would move the other cells |
| Statement builder | In the helper, used for review and for running | Two builders would drift |
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Pending rows drawn | `grid-changed`, `grid-added`, `grid-deleted` in `[ui]` (cell tints), deleted rows struck by `querion-ui`'s grid (maintainer, 2026-12-08: "make the best") | `diff-*` were git's scopes and `CellStyle::Struck` the language server's deprecated names, both gone with 002 and 006; the grid's own names say what they color |
| Unique key fallback | `Origin::key` is the primary key's, else the first unique key of `NOT NULL` columns; `Origin::key_size` its column count | The editor tells a whole key from part of one without a schema read |
| Values and reading back | PostgreSQL: text-format parameters typed by the server, `RETURNING` through each type's output function; MySQL: prepared statements, rows read back by key through a prepared `SELECT`, its values written as the text protocol writes them; SQLite: text bound, `RETURNING` | Read-back cells look as the grid's own; no statement text holds a value; a key in a user variable would meet `Illegal mix of collations` on string keys |
| Session of a submit | The grid's when its transaction is open or the table is temporary; else one of its own, with the connection's access, closed after | A tree's grid reads in a read-only session; a user's open transaction is never committed by a submit |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/querion-editor/src/database/edit.rs`,
`crates/querion-editor/src/database/review.rs`, `crates/querion-db/src/apply.rs`,
`crates/querion-db/src/apply/tests.rs`, `crates/querion-editor/tests/database_edit.rs`,
`crates/querion-db/tests/apply.rs`.

Modified: `crates/querion-db-protocol/src/message.rs`,
`crates/querion-db/src/` (`session.rs`, `engine.rs`, `answers.rs`,
`postgres.rs`, `mysql.rs`, `sqlite.rs`),
`crates/querion-editor/src/database/` (`grid.rs`, `mod.rs`, `runs.rs`,
`console.rs`), `crates/querion-editor/src/` (`prompt.rs`, `request.rs`,
`commands.rs`, `editor/keys.rs`, `editor/prompts.rs`,
`editor/documents.rs`), `crates/querion-config/src/theme.rs`,
`crates/querion-config/themes/dark.toml`, `crates/querion-ui/src/`
(`grid.rs`, `pane.rs`, `tab_bar.rs`), `crates/querion/src/` (`database.rs`,
`app/input.rs`), `docs/keymap.md`, `docs/architecture/`
(`database.md`, `ui.md`, `config.md`),
`crates/querion-config/src/default_keymap.toml`, `docs/roadmap.md`,
`CHANGELOG.md`.

## Phase A — Changes

1. Which grids can be edited, pending model, drawing, revert.

## Phase B — Apply

1. Builder and runner per engine, savepoints, counts, reading back.

## Phase C — Commands and docs

1. Prompts, review, submit, close and quit questions.
2. Docs, changelog, version, roadmap, status.

## Tests

- Editable or not: each reason above, composite keys, quoted names,
  same-named columns, generated and identity columns, `rowid`.
- Apply per engine: update, insert with defaults, delete, NULL to value
  and back, empty text against NULL, changed elsewhere, deleted
  elsewhere, constraint error in the third statement leaves nothing
  applied, savepoint inside an open transaction keeps earlier work and
  commits nothing, key changed by the edit, odd names and values with
  quotes (no statement text ever holds a value).
- Review equals what ran (the server's log in PostgreSQL's test).
- Closing, re-running, quitting and a lost helper with pending changes:
  asked or kept, nothing applied.
- Locally: the touched crates' tests, `make lint`, `make test-mysql`;
  the full check is the `CI` workflow.

## Definition of done

- Rows of a keyed table are edited, reviewed and submitted on the three
  engines; a conflict or an error applies nothing.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, the `CI` workflow passes on `master`.

## Open risks to watch during implementation

- Text rendering and casting must round-trip (timestamps with zones,
  arrays, `bit`); a type that does not is refused rather than guessed.
- Triggers that change other columns or rows: reading back shows the
  row's own.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| No new dependency | `bytes` 1.12.1 in `[workspace.dependencies]`, used by `querion-db` | `postgres-types`' `ToSql`, which the text-format parameters implement, writes into its `BytesMut`; already in the tree through `tokio-postgres`, so no new package ([workspace.md](../../architecture/workspace.md#dependencies)) |
| PostgreSQL values through `query_typed` with casts (Sources of truth) | Text-format parameters the server types from the statement | No type name to cast to is guessed; arrays, `bit` and zones round-trip as the server reads its own text (Decisions row "Values and reading back") |
| On MySQL a submit in the grid's own transaction stops its unread rows | On every engine | One session runs one statement at a time on each engine; the result is closed as a later statement closes it |
| Running the console again with changes asks first | The grid with changes stays open (`kept the result with changes not submitted`) | The new result is already there when old grids close; keeping the grid loses nothing and needs no question |
| The failing row marked | The cursor goes to it and the message names it (`(row <n>)`) | The changes stay as they were drawn; a mark of its own would need a fourth tint for one message |
| Files: `database/review.rs`; `editor/documents.rs` modified | The review is in `database/edit.rs`; the close question is asked from `console.rs`'s `close_asks`, `documents.rs` untouched; `format.rs` (`:w` of a value) and the theme in `querion-config/src/config.rs`, `querion/src/app/config.rs` changed as well | The review is a request and one document, about 40 lines beside the submit that builds the same changes; `close_asks` is where closing already waits for questions |
| Keys from 078's table | `c`, `r`, `R`, `o`, `O`, `d`, `u`, `U` in `[database-grid]`; `space q v`, `space q s` | 078 named the commands, not free keys of Querion's keymap; these were free in the grid |

## Status

Planned 2026-11-24. Implemented 2026-12-08 as 0.4.4 (untagged).
Locally: the tests of `querion-db`, `querion-db-protocol`,
`querion-editor`, `querion-config`, `querion-ui` and `querion` pass,
`make test-mysql` passes (28 tests, 5 of them of this change), `make
lint` passes; the full check is left to the `CI` workflow.

| Deferred | Why | Where it would go |
|---|---|---|
| Binary and cut values | Need whole-value reads | Later change if asked |
| Pasting a block of cells | Not asked for | Later change if asked |
