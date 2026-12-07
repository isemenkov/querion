# Change 007 Implementation Plan — Readable codebase

The maintainer asks for a codebase that is readable and easy to
maintain: an analysis of the code and a plan to refactor and optimize
it. Querion is Glyph's editor trimmed to a database client (changes
001, 002, 005); the trim removed features but left Glyph's shape: two
very large types that hold almost all state, a flat editor crate,
copied code in the database helper and naming from the language-server
era. This change reshapes the code without changing what Querion does.
It lands after change [006](006-database-only-trim.md), which removes
the code-editor features first; the numbers below are measured before
006 and are measured again when this change starts.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [workspace.md](../../architecture/workspace.md),
[editing-model.md](../../architecture/editing-model.md),
[database.md](../../architecture/database.md),
[concurrency.md](../../architecture/concurrency.md),
[testing.md](../../architecture/testing.md).

## Analysis

Measured on `7b20f91` (0.3.0): 12 crates, about 141k lines of Rust in
`src/`, 41k in `tests/`.

| # | Finding | Evidence |
|---|---|---|
| F1 | `Editor` is a god object | `crates/querion-editor/src/editor.rs`: 5412 lines, one `impl Editor` of about 3800 lines, about 100 fields, nearly all `pub(crate)`, so every module reaches into every field. Unrelated state sits side by side: windows, documents and views, search, paste, settings flags, render caches, diagnostics, database state |
| F2 | `App` is a god object | `crates/querion/src/app.rs`: 4544 lines, about 55 fields, 160 functions: windows, input, jobs and their outcomes, config reload, recovery, clipboard, database, drawing |
| F3 | Production files carry big inline test modules | `editor.rs` tests start at line 4177 (about 1230 lines), `app.rs` at 3959; other crates already use sibling `tests.rs` files (`querion-db/src/secret/tests.rs`, `export/tests.rs`) |
| F4 | Command signature forces 109 lint suppressions | Every command is `fn(&mut Context) -> Result<(), EditorError>`; infallible ones carry `#[allow(clippy::unnecessary_wraps)]` (`panels.rs` 20, `commands.rs` 17, `typed.rs` 16, `database.rs` 14, ...) |
| F5 | The database helper copies its serve loop per engine | `serve_with` in `querion-db/src/postgres.rs` and `mysql.rs` are identical (31 lines, empty diff); `refusal`, `changes_rows`, `account`, `export_value`, `start`, `columns`, `end` and about 30 more names exist once per engine with the same role and no shared trait |
| F6 | The editor crate is flat | 72 files in `querion-editor/src/`, 60k lines; the database UI alone is 10 files and about 10k lines spread as `database.rs`, `database_console.rs`, `database_grid.rs`, `database_tree.rs`, `database_export.rs`, `schema.rs`, `schema_complete.rs` next to `database/` |
| F7 | Long functions | 43 non-test functions over 80 lines, 15 `too_many_lines` allows; longest: `querion-ui/src/picker.rs` `render` 238, `querion-sql/src/context.rs` `token` 162, `querion-ui/src/breadcrumbs.rs` `render` 154, `querion-editor/src/markup.rs` `event` 141, `querion-ui/src/dock_pane.rs` `render` 125, `app.rs` `finished` 118, `run` 115, `job` 113 |
| F8 | Language-server-era names on database code | `Editor::set_server_diagnostics` is called only by the SQL console; `App::stop_servers` and `SERVER_EXIT_WAIT` stop the database helper and process groups; `App::instance` is kept alive under `#[allow(dead_code)]` |
| F9 | Scattered numeric-cast suppressions | 102 `cast_*` allows, most in `querion-ui` (13 files) and `querion-render` (6 files), each at a pixel or cell conversion |
| F10 | No measured performance problem | Benches exist (`querion-bench`: typing, virtual_rows, panels, picker, search, database_grid, large_file, ...) and `make bench-check` checks typing against budgets; nothing in the analysis points at a hot spot, so optimization starts from measurements, not guesses |

## Scope recap

In scope: internal structure only. Moving code into modules, splitting
the two big types into owned parts, a shared engine loop in the
database helper, the command signature, renaming internal identifiers,
splitting long functions, test modules moved to their own files, and a
benchmark baseline that the refactor must not regress.

Out of scope:

- Any behaviour change: commands, keys, config keys, messages, file
  formats and the helper's protocol stay as they are. Snapshot tests
  (`insta`) must not change.
- Removing features: change [006](006-database-only-trim.md). Findings
  in code 006 removes (the `breadcrumbs.rs` and `markup.rs` long
  functions, the second window's state in `Editor` and `App`, the
  `panels/` grouping of Problems and Locations) drop with it.
- Splitting `querion-editor` into more crates (deferred, below).
- Performance changes found by the baseline: each is its own change.

## Sources of truth

- The current code and its tests: the 25k lines of `querion-editor`
  tests, `querion-ui` scene snapshots and the helper's database tests
  are the safety net for "no behaviour change".
- `docs/architecture/` files that name moved files and types
  (`database.md`, `editing-model.md`, `files.md`, `render.md`).
- The benches in `crates/querion-bench/` and the budgets of
  `make bench-check`.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| One change or several | One plan, phases A–H, each phase a self-contained step that builds and passes its narrow checks; each phase can be its own commit | One version bump for one refactor; phases stay small enough to review alone. One change number per phase would add seven version bumps and roadmap rows for one goal |
| Splitting `Editor` | Group fields into owned structs with their own methods: `Windows` (window, popup_seq; one window after 006), `Store` (documents, views, id counters, focus_count, next_shown), `SearchState` (query, generation, hits_serial, scan_limit, histories), `Settings` (soft_wrap, auto_pairs, tab_width, auto_format, primary_selection, dashboard_on_last_close, theme names), `RenderCache` (highlighted, blocks_generation, measure), `DiagnosticsState` (diagnostics_serial, inline_diagnostics, inline_shown). Fields of the parts are private; modules call methods | Readers see which state a function can touch; borrow splits become possible (`&mut store` while reading `settings`); removes the `struct_excessive_bools` allows. Keeping `pub(crate)` fields and only moving code would shorten files but keep everything coupled |
| Where `impl Editor` lives | `editor/` directory: `mod.rs` (struct, `new`, accessors), `documents.rs`, `windows.rs`, `search.rs`, `prompt.rs` (prompt and question keys), `paste.rs`, `diagnostics.rs`, `blocks.rs` (blocks, inlays, wrap), `tests.rs` | Files by subject, each under about 800 lines |
| Splitting `App` | `app/` directory: `mod.rs` (struct, `run`), `windows.rs`, `input.rs` (keys, pointer, wheel, IME), `jobs.rs` (`requests`, `job`, `finished`, `Outcome`), `config.rs` (watch, reload, theme), `recovery.rs`, `draw.rs` (`redraw`, `presented`, animation), `tests.rs`; fields grouped like `Editor`'s where they move together (pointer state, paste state, recovery state) | Same reasons as `Editor`; `finished` and `job` become dispatchers of one line per outcome |
| Command signature | `run: Run` with `enum Run { Plain(fn(&mut Context)), Fallible(fn(&mut Context) -> Result<(), EditorError>) }`; the registry calls either. The 109 allows go | The lint stays on and keeps finding real cases; a crate-wide allow would hide them. A generic `IntoResult` does not fit the static command tables of plain fn pointers |
| Engine loop in the helper | A trait `Engine` (connect, execute, page, end, export, schema, refusal, changes_rows) implemented by PostgreSQL and MySQL, and one generic `serve_with<E: Engine>` in `session.rs` or a new `serve.rs`; SQLite joins if its shape fits, else stays as is (recorded in Deviations) | Removes the copied loop and makes a fix to it land once; generic, not `dyn`, so no boxing in the row path. Native async fns in traits (edition 2024) need no new dependency |
| Editor crate layout | `querion-editor/src/database/` holds the database UI: `mod.rs` (was `database.rs`), `console.rs`, `grid.rs`, `tree.rs`, `export.rs`, `schema.rs`, `complete.rs`, plus today's `form.rs`, `docker.rs`, `passwords.rs`. Other groups only where a clear subject exists: `panels/` (dock, panel, panels), `text_objects/` (object, object_scan, surround, pairs). `lib.rs` re-exports keep the public API | A database client's main code is findable in one place; the public API of the crate does not change, so other crates are untouched |
| Internal renames | `set_server_diagnostics` → `set_source_diagnostics`, `stop_servers` → `stop_helpers`, `SERVER_EXIT_WAIT` → `HELPER_EXIT_WAIT`, `instance` → `_instance` without the allow | Names say what the code does now. Internal only: no command, key or config name changes |
| Long functions | Split the 15 functions under `too_many_lines` allows into named steps; the allows go | Each piece readable alone; the lint then guards new code |
| Cast suppressions | One small conversions module per crate in `querion-ui` and `querion-render` (`to_px`, `cells`, ... with the one allow and a note on the range that makes it safe); call sites use them | One place states why a cast is safe instead of 100 |
| Optimization | Record a bench baseline before Phase A; after each phase, benches within 5 % of it and `make bench-check` passing. Profile (`make bench-profile`) after Phase H and list hot spots in Status; each fix is its own later change | No measured problem today (F10); optimizing without numbers risks complexity for nothing |
| Version | Next patch (refactor), untagged | Process table: refactor is a patch; no user-visible change |

## Files created / modified

Created:

- `crates/querion-editor/src/editor/{mod,documents,windows,search,prompt,paste,diagnostics,blocks,tests}.rs` (from `editor.rs`)
- `crates/querion/src/app/{mod,windows,input,jobs,config,recovery,draw,tests}.rs` (from `app.rs`)
- `crates/querion-editor/src/database/{mod,console,grid,tree,export,schema,complete}.rs` (moved)
- `crates/querion-editor/src/panels/`, `text_objects/` (moved)
- `crates/querion-db/src/engine.rs` (trait, shared loop)
- conversion modules in `querion-ui` and `querion-render`

Modified:

- `crates/querion-editor/src/command.rs`, every command table and command function
- `crates/querion-db/src/{postgres,mysql,session}.rs` (and `sqlite.rs` if it fits)
- files holding the 15 long functions (F7)
- `docs/architecture/{database,editing-model,files,render,workspace}.md` (paths and type names)
- `docs/roadmap.md`, `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` (version)

Removed: `editor.rs`, `app.rs`, `database_*.rs`, `schema*.rs` at their old paths.

## Phase A — Baseline and test moves

Record the bench baseline (each `querion-bench` bench, `make
bench-check`) in this plan's Status. Move inline `#[cfg(test)] mod
tests` of files over 1500 lines to sibling `tests.rs` files. No code
change.

## Phase B — Editor crate layout

Move the database UI into `database/`, then `panels/` and
`text_objects/`. Only `mod` lines, `use` paths and re-exports change.

## Phase C — Command signature

Add `Run`, convert the command tables, drop the 109 allows.

## Phase D — Split `Editor`

Introduce the parts one at a time (`Settings` first: the smallest and
most read; then `RenderCache`, `SearchState`, `DiagnosticsState`,
`Windows`, `Store`), then move `impl Editor` into `editor/` files.

## Phase E — Split `App`

Same as D for `App`: directory first, then field groups; `finished`
and `job` become dispatchers.

## Phase F — Database helper engine loop

Add `Engine`, implement it for PostgreSQL and MySQL, one
`serve_with`; then SQLite if it fits. `make test-mysql` runs for this
phase.

## Phase G — Renames and long functions

The internal renames (F8), then splitting the 15 long functions.

## Phase H — Casts, docs, profile

Conversion modules in `querion-ui` and `querion-render`; architecture
docs updated for every moved file and type; bench comparison and
profile into Status.

## Tests

- No new behaviour, so no new feature tests. Every existing test
  passes unchanged; snapshot files unchanged (`git diff` of
  `**/snapshots/` empty).
- New unit tests only for new seams: `Run` dispatch (plain and
  fallible), the generic `serve_with` against a fake `Engine` (start,
  page, end, stop, idle timeout).
- Per phase: `cargo nextest run -p <crate>` and `cargo clippy -p
  <crate>` for the crates touched, `make lint` at the end; Phase F also
  `make test-mysql`. The full check is left to the `CI` workflow.

## Definition of done

- `editor.rs` and `app.rs` gone; no file in `querion-editor/src` or
  `querion/src` over about 1500 lines outside tests.
- Fields of the new parts private; `Editor` and `App` hold parts, not
  loose fields.
- No `unnecessary_wraps`, `too_many_lines` or `struct_excessive_bools`
  allow left in the workspace; `cast_*` allows only in the conversion
  modules.
- One `serve_with` in `querion-db`.
- Benches within 5 % of the baseline, `make bench-check` passes.
- Architecture docs name the new paths; this plan's Status filled;
  roadmap row updated.
- Version raised one patch step in `Cargo.toml`, `Cargo.lock` updated,
  `CHANGELOG.md` section `## [x.y.z] - YYYY-MM-DD (untagged)` with a
  Changed entry: internal restructuring, no change in behaviour.
- `CI` passes on the commit.

## Open risks to watch during implementation

- Borrow conflicts when a method needs two parts mutably: give it the
  parts as arguments instead of `&mut self`, or keep it on `Editor`.
- `pub(crate)` fields read from many modules: count uses before making
  a field private; a field used everywhere may belong on `Editor`.
- The engines may differ more than the names suggest (MySQL pages off
  the connection, PostgreSQL uses a portal): if the trait needs more
  than one or two engine-specific hooks, share the loop only and record
  it in Deviations.
- Moves make `git blame` noisy: move files in commits without edits
  (`git log --follow` keeps history).
- Bench noise on the host: compare medians of several runs.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Numbers measured before 006 | Measured again after 006: 92 `unnecessary_wraps`, 13 `too_many_lines`, 5 `struct_excessive_bools`, 137 `cast_*` allows; `editor.rs` 4952 lines, `app.rs` 3414 | 006 removed code first, as planned |
| `Run` enum | Named `Handler` (`TypedHandler` for typed commands) | `picker::Run` already exists in the crate |
| `pairs` under `text_objects/` | `pairs.rs` stays at the top level | It holds auto-pairs, an editing feature, not a text object |
| `Windows` part (window, popup_seq) | The existing `WindowState` gains `popup_seq` as a private field; its own fields stay `pub(crate)` | About 480 uses across the crate read them; making them private is its own change |
| Histories inside `SearchState` | `Histories` is its own part (commands, searches, palette) | The command and palette histories are not search state |
| `editor/` files `search.rs`, `prompt.rs` | `searching.rs`, `prompts.rs`; also `edits.rs`, `spots.rs`, `syntax.rs`, `keys.rs`, `store.rs`, `settings.rs`, `histories.rs`, `render_cache.rs` | `search` and `prompt` are crate modules already; the extra files keep each under about 800 lines |
| `app/recovery.rs` | `app/recover.rs`, plus `app/databases.rs` | `crate::recovery` and `crate::database` exist; the database side of `App` was large enough for a file |
| App field groups with private fields | `InputState`, `PasteWait`, `RecoveryState` with `pub(super)` fields | They are read only inside `app/`; methods for every read would add code without hiding anything |
| `struct_excessive_bools` gone by the `Editor` split | Also `Config` grouped (`font`, `editing`, `mouse`, `completion`, `ui`), protocol `ColumnInfo` with `Constraints` (sent flattened, JSON fields unchanged), `config_files::Changes` and `ui::Corners` as arrays indexed by an enum | The other four structs carried the same allow; the maintainer asked for all five |
| 15 long functions split | 13 allows after 006: `App`'s `run`, `theme`, `finished`, `requests` and `job` split in Phase E; `dock_pane` render, `pane` `lines_in`, `querion-sql` `token` and the protocol round-trip test split in Phase G; 4 were stale (under 100 lines) and only dropped | Only those were over the limit |
| `Engine` trait | `ServerSession` trait with one hook per mail kind plus `start`, `open`, `next_event`, `is_live`, `lose`, `close`; it shares the setup and the serve loop, while each engine keeps its own run, page and export code. SQLite stays as it is | `Engine` names the engine enum already; the engines' statement code differs in shape (portal against connection paging), as the risk note foresaw; SQLite's session is synchronous |
| Conversion module per crate in `querion-ui` and `querion-render` | One public `querion_render::convert`, used by `querion-ui`, `querion` and the benches; integer casts use `try_from`; editor test helpers take `u16`; `path_text` parses hex digits as `u8`. Allows with a reason stay on the two range-checked config casts and on the test copy of `glyphon`'s placement | `querion-ui` and `querion` depend on `querion-render`, so one module serves them without copies; `querion-config` does not depend on it, and the `glyphon` copy must match its source |
| `database/mod.rs` from `database.rs` | Also `database/connections.rs` and `database/runs.rs` for its `Editor` methods | `database.rs` was 2260 lines without its tests, over the 1500 the definition of done allows |
| Bench inputs | The text benches read frozen copies of the source files they used (`querion-bench/fixtures/`) | They read `editor.rs` and other moved files with `include_str!`; a moving input would make the comparison meaningless |

## Status

Implemented in 0.4.1 (untagged), phases A–H. `editor.rs` and `app.rs`
are gone; the largest non-test files are `database/runs.rs` (899
lines) in `querion-editor` and `database/docker.rs` (1405) in
`querion`. No `unnecessary_wraps`, `too_many_lines` or
`struct_excessive_bools` allow is left; `cast_*` allows stay in
`querion_render::convert` and in three places with a reason. One
`serve_with` in `querion-db`, tested against a fake session. Snapshot
files unchanged. Crate tests, `make lint` and `make test-mysql` run
locally; `CI` pending.

`make test-mysql`: 20 of 22 pass. `export::mysql84::sql_runs_back` and
`mysql::mysql84::definitions_run_back` fail the same way on `e52d859`
before this change: MySQL 8.4 refuses their fixture table (`ERROR 3109:
Generated column 'g' cannot refer to auto-increment column`).

Benches: the baseline binaries (built on `e52d859`) and the new ones run
back to back, two rounds, then the outliers again with 300 samples.
Every bench's fastest time is within 3 % of the baseline's; medians on
this host vary up to 2× between rounds of the same binary.
`make bench-check`: `full scroll_line 4k` sits at its 13000 µs budget
on both builds (baseline 12302 and 13007 µs, new 13200 and 12747 µs);
llvmpipe's draw is about 95 % of it, Querion's key, frame and prepare
steps about 650 µs on both.

Profile (`make bench-profile`): `typing full_4k` spends about 91 % in
llvmpipe (`libvulkan_lvp` and its JIT code), with no Querion function
in the top 15. `virtual_rows` has no single hot spot: allocation
(`malloc`, `free`, `memcpy`) about 15 %, `unicode_width` over chars
3 %, `ropey` slicing and line lookups about 6 %,
`Editor::sync_view_diagnostics` 2 %.

| Deferred | Why | Where it would go |
|---|---|---|
| Database UI as its own crate (`querion-database-ui`) | Better incremental builds of a 60k-line crate, but it is a crate boundary and public-API change; worth it after Phase B shows how cleanly `database/` separates | A later change |
| Performance fixes from the profile | Need measurements first (F10) | A change per hot spot |
