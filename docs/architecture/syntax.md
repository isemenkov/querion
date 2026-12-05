# Syntax (`querion-syntax`)

Tree-sitter, compiled in, since change
[032](../plans/glyph/032-tree-sitter-highlighting.md). Source:
custom-drawn research, "Advanced Tooling", and the research note
[Search, picker, grammars and LSP crates](https://github.com/isemenkov/glyph/blob/master/docs/research/Search%2C%20picker%2C%20grammars%20and%20LSP%20crates.md).
Pure: no threads, no I/O; the binary runs parses on workers.

## Grammars

| Grammar | Crate | ABI | Highlight query | Other queries |
|---|---|---|---|---|
| `json` | `tree-sitter-json` 0.24.8 | 14 | Querion's own | Querion's own |
| `sql` | `tree-sitter-sequel` 0.3.13 (`LANGUAGE`) | 15 | Querion's own | Querion's own |
| `toml` | `tree-sitter-toml-ng` 0.7.0 | 14 | Querion's own | Querion's own |

Glyph's other grammars (CSS, Go, HTML, JavaScript, Lua, Markdown, PHP,
Python, Rust, SCSS, TSX, TypeScript, Vue) and their queries, fixtures
and benches left in change
[002](../plans/changes/002-database-client-trim.md); the text below
keeps the engine they shaped (layers, `@indent.tag`, `@indent.after`)
and describes it for the grammars kept.

- Runtime `tree-sitter` 0.27.2 loads ABI 13 to 15; a test loads every
  grammar and compiles its queries, so a refused ABI fails `make ci`,
  not a run. All grammar crates share one `tree-sitter-language`.
- `Grammar` names them; `GRAMMARS` lists them, and those not
  `injected_only` are the ones `languages.toml` may name
  ([config.md](config.md#languagestoml)); none of the kept ones is.
  Each query is compiled
  once, on first use, from its parts joined in order (`Queries` in
  `grammar.rs`): a part is a crate's query or a file under
  `crates/querion-syntax/queries/<dir>/`. In a highlight query a later
  part wins over an earlier one (below), so Querion's part after a
  crate's corrects it.
- Highlight queries (change
  [120](../plans/glyph/120-go-python-lua-php-js-ts.md)): Querion's own
  (MIT) for all three, since the crates' do not work under the
  precedence below: the JSON crate's lists its key pattern before
  `(string)`, so keys would lose their color; the TOML crate's colors
  whole `pair` nodes and table keys as types; the SQL crate's is
  described under `sql`. Helix's MPL-2.0 queries and nvim-treesitter's
  Apache-2.0 ones are not used, so the repo and `deny.toml` stay
  MIT-compatible without exceptions.
- Capture names the bundled themes do not color, on purpose:
  `variable` (plain text is the foreground already). A test checks
  every other capture name of every grammar has a theme key by dotted
  prefix.
- Calls apart from definitions (change
  [150](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/150-call-highlights.md)), after
  nvim-treesitter's names: a called function is `function.call`; a
  created one keeps `function`. A theme without the call keys colors
  them by prefix.
- The grammar crates ship no text object, indent, symbol or block
  queries; Querion writes its own `textobjects.scm`, `indents.scm`,
  `symbols.scm` and `blocks.scm` for each (changes
  [033](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/033-syntax-text-objects.md), 079, 132).
- Change [185](../plans/glyph/185-sql-language.md) added `sql` from
  `tree-sitter-sequel` (derekstride's `tree-sitter-sql`, MIT): one
  permissive grammar for the PostgreSQL, MySQL, SQLite and T-SQL
  syntax it knows, keywords case-insensitive, each a named
  `keyword_*` node. The crate's highlight query uses capture names no
  theme knows (`@field`, `@float`, `@parameter`, `@conditional`,
  `@storageclass`) and colors every table name `@type`, so Querion has
  its own: every `keyword_*` as `keyword`, the keywords of type nodes
  and the bare type keywords (`text`, `boolean`, `uuid`, `jsonb`, …)
  as `type.builtin`, `TRUE`, `FALSE` and `NULL` as
  `constant.builtin`, literals as `string` or, when a digit (or a
  sign, or a dot and a digit) starts them and only letters, digits,
  `_`, `.`, `+` and `-` follow, `number` (the grammar has one
  `literal` node for both; a string that spans lines never matches,
  so an edit on its first line cannot recolor lines kept from before
  the edit), `--` and
  `/* */` comments, table and other object names `type`, columns
  (references, definitions, index fields) `property`, invoked
  functions and a trigger's `EXECUTE FUNCTION` target
  `function.call`, created functions and procedures `function`,
  `$1`, `?` and function arguments `variable.parameter`, `$$` tags
  `string.special`. Statements the grammar does not know (a MySQL
  procedure body with `;` inside `BEGIN … END`, an SQLite trigger
  body) give `ERROR` nodes: their keywords keep their color, their
  strings and names do not, and recovery can take the statements
  after them into the same `ERROR` node. No error marks are drawn.
  Fixtures for the three dialects in `tests/fixtures/sql/`, with
  `gaps.sql` holding statements it does not parse. JSON and TOML are
  tested on inline samples.
- Grammars as `.so` files at run time, user query files and shebang or
  modeline detection are deferred (change 032's deferral table).

## Parsing

- `parse(grammar, &Rope, old)` gives the parser the rope chunk by chunk
  through `parse_with_options`; no copy of the text. A fresh `Parser`
  per call (cheap next to a parse).
- `parse_until(grammar, &Rope, stop)` parses without an old tree and
  asks `stop` through Tree-sitter's progress callback, about every
  0.02 ms; `None` once it says true, within about 5 ms at 1 MiB
  (change [087](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/087-preview-parse-cap-research.md)).
  The picker preview's parse uses it, stopping once a newer preview is
  asked or the picker closes (change
  [089](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/089-preview-plain-first-cancel.md)).
- Every parse runs on a worker
  ([concurrency.md](concurrency.md)): `Editor::take_requests` yields a
  `Request::Parse { document, version, grammar, text, old }` once per
  version whose tree is behind the text; `Editor::parse_result` takes
  the tree only while the document is still at that version. At most
  one parse runs per document and the newest request waits.
- `input_edits(changes, before, tree)` turns a `ChangeSet` into
  `InputEdit`s: one per run of deletes and inserts, last run first, each
  in positions of the text before the change, so every edit's start
  lies in text the earlier edits left alone. Byte offsets come from the
  rope. Points are Tree-sitter's (rows count `\n` only, columns count
  bytes), taken from `tree`, the tree of the text before: from the start
  of the token holding the byte or the end of the one just before it,
  on over the bytes between (change
  [144](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/144-lone-cr-tree-points.md)). Rope rows, which
  also break at a lone `\r`, mixed with the nodes' own points: an edited
  node could end at `(0, 0)` while spanning bytes, and Tree-sitter's
  query cursor skips such a node, so highlights, text objects and
  indentation on the edited tree lost it until the parse landed. Without
  a tree (no parse yet) rows follow the rope; nothing reads them.
  `Document::edited` passes the document's tree; layers take the same
  edits, their included ranges being document points.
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

## Injections

Since change [121](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/121-injections.md): code of one
language inside another parses as a layer of its own.

- A grammar's `injections.scm` (the sixth query kind) names ranges of
  its tree and their language with Tree-sitter's captures:
  `@injection.content`, `@injection.language` (the language from the
  node's text) or `#set! injection.language "<name>"`,
  `#set! injection.combined` (every match of the pattern is one
  layer: all HTML pieces of a PHP file are one HTML document) and
  `#set! injection.include-children`. Without it a content node's
  children are cut out of its ranges; with
  `#set! injection.include-unnamed-children` (Helix's name, change
  [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md)) only its named ones are,
  since the block grammar's anonymous tokens are the paragraph's text
  and the named ones the `>` and indentation of the lines after the
  first. The ranges are cut to the host
  layer's, as `tree-sitter-highlight` 0.27.1 does (`intersect_ranges`).
  For one content node the later pattern wins, and a language that
  does not resolve (an empty name) leaves the node plain, so a
  pattern can take a node back from an earlier one.
- No kept grammar has an `injections.scm`, so every tree is one layer
  today; the engine stays for a later grammar with injections (Glyph
  injected HTML into PHP, scripts and styles into HTML and Vue, fenced
  code into Markdown).
- A language name resolves through `LanguageNames`: the language
  table's names, then its file types, a later language first, then a
  grammar's own name (`Editor::language_names`, rebuilt with the
  table). The app hands it to every parse and preview job; `parse` and
  `parse_until` without it use grammar names alone.
- Layers live in the `Tree`: `parse` parses the document's tree, then
  each tree's injections in turn, shallow first, down to depth 4 (PHP
  → HTML → JavaScript is two; a grammar injecting itself stops
  there). Each layer is a `tree_sitter::Tree` parsed with
  `Parser::set_included_ranges`, with its grammar, ranges, depth, a
  key it keeps across reparses and its host's key. `Tree::edit` records
  the bytes each edit wrote and moves the layers lazily (change
  [175](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/175-lazy-layer-moves.md), `layers.rs`): at
  once only those the edit reaches (one starting before the edit's end
  whose ranges or tree reach its start), which may change shape; the
  rest it logs, those wholly before the edit staying and those wholly
  after only shifting. A layer is brought up the first time a reader
  asks for it, by replaying the log's edits on a copy in order, each
  where `Layer::moves` says so, exactly as an eager edit would have,
  from the latest copy of it at hand (the parse's, the one an edit
  moved, or one a reader brought up before the last edit); the copy
  lives in a per-slot `OnceLock` of the tree's current edit, shared by
  its copies. Readers find their layers by bytes without bringing the
  others up: an index of the parse's layers by first byte with a max
  tree of their last bytes answers in the parse's bytes, the bounds
  mapped back through the log (the least old byte the edits take to
  the bound or past it, exact for layers no edit reached), and the
  few moved layers carry their bounds; highlights, `at`, `inside`,
  text objects, expand and shrink and indentation go through
  it. `all` brings every layer up, for the worker's readers (symbols,
  `changed_bytes`, the next parse's reuse of old layers). Its proptest
  against layers moved eagerly ran on injected grammars and left with
  them in change 002.
- With an old tree, the injections query runs only over the bytes
  that may differ: the host's changed ranges against its old tree and
  the edited bytes with one byte either side, grown by the ranges of
  old layers the matches touch until nothing more is found. An old
  layer away from them is kept with all its layers as it was; one
  near them is reparsed from its old tree when a match of its grammar
  overlaps it, else dropped; a combined layer keeps its ranges away
  from them and takes the matched ones there. A layer also remembers
  the bytes of all nodes its match captured, so an edit that ends the
  match (an attribute name now spanning a PHP tag) drops it; one
  whose ranges an edit deleted whole, or that left its host's ranges,
  is never kept as it was. Glyph's proptests of random edits against
  a fresh parse ran on PHP, HTML and Markdown and left with them.
- Tree-sitter does not lex again a token just before a range the old
  tree lacked, nor drop one in a range the edits emptied, though the
  token now changes; before reparsing a layer whose ranges changed,
  Querion edits the old tree's copy over the gap before each such range
  without changing a byte, which makes it do so.
- `parse_until`'s stop also stops the layers (it is asked before each
  layer too); a stopped parse gives the document's tree without
  layers, so a preview never waits for them.
- `changed_bytes` covers every layer: a kept layer's changed ranges
  (none for one kept as it was), all ranges of a new or dropped one;
  the document tree's ranges are computed once in the parse and kept
  in the new tree. The per-line cache drops the lines they reach as
  before.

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
  [099](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/099-highlight-precedence.md)).
- Each layer whose ranges overlap the bytes runs its grammar's query
  over them, painted only inside its ranges and after its host, so a
  deeper layer wins where it has a capture and its host's color stays
  under the rest (a style attribute keeps `string` between its CSS
  tokens), as `tree-sitter-highlight` nests them. A byte's color
  still does not depend on the queried range.
- The captures are painted onto the range byte by byte, outer first,
  then cut into sorted, non-overlapping `Span { bytes, highlight }`.
  `Highlight::name()` is the capture name (`function.method`); the UI
  maps it to a theme color and face by its longest dotted prefix
  ([ui.md](ui.md#theme)); bold and italic since change
  [149](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/149-theme-font-styles.md).
- `Editor::highlights(view, lines)` covers the visible lines; a line
  over `HIGHLIGHT_LINE_LIMIT` bytes (4 KiB) gets none. The query costs
  about 0.4 µs per byte of one dense line (below), so 4 KiB costs about
  what 200 ordinary lines cost, and shaping such a line already takes
  milliseconds (K3).
- Each document keeps its highlights per line (`LineSpans` in
  `Document`, change
  [100](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/100-highlights-per-line.md)): spans in bytes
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
  [097](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/097-frame-hot-paths.md)).

## Text objects and indentation

Since change [033](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/033-syntax-text-objects.md); byte
ranges in and out, the editor converts to chars
([editing-model.md](editing-model.md#text-objects)).

- `expand(syntax, bytes)`: the smallest named node strictly containing
  `bytes`; `None` past the root. `shrink(syntax, bytes)`: the first
  named child inside `bytes` of the smallest named node covering them.
  Anonymous nodes (`(`, `,`) are never returned.
- Layers (change [121](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/121-injections.md)): the
  innermost layer one of whose ranges holds `bytes` answers; `expand`
  past its root goes on in its host, `shrink` without a child goes into
  the first layer inside `bytes`, a text object without a match in the
  layer is looked for in its host, and indentation outside every
  indent node of the layer is its host's. Comment joining uses the
  layer's grammar's markers.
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
    [128](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/128-more-text-objects.md)): each pattern
    captures both, and the pair node decides between matches, so a
    cursor on the value finds its key and the innermost assignment
    wins. Around is computed: the key up to the value's start, the
    value with a `,` or `;` right after it (its own next token, else
    the pair's). Queries: JSON and TOML
    pairs and SQL's `SET a = 1` and column name and type (below).
  - An inside node with brackets (a column list, an object) gives the
    text between them without the whitespace at either end; `inside`
    of a match without an inside capture is `None`.
  - An argument's around range is computed from its siblings, not the
    query: the comma after it and the whitespace after that, or for the
    last element the comma before it from the end of the previous
    element (and a trailing comma). Comments inside a list are not
    arguments (`Node::is_extra`).
  - Line comments each alone on adjacent lines, of one node kind, join
    into one comment. `Grammar::line_comments` gives the markers:
    `//` (JSON), `#` (TOML), `--` (SQL).
  - SQL (change [185](../plans/glyph/185-sql-language.md)): a
    statement as a function, its around without the `;` (the grammar
    keeps `;` outside the statement), also top-level `BEGIN … END`
    blocks and transactions; inside: a created function's or
    procedure's body, a table's column list, a view's query. Column
    definitions and table constraints, function arguments, call
    arguments, value lists, column lists, index fields, select terms
    and enum values as arguments; `SET a = 1` and a column's name and
    type as key and value; `--` and `/* */` comments.
- `indent_for_newline(syntax, text, byte) -> Option<Indent { base_line,
  levels, closing_on_next }>` walks up from the node at `byte` through
  `indents.scm`: `@indent` nodes (objects and arrays in JSON; arrays
  and inline tables in TOML; SQL's below) count when their first child is an
  anonymous opening delimiter ending at or before `byte` and their last
  an anonymous closing one starting at or after it; strictly inside an
  `@indent.ignore` node (strings, comments) the answer is `None`. The
  base line is the opening delimiter's; `levels` is 1, or 0 when only
  spaces and tabs lie between `byte` and the closing delimiter and
  nothing but them comes before `byte` on its line; `closing_on_next`
  when those spaces and tabs follow `byte` after other text, so the
  delimiter goes on a line of its own. A `MISSING` closing delimiter
  (after an unclosed `{`) never splits. Keywords count as delimiters
  when they are an anonymous first and last child.
- `@indent.tag` (change [121](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/121-injections.md)):
  an indent node whose delimiters are its first and last children,
  named nodes, so a node indents between them as between braces
  (Glyph's HTML elements between their tags). SQL (change
  [185](../plans/glyph/185-sql-language.md)): `CASE … END`,
  top-level `BEGIN … END` blocks and `BEGIN ATOMIC … END` procedure
  bodies as `@indent.tag` (its keywords are named nodes); column
  lists and definitions, subqueries, value and argument lists, index
  fields, enum values and window specifications as `@indent`.
- `@indent.after` (change
  [120](../plans/glyph/120-go-python-lua-php-js-ts.md)) is for
  blocks without a closing delimiter and blocks not closed yet: a line
  break after a captured node, with only spaces and tabs between it and
  `byte` and nothing but them or a comment after `byte` on the line,
  indents one level from the line the node's parent (the statement)
  starts on, so `def f(\n    a,\n):` indents from the `def` line;
  inside an `ERROR` node, from the captured node's own line. An
  `@indent` node inside that statement (a bracket on the header line)
  applies first; one around it (the header inside a call) gives way to
  the header (Glyph's Python headers and Lua blocks were its first
  users). SQL (change 185): `BEGIN` of a dollar-quoted function body (whose
  node runs from `AS` to the closing `$$`, so the body indents one
  level from the `CREATE` line), the `(` of a call and of a CTE, and
  in `ERROR` nodes `(`, `BEGIN` and `CASE`.
- `indent_for_line(syntax, text, byte) -> Option<LineIndent>` (change
  [131](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/131-move-text.md)) is the same walk for a
  whole line placed after the one holding `byte`, asked at that line's
  content end: `LineIndent::In { base_line, levels, closer }` inside an
  indent node or after a header, `closer` the text of the node's
  closing delimiter (`None` after a header); `LineIndent::Top` outside
  every indent node of the innermost layer and the ones around it;
  `None` inside an `@indent.ignore` node, without a tree, and outside
  every indent node of a grammar with `@indent.after` captures (SQL),
  whose blocks indentation alone may end.
- The queries are compiled once per grammar and kind, like the
  highlight query. An edited tree not yet re-parsed is used as it is:
  its byte ranges follow the edits, text typed since the parse has no
  nodes.

## Symbols

Since change [079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md), the outline
of the symbol picker ([editing-model.md](editing-model.md#pickers));
since change
[140](../plans/glyph/140-breadcrumbs.md) also the symbols the
[breadcrumbs](editing-model.md#breadcrumbs) of every shown document
keep, asked 300 ms after the last edit.
`symbols(grammar, tree, text) -> Vec<SyntaxSymbol { name, kind,
detail, range, selection, children }>` runs the grammar's
`symbols.scm` (written for Querion, MIT) over the whole tree; byte
ranges in and out, run on a worker on a copy of the document's tree
and text. Captures are `@symbol.<kind>` on a definition, `<kind>` an
LSP `SymbolKind` in snake case (`SYMBOL_KINDS`, `symbol_kind`), and
`@name` inside it; a test checks no other name is used. Definitions
nest by containment, in text order; a tree with errors still gives the
definitions that parsed.

- `json`: every pair, named by its key without the quotes, kind by
  the value (object, array, string, number, boolean, null).
- `toml`: tables (`object`) and arrays of tables (`array`) by their
  key as written, and pairs by their key, kind by the value as for
  JSON, an inline table `object`, dates `string`; tables are siblings
  holding their pairs.
- `sql` (change [185](../plans/glyph/185-sql-language.md)): tables (`struct`) holding their column
    definitions (`field`), views and materialized views
    (`interface`), functions and procedures (`function`), triggers
  (`event`), indexes (`key`), each named as written (backquotes
  kept); the name is the object after `TABLE`, `FUNCTION` … or `IF
  NOT EXISTS`, not a custom return type or a trigger's table.
- Two patterns giving one definition: the later one in the query
  wins (the general pattern first, the special case after it).
- Each layer adds its own grammar's outline, nested by range, a deeper
  layer winning one range; captures starting with `_` serve
  predicates.
- The detail is the definition's first line from the end of its name
  to the start of its body (SQL's `column_definitions`,
  `function_body`, `procedure_body`) or
  its end, whitespace folded, a trailing `;`, `,` or `:` dropped, at most `DETAIL_CHARS` (120).
  A pair's is its value's text for scalars. TOML tables and SQL
  views (whose text before the query is `AS`) have none: a column's
  detail is its type and constraints, a function's its arguments and
  return type, an index's `ON t (c)`, a trigger's first line of
  timing and event.

## Code blocks

Since change [132](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/132-code-blocks.md), the boxes a
document view tints by depth ([ui.md](ui.md#panes)). Each grammar's
`blocks.scm` (written for Querion, MIT) lists the named node kinds that
make a block, captured as `@block`; a test checks no other capture
name is used. JSON: objects and
arrays; TOML: tables and arrays of tables (header to last key),
arrays, inline tables. Every grammar that lands later ships one.
Since change [185](../plans/glyph/185-sql-language.md): SQL column
lists, argument lists, function and procedure bodies, `BEGIN … END`
blocks, `CASE`, subqueries, value lists and parenthesized expressions.
Code blocks come from the document's own tree only, not its layers
(the plan's deferral table).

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

`make bench ARGS="--bench syntax"`, target `syntax` of `querion-bench`
(change 032), release build in the dev container on the development
machine (Xeon E5-2630 v4, 20 threads), medians. Since change
[002](../plans/changes/002-database-client-trim.md) its inputs are
SQL alone; Glyph's Rust, PHP and Markdown measurements (parsing at
about 4 MB/s, the per-line highlight cache of change
[100](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/100-highlights-per-line.md),
lazy layer moves of change
[175](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/175-lazy-layer-moves.md)) are in Glyph's
`syntax.md`. Two of them still set limits here: the highlight query
over 200 lines costs above 1 ms, hence the per-line cache and the kept
answers; freeing a replaced tree on the UI thread costs 0.2–0.5 ms at
100 000 lines, hence the drop thread.

SQL (change [185](../plans/glyph/185-sql-language.md), `--bench
syntax -- sql`), 1 MiB each: a dump (a table, then one `INSERT` per
row), one `INSERT` of every row on a single line, and the statements
of `gaps.sql` that do not parse, repeated. The char goes into the
middle statement, or the middle row of the long line.

| Bench | dump | long `INSERT` line | not parsed |
|---|---|---|---|
| First parse | 221 ms (4.8 MB/s) | 216 ms (4.9 MB/s) | 586 ms (1.8 MB/s) |
| Re-parse after one typed char | 6.1 ms | 13.2 ms | 587 ms |
| `Syntax::edit` of that char | 2.0 µs | 2.8 µs | 2.0 µs |
| The char, then the highlights of the 200 lines around it | 2.7 ms | (not highlighted, over 4 KiB) | 0.45 ms |

- Typing on the long line costs the frame the tree's move alone: the
  editor does not highlight lines over `HIGHLIGHT_LINE_LIMIT`.
- In text full of `ERROR` nodes a re-parse reuses nothing and costs
  a whole parse, on the parse worker: highlights there follow a key
  by about 0.6 s per MiB. No size cap: dumps (`pg_dump`, `mysqldump`)
  parse, and files of unknown dialect statements that large are rare.
- Every query of the grammar costs about 40 ms to compile, whatever
  its size (Tree-sitter analyses it against the 32 966 parse states):
  the highlight query 75–87 ms, the indent, text object and symbol
  queries 40–50 ms each, once per run on first use.
- Release binary (Glyph, with its 15 other grammars) 37 429 264 to
  50 837 832 bytes (+12.8 MiB; the grammar's static library is
  13.4 MB, nearly all parse tables, more than the other 15 grammars
  together); 723 KB more zstd-compressed,
  as the package ships it. A clean `querion-syntax` build: 20 s to 21 s
  (the parser's C compiles beside the others). The plan's gate was
  8 MiB; the maintainer kept the grammar after comparing grammars
  loaded at run time as `.so` files: the same tables on disk, the same
  lazily mapped pages, plus `unsafe` loading, ABI checks and
  packaging, for no smaller download or install.

Picker preview (change
[087](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/087-preview-parse-cap-research.md),
`make bench ARGS="--bench preview_walk"`): a closed file's parse is
the whole preview job (decode and rope under 1 %), linear at
4–7 MB/s: at 1 MiB 198 ms (JSON), 140 ms (TOML) in Glyph.

Symbols (change [079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md),
`make bench ARGS="--bench symbols"`): since change 002 the outline of
a 10 000-line JSON document of nested records; not measured yet.

## Later

- Sibling and goto motions over the same queries, `match_brackets` and
  quote objects through the tree, counts for text objects, dedent on a
  typed closing delimiter, an `indent` setting: change 033's deferral
  table.
- User grammars: change 032's deferral table. Underline and
  strikethrough per highlight name: change 149's deferral table.
- Code blocks of injected layers: change 121's deferral table.

## Settled questions

- Research proposed testing with "fake parsers that return hardcoded
  trees". Tree-sitter trees cannot be built by hand; the tests use the
  compiled-in grammars on small inputs.
- `tree-sitter` is a C library (`cc` at build time); the "pure Rust"
  goal does not hold here and that is accepted ([risks](risks.md)).
