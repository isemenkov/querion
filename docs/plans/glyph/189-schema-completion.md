# Change 189 Implementation Plan — Schema-aware completion (S58)

Tables, columns, functions and keywords in consoles and bound SQL
documents, from the schema cache, with aliases resolved in the statement
being typed.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [133](133-buffer-words.md) (menu sources),
[186](186-sql-console.md) and [187](187-schema-tree.md) (schema cache),
[editing-model.md](../../architecture/editing-model.md#popups).

## Scope recap

In scope:

- **Source**: `completion::Source::Database`, after path entries and
  before a server's items and words. A word equal to one of its labels
  is left out, as for a server's. A document bound to no connection
  behaves as today.
- **What is offered**, by the place in the statement under the cursor:
  - after `FROM`, `JOIN`, `INTO`, `UPDATE`, `TABLE`: schemas, tables,
    views, CTE names;
  - after `name.`: the columns of the table or alias, the tables of the
    schema;
  - in an expression: columns of the statement's tables (those of the
    innermost query first), then functions, then keywords;
  - `JOIN … ON`: the foreign-key condition between the joined tables as
    one item, when there is exactly one;
  - `INSERT INTO t (`: the table's columns not listed yet.
- **Aliases**: from the tokens of the statement: `FROM t a`, `t AS a`,
  subqueries and CTEs with their output names when they are plain
  columns, `UPDATE`/`DELETE` targets, correlated outer queries. An
  unfinished statement resolves what is there.
- **Names** are inserted as the dialect needs: quoted when they are
  keywords or not plain, schema-qualified when the search path does not
  hold the schema.
- **Looks**: kind tags and icons of the existing kinds (class for tables,
  field for columns, function, keyword); the detail is the column type
  or the table's schema; documentation is the object's comment.
- **Trigger**: typed word chars and `.` under the `auto-completion` rules,
  `C-x` at once. Items come at once from the cache, on the UI thread; at
  most 200 per menu.
- **Cache filling**: binding a document asks for the search path's
  tables and columns (one query per schema, 50 000 columns at most) in
  the tree's session; an object missing from the cache is asked for once
  by name. Functions and keywords come with the first answer (keywords
  from the server where it lists them, `pg_get_keywords()`,
  `information_schema.KEYWORDS`; SQLite's a constant list). While
  loading the menu shows what is there, then is ranked again.
- **Refresh**: 187's refresh, the DDL mark, and reconnecting.

Out of scope: checks and diagnostics before running, signature help,
hover on names, SQL in other languages, completion from `.sql` files
with no binding.

## Sources of truth

- `crates/glyph-editor/src/completion.rs`, `popup.rs`
  (`popups_typed`, `popups_edited`, `Menu`), `words.rs` as the pattern of
  a source without a server; change 133's tests.
- PostgreSQL `search_path` and quoting; MySQL and SQLite identifier
  rules.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Own source, no server | Yes | 078: one connection and credential setup |
| Context from tokens | `glyph-sql`'s tokens of the statement, not the tree | The statement being completed is nearly always broken; the tree's shape around the error is not stable. Same reason as 186's splitting |
| On the UI thread | Yes, over indexes built when the cache changes (on a worker) | No wait while typing; ranking 200 of 50 000 names was measured in 133 |
| Columns before keywords | Yes | Keywords are typed from memory |
| Join condition | Only when one foreign key fits | A wrong guess is worse than none |
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph-sql/src/context.rs` (place, tables, aliases),
`crates/glyph-editor/src/schema_complete.rs`.

Modified: `crates/glyph-editor/src/` (`completion.rs`, `popup.rs`,
`schema.rs`, `database.rs`), `crates/glyph-db/src/introspect/`,
`crates/glyph-db-protocol/src/message.rs`, `crates/glyph/src/database.rs`,
`crates/glyph-bench/benches/popups.rs`, `docs/architecture/`
(`database.md`, `editing-model.md`), `docs/roadmap.md`, `CHANGELOG.md`.

## Phase A — Context

1. Place and tables of a statement at a char, per dialect.

## Phase B — Cache

1. Bulk reads, index, keywords, functions, missing objects.

## Phase C — Menu

1. The source, quoting, join item, ranking, triggers.
2. Docs, changelog, version, roadmap, status.

## Tests

- Context, as text with a cursor mark → place and tables: every clause,
  nested queries, CTEs, unions, unfinished statements, strings and
  comments (nothing offered), quoted aliases, each dialect; `proptest`:
  never panics on cut statements.
- Items: aliases, ambiguous columns qualified, quoting round trip against
  the engines, `INSERT` lists, join condition with none, one and two
  keys.
- Menu: order with words, no binding as before, a late cache answer,
  stale answers, several cursors.
- Bench: menu open with 50 000 columns under 2 ms.
- `make ci`, `make test-mysql`.

## Definition of done

- In a bound document the menu offers the right names at the places
  above on the three engines.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- Reading all columns of a large schema can be slow on a remote server;
  it is one query per schema and cancelled when the document closes.
- The order of sources changes for SQL documents with a language server
  of the user's own; both show, the database's first.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Indexes built on a worker | Built on the UI thread when an answer lands | Maintainer: "make the best". Measured 1.3 ms for 50 000 columns, once per read; no second copy of the cache or a round trip to a worker |
| Functions and keywords with the names read | A `Names` read first (search path, schemas, functions, keywords), then one `Catalog` read per schema | The catalog reads need the search path |
| Missing count of a cut read | `Catalog::truncated`, a flag | Only whether a missing table may exist matters |
| — | Nothing offered inside a quoted name | Its text is not a name yet; quoting is done by the item |
| — | A missing table is asked for only when its schema was read in part | A whole read already says it does not exist; DDL reads again |
| Bench in `benches/typing.rs` | `benches/popups.rs` | The completion benches live there |
| `make ci` | Narrow checks in the container and `make lint`; the full check is the `CI` workflow | Project rule: no local `make ci` unless asked |

## Status

Planned 2026-11-24. Done 2026-12-03 in 0.12.27 (untagged).

| Deferred | Why | Where it would go |
|---|---|---|
| Hover and signature help from the schema | Not asked for | Later change if asked |
| Unknown names marked before running | Not asked for | Later change if asked |
