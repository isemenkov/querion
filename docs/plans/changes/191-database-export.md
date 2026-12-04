# Change 191 Implementation Plan — Database export (S60)

A result or a table written to a file as CSV, TSV, JSON or SQL
`INSERT`s, streamed page by page, so its size never matters.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [182](182-database-postgres.md) to
[187](187-schema-tree.md), [files.md](../../architecture/files.md)
(saving).

## Scope recap

In scope:

- **Commands**: `database_export` in a grid (its statement) or in
  the tree (the table). A picker of the format (`csv`, `tsv`, `json`,
  `jsonl`, `sql`), then a path prompt with the suggestion
  `<table or connection>.<ext>` in the project root. An existing file
  asks `y/n`.
- **Keys**: 078's table.
- **The statement runs again**, read to the end, in a session of its own
  with the grid's read-only rules; a statement that is not a plain query
  (no cursor path in 182's sense) is refused: `only queries can be
  exported`. An open transaction's uncommitted rows and
  temporary tables are not seen, and the message says so when the grid's
  session has a transaction open.
- **Whole values**: cells are not cut on this path; the helper formats
  and writes the file itself, so no row crosses the pipe.
- **Formats**: CSV per RFC 4180 with a header, NULL as empty and empty
  text as `""`; TSV with `\t`, `\n`, `\r`, `\\` escaped and NULL as `\N`;
  JSON as an array or one object per line, numbers as numbers when they
  are exact in JSON (64-bit integers and decimals past 2^53 as strings),
  JSON columns nested, binary as base64; SQL as multi-row `INSERT`s of
  100 rows in the connection's dialect, names quoted, generated columns
  left out, binary in the dialect's literal. A repeated column name is
  an error for JSON and SQL and allowed for the others.
- **File**: a temp file beside the target (`0600`, then the mode of the
  file replaced or the umask's), renamed when complete, so a stopped
  export leaves nothing; free space errors end it with the server side
  closed.
- **Progress** in the message every 500 ms: `exporting orders: 120 000
  rows`; done: `exported 1 204 331 rows to orders.csv (212 MiB)`.
  `database_cancel` stops it. One export per session, several at
  once over all.
- **Remote Glyph** (076): the file is written on this machine, the
  prompt says `local path:` and relative paths start at home.

Out of scope: import, dumps of whole schemas, compression, exports of
selected cells (184 copies those), XLSX, `COPY`.

## Sources of truth

- RFC 4180, RFC 8259; PostgreSQL `COPY` text format for TSV; literal and
  quoting rules of the three engines.
- `crates/glyph/src/file.rs` (temp and rename), `crates/glyph-db/src/`
  as of 190.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Runs again | Yes, in its own session | The grid holds cut cells and at most 200 000 rows; writing what it shows would lose data silently |
| Who writes the file | The helper | Rows stay off the pipe and the UI |
| Transaction | Own read-only one, so the file is one consistent snapshot on PostgreSQL and InnoDB | Pages read at different times would mix states |
| CSV writer | Own; `csv` 1.4.0 (Unlicense or MIT) in the tests, reading the output back | The crate quotes per writer, not per field, so it cannot write NULL as empty and empty text as `""` |
| Temp file | `tempfile` 3.27.0 (MIT or Apache-2.0), already in the lock | Exclusive create, `0600`, removed on every error and panic path, renamed by `persist` |
| Base64 | `base64` 0.23.1 (MIT or Apache-2.0) | Standard and fast for large binary cells; no reason to own one |
| NULL in CSV | Empty field, empty text quoted | The one convention PostgreSQL's `COPY CSV` reads back |
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph-db/src/export/` (`mod.rs`, `csv.rs`, `json.rs`,
`sql.rs`), `crates/glyph-db/tests/export.rs`.

Modified: `Cargo.toml`, `Cargo.lock`, `crates/glyph-db/Cargo.toml`,
`crates/glyph-db-protocol/src/message.rs`, `crates/glyph-db/src/`
(`session.rs`, `postgres.rs`, `mysql.rs`, `sqlite.rs`),
`crates/glyph-editor/src/` (`database.rs`, `database_grid.rs`,
`database_tree.rs`, `prompt.rs`, `picker/`),
`crates/glyph/src/database.rs`, `docs/architecture/` (`database.md`,
`editing-model.md`), `crates/glyph-config/src/default_keymap.toml`,
`docs/keymap.md`, `docs/roadmap.md`, `CHANGELOG.md`.

## Phase A — Formats

1. Writers over a stream of rows, pure apart from `Write`.

## Phase B — Export

1. Uncut reading per engine, file handling, progress, cancel.

## Phase C — Commands and docs

1. Picker, prompt, messages, remote Glyph.
2. Docs, changelog, version, roadmap, status; with this the steps of
   phase 6 are done and its exit (078: mutation run, only when the
   maintainer asks; risk review) is reported.

## Tests

- Writers: quoting, NULL, empty text, line breaks, Unicode, numbers at
  2^53, binary, repeated names; `proptest`: CSV, TSV and JSON parsed back
  give the cells.
- Round trips: each engine's table exported as SQL, run into an empty
  table, compares equal; CSV through `COPY` on PostgreSQL.
- A value over 64 KiB whole; a million generated rows with the helper's
  peak memory under 64 MiB; consistent while another session writes;
  cancel and a full disk (a small tmpfs) leave no file; overwrite asked;
  file mode kept.
- `make ci`, `make test-mysql`.

## Definition of done

- A million-row table exports in each format with flat memory on the
  three engines.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- MySQL text of floats and `BIT`, and SQLite values whose type differs
  from the column's, in SQL literals.
- A long read-only transaction on a production server; the message
  shows the time running.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Builds on `glyph-db` as of 190 | Landed before 190, on 189's code | 190 was still planned; export uses nothing of it (maintainer, 2026-12-04) |
| `base64` 0.23.1 | 0.22.1 | The version already in the lock, so no second copy in the tree (maintainer: "make the best") |
| SQL names a table | The selected table, else the one every column of the result comes from, else refused with a message naming the other formats | The plan did not say; an `INSERT` into a table nobody named would be guessed (maintainer: "make the best") |
| Binary in CSV and TSV unsaid | `\x` hex, PostgreSQL's form | `COPY` reads it back into `bytea`, the round trip the tests check; JSON keeps base64, SQL literals (maintainer: "make the best") |
| A full disk on a small tmpfs | A unit test whose sink fails with `ENOSPC` through a `Sink` trait | The dev container cannot mount a tmpfs unprivileged; the injected error runs everywhere, CI included (maintainer: "make the best") |
| Files: no editor module named | `crates/glyph-editor/src/database_export.rs`; also `request.rs`, `editor.rs`, `pickers.rs`, `lib.rs`, `commands.rs`, `crates/glyph/src/` (`app.rs`, `app/ssh.rs`, `activity.rs`, `paths.rs`), `docs/architecture/workspace.md` | The flow (picker, path check, replace question, messages) is its own state; the path is checked on a worker of the app; the dependency rows |
| `Exporting` with rows and bytes | Also the time running | The open risk of a long read-only transaction: the message shows it |
| `Request::DatabaseOpen` unchanged | Takes an `Access` | The export reopens a SQLite file read-only |
| Generated columns left out | Also PostgreSQL identity `ALWAYS` columns get `OVERRIDING SYSTEM VALUE` | Their exported values would be refused otherwise |
| A negative zero unsaid | Written quoted in SQL (`'-0'`) | As a bare literal it is the integer 0 and loses its sign in a float column |
| A million rows in each format on three engines | Every format on SQLite; CSV on PostgreSQL and MySQL/MariaDB, each with a write from another session during the export | The writers are the same for every engine; the engine part is the reading, which one format checks |
| No `glyph-ui` files | The three command palette snapshots re-recorded at the new command count | The `CI` run of 0.12.29 failed on them, still at the count before that change; this change moves the count again (maintainer: "make the best") |
| `accept_target` and `Database::request` grow by their new arms | The palette's command moved to `accept_command`; the SQLite open to `open_file`, and the run, export and schema arms share `start_run` | Both passed the lint's limit of 100 lines a function |
| `make ci`, `make test-mysql` | Narrow container runs; the full check is left to the `CI` workflow; MySQL 8.4 tests are `#[ignore]`d for `make test-mysql` | Project rule: no local `make ci` unless asked |

## Status

Planned 2026-11-24. Done 2026-12-04, 0.12.30 (untagged).

With this the steps of phase 6 (078) are done. Its exit: the mutation
run waits for the maintainer to ask; the risk review is in the report
of this change.

| Deferred | Why | Where it would go |
|---|---|---|
| Import | Not asked for | Later change if asked |
| Schema dumps, compression, XLSX | Not asked for | Later changes if asked |
