# Change 014 Implementation Plan — Missed mutants of the 2026-12-10 run

The full mutation run on `db4bc0d`
([48350223274](https://github.com/isemenkov/querion/actions/runs/48350223274))
tested 11 054 mutants: 9 694 caught, 1 213 unviable, 147 missed, no
timeouts. Reading each missed one showed missing tests, code left
without effect by the trims of changes 002 and 006, and five bugs the
missing tests hid, most of them in SQL completion. This change fixes
the bugs and settles all 147.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [testing.md](../../architecture/testing.md#mutation-testing),
[database.md](../../architecture/database.md#schema-completion),
[syntax.md](../../architecture/syntax.md).

## Findings

### Bugs

Each was reproduced on `db4bc0d` with a throwaway program calling
`querion_sql::context` or `querion_syntax::text_object`; `|` is the
cursor.

| # | Bug | Evidence | Mutants that led to it |
|---|---|---|---|
| B1 | PostgreSQL's `SELECT DISTINCT ON (…)` is read as a join's `ON`: after the next comma, select items become tables | `SELECT DISTINCT ON (a) b, \| FROM t` offers tables, not columns. `(SELECT DISTINCT ON (x) t.a, b + c, … FROM t) s` gives `s` no columns and the tables `b`, `case`, `x` | `context.rs:936`, the `ON` branch of `output`, never reached |
| B2 | `EXPLAIN` hides the statement after it | `EXPLAIN WITH a AS (…) SELECT \| FROM a`: no CTE, `a` is a plain table. `EXPLAIN INSERT INTO t (\|`: no column list. `EXPLAIN DELETE FROM a USING \|`: no tables | `391`, `719` |
| B3 | `WITH` anywhere but at the start is an alias or nothing | `INSERT INTO t WITH a AS (…) SELECT \| FROM a` and `CREATE TABLE n AS WITH …`: the target table gets the alias `with`, the CTE is unknown; `CREATE VIEW v AS WITH …`: the CTE is unknown; `FROM unnest(b) WITH ORDINALITY AS u`: the alias is `with`, not `u` | `391` |
| B4 | After `LEFT`, `INNER`, `FULL`, `NATURAL`, … columns and functions are offered, where only `JOIN` or `OUTER` fits | `SELECT * FROM t LEFT \|` is an expression | `414` |
| B5 | "Around function" in the body of a `CREATE TABLE`, `VIEW` or `FUNCTION` selects the body, not the statement, against [syntax.md](../../architecture/syntax.md) ("a statement as a function") | Around `b` in `CREATE TABLE t (a int, b text)` gives `(a int, b text)` | `object.rs:185` |

A sixth, small: an SQL comment line starting with `--[[` is taken for
Lua's long comment and does not join its neighbours (`object.rs:377`,
`389`, `392`). Phase C removes that code.

### The missed mutants

| Crate | Missed | Test | Simplify | Exclude |
|---|---|---|---|---|
| `querion-sql` (`context.rs`) | 55 | 37 | 17 | 1 |
| `querion-syntax` (`indent.rs` 20, `object.rs` 16, `parse.rs` 2) | 38 | 26 | 9 | 3 |
| `querion-config` (`dotenv.rs` 12, `url.rs` 8, `edit.rs` 5, `databases.rs` 4, `docker.rs` 4) | 33 | 22 | 9 | 2 |
| `querion-editor` (`commands.rs` 4, `database/mod.rs` 3, `completion.rs` 2, `command.rs`, `activity.rs`) | 11 | 11 | 0 | 0 |
| `querion-db-protocol` (`schema.rs`) | 8 | 8 | 0 | 0 |
| `querion-core` (`grapheme.rs`) | 2 | 0 | 2 | 0 |
| Total | 147 | 104 | 37 | 6 |

Why they were missed:

- `context.rs` is tested mostly through the place at the cursor, seldom
  through the tables and columns it gives.
- `indent.rs` and `object.rs` lost their Python, Lua and HTML tests
  with those grammars (002); the code paths stay in use for SQL.
- `limited` and `catalog` of the protocol, `Way::label`, `Way::address`
  and `TlsMode::name` are tested only from other crates, which a
  mutation run of their own crate does not see.

Also found: `.cargo/mutants.toml` still excludes mutants of files that
are gone (`block.rs`, `breadcrumbs.rs`, `code_block.rs`, `colors.rs`,
`inject.rs`, `layers.rs`) and of functions gone with them.

## Scope recap

In scope: B1–B5, tests or simplifications for the 141 mutants that can
be settled so, exclusions for the 6 that cannot change behaviour, and
the stale exclusions.

Out of scope: columns of a data-modifying CTE
(`WITH m AS (DELETE … RETURNING x)`), new completion features, caught
and unviable mutants, another mutation run.

## Sources of truth

- `missed.txt` of the run's `mutants.out` artifact; line numbers here
  are those of `db4bc0d`.
- PostgreSQL's `SELECT` (`DISTINCT ON`, `WITH ORDINALITY`), `EXPLAIN`,
  `INSERT`, `CREATE VIEW`; MySQL's and SQLite's `EXPLAIN` and `WITH`.
- `get_changed_ranges.c` of tree-sitter: `ts_range_array_add` merges
  touching ranges and drops empty ones.
- `tree-sitter-sequel` 0.3.13, `grammar/`.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core | Fixes of what completion and text objects already promise |
| One change | One, a phase per area | One run, one list to settle; each phase can be reviewed alone |
| Test, simplify or exclude | A test when behaviour differs; simpler code when the mutated part has no effect; `exclude_re` with its reason only when the code must stay | The rule of `testing.md` |
| B1 | `ON` right after `DISTINCT` stays in the select list | `output` already skips `DISTINCT ON (…)` |
| B2 | The word that names a statement is the first statement word (`select`, `insert`, `delete`, `with`, …) after `EXPLAIN` and its options | Options differ per engine (`ANALYZE`, `VERBOSE`, `QUERY PLAN`, `FORMAT=TREE`); a list of them would age |
| B3 | `WITH` opens CTEs at a statement's start, after the `AS` of a `CREATE`, and after the table or columns of an `INSERT`; elsewhere it is never an alias, and `WITH ORDINALITY` leaves the alias to come | The places the engines take it |
| B4 | After a join word that follows a table, keywords are offered | `JOIN` and `OUTER` are keywords; `left(` in expressions stays as it is |
| B5 | The `CREATE` patterns in `sql/textobjects.scm` capture the whole statement as around and the body as inside in one match | As the key and value patterns do; "inside" then also works from the words before the body |
| Lua long comments | Removed (`long_bracket`, and the one-line check only they needed) | No kept grammar has them, and they break `--[[` in SQL |
| `@indent.tag` and the named-delimiter check | Kept, its mutant excluded | `syntax.md` keeps the indent engine on purpose |
| Columns of a vertical motion | `vertical_motion`, `row_motion` and `screen_row_motion` share one helper that says whether the ranges stayed apart and in which order | Three copies of the code, of which only one is tested |
| Checking the new tests | Each is run once against its mutant, applied by hand | No mutation run inside plans; the next due run confirms |
| Version bump | Next patch (untagged) | Fixes and tests, before 1.0 |

## Files created / modified

Modified:

- `crates/querion-sql/src/context.rs`, `tests/context.rs`
- `crates/querion-syntax/src/` (`indent.rs`, `object.rs`, `parse.rs`),
  `queries/sql/textobjects.scm`
- `crates/querion-config/src/` (`databases.rs`, `docker_tests.rs`),
  `src/databases/` (`dotenv.rs`, `dotenv_tests.rs`, `edit.rs`,
  `url.rs`, `url_tests.rs`)
- `crates/querion-db-protocol/src/schema.rs` (tests)
- `crates/querion-editor/src/commands.rs`, `src/completion.rs` (tests),
  `tests/` (`activity.rs`, `database_console.rs`, `database.rs`,
  `motions.rs`, `pages.rs`, `schema_completion.rs`)
- `crates/querion-core/src/grapheme.rs`
- `.cargo/mutants.toml`
- `docs/architecture/` (`database.md`, `syntax.md`), `docs/roadmap.md`,
  `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock`

## Phase A — SQL completion bugs (B1–B4)

Fix B1–B4 in `Query::keyword`, `Query::cte_token` and
`Scan::name_token`, each with the statements of the table above as
tests, plus what must not change: `WITH ROLLUP`, `IS DISTINCT FROM`,
`left(…)`, a join's `ON`, `CREATE INDEX … ON`. One test in
`schema_completion.rs` shows B1 through the completion menu.

## Phase B — The rest of `context.rs`

Simplify:

| Where | What |
|---|---|
| `open`, `expression` | Drop `n + 1 < end`: a word after `(` is always before its `)` (9 mutants) |
| `open` | Drop `n > 0`: an alias has a token before it |
| `names_in` | Step over a group the way `expression` does (2) |
| `token` | Drop the comma's two guards: an empty item gives no column, and a table wanted already stays wanted (2) |
| `output` | Drop the check of `ON`'s kind: `keyword` gives words only (3) |

Test (expected results are those of `db4bc0d`):

| Mutants | Statement | Expected |
|---|---|---|
| `829`–`849` | `SELECT * FROM a WHERE (x = 1 AND y IN (SELECT \| FROM b))` | `b`, and `a` one query out |
| `650` | `SELECT * FROM (\| SELECT 1) s` | keyword |
| `790` | `SELECT * FROM (SELECT a FROM t) s (\|` | nothing |
| `719`, `720` | `SELECT a INTO b (\|` | expression |
| `371`, `378` | `WITH a SELECT \|`, `WITH a AS SELECT \|`, `WITH x AS MATERIALIZED (SELECT 1) INSERT INTO t (\|` | expression, expression, `t`'s columns |
| `413` | `SELECT \| FROM a LEFT JOIN b ON true` | `a` and `b` without aliases |
| `419`, `420` | `FROM ONLY t`; on SQLite `FROM t only`, `FROM t lateral` | `t`; aliases `only`, `lateral` |
| `442` | MySQL: `… ON DUPLICATE KEY UPDATE \|` | expression |
| `448`, `453` | `DROP TABLE a, \|`; `ORDER BY a DESC, \|` | table; expression |
| `477` | `FROM (SELECT a FROM t SELECT b FROM u) s` | column `a` |
| `935`–`971` | Subqueries with `DISTINCT t.a, b`, `DISTINCT ON (x) t.a`, `DISTINCT *`, `a + b`, `x + *`, `CASE … END` | `a`, `b`; `a`; all; no column for the last three |
| `138`, `146` | `SELECT a /* b */\|`, `SELECT 'a'\|` | expression |
| `98`, `250`, `815` | `quote_name("user_id2")`; `FROM "a""b"`; `INSERT INTO t (a, (b), \|` | unquoted; `a"b`; only `a` listed |

Exclude: `statement_tokens`' `+ 1` (the semicolon kept in front reads as
nothing).

## Phase C — `querion-syntax`

- B5 in `textobjects.scm`, with around and inside tested for each kind
  of `CREATE`, from the body and from the words before it.
- `object.rs`: remove the Lua code; `own_line_comment` is a marker with
  only blanks before it. Tests: a comment after code does not join the
  next line from either side (SQL, TOML), block comments do not join, a
  `/* */` above a `//` (JSON) does not, a blank line parts two
  comments, `--[[` joins. `shrink` never gives an empty range
  (`{"a": }`, whose value the parser makes up). An empty range between
  two arguments takes the smaller one, the first of two equal ones.
- `parse.rs`: `changed_bytes` returns tree-sitter's ranges as they are.
- `indent.rs` tests: a call's `(` inside a subquery over several lines
  indents from the call's line; spaces and tabs before and after the
  cursor, a comment after it, the text's end without a line break; text
  after the cursor gives no header; a cursor right before `(`; blanks
  between the cursor and a closing bracket, on its own line and not.
- Exclude: `delimited`'s first `||` (every `@indent` node of the kept
  grammars opens and closes with unnamed tokens), `between_brackets`'
  `||` (an SQL body that opens with a bracket closes with one),
  `skip_whitespace`'s `<` (its callers' end is a token's start).

## Phase D — `querion-config`

- `dotenv.rs`: `quoted` gives the text after the closing quote instead
  of a byte count, so the arithmetic of 7 mutants goes. Tests: the line
  number of an error after one-line and multi-line quoted values, names
  that are none (`1A`, `A-B`) and one that is (`_A`), port 0 refused.
- `url.rs`: drop the `/` arm of `sqlite`, which the next one covers.
  Tests: 65 536 bytes are read and 65 537 refused (literal values),
  text after `[::1]`, `socket` on PostgreSQL named as not taken, port 0
  refused.
- `databases.rs`: drop `ssh_given`; a missing host without ssh is an
  error already. Test: every `TlsMode::name`.
- `edit.rs` tests: `docker-password = false` is written and `true` is
  not; comments kept from a removed connection go to the next one in
  the file when `[connections]` comes after both. Exclude `next_table`'s
  `>=` and `<=`: no two tables have one position.
- `docker_tests.rs`: `Way::label` and `Way::address` of each way; a
  container with a project but no service goes by its name.

## Phase E — Protocol, editor, core

- `schema.rs`: `limited` at 5 000 and 5 001 entries; `catalog` at
  50 000 columns and one more (literal values).
- `commands.rs`: the shared helper of the three motions. Tests over
  wrapped rows and for page motions: the column is kept across a short
  line, and lost when cursors merge on one.
- `accept_edits`: another cursor at the text's very start, with the
  primary word further on.
- `Editor::loader` shows a started activity; a statement sent and not
  answered makes the console and the session busy, one that ended does
  not; an export is named after the result's table, and after the
  connection when the columns are of two tables or of two schemas.
- `grapheme.rs`: drop the second condition of the chunk lookup; at the
  text's end it looks up the last chunk once more.

## Phase F — Exclusions and docs

- `.cargo/mutants.toml`: the 6 new entries; the entries of files and
  functions that are gone removed. Columns in the remaining `indent.rs`
  and `context.rs` entries checked after the edits.
- `database.md` (schema completion: `DISTINCT ON`, `EXPLAIN`, `WITH`),
  `syntax.md` (text objects of `CREATE`, comments, changed ranges),
  changelog, version, roadmap, Status.

## Tests

- Narrow runs in the container: `cargo nextest run -p <crate>` for each
  crate above, `cargo clippy -p <crate>`, then `make lint`.
- Every new test is run once against the mutant it is for and must
  fail.
- The full check is the `CI` workflow.

## Definition of done

- B1–B5 fixed with tests.
- Each of the 147 mutants has a test that fails on it, is gone with its
  code, or is excluded with a reason; Status says which where it
  differs from the tables here.
- No entry of `.cargo/mutants.toml` names a file or function that is
  gone.
- Version raised one patch step, `Cargo.lock` updated, `CHANGELOG.md`
  section `## [x.y.z] - YYYY-MM-DD (untagged)` with the Fixed entries.
- Docs, roadmap row and Status filled; `CI` passes on the commit.

## Open risks to watch during implementation

- B2 and B3 touch how every statement is read. The existing tests and
  the two "never panic" properties must pass unchanged.
- B5 changes what "inside function" gives from the words before a body:
  the body instead of nothing.
- A mutant called equivalent may not be: when a simplification changes
  a test's result, stop and add the test instead.
- Change 013 also edits `querion-core` and the version files; whichever
  lands second takes the next version.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| B4: keywords after a join word that follows a table | A `Want::Join` state for it; the arm keeping a wanted table after a join word dropped | `Join` keeps `OUTER` after `LEFT` and leaves aliases alone; no statement puts a join word where a table goes |
| `names_in` steps over a group the way `expression` does | It counts bracket depth | Stepping to the group's `)` left `close - 1` equivalent: it lands inside the group too |
| `WITH` that opens CTEs sets no table wanted | `want` left as it is | The CTE's name, `AS` and body read before `want`, so setting it changed nothing |
| `parse.rs`: `changed_bytes` as tree-sitter gives its ranges | Also a property test that they come sorted, apart and not empty | The removed code was the only check of that; now a test holds it |
| Five bugs (B1–B5) | A sixth, B6: once a grid had rows, `database_export` named the file after the session, never after the table all columns come from as `database.md` says; `Run::common_table` read the run's columns, which the first rows take away. It now reads the grid's columns. Approved during implementation | Found by the test for the `common_table` mutants |
| Each new test run once against its mutant | A script applied every mutant of the tables, and of the new code, to the source and ran the crate's tests | Same check, repeatable; no mutation run |

## Status

Implemented in 0.4.9 (untagged); `CI` pending.

All 147 settled as the tables say, except where Deviations differ:
each mutant of the tables, and of the new code, was applied to the
source and the crate's tests run against it; every one fails a test
but the six excluded ones, which pass, as their exclusions say.
`names_in`'s two are settled by a test (`INSERT INTO t (a, ((b), c),
d, |`) and the depth count, not by stepping over the group. The editor
test `objects::syntax_objects` expected B5's old "around function" and
now expects the whole statement. B6 fixed with a test of four column
sets. `.cargo/mutants.toml` lost 49 entries of `block.rs`,
`inject.rs`, `layers.rs`, `breadcrumbs.rs`, `colors.rs`,
`code_block.rs` and their functions, and gained the six.

| Deferred | Why | Where it would go |
|---|---|---|
| Columns and names of data-modifying CTEs (`WITH m AS (DELETE … RETURNING x)`) | A new feature, not a missed test | Its own change |
| A mutation run that confirms the result | Runs need approval and are not part of plans | The next due run |
