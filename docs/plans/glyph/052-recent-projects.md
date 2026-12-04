# Change 052 Implementation Plan — Recent projects

Glyph remembers the projects it worked in, across runs and instances,
and lets the user open one again: a picker of recent projects, newest
first. Choosing one starts Glyph in that project's directory as a new
process, which gets the focus; a Glyph that has no file open replaces
itself with it. This is the data and the action the start dashboard
(change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md)) shows, and it is useful without
it.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [files.md](../../architecture/files.md#sessions) (state dir,
atomic writes, the session `Saver`, `path_text`),
[editing-model.md](../../architecture/editing-model.md) (pickers,
requests), change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md) (project root, history merge)
and change [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md) (picker kinds and targets).

## Scope recap

In scope:

- **What a project is:** a directory Glyph worked in, recorded when a
  document with a path opens (start-up file, `:open`, pickers,
  restored session):
  - the file's nearest ancestor holding `.git`, if any;
  - else the session's project root (`walk::project_root` of the
    working dir) when the file lies under it and the root is neither
    `/` nor `$HOME`.
  - A file outside both (`/etc/hosts` from `$HOME`) records nothing.
- **State file** `<state dir>/projects.json`, mode `0600`, dir `0700`,
  JSON: `{"version": 1, "projects": [{"root": …, "last-used": …}]}`,
  roots encoded with `path_text` like every saved path, `last-used`
  Unix seconds. Newest first, at most 50.
  - Read in `main` with the history, before the window. Another
    version, invalid JSON or a wrong shape: logged at `warn`, shown
    once as `cannot read the recent projects: <error>`, left on disk,
    replaced by the next write.
  - Written by the session write job (same idle and quit rule, same
    atomic write), only when the list changed. Unlike the workspace it
    is written also when Glyph started with a file.
  - Two Glyphs: merged at each write, union by root, the newer
    `last-used` kept, newest first, cut to 50. Idempotent.
- **`project_picker`**, default key `space o`, palette label "Open a
  recent project": lists the recent projects whose directory still
  exists (checked when the file is read; a root gone since then is
  told on choosing), the current project left out. Labels are the root
  with `$HOME` shown as `~`.
- **Opening one** (`Request::OpenProject { root }`):
  - The root must still be a directory, else `<root> no longer
    exists` and it leaves the list.
  - The binary asks the compositor for an activation token
    (`xdg_activation_v1` through winit's `request_activation_token`),
    then starts `std::env::current_exe()` with no arguments, working
    dir `root`, stdin/stdout/stderr null and `XDG_ACTIVATION_TOKEN`
    set. A detached thread waits for the child so it never stays a
    zombie. Without a token after 500 ms it starts the child without
    one.
  - This Glyph quits after a successful start when it holds no
    document with a path and none modified (only the scratch or the
    sample); otherwise both stay open.
  - A failed start says `cannot start Glyph in <root>: <error>` and
    logs it.
- **Focus at start:** Glyph reads `XDG_ACTIVATION_TOKEN` at start
  (winit `EventLoopExtStartupNotify::read_token_from_env`), passes it
  to its window (`with_activation_token`) and removes it from its
  environment (`reset_activation_token_env`), so a launcher's or a
  parent Glyph's token focuses the new window and is not handed to
  language servers or later children.
- **Docs:** `files.md` (projects file), `editing-model.md`
  (`project_picker`, `Request::OpenProject`), `ui.md` if the picker
  row differs, `config.md` (the key in the default keymap table),
  `concurrency.md` (the child-waiting thread), `scope.md` (recent
  projects under Could), `testing.md`, `CHANGELOG.md`.

Out of scope:

- Switching projects inside one running Glyph (`:cd`, a project root
  that moves at run time): the picker, LSP workspace and session key
  would all have to follow. Its own change if asked.
- Recent files, pinned projects, a command to forget one project
  (deleting the file covers it for now).
- The start dashboard: change 053.

## Sources of truth

- Wayland `xdg_activation_v1`; winit 0.30.13
  `winit::platform::startup_notify` (`EventLoopExtStartupNotify`,
  `WindowAttributesExtStartupNotify`, `WindowExtStartupNotify::
  request_activation_token`, `WindowEvent::ActivationTokenDone`).
- freedesktop startup-notification spec: `XDG_ACTIVATION_TOKEN` in the
  child's environment.
- VS Code "Open Recent", Zed `projects::OpenRecent`: behaviour only.
- `crates/glyph/src/session.rs` (`Files`, `load`, `SessionWrite`,
  `Saver`), `crates/glyph-editor/src/session.rs` (`RunHistory` merge
  pattern), `crates/glyph/src/walk.rs` (`project_root`),
  `crates/glyph-editor/src/picker.rs`, `editor.rs`, `request.rs`,
  `crates/glyph/src/app.rs`, `main.rs`.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Open a project | New process in the root's directory (option A), chosen by the maintainer | Every per-project piece (picker root, LSP roots, workspace key) is fixed at start; a new process gets all of them right with no run-time switch. In-process switching is a larger change of its own |
| Replace or add a window | Quit after the start when nothing with a path and nothing modified is open | From an empty Glyph (or the dashboard) it feels like switching; with work open nothing is closed behind the user's back |
| What gets recorded | The file's `.git` root, else the session root when it holds the file and is not `/` or `$HOME` | Launchers start Glyph in `$HOME`; recording it would fill the list with one useless entry. A git root is what the user means by a project and is what the new Glyph finds as its root again |
| Where it is kept | Own file `projects.json`, not a list in `history.json` | `History` is `deny_unknown_fields`, version 1: a new field would make an older build refuse the whole history and overwrite registers and prompt lines. A separate file keeps the history format as it is |
| Merge between instances | Union by root, newer `last-used` wins | Timestamps make the merge order-independent and exact; a list-position merge (like the history's) cannot tell which instance touched a root last |
| Cap | 50 stored, picker shows all that exist | Matches the palette's recent list; small file |
| Gone directories | Hidden in the picker, kept in the file; dropped only when chosen and found gone | A root on an unmounted disk comes back; a choice that fails tells the user once |
| Focus | Request a token before spawning, read the token at start | Without it Locus may not focus the new window; reading the env token also fixes launcher starts |
| Zombies | Detached thread `wait()`s on the child | No `SIGCHLD` handling exists; one parked thread per started Glyph is cheap |
| Key | `space o` → `project_picker` | Free; `space` holds the other pickers; "o" for open |
| Experiment | No | Standard editor feature with no default-behaviour change; the dashboard is the experiment |
| Version | 0.3.5, patch, untagged | New backward-compatible feature before 1.0. If 051 has not landed first, the next free patch |

## Files created / modified

| File | Change |
|---|---|
| `Cargo.toml`, `Cargo.lock` | Version 0.3.5 |
| `crates/glyph-editor/src/projects.rs` | New: `RecentProjects` (`touch(root, now)`, `merge(file)`, `listed(current, exists)`), saved form with `serde`, version check; unit and property tests |
| `crates/glyph-editor/src/lib.rs` | `mod projects`, public types |
| `crates/glyph-editor/src/editor.rs` | `projects` field, `touch_project`, `project_picker`, choosing `Target::Project` |
| `crates/glyph-editor/src/picker.rs` | `PickerKind::Projects`, `Target::Project(PathBuf)` |
| `crates/glyph-editor/src/request.rs` | `Request::OpenProject { root }` |
| `crates/glyph-editor/src/commands.rs` | `project_picker` registered |
| `crates/glyph-config/src/default_keymap.toml` | `"space o" = "project_picker"` |
| `crates/glyph/src/session.rs` | `projects.json` in `Files`, `load`, `SessionWrite` (merge read, atomic write) |
| `crates/glyph/src/paths.rs` | `projects_file` |
| `crates/glyph/src/file.rs`, `disk.rs` | The opened file's `.git` root found on the read worker, handed to `touch_project` |
| `crates/glyph/src/project.rs` | New: start a Glyph in a root (token, spawn, waiting thread), the replace-or-add rule |
| `crates/glyph/src/app.rs`, `main.rs` | Load, activation token in and out, `ActivationTokenDone`, `Request::OpenProject`, quit after start |
| `crates/glyph-editor/tests/picker.rs` | Projects picker |
| Docs | As in the scope; `CHANGELOG.md`, `docs/roadmap.md`, this plan |

## Phase A — Recent projects in the editor

`RecentProjects` with `touch`, `merge`, the cap and the saved form;
`touch_project` from document opens (the binary passes the root it
found). Unit and property tests.

## Phase B — The file

`projects.json` read in `main`, written by the session job with the
merge read, also with a file argument. Tests with `test_dir`.

## Phase C — Picker and request

`PickerKind::Projects`, labels with `~`, the current root left out,
`project_picker` and `space o`, `Request::OpenProject`.

## Phase D — Starting a Glyph

Token request, spawn, waiting thread, quit-after-start rule, failure
message; reading and clearing `XDG_ACTIVATION_TOKEN` at start.

## Phase E — Docs and release

Architecture files, scope, changelog, version, roadmap row, plan
status.

## Tests

- `projects` unit: `touch` moves a root to the front with the new
  time; the cap drops the oldest; `merge` with disjoint lists,
  overlapping ones (newer time wins whatever the side), over the cap;
  saved form round trip through `serde_json`; version 2 and a wrong
  shape refused; a non-UTF-8 root kept exactly.
- `projects` proptest: merging any two lists gives no duplicate root,
  at most 50, sorted by time, and merging the result again changes
  nothing; `merge(a, b)` equals `merge(b, a)`.
- Recording rule (binary, temp dirs): a file under a `.git` dir
  records that dir; a file under a plain session root records the
  root; with the root `$HOME` (set through a test home) or `/` nothing;
  a file outside the root and any repo nothing.
- `glyph::session`: `projects.json` created `0600` in a `0700` dir,
  written with a file argument, merged with a file another instance
  wrote, a bad file reported once and replaced.
- `tests/picker.rs`: newest first, the current root missing, gone
  roots hidden, `$HOME` shown as `~`, choosing gives
  `Request::OpenProject`.
- `project.rs`: the replace rule (scratch only → quit, a path open →
  stay, a modified scratch → stay); spawning a test binary in a temp
  dir with the token in its environment and the working dir set
  (the recovery tests' child pattern); a missing root's message.
- Default keymap: `space o` bound to a registered command.

## Definition of done

- Projects recorded, kept, merged and opened as in the scope; tests
  above pass.
- `make ci` passes in the dev container (`df -h /` checked first).
- Docs listed in the scope describe it.
- Version `0.3.5` in `Cargo.toml`; `## [0.3.5] - <date> (untagged)` on
  top of `CHANGELOG.md` with an **Added** entry (recent projects,
  `project_picker` on `space o`, focus for windows started by a
  launcher or by Glyph).
- Roadmap row and plan status filled; incremental cache cleared.

## Open risks to watch during implementation

- `current_exe()` after the binary was rebuilt points at a deleted
  file (`/proc/self/exe` reads `… (deleted)`); the spawn then fails
  with a clear message. Acceptable for a dev build; note it.
- `request_activation_token` may never answer on a compositor without
  `xdg_activation_v1`: the 500 ms fallback covers it. Check on Locus
  that the new window takes focus.
- Quitting right after the spawn must not race the child reading the
  same `history.json`: the quit write is atomic (rename), the child
  merges at its own writes, so at worst it starts with one run's
  history less.
- A `.git` lookup per opened file walks ancestors on the read worker;
  cheap, but a network mount in the chain may stall that read; it is
  already off the main thread.
- The token in the environment must be removed before LSP servers
  start, or a server would inherit a spent token.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Version 0.3.5 | 0.3.4 | 051 has not landed; the plan's "next free patch" rule |
| `RecentProjects` with `touch`, `merge`, `listed` | Also `RunProjects { projects, forgotten }` with `forget` and a merge with the file that leaves out the roots this run dropped unless the file's entry is newer | Without it the merge with the file brings a root dropped as gone straight back |
| `touch` gives the root `now` | `now`, or one second past the first root when that is not older | Equal times sort by root, so a root opened in the same second as another could fall behind it after a merge |
| Token read with winit's `read_token_from_env` | `env::var` plus `ActivationToken::from_raw` at the top of `main`, then `reset_activation_token_env` | `read_token_from_env` needs the running event loop, when worker and clipboard threads already run; changing the environment then races `getenv` in them |
| Child started as planned | Also in a process group of its own (`process_group(0)`) | A `C-c` or hangup to the terminal that started this Glyph would otherwise kill the new one too |
| Palette label "Open a recent project" | Palette labels are command names: `project_picker`, doc "Open a recent project in a new Glyph." | The palette lists and matches names, not descriptions |
| Both stay open, nothing said | `started Glyph in <root>` when this Glyph stays | Without a word the start would look like nothing happened while the new window opens |
| — | `C-v` / `C-s` on a project row do nothing | As on a command row; a project does not open in a split |
| Written only when the list changed | Also not written when the merge leaves the file as it is, and no file for an empty list | No needless writes per idle job; no empty file for users who never open a file |
| `config.md` keymap table | The key in `editing-model.md`'s default keymap table | `config.md` has no table of default keys |
| Opened file's root handed to `touch_project` | `Disk::opened` returns whether a document opened; the root is touched only then | A failed open or restore records no project |

## Status

Planned 2026-11-07. Implemented 2026-11-07 as 0.3.4 (untagged);
`make ci` passes. Pending: the check on Locus that a Glyph started
from the picker takes the focus.

| Deferred | Why | Where it would go |
|---|---|---|
| In-process project switch | Every per-project piece is fixed at start | Its own change if asked |
| Recent files | Not asked for; the buffer picker and sessions cover the current project | Follow-up |
| Forget or pin a project | First cut | Follow-up when asked |
