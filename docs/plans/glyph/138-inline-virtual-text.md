# Change 138 Implementation Plan — Inline virtual text

Let a document show read-only text and swatches inside a line, between
its chars, the way Zed, VS Code and Neovim's inline extmarks show
inlay hints and color swatches. The text after an inlay moves right to
make room. The buffer stays the same. Cursors, selections, mouse
clicks, search hits and underlines all skip over the inlay. This
change builds the mechanism with no user-facing source. Change
[139](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/139-color-preview.md) is its first user (color swatches), and LSP
inlay hints can follow on the same mechanism.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [064](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/064-virtual-rows.md) (virtual rows, the block source
pattern), [049](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/049-mouse.md) (hit testing),
[ui.md](../../architecture/ui.md#panes),
[render.md](../../architecture/render.md#text),
[editing-model.md](../../architecture/editing-model.md#cursor-model).

## Scope recap

In scope:

- **Model** (`glyph-editor`, new `inlays` module):
  - `Inlay { pos, affinity, content }`. `pos` is a char offset in the
    document. `affinity` is `Before` or `After`: which side of `pos`
    the inlay sticks to when text is inserted exactly at `pos`.
    `content` is `Text { text, role }` (shaped in the role's color) or
    `Swatch { color }` (one cell, drawn as a rounded square).
  - `InlaySource` enum, ordered (`Test` now; `Colors` from 139; inlay
    hints later). For each document, the `Inlays` store keeps one
    sorted `Vec<Inlay>` per source, with a generation number. At one
    `pos`, inlays are ordered by source and then by insertion order.
  - Edits map each inlay's `pos` through the `ChangeSet` with its
    affinity. An inlay whose anchor char is deleted is dropped. The
    source rebuilds it when it next syncs.
  - `Editor::inlays(view, lines) -> Arc<[Inlay]>`, cached by document
    version and the store's generations, the same way
    `Editor::highlights` is.
- **Pane** (`glyph-ui`):
  - A row's shaped text is the line's content with each inlay put in
    at its offset. Text inlays insert their text. A swatch inserts one
    U+00A0 (no-break space, one cell) plus one U+2009 (thin space) as
    a gap. Syntax `ColorSpan`s are moved by the inserted bytes, and
    inlay text gets its role's color.
  - `InlayMap` per row (new, `glyph-ui`): it maps buffer char
    offsets to shaped char offsets and back. `Row::x(pos)` goes
    through it, so every quad drawn from buffer positions (selections,
    search hits, current-line marks, diagnostic underlines, inline
    changes, the cursor block and bar, the IME caret rectangle) lands
    on the right pixels.
  - A selection that spans an inlay draws one continuous quad under
    it. The cursor block never covers an inlay. A block on the char
    after an inlay starts after the inlay.
  - A swatch's square is a `RoundBox` that fills 70 % of a cell,
    centred in the cell. It is filled with the color made opaque, and
    always gets a 1 px border in `separator`, so `#0000` and colors
    close to the background stay visible.
  - Text inlays draw on a `RoundBox` in `inlay-background` (new theme
    key, default the theme's `selection` color at 30 % alpha). Swatches
    get no background.
- **Hit testing**: an x over an inlay maps to its `pos`. A click on its
  left half goes before it, on its right half after it. Both are the
  same buffer offset, so this only matters for affinity, which a
  click does not change. The 049 rules (line end, past the last line)
  stay as they are.
- **Cursor and motions stay logical.** `h` / `l`, word motions and
  sticky columns count graphemes of the buffer, as now. `j` / `k`
  keep the grapheme column, not the pixel column.
- **Cache**: inlays are part of the pushed line text and spans, so
  `Lines` and the shaping cache key on them with no changes.
- **Theme**: `inlay-foreground` and `inlay-background` in `[ui]` and
  `[colors]` (defaults: `comment` color and `selection` at 30 %).
  Bundled themes leave them at the default.
- **Docs**: `ui.md` (panes, hit testing), `editing-model.md` (editor
  state, cursor model note), `config.md` (two color keys),
  `CHANGELOG.md`.

Out of scope:

- Any user-facing source: color swatches are 139, LSP inlay hints are
  a later change.
- Inlays on virtual rows (064), in the git log view and on conflict
  marker lines (they draw their own badges).
- Clickable inlays (LSP `InlayHintLabelPart.command`, a color picker
  on a swatch).
- Moving the cursor onto an inlay, or selecting it.
- Inlays after a line's end. 136 places its own text after lines, and
  merging the two waits until both have landed.

## Sources of truth

- Zed `InlayMap` (`crates/editor/src/display_map/inlay_map.rs`):
  buffer offset ↔ inlay offset, bias at equal offsets.
- Neovim `nvim_buf_set_extmark(..., { virt_text_pos = "inline" })`
  and `right_gravity`: affinity on insert at the anchor.
- VS Code color decorator: a swatch before the color text, one
  square, a border so dark colors show on dark themes.
- Change 064 (`RowMap`, `BlockSource`, generations), change 049
  (`Carets::offset`, stale-frame rule).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Split from 139 | Mechanism alone, a `Test` source, then 139 uses it | Maintainer's choice. Each part reviews on its own, and inlay hints reuse the mechanism without color code in it |
| Experiment or core | Core (no flag: nothing shows until a source adds inlays) | Follows 139's choice; it is infrastructure |
| Where inlays live | Per document in the editor, like 064's blocks; views read them per line | Every view of a document shows the same inlays. The pane stays read-only |
| Positions | Char offsets with `Before` / `After` affinity, mapped through `ChangeSet` | The same unit as selections. Affinity decides whether typing at a swatch pushes it along |
| Swatch shape | Placeholder cell in the shaped text plus a `RoundBox` quad | A quad gives an exact square in any font. A `■` glyph depends on the font and can't show a border |
| Swatch with alpha | Opaque fill + 1 px `separator` border | A checkerboard at one cell is noise. Alpha is visible in the text next to it |
| Cursor over inlays | Logical: graphemes of the buffer, never on an inlay | Zed and Helix do the same. Commands and LSP positions stay exact |
| Vertical motion column | Grapheme column, as now | A pixel column would change `j` / `k` for every line with an inlay, and 125 (soft wrap) owns screen-row motion |
| Selection drawing | Continuous across inlays | A gap reads as two selections |
| New theme keys | `inlay-foreground`, `inlay-background` | Text inlays need a dim look that themes can set. Swatches use neither |
| Version bump | Next patch, untagged | Refactor-level infrastructure with two new optional theme keys (before 1.0) |

## Files created / modified

Created:

- `docs/plans/changes/138-inline-virtual-text.md` (this file)
- `crates/glyph-editor/src/inlays.rs` (model, store, edit mapping)
- `crates/glyph-ui/src/inlay_map.rs` (buffer ↔ shaped offsets per row)

Modified:

- `crates/glyph-editor/src/document.rs` (store, mapping on edit),
  `editor.rs` (`inlays`, cache), `lib.rs`
- `crates/glyph-ui/src/pane.rs` (`lines` pushes inlays, `Row::x`,
  block, bar, swatch quads, text inlay backgrounds), `lines.rs` if a
  push needs inserted spans, `panes.rs` and `hit.rs` (mapping back),
  `theme.rs`
- `crates/glyph-config/src/config.rs` and `theme.rs` (two color keys)
- `crates/glyph-ui/tests/scene.rs` (snapshots)
- `crates/glyph-bench/benches/virtual_rows.rs` (inlay case)
- `Cargo.toml` (version), `Cargo.lock`
- `docs/architecture/ui.md`, `editing-model.md`, `config.md`,
  `docs/roadmap.md`, `CHANGELOG.md`

## Phase A — Model

1. `Inlay`, `InlayContent`, `Affinity`, `InlaySource`, the store with
   generations.
2. Edit mapping through `ChangeSet` with affinity. Drop on a deleted
   anchor.
3. `Editor::inlays(view, lines)` with its cache. `InlaySource::Test`
   for tests.

## Phase B — Drawing

1. `InlayMap` per row: build from a line's inlays, `to_shaped`,
   `to_buffer`.
2. `EditorPane::lines` pushes the merged text and moved spans.
3. `Row::x` and the cursor block and bar use the map. Swatch quads,
   text inlay backgrounds, theme keys.

## Phase C — Hit testing and docs

1. Text hits map back through the row's `InlayMap`.
2. Bench case, scene snapshots, docs, changelog, version, roadmap,
   plan status.

## Tests

- Model: mapping with each affinity on an insert at `pos`, before it,
  after it; a deletion over the anchor drops it; a replace across
  three inlays; order at one `pos` by source then insertion; the
  generation bumps on a source update; undo moves inlays back with the
  text (proptest: random edits keep `pos` sorted and in range).
- `InlayMap`: no inlays is the identity; one text inlay; a swatch; two
  at one offset; at line start and at content end; non-ASCII and
  combining chars before and after; round trip `to_buffer(to_shaped(p))
  == p` for every buffer offset (proptest).
- Pane: syntax spans after an inlay keep their colors on the same
  chars; a selection across an inlay is one quad; the cursor block on
  the char after an inlay starts after it; the insert bar at an inlay's
  `pos` goes before or after it by affinity; a diagnostic underline
  past an inlay is moved.
- Hit: left and right half of a swatch and of a text inlay; past the
  line end; a line with no inlays gives the same offsets as before
  (fixture).
- Scene snapshots: a swatch, a text inlay, both on one line, a
  selection across them, `#00000000` with its border.
- Bench: `virtual_rows` gains a 4K frame with 4 inlays on every
  visible line. Without inlays, frame time stays within noise of
  today's `scroll_frame_4k`.
- `make ci`.

## Definition of done

- A source can add inlays to a document; they draw inside lines with
  the text after them moved right; cursors, selections, clicks and
  marks skip them; they follow edits.
- Version is the next patch; `CHANGELOG.md` `## [x.y.z] - <date>
  (untagged)` under **Added**: "Themes and `[colors]` take
  `inlay-foreground` and `inlay-background`, for text shown inside
  lines that is not part of the file."
- Docs updated, roadmap row and plan status filled, `make ci` passes.

## Open risks to watch during implementation

- Shaping: inserted text can break ligatures and kerning across the
  inlay (`->` split by an inlay). This is intended. RTL runs with an
  inlay inside may reorder visually; `Carets` already handles RTL
  clusters, so test one Arabic line.
- Horizontal scroll (124) must measure line width with inlays
  included, or the cursor can scroll out of view. Whichever of 124 and
  138 lands second wires it.
- Soft wrap (125) must wrap the shaped text with inlays, and must not
  wrap inside a swatch's placeholder. 125 lands after this one or
  takes it into account.
- `Hit` relies on the frame's shaped lines. The stale-frame rule (a
  changed version or generation answers `Hit::None`) must include the
  inlay generations.
- Many inlays on one long line (a minified CSS file with thousands of
  colors): the map is linear per row and only visible rows are built,
  but a 10 000-char line with 1 000 swatches gets its own bench point.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Soft wrap left to 125 ("125 lands after this one or takes it into account") | 125 had landed (0.7.5), so this change wraps with inlays: `wrap::breaks` takes each line's inlays and puts each on the row of the char it sticks to (the one before for `Before`, after for `After`, the line break at the end), `WrapCache` keys on them, `Wrap` carries the document's store, `set_inlays` keeps a shown cursor line on screen; `inlay_on_row` gives the pane the same row rule. Adds `wrap.rs`, `rows.rs` | Maintainer's choice ("make the best"): without it a wrapped row with inlays runs past the pane's edge. Binding by affinity keeps a type hint with its name instead of starting the next row |
| At one `pos`: by source, then insertion order | `Before` inlays first, then by source, then as given | It is the order typing at `pos` leaves them in, so nothing jumps when text is typed there, and the insert bar sits between the two groups |
| Inline diagnostics untouched | Their pointer column counts the cells of the inlays before it on its row; `DiagnosticsKey` holds the inlays' generation (`inline_diagnostics.rs`) | Change 136 had landed: without it the `└─` points left of its char |
| Label jumps untouched | The visible-column scan of a view scrolled sideways counts inlay widths (`label.rs`) | Labels near the edges would be offered for chars scrolled out by inlays |
| `Editor::inlays(view, lines)` | Also `Editor::set_inlays(document, source, inlays)` and `inlays_generation(view)` | The setter a source calls, and the generation `Panes` keys its rows and its stale-frame rule on |
| Bundled themes leave the keys at the default | The built-in `dark.toml` sets both to the default values | `builtin_dark_sets_every_ui_key` wants every key there; the defaults are dark's |
| `Text { text, role }` in the role's color | `Role::Text` draws in `inlay-foreground`, other roles in their color; control chars in a text show as spaces | Gives `inlay-foreground` its use; a line break in an inlay would break the row |
| Theme mapping in `glyph-config` and `glyph-ui` | Also `crates/glyph/src/app.rs` (theme from colors and its test) | The binary builds the UI theme from `Colors` |
| Pane unit tests in `pane.rs` | The pane cases are scene snapshots and assertions in `tests/scene.rs`, editor cases in `glyph-editor/tests/inlays.rs`, hit cases in `tests/hit.rs` | They need a shaped frame; `glyph-ui` gains `proptest` as a dev-dependency for the map round trip |

## Status

Done in 0.11.17 (untagged). `virtual_rows` bench (medians, dev
container, after a run of master's build): `scroll_frame_4k` 454 µs
without blocks (549 µs before) and 561 µs with blocks (559 µs before),
within noise; `scroll_frame_4k_inlays` 881 µs; `long_line_swatches_frame_4k`
295 µs.

| Deferred | Why | Where it would go |
|---|---|---|
| LSP inlay hints | A source of its own, with requests and resolve | Follow-up change on this mechanism |
| Clickable inlays | No source needs them yet | With inlay hints or a color picker |
| Inlays after line end | 136 has its own text after lines | Merge once 136 and 138 have both landed |
