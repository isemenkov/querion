# Editing model

Emacs concepts as the frame, Helix selection-first editing as the
interaction. Source: custom-drawn research, "Reconciling Editing
Paradigms"; feature list in [scope.md](scope.md).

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
- **Commands do not keep state.** A command takes `&mut Context`, reads
  selections, and returns its effect as a `Transaction` plus new
  selections (see [core.md](core.md)). This makes them testable without
  a window and fits the undo history.

## Discoverability

A space-prefixed menu and a command palette list commands from the
registry with their current bindings, so the keymap can be found from
inside the editor.
