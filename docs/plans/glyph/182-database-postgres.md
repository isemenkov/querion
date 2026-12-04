# Change 182 Implementation Plan — Connections and PostgreSQL (S53a)

Named connections in a config file, TLS, read-only connections,
connection state, and PostgreSQL as the first networked engine. MySQL
and MariaDB follow in change [183](183-database-mysql.md): S53 is split
because the two drivers share little and each needs its own tests.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [078](078-phase-6-databases.md),
[180](180-database-helper.md), [181](181-database-credentials.md) and
[117](117-config-reload.md) (reload).

## Scope recap

In scope:

- **`databases.toml`** in the config dir, reloaded as the other files (change 117); a bad file keeps the
  values in use and names line and key. One table per connection:

  ```toml
  [connections.shop]
  engine = "postgres"          # "sqlite" (path = "…"); "mysql" with 183
  host = "db.example.com"      # or a socket directory starting with /
  port = 5432
  user = "shop"
  database = "shop"
  tls = "verify"               # off, prefer, require, verify
  ca = "~/certs/ca.pem"
  client-cert = "~/certs/me.pem"
  client-key = "~/certs/me.key"
  read-only = true
  keyring = false
  ```

  A name is 1 to 64 of `[A-Za-z0-9_.-]`, not starting with `.` or `-`,
  since 186 names a file after it. Unknown keys are errors; a `password` key is the error `passwords are
  not kept in config; use ~/.pgpass, the keyring or the prompt`.
- **Commands**: `database_connect` (picker of connections with
  engine, host, state), `database_disconnect`,
  `database_config` (opens `databases.toml`, made with a commented
  example when missing). `database_open` of 180 stays for a file.
- **Keys**: 078's table.
- **State**: a session is closed, connecting, up or lost. The status bar
  shows the session of the focused result or console: its name, `RO`
  when read-only, `connecting to <name>…`, or `<name> disconnected` in
  `diagnostic-error`. A lost session reconnects on the next statement,
  never in a loop, and never re-runs one.
- **PostgreSQL session**: `tokio-postgres` on a current-thread runtime on
  the session's own thread; `application_name=glyph`, TCP keepalive,
  connect timeout 15 s, notices sent on as `Notice`.
- **Rows as the server's text**: every statement is prepared first (the
  columns' types, origin table and column, and errors with the exact
  position come from that). A `SELECT`, `VALUES`, `TABLE` or `WITH`
  without a data-modifying part runs as `DECLARE … CURSOR` and `FETCH
  200` over the simple protocol; anything else runs over the simple
  protocol directly and its rows are read as a stream, a page per
  `More`. A statement the server cannot prepare is an error, which also
  makes the server check that it is one statement.
  - Outside an explicit transaction the cursor gets one of its own,
    `READ ONLY` until 186, ended when the rows are read, the run is
    closed, another statement starts or no page was asked for 5 minutes
    (`the result was closed after 5 minutes`), so no connection sits
    idle in a transaction.
- **Transaction state** from `ReadyForQuery`: the driver does not pass
  it on, so its stream is wrapped and the status byte read from the
  messages (after TLS).
- **Cancel** through the cancel token, over TLS when the session is.
- **Read-only** (`read-only = true`, and every connection until 186):
  each statement runs inside `BEGIN READ ONLY` in which the helper has
  already taken a snapshot (`SELECT 1`), after which the server refuses
  to turn the transaction read-write, by `SET` or `set_config` alike.
  Transaction control is refused by its leading keyword, and prepare
  stops a second statement in the text. The state read after each
  statement must still be inside the transaction, else the session is
  closed. `default_transaction_read_only=on` is set besides. It guards
  against mistakes; a read-only transaction may still call
  `pg_terminate_backend`, and the server's grants are the real limit, as
  `database.md` says.
- **`glyph-sql`** (new pure crate): a lexer for the PostgreSQL and SQLite
  dialects (strings with their escapes, quoted names, nested comments,
  dollar quotes, parameters) giving statements with their ranges and
  leading keywords. Used here to choose the cursor path and to
  refuse transaction control when read-only; 186 splits consoles with it.
- **TLS**: rustls with `ring`; `verify` checks chain and name against
  the system roots (`rustls-native-certs`) or `ca`; `require` encrypts
  without checking and says so once per connect; `prefer` falls back to
  plain. Default `verify`, and `prefer` for loopback hosts and sockets.
- **`deny.toml`**: the `tokio` ban gets `wrappers` naming the helper and
  the driver crates, so `tokio` cannot reach the editor process.

Out of scope: MySQL (183), tunnels (188), writing transactions (186),
`COPY`, `LISTEN`, SCRAM channel binding options beyond the driver's.

## Sources of truth

- PostgreSQL manual: "Frontend/Backend Protocol", `DECLARE`, libpq
  `sslmode`, `default_transaction_read_only`, lexical structure.
- `tokio-postgres` 0.7.18 source: extended queries ask for binary
  results only (`query.rs`), simple rows carry names only
  (`simple_query.rs`), `Column` has `table_oid` and `column_id`,
  `Config::connect_raw` takes any stream.
- `psql`'s `psqlscan.l` for the lexer's rules.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Config place | `databases.toml`, not `[[database.connection]]` in `config.toml` | Hosts and user names are data of one person and machine, and `config.toml` is what people publish with their dotfiles; a mistake in one connection must not set the whole config back; `languages.toml` is apart for the same size. 078 left names to this plan |
| Text through cursors | `prepare` then `DECLARE` and simple `FETCH` | The driver's portals give binary only, which needs a decoder per type and fails on extension types; the server's text is right for all of them |
| Partly run `SELECT`s | A volatile function runs only for rows fetched, as in every paging client; `database_more` with a count and export (191) read all | Named in `database.md`; fetching everything would break paging |
| Planner | `cursor_tuple_fraction` left alone | First rows fast is what a grid wants; the setting stays the user's |
| Lexer | Own (`glyph-sql`); `sqlparser` 0.64.0 (Apache-2.0) only in its tests, as an oracle on valid SQL | Consoles hold half-typed text, and `sqlparser`'s tokenizer stops at the first unterminated quote, gives lines and columns, and unwraps executable comments; `pg_query` knows PostgreSQL only and brings its whole C parser. A lexer that recovers is the part that must not be borrowed |
| Read-only | A read-only transaction with a snapshot, not a list of refused statements | The server enforces it; a list misses `set_config`, `DO` blocks and whatever comes next |
| Transaction state | Read off the wire | Guessing from keywords is wrong for procedures, errors and `DO` blocks, and 078's rule is that nothing commits unasked |
| `tokio` | 1.54.1 enters the workspace, helper only, current-thread, banned elsewhere by `wrappers` | 078; a driver on `smol` would need a fork or compatibility layer. Cost: `tokio`, `tokio-util`, `rustls`, `ring`, `x509-cert` in the lock |
| TLS crates | `tokio-postgres-rustls` 0.14.0, `rustls` 0.23.46, `rustls-native-certs` 0.8.5, `ring` | 078 (rustls). `aws-lc-rs` needs cmake and a larger C build; `ring`'s licence is already allowed |
| Default TLS mode | `verify`, unlike libpq's `prefer` | `prefer` accepts any man in the middle; a tunnel or a local socket is the case without certificates |
| Engines in tests | PostgreSQL from Debian in the dev image, a private server per test run on a Unix socket in the temp dir | `make ci` is the only check and runs one container; no service has to be up |
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph-sql/`, `crates/glyph-config/src/databases.rs`,
`crates/glyph-db/src/postgres.rs`, `postgres/stream.rs` (status reader),
`tls.rs`, `crates/glyph-db/tests/postgres.rs`.

Modified: `Cargo.toml`, `Cargo.lock`, `deny.toml`,
`docker/dev/Dockerfile` (`postgresql`), `docker/mutants.sh`
(`glyph-sql`), `crates/glyph-db/src/` (`main.rs`, `session.rs`),
`crates/glyph-db-protocol/src/message.rs`, `crates/glyph-editor/src/`
(`database.rs`, `picker/`, `pickers.rs`, `commands.rs`),
`crates/glyph-ui/src/status_bar.rs`, `crates/glyph/src/`
(`config_files.rs`, `config_watch.rs`, `database.rs`, `app.rs`),
`docs/architecture/` (`database.md`, `config.md`, `files.md`,
`workspace.md`, `concurrency.md`, `ui.md`, `testing.md`),
`crates/glyph-config/src/default_keymap.toml`, `docs/keymap.md`,
`docs/roadmap.md`, `CHANGELOG.md`.

## Phase A — Config

1. `databases.toml` types, errors, reload, the password refusal.

## Phase B — Lexer

1. `glyph-sql` for PostgreSQL and SQLite with property tests.

## Phase C — Session

1. `tokio`, TLS, connect, credentials (181), notices, status reader.
2. Cursor and direct paths, cancel, idle close, read-only.

## Phase D — Glyph

1. Connection picker, state, status bar, reconnect.
2. Docs, changelog, version, roadmap, status.

## Tests

- Config: every key, bad names (`../x`, `a/b`, empty), unknown key, password key, bad engine and port,
  reload keeping the old values, no file at all.
- Lexer: strings, `E''`, `U&''`, dollar quotes with tags, nested
  comments, `::`, `?` operators, SQLite trigger bodies; `proptest`:
  ranges cover the input in order, never panics, splitting the joined
  statements gives them back; on valid SQL the token bounds agree with
  `sqlparser`'s.
- PostgreSQL 17 in the image: every built-in type, arrays, composites,
  enums and a domain read as `psql` prints them (the test runs `psql`
  beside it); data-modifying CTE, `RETURNING`, `SHOW`, `EXPLAIN`,
  `VACUUM`; pages of 200; idle close; transaction states idle, open and
  failed, through `BEGIN`, `DO` and an error; cancel in `pg_sleep`;
  read-only refuses `SET`, `set_config`, `DO`, `CALL`
  with `COMMIT`, two statements in one text, `COMMIT`, `RESET ALL`; SCRAM and refused passwords; server
  killed mid-result.
- TLS: self-signed CA with `verify` and `ca`, wrong name refused, a
  server without TLS under each mode, client certificate.
- `cargo deny` fails when `tokio` is added to `glyph` (checked once by
  hand).
- `make ci`; image rebuilt and the old ones removed.

## Definition of done

- A connection in `databases.toml` opens with a password from any source
  of 181, runs and pages statements, cancels, and shows its state; a
  read-only one refuses writes.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- The status reader must follow the framing of every backend message;
  one wrong length desynchronises it. It reads a copy and fails closed
  (state shown as unknown, treated as open).
- `connect_raw` for sockets: `has_hostname` and the TLS mode have to be
  passed as the driver expects.
- A pooler in transaction mode (PgBouncer) breaks named prepared
  statements and session settings; `database.md` names session mode as
  required.
- Starting PostgreSQL per test run adds seconds to `make ci`; measured
  and recorded.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `ring` declared as a dependency | Through rustls' `ring` feature | Nothing uses it directly |
| — | `futures-util` 0.3.34 in the workspace, helper only; it was in the lock already | Reading the driver's row stream needs its `Stream` methods |
| — | `postgres/connect.rs`, `answers.rs` in the helper | Connecting apart from running; the run's answers shared with SQLite |
| — | `COPY`, `DEALLOCATE ALL` and `DISCARD ALL` are refused | `COPY FROM STDIN` would hang the driver and a server-side `COPY TO` writes files in a read-only transaction; the others drop the driver's own statements |
| — | `ca` without `tls = "verify"` and TLS files on a socket are config errors | A security setting must not be ignored silently |
| — | Picking a connection that is open makes it the one statements run in, with a message; no second session | Two sessions of one connection would differ only by accident; consoles of 186 choose the session per console |
| Status bar: the session of the focused result or console | Of the focused result only | Consoles come with 186 |
| — | `database_config` refused over ssh (`databases.toml is not editable over ssh; edit it on this machine`); `database_connect` works there | The config and the helper are this machine's; a remote Glyph opens its files on the host |
| `crates/glyph-db/tests/postgres.rs` | Also `tests/server.rs` (a server per test, shared by path with `src/postgres/tests.rs`), and the idle close in `src/postgres/tests.rs` with an idle of 300 ms | The 5-minute idle is not shortened for the process; a test of its own needs the in-process session |
| — | Also modified: `glyph-editor` `request.rs`, `lib.rs`, `typed.rs` (`config-reload`'s doc), tests; `glyph` `app/ssh.rs`, `activity.rs`, `main.rs`; `glyph-config` `lib.rs`; `glyph-ui` snapshots | What the new requests, picker and status segment touch |
| — | `packaging/arch/PKGBUILD`: `check()` adds `glyph-sql` and skips the tests named `postgres::` | They start a PostgreSQL server, which the Arch build has not; `make ci` runs them |
| A domain reads as `psql` prints it | Its values do; its column's type is the base type | The server's row description names the base type of a domain |

## Status

Planned 2026-11-24, done 2026-11-25, version 0.11.44. `make ci` passes:
3614 tests, 4 skipped. A PostgreSQL test takes about 3 s alone and up
to 10 s under `make ci`'s load; the tests run side by side. `cargo
deny` failed by hand with `tokio` added to `glyph` (`error[banned]`)
and passes without it.

The flaky `lsp::tests::messages::a_crash_is_kept_with_what_the_server_wrote_and_its_restart_clears_the_mark`
failed once in a narrower run (`Broken pipe` in the message before the
exit status) and passed in `make ci`; code this change does not touch.

Open: not tried in a window against a server; `make pkg` and `make
release` were not run.

| Deferred | Why | Where it would go |
|---|---|---|
| Connections bound to projects, added and edited from Glyph | Own step | Change [196](196-project-connections.md) |
| `LISTEN` / `NOTIFY`, `COPY FROM` | Not asked for | Later change if asked |
