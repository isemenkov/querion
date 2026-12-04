# Change 196 Implementation Plan — Project connections (S53c)

Connections belong to projects and are managed from inside Glyph: opening
a project offers its databases, a form adds and changes them, removing
one takes its stored password along, and a password given once is kept in
the keyring when the user says so.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [078](078-phase-6-databases.md),
[181](181-database-credentials.md) (keyring, secret prompt),
[182](182-database-postgres.md), [183](183-database-mysql.md)
(connections), [052](052-recent-projects.md),
[177](177-recent-remote-projects.md) (what a project is),
[157](157-switch-project-in-place.md) (switching) and
[117](117-config-reload.md) (reload). Lands after 183 and before 184;
186, 187, 188 and 195 add their parts to it.

## Scope recap

In scope:

- **Binding**: `projects` on a connection of `databases.toml`:

  ```toml
  [connections.shop-prod]
  engine = "postgres"
  host = "db.example.com"
  user = "shop_ro"
  database = "shop"
  keyring = true
  read-only = true
  projects = ["~/code/shop", "ssh://deploy@example.com/srv/shop"]
  ```

  - No key: every project (a shared connection). `[]`: none, shown
    only among all connections. So unbinding the last project never
    makes a connection shared.
  - An entry is an absolute or `~/` directory, or an `ssh://` target
    with a path. It covers the projects at or below it. Paths compare by
    whole components, as written and canonicalized; remote ones by the
    authority of 177 and the path, without a connection. An entry whose
    directory is gone stays and matches nothing. Anything else, or more
    than 64 entries, is an error naming line and key.
  - The current project is `Editor::current_project_at()`. Without one
    (Glyph on the home directory) only shared connections are the
    project's.
  - Binding sorts and filters what is offered. It is no permission: any
    connection opens from the full list, and nothing connects by itself
    when a project opens.
- **Pickers**: `database_connect` lists the project's connections, then
  the shared ones, each part in file order; `A-o` shows all, the others
  labelled with their projects. Further actions: `A-n` add, `A-e` edit,
  `A-d` remove, `A-b` bind or unbind. With none to list the picker holds
  one row, `Add a connection`. 186's connection picker is the same one.
- **Form** (`database_add`, `database_edit`): a picker-shaped list of the
  connection's fields and values. `ret` on a field asks for its value in
  the minibuffer, or steps a choice (engine, tls, `yes` / `no`); accepting
  and `esc` both come back to the form at that field.
  - Fields: name, engine, then those of the engine: path; or host, port,
    user, database, tls, ca, client-cert, client-key; password, read-only,
    projects. Empty ones show the default they mean. Choosing an engine
    keeps the values the new one has too.
  - A bad value stays, with its message in the row (`port: 70000 is not a
    port`); saving is refused while one is there.
  - `A-s` save, `A-t` test, `A-u` fill from a URL, `A-v` fill from the
    project's `.env`. `esc` on a changed form asks `discard changes? y/n`.
  - A new connection is bound to the current project (shared without
    one) and takes the first free name of project directory,
    `<directory>-2`, ….
- **Test**: opens a session with the form's values, reads the server's
  version, closes it: `connected: PostgreSQL 17.2, TLS` or the server's
  error in the form. A password asked on the way follows 181 and, once
  accepted, stays in the form for saving.
- **Password row**: `ask` or `keep in the keyring` (`keyring`), and
  `A-k` to type one (`PromptKind::Secret`). A password typed, taken from a
  URL or `.env`, or accepted by a test is held in the form in a
  `Zeroizing` buffer, drawn only as `given`, and sent to the helper once
  on save.
  - Saving with a password and the row on `ask` asks `keep the password of
    <name> in the keyring? y/n`; `y` sets `keyring = true`, `n` drops the
    password.
  - No service or a refused unlock: the connection is saved without the
    password, `keyring` as before, and the message says `<name> saved;
    the keyring is not available, its password will be asked`.
  - The form's password never reaches `databases.toml`, history,
    registers, the session file, recovery or the log.
- **URL**: asked with the secret prompt, so a pasted one is not drawn or
  kept. `postgres`, `postgresql`, `mysql`, `mariadb` and `sqlite` schemes,
  percent-decoding, IPv6 hosts, `sslmode` / `ssl-mode` mapped to `tls`
  (`verify-full` to `verify`, `verify-ca` to `verify`, saying so), socket
  `host=`. Other parameters are named in the form as not taken.
- **`.env`**: on `A-v` alone, once, `<root>/.env` is read (through the
  project's backend, so also in a remote Glyph; at most 256 KiB, a regular
  file). `DATABASE_URL`, else Laravel's `DB_CONNECTION`, `DB_HOST`,
  `DB_PORT`, `DB_SOCKET`, `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD`.
  - Quotes, escapes, `export`, comments and `${NAME}` of the same file are
    followed; commands and the process environment never are.
  - It only fills the form. Nothing connects until `A-t` or a later
    connect, with the host in view. The password goes the way of the
    password row; `.env` is not read again.
  - A `sqlite` database is taken from the project's root; Laravel's
    default `database/database.sqlite` when `DB_DATABASE` is empty.
- **Editing the file**: `databases.toml` is changed with `toml_edit`, so
  comments, order and formatting of everything else stay. Keys at their
  default are not written. Adding appends a table; removing drops the
  table and the comment lines directly above it; editing touches changed
  keys only; a rename keeps the place.
  - Read and edited on a worker, saved as a document is (temp file,
    rename, links kept), refused when the file changed in between, then
    read and edited once more; a second time is an error. A new file is
    made with mode `0600`.
  - A file with errors is never touched: `databases.toml has errors; fix
    them first`, the place as a location. With unsaved changes to it in
    this Glyph: `databases.toml has unsaved changes`.
  - The reload of 117 applies it here and in other Glyphs.
- **Remove**: bound to several projects: `remove <name> from this project
  or everywhere? p/e`, else `remove <name>? y/n`. Everywhere also closes
  its sessions and deletes its keyring item when no other connection has
  the same identity. Its console file (186) is kept.
- **Bind**: `database_bind` is the full list; `ret` binds or unbinds the
  current project. On a shared connection it asks `<name> is in every
  project; only in this one? y/n`. Without a project: `no project here`.
- **Identity**: the keyring attributes of 181. When an edit changes one
  of them the stored password is not moved: the next connect asks, and
  saving asks `forget the old password of <name>? y/n` when no other
  connection has the old identity. Open sessions keep their server until
  closed; the status bar marks them `<name> (changed)`.
- **Keyring from the form**: `Store`, `Has` and `Forget` messages of the
  helper beside 181's `Keep`; `Has` answers yes, no or unavailable, never
  the password.
- **Keys**: 078's table.

Out of scope: connections in a file of the repository, keeping a password
in `.env` or reading it at connect, config formats of other frameworks,
importing from PhpStorm or DBeaver, a vault of Glyph's own, opening a
connection when a project opens.

## Sources of truth

- Maintainer, 2026-11-24: several projects with databases in each and
  external servers; credentials kept safely instead of typed again;
  connections bound to a project, added, updated and removed; core, "make
  the best".
- `crates/glyph-editor/src/projects.rs` (`ProjectAt`), `picker/action.rs`
  (kind actions, `stays_open`), `prompt.rs` (`PromptKind::Secret`);
  `crates/glyph-config/src/experimental.rs` (`toml_edit`);
  `crates/glyph/src/file.rs` (`save`, `Expect::Stamp`).
- libpq "Connection URIs"; MySQL "Connecting Using URI-Like Strings";
  RFC 3986.
- Laravel `config/database.php`, `vlucas/phpdotenv` (quotes, escapes,
  nesting).
- freedesktop.org Secret Service API.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Where bindings live | `projects` in the user's `databases.toml` | A file in the repository gets committed by accident, and a cloned one could offer a connection to somebody else's server under a familiar name. One connection may serve several projects, so the list belongs to the connection |
| No key means every project | Yes | Files of 182 keep their meaning; a shared server needs no list |
| `[]` means none | Yes | Else unbinding the last project would put a production database in front of every project |
| At or below the directory | Yes | Covers a monorepo's parts and a directory of projects with one entry |
| Where passwords are kept | The keyring of 181, off until a `y` or `keyring = true` | Encrypted at rest, unlocked by the desktop, shared with no file. An own vault needs a master password and is one more thing to get wrong; a file key beside the file protects nothing |
| Form | A list of fields in the picker's box | All values in view, any order, tests before saving. A chain of prompts shows one value and has no way back; a TOML snippet to edit has no safe place for a password |
| Form is one more picker kind | Yes; its state is kept in the editor while a prompt is up | Opening a prompt closes the picker today, so the form is opened again from its state; keys, hint row, filter and mouse come with the picker |
| Pasted URL | Secret prompt | It holds the password; drawn or in history it would leak |
| `.env` | One import on request, form only | It is where the project's values are, but it is the repository's text: reading it at connect would let a checkout choose where a session goes |
| Own `.env` and URL reader | Yes, both pure | `dotenvy` reads the process environment for substitutions, which must not happen here. `url` is not in the lock and follows the web's rules, which cut a password at an unescaped `#` or `/` and know no multi-host or socket forms; these URLs are pasted from such files |
| Moving a password on edit | Never | A typo or a changed host would send the old server's password to a new one |
| Writing the file | `toml_edit`, already a dependency of `glyph-config` | Comments stay, as with the experiments sync |
| Keyring item on remove | Deleted unless shared | A password for a connection that is gone is only a risk |
| Default keys | `space q N`, `C`, `D`, `b` and four keys of `[database-tree]` (187) | Rule 4 of `docs/keymap.md`; free in 078's table |
| New dependencies | None | `toml_edit` and 181's `zeroize` are there |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0: a file without `projects` behaves as before |

## Files created / modified

Created: `crates/glyph-config/src/databases/edit.rs`, `url.rs`,
`dotenv.rs`, `bind.rs` (all pure), `crates/glyph-editor/src/database/form.rs`,
`database/form_tests.rs`, `crates/glyph/src/database/edit.rs`.

Modified: `crates/glyph-config/src/databases.rs`,
`crates/glyph-config/src/default_keymap.toml`,
`crates/glyph-db-protocol/src/message.rs`, `crates/glyph-db/src/`
(`main.rs`, `secret.rs`, `secret/keyring.rs`), `crates/glyph-editor/src/`
(`database.rs`, `picker/`, `pickers.rs`, `prompt.rs`, `commands.rs`,
`project.rs`), `crates/glyph-ui/src/` (form rows), `crates/glyph/src/`
(`database.rs`, `config_files.rs`, `app.rs`), `docs/architecture/`
(`database.md`, `config.md`, `editing-model.md`, `files.md`,
`testing.md`), `docs/keymap.md`, `docs/roadmap.md`, `CHANGELOG.md`.
`Cargo.toml` (version).

## Phase A — Binding

1. `projects`: parsing, errors, matching for local and remote projects.
2. `database_connect` by project, `A-o`, `database_bind`.

## Phase B — File edits

1. Add, change, rename, remove and bind as pure functions over the text.
2. The worker: stamp check, second try, refusals, reload.

## Phase C — Form

1. State, fields per engine, prompts and back, checks, discard question.
2. Save, `database_add`, `database_edit`, `database_remove`.

## Phase D — Passwords and filling

1. Password row, `Store` / `Has` / `Forget`, test, identity changes.
2. URL, `.env`.
3. Docs, changelog, version, roadmap, status.

## Tests

- Matching: at, below, a sibling with the same prefix (`shop`, `shop2`),
  symlinked root, `~`, trailing slash, gone directory, no project, remote
  authority with and without port, local and remote of one path, no key,
  `[]`.
- Edits: header, dotted and inline tables, comments above, between and
  behind, CRLF, no final line break, quoted names; every edit parses back
  to the wanted values and leaves the other lines byte for byte;
  `proptest`: random connections survive add, edit, rename and remove.
- Worker: changed in between once and twice, file with errors, unsaved
  buffer, missing file (mode `0600`), symlink stays a link, read-only
  directory.
- Form: every field of each engine, engine switch, bad values refuse
  saving, prompt accepted and cancelled comes back to the same field,
  discard question, project switched while open (closed, its password
  wiped), two windows.
- URL and `.env`: tables of real ones for Laravel, Symfony, Prisma and
  Rails; `#` and quotes in passwords, percent signs, nesting, a cycle of
  `${A}` and `${B}`, `$(id)` stays text; `proptest`: never panic.
- Passwords: the marker test of 181 over add by typing, URL and `.env`,
  test, save, cancel, quit with the form open: not in the file, log at
  `trace`, history, registers, session, recovery or any drawn text.
  Fake keyring: kept, no service, locked and refused; an edit that
  changes the host never offers the old password to the new server (fake
  server asserts); a shared item outlives one of its connections.
- `.env` import alone opens no socket (fake helper asserts).
- `make ci`.

## Definition of done

- In a project with two databases and an external server each is added
  from the form, found first in that project only, opened without typing
  the password again while the keyring is unlocked, changed, and removed
  together with its stored password.
- No password in any file Glyph writes.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- The Secret Service has no per-program access: any program of the same
  session can ask for an unlocked item. `database.md` says so and
  recommends an own KeePassXC group.
- KeePassXC offers the service only after it is turned on in its settings
  and a group is exposed; `database.md` has the steps. Checked by hand
  against it on the maintainer's machine.
- A `.env` host may only mean something inside compose (`mysql`, `db`).
  The test shows the failed lookup; 195 offers the service instead.
- Git worktrees have a root of their own: an entry for the main checkout
  does not cover them unless they lie below it.
- The form is the first picker whose rows are edited; if the picker's
  model has to bend for it beyond an action and a state, the plan stops
  and asks.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Lands after 183, before 184 | Lands after 186 | 184 and 186 landed first; 186's connection picker (`database_console`, `database_attach`) is the same picker, so it gains the project order and `A-o` |
| Form fields as listed | Also `commit` (manual / auto) and MySQL's `socket`, written when the host is a path | `commit` came with 186 and `socket` with 183; a form without them could not show or keep those connections. Maintainer: "make the best" (2026-12-03) |
| `Store`, `Has` and `Forget` messages | `Store` and `Has` added; 181's `Forget` reused | `Forget { item }` already deletes one item; the form builds the item from the connection's identity. Maintainer: "make the best" (2026-12-03) |
| `bind.rs` pure in `glyph-config` | `glyph-config` depends on `glyph-remote` | An `ssh://` entry is parsed by the `Target` of 177 so its authority compares as a remote Glyph's does; `glyph-remote` is pure and has no dependencies |
| `database_bind` in phase A | In phase B | Binding writes `databases.toml`, which phase B makes possible |
| Delivered in one go | Phase by phase, reviewed between | Maintainer, 2026-12-03 |
| The reload of 117 applies an edit here | The worker reads the file again as the reload does and the editor takes it with the edit's message; other Glyphs reload through the watcher | A reload of its own would replace the message (`a bound to ~/w`) with `reloaded connections` |
| Edits keep the rest of the file | Also checked: the text written is parsed back and must hold exactly the wanted connections, else `cannot change <name> in databases.toml as it is written; the file is unchanged` | A layout `toml_edit` cannot change in place never ends in a file with a wrong connection |
| `ret` in `database_bind` unbinds the current project | It takes out every entry that covers the project, a parent directory's too, and names them in the message | An entry cannot be taken out for one project below it; an exclusion list would be a new key |
| Remove everywhere deletes its keyring item unless shared | Only for a connection with `keyring = true` | Without it no password was offered to the keyring, and asking the service would unlock it for an item that is not there |
| `Store`, `Has` answered as the plan leaves open | `Stored { item, error }` and `Has { item, kept: Option<bool> }` | The form needs to know which save the keyring answered and why it did not keep the password; `None` is the unavailable answer |
| A test opens a session and reads the version | It opens a read-only session with `Open`; the form's password answers the helper's first question, the offer to keep it is declined, the server string of `Opened` is the version | No new message: the order of 181's sources stays, and saving alone decides about the keyring |
| Result of a test in the form | In the message line | The form's rows are its fields; the message line is where the picker's other outcomes show |
| Saving with a password | The password is given to the keyring first and the file written once it answered | So a keyring that did not keep it leaves `keyring` as before in the file, as the plan says |
| `keep the password …? y/n`: `y` or `n` | Another key goes back to the form, nothing saved | `esc` should not save |
| URL schemes as listed | Also `mysql2` (Rails) and `sqlite3` | Real `DATABASE_URL`s of the frameworks the tests name use them |
| `.env`: `DATABASE_URL`, else Laravel's values | Also Laravel's `DB_URL` before `DB_CONNECTION`; a `${NAME}` not in the file stays as written | Laravel 11 renamed `DATABASE_URL` to `DB_URL`; leaving it written shows it was not followed |
| Filling keeps values | A server takes the URL's or file's whole place and account (host, socket, port, user, database, password); a socket drops `tls`, `ca` and the client certificate unless the URL names `tls` | Values of the old server with a new one would connect to a mix; TLS keys on a socket are errors |
| Password row | Also `; one is kept` / `; none is kept` from `Has`; the forget question is skipped when the keyring said it has none | That is what `Has` is for |
| `(changed)` when an identity attribute changes | When any of the connection's place changes, or it is renamed | A session keeps all of its old place, not just the identity |
| Files created as listed | Also `crates/glyph-editor/src/database/passwords.rs` (test, keyring, URL, `.env` of the form) and `crates/glyph/src/database/env.rs` (the `.env` read); `glyph-config` and `glyph` use the workspace's `zeroize` | `database.rs` holds 2 000 lines already; the password stays in wiped buffers in the pure readers too |
| Nothing about connecting changes | `Request::DatabaseConnect` is now carried out by the app: it fell into the language servers' requests since change 182, so no connection of `databases.toml` opened | Found writing `A-t`, which depends on it; the maintainer is told. Recorded and closed in change [235](235-database-connect-routed.md), which carries the changelog line |
| Tests as listed | Covered: the request and `Debug` level of the marker test (no request, row, history or `Debug` holds a given password or URL), `.env` opening no session (no `DatabaseConnect`), the old password never stored for a new identity (no `Store` on an edit); not added: the marker searched in the log, session and recovery files of a running app, and a fake server asserting the host | The form's password lives in `Answer`, whose `Debug` is hidden, and reaches no request but `DatabaseStore`; the app-level searches need a real window |
| Palette snapshots unchanged | Three `glyph-ui` snapshots count 274 commands | The four commands of phases B and C |

## Status

Planned 2026-11-24. Approved 2026-12-03 ("implement"), phase by phase.
Phase A done 2026-12-03 apart from `database_bind` (moved to phase B):
`projects` parsed, resolved and matched; `database_connect`,
`database_console` and `database_attach` list the project's connections
first, `A-o` shows all.
Phase B done 2026-12-03: `Databases::edit` adds, changes, renames,
removes, binds and unbinds over the text with `toml_edit`; the worker
reads with a stamp, saves as a document is, reads and edits once more on
a change in between, refuses a file with errors or unsaved changes and
makes a new file `0600`; `database_bind` (`space q b`) and `A-b` in the
connection pickers bind and unbind.
Phase C done 2026-12-03 apart from the password row (phase D): the form
is a picker kind whose state the window keeps while a prompt of it is
up; its values are checked by the rules of `databases.toml`
(`Databases::check`); `database_add` (`space q N`), `database_edit`
(`space q C`), `database_remove` (`space q D`) and `A-n`, `A-e`, `A-d`
in the connection pickers add, change and remove; an empty connection
picker holds `Add a connection`.
Phase D done 2026-12-03: the password row (`ask` / `keep in the
keyring`, `A-k`), `Store` and `Has` in the helper, `A-t` tests, a
password given goes to the keyring before the file is written, an
identity change offers to forget the old password and marks open
sessions `(changed)`; `A-u` reads a URL in a secret prompt, `A-v` the
project's `.env`; docs, changelog, version 0.12.24 (untagged). The
full check is left to the `CI` workflow; KeePassXC is to be checked by
hand on the maintainer's machine.

| Deferred | Why | Where it would go |
|---|---|---|
| Connections in a repository file | Needs trust per project first | Later change if asked |
| Worktrees covered by the main checkout's entry | Needs git for every match | Later change if asked |
| Import from PhpStorm, DBeaver, `pg_service.conf` | Not asked for | Later change if asked |
| Other frameworks' config files (`database.yml`, `settings.py`) | `DATABASE_URL` covers many of them | Later change if asked |
