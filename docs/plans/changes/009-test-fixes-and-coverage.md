# Change 009 Implementation Plan — Failing MySQL tests and test coverage

`make test-mysql` fails two tests, and the maintainer asks for them
fixed, for an analysis of the test coverage and for the tests it shows
missing. Both failures sit in the test fixtures; the code under test
does what it should. They went unnoticed because the `CI` workflow runs
the MySQL tests against MariaDB only. The workspace has no coverage
tool, so the coverage analysis starts by adding one.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [testing.md](../../architecture/testing.md),
[workspace.md](../../architecture/workspace.md),
[database.md](../../architecture/database.md).

## Analysis

| # | Finding | Evidence |
|---|---|---|
| F1 | `export::mysql84::sql_runs_back` fails on its fixture | `CREATE TABLE … g int AS (id * 2) VIRTUAL` with `id … AUTO_INCREMENT`: MySQL 8.4 refuses it with `ERROR 3109: Generated column 'g' cannot refer to auto-increment column`; MariaDB accepts it, so the `mariadb` variant passes |
| F2 | `mysql::mysql84::definitions_run_back` fails on its user's grants | The fixture's routines are created by `root`; the test user has `ALL` on the test database only. MySQL 8.0.20+ shows a routine's body only to its definer or a user with `SHOW_ROUTINE`; `SHOW CREATE FUNCTION` then gives `NULL` and the helper reports `the server did not show the definition; it may not be allowed`, as it should. Checked on the `make test-mysql` server: `NULL` without `SHOW_ROUTINE`, the body with it. MariaDB shows it |
| F3 | The MySQL 8.4 tests run only by hand | `docker/ci.sh` runs `cargo nextest run --workspace`, where the `mysql84` tests are `#[ignore]`d; only `make test-mysql` runs them. Both failures date from before change 007 (`e52d859`) |
| F4 | No coverage measurement | No `cargo-llvm-cov` or `llvm-tools` in the dev image; mutation testing (`make mutants`) is the only measure of what the tests check |
| F5 | The helper's "definition not shown" answer has no test | F2's path is the only one that reaches it; once F2's fixture grants `SHOW_ROUTINE`, nothing does |
| F6 | The shared serve loop of change 007 is tested only in part | `engine.rs` tests drive `Execute`, a taken mail, `Lose` and close; `Idle`, `Lost`, a schema read that closes the session and `Export` are not reached, as the fake session only reads its mailbox |
| F7 | `querion_render::convert` has no tests of its own | Its doc states the saturation and NaN behaviour every call site relies on; only `f16_bits` is tested (in `image.rs`) |

Files without a test of their own (by reading; the editor and app are
largely tested through `Editor` and `App` in `tests/` and `tests.rs`):
`database/complete.rs` (954 lines), `pickers.rs`, `database/passwords.rs`,
`editor/prompts.rs`, `querion-db/src/answers.rs`,
`querion/src/database/relay.rs`, `ui/status_bar.rs`. Whether their lines
run in tests is what Phase B measures.

## Scope recap

In scope: the two fixtures; the MySQL 8.4 tests in the `CI` workflow; a
`make coverage` target and one measured report; the tests F5–F7 need;
tests for the uncovered logic the report shows in the pure crates.

Out of scope:

- Behaviour changes. The "may not be allowed" message stays as it is.
- A coverage threshold or gate in `CI`.
- Tests of GPU, window and process code that only snapshot or live
  runs can reach (`querion-render` pipelines, `querion` event loop):
  they need their own harness, deferred below.
- The untracked `querion-editor/proptest-regressions/keys.txt` from
  change 006's work (its own decision).

## Sources of truth

- The two test outputs and the `SHOW CREATE FUNCTION` check above.
- MySQL 8.4 reference, `SHOW CREATE PROCEDURE` (privileges needed:
  definer, `SHOW_ROUTINE`, or global `SELECT`); generated columns
  (may not refer to an `AUTO_INCREMENT` column).
- The coverage report of Phase B.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Kind of change | Fix and tooling, not an experiment | No user-facing behaviour |
| F1 fixture | `g int AS (char_length(s)) VIRTUAL` | Valid on MySQL and MariaDB; still a generated column, which the SQL export must leave out of its `INSERT` (what the test is for) |
| F2 fixture | The test session's user gets `SHOW_ROUTINE` on MySQL (MariaDB has no such privilege and needs none) | The test is about definitions running back, not grants; giving the user the privilege real users need is the honest setup |
| F5 | A new `mysql84` test: a user without `SHOW_ROUTINE` reading a routine root made gets the "may not be allowed" error, and a table's definition still works | Pins the helper's answer to a real MySQL refusal |
| F3 | A `CI` step after `Check`: start the `mysql` service, run the `mysql84` tests, remove it (what `make test-mysql` does, through `docker compose`, which `CI` uses already) | Tests that never run rot, as F1 and F2 show. Costs the MySQL image pull and about 30 s of tests per run |
| Coverage tool | `cargo-llvm-cov` (pinned, through `cargo binstall` like the other tools) and the `llvm-tools-preview` component in the dev image; `make coverage` writes a summary and an HTML report to `coverage/` (git-ignored). Not part of `CI` | Measured lines and branches instead of guesses; `cargo-llvm-cov` drives nextest and merges every test binary. Kept out of `CI`: an instrumented build doubles its time, and a percentage gate rewards tests that run code without checking it (mutation testing checks that) |
| Which uncovered code gets tests | In the pure crates: functions with no covered line that decide something a user sees (parsing, ranking, completion, messages, limits), each with a test of its behaviour, not of its lines. Trivial accessors and code reached only through GPU or processes are listed, not tested | Coverage finds the blind spots; the tests still have to assert behaviour |
| Report in the docs | The per-crate line coverage of Phase B and of the end go into this plan's Status and a `## Coverage` section of `testing.md` with the command | The next analysis starts from numbers |
| Version | Next patch (untagged) | Process table: fix and tooling |

## Files created / modified

- `crates/querion-db/tests/export.rs`, `tests/mysql.rs`, `tests/server.rs` (fixtures, the new test)
- `crates/querion-db/src/engine.rs` (tests), `crates/querion-render/src/convert.rs` (tests)
- test files of the modules Phase B shows uncovered (listed in Status)
- `docker/dev/Dockerfile`, `Makefile` (`coverage`), `.gitignore` (`coverage/`), `.github/workflows/ci.yml` (MySQL 8.4 step), `ci/pins.sh` if it lists tool pins
- `docs/architecture/testing.md`, `docs/architecture/workspace.md` (CI tools)
- `docs/roadmap.md`, `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` (version)

## Phase A — Failing tests

F1 and F2 fixtures; F5's test. `make test-mysql`: 23 of 23 pass; the
`mariadb` variants still pass in the dev container.

## Phase B — Coverage tool and report

Dev image with `cargo-llvm-cov`, `make coverage`, one run over the
workspace (the database tests included, MySQL 8.4 excluded). The
per-crate numbers and the list of uncovered functions in the pure
crates go into Status before Phase C starts.

## Phase C — Tests

F6: the fake session gets a script of events, so the loop's `Idle`,
`Lost`, closing schema read and `Export` arms run. F7: unit tests of
each conversion at its edges (negative, NaN, past the target's range,
exact counts below 2^24). Then the tests Phase B's list calls for.
`make coverage` again; the gain per crate into Status.

## Phase D — CI

The MySQL 8.4 step in `ci.yml`; `make test-mysql` stays for local runs.

## Tests

- Phase A: `make test-mysql`, `cargo nextest run -p querion-db`.
- Phase C: `cargo nextest run -p <crate>` for each crate gaining tests;
  every new test fails when the behaviour it names is broken (checked
  by breaking it once by hand, or by `cargo mutants` on the file if the
  maintainer approves a run).
- `make lint` at the end; the full check, now with MySQL 8.4, is the
  `CI` workflow.

## Definition of done

- `make test-mysql` passes all its tests; the new F5 test among them.
- `CI` runs the MySQL 8.4 tests on every push.
- `make coverage` works in the dev container; per-crate coverage before
  and after in Status and `testing.md`.
- F6 and F7 tests in place; each function on Phase B's list has a test
  or is named in Status with why not.
- Version raised one patch step, `Cargo.lock` updated, `CHANGELOG.md`
  section `## [x.y.z] - YYYY-MM-DD (untagged)` with Fixed (tests) and
  Added (`make coverage`) entries.
- Roadmap row and Status filled; `CI` passes on the commit.

## Open risks to watch during implementation

- `cargo-llvm-cov` may need a newer toolchain than 1.100: pin the
  newest release that builds with it.
- Instrumented builds use their own target dir; the disk check of
  `docs/process.md` applies before the first run.
- The MySQL image on the CI runner may be slow to pull: if the step
  adds more than about two minutes, record it and ask whether to keep
  it.
- Coverage can be low in places tested only through snapshots; the
  list is read against the snapshot tests before a test is written.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `tests/server.rs` changed | Unchanged; the new F5 test uses a `session_as` helper in `tests/mysql.rs` | The test user is made there; nothing in the server setup needed to move |
| Phase B before Phase C | F6 and F7 tests were written before the first coverage run, so "before" includes them | Order of work; Phase B's list was still read before any other test was written |
| Coverage of the helper as measured | The test `Helper` closes stdin on drop and waits up to 2 s before the kill | A killed helper writes no profile: the first run showed `introspect/postgres.rs` at 0 % with every PostgreSQL test passing. With the fix `querion-db` reads 88.5 % instead of 55.2 % |
| Every test runs under `make coverage` | The million-row memory tests are left out | Instrumented, the MariaDB one passed nextest's 300 s limit; the other export tests run the same lines |
| No behaviour change | `database_ssh_questions_end` opens the next waiting question | The test Phase B called for showed a question of another tunnel attempt, or a database password, hidden until a key press after an attempt ended; the maintainer chose the fix here ("make the best") |

## Status

Implemented 2026-12-07 as 0.4.2 (untagged); `CI` pending on the commit.

- Phase A: `make test-mysql` 23 of 23, the new
  `a_routine_body_not_shown_is_an_error` among them.
- Phase B, first run, per crate (lines): `querion-core` 99.4 %,
  `querion-editor` 94.0 %, `querion-config` 97.7 %,
  `querion-db-protocol` 91.4 %, `querion-remote` 98.6 %, `querion-sql`
  98.7 %, `querion-syntax` 95.8 %, `querion-db` 55.2 % (88.5 % once
  the helper's profile was kept, see Deviations), `querion-render`
  95.0 %, `querion-ui` 95.2 %, `querion` 71.1 %; total 86.6 %.
- Phase B's list in the pure crates (functions with no line run, after
  the helper fix), with what was done:

  | Function | Test |
  |---|---|
  | `Editor::session_notice` (server notices) | `database_console::a_server_notice_is_said_and_logged_on_one_line`, `a_notice_of_a_closed_session_is_dropped` |
  | `Catalogs::schema_tables` (`schema.` completion) | `schema_completion::a_schema_name_offers_its_tables_read_when_first_asked` |
  | `tree::reference_text` (foreign key rows) | `database_tree::a_foreign_key_row_names_the_table_it_points_to` |
  | `Editor::show_definition` | `database_tree::a_definition_opens_as_read_only_sql` |
  | `toggle_tree_system`'s re-read, `Level::has_system`, `SchemaCache::remove` | `database_tree::showing_the_system_schemas_reads_the_shown_schemas_and_objects_again` |
  | `Editor::click_picker`, `scroll_picker` | `picker::a_click_selects_its_row_and_a_double_click_opens_it`, `a_click_counts_from_the_first_row_shown`, `the_wheel_scrolls_the_list_and_keeps_the_selection_shown` |
  | `Editor::click_panel_tab`, `scroll_panel` | `panels::a_click_on_a_tab_shows_and_focuses_its_panel`, `the_wheel_scrolls_a_dock_s_list_and_keeps_the_selection_inside` |
  | `Editor::drag_lines` | `mouse::a_drag_held_past_an_edge_extends_by_lines_to_the_column` |
  | `Editor::scroll_popup` | `popups::the_wheel_scrolls_the_hover_else_the_menu_within_their_rows` |
  | `Editor::database_ssh_questions_end` | `database::the_end_of_a_tunnel_attempt_drops_its_questions_and_opens_the_next` (found the bug fixed here) |
  | `schema::limited`, `schema::catalog` | None needed: run by the helper's tests once its profile was kept |

  Not tested, by kind: `const fn`s evaluated at compile time, so never
  counted (`picker::action::{key, action, staying, connections}`,
  `tree::command`, `panels::command`); accessors read only by the
  `querion` or `querion-render` crates (`Way::address`, `Editor::{activities, languages, theme_names, working_dir,
  panel_settings, listing_ids}`, `Popups::settings`,
  `PanelList::height`, `Picker::height`, `PickerKind::source`,
  `View::text_width`, `Hits::version`, `Guide::sketch`,
  `Catalogs::dialect`, `Pool::is_empty`); derived or trait glue
  (`Display` of ids, `Debug`/`Clone`/`PartialEq` of `Markup`,
  `Measure`, `WrapCache`, `Counter::flush`); `prompt_shown`, which
  needs a second window, gone since change 006. About 140 closures with
  no line run are error and fallback arms inside tested functions, not
  functions of their own.
- Every new test was checked by breaking its behaviour once by hand:
  each failed (the dock wheel test only after an upward scroll was
  added to it).
- Phase C, final run, per crate: `querion-editor` 94.6 %,
  `querion-db` 88.6 %, `querion-db-protocol` 97.0 %, the others as in
  Phase B; total 90.2 %. In that run two MariaDB and PostgreSQL TLS
  tests timed out waiting 20 s for a message while `make lint` ran
  alongside; alone, instrumented, they pass (the MariaDB ones in about
  55 s each). Recorded in `testing.md`.
- `cargo nextest run` of `querion-db`, `querion-editor`,
  `querion-render`, `querion-db-protocol`: all pass but
  `export::mariadb::a_million_rows_of_one_snapshot_in_flat_memory`,
  which passed the 300 s limit on a 4-core host with a load average of
  17 from other projects; alone it passes (212 s). It timed out the
  same way in the first coverage run, before any change here.
- `make lint` passes; `ci/test.sh` 81 of 81. The full check, MySQL 8.4
  step included, is left to `CI`.

| Deferred | Why | Where it would go |
|---|---|---|
| A harness for GPU, window and process code | Needs design of its own | A later change |
| A coverage gate in `CI` | Rewards running code over checking it; mutation testing covers that | Reconsider once coverage is tracked over several changes |
