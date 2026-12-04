# Remote projects over SSH

Since change [076](../plans/glyph/076-ssh-remote.md), core since
change [197](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/197-hex-ssh-core.md). A Querion
started on `ssh://[user@]host[:port][/path]` works on that host's files
over SFTP, through the system's OpenSSH client. One Querion serves one target, local or one host, for its whole life. Nothing is
installed on the server, and Querion stores no secrets.

## Targets

`querion-remote` (pure, `target.rs`) parses and prints targets. `host`
may be an `ssh_config` alias, and an IPv6 host goes in brackets. The
user and the path are percent-decoded. `/~` and `/~/…` are relative to
the remote home, and no path means the home. `user@` and `:port`
become `-l` and `-p`. Everything else comes from `~/.ssh/config`.
`authority()` (`ssh://[user@]host[:port]`, no path) keys sessions,
recovery entries and the instance socket.

Starting:

- `querion [--] ssh://…` ([files.md](files.md#command-line)).
- `ssh_connect` (`space O`): a prompt with `ssh://` already typed and
  its own history (picker history list `ssh`). It starts a new Querion on the
  target the way the project picker starts one (activation token, the
  `--` argument). `tab` completes the host (see
  [Host completion](#host-completion)).
- A recent remote project, picked in the project picker or on the
  dashboard (see [Recent remote projects](#recent-remote-projects)).

The window opens at once. The connection and the place of the target
come after it (see [Start-up](#start-up)).

## Connection

`crates/querion/src/remote/client.rs`. The process is
`ssh -s -T -o ConnectTimeout=15 -o ServerAliveInterval=15
-o ServerAliveCountMax=3 [-l user] [-p port] -- host sftp`, with piped
stdin, stdout and stderr and its own process group (in the LSP
`Groups`, so it is killed with the others on a crash). `Spawn` holds
the program and its arguments; the tests use it to run a plain
`sftp-server` in place of ssh.

- SFTP v3: `init` / `version`, then the extensions the server offers.
  The client uses `posix-rename@openssh.com`, `fsync@openssh.com` and
  `limits@openssh.com`: read and write sizes, capped to what one
  packet holds (`MAX_PACKET`, 4 MiB, which the framer also refuses
  above), and 32 KiB without the extension. The home is
  `realpath(".")`.
- `Session`: any thread sends, and the `querion-sftp` reader thread hands
  each reply to its request by id. At most `IN_FLIGHT` (64) requests
  are out per connection, and a sender waits for a free slot. Every
  call blocks, so callers are blocking jobs.
  `querion-ssh-stderr` logs ssh's stderr at `debug` and keeps its last
  line.
- **Loss**: ssh exits, a write fails, or the stream breaks. Every
  waiting request fails with `connection to <host> lost`, once, and the
  client reports `State::Lost`. A session dropped on purpose reports
  nothing.
- **`Client`**: `Idle { retry, error }`, `Connecting` or `Up`. Requests
  made while connecting wait for it. After a loss, the next request
  connects again (`retry`). A failed connect does not retry: every
  request gets the error until `ssh_reconnect` (`space R`,
  `allow_retry`).
  Retrying once, not in a loop, keeps a password login from asking
  over and over.
- **Not answering** (change [192](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/192-activity-loader.md)):
  `Session` keeps since when requests are out and when bytes last came
  (atomics). Requests out and nothing received for 5 s (`SILENCE`) makes
  `Client::silent_since` answer, read on the loader's tick only: no
  timer, no probe. The loader and the status bar's host segment say
  `<host> is not answering  12s` in `diagnostic-warning` until the next
  packet; ssh's own keep-alive still decides about the loss.
- One-line errors: `<program> not found`, `cannot connect to <host>:
  <ssh's last line>`, `<host> has no sftp subsystem`, and, when ssh
  tried to read a terminal, `… ssh cannot ask here; it needs OpenSSH
  8.4 or newer` (older ssh ignores `SSH_ASKPASS_REQUIRE`).

**Askpass**: each connect attempt starts an askpass `Server` of
[git sync](git.md#push-pull-and-fetch) (`askpass.rs`, unchanged
protocol) on `askpass-ssh-<pid>-<n>`. ssh gets `SSH_ASKPASS` (Querion's
own binary), `SSH_ASKPASS_REQUIRE=force` and `QUERION_ASKPASS`. The
server is dropped, and its socket removed, once the hello is over.
Questions reach the editor as `Editor::ssh_ask` and are queued with
git sync's: secret ones (password, passphrase, PIN) as
`PromptKind::Secret`, the host-key question plain. The answer goes
back as `Request::RemoteAnswer`, and `esc` refuses it. When the attempt
ends (connected, lost or failed), `ssh_questions_end` drops questions
still waiting and closes the open one. Answers are never kept, so a
reconnect asks again unless the agent or a key without a passphrase
covers it.

Database tunnels (change [188](../plans/glyph/188-database-ssh-tunnel.md),
[database.md](database.md#ssh-tunnels)) share `ask_through`,
`read_stderr` and `ssh_failure` with this client, but run a master of
their own: this connection has no `ControlMaster` to forward through.
In a remote Querion a connection's tunnel starts from this machine, as in
a local one; its `ssh` is the connection's own.

## Backend

`crates/querion/src/remote.rs`: `Backend::Local` or `Backend::Remote`,
fixed per process and cloned into every file job. Document paths stay
plain `PathBuf`s. In a remote Querion they are paths on the host.

| Operation | Remote |
|---|---|
| Read (`Open`, `Reread`, hex, restore, preview) | `stat` (a non-regular file is `not a regular file`), `open`, `fstat`, pipelined `read`s into memory, then `file::decode`, the decoder local reads use (BOM, binary by NUL in the head, invalid UTF-8 read-only, hex cap). A missing file is `NotFound`, which opens empty as locally. No stale-temp scan |
| Save | The local steps over SFTP: `realpath` (symlinks followed; a new file is its parent's realpath plus the name), stamp compare (`SaveError::Changed`), temp `.<name>.querion-<pid>-<n>` with `CREAT\|EXCL` (`0600` for an existing file, `0666` for a new one, the server's umask applying), BOM and chunks pipelined, `fsetstat` owner and group, then the group alone, then the mode, `fsync@openssh.com`, close, `posix-rename@openssh.com`, `stat` for the new stamp. An error before the rename removes the temp. A directory that refuses the temp (`PermissionDenied`), or a server without or refusing `posix-rename`, gets the file written in place (`TRUNC`), the text written to a temp copy first when the directory allows one, as locally |
| Stamp | `Stamp::Remote { len, mtime, uid_gid, mode }` from SFTP v3 attrs, whole-second mtime. Never equal to a local stamp |
| Focus check | `Backend::stamps`: one pipelined `stat` per open document, then the local reload rules ([files.md](files.md#changes-on-disk)) |
| File picker | `remote/walk.rs`: `readdir` with up to `DIRS` (16) directories listed at once, the local walk's rules (hidden entries left out, symlinked directories not followed, `.gitignore`, `.ignore`, `.git/info/exclude` and `~/.config/git/ignore` of the host, read over SFTP and matched with `ignore::gitignore`). `FILE_CAP`, batches, `BATCH_TIME` and the stop flag as locally. Each directory is in name order, and directories come in the order their listings arrive |
| Explorer, path completion | `remote::walk::dir_entries` and `Backend::read_dir`: the same entries, kinds, links and sort as `list_dir::entries` and `path_entries` |
| Project root | The nearest ancestor holding `.git`, pipelined `stat`s |

## Start-up

`main.rs` skips the local instance claim, the local project root and
the local workspace. `app::ssh` then:

1. `Backend::place` on a worker (this connects): the target path
   against the home, a directory as the working directory, a file
   (existing or not) opened in its directory, and the project root.
2. `instance::claim_on` with the authority: a Querion already running on
   the same target and root takes the file and this one quits.
   Local and remote Querions of the same path never join.
3. The editor's directories set, the session files switched to the
   root on the target (`Files::on_target`), and the workspace restored
   or the file opened.

The loader says `connecting to <host>` (a guard in `Client::connect`,
so also for a reconnect), then `opening <path> on <host>` until the
project is entered; the dashboard's project line shows the connection
or why it failed until then ([ui.md](ui.md#loader), change 192).

Until the place is known, the explorer and the file picker wait:
`Editor::set_remote_placed` lists them with the real directories, and
a failed connect (`remote_place_failed`) ends both with its reason, as
does opening one when nothing connects any more. A relative `:open`
says `connecting to <host>…`. `~` is the remote home, and a relative path is relative
to the remote working directory.

## Routing

`app/ssh.rs` `route` classifies every `Request` with no wildcard arm,
so a new variant needs a decision before it can reach the local file
system with a remote path:

- **Over the backend**: `Open`, `Reread`, `Save`, `Recover`,
  `ScanRecovery`, `Preview`, and, once placed, `ListFiles`, `ListDir`,
  `PreviewDir`, `ListPathDir`.
- **Unchanged**: in-memory work (`FindAll`, `IndexWords`, `Parse`,
  `RankPicker`, …), windows, clipboard, themes, the local config,
  `OpenUrl`, `CopyLocation`, `ProfileReport`, and the LSP document
  requests, which find no server.
- **Refused with one line**: `Grep` (`project search is not available
  over ssh`), `FileOp` and `ResolveFileOps` (`file operations are not
  available over ssh`), `Format` (`formatting is not available over
  ssh`), `DatabaseOpen` (`sqlite files are not available over ssh`), `OpenLog` (`the log is at <local path>`).
- **Dropped**: `LanguageServer` (logged once at `info`: no language
  servers start over ssh), every git request, `ProjectHead` and
  `PreviewDiff`. The gutter, git status, branch and dashboard branch
  stay empty.

The editor refuses first where it can (`Editor::refused_remotely`):
`git_*` commands say `git is not available over ssh`, and
`global_search`, `grep`, `format*` and `database_open` give the
messages above, so no
empty picker opens. `OpenProject` of a local project always starts a
new local Querion in a remote one, since the backend cannot change in
place. File visits are not counted (`note_visit`), so the shared
history never mixes a remote path with the same local one. `SshHosts`
reads the local ssh config, as in a local Querion.

## Recent remote projects

Since change [177](../plans/glyph/177-recent-remote-projects.md).
A remote Querion records its project in the shared recent projects
([files.md](files.md#sessions)) as a local one does, keyed by
`ProjectAt { target: Some(authority), root }`: a local `/srv/app` and
`/srv/app` on two hosts are three entries. It records when a document
with a path opens under the place's root (`Backend::place` already
found `.git` on the host), the root being neither empty, `/` nor the
remote home (`project::under_root`). A Querion on a host's home with no
project records nothing.

- **Shown**: in the project picker (`space o`) and the dashboard's
  recent projects, mixed with local ones by time, labelled with the
  target `querion` takes (`Target::with_path(Absolute(root))`, so
  `ssh://me@box:2222/srv/a%20b`) after `Icon::Remote`
  ([ui.md](ui.md#icons)). A remote Querion leaves out its own entry
  (`Editor::current_project_at`), not the local one of the same path.
- **Opening** (`project::remote_opening`): a Querion's own entry, same
  authority and root, behaves as a local Querion's own project (`ret`
  closes the dashboard, `C-o` opens a linked window). Any other remote
  entry goes through `ssh_connect` with its target, for `ret` and
  `C-o` alike, and the Querion it was picked in stays. A Querion already
  running on that target and root takes the start over and the new
  one quits (see [Start-up](#start-up)).
- **Never checked**: remote entries are not hidden at start or dropped
  when picked because a path is missing locally or a host is down.
  `A-d` in the picker forgets one, as a local one.

## Host completion

`tab` / `S-tab` in the `ssh_connect` prompt complete the host part
of `ssh://[user@]host` with the prompt's completion
(`Prompt::complete_after`: the common prefix first, then each match in
turn), starting after `ssh://` or after the `@` (`remote::host_start`).
Once a `/`, `:` or `]` follows the host, `tab` does nothing: the path
needs a connection and the port is not completed.

The candidates (`Editor::ssh_host_candidates`) are the config's hosts,
the hosts of the recent remote projects shown and those of the
prompt's history, IPv6 addresses left out. Opening the prompt pushes
`Request::SshHosts { seq }`; a blocking job (`app/ssh.rs`
`read_ssh_hosts`) reads `~/.ssh/config`, then `/etc/ssh/ssh_config`
(`crates/querion/src/remote/ssh_config.rs`), and answers
`Editor::set_ssh_hosts`, which keeps only the newest answer while its
prompt is open. Before the answer `tab` completes from recent and
typed hosts.

`querion_remote::ssh_config::parse` reads one file as `ssh_config(5)`:
keywords case-insensitive, arguments after whitespace or one `=`,
double quotes, `#` comments. `Host` patterns without `*`, `?` or a
leading `!` are hosts, inside `Match` blocks too. `Include` arguments
have `~` expanded, relative ones are taken from `~/.ssh` or `/etc/ssh`
by the file chain they came from, and each path component is a glob
(`globset`, sorted, a leading `.` only matched by a `.`, as glob(3)),
up to 16 levels deep (`READCONF_MAX_DEPTH`). A missing file gives
nothing; an unreadable file or a bad pattern is logged at `debug` and
skipped, with no message.

## Status, sessions, recovery

- Status bar: the host on the right of the focused view, dimmed
  (`status-inactive-foreground`); `connecting to <host>…` while
  connecting, `<host> disconnected` in `diagnostic-error` while down,
  `<host> is not answering  12s` in `diagnostic-warning`
  ([ui.md](ui.md#components)). The window title is `<project> — Querion — <host>`,
  `Querion — <host>` until the project is known or when the root is the
  host's home directory; every window is retitled once the root is
  found (change [218](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/218-project-name-in-status-bar.md)).
  After a reconnect the message is `connected to <host>` and a focus
  check runs.
- Sessions: `session::key_in(Some(authority), root)` hashes the
  authority, a NUL and the root, so a remote root never shares a
  workspace or instance socket with a local one of the same path
  ([files.md](files.md#sessions)). History and recent projects stay
  shared and local; recent projects key remote entries by authority
  (see [Recent remote projects](#recent-remote-projects)).
- Crash recovery: entries of a remote Querion are written as
  `querion-recovery 2` with a `target ssh://…` line after `path`
  ([files.md](files.md#crash-recovery)). Local ones stay version 1, so
  older builds still read them. `scan_on` offers each Querion only the
  entries of its own target, and an unknown version is refused and
  left alone. Restoring reads the base from the remote path.

## Limits

- SFTP v3 has whole-second mtimes and no inode or `nlink`. A change by
  someone else in the same second and of the same size is not seen,
  and a hard link is replaced by the rename rather than written
  through.
- The whole file is in memory once before decoding.
- No git, language servers, formatters, project search or file
  operations on the server: they need command execution, which comes
  with `ControlMaster` multiplexing in a later change.
- No stale save temp listing remotely (the `/proc/<pid>` check means
  nothing across hosts).
- The remote walk reads ignore files from the root down, not from the
  root's parents.
