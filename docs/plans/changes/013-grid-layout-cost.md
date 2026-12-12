# Change 013 Implementation Plan — Grid edits and frames without whole-text work

The last `Profile` run
([48348652347](https://github.com/isemenkov/querion/actions/runs/48348652347),
2026-12-09, base `eaa1f75`, head `db4bc0d`) was read for hot spots worth
fixing. It led to one stall a user can feel: every change of a result
grid, even one cell, lays out the text of all its rows again on the UI
thread. It also showed that a grid's frame costs about seven times a
text frame, and that the profiling script itself names the wrong
functions. This change fixes the three.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [database.md](../../architecture/database.md#result-grid)
(result grid, editing rows),
[ui.md](../../architecture/ui.md#result-grid),
[render.md](../../architecture/render.md#profiling) and
[testing.md](../../architecture/testing.md#cloud-runs) (profiling).
Follows the deferral "Performance fixes from the profile" of change
[007](007-readable-codebase.md).

## Findings

Base and head of the run differ by the app icon and the version alone,
so none of its changes (`damage_1080p/scroll_line` +7.2 %,
`text_prepare_1080p/type_char` +6.5 %, `typed_a_now/2` −7 %, …) is a
regression or a gain. What counts is the absolute cost and where it
goes.

Cloud numbers are the run's medians (Hetzner ccx23). Local ones are from
the maintainer's machine (i3-6100T): `make bench-profile` of
`database_grid frame_4k`, 2026-12-10, its stacks collapsed without
inlined frames (F4).

| # | Finding | Evidence |
|---|---|---|
| F1 | Every grid change lays out all rows: `Editor::lay_out_grid` calls `Grid::text()` and builds a new `Rope`, for a cell set, `NULL`, default, a row added, copied, deleted or reverted, a submit and a column's width. A grid holds up to 200 000 rows | Read in `database/grid.rs` and `database/edit.rs`. Cost taken from the bench's setup, which lays out 100 000 rows of 30 columns through the same `push_line`: 329 ms, and 38 ms for the rope (local). No bench covers a change itself |
| F2 | Laying out a cell allocates: `shown` and `one_line` copy each value char by char before `push_fitted` copies it again | `shown` is about 80 % of `Grid::new` (647 of 813 ms, local, over its width and layout passes); `one_line` alone 26 % of the whole `database_grid` bench (cloud) |
| F3 | A grid's 4K frame takes 444 µs, 528 µs scrolled sideways (cloud), a text frame about 67 µs. A third of it (32 %, local) turns the char offsets of `NULL` cells into bytes by walking each drawn line char by char (`querion-ui` `grid::colors`). A quarter (25 %) is `LineTable::new`, which looks for line breaks byte by byte and runs several times per frame (`Screen::new`, `lines_in`, `render_in`, `follow`) | Local stacks. `LineTable::new` is also in the top rows of the cloud `frames` and `panels` benches, so text panes gain too |
| F4 | Flamegraphs and hot tables are skewed: `perf script` prints a function's own symbol innermost, under the frames inlined into it, when its name differs from the one in the debug info, which Rust's mangled names mostly do. Callers then show under their callees, and "self time" mixes inlined frames with symbols | Raw `perf script` output: `grid::colors::{closure#0}` and, under the same address, `next (inlined)`, `{closure#0} (inlined)` |

Looked at and left alone:

| Item | Why |
|---|---|
| `full_4k`, `damage_4k`, `text/frame_4k`, `prepare_alone_4k` (2–34 ms) | Software drawing (llvmpipe). Querion's part of a typed key at 4K is about 290 µs (key 40, frame 202, `prepare` 45) |
| `sql_reparse_after_one_char/sql_gaps_1m` (328 ms) | Known and accepted in [syntax.md](../../architecture/syntax.md): a whole parse on the worker for 1 MiB of SQL the grammar does not parse |
| `virtual_rows/diagnostics_rows` (27 ms) | 10 000 diagnostics in one document; Querion sets one per console at most |
| Picker at 1 000 000 items, `remap_*`, `respan_*` | Compare designs on sizes Querion does not reach |

## Scope recap

In scope:

- A change of some rows of a grid lays out and replaces those rows'
  lines alone.
- Laying out a cell without allocating for common values, which the
  first page, later pages, column widths and large changes share.
- The bytes of `NULL` cells and the line breaks of drawn lines found
  without a char-by-char or byte-by-byte walk.
- Correct nesting in `docker/bench-profile.sh`'s flamegraphs and hot
  tables by function symbol.
- Benches for grid changes, which have none.

Out of scope: what the grid shows and how it behaves (text, widths,
cursors, undo, messages stay exactly as they are); layout off the UI
thread; the items left alone above. See the deferral table.

## Sources of truth

- `crates/querion-editor/src/database/grid.rs` (`Grid::text`,
  `push_line`, `shown`, `lay_out_grid`) and `database/edit.rs` (its
  callers).
- `crates/querion-core/src/line_table.rs`, `crates/querion-ui/src/`
  (`grid.rs`, `pane.rs`).
- `docker/bench-profile.sh`, `perf-script(1)` (`--no-inline`).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core, no behaviour change | Only cost changes; nothing to try |
| One change or several | One, in phases that stand alone | Same code, same benches to judge by; 007 spoke of a change per hot spot, and F4 is needed to judge the rest |
| Laying out a change | `lay_out_grid`'s closure also says which rows changed; their lines are replaced in a clone of the rope, neighbours as one edit, inserted and removed rows as line edits. All rows are laid out only when widths change or most rows do | The cost follows the change, not the result. Moving layout to a worker was the other way: it keeps the cost, and cursors and edits would race a text not there yet |
| Where "most rows" lies | Measured in Phase B, written as a constant with its numbers | Many single line edits cost more than one build at some point; a guess would be wrong on one side |
| Cells without allocation | `one_line` and `shown` return `Cow<str>`, borrowing when the value holds no control char and is not cut | Nearly every value is such; output stays the same for the rest |
| Finding line breaks | `memchr2` of `memchr` in `LineTable` | Std has no vectorized search for two bytes. `memchr` 2.8.3 is in `Cargo.lock` already, so no new package |
| Chars to bytes of `NULL` cells | `str_indices::chars::to_byte_idx` over the line's chunks from one cell to the next, in a helper of `querion-core` | Ropey counts with it, 0.4.4 is in `Cargo.lock`. Keeping byte offsets per row was the other way: about 25 MB for 200 000 rows of 30 columns with Cyrillic text, and one more thing to keep right across edits |
| `LineTable` built several times per frame | Measured again after `memchr2`; one table shared by `lines_in` and `render_in` only if it is still over 10 % of the grid frame | The table borrows the text and `Screen` by design borrows nothing, so sharing costs structure |
| Hot tables | From stacks without inlined frames (`perf script --no-inline`), so self time is per function symbol | With inlined frames right, the table would list `next`, `index`, `{closure#0}` |
| Flamegraphs | Keep inlined frames; a symbol printed above its inlined frames at one address moves below them before collapsing | They show where in a large function the time goes, once nested right |
| Version bump | Next patch, untagged | Performance fix and tooling, before 1.0 |

## Files created / modified

Modified: `docker/bench-profile.sh`, `ci/test.sh`,
`crates/querion-bench/benches/database_grid.rs`,
`crates/querion-editor/src/database/` (`grid.rs`, `edit.rs`),
`crates/querion-editor/tests/` (`database_grid.rs`,
`database_edit.rs`), `crates/querion-core/` (`Cargo.toml`,
`src/line_table.rs`, `src/lib.rs`), `crates/querion-ui/src/grid.rs`
(`pane.rs` if the table is shared), `Cargo.toml`, `Cargo.lock`,
`docs/architecture/` (`database.md`, `render.md`, `testing.md`,
`workspace.md`), `docs/roadmap.md`, `CHANGELOG.md`.

Created: a raw `perf script` sample in `ci/testdata/`.

## Phase A — Measure right

1. `bench-profile.sh`: reorder same-address frames before
   `inferno-collapse-perf`; hot tables from a second, `--no-inline`
   collapse. A `ci/test.sh` case on the sample covers both name cases
   (symbol equal to the debug name and not).
2. Benches on a 100 000-row, 30-column editable grid: one cell set to
   `NULL`, a row added, a row deleted, 1 000 rows changed, a column
   widened. Their medians before any fix go into Status and confirm or
   correct F1. If one cell takes under 10 ms, stop and report instead
   of going on to Phase B.

## Phase B — Changes cost what they change

1. `Cow` in `shown` and `one_line`.
2. `lay_out_grid` takes the changed rows; `Grid` lays out single rows
   and their offsets; the rope gets line edits. Callers in `edit.rs`
   name their rows; `submitted` the rows read back and those gone.
   Widths keep the full path.
3. The limit between line edits and a full layout, from the benches.

## Phase C — Frames

1. `memchr2` in `LineTable`'s walk.
2. The chars-to-bytes helper, used by `grid::colors`.
3. Profile `database_grid frame_4k` again; share the table if the
   decision's limit says so.

## Phase D — Docs and numbers

Architecture files, changelog, version, roadmap, Status with the
medians before and after.

## Tests

- `proptest` in `querion-editor`: random sequences of cell sets,
  defaults, adds, copies, deletes, reverts, submits, widths and pages
  coming in. After each, the document's text and every row's offsets
  equal a full layout of the same grid. Values include wide, combining
  and Cyrillic chars, tabs, line breaks, cut and binary cells.
- Edge rows: first, last and only row added and removed; an empty grid
  gaining a row; no final line break at any point.
- Cursors and selections after each kind of change as today (existing
  tests unchanged).
- `one_line` and `shown`: borrowed for plain values, same text as
  before for every other.
- `LineTable`: existing tests with `small_chunks`, plus `\r`, `\n` and
  `\r\n` at chunk edges against ropey's own line starts.
- Chars-to-bytes helper: `proptest` against `char_to_byte`.
- Locally: tests of `querion-core`, `querion-editor`, `querion-ui`,
  `ci/test.sh`, `make deny`, `make lint`; the full check is `CI`.

## Definition of done

- One cell, one row added or deleted in a 100 000-row grid: under 5 ms
  in the bench on the maintainer's machine.
- Widening a column there: at least twice as fast as before.
- `database_grid/frame_4k` at least 35 % faster, `frames` and `panels`
  not slower, beyond noise, base and head run back to back.
- A missed target is reported with its profile, not dropped.
- The flamegraph nests callers over callees, and the hot table lists
  function symbols.
- Docs updated: `database.md` ("Every change lays the text out again"),
  `render.md` (frame numbers), `testing.md` (profiling), `workspace.md`
  (`memchr`, `str_indices`).
- Version raised one patch step, `## [x.y.z] - YYYY-MM-DD (untagged)`
  in `CHANGELOG.md`; roadmap row with the version.

## Open risks to watch during implementation

- Line edits and offsets drifting apart puts a cursor in the wrong cell,
  and an edit would then go to the wrong value. The equality test above
  is the guard and comes before the fix.
- `replace_generated` resets history, highlights and search hits; line
  edits must go through it too, on the edited clone.
- A row added or removed still moves the vectors after it (200 000
  entries); expected well under a millisecond, seen in the benches.
- The cost in F1 is taken from the same code in another place, not from
  a change itself; Phase A settles it.
- The order of inlined frames depends on the `perf` version (6.12 in the
  dev image); the `ci/test.sh` sample holds for that output.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| A full layout builds the whole text as one `String`, then a `Rope` | Line by line into a `RopeBuilder` (`Grid::rope`) | The `String` of multi-byte text outgrew any cheap estimate and was copied on each growth (15 % of widening); the builder holds no second copy of the text |
| `Cow` in `shown` and `one_line` | Also: no copy in `push_fitted` for a non-ASCII value that fits, padding pushed as slices not char by char, the offsets' buffer kept between rows, a byte test without branches (`|` of booleans) before the char-by-char control check | Widening was 1.74× faster with `Cow` alone, short of the 2× target; each of these was measured. A test that reads eight bytes at a time was slower (219 against 199 ms) and was dropped |
| "Most rows" as the limit | One changed row in four (`FULL_LAYOUT_SHARE`) | Measured: line edits win at one row in five (281 against 352 ms), tie at one in four, lose at one in three (449 against 418 ms) |
| — | Line edits that leave the wrong line count fall back to a full layout, after a `debug_assert` | A planted bug in the removal of the last row passed the equality test through the fallback; the assert makes tests fail, the fallback keeps a release build right |
| Tests in `tests/database_grid.rs`; the helper exported from `querion-core`'s `lib.rs` | The equality `proptest` and the edge rows in `tests/database_edit.rs` (its editable grid set-up); `CharBytes` in `position.rs`, reached as `querion_core::position::CharBytes` | Where the set-up and the module of char and byte lookups already were |
| Benches named per case | One `change_at_100k` bench with the five cases as arguments | Shares the set-up; the profile script's filter is a plain name (`column_widen`), since divan does not match `bench/arg` |

## Status

Implemented in 0.4.8 (untagged), CI pending. Medians in the dev
container on the maintainer's machine (i3-6100T), base (`db4bc0d` with
the new bench file) and head run back to back:

| Bench | Before | After | Target |
|---|---|---|---|
| `change_at_100k cell_null` | 402.2 ms | 51.2 µs | under 5 ms: met |
| `change_at_100k row_add` | 404.3 ms | 275 µs | under 5 ms: met |
| `change_at_100k row_delete` | 379.2 ms | 283.7 µs | under 5 ms: met |
| `change_at_100k rows_1000` | 425.6 ms | 4.36 ms | — |
| `change_at_100k column_widen` | 403.3 ms | 209.1 ms (199–206 ms in earlier runs) | 2× faster: missed narrowly, 1.93× in this run |
| `frame_4k false` | 749.5 µs | 367.3 µs | 35 % faster: met, −51 % |
| `frame_4k true` | 884 µs | 505.3 µs | 35 % faster: met, −43 % |
| `page_at_100k` | 1.079 ms | 695.7 µs | — |

`frames` and `panels` are not slower: every case is the same or faster
(`wheel_wrapped_4k false` 243.4 to 167 µs, `long_line_4k` 149 to
122 µs). F1 confirmed: every change cost about 400 ms before.

Widening, the missed target, profiled after the fixes (self time under
`database_column_widen`): `push_line` 27 %, `one_line` 20 %,
`TextInfo::from_str` 10 %, `memmove` 9 %, `lookup_width` 8.5 %, `shown`
6.7 %, `width_of` 4.6 %. The rest is one call per cell over 3 000 000
cells; going further means not laying out unchanged columns, the first
deferral below.

`LineTable::new` after `memchr2`: 4.2 % of the grid frame, under the
10 % limit, so `lines_in` and `render_in` still build their own.

Checks: tests of `querion-core`, `querion-editor`, `querion-ui`,
`ci/test.sh`, `make deny`, `make lint`; the full check is left to `CI`.

| Deferred | Why | Where it would go |
|---|---|---|
| Column widths laid out off the UI thread or for drawn rows alone | Phase B makes them cheaper; a lazy text would break search and motions over the grid | A later change if widening still stalls at 200 000 rows |
| A faster hash for `line_key` (SipHash, about 5 % of a grid frame) | Small beside F3 | A later change after a new profile |
| `grapheme_column` in the status line (6 % of the local grid frame) | Walks from the line's start; only far right in long lines | Same |
| Bench setup counted in the profiles (about half of `database_grid`) | Needs the measured part marked in the stacks | A tooling change |
| "Change" column marking noise as change with two runs per tree | 18 rows of this run were not marked as noise though the code was the same | A tooling change: more runs or a wider limit |
