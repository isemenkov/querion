# Glyph — Implementation plan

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
| S01 | Crate layout for editor state | Where `Editor`, `Document`, `View`, modes, registry and commands live; research option B adds a pure `glyph-editor` crate between core and UI | `workspace.md` crate table and dependency graph updated; empty crate added if chosen; `make ci` passes |
| S02 | Logging and XDG paths | `log` facade vs `tracing`; file logger in the binary under `$XDG_STATE_HOME/glyph/`; XDG paths from std | Binary starts, writes a log line, rotates by size; unit tests for path resolution |

## Phase 1 — Smallest useful editor

Goal: open a file in a window, move, insert, delete, undo/redo, save.

### Text core

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S03 | Rope and positions | `glyph-core`; `ropey` (1.x vs 2.x decided here, `regex-cursor` needs 1.x), `unicode-segmentation`, `proptest` | char ↔ line/column ↔ byte ↔ UTF-16 conversions in one module; grapheme boundary helpers over `RopeSlice`; round-trip property tests |
| S04 | Selections and transactions | `glyph-core` | `Selection` is a non-empty list of ranges with a primary from the start; `ChangeSet` (retain/delete/insert), apply, compose, invert, map positions; property tests: apply then invert, compose equals sequence, `String` reference model |
| S05 | Undo tree | `glyph-core` | Branching history, undo applies the inverse, redo re-applies; insert grouping until mode change, cursor move or pause; unit tests for branching |
| K1 | Large-file benchmark | `divan` | Open 1 MB / 100 MB / 1 GB and one 1 GB line, edit, memory; size limit for whole-file features set from the numbers |

### Editor state and commands

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S06 | Editor, documents, views, modes | Crate from S01 | `Editor` holds documents and views; normal and insert modes; command registry by name; `Context` per invocation; I/O effects returned as requests |
| S07 | Phase 1 commands | Same | Grapheme-safe `h j k l`, line start/end, `i a o`, `Esc`, delete, backspace, newline, undo, redo, typed text; cursor model of the modes; tests as text + selections + command → text + selections, no window; no key bindings yet (S08) |
| S08 | Config and keymap loading | `glyph-config`; `serde`, `toml` | `config.toml` and `keymap.toml` parsed, defaults built in (the default keymap binds the S07 command names, checked against the registry), user files under `$XDG_CONFIG_HOME/glyph/` override; unknown keys and unknown command names reported with file and line; bad file keeps last good config |

### Window, rendering, input

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| K2 | Window and frame pacing spike | `winit` (Wayland only), `wgpu` | Clear-color window on Locus; redraw on demand with `pre_present_notify`; present mode chosen (Mailbox / Fifo); no blocking or wakeups on a hidden workspace; latency targets written into `render.md` |
| K3 | Text shaping spike | `cosmic-text` | Shape visible lines from a rope (research option B) vs one `Buffer` per document; own atlas vs `glyphon`; `fontdb` alone vs fontconfig; tabs, ligature and ZWJ cluster mapping; 200 lines at 4K timed on GPU and lavapipe |
| S09 | Renderer | `glyph-render` | Quad pipeline and glyph atlas (or the K3 choice); fractional scale; draw commands batched; offscreen render on lavapipe compared to stored PNGs |
| S10 | Compositor, editor pane, status bar | `glyph-ui`; `insta` | Layer stack, component trait, `EditorPane` with cursor and selection, minimal `StatusBar` (mode, file, position, line ending); draw-command snapshots |
| S11 | Keyboard input | `glyph` binary, `glyph-ui` | `KeyEvent` → key sequence; bindings name logical keys; non-Latin layout fallback decided (xkb group 0 or fixed physical table); insert mode uses `text`; no Super bindings by default |
| S12 | Event loop and workers | `glyph`; `smol`, channel crate (`async-channel` vs `crossbeam-channel` decided here) | UI thread owns state; worker pool; results wake the loop via `EventLoopProxy`; results carry document version, stale ones dropped |

### Files and safety

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| S13 | Open and save | `glyph`, editor crate | Open from CLI argument on a worker; UTF-8, BOM kept, invalid UTF-8 and binary read-only; LF/CRLF kept; atomic save (temp, fsync, permissions, rename, dir fsync), symlink and hard-link cases; changed-on-disk check before save and on focus |
| S14 | Minibuffer and `:` commands | `glyph-ui`, editor crate | `:open`, `:write`, `:quit`, `:quit!`; unsaved-changes prompt on quit |
| S15 | Clipboard and primary selection | `glyph`; data-control client (research option D) vs `wl-clipboard-rs` vs `smithay-clipboard` with an `unsafe` exception, decided here (D, change 023); `x` and `%` added so normal mode has selections to copy | Yank and paste across apps on Locus; paste read on a worker; UTF-8 MIME types offered and accepted |
| S16 | Crash recovery | `glyph` | Panic hook writes modified buffers to `$XDG_STATE_HOME/glyph/recovery/`; periodic recovery files after idle; restore or discard on start |

**Phase 1 exit:** full mutation run of pure crates; review
[risks.md](architecture/risks.md); tag if the maintainer asks.

## Phase 2 — Programming support

| Step | What | Crates, deps | Done when |
|---|---|---|---|
| K4 | Damage tracking and `wgpu` churn spike | `glyph-render` | Full redraw vs damage measured on a typing benchmark; decision written in `render.md` |
| S17 | Multiple selections and select mode | Editor crate | Add/remove/rotate/copy selections, split on line breaks, select mode where motions extend; property test that every selection lies on a grapheme boundary. Regex selection moved to S19 (change 027) |
| S18 | Motions | Editor crate | Word, WORD, find/till char, paragraph, goto line, file start/end, matching bracket; vertical motion keeps a column |
| S19 | Search and replace | Editor crate; `regex-cursor` (or `regex-automata`) | Search forward/backward, next/previous, find-all on a worker over a rope clone, replace in selections as one transaction, hits shown in the pane; regex selections `s`, `S`, `K`, `A-K` (from S17, change 027) |
| S20 | Tree-sitter highlighting | `glyph-syntax`; `tree-sitter`, a few grammar crates | Parser per language from `languages.toml`; transactions → `InputEdit`, incremental re-parse, large parses on a worker; grammar-crate `highlights.scm`; themes in `themes/<name>.toml`; MPL-2.0 queries allowed or not, decided here |
| S21 | Syntax text objects | `glyph-syntax`, editor crate | Expand/shrink selection, function/class/argument objects, indent on newline; tests on a real small grammar |
| S22 | LSP foundation | `glyph-lsp`; `lsp-types`, `serde_json`, `async-process` | Sans-io framing and request matching; spawn per `languages.toml`, process group killed on exit, restart with backoff; `didOpen`/`didChange`/`didSave`/`didClose`; UTF-8 offered first, UTF-16 fallback; diagnostics in pane and gutter; scripted fake-server tests, framing split at every byte |
| S23 | Fuzzy picker | `glyph-ui`, `glyph`; `nucleo-matcher` (needs MPL-2.0) or own matcher, `ignore` | File picker honoring `.gitignore`, buffer picker; matching on a worker with query generation; stale results dropped |
| S24 | Command palette | `glyph-ui` | Lists registry commands with current bindings. Space menu (keybinding help) skipped by the maintainer, 2026-11-05 |
| S25 | Splits | Editor crate, `glyph-ui` | Layout tree of panes; one document in several views; split, close, focus commands |

**Phase 2 exit:** full mutation run; risk review.

## Phase 3 — Polish

| Step | What |
|---|---|
| S26 | Auto-pairs |
| S27 | Surround (add, change, delete) |
| S28 | Marks and jump list |
| S29 | Sessions (`$XDG_STATE_HOME/glyph/`) |
| S30 | Full status bar, gutter signs, scrollbar, tab bar |
| S31 | Mouse: click, drag-select, scroll, hit testing; scrollbar click and drag, tab clicks |
| S32 | LSP popups: hover, completion, signature help, diagnostics |
| S33 | LSP navigation: go-to-definition, references, formatting, code actions, rename |
| S34 | Config and theme reload |
| K5 | Accessibility spike (AccessKit) |
| S35 | Profiling (revisit `tracing`) and latency regression benchmarks |

## Phase 4 — Optional

DAP, snippets, pipe selections through shell commands (worker with
timeout, one transaction, dropped if the document moved), file tree
panel, embedded terminal. Each gets a step when picked.

## Blocked outside Glyph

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
