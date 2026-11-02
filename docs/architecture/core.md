# Text core (`glyph-core`)

Pure crate: no I/O, no threads. Holds rope, positions, selections,
change sets and history: everything a transaction needs, nothing about
modes or commands. Documents, views, modes and commands live in
`glyph-editor` ([editing model](editing-model.md),
[workspace](workspace.md)). Source: custom-drawn research, "Core
Editing Engine and Undo Architecture".

## Buffer

- Text is a rope (`ropey`, proposed): O(log n) edits anywhere, cheap
  clones for snapshots, line index built in. Chosen over gap buffer (slow
  with many cursors far apart) and piece table.
- Positions are char indices into the rope; conversions to line/column,
  bytes (Tree-sitter) and UTF-16 (LSP) live in one module.

## Transactions

- Every edit is a `Transaction`: a `ChangeSet` (sequence of `Retain(n)`,
  `Delete(n)`, `Insert(text)` covering the whole document) plus the
  selections after the edit.
- A multi-selection edit is one `ChangeSet`, applied atomically.
- `ChangeSet`s compose (`a.compose(b)`) to merge keystrokes into one
  undo step, and invert against the document they were applied to.
- Selections, marks and diagnostics positions are mapped through a
  `ChangeSet` after it is applied.

## History

- Undo is a tree, not a stack: an edit after undo starts a new branch;
  older branches stay reachable.
- Each node stores the transaction and its inverse. Undo applies the
  inverse; redo applies the transaction again.
- Grouping: inserts are merged into one node until a mode change, a
  cursor move or a pause.

## Large files

The rope holds the whole file in memory. `mmap` speeds up reading but
does not make the rope lazy. Start with: load fully; past a size limit,
turn off whole-file features (highlighting, LSP sync) and say so in the
status bar. Validate with a benchmark before anything else (see
[roadmap](../roadmap.md)).

## Open questions

- Research says the history is a "DAG" and that "redo is applying the
  inverse"; both are wrong (it is a tree; undo applies the inverse).
  Written here as corrected.
- `ropey` 1.x vs 2.x (2.0 changes to byte indexing): decide in the
  plan that adds it.
