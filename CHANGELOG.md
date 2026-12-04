# Changelog

All notable changes to this project are documented here. Format:
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions:
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.12.30] - 2026-12-04 (untagged)

### Added

- `database_export` (`space q e`): writes the rows of the focused
  grid's statement, or of the table selected in the Database panel, to
  a file as CSV, TSV, JSON, JSONL or SQL `INSERT`s. The statement runs
  again whole in a read-only session of its own, as one snapshot; the
  file is written by the helper through a temporary file, with
  progress in the message, and `database_cancel` stops it.

## [0.12.29] - 2026-12-04 (untagged)

### Added

- Databases in Docker containers: `docker = "<container>"` or
  `compose = "<project>/<service>"` in `databases.toml` and the
  connection form, in place of `host`, with `docker-context` to pin a
  context and `docker-password = false` to keep the container's
  variables unread. The container is looked up at every connect, so a
  recreated one is found, and reached by the host network, its address
  on a bridge, a published port or a relay through `docker exec` (with
  `bash`, `socat` or `nc` in the image), the next one tried when one
  stays silent. The password of the official images' variables (also
  `_FILE`) is used when the server asks for one. With `ssh`, docker
  runs on the ssh host through the tunnel's master. Keyring items of a
  container carry its name and context.
- `database_docker` (`space q o`) picks a running container that holds a
  database and connects with the user and database its image names;
  `database_docker_save` (`space q O`) opens that connection in the form
  to keep it, bound to the project. Such connections show as
  `<name> (docker)`. A `.env` import whose host is a service of the
  project's compose containers takes `compose` in its place.

## [0.12.28] - 2026-12-03 (untagged)

### Added

- Database connections through ssh: `ssh = "host"` (or `user@host`,
  `ssh://[user@]host[:port]`) in `databases.toml` and the connection
  form reaches `host` and `port` as seen from that machine, `127.0.0.1`
  when `host` is left out. Glyph opens a private OpenSSH master per ssh
  host and a forward from a Unix socket per server, shared by every
  session and closed 30 s after the last one; the user's `LocalForward`,
  `RemoteCommand` and `ControlMaster` are left out. ssh's questions
  come in the minibuffer and are not kept. TLS names are checked against
  `host`; MySQL goes through a port of this machine only Glyph's own
  helper may use, as its driver has no TLS over a socket. When ssh ends
  the sessions are lost, and the next statement opens the tunnel and
  the session again. `tab` completes the form's `ssh` host, and in a
  remote Glyph `.env` sets it to the project's target.

## [0.12.27] - 2026-12-03 (untagged)

### Added

- Schema-aware completion in consoles and documents bound to a
  connection: tables, views and CTEs after `FROM`, `JOIN`, `INTO`,
  `UPDATE` and `TABLE`; an alias's or table's columns after `name.`,
  a schema's tables after `schema.`; in an expression the columns of
  the statement's tables (aliases, subqueries, CTEs and outer queries
  resolved), then functions, then keywords; after `JOIN … ON` the
  foreign-key condition when exactly one key fits; the columns not yet
  listed in `INSERT INTO t (`. Names are quoted and schema-qualified
  where needed; columns show their type and comment. The schema is read
  when a document is bound and again on refresh, after DDL and on
  reconnecting.

## [0.12.26] - 2026-12-03 (untagged)

### Added

- The Database panel (`database_tree`, `space q t`; left dock,
  `[panels] database`): the project's connections as a tree of
  schemas, tables, views, routines and their columns, indexes, keys and
  triggers, each level read when first opened, at most 5 000 entries a
  level. Its own keys (`[database-tree]`): `o` the rows in a grid, `c`
  the console, `y` copies the quoted name, `d` shows the statement that
  makes the object, `r` reads it again, `s` shows system schemas, `A`
  every connection; `a`, `e`, `D` and `B` add, edit, remove and bind
  the selected connection. The tree reads in a read-only session of
  its own, closed after 10 idle minutes, and reads again after a
  console statement creates, alters or drops something.

## [0.12.25] - 2026-12-03 (untagged)

### Fixed

- Connections of `databases.toml` open again: connecting by name
  (`database_connect`, `database_console`) never reached the database
  helper and did nothing.

## [0.12.24] - 2026-12-03 (untagged)

### Added

- Database connections belong to projects: `projects` in
  `databases.toml` binds a connection to directories or `ssh://`
  projects (every project without it, none with `[]`). The connections
  pickers list the project's connections first, then the shared ones;
  `A-o` shows all with their projects. `database_bind` (`space q b`,
  `A-b`) binds a connection to this project or unbinds it.
- Connections are added, changed and removed from inside Glyph:
  `database_add` (`space q N`, `A-n`), `database_edit` (`space q C`,
  `A-e`) and `database_remove` (`space q D`, `A-d`). The form shows
  every field with its default and its problem; `A-s` saves into
  `databases.toml`, keeping its comments and layout; `A-t` tests the
  values with a read-only session; `A-u` fills it from a connection
  URL, typed unseen; `A-v` fills it from the project's `.env`
  (`DATABASE_URL` or Laravel's `DB_` values), connecting nowhere.
- A password typed in the form (`A-k`), from a URL or `.env`, or
  accepted by a test is kept in the keyring on save when asked to, and
  never written to a file. Removing a connection deletes its stored
  password; changing its host or user offers to forget the old one.
  An open session of a changed connection shows `(changed)`.

## [0.12.23] - 2026-12-03 (untagged)

### Changed

- Mutation runs limit the data memory of each test process to 2 GiB
  (`MUTANTS_TEST_MEM` to change it). A mutant that loops while
  allocating now fails on its own once it holds 2 GiB instead of
  filling the container until the kernel kills a process, possibly
  another worker's build or test.
- Mutation runs terminate the tests still running once one test fails,
  so a caught mutant no longer waits for a slow or leaking test and
  can't turn into a timeout.

## [0.12.22] - 2026-12-03 (untagged)

### Changed

- The mutants the 2026-11-30 mutation run missed in the editor are
  covered where a test can show them: new tests for kept code block
  edges (chunks kept or dropped through edits and new trees, line
  signatures, turning blocks off and a new tab width), color swatches
  (function length, server colors at the text's end, views far apart,
  a new language, the server's debounce), the loader of restored views
  and previews, breadcrumbs of commit messages and result grids, row
  moves on wrapped lines and completion styles; the paste size check
  uses the whole-file limit's own check. The equivalent ones are
  excluded from mutation runs with their reasons.

## [0.12.21] - 2026-12-01 (untagged)

### Changed

- The mutants the 2026-11-30 mutation run missed in syntax handling
  are covered where a test can show them: new tests for layer edits and
  lookups over many layers, host and layer ranges, injected ranges cut
  at host gaps, indentation after block headers, imports and Vue
  component tags, selection shrinking into injected layers, changed
  ranges and grammar flags; the equivalent ones are excluded from
  mutation runs with their reasons.

## [0.12.20] - 2026-12-01 (untagged)

### Added

- `A-J` / `A-K` move to the next / previous file: in the git status
  and commit files pickers to the next file row, past group headers and
  folders; in project search and Locations to the first row of the next
  file, or back to the start of the previous one.

## [0.12.19] - 2026-12-01 (untagged)

### Changed

- The mutants the 2026-11-30 mutation run missed in the SSH remote,
  database helper protocol, language server client and config readers
  are covered: new tests for packet framing and its limits, SFTP
  extensions and file types, remote targets, row and error limits and
  error texts; a buffer reset no input reached removed, and the
  equivalent ones excluded from mutation runs with their reasons.

## [0.12.18] - 2026-12-01 (untagged)

### Changed

- The mutants the 2026-11-30 mutation run missed in the SQL reader are
  covered: new tests for numbers, dollar quotes, MySQL executable
  comments and `DELIMITER`, danger checks and statement splitting; code
  no input could steer removed, and the equivalent ones excluded from
  mutation runs with their reasons.

## [0.12.17] - 2026-12-01 (untagged)

### Fixed

- Git signs mark the same lines as `git diff` when a change sits in or
  next to a long run of equal lines, such as a line removed from 300
  blank lines in a large file.

## [0.12.16] - 2026-12-01 (untagged)

### Changed

- The mutants the 2026-11-30 mutation run missed in the text core are
  covered: new tests for diff trimming, long grapheme clusters and line
  spans, and the equivalent ones excluded from mutation runs with their
  reasons.

## [0.12.15] - 2026-12-01 (untagged)

### Fixed

- Code formatting that failed the CI check.

## [0.12.14] - 2026-11-30 (untagged)

### Changed

- Inline diagnostic rows are built about 1.7× faster after a language
  server publishes many diagnostics.

## [0.12.13] - 2026-11-30 (untagged)

### Changed

- Profile runs compare head with its parent by default instead of
  `master`, which is the dispatched commit itself; when base and head
  are one commit, head is profiled once and the summary says so.
- Profile timings run twice per tree, base and head taking turns per
  bench; the divan table shows each tree's mean, a noise column and
  marks changes within twice the noise.

### Fixed

- Hot-function tables name libc's functions (`memcpy`, `malloc`
  internals) instead of one `[libc.so.6]` row, and show JIT-compiled
  shaders as `[JIT code]`.

## [0.12.12] - 2026-11-30 (untagged)

### Fixed

- `move_text_down` of a selection ending in an empty line, past a last
  line without a break, no longer leaves the normal-mode cursor on a
  line break: the block sits on the line's content.

## [0.12.11] - 2026-11-30 (untagged)

### Fixed

- Profile runs no longer fail after profiling a bench with many hot
  functions: the hot-function table takes its rows without `head`,
  whose early exit killed `sort` and stopped the run before base was
  profiled.

## [0.12.10] - 2026-11-30 (untagged)

### Fixed

- Mutation runs no longer pay for a Hetzner server on a commit whose
  tests fail: the `Mutants` workflow first waits for `CI` on the commit
  and stops before creating a server unless it passed. Mutation runs
  give each test 20 s instead of 5 s, which failed tests that pass, and
  `CI` fails when a test of a pure crate takes over 10 s. The grid row
  and byte cap test takes 0.3 s instead of 12 s.

## [0.12.9] - 2026-11-30 (untagged)

### Fixed

- Hetzner mutation and profile runs, and the full check on push, no
  longer fail when the GitHub Actions cache cannot be written; the
  next build is only slower. The profile run's default `max-price`
  rises from 0.10 to 0.15 EUR/h net, so a default dispatch finds the
  cheapest type with 4 dedicated vCPUs.

## [0.12.8] - 2026-11-30 (untagged)

### Changed

- Hetzner mutation and profile runs only take servers at or under an
  hourly price cap (`max-price`), retrying when those are sold out
  instead of taking a dearer type. Mutation runs go on until done,
  capped by cost per run (`max-cost`) instead of fixed hours, and the
  job summary shows what the server cost.

## [0.12.7] - 2026-11-30 (untagged)

### Added

- The status bar shows the project's name after the mode, and window
  titles read `<project> — Glyph`, so windows on different projects
  can be told apart.

## [0.12.6] - 2026-11-30 (untagged)

### Fixed

- A language server that exits at start is reported by its exit
  status, without a broken pipe error before it.

## [0.12.5] - 2026-11-30 (untagged)

### Fixed

- The rust-analyzer tests wait for each answer before asking again and
  retry the rename itself, so they pass on slow machines.

## [0.12.4] - 2026-11-30 (untagged)

### Fixed

- The rust-analyzer rename and format test retries both steps until
  the server is ready, so it passes on slow machines.

## [0.12.3] - 2026-11-29 (untagged)

### Added

- Cloud CI: the full check runs on Ubicloud for every push to `master`
  (or by hand on a branch), with formatting checked instead of applied.
- Mutation runs (`Mutants` workflow: changed crates, all, or a diff)
  and benchmark profiling runs (`Profile` workflow: base against head,
  flamegraphs, differential flamegraphs, hot functions and divan
  timings) on Hetzner Cloud servers created for one run and deleted
  after it; a reaper deletes servers left past their deadline.
- A weekly check opens a "Mutation run due" issue when a run is due.
- `make bench-profile` records `glyph-bench` benches with perf into
  flamegraphs, hot-function tables and divan timings.
- `make mutants ARGS="--changed-since <rev|last>"` mutates only the
  pure crates changed since a revision or the last run.

### Changed

- A mutation run is due when the last one is 14 or more days old and a
  pure crate changed since its commit; `Last run:` records the commit.
- `make deps-check` also reports the pinned GitHub Actions, `hcloud`
  CLI and Actions runner against their newest tags.
- `make ci` also runs shellcheck over the scripts and the CI scripts'
  tests.

## [0.12.2] - 2026-11-29 (untagged)

### Fixed

- No crash when drawing an image of certain odd sizes, such as the
  start dashboard's logo at some window sizes.

## [0.12.1] - 2026-11-28 (untagged)

### Fixed

- `tab` in insert mode inserts one indentation step: a tab in
  tab-indented files, else spaces up to the next indent stop; before,
  it inserted nothing. An open completion menu and a snippet's tabstops
  still take `tab` first.

## [0.12.0] - 2026-11-28 (untagged)

### Changed

- **Breaking:** a database connection without `read-only = true` in
  `databases.toml` opens read-write, as does a file opened with
  `database_open`; before, every connection was read-only. Writes are
  kept in a transaction until `database_commit`; `commit = "auto"` on a
  connection commits each statement instead.
- `database_statement` runs in the focused console's connection when
  there is one, and asks first before a dangerous statement.
- `database_cancel` and `database_disconnect` act on the focused
  console's connection too; disconnecting with uncommitted changes asks
  first.

### Added

- SQL consoles: `database_console` (`space q q`) opens a connection's
  console file, connected; `database_attach` (`space q a`) binds any
  document to a connection. Each console has a connection of its own.
- `database_run` (`space q r`) runs the selected statements, else the
  statement under the cursor; `database_run_all` (`space q R`) runs the
  whole document one statement at a time, stopping at the first error.
  Results open as grids in a split below the console, replacing the
  last run's unless pinned with `database_pin` (`space q p`); an error
  is marked at its place in the statement.
- Transactions: `database_commit` (`space q w`), `database_rollback`
  (`space q u`) and `database_commit_mode` (`space q m`); the status
  bar shows an open or failed transaction and auto mode.
- Questions before an `UPDATE` or `DELETE` without a `WHERE`, `DROP`,
  `TRUNCATE`, `ALTER … DROP`, and on MySQL a statement that commits the
  open transaction; before closing a console, disconnecting or quitting
  with uncommitted changes, which are rolled back, never committed.
- The `database messages` document collects the servers' notices and
  the consoles' errors.

## [0.11.60] - 2026-11-27 (untagged)

### Fixed

- The dashboard's logo is sharp: it is drawn from a copy resized to
  exactly the screen pixels it covers, made again when the window, the
  font or the scale changes, instead of a smaller copy the GPU blurred.

### Changed

- The dashboard's logo is a little larger: up to 16 lines high instead
  of 12, and up to 35 % of the window's lines instead of 30 %.

## [0.11.59] - 2026-11-27 (untagged)

### Fixed

- A file opened from the git status picker's Changes rows shows its
  inline changes against the staged file, as the row's preview did: a
  file added and then edited shows its removed lines, and a file with
  staged changes shows only what is not staged yet. Staged rows and
  `git_diff_toggle` show the changes against `HEAD` as before.

## [0.11.58] - 2026-11-27 (untagged)

### Fixed

- Inline changes shown in a file come back after going to another file
  (a declaration, the buffer picker, a tab) and returning; the file
  gone to keeps its own setting instead of losing or taking over the
  first one's.

## [0.11.57] - 2026-11-27 (untagged)

### Added

- SQL files (`.sql`, `.psql`, `.mysql`, `.pgsql`, `.ddl`, `.dml`)
  highlight, indent and outline: one grammar for PostgreSQL, MySQL and
  SQLite, with statements, column lists, arguments and comments as
  text objects, `--` comments joined, tables with their columns, views,
  functions, procedures, triggers and indexes in the symbol picker and
  breadcrumbs, and a database file icon. Statements the grammar does
  not know keep their keywords colored.

## [0.11.56] - 2026-11-27 (untagged)

### Changed

- The git log's commit files picker (`d`) shows the commit's files as
  a tree under their folders, like the git status picker: each folder
  shows `+a −d` summed over its files, `ret` on a folder and
  `A-h` / `A-l` / `A-H` / `A-L` fold, and folds stay for the next
  commit of the same repository while Glyph runs.

## [0.11.55] - 2026-11-27 (untagged)

### Fixed

- A commit message no longer starts from an earlier commit's message
  after more commits, a pull or a branch switch.
- An open commit message's heading and staged files follow the
  repository: a branch switch, staging and unstaging, `git_commit` and
  `git_commit_amend` update them, the text above left as typed.

## [0.11.54] - 2026-11-26 (untagged)

### Added

- Results show as a grid: cells in aligned columns, numbers to the
  right, the column names in a row that stays as the rows scroll, key
  columns marked, `NULL` dimmed, rows numbered from 1. More rows are
  read as the view nears the end, `g e` reads to the last row (`esc`
  stops), and the status line counts the rows (`1 200+ rows`).
- Grid keys: `tab` / `S-tab` and `J` / `K` select cells, `x` rows,
  `X` the column; `y` / `Y` copy the selected cells whole as
  tab- or comma-separated values, `A-y` / `A-Y` with the column names;
  `ret` shows the whole value, JSON indented; `=` fits a column, `>`
  and `<` widen and narrow it.

### Fixed

- With breadcrumbs on, the status line no longer covers the last text
  row of a pane.

## [0.11.53] - 2026-11-26 (untagged)

### Added

- MySQL and MariaDB connections, read-only: `engine = "mysql"` in
  `databases.toml`, with `host` and `port` (3306) or `socket`, and the
  TLS keys of PostgreSQL. Passwords come from `~/.my.cnf`, the keyring
  or the prompt; `caching_sha2_password`, `mysql_native_password` and
  MariaDB's `ed25519` log in, a clear-text password is refused, and the
  server cannot ask for a file of this machine.
- Rows read as the server sends them, a page at a time; a later
  statement, closing the result or cancel stops the statement on the
  server.

## [0.11.52] - 2026-11-26 (untagged)

### Changed

- Popups (hover, completion menu and its documentation, signature
  help) have rounded corners; the completion menu and its
  documentation read as one box.

## [0.11.51] - 2026-11-26 (untagged)

### Added

- **Experimental:** `laravel`: in a project with `artisan`, PHP files
  get Laravel's language server (`laravel-lsp`) as a second server
  after Intelephense, with completion, hover, go to definition and
  diagnostics for routes, views, config and env keys, translations and
  Inertia pages. Install it yourself: download
  `server-<version>-x64-linux` from the laravel/lsp releases, rename it
  to `laravel-lsp` and put it on `PATH`. When the project has a compose
  file with a service that mounts it, PHP runs in that service; else
  the server finds PHP itself. `:lsp-restart` looks for the service
  again.
- **Experimental:** `exp_laravel_routes`: a picker of the project's
  routes (method, URI, name, action) that opens the route's controller
  method. No key is bound.
- `roots-required = true` on a language server entry: it runs only
  where one of its root markers is found.

## [0.11.50] - 2026-11-25 (untagged)

### Fixed

- The rust-analyzer tests check their crate in its own target
  directory instead of the workspace's, so they no longer wait on its
  build lock.

## [0.11.49] - 2026-11-25 (untagged)

### Added

- `tree-guide` color key.

### Changed

- Tree guides in the git status and outline pickers and the inline
  diagnostics' connectors are drawn as thin lines with rounded corners
  instead of box-drawing characters.

## [0.11.48] - 2026-11-25 (untagged)

### Added

- Git status groups drawn as section bars with their icon, color and
  count; the group scrolled into stays pinned at the top; `A-j` / `A-k`
  jump between groups; a selected group header shows the actions that
  apply to it.
- `picker-group` color key.

## [0.11.47] - 2026-11-25 (untagged)

### Added

- `git_log_reword` (`R` in the git log) changes the message of a commit
  on the current branch; later commits are rewritten, the work tree and
  staged changes stay.

## [0.11.46] - 2026-11-25 (untagged)

### Added

- `git_log_files` (`d` in the git log) lists the files a commit changed
  and opens each read-only as it was in that commit, its changes marked
  against the parent.

## [0.11.45] - 2026-11-25 (untagged)

### Added

- `git_log_switch` (`c` in the git log) switches to the branch or tag
  on the commit under the cursor, or detaches `HEAD` there. Several
  refs on the row open a picker of them; a row without one asks
  `detach HEAD at <hash>? (y/n)`.

### Changed

- Switching to a remote branch whose local branch is checked out says
  `already on <branch>` instead of switching to it again.

## [0.11.44] - 2026-11-25 (untagged)

### Added

- PostgreSQL connections, read-only. Named connections live in
  `databases.toml` in the config dir, reloaded as it is saved; `space q
  ,` (`database_config`) opens it, made with a commented example, and
  `space q c` (`database_connect`) picks one to open. Passwords come
  from `~/.pgpass`, the keyring or the prompt, never from the file.
- TLS to servers, checked against the system's or a given CA by
  default; `prefer` for loopback hosts, client certificates.
- The status line of a result shows its connection: `<name> RO`,
  `connecting to <name>…`, or `<name> disconnected`. A lost connection
  connects again on its next statement.
- Rows read as the server prints them, a page of 200 at a time; a
  result not read on for 5 minutes is closed.

## [0.11.43] - 2026-11-25 (untagged)

### Added

- Passwords of database connections, for the engines to come: read from
  `~/.pgpass` (or `$PGPASSFILE`) and `~/.my.cnf`, from the desktop
  keyring where a connection turns it on, else asked for in the
  minibuffer as a secret. `space q k` (`database_forget_password`)
  deletes one from the keyring. No Glyph file holds a password.

### Fixed

- With two windows, a second question of git or ssh waits until the one
  another window shows is answered; it took the answer of the first.

## [0.11.42] - 2026-11-25 (untagged)

### Added

- SQLite files, read-only: `space q f` (`database_open`) opens one,
  `tab` completing the path, `space q i` (`database_statement`) runs a
  statement, its rows shown as tab-separated text; `space q n`
  (`database_more`) reads the next page, `space q x`
  (`database_cancel`) cancels, `space q d` (`database_disconnect`)
  closes the file.
- The drivers run in a helper program, `glyph-db`, installed beside
  `glyph` and started on the first use. Its loss closes the connections
  with one message and touches no document; `space q X`
  (`database_restart`) stops it.

## [0.11.41] - 2026-11-25 (untagged)

### Added

- Default keys: `space t h` toggles the hex view, `space O` starts a
  Glyph on an `ssh://` target, `space R` connects to it again.

### Changed

- The hex view and ssh projects are no longer experimental: they are
  always on. A binary file up to 32 MiB opens as its read-only hex dump
  in place of lossy text, `glyph ssh://…` needs no setting, and recent
  projects on ssh hosts are recorded and listed. `[experimental] hex`
  and `ssh` now warn that no such experimental feature exists.
- Their commands lost the `exp_` prefix: `hex_toggle`, `ssh_connect`,
  `ssh_reconnect`. A `keymap.toml` binding to an old name warns and is
  ignored.

## [0.11.40] - 2026-11-25 (untagged)

### Added

- Language server errors are shown. A go to, hover, rename, code
  action, format or completion you asked for says why it got no answer
  (`typescript-language-server: definition failed: …`, `vls ended
  before answering`); what a server shows, its crash and its failed
  start are said in the minibuffer.
- `space L` (`lsp_messages`, `:lsp-messages`) lists the language
  servers with their state and everything they said: errors, warnings,
  crashes with the last lines of their stderr. `ret` copies a message.
- A mark in the status bar (`LSP!` with `icons = false`) while a
  language server of the file is missing, failed, crashed or stopped,
  or has an error not seen in the list yet.
- Commands that need a language server say what it is doing in place of
  `no language server for this file`: starting, not found, failed,
  crashed or stopped.
- A definition that comes 1 s or more after it was asked, the cursor
  moved, says so.

### Fixed

- A request a server drops because the text changed, or gives up, no
  longer waits for ever, nor does one out as its server ends or is
  restarted.
- With several servers one's empty answer no longer hides another's
  error, nor `no definition found` that Volar's TypeScript server
  failed or ended.
- A `window/showMessageRequest` is answered instead of refused.
- A server writing bytes that are not UTF-8 to its stderr no longer
  stops Glyph from reading it.

## [0.11.39] - 2026-11-25 (untagged)

### Added

- The loader shows the work language servers report, such as indexing,
  loading a project or `cargo check`, with its message and percentage:
  `rust-analyzer: Indexing  3/41 (core)  7%`. A go to definition, hover
  or other request made meanwhile says what it waits for:
  `definition: Initializing JS/TS language features…  12s`.

## [0.11.38] - 2026-11-24 (untagged)

### Added

- A loader at the right end of the minibuffer, in every window and
  over the dashboard and pickers: a spinner, what runs, its seconds
  from 3 s on and `+N` for the others, once background work you wait
  for takes 300 ms. It covers opening, saving, checking and restoring
  files, pasting, formatting, file operations (`copying 3/12`), git
  commands with the progress of push, pull and fetch, project starts
  and switches, language servers starting and what they are asked, and
  a quit or switch waiting for a save.
- Over ssh: the loader and the dashboard show the connection; a failed
  connect keeps its reason on the dashboard; a host that does not
  answer for 5 s is named in the loader and the status bar; a question
  of ssh hidden by an open picker or explorer says so.
- Empty pickers, explorers and previews say `loading…`, and panes of a
  restored session `opening <name>…`, with the file's name in their
  status line.

### Changed

- The messages `push…`, `pull…`, `fetch…`, their progress,
  `committing…`, `switching to <name>…` and `loading history…` are in
  the loader, where no key clears them.
- The `…` after a picker's count is a spinner.

### Fixed

- Over ssh, the file explorer and the file picker opened before the
  connection was there stayed empty or stopped with an error; they
  list once the project is known.

## [0.11.37] - 2026-11-24 (untagged)

### Added

- Paste into the `:` line, search and every other text prompt, git's
  password questions included: `C-v` or `C-V` (Ctrl+Shift+V) pastes
  the system clipboard at the cursor, `C-r` then a register name
  inserts that register, as in insert mode. Pasted text becomes one
  line: a trailing line break is cut, other line breaks and tabs
  become spaces.

## [0.11.36] - 2026-11-24 (untagged)

### Changed

- `git_status` (`space g g`) opens on the row it was last closed on,
  at the same place in the list, for each repository root while Glyph
  runs. A file no longer listed selects its nearest folder or group;
  the query and marks start empty as before.

## [0.11.35] - 2026-11-24 (untagged)

### Added

- **Experimental:** with `[experimental] ssh = true`, projects worked
  in over ssh join the recent projects in `space o` and on the
  dashboard, labelled with their `ssh://` target after a remote icon.
  Picking one starts a new Glyph on that target; a host being down
  never hides it, and `A-d` forgets it. A recent projects file holding
  one is refused by older Glyph builds, which replace it on their next
  write.
- **Experimental:** `tab` in the `exp_ssh_connect` prompt completes
  the host from the `Host` lines of `~/.ssh/config` and
  `/etc/ssh/ssh_config` (following `Include`), the recent remote
  projects and the targets typed before.

## [0.11.34] - 2026-11-24 (untagged)

### Added

- **Experimental:** with `[experimental] ssh = true`, `glyph
  ssh://[user@]host[:port]/path` opens a Glyph whose files live on that
  host, through the system's OpenSSH client and its `~/.ssh/config`.
  Opening, saving, the check for changes on focus, the file picker and
  the explorer work over SFTP; nothing is installed on the server.
  Passwords, passphrases and host-key questions are asked in the
  minibuffer and never stored. Git, language servers, formatting,
  project search and file operations are not available over ssh yet.
- **Experimental:** `exp_ssh_connect` starts a Glyph on an `ssh://`
  target typed in a prompt, and `exp_ssh_reconnect` connects a remote
  Glyph again after its connection was lost.

## [0.11.33] - 2026-11-24 (untagged)

### Added

- **Experimental:** with `[experimental] hex = true`, binary files up
  to 32 MiB open as a read-only hex dump, and `exp_hex_toggle`
  switches a file between text and hex.

## [0.11.32] - 2026-11-24 (untagged)

### Added

- The dashboard names the open project under the version, with its
  git branch when it is in a repository; the branch follows switches
  made in Glyph or outside it while the dashboard is open.

## [0.11.31] - 2026-11-24 (untagged)

### Changed

- Typing in files with many injected parts (long Markdown files, PHP
  and HTML templates with many scripts and styles) is faster: an edit
  moves only the embedded code around it at once, the rest when it
  is next shown or read.

## [0.11.30] - 2026-11-24 (untagged)

### Added

- Markdown: `.md` and `.markdown` files show headings by level, bold,
  italic, strikethrough, code spans, links and their URLs, images,
  quotes, list markers, task boxes and tables in color, bold headings
  and strong text, italic emphasis and quotes. Fenced code is colored
  in its own language (```` ```rust ````, ```` ```ts ````,
  ```` ```rust,ignore ````, ```` ```{.python} ````), HTML blocks and
  tags as HTML, `+++` front matter as TOML. The outline lists the
  headings nested by level, the function text object selects a
  heading's section, the comment one an HTML comment, and the code
  block boxes cover fences, quotes and tables, all without a server.
  `marksman` is the language server when installed (links,
  references, heading completion and rename, broken-link
  diagnostics).

### Changed

- Finding the injected code of a file with thousands of injections is
  faster: 0.4 s became 0.15 s for 1 MB of Markdown.

## [0.11.29] - 2026-11-24 (untagged)

### Fixed

- Go to definition on a Vue component tag such as `<UserAccountBalance`,
  its name in `components:`, its import or its import path reaches the
  component's file when the server cannot: Vetur in Vue 2, and the
  TypeScript server while a Vue 3 project loads. Paths relative to the
  file and `@/`-style aliases of `jsconfig.json` or `tsconfig.json` are
  followed, through folders with an `index` file and barrel files.
- Go to definition, references and workspace symbols no longer jump to
  or list places in files that do not exist; with nothing left the
  editor says `no definition found` (or the kind's message).

## [0.11.28] - 2026-11-24 (untagged)

### Fixed

- Vue 2 files served by Vetur no longer show `Property 'x' does not
  exist` errors in the template for computed properties and methods of
  a component using Vuex's `mapGetters`, `mapState` or `mapActions`:
  Vetur's template expression check is off. Template hover, go to
  definition and the other checks stay.

## [0.11.27] - 2026-11-24 (untagged)

### Fixed

- `make ci` passes again: the dashed underline code no longer trips
  clippy's cast lints and two test asserts are formatted. No change in
  behaviour.

## [0.11.26] - 2026-11-24 (untagged)

### Added

- A `[[language.language-server]]` entry takes `roots`, file names
  marking its own project root in place of the language's, found the
  same way; without a match the server keeps the language's root.

### Fixed

- Vetur (`vls`, Vue before 2.7) starts in a Vue app nested in a larger
  project, where its `vue.config.js`, `jsconfig.json` or
  `tsconfig.json` is, so imports through the app's path aliases such
  as `@/` resolve.

## [0.11.25] - 2026-11-24 (untagged)

### Changed

- Diagnostic underlines are dashed, one dash per character cell like
  the rule beside the cursor's code block, in the severity color.
  Snippet tabstops keep their solid line.

## [0.11.24] - 2026-11-24 (untagged)

### Fixed

- The dashed rule beside the cursor's code block is drawn left of the
  block's box instead of inside it, so it no longer covers the first
  character of a top-level block's rows; there it shows in the gap
  between the gutter's diff column and the text.

## [0.11.23] - 2026-11-23 (untagged)

### Added

- Vue: `.vue` files are highlighted in every block, with the template's
  `{{ … }}` and directive values (`v-if`, `v-for`, `:prop`, `@event`,
  `#slot`) as TypeScript, `<script>` as JavaScript or (`lang="ts"`,
  `"tsx"`) TypeScript, and `<style>` as CSS or (`lang="scss"`) SCSS;
  text objects, outline and indentation follow the blocks. Projects with
  Vue 2.7 or 3 get Volar (`vue-language-server`) together with
  `typescript-language-server`, which reads `.vue` files through
  `@vue/typescript-plugin` and is the same process as the project's
  JavaScript and TypeScript files; Volar's TypeScript requests are
  passed to it. Projects with an older Vue get Vetur's `vls`.
- Several language servers per language: `[[language.language-server]]`
  lists them in priority order (the single table still works).
  Diagnostics, completion and code actions come from all of them;
  hover, signature help, go to, references, rename and symbols from
  the first that has an answer; formatting from the first that formats.
  An entry takes `features` or `except-features` to limit what it is
  used for, and `when-package` / `unless-package` to run only where an
  npm package is, or is not, installed in a matching version (such as
  `vue = "<2.7"`). `:lsp-restart` restarts all of a file's servers.

## [0.11.22] - 2026-11-23 (untagged)

### Added

- Move text: `A-j` / `A-k` (`move_text_down` / `move_text_up`) move
  the lines of each selection down / up, reindented from the syntax
  tree; `A-h` / `A-l` (`move_text_left` / `move_text_right`) move a
  selection inside its line, or dedent / indent the lines of a cursor
  or of selected lines. Selections move with the text, a count repeats
  the move, and a run of moves undoes in one step.

## [0.11.21] - 2026-11-23 (untagged)

### Added

- Search labels: with `search-labels = true` in `config.toml` (off by
  default), `/` and `?` label the visible matches while the pattern is
  typed, and typing a label accepts the search at that match. Labels
  skip the characters that follow a visible match, so those keep
  extending the pattern.

## [0.11.20] - 2026-11-23 (untagged)

### Added

- Node labels: `m n` labels every syntax node around the selection at
  once, smallest first, and typing a label selects that node. `A-i`
  then shrinks back one node at a time, as after pressing `A-o` that
  often. In select mode the other selections stay.

## [0.11.19] - 2026-11-23 (untagged)

### Added

- Breadcrumbs: a row over each pane shows the file's directories, its
  type icon, name and modified mark, then the symbols around the
  cursor with their kind icons. They follow the cursor as you type and
  refresh once typing pauses. Clicking a symbol opens the outline on
  it; clicking the file or a directory opens the explorer there. The
  outline opens at once when the symbols are up to date.
- `breadcrumbs` in `config.toml`: `full` (default), `file` (no
  directories), `symbols` (symbols only) or `off` (no row).

## [0.11.18] - 2026-11-23 (untagged)

### Added

- Colors in a file show a swatch before them: hex, CSS color functions
  and, per language, CSS color names, and colors from the language
  server. `color-preview` in `config.toml` and `color-formats` in
  `languages.toml` set them, `toggle_color_preview` (`space t c`)
  flips them. CSS and SCSS files find every form, HTML all but names.

## [0.11.17] - 2026-11-23 (untagged)

### Added

- Themes and `[colors]` take `inlay-foreground` and
  `inlay-background`, for text shown inside lines that is not part of
  the file.

## [0.11.16] - 2026-11-23 (untagged)

### Added

- `open_diagnostic_docs` (`space K`) opens the documentation link a
  language server gives with a diagnostic; `copy_diagnostic`
  (`space D`) copies the diagnostic under the cursor; the hover popup
  shows the link.

## [0.11.15] - 2026-11-23 (untagged)

### Added

- Diagnostics show inline: the cursor line's on rows under it pointing
  at their column, other lines' after their text; `[diagnostics]` in
  `config.toml` sets each placement's lowest severity,
  `toggle_inline_diagnostics` (`space t d`) flips them.

## [0.11.14] - 2026-11-22 (untagged)

### Added

- **Experimental:** snippets from language servers, behind
  `[experimental] snippets = true` in `config.toml`. Glyph then tells
  servers it takes snippets: completing a function with rust-analyzer
  inserts its arguments as placeholders, the first one selected.
  Typing replaces a placeholder, `tab` and `S-tab` move between them
  (from the last one to the snippet's end), mirrored placeholders
  change together, a choice opens a menu of its options, and variables
  such as `$TM_FILENAME` or `$CURRENT_YEAR` are filled in. Lines after
  the first take the indentation of the line the snippet goes on.
  Leaving the snippet, leaving insert mode or an undo ends it.
  `exp_snippets_next`, `exp_snippets_prev` and `exp_snippets_end` do
  the same from a key of your own. Tabstops are underlined in the new
  `snippet-tabstop` color. Turning the experiment on or off restarts
  running language servers on reload.

## [0.11.13] - 2026-11-22 (untagged)

### Added

- Completion items read like code, colored by the theme's syntax
  colors: with rust-analyzer a method shows `push(&mut self, T)` and a
  field `x: i32`, with the name in the function or property color and
  the types in the type color; gopls, lua-language-server and
  Intelephense items show their signatures the same way. Items of other
  servers have their label colored by kind (function, field, type,
  keyword…). Long signatures cut their parameters first and keep the
  return type. `syntax-completion = false` in `config.toml` restores
  the plain rows.

## [0.11.12] - 2026-11-22 (untagged)

### Added

- Path completion: in insert mode, after `./`, `../`, `~/` or `/dir/`
  the completion menu lists that directory's entries, relative paths
  taken from the document's directory. Picking a folder inserts
  `name/` and lists the next level; dot files show once the name
  starts with `.`. Handy in imports, Markdown links, shell scripts and
  config files. `path-completion = false` in `config.toml` turns it
  off.

## [0.11.11] - 2026-11-22 (untagged)

### Added

- The completion menu also offers words from the open documents, after
  the language server's items, so completion works in files without a
  server too (Markdown, config files, logs, plain text): typing two
  word chars and pausing, or `C-x`, shows them. A word from another
  document shows its file name. `word-completion = false` in
  `config.toml` turns it off.

## [0.11.10] - 2026-11-22 (untagged)

### Fixed

- Editing a file with a lone `\r` line break no longer loses syntax
  colors, until the next parse, on lines the edit did not touch.

## [0.11.9] - 2026-11-22 (untagged)

### Fixed

- Typing, scrolling and cursor blinks spend far less time preparing
  text: Glyph now draws text itself, keeping each line's glyphs
  between frames and updating only what changed (a typed char at 4K
  takes about a fifth of the time it did). What is drawn stays the
  same.

## [0.11.8] - 2026-11-22 (untagged)

### Added

- Benchmarks of drawing text after a typed char, a cursor move, a
  cursor blink, scrolling, two panes and the command palette, with
  four ways of preparing it: as today, skipping text that did not
  change, splitting it finer, and keeping each line's glyphs between
  frames.

## [0.11.7] - 2026-11-19 (untagged)

### Fixed

- Typing with code blocks on is fast again: each document keeps where
  its blocks start and end across edits, finding again only the part
  an edit or a new parse can change, and text without a grammar keeps
  each line's indent, so the frame after a key no longer rescans the
  screen's lines. What is drawn stays the same.

## [0.11.6] - 2026-11-19 (untagged)

### Fixed

- Code block boxes, row backgrounds and the current line cost the GPU
  about a third less to draw: the renderer blends them into one
  opaque color per area before drawing, so each pixel is written once
  instead of once per box over it. A 4K frame on a low-end GPU draws
  in about 1.6 ms instead of 2.4 ms; nothing looks different.

## [0.11.5] - 2026-11-19 (untagged)

### Added

- Benchmarks of what code blocks cost a typed key and the frame
  after it, and of ways to keep them across edits instead of
  finding them again (`code_blocks_edit_*`, `edges_*` in the `frames`
  bench); no change to the editor.

## [0.11.4] - 2026-11-19 (untagged)

### Added

- Benchmarks of what code block boxes cost the GPU to draw and of
  ways to draw them cheaper (`blocks_4k`, `blocks_1080p` in the
  `typing` bench); no change to the editor.

## [0.11.3] - 2026-11-19 (untagged)

### Fixed

- Drawing a frame takes about half the CPU time it did, and a wheel
  notch with soft wrap on about a sixth: each pane works out its rows
  once per frame instead of nine times, reading its lines' lengths in
  one pass over the text and measuring each wrapped line once.

## [0.11.2] - 2026-11-19 (untagged)

### Changed

- The git status picker shows the changed files as a tree per group:
  `Conflicts`, `Staged`, `Changes` and `Untracked` header rows with
  their counts, the files under their folders with file type icons, a
  chain of single folders as one row (`crates/glyph-editor/src`). A
  file with staged and unstaged changes has a row in `Staged` and one
  in `Changes`, each with its own letter and diff preview; a rename's
  old path shows after its name. `A-h` / `A-l` / `A-H` / `A-L` and
  `ret` on a folder or header fold it, kept per repository while Glyph
  runs. `A-s`, `A-u` and `ret` on a folder or header row act on every
  file under it. A query matches the files' paths and shows their
  folders dim.

### Fixed

- A tree picker (the outline, the git status picker) resumed with a
  query no longer shows `…` after its rows came.

## [0.11.1] - 2026-11-19 (untagged)

### Added

- File type icons with `icons = true`: the explorer shows a folder
  icon for directories and an icon per file type (Rust, TOML, YAML,
  JSON, Markdown, shell, Python, JavaScript, TypeScript, Go, C, git,
  Docker, Makefile, images, archives, lock files, licenses, …) in its
  language's color; the Files, Buffers, Grep, Jumps, Marks, Git
  status and references / definitions pickers show the same icon
  before each path. The colors are the new theme keys `file-icon` and
  `file-icon-<group>` (`file-icon-rust`, `file-icon-config`, …). With
  `icons = false` rows look as before.
- The bundled icon face adds the Nerd Fonts Seti-UI and Devicons
  blocks (MIT), about 400 KB more in the binary.

## [0.11.0] - 2026-11-19 (untagged)

### Changed

- **Breaking:** theme keys `picker-border` and `popup-border` are
  replaced by one `border` key (default `#43454a`), the 1 px line
  around the picker, the docks and the popups. Configs and themes
  setting the old keys must use `border`.
- Docks are framed by a 1 px `border` line on all four sides, with
  8 px rounded corners towards the panes, instead of a 1 px
  `separator` line on the pane side. A dock is 1 px larger per axis,
  so its list keeps its rows and columns.

## [0.10.1] - 2026-11-19 (untagged)

### Added

- Theme key `picker-border` (default `#43454a`): the 1 px line around
  the picker's box.

### Changed

- The picker box is 80 % of the window's width and height, with no
  cap on wide windows, and is drawn with 8 px rounded corners inside a
  1 px `picker-border` line.

## [0.10.0] - 2026-11-19 (untagged)

### Changed

- **Breaking:** picking a project on the dashboard or in the project
  picker (`space o`) switches this Glyph to it in the same window
  instead of starting a second Glyph: the session of the project left
  is saved, its files and other windows close, and the picked
  project's session comes back (or the dashboard shows). Modified
  files refuse the switch, as they refuse a quit. When the project is
  already open in another Glyph, that one opens a window and this one
  quits.
- `C-o` on a project (dashboard and project picker, hint `new window`)
  and a `ctrl`+click on a dashboard project open it in a new window as
  before; this Glyph now stays open after that.

## [0.9.8] - 2026-11-19 (untagged)

### Changed

- Code blocks nested deeper than four walk the tints back instead of
  starting over: depths go 1 2 3 4 3 2 1 2 …, so a fifth-level block
  is one step from its parent instead of dropping to the faintest tint.

## [0.9.7] - 2026-11-19 (untagged)

### Changed

- The gray code block tints in Dark are further apart, so each depth
  stands out from the next: `code-block-1` to `code-block-4` default
  to `#a8adb8` at 4, 9, 15 and 22 % (were 5, 9, 12 and 16 %).

## [0.9.6] - 2026-11-19 (untagged)

### Changed

- Code blocks in Dark are tinted in cool grays, each depth lighter
  than the one around it, instead of blue, yellow, mauve and teal:
  `code-block-1` to `code-block-4` default to `#a8adb8` at 5, 9, 12
  and 16 %. Nesting reads as elevation and no longer competes with
  syntax colors.

## [0.9.5] - 2026-11-19 (untagged)

### Changed

- Sibling code blocks no longer touch: consecutive blocks of one depth
  (two functions in a row) and an `if` block with its `} else {` block
  are parted by a quarter line in the tint of the block around them,
  or the background at the top level, each box with its own rounded
  corners. The `if` block now ends above the `} else {` line. Files
  with many sibling blocks show a few rows fewer per screen.
- The rule beside the cursor's block has longer dashes with shorter
  gaps, and `code-block-scope` defaults to `#868a91` (was `#6f737a`),
  lighter on the block tints.

## [0.9.4] - 2026-11-19 (untagged)

### Fixed

- Code block boxes show rounded corners: the radius is 8 px (it was 4,
  which read as square), smaller only on small fonts. Boxes that end
  with the document round their bottom corners, and a box scrolled
  partly out of the text area keeps the rounded part that shows.

## [0.9.3] - 2026-11-19 (untagged)

### Added

- Calls have their own highlight names: `function.call` for a called
  function and `function.method.call` for a called method, apart from
  definitions (`function`, `function.method`), in Rust, Go, Python,
  Lua, PHP, JavaScript, TypeScript, TSX, CSS and SCSS. Themes without
  these keys color calls as before.
- The `dark` theme draws calls in the text color and declarations in
  blue, as the JetBrains scheme.

## [0.9.2] - 2026-11-19 (untagged)

### Added

- Theme `[syntax]` entries can set bold and italic: a value is a color
  or an inline table `{ color, bold, italic }`, for example
  `constant = { color = "#c77dbb", italic = true }`. Styled text draws
  in the bundled JetBrains Mono Bold, Italic and Bold Italic faces, or
  in the faces of the configured `font-family`.
- The `dark` theme draws constants and doc comments in italic.

## [0.9.1] - 2026-11-19 (untagged)

### Security

- `trash` 5.4.0 writes the trash's deletion date with `jiff`, dropping
  the unmaintained `chrono` (RUSTSEC-2026-0543).

## [0.9.0] - 2026-11-19 (untagged)

### Changed

- **Breaking:** The default theme is `dark`, after the JetBrains New
  UI Dark editor scheme: background `#1e1f22`, text `#bcbec4`, keywords
  `#cf8e6d`, functions `#56a8f5`, strings `#6aab73`, numbers
  `#2aacb8`, fields and constants `#c77dbb`. Types, modules, operators,
  punctuation and parameters draw in the text color. A theme file or
  `[colors]` table missing a key takes Dark's color for it.

### Removed

- **Breaking:** The built-in `catppuccin-mocha` theme. A config naming
  it gets `dark` with a message; a copy of the old file in `themes/`
  brings it back.

## [0.8.4] - 2026-11-18 (untagged)

### Changed

- Code blocks have room above their first line and below their last:
  a gap a quarter line high per block where blocks start and end, at
  most half a line between two rows. With code blocks on, a screen
  shows a few rows fewer, and lines below shift a little when typing
  opens or closes a block. Scrolling keeps the cursor and its
  scroll-off on screen with the gaps counted; a click in a gap goes to
  the line below.

## [0.8.3] - 2026-11-18 (untagged)

### Changed

- Code blocks run to the text area's right edge, one cell in per
  depth, instead of ending past the code; on a presented frame they
  cost about as much either way.
- Code block boxes have more room around the code (a cell before the
  indent, half a cell inside the box around them) and rounded
  corners.
- New default code block tints that tell depths apart: blue
  `#89b4fa24`, yellow `#f9e2af17`, mauve `#cba6f724`, teal `#94e2d517`
  (was blue, mauve, teal and peach at 7 %). Themes that set
  `code-block-1` to `code-block-4` keep their colors.
- The rule beside the cursor's block is a 2 px dashed line instead of
  a solid 1 px one.

## [0.8.2] - 2026-11-18 (untagged)

### Added

- `gutter-background` theme key: the gutter of every view, the git
  log's graph included, has its own fill, Mocha mantle `#181825` by
  default. Themes that leave it unset get the default.

### Changed

- The gutter has room between its parts: 8 px, the sign, one cell,
  the line numbers, one cell, the diff bar, one cell before the text.
  It is about two cells wider; with line numbers off, one cell wider.
- Line numbers are brighter (overlay0 `#6c7086` instead of surface1
  `#45475a`), so they read on the tinted gutter.

## [0.8.1] - 2026-11-16 (untagged)

### Added

- Injections: code of one language inside another is parsed and
  highlighted in its own language. PHP files color their HTML, and
  HTML its `<script>` (JavaScript, TypeScript with `lang="ts"`, JSON
  for JSON types), `<style>` (CSS, SCSS with `lang="scss"`) and
  `style` attributes. Text objects, `expand` / `shrink`, indentation
  and the outline work inside the injected code. Typing reparses only
  the injected blocks it touches.
- HTML (`html`, `htm`), CSS (`css`) and SCSS (`scss`) out of the box:
  highlighting, text objects, indentation, outline and code blocks,
  with `vscode-html-language-server` and `vscode-css-language-server`
  as their language servers.

## [0.8.0] - 2026-11-16 (untagged)

### Changed

- **Breaking:** `toggle_soft_wrap` moves from `space w` to `space t w`
  and `toggle_code_blocks` from `space i` to `space t b`, under the
  new toggle prefix `space t`.

## [0.7.11] - 2026-11-16 (untagged)

### Added

- Go, Python, Lua, PHP, JavaScript (with JSX) and TypeScript (with
  TSX) out of the box: highlighting, indentation (Python's `:` blocks,
  Lua's `then` … `end`), text objects including `k` / `v`, the outline
  without a server and code blocks. Built-in languages `go`, `python`,
  `lua`, `php`, `javascript`, `javascriptreact`, `typescript` and
  `typescriptreact` start `gopls`, `pyright-langserver`,
  `lua-language-server`, `intelephense` and
  `typescript-language-server` when they are installed.
- Theme keys `module` and `tag` in Catppuccin Mocha.

### Changed

- Languages with the same language server settings share one server
  process per project: JavaScript, JSX, TypeScript and TSX files of a
  project talk to one `typescript-language-server`. Changing one
  language's server settings moves its files to a server of their own.

## [0.7.10] - 2026-11-16 (untagged)

### Added

- More text objects after `m i` / `m a`: `i` indentation block (around
  adds the header line and a closing `}` or `end` line), `q` the nearest
  quote pair of any kind, `s` subword (a part of `camelCase`,
  `snake_case` or `kebab-case`; around keeps one `_` or `-`), `n`
  number literal (around adds the sign and type suffix), `u` URL, `x`
  HTML/XML element. Repeating `i`, `q` or `x` on its result selects the
  enclosing one.
- Syntax objects `k` and `v`: the key and value of a pair, assignment,
  `let`, `const` / `static`, struct field or field initializer (Rust)
  and of JSON and TOML pairs. Around takes the key up to the value, or
  the value with the `,` or `;` after it.

## [0.7.9] - 2026-11-16 (untagged)

### Added

- Label jump: `g w` and the first two characters of a place on screen
  mark every match in the window's views with a label; typing the label
  jumps there (`space` / `backspace` show more labels). The labels show
  dimmed after the first character, the nearest match is jumped to at
  once when the rest fit in keys that do nothing on their own, and
  `g w ret` repeats the last pair. In select mode it extends the
  selection; `C-o` goes back.
- `jump-labels` in `config.toml` sets the label characters, home row
  first; theme colors `jump-label`, `jump-label-background`,
  `jump-label-preview` and `jump-target`.

## [0.7.8] - 2026-11-16 (untagged)

### Added

- Page moves: `C-f` / `pagedown` and `C-b` / `pageup` scroll a page
  (two rows of overlap), `C-d` and `C-u` half a page; the cursors move
  with the text and a count multiplies. `pagedown` and `pageup` work in
  insert mode too.
- Screen motions: `g t`, `g c` and `g b` go to the top, middle and
  bottom line on screen (a count on `g t` / `g b` counts lines from
  that edge), `g s` to the first non-blank character of the line.
- `A-.` (`repeat_last_motion`) repeats the last `f` `t` `F` `T`,
  `] p` `[ p`, `m i` or `m a` with its character and count.

## [0.7.7] - 2026-11-15 (untagged)

### Changed

- Code block boxes end two cells past the widest line on screen (at
  least 100 columns) instead of at the window's right edge, so they
  cost far less to draw on wide screens. In windows narrower than 100
  columns they look as before.

## [0.7.6] - 2026-11-15 (untagged)

### Added

- Code blocks: every multi-line block of a document (a function body,
  an `impl`, a `match`, a long argument list) is tinted by its nesting
  depth, four colors cycling, and the block holding the cursor gets a
  thin rule down its left edge in the focused view. Rust, JSON and
  TOML take their blocks from the syntax tree, other files from
  indentation. On by default: `code-blocks` in `config.toml`, and
  `space i` (`toggle_code_blocks`) turns them off or on; the colors
  are `code-block-1` to `code-block-4` and `code-block-scope`.

## [0.7.5] - 2026-11-15 (untagged)

### Added

- Soft wrap: with `soft-wrap = true` in `config.toml` or after
  `space w` (`toggle_soft_wrap`), a line wider than its view shows on
  several rows, broken after the last space that fits, else at any
  grapheme. `j` / `k` and the wheel move by rows, keeping the cursor's
  x; the gutter numbers a line on its first row and the scrollbar
  counts lines. Off by default; sideways scrolling is off while on.

## [0.7.4] - 2026-11-15 (untagged)

### Added

- Horizontal scroll: a view follows its cursor sideways with 3 cells
  of room, so a cursor past the right edge of a long line is shown.
  A tilt wheel, Shift with the wheel and touchpads scroll sideways; a
  horizontal scrollbar shows over the text's bottom while a drawn line
  is wider than the pane, and its thumb drags. A drag held past the
  left or right edge scrolls sideways.

## [0.7.3] - 2026-11-15 (untagged)

### Added

- Install: `make install` puts Glyph in `~/.local`, `make release` and
  `sudo make install-system` in `/usr/local`, with a desktop entry and
  icon; `make uninstall` and `make uninstall-system` remove it.
- An Arch package, `glyph-git`, from `packaging/arch/PKGBUILD`.
- The window's Wayland app id is `glyph`, so task bars show its icon.

## [0.7.2] - 2026-11-15 (untagged)

### Added

- `line-height` in `config.toml`: the height of a line as a factor of
  `font-size`, 1.0 to 2.0, default 1.2.

## [0.7.1] - 2026-11-15 (untagged)

### Added

- Config reload: saving `config.toml`, `keymap.toml`, `languages.toml`
  or the theme file applies it at once, and `:config-reload` reloads
  them; a bad file keeps the last good settings. Language servers whose
  settings changed restart.
- `:theme <name>` switches the theme until the next config reload;
  `tab` completes theme names.

### Fixed

- `:lsp-restart` on a running server left the old server process
  running and a worker thread busy.

## [0.7.0] - 2026-11-15 (untagged)

### Added

- `dashboard-on-last-close` in `config.toml`; `false` keeps the empty
  scratch after closing the last buffer.

### Changed

- **Breaking:** closing the last open buffer (`:bc`, a tab's middle
  click, the buffer picker, a commit closing its message) shows the
  start dashboard instead of an empty scratch.

## [0.6.1] - 2026-11-15 (untagged)

### Added

- Linked windows: several windows on one project share the open
  documents, their text and undo, language servers, git, registers,
  marks and histories; each window keeps its own views, mode, prompt,
  picker, explorer and docks. `new_window` (`C-w n`, `C-w C-n`,
  `:new-window`) opens one showing the focused document.
- Starting `glyph` in a project a running Glyph owns opens a window in
  that Glyph instead, with the files given; so does picking a project
  that is open in another Glyph.
- With two or more windows the minibuffer shows a windows icon and this
  window's number of the count (`[1/2]` with `icons = false`).
- Sessions save and restore every window.

### Changed

- Closing a window, or `:quit` on its last view, closes only that
  window while another is open; on the last window both quit as
  before.
- Picking this Glyph's own project in the project picker opens a
  linked window instead of starting another Glyph; with only the
  scratch open it just closes the dashboard.
- The saved workspace has a new shape; one saved by an earlier version
  is not restored, is reported once and is replaced on the next save.

## [0.6.0] - 2026-11-15 (untagged)

### Added

- Every built-in command has a default key. Git sits under
  `space g`: `c` / `C` commit / amend, `f` fetch, `p` / `P` pull /
  push, `x` stop the sync, `b` / `B` switch / create a branch, `s` /
  `u` / `r` stage / unstage / revert hunks, `d` show changes inline,
  `o` `t` `O` `T` `m` resolve conflicts (ours, theirs, both, both
  reversed, base), `ret` / `A` continue / abort; `m g` selects hunks.
- A `[git-log]` keymap table for the git log's own keys, looked up
  first while the focused view shows the log: `ret` details, `y` copy
  hash, `r` refresh, `p` / `P` go to / filter by a branch or tag, `o`
  order. The command palette shows them marked `(git log)`.
- `] x` / `[ x` next / previous conflict, `] b` / `[ b` next /
  previous tab, `space x` close the document, `space Y` copy its
  location, `space =` format the document, `space h` dashboard,
  `space J` add the selection to the jump list, `C-w` with arrows
  moves between views.
- Insert mode: `C-space` asks for completions (`C-x` stays), `C-k`
  shows the signature.
- `C-n` / `C-p` move in panels, the panel filter and the dashboard,
  as in pickers.
- `docs/keymap.md` lists every default key and the fixed keys of
  pickers, the explorer, popups and prompts.

### Changed

- **Breaking:** `space g` is the git prefix: the status picker moved
  from `space g` to `space g g`, the git log from `space G` to
  `space g l`.
- **Breaking:** next / previous location moved from `] q` / `[ q` to
  `] l` / `[ l`, matching `space l`.

## [0.5.32] - 2026-11-15 (untagged)

### Added

- The file explorer shows each file's and directory's git state,
  opened or not: an icon (or with `icons = false` a letter: `M`
  changed, `R` renamed, `A` added, `?` untracked, `D` deleted, `U`
  conflicted) after the name, which takes the state's color. A
  directory shows the strongest state of the files under it. The
  marks follow saves, file operations, focus and git commands.

## [0.5.31] - 2026-11-15 (untagged)

### Added

- Default keys for the explorer, the symbol pickers and git, as in
  Helix: `space e` the file explorer at the project root, `space E` in
  the focused file's directory, `space s` the symbol outline, `space S`
  workspace symbols, `space g` the git status picker, `space G` the git
  log, `] g` / `[ g` the next / previous change, `] G` / `[ G` the last
  / first.

### Changed

- The file explorer, git (status, commit, push, pull, fetch, branches,
  conflicts), git diff signs, hunks and inline changes, the git log and
  the symbol pickers are no longer experimental: they are always on, the
  branch shows in the status line, the diff column in the gutter, the
  dashboard has its File explorer row and the `@` and `#` prefixes work
  in the file picker. `[experimental] explorer`, `git`, `git_diff`,
  `git_log` and `symbols` now warn that no such experimental feature
  exists.
- Their commands lost the `exp_` prefix and take Helix's name where
  Helix has the command: `file_explorer`,
  `file_explorer_in_current_buffer_directory`, `symbol_picker`,
  `workspace_symbol_picker`, `goto_next_change`, `goto_prev_change`,
  `goto_first_change`, `goto_last_change`, `git_select_hunk`,
  `git_stage_hunk`, `git_unstage_hunk`, `git_revert_hunk`,
  `git_diff_toggle`, `:explorer-move`, `:explorer-copy`,
  `:explorer-delete`, `:explorer-new`, `:git-add`, `:git-unstage`, and
  the other `exp_git_…` commands without `exp_` (`git_status`,
  `git_commit`, `git_log`, …). Commit, push, pull, switch, conflict and
  hunk staging commands stay without a default key. A key bound to an
  old `exp_` name warns and is ignored.

## [0.5.30] - 2026-11-15 (untagged)

### Added

- Project grep: `space /`, the palette or `:grep [text]` search the
  text of every file the file picker lists, again as you type. Plain
  text with smart case by default; `A-r` regex, `A-c` case sensitive,
  `A-w` whole word, shown in the title. Rows show the path, line and
  column and the line with the match marked; the preview shows the
  match in its file. Unsaved changes of open files are searched, binary
  files skipped, at most 10 000 matches. `ret` goes there with one jump
  back, `C-v` / `C-s` in splits, marked rows open several, `C-q` sends
  them to Locations. `A-f` freezes the results to narrow them by fuzzy
  matching on path and text, and back. `space .` searches again.
- Quick-open prefixes in the file picker (`space f`): `>` commands, `/`
  grep, `:` go to a line of the focused file, `?` the list of prefixes,
  and `@` outline and `#` workspace symbols while their experiments are
  on. `backspace` at the start goes back to files; `\>name` finds a
  file starting with `>`.
- Field filters in every picker: a query word `%path:src` matches one
  column only, `!%path:test` drops its matches, so `%doc:register`
  finds palette commands by their doc. An unknown column says which
  exist.

## [0.5.29] - 2026-11-15 (untagged)

### Changed

- **Experimental:** `exp_symbols` opens the outline in the centered
  picker box with a preview pane of the selected symbol, as the other
  pickers; `A-p` toggles it. Moving through the list no longer moves
  the view behind; `ret` goes to the symbol with one jump back.

## [0.5.28] - 2026-11-15 (untagged)

### Added

- **Experimental:** `exp_symbols` (experiment `symbols`): the focused
  file's symbols as an outline in a box at the right, with guides,
  fold markers, kind icons in their syntax colors, details such as
  signatures and types, and line numbers. The view behind shows each
  symbol as you move through the list; `esc` puts it back, `ret`
  stays there with one jump back. `A-h` / `A-l` fold and unfold,
  `A-H` / `A-L` all; typing keeps the matches' parents as dim rows,
  and words like `@fn` or `!@field` filter by kind. The symbols come
  from the language server, else from the file's syntax tree (Rust,
  JSON, TOML).
- **Experimental:** `exp_symbols_workspace`: searches the symbols of
  the whole workspace through the language server as you type, with
  a preview of each place.

## [0.5.27] - 2026-11-14 (untagged)

### Fixed

- Each redraw no longer moves every shaped line on screen in and out of
  the text renderer: lines are drawn from where they are kept, which
  takes about a fifth off the time to prepare a typing frame at 4K.

### Removed

- The benchmark of ways of handing the shaped lines to the text
  renderer, now that the renderer uses the way it measured fastest.

## [0.5.26] - 2026-11-14 (untagged)

### Added

- Benchmarks of the renderer's per-frame upload: scenes of a single
  item, the typing frame split by kind of item, one buffer write, and
  ways of handing the shaped lines to the text renderer.

## [0.5.25] - 2026-11-14 (untagged)

### Fixed

- Moving, deleting or selecting inside a grapheme cluster longer than
  4 KiB (thousands of combining marks on one letter) no longer stalls:
  such a cluster is stepped through in pieces of about 4 KiB, and a long
  run of flag letters past its first 4 KiB in single letters (a step in
  a 10 MB cluster: about 0.1 ms instead of 100 ms). Ordinary text keeps
  its clusters as before.

## [0.5.24] - 2026-11-14 (untagged)

### Fixed

- Typing in a picker over a long list ranks each key about three times
  faster: a query that extends the last one scores only its matches and
  the items listed since, and lists from 20 000 items are scored on up
  to 8 threads (one key on 100 000 files: about 4 ms instead of 14 ms;
  on 1 000 000: about 35 ms instead of 130 ms).

## [0.5.23] - 2026-11-14 (untagged)

### Fixed

- A typed char redraws a 4K editor pane in about half the time: its
  visible lines are read from the text in one pass instead of looked up
  one by one, and search hits, selections and diagnostics find their
  lines without a lookup (the panes' text lines in about 40 µs instead
  of 190 µs; 100 000 search hits in the document add at most 40 µs to
  the frame instead of 190 µs).

## [0.5.22] - 2026-11-14 (untagged)

### Fixed

- Typing with search hits shown no longer maps every hit on each key:
  the edits are kept and applied only to the hits a pane draws (one
  typed char with 100 000 hits: 14 µs instead of 2.1 ms).

## [0.5.21] - 2026-11-14 (untagged)

### Changed

- Formatting results are diffed about 1.4x faster (`similar` 3.2.1:
  3.4 ms instead of 4.9 ms for 100 changed lines in 10 000); the
  changed words of git hunks take about as long as before.

## [0.5.20] - 2026-11-14 (untagged)

### Fixed

- GPU: a texture leak when the window surface returns no frame, and a
  use after free of a mapped buffer when the GPU device is lost
  (`wgpu` 30.0.2).
- Syntax trees: error nodes, cursor walks over large nodes and symbol
  lookups follow `tree-sitter` 0.27.2's fixes.

### Changed

- Dependencies updated within their versions: `toml` 1.2.1,
  `toml_edit` 0.25.19, `trash` 5.3.0 and their transitive packages.

## [0.5.19] - 2026-11-14 (untagged)

### Changed

- Glyph is built with Rust 1.100.0 and needs it as its minimum Rust
  version.

## [0.5.18] - 2026-11-14 (untagged)

### Fixed

- Typing in a highlighted file no longer highlights every visible line
  again on each key and again when the new syntax tree arrives: only
  the edited lines and the lines whose syntax changed are highlighted
  anew, and the replaced tree is freed off the frame.

## [0.5.17] - 2026-11-14 (untagged)

### Fixed

- Text inside two highlighted nodes that start above the screen, such
  as a string spanning lines in an attribute, keeps its colors when
  scrolled to the top line instead of taking the outer node's.

## [0.5.16] - 2026-11-14 (untagged)

### Added

- Benchmarks for typing with many search hits, highlighting after a
  typed char, picker ranking as a query is typed over up to a million
  rows, the typing frame split by component, and grapheme steps that
  look a bounded number of chars ahead.

## [0.5.15] - 2026-11-14 (untagged)

### Fixed

- Frames with two or more panes showing highlighted text no longer
  compute the highlights again for every pane on every frame.
- Frames with thousands of cursors or selections no longer cost time
  for the ones off screen, and each line's cursor positions are worked
  out once instead of once per cursor or selection on it.

## [0.5.14] - 2026-11-14 (untagged)

### Added

- `:profile` shows how long frames took from key to present, with the
  frame count and build kind, and writes per-phase and per-job timings
  to the log.
- `make profile` records a release build of Glyph under `perf`;
  `make profile-report` opens the recording.
- `make bench-check` runs the typing latency bench against budgets and
  fails when a case is over.

## [0.5.13] - 2026-11-14 (untagged)

### Added

- **Experimental:** merge conflicts are shown inline with commands to
  take ours, theirs, both or the base (`exp_git_conflict_*`); saving a
  file without conflicts stages it; `exp_git_continue` and
  `exp_git_abort` finish or abort a merge, rebase, cherry-pick or
  revert.

## [0.5.12] - 2026-11-14 (untagged)

### Fixed

- The rename prompt takes text from an input method.

## [0.5.11] - 2026-11-14 (untagged)

### Added

- **Experimental:** `exp_git_switch` and `exp_git_branch_create`; the
  status line shows the current branch.

## [0.5.10] - 2026-11-14 (untagged)

### Added

- **Experimental:** `exp_git_push`, `exp_git_pull` (fast-forward only)
  and `exp_git_fetch`, with password and passphrase prompts in the
  minibuffer; `exp_git_cancel` stops them. A password is typed hidden,
  behind a lock, as on a terminal.

## [0.5.9] - 2026-11-14 (untagged)

### Added

- `make test-health` times the checks, runs the tests ten times under
  load and reports flaky and slow tests.

### Changed

- `make ci` formats the code before checking it, fails on a stale
  `Cargo.lock`, and builds dependencies optimized, so the tests run
  faster.

## [0.5.8] - 2026-11-14 (untagged)

### Fixed

- A formatter timeout test no longer fails at random under load.

## [0.5.7] - 2026-11-14 (untagged)

### Fixed

- **Experimental:** staging or unstaging hunks could leave lines
  behind, or take a neighbour's, when the file repeats lines near the
  change; a hunk's staged state and revert could be wrong there too.

## [0.5.6] - 2026-11-14 (untagged)

### Added

- **Experimental:** `exp_git_commit` and `exp_git_commit_amend` open a
  commit message; saving it commits.

## [0.5.5] - 2026-11-14 (untagged)

### Added

- **Experimental:** `[experimental] git = true` adds `exp_git_status`,
  a picker of changed files with their diff previewed that stages and
  unstages them (`A-s`, `A-u`, on marked rows too), and `:exp_git_add`
  / `:exp_git_unstage` by glob.

## [0.5.4] - 2026-11-14 (untagged)

### Added

- **Experimental:** `exp_git_diff_stage_hunk` and
  `exp_git_diff_unstage_hunk` stage and unstage the changes under the
  selections.

## [0.5.3] - 2026-11-14 (untagged)

### Added

- **Experimental:** `exp_git_diff_toggle` shows the file's changes
  inline: old lines above the new, changed words marked. Theme keys
  `diff-added-background`, `diff-added-word`,
  `diff-deleted-background` and `diff-deleted-word` color them.

## [0.5.2] - 2026-11-14 (untagged)

### Changed

- Views can show read-only rows between lines (used by the upcoming
  inline git changes).

## [0.5.1] - 2026-11-14 (untagged)

### Added

- **Experimental:** `git_diff` adds commands to go to, select and revert
  changed hunks (`exp_git_diff_next_hunk`, `exp_git_diff_prev_hunk`,
  `exp_git_diff_first_hunk`, `exp_git_diff_last_hunk`,
  `exp_git_diff_select_hunk`, `exp_git_diff_revert_hunk`).

## [0.5.0] - 2026-11-14 (untagged)

### Changed

- **Breaking:** the default `font-size` is 11.5 (was 14) and line height
  is 1.2 × the font size (was 1.43).

## [0.4.16] - 2026-11-13 (untagged)

### Added

- `copy_location` copies `path:line` of each selection, relative to the
  repository root.

## [0.4.15] - 2026-11-13 (untagged)

### Added

- **Experimental:** `git_diff` shows added, changed and deleted lines in
  the gutter and on the scrollbar, hollow when staged; colors
  `diff-added`, `diff-changed`, `diff-deleted`.

## [0.4.14] - 2026-11-13 (untagged)

### Added

- **Experimental:** `git_diff` computes the changed lines of each file
  against `HEAD` and the index.

## [0.4.13] - 2026-11-13 (untagged)

### Added

- **Experimental:** `[experimental] git_log = true` adds a read-only
  git log with a drawn commit graph (`exp_git_log`), a branch and tag
  picker to jump to or filter by a ref, a details popup and copying
  hashes.

## [0.4.12] - 2026-11-13 (untagged)

### Added

- Commit graph layout for the upcoming git log: commits read from
  `git log`, laid out in lanes with the current branch straight on the
  left, one color per branch and long lines cut with arrows.

## [0.4.11] - 2026-11-13 (untagged)

### Added

- The renderer draws anti-aliased lines, curves, circles, rings and
  rounded boxes, crisp at any scale, for the upcoming git log graph.

## [0.4.10] - 2026-11-13 (untagged)

### Added

- **Experimental:** `[experimental] git_diff = true` reads the git
  repository of opened files in the background, also after git
  commands run outside Glyph, for upcoming diff signs; a message says
  when `git` is missing.

## [0.4.9] - 2026-11-13 (untagged)

### Fixed

- `make ci` passes again: the clippy warnings in the file operations
  and panels code are fixed, with no change in behaviour.

## [0.4.8] - 2026-11-13 (untagged)

### Added

- Panels and docks: a left, a right and a bottom dock beside the
  views, each holding panels as tabs. `space [`, `space ]` and
  `space -` show or hide them, `C-w h` / `C-w j` / `C-w l` at the
  window's edge move into an open dock and back, `C-w >` / `C-w <` /
  `C-w +` / `C-w -` resize the focused or last focused dock, and a drag
  on a dock's edge resizes it. Open docks, their sizes and the
  focused panel come back with the session.
- The Problems panel (`space d`, `:problems`): every diagnostic of the
  open files, grouped by file, live; moving the selection shows the
  place, `ret` goes there.
- The Locations panel (`space l`, `:locations`): `C-q` in the jumps,
  marks and references-style pickers keeps the marked rows, else every
  matched row; `] q` and `[ q` step through them and they follow
  edits.
- Panel keys in a `[panel]` keymap table (`j`, `k`, `g g`, `G`, `C-d`,
  `C-u`, `l`, `h`, `ret`, `/` to filter, `tab`, `q`, `esc`); keys it
  leaves unbound run only commands that do not edit text.
- A `[panels]` table in `config.toml`: `left-size`, `right-size`,
  `bottom-size`, `problems` and `locations` (the dock each panel is
  in) and `preview-panel-selection`.
- The `panel-background` color.

## [0.4.7] - 2026-11-13 (untagged)

### Added

- **Experimental:** with `[experimental] explorer = true`, the file
  explorer creates, renames, copies, moves and trashes files and
  directories, `exp_explorer_move`, `exp_explorer_copy`,
  `exp_explorer_delete` and `exp_explorer_new` do the same for the
  focused file, open buffers follow their files and language servers
  are told about renames. The `explorer-error` color draws a name that
  cannot be used.

## [0.4.6] - 2026-11-13 (untagged)

### Added

- **Experimental:** with `[experimental] explorer = true`, the start
  dashboard lists `e` File explorer.

## [0.4.5] - 2026-11-13 (untagged)

### Added

- **Experimental:** with `[experimental] explorer = true`,
  `exp_explorer` and `exp_explorer_root` open a file explorer over the
  panes: one directory at a time, `/` to filter, `tab` to search below
  it, `v` to preview, marks for open files and diagnostics. The
  `explorer-dir` color draws its directories.

## [0.4.4] - 2026-11-13 (untagged)

### Added

- Nerd Font icons for diagnostics, modified and read-only marks,
  completion kinds and recent projects, from a bundled icon font;
  `icons = false` keeps the text marks.

## [0.4.3] - 2026-11-13 (untagged)

### Changed

- The picker previews a closed file at once and colors it when its
  parse ends; moving to another row or closing the picker stops the
  parse, so the next preview no longer waits behind a big file.

## [0.4.2] - 2026-11-13 (untagged)

### Changed

- Benchmarks of the picker preview: decode, rope, parse and first-frame
  highlights of Rust, JSON and TOML files from 16 KiB to 1 MiB, a parse
  that can be stopped while it runs, and a replay of walking down a
  picker list under six ways of answering previews.

## [0.4.1] - 2026-11-13 (untagged)

### Added

- Glyph lists every experimental feature in `config.toml`: at start it
  creates the file when there is none and adds each experiment missing
  from `[experimental]` as `name = false` with a one-line description
  above it, keeping the rest of the file as it is. A removed experiment
  set to `false` is dropped; one set to `true` stays with its warning.
  A file with errors is never rewritten.

## [0.4.0] - 2026-11-13 (untagged)

### Changed

- **Breaking:** in pickers `tab` marks the selected row and moves down,
  `S-tab` marks and moves up; marking a marked row unmarks it. In the
  command palette, the project picker and code actions they still move.
- Picker rows are drawn in columns: buffers show `[+]` and their error
  and warning counts, jumps, marks and references the place and the
  line's text, code actions why they are disabled.

### Added

- A preview of the selected row beside the picker list: open documents
  with their unsaved text, closed files read in the background with
  their syntax colors, the row's line and range marked, commands with
  their doc and keys. `S-up` / `S-down` and `S-pageup` / `S-pagedown`
  scroll it, `A-p` hides or shows it; it needs a box of 80 cells.
  `picker-preview = false` in `config.toml` turns it off.
- A row of each picker's keys at the bottom of the box;
  `picker-hints = false` hides it.
- Marked rows: `A-a` marks every row shown or unmarks them all; `ret`
  opens every marked file, the selected one in the view and the others
  as tabs, `C-v` / `C-s` in splits while there is room and the rest as
  tabs.
- Picker actions: `A-d` closes buffers without unsaved changes, removes
  jumps, deletes marks or forgets a recent project, `A-w` saves
  buffers; the picker stays open.
- `picker_resume` (`space .`, `:picker-resume`) opens the last closed
  picker again with its query, selection and marks, its list up to
  date.
- Each picker kind keeps its accepted queries across runs; `C-up` /
  `C-down` step through them.
- The file picker lists recently and often opened files first and the
  current file last, and lets them win close matches.
- Mouse in pickers: a click selects a row, a double click opens it, the
  wheel scrolls the list or the preview, a click outside closes the
  picker.

## [0.3.11] - 2026-11-13 (untagged)

### Fixed

- A line break with several cursors in one run of spaces or tabs gives
  each cursor its own new line instead of failing with an overlapping
  edit error.

## [0.3.10] - 2026-11-13 (untagged)

### Changed

- The mutants the 2026-11-08 mutation run missed are covered: new tests
  for the behaviour they changed, code without effect simplified in
  four places, and the equivalent ones excluded from mutation runs
  with their reasons.

## [0.3.9] - 2026-11-08 (untagged)

### Changed

- `glyph-editor`'s integration tests build as one test binary instead
  of 27: a test build after an edit to the crate takes about 43 % less
  CPU time, and an incremental one about half the time.

## [0.3.8] - 2026-11-08 (untagged)

### Fixed

- The big-file search test builds its 256 MiB text from shared rope
  nodes: it runs in milliseconds instead of seconds and no longer times
  out the mutation run's baseline.
- `make mutants` mutates only the pure crates and runs parallel jobs,
  each building its mutant in its own target dir under the nextest
  `mutants` profile, with jobs picked from CPUs, memory and free disk,
  memory capped at 90 % of the host's and the run stopped when disk
  runs low.

## [0.3.7] - 2026-11-07 (untagged)

### Changed

- The start dashboard is no longer experimental: Glyph shows it
  whenever it starts with no file and no session to restore, or when
  every file of the restored session fails to open, without
  `[experimental] dashboard = true`. That setting now warns that no
  such experimental feature exists.
- `exp_dashboard` is now `dashboard` (palette and `:dashboard`), bound
  by no default key; a key bound to `exp_dashboard` warns and is
  ignored.

### Removed

- The built-in sample text shown at a bare start.

### Fixed

- The dashboard's Quit row quits Glyph with splits open instead of
  closing one view; it shows `:qa`.

## [0.3.6] - 2026-11-07 (untagged)

### Added

- Go to the definition, declaration, type definition and
  implementation of the symbol under the cursor with `g d`, `g D`,
  `g y` and `g i`; several places open a picker. `g r` lists the
  references.
- `space r` renames the symbol in every file through the language
  server. Files that are not open are opened in the background and
  left modified; nothing is saved.
- `space a` lists the language server's code actions at the selection,
  the preferred ones first.
- `:format` (`:fmt`) formats the document, `=` each selected range.
- `formatter = { command, args }` in `languages.toml` formats a
  language with an external program instead of its language server;
  `%{path}` in an argument is the document's path.
- Format on save: `auto-format = true` in `config.toml`, or per
  language in `languages.toml`; off by default. A save waits at most
  5 s for the formatting.
- `:write-all` (`:wa`) saves every modified document with a file.

## [0.3.5] - 2026-11-07 (untagged)

### Added

- **Experimental:** a start dashboard (`[experimental] dashboard =
  true`). When Glyph starts with no file and no session to restore, it
  shows the Glyph logo, the version, a menu (find file, recent
  projects, command palette, new file, quit) with each command's keys,
  and up to nine recent projects, over an empty document instead of
  the sample. `j` / `k` choose, `ret` or a row's key runs it, `esc`
  closes it; any other key works as usual and the dashboard goes away
  once the view under it changes. Rows follow the mouse and run on a
  click. `exp_dashboard` shows it at any time.

## [0.3.4] - 2026-11-07 (untagged)

### Added

- Glyph remembers the projects it worked in (a file's git repository,
  or the directory it was started in), across runs and instances.
- `space o` (`project_picker`) lists the recent projects, newest
  first; choosing one starts Glyph there in a new window. A Glyph with
  no file open closes itself, so it feels like switching.
- A window started by a launcher or by Glyph takes the focus.

## [0.3.3] - 2026-11-06 (untagged)

### Added

- `space k` shows a popup with the diagnostics under the cursor, in
  full, and the language server's documentation there; `C-d` / `C-u`
  scroll it, any other key closes it.
- A completion menu in insert mode: it opens as you type (after a
  server's trigger character, or after a pause once two word chars
  are typed) or with `C-x`, filters as the word grows and shows the
  selected item's documentation beside it. `C-n` / `C-p` or the
  arrows choose, `tab` accepts, `ret` accepts a chosen row. Imports
  the server adds come with the accepted item, in the same undo step.
- Signature help on `(` and `,` with the current parameter marked;
  `A-n` / `A-p` step through the signatures.
- `auto-completion`, `completion-trigger-len` and `completion-delay`
  in `config.toml`.
- The colors `popup-background`, `popup-border`, `markup-heading`,
  `markup-code`, `markup-link` and `signature-active`.

## [0.3.2] - 2026-11-06 (untagged)

### Added

- Mouse: a click in a view's text places the cursor and focuses the
  view, `shift` + click extends the selection, `alt` + click adds a
  cursor; a double click selects a word, a triple click the line.
  Dragging selects, and scrolls the view while held above or below
  it. A click on the line numbers selects the line, dragging there
  selects lines.
- The wheel and the touchpad scroll the view under the pointer; the
  cursor stays in view.
- The scrollbar thumb can be dragged; a click beside it jumps there.
- A click on a tab shows its file, a middle click closes it; a click
  on a `…` shows the first hidden tab there.
- The pointer is an I-beam over text.
- `mouse = false` in `config.toml` turns pointer buttons and the
  wheel off; `scroll-lines` (1 to 100, default 3) sets the lines one
  wheel notch scrolls.

## [0.3.1] - 2026-11-06 (untagged)

### Fixed

- Search, select-all-matches and replace find a match that starts right
  where the previous one ends; in some texts with combining marks it
  was skipped.

## [0.3.0] - 2026-11-06 (untagged)

### Added

- A gutter left of every view's text with line numbers and a sign
  cell: the most severe diagnostic starting on the line shows `●` in
  its color, else a mark on the line shows its letter.
  `line-numbers = "absolute" | "relative" | "off"` in `config.toml`
  (default `absolute`); relative numbers count from the cursor line
  outside insert mode.
- A scrollbar over the right edge of each view when its file is taller
  than the view, with ticks where diagnostics and search hits are.
- A tab bar over the views with one tab per open file: same-name files
  show the directories that tell them apart, `[+]` marks modified ones.
  `tab-bar = "multiple" | "always" | "never"` (default `multiple`, shown
  with two or more tabs).
- `g n` / `g p` and `:bn` / `:bp` (`:buffer-next`, `:buffer-previous`)
  show the next or previous tab's file; a count steps that many.
- `:bc` (`:buffer-close`) closes the file in the view, which then shows
  the file shown before it; `:bc!` closes a modified one.
- A file shown again comes back with the cursor and scroll where it was
  left.
- The status line shows the file's language before the encoding.
- Colors `line-number`, `line-number-current`, `mark`, `scrollbar`,
  `scrollbar-focused`, `scrollbar-hit`.

### Changed

- **Breaking:** opening another file in a view keeps the one it
  replaces open as a tab; only an unmodified scratch without a file
  still closes. `:bc` closes a file.
- The diagnostic sign cell is always there, so a first diagnostic no
  longer moves the text; the text starts after the gutter.
- The current-line highlight covers the gutter too.

## [0.2.5] - 2026-11-06 (untagged)

### Added

- Sessions: started without a file in a project it was quit in before,
  Glyph comes back with the same files in the same splits, each view
  at its selection and scroll with its jump list, and the marks. Files
  that are gone close their views, with one message counting them.
  Started with a file, the saved layout is neither restored nor
  replaced. `restore-session = false` in `config.toml` turns this off.
  The layout is also kept a few seconds after typing stops, so a
  logout keeps it.
- The `:` and search history, the registers `a`–`z` and `"` (values up
  to 64 KiB) and the commands run from the palette are kept across
  runs, in any project; two Glyphs merge their history. Registers are
  kept as typed in `$XDG_STATE_HOME/glyph/history.json` (mode `0600`),
  passwords included.
- The command palette lists the commands run from it first, newest
  first, until something is typed.

## [0.2.4] - 2026-11-06 (untagged)

### Added

- A jump list per view: going to the file start or end, a line, a
  search hit (`n`, `N`, `/` and `?` accepted with `ret`), a diagnostic
  or a mark, or showing another document, remembers the place left.
  `C-o` goes back through those places and `C-i` / `tab` forward again,
  with a count; places on the present line are skipped. A place in a
  file that was closed since opens the file again. `save_selection`
  (no default key) adds the present place, and `space j` lists the
  places in a picker. Splits start with a copy of the list.
- Marks: `M` then a letter keeps the selection under that letter
  (`a`–`z` and `A`–`Z`, one set for the editor), `'` then the letter
  goes back to it from any view, opening its file if it was closed.
  Marks follow edits to their text. `space '` lists them in a picker.

## [0.2.3] - 2026-11-06 (untagged)

### Fixed

- Leaving select mode with a lone line break selected (`esc`, `v`,
  `y`, `space y`, or a paste or `:s` that changes nothing) no longer
  leaves the normal-mode cursor on the break of a line with content; it
  moves to the line's last character, as `esc` from insert mode does.
  `d` and `R` still act on the selected break.

## [0.2.2] - 2026-11-06 (untagged)

### Added

- An `[experimental]` table in `config.toml` turns features still
  being tried on by name (`[experimental] <name> = true`); each is off
  by default, and changing or removing one is never a breaking
  change. A name that is no experiment is logged as a warning and the
  rest of the file applies; a `keymap.toml` binding to an experimental
  command (`exp_…`) that no longer exists is a warning and leaves the
  key's default binding. An experimental command whose feature is off
  is left out of the command palette and `:` completion and says so
  when run. No experiment exists yet.

## [0.2.1] - 2026-11-05 (untagged)

### Added

- Surround: `m s <c>` wraps every selection in the pair of `<c>`,
  `m d <c>` deletes the `<c>` pair around every selection and
  `m r <c> <d>` replaces it with the `<d>` pair, each one undo step.
  `<c>` is a bracket, a quote or other punctuation, `m` for the
  nearest bracket pair, or `t` for an HTML or XML tag, whose name and
  attributes are read in the minibuffer (`m r t t` renames a tag). A
  count picks the pair further out. Wrapping whole lines in a bracket
  or tag puts it on lines of its own around the indented lines, and
  deleting a pair alone on its lines removes those lines.

## [0.2.0] - 2026-11-05 (untagged)

### Added

- Auto-pairs in insert mode: typing `(`, `[`, `{`, `"`, `'` or a
  backtick before the end of the line, whitespace or a closing
  character also types its closer, with the cursor between; a quote
  after a letter, digit, `_` or the same quote stays single. Typing a
  closer in front of the same character steps over it, backspace
  between an empty pair deletes both, and `ret` between a pair opens
  an indented line between them also in files without a grammar.
- Typing `)`, `]` or `}` with only whitespace before it on its line
  moves it to the indentation of the line holding its opening bracket.
- `auto-pairs = false` in `config.toml` turns pairing off;
  `auto-pairs` in a `[[language]]` of `languages.toml` turns it off for
  the language (`false`) or gives its own pairs
  (`{ "(" = ")", "<" = ">" }`). The built-in `rust` language does not
  pair `'`, so lifetimes stay single.

### Changed

- **Breaking:** typing an opening bracket or quote in insert mode now
  inserts its closer too by default; `auto-pairs = false` restores
  plain typing.

## [0.1.34] - 2026-11-05 (untagged)

### Added

- Splits: `C-w v` splits the view side by side, `C-w s` one above the
  other, showing the same document with its own cursor and scroll;
  `C-w h` / `j` / `k` / `l` move to the neighboring view, `C-w w` to
  the next one, `C-w q` closes the view, `C-w o` closes the others.
  Each key also works with Ctrl held (`C-w C-v`). A split that would
  leave a half under 2 rows or 10 columns is refused.
- `:vsplit` / `:vs` and `:hsplit` / `:hs`, with an optional file to
  show in the new view; `:quit-all` / `:qa` quits whatever the views.
- In the file and buffer pickers `C-v` opens the selected row in a new
  view to the right, `C-s` in one below.
- Every view has its own status line; the one of an unfocused view
  shows the file and its cursor position, dimmed. Unfocused views draw
  their cursors as steady blocks and no current line.
- Colors `separator` (the line between side-by-side views) and
  `status-inactive-foreground`, in themes and `[colors]`.

### Changed

- `:quit` and `:write-quit` close the focused view while other views
  are open, and quit on the last one as before. Closing the window
  quits as `:quit-all`.
- The picker box is centered over the panes with their status lines.

## [0.1.33] - 2026-11-05 (untagged)

### Added

- Command palette (`space ?`): every command with its key bindings in
  the current mode and a one-line description, then every `:` command
  with its aliases. Typing narrows the list by fuzzy matching on the
  name; `ret` runs the selected command with the count and register
  typed before `space ?`. A `:` command that needs an argument opens
  the `:` line with its name typed.

## [0.1.32] - 2026-11-05 (untagged)

### Added

- File picker (`space f`): the files under the project root (the
  nearest directory with `.git` above the working directory, else the
  working directory), as `.gitignore`, `.ignore` and git's exclude
  files allow, hidden files left out, at most 200000. Typing narrows
  the list with fuzzy matching (fzf syntax: `'` exact, `^` prefix, `$`
  suffix, `!` negation, smart case); `ret` opens the selected file.
- Buffer picker (`space b`): the open documents, the most recently
  shown first, `[+]` on modified ones; `ret` shows the selected one.
- In a picker: `down` / `C-n` / `tab` and `up` / `C-p` / `S-tab` move
  the selection, `pagedown` / `pageup` by a page, the query edits as
  in the `:` line, `esc` / `C-c` close. The count of matches and
  items shows on the right, with `…` while the list may still change.
- Colors `picker-background` and `picker-match` in themes and
  `[colors]`.

## [0.1.31] - 2026-11-05 (untagged)

### Changed

- The end-to-end language server test against `rust-analyzer` runs in
  every `make ci` instead of only by hand.

## [0.1.30] - 2026-11-05 (untagged)

### Fixed

- `m i (` and the other text objects, expand and shrink no longer leave
  a block on a line break when the object is a lone line break, as in
  `(` at a line end and `)` on the next line; the cursor goes to the
  line's last character instead.

## [0.1.29] - 2026-11-05 (untagged)

### Added

- Language servers: a language in `languages.toml` names one under
  `[language.language-server]` (`command`, `args`,
  `initialization-options`) and the files marking its project root
  under `roots`; Rust runs `rust-analyzer` by default. One server runs
  per language and project, the highest directory with a root marker
  below the repository; every open file of the language is kept in
  sync with it.
- Diagnostics from the server: underlined in the text, a sign in a new
  one-column gutter in the color of the most severe one on the line,
  error and warning counts in the status bar (`E2 W1`), and the message
  of the diagnostic under the cursor in the minibuffer. `] d` and `[ d`
  select the next and previous one, wrapping.
- Theme and `[colors]` keys `error`, `warning`, `info` and `hint`.
- A crashed server starts again after 1, 2, 4, 8 and 16 s and stops
  after five crashes within three minutes; `:lsp-restart` starts it
  again. Quitting stops every server and the processes it started.

## [0.1.28] - 2026-11-05 (untagged)

### Added

- `A-o` / `A-up` grow each selection to the syntax node around it and
  `A-i` / `A-down` shrink it back, step by step, or to its first node.
- `m i <c>` and `m a <c>` select inside or around a text object: `f`
  function, `t` type, `a` argument, `c` comment from the syntax tree in
  Rust, JSON and TOML files; `w` word, `W` WORD, `p` paragraph, bracket
  pairs (`(` `[` `{` `<`), quotes (`"` `'` `` ` ``) and `m` the nearest
  bracket pair in any file.
- `ret` and `o` indent the new line: one level inside blocks, lists and
  arguments from the syntax tree, `{|}` splits into three lines, and
  elsewhere the line's indentation is copied. Tabs or the space width
  are detected from the file.

## [0.1.27] - 2026-11-05 (untagged)

### Added

- Syntax highlighting for Rust, TOML and JSON files with compiled-in
  Tree-sitter grammars. Files are parsed in the background and
  re-parsed incrementally after edits, undo and redo; highlights move
  with the text until the new parse arrives. Lines over 4 KiB and
  files over 256 MiB are not highlighted.
- `languages.toml` in the config dir maps file extensions and file
  names to the built-in grammars; entries replace built-in languages of
  the same name or add new ones.
- Theme files: `theme` in `config.toml` names `themes/<name>.toml` with
  `[ui]` colors (the keys of `[colors]`) and `[syntax]` colors by
  highlight name, such as `"function.method"`, falling back to the
  shorter name. The built-in `catppuccin-mocha` theme has syntax
  colors; `[colors]` still applies over the theme.

## [0.1.26] - 2026-11-05 (untagged)

### Added

- Regex search: `/` and `?` with a live preview while typing, `n` and
  `N` (in select mode they add the match), wrapping once around the
  text. Patterns are case-insensitive unless they have an uppercase
  letter.
- `*` searches for the selected words, `A-*` for the selected texts.
- Regex selections: `s` selects the matches inside each selection, `S`
  splits on them, `K` keeps and `A-K` drops the selections that match.
- `c` and `A-c` delete the selections and insert in their place, one
  undo step with the typing; `% s foo ret c bar esc` replaces every
  `foo`.
- `:replace` / `:s` `/pattern/replacement/` replaces inside every
  selection in one undo step, any delimiter, `$1` and `${name}` for
  groups.
- The `/` register holds the last search pattern.
- Every match of the last search is highlighted, found in the
  background, with a hit count in the status bar.
- `[colors] search-hit` sets the highlight color.

### Changed

- `esc` in normal mode hides the search highlights until the next
  search.

## [0.1.25] - 2026-11-05 (untagged)

### Added

- Word motions `w` `b` `e` and WORD motions `W` `B` `E`: in normal mode
  they select the word they move over (`w d` deletes a word), in select
  mode they extend.
- Find and till a character: `f`, `t`, `F`, `T`, then the character;
  `ret` finds a line break, `esc` cancels.
- Paragraph motions `] p` and `[ p`.
- Goto: `g g` (first line, or line count), `G` (line count, or the last
  line), `g e` (last line) and `:goto <line>` (`:g`).
- `m m` goes to the matching bracket.

### Changed

- `j` and `k` keep the column across shorter lines.

## [0.1.24] - 2026-11-04 (untagged)

### Added

- Select mode (`v`, status bar `SEL`): motions extend each selection
  from its anchor to the cursor; `v` or `esc` returns to normal mode
  with the selections kept, and `d`, `y`, `p`, `P`, `R` and the
  clipboard keys act on them and return to normal mode.
- Selection commands: collapse (`;`), flip (`A-;`), keep or remove the
  primary selection (`,` / `A-,`), rotate the primary (`)` / `(`), copy
  each selection to the next or previous line (`C` / `A-C`), split
  each selection into its lines (`A-s`).
- `R` replaces each selection with the register without yanking it.
- `[select]` table in `keymap.toml`: select mode uses the normal-mode
  bindings with the `[select]` entries over them; an empty command
  unbinds an inherited key there.
- The status bar shows the primary selection and the selection count
  (`2/5`) when there is more than one selection.

### Changed

- A paste from a register holding as many values as there are
  selections pastes one value into each selection (`p`, `P`, `R`,
  `C-r`); the system clipboard and primary selection hold one value.

## [0.1.23] - 2026-11-04 (untagged)

### Fixed

- An edit next to a lone `\r` no longer joins it with a `\n` into one
  line break (paste, `enter`, typing, delete): the `\r` becomes the
  document's line ending, so the line the command meant to keep stays.
- A yanked line ended by a lone `\r` pastes as a whole line with `p`
  and `P`, like a line ended by `\n`.

## [0.1.22] - 2026-11-04 (untagged)

### Added

- Typing benchmark (`make bench ARGS="--bench typing"`): a key typed,
  a cursor move and a one-line scroll through the editor, compositor
  and renderer at 1080p and 4K, drawn in full and with a row-damage
  prototype, with each part of the frame timed.

## [0.1.21] - 2026-11-04 (untagged)

### Added

- Recovery files: modified documents are copied to
  `$XDG_STATE_HOME/glyph/recovery/` 4 s after the last key (at most
  every 60 s while typing), at once when Glyph panics on its UI thread
  or stops on a fatal error, and removed on quit.
- Panics are logged at `error` with the thread, place, message and a
  backtrace, without hanging when the logger itself panicked.
- On start, and with `:recover`, Glyph offers what a crashed session
  left: `y` restores (the document reads modified, `u` shows the file's
  text), `n` discards, `esc` keeps the files for later.
- Opening a file reports a copy an interrupted save left beside it.

## [0.1.20] - 2026-11-04 (untagged)

### Added

- Registers: `y` yanks the selection, `p` / `P` paste after / before
  it (whole lines when the text ends in a line break), with a count;
  `"` and a name picks the register (`"a`–`"z`, `"_` discards),
  `C-r` and a name inserts one in insert mode.
- `x` selects the line (again or with a count: more lines), `%` the
  whole text.
- The system clipboard as `+` (`space y`, `space p`, `space P`) and the
  primary selection as `*`, through `ext-data-control-v1`; keys typed
  while a paste is read apply after it, a silent app times out after
  2 s. Without data-control both stay registers inside Glyph.
- A selection made in Glyph becomes the primary selection other apps
  paste with a middle click; `primary-selection = false` in
  `config.toml` turns it off.
- `A-d` deletes without yanking.

### Changed

- `d` also yanks what it deletes into the register.
- `"` in normal mode and `C-r` in insert mode are register prefixes;
  `keymap.toml` bindings starting with them are refused.

## [0.1.19] - 2026-11-04 (untagged)

### Added

- A minibuffer row under the status bar; `:` in normal mode opens a
  command line there with readline-style editing keys, `tab`
  completion of command names and session history on `up` / `down`.
- `:open` / `:o <path>` (relative or `~/` paths; an open file is shown
  instead of read again), `:write` / `:w [path]` (save as; an existing
  file is kept unless `!`), `:write!` (save over a file changed on
  disk), `:quit` / `:q`, `:quit!`, `:write-quit` / `:wq` and `:log`;
  every command name also runs from the line (`:undo`).
- Quitting with unsaved changes, by `:quit` or by closing the window,
  asks first (`y` saves all, `n` discards, `esc` cancels) and waits
  for running saves; closing the window again quits at once.
- The first config problem found at start shows in the minibuffer,
  with how many more the log has.

### Changed

- Messages show in the minibuffer row instead of the status bar; the
  text area is one row shorter.

## [0.1.18] - 2026-11-04 (untagged)

### Added

- `glyph FILE` opens the file; a missing file opens empty and is
  created on the first save.
- `C-s` (command `write`) saves atomically through a temporary file,
  keeping owner and mode, symlinks and hard links; a file changed on
  disk since it was read is not overwritten.
- When the window gains focus, unmodified documents whose file changed
  reload with only the changed region moving; modified or deleted
  ones are reported.
- Files with a byte order mark keep it; invalid UTF-8 and binary files
  open read-only.
- The status bar shows `[+]` for unsaved changes, `[RO]`, the
  encoding and messages such as refused edits and save results.

### Changed

- Newlines and `o` insert the document's line ending (`\r\n` in CRLF
  files) instead of always `\n`.

## [0.1.17] - 2026-11-04 (untagged)

### Added

- A `[colors]` table in `config.toml` sets any of the eight UI colors
  as `"#rrggbb"` or `"#rrggbbaa"`.

### Changed

- The default colors are Catppuccin Mocha.

## [0.1.16] - 2026-11-03 (untagged)

### Changed

- Glyph is licensed under MIT only; the Apache-2.0 option is dropped.

## [0.1.15] - 2026-11-03 (untagged)

### Added

- A background worker pool for jobs that would block the editor.

### Changed

- Fonts load in the background while the window opens.

## [0.1.14] - 2026-11-03 (untagged)

### Added

- Keys run commands through the keymap, so the built-in bindings and a
  user `keymap.toml` take effect in the window.
- A count before a normal-mode key repeats its command (`3j`); counts
  stop at 100 000.
- Key sequences such as `g h` wait for their next key; a key that
  completes no binding cancels them.
- The status bar shows the pending count and keys.
- Arrow keys move in normal and insert mode; `home` and `end` work in
  insert mode.
- Non-Latin layouts reach normal-mode bindings and `C-` keys through
  the key at the same place on a US layout.
- Text committed by an input method is typed in insert mode, and the
  input method is told where the cursor is.

### Changed

- A normal-mode binding that starts with a digit is rejected, since
  digits there are the count.

## [0.1.13] - 2026-11-03 (untagged)

### Added

- An editor pane draws a document's text with the current line
  highlighted, selections, a block cursor in normal mode and a bar in
  insert mode; other cursors show in a second color.
- A status bar shows the mode, the file name (`[scratch]` without
  one), the cursor's line and column and the line ending.
- Views scroll with their cursor and keep 3 lines of context above
  and below it.
- Documents detect their line ending (LF or CRLF) from the first line
  break.

### Changed

- The sample text is shown as a scratch document: `j` and `k` move the
  cursor instead of scrolling, `i` enters insert mode and typing
  inserts text, `Esc` returns to normal mode.

## [0.1.12] - 2026-11-03 (untagged)

### Added

- `config.toml` keys `font-family` (default `JetBrains Mono`),
  `font-size` (6 to 72 logical pixels, default 14; line height follows
  it) and `ligatures` (default `true`; `false` turns off ligatures and
  contextual alternates). A `font-size` out of range is reported with
  its line.
- JetBrains Mono Regular is built into Glyph (SIL Open Font License
  1.1), so the default font is there on any system.
- Text and shapes stay sharp at fractional scale factors, and the
  window follows a scale change when it moves to another output.
- The window highlights the top line and shows a blinking block cursor
  on its first character.

### Changed

- The blink now shows and hides the cursor instead of dimming the
  background.

## [0.1.11] - 2026-11-02 (untagged)

### Added

- The window shows text: a built-in sample (part of Glyph's own source
  plus a line each of tabs, ligatures, emoji and Arabic) in JetBrains
  Mono 14 px, or the system's monospace font when JetBrains Mono is
  not installed, with color emoji and font fallback for other scripts.
  `j` and `k` scroll it one line. Only the lines on screen are shaped,
  and each line once until it changes.

### Removed

- The background no longer changes color on each key press; the blink
  stays.

## [0.1.10] - 2026-11-02 (untagged)

### Added

- Glyph opens a window on Wayland and draws it with the GPU (Vulkan),
  for now a plain color that changes on each key press and blinks
  until 10 s without input. It redraws only when something changes,
  draws nothing while on a hidden workspace, follows resizes and scale
  changes, and closes cleanly. Present mode is Fifo by default; set
  `GLYPH_PRESENT_MODE=mailbox` to force Mailbox. Fifo on a hidden
  workspace needs Locus 0.5.28 or newer (`fifo-v1`); on an older Locus
  use Mailbox.
- Startup fails with a clear message and exit code 1 when there is no
  Wayland display or no GPU adapter that can draw to the window.

### Changed

- Log records from other crates (`wgpu`, `naga`, `winit`, …) are kept
  only at `warn` or worse unless the log level is `trace`.

## [0.1.9] - 2026-11-02 (untagged)

### Added

- `config.toml` with `log-level` (`off` to `trace`), and `keymap.toml`
  with one table per mode and one binding per line, such as
  `"g h" = "goto_line_start"`; `""` unbinds a default. Both are read
  from the config dir at start over built-in defaults. Unknown keys,
  modes and commands, bad key names and overlapping sequences are
  logged with file and line, and a bad file keeps the previous
  settings.
- Default bindings for the phase 1 commands: `h` `j` `k` `l`, `g h` /
  `home`, `g l` / `end`, `i`, `a`, `o`, `d`, `u`, `U` and `esc` in
  normal mode; `esc`, `backspace`, `del` and `ret` in insert mode. Keys
  do not reach them until input handling lands.

### Changed

- An invalid `GLYPH_LOG` value is now ignored in favour of `log-level`
  instead of falling back to `info`.

## [0.1.8] - 2026-11-02 (untagged)

### Added

- Phase 1 commands: grapheme-safe moves left, right, up and down, line
  start and end, insert and append, open a line below, back to normal
  mode, delete the selection, delete before and after the cursor,
  newline, undo and redo with a count, and typed text at every cursor.
  Normal mode has a block cursor on one grapheme, insert mode a gap.
  No key bindings yet.

## [0.1.7] - 2026-11-02 (untagged)

### Added

- Editor state: documents with their own undo history and version,
  several views of one document each with its own selection, normal
  and insert modes, and a registry of named commands run with a count,
  a register and the time of the key press. Edits from one view move
  the selections of the others. File effects are queued as requests.
  Documents over 256 MiB are flagged for no whole-file features.

## [0.1.6] - 2026-11-02 (untagged)

### Added

- Large-file benchmarks of the text core (`make bench`): open, full
  pass, edits with one and many cursors, undo, positions, grapheme
  steps and viewport on 1 MB to 1 GB of text, one 1 GB line and one
  huge grapheme cluster, plus resident memory of rope and history.

## [0.1.5] - 2026-11-02 (untagged)

### Added

- Undo tree: undo, redo and jumps to any revision, with older branches
  kept after an edit following an undo. Undo restores the selection the
  edit was made from. Consecutive edits merge into one step until the
  cursor moves, a pause of one second passes or the step is sealed.
  Steps can also be walked in creation order or found by time.

## [0.1.4] - 2026-11-02 (untagged)

### Added

- Selections: one or more ranges with a primary, kept sorted with
  overlapping ranges merged.
- Transactions: change sets of retain / delete / insert built from
  edits or one edit per selection range; apply, compose, invert and
  map positions and selections through them. Bad edits are errors, not
  panics.

## [0.1.3] - 2026-11-02 (untagged)

### Added

- Text core: rope buffer; conversions between char index,
  line/column, byte offset and UTF-8 / UTF-16 / UTF-32 columns, with
  errors instead of panics on bad input; grapheme cluster stepping that
  never splits a visible character. Lines break at `\n`, `\r\n` and
  `\r` only.

## [0.1.2] - 2026-11-02 (untagged)

### Added

- Log file at `$XDG_STATE_HOME/glyph/glyph.log` (default
  `~/.local/state/glyph/`), rotated to `glyph.log.1` at 1 MiB; stderr
  when the file cannot be used.
- `GLYPH_LOG` environment variable sets the log level (`error` to
  `trace`, or `off`; default `info`).
- XDG config, state and cache dirs resolved at start.

## [0.1.1] - 2026-11-02 (untagged)

### Changed

- New pure crate `glyph-editor` for editor state, modes and commands,
  between the text core and the UI; `glyph-core` keeps rope,
  selections, change sets and history.

### Fixed

- `make ci` failed `cargo fmt --check` on the empty crate sources.

## [0.1.0] - 2026-11-01 (untagged)

### Added

- Cargo workspace with core, config, syntax, lsp, render, ui and binary
  crates.
- Docker dev and GUI containers, Makefile targets, lint and deny config.
