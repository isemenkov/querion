# Querion — Implementation plan

Ordered steps from the scaffold (0.1.0) to the feature tiers in
[architecture/scope.md](architecture/scope.md), grouped by the phases of
the [roadmap](roadmap.md). Each step becomes one change request with its
own plan in `docs/plans/changes/` per [process.md](process.md); this
file only orders them. Step ids (`S01`, `K1`) are not change numbers:
the number is taken when the step's plan is written.

Research proposals named below are inputs, not decisions. Each one is
decided in the plan of the step that needs it.

## Every step

1. Write the change plan, add its roadmap row, get approval.
2. Implement in small phases; tests in the same change.
3. `make ci` in the dev container (check `df -h /` first).
4. Diff mutation run when the step adds a module to a pure crate
   (after approval).
5. Version bump, `CHANGELOG.md` section, architecture file updates,
   plan status and roadmap row.
6. Clear the incremental cache.

Spikes (`K…`) answer a question with throwaway or minimal code and a
measurement; their result lands in the architecture file they inform.

## Phase 0 — Decisions before code

| Step | What | Decides | Done when |
|---|---|---|---|
| S01 | Crate layout for editor state | Where `Editor`, `Document`, `View`, modes, registry and commands live; research option B adds a pure `querion-editor` crate between core and UI | `workspace.md` crate table and dependency graph updated; empty crate added if chosen; `make ci` passes |
| S02 | Logging and XDG paths | `log` facade vs `tracing`; file logger in the binary under `$XDG_STATE_HOME/querion/`; XDG paths from std | Binary starts, writes a log line, rotates by size; unit tests for path resolution |

## Phase 1 — Smallest useful editor

Goal: open a file in a window, move, insert, delete, undo/redo, save.

### Text core

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S03 | Rope and positions | `querion-core`; `ropey` (1.x vs 2.x decided here, `regex-cursor` needs 1.x), `unicode-segmentation`, `proptest` | char ↔ line/column ↔ byte ↔ UTF-16 conversions in one module; grapheme boundary helpers over `RopeSlice`; round-trip property tests |
| S04 | Selections and transactions | `querion-core` | `Selection` is a non-empty list of ranges with a primary from the start; `ChangeSet` (retain/delete/insert), apply, compose, invert, map positions; property tests: apply then invert, compose equals sequence, `String` reference model |
| S05 | Undo tree | `querion-core` | Branching history, undo applies the inverse, redo re-applies; insert grouping until mode change, cursor move or pause; unit tests for branching |
| K1 | Large-file benchmark | `divan` | Open 1 MB / 100 MB / 1 GB and one 1 GB line, edit, memory; size limit for whole-file features set from the numbers |

### Editor state and commands

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S06 | Editor, documents, views, modes | Crate from S01 | `Editor` holds documents and views; normal and insert modes; command registry by name; `Context` per invocation; I/O effects returned as requests |
| S07 | Phase 1 commands | Same | Grapheme-safe `h j k l`, line start/end, `i a o`, `Esc`, delete, backspace, newline, undo, redo, typed text; cursor model of the modes; tests as text + selections + command → text + selections, no window; no key bindings yet (S08) |
| S08 | Config and keymap loading | `querion-config`; `serde`, `toml` | `config.toml` and `keymap.toml` parsed, defaults built in (the default keymap binds the S07 command names, checked against the registry), user files under `$XDG_CONFIG_HOME/querion/` override; unknown keys and unknown command names reported with file and line; bad file keeps last good config |

### Window, rendering, input

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| K2 | Window and frame pacing spike | `winit` (Wayland only), `wgpu` | Clear-color window on Locus; redraw on demand with `pre_present_notify`; present mode chosen (Mailbox / Fifo); no blocking or wakeups on a hidden workspace; latency targets written into `render.md` |
| K3 | Text shaping spike | `cosmic-text` | Shape visible lines from a rope (research option B) vs one `Buffer` per document; own atlas vs `glyphon`; `fontdb` alone vs fontconfig; tabs, ligature and ZWJ cluster mapping; 200 lines at 4K timed on GPU and lavapipe |
| S09 | Renderer | `querion-render` | Quad pipeline and glyph atlas (or the K3 choice); fractional scale; draw commands batched; offscreen render on lavapipe compared to stored PNGs |
| S10 | Compositor, editor pane, status bar | `querion-ui`; `insta` | Layer stack, component trait, `EditorPane` with cursor and selection, minimal `StatusBar` (mode, file, position, line ending); draw-command snapshots |
| S11 | Keyboard input | `querion` binary, `querion-ui` | `KeyEvent` → key sequence; bindings name logical keys; non-Latin layout fallback decided (xkb group 0 or fixed physical table); insert mode uses `text`; no Super bindings by default |
| S12 | Event loop and workers | `querion`; `smol`, channel crate (`async-channel` vs `crossbeam-channel` decided here) | UI thread owns state; worker pool; results wake the loop via `EventLoopProxy`; results carry document version, stale ones dropped |

### Files and safety

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S13 | Open and save | `querion`, editor crate | Open from CLI argument on a worker; UTF-8, BOM kept, invalid UTF-8 and binary read-only; LF/CRLF kept; atomic save (temp, fsync, permissions, rename, dir fsync), symlink and hard-link cases; changed-on-disk check before save and on focus |
| S14 | Minibuffer and `:` commands | `querion-ui`, editor crate | `:open`, `:write`, `:quit`, `:quit!`; unsaved-changes prompt on quit |
| S15 | Clipboard and primary selection | `querion`; data-control client (research option D) vs `wl-clipboard-rs` vs `smithay-clipboard` with an `unsafe` exception, decided here (D, change 023); `x` and `%` added so normal mode has selections to copy | Yank and paste across apps on Locus; paste read on a worker; UTF-8 MIME types offered and accepted |
| S16 | Crash recovery | `querion` | Panic hook writes modified buffers to `$XDG_STATE_HOME/querion/recovery/`; periodic recovery files after idle; restore or discard on start |

**Phase 1 exit:** full mutation run of pure crates; review
[risks.md](architecture/risks.md); tag if the maintainer asks.

## Phase 2 — Programming support

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| K4 | Damage tracking and `wgpu` churn spike | `querion-render` | Full redraw vs damage measured on a typing benchmark; decision written in `render.md` |
| S17 | Multiple selections and select mode | Editor crate | Add/remove/rotate/copy selections, split on line breaks, select mode where motions extend; property test that every selection lies on a grapheme boundary. Regex selection moved to S19 (change 027) |
| S18 | Motions | Editor crate | Word, WORD, find/till char, paragraph, goto line, file start/end, matching bracket; vertical motion keeps a column |
| S19 | Search and replace | Editor crate; `regex-cursor` (or `regex-automata`) | Search forward/backward, next/previous, find-all on a worker over a rope clone, replace in selections as one transaction, hits shown in the pane; regex selections `s`, `S`, `K`, `A-K` (from S17, change 027) |
| S20 | Tree-sitter highlighting | `querion-syntax`; `tree-sitter`, a few grammar crates | Parser per language from `languages.toml`; transactions → `InputEdit`, incremental re-parse, large parses on a worker; grammar-crate `highlights.scm`; themes in `themes/<name>.toml`; MPL-2.0 queries allowed or not, decided here |
| S21 | Syntax text objects | `querion-syntax`, editor crate | Expand/shrink selection, function/class/argument objects, indent on newline; tests on a real small grammar |
| S22 | LSP foundation | `querion-lsp`; `lsp-types`, `serde_json`, `async-process` | Sans-io framing and request matching; spawn per `languages.toml`, process group killed on exit, restart with backoff; `didOpen`/`didChange`/`didSave`/`didClose`; UTF-8 offered first, UTF-16 fallback; diagnostics in pane and gutter; scripted fake-server tests, framing split at every byte |
| S23 | Fuzzy picker | `querion-ui`, `querion`; `nucleo-matcher` (needs MPL-2.0) or own matcher, `ignore` | File picker honoring `.gitignore`, buffer picker; matching on a worker with query generation; stale results dropped |
| S24 | Command palette | `querion-ui` | Lists registry commands with current bindings. Space menu (keybinding help) skipped by the maintainer, 2026-11-05 |
| S25 | Splits | Editor crate, `querion-ui` | Layout tree of panes; one document in several views; split, close, focus commands |

**Phase 2 exit:** full mutation run; risk review.

## Phase 3 — Polish

| Step | What |
|---|---|
| S26 | Auto-pairs |
| S27 | Surround (add, change, delete) |
| S28 | Marks and jump list |
| S29 | Sessions (`$XDG_STATE_HOME/querion/`) |
| S30 | Full status bar, gutter signs, scrollbar, tab bar |
| S31 | Mouse: click, drag-select, scroll, hit testing; scrollbar click and drag, tab clicks |
| S32 | LSP popups: hover, completion, signature help, diagnostics |
| S33 | LSP navigation: go-to-definition, references, formatting, code actions, rename |
| S34 | Config and theme reload |
| K5 | Accessibility spike (AccessKit) |
| S35 | Profiling (revisit `tracing`) and latency regression benchmarks: change [029](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/029-profiling.md), taken ahead of phase 3 |

## Phase 4 — Optional

DAP, snippets, pipe selections through shell commands (worker with
timeout, one transaction, dropped if the document moved), file tree
panel, embedded terminal. Each gets a step when picked.

## Phase 5 — Git

Replaces the phase 5 "VCS basics" of change 009 (superseded); planned
by change [055](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/055-phase-5-git.md).

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S36 | Git backend and base text | New pure `querion-git` (args and parsing), `querion` (processes) | Change [056](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/056-git-backend.md): repository of an opened file, HEAD and index text of it read on a worker, refreshed on open, save, focus and changes in the git dir (inotify through `rustix`); no repository, untracked, binary or too large gives no base and no error; `git` missing gives one message |
| S37 | Line diff and hunk model | Pure code (place decided here), `imara-diff` | Change [060](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/060-diff-hunks.md): Hunks of a base vs the current text on a worker over a rope clone, debounced after edits, stale results dropped; property test: applying the hunks to the base gives the current text |
| S38 | Diff signs in the gutter | `querion-ui` | Change [061](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/061-diff-signs.md): Added / changed / deleted markers in the gutter beside diagnostic and mark signs, staged and unstaged told apart (decided here); scrollbar ticks; theme keys; scene snapshots |
| S39 | Hunk commands | Editor crate | Change [062](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/062-hunk-commands.md): Next / previous / first / last hunk, select hunk, revert hunk(s) under the selections as one undoable transaction; `exp_git_diff_` names, no default bindings while experimental; tests as text + selections + command → text + selections |
| S40 | Copy location reference | Editor crate, `querion` | Change [063](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/063-copy-location.md): `path:line` or `path:start-end` of each selection, path relative to the repository root (or the working directory outside one), to the clipboard |
| S41 | Inline changes | Editor crate, `querion-ui` | Changes [064](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/064-virtual-rows.md) (virtual rows, generic) and [065](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/065-inline-changes.md) (the diff on them): Virtual rows (drawn, not in the rope; cursor and hit testing skip them) carry a hunk's deleted lines above it, highlighted by the document's language; changed words marked in deleted and added lines; `exp_git_diff_toggle` shows or hides them per view; scrolling, the scrollbar and line numbers count the rows right; scene snapshots |
| S42 | Stage and unstage hunk | `querion-git`, `querion` | Change [066](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/066-stage-hunks.md): Hunk(s) under the selections staged or unstaged by writing the new index blob (`hash-object`, `update-index --cacheinfo`) after checking the index did not change; the shown text is staged, saved or not; base refreshed after; failures shown as a message |
| S43 | Shape pipeline | `querion-render` | Change [057](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/057-shape-pipeline.md): anti-aliased segments, curves, circles, rounded boxes from signed distance fields; PNG references; bench |
| S44 | Commit graph layout | `querion-git` | Change [058](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/058-commit-graph-layout.md): `git log` parsing, lanes, forks, merges, HEAD chain in lane 0, colors, cut lines, lane cap; property tests on random histories |
| S45 | Git log view | `querion-editor`, `querion-ui`, `querion` | Change [059](plans/glyph/059-git-log-view.md): log tab with the drawn graph, branch picker (jump, filter), details popup on command, copy hash; read-only |
| S46 | Git status picker | `querion-git`, `querion-editor`, `querion` | Change [067](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/067-git-status-picker.md): changed files with staged / unstaged marks, untracked included; open; stage / unstage a file or everything |
| S47 | Commit and amend | `querion-git`, `querion` | Change [068](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/068-git-commit.md): message document in `COMMIT_EDITMSG`, saving it commits; hooks and signing through `git` |
| S48 | Push, pull, fetch | `querion-git`, `querion` | Change [069](plans/glyph/069-git-sync.md): background jobs with progress, pull fast-forward only, credential prompts in the minibuffer through askpass |
| S49 | Switch and create branches | `querion-git`, `querion-editor`, `querion` | Change [070](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/070-git-branches.md): switch by the refs picker, create with a name prompt, branch in the status line |
| S50 | Conflict resolution | `querion-editor`, `querion-ui`, `querion` | Change [071](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/071-git-conflicts.md): conflict blocks inline, take ours / theirs / both / base, staged on save without markers, merge / rebase state in the status line, continue and abort |

Depends on: S12 (workers), S13 (open, save, focus check), S15
(clipboard), S20 (themes), S30 (gutter signs, scrollbar ticks), K1
(size limit).

Open items (no step ids yet, discussed next):

- Review of all changes: one view over every changed file's hunks
  (Zed's project diff), also for a commit from the log.
- Panels: settled by change [080](plans/glyph/080-panels.md) (left, right and
  bottom docks); the status list and the log can become panels in
  their own changes on it.
- File explorer: landed in change
  [073](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/073-file-explorer.md); git marks in it are a
  later change.
- Not in the minimum flow: discard of whole files, merge and rebase
  commands, stash, force push, pull with merge or rebase, branch
  delete and rename.

Steps S36–S39, S41 and S42 are the experiment `git_diff` (off by
default); S44 and S45 are the experiment `git_log`; S46–S50 the
experiment `git`; S40 and S43 are
not experiments. Promoting either is its own change.

**Phase 5 exit:** full mutation run; risk review.

## Phase 6 — Databases

Planned by change [078](plans/glyph/078-phase-6-databases.md): the
decisions of the phase and the default keys of every step are there. The
UI lives in the editor, the drivers in a helper process `querion-db`.

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S51 | Database helper and protocol, SQLite | New pure `querion-db-protocol`, new binary `querion-db`, `querion` (process, restart), `rusqlite` | Change [180](plans/glyph/180-database-helper.md): Querion starts `querion-db` on demand, opens a SQLite file read-only, runs a statement, pages rows, cancels; a helper crash gives one message and a restart, no editor state lost |
| S52 | Credentials | Helper, `querion-editor`, `secret-service` | Change [181](plans/glyph/181-database-credentials.md): Passwords from `~/.pgpass`, `~/.my.cnf`, the keyring when turned on, else asked as secrets; config holds none; databases only |
| S53a | Connections, PostgreSQL | New pure `querion-sql`, `querion-config` (`databases.toml`), helper, `tokio`, `tokio-postgres`, rustls | Change [182](plans/glyph/182-database-postgres.md): Named connections, TLS, `read-only` enforced by the server, state in the status bar; tests against PostgreSQL in the dev container |
| S53b | MySQL and MariaDB | Helper, `mysql_async` | Change [183](plans/glyph/183-database-mysql.md): The same for MySQL and MariaDB; MariaDB in `make ci`, MySQL in `make test-mysql` |
| S53c | Project connections | `querion-config`, `querion-editor`, helper | Change [196](plans/glyph/196-project-connections.md): Connections bound to projects and offered there first; added, edited, tested and removed in a form, filled from a URL or `.env`; passwords kept in the keyring on a yes |
| S54 | Result grid | `querion-editor`, `querion-ui` | Change [184](plans/glyph/184-result-grid.md): A generated document as a table: header kept in place, `NULL` apart, column widths, pages as it scrolls, cell and row selection, copy as TSV / CSV |
| S55a | SQL language | `querion-syntax` (`tree-sitter-sequel`) | Change [185](plans/glyph/185-sql-language.md): `.sql` files highlighted, indented, outlined; size and build-time gate kept |
| S55b | SQL console | `querion-sql`, `querion-editor`, helper, `querion` | Change [186](plans/glyph/186-sql-console.md): A SQL document bound to a connection; statement under the cursor or selection, results as grids, errors at their place, cancel, manual commit, questions before dangerous statements |
| S56 | Schema tree | Helper (introspection), `querion-editor`, `querion-ui` | Change [187](plans/glyph/187-schema-tree.md): A dock panel of connections, schemas, tables, views, columns, indexes, keys, loaded lazily; rows in a grid; definitions; refresh |
| S57 | SSH tunnel | `querion`, `querion-remote`, helper | Change [188](plans/glyph/188-database-ssh-tunnel.md): A connection with `ssh` opens a Unix-socket forward, prompts through askpass, reconnects after a drop, closes with the connection; no password in clear past the ssh host |
| S58 | Schema-aware completion | `querion-sql`, `querion-editor`, helper | Change [189](plans/glyph/189-schema-completion.md): Tables, columns, functions and keywords in bound SQL documents from the schema cache; aliases resolved |
| S59 | Editing cells | `querion-editor`, `querion-ui`, helper | Change [190](plans/changes/003-grid-editing.md): Edit, add, delete rows; changes held, reviewed, applied in one transaction on submit; refused when read-only or without a key |
| S60 | Export | Helper, `querion` | Change [191](plans/glyph/191-database-export.md): A result or table to CSV, TSV, JSON or SQL, streamed page by page to a file |
| S61 | Docker | `querion`, `querion-config`, helper | Change [195](plans/glyph/195-database-docker.md): A container or compose service as a connection, published or not, here or through `ssh`; a picker of running ones; after S57, independent of S58–S60 |

Depends on: S12 (workers), S20 (Tree-sitter, themes), S22 (child
process over stdio, as LSP), S23 (pickers), S25 (splits), S32
(completion popup), changes [059](plans/glyph/059-git-log-view.md)
(generated document), [080](plans/glyph/080-panels.md) (panels) and
[076](plans/glyph/076-ssh-remote.md) (OpenSSH, askpass).

Every step is core: commands `database_<action>`, always registered,
and no `querion-db` process before the first one is used. Until S55b every
engine is read-only.

Open items (no step ids yet):

- `querion --db [connection]`: starting Querion straight in the schema
  tree, from the start screen of change
  [054](plans/glyph/054-dashboard-core.md).
- Running SQL found in string literals of other languages (PHP, Rust).
- More engines: MSSQL (`tiberius`), Oracle, ClickHouse, Redis.
- Query history per connection.

**Phase 6 exit:** full mutation run when the maintainer asks for it;
risk review; daily use shows that queries and edits against PostgreSQL,
MySQL and SQLite, local, over SSH and in Docker, give the same results
as the engines' own clients, scrolling a large result stays smooth, no
commit happens without the user asking, and a helper crash never loses
editor state.

## Blocked outside Querion

| Item | Waits for |
|---|---|
| IME | Delivered in Locus 0.5.27 (change 037, `text-input-v3` behind `input.input_method`); `winit` IME events stay wired from S11 |
| Conformant FIFO present | Delivered in Locus 0.5.28 (change 038, `fifo-v1`, `commit-timing-v1`); K2 measures Fifo on it |

## Gaps in current docs this plan assumes

- Search and replace is a Must in `scope.md` but no roadmap phase lists
  it; placed in phase 2 (S19).
- Logging, file safety and crash recovery (S02, S13, S16) are not in the
  roadmap; placed in phases 0 and 1.
- Roadmap phase 1 says "one selection"; `editing-model.md` makes
  multiple selections the base case. S04 builds the multi-range type,
  phase 1 commands use one range.
