# Change 011 Implementation Plan — Connection colors

A connection of `databases.toml` gets a color in hex, `color =
"#ff0000"`, so environments are told apart at a glance: prod red, local
green, a dev server yellow. The Database panel draws the connection's
name in that color and tints every row of its tree with it; the result
grids of its sessions are tinted with it under their data.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [config.md](../../architecture/config.md#databasestoml)
(`databases.toml`, `### Colors`),
[database.md](../../architecture/database.md#connections) (connections,
the connection form, schema tree, result grid) and
[ui.md](../../architecture/ui.md#result-grid) (result grid, panels).

## Scope recap

In scope:

- **Key**: `color` in a `[connections.<name>]` table, `"#rrggbb"` or
  `"#rrggbbaa"`, hex digits in either case, for every engine. Left out:
  no color, everything drawn as now. Anything else is the error
  `databases.toml:<line>: color: "<value>" is not a color, use #rrggbb
  or #rrggbbaa`, rejecting the file as any other error does.
- **Strength of the tint**: the alpha of `#rrggbbaa` is how strongly
  the color is laid over the background; `#rrggbb` takes 20 % (`33`).
  Text in the color is always drawn opaque.
- **Database panel**: the connection's row draws its name in the color
  (the engine and `RO` stay dimmed). That row and every row under it
  (schemas, folders, tables, columns, `loading…`, `and N more`, error
  rows) get the tint as their background, under the selection, so the
  selected row looks as now.
- **Result grids**: a grid whose rows came from a session of a colored
  connection (a console's run, `database_tree_rows`, an attached
  document's run) is tinted over its whole text area and its
  `GridHeader`, under the pending-change tints (`grid-changed`,
  `grid-added`, `grid-deleted`), selections and search hits. The grid
  keeps the name of its connection; the color is looked up on each
  draw, so a reload or an edit of `databases.toml` recolors open grids
  at once. A grid of a SQLite file opened by path, or of a connection
  removed since, has no tint.
- **Connection form**: a `color` row after `commit`, `ret` asks for the
  value in the minibuffer, empty is `none`, a bad value shows the
  message above in the row (`Form::check`). The row shows the value and
  a swatch of the color. `Databases::edit` writes and removes the key
  like the others, at its default (none) not written.

Out of scope: tinting the console documents, the tab bar, the status
line or the connections pickers; named colors (`red`); per-theme
colors; a color for a SQLite file opened by path. See the deferral
table.

## Sources of truth

- `querion-config/src/color.rs` (`Color`, the `#rrggbb[aa]` parser of
  `config.toml`'s colors).
- `querion-config/src/databases.rs` (`Connection`, `Databases::parse`)
  and `databases/edit.rs` (writing keys back).
- DataGrip's connection colors (the data source color shown on its
  tree, editor tabs and result tables), as the user-facing reference.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core (maintainer, 2026-12-09) | A safety aid for production connections; nothing to try first |
| Where the color is set | `color` in `databases.toml`, per connection | Connections and their environments live there; `config.toml` is published with dotfiles |
| Format | `#rrggbb` or `#rrggbbaa`, the parser of `config.toml`'s colors | One color syntax across Querion; asked for in hex |
| Grid and panel background | Blended tint over the theme background, 20 % for `#rrggbb`, the given alpha for `#rrggbbaa` (maintainer, 2026-12-09: blend tint) | A full `#ff0000` under data leaves the text unreadable; the alpha lets a user pick another strength |
| Panel look | Name in the color, the connection's whole subtree tinted (maintainer, 2026-12-09) | The panel has no guide lines; the tint marks every row of the connection |
| Grid keeps the connection's name, not its color | Yes, looked up per draw | A reload or form edit recolors open grids; the session may close while the grid stays |
| Tint layering | Under pending-change tints, selections and search hits | Those carry state the user acts on and must stay readable |
| Form row | Yes, `color` after `commit` | Every other key is set from the form; one key left to the file alone would be odd |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Modified: `crates/querion-config/src/` (`color.rs`, `databases.rs`,
`databases/edit.rs`), `crates/querion-editor/src/database/` (`form.rs`,
`connections.rs`, `grid.rs`, `tree.rs`, `mod.rs`, `runs.rs`),
`crates/querion-editor/src/panels/panel.rs`, `crates/querion-ui/src/`
(`dock_pane.rs`, `grid.rs`, `pane.rs`), the tests next to them,
`docs/architecture/` (`config.md`, `database.md`, `ui.md`),
`docs/roadmap.md`, `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock`.

## Phase A — Config

1. The hex parser also says whether alpha was given;
   `ConnectionColor { rgb, tint }`, `Connection::color:
   Option<ConnectionColor>`, parse and error message; `Databases::edit`
   writes and removes `color`.

## Phase B — Drawing

1. `panel::Row` gains the subtree's color (name color for the
   connection row, tint for all); `tree.rs` fills it from the
   connection; `dock_pane.rs` draws the tint under the selection and the
   name in the color.
2. `Grid` keeps its connection's name from its run's session;
   `Editor` answers a grid's tint by view; `querion-ui`'s grid and pane
   draw it under the pending-change tints.

## Phase C — Form and docs

1. `ConnectionField::Color`, its row, swatch, check and prompt.
2. Docs, changelog, version, roadmap, status.

## Tests

- Parse: `#rrggbb` and `#rrggbbaa` in both cases, tint 20 % or the
  alpha; `#12345`, `red`, `ff0000`, empty: the error with its line;
  the file rejected whole.
- Edit: adding, changing and removing `color` keeps comments and order;
  a connection without it writes no key.
- Panel rows: a colored connection's row and all its descendants carry
  the color, another connection's rows do not; the filter keeps it.
- Grid: a console run's grid and a `database_tree_rows` grid carry the
  connection; the tint follows a reload that changes, adds or removes
  the color; a grid of a file opened by path has none.
- UI: the dock pane and grid push the tint quad under the selection
  and pending-change quads (quad order in the layer); the connection
  name's text run has the color.
- Form: the row's value, swatch, bad value message, empty is `none`,
  save writes the key.
- Locally: `querion-config`, `querion-editor`, `querion-ui` tests,
  `make lint`; the full check is the `CI` workflow.

## Definition of done

- A connection with `color` shows its name in the color and its
  subtree tinted in the Database panel, and its grids tinted, on
  reload and form edits too; one without looks as before.
- The form sets, changes and clears the color.
- Docs updated: `config.md` (`databases.toml` key), `database.md`
  (connection form, schema tree, result grid), `ui.md` (dock pane rows,
  result grid layering).
- Version raised one patch step, `## [x.y.z] - YYYY-MM-DD (untagged)`
  in `CHANGELOG.md` under Added; roadmap row with the version.

## Open risks to watch during implementation

- A strong tint on a light theme: the 20 % default is checked on the
  Dark and a light theme; text stays readable on both.
- The panel row's text is shaped per row with one color today; the
  name's own color may need a span like the filter matches use.
- A grid whose run's session is closed before the grid is made: the
  connection is taken when the run starts, not from the session later.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| A bad value's error `databases.toml:<line>: color: "<value>" is not a color, …` | `databases.toml:<line>: connections.<name>.color: "<value>" is not a color, use #rrggbb or #rrggbbaa` | Every other key's error names `connections.<name>.<key>`; the plan's shorter form was a slip |
| The form row shows the value and a swatch | `█ <value>`, the `█` in the color through a new `CellStyle::Swatch` of the picker | Picker cells had one color each; the swatch needs its own |
| Files as listed | `querion/src/config_files.rs` too: `color` in the commented example `database_config` makes | The example lists every key |
| `color` written back as typed | Written as `#rrggbb` when the alpha is the default `33`, else `#rrggbbaa`, lower case; an unchanged color is never rewritten | The parsed value keeps no spelling; only a changed color is written |

## Status

Implemented, version 0.4.6 (untagged). Local checks: `querion-config`,
`querion-editor` and `querion-ui` tests and `make lint` pass; the full
check is left to the `CI` workflow. The 20 % default was not looked at
on screen on a light theme.

| Deferred | Why | Where it would go |
|---|---|---|
| Tint of console documents, tabs and status line | Not asked; grids and the panel first | A later change after use |
| Named colors (`red`, `green`) | Hex was asked for; one syntax with `config.toml` | A later change if wanted |
| Color for a SQLite file opened by path | It has no `databases.toml` table | Saved as a connection, it gets one |
