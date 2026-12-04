# Change 069 Implementation Plan — Push, pull, fetch (S48, experiment `git`)

Sync with remotes without a terminal: `exp_git_push`, `exp_git_pull`
and `exp_git_fetch` run in the background with progress in the status
line. When git or ssh needs a password, passphrase or a host-key
answer, Glyph asks in the minibuffer (masked for secrets), by acting
as git's and ssh's askpass program. Pull only fast-forwards, so it
never merges by surprise. Part of the experiment `git`
([067](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/067-git-status-picker.md), [055](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/055-phase-5-git.md)).

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [056](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/056-git-backend.md),
[editing-model.md](../../architecture/editing-model.md#prompt),
[files.md](../../architecture/files.md#changes-on-disk),
[concurrency.md](../../architecture/concurrency.md).

## Scope recap

In scope:

- **Commands**, one sync at a time per repository (a second gives
  `<push> is running`):
  - `exp_git_fetch`: `git fetch --prune --progress` for all remotes of
    the current branch's remote (`--all` when the branch has none).
  - `exp_git_pull`: `git pull --ff-only --progress`. Diverged: `cannot
    fast-forward: the branch and <upstream> diverged`; no upstream:
    `no upstream for <branch>`. Modified (unsaved) documents in the
    repository: refused with `save or close modified files first`, so
    the pull never fights unsaved text.
  - `exp_git_push`: `git push --progress`. No upstream: a picker of
    the remotes (just one: used at once), rows as change
    [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md)'s cells (name matched, URL `Dim`
    fill), `ret` alone in its action table, no preview, not resumed
    (it belongs to one push) and `git push -u <remote>
    <branch>`. Rejected (non-fast-forward): `push rejected: pull
    first`. Detached HEAD: `not on a branch`.
- **Progress**: stderr read as it comes (`\r`-separated lines); the
  last `<phase>: NN%` shown as the message `fetch: receiving objects
  45%`, at most every 100 ms; the end message `fetched`, `pulled N
  commits`, `pushed to <remote>/<branch>`, `already up to date`, or
  `<cmd> failed: <first error line>` with the rest logged.
- **No timeout**; `exp_git_cancel` (and `C-c` while a credential prompt
  is open) kills the process group: message `<cmd> cancelled`.
- **Askpass**:
  - The Glyph binary doubles as the helper: started with
    `GLYPH_ASKPASS=<socket path>` in its environment and the prompt as
    its argument, it connects to the socket, sends the prompt, prints
    the answer it gets back with a newline and exits 0, or exits 1 when
    the answer is a cancel. It starts no window and reads no config.
  - The running Glyph creates the socket per sync job in
    `$XDG_RUNTIME_DIR/glyph/askpass-<pid>-<n>` (directory `0700`,
    socket `0600`), passes `GIT_ASKPASS`, `SSH_ASKPASS` (its own path),
    `SSH_ASKPASS_REQUIRE=force` and `GLYPH_ASKPASS`, and removes the
    socket when the job ends. Only connections from the same user are
    answered (`SO_PEERCRED`).
  - Each request opens a prompt: secret kind (masked input, never in
    history or registers) when the prompt names a password, passphrase,
    PIN or token, else plain (username, host-key `yes/no`). `esc`
    cancels.
  - Credential helpers (`git config credential.helper`) still run
    first, as git always does, so stored credentials never prompt.
- **Prompt**: new `PromptKind::Secret` drawing `•` per char; its text
  is cleared from memory (overwritten) when the prompt closes.
- **After pull and fetch**: the disk check of open documents runs (as
  on focus gain, files.md), so pulled files reload; bases refresh; an
  open git log refreshes.
- **Docs**: `editing-model.md` (prompt kinds, commands), `git.md`
  (askpass, socket, env), `concurrency.md` (sync jobs),
  `CHANGELOG.md`.

Out of scope:

- Force push (with or without lease), push of tags, pull with merge or
  rebase, choosing a remote or refspec beyond the upstream picker.
- Credential storage by Glyph.

## Sources of truth

- `git-push(1)`, `git-pull(1)` (`--ff-only`), `git-fetch(1)`,
  `gitcredentials(7)` (`GIT_ASKPASS`), `ssh(1)` (`SSH_ASKPASS`,
  `SSH_ASKPASS_REQUIRE`), `unix(7)` (`SO_PEERCRED`).
- VS Code's git askpass (editor as helper over a socket): prior art.
- Change 022 (prompt), 052 (`current_exe`, process start).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Credentials | Glyph as askpass helper over a per-job socket | Works for https and ssh without a terminal; no helper binary to install; the secret never touches disk |
| Pull | `--ff-only` | Never an unexpected merge; diverged branches are told plainly |
| Unsaved documents on pull | Refused | Reload rules would otherwise mark them changed on disk and invite a conflicting save |
| Push without upstream | Pick a remote, push `-u` | First push of a new branch is common and has no other way without a terminal |
| Secret prompt | Masked, not in history | Basic secret hygiene |
| Version bump | Patch, `0.3.21`, untagged | Experiment work |

## Files created / modified

Created:

- `crates/glyph/src/askpass.rs` (helper mode and socket server)
- `docs/plans/changes/069-git-sync.md` (this file)

Modified:

- `crates/glyph/src/main.rs` (helper mode before anything else),
  `git.rs`, `app.rs`, `disk.rs`
- `crates/glyph-git/src/` (push, pull, fetch args, progress and
  result parsing, remotes)
- `crates/glyph-editor/src/prompt.rs` (`Secret`), `commands.rs`,
  `request.rs`, `picker/` and `pickers.rs` (the remotes kind, its
  cells and action)
- `crates/glyph-ui/src/minibuffer.rs` (masked input)
- `Cargo.toml` (version), `Cargo.lock`
- `docs/architecture/editing-model.md`, `git.md`, `concurrency.md`,
  `docs/roadmap.md`, `CHANGELOG.md`

## Phase A — Sync jobs

1. Commands, args, progress parsing, results, cancel.
2. Pull and fetch follow-ups (disk check, refresh).

## Phase B — Askpass

1. Helper mode in `main`; socket server per job; peer check.
2. Secret prompt; classification of prompts.
3. Docs, changelog, version, roadmap, plan status.

## Tests

- Progress and result parsing from recorded git output.
- Prompt classification: git's `Password for 'https://…':`, `Username
  for`, ssh's `Enter passphrase for key`, host-key question.
- Helper: round trip over a socket; cancel exits 1; wrong peer refused.
- Binary with local bare remotes in a temporary dir: fetch, pull
  fast-forward, pull diverged refused, push, push without upstream,
  rejected push, unsaved document refuses pull.
- https credential flow with a scripted `GIT_ASKPASS` round trip (no
  network): a local `git credential` test helper absent, so askpass is
  asked.
- `make ci`.

## Definition of done

- Push, pull and fetch work as above with credential prompts in the
  minibuffer.
- Version `0.3.21`, `CHANGELOG.md` `## [0.3.21] - <date> (untagged)`
  under **Added**: "**Experimental:** `exp_git_push`, `exp_git_pull`
  (fast-forward only) and `exp_git_fetch`, with password and
  passphrase prompts in the minibuffer."
- Docs updated, roadmap row and plan status filled, `make ci` passes.

## Open risks to watch during implementation

- `SSH_ASKPASS_REQUIRE` needs OpenSSH 8.4 or newer; older ones ignore
  it without a terminal-less `DISPLAY`; documented in `git.md`.
- A helper started while this Glyph quits finds no socket and exits 1;
  the job is already killed with the process group.
- The masked text lives in a `String`; overwrite on close is best
  effort (moves may leave copies), stated in `git.md`.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Version `0.3.21` | `0.5.10` | The plan predates the 0.4 and 0.5 releases; one patch step from 0.5.9 |
| `PromptKind::Secret` drawing `•` per char | Nothing of the input drawn, a lock (`cod-lock`, `[hidden]` without icons) before the label, the caret after it | The maintainer asked during the change for the terminal's way |
| One new kind, `PromptKind::Secret` | Also `PromptKind::Answer` for plain questions | A username or host-key answer goes to askpass too, not to the `:` line |
| `git pull --ff-only --progress` | `git pull --no-rebase --ff-only --progress` | A configured `pull.rebase` would otherwise rebase |
| Sockets in `$XDG_RUNTIME_DIR/glyph` | Else `<temp dir>/glyph-<uid>`, checked to be this user's directory | `XDG_RUNTIME_DIR` is not always set |
| `Cargo.toml` (version) | Also `rustix` feature `net` | `SO_PEERCRED` for the peer check; std's is unstable |
| — | `SYNC_ENV`: `GIT_TERMINAL_PROMPT=0`, `LC_ALL=C` | The stderr parsing (diverged, rejected, up to date) needs git's English; hooks run in that locale |
| — | Message `<cmd>…` when a sync starts | A small push shows no progress; without it nothing tells it runs |
| Detached HEAD: `not on a branch` for push | Also for pull; fetch then fetches every remote | Pull has no branch to update either |
| `exp_git_cancel` | Stops every running sync; `nothing to cancel` without one | Syncs of several repositories may run |
| `<cmd> failed: <first error line>` | Its `fatal:` / `error:` / `!` prefix cut | The message names the command already |
| — | A question waits while a picker or the explorer is open, and goes back first in line when a prompt or picker takes the minibuffer | Typing meant for a picker must not land in a password; a question replaced unanswered would leave git waiting |
| — | `backspace` on an empty question does nothing; `Answer` carries the text with a redacted `Debug` and is overwritten when dropped | An empty answer is valid; the secret must not reach a log |
| `disk.rs` modified | Not modified: the after-sync check is `App::check_files`, as after a commit | Same follow-up as change 068 |
| Binary tests of the helper | Helper and server tested in-process; the credential flow with a scripted `GIT_ASKPASS` against a loopback HTTP `401` server | A unit test has no built `glyph` to start; a new test binary would undo change 084 |

## Status

Planned 2026-11-07. Amended 2026-11-13 for change 081: the remotes
picker's rows as cells, its action table.
Implemented 2026-11-14, 0.5.10 (untagged). Tests: 7 `glyph-git`
unit tests (args, upstream and remotes parsing, progress, error lines,
prompt kinds), 6 askpass tests (answer, refusal, other user's peer,
stopped server, unanswered question, socket dir), 13 job tests on
local bare remotes (fetch, prune and `--all`, pull fast-forward and
count, diverged pull with `pull.rebase`, unsaved document, no upstream
and detached, push and up to date, rejected push, first push to the
only remote, the remotes list and a chosen remote, no remote, one sync
per repository, the credential flow, cancel of a hanging fetch and
before git starts), 13 editor tests, 1 minibuffer test. `make ci`:
fmt, clippy, nextest (2197 of 2197), doc tests and `cargo deny` pass.

| Deferred | Why | Where it would go |
|---|---|---|
| Force push with lease | Dangerous, not asked for | Later change if asked |
| Pull with rebase or merge | `--ff-only` covers the safe case | Later change if asked |
