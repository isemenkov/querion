# Syntax (`glyph-syntax`)

Tree-sitter, compiled in, since change
[032](../plans/changes/032-tree-sitter-highlighting.md). Source:
custom-drawn research, "Advanced Tooling", and the research note
[Search, picker, grammars and LSP crates](../research/Search%2C%20picker%2C%20grammars%20and%20LSP%20crates.md).
Pure: no threads, no I/O; the binary runs parses on workers.

## Grammars

| Grammar | Crate | ABI | Highlight query | Other queries |
|---|---|---|---|---|
| `go` | `tree-sitter-go` 0.25.0 | 15 | Glyph's own | Glyph's own |
| `javascript` | `tree-sitter-javascript` 0.25.0 | 15 | the crate's, its JSX query, then Glyph's | Glyph's own |
| `json` | `tree-sitter-json` 0.24.8 | 14 | Glyph's own | Glyph's own |
| `lua` | `tree-sitter-lua` 0.5.0 | 15 | Glyph's own | Glyph's own |
| `php` | `tree-sitter-php` 0.25.1 (`LANGUAGE_PHP`) | 15 | the crate's, then Glyph's | Glyph's own |
| `python` | `tree-sitter-python` 0.25.0 | 15 | Glyph's own | Glyph's own |
| `rust` | `tree-sitter-rust` 0.24.2 | 15 | the crate's | Glyph's own |
| `toml` | `tree-sitter-toml-ng` 0.7.0 | 14 | Glyph's own | Glyph's own |
| `tsx` | `tree-sitter-typescript` 0.23.2 (`LANGUAGE_TSX`) | 14 | JavaScript's, its JSX query, TypeScript's, then Glyph's | as `typescript`, with the JSX parts |
| `typescript` | `tree-sitter-typescript` 0.23.2 (`LANGUAGE_TYPESCRIPT`) | 14 | JavaScript's, TypeScript's, then Glyph's | Glyph's own |

- Runtime `tree-sitter` 0.27.2 loads ABI 13 to 15; a test loads every
  grammar and compiles its queries, so a refused ABI fails `make ci`,
  not a run. All grammar crates share one `tree-sitter-language`.
- `Grammar` names them; `GRAMMARS` lists them for `languages.toml`
  checks ([config.md](config.md#languagestoml)). Each query is compiled
  once, on first use, from its parts joined in order (`Queries` in
  `grammar.rs`): a part is a crate's query or a file under
  `crates/glyph-syntax/queries/<dir>/`. In a highlight query a later
  part wins over an earlier one (below), so Glyph's part after a
  crate's corrects it. `ecma/` holds the text object, indent and block
  patterns JavaScript, TypeScript and TSX share, `jsx/` the JSX ones
  of JavaScript and TSX (the TypeScript grammar has no JSX nodes);
  TSX takes TypeScript's files.
- Highlight queries (change
  [120](../plans/changes/120-go-python-lua-php-js-ts.md)): the grammar
  crates' MIT queries where they work under the precedence below,
  Glyph's own (MIT) where they do not. The JSON crate's lists its key
  pattern before `(string)`, so keys would lose their color; the TOML
  crate's colors whole `pair` nodes and table keys as types. The Go
  and Python crates' end with `(identifier) @variable` and
  `(attribute) @property`, so function names and method calls lost
  their color; the Lua crate's uses capture names no theme knows
  (`@field`, `@parameter`, `@repeat`, `@conditional`). The PHP and
  JavaScript crates' work and get a Glyph part: declaration names of
  classes, interfaces, traits and enums as `type` (PHP left them plain,
  JavaScript made class names `constructor`), parameters as
  `variable.parameter`, attributes. TypeScript's crate query is written
  to follow JavaScript's, as its `tree-sitter.json` lists; its
  `^[A-Z]` identifiers as `type` would turn `LIMIT` and `const View =
  () =>` into types, which Glyph's TypeScript part sets back to
  `constant` and `function`. A test per grammar checks keywords,
  strings, comments, function definitions and calls, methods, types,
  properties, numbers, constants, parameters and (JSX, TSX) tags on
  the fixtures in `crates/glyph-syntax/tests/fixtures/`. Helix's
  MPL-2.0 queries and nvim-treesitter's Apache-2.0 ones are not used,
  so the repo and `deny.toml` stay MIT-compatible without exceptions.
- Capture names the bundled themes do not color, on purpose:
  `variable` (plain text is the foreground already) and `embedded`
  (`${…}` and f-string substitutions, colored by their contents). A
  test checks every other capture name of every grammar has a theme
  key by dotted prefix; change 120 added `module` and `tag`.
- The grammar crates ship no text object, indent, symbol or block
  queries; Glyph writes its own `textobjects.scm`, `indents.scm`,
  `symbols.scm` and `blocks.scm` for each (changes
  [033](../plans/changes/033-syntax-text-objects.md), 079, 132, 120).
- Grammars as `.so` files at run time, user query files, injections
  (code in Markdown, doc comments) and shebang or modeline detection
  are deferred (change 032's deferral table; injections are change
  [121](../plans/changes/121-injections.md)).

## Parsing

- `parse(grammar, &Rope, old)` gives the parser the rope chunk by chunk
  through `parse_with_options`; no copy of the text. A fresh `Parser`
  per call (cheap next to a parse).
- `parse_until(grammar, &Rope, stop)` parses without an old tree and
  asks `stop` through Tree-sitter's progress callback, about every
  0.02 ms; `None` once it says true, within about 5 ms at 1 MiB
  (change [087](../plans/changes/087-preview-parse-cap-research.md)).
  The picker preview's parse uses it, stopping once a newer preview is
  asked or the picker closes (change
  [089](../plans/changes/089-preview-plain-first-cancel.md)).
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
  unedited copy of the other, so `Request` keeps `PartialEq`;
  `Tree::id` is that identity.
- `changed_bytes(old, new)` gives `Tree::changed_ranges` as byte
  ranges: where the node structure of the re-parsed tree differs from
  the edited old one. A token whose text changed but whose kind stayed
  may be left out; its line was queried again at the edit already.

## Highlighting

- `highlights(syntax, text, bytes)` runs the highlight query over the
  byte range (`QueryCursor::set_byte_range`). Text predicates (`#eq?`,
  `#match?`, `#any-of?`) read the node's rope chunks; others are
  ignored.
- Precedence as `tree-sitter-highlight` 0.27.1 (`src/lib.rs`, the loop
  after "Once a highlighting pattern is found"): where captures overlap
  the smaller node wins, and for one range the later pattern of the
  query wins. Tree-sitter's grammar queries are written for that. The
  captures are ordered by their whole nodes, not their cut bounds, so
  a byte's color does not depend on where the range starts (change
  [099](../plans/changes/099-highlight-precedence.md)).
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
- Each document keeps its highlights per line (`LineSpans` in
  `Document`, change
  [100](../plans/changes/100-highlights-per-line.md)): spans in bytes
  from the line start with the line's length. `Editor::highlights`
  queries only the lines it lacks, consecutive ones as one query, and
  joins the cached lines into the answer. `Document::edited` drops the
  lines each edit touched (and the line before a `\n` typed after a
  lone `\r`) and renumbers the lines after them; a taken parse drops
  the lines its changed ranges reach, a parse without an old tree all
  of them. A grammar change, a replaced log text, or a text whose line
  count differs from the cache's starts it over. After each answer the
  cache keeps only the lines within one screen of what the document's
  views asked for last. Exact because a line's colors do not depend on
  the queried range (099) and the grammars' text predicates read single
  tokens only.
- Each view's last answer is kept (`Arc<[Span]>`) with the document,
  version, tree id and line range it was computed for, so frames that
  only move the cursor or blink reuse it, also with several panes
  showing highlighted text; an edit, a new tree or a scroll builds it
  again from the per-line cache. It holds the tree's id, not a copy,
  so the last copy of a replaced tree is freed off the UI thread (see
  [concurrency.md](concurrency.md)). Answers of closed views are
  dropped when an answer is kept (change
  [097](../plans/changes/097-frame-hot-paths.md)).

## Text objects and indentation

Since change [033](../plans/changes/033-syntax-text-objects.md); byte
ranges in and out, the editor converts to chars
([editing-model.md](editing-model.md#text-objects)).

- `expand(syntax, bytes)`: the smallest named node strictly containing
  `bytes`; `None` past the root. `shrink(syntax, bytes)`: the first
  named child inside `bytes` of the smallest named node covering them.
  Anonymous nodes (`(`, `,`) are never returned.
- `text_object(syntax, text, object, around, bytes)` with `TextObject {
  Function, Type, Argument, Comment, Key, Value }` runs `textobjects.scm` on each
  ancestor of the node at `bytes` (`QueryCursor::set_max_start_depth(0)`,
  so only patterns rooted at that ancestor match) and takes, of the
  matches whose around range contains `bytes`, the smallest. Captures:
  `@function.inside` / `.around`, `@type.inside` / `.around`,
  `@parameter.inside` (the argument object), `@comment.inside` /
  `.around` and `@key.inside` / `@value.inside` with `@key.around` /
  `@value.around` on the pair or assignment around both; a test checks
  no other name is used.
  - Key and value (change
    [128](../plans/changes/128-more-text-objects.md)): each pattern
    captures both, and the pair node decides between matches, so a
    cursor on the value finds its key and the innermost assignment
    wins. Around is computed: the key up to the value's start, the
    value with a `,` or `;` right after it (its own next token, else
    the pair's). Queries: Rust `let`, assignments and compound
    assignments, `const` / `static`, field initializers and field
    declarations (name / type); JSON and TOML pairs; since change
    [120](../plans/changes/120-go-python-lua-php-js-ts.md) Go `:=`,
    assignments, `var` / `const` specs, keyed elements and struct
    fields; Python assignments (and annotated ones, name / type),
    augmented assignments, dictionary pairs, keyword arguments; Lua
    assignments and table fields; PHP assignments, `=>` array
    elements, properties with defaults and constants; JavaScript and
    TypeScript declarators, assignments, object pairs, class fields
    and (TypeScript) property signatures (name / type).
  - Functions, types and arguments per grammar (change 120): Go
    functions, methods, function literals, interface methods, struct
    and interface types (the inside of `interface {` is between its
    braces), type aliases; Python `def` (inside: the body block) and
    `lambda`, classes; Lua named and anonymous functions (inside: the
    body before `end`), tables assigned to names as types, table fields
    as arguments; PHP functions, methods, closures and arrow
    functions, classes, interfaces, traits and enums; JavaScript
    functions, generators, arrow functions, methods and classes,
    TypeScript also signatures, abstract classes, interfaces, type
    aliases and enums; parameter, argument and type argument lists
    everywhere, Go composite literal and PHP array elements.
  - An inside node with brackets (a block, a field list) gives the text
    between them without the whitespace at either end, also when
    keywords come before the opening bracket (Go's `interface {`); `inside` of a
    match without an inside capture (`struct S;`) is `None`.
  - An argument's around range is computed from its siblings, not the
    query: the comma after it and the whitespace after that, or for the
    last element the comma before it from the end of the previous
    element (and a trailing comma). Comments inside a list are not
    arguments (`Node::is_extra`).
  - Line comments each alone on adjacent lines, of one node kind, join
    into one comment. `Grammar::line_comments` gives the markers: `//`
    (Go, JavaScript, JSON, Rust, TypeScript, TSX), `#` (Python, TOML),
    both (PHP), `--` (Lua, where a long comment `--[[` or `--[==[` is
    not one).
- `indent_for_newline(syntax, text, byte) -> Option<Indent { base_line,
  levels, closing_on_next }>` walks up from the node at `byte` through
  `indents.scm`: `@indent` nodes (blocks, declaration and field lists,
  argument, parameter and type lists, arrays, tuples, match blocks,
  `use` lists, macro token trees in Rust; objects and arrays in JSON;
  arrays and inline tables in TOML) count when their first child is an
  anonymous opening delimiter ending at or before `byte` and their last
  an anonymous closing one starting at or after it; strictly inside an
  `@indent.ignore` node (strings, comments) the answer is `None`. The
  base line is the opening delimiter's; `levels` is 1, or 0 when only
  spaces and tabs lie between `byte` and the closing delimiter and
  nothing but them comes before `byte` on its line; `closing_on_next`
  when those spaces and tabs follow `byte` after other text, so the
  delimiter goes on a line of its own. A `MISSING` closing delimiter
  (after an unclosed `{`) never splits. Keywords count as delimiters
  (an anonymous first and last child): Lua's `function` … `end`,
  `if` … `end`, `for`, `while` and `do` blocks indent as braces do, and
  `function f()|end` splits the `end` onto its own line.
- `@indent.after` (change
  [120](../plans/changes/120-go-python-lua-php-js-ts.md)) is for
  blocks without a closing delimiter and blocks not closed yet: a line
  break after a captured node, with only spaces and tabs between it and
  `byte` and nothing but them or a comment after `byte` on the line,
  indents one level from the line the node's parent (the statement)
  starts on, so `def f(\n    a,\n):` indents from the `def` line;
  inside an `ERROR` node, from the captured node's own line. An
  `@indent` node inside that statement (a bracket on the header line)
  applies first; one around it (the header inside a call) gives way to
  the header. Python: the `:` of `def`, `class`, `if`, `elif`, `else`,
  `for`, `while`, `try`, `except`, `finally`, `with`, `match`, `case`
  (a parsed header has an empty block, so the walk finds it); Lua:
  `repeat`, and in `ERROR` nodes (a block whose `end` is not typed
  yet) `then`, `else`, `do`, `repeat`, `{`, `(` and a parameter list.
  Python dedent after `return` or on a typed `else` is change 033's
  deferral.
- The queries are compiled once per grammar and kind, like the
  highlight query. An edited tree not yet re-parsed is used as it is:
  its byte ranges follow the edits, text typed since the parse has no
  nodes.

## Symbols

Since change [079](../plans/changes/079-symbol-picker.md), the outline
the symbol picker falls back to without a language server
([editing-model.md](editing-model.md#pickers)).
`symbols(grammar, tree, text) -> Vec<SyntaxSymbol { name, kind,
detail, range, selection, children }>` runs the grammar's
`symbols.scm` (written for Glyph, MIT) over the whole tree; byte
ranges in and out, run on a worker on a copy of the document's tree
and text. Captures are `@symbol.<kind>` on a definition, `<kind>` an
LSP `SymbolKind` in snake case (`SYMBOL_KINDS`, `symbol_kind`), and
`@name` inside it; a test checks no other name is used. Definitions
nest by containment, in text order; a tree with errors still gives the
definitions that parsed.

- `rust`: modules, structs and unions (`struct`), enums, variants
  (`enum_member`), named fields, traits (`interface`), impls
  (`object`, named `impl Trait for Type` or `impl Type` without the
  impl's generics and selected by the type, as rust-analyzer does),
  functions and signatures (`method` when they take `self`, else
  `function`), consts and statics (`constant`), type aliases and
  associated types (`type_parameter`), `macro_rules!` (`function`).
  On `glyph-editor/src/editor.rs` the outline is rust-analyzer's: 388
  symbols, the same names, kinds and nesting.
- `json`: every pair, named by its key without the quotes, kind by
  the value (object, array, string, number, boolean, null).
- `toml`: tables (`object`) and arrays of tables (`array`) by their
  key as written, and pairs by their key, kind by the value as for
  JSON, an inline table `object`, dates `string`; tables are siblings
  holding their pairs.
- Since change [120](../plans/changes/120-go-python-lua-php-js-ts.md),
  kinds as the servers give them (gopls, Pyright,
  lua-language-server, Intelephense, tsserver), checked on the
  fixtures, not against the servers (none runs in the dev container):
  - `go`: functions, methods (named without the receiver), types
    (`struct`, `interface`, else `class`), struct fields, interface
    methods, package-level consts (`constant`) and vars (`variable`).
  - `python`: classes, `def` (`method` directly in a class body,
    decorated or not, else `function`), module-level assignments
    (`constant` for an upper-case name, else `variable`).
  - `lua`: functions named `f` or `M.f` (`function`), `M:f`
    (`method`), top-level tables assigned to names (`object`),
    functions assigned to names or table fields.
  - `php`: namespaces, classes and traits (`class`), interfaces, enums
    and their cases, functions, methods (`__construct` as
    `constructor`), properties (also promoted constructor parameters),
    constants.
  - `javascript`, `typescript`, `tsx`: classes, functions and
    generators, methods (`constructor` as `constructor`), class fields
    (`property`), top-level declarators (`variable`, or `function` when
    the value is a function or arrow function, as anywhere else), object
    pairs holding functions (`method`); TypeScript also abstract
    classes, interfaces with their method and property signatures,
    type aliases (`type_parameter`, as rust-analyzer for Rust), enums
    and members, namespaces (`module`).
  - Two patterns giving one definition: the later one in the query
    wins (the general pattern first, the special case after it).
- The detail is the definition's first line from the end of its name
  to the start of its body (`block`, `field_declaration_list`,
  `enum_variant_list`, `declaration_list`, `statement_block`,
  `class_body`, `compound_statement`, `enum_declaration_list`,
  `interface_body`, `enum_body`, `struct_type`, `interface_type`) or
  its end, whitespace folded, a trailing `;`, `,` or `:` dropped, at most `DETAIL_CHARS` (120):
  `(&self) -> u8`, `: Mode`, `: u8 = 1`. A pair's is its value's text
  for scalars. Impls, macros and TOML tables have none.

## Code blocks

Since change [132](../plans/changes/132-code-blocks.md), the boxes a
document view tints by depth ([ui.md](ui.md#panes)). Each grammar's
`blocks.scm` (written for Glyph, MIT) lists the named node kinds that
make a block, captured as `@block`; a test checks no other capture
name is used. Rust: blocks, declaration and field lists, enum
variants, field initializers, arguments, parameters, type parameters
and arguments, arrays, tuples (expression, type, pattern), struct
patterns, match blocks, `use` lists, token trees; JSON: objects and
arrays; TOML: tables and arrays of tables (header to last key),
arrays, inline tables. Every grammar that lands later ships one.
Since change [120](../plans/changes/120-go-python-lua-php-js-ts.md):
Go blocks, field lists, interface types, composite literals,
parameter, argument and type parameter lists, `switch` and `select`
statements, `import`, `var` and `const` groups; Python compound
statements header to last line (`def`, `class`, `if` with its `elif`
and `else`, `for`, `while`, `try`, `with`, `match`, `case`; its
`block` node starts after the header) and brackets; Lua functions,
`if`, `for`, `while`, `do`, `repeat` blocks, tables, argument and
parameter lists; PHP statement and declaration blocks, `switch` and
`match` blocks, arrays, argument and parameter lists, `use` groups;
JavaScript, TypeScript and TSX statement blocks, class and `switch`
bodies, objects, arrays and their patterns, argument and parameter
lists, import and export lists, TypeScript interface bodies, object
types, enum bodies, type parameter and argument lists and tuple
types, JSX elements and expressions.

- `code_blocks(syntax, text, bytes) -> Vec<Range<usize>>`: the nodes of
  those kinds overlapping `bytes` and spanning two or more lines, the
  ones enclosing `bytes` included, each without the whitespace at its
  end (a TOML table ends at its last key, not after the blank lines
  below it); sorted by start, the longer first, no repeats.
- The file is read as a list of kinds (`Grammar::block_kinds`, a
  table by kind id built once per grammar), not run as a query: a
  `TreeCursor` walk enters only multi-line nodes overlapping `bytes`,
  so a node on one line is never walked into. A query cursor with
  `set_byte_range` cost about 3.4 µs per line (0.37 ms per 4K screen
  on every edit or scroll); the walk costs 25 µs per 4K screen. A test
  checks the walk returns what the query does on sampled ranges.
- `Grammar::has_blocks` says whether a grammar names any kind; the
  editor falls back to its indentation scan without one
  ([editing-model.md](editing-model.md#editor-state)).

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
  plan set for a cache, hence the kept answers above. Typing paid it
  twice per key: change
  [098](../plans/changes/098-profiling-research.md) measured 1.3 ms
  for the edited tree in the key's frame and 1.4 ms again when the
  reparse lands (100 000 lines), against 26 µs for the edited line
  alone. With the per-line cache (change
  [100](../plans/changes/100-highlights-per-line.md),
  `highlight_type_char`, the parse on its own thread as in the app)
  the two frames take 88–167 µs each, 94 and 88 µs on the quietest
  run: one line queried (20–40 µs), the 200 lines joined (about
  15 µs). `changed_bytes` after a one-char edit adds about 2 ms to
  the worker's parse.
- A single-threaded bench that parses and frees trees on the UI thread
  measures 150–250 µs more for the first query after an edit, on any
  range and any tree: other allocations made first absorb it, so it is
  the allocator after the nodes freed on that thread, not Tree-sitter. Freeing the replaced
  tree itself costs 0.2–0.5 ms at 100 000 lines, hence the drop
  thread.
- The memory of a 100 MB tree was not measured; the trees live only in
  the documents and the parse jobs.

Picker preview (change
[087](../plans/changes/087-preview-parse-cap-research.md),
`make bench ARGS="--bench preview_walk"`, and `--bench picker --
preview`): a closed file's parse is the whole preview job (decode and
rope under 1 %), linear at 4–7 MB/s: at 1 MiB 275 ms (Rust), 198 ms
(JSON), 140 ms (TOML); 30 lines of highlights after it 0.06–0.4 ms.
The progress callback's check costs nothing measurable. Per-size
tables, the walk replay and the survey of file sizes are in the plan's
Status.

Binary size and build time of the grammars of change
[120](../plans/changes/120-go-python-lua-php-js-ts.md): release binary
25.8 MB to 31.0 MB, clean `make build` unchanged at about 100 s
([workspace.md](workspace.md#dependencies)).

Symbols (change [079](../plans/changes/079-symbol-picker.md),
`make bench ARGS="--bench symbols"`): the outline of `editor.rs`
repeated to 10 000 lines (about 900 symbols) takes 57 ms on a worker
after the parse, nearly all of it the query cursor's walk of the tree
(capping its start depth saved nothing).

## Later

- Sibling and goto motions over the same queries, `match_brackets` and
  quote objects through the tree, counts for text objects, dedent on a
  typed closing delimiter, an `indent` setting: change 033's deferral
  table.
- Injections, bold and italic styles, user grammars: change 032's
  deferral table.

## Settled questions

- Research proposed testing with "fake parsers that return hardcoded
  trees". Tree-sitter trees cannot be built by hand; the tests use the
  compiled-in grammars on small inputs.
- `tree-sitter` is a C library (`cc` at build time); the "pure Rust"
  goal does not hold here and that is accepted ([risks](risks.md)).
