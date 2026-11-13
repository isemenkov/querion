# Change 059 Implementation Plan — Git log view (S45, experiment `git_log`)

A read-only git log for the project's repository, as the maintainer
shaped it: one view in its own tab with the commit graph drawn as real
graphics (change [057](057-shape-pipeline.md) shapes, change
[058](058-commit-graph-layout.md) layout) beside one text row per
commit; branches and tags in a picker that jumps to or filters by a
ref; a commit's details in a popup only on command; copy the hash.
Everything is the experiment `git_log`, off by default.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [055](055-phase-5-git.md), [056](056-git-backend.md),
[ui.md](../../architecture/ui.md),
[editing-model.md](../../architecture/editing-model.md),
[config.md](../../architecture/config.md#experimental-features).

## Scope recap

In scope:

- **Experiment**: `"git_log"` in `EXPERIMENTS`, row in the
  `config.md` experiment table. Off: none of the commands below is
  registered and no `git log` runs.
- **The log as a generated document**: `exp_git_log` opens (or shows,
  if open) a read-only document named `git log` for the repository of
  the focused document (else of the working directory), in the
  focused view, with a tab like any document. It has no path, is never
  saved, recovered or written to sessions, keeps no undo history, and
  its text is one line per commit:
  `<refs> <subject>` padded to the view, then `<author>  <date>
  <hash7>` (author cut to 20 chars, relative date: `5 min`, `3 h`,
  `2 d`, then `2026-10-02`). Because it is a document, motions, `/`
  search (subject, refs, author, short hash), mouse, scrolling, splits
  and tabs work unchanged.
- **Graph column**: for a log document the gutter is the graph instead
  of line numbers and signs: lanes × 14 px (12 lanes at most, from
  058), drawn with shapes: through segments as straight lines, lane
  changes as S-curves, cut arrows, a 4 px dot (merge: a ring, HEAD: a
  5 px dot with a background outline). 2 px lines. Dots are drawn
  after lines.
- **Ref badges**: each ref at the line's start in a `RoundBox` under
  its text, color by kind: HEAD's branch `git-head`, local
  `git-branch`, remote `git-remote`, tag `git-tag`.
- **Highlight**: the ancestry of the commit under the primary cursor
  (058's `ancestors`) at full color; other lines and dots at 35 %
  alpha. Recomputed on cursor line change.
- **Loading**: a blocking job runs `git log` (058's args) and `git
  rev-list --first-parent HEAD` and reads them in batches of 2 000
  commits; it sends a batch, then waits for the UI to ask for more,
  which it does when the cursor or the view's bottom comes within
  1 000 rows of the end. Pipe backpressure stops `git` meanwhile. Each
  batch is laid out on the job (058's `Graph` lives in the job) and
  appended to the document on the UI thread. A stop flag (as file
  walks) ends the job when the log document closes or reloads.
- **Refresh**: on `exp_git_log_refresh`, on focus gained and on a
  change reported by 056's git-dir watcher while a log is open, if `HEAD` or any ref moved (`git for-each-ref` and
  `rev-parse HEAD` compared with the last load): reload from the top,
  keeping the cursor on the same commit if it is in the first batch,
  else on the first row.
- **Branch picker** `exp_git_log_branches`: opens the log if needed,
  then a picker over `git for-each-ref` local branches, remote
  branches and tags, rows as change [081](081-picker-foundation.md)'s
  cells in columns `[up_to(1) current, up_to(6) kind, path() name,
  up_to(12) ahead/behind]`: `*` on the current one (`Mark`), the kind
  (`Dim`), the name (the one matched cell, cut left), `↑a ↓b` for local
  branches with an upstream (`Dim`); current first, then by last commit
  date. `PickerKind::Refs` has an action table of `ret` alone (no
  marks, so `tab` moves), no preview (`previews()` false; a ref's log
  as a preview is deferred), and resumes by listing the refs again;
  queries kept as `refs` in 081's history. Enter moves the cursor to the ref's tip
  row, loading further batches until it is found (message `loading
  history…` after 200 ms; a tag older than everything loaded keeps
  loading, stoppable with `Esc`).
- **Filter** `exp_git_log_filter`: the same picker plus an `all refs`
  row; Enter reloads the log over that ref only (`git log <ref>`), or
  over `--all`. The tab label shows `git log: <ref>` while filtered.
- **Details** `exp_git_log_details`: a popup (change 050 `Popup`)
  anchored at the cursor row's subject, filled when `git show -s
  --format=… --numstat -z <hash>` answers: full hash, parents (short),
  author with mail, date (absolute), full message, then the changed
  files `+a −d path` (at most 50, then `and N more`). Closed by `Esc`
  or by moving off the row, as hover is. Read-only.
- **Copy hash** `exp_git_log_copy_hash`: the full hash of the commit
  under each selection's cursor, one per line, to the clipboard;
  message `copied <hash7>` (or `copied N hashes`).
- **Order** `exp_git_log_order`: toggles topological and date order,
  reloads.
- **Keys**: no default bindings (experiment rule); the commands are in
  the palette and can be bound in `keymap.toml`. The editor's own keys
  work in the log (`j`/`k`, `/`, `g`), so only the `exp_` commands need
  bindings.
- **Theme keys**: `git-lane-1` … `git-lane-8` (Catppuccin Mocha
  accents: blue, peach, green, mauve, yellow, teal, red, pink),
  `git-head`, `git-branch`, `git-remote`, `git-tag` (badge fills), in
  the `config.md` colors table.
- **Messages**: `not a git repository` when there is none;
  `git not found` (056's text) when missing; a failing `git log` shows
  `git log failed: <first stderr line>`.
- **Docs**: `editing-model.md` (log document, commands), `ui.md`
  (graph gutter, badges), `git.md` (jobs), `concurrency.md`,
  `config.md` (experiment row, colors), `CHANGELOG.md`.

Out of scope:

- **Commit diff** (opening a commit's changes): the maintainer has not
  chosen between a read-only diff tab, an interactive popup or none;
  deferred.
- Writes of any kind (checkout, branch create / delete, reset).
- Stashes, reflog, path history, blame.
- A dock panel (on change [080](080-panels.md)'s docks).

## Sources of truth

- Maintainer's discussion, 2026-11-07: graph only, branches as a
  picker, details as a popup on command, copy hash, read-only, drawn
  as graphics, topological order, long lines cut, ancestry highlight,
  experimental.
- `git-log(1)`, `git-for-each-ref(1)` (`%(upstream:track)`,
  `%(committerdate)`), `git-show(1)` (`--numstat`).
- Changes 037 (picker), 050 (popup), 046 (gutter, tabs), 023
  (clipboard), 031 (search), 057, 058.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment | `git_log`, own switch, separate from `git_diff` | Maintainer's choice that it is experimental; separate so either can be tried alone |
| What decides keeping it | A change promotes it after daily use shows: the graph reads correctly on this repository and a large one (Linux kernel), scrolling and loading stay smooth, and the picker and popup cover what PhpStorm's log was used for; else it is changed or removed | Process rule: the plan names what decides |
| View kind | A read-only generated document with a graph gutter, not a new kind of view | Motions, search, mouse, scrolling, splits, tabs and selections work unchanged; a new view kind would rebuild each of them |
| Row text | `<refs> <subject>`, then author, date, short hash at the right | Subject first, as PhpStorm; all of it searchable with `/` |
| Lazy loading | Batches of 2 000, asked for 1 000 rows before the end, `git` held by pipe backpressure | Big repositories open at once and never load what is not looked at |
| Details | Popup on command, read-only, closed on moving | Maintainer's choice; same behaviour as hover |
| Commit diff | Deferred | Not chosen yet |
| Version bump | Patch, `0.3.11`, untagged | Adding an experiment is a patch |

## Files created / modified

Created:

- `crates/glyph-editor/src/git_log.rs` (log document state: rows to
  commits, graph rows, highlight, commands)
- `crates/glyph-ui/src/graph.rs` (graph gutter and badges as shapes)
- `crates/glyph/src/git_log.rs` (load, refresh, refs, show jobs)
- `docs/plans/changes/059-git-log-view.md` (this file)

Modified:

- `crates/glyph-config/src/experimental.rs`, `theme.rs` / colors
- `crates/glyph-editor/src/document.rs` (generated read-only kind),
  `commands.rs`, `picker/` (`PickerKind::Refs`, columns, actions),
  `pickers.rs` (rows, resume), `popup.rs`,
  `editor.rs`, `session.rs` and recovery (skip generated documents)
- `crates/glyph-ui/src/` gutter and pane (graph gutter for a log
  document), tab bar label
- `crates/glyph/src/app.rs`, `workers.rs`
- `crates/glyph-git/src/` refs args and parse, show args and parse
- `Cargo.toml` (version), `Cargo.lock`
- `docs/architecture/editing-model.md`, `ui.md`, `git.md`,
  `concurrency.md`, `config.md`, `docs/roadmap.md`, `CHANGELOG.md`

## Phase A — Generated document and loading

1. Experiment entry; generated read-only document kind, kept out of
   sessions, recovery and saves.
2. Load job with batches, backpressure, stop flag; rows appended;
   `exp_git_log`; messages.

## Phase B — Graph drawing

1. Graph gutter from 058's rows with 057's shapes; badges; theme keys.
2. Ancestry highlight.

## Phase C — Picker, popup, copy

1. `for-each-ref` parsing in `glyph-git`; `PickerKind::Refs`; jump
   and filter; `exp_git_log_order`.
2. `git show` parsing; details popup.
3. Copy hash.
4. Refresh on command and focus.

## Phase D — Docs

1. Architecture docs, changelog, version, roadmap, plan status.

## Tests

- `glyph-git`: `for-each-ref` and `show --numstat -z` parsers, split at
  every byte.
- `glyph-editor`: log document refuses edits and is skipped by session
  and recovery snapshots; appending a batch keeps the cursor; copy hash
  with several selections; jump to a ref asks for batches until found;
  commands absent with the experiment off.
- Scene snapshots (`glyph-ui`): graph gutter for linear, fork, merge,
  cut and capped histories; badges; dimmed lines off the ancestry.
- PNG reference of one graph gutter at scale 2.
- Binary test in a temporary repository: open the log, two batches
  with a small batch size, refresh after a new commit, filter by a
  branch.
- Manual on Locus: this repository and the Linux kernel; numbers for
  first rows shown and scroll frame time recorded in `git.md`.
- `make ci`.

## Definition of done

- With `[experimental] git_log = true`, the commands work as above;
  with it off, none exists and no `git log` runs.
- Version `0.3.11`, `CHANGELOG.md` `## [0.3.11] - <date> (untagged)`
  under **Added**: "**Experimental:** `[experimental] git_log = true`
  adds a read-only git log with a drawn commit graph
  (`exp_git_log`), a branch and tag picker to jump to or filter by a
  ref, a details popup and copying hashes."
- Experiment row in `config.md`; docs updated; roadmap row and plan
  status filled; `make ci` passes.

## Open risks to watch during implementation

- A generated document is a new kind for sessions, recovery, tab
  close and `:write`; each must skip or refuse it, checked by tests.
- Row text padded to the view's width changes when the window
  resizes; if re-padding the whole loaded text costs too much, the
  right-hand columns move into a decoration drawn by the gutter's
  sibling instead (deviation).
- Relative dates age while the log stays open; they refresh with the
  next reload only.
- Jumping to an old tag in a huge history may load most of it; memory
  per row from 058's bench decides whether that needs a cap.

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Planned 2026-11-07. Amended 2026-11-13 for change 081: refs rows as
cells, action table, no preview, resume and history.

| Deferred | Why | Where it would go |
|---|---|---|
| Commit diff | Maintainer has not chosen the form | Later change after that choice |
| Checkout, branch writes | Log is read-only by decision | Later change if asked |
| Stashes, reflog, path history | Not asked for | Later change if asked |
| Dock panel for the log | Docks land in change [080](080-panels.md) | A change on 080's bottom dock |
