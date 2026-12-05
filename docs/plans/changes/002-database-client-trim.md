# Change 002 Implementation Plan — Trim to a database client

Querion keeps what a database client uses and drops what Glyph needed
as a code editor. The editor core stays: the SQL console, scratch
documents for long cell values, `.sql` scripts and the config files
are all edited with it.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on change [001](001-import-from-glyph.md),
[scope.md](../../architecture/scope.md).

## Scope recap

Kept:

- Editor core: documents, modes, selections, motions, text objects,
  surround, registers, undo, search, multiple selections, snippets,
  completion (schema completion), pickers, minibuffer, splits, docks,
  panels, popups, themes, sessions, recovery, clipboard, mouse.
- Database: everything from Glyph phase 6 (helper, protocol,
  `querion-sql`, connections, credentials, console, grid, schema tree,
  export, tunnels, Docker), and change 003's cell editing.
- Projects and the file explorer: connections bound to projects
  (Glyph 196), `.sql` scripts kept with a project, `.env` reading.
- SSH: the OpenSSH master, askpass and `ask_through` that tunnels and
  Docker over ssh use.
- External formatters (`format`): `pg_format`, `sql-formatter` and the
  like on `.sql` documents and consoles.
- Languages: `sql`, `json` (JSON values, exports), `toml` (config
  files), `markdown` only if `toml`/hover rendering needs it (checked).
- Dashboard: kept as the start view; its git branch and remote project
  parts go. A dashboard of connections is a later change.

Removed:

- Git: `querion-git`, the editor's and app's `git_*`, `explorer_git`,
  diff signs and hunks, the log graph (`graph.rs`), the commit and
  conflict flows.
- Language servers: `querion-lsp`, the app's `lsp`, server messages,
  inlays, signature help, symbols, workspace edits, locations from
  servers, the problems list where only servers fill it.
- The `laravel` experiment and its crate.
- Global search (`grep`), the hex view, the markdown preview.
- Remote projects: opening and editing a project over SFTP, recent
  remote projects; `querion-remote` keeps only what tunnels use (or
  folds into `querion`, whichever leaves less code).
- Tree-sitter grammars other than those kept, and their queries,
  fixtures, benches.
- Dependencies only these used (`globset`, `grep-*`, `ignore` if the
  explorer does not use it, `imara-diff`, `similar` if only diffs,
  `pulldown-cmark` if markdown goes, the grammar crates), each checked
  with `cargo tree -i`.

Out of scope: new database features; a new layout or dashboard of
connections; renaming commands (`database_*` keep their names).

## Sources of truth

- Glyph's architecture files for each removed feature (what it hooks
  into); `cargo check` as the list of what remains tied.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Language servers | Removed | Querion's completion comes from the live schema, which a generic SQL server (`sqls`, Postgres LS) cannot match without its own connection config; the LSP machinery is the largest single cost. A SQL server can come back as an experiment if wanted |
| Inline diagnostics, problems list | Kept only if console errors use them (checked in Phase A), else removed with LSP | No dead code |
| File explorer, projects | Kept | Scripts and project-bound connections are core to a database client |
| Formatters | Kept | SQL formatting is a daily need; the code is small and generic |
| Snippets experiment | Kept, still an experiment | SQL snippets fit; promotion decided by its own criterion |
| SSH remote projects | Removed, tunnel parts kept | A database client does not edit remote files |
| Command and key names | Unchanged for kept features; removed ones simply go | Querion has no users yet; no rename churn |
| Version | Next minor, untagged | Breaking: commands and config keys removed |

## Files created / modified

Deleted: `crates/querion-git`, `crates/querion-lsp`,
`crates/querion-laravel`, the editor / app / ui modules named above
and their tests, benches, fixtures, queries. Modified: every module
list, `editor.rs`, `request.rs`, `route.rs`, `commands.rs`,
`keymap.rs` and default keys, `app.rs`, `dashboard.rs`, `explorer.rs`,
`querion-syntax` language table, `Cargo.toml`, `deny.toml`,
`.cargo/mutants.toml`, `docker/mutants.sh`, `ci/mutants-due.sh`,
`ci/test.sh`, `Makefile` (profile and bench targets), docs
(`scope.md`, `workspace.md`, `config.md`, `ui.md`,
`editing-model.md`, `syntax.md`, `concurrency.md`, `remote.md`,
`testing.md`; `git.md` and `lsp.md` deleted), `README.md`,
`CHANGELOG.md`, roadmap.

## Phase A — Inventory

- For each removed feature, the modules and dependencies it owns and
  the shared code it touches; ambiguous pieces (inline diagnostics,
  markdown, `ignore`, `module_path`, `package`) decided by whether a
  kept feature calls them, listed in Status.

## Phase B — Git and language servers

- Remove, `cargo check`, `cargo clippy`, tests of touched crates.

## Phase C — Laravel, search, hex, preview, remote projects, grammars

- Same.

## Phase D — Dependencies, build, docs

- Unused dependencies, `cargo deny`, mutants lists, benches and
  profile baselines, docs, version, changelog, roadmap.

## Tests

- No new tests; remaining tests pass. `git grep` for removed command
  names finds only the changelog and plans.
- By hand: connect, run a statement, browse the schema tree, export,
  open a `.sql` script from the explorer, format it.

## Definition of done

- Removed features gone with their tests, dependencies and docs; kept
  features' tests pass; `make lint`; `CI` green.
- Version raised one minor, `CHANGELOG.md` entry with **Breaking:**
  lines, roadmap row done.

## Open risks to watch during implementation

- Git and LSP are woven through the editor (gutter signs, explorer
  marks, status bar, hover, completion sources): each seam removed
  cleanly, not stubbed.
- Change 003's uncommitted cell editing must still apply: 002 is done
  with 003's tree stashed, then 003 rebased onto it.
- Profile and bench baselines lose benches; `make bench-check`
  baselines refreshed.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Keep the `snippets` experiment | Removed: `snippet.rs` keeps only `plain`, the tabstop session, `exp_snippets_*`, `snippet-tabstop` and Glyph 134's docs go | Only language servers sent snippets with tabstops; schema functions send `name($0)`, made plain. Maintainer's decision |
| Remove language servers | Also removed: `CompletionItem` `edit`, `additional`, `sort_text`, `deprecated`, `TextEdit`, `sort_order`, the menu's `since` change set; `accept_edits` returns the edits alone | Only servers set them |
| Remove the diagnostic docs with LSP | `open_diagnostic_docs`, `space K`, `Diagnostic.docs` removed | Only servers gave the links |
| Remove remote projects | `querion-remote` kept for `target` and `ssh_config` (tunnels, Docker over ssh, host completion); saved projects on ssh hosts left out when the recent projects are read (gone after the next write); remote recovery format and `openssh-sftp-server` in the dev image removed | Tunnels still need them |
| Drop grammars without users | The injection engine kept with no grammar using it | Small, tested, needed by any later grammar with injections |
| Hover from LSP | Hover shows diagnostics only; completion docs only on database items | No other source |
| Remove hex view and markdown preview | Picker preview kept; `Request::Run`, `Place::Hidden`, `Watcher::unwatch`, `BlockSource::GitDiff`, picker `Cell` hits, `jiff`, `imara-diff` removed | Their only users left |
| Formatter through LSP or external | External only, moved into `app.rs`; process groups held by `App` (`groups.rs`); the config hint names `pg_format` | Servers gone |
| Port benches | `git_diff`, `git_graph`, `grep` benches removed, `navigation` became `format`, the rest ported to SQL and JSON | Their code is gone |
| Remove language server code | Also removed from `querion-core`: `position::Encoding`, `line_col_to_encoded`, `encoded_to_line_col`, `clamped_char`, their tests, the `large_file` UTF-16 benches and their equivalent-mutant exclusion | Found unused after the trim; maintainer's decision |
| Imported Glyph plans are records | Their links to `lsp.md`, `git.md` and removed anchors point to Glyph's copies on GitHub | The files left Querion; maintainer's decision |
| `CLAUDE.md` untouched | Its app-message rule says database errors, not LSP errors, as `process.md` | Maintainer's decision |
| Dead code found by `cargo check` | Also a scan of `pub` items that no code outside tests uses, which rustc does not report: `ONEOFF_LABEL`, `WORKING_DIR_LABEL` (the templates spell the labels), `ConnectionField::is_choice`, `Panel::is_expanded`, `Grid::plain_column_at`, `History::revision_at`, `RowMap::line_from` / `line_until`, `Lines::push_rope`, with their tests. Accessors and setters that tests use to drive or observe the editor (`open_view`, `close_prompt`, `set_wall_clock`, `set_scan_limit`, `is_running`, `listing_id`, `tree_bindings`, `offer_completions`, `adapter_info`, `can_undo` / `can_redo`, `revision_count`, `char_to_line_col` / `line_col_to_char`) kept | The trim left them without callers; test seams are not dead |
| No changes outside the trim | The SQL highlight query's `@number` predicate matches a whole number-like literal, not any literal starting with a digit; `proptest-regressions/line_spans.txt` keeps the failing case | The kept-lines property test, ported from Rust to SQL here, found a multi-line string recolored on lines the edit did not touch |

## Status

Implemented (2026-12-05), version 0.2.0 (untagged); `CI` pending (not
pushed yet). The workspace builds, `make lint` is clean, the tests of
querion-core, querion-config, querion-editor, querion-ui, querion and
querion-syntax pass; no unreferenced snapshots. Docs updated: `git.md`
and `lsp.md` deleted; `README.md`, `scope.md`, `risks.md`, `remote.md`,
`database.md`, `workspace.md`, `config.md`, `keymap.md`, `ui.md`,
`editing-model.md`, `syntax.md`, `concurrency.md`, `testing.md`,
`core.md`, `files.md`, `render.md` and `process.md`; every relative link
in the docs resolves (the imported Glyph plans' links to removed files
point to Glyph's repository). `git grep` finds removed command names
only in the changelog, plans, the record `implementation-plan.md`, the
font file and a test listing promoted experiment names.
`proptest-regressions/inject.txt` (its test removed) and a
`commands.txt` seed naming `exp_snippets_next` were dropped. Glyph's
plans 134 and 203 have no roadmap row to mark. Dead code: a scan of
`pub` items without callers outside tests after `cargo clippy` found
nine, removed (Deviations); no unused dependencies. Not done by hand
yet: connect, run, browse, export, open and format a `.sql` script.

Found on the way, not fixed here: a pre-existing failure of the
picker rank property test (seed kept outside the repository), for its
own change.

| Deferred | Why | Where it would go |
|---|---|---|
| Dashboard of connections, database-first layout | New design | A later change |
| SQL language server as an experiment | Not needed now | An experiment change, if wanted |
