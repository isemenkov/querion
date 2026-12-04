# Syntax (`querion-syntax`)

Tree-sitter, compiled in, since change
[032](../plans/glyph/032-tree-sitter-highlighting.md). Source:
custom-drawn research, "Advanced Tooling", and the research note
[Search, picker, grammars and LSP crates](https://github.com/isemenkov/glyph/blob/master/docs/research/Search%2C%20picker%2C%20grammars%20and%20LSP%20crates.md).
Pure: no threads, no I/O; the binary runs parses on workers.

## Grammars

| Grammar | Crate | ABI | Highlight query | Other queries |
|---|---|---|---|---|
| `css` | `tree-sitter-css` 0.25.0 | 15 | the crate's, then Querion's | Querion's own |
| `go` | `tree-sitter-go` 0.25.0 | 15 | Querion's own | Querion's own |
| `html` | `tree-sitter-html` 0.23.2 | 14 | the crate's, then Querion's | Querion's own, injections after the crate's |
| `javascript` | `tree-sitter-javascript` 0.25.0 | 15 | the crate's, its JSX query, then Querion's | Querion's own |
| `json` | `tree-sitter-json` 0.24.8 | 14 | Querion's own | Querion's own |
| `lua` | `tree-sitter-lua` 0.5.0 | 15 | Querion's own | Querion's own |
| `markdown` | `tree-sitter-md` 0.5.4 (`LANGUAGE`) | 15 | Querion's own | Querion's own; no indents |
| `markdown_inline` | `tree-sitter-md` 0.5.4 (`INLINE_LANGUAGE`) | 15 | Querion's own | injections only |
| `php` | `tree-sitter-php` 0.25.1 (`LANGUAGE_PHP`) | 15 | the crate's, then Querion's | Querion's own |
| `python` | `tree-sitter-python` 0.25.0 | 15 | Querion's own | Querion's own |
| `rust` | `tree-sitter-rust` 0.24.2 | 15 | the crate's | Querion's own |
| `scss` | `tree-sitter-scss` 1.0.0 (`language()`) | 14 | CSS's crate query, then Querion's | CSS's files, then SCSS's |
| `sql` | `tree-sitter-sequel` 0.3.13 (`LANGUAGE`) | 15 | Querion's own | Querion's own |
| `toml` | `tree-sitter-toml-ng` 0.7.0 | 14 | Querion's own | Querion's own |
| `tsx` | `tree-sitter-typescript` 0.23.2 (`LANGUAGE_TSX`) | 14 | JavaScript's, its JSX query, TypeScript's, then Querion's | as `typescript`, with the JSX parts |
| `typescript` | `tree-sitter-typescript` 0.23.2 (`LANGUAGE_TYPESCRIPT`) | 14 | JavaScript's, TypeScript's, then Querion's | Querion's own |
| `vue` | `tree-sitter-vue-next` 0.1.0 | 15 | Querion's own | Querion's own |

- Runtime `tree-sitter` 0.27.2 loads ABI 13 to 15; a test loads every
  grammar and compiles its queries, so a refused ABI fails `make ci`,
  not a run. All grammar crates share one `tree-sitter-language`.
- `Grammar` names them; `GRAMMARS` lists them, and those not
  `injected_only` are the ones `languages.toml` may name
  ([config.md](config.md#languagestoml)); `markdown_inline` is only
  ever injected. Each query is compiled
  once, on first use, from its parts joined in order (`Queries` in
  `grammar.rs`): a part is a crate's query or a file under
  `crates/querion-syntax/queries/<dir>/`. In a highlight query a later
  part wins over an earlier one (below), so Querion's part after a
  crate's corrects it. `ecma/` holds the highlight, text object,
  indent and block patterns JavaScript, TypeScript and TSX share, `jsx/` the JSX ones
  of JavaScript and TSX (the TypeScript grammar has no JSX nodes);
  TSX takes TypeScript's files.
- Highlight queries (change
  [120](../plans/glyph/120-go-python-lua-php-js-ts.md)): the grammar
  crates' MIT queries where they work under the precedence below,
  Querion's own (MIT) where they do not. The JSON crate's lists its key
  pattern before `(string)`, so keys would lose their color; the TOML
  crate's colors whole `pair` nodes and table keys as types. The Go
  and Python crates' end with `(identifier) @variable` and
  `(attribute) @property`, so function names and method calls lost
  their color; the Lua crate's uses capture names no theme knows
  (`@field`, `@parameter`, `@repeat`, `@conditional`). The PHP and
  JavaScript crates' work and get a Querion part: declaration names of
  classes, interfaces, traits and enums as `type` (PHP left them plain,
  JavaScript made class names `constructor`), parameters as
  `variable.parameter`, attributes. TypeScript's crate query is written
  to follow JavaScript's, as its `tree-sitter.json` lists; its
  `^[A-Z]` identifiers as `type` would turn `LIMIT` and `const View =
  () =>` into types, which Querion's TypeScript part sets back to
  `constant` and `function`. A test per grammar checks keywords,
  strings, comments, function definitions and calls, methods, types,
  properties, numbers, constants, parameters and (JSX, TSX) tags on
  the fixtures in `crates/querion-syntax/tests/fixtures/`. Helix's
  MPL-2.0 queries and nvim-treesitter's Apache-2.0 ones are not used,
  so the repo and `deny.toml` stay MIT-compatible without exceptions.
- Capture names the bundled themes do not color, on purpose:
  `variable` (plain text is the foreground already) and `embedded`
  (`${…}` and f-string substitutions, colored by their contents). A
  test checks every other capture name of every grammar has a theme
  key by dotted prefix; change 120 added `module` and `tag`.
- Calls apart from definitions (change
  [150](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/150-call-highlights.md)), after
  nvim-treesitter's names: a called function is `function.call`, a
  called method `function.method.call`; definitions and signatures
  keep `function` and `function.method`. A theme without the call keys
  colors them by prefix as before. Rust, Go, Python, Lua, PHP,
  JavaScript, TypeScript, TSX, CSS and SCSS emit them. Rust's crate
  query and the JavaScript and TypeScript ones capture calls as
  `function`, so a Querion part after them takes the call nodes back
  (`rust/highlights.scm`, `ecma/highlights.scm` before the language's
  own part); Go, Python, Lua, PHP and the style sheets write them in
  their own part. Kept as before: `function.builtin` calls (Go's
  `len`, Python's `print`, Lua's `print`, JavaScript's `require`),
  JavaScript's `^[A-Z]` calls as `constructor`, Rust methods defined in
  an `impl` as `function` (the crate query does not tell them apart).
  PHP static calls `S::m()` and `$s?->m()` are method calls. CSS function
  values (`rgb(…)`) and SCSS `@include` targets and function calls are
  `function.call`; SCSS `@mixin` and `@function` names stay `function`.
- The grammar crates ship no text object, indent, symbol or block
  queries; Querion writes its own `textobjects.scm`, `indents.scm`,
  `symbols.scm` and `blocks.scm` for each (changes
  [033](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/033-syntax-text-objects.md), 079, 132, 120).
- Change [121](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/121-injections.md) added `css`,
  `html` and `scss`. The SCSS crate's own query uses capture names no
  theme knows (`@spell`, `@keyword.repeat` beside plain ones) and
  leaves the CSS tokens to CSS's query, so SCSS takes CSS's crate
  query and a Querion part with the SCSS keywords, mixins, functions and
  placeholders; both CSS parts are written again for custom properties
  (`--gap` as `variable`), which the crate's lists before `property`.
- Change [122](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/122-vue.md) added `vue`, from
  `tree-sitter-vue-next` (a 2026 fork of tree-sitter-grammars'
  `tree-sitter-vue`, which publishes no crate). It parsed 1171 of 1173
  `.vue` files of a Vue 2.6 project without an error (one malformed
  attribute, one file's last line). Its node names are HTML's
  (`element`, `start_tag`, `attribute`, `script_element`,
  `style_element`) plus `template_element`, `interpolation` and
  `directive_attribute` (`directive_name` for `v-if`, `directive_value`
  for `class` in `:class`, `click` in `@click` and `footer` in
  `#footer`, `directive_modifier` for `.prevent`). Querion's highlight
  query colors tags and attributes as HTML's does, directive names,
  arguments and modifiers as `attribute`, `:`, `@`, `#`, `.`, `{{` and
  `}}` as `punctuation.special`, and plain attribute values only as
  `string`: a directive's value is injected code. Its own upstream
  queries are nvim-treesitter's (inheriting `html_tags`, Lua
  predicates) and are not used. Text objects add templates and
  directive attributes (key and value); the outline lists the top
  `<template>`, `<script>` and `<style>` with the injected code's
  symbols inside; indentation indents `<template>` content but keeps
  `<script>` and `<style>` content flush left, as single-file
  components are written.
- Change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md) added `markdown` and
  `markdown_inline` from `tree-sitter-md` (tree-sitter-grammars): the
  block grammar leaves the text of paragraphs, headings and table
  cells as `inline` nodes for the inline grammar, injected per node.
  Their upstream queries are nvim-treesitter's (`@text.*` names no
  theme knows) and are not used. Querion's highlight queries: headings
  as `markup.heading.1` to `.6` by level (ATX and setext, marker
  included), table header cells `markup.heading`, block quotes
  `markup.quote`, list markers `markup.list`, task boxes
  `markup.list.unchecked` / `.checked`, indented code and fences
  without an info string `markup.raw.block` (a fence with one takes its
  language, or stays plain when it names none Querion has), the info
  string `label`, link labels `markup.link.label`, destinations and
  autolinks `markup.link.url`, link and image text `markup.link.text`,
  titles `string`, emphasis `markup.italic`, strong `markup.strong`,
  strikethrough `markup.strikethrough`, code spans `markup.raw`,
  escapes and entities `escape`, front matter `comment` (TOML's `+++`
  front matter parsed as TOML over it; YAML's `---` has no grammar).
  Capture names may hold digits after the first part. Indentation has
  no query: a line break keeps the line's indentation, as without a
  tree.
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
  `constant.builtin`, literals as `string` or, starting with a digit,
  `number` (the grammar has one `literal` node for both), `--` and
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
  `gaps.sql` holding statements it does not parse.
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
- Injections: `php` `text` nodes as one combined `html` layer; `html`
  `<script>` as `javascript`, with `lang="ts"` / `typescript` as
  `typescript`, `lang="tsx"` as `tsx`, a JSON `type`
  (`application/json`, `application/ld+json`, `importmap`,
  `speculationrules`) as `json`, any other `type` than a JavaScript
  one or `module` plain (`text/x-template`); `<style>` as `css`,
  `lang="scss"` as `scss`; `style="…"` attributes as `scss`, since
  the CSS grammar has no declarations outside a block and SCSS's
  accepts them. Since change [122](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/122-vue.md) `vue`:
  `<script>` as `javascript` whatever its `type`
  (`text/ecmascript-6` in Vue 2 projects), `lang="ts"` / `typescript`
  as `typescript`, `lang="tsx"` as `tsx`, `lang="jsx"` stays
  `javascript` (which parses JSX); `<style>` as `css`, `lang="scss"` as
  `scss`, any other `lang` (`less`, `stylus`, `sass`) plain;
  interpolations `{{ … }}` and every directive's value (`v-if`,
  `v-for`, `:prop`, `@event`, `v-slot`, `#slot`) as `typescript`, each
  its own layer, which reads every JavaScript expression too (a query
  cannot see the script's `lang` from inside the template, and
  `v-for`'s `item in items` and `v-slot`'s `{ close }` parse as
  expressions); `style="…"` as `scss`; `<template lang="pug">` content
  stays plain. Since change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md)
  `markdown`: each `inline` node and table cell as its own
  `markdown_inline` layer, so emphasis and code spans end with their
  block (one combined layer let an unclosed `*` in a heading pair with
  one paragraphs below, and cost 6.6 s for 1 MB, a typed char 5.8 s);
  a fenced block by the first word of its info string (`rust`,
  `rust,ignore`, `ts` and `py` as file types, `{.python}`: a leading
  `.` of a name is dropped); HTML blocks as `html`; `+++` front matter
  as `toml`. In `markdown_inline` a paragraph's HTML tags are one
  combined `html` layer, so `<kbd>` meets its `</kbd>`.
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
  key it keeps across reparses and its host's key. A
  `markdown_inline` layer reparses without its old tree
  (`Grammar::reparses_from_old`): from one, the inline scanner may
  pair emphasis delimiters otherwise than a fresh parse (`*b***b*`),
  which the proptest below found; a layer is one paragraph. `Tree::edit` records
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
  text objects, expand and shrink, indentation and imports go through
  it. `all` brings every layer up, for the worker's readers (symbols,
  `changed_bytes`, the next parse's reuse of old layers). A proptest
  checks random batches of edits with lookups between them against
  layers moved eagerly: every layer's ranges, span, tree and points,
  and the layers `at`, `inside` and the highlights find.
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
  is never kept as it was. A proptest checks random edits of PHP and
  HTML pages and of Markdown give the layers, ranges and trees a fresh parse gives,
  where the fresh trees have no errors (in a broken tree Tree-sitter's
  error recovery may differ between an incremental and a fresh parse,
  as for one tree).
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
  indent node of the layer is its host's (`|` at the top of a
  `<style>` indents from the `<style>` line). Comment joining uses
  the layer's grammar's markers.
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
    the pair's). Queries: Rust `let`, assignments and compound
    assignments, `const` / `static`, field initializers and field
    declarations (name / type); JSON and TOML pairs; since change
    [120](../plans/glyph/120-go-python-lua-php-js-ts.md) Go `:=`,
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
    not one, and SQL), `//` for SCSS, none for CSS and HTML.
  - HTML, CSS, SCSS (change 121): HTML elements, scripts and styles
    as types (around only), attributes as arguments and as key and
    value; CSS rule sets, `@media`, `@supports`, other at-rules,
    keyframes and keyframe blocks as types with their block inside,
    selectors and function arguments as arguments, declarations as
    key (the property) and value (the first value); SCSS mixins and
    functions as functions, their parameters as arguments.
  - SQL (change [185](../plans/glyph/185-sql-language.md)): a
    statement as a function, its around without the `;` (the grammar
    keeps `;` outside the statement), also top-level `BEGIN … END`
    blocks and transactions; inside: a created function's or
    procedure's body, a table's column list, a view's query. Column
    definitions and table constraints, function arguments, call
    arguments, value lists, column lists, index fields, select terms
    and enum values as arguments; `SET a = 1` and a column's name and
    type as key and value; `--` and `/* */` comments.
  - Markdown (change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md)): an ATX
    heading's section (heading and body) as a function, around only;
    HTML comments as comments, from the HTML layer of the block or
    tag; `markdown_inline` has no objects.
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
- `@indent.tag` (change [121](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/121-injections.md)):
  an indent node whose delimiters are its first and last children,
  named nodes, so an HTML element indents between its start and end
  tags as braces do (`<div>|</div>` splits). HTML: elements with both
  tags, scripts, styles; `@indent.ignore` on comments and quoted
  attribute values. CSS and SCSS: blocks, keyframe lists, arguments,
  parenthesized values, SCSS parameters and `#{…}`. SQL (change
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
  the header. Python: the `:` of `def`, `class`, `if`, `elif`, `else`,
  `for`, `while`, `try`, `except`, `finally`, `with`, `match`, `case`
  (a parsed header has an empty block, so the walk finds it); Lua:
  `repeat`, and in `ERROR` nodes (a block whose `end` is not typed
  yet) `then`, `else`, `do`, `repeat`, `{`, `(` and a parameter list;
  SQL (change 185): `BEGIN` of a dollar-quoted function body (whose
  node runs from `AS` to the closing `$$`, so the body indents one
  level from the `CREATE` line), the `(` of a call and of a CTE, and
  in `ERROR` nodes `(`, `BEGIN` and `CASE`.
  Python dedent after `return` or on a typed `else` is change 033's
  deferral.
- `indent_for_line(syntax, text, byte) -> Option<LineIndent>` (change
  [131](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/131-move-text.md)) is the same walk for a
  whole line placed after the one holding `byte`, asked at that line's
  content end: `LineIndent::In { base_line, levels, closer }` inside an
  indent node or after a header, `closer` the text of the node's
  closing delimiter (`None` after a header); `LineIndent::Top` outside
  every indent node of the innermost layer and the ones around it;
  `None` inside an `@indent.ignore` node, without a tree, and outside
  every indent node of a grammar with `@indent.after` captures (Python,
  Lua, SQL), whose blocks indentation alone may end.
- The queries are compiled once per grammar and kind, like the
  highlight query. An edited tree not yet re-parsed is used as it is:
  its byte ranges follow the edits, text typed since the parse has no
  nodes.

## Symbols

Since change [079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md), the outline
the symbol picker falls back to without a language server
([editing-model.md](editing-model.md#pickers)); since change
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

- `rust`: modules, structs and unions (`struct`), enums, variants
  (`enum_member`), named fields, traits (`interface`), impls
  (`object`, named `impl Trait for Type` or `impl Type` without the
  impl's generics and selected by the type, as rust-analyzer does),
  functions and signatures (`method` when they take `self`, else
  `function`), consts and statics (`constant`), type aliases and
  associated types (`type_parameter`), `macro_rules!` (`function`).
  On `querion-editor/src/editor.rs` the outline is rust-analyzer's: 388
  symbols, the same names, kinds and nesting.
- `json`: every pair, named by its key without the quotes, kind by
  the value (object, array, string, number, boolean, null).
- `toml`: tables (`object`) and arrays of tables (`array`) by their
  key as written, and pairs by their key, kind by the value as for
  JSON, an inline table `object`, dates `string`; tables are siblings
  holding their pairs.
- Since change [120](../plans/glyph/120-go-python-lua-php-js-ts.md),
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
  - Since change [121](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/121-injections.md), each layer
    adds its own grammar's outline, nested by range (a PHP file's
    functions beside its HTML script's, a script's functions under
    it), a deeper layer winning one range: `html` elements with an
    `id` (`field`, named by the id, as vscode-html names elements)
    and scripts and styles (`module`), their detail the start tag
    inside its brackets unless that is the name alone; `css` and
    `scss` rule sets (`class`, named by the selectors), keyframes
    (`module`), SCSS mixins and functions (`function`). Captures
    starting with `_` serve predicates.
  - `sql` (change [185](../plans/glyph/185-sql-language.md)), with
    no server to match: tables (`struct`) holding their column
    definitions (`field`), views and materialized views
    (`interface`), functions and procedures (`function`), triggers
    (`event`), indexes (`key`), each named as written (backquotes
    kept); the name is the object after `TABLE`, `FUNCTION` … or `IF
    NOT EXISTS`, not a custom return type or a trigger's table.
  - `markdown` (change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md)): ATX
    headings by their text, each over its section, so `##` nests
    under `#`; setext headings, which open no section in the grammar,
    over themselves; kind `string`, as marksman gives them. The
    outline is the headings alone: code in fences is examples, so a
    Markdown tree's layers add none.
- The detail is the definition's first line from the end of its name
  to the start of its body (`block`, `field_declaration_list`,
  `enum_variant_list`, `declaration_list`, `statement_block`,
  `class_body`, `compound_statement`, `enum_declaration_list`,
  `interface_body`, `enum_body`, `struct_type`, `interface_type`,
  `keyframe_block_list`, and SQL's `column_definitions`,
  `function_body`, `procedure_body`) or
  its end, whitespace folded, a trailing `;`, `,` or `:` dropped, at most `DETAIL_CHARS` (120):
  `(&self) -> u8`, `: Mode`, `: u8 = 1`. A pair's is its value's text
  for scalars. Impls, macros, TOML tables, Markdown headings and SQL
  views (whose text before the query is `AS`) have none: a column's
  detail is its type and constraints, a function's its arguments and
  return type, an index's `ON t (c)`, a trigger's first line of
  timing and event.

## Imports and component tags

Since change [174](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/174-vue-component-definition.md),
for go to definition on a Vue component
([lsp.md](lsp.md#features)): `script(tree, text) -> Script { imports,
components }` reads the top-level `import` statements (binding,
imported name, `default` or `* as`, specifier, byte ranges) and the
`components: { … }` entries of `export default { … }` or of its call
(`defineComponent({ … })`, `Vue.extend({ … })`) of a JavaScript or
TypeScript tree, or of the layers injected into a Vue tree's
`<script>` blocks (not its template expressions); `exports` gives a
module's re-exports (`export { a as b } from`, `export * from`,
`export * as n from`) and the names it declares itself (`export
const`, `function`, `class`, …, `export { local }`, `export default`)
with their bytes; `component_tag_at` the name of a start, self-closing
or end tag in a Vue template, not an HTML or SVG element or one of
Vue's own. They walk the program's top-level statements rather than
run a query: the statements are only there, and JavaScript's grammar
gives `export { default as N }` no `name` field where TypeScript's
does. Tests on `tests/fixtures/vue/components.vue` and
`tests/fixtures/javascript/barrel.js`.

## Code blocks

Since change [132](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/132-code-blocks.md), the boxes a
document view tints by depth ([ui.md](ui.md#panes)). Each grammar's
`blocks.scm` (written for Querion, MIT) lists the named node kinds that
make a block, captured as `@block`; a test checks no other capture
name is used. Rust: blocks, declaration and field lists, enum
variants, field initializers, arguments, parameters, type parameters
and arguments, arrays, tuples (expression, type, pattern), struct
patterns, match blocks, `use` lists, token trees; JSON: objects and
arrays; TOML: tables and arrays of tables (header to last key),
arrays, inline tables. Every grammar that lands later ships one.
Since change [120](../plans/glyph/120-go-python-lua-php-js-ts.md):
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
types, JSX elements and expressions. Since change
[121](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/121-injections.md): HTML elements, scripts and
styles; CSS blocks, keyframe lists and arguments, SCSS parameters too.
Since change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md): Markdown fenced
code, block quotes, tables and HTML blocks. Since change
[185](../plans/glyph/185-sql-language.md): SQL column lists,
argument lists, function and procedure bodies, `BEGIN … END` blocks,
`CASE`, subqueries, value lists and parenthesized expressions.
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
machine (Xeon E5-2630 v4, 20 threads), medians. Input: Querion's
`querion-editor/src/editor.rs` repeated to 1 MB and 100 MB (valid Rust,
no `ERROR` nodes).

| Bench | 1 MB | 100 MB |
|---|---|---|
| First parse | 262 ms (4.1 MB/s) | 24.4 s (4.1 MB/s) |
| Re-parse after one typed char, old tree edited | 1.37 ms | 73.6 ms |
| `input_edits` for that edit, points from the tree (change 144; 0.57 µs and 1.2 µs with rope rows before) | 3.9 µs | 5.0 µs |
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
  [098](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/098-profiling-research.md) measured 1.3 ms
  for the edited tree in the key's frame and 1.4 ms again when the
  reparse lands (100 000 lines), against 26 µs for the edited line
  alone. With the per-line cache (change
  [100](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/100-highlights-per-line.md),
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

PHP and injections (change
[121](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/121-injections.md), `--bench syntax -- php`):
`php_1m` is PHP code alone to 1 MB, `php_html_1m` a template piece
(markup with `<?= ?>` tags and a loop, a `<style>`, a `<script>`, a
PHP function) repeated to 1 MB: one combined HTML layer of 14 820
ranges and 2 965 CSS and JavaScript layers.

| Bench | `php_1m` | `php_html_1m` |
|---|---|---|
| First parse | 544 ms (1.8 MB/s) | 1.28 s (0.78 MB/s) |
| Re-parse after one typed char (in PHP code / in a script) | 22.5 ms | 142 ms |
| `Syntax::edit` of that char, tree shared with a parse job | 2.9 µs | 1.96 ms; 0.25–0.31 ms lazily (change 175) |
| Highlight query, 200 visible lines | 0.98 ms | 1.74 ms |
| The char, then the highlights of the 200 lines around it (change 175; 1.0 ms and 3.7 ms with eager moves in the same run) | 0.90 ms | 1.73 ms |

- Nearly all of the 142 ms is tree-sitter-php's own reparse of the
  document tree: a bare parser took 153 ms for it in a separate run,
  against 22 ms for PHP code without HTML, and pays it without
  injections too.
  The layers add the root's changed ranges (13 ms, kept for
  `changed_bytes`), the HTML layer's reparse (3 ms) and the query of
  the changed bytes; querying the whole tree and reparsing every layer
  had cost 470 ms. `changed_bytes` then takes 4 ms.
- `Syntax::edit` moved every layer after the edit, about 1 µs each
  (Tree-sitter's edit and a copy of a layer a parse job still holds):
  2 ms per key with thousands of injections after the cursor. Since
  change 175 it moves the layers the edit reaches alone; what is left
  is the combined HTML layer, which every edit reaches: Tree-sitter's
  copy and edit of its tree (0.14 ms, it copies and moves its
  included ranges too), the copy of Querion's ranges and the move of
  those from the edit on (0.11 ms).

Markdown (change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md),
`--bench syntax -- markdown`): `CHANGELOG.md` with a piece of fenced
Rust and TypeScript and a table after each copy, to 1 MB: about 9 300
inline layers, a few dozen fence and table cell layers. The char goes
into a list item in the middle.

| Bench | `markdown` |
|---|---|
| First parse | 2.19 s (0.49 MB/s) |
| Re-parse after one typed char | 35 ms |
| `Syntax::edit` of that char, tree shared with a parse job | 20 ms; 4.8–6 µs lazily (change 175, 8.4 ms eager in the same run) |
| Highlight query, 200 visible lines | 1.8 ms |
| The char, then the highlights of the 200 lines around it (change 175) | 1.48 ms (11.3 ms eager) |

- The block grammar alone parses 1 MB in about 0.65 s and the inline
  one about as fast, so the first parse is mostly the two grammars;
  finding the injections took 0.4 s of it until a content node's
  pattern was looked up by node id instead of a scan (0.15 s).
- `Syntax::edit` moved the thousands of layers after the edit, about
  2 µs each: 20 ms per key at 1 MB, 0.75 ms in `CHANGELOG.md` itself
  (82 KB). Since change
  [175](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/175-lazy-layer-moves.md) it moves the list
  item's layer alone, and the key's frame brings up the layers it
  shows: the edit and the highlights take what the highlights alone
  took (1.48 ms against 1.48 ms in that run).

Picker preview (change
[087](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/087-preview-parse-cap-research.md),
`make bench ARGS="--bench preview_walk"`, and `--bench picker --
preview`): a closed file's parse is the whole preview job (decode and
rope under 1 %), linear at 4–7 MB/s: at 1 MiB 275 ms (Rust), 198 ms
(JSON), 140 ms (TOML); 30 lines of highlights after it 0.06–0.4 ms.
The progress callback's check costs nothing measurable. Per-size
tables, the walk replay and the survey of file sizes are in the plan's
Status.

Binary size and build time of the grammars of change
[120](../plans/glyph/120-go-python-lua-php-js-ts.md): release binary
25.8 MB to 31.0 MB, clean `make build` unchanged at about 100 s
([workspace.md](workspace.md#dependencies)).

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
  queries 40–50 ms each, once per run on first use; PHP's highlight
  query takes about 100 ms.
- Release binary 37 429 264 to 50 837 832 bytes (+12.8 MiB; the
  grammar's static library is 13.4 MB, nearly all parse tables, more
  than the other 15 grammars together); 723 KB more zstd-compressed,
  as the package ships it. A clean `querion-syntax` build: 20 s to 21 s
  (the parser's C compiles beside the others). The plan's gate was
  8 MiB; the maintainer kept the grammar after comparing grammars
  loaded at run time as `.so` files: the same tables on disk, the same
  lazily mapped pages, plus `unsafe` loading, ABI checks and
  packaging, for no smaller download or install.

Symbols (change [079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md),
`make bench ARGS="--bench symbols"`): the outline of `editor.rs`
repeated to 10 000 lines (about 900 symbols) takes 57 ms on a worker
after the parse, nearly all of it the query cursor's walk of the tree
(capping its start depth saved nothing).

## Later

- Sibling and goto motions over the same queries, `match_brackets` and
  quote objects through the tree, counts for text objects, dedent on a
  typed closing delimiter, an `indent` setting: change 033's deferral
  table.
- User grammars: change 032's deferral table. Underline and
  strikethrough per highlight name: change 149's deferral table.
- Code blocks of injected layers,
  tree-sitter-php's slow reparse of HTML-heavy files, JSDoc, regex,
  SQL and template injections: change 121's deferral table. Less,
  Stylus, indented Sass and Pug in `.vue` files: change 122's deferral
  table.

## Settled questions

- Research proposed testing with "fake parsers that return hardcoded
  trees". Tree-sitter trees cannot be built by hand; the tests use the
  compiled-in grammars on small inputs.
- `tree-sitter` is a C library (`cc` at build time); the "pure Rust"
  goal does not hold here and that is accepted ([risks](risks.md)).
