# Change 181 Implementation Plan — Database credentials (S52)

Where a connection's password comes from, before any networked engine
exists: the engines' own password files, the desktop keyring when the
user turns it on, else a question in the minibuffer. No Glyph file ever
holds a password.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on changes [078](078-phase-6-databases.md),
[180](180-database-helper.md) and [069](069-git-sync.md) (the secret
prompt), [editing-model.md](../../architecture/editing-model.md#prompt).

## Scope recap

In scope:

- **Order** for a session that needs a password: the password files,
  the keyring (when on), the prompt. A password the server refuses is
  never tried twice: the next source is asked, the prompt last, at most
  three prompts per open.
- **Password files**, read by the helper:
  - `~/.pgpass` or `$PGPASSFILE`, the libpq rules: `host:port:db:user:
    password`, `*` fields, `\:` and `\\` escapes, first match wins,
    `localhost` also for a Unix socket. A file readable by group or
    others is ignored with a notice, as libpq does.
  - `~/.my.cnf`, `[client]` and `[mysql]` `password` only (quotes,
    escapes, `#` and `;` comments). `!include` lines are not followed.
    As the `mysql` client does, a file others can write is ignored; one
    others can only read is used, with a notice to `chmod 600` it.
- **Keyring** (Secret Service over D-Bus, in the helper): looked up and
  stored only with `keyring = true` on the connection (key added by
  182). An item is labelled `Glyph: <connection>` with the attributes
  `application=glyph`, `engine`, `host`, `port`, `user`, `ssh` (empty
  without a tunnel), so `127.0.0.1` behind two ssh hosts is two items. A locked
  collection asks through the desktop's own prompt. No service: one
  notice per run, then the prompt.
- **Saving**: after a prompted password was accepted by the server, and
  only with `keyring = true`, `y/n` asks `keep the password of <name> in
  the keyring?`. The question never shows the password.
- **Protocol**: `Secret { ask, session, prompt }` from the helper,
  `Answer { ask, answer }` to it (none when `esc` refuses), `Keep { ask,
  … }`. `Debug` of an answer prints `Answer(..)`; buffers holding one
  are `Zeroizing` on both sides.
- **Prompt**: `PromptKind::Secret` through the question queue git and
  ssh use, label `password for <user>@<connection>: `. Questions of a
  closed session are dropped.
- **In memory**: the helper keeps a session's password while the
  session lives (reconnect after a drop, `KILL QUERY` connections), `Zeroizing`,
  dropped on close. Glyph keeps none.
- **Commands**: `database_forget_password` (picker of the keyring
  items Glyph stored; `y/n`).
- **Keys**: 078's table.

Out of scope: git's and ssh's credentials, client certificates (182),
`~/.mylogin.cnf`, `pg_service.conf`, Kerberos, a `password-command`.

## Sources of truth

- libpq "The Password File"; MySQL "Using Option Files".
- freedesktop.org Secret Service API; `secret-service` 6.0.0 source
  (features `rt-default`, `crypto-rust`).
- `crates/glyph-editor/src/git_sync.rs` (`Answer`, question queue),
  `prompt.rs` (`PromptKind::Secret`), `crates/glyph/src/askpass.rs`
  (`wipe`).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Scope of the store | Databases only | git has credential helpers and ssh has its agent, both better than a Glyph copy; database clients have neither. 078 left this to this plan |
| Where it is resolved | In the helper | A password from a file or the keyring never enters the editor process; only typed ones do, as for git and ssh |
| Keyring | Off unless the connection says so | 078: kept only when the user turns it on |
| Keyring client | `secret-service` 6.0.0 (MIT or Apache-2.0) with `rt-default`, on a thread of its own in the helper | Finds, unlocks and stores items and tells "none" from "no service". `secret-tool` is one more program to install and gives the same exit code for both. Cost: `zbus` and its tree in the helper; `async-io` is already in the lock through `smol` |
| Wiping | `zeroize` 1.9.2 (MIT or Apache-2.0) for every secret buffer of the protocol and helper | Guaranteed not to be optimised away; `unsafe_code = deny` rules out volatile writes of our own, and askpass's `black_box` is only a hint. Copies inside the drivers stay out of reach |
| Password file parsers | Own | `rust-ini` does not follow MySQL's quoting, escapes and repeated-key rules; no maintained `.pgpass` crate exists |
| `oo7` | Not taken | Pulls `ashpd`, portals and a file backend a connection password does not need |
| Loose file modes | Each client's own rule, with a notice | A file `psql` or `mysql` takes works here too; refusing more would not make the file any safer |
| Through a tunnel | `.pgpass` is not consulted for a loopback `host` behind `ssh` (188) | Its entries for `localhost` are meant for this machine's server; sending that password to another machine's would leak it |
| Refused password | Falls to the next source | A stale `.pgpass` entry would otherwise lock the user out of the prompt |
| Experiment or core | Core (maintainer, 2026-11-24) | As all of phase 6 (078) |
| Version bump | Next patch, untagged | New feature, backwards compatible, before 1.0 |

## Files created / modified

Created: `crates/glyph-db/src/secret.rs`, `secret/pgpass.rs`,
`secret/my_cnf.rs`, `secret/keyring.rs`.

Modified: `Cargo.toml`, `Cargo.lock`, `deny.toml` if a license or ban
check needs it, `crates/glyph-db-protocol/src/message.rs`,
`crates/glyph-db/src/` (`main.rs`, `session.rs`),
`crates/glyph-editor/src/` (`database.rs`, `git_sync.rs`, `prompt.rs`,
`commands.rs`), `crates/glyph/src/database.rs`, `docs/architecture/`
(`database.md`, `editing-model.md`, `workspace.md`, `testing.md`),
`crates/glyph-config/src/default_keymap.toml`, `docs/keymap.md`,
`docs/roadmap.md`, `CHANGELOG.md`.

## Phase A — Files

1. `.pgpass` and `.my.cnf` parsers as pure functions over bytes, the
   mode check, the notices.

## Phase B — Prompt

1. Protocol messages, the resolving order behind a trait with a fake
   engine in tests, the question queue in the editor, wiping.

## Phase C — Keyring

1. Lookup, store, list, delete behind a trait; the `y/n` question;
   `database_forget_password`.
2. Docs, changelog, version, roadmap, status.

## Tests

- `.pgpass`: wildcards, escapes, comments, first match, missing fields,
  socket host, `$PGPASSFILE`, modes 0600, 0640, 0644, not a regular
  file. `.my.cnf`: modes 0600, 0644 (notice), 0666 (ignored); sections, quotes, escapes, comments, last value wins.
  `proptest`: parsers never panic on random bytes.
- Order: each source alone; a refused one falls through; three refusals
  end with the server's error; `esc` ends the open with `cancelled`;
  a session closed while its question is queued drops it.
- Nothing leaks: `Debug` of every message with an answer, the helper's
  stderr and Glyph's log at `trace` hold no password (a test opens with
  a marker password and searches them); history and registers unchanged.
- Keyring with a fake service; one test against a private
  `dbus-daemon` is not part of `make ci` (the image has no service).
- `make ci`.

## Definition of done

- With a fake engine asking for a password, every source works in the
  order above and nothing of the password is written anywhere.
- Version, changelog (under **Added**), docs, roadmap row and status
  filled, `make ci` passes.

## Open risks to watch during implementation

- 182 is the first real engine; the fake must refuse and accept as
  PostgreSQL does, else the fallback order is proven late.
- `zeroize` covers our buffers only; the docs do not claim more.
- `zbus` brings the largest tree of the helper; its size and build time
  go into Status.
- Checked by hand: one run against a real keyring (GNOME Keyring or
  KeePassXC) on the host.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `zbus` on `async-io`, already in the lock | `zbus` 6.5.0 on `zruntime`, a small runtime of its own; 40 packages | `secret-service` 6.0.0 moved to `zbus` 6, which left `async-io`. Helper only; no duplicate version, `cargo deny` passes |
| Label `password for <user>@<connection>: ` | `refused; ` before it once a password was refused | Being asked again without a reason reads as a bug |
| A notice for each ignored file | All notices of an open as one, after it opened, or as the hint of its failure | Opening a prompt clears the message, so one sent before it is never seen |
| Not said: a server that wants no password | Tried without one before the first prompt, when no source had one | Trust and peer authentication would ask for nothing |
| `Keep { ask, … }` | `Keep { ask, session }` to Glyph, `Kept { ask, keep }` back; `Passwords`, `Forget`, `Forgotten`, `KeyringFailed` for the picker | The plan names no messages for listing and deleting |
| Answers as JSON strings | Hexadecimal | `serde_json` unescapes into a buffer of its own, which is not wiped |
| `framer.rs` untouched | `encode_wiped`, `Framer::wiping` | Frames and the read buffer hold the answer |
| `localhost` also for a Unix socket | For the three default socket directories | libpq's rule is its own default directory, which differs between builds |
| `.pgpass` readable by group or others ignored | Any access by them | libpq's check |
| `.pgpass` not read for a loopback host behind ssh | Nor for a socket or no host | Both match its `localhost` lines |
| The question queue as it was | A question's prompt is known by its id; the next one waits while another window shows one | With two windows a second question took the first one's answer, so a password could have gone to the wrong asker |
| `line.rs` untouched | Its wipe uses `zeroize`; the copy made for input method text is wiped | The prompt's buffer holds the password |
| An engine uses it | `expect(dead_code)` on the entry points outside tests | 182 is the first engine; the fake one is in the tests |

## Status

Planned 2026-11-24, done 2026-11-25, version 0.11.43. `make ci` passes:
3553 tests, 4 skipped. One was slow, `file::tests::read_then_save_round_trips`
(over 60 s, code this change does not touch).

Measured: the debug `glyph-db` went from 8.2 to 14.1 MB, its first build
with the new packages took 24 s.

The ignored keyring test (store, find, replace, list, delete) passed
against GNOME Keyring in a throwaway dev container with its own
`dbus-run-session`. Open: the run by hand against a keyring on the host,
the desktop's unlock prompt included, and KeePassXC; `make pkg` and
`make release` were not run; not tried in a window.

| Deferred | Why | Where it would go |
|---|---|---|
| `password-command` per connection (`pass`, `op`) | Not asked for | Later change if asked |
| `~/.mylogin.cnf`, `pg_service.conf`, Kerberos | Rare for this use | Later changes if asked |
