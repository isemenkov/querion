# Change 195 Implementation Plan — Databases in Docker containers (S61)

Connect to a database that runs in a Docker container, also one whose
port is not published: named by container or by compose service, found
in a picker without any config, on this machine or, with `ssh`, on
another one.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [078](078-phase-6-databases.md),
[181](181-database-credentials.md) (credentials),
[182](182-database-postgres.md), [183](183-database-mysql.md)
(connections), [188](188-database-ssh-tunnel.md) (sockets, ssh master)
and [076](076-ssh-remote.md) (askpass).

## Scope recap

In scope:

- **Config** (`databases.toml`), in place of `host` and `socket`:

  ```toml
  [connections.shop]
  engine = "postgres"
  docker = "shop-db-1"         # a container's name or id, or
  compose = "shop/db"          # compose project and service
  port = 5432                  # inside the container; the engine's default
  user = "shop"
  database = "shop"
  docker-context = "default"   # optional; else the docker command's own
  docker-password = true       # optional; false: never from the container
  ssh = "deploy@example.com"   # optional; the container runs there
  ```

  `docker` with `compose`, either with `host`, `socket` or `engine =
  "sqlite"`, and the `docker-` keys without one of the two are errors
  naming both keys. A container, project, service or context name must
  match `[a-zA-Z0-9][a-zA-Z0-9_.-]*`, so it can never be read as an
  option.
- **Looking the container up** at every connect, never at load, since
  names outlive ids, addresses and published ports: `docker inspect
  --type container` for a name; for a service `docker ps -a` with the
  labels `com.docker.compose.project` and `.service`, without the
  containers of `compose run` (`com.docker.compose.oneoff=True`), a
  running one before stopped ones. From then on only the full id is
  used. A lookup ends after 15 s. Messages, each after `<name>: `:
  `no container <container>`; `container <container> is not running`
  (or `is paused`, `is restarting`); `<n> containers of
  <project>/<service>; set docker`; `docker is not installed` (with
  `ssh`: `on <host>`); else docker's last stderr line. A connect that
  fails while the health check says `starting` adds `the container is
  still starting`.
- **Is the daemon here**: the endpoint is `unix://` and
  `/proc/<State.Pid>/cgroup` names the container's full id. Else (Docker
  Desktop, remote contexts, a forwarded `docker.sock`, hidden `/proc`)
  only the relay is used.
- **The way in**, tried in order:
  1. Host networking: the port on loopback.
  2. The container's address on a `bridge` network whose interface
     exists here, rootful daemons only; IPv4 before IPv6.
  3. The published port, on the address it is published on (`0.0.0.0`
     and `::` through loopback).
  4. The relay.

  The next one is tried when a way is refused, does not answer in 2 s,
  or is closed before the server's first byte (docker's proxy accepts for
  a port nobody listens on). Nothing secret is sent before that byte, on
  either engine. An answer, also an error such as a refused password,
  ends the search. The way taken is logged at `debug`.
- **Relay**: Glyph listens on a Unix socket in the runtime dir of 188
  (same names, mode, checks and cleaning) and starts one `docker exec -i
  <id>` per accepted connection, in `Groups`, copying with bounded
  buffers so paging's back pressure holds. The script joins stdin and
  stdout to `127.0.0.1:<port>`, else `[::1]:<port>`, inside the
  container with `bash` (`/dev/tcp`), else `nc`, else `socat`, and ends
  when either side closes. None of them, or no shell: `<name>: no bash,
  nc or socat in <container>; publish its port`.
- **With `ssh`**: the same docker commands run through 188's master (`ssh
  -F none -S <ctl> -T`, every word quoted for the remote shell), with
  the `/proc` and interface checks there. Ways 1 to 3 become a forward of
  188 to that address; the relay runs its `docker exec` there. Docker has
  to be usable by the ssh user without `sudo`; `docker-context` is a
  context of that machine.
- **Docker's own remote contexts** (`ssh://`, `tcp://`) use the relay.
  The docker command gets Glyph's askpass of 076. A `tcp://` endpoint
  without TLS counts as a network in 188's rule: default `verify`, and
  MySQL without TLS is refused.
- **TLS**: default `prefer`, since the traffic stays between docker's own
  ends. `verify` checks the name against the service, else the
  container.
- **Password**: before the sources of 181, the container's own variables,
  only for the user they were made for: `POSTGRES_PASSWORD` with
  `POSTGRES_USER` (default `postgres`), `MYSQL_PASSWORD` /
  `MARIADB_PASSWORD` with their user, `MYSQL_ROOT_PASSWORD` /
  `MARIADB_ROOT_PASSWORD` with `root`; with `_FILE` the file it names
  (absolute path, at most 4 KiB, one final line break dropped), read by
  `docker exec <id> cat`. A refused one (the volume is older than the
  variable) falls to the next source, as in 181.
  - A template makes docker print the one variable wanted, never the
    environment. It is read only when the server asks, goes through a
    `Zeroizing` buffer to the helper as a typed one, and is not logged.
  - `.pgpass` is matched with the service or container name as the host,
    never with `localhost` or a loopback address: those lines are meant
    for this machine's server. `.my.cnf`'s password comes after the
    container's.
  - Keyring items get the attributes `docker` (`<container>` or
    `<project>/<service>`) and `docker-context`, both empty otherwise,
    so two containers are never one item.
- **Commands**:
  - `database_docker`: picker of the running containers that hold a
    database (by image name, else by a container port 5432 or 3306, so a
    custom image is found too), with engine, project and service, image,
    health, and the context when the daemon is not here. The current
    project's compose containers (label
    `com.docker.compose.project.working_dir` inside the project root)
    come first. Listing reads no variable. Enter connects with the user
    and database the image's variables name, asking for the user when
    there is none. A connection of `databases.toml` on the same
    container is used instead of a second one.
  - `database_docker_save` (on a connection made so): opens
    `databases.toml` with its table appended, not yet saved, with
    `compose` when the container has the labels, else `docker`.
  - In a remote Glyph (076) the picker lists the project host's
    containers, and the table it saves has `ssh`.
- **Form** (196): fields `docker`, `compose`, `docker-context`,
  `docker-password`. A `.env` import whose host is a service of the
  project's compose containers offers `compose` in place of the host.
  `database_docker_save` binds the table to the current project.
- **State**: `shop (docker)` in the connection picker and status bar. A
  container that stops makes the session lost (182); the next statement
  looks it up again, so a recreated container is found. Cancel and `KILL
  QUERY` connections of a session use its way in and its id, never
  another container's.

Out of scope: starting, stopping or making containers, images, volumes,
Kubernetes, Podman, SQLite files inside a container.

## Sources of truth

- Docker CLI reference: `inspect`, `ps`, `exec`, `context inspect`,
  `info`, `network inspect` (templates, `--context` over `DOCKER_HOST`);
  Compose's `com.docker.compose.*` labels.
- The official `postgres`, `mysql` and `mariadb` images' variables.
- Tried on 2026-11-24 with docker 29.10.0, rootful, cgroup v2:
  - The `bash` relay into `mariadb:latest` on `--network none` passes
    the server's greeting and leaves no process in the container after
    stdin closes, the docker command is killed with `SIGKILL`, or the
    server closes; a refused port exits 1. A login was not tried.
  - `mysql:8.4` has `bash`, no `nc` or `socat`; `mariadb` has `bash` and
    `socat`.
  - `/proc/<pid>/cgroup` of a container is readable by a normal user and
    holds the full id.
  - A published port nobody listens on is accepted, then closed with no
    byte; the same port on the container's address is refused.
  - A template with `split` and `eq` prints one variable of
    `.Config.Env`, also with `=` in its value.
  - `DOCKER_HOST` shows in `docker context inspect`.
- `crates/glyph/src/askpass.rs`, `lsp.rs` (`Groups`),
  `remote/client.rs` (`Spawn`).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| How docker is spoken to | The `docker` command | It brings contexts, `DOCKER_HOST`, TLS and ssh endpoints as the user set them, and runs through `ssh` unchanged. `bollard` would bring `hyper` and more `tokio` into the helper, none of the contexts, and a second client for ssh |
| Only published ports | Not enough | They work with 182 and no docker code. A compose service often publishes none, or a random port per start |
| Only the relay | Not taken | Two processes and two copies per byte for what a socket does; needs a shell in the image |
| Only the container's address | Not taken | Fails on Docker Desktop, rootless docker, `none` networks, remote contexts and behind a host firewall |
| Address before published port | Yes | Refuses honestly and skips docker's proxy; the server sees the same peer either way |
| Proof that the daemon is here | The container's id in this machine's `/proc` | `172.17.0.2` or port 5432 may be another server on this machine; a login must not go there. Host names repeat and a forwarded `docker.sock` is also `unix://`; a 64-digit random id does not repeat. Failing the proof only costs the relay |
| Next way after a silent close | Yes, before the first byte only | Found by trying docker's proxy; after the first byte the server has spoken and its error is the answer |
| Who runs it | Glyph, not the helper | As ssh in 188: askpass, `Groups`, runtime dir. The helper gets an address or a socket path and reports an attempt that got no byte |
| Container variables as a password source | On, `docker-password = false` turns it off; before the files of 181 | Who may run docker can read them anyway, they are made for exactly this server, while `.my.cnf` has one password for every host. Nothing is stored |
| Reading one variable by template | Yes | The rest of an environment holds other services' secrets that Glyph has no use for |
| Connecting from the picker without config | Yes | The common case is a compose file just started; the config is one command away once it should stay |
| `compose` key | Project and service by label | Container names and ids change with scale and project settings; the labels are what compose itself looks up |
| Current context | Followed, `docker-context` pins it, the picker shows it | Desktop and rootless installs rely on the current one; a switched context must not send a console to another server unseen |
| `ssh` with `docker` | Through 188's master, not `docker -H ssh://` | One login shared with the other sessions and the forwards; this machine needs no docker |
| Default keys | `space q o` and `space q O`, from 078's table | Rule 4 of `docs/keymap.md`: every core command has a key |
| New dependencies | None | The command, Unix sockets and `smol` processes are already there |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph/src/database/docker.rs` (runner, lookup, way in),
`crates/glyph/src/database/relay.rs`, `relay.sh`,
`crates/glyph/src/database/docker_tests.rs`,
`crates/glyph-config/src/docker.rs` (names, output parsing, pure),
`docker/test-docker.sh`.

Modified: `docker/dev/Dockerfile` (`docker-cli`), `docker-compose.yml`
(profile `test-docker`), `Makefile` (`make test-docker`),
`crates/glyph-config/src/databases.rs`, `crates/glyph-config/src/default_keymap.toml`,
`crates/glyph-db-protocol/src/message.rs`, `crates/glyph-db/src/`
(`secret.rs`, `secret/pgpass.rs`, `secret/keyring.rs`, `session.rs`,
`postgres.rs`, `mysql.rs`, `tls.rs`), `crates/glyph-editor/src/`
(`database.rs`, `picker/`, `pickers.rs`, `commands.rs`),
`crates/glyph/src/` (`database.rs`, `database/tunnel.rs`, `app/ssh.rs`),
`docs/architecture/` (`database.md`, `config.md`, `workspace.md`,
`testing.md`), `docs/process.md` (`make test-docker` in the build
section), `docs/keymap.md`, `docs/roadmap.md`, `CHANGELOG.md`.

## Phase A — Lookup

1. Config keys and errors; parsing of `inspect`, `ps`, `network inspect`
   and `info` output as pure functions.
2. Runner with time limit and stderr line; the `/proc` proof; the list of
   ways.

## Phase B — Connecting

1. Direct addresses; the no-byte report in helper and protocol; next way.
2. Relay socket, script, back pressure.
3. TLS names, cancel and `KILL QUERY` over the session's own way in.

## Phase C — Credentials

1. Variables and `_FILE`, `.pgpass` host, keyring attributes.

## Phase D — ssh

1. Docker commands through the master, quoting, forwards, relay there.

## Phase E — Picker and docs

1. `database_docker`, `database_docker_save`, remote Glyph.
2. `make test-docker`, docs, changelog, version, roadmap, status.

## Tests

- Config: every refused pair; odd names (`-H`, `a;b`, empty, Unicode).
- Parsing recorded outputs: no, one and several networks, IPv6 only, a
  port published on one address, on several, not at all; `host`, `none`
  and `container:` networks; overlay and macvlan; stopped, paused and
  restarting containers; health states; a one-off beside the service;
  `proptest`: never panics on random bytes.
- Proof: matching id, another id, no such pid, unreadable file, cgroup
  v1 and v2 paths, rootless; `tcp://` and `ssh://` give the relay.
- Ways: refused, silent and closed-without-a-byte each go on; an error
  or a refused password ends the search; a fake server asserts that
  nothing of the password arrived before its first byte.
- `make ci` with a fake `docker` on a test's `PATH` that answers from
  recorded outputs and runs `exec` as a local process: PostgreSQL and
  MariaDB of the dev image through the relay with each of `bash`, `nc`
  and `socat`; `[::1]` only; several sessions; cancel; a result of
  100 MB, read and left unread (memory stays bounded); no tool; a
  missing docker, a hanging one; quit and session close leave no process
  or socket; over the `sshd` of 188 with words that need quoting.
- Password: the right and wrong user, `_FILE` (relative, too long,
  missing), a refused one falls through, `docker-password = false`; the
  fake docker fails the test when asked for the whole environment; the
  marker test of 181 covers variables and docker's output at `trace`; a
  `localhost` line of `.pgpass` is not used.
- Picker: recognised and other containers, none, project's first,
  context shown, a configured container reused, the appended table
  parses back.
- `make test-docker` (asked for by hand, as `make test-mysql`): the test
  container shares the network and process namespace and the socket of a
  `docker:dind` service: `postgres:17`, `postgres:17-alpine`,
  `mysql:8.4` and `mariadb:11` published, unpublished, listening on
  loopback only, on an `internal` network, on `none` and `host`, through
  a compose project with secrets, recreated while connected; a `tcp://`
  context. It never sees the host's daemon.
- `make ci`; image rebuilt and the old ones removed.

## Definition of done

- A container without a published port connects by name, by compose
  service and from the picker, on this machine and through `ssh`, on both
  engines, and leaves nothing running; a recreated one is found again.
- `make test-docker` passes.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- Between the lookup and the connect a container may stop and its
  address or port go to another; the window is milliseconds, and after a
  connect the id is checked to be still running before a password is
  sent.
- Glyph in a network namespace of its own (a VPN's) but this machine's
  process namespace passes the proof while loopback is another one. Way
  2 has the interface check; ways 1 and 3 have to find the daemon's
  default bridge or the container's network interface here as well, else
  the relay.
- `nc` differs between busybox, OpenBSD and traditional builds in what it
  does when stdin closes; each is tried in `make test-docker`, and one
  that stays behind is left out of the script.
- Logins from the container's own loopback are trusted by the official
  PostgreSQL image, so the relay may need no password where the address
  does; named in `database.md`.
- A full relay login on both engines is the first thing built in phase
  B; if a driver needs more than the script gives, the plan stops and
  asks.
- `docker:dind` is privileged and its images take about 2 GB
  (estimated); it runs only on request. 4.4 GiB were free on `/` on
  2026-11-24, so space has to be made first (process rule, also for
  `make ci`).

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Keyring attributes for a container (phase C) | An empty `host` plus `docker` (`<container>` or `<project>/<service>`) and `docker-context` (empty for docker's own); other items carry neither | The maintainer asked for the best option: items of earlier versions are found as before, and two containers of one service name or context are never one item |
| `database_docker_save` appends a table to `databases.toml` | Opens the connection form (196) filled with the docker connection, `compose` when the container has the labels, bound to the project, `ssh` in a remote Glyph | Maintainer asked to investigate and take the best: the form checks, names, tests and stores the password as for any connection; a buffer would bypass all of that |
| `.env` import keeps its host | When the host is a service of the project's compose containers, `compose` takes its place, said in the message; emptying it keeps the host | A `.env` written for compose names the service, which resolves only inside the compose network |
| Container password before the files of 181 | Before the files, and only once the server asked: the connect tries no password first | Reading the variables only when needed keeps them out of reach when the server trusts the peer |
| MySQL without TLS over a plain `tcp://` context refused | Not refused | As 188: the driver sits on TCP behind the bridge, so `caching_sha2_password` goes RSA-encrypted |
| Relay tools in the script's order `bash`, `nc`, `socat` | `bash`, `socat`, `nc`; OpenBSD's `nc` with `-N` when its help lists it | `socat` and `bash` end cleanly when stdin closes; OpenBSD's `nc` keeps the connection without `-N` (the named risk, seen in the relay test) |
| Relay copies by `io::copy` | A 16 KiB buffer loop per direction | `io::copy` from the `docker exec` pipe to the Unix socket used `splice` and delivered nothing in the tests |
| Relay stops by connecting to its own socket | `shutdown(SHUT_RD)` on the listening socket (`rustix` `net`, already a dependency) | Connecting fails once the socket's file is gone, which left the accept thread hanging |
| Protocol: ways in `Open` | Also `ToHelper::Ways` (a lookup after a loss) and `FromHelper::ContainerPassword`; `Wait::Ended` | A recreated container gets new ways for an existing session; the password is read by Glyph, not the helper |
| Files as listed | Also created `crates/glyph-db/src/ways.rs`, `crates/glyph-db/tests/docker.rs`, `crates/glyph-editor/src/database/docker.rs`, `crates/glyph/src/database/docker_live.rs`; also modified `glyph-db/src/bridge.rs`, `answers.rs`, `main.rs`, `glyph-editor/src/database/{form,passwords}.rs`, `picker/`, `prompt.rs`, `request.rs`, `editor.rs`, `glyph/src/app.rs`, `activity.rs`; `secret/pgpass.rs` unchanged, the host check is in `secret.rs` | The ways need their own module; the bridge connects over the chosen way; the editor side grew past `database.rs` |
| Image: `docker-cli` | Also `netcat-openbsd` | The relay's `nc` test needs an `nc` |
| `make test-docker`: a compose project with secrets | A container with compose's labels and `POSTGRES_PASSWORD_FILE` | The lookup reads only the labels; no `docker compose` plugin is needed in the image |
| Boxed large values | `Server.docker`, `KeyringDocker` and `Picked` are boxed | Clippy's `large_enum_variant` |
| `make ci` tests: engines through the relay with each tool, several sessions, cancel, a 100 MB result, a hanging docker, over `sshd` | The relay with each tool against an echo server; the engines through every way in `make test-docker`; ways in order against real PostgreSQL and MariaDB in `glyph-db/tests/docker.rs` | Not written in this change; see the deferral table |
| `make test-docker`: a `tcp://` context with the defaults | The context's test sets `tls = "prefer"` | dind's `tcp://` has no TLS, so it counts as a network and defaults to `verify` (as planned), which the official images' servers without TLS refuse |
| `make ci` before done | Narrow tests in the container and `make lint`; the full check is the `CI` workflow | Process rule: `make ci` runs locally only on the maintainer's request |

## Status

Planned 2026-11-24. Approved 2026-12-04 ("implement"). Done 2026-12-04
in 0.12.29 (untagged): `docker`, `compose`, `docker-context` and
`docker-password` in `databases.toml` and the form; a lookup at every
connect through the `docker` command, on the ssh host through 188's
master; ways in tried in order (host loopback, bridge address, published
port, the `docker exec` relay with `bash`, `socat` or `nc`); the
container's password from its variables; keyring items by container and
context; `database_docker` (`space q o`) and `database_docker_save`
(`space q O`); `<name> (docker)` in the picker and status. Tests of
`glyph-config`, `glyph-db-protocol`, `glyph-editor`, `glyph-db` and
`glyph` pass in the dev container (image rebuilt with `docker-cli` and
`netcat-openbsd`), `make lint` is clean, `make test-docker` passes its
8 scenarios; it found the inspect template failing on containers
without a health check, fixed. The full check is left to `CI`.

| Deferred | Why | Where it would go |
|---|---|---|
| Podman, Kubernetes (`kubectl port-forward`) | Not asked for; another lookup behind the same ways in | Later changes if asked |
| SQLite files inside a container | Needs copying or a helper there; a bind-mounted one opens as a file | Later change if asked |
| Starting a stopped container or compose service | Not asked for | Later change if asked |
| Databases that listen only on a Unix socket in the container | Rare; needs a tool in the image that speaks Unix sockets | Later change if asked |
| Variables of other images (Bitnami's `POSTGRESQL_*`) | The prompt works | Later change if asked |
| `make ci` tests of several sessions, cancel, a 100 MB result, a hanging docker and `sshd` over the relay | Not written here; the relay, ways and lookups are covered by the fake docker, the engines by `make test-docker` | A follow-up test change |
