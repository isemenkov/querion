# Change 004 Implementation Plan — Databases on an ssh host: sockets and discovery

Reach a database server on a remote machine the way it is usually set
up there: listening on a Unix socket only (PostgreSQL's
`/run/postgresql`, MySQL's `mysqld.sock`), often with peer or
`auth_socket` logins. A connection with `ssh` may name a socket on the
ssh host. Picking servers by hand also gets easier: the connection
form lists the database servers it finds on its ssh host (sockets,
listening ports, containers) and fills itself from the one picked.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [database.md](../../architecture/database.md#ssh-tunnels)
(tunnels, Docker over ssh), [remote.md](../../architecture/remote.md),
[config.md](../../architecture/config.md#databasestoml).

## Scope recap

- **Sockets through ssh**: `socket` (MySQL) and a socket directory as
  `host` (PostgreSQL) are accepted with `ssh`, in `databases.toml`,
  the connection form, URL and `.env` imports. The tunnel forwards a
  Unix socket of Querion's to the socket on the ssh host (`ssh -O
  forward -L <local>:<remote path>`), on the same private master as
  TCP forwards, shared by sessions the same way.
- **Discovery** (`A-f` in the connection form): over the form's ssh
  host's master, or on this machine when `ssh` is empty, Querion reads
  the listening sockets (`/proc/net/unix`, `/proc/net/tcp`,
  `/proc/net/tcp6`) and lists the containers holding a database
  (`database_docker`'s listing, run on the ssh host). A picker shows
  what it found; `ret` fills the form's engine, host or socket, port,
  or `docker` / `compose`. Nothing connects until `A-t` or a save and
  connect, as with URL and `.env` imports.

Out of scope: SQLite files on an ssh host; a per-connection jump host
key (`ProxyJump` in `~/.ssh/config` already works); probing ports that
are not the engines' usual ones; discovery on hosts without
`/proc/net` (BSD, macOS); a command outside the form.

## Sources of truth

- `ssh(1)` `-L` with a Unix socket as the remote end, `ssh_config(5)`
  `StreamLocalBindMask`, `sshd_config(5)` `AllowStreamLocalForwarding`
  (OpenSSH 6.7 and newer; Querion already needs 8.4 for askpass).
- `proc_net(5)` / Linux `net/ipv4/tcp_ipv4.c`, `net/unix/af_unix.c`:
  the `/proc/net/tcp{,6}` columns (state `0A` = listen, local address
  in hex, network byte order per 32-bit word) and `/proc/net/unix`
  (flags `00010000` = `__SO_ACCEPTCON`, a listening socket; path last).
- libpq: a socket directory plus port is the file
  `<dir>/.s.PGSQL.<port>`.
- The existing tunnel (`crates/querion/src/database/tunnel.rs`) and the
  container listing (`crates/querion/src/database/docker.rs`, `list`,
  which already takes an ssh target that the editor never sends).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core | Maintainer's answer; it extends tunnels, which are core |
| How the remote socket is reached | An OpenSSH Unix-socket forward on the existing master, keyed by the remote path | Same sharing, loss, hold and askpass behaviour as TCP forwards; nothing installed on the server; no TCP listener needed |
| PostgreSQL's socket value | `host` stays the directory with `port` (as libpq and today's local sockets); Querion forwards to `<dir>/.s.PGSQL.<port>` | One meaning for a socket with and without ssh; URLs and `.env` keep working |
| TLS over a remote socket | None, as for any socket; the ssh connection encrypts it | Servers do not offer TLS on Unix sockets; the local end is a `0600` socket in Querion's `0700` dir |
| MySQL over a remote socket | The driver connects to the local forwarded socket directly, no TCP bridge | The bridge exists only to get TLS over a forward; without TLS the socket is the shorter path, and `caching_sha2_password` over a Unix socket is what MySQL itself allows |
| Logins | Unchanged rules; the docs say a socket's peer is the ssh login's OS user | Peer / `auth_socket` then log in as that user without a password |
| `~/.pgpass` for a remote socket | Not read | Its `localhost` means this machine, as already for a host behind ssh |
| Default host behind ssh | Stays `127.0.0.1` of the ssh host | No behaviour change for existing connections |
| Discovery's source | `/proc/net` files read with `cat` over the master (`ssh -S <ctl> -T -o BatchMode=yes`), parsed in `querion-config` (pure) | Present on every Linux host without `ss`, `netstat` or root; read-only; one round trip |
| Which listeners are offered | PostgreSQL: `.s.PGSQL.<port>` sockets, TCP 5432–5439. MySQL / MariaDB: sockets named `mysqld.sock`, `mysql.sock`, `mariadb.sock`, TCP 3306–3307. Containers: `database_docker`'s rule (image, else port) | Known names only: a guess at another port would fill a wrong engine. Probing other ports is deferred |
| TCP address filled | Loopback or wildcard listeners → `127.0.0.1` / `::1` of the ssh host; a specific address → that address | What the ssh host connects to |
| Discovery without `ssh` | Same, on this machine (files read directly, local docker) | The key does the expected thing in every form instead of nothing; same code |
| Key | `A-f` (find) in the form | Free among the form's `A-` keys; no global key |
| Limits | 15 s per lookup, output capped at 4 MiB, a held master as for container lookups | As the docker lookups; `/proc/net/unix` can be long on busy hosts |
| Version | Next patch, untagged | New, backwards-compatible feature (a refusal lifted, a key added) |

## Files created / modified

Created: `crates/querion-config/src/discover.rs` (parse and classify),
`crates/querion/src/database/discover.rs` (run the lookup, local or
over the master), `crates/querion-editor/src/database/discover.rs`
(picker, filling the form).

Modified: `querion-config/src/databases.rs` (socket with ssh),
`querion-config/src/databases/url.rs` and `dotenv.rs` if they drop
`ssh` with a socket, `querion/src/database/tunnel.rs` (route to a TCP
port or a socket path, forward spec, error text),
`querion/src/database.rs` and `app.rs` (request routing),
`querion-db/src/mysql.rs` and `postgres/connect.rs` (socket through a
tunnel, no TLS), `querion-db-protocol/src/message.rs` (doc comments of
`Server::host` / `Tunnel`), `querion-editor/src/database/form.rs`,
`picker/action.rs`, `request.rs`, `querion-db/tests/tunnel.rs`.
Docs: `database.md`, `remote.md`, `config.md`, `keymap.md` (form keys),
`CHANGELOG.md`, roadmap.

## Phase A — Sockets through ssh

- Config: `ssh` with `socket` / a socket `host` accepted; a relative
  socket still refused; form, URL and `.env` keep `ssh` with a socket.
- Tunnel: `Route` holds `Tcp { host, port }` or `Socket(path)`; the
  forward is `-L <local>:<path>`; PostgreSQL's path built from the
  directory and port. Error when the remote socket refuses: `cannot
  connect to <path> through <ssh>: …`; when the server forbids socket
  forwarding (`administratively prohibited`): `<ssh> does not allow
  socket forwarding`.
- Helper: PostgreSQL over the forward as today, TLS off for a socket;
  MySQL straight to the local socket, no bridge; keyring item `host` =
  the remote path, `ssh` = the target.

## Phase B — Discovery

- Pure parser: `/proc/net/tcp{,6}` listeners (IPv4 / IPv6 hex,
  byte order), `/proc/net/unix` listening paths (abstract sockets
  skipped), classification and de-duplication (one row per engine and
  address).
- Runner: one `sh -c` over the master printing the three files with
  separators; locally the files are read directly. Container listing
  through the existing `docker::list` with the form's ssh target, in
  parallel; either half failing shows what the other found plus one
  line why (`cannot list containers on <host>: …`). No `/proc/net`:
  `<host> has no /proc/net; only containers are listed`.
- Picker rows: engine, where (`socket /run/postgresql`, port `5432`,
  `127.0.0.1:3306`, `container app/db`), the image for containers.
  Nothing found: `no database servers found on <host>`.
- `ret` fills the form; the engine switch keeps the other values as
  today; `name`, `user`, `database`, `ssh` stay.

## Phase C — Docs, version

- `database.md` (tunnels: socket forwards; form: `A-f`), `remote.md`,
  `config.md` (`socket` with `ssh`), `keymap.md`, changelog, roadmap.

## Tests

- `querion-config`: socket with ssh accepted (both engines), relative
  socket refused, URL / `.env` with ssh kept; parser tables: listen vs
  other states, IPv6 words, wildcard / loopback / specific addresses,
  unix flags, abstract and unnamed sockets, PostgreSQL and MySQL names,
  duplicates, truncated or garbage lines skipped.
- `querion`: forward spec for a socket route; PostgreSQL path built
  from directory and port; error mapping of ssh's channel refusals.
- `querion-db/tests/tunnel.rs` (private `sshd`): PostgreSQL through
  its socket directory with `local all all peer`-style trust; MySQL
  through `mysqld.sock`; a missing remote socket fails with the
  message; two sessions share one forward.
- `querion-editor`: `A-f` with results fills the form (TCP, socket,
  container), engine switch, nothing found, one half failing.
- By hand: a real host with PostgreSQL on `/run/postgresql` only, peer
  login as the ssh user; a MySQL host with `auth_socket`; `A-f` on it.

## Definition of done

- Phases A–C implemented; tests above pass; `make lint`; `CI` green.
- Version raised one patch, `CHANGELOG.md` entry under Added, roadmap
  row done, docs updated.

## Open risks to watch during implementation

- sshd with `AllowStreamLocalForwarding no` or `DisableForwarding`:
  the master opens but the forward fails at first connect; the message
  must name the cause.
- A socket path on the ssh host longer than its `sun_path` is refused
  by sshd; ours is already checked locally.
- `/proc/net/unix` lists sockets of other users; a listed socket may
  not be reachable by the ssh user (permissions): the connect error
  then says so, discovery does not try.
- Containers listed by `docker::list` over ssh need the ssh user in
  the `docker` group; its failure must not hide the socket results.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| A refused socket says `cannot connect to <path> through <ssh>: …`, a forbidden one `<ssh> does not allow socket forwarding` | One message, read from the master's stderr since the session opened, for sshd's `open failed`: `cannot connect to <path> through <ssh>: the socket is missing, the ssh user may not open it, or <ssh> does not allow socket forwarding`; `administratively prohibited`, if sshd says it, gives the second message | sshd answers a missing socket, one the user may not open and `AllowStreamLocalForwarding no` with the same reason, so the client cannot tell them apart |
| `cannot list containers on <host>: …` beside the listeners | `containers not listed: …`, as `database_docker` says | docker's own messages already name the ssh host |
| One row per engine and address | `::1` is also dropped when `127.0.0.1` has the same port | A dual-stack server listens on both; two rows would be one server |
| Runner in `querion/src/database/discover.rs` alone | Run as a job of `database/docker.rs` (`JobKind::Listening`), which holds the master as for container listings; `Runner::run_command` takes an output limit; `ssh::read_stderr` writes into the master's shared last line | Same master, askpass and hold logic as the container listing, no second copy |
| Files modified | Also `querion/src/ssh.rs`, `querion/src/database/docker.rs`, `querion/src/activity.rs`, `querion/src/app/jobs.rs`, `querion-editor/src/database/docker.rs`, `mod.rs`, `connections.rs`, `picker/mod.rs`, `item.rs`, `rank.rs`, `pickers.rs`; `Engine` derives `Ord` and `Hash` | Request routing, the picker kind `Servers` and its target, sorting the rows |

## Status

Planned 2026-12-05. Implemented 2026-12-09 as 0.4.5 (untagged): Phases
A–C, the tests above, `make lint` clean; `CI` pending. Not done here:
the by-hand checks on a real host (PostgreSQL on `/run/postgresql`
with peer login, MySQL with `auth_socket`, `A-f` on it).

| Deferred | Why | Where it would go |
|---|---|---|
| SQLite on an ssh host | Needs `sqlite3` there or a remote helper; maintainer did not pick it | A later change if asked |
| Jump host key per connection | `ProxyJump` in `~/.ssh/config` covers it | A later change if asked |
| Probing unknown ports for an engine | A wrong guess fills a wrong engine; needs a protocol probe through the master | A later change |
| Discovery on non-Linux hosts | No `/proc/net`; needs `ss` / `netstat` / `sockstat` parsing per OS | A later change |
| A discovery command outside the form | The form is where its result goes | A later change if asked |
