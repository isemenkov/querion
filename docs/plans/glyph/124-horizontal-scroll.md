# Change 124 Implementation Plan — Horizontal scroll

Lines longer than the pane run past its right edge, and a cursor there
is not drawn (`ui.md`: "No horizontal scroll yet"). This change gives
each view a horizontal scroll offset that follows the primary cursor,
scrolls sideways with the wheel and touchpad, and shows a horizontal
scrollbar when a visible line is wider than the text area. Soft wrap is
change [125](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/125-soft-wrap.md), built on this one. Roadmap row:
[docs/roadmap.md](../../roadmap.md#change-requests). Builds on
[ui.md](../../architecture/ui.md) (panes, scrollbar, hit testing),
[editing-model.md](../../architecture/editing-model.md) (views,
scrolling, mouse), [render.md](../../architecture/render.md) (`Carets`,
line cache).

## Scope recap

In scope:

- **View state** (`glyph-editor`): `View::left: f32`, the logical
  pixels of text scrolled off the left edge, 0 for a new view. A
  `follow` flag set by every path that calls `scroll_to_cursor`
  (motions, edits, selection changes, view size changes, jumps) and by
  `set_view_size` when the width changes.
- **Following the cursor**: each frame, before drawing, `Panes` reports
  per view the primary cursor's x span on its line (from that line's
  `Carets`, shaping it through the line cache if needed), the text
  area width and the widest visible line. The binary passes them to
  `Editor::follow_x(view, FollowX { start, end, width, widest, cell })`.
  With `follow` set, `left` moves as little as it can so the span lies
  inside the area with `H_SCROLL_OFF` (3) cells on each side, fewer in
  narrow areas, never below 0; then `follow` clears. Without it only
  the clamp below applies.
- **Clamp**: `left` stays in `0..=max(0, widest + cell − width)` when
  the wheel or scrollbar moves it; following the cursor may pass it
  (the cursor's line is visible, so it is in `widest` anyway).
  Scrolling vertically onto short lines keeps `left` (the scrollbar
  still shows where the view is); the next cursor move follows.
- **Wheel and touchpad** (`glyph` binary, `mouse.rs`): `Wheel` keeps a
  horizontal rest next to the vertical one. `PixelDelta.x` scrolls by
  its travel in logical pixels (smooth); `LineDelta.x` and a vertical
  `LineDelta` with Shift held scroll `scroll-lines × 2` cells per notch.
  `Editor::scroll_view_x(view, dx)` applies it with the clamp; the
  cursor does not move (as the vertical wheel since change 049, the
  cursor may then be off screen until it moves).
- **Drawing** (`glyph-ui`): `EditorPane` shifts its text origin by
  `−left`: line rows, virtual rows (064 blocks), selections, search
  hits, diagnostics, cursors, IME caret area. Current-line and block
  background quads stay full width. Gutter unchanged. Text is clipped
  to the text area as today.
- **Horizontal scrollbar**: drawn over the bottom of the text area,
  `WIDTH` tall and `MARGIN` above the edge, left of the vertical bar,
  only when `widest > width` or `left > 0`; thumb length
  `width / max(widest, left + width)` of the track, at least two cells;
  colors `scrollbar` / `scrollbar-focused`. No ticks. Pressing the
  track moves the thumb's middle there, dragging the thumb scrolls,
  both through `scroll_view_x_to`. `Hit::HScrollbar { view, part }`.
- **Hit testing and drag**: text hits add `left` to x before
  `Carets::offset`. A drag held past the left or right edge of the text
  autoscrolls sideways (`autoscroll` steps of cells, as vertical
  autoscroll steps of lines) and extends the selection.
- **Popups** (completion, hover, signature) anchor at the cursor's
  drawn x, so they follow the offset; a cursor scrolled off screen
  anchors at the nearer edge.
- **Docs**: `editing-model.md` (views, scrolling, mouse), `ui.md`
  (panes, scrollbar, hit testing; drop "No horizontal scroll yet"),
  `CHANGELOG.md`.

Out of scope:

- Soft wrap (change 125).
- Keyboard commands that scroll the view sideways without the cursor
  (Vim `zh zl zs ze`): every command needs a key, none is asked for.
- Shaping only the visible window of very long lines (research
  "Long lines"); shaping stays whole-line.
- Horizontal scroll in panels, pickers, popups and the minibuffer.
- Saving `left` in sessions: it follows the restored cursor.

## Sources of truth

- `crates/glyph-editor/src/view.rs`, `editor.rs` (`set_view_size`,
  `scroll_to_cursor_keeping`, `scrolled_top`), `mouse.rs`
  (`scroll_view`, autoscroll).
- `crates/glyph-ui/src/pane.rs` (`Rows.origin`, `clip`), `panes.rs`
  (`viewports`), `scrollbar.rs`, `hit.rs`, `popup.rs`.
- `crates/glyph-render/src/text.rs` (`ShapedLine::width`, `carets`).
- `crates/glyph/src/app.rs` (`redraw`: viewports before the frame),
  `crates/glyph/src/mouse.rs` (`Wheel`, `Held`).
- Prior art: VS Code and Zed (minimal follow, pixel offset, Shift+wheel
  sideways, horizontal scrollbar over the text), Helix (horizontal
  follow with scroll-off).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment | No, core | Maintainer's answer; a hidden cursor is a defect, not something to try |
| Offset unit | Logical pixels (`f32`), cursor span from shaping | Exact with every font: CJK from a fallback face is about 1.67 cells in JetBrains Mono, emoji and icons differ too; a cell count would hide or clip the cursor there. Columns from `unicode-width` were the alternative |
| Who measures | `Panes` reports cursor span and widths before the frame, the editor decides `left` | Same pattern as `set_view_size`; scroll state stays in `glyph-editor` and testable without a window; no one-frame lag |
| Follow trigger | `follow` flag set where `scroll_to_cursor` runs | Wheel and scrollbar scrolling must not snap back to the cursor every frame |
| Follow style | Minimal move, 3-cell scroll-off | Matches the vertical scroll-off (3 lines); no half-screen jumps |
| Clamp width | Widest visible line | Measuring every line of a large file costs shaping it; visible lines are shaped anyway. The thumb can change size while scrolling vertically (as in Zed) |
| Shift+wheel | Sideways | Convention in VS Code, Zed, browsers; mice without a tilt wheel have no other way |
| Scrollbar | Shown only when needed, over the text bottom | Matches the vertical bar (over the text, no column lost); no row taken from the text |
| New config keys | None | Behaviour needs no setting; `scroll-lines` covers notch size |
| Version bump | Next patch, untagged | New backwards-compatible feature before 1.0 |

## Files created / modified

Created:

- `docs/plans/changes/124-horizontal-scroll.md` (this file)

Modified:

- `crates/glyph-editor/src/view.rs`, `editor.rs`, `mouse.rs`, `lib.rs`
  (exports)
- `crates/glyph-ui/src/pane.rs`, `panes.rs`, `scrollbar.rs`, `hit.rs`,
  `popup.rs`, `compositor.rs`
- `crates/glyph/src/app.rs`, `mouse.rs`
- `crates/glyph-bench` (frame with a scrolled long line)
- `Cargo.toml` (version), `Cargo.lock`
- `docs/architecture/editing-model.md`, `ui.md`, `docs/roadmap.md`,
  `CHANGELOG.md`

## Phase A — View offset and follow

1. `View::left`, `follow`; set `follow` in `scroll_to_cursor_keeping`
   and on width changes.
2. `FollowX`, `Editor::follow_x`, `scroll_view_x`, `scroll_view_x_to`
   with the clamp; `left()` getter. Unit and property tests.

## Phase B — Measuring and drawing

1. `Panes::viewports` adds cursor span, widest visible line and cell
   width per view; `redraw` calls `follow_x` after `set_view_size`.
2. `EditorPane` origin shifted by `left` for every text-relative draw;
   popups anchor at the shifted x.

## Phase C — Mouse and scrollbar

1. `Wheel` horizontal travel, Shift+wheel; `scroll_view_x`.
2. Text hits with `left`; sideways drag autoscroll.
3. Horizontal scrollbar drawing, `Hit::HScrollbar`, track press and
   thumb drag.

## Tests

- `glyph-editor`: follow moves right past the edge and left before it
  by the least amount with the scroll-off; narrow areas shrink the
  scroll-off; `left` never below 0; wheel clamp at both ends; no follow
  without the flag; a width change follows. Property test: after
  `follow_x` with the flag, the span lies inside the area whenever it
  fits.
- `glyph-ui`: pane draws a long line shifted (glyph x, cursor quad,
  selection quad, hit and diagnostic quads move by `left`); hits map
  back with the offset; scrollbar thumb size and position, absent when
  lines fit; `Hit::HScrollbar` regions.
- `glyph`: `Wheel` horizontal rest, Shift turning vertical notches
  sideways, touchpad pixels.
- `glyph-bench`: a frame scrolled 2000 px into a 4 KiB line costs no
  more than an unscrolled one beyond noise.

## Definition of done

- Cursor at the end of a line longer than the pane is drawn, with 3
  cells after it, in the focused and unfocused panes.
- Wheel with Shift, tilt wheel and touchpad scroll sideways; the
  scrollbar shows and drags.
- `make ci` passes.
- `Cargo.toml` version one patch up, `CHANGELOG.md`
  `## [x.y.z] - <date> (untagged)` with an Added entry; roadmap row
  `done`; `ui.md`, `editing-model.md` updated.

## Open risks to watch during implementation

- Shaping the cursor's line in `viewports` before the frame: it must hit
  the same cache entry the frame uses (same text, spans, settings), or
  the line is shaped twice.
- RTL lines: the cursor span from `Carets` is right-to-left; follow
  must use min/max of the span.
- Very long lines (MB) are still shaped whole; scrolling them is as
  slow as drawing them today.
- `widest` changing frame to frame makes the thumb resize; acceptable
  if it does not jitter while dragging (use the drag's start widest).
- Change 125 must set `left` to 0 and skip the bar while wrap is on.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `Panes::viewports` measures before the frame, shaping the cursor's line through the cache | `Compositor::frame` split into `shape`, `follows` and `render`; the measure comes from the frame's own shaped lines between shaping and drawing, `frame` stays as `shape` + `render` | No second lines pass or cache lookup per frame (the plan's first open risk); following changes only `left`, which no shaped line depends on, so there is still no one-frame lag |
| `FollowX { start, end, … }` | `FollowX { cursor: Option<(start, end)>, … }`, passed every frame | A cursor whose line is not drawn has no span; the call still records `width` and `widest` for the wheel and scrollbar clamp. The flag clears either way, so a later vertical scroll does not snap sideways |
| Thumb length `width / max(widest, left + width)` | `width / max(widest + cell, left + width)` | The same extent as the wheel clamp, so dragging the thumb to the end reaches the cell after the widest line |
| `popup.rs` changed | Not changed | Popups anchor at `place`, which now shifts by `left` and clamps a cursor scrolled off to the nearer edge |
| `Editor::set_blocks` not named | Keeps the follow flag as it was | New git diff blocks would otherwise pull a view scrolled sideways back to the cursor |
| Bench "no more than unscrolled" | `frames::long_line_4k`: 175 µs unscrolled, 152 µs scrolled 2000 px (median) | Met |

## Status

Done in 0.7.4 (untagged).

| Deferred | Why | Where it would go |
|---|---|---|
| `zh zl zs ze` view-scroll commands | Not asked; each needs a key | A change when asked |
| Windowed shaping of very long lines | Separate performance work | Long-line change |
| Horizontal scroll in panels and pickers | They truncate rows by design | A change when asked |
