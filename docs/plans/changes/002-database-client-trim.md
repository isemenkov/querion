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

## Status

Planned.

| Deferred | Why | Where it would go |
|---|---|---|
| Dashboard of connections, database-first layout | New design | A later change |
| SQL language server as an experiment | Not needed now | An experiment change, if wanted |
