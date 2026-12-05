# Change 235 Implementation Plan — Connections of `databases.toml` reach the helper

Since change 182, `App` never handed `Request::DatabaseConnect` to the
database task. The request arm in `crates/glyph/src/app.rs` lists
`DatabaseOpen` and the other database requests but not
`DatabaseConnect`, so it fell into the last arm, `request =>
self.lsp.request(…)`, whose `carry_out` drops what it does not know
(`_ => {}`). `database_connect`, `database_console` and anything else
that connects by name did nothing: no helper, no message, the
connections picker closing as if it worked. The editor's tests
(`crates/glyph-editor/tests/database.rs`) check the request is made
and the task's tests (`crates/glyph/src/database/tests.rs`) call
`Database::request` directly, so neither saw the missing route. It
was found implementing change 196's `A-t`, which connects the same
way, and fixed there by adding the variant to the arm; this change
takes that fix out of 196's record and closes the hole that let it
happen.

Roadmap row: [roadmap.md](../../roadmap.md#change-requests). Builds on
[database.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/database.md#in-glyph), changes
[182](182-database-postgres.md) and
[196](196-project-connections.md).

## Scope recap

- In scope: the route of `DatabaseConnect` (already in the working
  tree from 196), and the app's request dispatch made exhaustive so a
  `Request` variant without a destination does not compile; 196's
  deviation row and changelog line moved here.
- Out of scope: an event-loop test harness (the loop needs a Wayland
  display, [testing.md](../../architecture/testing.md)); the other
  `_ =>` arms of `Lsp::carry_out` beyond what the exhaustive dispatch
  needs; any change to how connecting behaves.

## Sources of truth

- `crates/glyph/src/app.rs`, the request loop (`request @ (…) =>`
  arms, last arm `request => self.lsp.request`).
- `crates/glyph/src/lsp.rs`, `Lsp::carry_out` and its `_ => {}`.
- `git show HEAD:crates/glyph/src/app.rs`: the database arm without
  `DatabaseConnect`.
- `crates/glyph/src/app/ssh.rs` (`Route`): already lists every
  request explicitly, the model for the dispatch.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| The fix itself | `Request::DatabaseConnect { .. }` in the arm that calls `self.database.request` (as in the tree now) | That is where every other database request goes; `Database::request` already handles it |
| Preventing the next one | Replace the last arm `request => self.lsp.request(…)` with an arm listing the language-server requests by name, and no wildcard. A request no arm lists is a compile error | A wildcard to a handler that drops unknowns turned a missing route into silence. `ssh.rs`'s `Route` already lists every variant, so the cost is one list kept in step, which the compiler enforces |
| `Lsp::carry_out`'s `_ => {}` | Keep it, as `Lsp::request` gets only the listed variants after this; it covers requests the list sends that `carry_out` answers elsewhere (`route_navigation` and the like) | Making it exhaustive too would list every non-LSP variant there a second time |
| A test | None beyond the compiler: the dispatch lives in the event loop, which has no test harness. `Database::request`'s handling of `DatabaseConnect` is covered by the task's tests | An exhaustive match is a stronger check than a test of one variant |
| Record | Change 196's deviation row "`Request::DatabaseConnect` is now carried out by the app …" points here; its changelog **Fixed** line moves to this change's entry | One change, one record |
| Version | Next patch, untagged | Fix |

## Files created / modified

- `crates/glyph/src/app.rs`: the explicit language-server arm (the
  `DatabaseConnect` route is already there).
- `docs/plans/changes/196-project-connections.md`: the deviation row
  points to 235.
- `docs/architecture/database.md` (In Glyph): one line that each
  request is routed by name, an unrouted one not compiling.
- `Cargo.toml`, `Cargo.lock`: next patch. `CHANGELOG.md`: the **Fixed**
  line moved from 196's entry to this one. `docs/roadmap.md`: row 235.

## Phase A — Route and dispatch

- List the variants reaching `self.lsp.request` today (every `Request`
  not named in an earlier arm), check each is one `Lsp::carry_out` or
  its helpers handle; a variant that is not is reported to the
  maintainer before going on, not silently routed.
- Replace the wildcard with that list.
- `cargo clippy -p glyph`, `cargo nextest run -p glyph`, `make lint`.

## Phase B — Record

- Move the changelog line, point 196's deviation, docs, version,
  roadmap, status.

## Tests

- Compile-time: no wildcard in the dispatch.
- `cargo nextest run -p glyph` unchanged and passing.
- By hand on the maintainer's machine: `space q c` on a connection of
  `databases.toml` connects (or asks for its password).

## Definition of done

- No `request =>` wildcard in `App`'s request dispatch;
  `DatabaseConnect` reaches `Database::request`.
- Version raised one patch, `CHANGELOG.md` entry with the **Fixed**
  line, roadmap row done, 196's deviation pointing here.
- `make lint` passes in the container; the full check left to `CI`.

## Open risks to watch during implementation

- Another variant falls into the wildcard today and is dropped as
  `DatabaseConnect` was: Phase A's listing finds it; it is reported,
  and fixed here only with the maintainer's yes (it may need its own
  change).
- Ordering with 196: both are uncommitted in one tree. This change's
  version is the one after 196's; 196 lands first.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Ordering with 196: both uncommitted, the route in the working tree | 196 was committed first (`4f589be`) with the `DatabaseConnect` route in it; this change adds the exhaustive arm and takes over the record | 196 landed before this change started |

## Status

Done 2026-12-03, 0.12.25 (untagged). The last arm of `App`'s request
dispatch lists the 19 language-server requests `Lsp::carry_out` handles
by name; with the wildcard gone `cargo check -p glyph` passed with no
other variant missing, so no other request was being dropped.
`cargo clippy -p glyph`, `cargo nextest run -p glyph` (678 passed) and
`make lint` pass in the container; the full check is left to `CI`; the
by-hand check (`space q c`) is the maintainer's.

| Deferred | Why | Where it would go |
|---|---|---|
| An event-loop harness to test routing end to end | Needs a Wayland display | A change, if more routing bugs show up |
