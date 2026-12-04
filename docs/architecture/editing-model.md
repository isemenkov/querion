# Editing model

Emacs concepts as the frame, Helix selection-first editing as the
interaction. Source: custom-drawn research, "Reconciling Editing
Paradigms"; feature list in [scope.md](scope.md).

Crate: `querion-editor` (pure) owns `Editor`, `Document` (text, history,
syntax tree), `View`, modes, the command registry, `Context` and the
commands. It builds on `querion-core` for text and transactions,
`querion-syntax` for trees and `querion-config` for settings
([workspace](workspace.md)).

## From Emacs

- **Buffer vs view.** A `Document` holds text; a `View` is a viewport
  onto one document with its own selections and scroll. One document can
  be shown in several views (splits) at once.
- **Commands are named, first-class actions.** Every user action is a
  command in a registry. Keymaps, the command palette and the minibuffer
  all invoke commands by name.
- **Layered keymaps.** Lookup order: minor modes (temporary, additive),
  then major mode (per language), then global. Keymap layering is
  separate from the editing mode (normal, select, insert).
- **Minibuffer.** One prompt line for commands that need arguments (open
  file, search, `:` commands). Simplified: built-in commands only, no
  interpreter.

## From Helix

- **Select, then act.** Motions create or extend selections; actions
  (`d`, `c`, `y`, …) work on the current selections and take no motion
  argument.
- **Multiple selections are the base case.** A selection is a non-empty
  list of ranges with one primary; one cursor is a list of one.
- **Modes:** normal, select (motions extend), insert. More modes need
  a plan.
- **Commands do not keep state.** A command takes `&mut Context` (a
  borrow of the `Editor` plus count, register and pending input for
  this one invocation), reads selections, and applies its effects
  through `Context`: a `Transaction` (see [core.md](core.md)), a new
  selection, undo / redo, a mode change. File and process effects are
  queued as requests the binary carries out. `Editor` records history,
  maps other views and raises the version in one place, so no command
  can skip one; commands stay testable without a window.

## Editor state

`querion-editor` (change [007](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/007-editor-documents-views-modes.md)):

- **Ids.** `DocumentId`, `ViewId` (and `WindowId` since change
  [115](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/115-linked-windows.md)): numbers from
  per-kind counters, never reused, so a stale request or worker result
  cannot hit a new document.
- **Documents.** `Document`: rope, `History`, optional path, a
  `version` raised by every change to the text (apply, undo, redo; not
  by selection-only or identity changes), and the whole-file flag
  ([core.md](core.md#limits)) set once on open. Text changes only
  through `Editor`. A document with no view stays open. Since change
  [021](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/021-open-and-save.md) also its `encoding()`
  (`Utf8` / `Utf8Bom`), `read_only()` (`None`, `Some(InvalidUtf8)`,
  `Some(Binary)`) and the saved revision.
- **Files** (change 021). `Editor::open_file(path, FileText { text,
  encoding, read_only })` shows the file in the focused view, cursor
  at 0. Since change [046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md)
  the document shown there before stays open (a [tab](#tabs)) unless it
  has no path, is unmodified and no other view shows it (the start-up
  scratch); until then every unmodified one closed. `mark_saved(document, revision)` records
  the revision on disk; `mark_unsaved` records none (file deleted).
  `reload(document, version, &ChangeSet, &FileText)` applies the
  change as one sealed revision (undo takes it back), maps every
  view's selection and settles it into the mode, takes encoding,
  read-only state and line ending from the file and reads unmodified;
  for a stale version it changes nothing and returns false. It is the
  one path that changes a read-only document. Reading and saving are
  the binary's ([files.md](files.md#reading-files)).
- **Modified.** `is_modified()`: the saved revision is not the current
  one. Undo back to the saved text reads unmodified, another undo
  branch modified; a save records the revision its request was taken
  at, so edits made while it ran stay modified.
- **Read-only.** `apply`, `undo`, `redo` and `insert_text` refuse a
  read-only document with `EditorError::ReadOnly` (`the file is
  read-only: invalid UTF-8` / `binary`), in `Editor` so no command can
  skip it; `open_below` and `write` check first. Motions and mode
  changes work.
- **Message.** `Editor::set_message` / `message()`: one line of text in
  the minibuffer, cleared by the next key and by opening a prompt. The
  binary sets it for file outcomes, quit outcomes, the first startup
  config problem and errors returned by `key` and `insert_text`. Since
  change [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md) `say_of_server` sets one
  of a language server: it replaces another server's, not one a
  command set since the last key.
- **Views.** `View`: its document, its selection, `top` (first
  visible line; since change 064 a `Top`, see virtual rows) and
  `height` (visible rows, 0 until the UI sets it),
  since change 015; since change 028 also the wanted column of
  vertical motions ([cursor model](#cursor-model)); since change
  [039](../plans/glyph/039-splits.md) `width` (text columns, 0 until
  set) and `focused_at`, the editor's focus count when it last got
  focus; since change
  [044](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/044-marks-and-jump-list.md) its jump list
  ([jumps and marks](#jumps-and-marks)), copied by a split and kept
  when the view shows another document.
  `Editor::set_view_size(view, rows, columns)` sets both sizes
  from the layout each frame. Two views of one
  document scroll independently, and page down or "keep the cursor
  visible" run without a window.
- **Scrolling.** After `apply`, `undo`, `redo`, `set_selection`,
  `run` (focused view) and a height change, the view concerned scrolls
  as little as needed to keep its primary cursor's line visible with a
  scroll-off of 3 lines, `min(3, (height − 1) / 2)` in short views,
  and no scroll-off below the last line (the view never scrolls past
  it). Other views on an edited document keep their top line, clamped
  to the last line. Height 0 only clamps the top line. Since change
  064 all of this counts rows, not lines (below).
- **Page moves** (change
  [127](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/127-page-and-screen-motions.md)).
  `page_down` / `page_up` scroll the focused view by its height less
  two rows, `page_cursor_half_down` / `page_cursor_half_up` by half
  its height, times the count; the top stops where the wheel's does
  (`mouse::top_within`). Every cursor moves as many rows at its
  [sticky column](#cursor-model) (x while lines wrap), to the first or
  last line past the text's ends, so the primary keeps its screen row;
  it is held inside the scroll-off band of the new top, as the wheel
  holds it. Height 0 does nothing. `goto_window_top` /
  `goto_window_bottom` go to the start of the text row the scroll-off
  away from the edge (the edge row itself when the view shows that end
  of the text), a count `n` counting `n − 1` rows from it;
  `goto_window_center` to the middle shown row. All of these count
  screen rows, virtual and wrapped ones included, and push no jump.
- **Horizontal scroll** (change
  [124](../plans/glyph/124-horizontal-scroll.md)). `View::left()`
  is the logical pixels of text scrolled off the left edge, 0 for a
  new view and not saved in sessions. Every path that scrolls to the
  cursor (above) and a column change in `set_view_size` set a follow
  flag. Each frame, after the lines are shaped and before they are
  drawn, the binary passes the UI's measure to `Editor::follow_x(view,
  FollowX { cursor, width, widest, cell })`: the primary cursor's block
  edges on its line (`None` when its line is not drawn), the text
  area's width, the widest drawn row and the cell width, all in
  logical pixels from shaping, so CJK, emoji and icons count at their
  real width. With the flag set, `left` moves as little as it can so
  the block lies inside the area with 3 cells on each side (fewer in
  narrow areas, the block's left edge first when it is wider than the
  area, an RTL span by its min and max), never below 0; the flag then
  clears, so wheel and scrollbar scrolling are not pulled back. New
  blocks (`set_blocks`) keep the flag as it was. Vertical scrolling
  onto short lines keeps `left`.
- **Soft wrap** (change [125](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/125-soft-wrap.md),
  modules `wrap` and `rows`). Off by default; `soft-wrap` in
  `config.toml` sets it (`Editor::set_soft_wrap`), `toggle_soft_wrap`
  (`space t w`) flips it for the run and says `soft wrap on` / `soft
  wrap off`. A view wraps when it is on, the binary gave a `Measure`
  (`Editor::set_measure`: a grapheme's advance in logical pixels, the
  tab stop and the line break's cell, from its fonts) and the UI gave
  the text width (`Editor::set_view_width`); the git log never wraps.
  A line breaks where the next grapheme would cross the width less 1
  px of slack: after the last space or tab on the row, else at that
  grapheme; tabs reach the next stop from the row's start; the line
  break takes a cell after the last grapheme, which on the last row
  breaks like a grapheme but never leaves the break alone on a row.
  Continuation rows start at x 0. Breaks are char offsets per line,
  computed when asked and cached per view by line text hash (cleared
  on a new width or measure, started over past 8192 lines). Since
  change [162](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/162-screen-rows-once.md) a `ViewRows`
  also keeps each line's breaks for its own life (started over past
  4096 lines), so a walk and the spans read after it hash a line once,
  and `ViewRows::with_lines` reads the offsets and text of the lines a
  walk will cross in one pass over the rope's chunks
  ([core.md](core.md#line-tables)); lines outside them use the rope.
  `ViewRows` (`Editor::view_rows`) walks a view's rows: blocks, then
  each line's rows (`ViewRow::Line { line, part }`); `Top { line,
  skip }` counts block rows then line rows, so a top can sit inside a
  wrapped line, clamped onto a row when its line shrinks. Scrolling to
  the cursor, the scroll-off, the wheel, `set_blocks` and the band the
  wheel keeps the cursor in all walk rows from the top, so they cost
  the rows they cross, without wraps of off-screen lines; the same
  code runs with wrap off. Since change
  [147](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/147-code-block-vertical-padding.md) rows
  have heights: with code blocks drawn, a view counts in units of a
  quarter row (`ROW_UNITS` = 4), and before a row sits a gap of one
  unit per code block whose last row is the row before and one per
  block whose first line starts on it (after its virtual rows), at most
  two (`MAX_GAP`), at least one of each kind when both meet
  (`ViewRows::gap`). No gaps inside a wrapped line, with code blocks
  off, or in the git log. A block whose last line is the first line of
  a block no deeper (`} else {`) ends on the line above, with its end
  unit; one whose last line is a deeper block's first leaves no gap
  below. Since change
  [153](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/153-sibling-block-gaps.md), where the
  outermost block ending above a line and the outermost starting on it
  have one depth (siblings, or two top-level blocks) and no virtual
  rows part them, one separator unit lies between the end and start
  units, so a boundary holds three units at most; `gap` returns
  `(ends, between, starts)`. The first row on
  screen does not show its own gap, so one row always fits. The block
  edges come from the same blocks `Editor::code_blocks` draws, found
  64 lines at a time (eight chunks at most) and, since change
  [168](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/168-code-block-edges-kept.md), kept per
  document across edits (`Document::block_edges`, keyed by grammar
  and tab width). Each edit maps the chunks through it, region by
  region from the last (over 16 regions drop them all): with a tree,
  a chunk reading an edited line (or the one above its own) or with a
  block starting or ending on one is dropped, the ones after move.
  Without one, an edit keeping its lines' indents and closings keeps
  every chunk; otherwise the chunks reading the lines from the last
  non-blank one above the edit through it, or holding a block the
  edit can reach, are dropped, and all of them when the edit can open
  or close a block past them. A new tree drops the chunks its changed
  ranges meet and those holding a block whose ends differ over those
  ranges, old against new, as tree-sitter's changed ranges can miss a
  block whose end moved; changed ranges over 512 lines drop all. A
  version change outside an edit (the git log's text) starts over.
  Documents blocked by indentation also keep each line's indent and
  closing (4 bytes a line, in leaves of up to 1024 lines, measured on
  first read and spliced on each edit), read by the chunks and by the
  window scan of `code_blocks`; turning code blocks off or changing
  the tab width drops all of it. With a grammar `code_blocks` reads
  its blocks from the same chunks. `units`, `units_between`, `forward_units`,
  `backward_units` and `fitting` walk by units; scrolling to the
  cursor, the scroll-off band, `goto_window_*`, `set_blocks` and the
  label jump count a view's `height × 4` units, the scroll-off and
  page moves stay in rows (a page is `height − 2` rows of text, the
  screen shows a few fewer). When the gaps leave no room for the
  scroll-off on both sides, the one above wins, as before.
  `j` / `k` move by rows, keeping the wanted
  x in pixels from the row's start (`View::sticky_x`); line motions
  (`x`, `%`, `gh`, `gl`, `home`, `end`) stay line based. While a view
  wraps, `left` stays 0 and sideways scrolling does nothing.
- **Inline diagnostics** (change
  [136](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/136-inline-diagnostics.md), module
  `inline_diagnostics`). `Editor::set_inline_diagnostics(InlineDiagnostics
  { cursor_line, other_lines, end_of_line })` takes each placement's
  lowest severity (`None` for off) from `[diagnostics]` in
  `config.toml` ([config.md](config.md#diagnostics)).
  `toggle_inline_diagnostics` (`space t d`) flips both for the rest of
  the run, a reload leaving it, and says `inline diagnostics shown` /
  `inline diagnostics hidden`. Each view gets a
  `BlockSource::Diagnostics` block above `L + 1` (after the last line
  for the last) for each line `L` with diagnostics starting on it that
  pass the threshold: `cursor_line` for its primary cursor's line,
  `other_lines` for the rest. Rows follow lsp_lines: diagnostics laid
  out rightmost first, a `Guide::Last` connector at the diagnostic's
  column, `Guide::Middle` over another at the same column, a
  `Guide::Through` down from each column still to come, each over
  spaces of the row's text and listed in `VirtualRow::guides` (change
  [202](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/202-drawn-tree-guides.md), drawn as lines by
  the pane; `VirtualRow::sketch` reads them back as `└─`, `├─`, `│`);
  the message, then source and code in `Role::Dim`, wrapped at
  words to the view's columns with at least 24 cells of text (a column
  past `width - 27` moves left to it), at most 8 rows a diagnostic, the
  8th ending in `…`. Columns count cells: tabs to the next stop of
  `tab_width`, graphemes by `unicode-width`; a wrapped line counts from
  the start of the row holding the diagnostic. Connectors and message
  take `Role::Severity`. A view rebuilds its rows when the document's
  diagnostics stamp or version, its primary cursor's line (only when
  the two thresholds differ), its width, its wrap or the settings
  change (`View::diagnostics_key`), from `take_requests`,
  `set_diagnostics`, a resize and a rewrap. While the focused view is
  in insert mode its rows are not rebuilt and keep their lines, so a
  diagnostic arriving while typing never moves the text; leaving
  insert mode rebuilds them. `Editor::end_of_line_diagnostics(view,
  lines)` gives each line's text after it ([ui.md](ui.md#component-trait)):
  `EndOfLine { line, severity, message, more }`, the most severe
  diagnostic passing `end_of_line` (the first by start among equals),
  its first message line and how many more pass; none on a line with
  rows, nor on the focused view's cursor line in insert mode.
  Columns are summed over `querion_core::grapheme::graphemes` of the
  line's slice (change
  [225](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/225-inline-diagnostics-placement.md)); setting
  10 000 diagnostics on a 100 000-line file with `other-lines` on
  rebuilds the rows in about 55 ms (median, dev container; 90 ms
  before change 225).
- **Code blocks** (change [132](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/132-code-blocks.md),
  module `code_block`). On by default; `code-blocks` in `config.toml`
  sets it (`Editor::set_code_blocks`), `toggle_code_blocks` (`space
  t b`) flips it for the run and says `code blocks on` / `code blocks
  off`. `Editor::code_blocks(view, lines) -> CodeBlocks { blocks,
  cursor }` gives the blocks of two or more lines overlapping the
  drawn lines, each `CodeBlock { lines, depth, indent }`: from the
  grammar's `blocks.scm` ([syntax.md](syntax.md#code-blocks)) once its
  first tree is there, else by indentation. None with it off or in
  the git log.
  - Blocks on the same lines are one level (`foo(|x| { … })` is one
    box); depth 1 is the outermost, top-level code has none. `indent`
    is the first line's leading whitespace in cells, tabs to the next
    multiple of the tab width (`Editor::set_tab_width`, the binary's
    text layout's, default 4).
  - The indentation scan: a line, the lines after it indented deeper
    (blank lines among them count) and the next line when it has the
    first one's indent and starts with `}`, `)`, `]` or the word
    `end`. It starts at the last line at indent zero at or above the
    window that does not close a block.
  - `cursor` is the innermost block holding the primary cursor's
    line, the later one on a tie, so on a header line (`fn f() {`,
    `} else {`) it is the block the line opens. A cursor off the drawn
    lines looks its block up on its own line.
  - Each view keeps its last answer while the document, its version,
    the grammar, the tree, the lines and the tab width stay the same,
    so moving the cursor on screen costs a lookup in the kept list.
- **Virtual rows** (change
  [064](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/064-virtual-rows.md), module `rows`). A view
  can show read-only rows that are not text: `Block { line, rows:
  Vec<VirtualRow> }` above `line` (at or past the line count: after
  the last line), `VirtualRow { text, spans: Vec<RoleSpan>,
  background: Option<Role>, marks: Vec<RoleSpan> }` with the popups'
  roles ([popups](#popups)); `marks` are bytes drawn on their role's
  background (change 065). Providers set them per view and source,
  `Editor::set_blocks(view, BlockSource, blocks)` replacing that
  source's: `BlockSource::Test` for tests and benchmarks,
  `BlockSource::Diagnostics` for the [inline diagnostics](#editor-state)
  (change [136](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/136-inline-diagnostics.md)), ordered
  before `GitDiff` so its rows touch their line,
  `BlockSource::GitDiff` for the inline changes (change
  [065](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/065-inline-changes.md),
  [git.md](git.md#inline-changes)). `Editor::blocks(view)` and `View::rows()` give them
  merged per line, sorted, empty ones dropped. A `RowMap` over them
  answers in `O(log blocks)` for any line count, so an edit needs no
  rebuild: `total`, `row_of(line)` (after its block), `block_start`,
  `block_len`, `at(row)` (`ViewRow::Line(line)` or `ViewRow::Virtual
  { line, index }`), `virtual_row`; `generation()` rises with every
  `set_blocks`. Blocks keep their lines through edits until their
  provider sets them again; past the last line they show after it.
  The scroll place is `Top { line, skip }`: row `skip` of the block
  above `line`, the line itself from the block's length on, so a view
  can scroll smoothly through a tall block; `View::top()` stays the
  line, `anchor()` the `Top`, `top_row(lines)` the row. Scrolling to
  the cursor counts rows: the scroll-off is in rows, blocks count
  into it, and the block above the cursor's line shows with it when
  it, the line and the scroll-off below fit the view. New blocks keep
  the first shown row in its block (at its line when the block is
  gone) and keep a cursor line that was on screen there, without
  pulling a block into view. Motions, edits and the cursor stay on
  lines and never land on a virtual row; sessions keep the top line,
  with no block row. A split copies the blocks; showing another
  document drops them.
- **Inlays** (change [138](../plans/glyph/138-inline-virtual-text.md)).
  Read-only text and color swatches shown inside a line, before a
  char, not part of the text. `Inlay { pos, affinity, content }`:
  `pos` a char offset, `affinity` `Before` (typing at `pos` goes after
  it) or `After` (it moves along after the typed text), `content`
  `InlayContent::Text { text, role }` (`Role::Text` is the theme's
  `inlay-foreground`; control chars show as spaces) or `Swatch {
  color }`, shaped as a no-break space and a thin space
  (`SWATCH_TEXT`). They belong to the document, so every view shows
  the same: `Editor::set_inlays(document, source, inlays)` replaces
  one `InlaySource`'s (`Test`, and `Colors` since change 139; inlay
  hints will be a source), each kept sorted by `pos`. At one char they show
  `Before` ones first, then by source, then as given, which is the
  order typing there leaves them in. An edit maps each `pos` through
  the `ChangeSet` with its affinity and drops an inlay whose char was
  deleted (the char at `pos` for `After`, the one before for
  `Before`); undo maps them back, a dropped one waits for its source.
  `Editor::inlays(view, lines)` gives a view's lines' inlays in that
  order, kept per view until the version, the inlays' generation
  (`inlays_generation(view)`, raised by every `set_inlays`) or the
  lines change, as `highlights`. With soft wrap an inlay takes room on
  the row of the char it sticks to (`wrap::breaks`; `inlay_on_row`
  says which row of a line shows one at a break), the wrap cache keys
  on the line's inlays, and new inlays keep a cursor line on screen as
  new blocks do. Inline diagnostics point past the inlays before
  their column; label jumps count them when the view is scrolled
  sideways.
- **Color preview** (change [139](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/139-color-preview.md),
  module `colors`). `InlaySource::Colors` puts a `Swatch` with `After`
  affinity before each color on a view's lines and 64 lines around
  them, rebuilt in `take_requests` when the version, the lines, the
  server colors, the language's formats or the frozen line changed.
  The scanner (`scan_colors`, pure) finds candidates by the language's
  `color-formats` ([config.md](config.md#languagestoml)): `#` with 6
  or 8 hex digits (`hex`) or 3 or 4 (`hex-short`), no word char or
  `&` before it and no word char after; a color function's name in
  any case with no word char before it, up to its matching `)` on the
  line, at most 128 bytes; a CSS color name or `transparent` as a
  whole word, no `-` or word char on either side, never a word of hex
  digits alone (`bad`, `cafe`). `csscolorparser` parses each one,
  clamped to 8-bit sRGB; one it refuses gets no swatch. Lines over
  `HIGHLIGHT_LINE_LIMIT` bytes are skipped. Each line's colors are
  kept until the formats change; an edit drops the lines it touches
  and renumbers the rest. The language server's colors
  ([lsp.md](lsp.md#servers-in-the-binary)) are kept per document, moved through
  edits until its next answer, and win over a scanned color at the
  same char. In insert mode the focused view's primary cursor line
  keeps the swatches it had, moved by edits, until insert mode ends
  or the cursor leaves the line, so typing a color never makes
  swatches blink in. `color-preview` (`set_color_preview`) and
  `toggle_color_preview` (`space t c`, `color preview shown` /
  `color preview hidden`, for the run, not in sessions) both have to
  be on; off, no swatch shows and no server is asked. Documents Querion
  generates get none.
- **Line ending.** `Document::line_ending()` is `Crlf` when the first
  line break on open or reload is `\r\n`, else `Lf` (also without a
  break). `insert_newline` and `open_below` insert it (change 021);
  the rope keeps the file's breaks as they are.
- **Always one view.** `Editor::new` opens an empty scratch document in
  a focused view; closing the last view (or the document of every
  view) is an error. Closing the focused view focuses the view that
  takes its space in the [layout](#splits) (change 039; before, the
  newest remaining one), its cursors settled into the mode;
  `close_document` removes its views one by one by the same rule.
- **Edits.** `Editor::apply / undo / redo` take the view the edit comes
  from: that view gets the transaction's selection (or its own mapped),
  every other view on the document maps its selection through the
  change. `set_selection` records nothing in the history.
- **Mode.** `Mode { Normal, Select, Insert }`, one per window
  ([windows](#windows); one per editor before change 115), following
  focus (select mode since change
  [027](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/027-multiple-selections-and-select-mode.md)).
- **Seal rules.** The focused document's history is sealed on a mode
  change, when focus moves to another view (or the focused view
  closes), and after every command whose mode after it is not insert,
  also when it fails. Only insert-mode typing merges into one undo step.
- **Commands.** `Command { name, doc, run }` with `run` a plain
  function; `Registry` keyed by name, iterated in name order, duplicate
  names refused. `Editor::run(name, Invocation { count, register, char,
  now })` is the one entry point for keymaps, palette and `:` commands;
  the caller passes the time of the input event; `char` is the
  character a waiting command was given ([keymap](#keymap), change
  [028](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/028-motions.md)).
- **Requests.** `Request::{Open, Save, Quit, OpenLog}` queued with
  `Context::request`, taken by the binary with `Editor::take_requests`
  after every input. `Open` carries the path as typed (relative or
  `~/` too; the binary resolves it). `Save` carries a rope clone and
  the document version and history revision it was taken at, `force`
  (write over a file changed on disk) and `rename` (save to a new
  path the document takes on success). `Quit { force }` and `OpenLog`
  since change 022; `SetSelection { target, text }` and `Paste {
  target, seq }` since change 023 ([registers](#registers)); the
  language server requests since change 034 ([below](#language-servers));
  `ListFiles` and `RankPicker` since change 037 ([pickers](#pickers));
  `OpenProject { root }` since change
  [052](../plans/glyph/052-recent-projects.md) ([pickers](#pickers)),
  with `how` (`ProjectOpen::Switch` / `NewWindow`) since change
  [157](../plans/glyph/157-switch-project-in-place.md);
  `NewWindow { window }` and `CloseWindow { window }` since change 115
  ([windows](#windows)).

## Tabs

Change [046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md).
`Editor::tabs()` lists the documents the [tab bar](ui.md#tab-bar)
shows, in open order (`DocumentId`): every open document but one
without a path, unmodified and in no view, which holds nothing to go
back to; a generated document (the [git log](#git-log)) stays a tab.
Showing a document in a view keeps the one it replaces open
(only an unmodified document without a path in no other view, and
not generated, closes), and the document keeps where its last view left it
(`Document::left`, selection and top line, mapped through edits made
since); showing it again in any view (`show`: tabs, the buffer picker,
`:open` of an open path) lands there, clamped to the text, or at 0
the first time. Showing a document the focused view already shows
changes nothing. `buffer_next` / `buffer_previous` step `count` tabs
from the focused view's, wrapping, through `show` with a jump pushed
as the buffer picker does. `buffer_close` (`:bc`) closes the focused
view's document; every view showing it shows the most recently shown
other tab instead (a new scratch when there is none), and spots on it
close as with any closed document ([jumps](#jumps-and-marks)). When a
close the user asked for (`:bc` / `:bc!`, `buffer_close`, a middle
click on a tab, the buffer picker's close, a commit closing its
message) leaves only that new scratch, the window that ran it shows
the [dashboard](#dashboard) over it unless `dashboard-on-last-close`
is `false` (change
[116](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/116-dashboard-on-last-close.md)); other linked
windows stay on the plain scratch. Closes nobody asked for (a
replaced preview, a closed window's preview) never show it.
`Editor::marks_on(document, lines)` gives the marks whose primary
cursor is on those lines, one per line, `a`–`z` before `A`–`Z`, for
the gutter. Open documents no view shows are not kept in the
[session](#sessions).

## Splits

Change [039](../plans/glyph/039-splits.md), module
`querion_editor::layout`. `Editor::layout()` is a `Layout`: a tree of
view leaves and splits, `Axis::Vertical` (children side by side) or
`Axis::Horizontal` (stacked), children sharing their parent's space
equally. Its leaves are exactly the editor's views, each once; a split
has at least two children and no child split of its own axis (it is
merged into the parent). The editor changes views and tree only
together.

- **Split.** `Editor::split_view(axis)` adds a view of the focused
  document with the focused view's selection, top line and size right
  of (`Vertical`) or below (`Horizontal`) it and focuses it. In a
  parent of that axis the new leaf is the next sibling (three `C-w v`
  give three equal columns); otherwise the focused leaf becomes a
  split of the two. `open_view` places its view as a vertical split.
  When the focused view's size is known and a half would be under 2
  rows (`Horizontal`) or 10 columns (`Vertical`), `no room to split
  the view` and nothing changes; size 0 never refuses.
- **Close.** `Layout::remove` drops a leaf; a split left with one
  child is replaced by it. The view that takes the space is the last
  leaf of the sibling before, else the first of the one after.
  `close_other_views` keeps only the focused view. A pattern prompt's
  preview of a closed view is dropped; the prompt stays.
- **Geometry.** `Layout::areas(area, gaps)` gives each leaf an
  integer `Area` in leaf order: siblings share the length less the
  gaps in whole units, the remainder one unit each to the first; a
  gap that does not fit is 0. Adjacent areas share their edges
  exactly. The UI lays the panes out with it.
- **Focus.** `focus_direction(direction)` looks at the views whose
  area (over a 65 536-unit square, no gaps) starts where the focused
  one ends towards `Left` / `Down` / `Up` / `Right` and overlaps it
  across: the one focused last, else (never focused) the one with the
  most overlap, the topmost or leftmost on a tie; nothing without
  one. `focus_next` takes the next leaf in order, wrapping. Every
  focus change seals as before.
- **Open into a split.** `Request::Open { path, place }` with `Place {
  Focused, Split { from, axis } }`; the binary passes `place` back to
  `open_file(path, file, place)`, which splits off `from` (the focused
  view once `from` is gone) when the text arrives, so a file that
  fails to open leaves no empty split. A path already open is shown
  in the new split at once (`show_document_at`). Without room the
  request is not queued; if room is gone when the text arrives the
  document stays open in no view with the message. `Place::Restored`
  fills the views a restored session left waiting for the path
  ([sessions](#sessions)).
- **Into docks** (change [080](../plans/glyph/080-panels.md)): with
  no view next to the focused one towards `Left`, `Right` or `Down`,
  `focus_direction` continues into the open, drawn dock on that side
  (left, right, bottom) and focuses its active panel; from a panel,
  `Right` out of the left dock, `Left` out of the right one and `Up`
  out of the bottom one focus the views at that edge of the layout
  (`Layout::on_edge`), the one focused last. `focus_next` (`C-w w`)
  cycles views only; from a panel it returns to the last view.

## Windows

Change [115](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/115-linked-windows.md), module
`querion_editor::window`. One Querion owns every OS window open on its
project; all of them share one `Editor`. What is about the project and
its files is shared: documents (text, undo, saved state), the
registry, keymap, registers, the `:`, search and command histories,
marks, languages, recent projects, working dir and root, file
operations, diagnostics and problems, locations, git state, the last
search pattern, settings, and the explorer's cut or copied entries.
What is about what the user looks at or types is per window
(`WindowState`): layout and its views, focus, mode, pending keys,
message, prompt, picker, explorer (with its hidden-files toggle and
last directory per root), docks, panels and panel focus, popups,
preview state, pending jump, drag, dashboard, search hits, a paste
waiting, the recovery offer and the git log.

- **Active window.** `Editor` keeps the active window's state inline
  (`self.window`) and parks the others in a `BTreeMap<WindowId,
  WindowState>`; commands only ever see the active one. Each view
  belongs to exactly one window's layout; `views` stays one map.
  `activate(id)` makes `id` the window input goes to: when input came
  to another window before, that window's focused document is sealed
  (two windows in insert mode never share an undo step; its mode
  stays), and the rankings and preview `id` asked for and has not
  taken are asked again, since another window's newer job may have
  taken their place in the binary's newest-wins slots.
  `show_window(id)` switches without counting it as input (drawing,
  resizing) and seals nothing. `active_window`, `windows()` (opening
  order), `window_number(id)` (`(n, count)`, from 1, renumbered when
  one closes).
- **New window.** `new_window()` (command `new_window`, `C-w n` /
  `C-w C-n`, `:new-window`) adds a parked window whose one view shows
  the focused view's document with its selection, top line, rows and
  jump list copied, as a split does; normal mode, no picker or panels
  open, no dashboard, docks at their configured sizes, the explorer
  settings copied. Every document is a tab in it. It queues
  `Request::NewWindow { window }`; the window making it stays active.
- **Close.** `close_window(id)` drops the window and its views (each
  document keeps its place for a later reopen, a preview document no
  other view shows closes) and queues `Request::CloseWindow`; closing
  the active one activates the window whose view had focus last. The
  last window cannot be closed (`EditorError::LastWindow`).
  `:quit` on the last view of a window closes that window while
  another is open, never asking: nothing is lost. On the last window it
  is the quit of before; `:quit-all` quits everything from any window.
- **Results.** A worker result acts in the window that asked for it:
  the window holding the view, the picker or explorer
  (`window_of_view`, `window_of_picker`), the popup, the git log load,
  the paste or the search generation (module `route`: each public
  `*_result` finds the window and runs the old `*_here` body inside it
  with `in_window`). A result for a closed window is dropped.
  Process-wide news without an owner (a file changed on disk, a server
  or git message) lands in the active window, which the binary keeps
  on the window focused last.
- **Explorers.** A file operation refreshes the explorers of every
  window (`in_every_window`); entries cut or copied in one paste in
  another, like the clipboard.

## Panels

Change [080](../plans/glyph/080-panels.md), modules `dock`, `panel`,
`panels`, `problems` and `locations`. Three docks lie outside the
split tree: `Docks` holds a left, a right and a bottom `Dock { panels,
active, open, size }`, `size` in columns for the side docks (12–200)
and rows for the bottom one (3–100). A panel lives in exactly one
dock, placed by its kind's `[panels]` key ([config.md](config.md));
a dock without panels is never drawn. Two panels exist: Problems and
Locations, both in the bottom dock by default.

- **Focus.** `Editor::focused_on()` is `Focus::View(id)` or
  `Focus::Panel(id)`; `focused()` stays the last focused view, so every
  command acting on "the focused view" keeps its meaning (a `:` command
  run from a panel acts on that view, which draws unfocused meanwhile).
  Entering a panel ends insert and select mode. `esc` in a panel
  (`panel_leave`) returns to the view.
- **Docks.** `toggle_left_dock` / `toggle_right_dock` /
  `toggle_bottom_dock` open a closed dock and focus its active panel,
  or close an open one (focus back to the view when it was inside);
  an empty dock says `no panels in the left dock`. `problems_panel` and
  `locations_panel` open the panel's dock and focus it; on the focused
  panel they return to the view. `grow_dock` / `shrink_dock` change the
  focused dock, else the one focused last, else the first open one, by
  4 columns or 2 rows times the count (`no dock to resize` without
  one); `resize_dock(side, cells)` sets it, clamped (an edge drag).
  `set_dock_size(side, rows, columns)` from the UI each frame: 0 rows
  means not drawn this frame, and focus inside goes back to the view.
- **Lists.** A panel's `PanelList` holds a `PanelBody`: `List`, a
  two-level tree of groups (a file) and items (a place), or `Tree`
  (change [187](../plans/glyph/187-schema-tree.md)), `Node`s in
  depth-first order with a key, depth, icon and whether they are a
  branch, folds kept as a set of expanded keys; both have collapsed groups, a selection, a
  scroll offset and an optional filter. Rows are built for what is
  shown only, as plain `PanelRow`s (`depth`, `chevron`, `label`,
  `spans`, `detail`, `right`, `severity`, `dim`). Groups arrive as
  `Arc`s; the selection is kept by identity (group key, item key)
  across a rebuild, else the nearest row; scrolling keeps it in view
  with one row of margin. The filter (`/`, the prompt's line editing)
  ranks every item with the picker's `rank` over the item text and
  its file name; a group shows while any of its items match; `down` /
  `C-n` and `up` / `C-p` move while it is typed (`C-n` / `C-p` since
  change [114](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/114-keymap-redesign.md)); `ret` keeps
  it, `esc` clears it.
- **Preview.** Moving the selection shows its place in the last view,
  focus kept and no jump pushed; `ret` goes there for real: a jump from
  where the view was before the preview, the view focused.
  `preview-panel-selection = false` turns the preview off. A preview
  of a file that is not open opens it as the one preview document
  (`Editor::preview_document`, its tab dimmed); the next preview
  replaces it (it closes when unmodified and in no view); it turns
  ordinary when edited, opened with `ret`, or shown any other way.
- **Problems.** Every diagnostic of the open documents, grouped by
  file in tab order, by severity then position within a file. Group:
  file name, parent directory dimmed, counts `E2 W1`; item: `●` in the
  severity's color, the message's first line, `source code` dimmed,
  `line:column` (one-based, grapheme column). Rebuilt when the
  diagnostics counter moved ([lsp.md](lsp.md)), at most once per key
  or frame (`settle_panels`); a document's group is built again only
  when its diagnostics or path changed, so a publish over 10 000
  diagnostics in 200 files costs about 0.3 ms (`querion-bench`
  `panels::problems_rebuild_10k`). Tab count: `E3 W4`; empty: `No
  problems in open files`.
- **Locations.** `C-q` in the jumps, marks and LSP locations pickers
  (`ActionId::SendToList`) keeps the marked rows in item order, else
  every matched row in rank order: the list is replaced, grouped by
  file in the order files first come, the picker closes and the panel
  opens, active, the first item selected, focus staying in the view.
  The panel takes the picker's title (`References`), the tab the item
  count. Places in open documents map through every edit as jump
  entries do; in a closed file they keep line and column and the line
  text they were sent with. `next_location` / `prev_location` (`] l` /
  `[ l`, `] q` / `[ q` until change 114) select and go to the next or previous item, wrapping, a jump
  pushed, `location 3 of 12`; `no locations` when empty. Not saved in
  the session.
- **Database.** The schema tree of
  [database.md](database.md#schema-tree), left dock by default; its
  count is empty. The filter shows the matching nodes with their
  ancestors.
- **Keys.** The `[panel]` keymap table ([keymap](#keymap)); unbound
  keys reach only the normal-mode bindings of global commands.
- **Mouse.** A click on a row selects it and focuses the panel (with
  the preview), a double click opens it, the wheel scrolls the list, a
  click on a tab shows that panel, a drag on the edge band resizes the
  dock.

## Jumps and marks

Change [044](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/044-marks-and-jump-list.md), module
`querion_editor::jump`. Each view keeps a jump list of the places far
moves left; the editor keeps 52 named marks. Both hold `Spot { at,
selection }`.

- **Spots.** `at` is `Where::Open(document)`, or `Where::Closed { path,
  line, column }` once that document closed (line and grapheme column
  of the primary cursor then, zero-based, for labels and the same-place
  rule). While open, the selection maps through every change to the
  text as other views' selections do: `apply`, `undo`, `redo`, `reload`
  and `restore` call one helper. Closing a document turns its spots
  into its path; a document without a path takes them with it. A
  document opened, restored or saved at a path (compared as written,
  as `document_at`) takes the spots on that path back, their selections
  clamped to its text. Two spots are the same place when they are on
  one document (or path) with their primary cursors on the same line.
- **Jump list.** `JumpList { entries, position }`, oldest first,
  `position` in `0..=len` (`len`: at the present place). A push drops
  the entries after the position and an older entry that is the same
  place (Vim), appends the spot, drops the oldest past `JUMP_LIMIT`
  (30) and moves to `len`. `jump_backward` (`C-o`) from `len` pushes
  the present spot first, then moves `count` entries back, entries that
  are the same place as the present one not counted, clamped to the
  oldest; `jump_forward` (`C-i`, `tab`) moves forward by the same rule,
  clamped to the newest. Nothing moves without such an entry; going
  back or forward pushes nothing. When entries go with a closed
  document the position stays on its entry, or the next one.
- **What pushes.** The spot before the move, when the command succeeds
  and the selection changed: `g g`, `G`, `g e`, `:goto`, `n`, `N`, a
  search accepted with `ret` (from where the prompt opened, not its
  preview), `] d`, `[ d`, `' <c>`, a jump or mark picker row, a
  [label jump](#label-jump) (in the view it lands in); and every
  other document shown in a view (`:open`, the file and buffer
  pickers, `open_file`, a split showing a document pushes in the new
  view), pushed before `show` replaces the document left, so the entry
  keeps its path if that one closes. Not jumps: word, find, paragraph, bracket and
  vertical motions, `*`, selection edits, text objects.
  `save_selection` (no key) pushes on demand.
- **Going to a spot.** `go_to_spot` in the focused view, pushing
  nothing: another open document is shown without pushing (the one
  left closed by the usual rule); then the selection is clamped to the
  text, cut to grapheme boundaries (never between `\r` and `\n`) and
  fitted to the mode (blocks of at most one grapheme in normal mode,
  ranges kept in select mode) and scrolled into view. A closed
  document is opened through `open_path`; the selection waits as the
  editor's one pending jump (view, path, selection) and lands when
  `open_file` brings that path into that view, without pushing the
  document left. A newer jump or open replaces it; the view showing
  another document or closing drops it. A failed open leaves the view
  and the entry as they are.
- **Marks.** Letters `a`–`z` and `A`–`Z`, one table for the editor.
  `set_mark` (`M <c>`) keeps the focused view's document and whole
  selection under `<c>`, replacing the old one; `goto_mark` (`' <c>`)
  pushes a jump, then goes to the mark's spot. Both wait for the
  character as `f` does (shown as `M` / `'`, cancelled by `esc` and the
  usual keys; from the `:` line too). Errors: `not a mark name: <c>`,
  `no mark <c>`; nothing changes then. Marks follow edits, closing and
  reopening as jump entries do.

## Sessions

Change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md), module
`querion_editor::session`: plain types with `serde` derives the binary
writes as JSON ([files.md](files.md#sessions)), and the editor's side
of keeping and restoring them.

- **Workspace.** Since change
  [115](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/115-linked-windows.md) `Editor::session()`
  is a list of windows in opening order (`SavedWindow`: layout, focused
  view, docks, focused panel), the active one's index and the marks
  once, since they are shared; a window whose views are all scratches
  is left out. Per window as before: the layout tree (`SavedLayout`),
  the focused view's index in leaf order, per view its path, selection
  (`SavedSelection`: `[anchor, head]` per range and the primary), top
  line and jump list, and the marks (`SavedSpot`: path, selection,
  line, column). Views on documents without a path are removed from a
  copy of the layout first, so their splits collapse; jump entries and
  marks on such documents go, the position staying on its entry or the
  next. `None` with no view left.
- **Restore.** `restore_session(workspace, fresh)` on a fresh editor
  builds each saved window (the first in the start window, the others
  as new windows, the saved one active) and its layout with new views
  on its empty scratch document,
  focuses the saved view, puts jump entries and marks in as
  `Where::Closed` spots (they reopen through the usual rule as files
  arrive) and queues one `Request::Open { path, place: Place::Restored }`
  per distinct path. `open_file` with `Place::Restored` (or
  `show_document_at` for a path already open) shows the document in
  every view waiting for it, each at its saved selection fitted as a
  spot lands (`jump::fit`) with its top line clamped; no jump is
  pushed and focus stays. A view that shows another document or closes
  first stops waiting. A document no view takes is closed again.
  `restore_failed(path)` closes the views waiting for it, but the last
  view, which shows a new empty scratch under the
  [dashboard](#dashboard) (change
  [054](../plans/glyph/054-dashboard-core.md)). Once nothing waits
  (`is_restoring`), the scratch closes if no view shows it, and failures
  are counted in one message.
- **Jumps meanwhile.** A jump or `:open` to a path still being
  restored does not open it a second time: it becomes the pending jump
  and lands when the restored open arrives.
- **Docks** (change 080; per `SavedWindow` since change 115). `Workspace` had `docks: SavedDocks` (per
  side `open`, `size`, the active panel's kind and the kinds placed
  there) and `focus_panel: Option<SavedPanel>`, both
  `#[serde(default)]`: a session written before loads with closed
  docks at their configured sizes. Restoring sets open and size, the
  active panel where that kind is placed now (placement follows
  `[panels]`), and focuses the saved panel when its dock is open.
- **History.** `history_state()` is a `RunHistory`: the `:` and search
  histories, the kept registers (`is_kept_register`: `a`–`z` and `"`,
  none over `REGISTER_CAP`, 64 KiB), the recent palette commands, and
  the registers set since start (seeded values do not count).
  `RunHistory::merge(file)` is the merge of [files.md](files.md#sessions).
  `seed_history(history)` takes a saved history as this run's start.

### Switching project

Change [157](../plans/glyph/157-switch-project-in-place.md). A
process has one project root (picker, language server roots, session
key, instance socket), so a switch changes the whole Querion, in the
focused window.

- **Waiting** (`switch::Switch` in the binary). The pick waits as a
  quit does: for running saves and a commit; any modified document
  cancels it with `not switched: <name> not saved` (`… and N more`),
  the names from `Disk::quit_step`. A later pick replaces a waiting
  one; picking this project or a quit drops it.
- **Claim.** With the activation token asked as for a new window,
  `instance::claim` runs for the new root on a worker, with no files.
  When another Querion owns it (`Claim::Joined`), that one opens a
  linked window with the token and this one quits as `:quit-all` with
  nothing unsaved. An answer for a root no longer wanted is dropped;
  one arriving after a save or commit started claims again later, one
  after a document was modified cancels.
- **Leaving.** `Editor::leave_project` closes every document (through
  `remove_document`, so servers, git and the git log hear of it), every
  window but the active one (`Request::CloseWindow`) and, in that
  one, its views, popups, picker, panels and explorer; marks, jump
  lists, locations, a pending restore, the asks waiting for answers,
  the file operation and git states (each `leave()` keeping its
  sequence) go too. The window keeps its id with a fresh
  `WindowState` holding one view on a new empty scratch. History,
  registers, settings, the theme, the recent projects, the explorer's
  place per root and every id counter stay, so a late answer for what
  was closed matches nothing.
- **Entering.** The binary writes the left session first, then
  `set_current_dir(root)`, `set_directories(root, project_root)`, the
  root first in the recent projects, the new root's workspace read
  alone (`session::load_workspace`; history and projects are in
  memory). With one and `restore-session` on,
  `restore_session(workspace.active_first())`: `Workspace::active_first`
  rotates the windows so the saved active one fills the kept window
  and the others open as at start. Otherwise, or when nothing is left
  to restore, the dashboard shows. The status bar says `switched to
  <root>`.

## Language servers

Change [034](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/034-lsp-foundation.md); the binary's side
is in [lsp.md](lsp.md).

- **Asking.** A document of a language with a
  `[language.language-server]`, a path and whole-file features queues
  `Request::LanguageServer { document, path, language }` when it opens
  or its path or language changes, after `Request::DidClose` for the
  old one. `Document::has_language_server()` is true from then on,
  also before the server runs and after it stopped. Closing the
  document (also the unmodified one `open_file` replaces) queues
  `DidClose`; `mark_saved` queues `DidSave`, after the changes made
  before it.
- **Sync.** `Editor::sync(document, encoding)` starts it: from then on
  every applied transaction (edit, undo, redo, reload, restore) is
  turned, at apply time while the text before it is at hand, into
  `TextChange { start, end, text }`s with columns in code units of
  `encoding` (`querion_core::position::Encoding`). One change per run of
  deletes and inserts, last run first, so each one's positions in the
  old text are still right in the text the earlier ones left, as LSP
  wants; lines break at `\n`, `\r\n` and `\r` like the rope.
  `take_requests` queues one `Request::DidChange { document, version,
  changes, text }` per document with changes. `unsync` drops them.
- **Diagnostics.** `Editor::set_diagnostics(document, Vec<Diagnostic>)`
  replaces the list (char ranges, `Severity` error, warning, info,
  hint, message, source, code, `docs` link since change
  [137](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/137-diagnostic-docs.md)), cut to the text and
  sorted by start.
  Every later transaction maps them (`map_positions`; text inserted at
  a range's ends stays outside it, deleted text shrinks it) until the
  server sends new ones. `Document::diagnostics()` for the pane and
  gutter, `Editor::diagnostic_at_cursor()` (the most severe one
  covering the primary cursor) for the minibuffer.
- **Commands.** `goto_next_diagnostic` / `goto_prev_diagnostic`,
  `open_diagnostic_docs` / `copy_diagnostic` (change
  [137](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/137-diagnostic-docs.md), table below) and
  `:lsp-restart` (below); `hover`, `completion` and `signature_help`
  ([popups](#popups)); the go-to, rename, code action and format
  commands ([navigation and workspace edits](#navigation-and-workspace-edits),
  [formatting](#formatting)).

## Server messages

Change [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md), `server_messages`; what
the binary puts here is in
[lsp.md](lsp.md#failures-messages-and-states).

- **Store.** `ServerMessages`, kept while Querion runs: per server
  command name and root the newest 200 messages (`MESSAGES_KEPT`) with
  level, text, count and time; one equal to the server's newest is
  counted with it. Texts are cleaned (`cleaned`: escape sequences and
  control characters but line breaks gone, a tab as a space) and cut
  after 16 KiB; rows and the minibuffer show the first line that is
  not blank.
- **Failures.** `ServerFailure { text, message }` is why a command got
  no answer; showing it (`show_failure`) marks its message.
  `hover_failed`, `completion_failed` and `signature_failed` take those
  of popups; completion and signature help say them only when the user
  asked with the command. A failed completion keeps the words and
  paths; failed document symbols fall back to the tree and are said
  without one.
- **States.** `set_server_states(document, Vec<ServerStatus>)`, in
  priority order, and `set_servers` for all. Without a running server
  go to, rename, code actions, hover, signature help, symbols and
  formatting say the first one's state, a starting one before the
  others: `<name> is starting`, `<command> not found`, `<name> failed to
  start: <reason>`, `<name> crashed, starting again in 4 s`, `<name>
  stopped after 5 crashes, :lsp-restart starts it`.
- **Mark.** `server_trouble(document)`: a server of it is missing,
  failed, crashed (until it runs again) or stopped, or has a marked
  message. The status bar shows it ([ui.md](ui.md#component-trait)).
- **List.** `lsp_messages` (`space L`, `:lsp-messages`), a picker
  (`PickerKind::ServerMessages`, `Target::ServerMessage { title, text
  }`): the servers with state and root, then the messages, newest
  first: local time, severity, server, first line, `×N`. The preview
  shows the whole text, `ret` copies it to `+` (`copied message`).
  Opening it clears the marks of messages; without rows it says `no
  language server messages`.

## Navigation and workspace edits

Change [051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md); the binary's
side is in [lsp.md](lsp.md).

- **Features.** `ServerFeatures` gains `definition`, `declaration`,
  `type_definition`, `implementation`, `references`, `rename:
  Option<bool>` (whether it prepares), `code_action`, `formatting`,
  `range_formatting`. A command on a document without a synced server
  says what its servers do ([server messages](#server-messages)), or
  `no language server for this file` without one; one whose server
  lacks the feature `the language server has no <feature>`.
- **Asks.** Each request flushes the document's changes and carries a
  sequence number; the editor keeps the ask (document, version,
  focused view, primary range). An answer is dropped unless it is the
  latest of its kind and the user is still there: same text, same
  focused view, same primary range.
- **Go to** (`goto_definition` `g d`, `goto_declaration` `g D`,
  `goto_type_definition` `g y`, `goto_implementation` `g i`,
  `goto_references` `g r`; normal and select mode).
  `Request::Goto { kind: GotoKind }` at the primary cursor; the answer
  is `Editor::goto_result(seq, Result<Vec<Location>, ServerFailure>,
  now)`; one that comes 1 s or more after it was asked, the cursor
  moved, says `the definition came after the cursor moved` and does not
  jump (change [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md)), one that failed or
  found nothing says so.
  `Location { path, document, range, line, column, text }` comes from
  `Location::in_text` / `from_units`, or `line_only` for a file that
  could not be read. One place (not references): a jump is pushed and
  the focused view goes there as `go_to_spot` does (a closed file
  opens through the pending jump; a line-only place lands at the start
  of its line). Several, and references always: a `Locations { title
  }` picker, rows `<name>:<line>:<column>  <line text>` or
  `<name>:<line>`, `Target::Spot`. None: `no <feature> found`, `no
  references found`; a server error is shown as its message.
- **Rename** (`rename_symbol`, `space r`). With `prepare`,
  `Request::PrepareRename` first: `prepare_rename_result(seq,
  Result<Option<Prepared>, ServerFailure>)`; `None` is `cannot rename here`.
  The prompt `rename to: ` (`PromptKind::Rename`) opens with the
  placeholder, else the prepared range's text, else the word under the
  cursor, the cursor at its end; `ret` sends `Request::Rename` unless
  the name is empty or unchanged (and `not renamed: the document
  changed` after a reload). `rename_result` applies the edit,
  `nothing to rename` for null, a server error as its message.
- **Code actions** (`code_action`, `space a`). `Request::CodeActions`
  for the primary range; `code_actions_result(seq, rows)` opens a
  `CodeActions` picker of `ActionRow { title, preferred, disabled }`,
  preferred first, a disabled one as `<title> (<reason>)`; empty: `no
  code actions here`. Choosing (`Target::Action`) a disabled row shows
  its reason, an enabled one sends `Request::ChooseAction`; its edit
  comes back through `action_edit(seq, ..)`.
- **Workspace edits.** `WorkspaceEdit { token, encoding, files:
  Vec<FileEdit { path, edits: Vec<LspEdit> }> }`, from rename, code
  actions or the server (`apply_edit`). One waits at a time (`another
  edit is being applied`); an edit answering a request whose document
  changed since is refused (`not applied: the document changed`).
  Files not open are opened with `Request::Open { place:
  Place::Hidden }` (a document in no view); one that cannot be opened
  (`hidden_open_failed`) refuses the edit with `cannot open <name>:
  <reason>` and the documents opened for it close again. Then every
  document is checked (read-only, overlapping edits: `the server sent
  overlapping edits for <name>`) before any is changed, and each gets
  one sealed transaction of its own, positions converted with
  `clamped_char` in the edit's encoding; views, spots, marks and
  diagnostics map through it as for any edit. Message `changed <n>
  file(s)` with `, <m> unsaved` when more than the focused document
  changed. Every edit with a token ends in `Request::EditDone { token,
  result }`.
- **`:write-all` / `:wa`** saves every modified document with a file
  as `write` does each (formatting first where on); the others are
  named: `<n> documents not saved: <name> …`.

## Formatting

Change [051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md).

- **Source.** `format` (`:format` / `:fmt`, no key) formats the
  focused document with its language's `formatter`
  ([config.md](config.md#languagestoml)), else the server, else `no
  formatter for this file`; `format_selections` (`=`) asks the server
  for each range (`the language server cannot format a range`).
  `Request::Format { document, version, seq, text, source:
  FormatSource }`, `Server { ranges, tab_size, insert_spaces }` from
  the indent unit, or `External { command, args, dir }` with `%{path}`
  replaced (`the formatter needs a file path` without one).
- **Result.** `format_result(document, seq, Result<ChangeSet, ServerFailure>,
  now)`: applied as one sealed undo step while the document is at the
  request's version, else `not formatted: the document changed`; an
  identity change makes no step; an error is shown.
- **Format on save.** `Editor::set_auto_format` sets the global
  default, a language's `auto_format` wins. When on and a formatter is
  there, `write`, `:write <path>`, `write-quit`, `:write-all` and the
  quit question's save all prepare the save at once and hold it with
  the format (one per document, a newer one replacing it). The
  formatted text is saved when the format lands on unchanged text;
  otherwise, on an error, or after `FORMAT_SAVE_WAIT` (5 s, through
  `tick`) the held save goes out as prepared with the reason as
  message. A quit asked meanwhile waits for the held saves.

## Popups

Change [050](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/050-lsp-popups.md); the server side is
in [lsp.md](lsp.md), the boxes in [ui.md](ui.md#popup). The editor
keeps every popup's state (`Editor::popups()`), so keys, stale answers
and wrapping are tested without a window.

- **Requests.** `Request::Hover`, `Completion`, `Resolve` and
  `SignatureHelp` carry the document, its version, a sequence number,
  the primary cursor as an LSP position in the synced encoding and the
  rope it was made on; a `DidChange` for edits before it goes first.
  Only a synced document whose server has the feature asks
  (`Editor::set_server_features`, cleared by `unsync`). An answer
  whose sequence is not the latest of its kind is dropped; hover and
  signature answers also when the document changed since.
- **Markup** (`querion_editor::markup`). Markdown (`pulldown-cmark`, with
  tables) or plain text, parsed once per answer into blocks: paragraphs,
  headings, nested lists hanging under their text, quotes behind `│ `,
  rules, tables as cells joined by two spaces, code fences highlighted
  by `querion-syntax` when their info string names a language of
  `languages.toml` by name or file type (other code in the code role),
  HTML as text. `Markup::rows(width)` lays them out in cells (one char,
  one cell, cut on grapheme boundaries): prose wraps at spaces, a word
  wider than the row is cut by grapheme, code is cut with `…`, a rule
  is as wide as the widest other row; the rows of the last width are
  cached. Rows carry role spans (heading, code, link, emphasis, dim,
  severity, active parameter, highlight name); the UI picks colors.
  `Editor::set_popup_size(columns, rows)` gives the room.
- **Hover** (`hover`, `space k`, normal and select mode). The popup
  shows the diagnostics covering the primary cursor at once, most
  severe first, each its severity, full message and `(source code)`,
  and under it the server's documentation link in `Role::Link` when
  the diagnostic has one (change
  [137](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/137-diagnostic-docs.md)); the server's
  documentation comes after a rule when it arrives.
  Without diagnostics it opens with the answer; with neither the
  message `no hover information`. `C-d` / `C-u` scroll half a box; any
  other key closes it and then does what it does; an edit closes it.
- **Completion** (insert mode). With `auto-completion` on, typing a
  server trigger character asks at once; a word char with at least
  `completion-trigger-len` word chars before the cursor asks after
  `completion-delay` without another key (`Editor::deadline` /
  `tick`); `completion` (`C-x`) asks at once. Only the primary cursor
  asks. The answer's items are ranked against the text from the first
  item's edit start (else the word start) to the cursor with
  `nucleo-matcher` (fuzzy atoms), by source (path entries, the
  database's, the server's, then words), folders before files among path entries, then
  score, then sort text (an order computed once per
  answer; words keep the order they were picked in), then server
  order, preselected items first while the filter is empty; no match
  closes the menu.
- **Words** (change [133](../plans/glyph/133-buffer-words.md),
  module `words`, `word-completion` in `config.toml`, on by default).
  The menu holds items of two sources (`completion::Source`): the
  server's, then words of the open documents. A word is a maximal run
  of word chars (`class_of`, as `w` uses) of at least 3 chars not
  starting with a digit. Each document keeps a `WordSet` (its distinct
  words in one buffer with their counts, at most 50 000) built on a
  worker when it opens and 1 s after its last edit
  ([concurrency.md](concurrency.md)); documents over 8 MiB
  and generated ones get none. When a menu opens the focused view's
  visible lines are scanned on the UI thread, so a word typed a moment
  ago is offered at once; the candidates are those lines, the focused
  document, then the others, the last shown first, each word once, a
  word from another document showing that document's name as its
  detail. A word equal to a server item's label or inserted text is
  left out, and so is the word under the cursor while it occurs once.
  The best 200 by the matcher's greedy score become items (`tx`, no
  documentation, no resolve); typing on filters those, a shorter word
  picks them again. With a server words join the menu its answer opens
  (an empty answer keeps them, an incomplete list asked again keeps
  them); without one the same triggers open a menu of words at once,
  with no request. Accepting a word replaces the word before the
  cursor, at the other cursors as a server item does. With
  `word-completion = false` nothing is indexed and the menu is the
  server's alone. Measured (`querion-bench`, `popups`): 50 000 words for
  a two-char query 0.1–1.8 ms, the visible lines of a 160-row pane
  0.12 ms (0.33 ms with every row 400 chars full), a 100 000-line file
  indexed in 25 ms on a worker.
- **Paths** (change [135](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/135-path-completion.md),
  module `path_complete`, `path-completion` in `config.toml`, on by
  default). The token before the primary cursor runs back to
  whitespace or one of `` "'`()[]{}<>,;=| ``; it is a path when it
  starts with `/`, `./`, `../` or `~/` and holds no `//`, and a lone
  `/` is none until a char follows it (`a / b`, `x /= y`). Its part up
  to the last `/` names a directory: `~` is the home directory, a
  relative path is taken from the document's directory (the project
  root for a scratch). The rest is the query, from which the menu
  filters, so `.`, `-` and other file-name chars filter as typed.
  Typing `/` on a path, with `auto-completion` any char typed or
  deleted on one (at once, no delay or length), and `completion`
  (`C-x`) list the directory: `Request::ListPathDir` on a worker
  ([concurrency.md](concurrency.md)), answered at
  `Editor::path_dir_result`, dropped for a newer request or once the
  cursor left a path in that directory. The listing (every entry, at
  most 10 000, symlinks the kind they point to, a read error giving
  none and no message) is kept while the cursor stays on a path in that
  directory, so typing and `backspace` in the name refilter, and a
  menu the filter emptied comes back, without reading again. Items are
  `fo` (a label ending in `/`, filtered by the name) and `fi`, or their
  codicons with `icons`; dot entries only on a query starting with
  `.`. Accepting a folder inserts `name/` and lists it; a file inserts
  its name, no escaping either way. On a path the menu holds no words;
  a server asked there (`C-x`, its trigger characters) adds its items
  after the path entries, whichever answers first. With
  `path-completion = false` no directory is read. A list
  marked incomplete is asked again on each typed word char, its rows
  kept and filtered until the answer. Keys while the menu is open:
  `down` / `C-n`, `up` / `C-p` select (wrapping), `tab` accepts, `ret`
  accepts only after a row was chosen with a key (else it closes the
  menu and inserts the line break), `esc` closes it and leaves insert
  mode; other keys close or refilter it and do what they do. The
  cursor leaving the word (or path), leaving insert mode, an undo, a click or a
  change from another view closes it. The selected item's detail and
  documentation are asked with `completionItem/resolve` 100 ms after
  the selection settles when it has none and the server resolves.
- **Database** (change [189](../plans/glyph/189-schema-completion.md),
  module `schema_complete`). In a document bound to a connection the
  menu offers the schema's names after path entries and before the
  server's items, from the cache at once, at most 200
  ([database.md](database.md#schema-completion)); words repeating
  them are left out. A word char under the auto rules and `.` there
  open it as words do, with no request. A menu that finds nothing
  while the schema is read opens when it comes; an open one takes the
  new names.
- **Late answers.** While a completion is asked or open, every
  transaction from its view that edits only inside its word (typing,
  `backspace`) is composed into a `ChangeSet` from the request's text
  to the current one and the word start mapped through it; anything
  else drops it. Item ranges are chars of the request's text, mapped
  through that change set on accept.
- **Accept.** One transaction, in the insert's undo step: the item's
  edit from its mapped start to the primary cursor (so chars typed
  while the answer was on its way are replaced), else `insertText` or
  the label over the word; the same at every other cursor whose text
  before it equals the primary's replaced text (Helix); the additional
  edits (imports) where they overlap none. Snippet text is made plain
  (tabstops dropped, placeholders and variables by their default, a
  choice by its first option, the cursor at `$0`, else at the end),
  unless the `snippets` experiment is on (below).
- **Snippets** (change [134](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/134-snippet-tabstops.md),
  experiment `snippets`, module `snippet`). `snippet::parse` turns the
  LSP snippet grammar into text with tabstops: each index has one or
  more char ranges (its mirrors, in order) and maybe choice options;
  the final stop (`$0`, else the end) comes last. A tabstop's text is
  that of its first placeholder or choice; its other places mirror it,
  and a mirror whose text cannot equal it (one nested in its own
  placeholder) is dropped. Variables are read at the accept
  (`Variables`): `TM_FILENAME`, `TM_FILENAME_BASE`, `TM_DIRECTORY`,
  `TM_FILEPATH`, `TM_LINE_INDEX`, `TM_LINE_NUMBER`, `TM_CURRENT_LINE`,
  `TM_CURRENT_WORD`, `TM_SELECTED_TEXT` (empty), `CLIPBOARD` (register
  `+`), the `CURRENT_*` date and time fields in the local zone
  (`jiff`), `UUID` (version 4). A known variable that is empty gives
  its default; an unknown one its default, else a placeholder with its
  name (numbered after the snippet's highest index). Transforms
  (`${1/re/fmt/}`) insert their text untransformed, a transformed
  tabstop as a mirror. `snippet::plain` (the experiment off) flattens
  as before tabstops; a property test holds it to the old code. Each
  copy's lines after the first start with the leading whitespace of
  the line it is accepted on, and a tab of the snippet becomes the
  document's indent unit. Accepting puts a copy at every cursor
  `accept_edits` picks (variables and indentation per copy), then a
  `SnippetSession` (one per window, in `WindowState`) selects the
  lowest tabstop in every copy: one range per mirror, a placeholder
  selected from its end back to its start so the cursor is where
  typing goes. While those ranges are still selected, the first edit
  replaces them: typing, `insert_newline`, `insert_tab`, the paste
  commands and `insert_register` delete them first; `delete_char_backward` /
  `_forward` delete them alone. A motion collapses the selection and
  keeps the text. Every transaction maps the ranges (the active stop
  and each copy grow with text inserted at their edges, the others do
  not). `tab` / `S-tab` (the popup layer, after an open menu takes
  `tab`) go to the next / previous stop; `tab` on the last one puts the
  cursors at the final stop and ends the session; `exp_snippets_next`,
  `_prev` and `_end` do the same from the keymap or the palette. The
  session ends when the primary cursor leaves every copy, insert mode
  is left, the focus leaves its view, an undo or redo runs, a change
  from another view touches a tabstop, or another snippet is accepted
  (it takes the place). A stop with choices opens the menu with them
  (source `Choice`, in their order); accepting one replaces the stop's
  text in every copy and leaves the cursors after it. `snippet_marks`
  gives the UI the tabstop ranges, the final stop left out.
- **Signature help** (insert mode). A server trigger character asks;
  while shown, a retrigger character or any other edit asks again as a
  retrigger. The box shows the active signature's label with the active
  parameter (a string's first match, or offsets in code units of the
  synced encoding), `n/m` with several, then the signature's and the
  parameter's documentation. `A-n` / `A-p` step through signatures,
  wrapping; `esc`, leaving insert mode or a null answer close it.
  `signature_help` asks by hand (no default key).

## Mouse

Change [049](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/049-mouse.md), module `mouse`. The
binary hit-tests the pointer ([ui.md](ui.md#hit-testing)) and calls
the editor with views, char offsets and lines; nothing here knows
pixels, so every rule is tested without a window.

- `click(view, pos, unit, kind)`: focuses the view, seals its
  history (a click mid-insert ends the undo step as a motion does),
  drops pending keys and the message, keeps the mode. `Unit` is what
  the click count selects (`Unit::of_clicks`: 1 grapheme, 2 word, 3
  line, then again): the cursor of the mode (a block in normal and
  select mode, a gap in insert mode, placed as `place` does, so right
  of a line's text it is the last grapheme), the word, punctuation or
  space run under it (the `w` object's rule; on a line break the
  cursor instead), or the line with its break. `ClickKind::Replace`
  leaves that one range; `Extend` (`shift`) extends the primary to the
  click from its anchor block, as select mode's motions do; `Add`
  (`alt`, Helix's binding) adds the range and makes it primary, or
  makes an equal range there primary. `click_line(view, line, kind)`
  is a gutter press: the line unit.
- `drag(view, pos)` until `release()`: the primary range spans from
  the press's unit range to the unit under `pos` (forward when that
  does not start before the press's, else backward from the press
  unit's end), so dragging left after a double click keeps the first
  word whole; after a `shift` press it extends the old primary again.
  No mode change; normal mode keeps the longer range, as `x` does. A
  drag in another view, after the text changed or while input is
  refused does nothing. `drag_lines(view, lines, column)` is
  autoscroll: the drag goes `lines` lines on from the primary cursor's
  line, to grapheme `column`, and the view scrolls to follow; the
  binary steps it every 50 ms while the pointer is past the text, one
  line more per line height further out, up to 8; past the left or
  right edge it scrolls the view sideways by as many cells (one more
  per cell width further out, up to 8) and drags to the text at the
  pointer. `release` offers
  the selection as the primary selection, once.
- `scroll_view(view, rows)` / `scroll_view_to(view, top)`: the wheel,
  the touchpad and the scrollbar, focus unchanged, in rows since
  change 064 ([virtual rows](#editor-state); the same as lines
  without blocks). The top stops at the last row less the scroll-off
  (the last row stays inside the band). When the primary cursor would leave the scroll-off band it
  moves to the nearest line inside it at its wanted column (the
  vertical motions' sticky column is kept, so scrolling back restores
  it); in select mode its range extends there; other ranges stay. So
  a view still shows its primary cursor, as after any command. When
  no line is inside the band (a block taller than it) the cursor
  stays where it is, and nothing pulls the block above the cursor's
  line back into view, so the wheel moves row by row through it.
- `scroll_view_x(view, dx)` / `scroll_view_x_to(view, left)`
  (change 124): the wheel sideways and the horizontal scrollbar, in
  logical pixels, focus and cursor unchanged. The binary scrolls
  `scroll-lines × 2` cells per sideways notch (a tilt wheel, or the
  vertical wheel with Shift held, which then does not scroll down) and
  touchpads by their horizontal travel, the rest under a pixel kept
  per view. The cursor may be off screen until it moves. `left`
  stays in `0..=max(0, widest + cell − width)` of the last `follow_x`
  measure, or up to where following left it when that is further.
- `click_status(view)` focuses; `click_tab(document)` shows it in the
  focused view as `g n` does (a jump pushed); `close_tab(document)`
  closes it as `:bc` does, `Unsaved` for a modified one.
- `click_breadcrumb(view, part, now)` (change
  [140](../plans/glyph/140-breadcrumbs.md)): focuses the view, leaves
  insert mode as `esc` does (the outline and explorer do not open in
  it), then [opens](#breadcrumbs) what the part leads to.
- Panels (change 080): `click_panel(side, row, count)`,
  `click_panel_tab(panel)`, `scroll_panel(side, lines)` and
  `resize_dock(side, cells)` ([panels](#panels)).
- While a prompt, a picker or a system paste has the input, clicks,
  drags and tab clicks return `false` and change nothing (they would
  change what the prompt acts on); scrolling still works.

## Breadcrumbs

Change [140](../plans/glyph/140-breadcrumbs.md), module
`breadcrumbs`. `Editor::breadcrumbs(view) -> Breadcrumbs` is what the
row over each pane shows ([ui.md](ui.md#breadcrumbs)): `dirs`, the
directories of the document's path, each with the directory it is,
from the project root (none for a file in it), else from `~` under the
home directory, else from `/`; `file`, the name (`[scratch]` without a
path, `commit` for the commit message, a generated document's name);
`icon`, `FileIcon::for_name` of the path; `modified`, `read_only`; and
`symbols`, the chain of `Crumb { name, kind }` whose ranges hold the
view's primary cursor, outermost first: the innermost symbol holding
it (`symbols::innermost`, the outline's rule: start inside, end
outside, an empty range holding its start; symbols an edit deleted
skipped), then its parents. Each view has its own chain from its own
cursor.

- **Symbol cache** (`SymbolCache` on the `Document`, so linked
  windows share it): the flattened symbols as the outline's (`Symbol`
  with the tree's parent links), their source and the version they
  were asked on. Every edit maps their ranges through its `ChangeSet`
  (start after, end before text inserted at it, as diagnostics), so
  the chain follows the cursor on every key; a range whose text is
  deleted is gone from the chain.
- **Asking** (`queue_breadcrumb_symbols` in `take_requests`, only
  with `set_breadcrumbs(true)`, which the binary sets unless
  `breadcrumbs = "off"`, and only for documents some view shows): the
  server's `Request::DocumentSymbols` when it lists them, else
  `Request::SyntaxSymbols` from the tree (none until it is parsed;
  [syntax.md](syntax.md#symbols)). Asked at once when never asked, or
  after the server's features change (start, stop, restart) or a
  reload from disk; after an edit when no edit came for 300 ms
  (`SYMBOLS_DEBOUNCE`, the editor's `deadline` / `tick`). Symbols the
  outline took for the text as it is count as asked. One request per
  document is out at a time; an answer for an older text is dropped
  and the text as it is asked for at once.
- **Answers** route by `seq` (`document_symbols_result`,
  `syntax_symbols_result`) to the document that asked before the
  outline. An empty server answer for a document with a tree, or a
  failed one, asks the tree, so a server still indexing (rust-analyzer
  answers `[]` until loaded) does not blank the chain; the next refresh
  asks the server again. An empty tree answer empties the chain.
- **Clicks** (`click_breadcrumb(view, part, now)`, [mouse](#mouse)):
  `BreadcrumbPart::Symbol(n)` opens the [outline](#pickers) with that
  symbol's name path selected; `File` the explorer in the file's
  directory with the file selected, as `space E`; `Dir(n)` the
  explorer in that directory with the next directory or the file
  selected. `false` while a prompt, a picker or a paste has the input.

## Cursor model

`cursor` module of `querion-editor` (change
[008](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/008-phase-1-commands.md)), pure functions over
`RopeSlice`. Lines are rope lines: the empty line after a final break
is a line (as in LSP and Tree-sitter), reachable with `j`.

- **Normal mode: block.** A cursor covers one grapheme of line content
  (a cluster such as `e` + U+0301, a ZWJ emoji or a flag is one block).
  On a line without content it covers the line break (`\r\n` is one
  block). On the empty last line (empty text, or text ending in a break)
  it is the *end cursor*, the empty range at the text end, the only
  empty range normal mode has. Since change
  [023](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/023-clipboard-and-primary-selection.md) `x`,
  `%` and pastes leave longer ranges in normal mode; a motion turns one
  into the block at its cursor position, `i` inserts before its start
  and `a` after its end. Select mode and the selection commands (change
  [027](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/027-multiple-selections-and-select-mode.md))
  make more; a pasted range of one grapheme is re-made as the block
  there, so a pasted lone line break never leaves a block on the break
  of a line with content.
- **Select mode: extend.** Cursors are placed as in normal mode, but
  every motion (through the one `motion` helper, so later motions too)
  calls `cursor::extend` instead of `place`: the range keeps its
  *anchor block*, the grapheme on its anchor side (`from` of a forward
  range, the grapheme before `to` of a backward one), and spans from it
  to the block at the new cursor position, both included, the head on
  the cursor side, as Helix `put_cursor(extend)`. Crossing the anchor
  never drops its grapheme. A range started at the end cursor keeps the
  empty end cursor as its anchor block, so going back there gives the
  end cursor again.
- **Motions that select** (change
  [028](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/028-motions.md)). Word, find / till and
  paragraph motions go through `commands::span_motion`: in normal mode
  the range becomes the span the motion moved over (Helix: `w d`
  deletes a word), a span of one grapheme or none becoming the block
  there; in select mode the range extends to the span's cursor with
  `cursor::extend`, without clamping to line content, so `f ret` can
  reach a line break; a motion that finds nothing leaves the range as
  it is. Word spans never take in a line break; find and paragraph
  spans may end on one, as `x` ranges do.
- **Sticky column.** `move_line_down` / `_up` keep the grapheme column
  each range had before a run of vertical motions: the `View` stores
  the selection the last one left with the wanted column per range,
  and the next vertical motion reuses the columns while the view's
  selection is still that one. Any other selection change (a
  horizontal motion, an edit, a new selection) makes the comparison
  fail, so nothing needs to clear it; ranges merged by a motion drop
  the memory. Columns are graphemes, as the pane draws today.
- **Insert mode: gap.** An empty range on a grapheme boundary between
  the line start and the content end; text goes in there.
- **Cursor position of any range**: a gap's head; for a longer range
  the grapheme on the head side. Commands read every range this way,
  so a range mapped from another view or restored by undo still works.
- **`Esc`.** A gap becomes the block on the grapheme after it; only at
  the content end of a line with content the block goes on the grapheme
  before (the cursor leaves the line break). `i` then `Esc` changes
  nothing, as in Helix.
- **Settling.** After an edit or undo the cursors are put back into the
  model of the mode: blocks are re-made at their cursor position, and a
  gap the edit left inside a grapheme (typed `e` before a combining
  mark, a deletion joining `\r` and `\n`) moves to the boundary after
  it for inserts, before it for deletes. Select mode keeps each range,
  its `from` snapped back and `to` forward to grapheme boundaries; an
  empty range becomes the block at its position.
- **Leaving select mode** (change
  [042](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/042-leave-select-block.md)). Select-mode ranges
  may be a lone line break (`[ p ] p` from the end cursor). A command
  that returns to normal mode acts on the ranges as shown (`d` on a
  selected break deletes it), then `commands::fit_selection` fits them:
  a range of at most one grapheme becomes the block at its start
  (`commands::fit`), so a block on the break of a line with content
  moves to its last content grapheme; longer ranges, valid blocks (in
  either direction) and the end cursor stay. `normal_mode` from select
  mode and the yanks call it; the pastes call it when nothing was
  pasted (an empty register, a system paste that failed, timed out or
  was cancelled), `:s` when nothing matched; the other actions settle
  or set the selection themselves.
- **Inlays stay out of the cursor model** (change
  [138](../plans/glyph/138-inline-virtual-text.md)). Cursors,
  motions and sticky columns count the buffer's graphemes; `j` / `k`
  keep the grapheme column, not the pixel column, past
  [inlays](#editor-state). A cursor never sits on an inlay and a
  selection never holds one; only drawing and hit testing step over
  them.

## Built-in commands

`commands::builtin()`, registered by `Editor::with_builtin_commands()`
(`Editor::new()` keeps an empty registry for tests). Every command acts
on every range of the selection, in one transaction for edits. Default
key bindings are in the [keymap](#keymap) section.

| Command | Does | Count |
|---|---|---|
| `move_char_left`, `move_char_right` | Move by graphemes within the line content, stop at its ends | steps |
| `move_line_down`, `move_line_up` | Keep the wanted grapheme column across short lines ([sticky column](#cursor-model)), clamp to the line's last cursor place, stop at the first / last line | lines |
| `goto_line_start`, `goto_line_end` | First grapheme; last content grapheme (normal) or content end (insert) | |
| `move_text_up`, `move_text_down`, `move_text_left`, `move_text_right` | Move the lines of each range up / down, reindented; move a range inside its line, or indent / dedent the lines of a cursor or selected lines ([moving text](#moving-text)) | lines, graphemes or indent units |
| `goto_first_nonwhitespace` | First grapheme of the line that is no whitespace; on a blank line as `goto_line_end` | |
| `page_down`, `page_up`, `page_cursor_half_down`, `page_cursor_half_up` | Scroll a page (height − 2 rows) / half a page, the cursors moving as many rows ([page moves](#editor-state)); also in insert mode | pages |
| `goto_window_top`, `goto_window_center`, `goto_window_bottom` | Start of the top / middle / bottom text row on screen inside the scroll-off ([page moves](#editor-state)) | rows from the edge |
| `insert_mode`, `append_mode` | Gap at the range start / end; append on a one-grapheme block over a line break or the end cursor stays before it | |
| `open_below` | The line ending at the content end of each cursor's line and the new line's [indentation](#indentation), gap after it, insert mode; merges with the typing after it into one undo step | |
| `normal_mode` | `Esc` as above; from select mode the ranges stay, [fitted](#cursor-model) to normal mode; in normal mode itself it hides the [search hits](#search) until the next search | |
| `select_mode` | Enter select mode (from insert mode the gaps become blocks first) | |
| `delete_selection` | Yank each range into the register (default `"`), then delete it, block at its start; on an empty line this joins lines | |
| `delete_selection_noyank` | Delete without yanking | |
| `change_selection`, `change_selection_noyank` | `d` / `A-d`, then insert mode at the gaps; the deletion and the typing after it are one undo step (change [031](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/031-search-and-replace.md)) | |
| `extend_line_below` | Select each range's whole lines with their break; on a range that is whole lines already, add the next line (normal mode only). On a block over an empty line's break the first `x` already adds the next line, as in Helix | lines |
| `select_all` | Select the whole text (normal mode only) | |
| `yank` | Copy each range into the register (default `"`) | |
| `paste_after`, `paste_before` | Paste the register ([registers](#registers)) | times |
| `replace_with_yanked` | Replace each range with the register, one transaction; the replaced text is not yanked, the pasted text becomes the range | times |
| `yank_to_clipboard`, `paste_clipboard_after`, `paste_clipboard_before` | The same with `+` | times |
| `insert_register` | Paste the register at the cursor; input reads `C-r` and the name in insert mode and runs it, it has no binding | |
| `delete_char_backward`, `delete_char_forward` | Delete the grapheme before / after each cursor; backward between an empty pair deletes both ([auto-pairs](#auto-pairs)) | |
| `insert_newline` | The document's line ending at each cursor and the new line's [indentation](#indentation) | |
| `insert_tab` | Insert mode: one indent step at each cursor, a tab or spaces to the next stop ([indentation](#indentation)); elsewhere nothing | |
| `undo`, `redo` | Steps through the history, stopping at the root / a leaf, then settle the restored cursors | steps |
| `write` | Seal the history and queue `Request::Save` of the focused document; fails without a path (`the document has no file to save to`) or when read-only | |
| `command_mode` | Open the `:` prompt | |
| `collapse_selection` | Each range becomes the cursor at its cursor position | |
| `flip_selections` | Swap anchor and head of each range | |
| `keep_primary_selection` | Drop every range but the primary | |
| `remove_primary_selection` | Drop the primary; the next range (wrapping) becomes primary; with one range `cannot remove the only selection` | |
| `rotate_selections_forward`, `rotate_selections_backward` | The next / previous range (wrapping) becomes primary | steps |
| `copy_selection_on_next_line`, `copy_selection_on_prev_line` | Add a copy of each range on the next / previous line where its anchor and cursor grapheme columns both fit, stepping by the range's line span and skipping lines too short; a grapheme of content needs content at its column, and only a grapheme that was at a content end may land on the break of a line with content (a block never sits on such a break); the last copy of the primary becomes primary; ranges a copy overlaps merge (normal and select mode only) | copies |
| `split_selection_on_newline` | Each range becomes one per line of content it covers, without the line breaks, direction kept; empty pieces dropped, a range covering only breaks stays; the primary is the piece with the primary's cursor (normal and select mode only) | |
| `move_next_word_start`, `move_prev_word_start`, `move_next_word_end` | Select to the next word start (the word and the space after it), back to the word start, to the word end (Helix `w` `b` `e`). Graphemes are classed by their first char: line break, whitespace, word (alphanumeric or `_`), punctuation; a word is a run of one class. Line breaks after the cursor are skipped first; at the text end (start for `b`) nothing moves | words |
| `move_next_long_word_start`, `move_prev_long_word_start`, `move_next_long_word_end` | The same for WORDs, where word and punctuation graphemes are one class (`W` `B` `E`) | WORDs |
| `find_next_char`, `till_next_char` | Wait for a character ([keymap](#keymap)), then select from the cursor to the next grapheme that is exactly it (`f`), or to the grapheme before it (`t`, not counting one right after the cursor); `ret` finds any line break, `tab` a tab; the search goes past line ends to the text end. No hit: nothing changes | hits |
| `find_prev_char`, `till_prev_char` | The same backwards (`F`, `T`) | hits |
| `goto_label` | Wait for two characters, then jump to a visible pair by its label ([label jump](#label-jump)) | |
| `repeat_last_motion` | Run the last `find_*` / `till_*`, paragraph or `select_textobject_*` again from the present selections with its character and count (Helix); the editor keeps one, set when such a command runs with its character. Nothing before the first. Its errors are the motion's | times |
| `goto_next_diagnostic`, `goto_prev_diagnostic` | Select the next diagnostic starting after the cursor / the previous one starting before the selection, wrapping; an empty one selects the grapheme at it; without diagnostics the message `no diagnostics` (change [034](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/034-lsp-foundation.md)) | diagnostics |
| `goto_next_paragraph`, `goto_prev_paragraph` | Select to the start of the next paragraph / back to the start of this one (or of the one before on its first grapheme); a paragraph is a run of non-blank lines and the blank lines after it, a blank line one with no content (Helix) | paragraphs |
| `goto_file_start` | First grapheme of the first line, or of line `count` | line |
| `goto_line`, `goto_last_line` | First grapheme of line `count`, or of the last line; a count past the end and the last line are the last line with content when the text ends with a break (Helix) | line |
| `jump_backward`, `jump_forward` | Back / forward through the view's [jump list](#jumps-and-marks), entries on the present line skipped, clamped to the oldest / newest | entries |
| `save_selection` | Push the present selection on the jump list; no default key | |
| `set_mark`, `goto_mark` | Wait for a letter, then keep the selection under it / go to the one kept there ([marks](#jumps-and-marks)) | |
| `jump_picker`, `marks_picker` | Pick a jump list entry (newest first) / a mark ([pickers](#pickers)) | |
| `project_picker` | Pick a recent project to open in a new Querion ([pickers](#pickers), change [052](../plans/glyph/052-recent-projects.md)) | |
| `picker_resume` | Open the last closed picker again with its query, selection and marks; also `:picker-resume` ([pickers](#pickers), change [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md)) | |
| `buffer_next`, `buffer_previous` | Show the next / previous [tab](#tabs)'s document in the focused view, wrapping; nothing with one tab (change 046) | tabs |
| `buffer_close` | Close the focused view's document; no default key ([tabs](#tabs)) | |
| `copy_location` | Copy where each range is to the clipboard (`+`), one line per range in selection order, spans repeated on the same lines once: `path:line` on one line, else `path:start-end`, lines 1-based, a range ending right after a line break not counting the next line; message `copied <first>` or `copied N locations`. The path is relative to the nearest ancestor holding `.git`, else to the working directory when under it, else absolute, non-UTF-8 lossy: `Request::CopyLocation { path, lines }`, which the binary resolves on a blocking job (it stats) and answers with `Editor::location_result`. Without a file: `no file name`. Also `:copy-location`; no default key (change [063](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/063-copy-location.md)) | |
| `match_brackets` | On `(` `)` `[` `]` `{` `}`, go to the matching one, nested pairs of the same kind counted, plain text (no syntax tree yet, quotes not matched); ranges not on a bracket with a match stay, and when no range has one: `no matching bracket` | |
| `search`, `rsearch`, `search_next`, `search_prev`, `search_selection_detect_word_boundaries`, `search_selection`, `select_regex`, `split_selection`, `keep_selections`, `remove_selections` | [Search](#search) | `n` `N`: matches |
| `expand_selection` | Each range becomes the smallest named syntax node strictly containing it (an equal node gives way to its parent); the selections it replaced are kept in the view while the selection stays the one it left and the text does not change (change [033](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/033-syntax-text-objects.md)). Without a grammar: `no syntax tree for this file`; before the first parse: `the syntax tree is not ready yet`; an edited tree waiting for its re-parse is used as it is | steps |
| `shrink_selection` | Back to the selection the last expand replaced; without one, each range becomes the first named child inside it of the smallest node covering it. Same errors | steps |
| `select_node_label` | Label each syntax node around the primary range; a label selects it with the expand history filled ([node labels](#node-labels)). Errors as `expand_selection` | |
| `select_textobject_inner`, `select_textobject_around` | Wait for a character, then select the [text object](#text-objects) around each range; ranges without one stay, and when no range has one: `no <object> here`; another character: `unknown text object: <c>` | |
| `open_diagnostic_docs` | Open the documentation link of the most severe diagnostic under the primary cursor that has one, else of the first on the cursor's line that has one, with `xdg-open` (`Request::OpenUrl`); only `http` and `https` links. Messages `opening <url>`, `no diagnostic here`, `this diagnostic has no docs link`, `not a web link: <url>`; the binary adds `xdg-open not found` and `xdg-open failed: <reason>` (change [137](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/137-diagnostic-docs.md)) | |
| `lsp_messages` | [The list of server messages](#server-messages) |
| `copy_diagnostic` | Copy the most severe diagnostic under the primary cursor to `+`: its whole message, then ` (<source> <code>)` when it has them; message `copied diagnostic`, or `no diagnostic here` (change [137](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/137-diagnostic-docs.md)) | |
| `hover`, `completion`, `signature_help` | The hover popup at the primary cursor; ask for completion now; ask for signature help now (the last two in insert mode only; [popups](#popups), change [050](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/050-lsp-popups.md)) | |
| `goto_definition`, `goto_declaration`, `goto_type_definition`, `goto_implementation`, `goto_references` | Go to the symbol's definition and kin, or pick from its references ([navigation](#navigation-and-workspace-edits), change [051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md)) | |
| `rename_symbol`, `code_action` | Rename the symbol in every file; pick a code action (change 051) | |
| `format`, `format_selections` | Format the document, or each range through the server ([formatting](#formatting), change 051) | |
| `surround_add`, `surround_delete`, `surround_replace` | Wait for a character (replace for two), then wrap each range in its pair, delete the pair around each range, or replace it with the second character's ([surround](#surround)) | delete, replace: the count-th pair |

Split commands (change [039](../plans/glyph/039-splits.md),
[splits](#splits)): `vsplit` / `hsplit` split the focused view, the
new one right / below; `wclose` closes it (`the last view cannot be
closed` on the last); `wonly` closes every other view; `rotate_view`
focuses the next view; `jump_view_left`, `jump_view_down`,
`jump_view_up`, `jump_view_right` focus the neighbor. None takes a
count.

**Select mode** (change
[027](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/027-multiple-selections-and-select-mode.md)).
`v` enters it, `v` or `esc` leaves it with the ranges kept (a lone line
break of a line with content becomes the block before it); count,
register prefix and pending keys work as in normal mode, and mode
changes seal the history as always. Goto and `m m` extend there too;
expand, shrink and the text objects replace the ranges as in normal mode, and surround edits them as in normal mode, staying in select mode. `d`, `A-d`, `y`, `p`, `P`, `R`,
`space y/p/P` act on the ranges and return to normal mode first (as
Helix); `i`, `a`, `o` enter insert mode as from normal; `x`, `%`, the
selection commands, `u` and `U` stay in select mode.

### Label jump

Change [126](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/126-label-jump.md), module
`querion_editor::label`, after leap.nvim. `goto_label` (`g w` in normal
and select mode) reaches a place on screen with two characters and at
most one label.

- **First character.** It waits as `f` does (status bar `g w`, then
  `g w <c>`); committed text only, a key without text cancels. `ret` as
  the first key repeats the last pair (nothing before the first).
  Otherwise the pairs starting with that character are marked in every
  view of the window (only the focused one in select mode), each with a
  **preview** of the label it gets once its second character is typed:
  labels are given per pair as below, so the preview is the live label.
- **Targets.** A pair is a one-char grapheme matching the first
  character followed by a one-char grapheme matching the second, or
  `ret` for the line's end (the first grapheme is the line's last).
  Matching is smart case per character: lowercase matches either case,
  uppercase only itself. Only text rows of the view's visible rows count
  (`ViewRows::rows_from(top, fitting)`, the rows that fit with their
  gaps): virtual rows, rows off screen
  and, without wrapping, graphemes scrolled off sideways (by the
  editor's `Measure` against `left` and the text width) are none. A
  pair overlapping the one before it in its view is skipped (`aa` once
  in `aaa`), as is the pair at the primary cursor. Only visible lines
  are read, so documents without whole-file features work; two ASCII
  chars other than CR LF skip the rope's grapheme walk.
- **Order and labels.** `assign(targets, origin, labels, safe)` sorts
  by distance from the primary cursor's screen row and column, the
  focused view first, then the others by view. The **safe labels** are
  the `jump-labels` characters with no single-key binding in the mode
  (a prefix such as `g` counts as bound, as do digits and `"`), read
  from the live keymap: `r`, `q`, `z` with the default keymap. With
  one target Querion jumps to it. When every target but the nearest fits
  in the safe labels, Querion **auto-jumps** to the nearest, which gets
  no label, and labels the rest with safe labels; otherwise every
  target is labeled from the full set in groups of its length.
- **Keys while labels are shown.** A label jumps to its target (after
  an auto-jump from where the cursor was before it, so `C-o` goes back
  past both); `space` / `backspace` show the next / previous group,
  wrapping, when there are several; `esc` / `C-c` drop the labels
  (after an auto-jump the cursor stays there). Any other key drops them
  too: after an auto-jump it then runs as a command (`d` deletes at the
  target), else it is dropped. A click or an edit of a document they
  were found in drops them as well.
- **Landing.** The target's first grapheme becomes the only range in
  normal mode; in select mode the primary range extends to it and the
  others stay. A target in another view focuses it. The view's
  selection before goes on that view's jump list.
- **State.** `Labels` on the window (`Preview` marks, or `Live` with
  the `Assigned` targets, the group shown and the place before an
  auto-jump), with the documents and versions they were found in;
  `Editor::jump_marks(view)` gives the UI each pair, its label and
  whether it is a preview, nothing once a document changed. The git log
  view has no targets. Changes [129](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/129-syntax-node-labels.md)
  and [130](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/130-search-labels.md) reuse `LabelTarget`
  and `assign`.

### Node labels

Change [129](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/129-syntax-node-labels.md), after
flash.nvim's Tree-sitter mode. `select_node_label` (`m n` in normal and
select mode) labels every syntax node around the primary range at once,
so one label selects the one wanted instead of several `A-o`.

- **Nodes.** The primary range is expanded as `expand_selection` does,
  one step at a time up to the root (across injected layers), the other
  ranges left as they are. A step equal to the one before ends the
  chain, so no two nodes have the same range. Without a tree the
  errors are the expand ones; with nothing to expand nothing happens.
- **Labels.** Smallest node first, from the start of `jump-labels`, in
  groups of its length; no auto-jump. A label is drawn over the node's
  first char, or over the char after its end when the first is off
  screen or a smaller node's label is already there (nodes starting at
  the same place). A place shows when it is on a visible text row and,
  without wrapping, not scrolled off sideways (as for label jumps). A
  node with neither place free and on screen gets no label, so nodes
  with both ends off screen are left out.
- **Drawing.** The label jump colors; only the node of the first label
  shown gets the target background, since the nodes nest.
- **Keys while labels are shown.** A label selects its node:
  the primary range becomes it, the other ranges stay. The expand
  history is filled as if `A-o` had been pressed up to it, so `A-i`
  steps back through each smaller node. `space` / `backspace` show the
  next / previous group; `esc`, `C-c` or any other key drop the labels,
  as does an edit of the document.
- **State.** `Phase::Nodes` on the window's `Labels`: the `Assigned`
  targets in order, the char each label is drawn over and the
  selections of every step, so the history holds the unlabeled steps
  too.

### Text objects

`m i <c>` selects inside the object, `m a <c>` around it (Helix keys;
change [033](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/033-syntax-text-objects.md)). The result
is a forward range with its ends on grapheme boundaries, in normal and
select mode alike; an object of one grapheme or none becomes the cursor
of the mode at its start, as a search match does, so an empty inside
(`()`) leaves the block at its position and an inside of a lone line
break (`(\n)`) the block on the line's last content grapheme (change
[035](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/035-text-object-on-a-line-break.md)). Expand and
shrink follow the same rule.

| `<c>` | Object | Inside / around |
|---|---|---|
| `f` | Function or closure (Rust) | The body without its braces and the whitespace inside them / the whole item |
| `t` | `struct`, `enum`, `union`, `trait`, `impl`, `type` (Rust) | The body without its braces / the whole item |
| `a` | Argument: parameters, arguments, type parameters and arguments (Rust), array elements and object pairs (JSON), array elements and inline-table pairs (TOML) | The element / with the comma and the whitespace after it, or for the last element the comma and whitespace before it |
| `c` | Comment; line comments each alone on adjacent lines are one | The comment / the same |
| `w`, `W` | The run of graphemes of the cursor's class on its line ([word classes](#built-in-commands)), WORD joining words and punctuation | The run / with the spaces after it, or before it when none follow; nothing on a line break |
| `p` | The lines around the cursor's line that are blank as it is or not | Those lines with their breaks / with the blank lines after a paragraph, or before it when none follow |
| `(` `)`, `[` `]`, `{` `}`, `<` `>` | The pair around the range, nested pairs of the same kind counted; a cursor on one of its brackets takes that bracket's pair | Between the brackets / with them |
| `"` `'` `` ` `` | The quotes around the range on its line: the nearest before its start and the nearest after its end; a cursor on a quote pairs it with the next one when an even number of quotes come before it on the line, else with the one before; no escapes | Between the quotes / with them |
| `m` | The nearest enclosing `()`, `[]` or `{}` pair | As the pairs |
| `k` | Key of a pair or left side of an assignment: `let`, `=` and compound assignments, `const` / `static`, struct field initializers and declarations (Rust), pairs (JSON, TOML) | The key / up to the start of the value (`x: u8 = `) |
| `v` | Value of the same | The value / with the `,` or `;` right after it |
| `q` | The smallest `"`, `'` or `` ` `` pair around the range, by the quote rules above | Between the quotes / with them |
| `i` | Indentation block: the lines around the range's lines indented at least as deep as the least indented of them (tabs by tab width), blank lines inside included; a range of blank lines alone takes the deeper indent of the nearest lines with content above and below | Those lines with their breaks, without blank lines at either end / plus the less indented line before (the header) and the line after when it starts with `}` `)` `]` or the word `end` |
| `s` | Subword at the cursor: letters and digits split where digits start or end, before a capital after a lowercase letter, before the last capital of a run followed by a lowercase one (`HTTP` `Server`); on a `_` or `-` the part after it, else before | The part / with one `_` or `-` after it, else before it, when a part is on its other side |
| `n` | Number literal on the line: decimal with fraction and exponent, `0x` / `0o` / `0b`, `_` between digits; not inside a word (`x1`) | Without sign and suffix / with a `-` or `+` before it that is not a binary operator (`a-1`) and the identifier after it (`u8`, `f64`, `n`) |
| `u` | URL on the line: `scheme://` and the characters up to whitespace, a quote, `<`, `>` or an unbalanced closing bracket, without a trailing `.` `,` `;` `:` `!` `?` | The URL / the same |
| `x` | HTML/XML element around the range, by the [surround](#surround) tag scan | Between its tags / with them |

- Syntax objects (`f` `t` `a` `c`) come from the grammar's
  `textobjects.scm` ([syntax.md](syntax.md#text-objects-and-indentation));
  of the matches whose around range contains the whole range, the one
  with the smallest wins, so repeating `m a f` stays and a range over
  two arguments selects the object enclosing the list. Their errors are
  the expand ones.
- Plain objects need no tree and work in every file, inside strings and
  comments too. Since change
  [128](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/128-more-text-objects.md) `q`, `x` and the
  inside of `i` on a range (not a cursor) equal to their result take
  the enclosing one, so repeating grows; around `i` grows by itself.
  The scans of `i`, `s`, `n` and `u` live in `querion_editor::object_scan`;
  `n` and `u` read at most `WHOLE_FILE_LIMIT` bytes of the line either
  way.

### Surround

`m s <c>` (`surround_add`), `m d <c>` (`surround_delete`) and
`m r <c> <d>` (`surround_replace`), Helix's keys (change
[041](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/041-surround.md)); `querion-editor::surround`,
the tag scan in `querion-editor::tag`. Normal and select mode, select
mode staying; insert mode does nothing (gaps only). Each is one undo
step over all ranges; a read-only document refuses them before the
character is read.

| `<c>` | Pair |
|---|---|
| `(` `)`, `[` `]`, `{` `}`, `<` `>` | That bracket pair |
| `t` | An HTML / XML tag; add and replace read it in the minibuffer |
| `m` | Find only: the nearest enclosing `()`, `[]` or `{}`, as the `m` object |
| any other character that is not alphanumeric, whitespace or control (`"` `'` `` ` `` `*` `_` `\|` …) | Itself on both sides |

Other letters, digits and whitespace: `unknown surround character:
<c>` (`m` too as a pair to add).

- **Add.** The opener goes before each range and the closer after it;
  a cursor wraps its grapheme. A line range (more than one grapheme,
  from a line start to right after a line break, as `x` selects) with
  a bracket or a tag gets the opener and closer on lines of their own
  at its first line's indentation, every line with content one
  `Document::indent_unit()` deeper (`x m s {` on `foo();` gives `{` /
  `    foo();` / `}`), in the document's line ending; with another
  character the pair stays inline, the closer before the trailing
  break. Each range then covers its content and the new pair,
  direction kept, so `m s ( m s [` nests outward; ranges are snapped
  out to grapheme boundaries afterwards (a closer before a combining
  mark joins it).
- **Finding** (delete, replace): per range, the pair `m a <c>` would
  select: brackets as the [text object](#text-objects) (nested same
  pairs counted, a cursor on a bracket takes its pair), `m` the
  smallest of the three kinds, other characters the quote rule on the
  range's line generalised to any character, tags the
  [tag scan](#tag-scan). A count `n` takes the `n`-th pair outward:
  nesting levels for brackets, `m` and tags, the `n`-th character
  before and after the range on its line otherwise; past the outermost
  there is none. A range already covering a pair finds the one around
  it, as `m a` does.
- **Delete** removes both ends. An end left alone on its line (only
  spaces and tabs besides it) takes the whole line with its break (on
  a last line without one, the break before it), so `m d {` on a block
  leaves no blank lines; the content keeps its indentation. **Replace**
  puts the second character's pair in place of both ends and keeps the
  layout. Ranges map through the change.
- **Several ranges**: one transaction. Ranges finding the same pair
  edit it once; ranges finding none stay. Ends of different pairs that
  overlap (a quote closing one pair and opening the next) are `surround
  pairs overlap`, nothing changed. No range finding one: `no
  surrounding <name> here`, `<name>` `( pair` for brackets, `brackets`
  for `m`, `tag` for `t`, else the character.
- **Tags.** `m s t` and `m r <c> t` open the [prompt](#prompt) `tag: `;
  `ret` wraps or replaces with `<input>` and `</name>`, `name` the
  input up to its first whitespace (`m s t div class="x" ret` gives
  `<div class="x">…</div>`). An empty input or a name not matching
  `[A-Za-z_][A-Za-z0-9_.:-]*` is `not a tag name: <input>`. `m r t t`
  starts the input with the found open tag's text without `<` `>`
  (empty when ranges find different ones), so `ret` rewrites the open
  tag with the edited input and the close tag with its name. The edit
  is computed at `ret` from the text and selection then; the prompt
  kind holds only the action (`TagAction::Add`, `Replace { find,
  count }`). `m r t <d>` needs no prompt.
- <a name="tag-scan"></a>**Tag scan** (plain text, no grammar, inside
  strings too): reading forward from `scan_bound` before the range,
  tag tokens start at `<`; `>` inside a quoted attribute value is
  skipped. Self-closing tags, comments, `<!…>` declarations, CDATA,
  `<?…?>` and a `<` without a name or `/name` after it are no
  elements. A close tag closes the nearest open tag of its name (ASCII
  case ignored), dropping the open tags between it as unclosed (HTML
  `<li>`, `<p>`); a stray close tag is ignored. Elements complete
  innermost first, so the first whose open tag ends at or before the
  range's start and whose close tag starts at or after its end (or
  whose tag holds a cursor) is the pair, and the scan stops at the
  count-th.

### Indentation

`ret` and `o` indent the new line (change
[033](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/033-syntax-text-objects.md)):

- With a syntax tree, from `indent_for_newline`
  ([syntax.md](syntax.md#text-objects-and-indentation)): the
  indentation of the line holding the opening delimiter of the
  innermost indent node around the cursor, plus one indent unit. When
  only spaces and tabs lie between the cursor and the closing
  delimiter, it goes to that base indentation: `{|}` becomes three
  lines with the cursor indented in the middle, and `ret` before a
  closing brace at the line start adds no level.
- Otherwise (no grammar, outside every indent node, inside a string or
  comment) the cursor line's own indentation up to the cursor is
  copied. Between an opener and its closer of the
  [pair set](#auto-pairs), with only spaces and tabs around the cursor
  between them, the closer goes on a line of its own at that
  indentation and the cursor on the line between, one unit deeper, the
  spaces and tabs around the cursor dropped: `{|}` in a plain-text file
  splits as in a syntax file (change
  [040](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/040-auto-pairs.md)).
- The spaces and tabs right after the cursor are dropped, so the text
  after it starts at the new indentation. Whitespace-only lines left
  behind are not trimmed.
- With several cursors in one run of spaces and tabs, each cursor gets
  its own break, applied left to right: a break drops spaces and tabs
  only up to the next cursor, the paired-delimiter span starts no
  earlier than where the previous break ends, and a closer the next
  cursor sits at is moved by that cursor's break alone. `ZZ| |aa`
  becomes `ZZ`, an empty line, `aa`, a cursor at the start of each new
  line; `{| |}` in Rust gives two indented lines and the closer on its
  own (change
  [086](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/086-line-breaks-at-cursors-in-one-gap.md)).
- `Document::indent_unit()` is detected from the first 1000 lines on
  open and reload: a tab when most indented lines start with one, else
  the most common step of leading spaces between a line and the one
  before among 2, 4 and 8; four spaces without indented lines. There is
  no config key yet.
- Every cursor gets its line in one transaction, so `u` removes the
  break and the indentation in one step.

`tab` in insert mode runs `insert_tab` (change
[211](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/211-insert-mode-tab.md); before, `tab` was
unbound there and its `\t` text, not printable, was dropped): at every
cursor a tab when the indent unit is a tab, else spaces up to the next
multiple of the unit's width in display columns, counted from the line
start with tabs stopping at multiples of the tab width and chars at
their Unicode width; each cursor reaches its own stop. It is typing:
refused on a read-only document, not sealed, so it joins the typing
around it in one undo step. An open completion menu and a snippet
session take `tab` first.

**Typing.** `Editor::insert_text(text, now)` inserts typed text at
every cursor of the focused view in insert mode and leaves gaps after
it; it is not a command and does not seal, so typing stays one undo
step until a pause or a command. Outside insert mode, or for empty
text, it changes nothing and returns false. Key dispatch sends unbound
text here ([keymap](#keymap)); so does an input method's commit.

### Moving text

Change [131](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/131-move-text.md), module
`querion_editor::move_text`, after mini.move and nvim-gomove.
`move_text_up` / `_down` (`A-k` / `A-j`) and `move_text_left` /
`_right` (`A-h` / `A-l`), in `[normal]`, so select mode has them too.

- **Up and down** move every line a range touches (a range ending
  right after a line break does not touch the next line) past the
  `count` lines above or below. Ranges on shared or touching lines move
  as one block; all blocks move by the same number of lines, clamped
  to the room of the block nearest the edge, so they keep their
  distances. At the edge nothing changes and nothing is shown. The
  empty line after a final break is not a line here. Each block is one
  deletion at its old place and one insertion at its new one; the
  lines it passes are not rewritten, so their syntax nodes stay valid
  until the next parse. Swapping with or past a last line without a
  break moves the break, so the text still ends without one.
- **Reindent.** The block's first non-blank line takes the indentation
  `indent_for_line` ([syntax.md](syntax.md#text-objects-and-indentation))
  gives at the end of the line the block lands after (column 0 at the
  text start), asked in the text before the move: column 0 at top
  level; the base line's indentation plus the levels inside an indent
  node, one level less when that line starts with the node's closing
  delimiter. Every line of the block shifts by the same number of
  columns (tabs counted to the editor's tab width), never below column
  0, rewritten in the document's indent unit; blank lines keep theirs.
  Without a tree, inside a string or comment, and outside every indent
  node of a language with `@indent.after` headers (Python), the block
  keeps its indentation.
- **Left and right.** When every range holds two or more graphemes
  inside one line, each run of touching ranges swaps with up to
  `count` graphemes before / after it, stopping at the line start, the
  content end or the next run. When any range is a block cursor, a gap
  or holds a line break, every range acts on its lines instead: right
  adds `count` indent units to each non-blank line, left takes up to
  `count` units of leading whitespace off it (a tab, or up to a unit's
  width of spaces, per unit).
- **Selections** cover the same text at its new place, columns shifted
  by the reindent, the mode kept; a block cursor stays a block, also
  when its whitespace was removed, and ranges stay on grapheme
  boundaries. A range left over one grapheme is a block cursor placed
  by the cursor model (change
  [223](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/223-move-text-down-cursor-on-break.md)): a
  moved empty line that becomes the empty line after a final break
  leaves only a line break of the range, and the block steps onto the
  line's content. Other views on the document map their selections as for
  any edit.
- **One undo step.** The view keeps `move_run`, the document, revision,
  selection and mode its last move left. A move joins that move's
  revision (`History::apply_joined`, regardless of pause and seal)
  while the view still shows all four and the revision is not the
  root, has no children and is not the saved one; else it starts a new
  revision. Any other edit, selection change, undo, save or mode change
  between moves (a mode change also clears `move_run`) starts a new
  step. Read-only documents refuse the move.

### Auto-pairs

Since change [040](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/040-auto-pairs.md), after Helix's
behaviour (no code taken). The pair set is the document language's
`auto-pairs` ([config.md](config.md#languagestoml)), else `()`, `[]`,
`{}`, `""`, `''` and two backticks; none while `set_auto_pairs(false)`
(config `auto-pairs`). Typed text that is exactly one char decides per
cursor, with *next* the grapheme after the gap and *prev* the one
before:

1. A closer of the set equal to *next* (a one-char grapheme) moves over
   it and inserts nothing, whether auto-pairs typed it or not.
2. An opener with a different closer inserts both, the cursor between,
   when *next* is the end, starts with whitespace (a line break too) or
   is a closer of the set; else just the opener (`(|foo` stays).
3. A quote (opener equal to its closer) inserts the pair under the same
   condition on *next* when *prev* is not alphanumeric, `_` or the same
   quote: `don't`, `x'` and the second `'` of `''` stay single.
4. A closing bracket `)` `]` `}` of the set with only spaces and tabs
   before it on its line replaces that whitespace with the indentation
   of the line holding its unmatched opener (`matching_bracket`'s plain
   scan, nested brackets skipped, strings and comments not told apart);
   no opener found, a plain insert.

Backspace between a one-char opener and its closer deletes both. Longer
text (`insert_text` of more than one char, pastes, `insert_register`)
goes in unchanged. `pairs::transaction` turns the decisions into one
transaction: a paired edit reaching another cursor's position (backspace
in `(|)|`, dedent with two cursors in the same leading whitespace)
gives way to the plain edit, so edits never overlap. It is applied
unsealed, so `u` after typing `(abc` removes `(abc)` in one step.
Pairing is plain text: strings and comments pair too, and there is no
wrapping of a selection (insert mode has gaps only; `m s` wraps, see
[surround](#surround)).

### Experimental commands

Since change [043](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/043-experimental-features.md), a
command of an [experimental feature](config.md#experimental-features)
is named `exp_<name>` or `exp_<name>_<action>` and registered like any
other. The binary hands the enabled experiments over with
`Editor::set_experiments(Experiments)`, as `set_auto_pairs`; a command
asks with `ctx.editor().experiment(name)`. While its experiment is off
(or the name matches no known experiment) an `exp_` command is left
out of the command palette and of `:` completion, and `Editor::run`
returns `ExperimentOff`, shown as `<name> is an experimental feature
that is off`, without running it; that covers a binding, the palette
and `:exp_…` alike. The default keymap binds no `exp_` command.
`:` commands named `exp_…` are gated the same way (`ExperimentOff`,
left out of completion and the palette). Current: `exp_snippets_next`,
`exp_snippets_prev`, `exp_snippets_end` (experiment `snippets`,
[popups](#popups)).

### Hex and ssh commands

Experiments until change [197](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/197-hex-ssh-core.md),
core since; a `keymap.toml` binding to an old `exp_` name is a warning.

`hex_toggle` (`space t h`, change
[072](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/072-hex-view.md)) reads the focused document's
file again as its read-only hex dump, or from the dump back as text
([files.md](files.md#reading-files)). Motions, search, selections, yank
and the pickers work on a dump as on any read-only text.

`ssh_connect` (`space O`) and `ssh_reconnect` (`space R`, change
[076](../plans/glyph/076-ssh-remote.md),
[remote.md](remote.md)): the first asks for an `ssh://` target
(`PromptKind::SshTarget`, `ssh://` typed, `up`/`down` through its own
history, `tab` completes the host,
[remote.md](remote.md#host-completion)) and starts a Querion on it; the
second lets a remote Querion whose connection was lost or failed connect
again (`not connected over ssh` in a local Querion, `connected to <host>`
while connected). In a remote Querion, `git_*` commands say `git is not
available over ssh`, `global_search` and `:grep` `project search is
not available over ssh`, and `format*` `formatting is not available
over ssh`, before running; ssh's password, passphrase and host-key
questions use git sync's question prompts.

### Database commands

`database_open`, `database_statement`, `database_more`,
`database_cancel`, `database_disconnect` and `database_restart` (change
[180](../plans/glyph/180-database-helper.md)) and
`database_forget_password` (change
[181](../plans/glyph/181-database-credentials.md)), keys under `space q`:
[database.md](database.md#commands). Change
[186](../plans/glyph/186-sql-console.md) adds the console's:
`database_console`, `database_attach`, `database_run`,
`database_run_all`, `database_pin`, `database_commit`,
`database_rollback` and `database_commit_mode`
([database.md](database.md#consoles)). A console's statements are
marked in its document (`SqlMarks`, moved with every edit as
diagnostics are), so a statement's error lands where it now is, or is
dropped when an edit touched it; the error is a diagnostic of source
`database` beside the servers' ones, gone once an edit touches its
statement or the console runs again.

Change [191](../plans/glyph/191-database-export.md) adds
`database_export` (`database_export.rs`): the format picker
(`PickerKind::ExportFormat`), the path prompt (`PromptKind::ExportPath`,
checked by `Request::DatabaseExportPath` and answered with
`Editor::export_path_checked`) and the replace question
(`PromptKind::ExportReplace`); the export's own session and its
messages stay out of the session messages
([database.md](database.md#export)).

### Explorer, git and symbol commands

Experiments until change
[112](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/112-git-explorer-symbols-core.md), core since,
named as Helix names the same command, else without `exp_`. Every
one has a default key since change
[114](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/114-keymap-redesign.md): the explorer and
symbols under `space`, git under `space g`, the git log's own
commands in the `[git-log]` layer ([keymap](#keymap)); the keys are
listed in [keymap.md](../keymap.md). The `:explorer-move`,
`:explorer-copy`, `:explorer-delete`, `:explorer-new`
([files.md](files.md#file-operations)), `:git-add` and
`:git-unstage` ([git.md](git.md#status-picker)) lines have no key. A
`keymap.toml` binding to an old `exp_` name is a warning (`no command
named exp_git_status, ignored`) and the rest of the file applies.

## Dashboard

Change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md), an experiment
until change [054](../plans/glyph/054-dashboard-core.md), module
`querion_editor::dashboard`. The start dashboard is
editor state drawn over the panes ([ui.md](ui.md#dashboard)), not a
document: it never shows up in the buffer picker, the tabs, a split
or a session, and the views under it keep their documents. Neovim's
dashboard plugins fake one as a read-only buffer and spend most of
their code hiding it; this avoids that.

- `Editor::dashboard()` is `Option<&Dashboard>`: `rows()` (the menu
  rows, then the project rows; `menu()`, `projects()`) and
  `selected()`. A `DashboardRow` is its key on the dashboard, its
  label, the keys that run it elsewhere and a `DashboardAction`: a
  palette `Run`, a project root or `NewFile`.
- `show_dashboard` (the binary at start, the `dashboard` command, bound
  by no default key, a restore whose every file failed, and a close of
  the last open document, change
  [116](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/116-dashboard-on-last-close.md)) leaves select or
  insert mode for normal, closes the popups and builds the rows:
  `f` Find file (`file_picker`), `e` File explorer
  (`file_explorer`, change
  [090](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/090-dashboard-explorer-row.md)), `o` Recent projects
  (`project_picker`), `p` Command palette (`command_palette`), `n` New
  file, `q` Quit (`:quit-all`, so it quits over splits too and asks
  first when documents are unsaved). Each command's keys are its
  normal-mode binding in the live keymap with the fewest keys (empty
  when unbound, so a rebinding shows), a `:` command's its shortest
  name (`:qa`). Up
  to `DASHBOARD_PROJECTS` (9) recent projects follow, keyed `1`–`9`,
  as the project picker lists them (newest first, the current project
  and roots gone at start left out, `~` for `$HOME`; remote ones by
  their `ssh://` target, change
  [177](../plans/glyph/177-recent-remote-projects.md)).
- Keys: `dispatch_key` asks the dashboard after an open picker, prompt
  and popup, before the keymap, and only with no keys pending (so `f`
  after `space` is still `space f`). `j` / `down` / `tab` / `C-n` and
  `k` / `up` / `S-tab` / `C-p` move the selection, wrapping (`C-n` /
  `C-p` since change 114); `ret` runs the selected
  row; a row's key runs it; `C-o` opens the selected project row in a
  new window and does nothing on a menu row (change 157); `esc` closes. Any other key goes to the
  keymap as if the dashboard were not there: `:` and `space f` work,
  a digit with no project row is a count.
- Running a row: a command runs as from the palette (`run_entry`), so
  a picker, the palette or the `:` line opens over the dashboard; a
  project row queues `Request::OpenProject` with `ProjectOpen::Switch`
  (`ret`, its digit, a click) or `NewWindow` (`C-o`, a `ctrl`+click,
  `click_dashboard` taking the `how`); New file closes the
  dashboard, showing a new empty scratch unless the focused document
  already is one.
- Closing: the dashboard remembers the panes under it (focused view,
  its document and that document's version, the layout, the mode).
  `settle_dashboard` closes it when they differ: `key` calls it after
  every key, the binary after landing worker results and after pointer
  input. So a file opened from the picker closes it once it opens, `i`
  closes it, the palette or a prompt over it does not. A motion moves
  the hidden cursor without closing it.
- Mouse: `hover_dashboard(row)` selects the row under the pointer,
  `click_dashboard(row, now)` selects and runs it.
- Open project (change
  [176](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/176-dashboard-current-project.md)):
  `current_project()` is `Some(CurrentProject { label, head })` unless
  the project root is empty, `/` or `$HOME` (the rule for recording a
  project); `label` as the project rows show it, `head` the last
  `HEAD` read for this root. `show_dashboard`, a new root under a shown
  dashboard (`set_directories`) and `refresh_project_head` while any
  window shows one queue `Request::ProjectHead { seq, root }`, one at a
  time (a queued one is replaced). `set_project_head(seq, root, read)`
  takes only the newest `seq` for the current root; `project_repo()`
  is its repository while a window shows the dashboard, for the
  binary's watcher. The state is shared by linked windows, as the
  root is.

## Registers

`register` module (change
[023](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/023-clipboard-and-primary-selection.md)).
`Editor::registers()` holds one value per name, a list of `Rope`s, one
per range (`Rope::from(slice)` shares the text, so `%y` on a big file
copies nothing). Names: `"` default, `a`–`z`, `_` black hole (reads
empty, writes dropped), `+` system clipboard, `*` primary selection, `/`
the last search pattern ([search](#search)); `is_register`. A command reads `Invocation::register`.

- **Paste.** When the register holds as many values as the selection
  has ranges (more than one), each range gets its own value, in range
  order (change
  [027](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/027-multiple-selections-and-select-mode.md));
  otherwise every range gets the values joined with line breaks. `+`
  and `*` count as one value, so their paste is always joined. Values
  for ranges at one spot (two ranges on a line, `p` linewise) go in
  one after the other in range order. Then every line break
  made the document's line ending (a lone `\r` kept), repeated `count`
  times, at each range in one transaction (one undo step). A pasted
  break next to a lone `\r` never joins it into one `\r\n`: that `\r`
  becomes the document's line ending (change
  [026](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/026-lone-cr-joined-by-edits.md), for every
  edit). Text ending in a line break (`\n` or a lone `\r`) is linewise: `p` at the start of the line after the
  range's last grapheme, `P` at the start of its first line; after a
  last line with content a line break goes in first. Otherwise `p`
  after the range end, `P` before its start. The pasted text becomes
  the range in normal mode, ends snapped out to grapheme boundaries; in
  insert mode (`C-r`) the text goes in at the cursor, which sits after
  it, and joins the typing step. An empty register is `register <c> is
  empty`; a paste over 256 MiB (count included) `the paste is too
  large`. Read-only documents refuse pastes; yanks work.
- **System registers.** A yank to `+` / `*` keeps the value and queues
  `Request::SetSelection { target, text: ClipText }` (the values and
  the separator; the binary writes chunks). The binary calls
  `set_selection_owned(target, true)` once it holds the selection and
  `false` when another app takes it. A paste from a system register
  Querion holds, or with the clipboard unavailable
  (`set_clipboard_available(false)`, the default until the binary
  connects), uses the kept value at once; otherwise it queues
  `Request::Paste { target, seq }` and the editor waits.
- **Waiting.** `waiting_paste()` is the `seq`. Keys and text
  (`insert_text`, input method commits too) are held in order, at most
  `MAX_HELD` (1024); more give `input dropped while waiting for the
  clipboard`. `paste_result(seq, target, Ok(text) | Err(PasteError),
  now)` pastes as the command would have, keeps the text as the
  register's value, then runs the held input (a paste in it waits
  again); `paste_timeout(seq)` (`clipboard did not answer`) and `esc`
  run the held input without pasting. A result for another `seq` is
  dropped. A paste asked by a [prompt](#prompt) waits the same way
  (`Waiting::into` is `PasteInto::Prompt(id)` rather than
  `PasteInto::Selection { placement, count }`, change
  [179](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/179-prompt-paste.md)); its text goes into
  that prompt while it is still open (`Prompt::id`, unique per
  prompt) and is dropped otherwise, `+` / `*` keeping it either way. Errors: `clipboard has no text`, `clipboard text is not
  UTF-8`, `clipboard text too large`, `cannot read the clipboard:
  <why>`; empty text pastes nothing. The first system register use
  without a clipboard shows `system clipboard not available`.
- **Primary selection.** After each key, text and paste result, a
  focused primary range longer than one grapheme that differs from the
  last one offered (document, version, range) is offered as `*`
  (`SetSelection { Primary }`) and kept in `*`;
  `set_primary_selection(false)` (config `primary-selection`) turns it
  off. `"*y` works either way.
- **Across runs** (change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md)).
  `"` and `a`–`z` are kept in the history file
  ([files.md](files.md#sessions)) and seeded at start, values over 64
  KiB in all left out; `_`, `+`, `*` and `/` never.

## Prompt

Change [022](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/022-minibuffer-and-commands.md).
`Editor::prompt()` is `Option<&Prompt>`: a `PromptKind` (`Command` for
the `:` line, `Search(SearchKind)` for a [pattern](#search), `Quit {
save }` for the quit question, `Recover` for the recovery offer,
`SurroundTag(TagAction)` for the tag of a [surround](#surround),
`Answer` and `Secret` for what git or ssh asks during a push, pull or
fetch ([git.md](git.md#push-pull-and-fetch), change
[069](../plans/glyph/069-git-sync.md)), `GitAbort` for whether to
abort a merge, rebase, cherry-pick or revert
([git.md](git.md#conflicts), change
[071](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/071-git-conflicts.md)), `GitDetach { root, id }`
for whether to detach `HEAD` at a git log row's commit
([git.md](git.md#branches), change
[199](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/199-git-log-switch.md)), `GitReword { repo, id
}` for whether to rewrite a pushed commit ([git.md](git.md#reword),
change [198](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/198-git-log-reword.md)), `DatabaseFile` and
`Statement(SessionId)` for the [database commands](#database-commands),
`DatabaseQuestion` before a dangerous statement and
`DatabaseRollback(then)` before what would roll back an open
transaction (change [186](../plans/glyph/186-sql-console.md)),
`Secret` for a database's password too, `KeepPassword` and
`ForgetPassword(item)` for the keyring (change
[181](../plans/glyph/181-database-credentials.md),
[database.md](database.md#passwords)), a label, the
input and its cursor (a char index on a grapheme boundary, boundaries
from `querion_core::grapheme` over a `RopeSlice` of the input). It is an
overlay, not a `Mode`: the mode under it stays and the status bar
shows it. While it is open `Editor::key` edits it and the keymap is
not used; the keys are fixed:

| Keys | Does |
|---|---|
| printable text (no `C-` / `A-`) | Insert at the cursor; `insert_text` (input method) too |
| `backspace` / `del` | Delete the grapheme before / after the cursor; `backspace` on an empty line cancels |
| `left` `right`, `home` / `C-a`, `end` / `C-e` | Move by graphemes, to the start, to the end |
| `C-u` / `C-w` | Delete to the start / the word before the cursor |
| `up` / `down` | Older / newer history line starting with what was typed before; past the newest the typed text returns |
| `tab` / `S-tab` | Complete the command name: first the longest common prefix of the typed and registry names starting with the input, then the next / previous match in name order; nothing for no match or with a space or `!` in the input. After the name and a space of a command whose `TypedCommand::completes` is set, the argument is completed the same way, the text before it kept: `theme` from `Editor::theme_names()` (change [117](../plans/glyph/117-config-reload.md)) |
| `C-v`, `C-V` | Paste `+` at the cursor, as one line (change [179](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/179-prompt-paste.md)) |
| `C-r` then a name | Insert that [register](#registers) at the cursor, as one line; `Prompt::naming_register()` while it waits, shown as `C-r` in the status bar. A key naming no register is `no register named <c>`; one without a character (`esc`, `C-c`) drops the `C-r` only |
| `ret` | Close, add the line to the history, run it |
| `esc` / `C-c` | Close without running |

**Paste** (change [179](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/179-prompt-paste.md)). Every
prompt that takes text (`PromptKind::takes_text`: all but `Quit`,
`Recover`, `FileQuestion`, `GitAbort`, `GitDetach`, `KeepPassword`,
`ForgetPassword`) takes `C-v` / `C-V` and `C-r`,
`Answer` and `Secret` too. `Prompt::insert_pasted` makes the text one
line: one trailing line break is cut, every other break (`\r\n`, `\n`,
lone `\r`) and tab becomes a space, other control characters are
dropped. Several values (a yank of many ranges) are joined with
spaces; an empty register is `register <c> is empty`. A system
register Querion does not hold is read through the
[clipboard wait](#registers), keys typed meanwhile going in after the
text; `esc` gives up the paste and leaves the prompt open. A pattern
prompt previews the new pattern; history browsing and completion
restart, as after typing. A `Secret` line is reserved
(`SECRET_ROOM`) and, when text outgrows it, moves into a buffer twice
the size needed, the old one wiped; the cleaned copy of the paste is
wiped too. No size limit beyond the clipboard read's 256 MiB cap.

Control keys are also tried through the key's `fallback`, so `C-w`
works on a non-Latin layout. History: the last 100 accepted lines of
the session (`HISTORY_LEN`), no blank lines and no repeat of the
newest; `Editor::history()`. Pattern prompts keep their own history
(`Editor::search_history()`) and `tab` does nothing there. Both are
kept across runs since change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md)
([sessions](#sessions)). The surround tag prompt keeps no history: `up`,
`down` and `tab` do nothing, and `ret` makes the surround edit instead
of running a line. The `Answer` and `Secret` prompts keep no history
either: `up`, `down` and `tab` do nothing, `backspace` on an empty
line does nothing, `ret` answers, `esc` refuses and `C-c` refuses and
stops the sync. A `Secret` prompt draws none of its input.
`KeepPassword` opens by itself, so it takes `y`, `n`, `esc` and `C-c`
alone. One window shows a question at a time; the next waits, also in
another window.

**Typed commands** (`querion_editor::typed`). `Editor::run_typed(line,
now)` splits `name[!] [argument]`: the argument is everything after
the spaces following the name, trailing spaces cut, spaces inside kept
(no quoting). `typed_commands()` lists `TypedCommand { name, aliases,
doc, args: ArgKind::{None, Optional, Required}, bang, delimited, run
}`; for a `delimited` command the argument may follow the name with no
space when it starts with punctuation other than `!` `\` `-` `_`
(`s/a/b/`), and is then kept as typed. A name
that is no typed command or alias runs the registry command of that
name with no count when given no `!` and no argument (`:undo`).
Errors: `no command named <name>` (also `<name>!` for a command
without a `!` form), `<name> takes no argument`, `<name> needs a
path`. Like `run`, a typed command seals the focused history after it
unless the mode is insert.

| Command | Does |
|---|---|
| `open` / `o` `<path>` | Show the document whose path is the path as written; else `Request::Open` (the binary resolves the path and shows a document already open there) |
| `write` / `w` `[path]` | `write`; with a path `Save { rename: true }`; `!` sets `force` |
| `vsplit` / `vs` `[path]`, `hsplit` / `hs` `[path]` | Split the focused view, the new one right / below; with a path `open` into the new view (`Place::Split`) (change [039](../plans/glyph/039-splits.md)) |
| `new-window` | `new_window`: a [linked window](#windows) showing the focused document (change 115) |
| `quit` / `q` | With other views: close the focused one, its document staying open (change 039). On a window's last view with other windows open: close the window (change 115). On the last view of the last window: `Quit { force: false }` with nothing modified, else the quit question; `!` → `Quit { force: true }` |
| `quit-all` / `qa` | As `quit` on the last view of the last window, whatever the views and windows; closing the last window runs it (change 039); closing one of several closes only it (change 115) |
| `write-quit` / `wq` | `write`, then as `quit`; `!` forces both |
| `write-all` / `wa` | [Save every modified document](#navigation-and-workspace-edits) with a file; `!` sets `force` (change [051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md)) |
| `format` / `fmt` | [Format](#formatting) the document (change 051) |
| `log` | `Request::OpenLog` |
| `profile` | `Request::ProfileReport`: the binary shows frame and job timings since the last report ([render.md](render.md#profiling), change [029](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/029-profiling.md)) |
| `recover` | `Request::ScanRecovery` (change [024](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/024-crash-recovery.md)) |
| `replace` / `s` `<d><regex><d><replacement>[<d>]` | [Replace](#search) in every range |
| `lsp-restart` | `Request::RestartLanguageServer` for the focused document: the server starts again, its crash count reset, also after it stopped; without a server for the file `no language server for this file` (change [034](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/034-lsp-foundation.md)) |
| `lsp-messages` | `lsp_messages`: the list of [server messages](#server-messages) (change [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md)) |
| `config-reload` | `Request::ReloadConfig`: the binary reads the config files again and applies what changed ([config.md](config.md#reload), change [117](../plans/glyph/117-config-reload.md)) |
| `theme` `[name]` | With a name `Request::SetTheme`: the binary uses that theme until the next config reload; without one the message `theme <name>` for `Editor::theme_name()` (change 117) |
| `buffer-next` / `bn`, `buffer-previous` / `bp` | `buffer_next` / `buffer_previous` (change 046) |
| `buffer-close` / `bc` | `buffer_close`; a modified document is refused with `the document has unsaved changes, add ! to close it`, `!` closes it unsaved (change 046) |
| `goto` / `g` `<line number>` | The cursors to the first grapheme of the 1-based line (`0` as `1`, past the end the last line), as `G` with a count; select mode extends; anything but a whole number is `not a line number: <arg>` (change [028](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/028-motions.md)) |

**Quit question.** `Editor::modified_documents()` lists the modified
documents, the focused one first; documents hidden by `:open` count.
The label is `<name> [and N more] unsaved. Save all and quit? y/n`;
`y` queues a save of each, then `Quit { force: false }`, `n` queues
`Quit { force: true }`, `esc` / `C-c` closes. When one has no path or
is read-only the label is `<name> cannot be saved (<why>). Quit
without saving? n/esc` and `y` does nothing. Waiting for the saves is
the binary's ([concurrency.md](concurrency.md)).

**Recovery offer** (change
[024](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/024-crash-recovery.md)). The binary calls
`Editor::offer_recovery(names)` with what a crashed session left. The
label is `<n> unsaved documents from a crash: <name> and <n-1> more.
Restore? y/n, esc later` (`1 unsaved document from a crash: <name>.`
for one). It opens at once, or as soon as the open prompt closes (by a
key or `close_prompt`), so it never interrupts a typed `:` line; an
empty list sets the message `nothing to recover` instead. `y` queues
`Request::Recover { restore: true }`, `n` `Recover { restore: false }`,
`esc` / `C-c` close and keep the files; other keys are ignored.
`Editor::restore(path, base, changes, encoding)` opens `base` at
`path` (or takes the document already open there, refusing a
read-only one) and applies `changes` as one sealed revision: the
document reads modified, one undo gives `base` and reads unmodified,
and it is shown in the focused view with its views settled in the
mode ([files.md](files.md#crash-recovery)).

## Pickers

Change [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md), module
`querion_editor::picker`. `Editor::picker()` is `Option<&Picker>`, a list
to choose from drawn over the panes ([ui.md](ui.md#component-trait)).
Like the prompt it is an overlay, not a mode; at most one of the two
is open: opening a picker closes an open prompt (putting a pattern
prompt's selection back) and opening a prompt closes the picker. The
recovery offer waits for a picker to close as it does for a prompt.
Pickers open from normal and select mode; in insert mode the commands
do nothing.

- **State.** `Picker { id, kind, query, items, order, walking, ranking,
  selection, scroll, widths, marks, preview scroll }`. `PickerId` comes from a per-editor counter,
  never reused, so answers for a closed picker are dropped. `kind` is
  `Files { root }`, `Buffers`, `Commands { count, register }`
  (change [038](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/038-command-palette.md)), `Jumps`,
  `Marks` (change [044](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/044-marks-and-jump-list.md)) or
  `Projects` (change [052](../plans/glyph/052-recent-projects.md)),
  `Locations { title }` or `CodeActions` (change
  [051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md), with `Target::Action
  { seq, index, disabled }`), `Refs { filter }` ([git log](#git-log))
  or `GitStatus { root }` (change
  [067](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/067-git-status-picker.md),
  [git.md](git.md#status-picker)), `Symbols { document }` and
  `WorkspaceSymbols { document }` (change
  [079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md), below, with
  `Target::Symbol { symbol, spot }`), `Grep { root, options, frozen }`,
  `Line { document }` and `Prefixes` (change
  [082](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/082-picker-grep-and-prefixes.md), below, with
  `Target::Prefix`), `ServerMessages` ([server
  messages](#server-messages)) and `Passwords`
  ([database.md](database.md#passwords), `Target::Password`).
  `Item { cells, target, bonus }` (change
  [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md)) with `Target::Path`
  (absolute), `Target::Document`, `Target::Command(CommandEntry { run,
  keys, doc })`, `Target::Spot(Spot)`, `Target::Mark { name, spot }` or
  `Target::Project(root)`. `Items` keeps append-only chunks
  (`Arc<[Item]>`), so a copy for a worker is a few `Arc`s and indices
  stay valid while files stream in.
- **Cells** (change 081, `picker/item.rs`). A row is `cells: Box<[Cell
  { text, style, matched }]>`, `CellStyle` `Normal`, `Dim` (status text
  color), `Modified` (`warning`), `Error`, `Warning`, `Info`, `Hint`,
  `Mark`, `Dir` (`explorer-dir`), and since change 067 `Added`
  (`diff-added`), `Changed` (`diff-changed`) and `Deleted`
  (`diff-deleted`), and since change 079 `Kind { kind, dim }` (a symbol
  kind's icon or tag), `Fold { open }`, `Folded` and `Struck`, and
  since change 113 `Git(GitMark)` (an explorer entry's git icon or
  letter), and since change
  [160](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/160-file-type-icons.md) `File(FileIcon)` (a
  file's type icon or a directory's folder with icons on, its text
  `▸` for a directory and empty for a file with icons off;
  `Cell::file_icon(name)`, `Cell::icon(icon)`) ([ui.md](ui.md#picker)). Since change 082 a cell also has `hits`,
  char ranges drawn in `picker-match` whatever the query (grep's
  matched range), empty for every other kind. Each kind has fixed columns (`PickerKind::columns()`, `Column
  { max, cut, fill, align, inline, icon, name }`, `name` since change
  082 for field filters, below; `icon` since change 160 for the
  `File` cell's column (`Column::icon()`); an `inline` column's cell counts
  in the next column's width and is drawn just before it, `align`
  `Right` pads before the text); the picker keeps the widest cell of each column
  cut to its `max`, raised as items arrive, so drawing costs nothing per
  item. `picker::layout(columns, widths, room, icons)` gives each
  column's cells in a row: an icon column is one cell with `icons` and
  as wide as its texts without; empty columns are not shown, the others keep their
  width with two spaces between, a column without `max` (a path)
  shrinks when they do not fit, the `fill` column takes the rest and
  is not shown without room. Since change 160 the rows naming a file
  start with an icon column (not matched): files, buffers, jumps,
  locations and grep first, marks after the letter, changed files
  after the two letters. Rows per kind: files and projects one
  path (cut left); buffers the name (cut left), `[+]` when modified,
  `E<n>` and `W<n>` counts of its error and warning diagnostics (at
  opening, empty when none); commands name (at most 32), keys (`Dim`, at
  most 24) and doc (`Dim`, fill); jumps and locations
  `<name>:<line>:<col>` and the line's text (`Dim`, fill, both
  matched); marks the letter (`Mark`, not matched) before them; code
  actions the title and `disabled: <reason>` (`Dim`); changed files
  the index and work tree letters (at most one cell each, not matched)
  and the path (cut left); grep the path (cut left), `<line>:<col>`
  (`Dim`, at most 12) and the line's text (fill), path and text
  matched; go to line one cell; prefixes the char (`Mark`), the
  picker's name (at most 20) and what it opens (`Dim`).
- **Ranking.** `picker::rank(items, query, kind, cap)` (pure, on a
  worker): `nucleo_matcher` with path bonuses for files, projects and
  changed files, the default
  config for the other kinds; the query parsed as fzf atoms (words matched
  separately, `'` exact, `^` prefix, `$` suffix, `!` negation), smart
  case and smart normalization. Every item is scored; the best
  `RANK_CAP` (1000) are kept in order of score, then shorter label,
  then item order, each with the char indices of its label the query
  matched (labels are matched as chars, not graphemes).
  `Ranked { rows, total, narrow }`. An empty query shows the items in order
  without a ranking. Since change 081 the haystack is the item's
  `matched` cells joined by two spaces (one cell is used as it is),
  ties go to the shorter haystack, the item's `bonus` is added to the
  score, and each row's matches are `CellChar { cell, index }`, chars
  in a gap dropped. With an empty query the rows are the order's front
  (`set_front`, or scores by `add_front`), then the other items in
  order, then its last item (`set_last`).
  Since change 103 `picker::rank_after(items, query, kind, cap,
  before)` ranks after an earlier ranking: `narrow` keeps its query,
  its items and every matched index, and when the new query starts
  with that query (which has no `!` and does not end in `$` or `\`)
  and the items are those with chunks appended (`Items::extends`), only
  the earlier matches and the appended items are scored; otherwise all
  items. From 20 000 items to score the scoring splits into equal parts
  on `min(available_parallelism, 8)` scoped threads, concatenated in
  item order, so results equal one thread's, ties included.
  Since change 082 a query's `%<column>:<text>` words are scored
  against that one cell (field filters, below), the other
  words against the haystack, the scores added; a file query's `\`
  before a prefix char is dropped. A live kind (grep while searching)
  is not ranked: its rows are the search's, in its order.
- **Generations.** Editing the query, and items arriving while the
  query is not empty, raise the picker's generation. `take_requests`
  queues one `Request::RankPicker { picker, generation, query, kind,
  items, narrow }` per generation not asked for yet (`narrow` is the
  shown ranking's, for the picker and the explorer's filter alike); `Editor::picker_ranked`
  takes an answer when `picker` is open and `generation` is newer
  than the ranking shown. Until then the older ranking stays, so the
  list does not blank while typing. The selection stays on its item
  across a new ranking or item list when the item is still a row,
  else goes to the first row.
- **Files** (`file_picker`, `space f`). Lists the project root given by
  `Editor::set_directories(working, root)` (the binary passes the
  working directory and the nearest ancestor of it holding `.git`);
  queues `Request::ListFiles { picker, root }`. Answers:
  `Editor::picker_items(picker, labels, done)` appends a chunk (labels
  are paths relative to the root, targets `root.join(label)`);
  `Editor::picker_error(picker, message)` stops the listing with the
  message `cannot list files: <reason>`. Recent files first (change
  081, module `frecency`): a path counts a visit when a document with
  it becomes the focused view's document (`take_requests` compares it
  with the one counted last), at most once a second; a path's score is
  its count weighed by the age of its last visit (`×4` within an hour,
  `×2` within a day, `×1` within a week, `×0.25` older), as zoxide does;
  when the counts sum past 10 000 they are multiplied by 0.9 and those
  under 1 dropped. Each listed file with a score goes to the front, best
  first, the focused document's path last; its `bonus` is
  `round(4 ln(1 + score))`, at most 16 (one matched char in `nucleo`),
  so it decides between close matches and never lifts a clearly worse
  one. The wall clock is `Editor::set_wall_clock` (the system clock
  by default). Visits are kept in the shared history
  ([files.md](files.md#sessions)).
- **Buffers** (`buffer_picker`, `space b`). Every open document, the
  most recently shown first (`show` gives the document a raised
  counter); label the path relative to the working directory when
  under it, else the path, `[scratch]` without one, ` [+]` when
  modified.
- **Jumps** (`jump_picker`, `space j`) and **marks** (`marks_picker`,
  `space '`), change [044](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/044-marks-and-jump-list.md).
  The focused view's entries newest first; the set marks `a`–`z` then
  `A`–`Z`, each row starting with its letter. Label
  `<name>:<line>:<column>  <line text>` for an open document (`<name>`
  as the buffer label without ` [+]`, the line's first 120 chars
  trimmed), `<path>:<line>:<column>` for a closed one, one-based, of
  the primary cursor.
- **Projects** (`project_picker`, `space o`, change
  [052](../plans/glyph/052-recent-projects.md)). The recent projects
  ([files.md](files.md#sessions)) newest first, without the current
  project (`Editor::current_project_at`: root, and authority in a
  remote Querion) and without local ones whose directory was gone when
  the list was read; label the root, `~` for `$HOME` given by
  `Editor::set_home`. Projects on ssh hosts (change
  [177](../plans/glyph/177-recent-remote-projects.md)) are labelled
  with their `ssh://` target after the remote icon, and open as a new
  Querion on that target for `ret` and `C-o` alike ([remote.md](remote.md#recent-remote-projects)).
  `ret` closes the picker and queues
  `Request::OpenProject { project, how: ProjectOpen::Switch }`, `C-o`
  (hint `new window`, `ActionId::NewWindow`) the same with
  `ProjectOpen::NewWindow` (change
  [157](../plans/glyph/157-switch-project-in-place.md)); `C-v` /
  `C-s` do nothing. For a local project the
  binary checks the root is still a directory, else
  `Editor::project_gone` says `<root> no longer exists` and drops it
  from the list. A root whose project root is this Querion's own (change
  [115](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/115-linked-windows.md)) starts nothing: a
  switch closes the dashboard, a new window opens a linked
  [window](#windows), since a Querion started there would only join this
  one. Otherwise:
  - **Switch** (change 157, [below](#switching-project)): this Querion
    becomes the one of `root` in the window it was picked from.
  - **New window**: the binary asks the compositor for an activation
  token (`xdg_activation_v1`, winit's `request_activation_token`) and,
  on `WindowEvent::ActivationTokenDone` or without one after 500 ms,
  starts `std::env::current_exe()` with no arguments, working dir
  `root`, stdin, stdout and stderr null, in a process group of its own,
  `XDG_ACTIVATION_TOKEN` set when a token came; one start at a time. A
  thread of its own waits for the child, so it never stays a zombie.
  This Querion stays (until change 157 it quit when only the scratch was
  open) and says `started Querion in <root>`. A failed start
  says `cannot start Querion in <root>: <error>`. At start Querion takes
  `XDG_ACTIVATION_TOKEN` out of its environment before any thread
  starts (`project::take_activation_token`, winit's
  `reset_activation_token_env`) and opens its window with it
  (`with_activation_token`), so a launcher's or a parent Querion's token
  focuses the window and is not handed to language servers or later
  children.
- **Symbols** (`symbol_picker`, `space s`, change
  [079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md), module
  `querion_editor::symbols`). The outline of the focused document as a
  tree. Its symbols come from the document's language server when it
  lists `documentSymbolProvider` (`Request::DocumentSymbols { document,
  seq }`, the pending changes sent first), else from its Tree-sitter
  tree (`Request::SyntaxSymbols { document, seq, grammar, tree, text }`,
  [syntax.md](syntax.md#symbols)): without a server, before it is
  ready, without the capability, or when its request fails. Neither:
  `no symbols for this file`; an empty answer: `no symbols found`.
  Answers (`Editor::document_symbols_result(seq, result)`,
  `syntax_symbols_result(seq, symbols)`) are taken when their seq is
  the one asked last, the outline is still open and the document's
  version is the one asked on. The picker holds an `Outline` (the
  symbols; folds by name path) on the shared picker tree
  (`picker::tree::Tree`, since change
  [161](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/161-git-status-tree.md): nodes flattened in
  order with parent, depth and subtree end, which are folded, the rows
  shown for a query with context rows and the best match, the guides
  and fold markers; the `Folds` trait folds by the owner's keys); its
  items are those rows, built again on every query or fold change. The
  git status picker's tree ([git.md](git.md#status-picker)), also the
  commit files picker's ([git.md](git.md#commit-files), change
  [207](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/207-commit-files-tree.md)), is the other
  user, so they fold, search and skip context rows alike; the
  picker keeps a tree's marks by target, those folded away or not
  matched kept and counted. Until the symbols land the
  list is loading (`walking`, [ui.md](ui.md#loader)). The selection starts on the innermost
  symbol whose range holds the cursor, else the last one starting
  before it, else the first row, its ancestors unfolded.
  - **Rows**: guide parts from the root (by the rows shown,
    `Cell::guides`, drawn as lines; `Cell::sketch` reads them as
    `│ ` `├╴` `└╴`),
    fold marker `▾` (children shown) or `▸` (folded), the kind's tag
    (`symbols::kind_tag`, two letters, `??` unknown; drawn as its
    icon), the name, ` …` on a folded row, the detail (the server's
    `detail` or the tree's header text, its first line folded, at most
    120 chars) and the one-based line of the name; a deprecated name is
    `Struck`.
  - **Query**: empty, the tree with folds. Otherwise every symbol whose
    name matches (`nucleo`, fzf atoms, smart case) and passes the kind
    filter, with each ancestor as a context row (name and icon dim,
    not matched), in document order, folds ignored; the selection goes
    to the best scored match and moving skips context rows both ways,
    wrapping. The count is matches / symbols. Kind filter: `@<tag>`
    keeps a group, several `@` words any of theirs, `!@<tag>` drops
    one; `@fn` (method, function, constructor), `@type` (class, enum,
    interface, struct, type parameter), `@struct`, `@enum`, `@trait`,
    `@field` (field, property), `@variant`, `@const`, `@var`, `@mod`
    (module, namespace, package), `@key` (string, number, boolean,
    array, object, key, null). An unknown tag matches nothing and the
    count starts `no kind <tag> · `.
  - **Folds**: `A-h` folds the selected symbol (on a leaf its parent,
    the selection moving there), `A-l` unfolds it, `A-H` folds every
    symbol with children, `A-L` unfolds all; nothing while the query is
    not empty. Folds are kept per document by name path while Querion
    runs, so a refresh and the next opening keep them.
  - **Preview** (change
    [110](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/110-outline-centered-picker.md), in place
    of 079's live follow): moving through the outline leaves the
    focused view, its selection and top line alone; the preview pane
    shows the document at the selected symbol's name line with its
    name range marked (`Target::Symbol` previews as its spot). `ret`
    goes to the symbol as `ret` on any spot: one jump pushed from the
    cursor, the name selected fitted to the mode, so `C-o` returns;
    `esc` / `C-c` have nothing to put back; `C-v` / `C-s` open the
    symbol in a new split.
  - **Refresh**: when the document's version changes while the outline
    is open the symbols are asked again; the selection stays on the
    symbol with the same name path, else the innermost one holding the
    cursor.
  - **Resume**: `space .` asks for the focused document's symbols
    again, with the query and the selection by name path.
  - **From the breadcrumbs' symbols** (change
    [140](../plans/glyph/140-breadcrumbs.md)): when the document's
    [symbol cache](#breadcrumbs) is of its version and from the source
    the outline would ask, the outline (and its resume) fills from it
    at once with no request; otherwise it asks as above. Every answer
    the outline takes for the text as it is is kept in the cache too,
    but an empty server answer for a document with a tree.
- **Workspace symbols** (`workspace_symbol_picker`, `space S`, change 079). Needs a
  server with `workspaceSymbolProvider` for the focused document (else
  its servers' state, `no language server for this file` or `the
  language server has no workspace symbols`). Opens with `Request::WorkspaceSymbols { document,
  seq, query }` for the empty query; a query typed since the one asked
  is asked once typing pauses 60 ms (`WORKSPACE_PAUSE`, the editor's
  `deadline` / `tick`), the server's older request cancelled by its
  slot. `Editor::workspace_symbols_result(seq, rows)` takes an answer
  newer than the one shown, its `WorkspaceSymbolRow { name, kind,
  deprecated, container, location }`s becoming rows: the kind's tag,
  the name (the one matched cell, ranked locally), the container
  (`Dim`) and `<path>:<line>` (`Dim`, right-aligned, path relative to
  the working directory), targets `Target::Spot`. The preview pane
  shows the place; `ret` pushes a jump and goes there, opening a
  closed file. Resume searches the query again.
- **Live sources** (change
  [082](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/082-picker-grep-and-prefixes.md),
  `picker/source.rs`). `PickerKind::source()` is `Static` (items given
  once), `Streamed` (chunks appended: files, changed files, symbols,
  frozen grep) or `Live { debounce }` (grep while searching: items
  asked for again per query). In a live kind a query edit sets the
  search due `debounce` later, again from each edit; the editor's
  `deadline` / `tick` start it once due (`Picker::start_search`), which
  raises the picker's search number, so answers of older searches are
  dropped. The rows shown stay until the new search's first answer
  replaces them (`replace_on_next_chunk`), selection and marks put back
  by target; the list is loading (a spinner after the count) while a
  search is due or running. The
  query typed back to the one asked last searches nothing.
- **Grep** (`global_search`, `space /`, palette, `:grep [text]` with the
  text as query, change 082, `querion_editor::grep`). `PickerKind::Grep
  { root, options, frozen }` over the project root, live with an 80 ms
  pause (`GREP_PAUSE`). Each search is `Request::Grep { picker,
  search, root, pattern, options, documents }`
  ([concurrency.md](concurrency.md)); `documents` are the modified open
  documents with a path, searched in their rope, so unsaved text is what
  is found; scratch documents are not searched. An empty query asks
  nothing, shows no rows and sends `Request::CancelGrep`, as freezing
  and closing do.
  - **Options** (`GrepOptions { regex, case, word }`): the query is
    literal text with smart case by default; `A-r` toggles regex (the
    `regex` crate syntax `/` uses), `A-c` case sensitive, `A-w` whole
    word, each searching again at once. The options are kept for the
    next grep while Querion runs. The title is `Grep .* Aa ab`, each tag
    in `picker-match` when on, in the status text color when off. A
    pattern that does not parse shows the error's last line in place of
    the count and keeps the rows.
  - **Answers** (`Editor::grep_result(picker, search, answer)`): taken
    when `picker` is the open grep picker and `search` its newest.
    `GrepAnswer::Matches { matches, done, capped }` appends rows as
    found; once `done` they are sorted by path, then line and column,
    the selection kept on its row. `GrepAnswer::Failed(message)` keeps
    the rows and shows the message. The count reads `<matches> in
    <files> files` (`file` for one), `+` after the matches when the
    search stopped at `GREP_CAP` (10 000).
  - **Rows**: the path relative to the root, `<line>:<col>` one-based,
    the line from its first non-blank char, the match as the cell's
    `hits`; a line over 300 chars shows 300 from 100 before the match,
    after `…`. Targets are spots: in the open document of the path
    when there is one, else `Where::Closed` with the match selected
    when its char in the file is known (files read whole, up to 64 MiB).
  - **Actions and preview**: `ret` goes to the match pushing a jump,
    `C-v` / `C-s` in splits, marks open several, `C-q` sends the marked
    or shown rows to Locations ([panels](#panels)). The preview shows
    the file at the match with its range on `search-hit`: an open
    document from its rope, a closed file through `Preview::File {
    path, line, range }` (the range marked when it lies on `line`).
  - **Freeze**: `A-f` with a query keeps the rows (sorted when the
    search still ran, which is stopped), moves the search text to the
    title (`Grep "fn rank"`) and empties the query, which then fuzzy
    ranks the rows on path and text (`Streamed`, options keys off).
    `A-f` again goes back to the live search with the text as query.
  - **Resume and history**: `space .` opens grep with its options and
    query and searches again (the frozen text when frozen, staying
    frozen). The query history keeps grep's search text, frozen or not,
    under `grep`, apart from the file queries.
- **Go to line** (`:` prefix, change 082). `PickerKind::Line {
  document }` on the focused document: the query `<line>`,
  `<line>:<col>` or `<line>,<col>` (one-based, the line clamped to the
  document) gives one row `go to line N` or `go to line N, column C`,
  the count `1–<lines>`; an empty query no row and `line <n> of
  <lines>, type a line number`; other text `not a line number`. The
  preview shows that line; `ret` goes there and pushes a jump.
- **Prefixes** (change 082, `picker/prefix.rs`). In the file picker a
  query starting with a prefix char switches the picker in place, the
  rest of the query and the caret going to the new kind, which keeps
  the prefix (`Picker::prefix`): the input row shows the char in place
  of `> ` and the title the kind's name. `backspace` with the caret at
  the start of a prefixed picker's query switches back to files with
  the query kept. `\` first finds a file whose name starts with a
  prefix char (`\>name`). The prefixes: `>` the command palette (no
  count or register), `/` grep, `:` go to line, `@` the outline and
  `#` workspace symbols, `?` the list of them
  (`PickerKind::Prefixes`), where `ret` switches
  as typing the prefix would. Resume keeps the prefix.
- **Field filters** (change 082, `picker/filter.rs`). In every picker
  a query word `%<column>:<text>` matches `<text>` (fzf atoms: `'`,
  `^`, `$`) against that column's cell alone, matched cell or not, its
  chars marked; `!%<column>:<text>` drops the rows it matches; `\%`
  keeps a plain word. Columns: files, projects, buffers and changed
  files `path`; commands `name`, `keys`, `doc`; jumps, locations and
  grep `path`, `text`; marks `letter`, `path`, `text`; branches and
  tags, remotes and symbols `name`; workspace symbols `name`, `path`;
  code actions `title`; prefixes `name`, `doc`; go to line none. A word naming no column of the kind matches
  nothing, and the count starts `unknown column %<name>, columns:
  <names> · `. A word without its `:` yet does not narrow the next
  ranking, since a longer name may follow.
- **Commands** (`command_palette`, `space ?`, change
  [038](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/038-command-palette.md)). Every registry
  command in name order, labelled by its name (but `exp_` commands
  whose experiment is off, see
  [experimental commands](#experimental-commands)), then every `:` command
  in table order as `:name`; only the label is matched, not the doc
  (`%doc:<text>` matches the doc since change 082).
  While the query is empty the commands run from the palette come
  first, newest first (`Picker::set_order`, at most 50, kept across
  runs; change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md)); with a query
  the ranking is the matcher's alone.
  `keys` is computed when the palette opens: for a registry command
  every sequence bound to it in the mode it opened in (select includes
  what it inherits from normal), in key order, `, `-joined, in the
  canonical spelling, empty when unbound; for a `:` command its
  aliases as `:w`. `kind` keeps the count and register
  `command_palette` was run with, so `3 space ?` then
  `move_line_down` moves three lines. `ret` closes the palette (no
  recovery offer in between), then `Run::Registered(name)` goes
  through `Editor::run(name, Invocation { count, register, char: None,
  now })`, as from its binding: a command that waits for a character
  takes the next key, one that opens a prompt or picker opens it, the
  run's error is returned from `Editor::key`. `Run::Typed { name,
  needs_argument }` runs through `run_typed(name, now)` without joining
  the `:` history, or, when the argument is required (`open`, `goto`,
  `replace`), opens the `:` line holding `name ` with the caret after
  it.
- **Actions** (change 081, `picker/action.rs`). Each kind has a table of
  `Action { key, label, id, marks, stays_open }`; the keys are fixed
  picker keys, `ret` first. `Marks::Many` actions apply to the marked
  rows when any are marked, else to the selected row; `Marks::One` ones
  to the selected row. An action with `stays_open` keeps the picker,
  builds its items again and keeps the query, the selection and the
  marks on the same targets (gone targets lose theirs).

| Kind | `ret` | `C-v` / `C-s` | Others |
|---|---|---|---|
| Files | open (many) | open in splits (many) | — |
| Buffers | show (many) | show in splits (many) | `A-d` close, `A-w` save (many) |
| Commands | run | — | — |
| Jumps | go to | go to in a split | `A-d` remove (many) |
| Marks | go to | go to in a split | `A-d` delete (many) |
| Projects | switch to it | — | `C-o` new window, `A-d` forget |
| Locations | go to | go to in splits (many) | `A-J` / `A-K` file (kind keys, not actions) |
| Code actions | apply | — | — |
| Changed files | open (many) | open in splits (many) | `A-s` stage, `A-u` unstage (many); `A-j` / `A-k` group, `A-J` / `A-K` file (kind keys, not actions) |
| Symbols | go to | go to in a split | `A-h` / `A-l` fold / unfold, `A-H` / `A-L` all (kind keys, not actions) |
| Workspace symbols | go to | go to in a split | — |
| Grep | go to (many) | go to in splits (many) | `C-q` to Locations (many); `A-r` `A-c` `A-w` options, `A-f` freeze, `A-J` / `A-K` file (grep keys, not actions) |
| Go to line | go to | — | — |
| Prefixes | switch to the prefix's picker | — | — |
| Connections | connect, open the console, attach, edit or remove, as picked | — | `A-o` all / the project's, `A-b` bind, `A-n` add, `A-e` edit, `A-d` remove (change [196](../plans/glyph/196-project-connections.md)) |
| Bind | bind / unbind | — | — |
| Connection form | change the field | — | `A-s` save, `A-t` test, `A-k` password, `A-u` URL, `A-v` `.env` ([database.md](database.md#the-connection-form)) |

  With several rows `ret` opens the selected one when marked (else the
  first marked) in the focused view and the others as tabs
  (`Place::Tab`: open in no view; a failed open says so as for the
  focused view); `C-v` / `C-s` split the focused view for each while
  the split leaves both parts readable (`size / (2 × least)` splits of
  its known size; all while unknown), the rest as tabs, saying `no
  room for 2 more splits; opened as tabs`. A spot as a tab opens its
  closed file in no view. `A-d` on buffers closes the unmodified ones
  as `buffer_close` does and says `1 buffer has unsaved changes` /
  `<n> buffers have unsaved changes` for the others; `A-w` saves them
  through `save_document` (format on save included, the usual
  errors). `A-d` on jumps drops the entries from the focused view's
  list, on marks deletes them, on projects forgets the root as a gone
  one is forgotten.
- **Marks** (change 081). In a kind with a `Marks::Many` action `tab`
  marks the selected row and moves down, `S-tab` marks and moves up;
  marking a marked row unmarks it; `A-a` marks every row shown, or
  unmarks them all when every one is marked. Elsewhere `tab` / `S-tab`
  move as `down` / `up`. Marks are item indices, so they stay through
  query changes.
- **Preview** (change 081, `picker/preview.rs`). `Editor::
  picker_preview()` is the selected row's `PreviewPane { title, body }`
  while the preview is on (`picker-preview`, toggled by `A-p` for the
  run) and the kind has previews (all but projects, code actions,
  branches and tags, and remotes). An open document (buffers, and paths
  and spots whose document is open) is read from its rope with its
  syntax, so unsaved text shows, at the spot's line with its primary
  range, else at the line of the focused view's cursor when it shows
  the document, else where it was left. A closed file is `Request::Preview { picker, generation, path,
  grammar }` (the grammar from `languages.toml` by path), asked when
  the layout reported room for the pane (`Editor::set_picker_room(rows,
  preview)`), the path is not kept and was not the one asked last;
  `Editor::preview_result` keeps the newest generation's answer
  (`PreviewFile::Text { text, syntax }` or `Message`) in a cache of
  the 16 newest paths, emptied when the picker closes. Text that
  `wants_colors` comes plain first and waits for its colors
  (`coloring`, change [089](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/089-preview-plain-first-cancel.md)):
  `Editor::preview_colors` puts the tree into the kept entry when the
  picker, generation and path are the ones awaited, and a stopped
  parse leaves it plain. Coming back to a kept plain entry that wants
  colors and is not awaited asks `Request::PreviewColors { picker,
  generation, path, grammar, text }` with a new generation. A changed
  file previews its diff (`Preview::Diff`, [git.md](git.md#status-picker)),
  asked as `Request::PreviewDiff` through the same generation and cache.
  Commands preview
  their doc, then `keys: <keys>`. Since change 082 a grep or go-to-line
  row previews its place, a closed file with the match's range. The body is `Text { text, syntax,
  top, line, range, diff }` with `line` a third from the top (a diff's
  first hunk), `Plain`,
  `Message` or `Loading` (title alone). `S-up` / `S-down` scroll it a
  line, `S-pageup` / `S-pagedown` its height, kept on the text's lines;
  a new selection resets the scroll.
- **Resume** (change 081). Every close keeps the picker's kind, query,
  caret, selected and marked targets, scroll, preview scroll and items.
  `picker_resume` (`space .`, `:picker-resume`) opens it again: files
  are listed again with the kept list shown until the first chunk
  replaces it; buffers, jumps, marks, projects and commands are built
  again; locations come back as they were (the server is not asked);
  changed files read `git status` again with the kept rows shown until
  it answers.
  Grep searches again, go to line and the prefix list are built again,
  and a picker a prefix opened keeps its prefix (change 082).
  The selection and the marks are put back by target, as the items
  arrive, the selection only while the user has not moved. Code
  actions are not resumed (`nothing to resume`, as with nothing
  closed), since their edits are for the text they were asked for.
  Kept for the run only.
- **Query history** (change 081). Accepting a row (`ret`, `C-v`, `C-s`)
  with a non-empty query records it for the kind (`PickerKind::name()`),
  newest last, at most `HISTORY_LEN`, no repeats in a row; `C-up` /
  `C-down` step through it as `up` / `down` do in the prompt, prefix
  search on what was typed included. Kept across runs in the shared
  history.
- **Mouse** (change 081). A click on a row selects it, a double click
  runs `ret`; the wheel scrolls the list (the selection kept in view)
  or, over the preview, the preview, by `scroll-lines`; a click outside
  the box closes the picker (`Editor::click_picker`, `scroll_picker`,
  `scroll_picker_preview`). Off with `mouse = false`.
- **Keys.** While a picker is open every key goes to it and the keymap
  is not used:

| Keys | Does |
|---|---|
| printable text (no `C-` / `A-`) | Insert into the query; `insert_text` (input method) too |
| `backspace` `del`, `left` `right`, `home` / `C-a`, `end` / `C-e`, `C-u`, `C-w` | Edit the query as in the [prompt](#prompt); `backspace` on an empty query does nothing, at the start of a prefixed picker's query switches back to files |
| `down` / `C-n`, `up` / `C-p` | Next / previous row, wrapping |
| `tab` / `S-tab` | **Breaking** (change 081): mark and move down / up; move only in kinds without marks |
| `A-a` | Mark every row shown, or unmark them all |
| `A-p` | Preview on / off for the run |
| `A-h` `A-l`, `A-H` `A-L` | Outline and git status: fold / unfold the selected row, fold / unfold all |
| `A-j` `A-k` | Git status only: next / previous group, wrapping, onto its header (with a query its first match) at the top of the list (change [201](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/201-git-status-groups.md)) |
| `A-J` `A-K` | Git status, commit files, grep and Locations: next / previous file, wrapping. In the trees the next / previous file row, skipping group headers, folders and context rows, kept in view as `down`; in grep and Locations the first row of the next run of rows of one file, or of the run before the selected row's, at the top of the list as far as it allows (`KeyResult::File`: the editor tells rows' files apart, an open document by its path) (change [234](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/234-picker-next-file.md)) |
| `A-r` `A-c` `A-w`, `A-f` | Grep only: regex, case sensitive, whole word on / off; freeze / search again |
| `S-up` `S-down`, `S-pageup` `S-pagedown` | Scroll the preview by a line, by its height |
| `C-up` / `C-down` | Older / newer query of the kind's history |
| `pagedown` / `pageup` | By the rows shown, stopping at the last / first row |
| `ret`, `C-v` / `C-s`, `A-d`, `A-w` | The kind's actions (above) |
| `ret` on one row | Close and open the selected row: a path through `open_path` (shows the document open at it, else `Request::Open`), a document through `show_document` (`buffer closed` when it is gone), a command as under Commands, a spot by pushing a jump and going there ([jumps and marks](#jumps-and-marks)), a project as under Projects; nothing without a row |
| `C-v` / `C-s` | As `ret`, into a new view right of / below the focused one (`Place::Split`): a path queued or shown, a document shown at once, a spot gone to in the new view (pushing there); nothing on a command or project row or without a row (change [039](../plans/glyph/039-splits.md)) |
| `esc` / `C-c` | Close |

Control keys are also tried through the key's `fallback`. The scroll
offset keeps the selected row among the rows shown, set from
`Editor::set_picker_room` (the layout's room, remembered for the next
picker).

## Explorer

Change [073](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/073-file-explorer.md), module
`querion_editor::explorer`. `Editor::explorer()` is
`Option<&Explorer>`: one directory's entries drawn in the picker's box
([ui.md](ui.md#picker)). It is a third overlay beside prompt and
picker; at most one of the three is open (opening one closes the
others), the recovery offer waits for it, and over the start dashboard
it takes keys first. It reuses the picker's `Items`, cells,
`picker::rank`, `LineInput`, the file walk and the preview, without
being a picker kind.

- `file_explorer_in_current_buffer_directory` opens the focused document's directory with its row
  on the document (the working directory for a document without a
  path); `file_explorer` opens where the explorer was left last
  under the project root, else the root. Normal and select mode; in
  insert mode nothing. No default key; `:file_explorer_in_current_buffer_directory` and the palette
  run them.
- Rows: `Request::ListDir` answers with `DirEntry`s (name, kind, a
  symlink's target), directories first, each group in natural order
  (`natural_cmp`: digit runs as numbers, `a2` before `a10`, case
  folded). Cells `EXPLORER_COLUMNS`: the entry's icon cell
  (`CellStyle::File(FileIcon::for_name(name, is_dir))`, change 160:
  folder or file type icon with icons, `▸` on a directory and nothing
  on a file without; the deep search's rows too), the name (directories in `explorer-dir`), `→
  target` dimmed for a symlink, the git state, `●` open or `●+`
  modified, `E<n>` `W<n>` diagnostics. On a directory the marks are
  rolled up from the open documents below it, computed once per
  listing.
- Git state (change [113](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/113-explorer-git-status.md),
  `explorer_git.rs`): `Request::ExplorerGitStatus { explorer,
  generation, dir }` reads `git status` of the repository holding the
  directory; `Editor::explorer_git_status` takes the answer (the
  repository and its status, `None` outside one or when the read
  failed) unless the explorer closed or a newer read was asked, and
  fills the rows' git cells in place, selection, scroll and filter
  kept. Rows are listed at once without marks. `GitMarks` holds a
  `GitMark` per path: a file's own (conflicted → `Conflict`,
  untracked → `Untracked`, a `D` on either side → `Deleted`, index `A`
  → `Added`, `R` or `C` → `Renamed`, else `Changed`), a directory the
  strongest of the files under it (conflict > deleted > changed =
  renamed > added > untracked, a rename counting as a change), deleted
  files included. The name takes the state's style (`Changed`,
  `Added`, `Dim`, `Deleted`). Read again on opening, on a move to a
  directory outside the repository shown (or with none shown; the old
  marks dropped), after an explorer file operation, after a save in
  the repository, on focus gained and on a change in its git dir
  (`refresh_explorer_git`; [git.md](git.md#watcher)). No repository, a
  missing `git` or a failed read show no marks and no message. Out of
  scope: rows for deleted files, nested repositories and submodules,
  an ignored mark, staged versus unstaged.
- Listings are tagged with a generation; an older one is dropped. A
  listing asked again (`refresh_explorer`: window focus, a save into
  the directory, `.`) keeps the rows until its first answer, then the
  selection goes back to its path when still listed.
- `/` starts the filter: keys edit the `LineInput` as the picker's,
  ranked by `picker::rank` with path bonuses (`PickerKind::Files`
  rooted at the directory); `ret` keeps the filter and gives the keys
  back to the rows, `esc` clears it, `backspace` on an empty filter
  too. `tab` toggles the deep search: `Request::ListFiles` rooted at
  the directory under the explorer's own id, its labels relative to
  it; `h` leaves it.
- The preview is the picker's (`preview_on`, `picker-preview`, `v` or
  `A-p`): a file as `Preview::File` / `Preview::Document`, a
  directory as `Preview::Dir`, listed by `Request::PreviewDir` into the
  same cache as `PreviewFile::Listing` (names, `/` after a directory's,
  at most 1000).
- Per run (`ExplorerState`): hidden entries on or off, per project
  root the directory left last and its row, and the entries taken for
  a paste.
- File operations (change [074](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/074-file-operations.md),
  [files.md](files.md#file-operations)): `a` adds an empty row under
  the selection (`+` dimmed) and `r` / `R` make the selected name
  editable in its row (`ExplorerMode::Edit`, a `LineInput` with the
  filter's line keys), the caret before the extension (the last `.`
  not at the start) or at the end. While typing the name is checked
  (`file_ops::check_name`: not empty, no `.` / `..` / NUL, at most 255
  bytes a component) and against the listed entries (`<name> already
  exists`, `<name> is not a directory`); a bad name draws the row in
  `explorer-error`, says why in the status bar and `ret` is refused. A
  name ending in `/` makes a directory, a `/` inside goes into
  subdirectories, missing ones made; a rename with a `/` is a move.
  `esc` puts the row back.
- `space` marks the selected row and steps, `A-a` marks every row
  shown or none (marks are paths, kept through filters and listings;
  `●` in the two mark cells, `<n> marked ·` before the count). `y` /
  `x` take the marked rows, else the selected one, to copy / to move
  (`<n> to copy ·` / `<n> to move ·` in the path bar); `p` pastes them
  into the directory shown, in order. A taken name in use there gets
  the next free `<stem> (<n>)<ext>` (`copied 3, lib.rs as lib (1).rs`);
  with one taken entry the row edit opens on that name first. Marks
  and taken entries are cleared by the paste.
- `d` asks in the hint row (shown even with `picker-hints = false`):
  `trash 2 items: editor.rs, keymap.rs?  y / n` (three names, then
  `and <n> more`; `<name> has unsaved changes` for a modified open
  document below them); `y` trashes, any other key keeps them
  (`nothing deleted`). `a`, `r` and `p` wait for the deep search to be
  left.
- `:explorer-move <path>` and `:explorer-copy <path>` move or
  copy the focused document's file, into a directory that exists
  keeping its name (also for a path ending in `/`), missing parents
  made; a copy takes the file as saved (`saving first is needed to
  copy the changes`). `:explorer-delete` asks the same question in
  the minibuffer (`PromptKind::FileQuestion`), the document staying
  open as deleted. `:explorer-new <path>` makes an empty file and
  opens it, or a directory for a path ending in `/`. Paths resolve
  against the working directory, `~/` under home; a document without
  a path says `no file name`. From the palette move and copy open the
  `:` line holding the document's path relative to the working
  directory.

| Keys (fixed while open) | Does |
|---|---|
| `j` `down` `C-n`, `k` `up` `C-p` | Next / previous row, no wrap |
| `g g` `home`, `G` `end` | First / last row |
| `C-d` / `C-u`, `pagedown` / `pageup` | Half page / page down, up |
| `l` `right` `ret` | Enter a directory; open a file and close |
| `C-v` / `C-s` | Open a file in a new view right of / below the focused one |
| `h` `left` `backspace` | Up to the parent with the row on the directory left; out of the deep search; nothing at `/` |
| `/` | Filter |
| `tab` | Deep search on / off |
| `v` `A-p` | Preview on / off |
| `S-up` `S-down`, `S-pageup` `S-pagedown` | Scroll the preview |
| `.` | Hidden and ignored entries on / off |
| `~` / `-` / `_` | Home / the focused document's directory / the project root |
| `?` | The key list in the rows until the next key |
| `a` | New entry under the selection; a name ending in `/` makes a directory |
| `r` / `R` | Rename, the caret before the extension / at the end |
| `space`, `A-a` | Mark the row and step; mark every row shown, or none |
| `y` / `x` | Take the marked rows, else the row, to copy / to move |
| `p` | Paste what was taken into this directory |
| `d` | Trash the marked rows, else the row, after a question |
| `q` `esc` `C-c` | Close; `esc` first leaves a row edit, then clears a filter, then the taken entries and marks |

Mouse as the picker's: a click selects, a double click is `ret`, the
wheel scrolls the list or the preview, a click outside closes.

## Git log

Change [059](../plans/glyph/059-git-log-view.md), module
`querion_editor::git_log` and the binary's
`git_log.rs`. The log is a **generated document**: `Document::generated`
holds its name (`git log`, `git log: <ref>` while filtered), which
`Document::name`, the tab bar and the status line show; it has no
path, is `ReadOnly::Generated` (edits, undo and `:write` refuse with
`the file is read-only: generated`), keeps no undo history (each
batch resets `History` and marks the text saved, so it is never
modified), is not written to sessions (views on documents without a
path are dropped) or recovery (only modified, writable documents
are), stays a tab when no view shows it, and closes like any document;
closing it stops its load (`Request::GitLogStop`). Motions, `/`
search, selections, mouse, scrolling and splits work unchanged.

- **Text.** One line per commit, line `n` row `n`, no final line
  break: `<refs> <subject>` (refs by short name, `HEAD`'s branch
  first as `git log` prints them), then two spaces and the author cut
  to 20 chars, the date (`5 min`, `3 h`, `2 d` up to 30 days, then the
  UTC date `2026-10-02`) and the short hash. Refs and subject are
  padded, and cut with `…`, so the right columns end at the widest
  view's width on the log; below 24 chars for them lines are not
  padded. `fit_git_log` pads the whole text again when that width
  changes (from `set_view_size`), cursors keeping line and column.
  Dates are relative to the load's time and age until the next load.
  `LineInfo` keeps each line's ref ranges and where the author column
  starts, for the badges and the dim right columns.
- **Loading.** `git_log` shows the log if open, else asks
  `Request::GitLogLoad` with `LogStart::Discover` (the focused
  document's path, else the working directory) and a `SharedGraph`
  (the load's `querion_git::Graph` behind a mutex: the job pushes into
  it, the editor asks it for ancestries). Batches come through
  `git_log_batch(load, LogBatch)`; one of an older load is dropped.
  The first batch of the first load opens the document in the focused
  view; the first batch of a reload replaces the text, each view
  keeping the commit it was on, else going to the first row; the
  commit the log was left on without a view is kept too.
  `take_requests` asks `Request::GitLogMore` once (until the batch
  comes) when a view on the log has its primary cursor or its bottom
  within `LOG_AHEAD` (1 000) rows of the end, or a jump waits.
  `git_log_failed` shows the job's message (`not a git repository`,
  `git not found`, `git log failed: <first stderr line>`); a log not
  shown yet is dropped.
- **Highlight.** `git_log_highlight(view)`: `Graph::ancestors` of the
  primary cursor's row, cached per row and row count.
- **Refresh.** `git_log_refresh`, focus gained and a change the
  git-dir watcher reports for the log's repository call
  `refresh_git_log`: `Request::GitLogRefs` with `RefsFor::Refresh`;
  when the refs or `HEAD` differ from the load's (`RefsState`), the log
  loads again with its ref and order.
- **Ref picker.** `git_log_branches` (`RefsFor::Picker { filter:
  false }`) and `git_log_filter` (`filter: true`) open the log if
  needed, read the refs and open `PickerKind::Refs { filter }`: cells
  `*` on the current branch (`Mark`), the kind (`branch`, `remote`,
  `tag`, `Dim`), the name (matched, cut left) and `↑a ↓b` against the
  upstream (`Dim`); the current branch first, then newest first; the
  filter picker starts with `all refs` (`Target::AllRefs`). Only `ret`
  acts (no marks, so `tab` moves; no preview); queries are kept as
  `refs`; a resume lists the refs again. Jump: the cursor goes to the
  ref's commit (`Target::Ref`, an annotated tag peeled), a jump pushed;
  while it is not loaded, batches are asked for until it comes,
  the loader says `loading history` ([ui.md](ui.md#loader)), `Esc`
  stops it (`stopped loading`), and a log ending without it says
  `<ref> is not in the log`. Filter: loads again over that ref, or over
  every ref.
- **Details.** `git_log_details` asks `Request::GitLogShow` for the
  commit under the cursor; the answer opens the hover popup at the
  row's subject when the cursor is still on that commit: full hash,
  parents, author with mail, local date, message, then up to 50 changed
  files `+a −d path` and `and N more`. It closes as hover does.
- **Copy and order.** `git_log_copy_hash` copies the full hash of
  the commit under each selection's cursor, one per line, to `+`
  (`copied <hash7>`, `copied N hashes`); `git_log_order` switches
  between topological and date order and loads again.
- **Switch** (change [199](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/199-git-log-switch.md)):
  `git_log_switch` switches to the refs of the commit under the
  primary cursor ([git.md](git.md#branches)), its `Head` refs and
  remote `HEAD`s left out.
- **Files** (change [200](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/200-git-log-commit-files.md)):
  `git_log_files` opens a picker of the files the commit under the
  primary cursor changed against its first parent; `ret` opens one as
  a generated read-only document `<path> @ <hash7>`, as it was in that
  commit, its changes marked against the parent
  ([git.md](git.md#commit-files)).
- **Reword** (change [198](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/198-git-log-reword.md)):
  `git_log_reword` opens the message of the commit under the primary
  cursor; saving it rewrites the commit and those after it
  ([git.md](git.md#reword)). Cursors on rewritten commits, and where
  the log was left without a view, go to the new ones, whether the log
  was loaded again before or after the outcome came.
- **Keys** (change [114](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/114-keymap-redesign.md)):
  the `[git-log]` layer ([keymap](#keymap)) binds `ret` details, `y`
  copy hash, `r` refresh, `p` / `P` ref picker to go to / to filter,
  `o` order, `c` switch (change 199), `d` files (change 200), `R`
  reword (change 198); keys that only edit text otherwise, which the read-only log refuses anyway
  ([keymap.md](../keymap.md#git-log-git-log)).
- Commands outside an open log say `the git log is not open`; details,
  copying, switching, files and rewording outside its view `not in the
  git log`.

A result grid (change [184](../plans/glyph/184-result-grid.md),
[database.md](database.md#result-grid)) is a generated document of the
same kind: one line per row, no soft wrap, pages appended as the log
appends batches, its own key layer `[database-grid]` looked up as
`[git-log]` (`KeyLayer::Grid`), and a width change laying the text out
again with each cursor kept on its cell.

## Search

Change [031](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/031-search-and-replace.md);
`querion_editor::search` over `querion_core::search`
([core.md](core.md#search)). Patterns are Rust regex syntax,
multi-line with `^` / `$` at every break (`\n`, `\r\n`, lone `\r`),
Unicode on, case-insensitive unless a literal in the pattern is an
uppercase letter (`(?-i)` forces case). Matches are never empty and are
widened to grapheme boundaries; a match of one grapheme becomes the
cursor of the mode there, so a lone line break selects as a block does.
The last accepted pattern is the `/` register; the compiled pattern is
cached for the next use.

- **Prompts.** `/` (`search`, label `search: `), `?` (`rsearch`), `s`
  (`select_regex`, `select: `), `S` (`split_selection`), `K`
  (`keep_selections`), `A-K` (`remove_selections`) open a pattern
  prompt (normal and select mode; nothing in insert mode). While
  typing, the focused view previews what the pattern does to the
  selection the prompt found, scrolling to it; an invalid pattern
  leaves the preview as it was, no match shows the selection the
  prompt found. Only documents with whole-file features preview.
  `ret` puts the selection back, then runs the pattern (an empty line
  takes `/`, `register / is empty` without one; an invalid one is
  `invalid regex: <parser message>` with the selection kept), and
  stores it in `/` and the pattern history; `esc` / `C-c` /
  `backspace` on an empty line put the selection and top line back.
- **Searching.** `/` selects the first match starting at or after the
  primary range's end, `?` the last one ending at or before its start
  (forward iteration's matches, found in windows starting at line
  starts that double backwards from 64 KiB); both wrap once around the
  text with the message `search wrapped around`. No match: `no match
  for <pattern>` (breaks escaped, cut to 60 chars), selection kept.
  `n` / `N` repeat `/` forward / backward from the primary range,
  `count` times. In normal mode the match becomes the only range; in
  select mode it is added as the new primary range (Helix
  `extend_search_next`).
- **Search labels.** Change
  [130](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/130-search-labels.md), after flash.nvim's
  search mode; `search-labels` in `config.toml`, off by default
  ([config.md](config.md)). While `/` or `?` has a valid, non-empty
  pattern, each match of it starting in the focused view's visible rows
  gets a label one cell after it, with the [label jump](#label-jump)
  colors and characters, nearest to the cursor the prompt found first
  (rows, then columns). The match the preview shows gets none, as `ret`
  picks it; with more matches than labels the farther ones get none
  (no groups: `space` and `backspace` are pattern keys). A label is
  never a character right after a visible match, in both cases while
  the pattern ignores case, so typing such a character goes on with the
  pattern. Typing a label accepts the search as `ret` does but at that
  match: the only range, or in select mode one more, the primary; the
  pattern goes to `/` and the history, the place before joins the jump
  list, and `n` / `N` go on from the match. For a regex the character
  after a match does not always decide what the user types next (`fo.`,
  alternation), so a label can take a character meant for the pattern:
  `C-o` goes back, `backspace` does not undo an accepted search. `s`,
  `S`, `K` and `A-K` work on every match and get no labels; nor do
  documents without whole-file features.
- **`*` / `A-*`.** The texts of the ranges, regex-escaped, each once,
  joined with `|` into `/`, message `register / set to <pattern>`; `*`
  adds `\b` on a side where the text starts / ends a word (word class
  of the [word motions](#built-in-commands)), so `*` on `foo` does not
  stop in `foobar`. The selection stays.
- **Regex selections.** Inside each range (the text around it counts
  for `^`, `$`, `\b`): `s` makes each range its matches, `S` the
  non-empty parts between them (a range without a match stays), `K` /
  `A-K` keep / drop the ranges with a match. The primary is the first
  range made from the old primary range (or the next one that made
  any). No range left: the selection stays, `no match for <pattern>`.
  The pattern goes to `/`. With `c` afterwards this replaces as Helix
  does: `% s foo ret c bar esc`.
- **Replace.** `:replace` / `:s` `<d><regex><d><replacement>[<d>]`
  with any punctuation delimiter (`\<d>` is a literal one, an empty
  regex takes `/`): every match inside every range, not widened,
  replaced in one transaction (one undo step), `$1`, `${name}` and
  `$$` filled in from the groups (unknown groups are empty); each range
  then covers its replaced text, ends snapped to grapheme boundaries.
  Message `replaced <n>` or `no match for <pattern>`; a wrong shape is
  `replace takes /pattern/replacement/, with any delimiter in place of
  /`; read-only documents refuse it. `% :s/a/b/` is the whole file.
- **Scan bound.** Searches, previews, regex selections and replace run
  on the UI thread and scan at most `Editor::scan_limit()` bytes
  (`WHOLE_FILE_LIMIT` unless set): a search finds nothing past it, a
  regex selection or replace over more selected text is `selection too
  large to search`.
- **Hits.** Every match of `/` in the focused document, found on a
  worker ([concurrency.md](concurrency.md)) and drawn by the pane
  ([ui.md](ui.md#components)). `Editor::search_hits()` gives `Hits`
  (document, version, sorted `Arc<[Range]>`, `capped` past `HIT_CAP` =
  100 000, `provisional`) for the focused document at its version.
  After any input that leaves them stale (new pattern, edit, focus or
  shown document change) `take_requests` adds one `Request::FindAll {
  document, version, generation, pattern, text }`;
  `Editor::search_result(document, version, generation, ranges,
  capped)` takes the answer to the last one asked unless the document
  moved on. An edit maps the shown hits through its change at once,
  dropping those it deleted from or inserted into, and marks them
  provisional until the answer. Documents without whole-file features
  get none. `esc` in normal mode hides them until the next `/`, `?`,
  `n`, `N`, `*`, `s`, `S`, `K` or `A-K`.

## Keymap

`querion_editor::Keymap` (change
[010](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/010-config-and-keymap.md)): per mode a
`BTreeMap<KeySequence, &'static str>`, the name taken from the
registry entry. `Keymap::resolve(defaults, user, &Registry)` merges a
user `keymap.toml` over the built-in one and checks every mode and
command name, reporting unknown ones with file and line
([config.md](config.md#keymaptoml)). `Keymap::lookup(mode, &[Key])`
gives `Command(name)`, `Prefix` (the keys start a longer binding,
found as the next key in the map) or `None` (also for no keys and for
keys past any binding). Since change
[016](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/016-keyboard-input.md) the resolve also rejects
a normal-mode binding whose first key is an unmodified digit
(`keymap.toml:3: 5 is the count prefix in normal mode`); digits later
in a sequence stay bindable. Since change 023 it also rejects a
normal-mode binding starting with `"` and an insert-mode one starting
with `C-r` (`" is the register prefix in normal mode`).

**Select-mode map** (change
[027](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/027-multiple-selections-and-select-mode.md)).
The resolved select map is the resolved normal map (built-in and user
bindings) with the `[select]` tables of the built-in keymap, then of
the user file, over it per sequence: an entry replaces the binding of
its sequence and the `[select]` entries of a lower layer it overlaps,
`""` removes an inherited sequence. So a user's normal binding works in
select mode unless `[select]` overrides it. The digit, `"` and command
checks apply to `[select]` entries as in normal mode
(`5 is the count prefix in select mode`); one that overlaps an
inherited normal binding is an error on the `[select]` line
(`g and g h from built-in keymap overlap in select: …`), reported once,
except that a built-in `[select]` entry gives way to a user's normal
binding it overlaps (user `"v x"` keeps `v` a prefix in both modes).
`Keymap::len` counts all three maps.

**Panel keys** (change [080](../plans/glyph/080-panels.md)). A
`[panel]` table binds the keys of a focused panel: no count or
register prefix, nothing typed. Every registry entry has a `Scope`:
`Global` (pickers, the palette, the dock and panel commands, `C-w`
moves, the `:` line, saving) or `Text` (editing, motions, everything
acting on the text). The resolved panel map is the `[panel]` bindings
with the normal-mode bindings of global commands that overlap none of
them, so `space f` and `C-w` work in a panel and `d` runs nothing
there. A `[panel]` binding to a text command is an error
(`keymap.toml:4: delete_selection edits text and cannot run in a
panel`). A text command run by name from a panel (the palette) returns
focus to the view first. `Keymap::lookup_panel` and `panel_bindings`
read it; `Keymap::len` does not count it.

**Git log keys** (change
[114](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/114-keymap-redesign.md)). A `[git-log]` table
binds keys of the git log: while the focused view shows the log
document in normal or select mode, `Pending::feed` looks the pending
keys up in it first (`Keymap::lookup_git_log`) and, when it has
neither a command nor a longer sequence for them, in the mode's map.
So a `[git-log]` key hides a longer mode binding starting with it
there, as `[panel]` does; keys it leaves free (`j`, `space f`) keep
working. Any registered command may be bound; the digit and `"`
checks apply (`5 is the count prefix in the git log`). The count and
register prefixes work as in the mode. `git_log_bindings` reads it;
the palette lists its keys after a command's mode keys, marked
`(git log)`; `Keymap::len` does not count it.

**Key dispatch** (`querion_editor::input`, change 016). The `Editor`
holds the `Keymap` (`set_keymap`) and the pending input, a count, a
register and keys (`Editor::pending`, shown by the status bar as
`3 "a g`).
`Editor::key(&KeyPress { key, fallback, text }, now)`:

- Normal and select mode, no keys pending: an unmodified digit starts or extends
  the count; `0` only extends it. The count saturates at `MAX_COUNT`
  (100 000), since commands loop `count` times on the UI thread.
- Normal and select mode, no keys pending: `"` waits for a register name, the
  next key's character (or its fallback's); it sets the register for
  the next command, before or after a count (`3"ay`, `"a3y`). An
  unknown name is `no register named <c>`, a key without a character
  (`esc`) drops the pending input. Insert mode: `C-r` then a name runs
  `insert_register` with it.
- Otherwise the key joins the pending keys and is looked up: `Command`
  runs it with the count and register and clears the pending input,
  `Prefix` waits for the next key.
- Unbound, in insert mode, as the first key, without `C-` or `A-`: its
  printable text goes to `insert_text`.
- Otherwise the `fallback` (the key at the same place on a US layout,
  for non-Latin layouts, [config.md](config.md#key-notation)) replaces
  the key and is looked up the same way; if that is unbound too, the
  key and the pending input are dropped, so `g esc` cancels without
  running `esc`.
- A command waiting for a character (change
  [028](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/028-motions.md)): a command run without
  `Context::char_arg()` may call `Context::wait_for_char()`; the
  pending input then holds the command with its count and register,
  shown as the keys that ran it (`2 "a f`, or the command's name when
  run from the `:` line). The next key gives the character: `ret` is
  `\n`, `tab` `\t`, else the first character of its text (digits and
  `"` included); the command runs again with it as
  `Invocation::char`. `esc`, a key with `C-` or `A-` and a key without
  printable text cancel the wait and are not run. Commands keep no
  state: the wait is input's, like the `"` prefix.
- A command waiting for a second character (change
  [041](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/041-surround.md)): run with a `char_arg` and
  without `Context::second_char_arg()`, it may call
  `Context::wait_for_second_char()`; the pending input keeps the first
  character too and shows it after the keys (`m r (`, `2 "a m r (`,
  `surround_replace (` from the `:` line). The next key gives the
  second as the first wait does, and the command runs again with both
  (`Invocation::char`, `Invocation::second_char`); the same keys
  cancel it.
- A mode change, a focus change or `set_keymap` clears the pending
  input.

There is no pending-sequence timeout: the keymap forbids a binding
that is a prefix of another, so a timeout would disambiguate nothing
(Helix has none either). Pending keys wait, shown in the status bar,
until the next key completes or cancels them.

Built-in bindings: `crates/querion-config/src/default_keymap.toml`,
listed with the fixed keys of pickers, the explorer, popups and
prompts in [keymap.md](../keymap.md) (change
[114](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/114-keymap-redesign.md)). Tests check that the
built-in tables resolve against `Editor::with_builtin_commands()`,
that every built-in command but `insert_register` (read by input) has
a key in one of them, and that `docs/keymap.md` lists exactly their
bindings (registry commands also run from the `:` line by name).

Motion keys follow Helix; `f` and `t` search past the line end, as in
Helix, not within the line as in Vim. Line start and end follow Helix (`g h`, `g l`, `home`, `end`), not Vim
`0` / `$`: `0` would collide with the count prefix. Redo is `U`, leaving
`C-r` for registers (change 023). An insert-mode arrow between typed text
splits the undo step, as any command does.

## Discoverability

The command palette (`space ?`, change
[038](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/038-command-palette.md), [pickers](#pickers))
lists every registry command with its current bindings and doc, and
every `:` command with its aliases, so the keymap can be found from
inside the editor. No space-prefixed keybinding help menu: skipped
from step S24 of the [implementation plan](../implementation-plan.md).
