# Databases

Change [180](../plans/changes/180-database-helper.md); the phase's
steps are in the [implementation plan](../implementation-plan.md). The
drivers run in a process of their own, `glyph-db`; the statements,
results and prompts are the editor's. So far: SQLite files, read-only,
results as plain text, and where passwords come from (change
[181](../plans/changes/181-database-credentials.md)), which no engine
uses before PostgreSQL.

## Protocol

`glyph-db-protocol` (pure) is what both sides speak over the helper's
stdin and stdout. A frame is a `u32` big-endian length and that many
bytes of JSON; a length over 64 MiB is a protocol error on either side.
`SessionId` and `RunId` are numbered by Glyph and never reused, `AskId`
by the helper.

- To the helper: `Hello`, `Open`, `Execute`, `More`, `Cancel`,
  `CloseRun`, `CloseSession`, `Answer`, `Kept`, `Passwords`, `Forget`.
- From the helper: `Hello`, `Opened`, `Columns`, `Rows`, `Done`,
  `Cancelled`, `RunClosed`, `Notice`, `Failed`, `SessionClosed`,
  `Secret`, `Keep`, `Passwords`, `Forgotten`, `KeyringFailed`. A run
  ends with one of `Done`, `Cancelled`, `Failed` and `RunClosed`;
  `SessionClosed` ends a session with its runs.
- Both `Hello`s carry the version and never change form, so any two
  versions can tell each other apart.
- **Paging by credit**: one page (200 rows, or the first to reach 1 MiB)
  after `Columns`, then nothing until `More`. The row after a page is
  read ahead, so `more` is exact.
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

`crates/glyph-db`: the main thread reads stdin, one thread writes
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

A session's thread gets its answers through its mailbox too. While it
waits for one, mail is held for the engine; closing the session ends the
wait, also one for the keyring.

## Passwords

`crates/glyph-db/src/secret.rs`: `open` connects with the passwords it
finds, one source after another; the engine only says accepted, refused
or another error.

1. The engine's password file, read by the helper.
2. The keyring, when the connection turns it on.
3. None at all, when neither had one: the server may not want any.
4. Glyph asks, at most three times: `password for <user>@<connection>: `,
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
  `localhost` means this machine's server.
- **`~/.my.cnf`**: `password` of `[client]` and `[mysql]`, the last one;
  the client's comments, quotes and escapes; `!include` is not followed.
  Others can write it: ignored. Group or others can read it: used, with
  a notice. A line the client refuses: ignored.
- Neither is read unless a regular file of at most 1 MiB.

### Keyring

The Secret Service over D-Bus, on one thread started by the first use,
connected to anew by each call. An item is labelled `Glyph:
<connection>`, with the attributes `application=glyph`, `engine`,
`host`, `port`, `user` and `ssh` (empty without a tunnel). A locked one
asks through the desktop's own prompt; closing that goes on to the
minibuffer. No service is said once per run of the helper. A typed
password that was accepted is offered (`keep the password of <name> in
the keyring? y/n`); the session works meanwhile. An item of the same
attributes is changed in place.

### What is wiped

Buffers of the protocol, the helper and the prompt that held a password
are `Zeroizing` or wiped as they go. Copies inside the drivers,
`secret-service` and the kernel's pipes are out of reach.

## SQLite

`rusqlite` with the bundled library, `SQLITE_OPEN_READ_ONLY`, busy
timeout 5 s, `trusted_schema` off. What read-only does not cover is
closed apart: `VACUUM INTO` would create a file from a read-only
connection, so the limit of attached databases is 0, which refuses it
and `ATTACH`. Extensions: `rusqlite`'s `load_extension` is not compiled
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

## In Glyph

`crates/glyph/src/database.rs`. The helper is `glyph-db` beside the
running executable, never looked for on `PATH`, so an older install or
another program of that name is not started. The first `DatabaseOpen`
starts it as one async task on the workers; before that there is no
process and no thread. It has its own process group in `Groups`, its
stderr goes to the log at `debug`.

| What happens | What Glyph says |
|---|---|
| Not there | `glyph-db is not installed beside glyph` |
| Other version | `glyph-db is version <a>, glyph is <b>; reinstall glyph` |
| Lost (ended, nonsense, no hello in 10 s) | `the database helper stopped; connections closed`, its last stderr line in the log at `warn` |
| Lost three times in 60 s | Not started again until `database_restart` |

A loss ends every session and run; documents stay. The next open starts
the helper again. Results carry the start's generation; those of a
replaced helper are dropped. Quitting closes its stdin, waits 500 ms and
kills the group.

In a remote Glyph ([remote.md](remote.md)) `database_open` is refused:
`sqlite files are not available over ssh`.

## Commands

`crates/glyph-editor/src/database.rs`, keys in
[keymap.md](../keymap.md) (`space q`).

| Command | Does |
|---|---|
| `database_open` | Prompt for a file; `tab` / `S-tab` complete it a directory at a time, listed off the UI thread; `up` / `down` go through the files opened before |
| `database_statement` | Prompt for a statement on the database opened last; its history is in memory only, as statements may hold values |
| `database_more` | The focused result's next page, with a count that many, else the newest result's |
| `database_cancel` | The focused result's run, else the newest busy one |
| `database_disconnect` | Close the focused result's database, else the one opened last |
| `database_restart` | Stop the helper; the next open starts it |
| `database_forget_password` | Pick one of the keyring's items that Glyph stored and delete it after a `y` |

Questions of the helper are those of git and ssh
([git.md](git.md#push-pull-and-fetch)): one at a time, when nothing else
is open, dropped with their session.

A result is a generated document `result: <file name>`: a line of column
names and a line per row, tab-separated, pages appended. `NULL` is
`NULL`, line breaks, tabs and other control chars show as `⏎`, `→` and
`·`, bytes as `0x…` (16 at most, with the size), a cut text ends in
`…`. It is shown where it was asked for, unless another document is
shown there since or text is being typed: then it is a tab. Closing it
closes its run. Leaving the project closes every connection.
