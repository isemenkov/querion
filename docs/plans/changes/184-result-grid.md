# Change 184 Implementation Plan — Result grid (S54)

Results become a grid: aligned columns under a header that stays, NULL
drawn apart, cells and rows selected and copied as TSV or CSV, and more
pages read as the view nears the end.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [180](180-database-helper.md),
[059](059-git-log-view.md) (a generated document drawn its own way),
[140](140-breadcrumbs.md) (a row over the pane),
[124](124-horizontal-scroll.md), [138](138-inline-virtual-text.md).

## Scope recap

In scope:

- **Grid document**: a generated document, one line per row, no final
  line break, cells padded to the column's width and joined by ` │ `.
  The editor keeps beside it `Grid { columns, cells, widths }` per
  document; several grids can be open. Motions, `/` search, mouse,
  scrolling, splits and tabs work on the text unchanged. It replaces
  180's tab-separated text.
- **Widths**: the widest of header and first page's cells in display
  cells, 40 at most, 3 at least. Later pages do not change them. A
  longer cell is cut with `…`; line breaks, tabs and other control chars
  show as `⏎`, `→` and `·`. Numbers align right. `database_column_fit`
  fits the cursor's column to its loaded rows (200 at most),
  `database_column_widen` and `_narrow` change it by 4 cells × the
  count. A change rewrites the text, cursors kept on their cells.
- **Wide text**: padding uses display width and each row keeps its cell
  offsets in chars, shared by rows that are plain ASCII.
- **Header**: a row of column names under the breadcrumbs, in place
  while scrolling down and moving with the text sideways; the cursor's
  column name in `foreground`, others dimmed, key columns marked by a
  key icon (a new `Icon::Key`; `*` without icons). The breadcrumbs show the connection, and
  the statement's first line.
- **NULL** shows as `NULL` in `status-inactive-foreground`; the text
  `NULL` draws as any text. Binary cells show `0x…` of up to 16 bytes and
  the size.
- **Row numbers** in the gutter are the result's, from 1.
- **More pages**: asked once when a view's cursor or bottom is within
  200 rows of the end, as the git log does. Going to the last line asks
  on until `esc`, the end or the cap. The status bar shows `1 200+ rows`
  while there are more.
- **Cap**: 200 000 rows or 256 MiB of cells, then the message `stopped
  at <n> rows; export reads them all` and the run is closed.
- **Commands**: `database_cell_next`, `_cell_prev`, `_cell_down`,
  `_cell_up` (select the whole cell; with a count), `database_row_select`,
  `database_column_select` (one selection per loaded row, 10 000 at
  most), `database_copy_tsv`, `database_copy_csv` (cells touched
  by the selections, whole values, NULL as empty; `_with_header` for
  both), `database_show_cell` (the value in the hover popup, JSON
  indented, `first 64 KiB of 3 MiB` when the helper cut it).
- **Copied values**: whole as held, not as shown. A value the helper cut
  is refused: `<column> is longer than 64 KiB; export it`.
- **Layer** `[database-grid]` in the keymap, as `[git-log]`, with the
  grid keys of 078's table.

Out of scope: editing (190), sorting and filtering in the grid,
aggregates, a transposed view, freezing columns, remembered widths.

## Sources of truth

- `crates/glyph-editor/src/git_log.rs` (batches, `fit_git_log`, cursors
  kept), `breadcrumbs.rs`, `crates/glyph-ui/src/` (`panes.rs`,
  `breadcrumbs.rs`, `gutter.rs`), `crates/glyph-editor/src/keymap.rs`
  (`lookup_git_log`), `popup.rs`.
- RFC 4180 for CSV; DataGrip's grid for behaviour.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| View kind | A generated document with a cell map, not a new kind of view | 078 names the hex view as a "non-text view"; it landed as a read-only text document (072), as did the git log (059): Glyph has no non-text view. Motions, search, selections, mouse and splits come for free; a new view kind would redo each |
| Cell selection | Plain text selections placed on cells by commands | Multiple selections already express cells, rows and columns |
| Fixed widths after the first page | Yes, with commands to change them | Text moving under the cursor while pages arrive is worse than a cut cell |
| 40 cells at most | Constant | Fits several columns in a split; `column_fit` and the popup show the rest |
| Header row | A pane row of its own, height kept when empty | A header inside the text scrolls away; the breadcrumbs row is taken |
| Memory cap | 200 000 rows or 256 MiB | Well past what is read by eye; the rope and cells stay bounded |
| A closed run | The grid stays with its loaded rows and says `more rows were not read` at its end | The rows are still worth reading and copying |
| Keys | A layer with default keys, hiding normal mode keys that only edit text | Core commands have keys (rule 4 of `docs/keymap.md`); a grid is read-only, so the hidden keys do nothing there but `x`, `y` and `K`, whose grid forms mean the same; `space y` still copies text |
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph-editor/src/database_grid.rs`,
`crates/glyph-ui/src/grid.rs`, `crates/glyph-editor/tests/database_grid.rs`.

Modified: `crates/glyph-editor/src/` (`database.rs`, `document.rs`,
`keymap.rs`, `input.rs`, `breadcrumbs.rs`, `commands.rs`, `editor.rs`),
`crates/glyph-config/src/keymap.rs`, `crates/glyph-ui/src/` (`panes.rs`,
`pane.rs`, `gutter.rs`, `hit.rs`, `icons.rs`, `status_bar.rs`),
`crates/glyph/src/database.rs`, `crates/glyph-ui/tests/scene.rs`,
`crates/glyph-bench/benches/`, `docs/keymap.md`, `docs/architecture/`
(`database.md`, `ui.md`, `editing-model.md`),
`crates/glyph-config/src/default_keymap.toml`, `docs/roadmap.md`,
`CHANGELOG.md`.

## Phase A — Model

1. `Grid`: widths, row text, cell offsets, cell at a char, cap.
2. Pages appended, width changes with cursors kept.

## Phase B — Drawing

1. Header row, gutter numbers, NULL and binary spans, hit testing.

## Phase C — Commands and docs

1. Cell, row and column commands, copies, cell popup, layer.
2. Docs, changelog, version, roadmap, status.

## Tests

- Row text: empty result, no columns, one column, NULL against the text
  `NULL`, cut cells, control chars, CJK, combining marks and emoji
  aligned, right-aligned numbers; `proptest`: each cell's char range
  holds its shown text and ranges tile the line.
- Copy: quotes, commas, line breaks, NULL, partial and several
  selections, cut values refused.
- Pages: asked once near the end, stopped at the end and the cap,
  nothing asked after the run closed or the helper was lost.
- Scene snapshots: header, sideways scroll, NULL, focused and unfocused,
  a split. Hit tests: a click in a cell past wide chars.
- Bench: appending a 200-row page of 30 columns to 100 000 rows, and a
  4K frame over it, recorded; no frame over the typing budget.
- `make ci`.

## Definition of done

- A million-row `SELECT` shows its first page at once and scrolls without
  a visible stop; values copy whole.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- Wide rows (hundreds of columns) make very long lines; horizontal
  scroll shapes whole lines, so the cost of a 10 000-char line is
  measured in Phase B first.
- Glyphs whose drawn width differs from their cell width (some emoji)
  break alignment; the header uses the text's own x positions.

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Planned 2026-11-24.

| Deferred | Why | Where it would go |
|---|---|---|
| Sorting and filtering in the grid | Not asked for | Later change, on the server side |
| Transposed row view, frozen columns | Not asked for | Later change if asked |
