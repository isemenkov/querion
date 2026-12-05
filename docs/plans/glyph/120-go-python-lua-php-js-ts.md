# Change 120 Implementation Plan — Go, Python, Lua, PHP, JavaScript, TypeScript

Glyph highlights, indents, outlines and talks to a language server for
JSON, Rust and TOML only. This change adds Go, Python, Lua, PHP,
JavaScript (with JSX) and TypeScript (with TSX): compiled-in grammars,
highlight, text object, indent and symbol queries, and built-in
`languages.toml` entries with their language servers. The servers are
installed on the host by the user; Glyph ships none. Core
functionality, not an experiment. It is the first of three changes:
injections (121) and Vue 2 and 3 (122) build on it. Markdown gets a
change of its own.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [syntax.md](../../architecture/syntax.md) (grammars, queries,
text objects, indentation, symbols), [config.md](../../architecture/config.md#languagestoml)
(language table), [lsp.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/lsp.md) (servers in the
binary) and [workspace.md](../../architecture/workspace.md) (dependencies).

## Scope recap

In scope:

- Six grammar crates in `[workspace.dependencies]` and seven
  `Grammar` variants: `go`, `python`, `lua`, `php`, `javascript`
  (JSX parses with it), `typescript`, `tsx`.
- Per grammar: a highlight query (the crate's where it works under
  Glyph's precedence, else Glyph's own), and Glyph's own
  `textobjects.scm`, `indents.scm`, `symbols.scm` (MIT).
- Indentation for blocks without a closing delimiter (Python's `:`
  blocks) and keyword-delimited blocks (Lua `then … end`, `do … end`,
  `function … end`), which the delimiter rule of change 033 does not
  cover.
- Line comment joining for `--` (Lua) next to `//` and `#`.
- Symbol details for the new body node kinds.
- Theme keys for captures the new queries use that no current key
  prefixes (`tag`, `variable`, `module`, as found in Phase B).
- Built-in languages with file types, roots and servers:

  | Language | Grammar | File types | Roots | Server |
  |---|---|---|---|---|
  | `go` | `go` | `go` | `go.work`, `go.mod` | `gopls` |
  | `python` | `python` | `py`, `pyi` | `pyproject.toml`, `setup.py`, `setup.cfg`, `pyrightconfig.json`, `requirements.txt` | `pyright-langserver --stdio` |
  | `lua` | `lua` | `lua` | `.luarc.json`, `.luarc.jsonc`, `.stylua.toml`, `stylua.toml` | `lua-language-server` |
  | `php` | `php` | `php`, `phtml` | `composer.json` | `intelephense --stdio` |
  | `javascript` | `javascript` | `js`, `mjs`, `cjs` | `package.json`, `jsconfig.json` | `typescript-language-server --stdio` |
  | `javascriptreact` | `javascript` | `jsx` | as `javascript` | as `javascript` |
  | `typescript` | `typescript` | `ts`, `mts`, `cts` | `package.json`, `tsconfig.json` | as `javascript` |
  | `typescriptreact` | `tsx` | `tsx` | as `typescript` | as `javascript` |

  Language names are the LSP `languageId`s, which Glyph already sends
  as the language name, so `jsx` and `tsx` files reach
  `typescript-language-server` as React files without a new key.
- One server process per (server settings, root) instead of per
  (language, root), so the four JavaScript and TypeScript languages of
  one project share one `typescript-language-server`.
- Docs: the languages, the host packages to install, the Intelephense
  licence file.
- Tests, changelog, version.

Out of scope:

- Injections: HTML in PHP, JSX is parsed by the grammar itself, CSS or
  SQL in strings, regex and JSDoc (change 121).
- Vue, including Vue 2.6 (`~/work/uconncet/ukasko-connect`) and Vue 3,
  several servers per document and Volar's hybrid mode (change 122).
- Markdown (its own change).
- Installing servers: they live on the host; the dev image gets none.
- Shebang and modeline detection (`#!/usr/bin/env python3` without an
  extension): change 032's deferral, unchanged.
- Locals queries (parameter and local variable colors from scope):
  Glyph runs no `locals.scm`.
- Python and Lua dedent on typed keywords (`else`, `elif`, `end`,
  `return`): change 033 deferred dedent for every language.
- Built-in formatters: gopls, typescript-language-server,
  lua-language-server and Intelephense format through LSP; Pyright
  does not, so a user wanting Ruff or Black sets `formatter` (docs
  show it).

## Sources of truth

- Grammar crates (MIT, crates.io, checked 2026-11-15):
  `tree-sitter-go` 0.25.0, `tree-sitter-python` 0.25.0,
  `tree-sitter-lua` 0.5.0 (tree-sitter-grammars), `tree-sitter-php`
  0.25.1 (`LANGUAGE_PHP`, not `LANGUAGE_PHP_ONLY`),
  `tree-sitter-javascript` 0.25.0 (`HIGHLIGHT_QUERY`, `JSX_HIGHLIGHT_QUERY`),
  `tree-sitter-typescript` 0.23.2 (`LANGUAGE_TYPESCRIPT`,
  `LANGUAGE_TSX`; its highlight query covers TypeScript's additions
  only and is meant to follow JavaScript's, as its `tree-sitter.json`
  lists). Each crate's `grammar.js` and `node-types.json` for node names.
- `crates/glyph-syntax/src/grammar.rs` (`Grammar`, `GRAMMARS`, query
  loading), `indent.rs`, `object.rs` (`own_line_comment`),
  `symbol.rs` (`BODIES`, `SCALARS`) and the queries of `rust`, `json`,
  `toml` as the pattern for the new ones.
- `crates/glyph-config/src/default_languages.toml`, `languages.rs`.
- `crates/glyph/src/lsp.rs` (server key, `reconfigure`, `Command::Open`
  with `language`).
- `crates/glyph-config/themes/*.toml` `[syntax]`.
- LSP 3.17 `TextDocumentItem` language identifiers.
- Server docs: gopls, Pyright (`pyright-langserver`),
  lua-language-server, typescript-language-server, Intelephense
  (licence key: `initializationOptions.licenceKey` or `licence.txt` in
  its global storage dir, `~/intelephense/licence.txt` by default;
  checked against the installed server in Phase F).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core | Maintainer's call. Built-in entries are what users override today; a language nobody uses costs only binary size |
| Split | 120 languages, 121 injections, 122 Vue | Maintainer's call. Each lands and is usable alone; Vue needs both injections and two servers per document |
| Grammars | Compiled in, as the three existing | Change 032 deferred `.so` grammars; mixing two loading paths is not this change |
| PHP grammar | `LANGUAGE_PHP` (HTML as `text` nodes) | `.php` files mix HTML; `php_only` would mis-parse them. HTML is plain until 121 injects it |
| TypeScript highlight query | JavaScript's query, then TypeScript's, one compiled query | What the grammar's `tree-sitter.json` declares; TypeScript's alone leaves most tokens plain |
| JSX | `javascript` grammar plus `JSX_HIGHLIGHT_QUERY` for `jsx` and `js` alike | The JavaScript grammar parses JSX in any file; React code in `.js` is common |
| Highlight queries | The crate's, kept only if the precedence test passes; else Glyph's own (MIT) | As 032 did for JSON and TOML; no MPL Helix or Apache nvim queries |
| Python indent | New `@indent.after` capture on a block header's `:` token: a line break after it, with only whitespace or a comment left on that line, indents one level from the header's line | Python has no closing delimiter; the 033 rule needs one. Generic, so YAML-like grammars can reuse it |
| Lua indent | Existing rule with keyword delimiters: `@indent` nodes whose first anonymous child opens (`then`, `do`, `function` parameters) and `end` closes | Lua's blocks end with `end`, an anonymous token; checked per node kind in Phase C, `@indent.after` where the opener is not the first child (`if … then`) |
| Line comments | `Grammar::line_comment()` gives the marker (`//`, `#`, `--`); PHP takes `//` and `#` | `own_line_comment` hard-codes `#` and `//` |
| Server sharing | Server key `(command, args, initialization-options, root)`; a document's language still names its `languageId` | Without it one JS/TS project runs up to four tsserver processes and cross-file features split between them; 122 builds several servers per document on the same key |
| Python server | `pyright-langserver --stdio` | In Arch `extra`, MIT, the most used open server. `basedpyright` and `pylsp` are one user entry away |
| JS/TS server | `typescript-language-server --stdio` | The standard tsserver wrapper (Arch `extra`), needs `typescript` installed; Vue 3's hybrid mode (122) pairs with it |
| PHP server | `intelephense --stdio`, no key in the built-in entry | Maintainer has a licence; the key stays in Intelephense's `licence.txt` on the host, never in Glyph's config or repo |
| Tests with real servers | None in `make ci`; a manual host check per language in Phase F | Servers are installed on the host, not in the dev image; the process tests already cover the client with script servers |
| Version | Next patch, untagged | New backwards-compatible feature before 1.0. A user entry with a new built-in name (`go`, `python` …) still replaces it in place, as documented |

## Files created / modified

Created:

- `crates/glyph-syntax/queries/{go,python,lua,php,javascript,typescript,tsx}/`
  `textobjects.scm`, `indents.scm`, `symbols.scm`, and `highlights.scm`
  where the crate's is replaced. TSX reuses TypeScript's files where
  they apply (included twice, no copy).
- `crates/glyph-syntax/tests/fixtures/<grammar>/` small sample files
  for the query tests.

Modified:

- `Cargo.toml` (`[workspace.dependencies]`, version), `Cargo.lock`,
  `crates/glyph-syntax/Cargo.toml`.
- `crates/glyph-syntax/src/grammar.rs`, `indent.rs`, `object.rs`,
  `symbol.rs` and their tests.
- `crates/glyph-config/src/default_languages.toml`, `languages.rs`
  tests (the defaults parse with the new grammar list).
- `crates/glyph-config/themes/*.toml` (new `[syntax]` keys if Phase B
  finds captures no key prefixes).
- `crates/glyph/src/lsp.rs` (server key, `reconfigure`) and its tests.
- `docs/architecture/syntax.md`, `config.md`, `lsp.md`,
  `workspace.md`, `docs/roadmap.md`, `CHANGELOG.md`.

## Phase A — Grammars

1. Add the six crates; check each grammar's ABI (13–15) and that
   `tree-sitter-language` stays one version (`cargo tree -d`).
2. `Grammar` variants, names, `GRAMMARS`, languages; the existing test
   that loads every grammar and compiles its queries covers them.
3. Measure the release binary size and a clean `make build` time
   before and after; record both in Status and `workspace.md`.

## Phase B — Highlights

1. Wire the crates' queries (TypeScript after JavaScript; JSX query
   with JavaScript and TSX).
2. Per grammar, a test over a fixture asserting the capture of
   keywords, strings, comments, functions, types, properties, numbers
   and (JSX/TSX) tags. A crate query failing it under Glyph's
   precedence is replaced by Glyph's own, the reason noted in
   `syntax.md`.
3. List every capture name the queries use; one that no `[syntax]` key
   of the bundled themes prefixes gets a key (in both Catppuccin
   themes) or is left plain on purpose, recorded in `syntax.md`. A test
   checks the list against the themes.

## Phase C — Text objects and indentation

1. `textobjects.scm` per grammar: functions, methods, closures and
   arrow functions; classes, structs, interfaces, enums, Lua tables
   assigned to names (`type`); parameters and arguments; comments.
2. `Grammar::line_comment()`; `own_line_comment` and the comment join
   use it.
3. `indents.scm` per grammar with the existing `@indent` and
   `@indent.ignore` rules; `@indent.after` in `indent.rs` for Python
   block headers and Lua openers that are not first children.
4. Tests per grammar: each object, inside and around, on a fixture;
   indentation after `{`, `(`, `[`, Python `def …:` / `if …:` / `with`,
   Lua `function`, `then`, `do`, `repeat`; no indent inside strings and
   comments; closing delimiter split as in 033.

## Phase D — Symbols

1. `symbols.scm` per grammar, LSP kinds as the servers give them:
   Go functions, methods, types, struct fields, interfaces, consts,
   vars; Python classes, functions, methods (`def` in a class),
   module-level assignments (`variable`); Lua functions, methods
   (`a:b`), module tables; PHP namespaces, classes, interfaces,
   traits, enums, functions, methods, properties, constants;
   JavaScript and TypeScript classes, functions, methods, arrow
   functions bound to names, interfaces, type aliases, enums.
2. `BODIES` gains the new body kinds (`statement_block`, `class_body`,
   `compound_statement`, Python and Lua `block`, …) so details stop at
   the body.
3. Tests per grammar over the fixtures: names, kinds, nesting, details.

## Phase E — Languages and server sharing

1. The eight built-in entries of the scope table.
2. Server key `(command, args, initialization-options, root)`: the
   start, document routing, crash and restart, `:lsp-restart` and
   `reconfigure` follow it. A server whose languages change settings
   apart is split: documents of the language that moved go to the new
   key's server, the old one keeps the rest or shuts down.
3. Tests: two languages with equal settings in one root start one
   process (script server counting `initialize`), each document opens
   with its own `languageId`; changing one language's args in a reload
   splits them; existing process tests unchanged.

## Phase F — Docs and host check

1. `syntax.md` (grammar table, queries, indent rule, measurements),
   `config.md` (built-in languages, the Ruff `formatter` example),
   `lsp.md` (server key, the servers, licence file), `workspace.md`
   (six crates, why, binary size).
2. A host check, by the maintainer or with them, per language: open a
   sample project, see highlights, outline, diagnostics, hover,
   completion, go to definition, rename, format. Packages on Arch:
   `gopls`, `pyright`, `lua-language-server`,
   `typescript-language-server` and `typescript`, Intelephense from
   npm (`npm i -g intelephense`) with its `licence.txt`. Results go
   into Status.
3. `make ci`, roadmap row, changelog, version.

## Tests

- Unit tests per grammar in `glyph-syntax`: queries compile, captures
  on fixtures, text objects, indentation, symbols, comment joining.
- A theme coverage test of capture names.
- `glyph-config`: the defaults parse with every new grammar and
  language; file types map as in the scope table (`a.d.ts`, `a.tsx`,
  `a.mjs`, `a.pyi`).
- `glyph` process tests with script servers for server sharing and
  splitting.
- Every existing test unchanged; `make ci` green.

## Definition of done

- The eight languages highlight, indent, give text objects and an
  outline without a server, and start their server when it is on
  `PATH`; a missing one shows `<command> not found` as today.
- JS, JSX, TS and TSX files of one root share one server process.
- Docs updated as listed; no app message names a doc.
- `[workspace.package] version` one patch up; `CHANGELOG.md` gets
  `## [x.y.z] - <date> (untagged)` with an Added entry for the
  languages and a Changed entry for shared servers.
- Roadmap row `done`, Status filled with measurements and host check.
- `make ci` passes; incremental cache cleared.

## Open risks to watch during implementation

- Binary size and build time: PHP and TypeScript/TSX parsers are
  several MB of C each. Measured in Phase A; if the binary grows past
  what the maintainer accepts, stop and ask (runtime `.so` loading is
  the alternative, a change of its own).
- ABI or `tree-sitter-language` version mismatch in one crate: stop
  and ask before pinning an older crate or vendoring a grammar.
- Upstream highlight queries written for "first pattern wins" may
  color wrongly under Glyph's precedence; Phase B's tests decide.
- Python `@indent.after` on a header continued over several lines
  (`def f(\n a,\n):`) must indent from the header's first line.
- `typescript-language-server` needs `typescript` reachable; without
  it the server fails to start with its own message, shown as `<command>
  failed to start: …`.
- Intelephense asks `workspace/configuration` for `intelephense`;
  Glyph answers `null`, which should mean defaults. Checked in Phase F.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Highlight, text object, indent and symbol queries per grammar | Also `blocks.scm` per grammar and `@key` / `@value` captures | Changes 132 and 128 landed after this plan and assign both to it; maintainer approved |
| A crate query failing the precedence test is replaced by Glyph's own | Go, Python, Lua replaced; PHP, JavaScript, TypeScript and TSX keep the crate's with a Glyph part joined after it | Those crates' queries are good apart from declaration names, parameters and TypeScript's `^[A-Z]` types; a later part wins, so a short part fixes them and keeps upstream's coverage |
| `queries/tsx/` with TypeScript's files included twice | Every query is a list of parts; `queries/ecma/` holds the patterns JavaScript, TypeScript and TSX share, `queries/jsx/` the JSX ones; TSX takes TypeScript's lists plus the JSX parts | The TypeScript grammar has no JSX nodes and JavaScript's has no TypeScript ones, so one file cannot serve all three |
| New theme keys in both Catppuccin themes | `module` and `tag` in `catppuccin-mocha`, the only bundled theme; `variable` and `embedded` plain on purpose | There is one bundled theme |
| Symbol details for new body kinds | Also: two patterns giving one definition, the later wins (before: the first match kept); Python `def` in a class body is a `method` (code, as Rust's `self` check); a trailing `:` dropped from details | Kinds such as `constant` for upper-case names and `constructor` for `__construct` need a special pattern after a general one; Python details would end in the header's `:` |
| Inside of a bracketed node | Keywords may come before the opening bracket | Go's `interface {` would otherwise select the whole type |
| Built-in entries as in the scope table | `python` and `lua` also set `auto-pairs` without the backticks | Neither language uses them; the default pairs would close every typed backtick |
| — | `block.rs` test helper queries an empty range as one byte | The new fixtures hit an empty range inside a block, where the walk (rightly) returns the enclosing blocks and the reference query returned none |
| Reconfigure: a server whose languages change settings apart is split | Implemented by moving documents: each goes to the server of its language's new settings, a server left without documents stops | Covers split, join and removal with one rule; restart messages name only servers started for moved documents |
| A host check per language in Phase F | Not done | No language server of this change is installed on the development host; the maintainer runs it (see Status) |

## Status

Done in 0.7.11 (untagged).

- Measurements (Phase A.3, dev container, Xeon E5-2630 v4): release
  binary 25 773 760 bytes before, 31 046 640 after (+5.3 MB, +20 %);
  clean `make build` 101 s before, 98 s after (noise: the grammars'
  C compiles in parallel).
- `cargo tree -d`: one `tree-sitter-language` (0.1.9); no new
  duplicate versions.
- Highlights: Go, Python and Lua crate queries failed the precedence
  test (function names `variable`, method calls `property`, Lua's
  capture names unknown to themes) and were replaced; PHP, JavaScript,
  TypeScript and TSX keep the crate's with a Glyph part (Deviations).
- Host check (Phase F.2): not run. None of `gopls`,
  `pyright-langserver`, `lua-language-server`,
  `typescript-language-server`, `intelephense` is installed on the
  development host. To do by the maintainer: install them (Arch
  `gopls pyright lua-language-server typescript-language-server
  typescript`, `npm i -g intelephense` with `licence.txt`), open a
  sample project per language and check highlights, outline,
  diagnostics, hover, completion, go to definition, rename and format;
  for PHP also that Intelephense works with Glyph's `null` answer to
  `workspace/configuration`.

| Deferred | Why | Where it would go |
|---|---|---|
| Injections (HTML in PHP, JSDoc, regex, CSS/SQL in strings) | Needs the injection layer | Change 121 |
| Vue 2.6, Vue 2.7, Vue 3; several servers per document; Volar hybrid mode | Needs 121 and multi-server documents | Change 122 |
| Markdown | Maintainer's call: own change | Next free number |
| Shebang and modeline detection | Change 032's deferral | That deferral |
| Locals queries | No `locals.scm` support | Change 032's deferral (highlight styles) |
| Dedent on typed keywords (`else`, `end`, `elif`) | Change 033's deferral | That deferral |
