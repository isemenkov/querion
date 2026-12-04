# Change 039 Implementation Plan — Splits

Step S25 of the [implementation plan](../../implementation-plan.md#phase-2--programming-support):
a layout tree of panes in the window, one document shown in several
views at once, and commands to split, close and move focus between
views. `C-w v` / `C-w s` split the focused view side by side / one
above the other, `C-w h j k l` move focus, `C-w w` cycles it, `C-w q`
closes the focused view, `C-w o` closes the others; `:vsplit` /
`:hsplit` do the same from the `:` line with an optional file; `:quit`
closes the focused view and quits only on the last one. Each pane has
its own status line, so every split says which file it shows. The
pickers open their row in a new split with `C-v` / `C-s`, the part
change 037 deferred here.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on change [007](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/007-editor-documents-views-modes.md) (several
views exist, `open_view`, `close_view`, `focus`),
[editing-model.md](../../architecture/editing-model.md#editor-state)
(views, seal rules, always one view), [ui.md](../../architecture/ui.md)
(compositor, `EditorPane`, `StatusBar`, layout),
[files.md](../../architecture/files.md#reading-files) (open flow) and
change [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md) (picker keys).

## Scope recap

In scope:

- **`glyph-editor`, new `layout` module**:
  - `Layout`: a tree of `Node::View(ViewId)` leaves and `Node::Split {
    axis: Axis, children: Vec<Node> }`, `Axis { Vertical, Horizontal }`
    (vertical: children side by side with a line between them;
    horizontal: stacked). Children share their parent's space equally.
  - Invariants: the leaves are exactly the editor's views, each once; a
    split has at least two children; no split has a child split of the
    same axis (it is merged into the parent).
  - `split(at, new, axis)`: the new leaf goes right of / below `at`. In
    a parent of the same axis it becomes the next sibling (three `C-w
    v` give three equal columns); otherwise `at` is replaced by a split
    of `axis` holding `at` and `new`.
  - `remove(view) -> Option<ViewId>`: drops the leaf; a split left with
    one child is replaced by it (merged into its parent when the axes
    match). Returns the view that takes the space: the nearest leaf of
    the previous sibling (its last), else of the next one (its first).
  - `areas(Area, Gaps) -> Vec<(ViewId, Area)>` in leaf order, `Area {
    x, y, width, height: u32 }`, `Gaps { vertical, horizontal: u32 }`
    (between side-by-side and between stacked siblings): integer
    shares, the remainder one unit each to the first children, gaps
    taken before sharing (a gap that does not fit is 0). Adjacent areas
    share their edges exactly, and areas plus gaps tile the given one.
  - `candidates(view, Direction) -> Vec<(ViewId, u32)>` with `Direction
    { Left, Down, Up, Right }`: from `areas` over a fixed 65 536-unit
    square, no gaps; the views whose area starts where `view`'s ends in
    that direction and overlaps it on the other axis, with the overlap.
  - `next(view)`: the next leaf in order, wrapping; `leaves()`.
- **`glyph-editor`, views**:
  - `View` gets `width` (text columns) beside `height`;
    `Editor::set_view_height(view, rows)` becomes
    `set_view_size(view, rows, columns)`. Both stay 0 until the UI
    sets them.
  - `View` gets `focused_at: u64`, the editor's focus counter when it
    last got focus, for choosing among neighbors.
- **`glyph-editor`, editor**:
  - `Editor` holds a `Layout`, changed only through two private
    helpers that insert or remove a view in `views` and the tree
    together. `Editor::layout()` for the UI. `open_view` (used by
    startup and tests) adds its leaf right of the focused view.
  - `split_view(axis) -> Result<ViewId, EditorError>`: a new view on
    the focused document with the focused view's selection, top line
    and size, next to the focused one, then focused (the old one
    sealed as for any focus change). Refused with `EditorError::NoRoom`
    (`no room to split the view`) when the focused view's known size
    would give a half under 2 rows (horizontal) or 10 columns
    (vertical); a size of 0 (no frame yet) never refuses.
  - `focus_direction(Direction)`: among the candidates, the most
    recently focused; never focused ones by the most overlap, ties
    topmost / leftmost. Nothing changes without a candidate.
    `focus_next()` follows `Layout::next`.
  - Closing the focused view focuses the view that takes its space
    (`Layout::remove`), not the newest remaining one; `close_document`
    removes each of its views in turn by the same rule. This changes
    the documented rule in `editing-model.md`; today only one view is
    ever shown, so no user sees the old one.
  - A pattern prompt's preview whose view is closed (from a worker
    result) is dropped quietly, the prompt stays.
- **Opening into a split**: `Request::Open { path, place }` with
  `Place { Focused, Split { from: ViewId, axis } }`, and the binary
  passes the place back to `Editor::open_file(path, file, place)`. The
  split is made when the text arrives, from `from` (the focused view if
  `from` is gone), so a file that fails to open leaves no empty split.
  A path already open shows its document in the new split at once.
- **`glyph-editor`, commands** (normal and select mode, names as
  Helix): `vsplit` ("Split the view, the new one to the right."),
  `hsplit` ("Split the view, the new one below."), `wclose` ("Close
  the view; the last one stays."), `wonly` ("Close every other view."),
  `rotate_view` ("Focus the next view."), `jump_view_left`,
  `jump_view_down`, `jump_view_up`, `jump_view_right` ("Focus the view
  to the left." …). `wclose` on the last view fails with the existing
  `LastView` error.
- **`glyph-editor`, `:` commands**:
  - `:vsplit [path]` / `:vs`, `:hsplit [path]` / `:hs`: split; with a
    path open it there (`Place::Split`).
  - `:quit` / `:q`: with more than one view closes the focused view
    (its document stays open and in the buffer picker, so nothing is
    lost and nothing is asked); on the last view quits as today
    (asking about modified documents, `!` without asking).
  - `:quit-all` / `:qa`: quits as `:quit` does today, whatever the
    views.
  - `:write-quit` / `:wq`: saves, then acts as `:quit`.
- **`glyph-editor`, pickers**: `C-v` accepts the selected row into a
  new view right of the focused one, `C-s` into one below it
  (`KeyResult::AcceptSplit(Axis)`); file rows through `Place::Split`,
  buffer rows at once. Picker keys never reach the keymap, so `C-s` =
  `write` is not affected.
- **`glyph-ui`**:
  - New `Panes` component (`Size::Fill`) in place of `EditorPane` and
    `StatusBar` in the stack. Each frame it floors the fill area to
    whole logical pixels and takes `editor.layout().areas(fill, Gaps {
    vertical: 1, horizontal: 0 })`. In each area: the view's text on
    top (`EditorPane`), its status line at the bottom (`StatusBar`).
    A 1 px `separator` quad fills each vertical gap, full height,
    status lines included; stacked panes need no gap, the status line
    between them separates them (as in Vim and Helix).
  - `EditorPane` stays the drawing of one view in one area, now with a
    `focused` flag. An unfocused pane draws text, highlights, search
    hits, diagnostics and selections, and its cursors as blocks in
    `secondary-cursor`, not blinking; no current-line highlight, no
    insert bar. `caret` comes from the focused pane only.
  - `StatusBar` draws one view's status line: `texts(editor, view)`.
    The focused one as today. An unfocused one shows the file name,
    `[+]`, `[RO]` on the left and its own primary `line:column` on the
    right, in `status-inactive-foreground` on `status-background`;
    mode, counts, pending keys, hit and range counts, encoding and line
    ending only on the focused one.
  - A pane shorter than its status line shows only the status line,
    clipped, as the window does today; the text gets 0 rows.
  - `Component::viewport` becomes `viewports(area, frame, &mut
    Vec<Viewport>)`, `Viewport { view, rows, columns }`, so `Panes`
    reports every view; columns are whole cells after the padding and
    the sign column. `Compositor::viewports` collects them and the
    binary passes them to `set_view_size`.
  - `Minibuffer` and the picker overlay unchanged: one minibuffer row
    for the window, the picker centered over the whole fill area.
  - With one view the drawn quads and text runs equal today's; the
    snapshots change only in how they are grouped into layers (one
    `Panes` layer instead of a pane and a status bar layer), reviewed
    as such.
- **`glyph-config`**: color keys `separator` (Mocha surface0
  `#313244`) and `status-inactive-foreground` (overlay1 `#7f849c`), in
  the theme's `[ui]` and in `[colors]`; default keymap rows (normal;
  select inherits), each with its `C-w C-<key>` twin so the Ctrl key
  can stay down: `"C-w v"` / `"C-w C-v"` = `vsplit`, `s` = `hsplit`,
  `q` = `wclose`, `o` = `wonly`, `w` = `rotate_view`, `h j k l` =
  `jump_view_left|down|up|right`.
- **`glyph` binary**: `Panes` in the stack, `set_view_size`, the place
  carried through `Request::Open` to `open_file`, the `Colors` →
  `Theme` conversion and its equality test with the two colors.
- Tests (below) and docs.

Out of scope:

- Resizing splits (keys or mouse) and uneven shares: equal shares only.
- Swapping or moving views (`C-w H J K L`), transposing a split, a new
  scratch view in a split (`C-w n`).
- Horizontal scroll: narrow panes make a cursor past the right edge
  more likely; the view's new `width` is what that change needs.
- Mouse focus or drag on separators (S31).
- Saving the layout across runs (S29).
- Split commands in insert mode.

## Sources of truth

- Helix `helix-view/src/tree.rs` and `helix-term/src/commands.rs`
  (`vsplit`, `hsplit`, `wclose`, `wonly`, `rotate_view`,
  `jump_view_*`), `typed.rs` (`:vsplit`, `:hsplit`, `:quit`,
  `:quit-all`) and its per-view status line, for comparison only
  (MPL-2.0; behaviour reimplemented, tests our own).
- Vim `:help CTRL-W`, `:help 'splitright'`, `:help status-line`; tmux
  `select-pane -L/-D/-U/-R` (most recently used among neighbors).
- Existing code: `glyph_editor::{editor::{open_view, close_view,
  close_document, focus, refocus, seal_focused, open_path, open_file,
  set_view_height}, request::Request::Open, typed, picker::{Picker::key,
  KeyResult}}`, `glyph_ui::{compositor::layout, component::Component,
  pane::EditorPane, status_bar::StatusBar}`, `glyph/src/app.rs` (stack
  setup, `open_file`, `redraw`).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Where the tree lives | `glyph-editor` (`Layout` in `Editor`) | Commands change it and directional focus needs it; the UI stays read-only and tests run without a window, as for views and pickers |
| Geometry in the editor | Integer `Area` and one `areas` used by editor and UI | One function lays out both; integers make adjacent edges equal exactly, so neighbors need no float tolerance and the UI gets whole-pixel panes |
| Shares | Equal, same-axis splits merged | Predictable without resize; three `C-w v` give three equal columns (Helix) |
| New view | Same document, copies selection, top line and size, gets focus | The user splits to see another part of the same place; the size lets a second split check room before the next frame; Helix focuses the new view |
| Placement | Right of / below the focused view | Vim `splitright` / `splitbelow`, Helix |
| Minimum size | Refuse a split giving a half under 2 rows or 10 columns | A split nobody can read is an accident; the editor knows sizes from `set_view_size`; window resizes can still shrink panes, which then clip |
| Focus after close | The view taking the closed one's space | It is where the eye already is; the newest view may be anywhere |
| Directional focus | Most recently focused neighbor, else most overlap, ties topmost / leftmost | Going left then right returns to where one came from (tmux); overlap picks sensibly the first time; all from the tree, no pixels |
| Open into a split | The split is made when the file's text arrives (`Place` on the request) | A failing open leaves no empty split; one path for `:vs path` and picker `C-v` |
| Keys | `C-w` prefix, Vim / Helix letters, plain and Ctrl twins | Free in the default keymap; what users know; Vim users hold Ctrl |
| `:quit` | Closes the focused view; quits on the last one; `:qa` quits always | Vim and Helix behaviour; closing a view loses nothing (documents stay open). With one view, the only case today, it behaves as before, so it is not breaking |
| `:wq` | Save, then `:quit` | Matches the new `:quit` |
| Picker into a split | `C-v` / `C-s` in the picker | Deferred by change 037; Helix keys; picker keys never reach the keymap, so `C-s` = `write` stays |
| Status line | One per pane, inactive ones reduced and dimmed | With one window-wide bar an unfocused split does not say what file it shows; per-pane lines are Vim and Helix; the reduced line keeps focus obvious. The full status bar (S30) builds on it |
| Horizontal separator | None: the status line separates stacked panes | Vim and Helix; saves a pixel row per split |
| Vertical separator | 1 px, new `separator` color | Visible on base without taking a cell; a theme key so themes can set it |
| Unfocused cursors | Blocks in `secondary-cursor`, no blink, no current line | Shows where the other view is without competing with the focused cursor |
| Component API | `viewport` → `viewports` with columns | `Panes` reports every view; columns feed the minimum size now and horizontal scroll later |
| Version | 0.1.34, patch, untagged | New backwards-compatible features before 1.0 (`:quit` unchanged with one view, new color keys optional). Takes the next free patch if 038, 029 or 030 land in another order |

## Files created / modified

| File | Change |
|---|---|
| `Cargo.toml`, `Cargo.lock` | Version 0.1.34 |
| `crates/glyph-editor/src/layout.rs` | New: `Layout`, `Node`, `Axis`, `Direction`, `Area`, `Gaps`, unit and property tests |
| `crates/glyph-editor/src/view.rs` | `width`, `focused_at` |
| `crates/glyph-editor/src/editor.rs` | `Layout` in `Editor`, `split_view`, `focus_direction`, `focus_next`, close-focus rule, `set_view_size`, `Place` in `open_path` / `open_file`, picker split accept, preview drop |
| `crates/glyph-editor/src/request.rs` | `Place` on `Request::Open` |
| `crates/glyph-editor/src/error.rs` | `NoRoom` |
| `crates/glyph-editor/src/commands.rs` | Split, close and focus commands |
| `crates/glyph-editor/src/typed.rs` | `:vsplit`, `:hsplit`, `:quit-all`, new `:quit` and `:wq` |
| `crates/glyph-editor/src/picker.rs` | `C-v`, `C-s` → `KeyResult::AcceptSplit` |
| `crates/glyph-editor/src/lib.rs` | Export `Layout`, `Axis`, `Direction`, `Area`, `Gaps`, `Place` |
| `crates/glyph-editor/tests/splits.rs` | New: key-level tests |
| `crates/glyph-editor/tests/{picker,prompt,files,scroll}.rs`, `common/` | Picker split keys, `:` commands, open into a split, `set_view_size` |
| `crates/glyph-ui/src/panes.rs` | New: `Panes` component |
| `crates/glyph-ui/src/{pane,status_bar,component,compositor,theme,lib}.rs` | Focused flag, per-view status line, `viewports`, colors |
| `crates/glyph-ui/tests/scene.rs`, `snapshots/` | Split snapshots, single-view snapshots regrouped |
| `crates/glyph-config/src/{config,theme}.rs`, `themes/catppuccin-mocha.toml`, `default_keymap.toml` | Two colors, `C-w` bindings |
| `crates/glyph/src/app.rs` | `Panes` in the stack, `set_view_size`, `Place`, color conversion |
| `docs/architecture/{ui,editing-model,files,config}.md` | Layout, status lines, commands, keys, open place, colors |
| `docs/roadmap.md`, `CHANGELOG.md` | Row, `0.1.34` section |

## Phase A — Layout tree

`layout` module with `split`, `remove`, `areas`, `candidates`, `next`,
unit and property tests. No editor change yet.

## Phase B — Editor and commands

`View` size and focus stamp, `set_view_size`, `Layout` in `Editor`,
`split_view` with the room check, directional and next focus,
close-focus rule, `Place` through open, registry and `:` commands,
picker `C-v` / `C-s`, keymap rows. Tests in `tests/splits.rs` and the
existing test files.

## Phase C — UI

`viewports` with columns, `EditorPane` focused flag, per-view
`StatusBar`, `Panes` with separators, the two colors through config
and theme, `Panes` in the binary. Snapshots: single-view ones checked
to differ only in layer grouping, then accepted; new split ones.

## Phase D — Docs and release

Architecture files, changelog, version, roadmap row, plan status.

## Tests

- `layout` unit tests: split same and cross axis (sibling vs nested),
  merge of same-axis splits on remove, the view taking the space
  (previous sibling's last leaf, else next's first), `areas` exact
  tiling with remainders and both gaps, a gap too big for the area,
  `candidates` in each direction across nested splits with their
  overlaps and none at the edge, `next` wrapping.
- `layout` property test: random `split` / `remove` sequences keep the
  invariants (leaves unique, no one-child split, no same-axis child);
  `areas` plus gaps tile the root with no overlap for random sizes.
- `tests/splits.rs` (keys through the built-in keymap):
  - `C-w v` and `C-w C-v` give two views of one document, the new one
    focused with the old selection, top line and size; an edit in one
    maps the other's selection; the two scroll independently.
  - `C-w s` then `C-w v` gives the nested tree; `C-w h j k l` and
    `C-w w` move focus as the geometry says; a move with no neighbor
    changes nothing; with two views to the right, going right, left,
    right returns to the one left last (recency), and the first time
    picks the one with the most overlap.
  - A split of a view 3 rows high or 19 columns wide fails with `no
    room to split the view` and changes nothing; size 0 splits.
  - Focus change seals the history (one undo step per view's typing).
  - `C-w q` focuses the view taking the space; on the last view returns
    `the last view cannot be closed`; `C-w o` leaves only the focused
    view.
  - `close_document` with views in several splits: tree and views stay
    equal, focus follows the rule; a `/` preview on a closed view is
    dropped and the prompt stays.
  - The cursor-model property test (random keys) now reaches the split
    commands; the editor invariant check adds "layout leaves = views".
- `tests/prompt.rs`: `:vs` / `:hs` without a path split at once; with a
  path queue `Request::Open` with `Place::Split` and split nothing yet;
  `:q` with two views closes one and queues nothing; `:q` on the last
  view asks as before; `:qa` asks with two views; `:wq` with two views
  queues the save and closes the view.
- `tests/files.rs`: `open_file` with `Place::Split` splits from `from`,
  from the focused view when `from` is gone; a path already open shows
  its document in a new split at once; an open error leaves the layout
  as it was.
- `tests/picker.rs`: `C-v` on a file row queues an open into a split
  right of the focused view, `C-s` below; on a buffer row shows that
  document in a new view at once; with no row nothing changes.
- `glyph-ui` snapshots: two side by side, two stacked, nested three,
  the separator running through the status lines, focused and inactive
  status lines, unfocused cursors as non-blinking secondary blocks and
  no current line there, the caret from the focused pane, odd widths
  (remainder pixels go to the first panes), a pane shorter than its
  status line; `viewports` lists every view with rows and columns;
  `StatusBar::texts` for a focused and an unfocused view.
- `glyph-config`: both colors parsed and overridable, unknown-key
  errors list them; the new bindings checked against the registry
  (existing test); the binary's theme equality test.

## Definition of done

- On Locus (checked by hand): `C-w v`, `C-w s`, focus keys and their
  Ctrl twins, `C-w q`, `:vs path`, `:vs` on a path that cannot be read
  (no split left), picker `C-v`, `:q` closing a split, typing in two
  views of one file, a window resize with three panes.
- Frame time with three vertical panes at 4K measured with the profile
  build and recorded in `Status`.
- `make ci` passes (disk checked first); incremental cache cleared.
- Version `0.1.34` in `Cargo.toml`; `## [0.1.34] - <date> (untagged)`
  in `CHANGELOG.md`: Added splits with the `C-w` keys, `:vsplit`,
  `:hsplit`, `:quit-all`, picker `C-v` / `C-s`, a status line per
  pane, `separator` and `status-inactive-foreground` colors; Changed
  `:quit` and `:write-quit` close the focused view when more than one
  is open.
- `ui.md` (compositor layout, `Panes`, status lines, components
  table), `editing-model.md` (views, focus rules, commands, keymap
  table, `:` commands), `files.md` (open place), `config.md` (colors,
  bindings) updated; plan status and roadmap row filled.

## Open risks to watch during implementation

- `views` and `Layout` drifting apart: every insert and remove goes
  through the two helpers, and the debug invariant check asserts them
  equal after each command.
- Startup in `app.rs` opens a view and closes the scratch document
  before the stack is built; with the tree it must leave one leaf.
- `Request::Open` gains a field: every producer (`:open`, file picker,
  startup, recovery) passes `Place::Focused`, so their tests show no
  other change.
- Window sizes in fractional logical pixels: the fill area is floored
  before `areas`; check the last column and the minibuffer leave no
  unpainted strip.
- Each pane shapes its own lines: three panes at 4K triple the shaped
  lines; if a frame takes longer than one 60 Hz refresh (16.7 ms),
  record it in `Deviations` with the measurement.
- Change 038 changes the picker key path (`now` through
  `accept_picker`); whichever lands second rebases onto the other.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `Component::viewports(area, frame, &mut Vec<Viewport>)`, `Compositor::viewports(text, input)` | Both also take `&Editor` | `Panes` needs the editor's layout to know which views it shows and where |
| The picker overlay unchanged | Centered over the whole fill area, which now includes the status line, so its box is one status line taller | The plan asked for both; the fill area was kept as the picker's area. Snapshots of the pickers changed in geometry, all others only in layer grouping |
| Room checked by `split_view` | Also before `:vs path` and picker `C-v` queue `Request::Open`; when room is gone by the time the text arrives the document stays open in no view and the message says `no room to split the view` | A split refused late should not replace the focused view's document |
| Picker `C-v` / `C-s` on every row | Nothing on a command palette row | A command has no view to open into |
| Focus moves seal only | `wclose`, `wonly`, `close_document`, `jump_view_*` and `rotate_view` also settle the newly focused view's cursors into the mode | The cursor-model property test found a block cursor left in insert mode after a close |
| Never-focused neighbors by overlap tested through keys | Tested in an `editor.rs` unit test | Every view gets focus when it is made, so through keys recency always decides |
| — | `Editor::show_document_at(id, place)`, `close_other_views`, `Layout::contains` | The binary shows an already-open path at the request's place; `wonly`; the property test |
| — | Closing the window runs `:quit-all` | With `:quit` it would close one view |
| — | `EditorPane::new(view, focused)`, `StatusBar::new(view)`, `Viewport` aliased `PaneViewport` in the binary and bench | Per-pane flag and status line; `glyph_render::Viewport` has the same name |
| Files list | Also `crates/glyph-bench/benches/typing.rs`, `crates/glyph/src/{disk,lsp/tests,recovery/tests}.rs`, `docs/architecture/testing.md` | Callers of the changed APIs; test docs |

## Status

Planned 2026-11-05; implemented 2026-11-05, 0.1.34 (untagged). `make
ci` passes. Pending: the check on Locus and the frame time with three
vertical panes at 4K (profile build), both by hand in the
maintainer's session.

| Deferred | Why | Where it would go |
|---|---|---|
| Resizing splits | Equal shares cover the step | A follow-up change; mouse drag with S31 |
| Swapping / moving views (`C-w H J K L`), `C-w n` | Not in S25 | A follow-up change |
| Horizontal scroll | Its own change; needs the view width this change adds | A follow-up change, best soon after this one |
| Full per-pane status line (more fields, config) | S30 | S30 |
| Mouse focus and separator drag | No mouse input yet | S31 |
| Layout saved across runs | Sessions | S29 |
| Picker file preview (change 037) | Needs a layout inside the overlay, not the pane tree | After S30 |
