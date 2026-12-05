# SSH

Querion reaches database servers over SSH through the system's OpenSSH
client: tunnels to a server
([database.md](database.md#ssh-tunnels)) and Docker containers on an
ssh host. Nothing is installed on the server, and Querion stores no
secrets. Opening and editing projects over SFTP, which Glyph had since
change [076](../plans/glyph/076-ssh-remote.md), left in change
[002](../plans/changes/002-database-client-trim.md).

## Targets

`querion-remote` (pure, `target.rs`) parses and prints
`ssh://[user@]host[:port][/path]`. `host` may be an `ssh_config`
alias, and an IPv6 host goes in brackets. The user and the path are
percent-decoded. `/~` and `/~/…` are relative to the remote home, and
no path means the home. `user@` and `:port` become `-l` and `-p`
(`ssh_args`). Everything else comes from `~/.ssh/config`.
`authority()` (`ssh://[user@]host[:port]`, no path) names the
connection.

A connection's `ssh` key (`querion_config::ssh_target`) takes `host`,
`user@host` or `ssh://[user@]host[:port]`, without a path. A
connection's `projects` entry is a local directory; an `ssh://` entry
is refused with `is an ssh:// target; only local directories can be
bound`.

## Askpass

`crates/querion/src/askpass.rs`, `crates/querion/src/ssh.rs`. Each ssh
attempt (a tunnel's master, a Docker lookup over ssh) starts an
askpass `Server` on `askpass-ssh-<pid>-<n>` in the user's runtime
directory (`ask_through`). ssh gets `SSH_ASKPASS` (Querion's own
binary), `SSH_ASKPASS_REQUIRE=force` and `QUERION_ASKPASS`. The helper
connects to the socket, writes the prompt and closes its write side;
the answer comes back as `OK` followed by the text, or `REFUSED`. The
server is dropped, and its socket removed, once the attempt is over.

Questions reach the editor as `Editor::database_ssh_ask`
(`crates/querion-editor/src/question.rs`, queued with the database
helper's): secret ones
(password, passphrase, PIN) as `PromptKind::Secret`, the host-key
question plain, one at a time, `esc` refusing. Answers are never kept,
so a reconnect asks again unless the agent or a key without a
passphrase covers it. ssh older than 8.4 ignores
`SSH_ASKPASS_REQUIRE`; when it tries to read a terminal the failure
says `ssh cannot ask here; it needs OpenSSH 8.4 or newer`.

`read_stderr` logs ssh's stderr at `debug` and keeps its last line;
`ssh_failure` turns it into the one-line reason a connection failed.

## Host completion

`tab` / `S-tab` in the connection form's `ssh` row complete the host
part of `ssh://[user@]host` or `[user@]host` with the prompt's
completion (`Prompt::complete_after`: the common prefix first, then
each match in turn), starting after `ssh://` or after the `@`
(`crates/querion-editor/src/ssh_hosts.rs`). Once a `/`, `:` or `]`
follows the host, `tab` does nothing: the port is not completed.

The candidates (`Editor::ssh_host_candidates`) are the config's hosts,
IPv6 addresses left out. Opening the row pushes
`Request::SshHosts { seq }`; a blocking job reads `~/.ssh/config`,
then `/etc/ssh/ssh_config` (`crates/querion/src/ssh/config.rs`), and
answers `Editor::set_ssh_hosts`, which keeps only the newest answer
while its prompt is open.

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
