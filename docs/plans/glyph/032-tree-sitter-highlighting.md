# Change 032 Implementation Plan — Tree-sitter highlighting

Step S20 of the [implementation plan](../../implementation-plan.md#phase-2--programming-support).
Files of a known language are parsed with Tree-sitter on a worker, the
tree follows every edit through `InputEdit`s and an incremental
re-parse, and the pane colors the visible text from the grammar
crate's `highlights.scm` through theme keys. Adds `languages.toml`
(file types to built-in grammars) and `themes/<name>.toml` (UI and
syntax colors) with a built-in Catppuccin Mocha theme, and decides
whether MPL-2.0 query files are allowed.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [syntax.md](../../architecture/syntax.md),
[core.md](../../architecture/core.md#limits) (whole-file limit, byte /
char conversion, rows count `\n`),
[concurrency.md](../../architecture/concurrency.md) (workers, stale
results by version), [config.md](../../architecture/config.md) (file
list, error reporting, `[colors]`), [ui.md](../../architecture/ui.md#theme),
[render.md](../../architecture/render.md#text) (line cache, text runs),
[workspace.md](../../architecture/workspace.md) (pure crates, edges) and
the research note [Search, picker, grammars and LSP crates](https://github.com/isemenkov/glyph/blob/master/docs/research/Search%2C%20picker%2C%20grammars%20and%20LSP%20crates.md)
(ABI, query licenses), and changes
[020](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/020-catppuccin-colors.md) (colors table) and
[031](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/031-search-and-replace.md) (one-job-in-flight pattern for
`FindAll`).

## Scope recap

In scope:

- **Dependencies** (Decisions): `tree-sitter` 0.27.1,
  `streaming-iterator` 0.1.9 (the query iterators' trait), grammar
  crates `tree-sitter-rust` 0.24.2, `tree-sitter-toml-ng` 0.7.0,
  `tree-sitter-json` 0.24.8, all MIT, in `glyph-syntax`.
- **`glyph-syntax`** (pure, no threads, no I/O):
  - `Grammar`: the compiled-in grammars by name (`rust`, `toml`,
    `json`), each with its `Language` and highlight `Query` built once
    from the crate's `HIGHLIGHTS_QUERY` (Glyph's own query file in
    `crates/glyph-syntax/queries/<name>/highlights.scm` only where the
    crate's is missing or poor). A grammar whose ABI the runtime
    refuses is a test failure, not a run-time surprise.
  - `parse(grammar, text: &Rope, old: Option<&Tree>) -> Option<Tree>`:
    reads the rope chunk by chunk through `parse_with_options`, no copy
    of the text; `None` only when the parser gives up.
  - `input_edits(changes: &ChangeSet, before: &Rope, after: &Rope) ->
    Vec<InputEdit>`: one edit per delete / insert run, in sequence
    (each edit's positions in the text with the earlier ones already
    applied, as `Tree::edit` expects); byte offsets and points with
    rows counted on `\n` and columns in bytes.
  - `Syntax { grammar, tree, edited: bool }` with `edit(&[InputEdit])`
    applying them to the tree at once, so highlights keep their place
    while the re-parse runs.
  - `highlights(syntax, text, bytes: Range<usize>) -> Vec<Span>`:
    captures of the highlight query over the byte range (the visible
    lines), with a `TextProvider` over rope chunks for `#eq?`,
    `#match?`, `#any-of?`. Overlaps resolved as `tree-sitter-highlight`
    does for the same queries: an inner node wins over its parent, for
    one node the first matching pattern wins. `Span { bytes,
    highlight: Highlight }`, sorted, non-overlapping; `Highlight` is
    an index into the grammar's capture names.
- **`glyph-config`**:
  - `languages.toml`: `[[language]]` with `name`, `grammar` (a built-in
    grammar name), `file-types` (extensions), `file-names` (exact
    names, e.g. `Cargo.lock`). Built-in default for the three grammars;
    a user entry with the same `name` replaces the built-in one, a new
    `name` is added; an unknown grammar is an error with file and line.
    The rules of config.md for a bad file apply (rejected whole, last
    good kept).
  - Themes: `theme` key in `config.toml` (default
    `catppuccin-mocha`); `themes/<name>.toml` with `[ui]` (the keys of
    `[colors]`) and `[syntax]` (dotted highlight names such as
    `"function.method"` to `#rrggbb`). A user file under
    `$XDG_CONFIG_HOME/glyph/themes/` wins over a built-in of the same
    name; a missing `[ui]` key takes the built-in Mocha value.
    `config.toml`'s `[colors]` still applies on top, so existing
    configs keep working. Unknown theme name: `warn`, built-in theme.
- **`glyph-editor`**:
  - `Document` gets `syntax: Option<Syntax>`, chosen from the path by
    the language table when the document opens or its path changes
    (`:write <path>`), only for documents with whole-file features.
  - `Editor::apply` and the undo / redo / jump paths convert the
    returned `Transaction` with `input_edits` and edit the tree.
  - Requests: after any change that leaves the tree behind,
    `take_requests` yields one `Request::Parse { document, version,
    grammar, text: Rope, old: Option<Tree> }`;
    `Editor::parse_result(document, version, tree)` takes the answer
    and drops it unless the version is current.
  - `Editor::highlights(view, lines) -> …` for the pane.
- **`glyph-render`**: `shape_visible` takes per-line color spans
  (byte range, `Rgba`) beside the text; they become `cosmic-text`
  `Attrs::color` in the line's `AttrsList` and are part of the line
  cache key. Color does not split shaping runs (`Attrs::compatible`
  compares family, stretch, style, weight only), so ligatures and
  clusters stay as now.
- **`glyph-ui`**: `Theme` gets a syntax table (highlight name to
  `Rgba`, lookup by the longest dotted prefix: `function.method` falls
  back to `function`, then to the foreground). `EditorPane` asks the
  editor for spans of the visible lines and passes them with the text.
  Selections, cursors and search hits draw as now.
- **`glyph` binary**: reads `languages.toml` and the theme file with
  the other config files; runs `Parse` as a blocking job (a fresh
  `Parser` per job, cheap), at most one per document, a newer request
  waits and replaces an older waiting one (the `FindAll` pattern of
  change 031); converts the theme into `glyph_ui::Theme`.
- **Benchmark** in `glyph-bench`: first parse and re-parse after a
  one-char edit of 1 MB and 100 MB Rust input, highlight query over
  200 visible lines; numbers into syntax.md.
- Tests (below) and docs.

Out of scope:

- Injections (code in Markdown, doc comments): deferral table.
- Bold / italic from themes: `weight` and `style` split shaping runs
  and need bundled bold / italic faces; deferral table.
- Text objects, expand / shrink selection, indentation: S21.
- User grammars (`.so` at run time) and user query files: deferral
  table.
- Shebang and modeline language detection: deferral table.
- `:set-language` / `:theme` commands and theme reload: S34.
- Gutter or status bar showing the language: S30.

## Sources of truth

- `tree-sitter` 0.27.1 Rust bindings: `Parser::parse_with_options`
  (chunk callback), `Tree::edit`, `InputEdit`, `Point` (row, byte
  column), `QueryCursor::set_byte_range`, `TextProvider`, built-in text
  predicates; ABI range 13–15 (`Parser::set_language` error).
- `tree-sitter-highlight` 0.27.1 source: capture precedence rules
  (reference only, not a dependency).
- Grammar crates' `HIGHLIGHTS_QUERY` and their capture names; their
  MIT `LICENSE`.
- `cosmic-text` 0.19.0 `attrs.rs` (`Attrs::color`, `compatible`) and
  `buffer_line.rs` (`set_attrs_list` resets shaping); `glyphon` 0.12.0
  `text_render.rs` (per-glyph `color_opt` over `default_color`),
  checked in the registry sources on 2026-11-05.
- Catppuccin style guide (MIT): syntax color roles for Mocha.
- `crates/glyph-core/src/change.rs` (`ops()`, char-based lengths) and
  `glyph-editor` `Editor::apply`.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Runtime | `tree-sitter` 0.27.1, `tree-sitter-highlight` not used | Current release (research saw 0.26); MSRV 1.90 under the pinned 1.99. `tree-sitter-highlight` wants one contiguous `&[u8]` (a copy of the file per call) and re-highlights from the start; an own pass over the visible byte range is about 150 lines and incremental for free |
| Grammars | Compiled in: Rust, TOML (`tree-sitter-toml-ng`, the maintained fork for ABI 14+), JSON | syntax.md's "a few compiled in"; the languages of Glyph's own repo and config. Markdown needs injections and two grammars, later |
| Queries and MPL-2.0 | Not allowed: grammar crates' MIT queries, Glyph's own (MIT) where they fall short; no Helix files | Keeps `deny.toml` and the repo MIT-only (change 018); research note's proposal |
| Parse on a worker | Every parse is a blocking job; the UI thread only edits the old tree | One code path; `Tree::edit` keeps highlights in place until the new tree comes, a frame later for small files. A synchronous parse with a progress-callback budget is deferred until a measurement shows visible lag |
| Stale parses | Dropped; one in flight per document, the newest request waits | concurrency.md rule; after typing stops the last request runs on current text |
| Colors into shaping | Spans as `Attrs::color` in the line's `AttrsList`, spans hashed into the cache key | `glyphon` reads color only from the shaped layout, which has no public mutable access; per-span clipped runs would cost a `glyphon` area per span. Color leaves shaping runs unsplit |
| Highlight names | Grammar capture names as they are (`function.method`), theme lookup by longest dotted prefix | No mapping table to keep; Helix-style fallback |
| Themes | `theme` key plus `themes/<name>.toml` (`[ui]`, `[syntax]`); `[colors]` stays as an override | config.md's file list; existing configs keep working, so not breaking |
| Long lines | No spans for a line over `HIGHLIGHT_LINE_LIMIT` bytes, set from the bench (start: 16 KiB) | risks.md asks S20 for its own per-line limit; shaping such a line already takes milliseconds (K3) |
| Huge files | No syntax without whole-file features (256 MiB) | core.md limit |
| Version | Patch, next free at landing (0.1.27 if this lands before 029 and 030), untagged | New feature, backwards compatible: `[colors]` and every key keep their meaning |

## Files created / modified

Created:

- `crates/glyph-syntax/src/{grammar.rs,parse.rs,edit.rs,highlight.rs}`
- `crates/glyph-syntax/queries/<name>/highlights.scm` (only if needed)
- `crates/glyph-config/src/{languages.rs,theme.rs}`,
  `crates/glyph-config/src/default_languages.toml`,
  `crates/glyph-config/themes/catppuccin-mocha.toml`
- `crates/glyph-bench/benches/syntax.rs`
- `docs/plans/changes/032-tree-sitter-highlighting.md` (this file)

Modified:

- `Cargo.toml` (`[workspace.dependencies]`, version), `Cargo.lock`,
  `crates/glyph-syntax/Cargo.toml` (+ `glyph-core` edge),
  `crates/glyph-bench/Cargo.toml` (+ `glyph-syntax`).
- `glyph-syntax/src/lib.rs`; `glyph-config` `config.rs`, `lib.rs`,
  `color.rs`; `glyph-editor` `document.rs`, `editor.rs`, `request.rs`;
  `glyph-render` `text.rs`, `text/map.rs`; `glyph-ui` `lines.rs`,
  `pane.rs`, `theme.rs`; `glyph` `app.rs`, `config_files.rs`,
  `workers.rs`.
- `CHANGELOG.md`, `docs/architecture/{syntax,config,ui,render,core,concurrency,workspace,risks}.md`,
  `docs/roadmap.md`.

## Phase A — `glyph-syntax`

- Dependencies, grammars, `parse`, `input_edits`, `Syntax::edit`,
  `highlights`. Check that each grammar crate's ABI loads and that the
  dev image's C compiler builds them.

## Phase B — Config

- `languages.toml` and theme parsing with file and line errors; Mocha
  syntax colors from the Catppuccin guide; `theme` key.

## Phase C — Editor

- `Document::syntax`, language from path, tree edits on every applied
  transaction (apply, undo, redo, jumps), `Request::Parse`,
  `parse_result`, `highlights` for a view's lines.

## Phase D — Render and UI

- Spans through `Lines` and `shape_visible` into `AttrsList`; cache key;
  `Theme` syntax table; pane wiring.

## Phase E — Binary and bench

- Config file reading, parse jobs with the one-in-flight rule, theme
  conversion; bench numbers; `HIGHLIGHT_LINE_LIMIT` from them; a
  typing check on Locus in a 1 MB Rust file.

## Phase F — Docs

- syntax.md (decisions, limits, numbers; open questions answered),
  config.md (`languages.toml`, themes, `theme`), ui.md (theme),
  render.md (spans in the line cache), core.md and risks.md (long-line
  limit), concurrency.md (parse jobs), workspace.md (dependencies and
  why, `glyph-syntax` → `glyph-core` and `glyph-bench` edges);
  changelog, plan status, roadmap row.

## Tests

- `glyph-syntax`:
  - Each grammar loads and parses a sample without `ERROR` nodes.
  - Property test (proptest, Rust grammar, generated edits on generated
    source): edit the tree with `input_edits` and re-parse
    incrementally equals a fresh parse of the new text
    (`root_node().to_sexp()` and byte ranges); multi-range change sets,
    CRLF, non-ASCII text and edits at chunk edges (`ropey`
    `small_chunks` already in the dev features).
  - `input_edits` unit cases: insert, delete, replace, several edits in
    one set, edits across lines, multibyte columns.
  - `highlights`: expected spans for small Rust / TOML / JSON samples,
    precedence (inner beats outer, first pattern for one node),
    predicates over a node split across rope chunks, byte range clips.
- `glyph-config`: built-in languages and theme parse; user entries
  replace / add; unknown grammar, bad color, unknown key reported with
  line; `[colors]` over the theme's `[ui]`; a test in the binary keeps
  the Mocha `[ui]` equal to `Theme::default()` as today.
- `glyph-editor`: a `.rs` document gets syntax, an unknown extension
  and a document past the whole-file limit do not; edits queue one
  parse, stale results dropped, undo / redo edit the tree; `:write
  x.toml` switches grammar.
- `glyph-render`: line cache keys differ by spans and share equal
  text+spans; a PNG reference of a two-color line.
- `glyph-ui`: scene snapshot of a highlighted Rust snippet with a
  selection over it.
- `glyph`: parse job waits / replaces like `FindAll`.
- `make ci`.

## Definition of done

- `.rs`, `.toml`, `.json` files open highlighted on Locus and stay
  correct while typing, undoing and pasting; other files draw as now.
- `languages.toml` and `themes/<name>.toml` read from the config dir
  with the documented errors.
- Bench numbers and `HIGHLIGHT_LINE_LIMIT` in syntax.md.
- Version bumped one patch, `## [0.1.x] - YYYY-MM-DD (untagged)` with
  Added entries for highlighting, `languages.toml` and themes.
- `make ci` passes; docs, plan status and roadmap row updated.

## Open risks to watch during implementation

- Grammar crates' `highlights.scm` may use captures or predicates the
  Rust bindings do not evaluate (`#set!`, `#lua-match?`); unknown
  predicates are ignored, which may over-color. Own query then.
- Hashing spans into the cache key per visible line each frame adds to
  the 55 µs per-frame rehash (render.md); measure, key by line and
  version if it shows.
- Highlight query on every frame for 200 lines may exceed 1 ms in
  dense code; cache spans per (document version, line) if so.
- `cc` build of three grammars adds build time to `make ci` and the
  mutation run's per-worker copy (change 030's constants).
- Version: changes 029 and 030 are approved with versions 0.1.26 and
  0.1.25, both now taken; whichever lands first takes 0.1.27.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| For one node the first matching pattern wins | The later pattern wins, the smaller node over its parent, as in `tree-sitter-highlight` 0.27.1 (`src/lib.rs`, loop after "Once a highlighting pattern is found") | The plan said both "as `tree-sitter-highlight` does" and "first pattern wins"; the source does the opposite and the grammar queries are written for it (Rust method calls and doc comments lose their names otherwise). Maintainer: "make the best", 2026-11-05 |
| Own query files only where needed | Own `json` and `toml` queries; Rust uses the crate's | Under last-pattern-wins the JSON crate's query colors keys as strings; the TOML crate's colors whole pairs and table keys as types |
| `input_edits(changes, before, after)`, edits in sequence | `input_edits(changes, before)`, last edit first, every position in the old text | Same tree after the edits without the new text; the editor keeps a rope clone of the old text only |
| Rows counted on `\n` | Rows from the rope's line breaks (a lone `\r` counts) | A `\n`-only row needs a scan of the text before the edit; only byte ranges are read from the tree, so differing rows after a lone `\r` change nothing drawn ([syntax.md](../../architecture/syntax.md#parsing)) |
| `Request::Parse { old: Option<Tree> }` with `tree_sitter::Tree` | `glyph_syntax::Tree` wrapper, equal when one is an unedited copy of the other | `Request` derives `PartialEq`, which `tree_sitter::Tree` lacks |
| Tree edits on apply, undo, redo and jumps | Apply, undo, redo, reload and restore | The editor has no history jump command yet; reload and restore change the text too |
| `glyph` `workers.rs` runs parses | New `crates/glyph/src/parse.rs` (`ParseJob`, `Parses`), next to `find.rs` | Same shape as the find-all job; `workers.rs` needed no change |
| — | After worker results the binary also takes the editor's requests | Otherwise an opened file asked for its parse only at the next key |
| `glyph-config` `color.rs` modified | Not modified; `config.rs` gains `parse_toml`, and its key-path lookup also searches arrays of tables | Errors in `[[language]]` read `language.grammar: …` |
| `glyph-render` `text/map.rs` modified | Not modified; `text.rs` gains `ColorSpan` and `LineText` | Carets do not depend on color |
| Bench on "Rust input" | `glyph-editor/src/editor.rs` repeated to 1 MB / 100 MB, plus `input_edits` and one long line of 1–64 KiB | Real, valid Rust; the long-line case sets `HIGHLIGHT_LINE_LIMIT` |
| `HIGHLIGHT_LINE_LIMIT` from the bench, start 16 KiB | 4 KiB | The query takes 7.2 ms on a 16 KiB line and 1.66 ms at 4 KiB, about what 200 visible lines take ([syntax.md](../../architecture/syntax.md#measurements)) |
| Cache spans per (document version, line) if the query passes 1 ms | `Editor::highlights` keeps its last answer per document, version, tree and line range (`RefCell` in `Editor`, `Arc<[Span]>`) | 200 lines take 1.1–1.4 ms; one cached range serves the frames that only move the cursor or blink, with no per-line bookkeeping |
| — | `glyph-ui` and `glyph-bench` get `glyph-syntax` as a dev-dependency | The scene test and the bench answer parse requests |

## Status

Planned 2026-11-05. Approved 2026-11-05 ("implement"). Implemented
2026-11-05 as 0.1.27 (untagged): `make ci` passes; the typing check on
Locus in a 1 MB Rust file is pending.

| Deferred | Why | Where it would go |
|---|---|---|
| Injections | Needs Markdown's two grammars and nested trees | A change after S21 |
| Bold / italic theme styles | Split shaping runs; bundled font has one face | Follow-up change with bold / italic faces |
| User grammars and query files | Compiled-in first (syntax.md) | When a user asks for a language not built in |
| Shebang / modeline detection | Extensions and names cover the built-ins | With more grammars (`bash`) |
| Synchronous parse with a budget | Worker-only until lag is measured | If the Phase E typing check shows lag |
