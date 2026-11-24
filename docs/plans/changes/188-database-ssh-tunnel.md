# Change 188 Implementation Plan — SSH tunnels for databases (S57)

A connection with `ssh = "host"` reaches its database through the
system's OpenSSH: a forward from a private Unix socket, questions in the
minibuffer, closed with the connection.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [182](182-database-postgres.md),
[183](183-database-mysql.md), [076](076-ssh-remote.md) (OpenSSH,
askpass) and [069](069-git-sync.md),
[remote.md](../../architecture/remote.md#connection).

## Scope recap

In scope:

- **`ssh`** in `databases.toml`: `host`, `user@host`, or an
  `ssh://[user@]host[:port]` target (no path), parsed by
  `glyph_remote::Target`. `host` and `port` of the connection are then
  seen from that machine (default `127.0.0.1`). Refused for SQLite and
  for a `host` that is a socket directory.
- **Tunnel**, two steps, so that the forwards of the user's own
  `ssh_config` (`LocalForward`) are neither opened nor able to fail it:
  1. A private master: `ssh -M -S <ctl> -N -T -a -x
     -o ControlPersist=no -o ClearAllForwardings=yes
     -o RemoteCommand=none -o PermitLocalCommand=no
     -o ForkAfterAuthentication=no -o ConnectTimeout=15
     -o ServerAliveInterval=15 -o ServerAliveCountMax=3 [-l user]
     [-p port] -- host`, own process group in `Groups`, stdin closed,
     stderr as 076's (logged at `debug`, last line kept). Ready when
     `<ctl>` exists and `ssh -F none -S <ctl> -O check` says so; an exit
     before that is `cannot connect to <ssh host>: <last stderr line>`.
  2. `ssh -F none -S <ctl> -o StreamLocalBindMask=0177
     -O forward -L <socket>:<dbhost>:<dbport> -- host`; its exit code
     says whether the forward stands.
  - `<ctl>` and `<socket>` are `db-<pid>-<n>.ctl` and `.sock` in the
    runtime dir of `askpass::socket_dir` (`0700`), removed when the
    tunnel closes. Their paths are checked against the 108-byte socket
    limit, with room for the 17-byte suffix ssh adds while making
    `<ctl>`. Stale ones of dead processes are removed at the first
    tunnel.
- **Sharing**: one master per ssh target and one forward per (dbhost,
  dbport) on it, used by every session (consoles, tree, cancel), so one
  passphrase serves them all; closed 30 s after the last one (`-O
  exit`). `KILL QUERY` and cancel connections go through it too.
- **Askpass**: 076's server per connect attempt, its questions in the
  shared queue, answers not kept.
- **Loss**: ssh ending closes its sessions as lost (182); the next
  statement opens tunnel and session again, once.
- **TLS over the tunnel**: names are checked against the connection's
  `host`, not the socket. Default for a loopback `host` is `prefer`
  (182), for another one `verify`.
  - MySQL with `tls = "off"` (or `prefer` against a server without TLS)
    and a `host` other than loopback is refused: `<name>: the password
    would cross the network unencrypted after <ssh host>; set tls`. The
    driver treats a Unix socket as safe and sends
    `caching_sha2_password` in clear.
- **`prefer` for MySQL**: the driver has only on or off, so the helper
  tries TLS and, when the server has none and the rule above allows it,
  connects again without.
- **Form** (196): a field `ssh`, completed with `tab` as in
  `exp_ssh_connect` (177); in a remote Glyph a `.env` import sets it to
  the project's target, since its host is seen from there.
- **Remote Glyph** (076): its connections run from this machine as in a
  local Glyph; `ssh` is taken from the connection, not the project.

Out of scope: reusing 076's connection (it has no `ControlMaster`),
jump hosts beyond `~/.ssh/config`'s `ProxyJump`, a forward to a remote
Unix socket.

## Sources of truth

- `ssh(1)` `-L`, `-M`, `-O`, `-S`, `-N`; `ssh_config(5)`
  `ClearAllForwardings`, `ExitOnForwardFailure`,
  `StreamLocalBindMask`, `StreamLocalBindUnlink`, `ControlPath`;
  `unix(7)` (path length 108).
- `mysql_async` 0.37.1 `conn/mod.rs`: `is_secure() || is_socket()` before
  sending the password; TLS on sockets works with
  `with_danger_tls_hostname_override` (the name is still checked).
- `crates/glyph/src/remote/client.rs`, `askpass.rs`.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Who runs ssh | Glyph, not the helper | Askpass, `Groups`, the runtime dir and the question queue live there; the helper gets a socket path |
| Socket, not a port | Unix socket in a `0700` dir | 078: no port race, no other user |
| Master of its own | Yes, then `-O forward`, not the single `ssh -N -L` of 078 | `-L` beside the user's `LocalForward` lines opens those too, and `ExitOnForwardFailure` then fails the tunnel when one is taken; `ClearAllForwardings` would drop our own `-L` as well. `-S` also keeps a user's `ControlMaster` from taking the forward and holding it open |
| `ssh -W` per session | Not taken | One login per session, and `mysql_async` takes no stream |
| MySQL without TLS past the ssh host | Refused | A password in clear on a network is not something to allow by default; loopback on the ssh host is safe |
| Idle close | 30 s after the last session | Reopening a console soon should not ask for a passphrase again |
| Tests | `openssh-server` in the dev image, a private `sshd` per test on a temp dir, key login | 078; 076's tests replaced ssh by `sftp-server`, which cannot forward |
| Experiment or core | Core (maintainer, 2026-11-24); does not need the `ssh` experiment on | As all of phase 6 (078); the `ssh` experiment is about projects |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph/src/database/tunnel.rs`,
`crates/glyph/src/database/tunnel_tests.rs`.

Modified: `docker/dev/Dockerfile` (`openssh-server`),
`crates/glyph-config/src/databases.rs`, `crates/glyph-db-protocol/src/message.rs`,
`crates/glyph-db/src/` (`postgres.rs`, `mysql.rs`, `tls.rs`),
`crates/glyph/src/` (`database.rs`, `askpass.rs`, `remote/client.rs` for
what both share), `docs/architecture/` (`database.md`, `remote.md`,
`config.md`, `testing.md`), `docs/roadmap.md`, `CHANGELOG.md`.

## Phase A — Tunnel

1. Master and forward against the test `sshd`.
2. Config, sockets, askpass, idle close, stale files.

## Phase B — Engines

1. PostgreSQL and MySQL over the socket with TLS names, the MySQL rule,
   cancel through the tunnel.
2. Loss and reconnect; docs, changelog, version, roadmap, status.

## Tests

- Arguments, target forms, refused combinations, too long a path.
- With `sshd`: PostgreSQL and MariaDB through it; wrong key, unknown
  host key asked and refused, a database port that refuses,
  sshd killed mid-query, two sessions sharing, idle close, a test
  ssh config with `ControlMaster auto`, `RemoteCommand` and a taken
  `LocalForward` changes nothing and leaves no forward behind,
  socket mode and removal.
- TLS: name checked against `host`; MySQL off with a non-loopback host
  refused without a password leaving (checked on a fake server).
- `make ci`, `make test-mysql`; image rebuilt, old ones removed.

## Definition of done

- A connection with `ssh` works as a direct one on both engines, asks its
  questions in the minibuffer and leaves no process or socket behind.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- The `-F none -O forward` step is the first thing built, against the
  test `sshd`; if a supported OpenSSH refuses it the plan stops and asks.
- A refused database port shows only when a session connects (the
  forward itself stands); the error names host and port.
- Old OpenSSH on the host: 076's minimum (8.4) holds.

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Planned 2026-11-24.

| Deferred | Why | Where it would go |
|---|---|---|
| Reusing 076's connection | No `ControlMaster` there | With that change |
| Forward to a remote Unix socket | Not asked for | Later change if asked |
