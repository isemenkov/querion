# Text core (`glyph-core`)

Pure crate: no I/O, no threads. Holds rope, positions, selections,
change sets and history: everything a transaction needs, nothing about
modes or commands. Documents, views, modes and commands live in
`glyph-editor` ([editing model](editing-model.md),
[workspace](workspace.md)). Source: custom-drawn research, "Core
Editing Engine and Undo Architecture".

## Buffer

- Text is a rope (`ropey` 1.6.1): O(log n) edits anywhere, cheap
  clones for snapshots, line index built in. Chosen over gap buffer (slow
  with many cursors far apart) and piece table. Kept on 1.x: 2.x is
  still beta, and `regex-cursor` (search) needs `^1.6.1`. Other crates
  name it through `glyph_core::{Rope, RopeSlice}` (`text` module), never
  `ropey` directly, so a move to 2.x touches one manifest.
- Line breaks are `\n`, `\r\n` and a lone `\r`, the LSP set: `ropey` is
  built with `cr_lines` and without `unicode_lines`, so NEL, U+2028,
  U+2029, VT and FF stay inside a line. Tree-sitter rows count `\n`
  only, so a lone `\r` gives different row numbers there (S20).

## Positions

`position` module, free functions over `RopeSlice`; every conversion is
checked and returns `PositionError` instead of panicking.

- Storage unit: char index. `LineCol { line, col }`, both 0-based,
  `col` in chars.
- `char_to_line_col` is total for `0..=len_chars`. `line_col_to_char`
  accepts a `col` on the line break chars, and `col == line length` only
  on the last line, so the two are a bijection. `line_content_len`
  gives the length without the break, for callers that clamp.
- `char_to_byte` / `byte_to_char` (Tree-sitter): a byte inside a char
  is an error.
- `line_col_to_encoded` / `encoded_to_line_col` with `Encoding::{Utf8,
  Utf16, Utf32}`: column in code units from the line start, for the
  negotiated LSP `PositionEncodingKind`. A column inside a char (a UTF-8
  continuation byte or between surrogates) is an error; LSP clamping
  rules are layered on top in S22.

## Graphemes

`grapheme` module: `is_grapheme_boundary`, `next_` / `prev_` /
`nth_next_` / `nth_prev_grapheme_boundary`, `snap_to_grapheme_next` /
`_prev`. Extended clusters (UAX #29, `unicode-segmentation`), char
indices in and out, clamped at `0` and `len_chars`. A
`GraphemeCursor` is fed `ropey` chunks directly, no copy of the line.

`unicode-segmentation` 1.13.3 miscounts regional indicators (and InCB
linkers) when one cursor is carried across a chunk edge and then asks
for pre-context, which splits flags. No cursor outlives its chunk: at
an edge the edge is tested with a fresh cursor and stepping restarts
there. Tests use `ropey`'s `small_chunks` (9-byte chunks) so this path
runs on every generated text.

## Selections

`selection` module, char indices like `position`. `Selection` does not
know the text: `is_within(len)` checks bounds, `Transaction::apply`
rejects a selection past the new length.

- `Range { anchor, head }`: gap indices, may be empty (a plain cursor);
  `from()` / `to()` are min / max. The core is neutral on cursor shape;
  block-cursor and one-grapheme-wide rules belong to commands (S07).
- `Selection`: non-empty `Vec<Range>` plus a primary index, private
  fields; `point`, `single`, `new(ranges, primary)` (`SelectionError`
  on no ranges or a bad primary), `transform(f)`.
- Normal form, kept after every constructor, `transform` and `map`:
  sorted by `from`; ranges merge when they overlap, when one is empty
  and strictly inside the other, or when both are empty at one point.
  Touching ranges (`a.to == b.from`) and a cursor at the edge of a range
  stay separate, so one range per line survives. A merged range spans
  both, takes the direction of the one with the larger `to`, and is the
  primary if either was.

## Transactions

- Every edit is a `Transaction`: a `ChangeSet` (sequence of `Retain(n)`,
  `Delete(n)`, `Insert(text)` covering the whole document) plus the
  selections after the edit (`None`: the caller maps the old one).
- A multi-selection edit is one `ChangeSet`, applied atomically:
  `ChangeSet::from_edits(len, edits)` takes `Edit { from, to, text }`
  sorted by `from`, not overlapping (inserts at one point keep their
  order); `Transaction::change_by_selection` builds one edit per range.
  Bad edits are a `ChangeError`, never a panic.
- Canonical ops: no zero-length op, no two neighbouring ops of one kind,
  an insert before a delete at one position. Inserts cache their char
  count. One private builder emits ops for `from_edits`, `compose` and
  `invert`. Equal effects can still give different ops (delete `a` and
  insert `a` vs retain), so tests compare applied text.
- `apply` checks `len_before` against the rope first and leaves it
  unchanged on a mismatch; one `remove` / `insert` per op.
- `ChangeSet`s compose (`a.compose(&b)`, one linear walk) to merge
  keystrokes into one undo step, and invert against the document they
  were applied to (`invert(original)`, deleted text copied out of it).
  The inverse restores text only; restoring the selection is the
  history's job (S05).
- Mapping: a delete with the inserts next to it is one replaced span
  `[from, to]`, endpoints included; a position in it goes to the start
  (`Assoc::Before`) or end (`Assoc::After`) of the inserted text.
  Positions past `len_before` clamp to `len_after`. `map_positions` maps
  many in one walk. Mapping through `a.compose(&b)` equals mapping
  through `a` then `b` outside the composed replaced spans only: `a`
  inserting `ab` at 2 and `b` deleting 1..3 maps 1 (`After`) to 1
  sequentially and to 2 composed.
- `Selection::map`: a cursor maps with `After` (text typed at it goes
  before it); a range maps `from` with `After` and `to` with `Before`,
  so text inserted at its edges stays outside, unless both ends fall in
  one replaced span: then it covers the new text, or becomes a cursor.
  Direction is kept. Marks and diagnostics map through the same
  functions.

## History

`glyph-core::history` (change [005](../plans/changes/005-undo-tree.md)).

- Undo is a tree, not a stack: an edit after undo starts a new branch;
  older branches stay reachable.
- Layout: an arena of nodes, node 0 the root (the text the history was
  created for). Each node stores its change set, the inverse (computed
  from the rope before the edit), the selections before and after it,
  its parent, depth, the child last visited, and the time of its last
  edit. Nodes are never removed; a `Revision` is the node's index, so
  ids follow creation order.
- `History::apply(tx, selection_before, rope, now)` checks the rope and
  the selection against the current revision, applies the transaction
  and records it; on error rope and history are unchanged. The
  selection after is the transaction's, or `selection_before` mapped.
  Change sets that change nothing are not recorded. The caller passes
  the time; the core never reads the clock.
- Grouping: an edit merges into the current revision (changes composed,
  inverses composed in reverse order) while the group is open, less
  than the pause (default 1 s, `Duration::ZERO` turns it off) has
  passed since the last edit, and `selection_before` equals the
  selection the last edit left, so any cursor move between edits splits.
  Any edit can merge; the caller decides what one step is by calling
  `seal()` after every normal- and select-mode command, on mode change
  and on save. Only insert-mode edits therefore merge, and a saved
  revision is never changed in place. Undo, redo and jumps seal too.
- Undo applies the inverse and restores the selection before; redo
  re-applies the change set with the selection after and follows the
  child last undone from (or the newest after an edit).
- `jump_to(revision)` goes through the lowest common ancestor in one
  composed change set; the selection is the target's selection after,
  or for a jump to an ancestor the selection before the last node
  undone. `earlier(n)` / `later(n)` jump by creation order across
  branches (Vim `g-` / `g+`); `revision_at(time)` gives the newest
  revision edited at or before `time`.
- Every move returns the applied `Transaction`, so the document layer
  updates syntax, LSP and other views' selections without recomputing.
- The stored selections belong to the view that made the edit; other
  views map theirs through the returned transaction (S06).
- No limit on history size yet; every revision keeps its inserted and
  deleted text.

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
