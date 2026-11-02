# Editing model

Emacs concepts as the frame, Helix selection-first editing as the
interaction. Source: custom-drawn research, "Reconciling Editing
Paradigms"; feature list in [scope.md](scope.md).

Crate: `glyph-editor` (pure) owns `Editor`, `Document` (text, history,
syntax tree), `View`, modes, the command registry, `Context` and the
commands. It builds on `glyph-core` for text and transactions,
`glyph-syntax` for trees and `glyph-config` for settings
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

`glyph-editor` (change [007](../plans/changes/007-editor-documents-views-modes.md)):

- **Ids.** `DocumentId`, `ViewId`: numbers from per-kind counters,
  never reused, so a stale request or worker result cannot hit a new
  document.
- **Documents.** `Document`: rope, `History`, optional path, a
  `version` raised by every change to the text (apply, undo, redo; not
  by selection-only or identity changes), and the whole-file flag
  ([core.md](core.md#limits)) set once on open. Text changes only
  through `Editor`. A document with no view stays open.
- **Views.** `View`: its document and its selection. Scroll position
  and viewport height join it in S10: two views of one document scroll
  independently, and page down or "keep the cursor visible" are
  commands that run without a window.
- **Always one view.** `Editor::new` opens an empty scratch document in
  a focused view; closing the last view (or the document of every
  view) is an error. Closing the focused view focuses the newest
  remaining one.
- **Edits.** `Editor::apply / undo / redo` take the view the edit comes
  from: that view gets the transaction's selection (or its own mapped),
  every other view on the document maps its selection through the
  change. `set_selection` records nothing in the history.
- **Mode.** `Mode { Normal, Insert }`, one per editor, following focus
  (select mode in S17).
- **Seal rules.** The focused document's history is sealed on a mode
  change, when focus moves to another view (or the focused view
  closes), and after every command whose mode after it is not insert,
  also when it fails. Only insert-mode typing merges into one undo step.
- **Commands.** `Command { name, doc, run }` with `run` a plain
  function; `Registry` keyed by name, iterated in name order, duplicate
  names refused. `Editor::run(name, Invocation { count, register, now })`
  is the one entry point for keymaps, palette and `:` commands; the
  caller passes the time of the input event.
- **Requests.** `Request::{Open, Save, Quit}` queued with
  `Context::request`, taken by the binary with `Editor::take_requests`.
  `Save` carries a rope clone and the document version it was taken at.

## Discoverability

A space-prefixed menu and a command palette list commands from the
registry with their current bindings, so the keymap can be found from
inside the editor.
