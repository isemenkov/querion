# Change 188 Implementation Plan — SSH tunnels for databases (S57)

A connection with `ssh = "host"` reaches its database through the
system's OpenSSH: a forward from a private Unix socket, questions in the
minibuffer, closed with the connection.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [182](182-database-postgres.md),
[183](183-database-mysql.md), [076](076-ssh-remote.md) (OpenSSH,
askpass) and [069](069-git-sync.md),
[remote.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/remote.md#connection).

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
  `ssh_connect` (177); in a remote Glyph a `.env` import sets it to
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
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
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
| MySQL over the forward's socket with `with_danger_tls_hostname_override` (sources of truth) | The helper opens a port of `127.0.0.1` per MySQL connection that pipes to the socket and takes only connections of its own process (`crates/glyph-db/src/bridge.rs`: the peer's socket found in `/proc/net/tcp`, open in `/proc/self/fd`); the driver connects there over TCP with the override | `mysql_async` 0.37.1 runs no TLS on a Unix socket: `make_secure` returns early for `Endpoint::Socket` (`io/tls/rustls_io.rs`) while `CLIENT_SSL` is still requested, so the handshake breaks. Found at the start of implementation; the maintainer asked for the best option. A fork of the driver was the other way |
| MySQL with `tls = "off"` (or `prefer` without TLS) and a non-loopback `host` refused | Not refused: it connects as a direct connection with that `tls` does | Over the bridge the driver is on TCP, so `caching_sha2_password` is sent encrypted by the server's RSA key, never in clear, the reason of the rule |
| `prefer` for MySQL tries TLS, then plain when the rule allows | Tries TLS, then plain, as a direct connection | Follows from the row above; the code was there since 183 |
| Test: MySQL `off` with a non-loopback host refused on a fake server | Bridge tests: bytes both ways, another process gets nothing, `/proc/net/tcp` addresses read | Follows from the rows above |
| Loss: ssh ending closes the sessions as lost | `ToHelper::Lose { session, reason }`: the helper drops the connection and says `Lost` | An idle MySQL session would not notice the closed socket until its next statement failed, which would then not be connected again |
| Files as listed | Also created `crates/glyph-db/src/bridge.rs`, `crates/glyph-db/tests/tunnel.rs`; also modified `crates/glyph-config/src/databases/edit.rs`, `glyph-db/src/{answers,session,sqlite}.rs`, `glyph-editor/src/` (`database/form.rs`, `database/passwords.rs`, `git_sync.rs`, `remote.rs`, `editor.rs`, `request.rs`), `glyph/src/app.rs`, `app/ssh.rs`, `activity.rs` | The form, the question queue, `Lose` and request routing live there |
| `-O forward` with `StreamLocalBindMask=0177` | Also `StreamLocalBindUnlink=yes` | A socket left at the same path, kept across a reconnect, would make the bind fail |
| Tests with PostgreSQL and MariaDB through Glyph's tunnel | Engines through a real `ssh -N -L` and `sshd` in the helper's tests (`crates/glyph-db/tests/tunnel.rs`); Glyph's tunnel against `sshd` with a greeting server (`tunnel_tests.rs`) | The helper's process tests have the database servers, Glyph's tests the tunnel; together they cover the path without a server harness in the `glyph` crate |

## Status

Planned 2026-11-24. Approved 2026-12-03 ("implement"). Done 2026-12-03
in 0.12.28 (untagged): `ssh` in `databases.toml` and the form (`tab`
completes the host, a remote Glyph's `.env` sets it); a private OpenSSH
master per ssh host with a `0600` socket forward per server, shared and
closed 30 s after the last session; ssh's questions in the minibuffer;
`ToHelper::Lose` on its end and a held statement reopening it; TLS
checked against `host`, MySQL through the helper's own-process bridge
(see Deviations). Tests pass in the dev container (`sshd` added to the
image); the full check is left to `CI`.

| Deferred | Why | Where it would go |
|---|---|---|
| Reusing 076's connection | No `ControlMaster` there | With that change |
| Forward to a remote Unix socket | Not asked for | Later change if asked |
