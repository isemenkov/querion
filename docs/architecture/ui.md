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
  for and the preview pane's rows when the box is wide enough for one,
  passed to `Editor::set_picker_room` (changes 037,
  [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md)); when that asks
  for a preview the binary carries out the requests after the frame.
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
text: line and virtual rows, selections, search hits, inline changes'
words, conflict badges, diagnostics, cursors and the input method's
caret area; current-line, virtual-row and side backgrounds stay full
width and the gutter does not move. Text stays clipped to its area.
Since change [126](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/126-label-jump.md) a pane draws the
marks of a [label jump](editing-model.md#label-jump) from
`Editor::jump_marks(view)`: each pair as `jump-target` quads under the
text (over the selections), and each label on the cell after its pair
(over the third grapheme, or the empty cell after the line end), so the
typed pair stays readable. A mark gives the chars it puts on the
target background (none for most [node labels](editing-model.md#node-labels))
and the char its label covers: the one after a pair, a node's first or
the one after a node (change [129](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/129-syntax-node-labels.md)).
The grapheme it covers keeps its place in
the shaped row but is drawn clear (a transparent color span, the row's
syntax spans cut around it), so its width stays and nothing moves; a
wide grapheme or a tab is covered at its full width. A live label is a
`jump-label-background` quad pushed after the selections and cursors'
row quads and the label character in `jump-label`; a preview label has
no quad and is drawn in `jump-label-preview`. Each label character is a
line of its own that `lines` pushes after the pane's rows, drawn as a
one-line `TextRun` after the text's run, cut to the text area and
shifted by `left` like the rest.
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
each side like the code block rule, cut to the range where an inlay
puts its edge off the grid. Snippet tabstops share the routine
(`Rows::underline`, `Stroke::Solid`) and stay solid.
Their signs are the gutter's ([gutter](#gutter)); until change 046 a
one-cell sign column inside `EditorPane` showed them, only for a
document with a language server or diagnostics.

Inline diagnostics (change [136](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/136-inline-diagnostics.md)):
the rows under a line are virtual rows of the editor
([editing-model.md](editing-model.md#editor-state)), drawn as any. After
a line's text, on its last drawn row, `EditorPane` draws
`Editor::end_of_line_diagnostics`: the severity's icon (`●` with
`icons = false`), a space, the message's first line and ` (+N)` for N
more, two cells after the text in the severity color at 70 % alpha.
Each is one more line in `Lines` after the labels, shaped and cached as
the others, with one `…` line before them; the pane cuts a text wider
than the room to the text area's right edge at a caret and draws the
`…` there, and leaves it out with fewer than 8 cells of room. It
shifts with `left`, as the text does, and unfocused panes draw it too;
the git log has none.

`StatusBar` (since change 015; one per view since change 039,
`StatusBar::new(view)`, `texts(editor, view, icons)`): left the mode (`NOR` / `SEL` /
`INS`, `SEL` since change 027), then two spaces and the project's
name (change [218](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/218-project-name-in-status-bar.md),
`Editor::project_name`: the last component of the project root, none
for no root, `/` or the home directory, the host's in a remote Querion),
the
file name (`[scratch]` without a path, `commit` for the commit
message document of change
[068](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/068-git-commit.md)), the modified mark when the
document is modified and the read-only mark when it is read-only
(change 021), each after a space: with `icons` (change
[075](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/075-nerd-font-icons.md)) `cod-circle_filled`
and `cod-lock` ([icons](#icons)), with `icons = false` `[+]` and
`[RO]`; then, with the document in a repository, two spaces and its branch, `(1a2b3c4)` when `HEAD` is
detached, `(no commits)` on a branch without commits (change
[070](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/070-git-branches.md), [git.md](git.md#branches)),
then two cells and the merge, rebase, cherry-pick or revert stopped
there in `conflict`: `MERGING`, `REBASING 2/5`, `CHERRY-PICKING`,
`REVERTING` (change [071](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/071-git-conflicts.md),
`StatusBar::operation`, a third shaped line);
right the mark of the document's language servers (change
[194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md), `StatusBar::server_mark`, a
shaped line of its own in `diagnostic-error`, left of the rest) while
one is missing, failed to start, crashed or stopped, or has an error
the list of messages did not show yet; keys keep it. Then the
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
one (`rust`, change 046, from `Document::language()`), the encoding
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
hover popup, the completion menu with the selected item's
documentation beside it, and the signature box, each a `RoundedBox`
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
1–25), the item's shown text (`Menu::shown`, change
[141](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/141-syntax-completion.md)) colored by its
highlight names through the syntax table (`foreground` for a name it
lacks), with the label's matched chars in `picker-match` over them
(all dimmed when deprecated), and the detail left over dimmed at the
right; a row too narrow cuts the parameters with `…` first, keeping
the return type, then its end. With `syntax-completion = false` the
shown text is the label and the detail as before 141. The selected row
is on the selection color, pushed through the inner box so a first or
last row is cut by its corners. The documentation box (wrapped at 60
cells) goes right of the menu, else left, else is not drawn; it touches
the menu, tops aligned when the menu is below the cursor, bottoms when
above. The two read as one box (`join_corners`): outer corners are
rounded; of the touching ones, a corner the other box covers is square
and an exposed one (the taller box's past the shorter's end) rounded.
Hit testing stays on the box rects, transparent corners included. The signature box
goes above the cursor line, below when the menu went above. Markup
roles map to colors: headings `markup-heading`, code `markup-code`,
links `markup-link` (also a diagnostic's documentation link under
its message in the hover popup, change
[137](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/137-diagnostic-docs.md)), emphasis `mark`, dimmed text
`status-inactive-foreground`, severities their colors, the active
parameter `signature-active`, fence highlights the syntax table
(`foreground` for a name it lacks). Cells are chars, as in the picker.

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
pane and status bar before, in one layer. Since change
[140](../plans/glyph/140-breadcrumbs.md) the top row of each area
(line height plus 4 px) holds the view's [breadcrumbs](#breadcrumbs)
unless `breadcrumbs = "off"`, the gutter and text below it; an area
without room for that row, one text row and the status line has no
breadcrumbs, the status line keeping its place. Under the breadcrumbs,
a view on a result grid has the grid's [header](#result-grid) row when
there is room for it too. The status line is the area's bottom row
whatever is above the text (change
[184](../plans/glyph/184-result-grid.md): with breadcrumbs it was
drawn a row too high, over the last text row). The picker overlay is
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
alpha, the inline changes' `Role::Diff` colors as they are (they are
backgrounds); its `marks` get quads under their text in their role's
color; its `guides` (change
[202](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/202-drawn-tree-guides.md), the inline
diagnostics' connectors) are drawn over their spaces as described
under [tree guides](#tree-guides), in their role's color, cut to the
pane. Selections, search hits, diagnostics, the current line and
cursors draw only on line rows. Without blocks every quad and run is
the one before.

With the inline changes shown (change
[065](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/065-inline-changes.md),
[git.md](git.md#inline-changes)) the old rows are virtual rows on
`diff-deleted-background`, their changed words on `diff-deleted-word`;
the lines of added and changed hunks get a full-width quad in
`diff-added-background` over the current line's, their changed words
`diff-added-word` quads; staged hunks at half alpha
(`Theme::diff_mark`). Both follow the view's base: against the index
(change [209](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/209-inline-changes-against-index.md))
the pane draws the hunks against the index.

With `git` on, a merge conflict of an unmerged file (change
[071](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/071-git-conflicts.md),
[git.md](git.md#conflicts)) draws on its lines: `ours` lines on a
full-width `conflict-ours-background` quad, the base's (diff3) on
`conflict-base-background`, `theirs` on
`conflict-theirs-background`, over the inline changes; marker lines
dimmed in the theme's `comment` color (`status-inactive-foreground`
without one), and after the `<<<<<<<`, `|||||||` and `>>>>>>>` lines
two spaces and `ours`, `base` or `theirs` in `background` on a
`RoundBox` in `conflict`, as the log's ref badges. The badge text is
pushed after the line's text in its shaped line only; a click past
the text still lands on the line's end.

Scrolling a 100 000-line file one wheel notch (3 rows) and building
the 4K frame (`querion-bench` `virtual_rows::scroll_frame_4k`, CPU only)
took 581.5 µs median without blocks and 592.6 µs with 10 000 blocks
of two rows each (2026-11-14).

Since change [125](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/125-soft-wrap.md) `Screen` takes
its rows from `Editor::view_rows`, each line row with its char span in
the line. While the view wraps, every row of a line is pushed as its
own shaped line holding the row's slice (syntax colors cut to it), so
a row draws at x 0 with its own carets, ligatures and RTL runs per
row. Selections, search hits, inline changes, conflicts, diagnostics
and cursors are drawn row by row: a row's end is the next row's start
but on its line's last row, which alone gets the line break's cell; a
marker line's badge goes after its last row. The current-line band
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

Since change [132](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/132-code-blocks.md) a document
view draws its code blocks (`Editor::code_blocks`,
[editing-model.md](editing-model.md#editor-state)) as quads
after the current line and before the inline changes, conflicts,
search hits, selections and diagnostics, so those stay over the tints
(module `code_block`). Since change
[167](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/167-code-block-opaque-fill.md) the row
backgrounds and their marks, the current line and the tints go in the
pane layer's `base` over the theme's background, which the renderer
draws as opaque composited pieces; the cursor block's rule and
everything after it stay in `under`. The git log, the dashboard, pickers, previews
and panels draw none.

- A block spans its lines' rows, the virtual rows above every line but
  its first and every row of a wrapped line included. Since change
  [146](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/146-code-block-style.md) its left edge is one
  cell before its first line's indent (scrolled sideways with the
  text), at least half a cell right of the block around it and never
  left of the text area; its right edge is one cell in from the text
  area's right edge per depth (depth 1 one cell in, depth 2 two), so
  boxes are as wide as the pane whatever the code. Change
  [142](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/142-code-block-width.md) ended them past the
  widest row to save fill; measured on presented frames that saving
  is gone (see [render.md](render.md)).
- Each row is cut into disjoint spans, one color each, so a pixel is
  filled once whatever the depth; rows with the same spans that no
  corner crosses merge into one quad per span. Colors cycle through
  `code-block-1` to `code-block-4` by depth. A block whose last line
  is the first line of a block no deeper (`} else {`) is drawn down to
  the line above; the shared row is the later block's (change
  [153](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/153-sibling-block-gaps.md)).
- Corners are rounded by 8 logical px (change
  [152](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/152-code-block-corners.md)), at most half a
  line (a box is at least a row high) and at most `d / (1 − 1/√2)`,
  `d` the least step between a box and the one around it (half a
  cell, one gap unit): a corner square that far in lies inside its
  parent's arc. Each run of slices a block is drawn in gets its corner
  squares (radius × radius) once: top ones where the run starts below
  the first slice or the block starts on the first row, bottom ones
  where it ends above the last slice or the drawn rows end with the
  document (`Screen::end`). A square may cross several slices (gap
  units and the row); a slice it crosses is split into bands at the
  squares' tops and bottoms, and in each band each span is cut by the
  squares of its own block into corner pieces (`Quad::corner`,
  [render.md](render.md)) that name the whole square, so the arc runs
  on across pieces, with the box's color inside and the box around it
  (or nothing) outside. A deeper box's span inside a parent's square
  stays plain. Pieces crossing the text area's edge are clipped like
  any quad. No bottom corners on the last drawn row while the document
  goes on (the block's end gap lies below), no left corners when the
  view is scrolled sideways past the block's indent, and none on a box
  narrower than two radii.
- Since change
  [147](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/147-code-block-vertical-padding.md) the rows
  of a view with code blocks leave gaps a quarter line high where
  blocks start and end ([editing-model.md](editing-model.md#editor-state)).
  `Screen` keeps each drawn row's top (`ys`, prefix sums of rows and
  gaps from the top padding), the gap above it split into units of
  blocks ending, of the separator between siblings and of blocks
  starting (`gaps`, none above the first row) and
  the row above the first (`above`); it draws rows while their top
  lies in the area. Every row-to-pixel site goes through it: text runs
  split at each gap, gutter numbers and dashes, the current line,
  cursors, selections, search hits, diagnostics, inline changes,
  conflicts, virtual row backgrounds, labels, the caret (popups and
  the IME area), and hit tests (`Drawn::row`: a gap hits the row
  below it). Diff and conflict bars end at the bottom of their last
  row, not across the gap after it. Highlights cover their rows, not
  the gaps. The scrollbar still counts rows.
- The tints are cut into slices: each gap unit, then each row. A gap
  unit shows the blocks covering the rows on both sides; of the
  blocks ending above it (top units) or starting below it (bottom
  units), the outermost as many as the units reach, so an outer box
  shows past an inner one on a shared boundary. The separator unit
  between siblings (change
  [153](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/153-sibling-block-gaps.md)) shows only the
  blocks covering both sides: the parent's tint, or the background
  between top-level blocks, so siblings read as two boxes on their
  parent and round their corners at it. A box's corners round
  where it enters or leaves the slices, across as many slices as the
  radius reaches. The code blocks asked for start at the
  line above the first row, so blocks ending there take their units.
- In the focused view a dashed rule 2 px wide in `code-block-scope`
  ends one pixel left of the cursor block's left edge, so it never
  covers text (change [169](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/169-code-block-rule-outside.md);
  was one pixel inside): a nested block's rule lies on its parent's
  tint, and a block whose edge is the text area's (indent 0, or cut off
  scrolled sideways) has it in the gutter's last cell, the gap between
  the diff column and the text, which the rule's clip takes in (none in
  the git log, whose gutter is the graph). One dash
  per drawn row, three quarters of a line high and an eighth of a line
  down (change [153](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/153-sibling-block-gaps.md); was
  half a line, a quarter down), so the dashes stay put while
  scrolling. Its rows are the block's drawn rows, so the `if` block's
  rule stops above `} else {`.
- The UI test harness turns blocks off so earlier scenes stay as
  drawn; `Case::code_blocks()` turns them on.

The 4K bench frame (`querion-bench` `frames`, CPU only, medians,
2026-11-15): `code_blocks_4k` 580 µs off, 617 µs on;
`code_blocks_key_4k`, a key in a 100 000-line nested file, 692 µs
off, 801 µs on (the editor's block lookup on a cache miss 41 µs, of
it the tree walk 25 µs).
With gaps (change 147, 2026-11-18, runs alternated with the tree
before 146): `code_blocks_4k` on 707–739 µs against 666–805 µs
before, within noise; `code_blocks_key_4k` on 1.05–1.24 ms against
0.85 ms before. A key changes the text, so the block edges are looked
up again and the scroll and screen walks read a gap per row.

Since change [138](../plans/glyph/138-inline-virtual-text.md) a
pane draws the document's inlays
([editing-model.md](editing-model.md#editor-state)) inside its line
rows. `Screen::new` takes the drawn lines' inlays from
`Editor::inlays` and gives each line row an `InlayMap` (`querion-ui`
`inlay_map`) of those it shows: at a wrapped row's edge an inlay
shows on the row of the char it sticks to, past the content end on
the last row; none in the git log and on conflict marker lines. The
row's shaped line is its text with each inlay's text put in before
its char (`insert_inlays`: syntax colors move with their chars, a span
an inlay falls inside goes on after it, a text inlay takes its role's
color, a swatch's two spaces draw clear), so horizontal scroll and the
widest row count them. The map turns a row's char offsets into shaped
ones: `Row::x` is a char's left edge after the inlays before it,
`x_end` the right edge of the char before, before the inlays there,
and `x_caret` where typing goes (after `Before` inlays, before `After`
ones). So a selection, search hit, underline or inline change across
an inlay is one quad under it, one ending at an inlay stops before
it, the block on the char after an inlay starts after it and never
covers one, and the insert bar at an inlay's char goes by its
affinity; diagnostics after a line go after its inlays. A text inlay
draws on a `RoundBox` in `inlay-background` 2 px inside its row,
radius 3; a swatch is a square of 70 % of its no-break space's width
centred in it, its color made opaque on a 1 px `separator` border so
`#0000` and colors close to the background show. Shaping across an
inlay is split: `->` with an inlay between is no ligature. The 4K
scroll frame (`virtual_rows`, medians, 2026-11-23, run after master's
build): 454 µs without inlays against 549 µs before, 561 µs with
blocks against 559 µs, within noise; 881 µs with four inlays on every
line (`scroll_frame_4k_inlays`); a 10 000-char line with 1 000
swatches set anew and shaped each frame 295 µs
(`long_line_swatches_frame_4k`).

Color swatches (change [139](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/139-color-preview.md))
are the first inlays a feature gives: a swatch before each color in
the text and each color the language server reports
([editing-model.md](editing-model.md#editor-state)). Finding them for
a 200-row view of a 100 000-line CSS file with two colors on every
line (`virtual_rows`, medians, 2026-11-23): 88 µs after a wheel notch
(`color_swatches_notch`, only the lines it brings in are scanned), 111
µs after a typed char (`color_swatches_edit`, only the lines it
touches scanned again), the take of requests included.

### Gutter

`Gutter::new(view, focused)` (change
[046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md)), drawn by
`Panes` left of each text area, as tall as it, filled with
`gutter-background` in every pane, focused or not (change
[145](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/145-gutter-style.md)). From the left: 8 px,
the sign cell (one cell, always there, so a first diagnostic or mark
does not move the text), one cell of gap, the number column, one cell
of gap, a 4 px diff column (change
[061](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/061-diff-signs.md)), one cell of gap: width
`8 + cell × (number cells + 4) + 4`. The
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
severity color (`gutter::signs`), else a mark whose primary cursor
is on the line (`Editor::marks_on(document, lines)`, `a`–`z` before
`A`–`Z`, the first wins) draws its letter in `mark`. A mark of a
closed document has no sign until the document opens again. The diff
column draws the document's git changes as quads in the layer's
`under` group (`Changes::hunks_in(lines)` over the visible lines): an
added or changed hunk a 3 px bar over its lines in `diff-added` or
`diff-changed`, a deleted one a 3 × 8 px bar centred on the line
boundary it sits on in `diff-deleted`; filled when unstaged, at half
alpha when partly staged, a 1 px outline when staged. Marks are
clipped to the gutter, so a hunk starting above the view shows no top
edge. With `line-numbers = "off"` the number column and its gap go:
8 px, the sign cell, one cell, the diff column, one cell
(`8 + cell × 3 + 4`).
Virtual rows (change 064) have no number and no sign; a run of
numbers breaks around them, so each number sits at its line's row.
With `git` on, a merge conflict of an unmerged file (change
[071](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/071-git-conflicts.md),
[git.md](git.md#conflicts)) gets a 3 px `conflict` bar over all its
lines, marker lines included, drawn over the hunks' marks there; with
`git_diff` off there is no column and no bar. A
hunk's mark covers the blocks between its lines and ends above the
block of the line after it; a deletion's mark sits above the block
on its boundary. With the inline changes shown, a hunk's old rows get
a `diff-deleted` bar over them in the diff column, by the hunk's
stage as above, and `-` in `diff-deleted` right aligned in the number
column (none with numbers off); a deletion's 8 px mark gives way to
that bar. Against the index the bars are at the old rows of the hunks
against the index, unstaged; the marks stay on the hunks against
`HEAD`, and a deletion's mark gives way only to a bar on its line.

### Git log

Change [059](../plans/glyph/059-git-log-view.md). For the
[git log](editing-model.md#git-log) document (`gutter::log_of`) the
gutter is the commit graph instead of signs and numbers: 4 px, 14 px
per lane for the widest row loaded (12 lanes at most), 4 px
(`graph::width`), on `gutter-background` like any gutter. `graph::draw` turns each visible whole row's
`querion_git::Row` into shapes (`render.md`): a segment is a straight
2 px line within its half of the row (top to middle, middle to bottom,
or through), an S-curve when it changes lane; a `Down` cut is a line
from the middle ending in a chevron, an `Up` cut a chevron above the
middle with the line from it, a `Fade` a line to the bottom at 25 %
alpha. Dots go after every line: a 4 px disc, a merge a ring over a
`gutter-background` disc, `HEAD` a 5 px disc over a 7 px
`gutter-background` disc.
Colors are `git-lane-<index + 1>`; lines whose edge and dots whose row
are off the ancestry of the primary cursor's commit
(`Editor::git_log_highlight`) take 35 % alpha. `EditorPane` colors a
log line's refs in `background` and its author, date and hash in
`status-inactive-foreground`, and draws a `RoundBox` under each ref
(2 px around it, radius 4) in `git-head`, `git-branch`, `git-remote`
or `git-tag`; a block cursor is drawn again as a box over the badges.
Shapes are not clipped, so only whole rows are drawn. The tab and the
status line show the document's name. Scene snapshots cover a linear
history with badges, a fork and merge, the dimmed ancestry, a cut and
13 branches; `tests/png/graph_2.png` is one gutter at scale 2.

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
`scrollbar-hit`, then with `git` on merge conflicts in `conflict`
(change [071](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/071-git-conflicts.md)), then with
`git_diff` on the git changes in their kind's color, a conflict or a
hunk ticking every pixel row its lines fall on (change 061); hits only for the view's document and not while they
are provisional. The tick list is built once per (view, document
version, `Hits::serial()`, `Document::git_conflicts_serial()` with
`git` on, `Document::git_changes_serial()` with `git_diff` on, blocks generation, total, height) and kept in `Panes`'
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
`status-inactive-foreground`, as is a panel's preview document (change
080) until it turns ordinary. Since change 080 the bar spans the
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
hits and jump labels work as on any line. The separators are not dimmed:
a color span each cost a 4K frame about 0.5 ms more.
`GridHeader` is a row of its own (line height plus 4 px) under the
breadcrumbs, on `background` with a 1 px `separator` line under it,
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
position. The breadcrumbs show the connection and the statement's
first line, a crumb without an icon (`NOT_A_SYMBOL`) a click on which
opens nothing.

### Breadcrumbs

Change [140](../plans/glyph/140-breadcrumbs.md)
(`querion-ui/src/breadcrumbs.rs`, `Header`), the top row of every pane
of `Panes`, on `background`, 8 px padding at the left, as barbecue.nvim,
VS Code and Zed. `Editor::breadcrumbs(view)` gives what it shows
(`Breadcrumbs { dirs, file, icon, modified, read_only, symbols }`,
[editing-model.md](editing-model.md#breadcrumbs)): the directories down
to the file (from the project root, else `~`, else `/`), each a part in
`status-inactive-foreground`; the file's type icon in its
`file-icon-*` color (none with `icons = false` or without a path) and
its name in `foreground` with ` ` and the modified and read-only marks
as the status bar (`[scratch]`, `commit`, a generated document's name);
then the symbols holding the view's primary cursor, outermost first,
each its kind icon (`Icon::Symbol`, the kind's `[syntax]` color through
`symbols::kind_capture`, the two-letter tag with `icons = false`) and
its name in `foreground`. Between every two parts `Icon::Crumb`
(`cod-chevron_right` U+EAB6, `›`) in `status-inactive-foreground` with
a cell each side. `breadcrumbs = "file"` leaves out the directories,
`"symbols"` the file too; the row stays when it is empty, so the text
does not move when the cursor leaves every symbol. A view without
focus draws the whole row, icons included, in
`status-inactive-foreground`.

`lines` pushes the separator, `…`, each directory, the file's icon,
name and marks, and each symbol's icon and name as lines of their own;
`render` fits them from their shaped widths (`breadcrumbs::fit`, pure
over `Widths`): outer directories go first, outermost first, behind one
`…` part; then outer symbols, the innermost kept, behind one `…`; then
the file name is cut at its left after `…` (the marks stay), down to
`…` alone; then the innermost name is cut at its right before `…`.
A cut falls where a grapheme starts (`cut_start` / `cut_end` over the
line's `Carets`) and is drawn by clipping the shaped line, so it costs
no shaping. `render` keeps each part's x span; the part under the
pointer (`Component::hover`, kept in `Panes`) is drawn in `foreground`
on a `current-line` quad.

`Minibuffer` (since change 022): one row under the panes, line
height plus 4 px, on the window background. While a prompt is open it
shows the label (`:` or the quit question) and the input with a 2 px
bar caret in the cursor color; otherwise the editor's message, until
the next key; otherwise the diagnostic under the primary cursor (change
034): `error: <first line of the message> (<source> <code>)`. A line wider than the row moves left so the caret stays
at the right edge. `caret` returns the bar while a prompt is open and
`EditorPane::caret` returns `None` then, so the input method's popup
follows the prompt. In a window shorter than two rows the minibuffer
row takes the space and the status bar gets none. Since change
[115](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/115-linked-windows.md), with two or more linked
windows ([editing-model.md](editing-model.md#windows)) its right end
shows `Icon::Windows`, a space and `N/M` (this window's number in
opening order and the count; `[N/M]` with `icons = false`) in
`status-inactive-foreground`; the line, caret and scroll are cut before
it (`Minibuffer::indicator`). With one window nothing is shown.

### Loader

Change [192](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/192-activity-loader.md). At the right end
of the minibuffer, left of the linked windows' indicator, in every
window and over everything, since nothing covers that row and no key
clears it: a spinner, the label of the oldest running activity, its
seconds from 3 s on and `+N` for the others (`◌ opening main.rs  4s
+1`), the label in `status-foreground`, the rest in
`status-inactive-foreground`. It shows once an activity ran 300 ms
(`LOADER_DELAY`) and then for at least 500 ms (`LOADER_HOLD`); work
that starts as the shown one ends follows without a gap. Before every
activity come, without a delay or a hold, a question of ssh that cannot
open (`<host> asks a question, close this to answer`) and a host that
does not answer, in `diagnostic-warning`
([remote.md](remote.md#connection)). It takes at most half the row, its
label cut with `…`; with a prompt open it is the spinner and the
seconds, in a row too narrow for that nothing. The message, prompt and
caret are cut before it. What runs is in
[concurrency.md](concurrency.md).

Since change [193](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/193-lsp-progress.md) the work
language servers tell of comes after Querion's own, whichever is older:
`rust-analyzer: Indexing  3/41 (core)  7%`. A request shows with the
oldest work of its document's servers as one entry, counted once and
with the request's seconds: `definition: Initializing JS/TS language
features…  12s`; before that work runs 300 ms and once it ends the
request is alone, once the request ends the work is.

The spinner (`spinner.rs`) is a ring of 8 dots drawn as quads, the head
bright and the tail fading, the same with `icons = false`.
`FrameInput::spinner` is its step, from the binary's clock. While one
shows, the focused window draws a frame every 100 ms, the others when
the text changed; a frame costs what one without it costs
([render.md](render.md#profiling), `loader_4k`).

Views that stay empty say so after 300 ms (`Editor::tick_activities`):
a picker or explorer without rows `loading…`, a preview without text
`loading…`, a pane waiting for a restored file `opening <name>…`
dimmed. Its status line names the file at once.

### Picker

`Picker` (change [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md)): last in
the stack, an `Overlay`. While `Editor::picker()` is open: a box
centered in the fill area, 80 % of its width and 80 % of its height
(change [158](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/158-picker-box-style.md)): a rounded
box (8 px radius, as code blocks) in `border` with one inset
by 1 px (7 px radius) in `picker-background` over it, both drawn
through the shared `RoundedBox` as quads with `Corner`s whose transparent outside lets what lies under
the picker show past the arcs. Row highlights (selection, the
preview's current line and hits) are clipped to the inset box, so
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
`PickerKind::hints()`, `ret open  C-v/C-s split  tab mark  A-p
preview`, but on a git status group's header its group's keys, change
[201](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/201-git-status-groups.md)) in the status text color, cut at the right with
`…`; it takes one row when the box has more than one. When
`Editor::picker_shows_preview()` and the box has at least 80 cells, the
list takes the left 45 % of them (rows and selection color end there),
a separator column with a 1 px line in `separator` follows, and the
preview pane takes the rest under the input row: its title in the
status text color, then for a text each line's number (right-aligned,
at least three cells, the row's line in `line-number-current`, others
in `line-number`), a space and the line cut to the pane's cells, in
syntax colors (`PreviewBody::highlights`, long lines left plain as in
panes); the row's line on `current-line`, its range on `search-hit`
(from the shaped line's carets); a plain text's lines cut with `…`; a
message in the status text color; while a closed file is read nothing
under the title, from 300 ms on `loading…`.
`caret` returns the bar while a picker is open and `EditorPane::caret`
returns `None` then, so the input method follows the query. The
picker's state (query, items, ranking, selection, scroll) lives in
`querion-editor` ([editing-model.md](editing-model.md#pickers)).

Since change [079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md) a column can
be `inline`: its cell is drawn just before the next column's cell with
no gap, and the two are cut and padded as one inside the next column's
width, so a tree's guides indent each row by its own depth. A column
can be right-aligned (padded before its text). `CellStyle::Kind { kind,
dim }` draws the symbol kind's icon (`Icon::Symbol`) with icons on,
else its two-letter tag, in the theme's `[syntax]` color of the kind's
capture (`symbols::kind_capture`, the foreground without one), or the
status text color when `dim`; `Fold { open }` draws `cod-chevron_down`
U+EAB4 / `cod-chevron_right` U+EAB6 (`▾` / `▸` with icons off) and
`Folded` `cod-ellipsis` U+EA7C (`…`), both in the status text color;
`Struck` chars get a 1 px line in the text color at 55 % of the row's
height across them (from the shaped line's carets), drawn over the
text. `CellStyle::Guides { context }` holds a tree row's guide parts
(`Cell::guides`), two spaces each in the text, drawn as lines (see
[tree guides](#tree-guides)) in `tree-guide`, at 50 % alpha on a
context row. The symbol outline's rows are guides, fold marker, icon
and name inline, then the folded
mark, the detail (status text color, fill, cut at the right) and the
one-based line (status text color, right-aligned); a context row's
icon and name are dim. Its count reads `[no kind <tag> · ]<matched>/
<symbols>[…] · lsp` (or `syntax`). The git status tree's rows (change
[161](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/161-git-status-tree.md)) are laid out the same:
guides, fold marker, icon and name inline, the folded mark (a header's
file count before it, dim), a rename's old path (status text color,
fill, cut at the left) and the change letter (right-aligned, at most
two cells). Its icon column is an inline icon column
(`Column::inline_icon`): the `CellStyle::File` icon is drawn with a
space after it with icons on and counts as `INLINE_ICON` (2) cells in
the next column's width; with icons off a folder has no `▸`, the fold
marker standing for it, and a file nothing. A folder's name is in
`explorer-dir`, a context row's dim. A header (change
[201](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/201-git-status-groups.md)) is a section bar: a
`RoundedBox` (4 px radius) in `picker-group` 1 px in from each side of
its row inside the inset box, drawn before the selection so a selected
header shows the selection color; on it `CellStyle::GroupIcon`
(`Icon::Group`, the group's codicon in its color with a space after it
with icons on, nothing with icons off), the `CellStyle::Group { group,
dim }` name in the group's color (`diff-deleted`, `diff-added`,
`diff-changed`, the status text color; dim as a context row) and the
count. A header not in the first row slot has a 1 px `separator` line
along its top edge. The pinned header (`Picker::pinned_header`) is
drawn in the first slot in place of the row there, with the line along
its bottom edge; the editor keeps the selection out of that slot, and
`Editor::click_picker` maps a click on it to the header
(`Picker::row_in_slot`), so `Hit::Picker { row }` stays the slot. The outline is drawn in the
centered box with its preview pane, as every picker (change
[110](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/110-outline-centered-picker.md); 079 docked it
at the right without a preview). The workspace symbol rows are the
icon and name inline, the container (fill, status text color) and
`<path>:<line>` (right-aligned, cut at the left), in the centered box
with its preview.

Since change [082](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/082-picker-grep-and-prefixes.md)
the input row starts with the picker's title when it has one
(`Picker::title()`, `TitlePart { text, on }`): grep's `Grep` and its
option tags `.*` `Aa` `ab`, each in `picker-match` when on and in the
status text color when off, or `Grep "<text>"` (the text in the status
text color) once frozen; `Go to line` and `Prefixes`; the kind's name
when a file picker prefix opened it. Two spaces follow, then the
prefix char and a space in place of `> ` when a prefix opened the
picker, then the query; the caret counts from there. A note
(`Picker::note()`) takes the count's place: grep's `<matches>[+] in
<files> files`, a pattern error, go to line's range or hint. In a
ranked kind a field filter naming no column puts `unknown column
%<name>, columns: <names> · ` before the count. Grep rows are the path
(cut at the left), `<line>:<col>` (status text color) and the line
(cut at the right); each cell's `hits` are drawn in `picker-match`
like matched chars, so the found range shows whatever the query.

Since change [160](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/160-file-type-icons.md) the rows
whose cells name a file start with an icon column (`Column::icon()`,
one `CellStyle::File(FileIcon)` cell, not matched): Files, Buffers,
Jumps, Locations (references, definitions, …), Marks (after the
letter), Grep and Git status (after the two letters). With `icons =
true` the column is one cell wide (`picker::layout(…, icons)`) and
`cell_text` draws the file type's icon ([icons](#icons)) in its
`file-icon-*` color; with `icons = false` the cell's text is empty, so
the column takes no room and no gap and the rows read as before. The
Projects picker has an inline icon column before its path (change
[177](../plans/glyph/177-recent-remote-projects.md)): empty for a
local project, `CellStyle::Remote` for one on an ssh host, drawn as
`Icon::Remote` and a space with icons on and as nothing with them off.

The same component draws the explorer (change
[073](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/073-file-explorer.md),
[editing-model.md](editing-model.md#explorer)) while no picker is open,
with the picker's box, rows (`row_text` over `EXPLORER_COLUMNS`),
preview, hint row and geometry. The top row is the path bar: the
directory with `~` for home split by ` › `, earlier segments in the
status text color and the last in the text color (the renderer has no
bold), cut from the left with `…`; on the right `deep · ` in the deep
search, then `<matched>/<total>` and `…` while listing or ranking.
Under it the filter row `/ <query>` while a filter is typed or kept,
with the caret while typed. In place of the rows: the key list after
`?` (keys in `picker-match`), `empty` or `cannot read <dir>: <error>`
in the status text color. The hint row is `EXPLORER_HINTS`.

A row's cells (change
[113](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/113-explorer-git-status.md)): the entry's icon
cell (change [160](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/160-file-type-icons.md),
`CellStyle::File`): with `icons = true` `cod-folder` in `explorer-dir`
for a directory and the file type's icon in its `file-icon-*` color
for a file, in the deep search's rows too; with `icons = false` `▸`
for a directory in `explorer-dir` and nothing for a file. Then the
name, a symlink's target, the git
state (one cell, `CellStyle::Git`), `●` or `●+`, the error and
warning counts. The git cell is the state's codicon with `icons =
true` and its letter with `icons = false` (`cell_text` swaps it, as
for a kind's tag); it and the name take the state's color, the name
of a directory included (its icon keeps its color): `diff-changed`
for changed and renamed, `diff-added` for added, the status text
color for untracked, `diff-deleted` for deleted and conflicted. A
column whose cells are all empty takes no room, so the git column
shows only when a row has a state.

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
- with a project open (`Editor::current_project()`, change
  [176](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/176-dashboard-current-project.md)), the
  project line, centred on its own: `cod-folder` and a space with
  icons on, the root as the project rows show it in the text color,
  then, once its `HEAD` is read and the root is in a repository, two
  spaces, `cod-git_branch` and a space with icons on and the status
  line's `HEAD` label (`main`, `(1a2b3c4)`, `(no commits)`) in
  `git-branch`. In a remote Querion, until its project is known,
  `Editor::connection_line` stands there instead (change 192):
  `connecting to <host>…`, or in `diagnostic-error` why there is no
  connection and `; :ssh_reconnect tries again`, cut at the right.
  It is not a row: no key, selection or pointer hit.
  Too wide, the branch part goes first, then the root is cut from the
  left after a `…`. The path shows at once and the branch when its
  read lands, so nothing moves;
- a blank line, then the menu rows, then, with projects, a blank line,
  `Recent projects` in the status text color and the project rows,
  each label after `cod-folder` and a space with icons on (change
  075; dropped when the window leaves the label two cells or less), or
  after `cod-remote` for a project on an ssh host (change
  [177](../plans/glyph/177-recent-remote-projects.md)).

A row is its key in `picker-match`, two spaces, its label padded to
the longest label, two spaces and its keys in the status text color.
The rows' column is centred as a block; a label wider than the window
allows is cut from the left after a `…` (paths keep their end); a
remote label keeps its `ssh://` authority and the `/` after it and
cuts its path from the left after them (`ssh://box/…/app`,
`cut_target`), unless the authority leaves no room. The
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
| Status bar: a language server in trouble (change 194) | `cod-error` U+EA87 | `LSP!` |
| Dashboard, before each recent project and the open project | `cod-folder` U+EA83 | nothing |
| Database panel (change 187): connection, schema, folder, table, view, routine, column, index, key, trigger | `cod-database` U+EACE, `cod-symbol_namespace` U+EA8B, `cod-folder` U+EA83, `cod-table` U+EBB7, `cod-eye` U+EA70, `cod-symbol_method` U+EA8C, `cod-symbol_field` U+EB5F, `cod-list_ordered` U+EB05, `cod-key` U+EB11, `cod-symbol_event` U+EA86 | nothing |
| Dashboard, before the open project's branch (change 176, `Icon::Branch`) | `cod-git_branch` U+EC6F | nothing |
| Dashboard and project picker, before a recent project on an ssh host (change 177, `Icon::Remote`) | `cod-remote` U+EB3A | nothing (the label starts with `ssh://`) |
| Completion kind | VS Code's codicon per LSP `CompletionItemKind` (`Icon::for_kind`) | the two-letter tag of `completion::kind_tag` |
| Symbol kind (change 079) | VS Code's codicon per LSP `SymbolKind` (`Icon::Symbol`; null takes `symbol_boolean` U+EA8F, `symbol_null` not being in `glyphnames.json` 3.5.1) | the two-letter tag of `symbols::kind_tag`, `??` unknown |
| Outline and git status fold marker, folded row | `cod-chevron_down` U+EAB4, `cod-chevron_right` U+EAB6, `cod-ellipsis` U+EA7C | `▾`, `▸`, `…` |
| Breadcrumbs separator (change 140, `Icon::Crumb`) | `cod-chevron_right` U+EAB6 | `›` |
| Minibuffer, linked windows (change 115, `Icon::Windows`) | `cod-multiple_windows` U+EB23 before `N/M` | `[N/M]` |
| Explorer and file picker rows (change 160, `Icon::File(FileIcon)`): directory, file of a known type, any other file | `cod-folder` U+EA83 in `explorer-dir`; the type's Seti-UI icon (`dev-rust` U+E7A8 for `Cargo.toml` and `Cargo.lock`) in its `file-icon-*` color; `cod-file` U+EA7B in `file-icon` | `▸`; nothing; nothing |
| Explorer git state (change 113, `Icon::Git`): changed, renamed, added and untracked, deleted, conflicted | `cod-diff_modified` U+EADE, `cod-diff_renamed` U+EAE0, `cod-diff_added` U+EADC, `cod-diff_removed` U+EADF, `cod-warning` U+EA6C, in the state's color | `M`, `R`, `A` and `?`, `D`, `U` |

`FileIcon::for_name(name, is_dir)` in `querion-editor`
(`file_icon.rs`) picks a file's type: a directory is `Folder`; a file
goes by its last path part's exact name (`Cargo.toml`, `Cargo.lock`,
`go.mod`, `go.sum`, `.git`, `.gitignore`, `.gitattributes`,
`.gitmodules`, `Dockerfile`, `Containerfile`, `.dockerignore`,
`compose.yaml`/`.yml`, `docker-compose.yaml`/`.yml`, `Makefile`,
`makefile`, `GNUmakefile`, `.env`, `.editorconfig`), then a `LICENSE`,
`LICENCE`, `COPYING` or `README` prefix, then its last extension in
any case (a dotfile's name after the dot counts as one), else `File`.
It runs per row (grep can list tens of thousands) without allocating.
`FileIcon::color()` gives the color group (`FileColor`, one
`file-icon-*` key each; none for the folder).

| Files | Seti-UI icon | Color key |
|---|---|---|
| `.rs`; `Cargo.toml`, `Cargo.lock` | `seti-rust` U+E68B; `dev-rust` U+E7A8 | `file-icon-rust` |
| `.toml`, `.ini`, `.conf`, `.cfg`, `.env`, `.editorconfig` | `seti-config` U+E615 | `file-icon-config` |
| `.yaml`, `.yml` | `seti-yml` U+E6A8 | `file-icon-config` |
| `.json`, `.jsonc`, `.json5` | `seti-json` U+E60B | `file-icon-json` |
| `.md`, `.markdown`; `README*` | `seti-markdown` U+E609; `seti-info` U+E66A | `file-icon-markdown` |
| `.sh`, `.bash`, `.zsh`, `.fish` | `seti-shell` U+E691 | `file-icon-shell` |
| `.py` | `seti-python` U+E606 | `file-icon-python` |
| `.js`, `.mjs`, `.cjs` | `seti-javascript` U+E60C | `file-icon-javascript` |
| `.ts`, `.mts`, `.cts`; `.tsx`, `.jsx` | `seti-typescript` U+E628; `seti-react` U+E625 | `file-icon-typescript` |
| `.vue` | `seti-vue` U+E6A0 | `file-icon-vue` |
| `.html`, `.htm` | `seti-html` U+E60E | `file-icon-html` |
| `.css`; `.scss`, `.sass` | `seti-css` U+E614; `seti-sass` U+E603 | `file-icon-css` |
| `.c`, `.h`; `.cpp`, `.hpp`, `.cc`, `.cxx`, `.hh` | `seti-c` U+E649; `seti-cpp` U+E646 | `file-icon-c` |
| `.go`, `go.mod`, `go.sum` | `seti-go` U+E627 | `file-icon-go` |
| `.lua` | `seti-lua` U+E620 | `file-icon-lua` |
| `.php` | `seti-php` U+E608 | `file-icon-php` |
| `.sql`, `.psql`, `.mysql`, `.pgsql`, `.ddl`, `.dml` | `seti-db` U+E64D | `file-icon-config` |
| `.git`, `.gitignore`, `.gitattributes`, `.gitmodules` | `seti-git` U+E65D | `file-icon-git` |
| `Dockerfile`, `Containerfile`, `.dockerignore`, `*.dockerfile`, compose files | `seti-docker` U+E650 | `file-icon-docker` |
| `Makefile`, `makefile`, `GNUmakefile`, `*.mk` | `seti-makefile` U+E673 | `file-icon-make` |
| `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.ico`, `.bmp`; `.svg` | `seti-image` U+E60D; `seti-svg` U+E698 | `file-icon-image` |
| `.zip`, `.tar`, `.gz`, `.xz`, `.zst`, `.7z`, `.bz2`, `.tgz` | `seti-zip` U+E6AA | `file-icon-archive` |
| `.lock` other than `Cargo.lock` | `seti-lock` U+E672 | `file-icon-lock` |
| `LICENSE*`, `LICENCE*`, `COPYING*` | `seti-license` U+E60A | `file-icon-license` |
| anything else (`.txt`, `.log`, …) | `cod-file` U+EA7B | `file-icon` |

Every icon takes one cell (the text system scales the icon face to the
cell width), so the gutter's sign cell and the char-counted widths of
menus and tabs hold. Mark letters in the gutter, the picker's marked
`●` and typographic marks (`…`, `•`, `│`, `─`) stay text.

### Tree guides

Change [202](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/202-drawn-tree-guides.md). The picker
trees' guides and the inline diagnostics' connectors are lines, not
box-drawing text: the editor gives each row its parts
(`querion_editor::Guide`: `Through`, `Past`, `Middle`, `Last`) over
spaces of its text, and `guides::Pen` draws a part from the shaped
line's carets of its two cells, as the git log's graph is drawn from
its rows. The line runs down the middle of the first cell, one logical
pixel wide rounded to whole physical pixels, its edges on physical
pixel edges (`Frame::scale`); `Through` takes the full row height so
the lines of rows above and below join, `Middle` adds a line from its
middle to a pixel short of the second cell's end, `Last` turns from
the top into that line with a 4 px quarter circle (a `Shape::Curve`),
`Past` draws nothing. Straight lines are cut to the list or the pane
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

- `Picker`: while a picker is open, over its box `Hit::PickerPreview`
  on the preview pane, else `Hit::Picker { row }` with the list row
  under the point among those shown (`None` off the rows), which take
  the pointer from what is under it; elsewhere it lets the panes
  answer (the binary closes the picker on a click there, change 081).
  While the explorer is open the same, with `Hit::Explorer { row }`
  (`None` on the path bar, the filter row and the key list, change
  073).
- `Popup`: `Hit::Popup` over any box it drew (change 050).
- `DashboardBox` (change 053): while the dashboard shows, the whole
  panes' area is `Hit::Dashboard { row }`, `row` the index into
  `Dashboard::rows` of the row box under the point (the selection's
  box), `None` between rows; the panes under it get nothing. A click
  on a project row switches to it, a `ctrl`+click opens it in a new
  window (change 157).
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
  separator or empty space is `Hit::None`. Before them the
  breadcrumbs row (change 140): `Hit::Breadcrumb { view, part }` over
  a part's span, `part` a `BreadcrumbPart::{Dir(n), File, Symbol(n)}`,
  a `…` standing for the innermost part it hides; between parts
  `Hit::None`. The binary calls `Editor::click_breadcrumb`, scrolls
  the view on a wheel over the row as over its status line, and
  passes every pointer move's hit to `Compositor::hover` (and
  `Hit::None` when the pointer leaves the window), drawing again when
  the hovered part changed. A virtual row (change 064)
  in the text or the gutter is `Hit::Virtual { view, line, index }`;
  a click there puts the cursor at the start of `line` (the text's
  end after the last line), and a drag over it counts as that point.
  With wrap on (change 125) a point maps to its drawn row's slice;
  right of a row that is not its line's last, it hits the row's last
  grapheme, and the gutter beside any row of a line hits that line.
  A pane whose view changed document, version, `Top`, blocks
  generation, inlays generation or wrapping since it was drawn answers
  `Hit::None`, so a press between an edit and the next frame is
  dropped, not mapped through old rows. Over an inlay (change
  [138](../plans/glyph/138-inline-virtual-text.md)) the row's
  `InlayMap` maps the shaped offset back to the inlay's char, on
  either half of it; a line without inlays maps as before.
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
| `Panes` | Every view of the layout tree, each its breadcrumbs (since change 140) over a `Gutter` and an `EditorPane` with the scrollbar over its right edge, above its `StatusBar`, separators between side-by-side ones (change 039, gutter and scrollbar since 046) |
| `EditorPane` | Text of a `View`, selections, cursors, inline diagnostics, search hits; drawn by `Panes` |
| `Gutter` | Sign cell (diagnostics, marks) and line numbers left of a view's text (change 046), git diff marks (change 061); drawn by `Panes` |
| Scrollbar | Thumb sized to the visible part, diagnostic, search hit and git diff ticks (change 046, 061; `scrollbar` module drawn by `Panes`); thumb drag and track click (change 049); horizontal bar for long lines (change 124) |
| `StatusBar` | One view's status line: mode, project name (change 218), file, git branch (change 070), search hit count, position, language, encoding; file and position when unfocused. In a remote Querion (change 076, [remote.md](remote.md)) the focused view shows the host left of the right-hand segments in `status-inactive-foreground`, `connecting to <host>…` while connecting, `<host> disconnected` in `diagnostic-error` while down. The window title is `<project> — Querion`, `<project> — Querion — <host>` in a remote Querion, without the project for no project; every OS window is retitled when the project changes (change 218). A database result shows its session right of the host (change 182, [database.md](database.md#commands)): `<name> RO`, `connecting to <name>…`, or `<name> disconnected` in `diagnostic-error` |
| `Minibuffer` | Prompt line with input, or the message |
| `Picker` | Fuzzy list over the panes: files and buffers (change 037), commands (change 038); symbols later |
| `Popup` | Hover with diagnostics, the completion menu and its documentation, signature help, anchored at a document position (change 050) |
| `TabBar` | One tab per open document over the panes (change 046); click shows, middle click closes (change 049) |
| `DashboardBox` | The start dashboard over the panes: logo, version, menu, recent projects; hover selects, click runs (changes 053, 054) |
| `DockPane` | One dock (left, right or bottom, change 080): a header row on `status-background` with a tab per panel (title and count, the active one on `panel-background`, with the tab bar's 2 px `line-number-current` bar while the dock has focus), or the filter line `/ query` with a bar caret while one is typed; under it the active panel's rows on `panel-background`: indentation by depth, chevron `▾`/`▸`, severity `●` in its color, a tree row's icon dimmed (with `icons`, change [187](../plans/glyph/187-schema-tree.md)), the label (cut at the right with `…`), the detail dimmed in `status-inactive-foreground` as room allows, the right column right-aligned and never cut; the selected row on `selection` while the panel has focus, on `current-line` otherwise; filter matches in `picker-match`. Framed (change [159](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/159-panel-frame.md)) by a 1 px `border` line on all four sides, the corners towards the panes rounded by 8 px (left dock: right corners; right dock: left corners; bottom dock: top corners), the window-edge ones square; the inner fill's corners are 7 px, and header, active tab, focus bar and selected row are pushed through the inner `RoundedBox` (`rounded.rs`), so none squares off past an arc |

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
line's number, mark signs, the scrollbar thumb unfocused and focused
and its search hit ticks (change 046), the popup box and border, the
markup heading, code and link colors and the active signature
parameter (change 050), the explorer's directories (change 073), the
panel rows' background (`panel-background`, change 080), the git
log's lane colors and badge fills (`git_lanes`, `git_head`,
`git_branch`, `git_remote`, `git_tag`, change 059), the diff signs
(`diff_added`, `diff_changed`, `diff_deleted`, `Theme::diff`, change
061), the code block tints by depth and the cursor block's rule
(`code_blocks`, `code_block_scope`, change 132), the label jump's
label text, cell, preview and pairs (`jump_label`,
`jump_label_background`, `jump_label_preview`, `jump_target`, change
126), the file type icons by color group (`file_icons`, indexed by
`FileColor`, `Theme::file_icon`, change
[160](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/160-file-type-icons.md)), and
`syntax`, highlight
names to `SyntaxStyle { color, bold, italic }` (change
[149](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/149-theme-font-styles.md); Markdown's
`markup.*` names since change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md),
[config.md](config.md#themes)).
`Theme::syntax_style(name)` takes the entry of the longest dotted
prefix the table has (`function.method`, else `function`), whole;
`None` draws plain. `Theme::syntax_span(name, bytes, text)` makes the
`ColorSpan` panes, picker previews and popup code draw: the style's
color, or `text` (the foreground) when it has none, and its face
(`Face::new(bold, italic)`). Marker lines and symbol kinds take only
the color. The binary converts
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
