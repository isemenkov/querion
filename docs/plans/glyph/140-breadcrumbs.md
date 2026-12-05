# Change 140 Implementation Plan — Breadcrumbs

Each pane gets a header row above its text that shows where the cursor
is: the file's directories, the file name with its modified mark, and
the chain of symbols holding the view's primary cursor, each with its
kind icon, `src › editor.rs › impl Editor › fn open`, as barbecue.nvim
(winbar with nvim-navic), VS Code and Zed breadcrumbs. Clicking a
symbol opens the outline with that symbol selected; clicking the file
or a directory opens the explorer there with the next part selected.
The outline opens at once from the same symbols when they are fresh.
Change
[079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md) named the breadcrumb as a later change.
Roadmap row: [docs/roadmap.md](../../roadmap.md#change-requests).
Builds on [ui.md](../../architecture/ui.md) (panes, status bar, icons,
hit testing), [syntax.md](../../architecture/syntax.md#symbols)
(Tree-sitter symbols), [lsp.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/lsp.md)
(`documentSymbol`), [editing-model.md](../../architecture/editing-model.md)
(views, windows, requests), [config.md](../../architecture/config.md).

## Scope recap

In scope:

- **Header row** (`glyph-ui`, `Panes`): every pane's area gives its top
  row (line height plus 4 px, as the status row) to the breadcrumbs,
  then the gutter and text, then the status line as today. The text
  loses one row in `Compositor::viewports`. An area too short for the
  header, one text row and the status line draws no header (the status
  line keeps its place, as today). Dock panes, pickers and the
  dashboard get none. The row is there whenever breadcrumbs are on,
  empty parts included, so the text never moves by a row when the
  cursor enters or leaves a symbol.
- **Path part**: the document's path relative to the project root;
  outside it relative to the home directory as `~/…`, else absolute.
  Directories in `status-inactive-foreground`, the file name in
  `foreground`, then a space and the modified mark (`cod-circle_filled`,
  `[+]` with `icons = false`) when modified, the read-only mark
  (`cod-lock` / `[RO]`) when read-only. `[scratch]` without a path,
  `commit` for the commit message document (as the status bar).
- **Symbol part**: after the file name, the chain of symbols whose
  range holds the view's primary cursor, outermost first, each its
  kind icon (`Icon::Symbol`, in the kind's `[syntax]` color through
  `symbols::kind_capture`; the two-letter tag with `icons = false`)
  and its name (no detail). Nothing after the file name when the cursor
  is in no symbol or the document has no symbol source.
- **Separators**: between every two parts (directories each their own
  part, as barbecue), `cod-chevron_right` U+EAB6 (`›` with
  `icons = false`) in `status-inactive-foreground`, a space each side.
- **What is shown** (`breadcrumbs` in `config.toml`): `full` (default)
  directories, file and symbols; `file` the file and symbols; `symbols`
  only the symbols (for those who keep the tab bar on); `off` no row.
- **Hover**: the part under the pointer is drawn in `foreground` on
  `current-line`, so a click target is visible; the pointer leaving
  the row clears it (UI state in `Panes`, as hover elsewhere).
- **Focus**: a view without focus draws its whole row in
  `status-inactive-foreground`, icons included, as its status line.
- **Fitting**: a row wider than the pane drops parts in this order
  until it fits, each drop leaving one `…` part in its place: outer
  directories (outermost first), then outer symbols (outermost first,
  the innermost kept), then the file name is cut at the left after
  `…` (the marks stay, as the tab bar), then the innermost symbol's
  name is cut at the right with `…`. Cuts fall on grapheme
  boundaries; widths come from shaping, as the tab bar.
- **Symbol cache** (`glyph-editor`, shared by linked windows as
  documents are): per document, the flattened symbols (as the
  outline's `Symbol`, sorted by start), their source (LSP or syntax)
  and the version they were asked on. Asked for when the document is
  first shown in a view, when its language server reports
  `documentSymbolProvider`, after a server restart, after a reload
  from disk, and 300 ms after the last text change (a deadline the
  binary waits on, as `held_deadline` / `commit_deadline`). Only for
  documents some view shows, only with `breadcrumbs` on. One ask in
  flight per document; a newer version asks again when it lands.
- **Keeping ranges right while typing**: every edit maps the cached
  ranges through its `ChangeSet` (`map_positions`, as
  `map_diagnostics`), so the path follows the cursor at once and the
  refresh only adds, removes or renames symbols.
- **Sources**: the language server's `textDocument/documentSymbol`
  when it lists them (`Features::document_symbols`), else the
  Tree-sitter `symbols.scm` query on a worker (`Request::SyntaxSymbols`);
  a failed server answer asks the tree, as the outline does. An empty
  server answer for a document with a tree asks the tree too, so a
  server still indexing (rust-analyzer answers `[]` until loaded) does
  not blank a good chain; the next refresh asks the server again. The
  answers route by `seq` to the cache instead of the outline.
- **Outline from the cache**: `open_outline` fills the picker from the
  cache at once when its version is the document's and its source the
  one the outline would ask; otherwise it asks as today. Either answer
  updates the cache, so one ask serves both.
- **Path at the cursor**: the outline's `Outline::at` logic (innermost
  symbol holding a char) moves to a function both use, walking
  `parent` links up for the chain.
- **Click** (`Hit::Breadcrumb { view, part }`), each focusing the view
  first:
  - a symbol: the outline (`open_outline`) with that symbol's name
    path selected, so its siblings, children and preview are one key
    away;
  - the file name: the explorer in the file's directory with the file
    selected (`open_explorer(dir, Some(file))`, as `space E`);
  - a directory: the explorer in that directory with the next
    directory or the file selected;
  - a `…` among directories: as the innermost directory it hides; a
    `…` among symbols: as the innermost symbol it hides.
  In insert mode a click leaves insert mode first, as a click in the
  text does, since the outline and explorer do not open in it. A file
  outside the project root opens the explorer as `space E` does there.
- **Config**: `breadcrumbs = "full" | "file" | "symbols" | "off"` in
  `config.toml`, default `full`; applied on config reload (change
  117).

Out of scope:

- File type icons before the file name: Glyph has no file icon set;
  needs its own change.
- A dropdown of sibling symbols or directory entries on click (VS
  Code): the outline and explorer the clicks open list the siblings
  with a preview, filtering and folds a dropdown would lack.
- Keyboard focus of the breadcrumbs (VS Code `focus breadcrumbs`):
  the outline (`space s`) and explorer (`space E`) are the same
  targets from the keyboard.
- Coloring the file name by its diagnostics (VS Code problem
  decorations): the status line's counts show them; its own change.
- Symbol details, custom separators or breadcrumb theme keys.

## Sources of truth

- barbecue.nvim (<https://github.com/utilyre/barbecue.nvim>): layout
  (dirname dimmed, basename, modified mark, context with kind icons,
  chevron separators), and its ellipsis of outer parts.
- nvim-navic: innermost-to-outermost chain from `documentSymbol`
  ranges.
- VS Code breadcrumbs and Zed: header per editor, on by default,
  click on a symbol to choose a symbol.
- LSP 3.17 `textDocument/documentSymbol`, hierarchical form.
- Glyph code: `glyph-editor/src/symbols.rs` (`open_outline`,
  `ask_outline`, `Outline::at`, `node_of`), `diagnostic.rs`
  (`map_diagnostics`), `format.rs` (`held_deadline`),
  `glyph-ui/src/panes.rs`, `tab_bar.rs` (fitting, cuts), `status_bar.rs`
  (marks), `icons.rs`.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment | No, core | Maintainer's answer |
| Place | A header row at the top of each pane | Each split shows its own place, as barbecue, VS Code and Zed; the status line is already full on the right and narrow splits would cut it. A row of text per pane is the cost; `breadcrumbs = false` returns it |
| Default | `full` | Breadcrumbs are on by default in VS Code and Zed; the feature is new, so no one relies on the row being text. New feature, not a changed default |
| Setting | One key, `full` / `file` / `symbols` / `off` | barbecue's `show_dirname` / `show_basename` in one value; `symbols` avoids repeating the file name shown by the tab bar and status line; string values as `tab-bar` and `line-numbers`. A boolean was the alternative and leaves those users with the row or nothing |
| Row when empty | Kept | A row that comes and goes moves the text on every cursor move in and out of a symbol |
| Empty server answer | Ask the tree | Servers answer `[]` while indexing; Glyph does not read `$/progress`, and the tree is right for every grammar with `symbols.scm` |
| Outline from the cache | Yes, when fresh | The outline opens without a round trip; costs one version check, the cache exists anyway |
| Hover | Part highlighted | Shows the row is clickable and what a click targets |
| Path base | Project root, else `~`, else absolute | Short and unique within the project; same root the explorer and pickers use |
| Symbol source | Same as the outline: server, else Tree-sitter | One behaviour for both views of the symbols; works without a server for every grammar with `symbols.scm` |
| Freshness | Map ranges through every edit, refresh 300 ms after the last change | Mapping keeps the path right on every key without a request; 300 ms keeps servers and the worker idle while typing (barbecue and navic update on `CursorHold` / text change with a debounce) |
| Cache owner | Per document, shared by linked windows | Symbols belong to the text, not the view or window; one ask serves every view and window on it |
| Fitting order | Outer directories, outer symbols, file name, innermost name | The file name and the innermost symbol say the most; barbecue and VS Code drop the outer parts first |
| Click | Symbol opens the outline on it; file and directories open the explorer there with the next part selected | Every part leads somewhere useful; reuses the picker and explorer with siblings, filtering and preview instead of a new dropdown widget; `open_explorer(dir, keep)` already selects a row |
| Colors | Existing keys: `background`, `foreground`, `status-inactive-foreground`, `[syntax]` kind colors | Matches the tab bar and outline without new theme work; themes stay valid |
| Command | None | No keyboard focus in scope; the click targets have keys (`space s`, `space E`); `breadcrumbs` and config reload switch it |
| Version bump | Next patch, untagged | New backwards-compatible feature before 1.0 |

## Files created / modified

Created:

- `crates/glyph-editor/src/breadcrumbs.rs`: `SymbolCache`, asks,
  deadline and tick, mapping through edits, `Editor::breadcrumbs(view)
  -> Breadcrumbs { path, file, marks, symbols: Vec<Crumb { name, kind,
  path }> }`, `click_breadcrumb`.
- `crates/glyph-ui/src/breadcrumbs.rs`: the header row: parts, fitting,
  `lines`, `render`, part spans for hit testing.
- `crates/glyph-editor/tests/breadcrumbs.rs`.

Modified:

- `crates/glyph-editor/src/symbols.rs`: shared innermost-symbol and
  flatten helpers; answers routed to the cache by `seq`; the outline
  filled from a fresh cache; every answer stored in the cache.
- `crates/glyph-editor/src/explorer.rs`: an entry for opening a given
  directory with a given row kept, for the clicks.
- `crates/glyph-editor/src/route.rs`, `request.rs`: the cache's asks
  through `Request::DocumentSymbols` / `SyntaxSymbols`.
- `crates/glyph-editor/src/document.rs`, `editor.rs`: the cache on the
  document, mapping on edit, asks on show, reload, server features;
  `deadline` includes the cache's.
- `crates/glyph-editor/src/lib.rs`: module and exports.
- `crates/glyph-config/src/config.rs`: `breadcrumbs` key (`full`,
  `file`, `symbols`, `off`) and docs line.
- `crates/glyph-ui/src/panes.rs`: header rect, viewports, lines,
  render, hit, hovered part.
- `crates/glyph-ui/src/hit.rs`: `Hit::Breadcrumb`.
- `crates/glyph-ui/src/component.rs`: `Options::breadcrumbs` (its own
  `Breadcrumbs` mode enum, as `TabBarMode`).
- `crates/glyph-ui/src/icons.rs`: `Icon::Crumb` (chevron / `›`).
- `crates/glyph-ui/src/lib.rs`.
- `crates/glyph/src/app.rs`: option from config, click, deadline.
- `docs/architecture/ui.md` (Breadcrumbs section, panes layout, hit
  testing), `config.md` (key), `syntax.md` and `lsp.md` (cache asks),
  `editing-model.md` (cache in the document), `CHANGELOG.md`,
  `docs/roadmap.md`, root `Cargo.toml` version.

## Phase A — Symbol cache

Cache type, asks on show, server features, reload and the 300 ms
deadline; answers routed by `seq`; empty server answers to the tree;
ranges mapped through edits; the shared innermost-symbol helper;
`Editor::breadcrumbs(view)`; the outline filled from a fresh cache.
Tested without a window.

## Phase B — Header row

`Options::breadcrumbs` and its four modes, the header rect in `Panes`,
one row less in the viewports, the row's parts, colors, focus dimming
and fitting; config key and reload.

## Phase C — Clicks and hover

`Hit::Breadcrumb { view, part }`, `click_breadcrumb` opening the
outline on a symbol and the explorer on the file or a directory, `…`
parts, focus and insert-mode handling in the binary; the hovered part.

## Tests

- Cache (`glyph-editor`): an ask on first show, none for a hidden
  document or with `breadcrumbs` off; one ask in flight, a newer
  version asks again on landing; the deadline 300 ms after the last
  change and none without changes; server answer taken, failed and
  empty server answers fall back to the tree, an empty tree answer
  empties the chain; stale answers (older version, closed document)
  dropped; linked windows share one cache.
- Outline: opens filled from a fresh cache with no request, asks when
  the cache is stale or of the other source; its answer updates the
  cache.
- Mapping: an insert before, inside and after a symbol moves, grows
  or keeps its range; a deletion spanning a symbol collapses it and
  the chain skips it.
- Chain: cursor outside symbols, in a root symbol, three levels deep,
  on a boundary (start inclusive, end exclusive, as `Outline::at`),
  each view's own primary cursor.
- Path: inside the root, outside it under home, elsewhere, scratch,
  commit document, modified and read-only marks.
- Fitting (`glyph-ui`, pure function over part widths): each drop
  step in order, `…` placement, file-name cut keeping marks, innermost
  name cut, grapheme boundaries with CJK and combining marks.
- Modes: `full`, `file`, `symbols` give their parts; `off` no row; an
  unknown value is a config error naming the four values.
- Layout: viewports lose one row with breadcrumbs on and none off,
  the same with and without a symbol at the cursor; a small area
  drops the header before the status line.
- Hits and clicks: each part's span; a symbol opens the outline with
  its path selected; the file opens the explorer in its directory with
  it selected; a directory opens the explorer there with the next part
  selected; both `…` kinds; a click in insert mode leaves it and opens
  the target; the hovered part follows the pointer and clears off the
  row.

## Definition of done

- Every pane shows the header in each `breadcrumbs` mode as scoped,
  none with `off`, switched by config reload.
- The path follows the cursor on every key; symbol changes appear
  within 300 ms of the last edit plus the source's time; a server
  still indexing does not blank it.
- Clicks and hover behave as scoped; the outline opens from a fresh
  cache without a request.
- `make ci` passes.
- Root `Cargo.toml` version raised one patch step; `CHANGELOG.md` has
  `## [x.y.z] - YYYY-MM-DD (untagged)` with an Added entry for
  breadcrumbs and the `breadcrumbs` key.
- `ui.md`, `config.md`, `syntax.md`, `lsp.md`, `editing-model.md`
  updated; roadmap row and this plan's status filled.

## Open risks to watch during implementation

- Slow servers answer `documentSymbol` late: the mapped old symbols
  stay until an answer for a newer version lands. A server whose
  symbols differ from the tree's (names, nesting) can make the chain
  change shape when an empty answer swaps the source; acceptable, and
  the next server answer swaps it back.
- Explorer from a click while a picker or prompt is open:
  `open_explorer` closes them; check the outline's folds survive as
  on a normal close.
- Request load: many splits on many documents ask once per document,
  not per view; check no ask runs on cursor moves alone.
- Frame cost: the chain is a binary search per view per frame; the
  fitting shapes a handful of short parts, cached by the line cache.
- Large files: Tree-sitter symbols take about 57 ms on 10 000 lines
  on a worker; the debounce keeps it off the typing path.
- Change 124 (horizontal scroll) and 125 (soft wrap) change pane text
  geometry; the header sits outside the text area, so neither should
  move it, but hit testing order must stay header, text, status.
- Insert mode: `open_outline` returns in insert mode; the click path
  must leave insert mode first or the click does nothing.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| File type icons out of scope ("Glyph has no file icon set") | The file's `FileIcon` before its name in its `file-icon-*` color, nothing with `icons = false`, dimmed without focus; kept with the file part when fitting | Change 160 added the icon set after this plan was written; maintainer chose to include it |
| The chain found by a binary search per view per frame | A linear scan over the cached symbols, the outline's `Outline::at` rule moved to `symbols::innermost` | Overlapping or out-of-order server ranges break a binary search; a scan of a few thousand symbols per pane is a few microseconds |
| A click leaves insert mode "as a click in the text does" | `click_breadcrumb` runs `normal_mode`; a text click keeps the mode | The plan's reason was wrong (text clicks keep insert mode); the outline and explorer still need normal mode |
| `Crumb { name, kind, path }` | `Crumb { name, kind }`; the click takes the name path from the chain at click time | The UI needs no path; one place builds it |
| An explorer entry for a directory with a row kept | `open_explorer(dir, keep)` made `pub(crate)` | It is that entry already |
| Hover state in `Panes`, set by the binary | `Component::hover(hit)` (default `false`) and `Compositor::hover`, `Panes` keeping the part; the binary passes every pointer move's hit, `Hit::None` when the pointer leaves the window | The binary reaches components only through the compositor |
| Not planned | A wheel over the breadcrumbs scrolls the view, as over its status line | A row of the pane should not swallow the wheel |
| Stale answers dropped; "a newer version asks again when it lands" | Dropped, and the text as it is asked at once on landing, not after another pause | One request is out at a time, so the pause already passed while it was out |
| Decision "Place" says `breadcrumbs = false` returns the row | The key's value is `off` | Typo in the plan; the setting is the four-value string |
| Editor tests in `glyph-editor/tests/breadcrumbs.rs`, UI tests unspecified | UI layout, mode, hit and hover tests and one snapshot in `glyph-ui/tests/scene.rs` (`mod breadcrumbs`) | `scene.rs` holds the `Case` helpers they use |
| `Editor` asks for symbols with breadcrumbs on by default | `Editor::new` keeps them off until the binary calls `set_breadcrumbs` from `config.toml`; `Options::default()` has `full` | Tests that drive the editor without a window see no extra requests; the binary always sets it |

## Status

Done in 0.11.19 (untagged). `make ci` passes (3032 tests).

| Deferred | Why | Where it would go |
|---|---|---|
| Sibling dropdown on click | Outline and explorer list siblings with more | A change when asked |
| Keyboard focus of the breadcrumbs | `space s` and `space E` reach the same targets | A change when asked |
| File name colored by diagnostics | Status line shows counts | A change when asked |
