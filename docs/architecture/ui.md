# UI (`querion-ui`)

All UI is drawn by Querion; no native widgets. Source: custom-drawn
research, "Custom-Drawing UI Component Architecture".

## Compositor

- A stack of layers; higher layers draw on top (the tab bar, the panes
  with their status lines, the three docks, the dashboard over the
  panes, then the minibuffer, then popups and pickers).
- Each frame (`Compositor::frame`, since change 015): layout, then
  every component pushes the text lines it shows, all of them are
  shaped in one `TextSystem::shape_visible` call (a run names lines of
  the last call, [render.md](render.md#text)), then each component
  renders into its own `Layer` of the `Scene`, in stack order.
- Layout: a component's `size` is `Fill`, `Height(h)`, `Top(h)` or
  `Overlay`. Fixed heights dock at the bottom, the later in the stack
  the lower; `Top` heights (change
  [046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md), the tab bar)
  dock at the top of what is left, the earlier the higher;
  `Fill` takes the rest between; `Overlay` (change
  [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md)) gets that same fill area
  without taking space from it and places its own box inside, drawing
  nothing when it has nothing to show. Since change
  [039](../plans/glyph/039-splits.md) the fill goes to `Panes`, which
  lays out the editor's [layout tree](editing-model.md#splits) inside
  it ([panes](#panes)).
- Docks (change [080](../plans/glyph/080-panels.md)): `Side(side, w)`
  is a column at the left or right edge over the height the `Height`
  ones leave (the earlier the further out), `Inner(h)` a height docked
  at the bottom of the middle column between them (the later the
  lower), and `Overlay` became `Overlay(Over)`: `Over::Panes` (the
  fill: the dashboard) or `Over::Workspace` (everything above the
  minibuffer: the picker and the popups, so they do not move when a
  dock opens). Order: `Height` at the bottom over the full width,
  then `Side`, then `Top` and `Inner` in the middle column, then
  `Fill`. The tab bar names documents, so it sits over the middle
  column only. With no dock open every area is as before.
- Dock sizes: `Compositor::dock_sizes` gives each dock's list rows and
  columns as drawn (0 rows when not drawn), passed to
  `Editor::set_dock_size` before the viewports, so the editor stays in
  cells. A side dock is `size × cell_width` plus 2 px of its 1 px
  border, the bottom dock `(size + 1) × (line height + 4 px)` (the
  rows and the header) plus 2 px of border (change
  [159](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/159-panel-frame.md)). On a window too small the panes keep
  20 columns and 3 rows with their status line: the bottom dock
  shrinks to its minimum first, then the right, then the left, then
  they are not drawn in that order; the editor's sizes stay, so the
  docks come back when the window grows.
- Viewport size: `Compositor::viewports(editor, …)` gives every view a
  component shows with its whole lines and text columns (`Viewport {
  view, rows, columns }`, columns since change 039); the binary passes
  them to `Editor::set_view_size` before building the frame, so
  `querion-ui` stays read-only. A frame is `Compositor::shape` (layout,
  lines, one shaping pass), `follows` (what `Panes` drew of each view:
  the cursor block's x span, the text width, the widest drawn row, from
  the frame's own shaped lines) passed to `Editor::follow_x`, then
  `render`; following moves only `left`, which no line depends on, so
  nothing is shaped twice (change
  [124](../plans/glyph/124-horizontal-scroll.md)). `frame` is
  `shape` then `render`, for callers that do not follow. In the same
  way `Compositor::picker_rows` gives the rows the picker box has room
  for, passed to `Editor::set_picker_room` (changes 037,
  [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md)).
- Input: keyboard goes to the focused component (normally the editor
  pane); pointer events are hit-tested top layer first against the
  last drawn frame ([hit testing](#hit-testing), change
  [049](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/049-mouse.md)).
- Components return actions (`SwitchView`, `Open(path)`, …) to the
  editor instead of changing editor state themselves.

## Component trait

`size` (intrinsic size for layout, given the editor since change 046
so the tab bar can depend on the tab count), `viewports` (the views shown and
their lines and columns, given the editor since change 039), `lines`
(text to shape), `render` (quads and text runs into
one `Layer`, with the lines shaped), all taking a `Frame` (window
size, line height, cell width, cursor visibility, theme, and since
change 046 the drawing `Options { line_numbers, tab_bar }`, with
`picker_hints` since change 081 and `icons` since change 075, the binary
fills from `config.toml` through `Compositor::set_options`;
`querion-ui` has its own `LineNumbers` and `TabBarMode` since it does
not depend on `querion-config`). `render`
is split from `lines` because x positions exist only after the shared
shaping pass. `caret` (default `None`) gives the focused view's
primary cursor rectangle after `render`; `Compositor::caret()` keeps
the last frame's for the input method's cursor area. Since change 049 `hit`, `text_at`, `text_area` and `scrollbar_top`
(default `None`) answer [pointer questions](#hit-testing) about the
last frame; since change 140 `hover(hit)` (default `false`) hands each
component what the pointer is over, true when its next frame changes
(`Compositor::hover`). Since change [050](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/050-lsp-popups.md)
`popup_size` gives the columns and rows a popup may take
(`Compositor::popup_size`, passed to `Editor::set_popup_size`, as the
picker rows are), and `place(editor, text, view, pos)` the rectangle
the char `pos` was drawn at in this frame (`Panes`, from the same
record hit testing uses; `None` out of view). Before each component
renders, the compositor asks the components before it to place the
popups' anchors (the hover anchor, the completed word's start, the
primary cursor) and hands them in `Frame::places`. Since change
[053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md) `Frame::logo` is the
dashboard's logo image, if the renderer holds it. There is no
`handle_event` yet: the binary sends keys to `Editor::key`
([editing-model.md](editing-model.md#keymap)). The minibuffer's input
text, cursor and history live in `querion-editor` too
(`Editor::prompt()`, [editing-model.md](editing-model.md#prompt),
change [022](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/022-minibuffer-and-commands.md)), so
keys → line → requests are tested without a window; `Minibuffer` only
draws it. Components keep only UI state (hover); document and view
state, scroll position and prompt input included, comes from
`querion-editor`, which `querion-ui` reads but does not change. `EditorPane` draws the scroll position its
`View` holds.

`EditorPane` (since change 015): text from the view's top line, 4 px
top padding (the 8 px left padding went with change 046, the gutter
is left of the text), clipped to the text area; current-line highlight
on the primary cursor's line; the search hits of the view's document
in the visible lines (`Hits::overlapping`, a binary search on the
sorted ranges) as `search-hit` quads under the selections, one-grapheme
hits included (change
[031](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/031-search-and-replace.md)); ranges longer than
one grapheme as selection quads under the text, line by line, a selected line break
as one cell at the line end; normal-mode block cursor under the text
(the grapheme cluster's width, one `cell_width` on a line break or the
end cursor), insert-mode 2 px bar over the text; primary and other
cursors in two colors; no cursor while the blink hides it. Cursor
places come from `querion_editor::cursor_position`, x from `Carets`.
Selections and cursors are drawn only for the ranges that reach the
visible lines, found by binary search on the sorted ranges (change
[097](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/097-frame-hot-paths.md)), so thousands of
cursors off screen cost nothing per frame. Since change 124 the text
origin is shifted by `−View::left()` for everything drawn against the
text: line and virtual rows, selections, search hits, diagnostics,
cursors and the input method's
caret area; current-line, virtual-row and side backgrounds stay full
width and the gutter does not move. Text stays clipped to its area.
Since change 039 a pane has a `focused` flag; an unfocused pane draws
text, highlights, hits, diagnostics and selections, but no current
line, and every cursor as a block in `secondary-cursor` that does not
blink, whatever the mode. `caret` comes from the focused pane only.
Text columns (`EditorPane::columns`) are whole cells of the text
area: the pane right of its gutter (the scrollbar lies over the text
and takes no column).

Diagnostics (change [034](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/034-lsp-foundation.md)):
each diagnostic in the visible lines draws a dashed 2 px line at the
bottom of the line box under its text in the severity color, line by
line; an empty one, or one covering only a line break, underlines one
cell. Since change
[170](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/170-dashed-diagnostic-underline.md) the line is
one dash per cell column of the text grid (from the row's x zero, not
the range start), three quarters of a cell wide with an eighth free on
each side (`Rows::underline`).
Their signs are the gutter's ([gutter](#gutter)).

Inline diagnostics (change [136](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/136-inline-diagnostics.md)):
the rows under a line are virtual rows of the editor
([editing-model.md](editing-model.md#editor-state)), drawn as any. After
a line's text, on its last drawn row, `EditorPane` draws
`Editor::end_of_line_diagnostics`: the severity's icon (`●` with
`icons = false`), a space, the message's first line and ` (+N)` for N
more, two cells after the text in the severity color at 70 % alpha.
Each is one more line in `Lines` after the rows, shaped and cached as
the others, with one `…` line before them; the pane cuts a text wider
than the room to the text area's right edge at a caret and draws the
`…` there, and leaves it out with fewer than 8 cells of room. It
shifts with `left`, as the text does, and unfocused panes draw it too.

`StatusBar` (since change 015; one per view since change 039,
`StatusBar::new(view)`, `texts(editor, view, icons)`): left the mode (`NOR` / `SEL` /
`INS`, `SEL` since change 027), then two spaces and the
file name (`[scratch]` without a path; Glyph's project name stood
before it, change
[218](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/218-project-name-in-status-bar.md),
until change [005](../plans/changes/005-no-projects.md)), the modified mark when the
document is modified and the read-only mark when it is read-only
(change 021), each after a space: with `icons` (change
[075](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/075-nerd-font-icons.md)) `cod-circle_filled`
and `cod-lock` ([icons](#icons)), with `icons = false` `[+]` and
`[RO]`; right the
error and warning counts when there are any (`E2 W1`, a zero left
out, change 034), then the pending count and keys
when there are any (`2`, `g`, `3 g`, since change 016; a command
waiting for a character shows the keys that ran it, `f`, since change
028), then with search hits the hit count (change 031: `3/12` when the
primary range is the third hit, `12` otherwise, `100000+` when capped,
`…` while the hits are provisional), then with
more than one range the primary's place and the range count (`2/5`,
1-based, since change 027), then `line:column` of the primary cursor (1-based, column in graphemes),
the name of the document's language in `languages.toml` when it has
one (`sql`, change 046, from `Document::language()`), the encoding
(`UTF-8` / `UTF-8 BOM`, change 021) and `LF` / `CRLF`,
for the focused view. Since change 022 the message is in the
minibuffer row below. The line of a view without focus shows only the
file name with its marks on the left and its own primary
`line:column` on the right, in `status-inactive-foreground` on
`status-background`.

### Popup

Change [050](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/050-lsp-popups.md). An `Overlay` after
the minibuffer and before the picker, so pickers lie over it. It draws
the editor's popups of the focused view only (`Editor::popups()`): the
hover popup and the completion menu with the selected item's
documentation beside it, each a `RoundedBox`
of 8 px (`CORNER`, clamped to half the shorter side) in `border` with
a `RoundedBox` of 7 px in `popup-background` 1 px inside it, 4 px
padding and its lines on top (change
[205](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/205-rounded-popups.md)). Pieces are cut to the
popup area. A box goes below the anchor's line, above it when there
is no room below (the side with more room when neither fits), its text
starting at the anchor's left edge, pushed left to stay in the window;
at most 80 cells wide and 60 % of the window high (the room
`popup_size` reports, which the editor wraps and scrolls to). An
anchor out of view draws nothing. The menu sits under the cursor line
at the word's start, as wide as `Menu::width` (kind, shown text and
detail, at most 60 cells); a row is the kind dimmed (with icons its
codicon in one cell and a space, change 075; with `icons = false` the
two-letter tag and a space; a blank cell for no kind or one outside
1–25), the label with its matched chars in `picker-match` (all
dimmed when deprecated), and the detail dimmed at the right; a row
too narrow cuts the detail first, then the label's end. Glyph's
syntax-colored labels of change
[141](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/141-syntax-completion.md) came from language
servers' items and left in change
[002](../plans/changes/002-database-client-trim.md). The selected row
is on the selection color, pushed through the inner box so a first or
last row is cut by its corners. The documentation box (wrapped at 60
cells) goes right of the menu, else left, else is not drawn; it touches
the menu, tops aligned when the menu is below the cursor, bottoms when
above. The two read as one box (`join_corners`): outer corners are
rounded; of the touching ones, a corner the other box covers is square
and an exposed one (the taller box's past the shorter's end) rounded.
Hit testing stays on the box rects, transparent corners included.
Markup roles map to colors (`popup::role_color`): dimmed text
`status-inactive-foreground`, severities their colors, code
highlights the syntax table (`foreground` for a name it lacks); the
Markdown roles and their `markup-*` colors left in change
[006](../plans/changes/006-database-only-trim.md). Cells are chars, as in the picker.

### Panes

`Panes` (change [039](../plans/glyph/039-splits.md)), `Size::Fill`,
in place of a single pane and status bar. Each frame it floors the
fill area to whole logical pixels and lays it out with
`editor.layout().areas(fill, Gaps { vertical: 1, horizontal: 0 })`;
the remainder pixels go to the first panes. In each area the view's
`StatusBar` takes the bottom row (line height plus 4 px), and above it
the view's `Gutter` the left and its `EditorPane` the rest (change
046), with the scrollbar over the text's right edge; an area shorter
than the status row is all status line, clipped, and the text gets 0
rows; one narrower than the gutter is all gutter. A 1 px quad in `separator` fills
each vertical gap over the panes' full height, status lines included;
stacked panes have no gap, the status line between them separates
them. With one view the quads and text runs are those of the single
pane and status bar before, in one layer. A view on a result grid has
the grid's [header](#result-grid) row at the top of its area when
there is room for it, the gutter and text below it; the status line is
the area's bottom row whatever is above the text (change
[184](../plans/glyph/184-result-grid.md)). Glyph's breadcrumbs row
over each pane (change [140](../plans/glyph/140-breadcrumbs.md)) left
in change [006](../plans/changes/006-database-only-trim.md). The picker overlay is
centered over the whole fill area, status lines included. Each pane
shapes its own visible lines.

Since change [064](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/064-virtual-rows.md) a pane draws
the view's rows from its first shown row (`pane::Screen` over the
view's `RowMap`, [editing-model.md](editing-model.md#editor-state)):
line rows as before, virtual rows with their text and spans in their
roles' colors (`popup::role_color`), pushed among the lines with
`Lines::push_colored` so they are shaped and cached like lines and
drawn in the same text run. A virtual row with a background role gets
a full-width quad in the layer's `base` (`under` before change
[167](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/167-code-block-opaque-fill.md)) in that role's color at a quarter of its
alpha; its `marks` get quads under their text in their role's
color; its `guides` (change
[202](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/202-drawn-tree-guides.md), the inline
diagnostics' connectors) are drawn over their spaces as described
under [guides](#guides), in their role's color, cut to the
pane. Selections, search hits, diagnostics, the current line and
cursors draw only on line rows. Without blocks every quad and run is
the one before.

Scrolling a 100 000-line file one wheel notch (3 rows) and building
the 4K frame (`querion-bench` `virtual_rows::scroll_frame_4k`, CPU only)
took 581.5 µs median without blocks and 592.6 µs with 10 000 blocks
of two rows each (2026-11-14).

Since change [125](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/125-soft-wrap.md) `Screen` takes
its rows from `Editor::view_rows`, each line row with its char span in
the line. While the view wraps, every row of a line is pushed as its
own shaped line holding the row's slice (syntax colors cut to it), so
a row draws at x 0 with its own carets, ligatures and RTL runs per
row. Selections, search hits, diagnostics and cursors are drawn row
by row: a row's end is the next row's start but on its line's last
row, which alone gets the line break's cell. The current-line band
covers every row of the cursor's line, in text and gutter.
`Viewport` carries the text area's width in logical pixels for
`Editor::set_view_width`.

Since change [162](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/162-screen-rows-once.md) `Panes`
builds each pane's `Screen` once per frame, in `lines` (the frame's
`shape`), and keeps it with what it was built from (view, document
version, top, blocks generation, wrap, text area, line height) for
`follows`, `render` and `caret`, which before built it again, nine
times per pane per frame in all. `Screen` holds no borrow of the
editor and nothing that depends on `View::left`, the one thing
`Editor::follow_x` changes between `shape` and `render`; a pane whose
key no longer matches builds a new one and keeps it. `Screen::new`
hands the view's `ViewRows` the lines that can fit
(`ViewRows::with_lines`), so a row's span reads its line's length
from one rope walk instead of the rope's tree, and a wrapped line's
breaks are looked up once. `EditorPane` and `Gutter` used as
components on their own build their own.

Row backgrounds (virtual rows' and the current line) go in the
layer's opaque `base` (change
[167](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/167-code-block-opaque-fill.md)), search hits
and selections in `under`. Glyph's code-block tints, their gaps and
rule (changes 132–169), and inline virtual text with color swatches
(changes [138](../plans/glyph/138-inline-virtual-text.md), 139) left
in change [006](../plans/changes/006-database-only-trim.md): a row's
shaped line is its text alone.

### Gutter

`Gutter::new(view, focused)` (change
[046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md)), drawn by
`Panes` left of each text area, as tall as it, filled with
`gutter-background` in every pane, focused or not (change
[145](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/145-gutter-style.md)). A colored connection's grid
lays its tint over that fill ([result grid](#result-grid)). From the left: 8 px,
the sign cell (one cell, always there, so a first diagnostic does not
move the text), one cell of gap, the number column, one cell
of gap: width `8 + cell × (number cells + 3)`. Glyph's 4 px diff
column of git changes left in change
[002](../plans/changes/002-database-client-trim.md). The
number column has `max(3, digits of the line count)` cells
(`Gutter::number_cells`, so the text moves one cell right when a
document reaches 1000 lines) and none with `line-numbers = "off"`;
numbers are right aligned, one shaped line per visible line, rows
below the last line show nothing. `absolute` numbers each line from
1; `relative` shows the distance to the primary cursor's line and
that line its own number, in normal and select mode; insert mode
shows absolute numbers (counts are typed outside insert mode, as in
Helix). Numbers are `line-number`, the focused pane's primary cursor
line `line-number-current`; an unfocused pane numbers from its own
primary cursor, relative as in normal mode, all in `line-number`. The
focused pane's current-line highlight spans gutter and text, over
the gutter's fill. The sign
cell: the most severe diagnostic starting on the line draws its
severity's icon (`cod-error`, `cod-warning`, `cod-info`,
`cod-lightbulb`; change 075) or with `icons = false` `●`, in its
severity color (`gutter::signs`). With
`line-numbers = "off"` the number column and its gap go: 8 px, the
sign cell, one cell (`8 + cell × 2`).
Virtual rows (change 064) have no number and no sign; a run of
numbers breaks around them, so each number sits at its line's row.

### Scrollbar

Drawn by `Panes` over the right edge of each text area (change 046),
in the layer's `over` quads, taking no column: 6 px wide, 2 px from the
edge, no track, only when the document has more lines than the view
rows and the view has at least two rows. Since change 064 `lines` and
`top` below are rows of the view, its blocks counted, and a tick sits
at its line's row. With `total = max(lines, top
+ rows)` the thumb is `max(rows / total × height, 2 × line height)`
tall, capped to the area, its top at `top / (total − rows)` of the
free height (`scrollbar::thumb`); `scrollbar-focused` in the focused
pane, else `scrollbar`. Under it, ticks 2 px tall across the bar at
`line / total × height`: one per pixel row, the most important there
winning, diagnostics by severity in their colors, then search hits in
`scrollbar-hit`; hits only for the view's document and not while they
are provisional. The tick list is built once per (view, document
version, `Hits::serial()`, blocks generation, total, height) and kept in `Panes`'
`TickCache`, so a large hit set costs one pass, not one per frame.
A press on the bar (the 6 px bar with its 2 px margin on each side,
over the text's height) is `Bar::Thumb { grab }` on the thumb, else
`Bar::Track { top, grab }` with the top line that centres the thumb
there; a drag maps the thumb's new top over the free height back to a
top line (`scrollbar::top_at`: 0 at the track's top, `lines − rows` at
its bottom, exactly), change 049.

While the view wraps (change [125](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/125-soft-wrap.md))
the bar counts lines, so no off-screen line is wrapped: `lines` is the
line count, `top` the first drawn row's line, `rows` the lines drawn,
ticks at their lines, and a track press or drag gives a top line.

Horizontal (change [124](../plans/glyph/124-horizontal-scroll.md)):
over the bottom of the text area, 6 px tall and 2 px above its edge,
from the text's left to 2 px left of the vertical bar, only when the
widest drawn row is wider than the area or the view is scrolled
(`scrollbar::h_extent`). With `extent = max(widest + cell, left +
width)` the thumb is `max(width / extent × track, 2 cells)` long,
capped to the track, its left at `left / (extent − width)` of the free
length (`scrollbar::h_thumb`), in the same colors, no ticks. The width
comes from the drawn rows only, so the thumb can change length while
scrolling vertically. A wrapping view has none. A press on the band (the bar and 2 px above it)
is `HBar::Thumb { grab }` on the thumb, else `HBar::Track { left,
grab }` with the `left` that centres the thumb there; a drag maps the
thumb's left back to a `left` (`scrollbar::left_at`), through
`Editor::scroll_view_x_to`.

### Tab bar

`TabBar` (change 046), first in the stack, `Size::Top(line height +
4 px)` when shown, else `Top(0)`: `tab-bar = "multiple"` (default,
with two or more tabs), `"always"` or `"never"`. One tab per document
of `Editor::tabs()` ([editing-model.md](editing-model.md#tabs)), in
open order: the file name, and for files of the same name the fewest
parent directories that tell them apart (`core/mod.rs`, `ui/mod.rs`);
`[scratch]` without a path; a space and the modified mark when
modified (`cod-circle_filled`, `[+]` with `icons = false`, change
075). A name over 32 cells is cut at the left after `…` on a grapheme
boundary; the mark goes after the cut, so it stays. One cell
of padding on each side of the label, a 1 px `separator` between
tabs, the row on `status-background`. The focused view's document is
on `background` with a 2 px `line-number-current` bar on its bottom
edge; documents a view shows are in `status-foreground`, the rest in
`status-inactive-foreground`. Since change 080 the bar spans the
middle column between the side docks. Tabs wider than the row start at the
first one that keeps the focused view's tab fully in view, with a
`…` cell at an edge where tabs are hidden (`tab_bar::window`). Showing
or hiding the bar changes the fill height, so the views' rows change
as on any resize. Since change 049 `render` keeps each tab's x span
(with its separator) and each `…` cell's, so a hit is `Hit::Tab {
document }`, or `Hit::TabEdge { side, document }` with the first tab
hidden past that edge.

### Result grid

Change [184](../plans/glyph/184-result-grid.md)
(`querion-ui/src/grid.rs`), for a
[result grid](database.md#result-grid) document. A row's `NULL` cells
are drawn in `status-inactive-foreground` (the text `NULL` draws as
any text), through the pane's usual text path, so selections, search
hits work as on any line. The separators are not dimmed:
a color span each cost a 4K frame about 0.5 ms more.
Rows with changes not submitted ([editing rows](database.md#editing-rows),
change [003](../plans/changes/003-grid-editing.md)) are tinted under
the text, under the selections and search hits: a changed row's
changed cells on `grid-changed`, an added row on `grid-added`, a
deleted row on `grid-deleted` with a 1 px line through its middle in
`foreground`, over the text. The tab of a grid with changes shows the
modified mark.
A grid of a connection with a `color` (change
[011](../plans/changes/011-connection-colors.md)) has its tint,
`Editor::grid_tint`, as one quad over the whole text area in the
layer's base, after the current line, so the pending-change tints,
search hits and selections (all in `under`) lie over it; the
`GridHeader` lays it over its `background` too, and the gutter over
its `gutter-background` and current line, under its numbers and signs
(change [015](../plans/changes/015-grid-gutter-tint.md)).
`GridHeader` is a row of its own (line height plus 4 px) at the top
of the pane, on `background` with a 1 px `separator` line under it,
kept while the rows scroll down and empty when there are none: each
column's name, after `Icon::Key` (`cod-key` U+EB11, `*` with `icons =
false`) on a key column, cut to its width, drawn at the x where its
cells start in the first drawn row (so wide chars and glyphs wider than
their cell move it with the text), else where a plain row's would, less
the view's sideways scroll; each name is clipped to its column. The
primary cursor's column is in `foreground`, the others, and every name
of a view without focus, in `status-inactive-foreground`. The gutter
numbers the rows from 1 whatever `line-numbers` says, none while there
are no rows; the status line shows the rows read before the cursor
position.

`Minibuffer` (since change 022): one row under the panes, line
height plus 4 px, on the window background. While a prompt is open it
shows the label (`:` or the quit question) and the input with a 2 px
bar caret in the cursor color; otherwise the editor's message, until
the next key; otherwise the diagnostic under the primary cursor (change
034): `error: <first line of the message> (<source> <code>)`. A line wider than the row moves left so the caret stays
at the right edge. `caret` returns the bar while a prompt is open and
`EditorPane::caret` returns `None` then, so the input method's popup
follows the prompt. In a window shorter than two rows the minibuffer
row takes the space and the status bar gets none.

### Loader

Change [192](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/192-activity-loader.md). At the right end
of the minibuffer, over everything, since nothing covers that row and
no key clears it: a spinner, the label of the oldest running activity, its
seconds from 3 s on and `+N` for the others (`◌ opening main.rs  4s
+1`), the label in `status-foreground`, the rest in
`status-inactive-foreground`. It shows once an activity ran 300 ms
(`LOADER_DELAY`) and then for at least 500 ms (`LOADER_HOLD`); work
that starts as the shown one ends follows without a gap. Before every
activity comes, without a delay or a hold, a question of ssh that
cannot open (`<host> asks a question, close this to answer`), in
`diagnostic-warning` ([remote.md](remote.md#askpass)). It takes at most half the row, its
label cut with `…`; with a prompt open it is the spinner and the
seconds, in a row too narrow for that nothing. The message, prompt and
caret are cut before it. What runs is in
[concurrency.md](concurrency.md).

The spinner (`spinner.rs`) is a ring of 8 dots drawn as quads, the head
bright and the tail fading, the same with `icons = false`.
`FrameInput::spinner` is its step, from the binary's clock. While one
shows, the window draws a frame every 100 ms; a frame costs what one without it costs
([render.md](render.md#profiling), `loader_4k`).

Views that stay empty say so after 300 ms (`Editor::tick_activities`):
a picker without rows `loading…`, a pane waiting for a restored file `opening <name>…`
dimmed. Its status line names the file at once.

### Picker

`Picker` (change [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md)): last in
the stack, an `Overlay`. While `Editor::picker()` is open: a box
centered in the fill area, 80 % of its width and 80 % of its height
(change [158](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/158-picker-box-style.md)): a rounded
box (8 px radius) in `border` with one inset
by 1 px (7 px radius) in `picker-background` over it, both drawn
through the shared `RoundedBox` as quads with `Corner`s whose transparent outside lets what lies under
the picker show past the arcs. Row highlights (the
selection) are clipped to the inset box, so
they never cover the border. The top row has `> ` and the
query with a 2 px bar caret, and on the right `<matched>/<total>` in
the status text color, a spinner after it once files are listed or the
rows shown not ranked for the query for 300 ms (change 192); the query
is clipped before the count. Then as many whole rows as fit under it
(`floor((height − 8 px − line height) / line height)`), from the
picker's scroll offset; the selected row on the `selection` color,
the chars the query matched in `picker-match` (color spans of the
row's shaped line). A label wider than the row (in cells) is cut from
the left after a `…`, at a grapheme boundary, so the file name stays.
A command row (change [038](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/038-command-palette.md))
has three columns two cells apart: the name (matched chars in
`picker-match`), as wide as the longest name among the palette's
items up to 32 cells; the keys, as wide as the longest keys up to 24
cells; the doc in the rest of the row, not drawn when no cell is left.
A cell wider than its column is cut at the right with `…`; keys and
doc are in the status text color.

Since change [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md) every
kind draws its rows this one way: the item's cells in the kind's
columns as `picker::layout` gives them
([editing-model.md](editing-model.md#pickers)), two cells apart, each
cut with `…` on its column's side (`Cut::Left` keeps a path's end,
`Cut::Right` the start), padded to the column, trailing spaces cut;
one color per char, matched chars in `picker-match`, other chars in
their cell style's color (`Dim` the status text color, `Modified` and
`Warning` `warning`, `Error`, `Info`, `Hint`, `Mark` their colors).
In a kind with marks every row starts with two cells, `●` in
`picker-match` on a marked row; the count reads `<n> marked ·
<matched>/<total>` while rows are marked. The hint row (`picker-hints`,
on by default, `Options::picker_hints`) lies under the rows across the
box, the selected row's `Picker::hints()` (the kind's
`PickerKind::hints()`, `ret open  C-v/C-s split  tab mark`) in the
status text color, cut at the right with
`…`; it takes one row when the box has more than one. The list takes
the box's width; Glyph's preview pane beside it left in change
[006](../plans/changes/006-database-only-trim.md).
`caret` returns the bar while a picker is open and `EditorPane::caret`
returns `None` then, so the input method follows the query. The
picker's state (query, items, ranking, selection, scroll) lives in
`querion-editor` ([editing-model.md](editing-model.md#pickers)).

Since change [082](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/082-picker-grep-and-prefixes.md)
the input row starts with the picker's title when it has one
(`Picker::title()`, `TitlePart { text, on }`): `Go to line` and
`Prefixes`; the kind's name
when a file picker prefix opened it. Two spaces follow, then the
prefix char and a space in place of `> ` when a prefix opened the
picker, then the query; the caret counts from there. A note
(`Picker::note()`) takes the count's place: quick open's note, go to
line's range or hint. In a ranked kind a field filter naming no
column puts `unknown column %<name>, columns: <names> · ` before the
count.

Since change [160](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/160-file-type-icons.md) the rows
whose cells name a file start with an icon column (`Column::icon()`,
one `CellStyle::File(FileIcon)` cell, not matched): Files and
Buffers. With `icons =
true` the column is one cell wide (`picker::layout(…, icons)`) and
`cell_text` draws the file type's icon ([icons](#icons)) in its
`file-icon-*` color; with `icons = false` the cell's text is empty, so
the column takes no room and no gap and the rows read as before.

### Dashboard

Change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md), an experiment
until change [054](../plans/glyph/054-dashboard-core.md)
([editing-model.md](editing-model.md#dashboard)).
`DashboardBox` is an `Overlay` pushed right after `Panes`, so the
minibuffer, popups and the picker draw over it. While
`Editor::dashboard()` is `Some` it fills the panes' area with the
theme background, which hides the panes (the tab bar above and the
minibuffer below stay), and centres in it, top to bottom:

- the logo (`Frame::logo`, an `ImageId` the binary sets with
  `Compositor::set_logo`), in a box of whole lines: at most 16 lines
  and 35 % of the lines that fit (12 and 30 % before change
  [210](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/210-sharp-dashboard-logo.md)), left out when
  fewer than 24 fit, then a blank line. The box is kept while the
  image is not there yet (decoding, or a decode that failed), so
  nothing moves when it lands. The image keeps the aspect of the art
  (`Frame::logo_source`, set with `Compositor::set_logo_source` once
  decoded; square before) and shrinks to the area's width. Since
  change 210 it is laid out in whole physical pixels: its height
  `round(lines × line height × scale)`, its width from the aspect, its
  left and top edges on physical pixels; `Compositor::logo_size`
  returns that size for a frame, and the binary resizes the art to it
  on a worker (newest size wins, one job at a time, the last copy drawn
  scaled until the new one lands) so it is drawn 1:1;
- `Querion <version>` (`CARGO_PKG_VERSION`), centred on its own;
- a blank line, then the menu rows. The project line and the recent
  projects under the menu left in change
  [005](../plans/changes/005-no-projects.md).

A row is its key in `picker-match`, two spaces, its label padded to
the longest label, two spaces and its keys in the status text color.
The rows' column is centred as a block; a label wider than the window
allows is cut from the left after a `…`. The
selected row lies on the selection color, one cell past the column on
each side. Lines that do not fit are cut from the bottom; the content
starts at the top of the area then. The logo's colours are fixed: the
compiled-in art has light letters for the dark theme; a light theme
would compile in `assets/querion_logo_on_light.png` instead
([render.md](render.md#renderer)).

### Icons

Change [075](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/075-nerd-font-icons.md). `Icon` in
`querion-ui/src/icons.rs` names each mark the UI draws: `glyph()` is its
icon from the bundled icon face ([render.md](render.md#fonts)),
`text()` the text mark from before icons, `show(icons)` picks one by
`Options::icons` (`icons` in `config.toml`, default `true`).

| Place | `icons = true` | `icons = false` |
|---|---|---|
| Gutter: error, warning, info, hint | `cod-error` U+EA87, `cod-warning` U+EA6C, `cod-info` U+EA74, `cod-lightbulb` U+EA61, in the severity color | `●` |
| Tab bar, status bar: modified | `cod-circle_filled` U+EA71 | `[+]` |
| Status bar: read-only | `cod-lock` U+EA75 | `[RO]` |
| Database panel (change 187): connection, schema, folder, table, view, routine, column, index, key, trigger | `cod-database` U+EACE, `cod-symbol_namespace` U+EA8B, `cod-folder` U+EA83, `cod-table` U+EBB7, `cod-eye` U+EA70, `cod-symbol_method` U+EA8C, `cod-symbol_field` U+EB5F, `cod-list_ordered` U+EB05, `cod-key` U+EB11, `cod-symbol_event` U+EA86 | nothing |
| Completion kind | VS Code's codicon per LSP `CompletionItemKind` (`Icon::for_kind`) | the two-letter tag of `completion::kind_tag` |
| File picker rows (change 160, `Icon::File(FileIcon)`): directory, file of a known type, any other file | `cod-folder` U+EA83 in the text color; the type's Seti-UI icon in its `file-icon-*` color; `cod-file` U+EA7B in `file-icon` | `▸`; nothing; nothing |

`FileIcon::for_name(name, is_dir)` in `querion-editor`
(`file_icon.rs`) picks a file's type: a directory is `Folder`; a file
goes by its last path part's exact name (`.env`, `.editorconfig`), then
its last extension in any case, else `File`. It runs per row (the file
picker can list tens of thousands) without allocating.
`FileIcon::color()` gives the color group (`FileColor`, one
`file-icon-*` key each; none for the folder). Glyph's icons of other
languages and tools (Rust, Markdown, shell, Python, web, C, Go, Lua,
PHP, git, Docker, make, images, archives, locks, licenses) left in
change [006](../plans/changes/006-database-only-trim.md).

| Files | Seti-UI icon | Color key |
|---|---|---|
| `.toml`, `.ini`, `.conf`, `.cfg`, `.env`, `.editorconfig`, `.yaml`, `.yml` | `seti-config` U+E615 | `file-icon-config` |
| `.json`, `.jsonc`, `.json5` | `seti-json` U+E60B | `file-icon-json` |
| `.sql`, `.psql`, `.mysql`, `.pgsql`, `.ddl`, `.dml` | `seti-db` U+E64D | `file-icon-config` |
| anything else (`.txt`, `.csv`, `.log`, …) | `cod-file` U+EA7B | `file-icon` |

Every icon takes one cell (the text system scales the icon face to the
cell width), so the gutter's sign cell and the char-counted widths of
menus and tabs hold. The picker's marked `●` and typographic marks (`…`, `•`, `│`, `─`) stay text.

### Guides

Change [202](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/202-drawn-tree-guides.md). The inline
diagnostics' connectors are lines, not
box-drawing text: the editor gives each row its parts
(`querion_editor::Guide`: `Through`, `Past`, `Middle`, `Last`) over
spaces of its text, and `guides::Pen` draws a part from the shaped
line's carets of its two cells. The line runs down the middle of the first cell, one logical
pixel wide rounded to whole physical pixels, its edges on physical
pixel edges (`Frame::scale`); `Through` takes the full row height so
the lines of rows above and below join, `Middle` adds a line from its
middle to a pixel short of the second cell's end, `Last` turns from
the top into that line with a 4 px quarter circle (a `Shape::Curve`),
`Past` draws nothing. Straight lines are cut to the pane
and a corner outside them left out, so a row scrolled half out never
draws over its neighbours.

## Hit testing

Change [049](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/049-mouse.md). `Compositor::hit(editor,
text, point)` asks the components from the top of the stack down,
with the areas and frame input of the last `frame`, and returns the
first answer as plain data (`Hit`), so `querion-ui` stays read-only and
the binary calls the editor; `Hit::None` before any frame and where
nothing answers. `text` must still hold that frame's shaped lines
(the binary hit-tests between frames): a text hit reads one row's
`Carets` from it (`Carets::offset`, [render.md](render.md#text)), so
it costs no shaping and lands on the pixels shown.

- `Picker`: while a picker is open, over its box `Hit::Picker { row }`
  with the list row under the point among those shown (`None` off the
  rows), which take the pointer from what is under it; elsewhere it
  lets the panes answer (the binary closes the picker on a click
  there, change 081).
- `Popup`: `Hit::Popup` over any box it drew (change 050).
- `DashboardBox` (change 053): while the dashboard shows, the whole
  panes' area is `Hit::Dashboard { row }`, `row` the index into
  `Dashboard::rows` of the row box under the point (the selection's
  box), `None` between rows; the panes under it get nothing. A click
  runs the row.
- `Minibuffer`: `Hit::Minibuffer` over its row.
- `Panes`: `render` keeps each pane's rects, view, document, version
  and top line, its rows among the frame's shaped lines and its thumb.
  In order: the scrollbar (`Hit::Scrollbar`), the horizontal scrollbar
  (`Hit::HScrollbar`, change 124), the text (`Hit::Text {
  view, pos }`: the grapheme boundary nearest the x on the row, the
  line's end right of its text, the text's end below its last line,
  the 4 px top padding counted to the first row, x plus the view's
  current `left`), the gutter
  (`Hit::Gutter { view, line }`), the status line (`Hit::Status`); a
  separator or empty space is `Hit::None`. A virtual row (change 064)
  in the text or the gutter is `Hit::Virtual { view, line, index }`;
  a click there puts the cursor at the start of `line` (the text's
  end after the last line), and a drag over it counts as that point.
  With wrap on (change 125) a point maps to its drawn row's slice;
  right of a row that is not its line's last, it hits the row's last
  grapheme, and the gutter beside any row of a line hits that line.
  A pane whose view changed document, version, `Top`, blocks
  generation or wrapping since it was drawn answers `Hit::None`, so a
  press between an edit and the next frame is dropped, not mapped
  through old rows.
- `TabBar`: the tab or `…` under the x, else `Hit::None`.
- `DockPane` (change 080), asked before the panes: `Hit::DockEdge {
  side }` over a 6 px band centred on the border line towards the
  panes (the 1 px line is too thin to grab; the band reaches 3 px into the panes),
  `Hit::PanelTab { side, panel }` over a tab of the header,
  `Hit::Panel { side, row }` over a row, `row` from the first shown,
  else `Hit::None` inside the dock. `Compositor::dock_cells_at(side,
  point)` maps a drag of the edge to a size in cells, rounded.

For a drag the binary asks again with the view it pressed on:
`Compositor::text_at(view, point)` moves the point inside that view's
text area first (`None` when stale), `text_area(view)` tells how far
past its top, bottom or sides the pointer is (autoscroll),
`scrollbar_top(view, y, grab)` maps a thumb drag to a top row and
`scrollbar_left(view, x, grab)` a horizontal thumb drag to a `left`.
`place` shifts by `left` too and puts a char scrolled off either side
at the nearer edge, so popups anchored at the cursor follow it. A hit
over a 4K frame of two panes costs about 6 µs (`querion-bench`
`typing::hit_4k`, eleven points in 66 µs).

## Components

| Component | Shows |
|---|---|
| `Panes` | Every view of the layout tree, each a `Gutter` and an `EditorPane` with the scrollbar over its right edge, above its `StatusBar`, separators between side-by-side ones (change 039, gutter and scrollbar since 046) |
| `EditorPane` | Text of a `View`, selections, cursors, inline diagnostics, search hits; drawn by `Panes` |
| `Gutter` | Sign cell (diagnostics) and line numbers left of a view's text (change 046); drawn by `Panes` |
| Scrollbar | Thumb sized to the visible part, diagnostic and search hit ticks (change 046; `scrollbar` module drawn by `Panes`); thumb drag and track click (change 049); horizontal bar for long lines (change 124) |
| `StatusBar` | One view's status line: mode, file, search hit count, position, language, encoding; file and position when unfocused. The window title is `Querion` (change [005](../plans/changes/005-no-projects.md)). A database result shows its session on the right (change 182, [database.md](database.md#commands)): `<name> RO`, `connecting to <name>…`, or `<name> disconnected` in `diagnostic-error` |
| `Minibuffer` | Prompt line with input, or the message |
| `Picker` | Fuzzy list over the panes: files and buffers (change 037), commands (change 038), go to line and the database's pickers |
| `Popup` | Hover with diagnostics, the completion menu and its documentation, anchored at a document position (change 050) |
| `TabBar` | One tab per open document over the panes (change 046); click shows, middle click closes (change 049) |
| `DashboardBox` | The start dashboard over the panes: logo, version, menu; hover selects, click runs (changes 053, 054) |
| `DockPane` | One dock (left, right or bottom, change 080): a header row on `status-background` with a tab per panel (title and count, the active one on `panel-background`, with the tab bar's 2 px `line-number-current` bar while the dock has focus), or the filter line `/ query` with a bar caret while one is typed; under it the active panel's rows on `panel-background`: indentation by depth, chevron `▾`/`▸`, severity `●` in its color, a tree row's icon dimmed (with `icons`, change [187](../plans/glyph/187-schema-tree.md)), the label (cut at the right with `…`), the detail dimmed in `status-inactive-foreground` as room allows, the right column right-aligned and never cut; the selected row on `selection` while the panel has focus, on `current-line` otherwise; filter matches in `picker-match`; a row's `tint` (its connection's color, change [011](../plans/changes/011-connection-colors.md)) under the selection, and a `label_color` in place of the text color unless the row is dimmed. Framed (change [159](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/159-panel-frame.md)) by a 1 px `border` line on all four sides, the corners towards the panes rounded by 8 px (left dock: right corners; right dock: left corners; bottom dock: top corners), the window-edge ones square; the inner fill's corners are 7 px, and header, active tab, focus bar and selected row are pushed through the inner `RoundedBox` (`rounded.rs`), so none squares off past an arc |

Splits are the editor's layout tree, drawn by `Panes` (change 039).

## Theme

Colors from the theme file named by `config.toml`'s `theme` with its
`[colors]` table over them ([config.md](config.md#themes), changes
[020](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/020-catppuccin-colors.md) and
[032](../plans/glyph/032-tree-sitter-highlighting.md)): background,
foreground, current line, selection, search hit (change
[031](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/031-search-and-replace.md)), primary and other
cursor, status bar background and foreground, the dimmed status
foreground of unfocused views and the split separator (change 039),
the four diagnostic
severities (`Theme::severity`, change 034), the gutter's fill
(`gutter_background`, change 145), line numbers, the current
line's number, the scrollbar thumb unfocused and focused and its
search hit ticks (change 046), the popup box and border (change 050),
the panel rows' background (`panel-background`, change 080), the file
type icons by color group (`file_icons`, indexed by
`FileColor`, `Theme::file_icon`, change
[160](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/160-file-type-icons.md)), and
`syntax`, highlight
names to `SyntaxStyle { color, bold, italic }` (change
[149](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/149-theme-font-styles.md),
[config.md](config.md#themes)). The colors of features removed in
change [006](../plans/changes/006-database-only-trim.md) (marks,
Markdown, explorer, code blocks, label jumps, inlays, tree guides)
left with them.
`Theme::syntax_style(name)` takes the entry of the longest dotted
prefix the table has (`function.method`, else `function`), whole;
`None` draws plain. `Theme::syntax_span(name, bytes, text)` makes the
`ColorSpan` panes and popup code draw: the style's
color, or `text` (the foreground) when it has none, and its face
(`Face::new(bold, italic)`). The binary converts
`querion_config::Colors` and the theme's syntax table into a
`querion_ui::Theme`; `querion-ui` does not depend on `querion-config`, so
`Theme::default()` repeats the built-in `dark` UI values (change
[148](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/148-dark-theme.md)) (with an empty syntax
table) for tests and the bench, and a test in the binary keeps the two
equal.

`EditorPane::lines` asks `Editor::highlights` for the spans of the
visible lines once per frame, cuts them to each line's content and
passes them as `ColorSpan`s with the line ([render.md](render.md#text));
selections, cursors and search hits draw as before, under the text.
