# Change 183 Implementation Plan — MySQL and MariaDB (S53b)

The third engine behind the helper: MySQL and MariaDB connections with
TLS, read-only mode, paging, cancel and the MySQL dialect in the lexer.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on change [182](182-database-postgres.md) (connections, TLS,
`glyph-sql`) and [181](181-database-credentials.md).

## Scope recap

In scope:

- **`engine = "mysql"`** for MySQL 8 and MariaDB 10.6 or newer: `host`,
  `port` (3306), `socket`, `user`, `database`, `tls`, `ca`,
  `client-cert`, `client-key`, `read-only`, `keyring`, with 182's
  meanings. The session is `utf8mb4`, named `glyph` in the connection
  attributes. The server version decides MySQL or MariaDB.
- **Session**: one `mysql_async` connection (no pool) on a
  current-thread runtime on the session's thread. `prefer_socket` is
  off, so a loopback host never turns into a socket by itself. No
  `LOCAL INFILE` handler is set, so the server cannot ask for files.
- **Paging**: statements run over the text protocol and rows are read
  from the stream a page per `More`. The server drops a client that
  stops reading (`net_write_timeout`, 60 s by default), so the session
  sets it to 10 minutes; a result not read for 5 minutes is stopped and
  the run closed with the message 182 uses.
  - A statement sent while rows are unread stops the old result first,
    by `KILL QUERY` on a second connection (reading the rest of a large
    result would block), and the old grid says `more rows were not read`.
  - A `KILL QUERY` for a result whose rows are all sent has nothing to
    stop; the session reads its tail before the next statement, so the
    kill cannot hit that one.
- **Cancel**: the same `KILL QUERY`. Where the second connection cannot
  be opened the session is closed, and says so.
- **Transaction state**: the driver keeps the server's status flags to
  itself. On MariaDB the helper reads `@@in_transaction` after each
  statement. MySQL has no such variable: with `autocommit=1` the state is
  idle unless a transaction was started, and with manual commit (186) it
  counts as open from the first statement to the next `COMMIT` or
  `ROLLBACK`. DDL commits implicitly, so the helper sends it only after
  the question 186 asks.
- **Read-only** (`read-only = true`, and every connection until 186):
  `SET SESSION TRANSACTION READ ONLY`, and each statement runs inside
  `START TRANSACTION READ ONLY`. Transaction control, `SET` of the
  transaction mode and a text whose first token is an executable comment
  (`/*! … */`) are refused. The driver always allows several statements
  in one text, so a read-only one is prepared first, which takes one
  only; what the server cannot prepare is refused there. Temporary
  tables stay writable, as the server allows.
- **Columns**: type names and classes from the column type, flags and
  character set (`binary` collation shows bytes), `origin` from the
  original schema, table and column names; `BIT` and geometry as bytes.
- **Lexer**: the MySQL dialect in `glyph-sql`: backquoted names,
  backslash escapes, `"` as string, `#` and `-- ` comments, `/*! … */`
  executable comments, `DELIMITER` as a client command.
- **Authentication**: `caching_sha2_password`, `mysql_native_password`,
  MariaDB `ed25519` (feature `client_ed25519`). A clear-text plugin is
  refused.

Out of scope: tunnels (188), `LOAD DATA LOCAL`, `sha256_password`,
MySQL 5.7, SQL modes that change quoting (`ANSI_QUOTES`,
`NO_BACKSLASH_ESCAPES`): the session sets neither and says so when the
server's default has one.

## Sources of truth

- MySQL 8.4 manual: protocol, `net_write_timeout`, `KILL`, implicit
  commit, lexical structure; MariaDB KB for the differences.
- `mysql_async` 0.37.1 source: `rustls-tls` pulls `webpki-roots`;
  `with_disable_built_in_roots`, `with_root_certs`; status flags are
  `pub(crate)`; capabilities always include `CLIENT_LOCAL_FILES`, and a
  request without a handler fails; over a Unix socket
  `caching_sha2_password` sends the password in clear.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Driver | `mysql_async` 0.37.1, `default-rustls-no-provider` with `ring` and `client_ed25519`, default features off | 078. Streams results with back pressure; same `tokio` and rustls as 182 |
| `webpki-roots` licence | `exceptions` entry for `webpki-roots` (CDLA-Permissive-2.0) in `deny.toml` | The TLS feature cannot be built without it; a permissive data licence with no duties on a program. Not used at run time: built-in roots are disabled and the system's given. License checks are blocking, so approving this plan is what allows the exception. Every other way is worse: the synchronous `mysql` driver needs the same crate, `native-tls` brings OpenSSL (078 refuses it), and a TLS proxy of our own in front of the driver has to rewrite the handshake packets |
| Text protocol | Not prepared statements | The server's text for every type, and the driver's prepared path has no cursor either |
| Server-side cursor | None | The driver does not speak `COM_STMT_FETCH`; a stream with back pressure pages the same from the grid's side |
| Transaction state | Exact on MariaDB; on MySQL conservative, open until a commit or rollback was sent | Shows a transaction that may not exist, never hides one that does. The `information_schema` and `performance_schema` ways need privileges or settings |
| Tests | MariaDB 11.8 from Debian in the dev image in `make ci`; MySQL 8.4 as a compose service under a profile, run by `make test-mysql` | Debian has no MySQL package; MariaDB alone would miss `caching_sha2_password` and MySQL's status behaviour |
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph-db/src/mysql.rs`, `crates/glyph-db/tests/mysql.rs`.

Modified: `Cargo.toml`, `Cargo.lock`, `deny.toml`, `docker/dev/Dockerfile`
(`mariadb-server`), `docker-compose.yml`, `Makefile`,
`crates/glyph-config/src/databases.rs`, `crates/glyph-db/src/` (`main.rs`,
`session.rs`, `tls.rs`), `crates/glyph-sql/src/`, `docs/architecture/`
(`database.md`, `config.md`, `workspace.md`, `testing.md`), `docs/process.md`
(`make test-mysql` in the build section), `docs/roadmap.md`,
`CHANGELOG.md`.

## Phase A — Lexer

1. The MySQL dialect with `DELIMITER` and executable comments.

## Phase B — Session

1. Connect, auth, TLS, sockets, columns and text.
2. Paging, timeouts, `KILL QUERY`, read-only.

## Phase C — Tests and docs

1. MariaDB in the image, the MySQL service, `make test-mysql`.
2. Docs, changelog, version, roadmap, status.

## Tests

- Lexer as 182's, plus procedure bodies under `DELIMITER`, `/*!50003 */`,
  `--` without a space (not a comment), `proptest` as there.
- MariaDB: every column type as `mariadb` prints it, binary and text
  collations, zero dates, `BIT`, JSON, unsigned 64-bit; pages; an unread
  result stopped by the next statement; a result left for longer than a
  5 s `net_write_timeout` set by the test; cancel in `SLEEP`; read-only
  refuses writes, DDL, each way out, two statements in one text and an
  executable comment in front; `LOAD DATA LOCAL` refused; ed25519;
  server killed mid-result.
- MySQL 8.4 (`make test-mysql`): `caching_sha2_password` with and without
  TLS, full and cached authentication, the MariaDB suite's shared part.
- `make ci`; image rebuilt, old ones removed.

## Definition of done

- MySQL and MariaDB connections pass 182's scenarios; `make test-mysql`
  passes.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- `KILL QUERY` arriving after its statement ended: the race has to be
  closed as described, with a test that loops it.
- Two large engines in the dev image grow it by some hundred MB; the
  size goes into Status (the disk is nearly full).
- Servers with `ANSI_QUOTES` as default: the lexer's `"` rule is wrong
  there until the mode is read from the session.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Files modified as listed | Also `glyph-db-protocol` (`Target::Mysql`), `glyph` `database.rs` and its tests, `config_files.rs` (the example of `databases.toml`), `concurrency.md`, `packaging/arch/PKGBUILD` (skips `mysql::`); created `src/mysql/tests.rs`; the harness in `tests/server.rs`, reached from the helper's own tests through one `test_server` module, which `postgres/tests.rs` now uses too | The target crosses the protocol; clippy refuses a file loaded as two modules; the Arch build has no MariaDB |
| Connection attributes name `glyph` | `program_name=glyph` is sent; MySQL keeps it without TLS only | Over TLS the server takes the capabilities of the driver's TLS request, which has no `CLIENT_CONNECT_ATTRS` |
| The tail read before the next statement keeps a late `KILL QUERY` off it | Also `DO 0` before the next statement after any kill, its error ignored | Whether a kill taken while idle stands for the next command differs by server; `DO 0` takes it up either way |
| Transaction state: `@@in_transaction` on MariaDB, a conservative state on MySQL | Read after each statement with the read-only flag (`@@tx_read_only`, `@@transaction_read_only` on MySQL): a flag turned off, or on MariaDB a statement that succeeded outside its transaction, closes the session; MySQL's conservative state waits for 186 | Every statement ends with `COMMIT` or `ROLLBACK` until 186, so only the flag guards anything now |
| Temporary tables stay writable | As the server allows: MariaDB refuses `CREATE TEMPORARY TABLE` in a read-only transaction | Found by the test |
| — | `LOCK` / `UNLOCK` count as transaction control; MariaDB's `SET STATEMENT … FOR` is judged by what it runs | `LOCK TABLES` commits; `FOR COMMIT` would hide one |
| — | The text sent is the one statement `glyph-sql` finds, without a `DELIMITER` line and the delimiter; the whole text when it finds another count | The server knows neither |
| — | `socket` takes the place of `host`, from `/`, without `port`; a `host` from `/` is an error; the password error names `~/.my.cnf` too | A socket's file is not PostgreSQL's directory |
| — | Errors carry the server's error number as their code; a password has to be UTF-8 | MySQL's users look errors up by number; the driver takes a `String` |
| Built-in roots disabled | For `verify`; `require` and `prefer` keep them, never consulted as any certificate is taken | The driver's verifier fails on an empty root store |
| MariaDB in the image | Test servers without Linux AIO, the template made under a lock | Many made at once fail |
| MySQL 8.4 service | `mysql:8.4.11`, data on tmpfs (no volume), a health check; the image is pulled by `make test-mysql` | `--wait` needs the check |

## Status

Planned 2026-11-24, done 2026-11-26, version 0.11.53. `make ci` passes:
3770 tests, 16 skipped (the 12 of `mysql84::` among them).
`make test-mysql` passes its 12 tests in about 75 s, most of it pulling
and starting the server. MariaDB 11.8 grew the dev image from 3.45 to
3.71 GB. The disk was short for `make ci`; the maintainer had
`target/debug` wiped, and the `mysql:8.4.11` image was removed after
the run (`make test-mysql` pulls it again).

The flaky `lsp::tests::messages::a_crash_is_kept_with_what_the_server_wrote_and_its_restart_clears_the_mark`
(see 182) failed once (`Broken pipe` before the exit status) in the
first `make ci` and passed in the second; code this change does not
touch. The property `statements_joined_are_the_same_statements` failed
there on MySQL's `--` (a comment before space or the end), fixed in the
test.

Open: not tried in a window against a server; `make pkg` and `make
release` were not run.

| Deferred | Why | Where it would go |
|---|---|---|
| MySQL 5.7, `sha256_password` | End of life | Later change if asked |
| `ANSI_QUOTES`, `NO_BACKSLASH_ESCAPES` in the lexer | Rare | Later change if asked |
