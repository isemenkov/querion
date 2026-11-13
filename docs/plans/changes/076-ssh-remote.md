# Change 076 Implementation Plan — Remote projects over SSH (experiment)

Work on a server without a terminal: `glyph ssh://[user@]host[:port]/path`
(or `exp_ssh_connect` from a running Glyph) opens a Glyph whose files
live on that host. Opening, saving, the disk check on focus and the
file picker go over SFTP through the system's OpenSSH client, with
passwords, passphrases and host-key questions asked in the minibuffer.
One Glyph serves one target, local or one host. Nothing is installed on
the server, and Glyph stores no secrets. Experiment `ssh`.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [files.md](../../architecture/files.md) (reading, saving,
stamps, recovery, sessions), [concurrency.md](../../architecture/concurrency.md)
(workers, async tasks, stale results), [editing-model.md](../../architecture/editing-model.md)
(prompt, pickers, commands), [ui.md](../../architecture/ui.md) (status
bar), [config.md](../../architecture/config.md#experimental-features)
(experiments), [workspace.md](../../architecture/workspace.md) (crates,
dependencies), and changes [021](021-open-and-save.md),
[024](024-crash-recovery.md), [037](037-fuzzy-picker.md),
[043](043-experimental-features.md), [045](045-sessions.md) and
[052](052-recent-projects.md) (starting a Glyph in another project). The
askpass design is the one planned in [069](069-git-sync.md), built here
first (see Open risks).

## Scope recap

In scope:

- **Target**: `ssh://[user@]host[:port][/path]`, parsed in a new pure
  crate `glyph-remote`. `host` may be an `ssh_config` alias. The path
  is percent-decoded and absolute; `/~/…` is relative to the remote
  home, and no path means the home. IPv6 hosts go in brackets.
  `user@` and `:port` become `-l` and `-p`; everything else comes from
  the user's `~/.ssh/config`.
- **Command line**: `glyph [--] [FILE | ssh://TARGET]`. An argument
  starting with `ssh://` is a target; anything else is a local path as
  today (`./ssh:/x` is still a file). Without `[experimental] ssh =
  true` the target is refused at start with
  `ssh targets need [experimental] ssh = true in config.toml` (exit
  code 2). A target naming a directory makes that directory the
  working directory; one naming a file opens the file and uses its
  directory. Either way the project root is the nearest ancestor
  holding `.git`, checked over SFTP.
- **Commands** (no default key, as every experiment):
  - `exp_ssh_connect`: a prompt for the target (`ssh://` prefilled,
    with its own history), then a new Glyph started on it the way
    `project_picker` starts one (change 052: activation token, quit
    when nothing is open, `glyph-child` reaper).
  - `exp_ssh_reconnect`: reconnect a remote Glyph whose connection was
    lost. It says `not connected over ssh` in a local Glyph.
  - Both are in the palette and as `:exp-ssh-connect`,
    `:exp-ssh-reconnect`.
- **Connection**: one long-lived
  `ssh -s -T -o ConnectTimeout=15 -o ServerAliveInterval=15
  -o ServerAliveCountMax=3 [-l user] [-p port] -- host sftp`, started
  on a worker with stdin and stdout piped, stderr captured, its own
  process group and no controlling terminal. `SSH_ASKPASS` is Glyph's
  own path, with `SSH_ASKPASS_REQUIRE=force`. The window opens at once,
  without waiting for the connection: the status bar says
  `connecting to <host>…`, and requests made meanwhile wait for the
  connection.
  - SFTP v3 `init` / `version`. The extensions used when the server
    offers them (OpenSSH does): `posix-rename@openssh.com`,
    `fsync@openssh.com`, `limits@openssh.com` (read and write sizes;
    32 KiB without it).
  - Requests are pipelined, with at most 64 in flight per connection.
    Replies match requests by id.
  - On loss (ssh exits, the server-alive check fails, or the stream
    breaks), every waiting request fails with `connection to <host>
    lost`, the status bar shows `<host> disconnected` in the error
    color, and the next file request (or `exp_ssh_reconnect`) connects
    again once. Documents stay open and modified ones stay in memory
    and in crash recovery.
  - Errors are shown in one line: `cannot connect to <host>: <the last
    line ssh printed>`, `ssh not found`, `<host> has no sftp
    subsystem`.
- **Askpass** (the design of change 069, built here): the Glyph binary
  run with `GLYPH_ASKPASS=<socket>` and a prompt argument acts as the
  helper: it sends the prompt, prints the answer and exits 0, or exits
  1 on cancel. It starts no window and reads no config. The socket is
  `$XDG_RUNTIME_DIR/glyph/askpass-<pid>-<n>` (directory `0700`, socket
  `0600`), one per connection attempt, removed when the attempt ends.
  Only peers with the same uid are answered (`SO_PEERCRED`).
  - Each question opens a minibuffer prompt. Prompts naming a
    password, passphrase, PIN, code or token are the new
    `PromptKind::Secret`: one `•` per char, never in history or
    registers, and the text overwritten when the prompt closes. Others
    (the host-key `yes/no/[fingerprint]` question) are plain. `esc`
    cancels.
  - The answer goes back to ssh and is not kept. Reconnecting asks
    again unless the agent or a key without a passphrase covers it.
- **Remote files**, with the same behaviour as local where SFTP allows
  it:
  - *Read*: `stat` and refuse non-regular files, then `open` and
    pipelined `read` into memory. The bytes are decoded by the same
    function local files use (BOM, binary by NUL in the head, invalid
    UTF-8 read-only, line endings kept). That function is split out of
    `file::read` so it takes any `Read`. A missing file opens empty
    with `new file`. The stamp comes from `fstat`.
  - *Save*: the local steps, done over SFTP:
    1. `realpath` the target (symlinks followed), or the parent's
       realpath plus the name for a new file.
    2. Compare stamps (`<name> changed on disk; not saved`).
    3. Write the temp `.<name>.glyph-<pid>-<n>` with `CREAT|EXCL`
       (the counter retries on failure), mode `0600` for an existing
       file and `0666` for a new one (the server's umask applies).
    4. Write the BOM and chunks, pipelined.
    5. For an existing file, `fsetstat` the owner and group, then the
       group alone, then nothing, followed by the mode.
    6. `fsync@openssh.com`, close, `posix-rename@openssh.com` over the
       target, `stat` for the new stamp.

    Any error before the rename removes the temp. A directory that
    refuses the temp (`permission denied`), or a server without
    `posix-rename`, writes in place (`TRUNC`), as the local fallback
    does.
  - *Stamp*: size, mtime (whole seconds in SFTP v3), uid, gid and
    permissions. It is a separate `Stamp::Remote` variant, never
    compared with a local one.
  - *Disk check on focus gain*: pipelined `stat` of every open remote
    document. Changed, unmodified documents reload as local ones do,
    and the reload change is computed on a blocking job.
  - *`:open`, `:write <path>` and relative paths* resolve against the
    remote working directory.
- **File picker** (`file_picker` and `Request::ListFiles`): a walk over
  SFTP `readdir` with at most 16 directories in flight. It matches the
  local walk's rules: hidden entries left out, symlinked directories
  not followed (readdir attrs are `lstat`'s), `.gitignore`, `.ignore`,
  `.git/info/exclude` and the remote `~/.config/git/ignore`, all read
  over SFTP and matched with `ignore::gitignore::GitignoreBuilder`.
  `FILE_CAP`, batches of 4096 or 50 ms, the stop flag and the
  `listed the first 200000 files` message stay as they are.
- **Status bar and title**: a remote Glyph shows `<host>` as the first
  segment on the right (`status-inactive-foreground`), `connecting to
  <host>…` while it connects, and `<host> disconnected` in
  `diagnostic-error` while it is down. The window title adds
  `— <host>`.
- **Crash recovery**: local entries are written in format
  `glyph-recovery 1`, unchanged. Remote entries use `glyph-recovery 2`
  with one more header line, `target ssh://user@host:port`. A Glyph
  offers to restore only entries of its own target (none for a local
  Glyph). An older Glyph refuses version 2 files and leaves them alone.
  Restoring opens the document from the remote path, so the
  connection comes first.
- **Sessions**: the workspace key hashes `ssh://<target>` plus the
  root, so a remote root never shares a file with a local root of the
  same path. The workspace file names the target too. The history file
  stays shared.
- **Off in a remote Glyph** (deferred, see Status):
  - Language servers: none start, logged once at `info`.
  - External formatters: `format` says `formatting is not available
    over ssh`.
  - Recent projects: a remote root is not recorded. The project picker
    still lists the local projects and starts local Glyphs.
  - File visits (change [081](081-picker-foundation.md)'s recent files
    first): remote paths are not counted, so the shared history never
    mixes a remote path with the same local one; the file picker's
    empty-query order is the walk's.
  - Picker preview (081): a closed remote file's `Request::Preview` is
    read over SFTP with the same caps (8 MiB read, the parse cap of
    change [087](087-preview-parse-cap-research.md)), binary and size
    messages as local; open documents preview from their rope as
    local.
  - Stale save temp listing.
- **Docs**: new `docs/architecture/remote.md` and a row in the
  architecture README; `files.md` (command line, remote read and save,
  recovery v2, session key); `concurrency.md` (connection task, remote
  jobs, askpass server); `editing-model.md` (commands, secret prompt);
  `ui.md` (status segment, title); `config.md` (experiment table);
  `workspace.md` (new crate, `rustix` `net` feature); `testing.md`
  (pure crates list, `sftp-server` in the container); `CHANGELOG.md`.

Out of scope:

- Git, language servers, formatters and project search running on the
  server. They need command execution over ssh, which comes in a later
  change with `ControlMaster` multiplexing. Until then there is one
  ssh process and nothing besides the SFTP subsystem runs remotely.
- Recent remote projects and remote entries on the dashboard.
- Several targets in one Glyph; local and remote documents mixed.
- Storing passwords or passphrases (keyring, Secret Service). Not part
  of this plan, at the maintainer's request.
- A Glyph agent installed on the server.
- The file explorer and file operations of changes 073 and 074. They
  are planned against local `fs` and must move to the file backend
  when they land.
- Streaming decode of huge remote files. The whole file is held in
  memory once before decoding.

## Sources of truth

- SFTP v3: `draft-ietf-secsh-filexfer-02` (the version OpenSSH speaks).
  OpenSSH's `PROTOCOL` file covers `posix-rename@openssh.com`,
  `fsync@openssh.com` and `limits@openssh.com`.
- `ssh(1)`, `ssh_config(5)`: `-s`, `-T`, `ConnectTimeout`,
  `ServerAliveInterval`, `SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE` (OpenSSH
  8.4 or newer).
- `sftp-server(8)`: speaks the protocol on stdin and stdout. The tests
  run it directly, without ssh.
- RFC 3986 for the target syntax (the `ssh://` form git uses,
  including `/~/`).
- `unix(7)` `SO_PEERCRED`; `ignore::gitignore` docs.
- Copied from: `crates/glyph/src/file.rs` (read, save, stamp steps),
  `walk.rs` (walk rules, batches), `lsp.rs` (a task owning a child
  with a framer and a command channel), `project.rs` (starting a
  Glyph).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Transport | System OpenSSH `ssh`, SFTP subsystem | It honours all of `~/.ssh/config` (aliases, `ProxyJump`, `Match`, certificates, FIDO keys, GSSAPI), the agent and `known_hosts`, and it gets security fixes from the distro. Nothing to install on the server. `russh` (tokio, which the maintainer allowed) covers only part of `ssh_config`, keeps its own `known_hosts` handling and adds a second runtime beside smol. `ssh2` adds C libssh2. A remote agent needs a binary per server architecture and a deploy step. Shell commands break on quoting and binary files and cannot save atomically |
| SFTP client | Own v3 client: protocol in the pure crate `glyph-remote`, I/O in the binary on smol | Small protocol: about a dozen packet types. The existing client crates (`russh-sftp`, `openssh-sftp-client`) need tokio. A pure crate is unit-, property- and mutation-testable, like `glyph-lsp` |
| tokio | Stays banned | The best option does not need it; one runtime stays |
| One target per Glyph | Chosen by the maintainer | Root, sessions, picker and future LSP roots are fixed at start (as in change 052). Every subsystem has one backend |
| Document paths | Plain `PathBuf`s holding remote paths. The binary routes file I/O to the process's backend | One target per process makes the path meaning process-wide. No change to `glyph-editor`'s `Document` |
| Multiplexing | None yet: one ssh process for SFTP | Open, save and the picker need only SFTP. `ControlMaster` comes with remote exec, where it pays (deferred) |
| Reconnect | Automatic, once, on the next file request, plus `exp_ssh_reconnect` | A dropped Wi-Fi should not need a command. Retrying once, not in a loop, avoids a prompt storm for password logins |
| Prompts | Askpass over a per-attempt socket, `PromptKind::Secret` | Without a terminal, ssh can only ask through askpass. This is the design of 069, so git sync reuses it rather than doubling it |
| Secrets | Never stored | Maintainer: out of scope. The agent covers repeated logins |
| Stamp precision | SFTP v3 attrs (whole-second mtime, no inode or nlink) | v3 has nothing finer, and OpenSSH serves only v3. A same-second, same-size change by someone else is missed, which goes under Open risks. Hashing the remote file before every save would cost a full read |
| Hard links | Not detected (no `nlink` in v3), so rename replaces the link | No way to detect them over SFTP without remote exec. Documented in `remote.md`; revisit with exec |
| Walk | SFTP readdir with gitignore matching in Glyph | It needs no tools on the server (no `git`, `rg` or `find`) and follows the same rules as the local walk |
| Recovery format | Version 2 only for remote entries | Local files stay readable by older builds. A remote entry restored as a local path would open the wrong file, so it needs the target |
| Experiment | `ssh`, chosen by the maintainer. It is kept once open, save, reconnect and the picker hold up in daily use against real servers (one over `ProxyJump`) with no lost save | A new I/O path for every file operation should be tried before it becomes a promise |
| Dependencies | No new crate. The `rustix` `net` feature for `SO_PEERCRED` | `std`'s `peer_cred` is unstable. `smol::net::unix` covers the socket |
| Version | Next free patch, untagged | New feature behind an experiment, before 1.0 |

## Files created / modified

Created:

- `crates/glyph-remote/` (`Cargo.toml`, `src/lib.rs`, `target.rs`,
  `sftp.rs` with packets, attrs, status codes and extensions,
  `framer.rs`, `ignore_rules.rs` if matching needs glue, tests)
- `crates/glyph/src/remote.rs` and `remote/`: connection task, client
  handle, read, save, check, walk, project root
- `crates/glyph/src/askpass.rs`: helper mode and socket server
- `docs/architecture/remote.md`

Modified:

- `Cargo.toml` (member, `glyph-remote` dependency, `rustix` `net`)
- `crates/glyph/src/main.rs` (argument, helper mode, experiment check)
- `crates/glyph/src/app.rs` (backend routing, status, title,
  disabled features)
- `crates/glyph/src/file.rs` (decode split out, `Stamp::Remote`)
- `crates/glyph/src/disk.rs`, `walk.rs`, `recovery.rs`, `session.rs`,
  `project.rs`, `format.rs`, `lsp.rs` (remote guard)
- `crates/glyph-editor/src/prompt.rs` (`PromptKind::Secret`),
  `commands.rs` (`exp_ssh_*`), status bar text
- `crates/glyph-ui/` (secret prompt drawing, status segment)
- `crates/glyph-config/src/` (`EXPERIMENTS` gains `ssh`)
- `docker/dev/Dockerfile` (`openssh-client`, `openssh-sftp-server`)
- `docker/mutants.sh` (`glyph-remote` in the pure crates)
- Docs listed in the scope, `docs/roadmap.md`, `CHANGELOG.md`

## Phase A — `glyph-remote`

Target parsing and printing, SFTP v3 packet encode and decode, the
incremental framer, attrs, mapping status codes to `io::ErrorKind`,
and the extension list. No I/O. Also: experiment `ssh` registered.

## Phase B — Askpass and the secret prompt

Helper mode in `main`, the socket server as an async task,
`PromptKind::Secret` (input, drawing, wipe on close, kept out of
history), and classifying a prompt as secret or plain.

## Phase C — Connection

Spawning ssh, the SFTP session task (pipelining, ids, limits), loss
and reconnect, the `ssh://` argument, `exp_ssh_connect` and
`exp_ssh_reconnect`, status segment, title.

## Phase D — Remote files

The decode split, read, save, focus check, `Stamp::Remote`, project
root and working directory, guards for LSP, formatter and recent
projects.

## Phase E — File picker

The remote walk with ignore rules, batches, cap and stop flag.

## Phase F — Recovery, sessions, docs and release

Recovery v2, the target in the session key, the docs, the changelog
and the version.

## Tests

- `glyph-remote`: target parse and print (user, port, IPv6, `/~/`,
  percent escapes, rejects). Every packet round-trips (proptest). The
  framer handles split and joined packets and refuses oversized
  lengths. Status-to-error mapping.
- Binary, against a real `sftp-server` started as the "ssh" command
  in a temp dir (the spawn takes its program and arguments):
  - read: BOM, binary, invalid UTF-8, missing file, not a regular
    file, a file over many read chunks;
  - save: new file, existing file (mode kept), symlink target
    replaced, changed on disk refused, temp removed on error, in-place
    fallback without `posix-rename`;
  - focus check reloads;
  - walk: ignore files, hidden entries, symlinked directories, cap,
    stop, batches;
  - project root found over SFTP;
  - connection loss mid-request fails waiting requests and reconnects
    on the next one.
- Askpass: a scripted fake `ssh` that runs `$SSH_ASKPASS` round-trips a
  plain answer and a secret one, and a cancel. A connection from
  another uid is refused (the check is unit-tested on the credential
  value).
- Recovery: a v2 entry is offered only to its target, v1 only to a
  local Glyph, and an unknown version is refused. Session key differs
  between local and remote roots with the same path.
- Editor: the secret prompt never reaches history or registers and is
  wiped on close. `exp_ssh_*` stay hidden with the experiment off.
- Manual on Locus: a real host by alias, one over `ProxyJump`, first
  connect with the host-key question, a passphrase key, a password
  login, Wi-Fi off and on again, then save.

## Definition of done

- Everything in scope works as described; `make ci` passes.
- Version raised one patch step in `[workspace.package]`, and
  `CHANGELOG.md` has `## [x.y.z] - YYYY-MM-DD (untagged)` with
  **Experimental:** entries for remote projects over SSH and the
  `exp_ssh_*` commands.
- The docs listed in the scope are updated and the roadmap row is set.
- The dev image is rebuilt, the old containers and images removed, and
  the incremental cache cleared.

## Open risks to watch during implementation

- **069 overlap**: 069 plans to create `askpass.rs` and
  `PromptKind::Secret` itself. If this change lands first, 069 has to
  say it reuses them. That edit to a planned (not landed) plan needs
  the maintainer's approval.
- **Same-second edits**: v3 mtime is whole seconds, so a remote change
  within the same second and of the same size as the last read is not
  seen. Worth measuring whether it shows in practice. A content hash
  check of the last 2 s window is the fallback idea.
- **Askpass on old OpenSSH**: `SSH_ASKPASS_REQUIRE` is ignored before
  8.4, so ssh falls back to `/dev/tty`, which does not exist without a
  controlling terminal, and fails. The message must say so.
- **Walk speed over high latency**: 16 directories in flight may be too
  few for big trees on slow links. Measure on a real repo before
  fixing the number.
- **Memory on huge remote files**: the bytes and the rope exist
  together until the decode ends.
- **Walk order** differs from the local serial walk. Check that the
  picker's empty-query order does not depend on it.
- `sftp-server` path differs per distro (`/usr/lib/openssh/`,
  `/usr/libexec/`). The tests look it up.

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Planned. Amended 2026-11-13 for change 081: remote paths count no
visits, previews read over SFTP.

| Deferred | Why | Where it would go |
|---|---|---|
| Remote exec with `ControlMaster` | Not needed for files and the picker | Next remote change |
| Language servers on the server | Needs remote exec and URI mapping | After remote exec |
| Git on the server (changes 056–071) | Needs remote exec | After remote exec, as the git plans land |
| Formatters, project search on the server | Needs remote exec | After remote exec |
| Recent remote projects, dashboard entries | Not asked for in the first version | Change to 052 / 054 behaviour |
| Stale save temp listing remotely | `/proc/<pid>` check means nothing across hosts | With remote exec |
| Hard-link detection | No `nlink` in SFTP v3 | With remote exec |
| Streaming decode of remote files | Whole-file buffer is simpler and correct | If memory use shows up |
| Several targets per Glyph | Maintainer chose one target per Glyph | — |
| Secret storage | Maintainer: not part of this plan | — |
