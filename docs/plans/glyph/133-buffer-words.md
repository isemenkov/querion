# Change 133 Implementation Plan — Buffer-word completion

The completion menu also offers words from the open documents, so
completion works in files without a language server (Markdown, config,
logs, plain text, languages Glyph has no server for). It also offers
words a server leaves out (strings, comments). Words come after the
server's items. They are on by default and turned off with
`word-completion = false`. The menu gets sources, so the
path completion of change [135](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/135-path-completion.md) and the snippet
choices of change [134](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/134-snippet-tabstops.md) can feed it too.
Roadmap row: [docs/roadmap.md](../../roadmap.md#change-requests).
Builds on the completion of change
[050](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/050-lsp-popups.md)
([editing-model.md](../../architecture/editing-model.md#popups),
[lsp.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/lsp.md)) and the worker model of
[concurrency.md](../../architecture/concurrency.md).

## Scope recap

In scope:

- **Sources** (`glyph-editor`): `CompletionItem` gets a `source`
  (`Server`, `Words`). The menu holds the items of every source. It is
  ranked by group first (server, then words), then by score, sort text
  and order inside a group, as today. A word whose text equals a server
  item's label (or its insert text) is dropped. An empty server answer
  no longer closes the menu while words match.
- **Word index**: a document's words are its runs of word chars
  (`motion::class_of`, the same class `w` and the completion word use),
  at least 3 chars long, without leading digits. Each document keeps
  its own word set with the version it was built for.
  - The index is built on a worker (`Request::IndexWords { document,
    version, text }` with a rope clone, answered at
    `Editor::words_result`). An answer for an older version than the
    one held is dropped.
  - Asked when a document is opened, and 1 s after the last edit of a
    document (its own deadline in `Editor::deadline`/`tick`, not per
    key).
  - At most `WORD_CAP` (50 000) distinct words per document. Documents
    over 8 MiB are not indexed, so no large rope is walked on every
    idle.
- **Fresh words**: at menu open, the focused document's visible lines
  (bounded by the pane's rows) are scanned on the UI thread and merged
  with its index, so a word typed a moment ago is offered before the
  idle reindex.
- **Which words**: the words of every open document of the project,
  the focused one first. Linked windows (change
  [115](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/115-linked-windows.md)) share documents, so they share words.
  The word under the cursor is left out while it is the only occurrence
  (the one being typed).
- **Trigger**: with a server, words join each menu the server's answer
  opens, and `C-x` opens them. Without a server, the same rules as for
  a server apply: `auto-completion` with `completion-trigger-len` and
  `completion-delay`, or `C-x` at once. A menu of words only is ranked
  on the UI thread at once, with no request. Today `popups_typed`
  returns early for a document without a server; that gate moves to
  the server branch.
- **Ranking cost**: at menu open the word candidates are scored once
  against the query with `nucleo-matcher`, and the best 200 become
  items. Typing more filters those 200. A shorter query (backspace)
  scores again, since it can match more.
- **Look**: word rows show the text kind (`tx`, or the codicon of
  change [075](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/075-nerd-font-icons.md)). A word from another document
  shows that document's file name as its detail. No documentation, no
  resolve.
- **Accept**: replaces the word before the cursor, at the other cursors
  as server items do (`accept_edits`), with no additional edits.
- **Config**: `word-completion` (bool, default `true`) in
  `config.toml`, applied on reload (change 117). With `false`, nothing
  is indexed and the menu is the server's alone, as today.
- **Command doc**: `completion` becomes "Show completions at the
  cursor: the language server's, then words from open documents.
  Insert mode only."
- **Docs**: `editing-model.md` (popups), `config.md`, `lsp.md` (menu
  sources), `concurrency.md` (index job), `docs/keymap.md` (`C-x`
  description), `CHANGELOG.md`.

Out of scope:

- Words from files that are not open, from the project tree, or from
  tags files.
- Learning from accepted items (recently used first), and a locality
  bonus for words near the cursor.
- Per-language word-char sets (for example `-` in CSS or Lisp). The
  editor's one word class is used.
- Path completion (change 135), snippet choices (change 134).

## Sources of truth

- `crates/glyph-editor/src/completion.rs` (`CompletionItem`, `rank`,
  `sort_order`, `word_start`, `accept_edits`), `popup.rs` (`Menu`,
  `ask_completion`, `completion_result_here`, `refilter_menu`,
  `popups_typed`, `popups_edited`, `popups_land`), `request.rs`,
  `route.rs`, `editor.rs` (`deadline`, `tick`), `motion.rs`
  (`class_of`).
- `crates/glyph/src/app.rs`, `workers.rs` (jobs).
- `crates/glyph-config` (editor keys, reload).
- Prior art: Helix `editor.word-completion` (open buffers, after the
  server's items), nvim-cmp `cmp-buffer` (`keyword_length` 3, index
  built off the typing path), VS Code `editor.wordBasedSuggestions`
  (all open documents).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment | No, core | Maintainer's answer |
| Default | On (`word-completion = true`) | Without it, files without a server get no completion at all; Helix and VS Code ship it on |
| Words from | All open documents of the project, focused first | Same as VS Code's `allDocuments` and cmp's common setup; open documents are what the user is working on |
| Order against server items | Server group first, then words | A server's items know the code's types and scope; words fill gaps. Same as Helix. Mixing by score puts fuzzy word matches over exact members |
| Duplicates | A word equal to a server item's text is dropped | Two rows inserting the same text are noise |
| Min length | 3 chars, fixed | Shorter words (`if`, `a`) are cheaper to type than to pick; cmp's default. No key until someone asks |
| Word class | `class_of` | The same rule as `w` and the completion word; no per-language table exists yet |
| Index on a worker, on open and 1 s idle, plus visible lines live | Not a full scan per key | Walking a large rope per key would break the 1 ms typing budget; the visible-line scan offers words just typed, which users expect at once |
| Caps | 50 000 words, documents up to 8 MiB | Bounds memory and ranking time on huge logs |
| Ranking | Score once at open, keep the best 200 | Keeps each key's refilter as cheap as a server menu's |
| Config key | `word-completion` | Matches Helix's name; one switch is enough for now |
| Version bump | Next patch, untagged | New feature, backwards compatible: the server's items keep their place and order, and `word-completion = false` restores the old menu |

## Files created / modified

Created:

- `crates/glyph-editor/src/words.rs` (word scan, index, candidate
  scoring)
- `docs/plans/changes/133-buffer-words.md` (this file)

Modified:

- `crates/glyph-editor/src/completion.rs`, `popup.rs`, `request.rs`,
  `route.rs`, `editor.rs`, `document.rs`, `lib.rs`
- `crates/glyph-config` (key, reload)
- `crates/glyph/src/app.rs` (index job)
- `crates/glyph-ui/src/popup.rs` (detail for words of other documents,
  if the shared row drawing needs it)
- `crates/glyph-bench` (index build, word ranking)
- `Cargo.toml` (version), `Cargo.lock`
- `docs/architecture/editing-model.md`, `config.md`, `lsp.md`,
  `concurrency.md`, `docs/keymap.md`, `docs/roadmap.md`,
  `CHANGELOG.md`

## Phase A — Sources in the menu

1. `Source` on `CompletionItem`. `rank` orders by group first. The
   menu keeps server items and word items side by side. An empty or
   failed server answer keeps the word items.
2. Dedup words against server items. Existing behaviour stays the same
   when no word items exist (the current tests pass unchanged).

## Phase B — Word index

1. `words::scan(rope) -> WordSet` with unit and property tests: every
   word is a maximal run of word chars of at least 3 chars, none is
   missed, and the cap holds.
2. `Request::IndexWords`, the worker job in `app.rs`,
   `Editor::words_result` (drops stale versions), the open trigger and
   the 1 s idle deadline.

## Phase C — Trigger, config, docs

1. Words in menus opened by a server answer or `C-x`. Words-only menus
   for documents without a server, through the auto trigger.
   Candidate scoring at open, with the top 200 kept.
2. The `word-completion` key, reload, command doc, and docs.

## Tests

- `glyph-editor`:
  - the scan: Unicode words, digits, `_`, the length floor, the cap;
  - ranking: the server group first, dedup, a words-only menu, an
    empty server answer with words, the word being typed left out;
  - the triggers: no server with auto on and off, `C-x`, the delay;
  - a stale index answer dropped;
  - a word from another document shows its file name;
  - accept at several cursors;
  - `word-completion = false` matches the change-050 behaviour.
- `glyph-config`: the key parses and reload applies it.
- `glyph` (integration): opening a document indexes it, and an edit
  then a 1 s idle reindexes.
- `glyph-bench`: indexing a 100 000-line source file, and ranking
  50 000 words for a two-char query (expected under 2 ms; recorded in
  Status).

## Definition of done

- In a plain-text file without a server, typing two word chars and
  waiting shows words from the open documents. `tab` inserts one.
- With rust-analyzer, the server's items come first, then words not
  among them.
- `make ci` passes.
- `Cargo.toml` version one patch up, a `CHANGELOG.md` entry under
  Added, roadmap row `done`, and the editing-model, config, lsp,
  concurrency and keymap docs updated.

## Open risks to watch during implementation

- Words typed since the last index outside the visible lines are
  missing until the 1 s idle; the visible-line scan must stay under
  0.2 ms on a full 4K pane (bench it).
- Memory: 50 000 words in each of many open documents. If
  measurements show too much, intern the words project-wide.
- Group-first order hides a good word under many weak server matches.
  Watch it in daily use; a score bonus for exact prefix matches is the
  fallback.
- `popups_land` and incomplete re-asks must keep word items while the
  server part is replaced.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `glyph-editor` default on | `CompletionSettings::default()` has `words: false`; the binary sets it from `word-completion`, whose default is `true` | An editor without a config (tests, embedding) asks for no index; the change-050 tests and every test checking exact request lists pass unchanged |
| Index job in `app.rs` | The queue and job in a new `crates/glyph/src/words.rs` (`Indexes`, `WordsJob`); `app.rs` dispatches | At most one index runs, the newest per document waiting, so a session restoring many documents does not start a thread each; same shape as `find.rs` and `parse.rs` |
| `route.rs` modified | Not touched; `Editor::words_result` answers directly | Documents are editor-wide, so the answer needs no window routing |
| `glyph-ui/src/popup.rs` if needed | Not touched | Rows already show the kind tag or codicon and the detail |
| Inside the word group: score, sort text, order | Score, then the order the words were picked in (score, then focused view's lines, focused document, others by last shown) | Alphabetical order would drop the focused-first rule among equal scores |
| Words scored with `nucleo-matcher` | The 200 are picked by its greedy score after a char-mask and ASCII subsequence check (both exact: they only drop words that cannot match); the menu ranks them by its full score | The full score measured 3.7 ms for 50 000 words with a common two-char query; now 0.1–1.8 ms |
| Word set | Distinct words in one buffer with their counts and char masks; `words_result` hands back the replaced set, freed off the UI thread | Separate allocations made a pass over 50 000 words cost 40 ns each in cache misses; counts decide the word-under-cursor rule |
| Dedup against label or insert text | Against the label and the text the item inserts (`new_text`: its edit's text, else insert text, else label) | A server item with a text edit inserts that text, so a word equal to it is the same row |
| Word under the cursor left out while the only occurrence | Left out while it occurs less than twice both in the visible lines and in the document's index, and in no other document | The index may be up to 1 s old; it then counts the typed word, or misses a fresh second one, for at most that second |
| `glyph` integration test | A unit test in `crates/glyph/src/words.rs` drives the editor and the job together (open indexes, an edit then the 1 s tick reindexes), and `app.rs` tests `word-completion` reaching the editor | The binary has no harness running the app without a display |
| — | `#[allow(clippy::too_many_lines)]` on `run`, `App::requests` and `App::job` | Each was at the 100-line limit; they are dispatch tables |

## Status

Done in 0.11.11 (untagged). `make ci` passes.

Measured (`glyph-bench`, `popups`, this machine): 50 000 words for a
two-char query 0.12 ms (no match), 0.96 ms (`ix`), 1.79 ms (`re`,
a third of the words matching); a 100 000-line file indexed in 25 ms
on a worker; the visible lines of a 160-row pane 0.12 ms with source
lines, 0.33 ms with every row 400 chars full (over the 0.2 ms aimed
at, only for a pane packed edge to edge). Memory: about 32 bytes plus
the word's text per distinct word, so 1.6–2 MB for a document at the
50 000 cap.

| Deferred | Why | Where it would go |
|---|---|---|
| Words from unopened project files | Needs a project-wide index | A change when asked |
| Recently used and locality ranking | Not asked | A change when asked |
| Per-language word chars | No language word-char table exists | With a language setting for it |
| Configurable min length | One fixed value until asked | A key in `config.toml` |
