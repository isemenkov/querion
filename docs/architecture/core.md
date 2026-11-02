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
