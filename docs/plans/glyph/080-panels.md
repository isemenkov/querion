# Change 080 Implementation Plan — Panels

Panels around the editor: a left, a right and a bottom dock beside the
split tree, each holding panels as tabs, shown or hidden with one
command, sized in cells, resized with keys or by dragging the edge,
focused with the `C-w` moves that already walk the splits, and kept in
the session. Panels are core, not an experiment. Two panels land with
the docks so they do real work from day one: **Problems** (every
diagnostic of the open documents, grouped by file, live) and
**Locations** (a kept list of places sent from a picker with `C-q`,
stepped through with `] q` / `[ q`, as Vim's quickfix). The explorer,
git status, git log, outline and schema tree become panels in their own
changes on top of this one.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [ui.md](../../architecture/ui.md) (compositor layout, `Panes`,
tab bar, hit testing, theme),
[editing-model.md](../../architecture/editing-model.md) (splits and
directional focus, keymap and dispatch, pickers and `Target`, jumps and
marks mapped through edits, sessions, mouse),
[lsp.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/lsp.md) (diagnostics per document),
[config.md](../../architecture/config.md) and change
[039](039-splits.md). Settles the "Panels" and "dock" open items of
change [055](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/055-phase-5-git.md).

## Scope recap

In scope:

- **`glyph-editor`, new `dock` module**:
  - `DockSide { Left, Right, Bottom }`. `Docks` holds three `Dock {
    panels: Vec<PanelId>, active: Option<PanelId>, open: bool, size:
    u16 }`; `size` is columns for the side docks and rows for the
    bottom one, in cells, so the editor stays free of pixels as
    `Layout` is. A panel lives in exactly one dock; a dock with no
    panel is never drawn, whatever `open` says.
  - Placement on screen (drawn by the UI from this state): side docks
    take the full height between the tab-bar-free top of the window
    and the minibuffer; the tab bar, the panes and the bottom dock
    share the column between them, the bottom dock under the panes
    (Zed's and VS Code's default "contained" bottom panel). The tab bar
    names documents, so it sits over the documents only.
  - `toggle_dock(side)`: opens a closed dock (and focuses its active
    panel) or closes an open one (focus back to the last view when it
    was inside). `open_panel(kind)`: opens the panel's dock, makes it
    active, focuses it; a second call on the focused panel returns
    focus to the view (one key to go there and back, as JetBrains
    tool windows).
  - Sizes: `resize_dock(side, cells)` clamped to `[MIN, MAX]` (side
    12–200 columns, bottom 3–100 rows); `grow_dock` / `shrink_dock`
    change the focused dock (else the last focused one) by 4 columns or
    2 rows times the count.
  - `Editor::set_dock_size(side, rows, columns)` from the UI each
    frame, as `set_view_size`: 0 rows means the dock is not drawn this
    frame (window too small), and focus inside it goes back to the
    view.
- **`glyph-editor`, focus**:
  - `Editor::focus()` becomes `Focus::View(ViewId) | Focus::Panel(
    PanelId)`. `focused` stays the last focused view, so every command
    that acts on "the focused view" keeps its meaning (a `:` command
    run from a panel acts on that view). The view draws unfocused while
    a panel has focus.
  - `C-w h / j / k / l` (`jump_view_*`): from a view at the window's
    edge in that direction, into the open dock on that side (left
    dock, right dock, bottom dock below the bottommost panes); from a
    dock back to the view nearest its edge (the most recently focused
    one on that edge, as change 039's rule). `C-w w` cycles views
    only, docks are not in its cycle. `esc` in a panel returns to the
    last view.
- **`glyph-editor`, `panel` module**:
  - `Panel { id, kind: PanelKind, list: PanelList }`, `PanelKind {
    Problems, Locations }`. Each kind has a title (`Problems`,
    `Locations`), a default dock and a count shown in its tab.
  - `PanelList`: a two-level tree of groups (a file) and items (a
    place), with expanded groups, a selection, a scroll offset and an
    optional filter query. The rows shown are the groups and the items
    of expanded groups, filtered by the picker's fuzzy ranking
    (`picker::rank` with `Config::DEFAULT` over 081 `Item`s whose
    matched cells are the item text and its file name); a group shows while any of its items match. Rows are
    plain data (`Row { depth, chevron, label, spans, detail, right,
    severity }`) the UI draws, so every rule is tested without a
    window.
  - Selection is kept across rebuilds by identity (group path, item
    key), else the nearest row; scrolling keeps it in view with one
    row of margin.
  - Preview: moving the selection in a panel shows its place in the
    last view without moving focus (JetBrains "navigate with single
    click", Vim quickfix with `:cc`), as a jump-free move; `ret` goes
    there for real (jump list entry pushed) and focuses the view.
    `preview-panel-selection = false` turns the preview off.
  - A preview of a file that is not open opens it as the one preview
    document (VS Code's preview tab): its tab label is dimmed, the next
    preview replaces it, and it becomes an ordinary document when
    edited, opened with `ret`, or shown by any other way. So walking
    200 references leaves at most one extra tab.
- **Problems**:
  - Items: every diagnostic of every open document (what the editor
    holds, change 034), grouped by file in tab order (open order),
    within a file by severity then position. Group row: chevron, file
    name, dimmed parent directory, counts `E2 W1`. Item row: severity
    `●`, the message's first line, dimmed `source code`, right
    `line:column` (one-based, column in graphemes).
  - Live: rebuilt when any document's diagnostics change (a counter
    raised by the diagnostics setter), not per frame; selection kept
    as above.
  - Tab count: errors and warnings, `E3 W4`; none when empty.
  - Empty: one dimmed row, `No problems in open files`.
- **Locations**:
  - Filled by `C-q` in a picker whose rows are places: `Locations`
    (references, definitions, implementations …), `Jumps`, `Marks`
    (and 082's grep, 079's workspace symbols when they land). The
    marked rows (081's marks) in item order when any are marked, else
    the rows the query currently matches in ranked order, replace the
    list; the picker closes; the panel opens, active, with the first
    row selected, focus staying in the view (as Telescope's
    send-to-quickfix). The panel title takes the picker's title
    (`References`), the tab count the item count.
  - Item row: right `line:column`, label the line's text (trimmed),
    grouped by file as Problems.
  - Places in open documents map through every edit (`Spot` mapped
    as jump entries and marks are, `retain_map`), so after an edit
    above a reference, `] q` still lands on it; a place in a closed
    file keeps its line and column.
  - `next_location` / `prev_location` (`] q` / `[ q`): select and go to
    the next / previous item (wrapping, with a `location 3 of 12`
    message), whether the panel is shown or not; `no locations` when
    empty.
- **`glyph-editor`, keys in a panel**:
  - New keymap mode `[panel]` (resolved and checked as the others, no
    count or register prefix): `j`/`down` `panel_down`, `k`/`up`
    `panel_up`, `g g`/`home` `panel_first`, `G`/`end` `panel_last`,
    `C-d`/`pagedown` `panel_page_down`, `C-u`/`pageup`
    `panel_page_up`, `l`/`right` `panel_expand`, `h`/`left`
    `panel_collapse`, `ret` `panel_open`, `/` `panel_filter`, `tab` /
    `S-tab` `panel_next_tab` / `panel_prev_tab`, `q` `panel_close`
    (hides the dock), `esc` `panel_leave`.
  - Global commands work everywhere: registry entries get a scope,
    `Scope::Global` (pickers, palette, dock toggles, `C-w` moves,
    `:` line, quit, save all) or `Scope::Text` (all editing and
    motions). A key unbound in `[panel]` falls through to the normal
    map, but only to a `Global` command; a `Text` command is never run
    from a panel, so `d` in a panel does not delete in the hidden view.
    The keymap check rejects a `[panel]` binding to a `Text` command
    (`keymap.toml:4: delete_selection edits text and cannot run in a
    panel`).
  - `panel_filter` opens a one-line filter in the panel's header row
    with the prompt's line editing (`LineInput`); typing ranks live,
    `ret` keeps the filter and returns to the list, `esc` clears it.
- **`glyph-editor`, commands** (normal and select, `Global`):
  `toggle_left_dock`, `toggle_right_dock`, `toggle_bottom_dock`
  ("Show or hide the left dock." …), `problems_panel` ("Show the
  problems of the open files."), `locations_panel` ("Show the kept
  locations."), `next_location`, `prev_location`, `grow_dock`,
  `shrink_dock`, and the panel commands above. `:` commands `:problems`
  and `:locations`.
- **Sessions**: `Workspace` gets `docks: SavedDocks` (per side `open`,
  `size`, the active panel's kind, the kinds placed there) and
  `focus_panel: Option<SavedPanel>`, both `#[serde(default)]` so a
  session written before this change loads with closed docks at their
  configured sizes. The Locations list is not saved (deferred).
- **Picker**: `C-q` is an action in 081's tables of the place kinds,
  `Action { key: C-q, label: "list", id: ActionId::SendToList, marks:
  Marks::Many, stays_open: false }`, so the hint row shows `C-q list`
  and marks feed it; the other kinds have no `C-q` (the key does
  nothing there, as any key outside a kind's table). With nothing
  marked it takes every matched row, not only the selected one: the
  one difference from other `Marks::Many` actions.
- **`glyph-ui`**:
  - Layout: `Size` gets `Side(DockSide, f32)` (a side dock's width)
    and `Inner(f32)` (a height docked at the bottom of the middle
    column), and `Overlay` becomes `Overlay(Over)` with `Over::Panes`
    (the panes' area: the dashboard) and `Over::Workspace` (all above
    the minibuffer: the picker and popups, so the picker does not
    shift when a dock opens). Order: `Height` (minibuffer) at the
    bottom over the full width, then `Side` columns over the height
    left, then `Top` (tab bar) and `Inner` (bottom dock) in the middle
    column, then `Fill` (panes) the rest.
  - Sizes from cells: a side dock is `size × cell_width` plus its
    separator, the bottom dock `(size + 1) × (line height + 4 px)`
    (rows plus the header). When the window is too small the panes
    keep at least 20 columns and 3 rows: the bottom dock shrinks first,
    then the right, then the left, down to their minimums, then they
    are not drawn (the editor learns it from `set_dock_size` with 0
    rows), in that order.
  - New `DockPane` component (one per side): a 1 px `separator` on the
    inner edge; a header row on `status-background` with one tab per
    panel (title and count, the active one on `panel-background` with
    the tab bar's 2 px `line-number-current` bar when the dock has
    focus), or the filter line with a bar caret while filtering; then
    the rows on `panel-background`: indentation by depth, chevron
    `▾`/`▸`, severity `●` in its color, label, detail dimmed in
    `status-inactive-foreground`, the right column right-aligned; a
    label cut at the right with `…`, the right column never cut. The
    selected row is on `selection` while the panel has focus and on
    `current-line` otherwise; matched filter chars in `picker-match`.
    Side-dock rows are cells wide; the bottom dock draws the same rows.
  - `caret` from the filter line while it is open.
  - `Compositor::dock_sizes` reports each dock's drawn rows and
    columns, passed to `Editor::set_dock_size` with the viewports.
  - Hit testing: `Hit::Panel { side, row }` over a row,
    `Hit::PanelTab { side, panel }` over a tab, `Hit::DockEdge { side
    }` over a 6 px band centred on the separator (the 1 px line is too
    thin to grab), taken before the panes' text.
    `Compositor::dock_cells_at(side, point)` maps a drag on the edge to
    a size in cells.
- **`glyph` binary**: the new components in the stack, `set_dock_size`,
  mouse: click a row selects it and focuses the panel (preview),
  double click opens, wheel scrolls the list, click a tab activates it,
  drag on the edge resizes (`resize_dock`, cursor shape `col-resize` /
  `row-resize` over the band), `C-q` from pickers, config through.
- **`glyph-config`**:
  - `config.toml` table `[panels]`: `left-size` (32), `right-size`
    (40), `bottom-size` (12), `problems` and `locations` (`"left"`,
    `"right"`, `"bottom"`, default `"bottom"`) and
    `preview-panel-selection` (`true`), checked with file and line as
    other keys.
  - Theme key `panel-background` (Mocha mantle `#181825`), in the theme's
    `[ui]` and in `[colors]`.
  - Default keymap: `[panel]` table above; normal-mode rows `"space
    ["` `toggle_left_dock`, `"space ]"` `toggle_right_dock`, `"space
    -"` `toggle_bottom_dock`, `"space d"` `problems_panel`, `"space
    l"` `locations_panel`, `"] q"` `next_location`, `"[ q"`
    `prev_location`, `"C-w >"` / `"C-w <"` / `"C-w +"` / `"C-w -"`
    resize (`grow_dock` / `shrink_dock` on the focused or last focused
    dock: `>`/`+` grow, `<`/`-` shrink).
- Docs: `ui.md` (layout, `DockPane`, hit testing, theme),
  `editing-model.md` (new "Panels" section, focus, keymap `[panel]`
  and scopes, sessions, mouse), `config.md` (`[panels]`, color,
  keymap mode), `lsp.md` (diagnostics counter); 055's open items
  marked settled by 080; the "panel" deferral rows of 059, 067, 073
  and 079 point at 080 (these plans are not landed, so they change).

Out of scope:

- Other panels: file explorer tree, git status, git log, outline,
  schema tree, SQL results. Each its own change on this API.
- Moving a panel between docks at run time (drag a tab, a command);
  placement is the `[panels]` config.
- A bottom dock spanning under the side docks (`full` alignment).
- Floating, detached or maximized panels; zoom a panel to the window.
- Severity filters in Problems; diagnostics of files that are not open
  (the servers publish them for open files only today).
- Saving the Locations list in the session.
- Editable panels (Vim's editable quickfix), tree depth over two.

## Sources of truth

- Zed `crates/workspace/src/dock.rs` and `pane_group.rs` (docks beside
  the pane group, `ToggleLeftDock`, `ToggleRightDock`,
  `ToggleBottomDock`, panel focus and zoom), Apache-2.0 / GPL, for
  comparison only, behaviour reimplemented.
- VS Code workbench layout (side bar, panel, `workbench.panel.
  defaultLocation`), Problems view (grouping by file, counts in the
  tab), references "peek" and the References view.
- JetBrains tool windows: one key to show and focus, again to go back,
  `esc` to the editor, "navigate with single click".
- Vim `:help quickfix` (`:copen`, `:cnext`, `:cprev`), vim-unimpaired
  `]q` / `[q`; Telescope `<C-q>` send to quickfix.
- Existing code: `glyph_editor::{layout::Layout, editor::{focus,
  focus_direction, set_view_size}, picker::{Picker::key, KeyResult,
  PickerKind, Target, rank}, jump::{retain_map}, session::Workspace,
  command::Registry, keymap::Keymap, line::LineInput, diagnostic}`,
  `glyph_ui::{compositor::layout, component::Size, panes::Panes,
  tab_bar::TabBar, hit::Hit}`, `glyph/src/app.rs`.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Core, not experiment | Panels land as core: real config keys, plain command names, default keys | Maintainer's choice; the git, explorer, outline and database work all need a place that stays open beside the code |
| Docks around the split tree, not panels as splits | Three docks outside `Layout` | As leaves of the tree a panel would take an equal share, be closed by `wonly`, swapped and cycled with documents; docks keep their size and the split rules stay as they are. Zed, VS Code and JetBrains all dock outside the editor area |
| Three docks | Left, right, bottom | Left for trees (explorer, git status, schema), right for the outline (change 079 already places it there), bottom for lists that are wide and short (problems, locations, log, results). Leaving one out moves a later panel to a worse place |
| Bottom dock contained | Between the side docks, under the panes | Side trees keep the full height; the bottom list sits under the code it refers to; Zed and VS Code default |
| Tab bar over the documents only | Tab bar in the middle column | Tabs name documents; spanning a file tree would mislead (VS Code, Zed) |
| Picker over the workspace | `Over::Workspace` for picker and popups | The picker stays where it was when a dock opens; JetBrains and VS Code centre on the window |
| Several panels per dock | Tabs in the dock's header, one active | Problems and Locations share the bottom; later panels share docks without new layout |
| Sizes in cells in the editor | `u16` columns / rows | The editor stays pixel-free and testable; sizes survive a font change in the session |
| Focus | `Focus::View | Focus::Panel`, `focused` kept as the last view | Every existing "focused view" rule keeps working; `:` from a panel acts on the code one just looked at |
| Into a dock with `C-w h/j/k/l` | At the edge, the move continues into the open dock | No new keys to learn; Vim users reach panes and panels the same way (as `nvim-tree` with `C-w h`) |
| One key there and back | `problems_panel` on the focused panel returns to the view | JetBrains tool windows; fast check of the problems and back to typing |
| Keys in a panel | `[panel]` keymap mode, user-rebindable | 073 left its keys fixed and deferred configurable ones; a mode in the existing keymap costs little and covers every later panel |
| Global vs text commands | A scope on each registry entry; unbound panel keys reach only global commands | `space f`, the palette and `C-w` must work from a panel; an edit to a hidden view from a list must never happen |
| Preview on selection | On by default, `preview-panel-selection` to turn off | Walking problems or references wants the code beside the list; JetBrains and VS Code do it; some users dislike the view jumping, so a key |
| Problems from open documents | What the editor holds now | The editor only gets diagnostics for open files; servers that publish more need pull diagnostics (out of scope in lsp.md) |
| Locations as quickfix | Sent from a picker with `C-q`, stepped with `] q` / `[ q`, mapped through edits | A references list one works through while editing; the picker closes on accept and loses it. Telescope / Vim keys; `] d` style already in the keymap |
| Placement by config | `[panels]` keys per panel kind | Users choose (VS Code `panel.defaultLocation`); run-time moving is more UI and can come later |
| Dock toggle keys | `space [`, `space ]`, `space -` | Free in normal mode; brackets point to the side, minus is the horizontal bottom; `C-b`, `C-j` stay free for scrolling keys users expect from Vim |
| Resize keys | `C-w > < + -` on docks | Vim's window resize keys; splits do not resize yet, so they are free |
| Edge band | 6 px grab band over the 1 px separator | A 1 px target is too hard to hit; same as the scrollbar's margin |
| Too small a window | Panes keep 20 columns and 3 rows; docks shrink, then hide, bottom → right → left | The code stays usable; the state is not changed, so the docks come back when the window grows |
| Session | Dock state saved, `#[serde(default)]`, no session version bump | Docks come back as left; old sessions still load |
| New theme key | `panel-background` (mantle) | Panels read as apart from the code without a border; themes can set it |
| Version | Next free patch (0.3.8 if it lands first), untagged | New backwards-compatible feature before 1.0: new keys, commands and config; the `C-w h/j/k/l` change only acts when a dock is open, which no user has today |

## Files created / modified

| File | Change |
|---|---|
| `Cargo.toml`, `Cargo.lock` | Version bump |
| `crates/glyph-editor/src/dock.rs` | New: `DockSide`, `Dock`, `Docks`, toggle, resize, clamps, unit tests |
| `crates/glyph-editor/src/panel.rs` | New: `Panel`, `PanelKind`, `PanelList`, `Row`, groups, filter, selection keeping, unit and property tests |
| `crates/glyph-editor/src/problems.rs` | New: Problems items from the documents' diagnostics |
| `crates/glyph-editor/src/locations.rs` | New: Locations list, `next_location` / `prev_location`, mapping through edits |
| `crates/glyph-editor/src/editor.rs` | `Focus`, docks and panels in `Editor`, `set_dock_size`, directional focus into docks, preview, diagnostics counter |
| `crates/glyph-editor/src/{command,commands,typed}.rs` | `Scope`, new commands, `:problems`, `:locations` |
| `crates/glyph-editor/src/{keymap,input}.rs` | `[panel]` mode, global fall-through, scope check |
| `crates/glyph-editor/src/picker/action.rs`, `pickers.rs` | `C-q` action (`ActionId::SendToList`) in the place kinds' tables |
| `crates/glyph-editor/src/{session,mouse,layout,lib}.rs` | `SavedDocks`, panel clicks and edge drag, edge views for docks, exports |
| `crates/glyph-editor/tests/panels.rs` | New: key-level tests |
| `crates/glyph-ui/src/dock_pane.rs` | New: `DockPane` |
| `crates/glyph-ui/src/{component,compositor,hit,theme,picker,popup,dashboard,tab_bar,lib}.rs` | `Size::Side`, `Inner`, `Overlay(Over)`, layout, `dock_sizes`, hits, color, dimmed preview tab |
| `crates/glyph-ui/tests/scene.rs`, `snapshots/` | Dock snapshots; existing ones unchanged with no dock open |
| `crates/glyph-config/src/{config,theme,keymap}.rs`, `default_keymap.toml`, `themes/catppuccin-mocha.toml` | `[panels]`, `panel-background`, `[panel]` mode and keys |
| `crates/glyph/src/app.rs` | Stack, sizes, mouse, cursor shapes, color conversion |
| `crates/glyph-bench` | `panels::problems_rebuild_10k`, `panels::frame_4k_docks` |
| `docs/architecture/{ui,editing-model,config,lsp}.md` | As in scope |
| `docs/plans/changes/{055,059,067,073,079}-*.md` | Panel open items and deferrals point to 080 |
| `docs/roadmap.md`, `CHANGELOG.md` | Row, version section |

## Phase A — Docks and focus in the editor

`dock` module, `Docks` in `Editor`, `Focus`, `toggle_dock`,
`resize_dock`, `grow_dock` / `shrink_dock`, `set_dock_size`,
`jump_view_*` into and out of docks, `esc`. Registry `Scope` on every
existing command. No panel kinds yet: a test panel in `#[cfg(test)]`.

## Phase B — Panel list and keys

`panel` module: tree rows, expand / collapse, filter with ranking,
selection keeping, scrolling, preview. `[panel]` keymap mode with the
global fall-through and the scope check; panel commands; filter line.

## Phase C — Problems and Locations

Problems from diagnostics with the change counter; Locations from
picker `C-q`, mapping through edits, `] q` / `[ q`; `problems_panel`,
`locations_panel`, `:problems`, `:locations`.

## Phase D — Layout and drawing

`Size::Side`, `Inner`, `Overlay(Over)` and the new layout order, tab
bar into the middle column, shrink and hide rules, `DockPane`,
`dock_sizes`, theme key, snapshots.

## Phase E — Mouse, config, session

Hits and edge drag, cursor shapes, `[panels]` config, default keys,
`SavedDocks` save and restore, the binary wiring, bench cases, docs.

## Tests

- `dock`: toggle opens / closes and moves focus; empty dock never
  shown; clamps at the minimums and maximums; grow / shrink with
  counts; size 0 from the UI drops focus to the view.
- Focus: `C-w h` from the leftmost view enters the open left dock and
  `C-w l` comes back to the most recently focused view on that edge;
  same for right and bottom; no move with the dock closed (change 039
  behaviour); `C-w w` skips docks; `esc` leaves.
- Scopes: every registry command has a scope; a `[panel]` key to a
  text command is a keymap error with file and line; `d` in a panel
  runs nothing; `space f` in a panel opens the file picker.
- Panel list: rows of expanded and collapsed groups; filter keeps
  groups with matches and marks the matched chars; selection kept by
  identity across a rebuild, else the nearest row; scroll margin;
  preview of a closed file opens the preview document, the next
  preview replaces it, an edit or `ret` makes it ordinary;
  property test: any key sequence keeps the selection inside the rows
  and in view.
- Problems: order by file, severity, position; counts; rebuild only on
  a diagnostics change (counter); empty row; preview moves the last
  view, `ret` pushes a jump and focuses it.
- Locations: `C-q` takes the marked rows in item order, else the
  matched rows in rank order, keeps focus in the view, titles the
  panel; not in the file and command pickers' tables; an
  insert above a place keeps `] q` on it; delete of the place's text
  keeps it at the deletion; wrap and messages; `no locations`.
- Session: docks restore open, sizes and active panel; a session
  without `docks` loads with closed docks.
- `glyph-ui` layout: side docks full height above the minibuffer, tab
  bar and bottom dock in the middle column; picker and popups over the
  workspace, dashboard over the panes; shrink and hide order on a small
  window; with no dock open every existing snapshot is unchanged.
- Snapshots: left dock with Problems, bottom dock with Problems and
  Locations tabs, focused and unfocused, filter line, cut labels, a
  narrow window with docks hidden.
- Hits: row, tab, edge band before text; `dock_cells_at` rounding.
- Config: `[panels]` keys and errors; `panel-background` in the theme
  and the `Colors` → `Theme` equality test.
- Bench: Problems rebuild over 10 000 diagnostics in 200 files stays
  under 2 ms; a 4K frame with three docks open costs at most 10 % over
  one without.

## Definition of done

- All phases in; `make ci` green.
- On Locus: docks open, close, resize by keys and drag; `C-w` moves in
  and out; Problems follows rust-analyzer while typing; references sent
  with `C-q` and walked with `] q`; session restores the docks.
- Root `Cargo.toml` version raised one patch; `CHANGELOG.md` section
  `## [x.y.z] - YYYY-MM-DD (untagged)` under Added: panels and docks,
  Problems, Locations, keys, `[panels]` config, `panel-background`.
- Roadmap row and architecture docs updated; 055, 059, 067, 073 and
  079 point to 080.

## Open risks to watch during implementation

- The layout order change moves the tab bar into the middle column;
  hit testing and `Panes` must take the new rect, not the window
  width. Snapshots with no dock open guard it.
- The `Text` / `Global` split touches every registry entry; a wrong
  scope either blocks a command in panels or lets an edit through. The
  scope test lists every command explicitly so a new one needs a
  decision.
- The preview document must not lose state: replacing it closes a
  document, which must never drop edits, recovery or marks; it turns
  ordinary on the first edit before anything else runs.
- Problems rebuild on every diagnostics publish of a busy server; the
  counter plus a rebuild at most once per frame bounds it.
- Window-size shrink rules interacting with splits' `no room` check:
  the check must use the panes' size after the docks.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `Editor::focus()` returns `Focus` | `Editor::focused_on() -> Focus`; `focus(id)` stays the setter | `focus(id)` already sets the focused view in many places; a getter of the same name was not possible |
| Files as listed | Also `glyph-editor/src/panels.rs` (the editor's dock, focus, panel key and preview methods, the commands, `PanelSettings`), `glyph-bench/benches/panels.rs`, `glyph/src/mouse.rs` (`Held::Edge`, pointer `Shape`), `glyph-config` `PanelDock`, `Panels`, `UserPanels` and the size types | Keeps `editor.rs` from growing further; the config types follow the other tables |
| Rows as `Row` data | `PanelList::shown()` builds `PanelRow`s for the rows in view only; groups are `Arc`s; each document's Problems group is cached and built again only when its diagnostics (a stamp per document) or path change | The first build took 73 ms for 10 000 diagnostics in 200 files against the 2 ms budget; now about 0.3 ms |
| Grapheme columns | An ASCII fast path (`column_in_line`): the byte and char spans agree, so columns are counted in chars | `cursor::grapheme_column` per diagnostic was most of the rebuild |
| Bench with three docks open | `frame_4k_docks` opens the left (Problems) and bottom (Locations) docks | Only two panels exist; a dock without one is never drawn. Medians 907 → 980 µs and 912 → 891 µs in two runs, within 10 % |
| A text command never runs from a panel | Keys never reach one; a text command run by name (the palette) returns focus to the view first | The palette is a global command; running its choice on the view the user just left is what `:` from a panel does too |
| Focus into a panel | Entering a panel ends insert and select mode, the cursors settled | A panel has no insert mode; the property test found the cursor left in insert shape |
| Session docks | The kinds placed per dock are saved; restoring follows `[panels]` for placement, sets open and size, and the active panel only where that kind is placed now | Placement is config; a saved placement would override the user's config |
| `[panels]` sizes | `set_panel_settings` applies a size only when the config's value changed | So a size from the session wins at start, as the plan's session rule needs |
| `ret` pushes a jump | The jump is where the view was before the preview moved it | Pushing the previewed place would make `C-o` go nowhere |
| Locations in closed files | Keep the line text sent with the picker row as their label | A closed file has no text to read the line from |
| Empty dock toggle | Says `no panels in the left dock` | A toggle that shows nothing needs a reason |
| 073's deferral row points at 080 | Change 073 landed before this one; only its deferral table got a row | A landed plan is a record |
| Version 0.3.8 | 0.4.8 | The next free patch when this landed |

## Status

Planned. Amended 2026-11-13 for change 081: `C-q` is an action on
marked rows (else every matched row), panel filters rank 081 items.
Implemented 2026-11-13 as 0.4.8 (untagged). Tests (1871), doc tests
and `cargo deny` pass; `make ci` fails at clippy on lints in change
074's code (`file_ops.rs`, `glyph-lsp` client tests), which this
change does not touch, so not landed. Not tried on Locus yet.
Landed 2026-11-13 with change 091, which fixed those warnings and
this change's own three in the panels bench and the hit test; `make
ci` passes.

| Deferred | Why | Where it would go |
|---|---|---|
| Explorer, git status, git log, outline, schema tree as panels | Each is its own feature | 073, 067, 059, 079, phase 6 on top of 080 |
| Moving panels between docks at run time | Placement by config first | Later change |
| Full-width bottom dock | Contained is the default of the editors compared | Later change, a `[panels]` key |
| Zoom or float a panel | Not needed for lists | Later change |
| Severity filter in Problems, workspace diagnostics | Needs pull diagnostics | LSP change |
| Locations saved in the session | Places in closed files go stale | Later change |
