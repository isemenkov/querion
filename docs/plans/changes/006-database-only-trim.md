# Change 006 Implementation Plan — Database features only

The maintainer asks that Querion keep only the functionality a
database client needs and drop everything else. Change 002 removed
Glyph's big code-editor subsystems (git, language servers, global
search, remote projects); about 15k lines of code-editor features
stayed: a file manager, outlines, label jumps, color swatches,
code-block tinting, buffer-word completion, a second window, Problems
and Locations panels and more. This change removes them, so that the
refactor of change [007](007-readable-codebase.md) only reshapes code
that stays.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [scope.md](../../architecture/scope.md),
[editing-model.md](../../architecture/editing-model.md),
[ui.md](../../architecture/ui.md),
[config.md](../../architecture/config.md),
[syntax.md](../../architecture/syntax.md), plan
[002](002-database-client-trim.md).

## What a database client needs

Measured against [scope.md](../../architecture/scope.md): connections,
the SQL console, result grids, the schema tree, schema completion,
export, editing `.sql` scripts and the config files.

Stays:

| Area | What stays |
|---|---|
| Databases | Everything: `databases.toml`, connection form, credentials, SSH tunnels, Docker, console, run and cancel, commit modes, grids, cell views, schema tree, schema completion, export, inline errors of statements |
| Editing | Helix-style modal editing: modes, motions, selections and multiple cursors, syntax and plain text objects (word, paragraph, brackets, quotes), surround, move text, indentation, auto pairs, undo and redo, registers, clipboard and primary selection, search and replace in the document, go to line, jump list |
| Documents | Open and save files, buffers and tabs, splits in one window, scratch documents for long values, session restore, crash recovery, external SQL formatter (scope: Should) |
| Syntax | SQL, JSON and TOML: highlighting, indentation, text objects, incremental parse |
| UI | Dashboard (start screen), command palette, pickers (buffers, files of the working directory, commands, themes, jump list removed below), prompts with path completion, popups, questions, status bar, tab bar, gutter, scrollbars, mouse, themes, keymap, config reload, log |
| Process | One Querion per user (`instance`), process groups, askpass for ssh |

Leaves (the reason is the same for each: a code editor's tool, not
used to reach, query or edit a database):

| # | Feature | Code |
|---|---|---|
| R1 | File explorer and file operations (move, copy, delete to trash, new) | `querion-editor/src/explorer.rs`, `file_ops.rs`, `querion/src/file_op.rs`, the explorer half of `list_dir.rs`, typed `explorer-*`, `file_explorer*` commands, `ResolveFileOps`, `FileOp`, `ListDir`, `PreviewDir` requests, `explorer-*` theme keys, the `trash` dependency |
| R2 | Second window | `new_window`, `NewWindow`, `CloseWindow`, `Editor::parked`, `next_window`, `typing`, `App::parked`, `unopened`, `window_tokens`, `joined_tokens`; `instance` keeps forwarding a second launch's files to the one window |
| R3 | Symbols, outline and breadcrumbs | `symbols.rs`, `breadcrumbs.rs` (editor and ui), `querion-syntax/src/symbol.rs`, `queries/*/symbols.scm`, `symbol_picker`, `SyntaxSymbols`, `breadcrumbs` config key |
| R4 | Label jumps | `label.rs`, `select_node_label`, `g w` label jumps, search labels, `jump-labels` and `search-labels` config keys, `jump-label*` and `jump-target` theme keys |
| R5 | Color swatches and inline virtual text | `colors.rs`, `inlays.rs`, `querion-ui/src/inlay_map.rs`, `toggle_color_preview`, `PreviewColors`, `color-preview` config key, `inlay-*` theme keys |
| R6 | Code-block tinting | `querion-editor/src/code_block.rs`, `querion-ui/src/code_block.rs`, `queries/*/blocks.scm`, `toggle_code_blocks`, `code-blocks` config key, `code-block-scope` theme key. View blocks (virtual rows under a line, used by inline errors) stay |
| R7 | Buffer-word and in-document path completion | `words.rs`, `path_complete.rs` (prompts keep their own path completion in `prompt.rs`), `IndexWords`, `word-completion` and `path-completion` config keys |
| R8 | Language-server leftovers | `snippet.rs` (LSP snippet syntax); the markdown parser of `markup.rs` and the `pulldown-cmark` dependency (the grid's JSON cell view highlights JSON directly instead of through a markdown fence); links in markup, `OpenUrl`, `querion/src/link.rs`; `markup-*` theme keys; `tag.rs` (HTML and XML element objects) |
| R9 | Problems and Locations panels | `problems.rs`, `locations.rs`, their panel groups, `problems`, `locations`, `copy_location` commands, `[panels] problems` and `locations` config keys. Inline errors, `hover` and `goto_next_diagnostic` / `goto_prev_diagnostic` stay |
| R10 | Marks and pickers of places | `set_mark`, `goto_mark`, `marks_picker`, `jump_picker`, `picker_resume`, `mark` theme key; `jump_backward` / `jump_forward` stay |
| R11 | Picker previews of files and frecency | `querion/src/preview.rs`, `Preview`, `PreviewDir`, `picker-preview` config key, `frecency.rs` (the file picker ranks by the fuzzy score alone) |
| R12 | In-app profiler | `querion/src/profile.rs`, `:profile`, `ProfileReport`; `make profile`, `make bench-profile` and `make bench-check` stay as the developer tools |
| R13 | Injection layers | `querion-syntax/src/inject.rs`: no built-in grammar injects one (its own doc says so); one parse tree per document |
| R14 | File icons of other languages | `file-icon-*` theme keys and icons except SQL, JSON, TOML, CSV, plain text, config and folder |

## Scope recap

In scope: removing R1–R14 with their commands, key bindings, config
and theme keys, requests, tests, benches, docs and the dependencies
only they use; old config files keep loading.

Out of scope: restructuring what stays (change 007), new features, the
database layout of roadmap phase 3, the editing core and the
experiment mechanism (no experiment exists, the mechanism stays for
the process).

## Sources of truth

- [scope.md](../../architecture/scope.md) feature priorities.
- The command tables (`commands.rs`, `panels.rs`, `typed.rs`,
  `pickers.rs`), `default_keymap.toml`, `querion-config/src/config.rs`.
- Plan [002](002-database-client-trim.md) for how a removal was done
  last time (retired keys, docs, tests).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Kind of change | Core change, not an experiment | A removal; the experiment rule covers new features |
| Order with 007 | 006 lands first | Refactoring code that then leaves is wasted work; 007's analysis is measured again after 006 |
| What stays in editing | The Helix-style core listed above, surround and move text included | SQL scripts and the console are edited text; the modal core is Querion's stated way to edit ([scope.md](../../architecture/scope.md)). R4, R10 and R5 are comfort on top of it, not editing |
| Second window (R2) | Removed; splits stay | One window with splits covers several consoles side by side; the second window doubles state in `Editor` and `App` and the Wayland activation-token handling |
| Explorer (R1) | Removed; the file picker and `:open` with path completion stay | Opening a `.sql` script needs a picker, not a file manager; moving and deleting files belongs to the file manager the user already has |
| Problems panel (R9) | Removed | The only source of problems is the error of the last statement, shown inline at the statement; a panel listing one error adds nothing |
| JSON cell view (R8) | `Markup::code(text, language)` highlights JSON with the JSON grammar directly | Same view as today without a markdown parser between |
| Removed config and theme keys | Accepted as retired keys: Querion warns once that the key is no longer used and ignores it; the rest of the file applies | Today unknown keys are errors (`deny_unknown_fields`), so removing keys outright would stop old configs loading. Plan 002 precedent; the warning names the key, not a doc |
| Removed commands in user keymaps | Warning naming the command, binding ignored | Same reason; `resolve_with_warnings` already warns on unknown commands |
| Dependencies | `trash`, `pulldown-cmark` leave the workspace; `cargo deny` and the duplicate list re-run | Only R1 and R8 use them |
| Version | Next minor (untagged) | Process table: removed commands, keys and config keys users rely on are **Breaking:** before 1.0 |

## Files created / modified

Removed: the files named in R1–R14, their tests in
`crates/querion-editor/tests/` (`explorer.rs`, `file_ops.rs`,
`symbols.rs`, `breadcrumbs.rs`, `labels.rs`, `colors.rs`, `inlays.rs`,
`code_blocks.rs`, `word_completion.rs`, `path_completion.rs`,
`picker_preview.rs`, `windows.rs`, and the parts of others), the
benches of `querion-bench` that measure them (`symbols.rs`,
`labels.rs`, `preview/`, `preview_walk.rs`, `walk/` if only the
explorer uses it), the `symbols.scm` and `blocks.scm` queries.

Modified: `querion-editor` (`editor.rs`, `lib.rs`, `request.rs`,
`route.rs`, command tables, `popup.rs`, `picker/`, `markup.rs`,
`database_grid.rs`, `document.rs`, `object.rs`, `surround.rs`,
`completion.rs`), `querion-ui` (`panes.rs`, `pane.rs`, `picker.rs`,
`theme.rs`, `icons.rs`, `lib.rs`), `querion` (`app.rs`,
`activity.rs`, `list_dir.rs`, `instance.rs`, `main.rs`),
`querion-syntax` (`lib.rs`, grammar loading), `querion-config`
(`config.rs`, `default_keymap.toml`, retired keys),
`Cargo.toml`, `Cargo.lock`, `deny.toml` if it names the removed
crates, `docs/architecture/{scope,editing-model,ui,config,syntax,render,files,workspace,testing}.md`,
`docs/keymap.md`, `README.md`, `CHANGELOG.md`, `docs/roadmap.md`.

## Phase A — Retired keys

Retired config and theme keys and removed-command warnings, with
tests, before anything leaves: every later phase removes a key by
moving it to the retired list.

## Phase B — Windows and explorer (R1, R2)

The two largest: the second window, then the explorer, file
operations and `trash`.

## Phase C — Navigation extras (R3, R4, R10, R11)

Symbols and breadcrumbs, label jumps, marks and place pickers, picker
previews and frecency.

## Phase D — Rendering extras (R5, R6, R14)

Swatches and inlays, code-block tinting, file icons.

## Phase E — Leftovers (R7, R8, R9, R12, R13)

Word and in-document path completion, snippets, markdown and links,
tags, Problems and Locations, the profiler, injection layers.

## Phase F — Docs

Architecture files, `docs/keymap.md`, `README.md`, scope note that
change 006 removed these features, changelog.

## Tests

- Removed features lose their tests; the tests of what stays keep
  passing. Scene snapshots change only where a removed element was
  drawn (breadcrumb row, tints, swatches): each changed snapshot is
  reviewed.
- New: a config with every retired key loads with one warning per key
  and the rest applied; a keymap binding a removed command loads with
  a warning; the grid's JSON cell view highlights as before (snapshot).
- Checks per phase: `cargo nextest run -p` and `cargo clippy -p` for
  the crates touched, `make lint`, `make deny` after Phase B and E.
  The full check is left to the `CI` workflow.

## Definition of done

- R1–R14 gone: no command, key binding, request, config or theme key,
  module, test or bench of them left (`grep` for each command name is
  empty outside the retired list and the changelog).
- Old config files load with warnings only.
- `trash` and `pulldown-cmark` out of `Cargo.lock`.
- Docs describe only what stays; roadmap row and Status filled.
- Version raised one minor step, `Cargo.lock` updated, `CHANGELOG.md`
  section `## [x.y.z] - YYYY-MM-DD (untagged)` with **Breaking:**
  entries under Removed for each removed command and key.
- `CI` passes on the commit.

## Open risks to watch during implementation

- Hidden users of removed code: `list_dir.rs` serves both the explorer
  and prompt path completion; `markup.rs` serves popups and the grid;
  `set_blocks` (view blocks) must not leave with code blocks. Remove
  callers first, then let the compiler and `unreachable_pub` find the
  rest.
- `Request` variants dispatched in `app.rs` are listed exhaustively
  (change 235 of Glyph): removing a variant removes its arm.
- The status bar or dashboard may show removed commands as hints; the
  palette lists only registered commands.
- Snapshot churn hiding a real regression: review each changed
  snapshot, do not accept them in bulk.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Removed commands in keymaps warn through `resolve_with_warnings` as it was | A `RETIRED` list of the 18 removed commands in `keymap.rs`; bindings to them warn and are dropped, other unknown commands stay errors | The existing warning covered only gone `exp_` names; every other unknown command was an error, so old keymaps would have failed |
| Retired keys in `config.toml` and themes | Also `preview-panel-selection` under `[panels]`, `tree-guide` (only the picker trees used it), and `color-formats` in `languages.toml`, which `parse_retiring` now finds inside arrays of tables too; `languages.toml` warnings join the start-up problems | Each served only a removed feature; failing on them would break old files |
| Theme keys of removed features | The `dark` theme also loses its `markup.*` syntax names | Only the removed Markdown rendering asked for them |
| Remove the features' code | Also code left dead by the removal: `parse_until`, `Grid::statement`, `grammar_for`, `rows::fitting`, `overlay_ids`, `picks_one`, `root_label` and the components' `hover` hook | Their only callers left with R3, R11 and the breadcrumbs |
| JSON cell view checked by a snapshot | A unit test of `cell_markup` (indented, JSON syntax spans) | The cell view's highlighting is decided in `database_grid.rs`; a unit test pins it without a drawn frame |
| File icons kept for SQL, JSON, TOML, CSV, plain text, config, folder | TOML and YAML take the config icon, CSV and text the plain file icon | No CSV or text icon of its own existed; the plain one is what they showed |
| Second launch raised through its activation token in a new window | The one window asks for focus with `focus_window`; the token is still sent and unused | winit takes a token only when it creates a window, so a compositor may leave the window unraised |

## Status

Implemented in 0.4.0 (untagged): R1–R14 removed, retired config,
theme, `languages.toml` keys and keymap commands warn, `trash` and
`pulldown-cmark` out of `Cargo.lock`, docs updated. Crate tests,
`make lint` and `make deny` pass locally; `CI` pending.

| Deferred | Why | Where it would go |
|---|---|---|
| Restructuring what stays | Its own change | Change [007](007-readable-codebase.md) |
| Dropping retired-key warnings | Users need a release or two to clean their configs | A later change, from 1.0 at the latest |
