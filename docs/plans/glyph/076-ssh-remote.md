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
dependencies), and changes [021](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/021-open-and-save.md),
[024](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/024-crash-recovery.md), [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md),
[043](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/043-experimental-features.md), [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md) and
[052](052-recent-projects.md) (starting a Glyph in another project). It
reuses the askpass helper, its socket server and `PromptKind::Secret`
that change [069](069-git-sync.md) landed.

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
- **Askpass**: the helper mode and socket server of change 069
  (`askpass.rs`), unchanged in protocol: one server per connection
  attempt, removed when the attempt ends, same-uid peers only. Its
  questions go to the same minibuffer prompts git sync uses: secret
  ones as `PromptKind::Secret`, the host-key `yes/no/[fingerprint]`
  question plain, `esc` cancels. If the server and the prompt glue
  are tied to git sync's job, they are moved behind a shared type both
  callers use, without changing git sync's behaviour.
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
- **Request routing**: one remote Glyph never lets a remote path reach
  the local file system. `App::requests` and `App::job` classify every
  `Request` variant with an exhaustive match (no wildcard arm), so a
  new variant needs a decision:
  - *Over SFTP*: `Open`, `Reread` (hex included: the shared decode
    takes `ReadAs`, same 32 MiB cap), `Save`, `ListFiles`, `Preview`,
    the focus check, the project root, and the explorer's read side
    (change 073): `ListDir`, `PreviewDir` and `ListPathDir` (path
    completion of `:open` and `:write`) list remote directories with
    the same sorting and chunks as local.
  - *In memory, unchanged*: `FindAll`, `IndexWords`, `Parse`,
    `ParseHead`, `SyntaxSymbols`, `RankPicker`, clipboard, windows,
    themes, config reload (the config stays local), `CopyLocation`,
    `OpenUrl`, `ProfileReport`.
  - *Refused with one line*: `Grep` (`project search is not available
    over ssh`), `FileOp`, `ResolveFileOps`, `WillRenameFiles` (`file
    operations are not available over ssh`), `Format`, `OpenLog` (`the
    log is at <local path>`, since a remote Glyph opens only remote
    files).
  - *Idle*: git requests (`GitRepo` answers no repository, so the
    gutter, status, branch and dashboard branch stay empty; git
    commands say `git is not available over ssh`), `PreviewDiff`,
    `ProjectHead`, language server requests (none start).
- **One Glyph per project** (`instance.rs`): its socket key is the
  session key below, so a second `glyph ssh://<same target>` hands its
  file to the running remote Glyph, and a local and a remote Glyph of
  the same path never join.
- **Project picker in a remote Glyph**: a local project always opens
  in a new local Glyph (the switch of this Glyph acts as `NewWindow`),
  since the backend is fixed for the process. Its own project behaves
  as today.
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
  - File visits (change [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md)'s recent files
    first): remote paths are not counted, so the shared history never
    mixes a remote path with the same local one; the file picker's
    empty-query order is the walk's.
  - Picker preview (081): a closed remote file's `Request::Preview` is
    read over SFTP with the same caps (8 MiB read, the parse cap of
    change [087](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/087-preview-parse-cap-research.md)), binary and size
    messages as local; open documents preview from their rope as
    local.
  - Stale save temp listing.
- **Docs**: new `docs/architecture/remote.md` and a row in the
  architecture README; `files.md` (command line, remote read and save,
  recovery v2, session key); `concurrency.md` (connection task, remote
  jobs, askpass server); `editing-model.md` (commands, refusals in a remote Glyph);
  `ui.md` (status segment, title); `config.md` (experiment table);
  `workspace.md` (new crate); `testing.md`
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
- File operations of change 074 (create, rename, move, copy, trash)
  over SFTP, project grep over SFTP, and switching this Glyph between
  a local and a remote target in place.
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
| Prompts | The askpass server and `PromptKind::Secret` of change 069 | Without a terminal, ssh can only ask through askpass. 069 landed them first; one implementation serves both |
| Routing | Exhaustive classification of `Request` in a remote Glyph: over SFTP, in memory, refused, idle | Paths are plain `PathBuf`s, and a remote path can exist locally too (same home layout). A wildcard arm would let a feature landed later read the local file silently |
| Explorer | Browsing over SFTP (listings, directory preview, path completion); file operations refused | Listing reuses the remote readdir of the walk and keeps `:open` completion correct, which it must be anyway. Writes need their own no-replace, copy and trash semantics over SFTP: a later change |
| Git, grep, log | Idle or refused with one line | Git needs remote exec. Grep over SFTP would read the whole tree per search. The log is a local file a remote Glyph cannot open |
| Instance and switch | Socket key includes the target; a remote Glyph opens local projects in a new Glyph | Follows from one target per process. In-place switching between backends doubles the paths to test for little gain now |
| Secrets | Never stored | Maintainer: out of scope. The agent covers repeated logins |
| Stamp precision | SFTP v3 attrs (whole-second mtime, no inode or nlink) | v3 has nothing finer, and OpenSSH serves only v3. A same-second, same-size change by someone else is missed, which goes under Open risks. Hashing the remote file before every save would cost a full read |
| Hard links | Not detected (no `nlink` in v3), so rename replaces the link | No way to detect them over SFTP without remote exec. Documented in `remote.md`; revisit with exec |
| Walk | SFTP readdir with gitignore matching in Glyph | It needs no tools on the server (no `git`, `rg` or `find`) and follows the same rules as the local walk |
| Recovery format | Version 2 only for remote entries | Local files stay readable by older builds. A remote entry restored as a local path would open the wrong file, so it needs the target |
| Experiment | `ssh`, chosen by the maintainer. It is kept once open, save, reconnect and the picker hold up in daily use against real servers (one over `ProxyJump`) with no lost save | A new I/O path for every file operation should be tried before it becomes a promise |
| Dependencies | No new crate or feature | `rustix` `net` and the askpass socket already came with 069 |
| Version | Next patch, untagged | New feature behind an experiment, before 1.0 |

## Files created / modified

Created:

- `crates/glyph-remote/` (`Cargo.toml`, `src/lib.rs`, `target.rs`,
  `sftp.rs` with packets, attrs, status codes and extensions,
  `framer.rs`, `ignore_rules.rs` if matching needs glue, tests)
- `crates/glyph/src/remote.rs` and `remote/`: connection task, client
  handle, read, save, check, walk, project root
- `docs/architecture/remote.md`

Modified:

- `Cargo.toml` (member, `glyph-remote` dependency)
- `crates/glyph/src/main.rs` (argument, experiment check)
- `crates/glyph/src/app.rs` (request routing, status, title, open
  project in a remote Glyph)
- `crates/glyph/src/askpass.rs`, `git_sync.rs` (server shared with the
  connection, if it is tied to git sync now)
- `crates/glyph/src/list_dir.rs`, `preview.rs`, `instance.rs`
- `crates/glyph/src/file.rs` (decode split out, `Stamp::Remote`)
- `crates/glyph/src/disk.rs`, `walk.rs`, `recovery.rs`, `session.rs`,
  `project.rs`, `format.rs`, `lsp.rs` (remote guard)
- `crates/glyph-editor/src/commands.rs` (`exp_ssh_*`), status bar
  text
- `crates/glyph-ui/` (status segment)
- `crates/glyph-config/src/` (`EXPERIMENTS` gains `ssh`)
- `docker/dev/Dockerfile` (`openssh-client`, `openssh-sftp-server`)
- `docker/mutants.sh` (`glyph-remote` in the pure crates)
- Docs listed in the scope, `docs/roadmap.md`, `CHANGELOG.md`

## Phase A — `glyph-remote`

Target parsing and printing, SFTP v3 packet encode and decode, the
incremental framer, attrs, mapping status codes to `io::ErrorKind`,
and the extension list. No I/O. Also: experiment `ssh` registered.

## Phase B — Askpass for ssh

The 069 askpass server and prompts reached from the connection
attempt; shared with git sync if they are tied to it now.

## Phase C — Connection

Spawning ssh, the SFTP session task (pipelining, ids, limits), loss
and reconnect, the `ssh://` argument, `exp_ssh_connect` and
`exp_ssh_reconnect`, status segment, title.

## Phase D — Remote files

The decode split, read, save, focus check, `Stamp::Remote`, project
root and working directory, guards for LSP, formatter and recent
projects.

## Phase E — File picker, explorer listings and routing

The remote walk with ignore rules, batches, cap and stop flag. Remote
`ListDir`, `PreviewDir`, `ListPathDir`. The exhaustive request
classification with its refusals, the instance key and the project
picker in a remote Glyph.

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
  plain answer and a secret one, and a cancel; git sync's askpass
  tests still pass.
- Routing: in a remote Glyph each refused request gives its message
  and touches no local file (a local file at the same path stays
  unread and unchanged); explorer listings and path completion list
  the remote directory; git requests report no repository.
- Instance: local and remote roots of the same path get different
  keys; a second start on the same target joins.
- Recovery: a v2 entry is offered only to its target, v1 only to a
  local Glyph, and an unknown version is refused. Session key differs
  between local and remote roots with the same path.
- Editor: `exp_ssh_*` stay hidden with the experiment off.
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
| Requests made while connecting wait for the connection | File requests (`Open`, `Save`, `Reread`, the focus check) wait in the client; `ListFiles`, `ListDir`, `PreviewDir`, `ListPathDir` and a relative `:open` answer `connecting to <host>…` until the target is placed | They need the remote working directory and project root, which are known only once connected; holding them would leave an empty picker with no message |
| The workspace file names the target | Only its key does (`key_in` hashes the authority, a NUL and the root) | The key alone keeps remote and local workspaces apart; naming the target inside would add a field the reader never needs before 1.0 |
| The `exp_ssh_connect` prompt: a prompt with its own history | A new `PromptKind::SshTarget` with history list `ssh`, `up`/`down` browsing and no completion | The command line's completion of commands means nothing for a target |
| Refusals in the request routing | Also refused in the editor before a command runs (`git_*`, `global_search`, `grep`, `format*`), as well as in `route` | No empty picker or prompt opens for something the Glyph refuses afterwards |
| `sftp-server` in the dev image | `openssh-client`, `openssh-sftp-server` and `python3` | The askpass test needs a helper that speaks the socket protocol; Glyph's own helper mode is in `main`, which a unit test binary does not run |
| Remote walk with the local walk's rules | Ignore files read from the root down, not from the root's parents | The root is the nearest ancestor with `.git`, where git's own rules start too |
| Askpass server shared with git sync if tied to it | Used as it is: `askpass::Server` already takes any question callback | Nothing to move |

## Status

Implemented 2026-11-24 in 0.11.34 (untagged). The manual run on Locus
(a host by alias, one over `ProxyJump`, first connect with the host-key
question, a passphrase key, a password login, Wi-Fi off and on, then
save) is not done yet; it is what decides keeping the experiment.
Planned before; amended 2026-11-13 for change 081: remote paths count no
visits, previews read over SFTP. Amended 2026-11-24 for the changes
landed since: askpass and the secret prompt reused from 069; request
routing for git, grep, explorer (072–074, 082), hex view, log,
instance socket and project switch.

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
| File operations over SFTP | No-replace, copy and trash semantics need their own design | Next remote change |
| Project grep over SFTP | Reads the whole tree per search; better as `rg` with remote exec | After remote exec |
| Switching a Glyph between local and remote in place | Backend fixed per process | If asked for |
| Several targets per Glyph | Maintainer chose one target per Glyph | — |
| Secret storage | Maintainer: not part of this plan | — |
