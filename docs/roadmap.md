# Querion — Roadmap

Querion is a graphical database client; its scope is
[architecture/scope.md](architecture/scope.md). It starts as Glyph's
code with its history: everything in it, editor included, comes from
Glyph 0.12.30, and the changes below shape it into a database client.
Each phase becomes one or more change requests with a plan.

1. **Import:** Glyph's code and history, renamed to Querion, building
   and passing CI (change [001](plans/changes/001-import-from-glyph.md)).
2. **Trim:** what a database client does not use leaves: git, language
   servers, the Laravel experiment, global search, remote projects
   (change [002](plans/changes/002-database-client-trim.md)).
3. **Databases:** cell editing (change
   [003](plans/changes/003-grid-editing.md)), then a layout made for a
   database client: connections at the start, schema and results first.
   Later steps are planned with the maintainer.

## Change requests

| # | Change | Status | Version |
|---|---|---|---|
| [001](plans/changes/001-import-from-glyph.md) | Querion from Glyph: Glyph's history without its non-database plans and research, crates and names renamed, own config dirs, keyring service, CI and docs | implemented, first CI run pending | 0.1.0 (untagged) |
| [002](plans/changes/002-database-client-trim.md) | Trim to a database client: git, language servers, Laravel, global search, hex view, markdown preview and remote projects leave; the editor core, SQL console and database features stay | implemented, CI pending | 0.2.0 (untagged) |
| [003](plans/changes/003-grid-editing.md) | Editing cells: pending changes, review, one transaction on submit (Glyph's change 190, carried over in progress) | implemented, CI pending | 0.4.4 (untagged) |
| [004](plans/changes/004-remote-servers.md) | Databases on an ssh host: Unix sockets through the tunnel, and the connection form finds the servers on its ssh host (`A-f`) | implemented, CI pending | 0.4.5 (untagged) |
| [005](plans/changes/005-no-projects.md) | No projects: every connection shown everywhere, one Querion per user with one saved workspace, files from the working directory; recent projects, switching and binding leave | implemented, CI pending | 0.3.0 (untagged) |
| [006](plans/changes/006-database-only-trim.md) | Database features only: file explorer, second window, outlines and breadcrumbs, label jumps, marks, swatches, code-block tinting, word completion, Problems and Locations, picker previews, profiler, injection layers and language-server leftovers leave; removed config keys warn instead of failing | implemented, CI pending | 0.4.0 (untagged) |
| [007](plans/changes/007-readable-codebase.md) | Readable codebase (after 006): `Editor` and `App` split into owned parts, database UI in one module, one engine loop in the database helper, command signature without lint suppressions, bench baseline; no behaviour change | done | 0.4.1 (untagged) |
| [008](plans/changes/008-yanked-pin-project-lite.md) | Replace yanked `pin-project-lite` 0.2.17 with 0.2.19 so `cargo deny` passes again (before 006) | done | 0.3.1 (untagged) |
| [009](plans/changes/009-test-fixes-and-coverage.md) | Failing MySQL 8.4 tests fixed, MySQL 8.4 tests in `CI`, `make coverage` and tests for the gaps it shows | implemented, CI pending | 0.4.2 (untagged) |
| [010](plans/changes/010-serde-json-advisory.md) | `serde_json` 1.0.154 → 1.0.157 for RUSTSEC-2026-0649 so `cargo deny` passes again (before 003) | implemented, CI pending | 0.4.3 (untagged) |
| [011](plans/changes/011-connection-colors.md) | Connection colors: `color = "#rrggbb"` per connection in `databases.toml` and the form; the Database panel draws the name in it and tints the connection's rows, its result grids are tinted | implemented, CI pending | 0.4.6 (untagged) |
| [012](plans/changes/012-app-icon.md) | App icon: Querion's mark (C with a database stack, cursor and blue bar) in place of Glyph's "G\|" | implemented, CI pending | 0.4.7 (untagged) |
| [013](plans/changes/013-grid-layout-cost.md) | Grid edits and frames without whole-text work, from the last profile: a change of a result grid lays out its changed rows alone, cheaper cells, `NULL` colors and line breaks, and profiles that name the right functions | implemented, CI pending | 0.4.8 (untagged) |
| [014](plans/changes/014-missed-mutants.md) | Missed mutants of the 2026-12-10 run: six bugs fixed (SQL completion with `DISTINCT ON`, `EXPLAIN`, `WITH` and join words; "around function" of a `CREATE`; export named after the grid's table), tests for the rest, code without effect removed | implemented, CI pending | 0.4.9 (untagged) |
| [015](plans/changes/015-grid-gutter-tint.md) | Grid tint in the gutter: a colored connection's result grid tints its line-number gutter too, not only the rows and header | implemented, CI pending | 0.4.10 (untagged) |
| [016](plans/changes/016-keymap-doc-sync.md) | Keymap doc in step with the code: stale `space t` toggles and Glyph change numbers go, the passwords picker and every yes / no question get their keys | done | none (docs only) |

## From Glyph

Plans imported with Glyph's history, kept as records under their
Glyph numbers in [plans/glyph/](plans/glyph/): the database phase and
the plans it links to. Status and version are Glyph's. Glyph's other
plans and its research stay in Glyph's repository.

| # | Change | Status | Glyph version |
|---|---|---|---|
| [032](plans/glyph/032-tree-sitter-highlighting.md) | Tree-sitter highlighting (S20) | implemented, Locus check pending | 0.1.27 (untagged) |
| [039](plans/glyph/039-splits.md) | Splits (S25) | implemented, check on Locus pending | 0.1.34 (untagged) |
| [052](plans/glyph/052-recent-projects.md) | Recent projects: kept across runs, `project_picker`, open in a new Glyph | implemented, Locus focus check pending | 0.3.4 (untagged) |
| [054](plans/glyph/054-dashboard-core.md) | Dashboard as a core feature: no experiment, `dashboard` command, sample removed | implemented | 0.3.7 (untagged) |
| [059](plans/glyph/059-git-log-view.md) | Git log view: drawn graph, branch picker, details popup, copy hash (S45, experiment) | implemented, Locus check pending | 0.4.13 (untagged) |
| [069](plans/glyph/069-git-sync.md) | Push, pull, fetch with credential prompts (S48, experiment) | implemented | 0.5.10 (untagged) |
| [076](plans/glyph/076-ssh-remote.md) | Remote projects over SSH: OpenSSH + SFTP, open, save, picker, askpass prompts (experiment) | done | 0.11.34 (untagged) |
| [078](plans/glyph/078-phase-6-databases.md) | Phase 6: Databases: helper process, credentials, SQL console, result grid, schema tree, SSH tunnel, Docker (docs) | landed | — (docs-only) |
| [080](plans/glyph/080-panels.md) | Panels: left, right and bottom docks, Problems, Locations (`C-q`, `] q`), `[panel]` keys, `[panels]` config | landed | 0.4.8 (untagged) |
| [117](plans/glyph/117-config-reload.md) | Config and theme reload (S34): saving a config file or `:config-reload` applies it, `:theme <name>`, changed language servers restart | done | 0.7.1 (untagged) |
| [120](plans/glyph/120-go-python-lua-php-js-ts.md) | Go, Python, Lua, PHP, JavaScript/JSX, TypeScript/TSX: grammars, queries, built-in languages and servers; one server process per settings and root | done | 0.7.11 (untagged) |
| [124](plans/glyph/124-horizontal-scroll.md) | Horizontal scroll: the view follows the cursor sideways, Shift+wheel and touchpad scroll it, a horizontal scrollbar shows over long lines | done | 0.7.4 (untagged) |
| [133](plans/glyph/133-buffer-words.md) | Buffer-word completion: words from open documents after the server's items, completion without a server, menu sources, `word-completion` in `config.toml` (default on) | done | 0.11.11 (untagged) |
| [138](plans/glyph/138-inline-virtual-text.md) | Inline virtual text: read-only text and color swatches inside a line, skipped by cursors, selections and clicks, `inlay-foreground` / `inlay-background` theme keys | done | 0.11.17 (untagged) |
| [140](plans/glyph/140-breadcrumbs.md) | Breadcrumbs: a header row per pane with the path, modified mark and the symbols around the cursor with kind icons; clicks open the outline on a symbol and the explorer on the file or a directory; outline opens from the shared symbols; `breadcrumbs = full\|file\|symbols\|off` in `config.toml` (default `full`) | done | 0.11.19 (untagged) |
| [157](plans/glyph/157-switch-project-in-place.md) | Picking a project on the dashboard or `space o` switches this Glyph to it in place; `C-o` (dashboard also ctrl+click) opens it in a new window | done | 0.10.0 (untagged) |
| [177](plans/glyph/177-recent-remote-projects.md) | Recent remote projects in the project picker and on the dashboard, opened as a new Glyph on their target; `tab` completes ssh hosts from `~/.ssh/config` in `exp_ssh_connect` (experiment) | done | 0.11.35 (untagged) |
| [180](plans/glyph/180-database-helper.md) | Database helper `glyph-db`, its protocol and process handling, SQLite read-only (S51) | done | 0.11.42 (untagged) |
| [181](plans/glyph/181-database-credentials.md) | Database credentials: `~/.pgpass`, `~/.my.cnf`, optional keyring, minibuffer prompt (S52) | done | 0.11.43 (untagged) |
| [182](plans/glyph/182-database-postgres.md) | Connections in `databases.toml`, TLS, read-only, PostgreSQL, SQL lexer `glyph-sql` (S53a) | done | 0.11.44 (untagged) |
| [183](plans/glyph/183-database-mysql.md) | MySQL and MariaDB (S53b): `engine = "mysql"` with host or socket, TLS, read-only transactions, rows paged off the connection, `KILL QUERY` to stop and cancel, the MySQL dialect in `glyph-sql` with `DELIMITER`; MariaDB in `make ci`, MySQL 8.4 by `make test-mysql` | done | 0.11.53 (untagged) |
| [184](plans/glyph/184-result-grid.md) | Result grid: aligned cells, header row, pages as it scrolls, copy as TSV / CSV (S54) | done | 0.11.54 (untagged) |
| [185](plans/glyph/185-sql-language.md) | SQL language: `tree-sitter-sequel`, queries, `.sql` files (S55a) | done | 0.11.57 (untagged) |
| [186](plans/glyph/186-sql-console.md) | SQL console: run the statement under the cursor, results in grids, manual commit, questions before dangerous statements (S55b) | done | 0.12.0 (untagged) |
| [187](plans/glyph/187-schema-tree.md) | Schema tree panel, lazily read, rows and definitions, schema cache (S56) | done | 0.12.26 (untagged) |
| [188](plans/glyph/188-database-ssh-tunnel.md) | SSH tunnels for database connections (S57) | done | 0.12.28 (untagged) |
| [189](plans/glyph/189-schema-completion.md) | Schema-aware completion in SQL consoles (S58) | done | 0.12.27 (untagged) |
| [191](plans/glyph/191-database-export.md) | Export to CSV, TSV, JSON and SQL, streamed (S60) | done | 0.12.30 (untagged) |
| [195](plans/glyph/195-database-docker.md) | Databases in Docker containers: by container or compose service, published port, container address or `docker exec` relay, picker of running ones, also over ssh (S61) | done | 0.12.29 (untagged) |
| [196](plans/glyph/196-project-connections.md) | Database connections bound to projects; add, edit, test and remove them in a form, filled from a URL or `.env`, passwords kept in the keyring on a yes (S53c) | done | 0.12.24 (untagged) |
| [235](plans/glyph/235-database-connect-routed.md) | Connections of `databases.toml` open again: `DatabaseConnect` reaches the database helper (dropped since change 182); the app's request dispatch lists every request, so one without a route does not compile | done | 0.12.25 (untagged) |
