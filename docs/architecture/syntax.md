# Syntax (`glyph-syntax`)

Tree-sitter, compiled in, since change
[032](../plans/changes/032-tree-sitter-highlighting.md). Source:
custom-drawn research, "Advanced Tooling", and the research note
[Search, picker, grammars and LSP crates](../research/Search%2C%20picker%2C%20grammars%20and%20LSP%20crates.md).
Pure: no threads, no I/O; the binary runs parses on workers.

## Grammars

| Grammar | Crate | ABI | Highlight query |
|---|---|---|---|
| `json` | `tree-sitter-json` 0.24.8 | 14 | Glyph's own |
| `rust` | `tree-sitter-rust` 0.24.2 | 15 | the crate's |
| `toml` | `tree-sitter-toml-ng` 0.7.0 | 14 | Glyph's own |

- Runtime `tree-sitter` 0.27.1 loads ABI 13 to 15; a test loads every
  grammar and compiles its query, so a refused ABI fails `make ci`, not
  a run.
- `Grammar` names them (`json`, `rust`, `toml`); `GRAMMARS` lists them
  for `languages.toml` checks ([config.md](config.md#languagestoml)).
  Each query is compiled once, on first use.
- Query files: the grammar crates' MIT queries where they work, Glyph's
  own (MIT) in `crates/glyph-syntax/queries/<name>/highlights.scm`
  where they do not: the JSON crate's lists its key pattern before
  `(string)`, so under the precedence below keys would lose their
  color; the TOML crate's colors whole `pair` nodes and table keys as
  types. Helix's MPL-2.0 queries are not used, so the repo and
  `deny.toml` stay MIT-compatible without exceptions.
- Grammars as `.so` files at run time, user query files, injections
  (code in Markdown, doc comments) and shebang or modeline detection
  are deferred (change 032's deferral table).

## Parsing

- `parse(grammar, &Rope, old)` gives the parser the rope chunk by chunk
  through `parse_with_options`; no copy of the text. A fresh `Parser`
  per call (cheap next to a parse).
- Every parse runs on a worker
  ([concurrency.md](concurrency.md)): `Editor::take_requests` yields a
  `Request::Parse { document, version, grammar, text, old }` once per
  version whose tree is behind the text; `Editor::parse_result` takes
  the tree only while the document is still at that version. At most
  one parse runs per document and the newest request waits.
- `input_edits(changes, before)` turns a `ChangeSet` into `InputEdit`s:
  one per run of deletes and inserts, last run first, each in positions
  of the text before the change, so every edit's start lies in text the
  earlier edits left alone. Byte offsets come from the rope; rows follow
  the rope's line breaks (`\n`, `\r\n`, a lone `\r`) and columns count
  bytes. Tree-sitter's own rows count `\n` only, so after a lone `\r`
  the rows of edited nodes differ from a fresh parse's; Glyph reads only
  byte ranges from the tree, so nothing drawn changes.
- `Syntax { grammar, tree, edited }` lives in the `Document`.
  `Editor::apply`, `undo`, `redo`, `reload` and `restore` keep the text
  before the change (a rope clone) and apply its edits to the tree at
  once, so highlights move with the text until the new tree arrives.
- A document gets its syntax from its path through the language table
  when it opens, is restored, or gets a new path (`:write <path>`), and
  again when the table changes; only with whole-file features
  ([core.md](core.md#limits), 256 MiB).
- `Tree` wraps `tree_sitter::Tree`; two are equal when one is an
  unedited copy of the other, so `Request` keeps `PartialEq`.

## Highlighting

- `highlights(syntax, text, bytes)` runs the highlight query over the
  byte range (`QueryCursor::set_byte_range`). Text predicates (`#eq?`,
  `#match?`, `#any-of?`) read the node's rope chunks; others are
  ignored.
- Precedence as `tree-sitter-highlight` 0.27.1 (`src/lib.rs`, the loop
  after "Once a highlighting pattern is found"): where captures overlap
  the smaller node wins, and for one range the later pattern of the
  query wins. Tree-sitter's grammar queries are written for that.
- The captures are painted onto the range byte by byte, outer first,
  then cut into sorted, non-overlapping `Span { bytes, highlight }`.
  `Highlight::name()` is the capture name (`function.method`); the UI
  maps it to a theme color by its longest dotted prefix
  ([ui.md](ui.md#theme)).
- `Editor::highlights(view, lines)` covers the visible lines; a line
  over `HIGHLIGHT_LINE_LIMIT` bytes (4 KiB) gets none. The query costs
  about 0.4 µs per byte of one dense line (below), so 4 KiB costs about
  what 200 ordinary lines cost, and shaping such a line already takes
  milliseconds (K3).
- The last answer is kept (`Arc<[Span]>`) with the document, version,
  tree and line range it was computed for, so frames that only move the
  cursor or blink reuse it; an edit, a new tree or a scroll computes it
  again.

## Measurements

`make bench ARGS="--bench syntax"`, target `syntax` of `glyph-bench`
(change 032), release build in the dev container on the development
machine (Xeon E5-2630 v4, 20 threads), medians. Input: Glyph's
`glyph-editor/src/editor.rs` repeated to 1 MB and 100 MB (valid Rust,
no `ERROR` nodes).

| Bench | 1 MB | 100 MB |
|---|---|---|
| First parse | 262 ms (4.1 MB/s) | 24.4 s (4.1 MB/s) |
| Re-parse after one typed char, old tree edited | 1.37 ms | 73.6 ms |
| `input_edits` for that edit | 0.57 µs | 1.2 µs |
| Highlight query, 200 visible lines (about 7 KB) | 1.12 ms | 1.36 ms |

| One line of dense Rust | 1 KiB | 4 KiB | 16 KiB | 64 KiB |
|---|---|---|---|---|
| Highlight query | 0.54 ms | 1.66 ms | 7.2 ms | 29 ms |

- Parsing is linear at about 4 MB/s: a file at the 256 MiB whole-file
  limit takes about a minute to its first highlights, on a worker, with
  the text drawn plain meanwhile. The re-parse grows with the tree's
  depth and the reused nodes' count, 74 ms at 100 MB: under typing the
  tree lags the text by a few frames there, while the edited old tree
  keeps the highlights in place.
- The highlight query over 200 lines is above 1 ms, the threshold the
  plan set for a cache, hence the kept answer above. Typing still pays
  it once per key.
- The memory of a 100 MB tree was not measured; the trees live only in
  the documents and the parse jobs.

## Later

- Text objects (function, class, argument), expand / shrink selection
  and indentation from queries (S21).
- Injections, bold and italic styles, user grammars: change 032's
  deferral table.

## Settled questions

- Research proposed testing with "fake parsers that return hardcoded
  trees". Tree-sitter trees cannot be built by hand; the tests use the
  compiled-in grammars on small inputs.
- `tree-sitter` is a C library (`cc` at build time); the "pure Rust"
  goal does not hold here and that is accepted ([risks](risks.md)).
