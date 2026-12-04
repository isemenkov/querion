# Change 185 Implementation Plan — SQL language (S55a)

SQL files get a language: the Tree-sitter grammar, highlights, text
objects, indentation and symbols. The console of change
[186](186-sql-console.md) is built on it. S55 is split because the
language is useful with no database at hand.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [032](032-tree-sitter-highlighting.md),
[120](120-go-python-lua-php-js-ts.md) (adding languages),
[syntax.md](../../architecture/syntax.md).

## Scope recap

In scope:

- **Grammar** `sql` (`tree-sitter-sequel` 0.3.13, `LANGUAGE`), file types
  `sql`, `psql`, `mysql`, `pgsql`, `ddl`, `dml`; comment markers `--` and
  `/* */`; no language server.
- **Queries**: highlights (the crate's, if they pass Glyph's precedence
  test, else Glyph's own), text objects (statement as `function`, column
  definition and argument as `parameter`, comment), indents (parens,
  `CASE … END`, `BEGIN … END`), symbols (tables, views, functions,
  procedures, triggers, indexes), code blocks.
- **Built-in language** in `default_languages.toml`, indent 4 spaces.
- **Binary size and build time** measured before and after. The
  generated parser is 47 MB of C (32 966 states), several times any
  grammar Glyph has; the gate below decides.

Out of scope: an SQL server, formatting, one grammar per dialect, SQL in
other languages' strings (an open item of 078).

## Sources of truth

- `tree-sitter-sequel` 0.3.13 (MIT, language version 15): `grammar.js`,
  `node-types.json`, `queries/`.
- `crates/glyph-syntax/src/grammar.rs`, `queries/` of the other
  languages; change 120's phases and tests.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core | Languages have been core (120–123), and so is phase 6 (078) |
| Grammar | `tree-sitter-sequel` | Covers the dialects of PostgreSQL, MySQL and SQLite permissively. `tree-sitter-postgres` 19 is exact but PostgreSQL only and its 17 061-state parser would not replace a second grammar for the others; `tree-sitter-sql` is from 2021 |
| Size gate | Kept if the release binary grows by at most 8 MiB and a clean `glyph-syntax` build by at most 60 s; else stop and ask, with the numbers | The parser is unusually large; the numbers are not known before building |
| Parse errors | Highlight what parses, no error marks | Dialect gaps give error nodes in correct SQL |
| Version bump | Next patch, untagged | New feature, backwards compatible |

## Files created / modified

Created: `crates/glyph-syntax/queries/sql/` (`highlights.scm` if needed,
`textobjects.scm`, `indents.scm`, `symbols.scm`, `blocks.scm`),
`crates/glyph-syntax/tests/fixtures/sql/`.

Modified: `Cargo.toml`, `Cargo.lock`, `crates/glyph-syntax/Cargo.toml`,
`crates/glyph-syntax/src/grammar.rs` and the matches on `Grammar`,
`crates/glyph-config/src/default_languages.toml`,
`crates/glyph-editor/src/file_icon.rs` if `sql` has no icon,
`docs/architecture/` (`syntax.md`, `config.md`, `workspace.md`),
`docs/roadmap.md`, `CHANGELOG.md`.

## Phase A — Grammar and gate

1. Add the crate, the `Grammar` variant and loading; measure size and
   build time; stop if over the gate.

## Phase B — Queries

1. Highlights with the precedence test, objects, indents, symbols,
   blocks, each on fixtures of the three dialects.

## Phase C — Language and docs

1. Built-in language, docs, changelog, version, roadmap, status.

## Tests

- The test loading every grammar and compiling its queries covers it.
- Fixtures per dialect: keywords, strings, numbers, comments, functions,
  types, dollar-quoted bodies, backquoted names; objects inside and
  around; indentation in parens, `CASE` and `BEGIN`; symbols.
- A 1 MiB dump file: parse time and an edit's reparse time recorded; a
  long `INSERT` line does not stall typing (bench).
- `make ci`.

## Definition of done

- `.sql` files highlight, indent and outline; the measured costs are in
  `workspace.md`.
- Version, changelog (**Added**), docs, roadmap row and status filled,
  `make ci` passes.

## Open risks to watch during implementation

- Reparse after an edit in a file with many errors can be slow; the
  bench decides whether a size cap is needed.
- The mutation and clean-build times of `glyph-syntax` grow with the
  parser's C build.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Size gate: at most 8 MiB more release binary, else stop and ask | +12.8 MiB (37 429 264 to 50 837 832 bytes); asked, and the maintainer kept the grammar if it was the best option. Grammars loaded at run time as `.so` files were compared: the same 13.4 MB of tables on disk and in lazily mapped pages, the same 723 KB compressed in the package, plus `unsafe` loading, ABI checks and packaging. Kept compiled in | The parse tables are the cost wherever they live; only optional or user-installed grammars would save it, a feature of its own (change 032's deferral) |
| Indent 4 spaces in `default_languages.toml` | No key: languages have none; the indent unit is detected from the text, four spaces by default | Already what the plan asked for |
| Fixtures of the three dialects with `BEGIN … END` bodies | Fixtures parse without errors (a test asks it of every sample); MySQL procedure bodies with `;` and SQLite trigger bodies, which the grammar does not parse, are in `gaps.sql`, tested for highlights | Dialect gaps of the grammar |
| `file_icon.rs` if `sql` has no icon | Also `glyph-ui/src/icons.rs` (the glyph, `seti-db` U+E64D) and `docs/architecture/ui.md`; the `config` color group, no new theme key | The icon's glyph lives in the UI crate; a new color key would widen config and themes |
| Symbol details | `column_definitions`, `function_body`, `procedure_body` end a detail; views have none (their text before the query is `AS`), in `symbol.rs` | Without them a table's detail was `(` and a function's its whole body |
| Bench: edit then highlight on the long `INSERT` line | `Syntax::edit` of the char instead | The editor does not highlight lines over 4 KiB; the full highlight of the 1 MiB line (175 ms) is a path the editor never takes |

## Status

Planned 2026-11-24. Done 2026-11-27, 0.11.57 (untagged).

Measured (release build, `--bench syntax -- sql`, 1 MiB inputs):
first parse 221 ms for a dump, 216 ms for one long `INSERT` line,
586 ms for statements the grammar does not parse; re-parse after one
char 6.1 ms, 13.2 ms and 587 ms; `Syntax::edit` 2–2.8 µs; the char and
200 lines of highlights 2.7 ms (dump), 0.45 ms (not parsed). Typing on
the long line does not stall. No size cap: the re-parse in text full
of errors runs on the worker, and dumps parse. Each query of the
grammar compiles in about 40 ms whatever its size; the highlight query
75–87 ms on first use, as PHP's 100 ms. Clean `glyph-syntax` build 20 s
to 21 s. Details in [syntax.md](../../architecture/syntax.md#measurements)
and [workspace.md](../../architecture/workspace.md#dependencies).

| Deferred | Why | Where it would go |
|---|---|---|
| A grammar per dialect | One permissive grammar first | Later change if highlighting falls short |
| SQL in PHP and Rust strings | Open item of 078 | Injection change |
| Compiling a grammar's queries on a worker before first use | One-time 40–90 ms on the UI thread per query of the SQL grammar (and up to 100 ms for PHP's highlights) | A change for every grammar |
| Grammars as `.so` files at run time | Saves no disk or download for grammars Glyph ships; only optional or user grammars would | Change 032's deferral |
