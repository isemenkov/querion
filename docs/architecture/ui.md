# UI (`glyph-ui`)

All UI is drawn by Glyph; no native widgets. Source: custom-drawn
research, "Custom-Drawing UI Component Architecture".

## Compositor

- A stack of layers; higher layers draw on top (editor panes, then
  status bar, then popups and pickers).
- Each frame (`Compositor::frame`, since change 015): layout, then
  every component pushes the text lines it shows, all of them are
  shaped in one `TextSystem::shape_visible` call (a run names lines of
  the last call, [render.md](render.md#text)), then each component
  renders into its own `Layer` of the `Scene`, in stack order.
- Layout: a component's `size` is `Fill`, `Height(h)` or `Overlay`.
  Fixed heights dock at the bottom, the later in the stack the lower;
  `Fill` takes the rest; `Overlay` (change
  [037](../plans/changes/037-fuzzy-picker.md)) gets that same fill area
  without taking space from it and places its own box inside, drawing
  nothing when it has nothing to show. The status bar is one line plus 2 px above and below; the
  pane gets the rest, `floor((height − 4 px) / line height)` whole
  lines. A window shorter than the status bar shows only the bar,
  clipped. A layout tree comes with splits (S25).
- Viewport height: `Compositor::viewports` gives each pane's view and
  its whole lines; the binary passes them to `Editor::set_view_height`
  before building the frame, so `glyph-ui` stays read-only. In the same
  way `Compositor::picker_rows` gives the rows the picker box has room
  for, passed to `Editor::set_picker_height` (change 037).
- Input: keyboard goes to the focused component (normally the editor
  pane); mouse events are hit-tested top layer first.
- Components return actions (`SwitchView`, `Open(path)`, …) to the
  editor instead of changing editor state themselves.

## Component trait

`size` (intrinsic size for layout), `viewport` (a pane's view and
lines), `lines` (text to shape), `render` (quads and text runs into
one `Layer`, with the lines shaped), all taking a `Frame` (window
size, line height, cell width, cursor visibility, theme). `render`
is split from `lines` because x positions exist only after the shared
shaping pass. `caret` (default `None`) gives the focused view's
primary cursor rectangle after `render`; `Compositor::caret()` keeps
the last frame's for the input method's cursor area. There is no
`handle_event` yet: the binary sends keys to `Editor::key`
([editing-model.md](editing-model.md#keymap)). The minibuffer's input
text, cursor and history live in `glyph-editor` too
(`Editor::prompt()`, [editing-model.md](editing-model.md#prompt),
change [022](../plans/changes/022-minibuffer-and-commands.md)), so
keys → line → requests are tested without a window; `Minibuffer` only
draws it. Components keep only UI state (hover); document and view
state, scroll position and prompt input included, comes from
`glyph-editor`, which `glyph-ui` reads but does not change. `EditorPane` draws the scroll position its
`View` holds.

`EditorPane` (since change 015): text from the view's top line, 8 px
left and 4 px top padding, clipped to the pane; current-line highlight
on the primary cursor's line; the search hits of the view's document
in the visible lines (`Hits::overlapping`, a binary search on the
sorted ranges) as `search-hit` quads under the selections, one-grapheme
hits included (change
[031](../plans/changes/031-search-and-replace.md)); ranges longer than
one grapheme as selection quads under the text, line by line, a selected line break
as one cell at the line end; normal-mode block cursor under the text
(the grapheme cluster's width, one `cell_width` on a line break or the
end cursor), insert-mode 2 px bar over the text; primary and other
cursors in two colors; no cursor while the blink hides it. Cursor
places come from `glyph_editor::cursor_position`, x from `Carets`. No
horizontal scroll yet: a cursor past the right edge is not shown.

Diagnostics (change [034](../plans/changes/034-lsp-foundation.md)):
the pane has a sign column left of the text for a document with a
language server or with diagnostics: one cell plus a 4 px gap, so the
text starts after it. The most severe diagnostic starting on a line
draws `●` there in its severity color (`gutter::signs`; the signs are
extra shaped lines after the text lines, one text run each). Each
diagnostic in the visible lines draws a 2 px quad at the bottom of the
line box under its text in the severity color, line by line; an empty
one, or one covering only a line break, underlines one cell. The
column is part of `EditorPane`, not a component of its own: the
compositor lays out only docked rows and the fill, so a side-by-side
`Gutter` waits for the layout tree (line numbers with S30).

`StatusBar` (since change 015): left the mode (`NOR` / `SEL` /
`INS`, `SEL` since change 027), the
file name (`[scratch]` without a path), `[+]` when the document is
modified and `[RO]` when it is read-only (change 021); right the
error and warning counts when there are any (`E2 W1`, a zero left
out, change 034), then the pending count and keys
when there are any (`2`, `g`, `3 g`, since change 016; a command
waiting for a character shows the keys that ran it, `f`, since change
028), then with search hits the hit count (change 031: `3/12` when the
primary range is the third hit, `12` otherwise, `100000+` when capped,
`…` while the hits are provisional), then with
more than one range the primary's place and the range count (`2/5`,
1-based, since change 027), then `line:column` of the primary cursor (1-based, column in graphemes),
the encoding (`UTF-8` / `UTF-8 BOM`, change 021) and `LF` / `CRLF`,
for the focused view. Since change 022 the message is in the
minibuffer row below.

`Minibuffer` (since change 022): one row under the status bar, line
height plus 4 px, on the window background. While a prompt is open it
shows the label (`:` or the quit question) and the input with a 2 px
bar caret in the cursor color; otherwise the editor's message, until
the next key; otherwise the diagnostic under the primary cursor (change
034): `error: <first line of the message> (<source> <code>)`. A line wider than the row moves left so the caret stays
at the right edge. `caret` returns the bar while a prompt is open and
`EditorPane::caret` returns `None` then, so the input method's popup
follows the prompt. In a window shorter than two rows the minibuffer
row takes the space and the status bar gets none.

`Picker` (change [037](../plans/changes/037-fuzzy-picker.md)): last in
the stack, an `Overlay`. While `Editor::picker()` is open: a box
centered in the fill area, 90 % of its width up to 120 cells and 70 %
of its height, on `picker-background`. The top row has `> ` and the
query with a 2 px bar caret, and on the right `<matched>/<total>` in
the status text color, `…` after it while files are still listed or
the rows shown are not yet ranked for the query; the query is clipped
before the count. Then as many whole rows as fit under it
(`floor((height − 8 px − line height) / line height)`), from the
picker's scroll offset; the selected row on the `selection` color,
the chars the query matched in `picker-match` (color spans of the
row's shaped line). A label wider than the row (in cells) is cut from
the left after a `…`, at a grapheme boundary, so the file name stays.
A command row (change [038](../plans/changes/038-command-palette.md))
has three columns two cells apart: the name (matched chars in
`picker-match`), as wide as the longest name among the palette's
items up to 32 cells; the keys, as wide as the longest keys up to 24
cells; the doc in the rest of the row, not drawn when no cell is left.
A cell wider than its column is cut at the right with `…`; keys and
doc are in the status text color.
`caret` returns the bar while a picker is open and `EditorPane::caret`
returns `None` then, so the input method follows the query. The
picker's state (query, items, ranking, selection, scroll) lives in
`glyph-editor` ([editing-model.md](editing-model.md#pickers)).

## Components

| Component | Shows |
|---|---|
| `EditorPane` | Text of a `View`, selections, cursors, inline diagnostics, search hits; the diagnostic sign column (change 034) |
| `Gutter` | Line numbers, diagnostic and mark signs (signs drawn by `EditorPane` until the layout tree) |
| `Scrollbar` | Thumb sized to the visible part; click and drag |
| `StatusBar` | Mode, file, search hit count, position, encoding |
| `Minibuffer` | Prompt line with input, or the message |
| `Picker` | Fuzzy list over the panes: files and buffers (change 037), commands (change 038); symbols later |
| `Popup` | Hover, completion, signature help, positioned at a document point |
| `TabBar` | Open buffers |

Splits are a layout tree of `EditorPane`s.

## Theme

Colors from the theme file named by `config.toml`'s `theme` with its
`[colors]` table over them ([config.md](config.md#themes), changes
[020](../plans/changes/020-catppuccin-colors.md) and
[032](../plans/changes/032-tree-sitter-highlighting.md)): background,
foreground, current line, selection, search hit (change
[031](../plans/changes/031-search-and-replace.md)), primary and other
cursor, status bar background and foreground, the four diagnostic
severities (`Theme::severity`, change 034), and `syntax`, highlight
names to text colors. `Theme::syntax_color(name)` takes the longest
dotted prefix the table has (`function.method`, else `function`);
`None` draws the foreground. The binary converts
`glyph_config::Colors` and the theme's syntax table into a
`glyph_ui::Theme`; `glyph-ui` does not depend on `glyph-config`, so
`Theme::default()` repeats the Mocha UI values (with an empty syntax
table) for tests and the bench, and a test in the binary keeps the two
equal.

`EditorPane::lines` asks `Editor::highlights` for the spans of the
visible lines once per frame, cuts them to each line's content and
passes them as `ColorSpan`s with the line ([render.md](render.md#text));
selections, cursors and search hits draw as before, under the text.
