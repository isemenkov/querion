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
  drawn in `diff-changed`, added rows in `diff-added`, deleted ones in
  `diff-deleted` with the struck line picker cells have
  (`CellStyle::Struck`, its drawing shared); the tab shows `●`. Closing the grid,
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
- **Protocol**: `Apply { session, changes }` with typed changes; the
  helper builds the statements. The review text comes from the same
  builder, so what is shown is what runs.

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
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/querion-editor/src/database_edit.rs`,
`crates/querion-db/src/apply.rs`, `crates/querion-editor/tests/database_edit.rs`,
`crates/querion-db/tests/apply.rs`.

Modified: `crates/querion-db-protocol/src/message.rs`,
`crates/querion-db/src/` (`postgres.rs`, `mysql.rs`, `sqlite.rs`),
`crates/querion-editor/src/` (`database_grid.rs`, `database.rs`,
`prompt.rs`, `commands.rs`, `editor.rs`), `crates/querion-ui/src/grid.rs`,
`crates/querion/src/database.rs`, `docs/keymap.md`, `docs/architecture/`
(`database.md`, `ui.md`, `editing-model.md`),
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
- `make ci`, `make test-mysql`.

## Definition of done

- Rows of a keyed table are edited, reviewed and submitted on the three
  engines; a conflict or an error applies nothing.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- Text rendering and casting must round-trip (timestamps with zones,
  arrays, `bit`); a type that does not is refused rather than guessed.
- Triggers that change other columns or rows: reading back shows the
  row's own.

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Planned 2026-11-24.

| Deferred | Why | Where it would go |
|---|---|---|
| Binary and cut values | Need whole-value reads | Later change if asked |
| Pasting a block of cells | Not asked for | Later change if asked |
