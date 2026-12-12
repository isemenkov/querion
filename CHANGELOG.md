# Changelog

All notable changes to this project are documented here. Format:
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions:
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.4.10] - 2026-12-12 (untagged)

### Fixed

- A colored connection's result grid tints its line-number gutter too,
  so the color no longer stops at the gutter's edge.

## [0.4.9] - 2026-12-12 (untagged)

### Fixed

- SQL completion keeps offering columns after `SELECT DISTINCT ON (…)`
  and a comma, and a subquery with `DISTINCT ON` gives its columns
  instead of tables named after its select items.
- SQL completion reads the statement after `EXPLAIN` and its options:
  CTEs, an `INSERT`'s column list and `DELETE … USING` work there too.
- SQL completion knows CTEs of a `WITH` after `INSERT INTO t`, `CREATE
  TABLE … AS` and `CREATE VIEW … AS`, and no longer takes `WITH` for a
  table's alias (`unnest(a) WITH ORDINALITY AS u` is `u`).
- After `LEFT`, `INNER`, `FULL`, `NATURAL` and the other join words
  completion offers keywords, not columns and functions.
- "Around function" in the body of a `CREATE TABLE`, `VIEW`,
  `MATERIALIZED VIEW`, `FUNCTION` or `PROCEDURE` selects the whole
  statement, and "inside function" from the words before the body
  selects the body.
- An SQL comment line starting with `--[[` joins its neighbours into one
  comment.
- `database_export` of a grid whose columns all come from one table
  suggests that table's name for the file again, not the connection's.

## [0.4.8] - 2026-12-12 (untagged)

### Fixed

- Editing a result grid no longer stalls on large results: setting a
  cell, adding, copying, deleting or reverting a row and submitting
  lay out the changed rows alone. On 100 000 rows of 30 columns a cell
  set to `NULL` went from about 400 ms to 0.05 ms, a row added or
  deleted to 0.3 ms; widening a column takes about half as long.
- Result grids draw faster: a 4K frame over a grid takes about half
  the time, and every text pane finds its line breaks faster.
- Profiles from `make bench-profile` nest callers over their callees,
  and their hot tables list whole functions instead of inlined pieces.

## [0.4.7] - 2026-12-09 (untagged)

### Changed

- The app icon shows Querion's own mark, a C holding a database stack
  with a cursor at its foot and the blue bar, in place of Glyph's "G|".

## [0.4.6] - 2026-12-09 (untagged)

### Added

- Connection colors: `color = "#rrggbb"` (or `#rrggbbaa`) on a
  connection in `databases.toml` or the connection form, so production,
  development and local databases are told apart at a glance. The
  Database panel draws the connection's name in the color and tints its
  rows; result grids of its sessions are tinted under their data. The
  tint lies at 20 % over the background, or at the alpha given, and
  follows edits of the file at once.

## [0.4.5] - 2026-12-09 (untagged)

### Added

- A connection with `ssh` may name a Unix socket on the ssh host:
  PostgreSQL's socket directory as `host`, or MySQL's `socket`, in
  `databases.toml`, the connection form and URL or `.env` imports. The
  tunnel forwards to that socket on its ssh connection, so a server
  listening on a socket only is reached, and peer or `auth_socket`
  logins work as the ssh user. A socket that cannot be reached says so,
  with what ssh gave as the reason.
- `A-f` in the connection form finds the database servers on the
  form's ssh host, or on this machine: PostgreSQL and MySQL sockets and
  ports that listen there, and the containers holding a database. The
  one picked fills the form's engine and place; nothing connects until
  a test or a connect.

## [0.4.4] - 2026-12-08 (untagged)

### Added

- Editing a table's rows in its result grid: `c` changes a cell's
  value (a value of several lines opens in a document, set by `:w`),
  `r` and `R` set cells to `NULL` or the column's default, `o` and `O`
  add a row or a copy of one, `d` deletes rows, `u` and `U` drop
  changes. Changes wait with the grid, tinted by the new `grid-changed`,
  `grid-added` and `grid-deleted` theme keys, until `space q s`
  (`database_submit`) applies them all in one transaction after a
  question; `space q v` (`database_changes`) shows the statements first.
  A row changed or deleted by someone else since it was read, or any
  error, applies nothing. Works on PostgreSQL, MySQL, MariaDB and
  SQLite, for a result of one table with its whole primary key, or a
  unique key of `NOT NULL` columns.
- Closing a grid, or quitting, with changes not submitted asks first.

### Changed

- MySQL and MariaDB sessions count the rows an `UPDATE` matched, not
  only those it changed, so a statement's `n rows` includes rows set
  to the value they held.

## [0.4.3] - 2026-12-08 (untagged)

### Security

- `serde_json` 1.0.154 → 1.0.157 for RUSTSEC-2026-0649: deserializing
  a `RawValue` from a map skipped JSON validation.

## [0.4.2] - 2026-12-07 (untagged)

### Added

- `make coverage`: the line coverage of the tests per crate and per
  file, with an HTML report.

### Fixed

- Two database helper tests that failed against MySQL 8.4: a generated
  column MySQL refuses in the export test, and a test user missing the
  privilege MySQL needs to show a routine's body. The MySQL 8.4 tests
  now run in CI.
- When an ssh tunnel's connect attempt ended while its question was
  shown, the next waiting question (another attempt's, or a database
  password) stayed hidden until a key was pressed; it now opens at
  once.

## [0.4.1] - 2026-12-07 (untagged)

### Changed

- Internal restructuring for readability, with no change in behaviour:
  the editor's and the application's state split into smaller parts and
  files, the database UI in one module, one session loop shared by the
  PostgreSQL and MySQL drivers, and numeric conversions in one place.

## [0.4.0] - 2026-12-06 (untagged)

### Removed

- **Breaking:** The file explorer and file operations:
  `file_explorer` (`space e`), `file_explorer_in_current_buffer_directory`
  (`space E`), the dashboard's `e` row and `:explorer-move`,
  `:explorer-copy`, `:explorer-delete`, `:explorer-new`. Moving to the
  trash leaves with them.
- **Breaking:** The second window: `new_window` (`C-w n`, `C-w C-n`)
  and `:new-window`. A second start opens its files in the one window.
- **Breaking:** Symbols, the outline and breadcrumbs: `symbol_picker`
  (`space s`) and the breadcrumbs row over each pane.
- **Breaking:** Label jumps: `goto_label` (`g w`), `select_node_label`
  (`m n`) and search labels.
- **Breaking:** Color swatches and inline hints, `toggle_color_preview`
  (`space t c`); code-block tinting, `toggle_code_blocks` (`space t b`).
- **Breaking:** Completion of buffer words and of paths typed in a
  document; prompts keep their path completion.
- **Breaking:** The Problems and Locations panels: `problems_panel`
  (`space d`), `locations_panel` (`space l`), `next_location` (`] l`),
  `prev_location` (`[ l`), `copy_location` (`space Y`), `:problems`,
  `:locations` and `:copy-location`. Statement errors stay inline.
- **Breaking:** Marks and pickers of places: `set_mark` (`M`),
  `goto_mark` (`'`), `marks_picker` (`space '`), `jump_picker`
  (`space j`), `picker_resume` (`space .`) and `:picker-resume`.
  `jump_backward` and `jump_forward` stay.
- **Breaking:** Picker previews (`A-p`) and the recent-files order of
  the file picker, which now ranks by the match alone.
- **Breaking:** `:profile`; `make profile` and the benches stay.
- **Breaking:** Snippets, Markdown and links in popups, HTML and XML
  tag text objects, and injected languages in the grammars.
- **Breaking:** File icons of languages other than SQL, JSON and
  config files; other files show the plain file icon.
- **Breaking:** `config.toml` keys `code-blocks`, `color-preview`,
  `jump-labels`, `search-labels`, `word-completion`,
  `path-completion`, `breadcrumbs`, `picker-preview` and
  `[panels] problems`, `locations`, `preview-panel-selection`.
- **Breaking:** Theme colors `mark`, `tree-guide`, `markup-heading`,
  `markup-code`, `markup-link`, `explorer-dir`, `explorer-error`,
  `code-block-1` to `code-block-4`, `code-block-scope`, `jump-label`,
  `jump-label-background`, `jump-label-preview`, `jump-target`,
  `inlay-foreground`, `inlay-background` and the `file-icon-*` colors
  other than `file-icon`, `file-icon-config`, `file-icon-json`; the
  `markup.*` syntax names of the `dark` theme.
- **Breaking:** `languages.toml` key `color-formats`.
- The `trash` and `pulldown-cmark` dependencies.

### Changed

- A config, theme, `languages.toml` or keymap still naming a removed
  key or command loads with a warning per entry; the rest applies.

## [0.3.1] - 2026-12-06 (untagged)

### Security

- `pin-project-lite` moves from the yanked 0.2.17 to 0.2.19.

## [0.3.0] - 2026-12-05 (untagged)

### Removed

- **Breaking:** Projects. Recent projects (`project_picker`, `space o`,
  the dashboard's `o` row and its `1`–`9` project rows, `C-o`),
  switching a Querion to another project, the project line on the
  dashboard and the project name in the status bar and window title.
- **Breaking:** Binding connections to projects: `database_bind`
  (`space q b`, `B` in the Database panel), `database_tree_all` (`A`),
  `A-o` and `A-b` in the connections pickers, the form's `projects`
  row and the remove question `from this project or everywhere? p/e`.

### Changed

- **Breaking:** Every connection of `databases.toml` is listed
  everywhere, in file order. A `projects` key is read and ignored with
  one start-up warning, and dropped from a connection Querion rewrites.
- **Breaking:** One Querion runs per user: a start from any directory
  opens a linked window in the running one. The saved layout is one
  `workspace.json` in the state dir, restored wherever Querion starts;
  the old per-project sessions and `projects.json` are no longer read.
- **Breaking:** The file picker, explorer, breadcrumbs and relative
  paths start at the working directory, not its git root.
- **Breaking:** `A-v` in the connection form asks for the `.env` file,
  with the working directory's `.env` filled in; a relative SQLite path
  in it is taken in that file's directory.
- New connections are named `db`. A `.env` host becomes `compose` only
  when exactly one running compose container has that service. The
  Docker picker lists containers in Docker's order.

## [0.2.0] - 2026-12-05 (untagged)

### Removed

- **Breaking:** Git: the status picker, staging and hunks, diff signs,
  the commit, conflict, branch, push, pull and fetch flows, the git
  log and its `[git-log]` key table, the explorer's git column, and
  every `git_*` command with its `space g`, `] g`, `[ x`, `m g` keys.
- **Breaking:** Language servers: diagnostics, hover, completion,
  signature help, go to definition and the other `goto_*` commands,
  references, rename, code actions, workspace symbols, inlay hints,
  `lsp_messages` and `:lsp-restart`. Diagnostics now come from the
  database console alone; hover shows them.
- **Breaking:** `languages.toml` loses `language-server` tables and
  their keys (`command`, `args`, `initialization-options`, `features`,
  `except-features`, `roots`, `when-package`, `unless-package`);
  `config.toml` loses `syntax-completion`. A file still naming them
  is refused as any unknown key is.
- **Breaking:** The `laravel` and `snippets` experiments with their
  `exp_snippets_*` commands; completion inserts plain text.
- **Breaking:** Global search (`global_search`, `space /`, `:grep`,
  the picker's `/` and `#` prefixes), the hex view (`hex_toggle`,
  `space t h`; binary files open read-only as text), the markdown
  preview, `open_diagnostic_docs` (`space K`) and `format_selections`
  (`=`); `format` formats the whole document.
- **Breaking:** Remote projects over SSH: `querion ssh://…`,
  `ssh_connect` (`space O`), `ssh_reconnect` (`space R`). Recent
  projects on SSH hosts are dropped from the list. Tunnels and Docker
  over SSH stay.
- **Breaking:** Grammars other than SQL, JSON and TOML, and the
  languages that used them.
- **Breaking:** Theme keys of the removed features: `git-*`, `diff-*`,
  `conflict*`, `signature-active`, `snippet-tabstop`, `picker-group`.

### Fixed

- A SQL string spanning lines no longer turns number-colored on its
  other lines when its start is edited to begin with a digit.

## [0.1.0] - 2026-12-04 (untagged)

### Added

- Querion starts from Glyph 0.12.30 with its database features:
  connections to PostgreSQL, MySQL / MariaDB and SQLite, local, over
  SSH and in Docker containers, credentials from `~/.pgpass`,
  `~/.my.cnf`, the keyring or a prompt, the SQL console, result grids,
  the schema tree, schema-aware completion and export. Glyph's editor
  and its other tools come along until they are trimmed.

### Changed

- The application is Querion: binaries `querion` and `querion-db`,
  desktop entry `querion.desktop`, window app id `querion`.
- Config, state and runtime files live under `querion`
  (`~/.config/querion`, `~/.local/state/querion`, …); Glyph's are not
  read. Keyring entries carry `application=querion`, so Glyph's are
  not found.
- Environment variables start with `QUERION_` (`QUERION_LOG`,
  `QUERION_PRESENT_MODE`, …).
