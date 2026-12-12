# Databases

Change [180](../plans/glyph/180-database-helper.md); the phase's
steps are in the [implementation plan](../implementation-plan.md). The
drivers run in a process of their own, `querion-db`; the statements,
results and prompts are the editor's. So far: SQLite files,
PostgreSQL, MySQL and MariaDB servers, read-write unless a connection
says `read-only` (change [186](../plans/glyph/186-sql-console.md)),
results as grids (change [184](../plans/glyph/184-result-grid.md)),
SQL consoles with manual commit ([below](#consoles)), where
passwords come from (change
[181](../plans/glyph/181-database-credentials.md)), named connections
in `databases.toml` (change
[182](../plans/glyph/182-database-postgres.md)) and MySQL (change
[183](../plans/glyph/183-database-mysql.md)).

## Protocol

`querion-db-protocol` (pure) is what both sides speak over the helper's
stdin and stdout. A frame is a `u32` big-endian length and that many
bytes of JSON; a length over 64 MiB is a protocol error on either side.
`SessionId` and `RunId` are numbered by Querion and never reused, `AskId`
by the helper.

- To the helper: `Hello`, `Open`, `Execute`, `Schema`, `More`, `Cancel`,
  `CloseRun`, `CloseSession`, `SetCommit`, `Answer`, `Kept`,
  `Passwords`, `Forget`, `Store`, `Has`, `Ways`, `Apply`, `Review`.
- From the helper: `Hello`, `Opened`, `Schema`, `Definition`, `Columns`, `Rows`, `Done`,
  `Cancelled`, `RunClosed`, `Notice`, `State`, `Failed`,
  `SessionClosed`, `Lost`, `Connecting`, `Secret`, `Keep`, `Passwords`,
  `Forgotten`, `KeyringFailed`, `Stored`, `Has`, `ContainerPassword`,
  `Applied`, `NotApplied`, `Review`. A run ends with one of `Done`, `Cancelled`, `Failed`,
  `RunClosed`, `Applied` and `NotApplied`; `SessionClosed` ends a session with its runs.
  `Review` is answered on the reader thread without a session
  ([editing rows](#editing-rows)). `Lost`
  keeps the session: its next statement sends `Connecting`, then
  `Opened` or `Lost`.
- **Transactions** (change [186](../plans/glyph/186-sql-console.md)):
  `Open` carries an `Access`, `read_only` and the commit mode, `Manual`
  or `Auto`; `SetCommit` changes the mode, refused with the notice `a
  transaction is open; commit or roll it back first` while one is. A
  read-write session sends `State` (its `Transaction`: `Idle`, `Open`,
  or PostgreSQL's `Failed`, and its mode) when either changed: once a
  statement started, and before the end of its run. A session opens,
  connects anew and is lost idle, without a `State`.
- `Open` names a `Target`: `Sqlite` with a path, or `Postgres` or
  `Mysql` with a `Server` (name, host or socket, port, user, database,
  TLS mode, CA, client certificate, keyring, the ssh `tunnel`, the
  `docker` container with its ways in); a socket is PostgreSQL's
  directory, MySQL's file.
- Both `Hello`s carry the version and never change form, so any two
  versions can tell each other apart.
- **Paging by credit**: one page (200 rows, or the first to reach 1 MiB)
  after `Columns`, then nothing until `More`. The row after a page is
  read ahead, so `more` is exact.
- **Columns** carry a name, the engine's type name, a class and, when
  the column reads one of a table, its origin: schema, table, column,
  whether it is part of the table's key (change
  [184](../plans/glyph/184-result-grid.md)) and that key's column count
  (`key_size`, change [003](../plans/changes/003-grid-editing.md); 0 for
  a table without one, and read as 0 from an older helper). The key is
  the primary key, else the first unique key of `NOT NULL` columns
  without a predicate or expression; SQLite's falls back to `rowid`
  (under `rowid`, `oid` or `_rowid_`, or the `INTEGER PRIMARY KEY` that
  is its alias).
- **Cells** are the engine's own text with a class per column for
  alignment; text is cut at 64 KiB on a char boundary, bytes at 4 KiB,
  with the whole length kept. `fit_row` cuts the longest cells of a row
  over 4 MiB to one length, so a page fits a frame though JSON escapes a
  control char as six.
- **Nothing to log**: `Debug` of a statement, a cell and an error
  prints lengths, code and position only; an unreadable frame says where
  and not what.
- **Answers** are hexadecimal in a frame, as the JSON parser unescapes
  into a buffer nothing wipes. `encode_wiped` sizes a frame before
  writing it and wipes it, `Framer::wiping` wipes what it cut.

## Helper

`crates/querion-db`: the main thread reads stdin, one thread writes
stdout, each session has a thread with a mailbox. The end of stdin ends
the process at once, whatever a session is busy with. A panic in a
session thread closes that session (`SessionClosed`) and leaves the
others; the panic hook prints the place only, and no logger is
installed, as drivers log statements.

`Canceller` is shared by the reader thread and a session: it knows the
run the driver works on, so `Cancel` interrupts exactly that run, marks
a queued one to end before it starts, and never interrupts an idle
connection. Closing a busy session interrupts it too.

A session has one open result. A statement after it closes the one still
being read (`the result was closed by a later statement`): an interrupt
in SQLite stops every open statement of a connection, and a held result
keeps its snapshot.

`engine.rs` holds what the PostgreSQL and MySQL sessions share: the
`ServerSession` trait each implements and one `serve_with` that builds
the session's runtime and wakers, opens it and hands it mail until it
closes. SQLite's session is synchronous and keeps its own loop.

A session's thread gets its answers through its mailbox too. While it
waits for one, mail is held for the engine; closing the session ends the
wait, also one for the keyring.

## Passwords

`crates/querion-db/src/secret.rs`: `open` connects with the passwords it
finds, one source after another; the engine only says accepted, refused
or another error.

1. For a server in a container ([below](#docker-containers)), unless
   `docker-password = false`: none at all, then the container's
   password, asked of Querion (`ContainerPassword`) and read from the
   image's variables there; it is read only once the server wants
   one. A refused one says so in the notice.
2. The engine's password file, read by the helper.
3. The keyring, when the connection turns it on.
4. None at all, when no source had one: the server may not want any.
5. Querion asks, at most three times: `password for <user>@<connection>: `,
   `refused; ` before it after a refusal. `esc` ends the open with
   `cancelled`, the third refusal with the server's error.

A refused password is not tried again in that open, whatever source it
comes from next. What was ignored or refused on the way is one notice
after the open, or the hint of its failure: before the prompt it would
not be seen. A session keeps its password, wiped when it closes.

- **`~/.pgpass`**, or `$PGPASSFILE`: libpq's rules. `localhost` also
  stands for the socket directories `/run/postgresql`,
  `/var/run/postgresql` and `/tmp`, since libpq takes its own default
  one so and builds differ. Group or others having any access: ignored.
  Not read for a loopback host, a socket or no host behind ssh, as its
  `localhost` means this machine's server. For a container the host
  matched is its service's or its own name, never `localhost`.
- **`~/.my.cnf`**: `password` of `[client]` and `[mysql]`, the last one;
  the client's comments, quotes and escapes; `!include` is not followed.
  Others can write it: ignored. Group or others can read it: used, with
  a notice. A line the client refuses: ignored.
- Neither is read unless a regular file of at most 1 MiB.

### Keyring

The Secret Service over D-Bus, on one thread started by the first use,
connected to anew by each call. An item is labelled `Querion:
<connection>`, with the attributes `application=querion`, `engine`,
`host`, `port`, `user` and `ssh` (empty without a tunnel). A server in
a container has an empty `host` and two more, `docker` (`<container>`
or `<project>/<service>`) and `docker-context` (empty for docker's
own); other items have neither, so the items kept before change 195
are found as they were, and two containers are never one item. A locked one
asks through the desktop's own prompt; closing that goes on to the
minibuffer. No service is said once per run of the helper. A typed
password that was accepted is offered (`keep the password of <name> in
the keyring? y/n`); the session works meanwhile. An item of the same
attributes is changed in place.

The connection form (change
[196](../plans/glyph/196-project-connections.md),
[below](#the-connection-form)) uses two more messages. `Store { item,
password }` keeps a password given in the form, answered by `Stored`
with the error, if any. `Has { item }` answers whether an item of the
account is there, `None` when the keyring did not answer; it searches
the attributes and unlocks nothing, so it never asks the desktop, and
never carries the password. `Forget` removes an item, as for
`database_forget_password`.

The Secret Service has no access per program: any program of the same
desktop session may read an unlocked item. With KeePassXC, its Secret
Service integration is turned on in its settings and a group of its
own is exposed to it, which keeps Querion's passwords apart from the
rest; the desktop's own keyring (GNOME Keyring, KWallet) needs nothing.

### What is wiped

Buffers of the protocol, the helper and the prompt that held a password
are `Zeroizing` or wiped as they go. Copies inside the drivers,
`secret-service` and the kernel's pipes are out of reach.

## SQLite

`rusqlite` with the bundled library, busy timeout 5 s, `trusted_schema`
off. A read-only connection opens `SQLITE_OPEN_READ_ONLY`, and what that
does not cover is closed apart: `VACUUM INTO` would create a file from
a read-only connection, so the limit of attached databases is 0, which
refuses it and `ATTACH`. A read-write one opens `SQLITE_OPEN_READ_WRITE`
(never `CREATE`); in manual mode a statement gets `BEGIN` when no
transaction is open and it is not transaction control itself. The
transaction is SQLite's autocommit flag. Extensions: `rusqlite`'s `load_extension` is not compiled
in and the SQL function is off (the library itself is built with the
code). Temporary tables work.

- The path is made absolute, so `file:…` and `:memory:` are file names;
  what is not a regular file is refused before SQLite opens it, as it
  would wait for a pipe's writer.
- One statement per run; parameters and NUL chars are refused.
- A column without a declared type takes its first row's class. Floats
  get SQLite's own text from a cast in a database in memory. Text that
  is not UTF-8 reads as U+FFFD.
- A result waiting for `More` is closed after 5 minutes: it holds a read
  snapshot, which stops a WAL file from shrinking.

## Connections

`databases.toml` in the config dir ([config.md](config.md#databasestoml))
holds named connections, `querion-config`'s `Databases`. It is apart from
`config.toml`, which people publish with their dotfiles: hosts and user
names are one person's. It reloads with the other files; a bad file
keeps the connections in use. Sessions open keep the connection they
were opened with. Querion turns a connection into the helper's `Target`
(`crates/querion/src/database.rs`), `~/` paths under `$HOME`.

### Every connection everywhere

Change [005](../plans/changes/005-no-projects.md) supersedes the
project binding of Glyph's change
[196](../plans/glyph/196-project-connections.md). Every connection of
`databases.toml` is listed everywhere, in file order: the connections
pickers (`database_connect`, `database_console`, `database_attach`,
`database_edit`, `database_remove`) and the schema tree. A `projects`
key left in the file is read and ignored, with one start-up warning
naming its first line; a connection Querion rewrites loses it. Nothing
connects at start.

### Changing `databases.toml`

`Databases::edit` (`querion-config/src/databases/edit.rs`, pure) adds,
changes, renames and removes over the file's text with
`toml_edit`: comments, order and formatting of the rest stay, keys at
their default are not written, a new connection is a table at the end,
a removed one takes the comment lines right above it along, a rename
keeps its place. The text written is parsed back and must hold exactly
the wanted connections, else `cannot change <name> in databases.toml
as it is written; the file is unchanged`.

The worker (`crates/querion/src/database/edit.rs`) reads the file with
its stamp and saves as a document is saved (temp file, rename, links
kept). Changed in between: read and edited once more; a second change
is an error. A new file is made `0600`. A file with errors is never
touched (`databases.toml has errors; fix them first`), nor one with
unsaved changes in this Querion (`databases.toml has unsaved changes`).
The worker reads the file again as a reload does and the editor takes
it with the edit's message; other Querions reload through their watcher.

### The connection form

`database_add`, `database_edit`, `A-n` / `A-e` in a connections
picker: one more picker kind (`ConnectionForm`), one row per field of
the engine with its value, a default dim, a bad value's message in the
row (`Form::check`, the rules of `databases.toml`). Its state is the
window's (`Window::form`) while one of its prompts is up, as a prompt
closes the picker; accepting and `esc` both bring it back at the same
field.

- `ret` asks for a value in the minibuffer, or steps a choice (engine,
  tls, password, docker-password, read-only, commit).
- **Color row** (change
  [011](../plans/changes/011-connection-colors.md)): `color` after
  `commit`, for every engine; `ret` asks for it, empty is `none`
  (dim). A color shows its value after a swatch, `█`, drawn in the
  color (`CellStyle::Swatch`); a bad value shows the `databases.toml`
  message in the row and refuses saving.
- **Container rows**: `docker` and `compose` (empty is `none`) after
  the port; with one of them `host` shows `the container`, the port
  `5432 in the container`, and `docker-context` (`docker's own`) and
  `docker-password` (`read from the container's variables` / `not
  read`) follow. A `.env` import whose host is the compose service
  of exactly one running container takes `compose` in its place
  (`<host> is a compose service: compose = <project>/<service>; empty
  it to keep the host`); two or more such containers leave the host. Switching the engine keeps the
  values the new one has.
- A new connection is named `db`, `db-2`, … when taken.
- `A-s` saves (refused while a value is bad); `esc` on a changed form
  asks `discard changes? y/n`.
- **Password row**: `ask` or `keep in the keyring` (`keyring`), with
  `; given` when the form holds a password, else for a connection in
  the keyring `; one is kept` / `; none is kept` as `Has` answered.
  `A-k` asks for one in a secret prompt. A password typed, taken from
  a URL or `.env`, or accepted by a test is kept in the form as an
  `Answer` (wiped, `Debug` hidden) and sent to the helper once, by
  `Store` on save: on `ask`, saving asks `keep the password of <name>
  in the keyring? y/n` (`y` keeps it, `n` saves without it, another
  key goes back). The file is written once the keyring answered; when
  it did not keep it, the connection is saved with `keyring` as before
  and the message says `<name> saved; the keyring is not available,
  its password will be asked`. The password never reaches
  `databases.toml`, history, registers, the session file, recovery or
  the log.
- **Test** (`A-t`): a session of the form's values, read-only, opened
  and closed once it says `connected: <server>` or `cannot connect:
  <error>`. The form's password answers the helper's first question;
  one typed in it, the form put aside meanwhile, stays in the form once
  accepted. The helper's offer to keep it is declined: saving decides.
- **URL** (`A-u`, `querion-config/src/databases/url.rs`): asked in a
  secret prompt, so it is not drawn or kept. `postgres`, `postgresql`,
  `mysql`, `mariadb`, `mysql2` and `sqlite`; the user information ends
  at the last `@`, so a password keeps unescaped `#`, `/` and `@`;
  percent-decoding, IPv6 hosts, the first of several hosts (said),
  `sslmode` / `ssl-mode` as `tls` (`verify-ca` taken as `verify`, said),
  libpq's `host`, `port`, `user`, `password` and `dbname` parameters,
  a socket path as PostgreSQL's host or MySQL's `socket`. Other
  parameters are named as not taken. Errors never quote the URL.
- **`.env`** (`A-v`, `querion-config/src/databases/dotenv.rs`): a
  prompt `.env file: ` with `.env` typed; `ret` reads it from the
  working directory, a relative path from there, `~/` from home, with
  `tab` completing as `database_open` does; `esc` goes back to the
  form. A regular file of at most
  256 KiB (`crates/querion/src/database/env.rs`). `DATABASE_URL`, else
  Laravel's `DB_URL`, else `DB_CONNECTION` with `DB_HOST`, `DB_PORT`,
  `DB_SOCKET`, `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD`; read as
  `vlucas/phpdotenv` does (quotes, escapes, `export`, comments,
  `${NAME}` of names before it in the same file); the process
  environment and commands never are, `$(…)` stays text. It only fills
  the form: nothing connects until `A-t` or a later connect, with the
  host in view. A SQLite file not absolute is taken in the `.env`
  file's directory, Laravel's `database/database.sqlite` when `DB_DATABASE` is
  empty. A filled server takes the URL's or file's whole place and
  account, a socket dropping the TLS settings; `ssh` is kept.
- **Find** (`A-f`, `crates/querion-editor/src/database/discover.rs`):
  the database servers on the form's ssh host, or on this machine
  without `ssh`. Two lookups at once: the listening sockets read from
  `/proc/net/tcp`, `tcp6` and `unix` (one `sh -c` over the master,
  `ssh -F none -S <ctl> -T -o BatchMode=yes`, or the files read
  directly here; 15 s, 4 MiB; `crates/querion/src/database/discover.rs`,
  parsed in `querion-config/src/discover.rs`), and the containers
  holding a database as `database_docker` lists them, on the ssh host.
  Known names only: PostgreSQL's `.s.PGSQL.<port>` sockets and TCP
  5432–5439, MySQL's `mysqld.sock`, `mysql.sock` and `mariadb.sock`
  and TCP 3306–3307. A loopback or wildcard listener is `127.0.0.1` (or
  `::1`, dropped when `127.0.0.1` has the port), another its address.
  The picker `Servers on <host>` lists engine, where (`socket <path>`,
  `<host>:<port>`, `container <name>`) and a container's image; `ret`
  fills the form's engine and place (host or socket, port, or `docker`
  / `compose` with the context), a socket dropping the TLS settings;
  name, account and `ssh` stay; nothing connects. `esc` goes back to
  the form. Nothing found: `no database servers found on <host>`; a
  lookup that failed is said beside what the other found (`<host> has
  no /proc/net; only containers are listed`, `containers not listed:
  …`). An answer that comes when the form no longer shows is dropped.
- **ssh** row: `tab` completes the host from the ssh config
  ([remote.md](remote.md#host-completion)); empty is `none, this
  machine`, and `host` then defaults to `127.0.0.1` of the ssh host.
- **Identity**: the keyring attributes. A password is never moved when
  an edit changes them: the next connect asks. Saving such an edit asks
  `forget the old password of <name>? y/n` when no other connection has
  the old identity and the keyring did not say it has none. Open
  sessions keep their server until closed; the status line marks them
  `<name> (changed)`.

`database_remove` asks `remove <name>? y/n`. Removing closes its
sessions and, for a connection with
`keyring = true`, deletes its item unless another connection has the
same identity. Its console file is kept.

## PostgreSQL

`crates/querion-db/src/postgres.rs`: `tokio-postgres` on a current-thread
`tokio` runtime on the session's own thread, the only place `tokio`
runs ([concurrency.md](concurrency.md)). `application_name=querion`, TCP
keepalive (30 s, then 3 probes 10 s apart, user timeout 60 s), connect
timeout 15 s, `default_transaction_read_only=on`. Notices go on as
`Notice`, 100 per statement. A pooler must be in session mode:
transaction mode (PgBouncer's default) breaks prepared statements and
session settings.

- **Rows as the server's text.** Every statement is prepared first,
  which gives the columns, their types (`format_type`), the table and
  column they come from, and errors with their position; it also makes
  the server refuse a second statement in the text. A query (`SELECT`,
  `VALUES`, `TABLE`, `WITH` without a data-modifying part, by
  `querion-sql`) runs as `DECLARE "querion cursor" NO SCROLL CURSOR` and
  `FETCH 201`, then `FETCH 200`, over the simple protocol; anything else
  runs over the simple protocol directly and its rows are read as a
  stream. The driver's portals give binary values only, which would need
  a decoder per type. A volatile function in a query runs only for the
  rows fetched, as in every paging client.
- **Read-write** (change [186](../plans/glyph/186-sql-console.md)):
  `default_transaction_read_only` is left alone and transaction control
  is sent. A statement runs in the transaction that is open; with none,
  manual mode sends `BEGIN` first, unless it is transaction control
  itself, and auto mode does so only for a query's cursor, committed
  when the run ends unless it failed or was cancelled. A transaction
  begun for a statement that fails or is cancelled is rolled back, as
  nothing else is in it, so a typo leaves no failed transaction; one
  the user had fails as the server says, `transaction failed` until a
  rollback. A result closed early is read to its end rather than
  cancelled, which would fail the transaction, and a cursor in a
  transaction that goes on is closed (`CLOSE`). `cannot run inside a
  transaction block` (`25001`) in a transaction begun for it gets the
  hint `use database_commit_mode to run it outside a transaction`.
- **A transaction per statement**, read-only: `BEGIN READ ONLY`, then `SELECT 1`,
  which takes the snapshot, after which the server refuses to make the
  transaction read-write by `SET` or `set_config` alike. It ends when
  the rows are read (`COMMIT`, so what the statement `SET` stays), when
  the run fails, is closed or another statement starts (`ROLLBACK`), or
  when no page was asked for 5 minutes (`the result was closed after 5
  minutes`): no connection sits idle in a transaction.
- **Refused before they are sent**, by their leading keyword:
  transaction control (`transaction control is not available on a
  read-only connection`), `COPY` (`COPY FROM STDIN` would hang the
  driver, a server-side `COPY TO` writes files), `DEALLOCATE ALL` and
  `DISCARD ALL` (they drop the driver's own statements), NUL chars and
  parameters.
- **Transaction state** is read off the wire: the driver keeps
  `ReadyForQuery` to itself, so its stream is wrapped
  (`postgres/stream.rs`) and the status byte read from a copy of every
  backend message, after TLS. A run must end inside its transaction,
  else the session closes (`the statement left its read-only
  transaction; the connection was closed`). A framing it cannot follow
  reads as unknown, and the session closes the same way.
- **Cancel** sends the cancel token over a connection of its own, with
  TLS when the session has it, and waits for the server to close it, so
  no later statement is hit.
- **Lost**: when the server goes, the session says `Lost` and its run
  fails. Its next statement connects once (`Connecting`), with the
  password it had, never in a loop, and never runs a statement again.
- Read-only guards against mistakes. A read-only transaction may still
  call `pg_terminate_backend`; the server's grants are the real limit.

## MySQL and MariaDB

`crates/querion-db/src/mysql.rs`: `mysql_async`, one connection and no
pool, on a current-thread `tokio` runtime on the session's thread. The
server's version tells MySQL (8 and newer) from MariaDB (10.6 and
newer); the session is `utf8mb4` and names itself `program_name=querion`
in the connection attributes, which MySQL keeps only without TLS, as
the driver's TLS request has no attributes. `prefer_socket` is off, so
a loopback host never turns into a socket by itself; no `LOCAL INFILE`
handler is set, so the server cannot have a file of this machine sent,
and a connection asked for one is dropped. A clear-text password plugin
is refused; `caching_sha2_password`, `mysql_native_password` and
MariaDB's `ed25519` log in. A password has to be UTF-8, as the driver
takes a `String`. Connect timeout 15 s, TCP keepalive 30 s.

- **Text protocol, paged by the connection.** A statement runs over the
  text protocol, and its rows are read off the connection a page per
  `More`: the server waits while they are not read. It drops a client
  that stops reading for `net_write_timeout`, so the session sets it to
  10 minutes; a result not read on for 5 minutes is stopped (`the result
  was closed after 5 minutes`). Of a statement with several results, a
  procedure's call, the first is shown and the rest read.
- **Stopping** a result still being sent, by a later statement, its
  close or the idle, and **cancel**: `KILL QUERY` on a second
  connection, opened for it, then the rest is read; reading a large
  result to its end would block. A kill the server takes after its
  statement ended may stand for the next one, so the session first
  sends `DO 0` after any kill. Where the second connection cannot be
  opened, the session closes and says so. A `SLEEP` told to stop ends as
  if it was not, and counts as cancelled.
- **Read-write** (change [186](../plans/glyph/186-sql-console.md)):
  manual mode sets `autocommit = 0` at each connect, auto mode leaves it
  on; no statement is wrapped. `SET autocommit` and `completion_type`
  are refused (`not available: database_commit_mode sets how
  transactions end`); the rest of what read-only refuses is sent. A
  statement the server cannot prepare (`1295`, a routine being created)
  runs as it is. The transaction is MariaDB's `@@in_transaction`;
  MySQL has no variable for it, so it is guessed on the safe side: in
  manual mode every statement opens one but a commit, a rollback and
  those that commit implicitly, and a deadlock (`1213`) ends it.
- **Read-only**: `SET SESSION TRANSACTION READ ONLY`, and each statement
  in `START TRANSACTION READ ONLY`, which the server keeps for DDL as
  well (`1792`). Refused before they are sent: transaction control and
  `LOCK` / `UNLOCK` (`transaction control is not available on a
  read-only connection`), `SET` of the transaction mode (`autocommit`,
  `transaction_read_only`, `tx_read_only`, `completion_type`, `SET
  TRANSACTION`, MariaDB's `SET STATEMENT … FOR` by what it runs), and a
  text that starts with an executable comment (`/*! … */`), which the
  server may read as anything. The driver always allows several
  statements in one text, so each one is prepared first, which takes
  one only and refuses parameters; what the server cannot prepare (`LOAD
  DATA`, `USE`) is refused there. Temporary tables are as the server
  allows: MariaDB refuses them in a read-only transaction.
- **After each statement** the session reads `@@in_transaction` and
  `@@tx_read_only` (MariaDB) or `@@transaction_read_only` (MySQL, which
  has no variable for the first; the driver keeps the server's status
  flags to itself): a read-only flag turned off, or on MariaDB a
  statement that succeeded outside its transaction, closes the session
  (`the statement left its read-only transaction; the connection was
  closed`). Then `COMMIT`, or `ROLLBACK` after a failure.
- **Columns**: type names and classes from the column type, its flags
  (`unsigned`, enum, set) and character set: the `binary` character set
  makes `BINARY`, `VARBINARY` and blobs bytes, as are `BIT` and
  geometry; MariaDB's JSON is `text`. The origin is the original
  schema, table and column, its key read from
  `information_schema.STATISTICS`. Errors carry the server's number as
  their code.
- **Found rows**: every session sets `CLIENT_FOUND_ROWS`, so the count
  of an `UPDATE` is the rows it matched, also those set to what they
  held (change [003](../plans/changes/003-grid-editing.md)).
- `sql_mode` with `ANSI_QUOTES` or `NO_BACKSLASH_ESCAPES` gives the
  notice `sql_mode has …: statements are split as without it`; the
  session sets neither.
- **Lost** as for PostgreSQL.

### TLS

`crates/querion-db/src/tls.rs`: `rustls` with `ring`. A socket has no TLS.
MySQL's driver builds its own `rustls` config from the roots and the
client's PEM files `tls.rs` reads and checks; its built-in roots
(`webpki-roots`) are turned off for `verify`, and `require` and
`prefer` take any certificate.

| `tls` | Does |
|---|---|
| `verify` | The chain and the host name against `ca`, else the system's roots (`rustls-native-certs`); the default, but for loopback hosts |
| `require` | Encrypted, not checked; says `the server's certificate is not checked` on each connect |
| `prefer` | Encrypted when the server can, else plain; the default for loopback hosts |
| `off` | Plain |

A client certificate and key are PEM files; the key, as libpq wants,
has no access for group or others, unless root owns it.

## SSH tunnels

Change [188](../plans/glyph/188-database-ssh-tunnel.md). A server
connection with `ssh` ([config.md](config.md#databasestoml)) is reached
through the system's OpenSSH; `host` and `port` are seen from the ssh
host, `127.0.0.1` when `host` is not given. A socket is a path on the
ssh host (change [004](../plans/changes/004-remote-servers.md)):
PostgreSQL's directory as `host` with `port`, forwarded to
`<dir>/.s.PGSQL.<port>` as libpq builds it, or MySQL's `socket` file.
Querion runs ssh (`crates/querion/src/database/tunnel.rs`), the helper
is given the forward's socket in `Server::tunnel`.

- **Master**: one per ssh target, private: `ssh -M -S <ctl> -N -T -a
  -x` with `ControlPersist=no`, `ClearAllForwardings=yes`,
  `RemoteCommand=none`, `PermitLocalCommand=no`,
  `ForkAfterAuthentication=no`, `ConnectTimeout=15` and keep-alives
  every 15 s, in a process group of its own, stdin closed. The user's
  `ssh_config` is read (aliases, `ProxyJump`, keys), but its
  `LocalForward` lines are not opened, its `RemoteCommand` is not run
  and its `ControlMaster` takes nothing. It is ready once `<ctl>` exists
  and `ssh -F none -S <ctl> -O check` says so; ending before that is
  `cannot connect to <ssh host>: <ssh's last line>`.
- **Forward**: `ssh -F none -S <ctl> -O forward -L
  <socket>:<host>:<port>`, or `-L <socket>:<path>` to a socket (OpenSSH
  6.7; `AllowStreamLocalForwarding` on the server), mode `0600`
  (`StreamLocalBindMask=0177`), one per server or socket path on the
  master. A port that refuses shows as the session's error, `cannot
  connect to <host>, port <port> through <ssh>: …`, as the forward
  itself stands. A socket that does not take the connection fails the
  open with ssh's reason from the master's stderr (`channel N: open
  failed: …`, read since the session opened): `cannot connect to <path>
  through <ssh>: …`. sshd gives one reason, `open failed`, whether the
  socket is missing, not open to the ssh user, or socket forwarding is
  off, so that message names all three. A socket path with `:` is
  refused, as `-L` cannot hold it.
- **Files**: `db-<pid>-<n>.ctl` and `.sock` in the askpass sockets' dir
  (`$XDG_RUNTIME_DIR/querion`, `0700`), removed when the master ends; a
  path longer than a socket takes (107 bytes, the control socket's 17
  more while ssh makes it) is refused. Files of Querions that ended are
  removed at the first tunnel.
- **Sharing**: every session of a forward uses it, consoles, schema tree
  and cancel alike, so one passphrase serves them; `ssh -O exit` closes
  the master 30 s after its last session. Quitting Querion kills it.
- **Questions**: ssh asks through Querion's askpass (076), a socket per
  attempt, in the shared queue of the minibuffer (`DatabaseSshAnswer`);
  answers are not kept, and are dropped with the attempt.
- **Loss**: when the master ends, its sessions are told
  (`ToHelper::Lose`) and say `Lost` with `the ssh connection to <host>
  ended: <ssh's last line>`. A statement of a session whose forward is
  down is held while the tunnel opens again, then sent, and the helper
  connects anew; a tunnel that cannot open fails that statement alone.
- **TLS** as for a direct connection, its name checked against `host`,
  not the socket: `prefer` by default for a loopback `host`, `verify`
  for another. PostgreSQL's driver runs over the socket. MySQL's driver
  has no TLS over a Unix socket (`mysql_async` 0.37 skips it and sends
  `caching_sha2_password` in clear there), so the helper opens a port of
  `127.0.0.1` per connection (`crates/querion-db/src/bridge.rs`) that
  pipes to the socket and takes only connections of its own process
  (the peer's socket, found in `/proc/net/tcp`, open in
  `/proc/self/fd`); the driver connects there with
  `tls_hostname_override` set to `host`. `KILL QUERY` goes the same way.
- **Sockets** have no TLS, as without ssh; the ssh connection encrypts
  them. The MySQL driver connects to the forward's socket directly, no
  bridge. The server sees the ssh login's OS user as the socket's peer,
  so peer and `auth_socket` logins work for that user without a
  password. `~/.pgpass` is not read for them.

## Docker containers

Change [195](../plans/glyph/195-database-docker.md). A server
connection with `docker` or `compose` ([config.md](config.md#databasestoml))
is in a container: Querion looks it up with the `docker` command at every
connect (`crates/querion/src/database/docker.rs`), as names outlive ids,
addresses and published ports, and hands the helper the ways in, which
it tries in order (`crates/querion-db/src/ways.rs`). Output is parsed in
`querion-config/src/docker.rs` (pure).

- **Lookup**: `docker context inspect` (the pinned `docker-context`, else
  docker's current one, which has to exist), for `compose` `docker ps -a
  --filter label=…` with the project and service labels (one-off
  containers skipped, a running one preferred; none is `no container
  <p>/<s>`, several `<n> containers of <p>/<s>; set docker`), then
  `docker inspect --type container` with a template that prints no
  variable. A stopped, paused or restarting container says so. Every
  call has 15 s and runs in a process group of its own; only docker's
  last stderr line is shown, all of them logged at debug.
- **Here**: the ways other than the relay need the daemon on this
  machine: a `unix://` context, and the container's id in
  `/proc/<pid>/cgroup` of its process (on the ssh host over ssh).
  Rootless docker (`docker info`) has no reachable container addresses.
- **Ways in**, in order: the host network's loopback, the container's
  addresses on its bridge networks when the bridge's interface exists
  here (IPv4 first), its published ports (`0.0.0.0` taken as
  `127.0.0.1`), then the relay. Each but the last has 2 s, and one that
  closes or stays silent before the server's first byte gives way to the
  next: MySQL's server speaks first and is peeked at; PostgreSQL's
  startup carries no password. An error after that, or a refused
  password, ends the search. The way taken is logged (`connected by
  <way>`).
- **Relay** (`relay.rs`, `relay.sh`): a socket of Querion's (`0600`, in the
  tunnels' dir) whose every connection runs `docker exec -i <id> sh -c
  <script> querion-relay <port>`, joining stdin and stdout to the port on
  the container's loopback through `bash`'s `/dev/tcp` with `cat`, else
  `socat`, else `nc` (`-N` when it has it, as OpenBSD's keeps the
  connection after stdin ends). Copies go through 16 KiB buffers on
  threads (not `io::copy`, whose `splice` from the pipe left the data
  unsent), so a reader that stops stops the server. An image without
  `sh` or any tool says `no bash, nc or socat in <container>; publish
  its port`. Logins over the container's loopback are trusted by the
  official PostgreSQL image (`trust` for local connections), so the
  relay may need no password where an address does.
- **Sessions**: a session's messages are held while its container is
  looked up; `Open` then carries the ways, a later lookup sends `Ways`.
  A lost session is looked up again before its next statement, so a
  recreated container is found. Cancel and `KILL QUERY` go the
  session's own way in. A session that fails while the health check says
  `starting` adds `the container is still starting`.
- **Password**: `ContainerPassword` asks Querion, which reads the one
  variable the image's rules give for the user (`POSTGRES_PASSWORD` for
  `POSTGRES_USER`, default `postgres`; `MYSQL_PASSWORD` /
  `MARIADB_PASSWORD` for their user; the `ROOT` ones for `root`; each
  also as `_FILE`, read with `docker exec … cat`, absolute, at most
  4 KiB, one final line break dropped). The listing template prints
  names only, the value template one variable; values are `Zeroizing`,
  not logged and sent as an `Answer`.
- **TLS**: defaults to `prefer`, as the traffic stays between docker's
  own ends, the name checked against the service or container name; a
  `tcp://` context without TLS counts as a network and defaults to
  `verify`.
  MySQL without TLS over a plain `tcp://` context is not refused: its
  driver sits on TCP behind the bridge as for ssh, so
  `caching_sha2_password` goes RSA-encrypted.
- **ssh**: with `ssh`, docker runs on the ssh host through the master
  of [SSH tunnels](#ssh-tunnels) (`ssh -F none -S <ctl> -T -o
  BatchMode=yes -- <host> '<quoted line>'`), which a session or a
  listing holds open; the ways other than the relay become forwards of
  that master, the relay's `docker exec` runs there too.

## SQL text

`querion-sql` (pure) cuts SQL into tokens and statements by the rules of
`psql`'s `psqlscan.l`, of SQLite and of the `mysql` client: strings with
their escapes (`E''`, `U&''`, MySQL's backslashes and `"` strings),
quoted names (MySQL's backquotes), nested comments, dollar quotes with
tags, parameters, SQLite's trigger bodies, MySQL's `#` and `-- `
comments (`--` and no space is two minus signs), `/*! … */` executable
comments, whose inside is SQL, `@` and `@@` variables, and `DELIMITER`,
a client command token that sets what ends the next statements and is
in none of them. Text that is not closed runs to the end, never an
error, as a console holds half-typed text. `action` names what a
PostgreSQL statement does by its leading keywords: a query, transaction
control, `COPY`, a deallocation, or other; `mysql_action` what a MySQL
one does: transaction control, a `SET` of the transaction mode, an
executable comment first, or other. `sqlparser` is only in its tests,
as an oracle on valid SQL. MySQL's `ANSI_QUOTES` and
`NO_BACKSLASH_ESCAPES` are not read.

## In Querion

`crates/querion/src/database.rs`, with `App`'s side in
`crates/querion/src/app/databases.rs`. The helper is `querion-db` beside the
running executable, never looked for on `PATH`, so an older install or
another program of that name is not started. The first `DatabaseOpen`,
`DatabaseConnect` or keyring request starts it as one async task on the workers; before that there is no
process and no thread. It has its own process group in `Groups`, its
stderr goes to the log at `debug`.

`App` routes each request of the editor by name, with no catch-all arm
(change [235](../plans/glyph/235-database-connect-routed.md)): a
new `Request` variant without a destination does not compile, so a
database request cannot fall silently to another handler, as
`DatabaseConnect` did in Glyph from change 182 to 196.

| What happens | What Querion says |
|---|---|
| Not there | `querion-db is not installed beside querion` |
| Other version | `querion-db is version <a>, querion is <b>; reinstall querion` |
| Lost (ended, nonsense, no hello in 10 s) | `the database helper stopped; connections closed`, its last stderr line in the log at `warn` |
| Lost three times in 60 s | Not started again until `database_restart` |

A loss ends every session and run; documents stay. The next open starts
the helper again. Results carry the start's generation; those of a
replaced helper are dropped. Quitting closes its stdin, waits 500 ms and
kills the group.

## Commands

`crates/querion-editor/src/database/mod.rs`, keys in
[keymap.md](../keymap.md) (`space q`).

| Command | Does |
|---|---|
| `database_open` | Prompt for a file, opened read-write in manual mode; `tab` / `S-tab` complete it a directory at a time, listed off the UI thread; `up` / `down` go through the files opened before |
| `database_connect` | Pick a connection of `databases.toml` (name, engine, server, state); one open becomes the one statements run in |
| `database_add` | The form of a new connection |
| `database_docker` | Pick a running container that holds a database (by image, else by a container port 5432 or 3306): engine, project and service, image, health, the context when the daemon is not here; in docker's order. `ret` connects through a connection of `databases.toml` on the container, else with the user and database of the image's variables, asking for the user when there is none |
| `database_docker_save` | The connection made by `database_docker` (the focused console's, else the newest) in the form, `compose` when the container has the labels |
| `database_edit` | Pick a connection to change in the form |
| `database_remove` | Pick a connection to remove from `databases.toml` |
| `database_config` | Open `databases.toml`, made (mode 600) with a commented example when missing |
| `database_statement` | Prompt for a statement in the focused console's session, else the database opened last, after the [questions](#consoles); its history is in memory only, as statements may hold values |
| `database_more` | The focused result's next page, with a count that many, else the newest result's |
| `database_cancel` | The focused console's run, its statements left dropped, or the focused result's, else the newest busy one |
| `database_disconnect` | Close the focused console's or result's database, else the one opened last; an open transaction asks first |
| `database_restart` | Stop the helper; the next open starts it |
| `database_forget_password` | Pick one of the keyring's items that Querion stored and delete it after a `y` |
| `database_tree` | Show the Database panel ([below](#schema-tree)) |
| `database_export` | Write the focused grid's statement, or the table selected in the Database panel, to a file ([below](#export)) |

With the Database panel focused, `database_add`, `database_edit` and
`database_remove` act on the selected row's connection without a
picker.

A session is connecting, open or disconnected; a closed one is gone.
The status line of a result or a bound document shows its session:
`<name> RO` for a read-only one, `<name>`, `<name>: auto` in auto mode,
`<name>: transaction open`, `connecting to <name>…`, or in
`diagnostic-error` `<name>: transaction failed` and `<name>
disconnected`; `<name> (changed)` in place of the name once its
connection changed in `databases.toml`; the name is `<name> (docker)`
for a server in a container, in the connection picker too. A lost session with a transaction open says `<name> was
lost; its transaction was rolled back`.

Questions of the helper are queued with ssh's
([remote.md](remote.md#askpass)): one at a time, when nothing else
is open, dropped with their session.

A result is a generated document `result: <name>` shown as a grid
(change [184](../plans/glyph/184-result-grid.md), below). It is shown
where it was asked for, unless another document is shown there since or
text is being typed: then it is a tab. Closing it closes its run.

## Result grid

`crates/querion-editor/src/database/grid.rs` (`Grid`, the commands),
drawn by `crates/querion-ui/src/grid.rs`. The grid is a read-only text document, not a view of its own:
motions, `/` search, the mouse, scrolling, splits and tabs work on its
text unchanged. The editor keeps a `Grid` per result document
(`DatabaseState::grids`): the columns, every cell read, each column's
width and where each row's cells lie.

- **Text.** One line per row, no final line break, cells padded to
  their column's width in display cells and joined by ` │ `; numbers
  align right. `NULL` shows as `NULL`, line breaks, tabs and other
  control chars as `⏎`, `→` and `·`, bytes as `0x…` (16 at most, then
  `… (<n> bytes)`), a text the helper cut ends in `…`, and a cell
  longer than its column is cut with `…`. A row whose every cell shows
  as many chars as cells shares one set of offsets; any other (wide or
  combining chars) keeps its own, in chars.
- **Widths.** The widest of the column name (2 cells more on a key
  column) and the first page's cells, 3 to 40 cells. Later pages keep
  them: text moving under the cursor while pages come would be worse
  than a cut cell. `database_column_fit` fits the cursor's column to
  every read value (200 cells at most), `database_column_widen` and
  `_narrow` change it by 4 cells times the count; the text is laid out
  again and every cursor stays on its cell.
- **Pages.** `take_requests` asks `More` once a view on the grid has
  its cursor or its bottom within 200 rows of the end. Going to the last row (`goto_last_line`, `goto_line`) reads on
  to the end, the cursors on the last row following it, until `esc`
  (`stopped reading`), the end or the cap. The status line shows the
  rows read: `1 200+ rows` while there are more, `1 200 rows; more rows
  were not read` once the run ended early.
- **Tint.** A grid keeps the connection of the session its rows came
  from (`Grid::connection`, taken from the run when the run starts),
  so a console's run, `database_tree_rows` and an attached document's
  run each name theirs. `Editor::grid_tint` looks its `color` up on
  each draw, so a reload or a form edit of `databases.toml` recolors
  open grids, and a grid of a connection removed since, or of a SQLite
  file opened by path, has none. The UI lays the tint over the text
  area and the column names, under pending changes, search hits and
  selections (change [011](../plans/changes/011-connection-colors.md)).
- **Cap.** 200 000 rows or 256 MiB of cells (a cell weighs its bytes
  and 32): the rows past it are dropped, the run closed (`CloseRun`)
  and `stopped at <n> rows; export reads them all` said.
- **Keys.** Each origin carries `key` and `key_size`
  ([protocol](#protocol)): SQLite's `pragma_table_info` and
  `pragma_index_list`, PostgreSQL's `pg_index` in the query naming the
  columns, MySQL's `information_schema.STATISTICS` for the tables of a
  result (16 at most).
- **Commands** (keys in [keymap.md](../keymap.md), `[database-grid]`):

| Command | Does |
|---|---|
| `database_cell_next` / `_prev` | Select the next or previous cell, on across rows, with a count |
| `database_cell_down` / `_up` | Select the cell below or above, with a count |
| `database_row_select` | One selection per row the selections are on |
| `database_column_select` | The cursor's column in every read row, 10 000 at most around the cursor (`selected rows 1 to 10 000 of 50 000`) |
| `database_copy_tsv` / `_csv` | Copy the cells the selections touch; `_with_header` puts the column names first |
| `database_show_cell` | The whole value in the hover popup: an object or array of JSON indented, bytes as hex, `first 64 KiB of 3 MiB` over a value the helper cut |
| `database_column_fit` / `_widen` / `_narrow` | The cursor's column's width |

A selection touches the cells from its first char's to its last
char's, as a block; several selections copy as one block over the rows
and columns they touch, a cell none touches left empty. Values copy
whole as held, not as shown; `NULL` copies empty. TSV quotes a value
with a tab, line break or `"`; CSV is RFC 4180 (CRLF between rows, a
value with a comma, line break or `"` quoted, `"` doubled). A value the
helper cut is refused: `<column> is longer than 64 KiB; export it`
(4 KiB for bytes).

## Editing rows

Change [003](../plans/changes/003-grid-editing.md):
`crates/querion-editor/src/database/edit.rs` (commands, review,
submit), the pending changes in `Grid`, and the statements built and run
by `crates/querion-db/src/apply.rs` with each engine's session.

- **Which grids.** Every column from one table (its `origin`), the
  whole key among them, the connection not `read_only` in
  `databases.toml` (a grid the tree opened reads in a read-only session
  of its own, yet can be edited). The first edit otherwise says why:
  `<column> is computed`, `columns of two tables`, `the result has no
  key of <table>`, `<name> is read-only`. A column shown twice changes
  in both. Cut and binary cells, and rows whose key is one, cannot be
  edited; SQLite cannot set a value to its default in an update.
- **Pending.** Each row keeps the row as read, the columns set to their
  default (shown `DEFAULT`, dim as `NULL`) and whether it is deleted;
  an added row has nothing read. A cell set back to its read value is
  no change. Nothing is sent before a submit. Changed cells, added rows
  and deleted rows are drawn by the UI ([ui.md](ui.md#result-grid)); the
  tab shows `●`. Pages still come in under added rows. A change lays
  out the lines of the rows it changed alone, in a clone of the rope,
  neighbours as one edit, rows added and gone as line edits; a column's
  width, or a change of more than a quarter of the rows, lays the whole
  text out again, line by line into a rope builder, which costs less
  there (change [013](../plans/changes/013-grid-layout-cost.md)). Each
  cursor is kept on its cell.
- **Commands** (keys in [keymap.md](../keymap.md)):

| Command | Does |
|---|---|
| `database_cell_edit` | The value in a prompt (`<column>: `, filled with it); a value of several lines opens in a document, and `:w` sets the cell from it |
| `database_cell_null` / `_default` | Every cell the selections touch to `NULL` or the column's default |
| `database_row_add` / `_copy` | A row below the cursor's: all defaults, or the cursor's row with its key left to the defaults |
| `database_row_delete` | Deletes the selections' rows, or keeps them again; an added row goes |
| `database_revert` / `_all` | Drops the changes of the selections' rows, or of every row |
| `database_changes` | A read-only SQL document, `changes: <table>`, with the statements as the helper builds them |
| `database_submit` | Asks, then applies them |

- **Statements** (`apply.rs`). Deletes, then updates, then inserts, the
  table and columns quoted and schema-qualified; values are bound as
  text, never in the text of a statement: PostgreSQL's parameters are
  text-format and typed by the server, MySQL's are bound to a prepared
  statement, SQLite's are text. An update sets the changed columns and
  finds its row by the key and each changed column's old value
  (`IS NOT DISTINCT FROM`, `<=>`, SQLite's `CAST(… AS TEXT) IS`), so
  another session's change is not overwritten; floats, `json`, `xml`,
  arrays and their kin compare by the key alone, and the review says
  `<column> is not compared`. An insert leaves out what is `DEFAULT`
  (`DEFAULT VALUES`, MySQL's `() VALUES ()`).
- **One row each.** A statement that changes no row fails the submit
  with `row changed or deleted on the server since it was read`, more
  than one with `<n> rows have this row's key; nothing was applied`.
  MySQL counts found rows (`CLIENT_FOUND_ROWS` on every session), so a
  value set to itself still finds its row.
- **All or none.** Outside a transaction the changes run in one of
  their own (`BEGIN`, MySQL's `START TRANSACTION`), committed at the
  end; inside the session's open transaction, under `SAVEPOINT
  querion_apply`, released at the end, and the transaction stays open.
  Any failure rolls back to the start. Refused: a read-only session, a
  failed transaction (`the transaction failed; roll it back first`), a
  transaction ended since (`the transaction was ended; submit again`),
  one opened since (`a transaction is open; commit or roll it back
  first`). An apply in a session stops its result still being read.
- **Reading back.** PostgreSQL and SQLite return the changed and added
  rows (`RETURNING`, PostgreSQL's through each type's output function);
  MySQL reads them by key with a prepared `SELECT`, its values written
  as the text protocol writes them. The cells replace the grid's row,
  deleted rows go, and the grid has no changes left.
- **Session.** The grid's own when its transaction is open (the
  question says `in the open transaction, not committed yet`) or the
  table is temporary (`pg_temp*`, SQLite's `temp`); otherwise a session
  of the submit's own with the connection's access and auto commit,
  closed after (the question says `apply and commit`), so a grid's
  reading goes on and a user's open transaction is never committed.
- **Answers.** `Applied` (the rows read back, by change) says `applied
  <what> to <table>`; `NotApplied` (the change that failed and why)
  keeps the changes, says `<what> not applied to <table>: <error> (row
  <n>)` and puts the cursor on that row. A helper that ends meanwhile
  leaves them too: `<table>: the helper ended before the changes were
  confirmed`.
- **Closing.** Closing the grid, or quitting, with changes asks
  `changes to <table> not submitted; drop them? y/n`; running the
  console again keeps a grid with changes open (`kept the result with
  changes not submitted`).

## Consoles

Change [186](../plans/glyph/186-sql-console.md);
`crates/querion-editor/src/database/console.rs`.

- **Binding.** A document bound to a connection runs its statements in a
  session of its own (`owner`), so two consoles' transactions never mix.
  `database_console` picks a connection and opens its console file,
  `<state dir>/consoles/<name>.sql` ([files.md](files.md#sessions)),
  connected; any document there is that connection's console, bound when
  first run.
  `database_attach` binds any document for this run; the binding is not
  kept in the session file.
- **What runs.** `database_run` runs each selection in order: its text,
  cut into its statements, when it is longer than a grapheme, else the
  statement under its cursor (`querion_sql::statement_at`: the one it is in
  or right after; between two, the one before when it ends on the
  cursor's line, else the next; none after the last). `database_run_all`
  runs every statement. The document's text is cut by the connection's
  dialect, never by the Tree-sitter tree, which errors make wrong. One
  statement goes at a time: the next once the one before ended or gave
  its first page; the first error or a cancel drops the rest. A console
  running one refuses another run (`<name> is running a statement;
  database_cancel stops it`).
- **Questions** before anything is sent, one after another, `y` to go
  on, any other key to run nothing: an `UPDATE` or `DELETE` without a
  `WHERE` at its own parenthesis level, wherever it stands (a CTE too;
  one after `FOR`, `ON`, `DO`, `KEY`, `THEN`, `BEFORE`, `AFTER`, `OF`,
  `OR`, `GRANT`, `REVOKE` or a comma is part of another statement),
  `DROP`, `TRUNCATE` and `ALTER … DROP` (`querion_sql::danger`); on MySQL
  in manual mode a statement that commits implicitly while a transaction
  is open (`querion_sql::mysql_commits`, the server's list). They name the
  connection and the statement's first line. Statements inside a
  string, such as a `DO` block's or a routine's body, are not seen.
  Read-only connections ask nothing.
- **Results.** A statement with rows opens a grid in a view split below
  the console, made by the first and reused, focus left in the console;
  more grids of a run are tabs. The first grid of a run closes those of
  the run before, unless `database_pin` pinned them. A statement without
  rows says what it did: `updated 3 rows in 12 ms`. Notices go to the
  message and to the generated document `database messages`, as do
  errors, which also mark their statement as a diagnostic of source
  `database` with detail and hint for the hover. Statements are marked
  in the console as they are sent, moved with edits; an edit in one
  drops its mark, and its error then shows in the message only.
- **Transactions.** `database_commit` and `database_rollback` send
  `COMMIT` and `ROLLBACK` in the session (`<name>: committed`); a
  failed transaction refuses the commit (`<name>: the transaction
  failed; only database_rollback ends it`). `database_commit_mode`
  switches between manual and auto, refused while a transaction is
  open. A commit or rollback closes a result still being read, which
  keeps its rows.
- **Closing.** Closing a console, disconnecting and quitting with a
  transaction open ask `uncommitted changes on <name>; roll back? y/n`;
  `y` closes the session, which rolls it back. Nothing on these paths
  commits; `:q!` and a second close of the window quit without asking,
  rolling back the same way. A closed console's session closes, its
  grids keeping their rows.

## Export

Change [191](../plans/glyph/191-database-export.md).
`database_export` (`space q e`) writes the rows of the table selected
in the focused Database panel, else of the focused grid's statement, to
a file: a picker of the format, then a path prompt (`export to: `) with `<table or connection>.<ext>`
typed, the name of the table every column comes from, else of the
session. A relative path starts at the working directory; `~` is read. The path is looked up off the UI thread; an
existing file asks `replace <file>? y/n`.

The statement runs again, whole, in a read-only session of its own
(`Purpose::Export`): the grid holds cut cells and at most 200 000 rows.
Only one statement that reads rows (`SELECT`, `WITH`, `VALUES`,
`TABLE`) is taken, else `only queries can be exported`; the session's
own read-only checks stop the rest. On PostgreSQL it is one `REPEATABLE
READ` read-only transaction, its rows read through a cursor in fetches
sized by their weight (1 000 rows, fewer for wide ones, up to 8 MiB);
on MySQL and MariaDB one `START TRANSACTION WITH CONSISTENT SNAPSHOT,
READ ONLY`, rows read off the connection; on SQLite one read
statement. So the file is one snapshot, and it does not see the grid
session's uncommitted rows or temporary tables: the start message says
so when that session has a transaction open.

The helper writes the file (`querion-db/src/export/`): rows never pass
the pipe. A temporary file `.<name>.<random>.part` beside the target,
mode 600, is synced, given the replaced file's mode or the umask's,
then renamed over it; without `replace` the rename refuses a file made
meanwhile. Cancel, an error, a full disk or the session's end remove
it. Every 500 ms the helper sends `Exporting` (rows, bytes, time); the
message says `exporting orders: 120 000 rows, 3.5 s`, and at the end
`exported 1 204 331 rows to orders.csv (212 MiB)`. `database_cancel`
stops the export of the focused grid or table, else the window's
newest. One export of each grid session or table at a time, any number
at once; the session closes when its export ends.

| Format | Written as |
|---|---|
| CSV | RFC 4180, CRLF, a header; NULL empty, empty text `""`, as `COPY … CSV` reads |
| TSV | PostgreSQL `COPY` text: a header, NULL `\N`, tab, line breaks and backslash escaped |
| JSON | An array of objects, one per line; JSONL one object per line |
| SQL | `INSERT` of 100 rows each, names quoted in the connection's dialect |

Numbers stay numbers in JSON only when a double reads them exactly
(integers up to 2^53), else they are strings; JSON columns nest,
compacted; binary is base64 in JSON, `\x` hex in CSV and TSV (what
`COPY` reads into `bytea`), a literal in SQL. Repeated column names
are refused for JSON and SQL, whose keys and columns they are.

SQL needs one table: the selected one, else the table every column of
the result comes from, else `SQL export needs every column from one
table; CSV, TSV and JSON take any query`. Generated columns are left
out; PostgreSQL identity `ALWAYS` columns add `OVERRIDING SYSTEM
VALUE`. The schema is kept on PostgreSQL and for an attached SQLite
file, left out on MySQL, whose dump goes into the database chosen.

## Schema tree

Change [187](../plans/glyph/187-schema-tree.md). The Database panel
(`PanelKind::Database`, `[panels] database`, left by default) shows
every connection, in file order, as a tree: connection (its engine dimmed, `RO` when read-only) → schema
(none on SQLite) → `tables`, `views`, `routines` (none on SQLite) →
table or view → `columns`, `indexes`, `keys`, `triggers` (a view has
`columns` alone). A folder shows its count once read. A connection
with a `color` draws its name in it and tints its row and every row
under it, notes included, under the selection (`Row::label_color`,
`Row::tint`; change [011](../plans/changes/011-connection-colors.md)).

- **Reading.** A level is read when a node that holds it is first
  expanded, in any window: `Schema { session, run, read }` with a
  `SchemaRead` (`Schemas`, `Objects`, `Parts`, `Definition`), answered
  by `Schema { run, entries, more }` or `Definition { run, sql }`, or
  `Failed`. A level lists at most 5 000 entries (`LEVEL_LIMIT`), then
  a row `and N more`; `loading…` while it is read; a failure is a row
  with the error. An answer no expanded node waits for any more is
  dropped. A message over the frame limit fails its run.
- **Session.** Each connection's tree reads go through a read-only
  session of the tree's own (`Purpose::Tree`), opened on the first
  read and closed after 10 idle minutes; it is never the session
  statements run in, so a read neither fails in an aborted transaction
  nor holds its locks. Its end fails what it was reading.
- **Catalogs.** `querion-db/src/introspect/`. SQLite: `sqlite_schema`
  and the `pragma_*` table functions; a generated column's expression
  from the table's text. PostgreSQL: `pg_catalog`, expressions by
  `pg_get_expr(…, true)`; a table's definition is reconstructed from
  the catalogs and says so in its first line, as the server has no
  `SHOW CREATE TABLE`. MySQL and MariaDB: `information_schema` with
  parameters, definitions by `SHOW CREATE`, whose names are quoted
  with backticks (doubled inside) since it takes no parameters;
  routines and triggers wrapped in `DELIMITER ;;`. System schemas
  (`pg_catalog`, `information_schema`, `mysql`, `sys`,
  `performance_schema`, `sqlite_` tables) show after
  `database_tree_system`.
- **Cache.** `SchemaCache` (`querion-editor/src/database/schema.rs`) keeps every
  level read per connection, for change 189's completion too. A
  statement that starts with `create`, `alter`, `drop`, `rename`,
  `truncate` or `comment` in a user session marks its connection
  stale; the shown levels are read again when the panel is next shown,
  the old ones kept until the answer comes. `database_tree_refresh`
  reads the selected node's levels again.

| Command | Key | Does |
|---|---|---|
| `database_tree_rows` | `o` | `SELECT * FROM` the selected table or view, its name quoted, in a grid of a read-only session of its own, closed with the grid |
| `database_tree_console` | `c` | The console of the selected row's connection |
| `database_tree_copy_name` | `y` | The selected object's name, schema-qualified and quoted for its database where needed, to the clipboard |
| `database_tree_ddl` | `d` | The statement that makes the selected table, view, routine, index or trigger, in a read-only SQL document `definition: <connection>: <name>` |
| `database_tree_refresh` | `r` | Read the selected node's part again |
| `database_tree_system` | `s` | Show or hide the system schemas and tables |

## Schema completion

Change [189](../plans/glyph/189-schema-completion.md). In a console
or a document bound to a connection the completion menu offers the
schema's names (`completion::Source::Database`), after a path's entries
and before words; a word equal to one of
its labels is left out. A document bound to nothing is as before.

- **Context** (`querion_sql::context`, pure). The statement under the
  cursor is found by the splitting rules above and read from its
  tokens, not a tree, as it is nearly always unfinished. It gives the
  place: a table after `FROM`, `JOIN`, `INTO`, `UPDATE` or `TABLE`;
  a member after `name.`; an expression, with the join just made when
  the cursor follows its `ON`; the column list of `INSERT INTO t (`;
  a keyword at a statement's start and after a join word (`LEFT`,
  `NATURAL`, …) that follows a table; nothing inside strings, comments,
  numbers, parameters or quoted names. `DISTINCT ON (…)` stays in the
  select list. `EXPLAIN` and its options (`ANALYZE`, `QUERY PLAN`,
  `FORMAT=TREE`, …) are passed over to the statement it explains,
  named by its first statement word. `WITH` opens CTEs at a statement's
  start, after the `AS` of a `CREATE` and after an `INSERT`'s table or
  columns; elsewhere it is never an alias, and `WITH ORDINALITY` leaves
  the alias to come. It gives the sources too: tables
  with their aliases (`t a`, `t AS a`), subqueries and CTEs with their
  plain output columns, `UPDATE` and `DELETE` targets, each with its
  depth, so an inner query sees outer ones (correlated) and a CTE body
  or a non-`LATERAL` `FROM` subquery does not. Names compare as the
  engine reads them: PostgreSQL folds unquoted names to lower case,
  MySQL and SQLite ignore case. `quote_name` quotes a keyword or a name
  that is not plain.
- **Reads.** Binding a document reads, in the schema tree's read-only
  session, `SchemaRead::Names` (search path, schemas, at most 5 000
  functions of the path, keywords: `pg_get_keywords()`, MySQL's
  `KEYWORDS` table or a built-in list, SQLite's own list and
  `pragma_function_list`), then one `SchemaRead::Catalog` per schema
  of the path: its tables and views with their columns, types, primary
  keys, comments and foreign keys, at most 50 000 columns, whole tables
  cut (`truncated`). A table missing from a schema read only in part
  is asked for once by name. Reconnecting, the tree's refresh and a
  DDL statement forget what was read and read it again, cancelling
  reads under way; closing the last document bound to a connection
  cancels its reads.
- **Items** (`database/complete.rs`, exported as `schema_complete`). The cache (`Catalogs`, one per
  connection, in the schema cache) keeps each schema's tables by
  folded name and the items of its tables, the functions and the
  keywords, built on the UI thread when an answer lands (1.3 ms for
  50 000 columns). At menu open the place picks: after `FROM` the
  path's tables unqualified, others and schemas qualified, the CTEs;
  after `alias.` that source's columns, after `schema.` its tables; in
  an expression the columns of the statement's sources, innermost
  query first, a name in two sources of one depth or shadowed by a
  nearer one qualified, then functions (the cursor put between the parentheses), then
  keywords, upper case unless the query is lower case; after `JOIN …
  ON` one preselected condition when exactly one foreign key joins the
  new table to an earlier one; in an `INSERT` list the columns not
  listed. Kinds: class for tables, field for columns, function,
  keyword; the detail is the type or the schema, the documentation the
  comment. At most 200 items, re-picked as the word grows past what
  was cut. Measured (`querion-bench`, `popups`): with 50 000 columns a
  menu after `FROM` 0.3 ms, an alias's columns 7 µs.
