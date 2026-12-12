# Change 015 Implementation Plan — Grid tint in the gutter

A result grid of a connection with a `color` (change
[011](011-connection-colors.md)) is tinted over its text area and its
`GridHeader`, but the gutter left of the rows (line numbers and signs)
stays on plain `gutter-background`. The tinted grid then looks cut off
at the gutter's edge. Lay the tint over the gutter too, so the whole
pane below the tab bar and above the status line carries the
connection's color.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [ui.md](../../architecture/ui.md#result-grid) (result grid
tint, `GridHeader`) and [ui.md](../../architecture/ui.md#gutter)
(gutter fill, current line).

## Scope recap

In scope:

- `Gutter::render_in`: when `Editor::grid_tint(view)` is set, one quad
  in the tint over the gutter's area, after its `gutter-background`
  fill and the focused pane's current-line highlight, under the line
  numbers and signs (text). The same order as the text area: fill,
  current line, tint.
- A pane that is not a colored connection's grid draws its gutter as
  now.

Out of scope: tinting the status line, the tab bar, the scrollbar or
non-grid documents; changing the tint strength or the text area and
header tint. See the deferral table.

## Sources of truth

- `crates/querion-ui/src/gutter.rs` (`Gutter::render_in`, fill at the
  top of the draw).
- `crates/querion-ui/src/pane.rs` (`EditorPane::render_in`, the text
  area's tint after the current line) and `grid.rs`
  (`GridHeader::render`, header tint over the pane's full width).
- `crates/querion-ui/src/panes.rs` (`Pane` layout: `grid_header` spans
  the pane, `gutter` and `text` split the rows' height).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core, a fix of change 011 | The tint was meant to mark the whole grid; the gutter was missed |
| Where the quad goes | `layer.under`, after the gutter's fill and current line | The gutter draws its fill there; a quad in `base` would lie under the fill and not show |
| Over the current line | Yes, as in the text area | Same look across the row: the highlight shows through the blended tint |
| Version | Next patch, untagged | Fix, nothing breaks |

## Files created / modified

- Modified: `crates/querion-ui/src/gutter.rs`,
  `crates/querion-ui/tests/scene.rs`.
- Modified: `docs/architecture/ui.md` (result grid tint, gutter),
  `docs/roadmap.md` (row), `CHANGELOG.md`, `Cargo.toml` and
  `Cargo.lock` (version).

## Phase A — Gutter tint

In `Gutter::render_in`, after the current-line quads, push the grid's
tint over `area` when `editor.grid_tint(self.view)` is `Some`.

## Phase B — Records

Version, changelog (`### Fixed`), `ui.md`, roadmap row, this plan's
status.

## Tests

- `scene.rs`: `a_colored_connection_s_grid_is_tinted_under_its_rows_and_header`
  also finds one tint quad in `under` whose rect is the gutter's area
  (left of the text area, same rows), pushed after the gutter's
  `gutter-background` quad.
- A grid of an uncolored connection, and a plain document, push no
  tint quad in the gutter (existing snapshots stay unchanged).
- Locally: `docker compose run --rm dev cargo nextest run -p
  querion-ui`, `make lint`; the full check is the `CI` workflow.

## Definition of done

- A colored connection's grid shows the tint across gutter, rows and
  header; other panes look as before.
- `ui.md` says the gutter carries the tint.
- `Cargo.toml` at the next patch, `Cargo.lock` updated offline,
  `CHANGELOG.md` has `## [x.y.z] - YYYY-MM-DD (untagged)` with a
  `### Fixed` line.

## Open risks to watch during implementation

- `gutter-background` differs from `background` in most themes, so the
  tinted gutter keeps a slightly different shade from the tinted rows;
  intended, the gutter stays told apart from the text.

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Planned 2026-12-12. Implemented 2026-12-12 as 0.4.10 (untagged);
`querion-ui` tests and `make lint` pass locally, the full check is left
to the `CI` workflow.

| Deferred | Why | Where it would go |
|---|---|---|
| Tint of the status line and scrollbar of a colored grid | Not asked | A later change after use |
