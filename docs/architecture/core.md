# Text core (`querion-core`)

Pure crate: no I/O, no threads. Holds rope, positions, selections,
change sets and history: everything a transaction needs, nothing about
modes or commands. Documents, views, modes and commands live in
`querion-editor` ([editing model](editing-model.md),
[workspace](workspace.md)). Source: custom-drawn research, "Core
Editing Engine and Undo Architecture".

## Buffer

- Text is a rope (`ropey` 1.6.1): O(log n) edits anywhere, cheap
  clones for snapshots, line index built in. Chosen over gap buffer (slow
  with many cursors far apart) and piece table. Kept on 1.x: 2.x is
  still beta, and `regex-cursor` (search) needs `^1.6.1`. Other crates
  name it through `querion_core::{Rope, RopeSlice}` (`text` module), never
  `ropey` directly, so a move to 2.x touches one manifest.
- Line breaks are `\n`, `\r\n` and a lone `\r`, the LSP set: `ropey` is
  built with `cr_lines` and without `unicode_lines`, so NEL, U+2028,
  U+2029, VT and FF stay inside a line. Tree-sitter rows count `\n`
  only, so a lone `\r` gives different row numbers there; `InputEdit`
  points are Tree-sitter's, taken from the tree
  ([syntax.md](syntax.md#parsing)).
- An edit never joins a lone `\r` with a `\n` into one `\r\n`
  (change [026](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/026-lone-cr-joined-by-edits.md)):
  `change::keep_breaks` gives the change, on the edited text, that
  turns such a `\r` into the document's line ending (with an LF
  ending, the lone `\r`s right before it too), and `map_kept` maps a
  position through it so each replaced `\r` keeps its place.
  `Editor::apply` composes it into every command's and typed edit
  before the history records it; undo, redo, `reload` and `restore`
  apply text exactly. Pairs inside one inserted text, and a `\r` or
  `\n` that was half of a `\r\n` before, are left alone.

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
- `clamped_char(text, line, col, encoding)` (change
  [051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md)): the forgiving LSP
  reading, a line past the end the text end, a column past the line's
  end its end, a column inside a char that char's start. Columns up to
  256 units are found by walking the line, faster than the rope's
  unit conversions on lines of code.

## Line tables

`line_table` module (change
[162](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/162-screen-rows-once.md), moved from
`querion-ui`, where change [102](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/102-pane-rope-walks.md)
added it). `LineTable::new(text, lines)` reads a run of lines in one
pass over the rope's chunks from the first one: each line's char
offsets of its start, content end and break end, its byte offsets, and
its text without the break borrowed from its chunk when it lies in
one (a line across chunks slices the rope). `line_of` finds a char's
line by binary search inside the run, by the rope outside it. The
panes and `ViewRows::with_lines` use it. Tests compare it with the
rope's own lookups for every text of up to four of `a`, `日`, `👍`,
`\u{85}`, `\r`, `\n`, `\r\n` and every run of its lines, and over a
text of many chunks.

## Diff

`diff::diff(old, new)` (change
[051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md)): the change from one
text to another for formatting results, so cursors and marks stay on
their text and the undo step is small. `similar` (Myers) compares lines
first; each changed run of at most `CHAR_DIFF_LINES` (200) lines is
compared again by chars, a longer one replaced whole. `DIFF_DEADLINE`
(500 ms) caps the work, after which the runs found so far are replaced
whole. `similar` 3.2.1 (change
[108](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/108-similar-3.md)) gives ops that each start
where the one before ends, in line, char and word diffs; 2.7.0 did not,
and a property test now holds that. Property test: the old text with
the changes is the new one. A 10 000-line file with 100 changed lines
diffs in about 3.4 ms (`querion-bench`, `navigation`; 4.9 ms on 2.7.0).

`diff::lines(base, current) -> Vec<LineHunk>` (change
[060](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/060-diff-hunks.md)): the changed lines of the
git signs, `LineHunk { base, current }` in rope lines, sorted.
`imara-diff` 0.2: lines with their breaks are the tokens (borrowed
`&str` when in one chunk), Myers, then `postprocess_with_heuristic`
with the indent heuristic (tab width 8, as git's), so hunk edges match
`git diff`. Equal lines at both ends, but for `SLIDE_CONTEXT` (128),
are found by comparing chunks and left out first. A hunk can slide
through a run of equal lines past that edge, where the lines left out
would move it (the heuristic slides a group as far as it goes, then
picks one of the last 100 positions, scoring 20 lines around each):
when the first or last hunk lands within `SLIDE_REACH` (122) lines of
a trimmed edge, that end is diffed again with four times the context,
until none does (change
[233](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/233-diff-trim-slide-edge.md)). Beyond that
reach the trimmed hunks are the whole diff's; a group aligned with a
removal lands as over the whole texts. `line_count` leaves out the
empty line ropey counts after a final break, as git does.
Tests: hunks recorded from `git diff --no-index -U0` for fixed pairs
(sliders the indent heuristic moves included), a property that the
base with each hunk's lines replaced is the current text, one that
trimmed hunks equal the whole diff for edits over 128 lines from both
ends, one that they do for edits in and next to runs of 100 to 400
equal lines, the case of change 227 pinned to `git diff`'s lines, and
`equal_ends` and `common` over hand-split chunks. Numbers in
[git.md](git.md#diff-measurements).

## Graphemes

`grapheme` module: `is_grapheme_boundary`, `next_` / `prev_` /
`nth_next_` / `nth_prev_grapheme_boundary`, `snap_to_grapheme_next` /
`_prev`. Extended clusters (UAX #29, `unicode-segmentation`), char
indices in and out, clamped at `0` and `len_chars`. A
`GraphemeCursor` is fed `ropey` chunks directly, no copy of the line.
`graphemes(slice)` (change
[225](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/225-inline-diagnostics-placement.md)) walks a
slice's graphemes in order, split exactly where
`next_grapheme_boundary` steps (cap points included), looking a chunk
up once per chunk rather than once per grapheme; each item is a
`Cow<str>` borrowed from its chunk, owned only for a grapheme crossing
a chunk edge.

`unicode-segmentation` 1.13.3 miscounts regional indicators (and InCB
linkers) when one cursor is carried across a chunk edge and then asks
for pre-context, which splits flags. No cursor outlives its chunk: at
an edge the edge is tested with a fresh cursor and stepping restarts
there. Tests use `ropey`'s `small_chunks` (9-byte chunks) so this path
runs on every generated text.

Every step scans at most about `3 * SCAN_CAP` bytes (`SCAN_CAP` = 4 096,
change [104](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/104-grapheme-scan-cap.md)). Two kinds of
position count as boundaries beyond UAX #29, both decided by the text
alone, so a step always lands where `is_grapheme_boundary` holds and
snapping keeps it there:

- a position whose rule needs more than `SCAN_CAP` bytes of text before
  it: past the first 4 KiB of a run of regional indicators each one
  stands alone;
- a cap point: the first char start at or after a multiple of
  `SCAN_CAP` bytes (of the slice) with no UAX #29 boundary in the
  `SCAN_CAP` bytes before it. A cluster longer than 4 KiB splits there,
  the same pieces stepping forward and back; motions, deletes and
  selections move through it piece by piece. Drawing is unaffected.

Real clusters are tens to hundreds of bytes and never reach either
case. Testing a cap point scans its window of about 4 KiB, a cost
only grid positions that are no UAX #29 boundary pay; every other
position adds a modulo test.

## Search

`search` module (change
[031](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/031-search-and-replace.md)), over
`regex-cursor` ([workspace](workspace.md#dependencies)), which runs the
`regex-automata` meta engine over the rope's chunks with no copy.
`Query::new(pattern)` compiles multi-line, CRLF-aware (`^` / `$` at
`\n`, `\r\n`, lone `\r`, never between `\r` and `\n`), Unicode on, and
smart case: case-insensitive unless a literal of the parsed pattern is
an uppercase letter (`\W`, `\p{Greek}` do not count); `SearchError`
carries the parser's one-line message (`unclosed group`). Every match
is non-empty and widened to grapheme boundaries (`e` in `e` + U+0301
selects the cluster), offsets in chars. The module iterates matches
itself: each search runs on a fresh `Input` from the previous match's
end (one char on after an empty match), since `regex-cursor` 0.1.5's
`find_iter` / `captures_iter` reuse one cursor and lose a match that
starts right at the previous one's end in some texts (change
[048](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/048-adjacent-search-matches.md)); a cost of
under 10 % on `find_all` over 100 MB of dense hits.

- `find_next(text, query, from, bound)`: the first match starting at
  or after `from`, else wrapped from the text start; `find_prev` the
  last one ending at or before `from`, else the text's last. `Found {
  range, wrapped }`. Both scan about `bound` bytes at most.
- `find_prev` scans windows that start at line starts, 64 KiB first,
  doubling backwards; a hit counts once it starts past its window's
  first line (or the window reached the bound), so for patterns within
  one line it is exactly the last match of forward iteration from the
  text start (property test); a match across lines that such
  iteration would skip can be found instead.
- `find_all(text, query, bound, cap)`: every match in order, merged
  where widening made them overlap, at most `cap`, `capped` when more
  exist.
- `matches_in(text, query, range)`: the matches inside a range, with
  the text around it seen by `^`, `$` and `\b` (an `Input` span, not a
  slice).
- `replacements(text, query, range, replacement)`: an `Edit` per match
  inside the range, not widened, with `$1`, `${name}`, `$$` filled in
  through `regex-automata`'s `interpolate::string` and the group names
  of the compiled pattern.
- `escape(text)`: `regex-syntax`'s escape.

Until the worker's next answer the editor keeps the edits since the
last one next to its hits (`Hits::push`, a change set clone, O(1) per
key at any hit count) and maps them on read (change
[101](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/101-hits-mapped-on-read.md)):
`Hits::overlapping(from, to)` takes the window back through the kept
edits, widened over replaced text, maps the last answer's hits in it
forward edit by edit, dropping those an edit deleted from or inserted
into, and cuts them to the window. With no kept edit it borrows the
answer's slice. At 32 kept edits the next one composes them all and
maps every hit once (1.9 ms at `HIT_CAP`, once per 33 keys without an
answer); a hit an edit touched and a later one restored is back after
that fold. A read costs about 0.5 µs per kept edit for the 54 hits of
a 60-line window at `HIT_CAP`, 17 µs at 32. `ranges()`, `index_of` and
`capped` stay the last answer's while provisional; their readers
(scrollbar ticks, the hit count) skip provisional hits.

## Selections

`selection` module, char indices like `position`. `Selection` does not
know the text: `is_within(len)` checks bounds, `Transaction::apply`
rejects a selection past the new length.

- `Range { anchor, head }`: gap indices, may be empty (a plain cursor);
  `from()` / `to()` are min / max. The core is neutral on cursor shape;
  the block and gap cursors of the modes are `querion-editor`'s
  [cursor model](editing-model.md#cursor-model).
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
  many in one walk, sorting their order first unless they come
  sorted. Mapping through `a.compose(&b)` equals mapping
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

`querion-core::history` (change [005](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/005-undo-tree.md)).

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
does not make the rope lazy. Load fully; past a size limit, turn off
whole-file features (highlighting, LSP sync, whole-file search) and say
so in the status bar. Change
[006](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/006-large-file-benchmark.md) measured this
(`make bench`, crate `querion-bench`) and holds: a 1 GB file opens in
about 2.2 s on a worker, the rope takes 1.15× the file, and every
UI-thread operation stays in the microseconds at 1 GB.

### Limits

| Limit | Value | Rule |
|---|---|---|
| Whole-file features | 256 MiB | Open plus one full pass takes 1 s, from the throughputs at 100 MB and 1 GB, rounded down to a power of two MiB (fit: 1.95 ns per byte, 1 s at 489 MiB) |
| Long lines | none from the core | Position conversion, grapheme stepping and slicing on a 1 GB line stay under 2 µs. Shaping and rendering (K2, K3) set their own per-line limit; highlighting stops at 4 KiB per line (`HIGHLIGHT_LINE_LIMIT`, [syntax.md](syntax.md#highlighting)) |
| Grapheme scanning | none yet | One cluster of 10 MB takes 91 ms to step over; a cap is a follow-up change (below) |

`querion-editor` applies the whole-file limit: `WHOLE_FILE_LIMIT` (bytes,
inclusive) sets `Document::whole_file_features` once when the document
is opened, so features do not flip while editing near the limit; S13
opens files through it. S08 makes it a config key. S20 and S22 may lower
it for their feature and say so in their plan.

### Measurements

Host: Intel Xeon E5-2630 v4 (10 cores, 20 threads, 2.2 GHz), 31 GiB
RAM, Linux 7.2.14, Rust 1.99.1, `bench` profile (thin LTO, one codegen
unit), dev container, desktop running. Slower median of two runs.
Inputs are generated in memory: mixed-width UTF-8 lines of 0–120
bytes with every 10th break `\r\n` (`multi`), the 1 GB text with
breaks replaced by spaces (`line`), and `a` followed by U+0301 to
10 MB, one grapheme (`cluster`). Edits run on a clone of the rope, so
they include copying the shared path, as with a snapshot held by a
worker.

| # | Operation | 1 MB | 100 MB | 1 GB | 1 GB line | 10 MB cluster | Budget |
|---|---|---|---|---|---|---|---|
| 1 | Open (`Rope::from_reader`) | 537 MB/s | 593 MB/s | 447 MB/s (2.24 s) | 449 MB/s | 475 MB/s | — |
| 2 | Full pass (`chunks` to a sink) | 72 GB/s | 51 GB/s | 22 GB/s (45 ms) | 23 GB/s | 34 GB/s | — |
| 3 | `Rope::clone` | 9 ns | 10 ns | 12 ns | 9 ns | 17 ns | 1 ms |
| 4 | Insert one char | 2.0 µs | 2.7 µs | 5.1 µs | 5.1 µs | 3.6 µs | 1 ms |
| 5 | 1 000 cursors, one char each | 1.3 ms | 1.9 ms | 2.7 ms | 2.4 ms | 2.9 ms | 4 ms |
| 5 | 10 000 cursors | 4.6 ms | 20 ms | 43 ms | 44 ms | 24 ms | — |
| 6 | History apply, then undo | 2.9 µs | 3.7 µs | 5.1 µs | 4.8 µs | 3.5 µs | 1 ms |
| 7 | 200th keystroke of a merged group | 1.4 µs | 1.5 µs | 1.5 µs | 1.4 µs | 1.4 µs | 1 ms |
| 7 | Undo of that group | 0.6 µs | 0.7 µs | 1.0 µs | 1.5 µs | 0.8 µs | 4 ms |
| 8 | char → line/col, last char | 0.6 µs | 0.6 µs | 1.0 µs | 0.9 µs | 0.4 µs | 1 ms |
| 8 | line/col → char | 0.7 µs | 0.8 µs | 1.3 µs | 0.6 µs | 0.5 µs | 1 ms |
| 8 | line/col → UTF-16 col | 1.4 µs | 1.7 µs | 2.3 µs | 1.2 µs | 0.8 µs | 1 ms |
| 8 | UTF-16 col → line/col | 1.7 µs | 2.0 µs | 2.9 µs | 1.8 µs | 2.6 µs | 1 ms |
| 9 | Next grapheme boundary, middle | 0.2 µs | 0.3 µs | 0.4 µs | 0.3 µs | 115 µs | 1 ms |
| 9 | Previous grapheme boundary, middle | 0.2 µs | 0.3 µs | 0.3 µs | 0.3 µs | 110 µs | 1 ms |
| 10 | 200 lines from the middle, chunks walked | 123 µs | 72 µs | 89 µs | — | — | 1 ms |
| 11 | 10 000 chars of a line, chunks walked | — | — | — | 0.8 µs | 1.0 µs | 1 ms |

Row 9 is from change [104](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/104-grapheme-scan-cap.md)
(Rust 1.100.0, otherwise the same setup); before it the 10 MB cluster
took 102 ms and 31 ms.

Allocation counts per operation are in the `make bench` output.

Memory (`large_file_memory`, resident set from `/proc/self/status`,
each input in its own process):

| Input | Rope / input | Peak during open / input | History per sealed one-char revision |
|---|---|---|---|
| 1 MB | 1.19 | 2.20 | 544 B |
| 100 MB | 1.15 | 2.15 | 544 B |
| 1 GB | 1.15 | 2.15 | 544 B |

Budgets were rope ≤ 1.5× and open peak ≤ 2.5× (input plus rope plus
transient); both hold. History grows by about 544 B per revision
regardless of file size: 10 000 revisions take about 5 MiB, which is
the input for the deferred history limit (change 005).

Search (`search` target, change 031, one run, `multi` inputs, pattern
`fn` for hits and a 17-byte literal that never occurs for misses):

| Operation | 1 MB | 100 MB | At 256 MiB (fit) |
|---|---|---|---|
| `find_next` miss (scan to the end, then wrapped from the start) | 0.59 ms | 79 ms | about 0.2 s |
| `find_prev` miss (doubling windows, then wrapped) | 1.2 ms | 182 ms | about 0.47 s |
| `find_all`, every `fn` | 0.59 ms | 75 ms | — (worker) |
| `find_all`, no match | 0.29 ms | 40 ms | — (worker) |

A UI-thread search over a document at the whole-file limit stays under
the 0.5 s of change 028's scans; a miss with `?` is the slowest case,
since each doubled window rescans the one before.

The one broken budget is grapheme stepping inside a huge cluster:
`GraphemeCursor` walks the whole cluster, about 37 ns per char forward
and 13 ns back, so stepping forward crosses 1 ms at a cluster of about
27 000 chars (54 KB of combining marks). Real text never has clusters
that long; fuzzed or hostile input can. A cap on how far stepping scans
is a follow-up change; change
[098](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/098-profiling-research.md) measured one: at a
cap of 1 000 chars a step in the 10 MB cluster takes 36 µs forward and
14 µs back (10 000: 339 / 117 µs), and recommends 1 000. 10 000 cursors take 43 ms at 1 GB, mostly
building and mapping one change set over a long rope; recorded, no
budget.

## Open questions

- Research says the history is a "DAG" and that "redo is applying the
  inverse"; both are wrong (it is a tree; undo applies the inverse).
  Written here as corrected.
