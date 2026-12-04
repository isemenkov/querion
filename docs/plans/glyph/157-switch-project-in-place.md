# Change 157 Implementation Plan — Switch project in place

Choosing a project on the dashboard or in the project picker starts a
second Glyph for it (change [052](052-recent-projects.md)); the first
one stays whenever it holds a file, so a user who opens the dashboard
in a running Glyph to go to another project ends with two windows. The
maintainer wants the running Glyph to change project instead: the
window they picked from becomes the picked project. Opening a project
in a new window stays possible as a second action. Roadmap row:
[docs/roadmap.md](../../roadmap.md#change-requests). Builds on
[files.md](../../architecture/files.md#sessions) (session files keyed
by root, `Saver`), change [052](052-recent-projects.md) (project
start, activation tokens), the instance hand-off (`instance.rs`, one
Glyph per project), change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md) /
[054](054-dashboard-core.md) (dashboard rows) and
[editing-model.md](../../architecture/editing-model.md) (requests,
pickers).

## Scope recap

In scope:

- **Two ways to open a project**, on the dashboard and in the project
  picker (`space o`):
  - `enter`, a row's digit, a click: **switch** this Glyph to the
    project.
  - `C-o` (picker hint `new window`; on the dashboard also
    `ctrl`+click): **new window**, today's behaviour, except that this
    Glyph no longer quits after the start: the user asked for a second
    window.
  - `Request::OpenProject { root, how }`, `how` one of
    `ProjectOpen::Switch` / `ProjectOpen::NewWindow`.
- **Switch, the root is this Glyph's own project:** the dashboard
  closes; nothing else changes.
- **Switch, another root:**
  1. Gone directory: `<root> no longer exists`, it leaves the list
     (as today).
  2. Settles like a quit (`DiskState::quit_step`, `git_commit.busy`):
     waits for running saves and a commit; any modified document
     cancels with `not switched: <name> not saved` (`… and N more`).
     A second switch while one waits replaces the target.
  3. Asks the instance socket of the new root
     (`instance::claim`, no files, the activation token asked as
     today):
     - another Glyph owns it (`Claim::Joined`): that Glyph opens a
       linked window and takes the focus; this Glyph writes its
       session and quits, as `:quit-all` with nothing unsaved;
     - `Own` / `Alone`: this Glyph switches (step 4).
  4. Writes the old project's session (layout, tabs, history,
     projects) through the `Saver`, ordered by its sequence number;
     shuts every language server down (`lsp::Groups`, as at quit);
     drops the old root's listener after the new one is bound.
  5. `Editor::leave_project`: closes every document, popup, picker,
     panel, the explorer and every window but the focused one, whose
     OS window is kept, and clears per-project state (jump lists,
     marks, pending restores, `hidden_projects` stays). History,
     registers, config, theme, keymap and recent projects stay.
  6. `env::set_current_dir(root)`, `set_directories(root,
     walk::project_root(root))`, session `Files` for the new root,
     `load_session` (workspace only; history and projects are
     already in memory and merged at the next write), the root put
     first in the recent projects.
  7. With a saved workspace and `restore-session` on:
     `restore_session`, its active window taking the kept OS window
     and the others opening as at start. Otherwise the kept window
     shows what a start in that root without a session shows.
  8. The status bar says `switched to <label>`.
- **New window, own root:** a linked window, as today's
  `open_own_project` with work open.
- **New window, another root:** start or hand over as today
  (`project::start`), this Glyph stays.
- **Docs:** `files.md`, `editing-model.md` (`Request::OpenProject`,
  `leave_project`), `ui.md` (dashboard keys, picker hint),
  `concurrency.md` (switch ordering against the `Saver`, instance
  listener swap), `scope.md`, `testing.md`, `CHANGELOG.md`.

Out of scope:

- Switching one window of several to another project while the
  others keep the old one: a process has one project root (picker,
  LSP roots, session key, instance socket).
- A save / discard question for modified documents on switch; the
  refusal matches quit.
- `:cd` or switching by path not in the recent list (a typed command
  could reuse `ProjectOpen::Switch` later).
- Configurable dashboard / picker keys.

## Sources of truth

- Change [052](052-recent-projects.md) Decisions ("in-process
  switching is a larger change of its own"): this is that change.
- `crates/glyph/src/instance.rs` (claim, hand-off), `session.rs`
  (`Files`, `Saver`), `disk.rs` (`quit_step`), `lsp.rs`
  (`Groups`, `shutdown`), `app.rs` (`open_project`,
  `open_own_project`, `launch`, `settle_quit`, window tokens).
- `crates/glyph-editor/src/dashboard.rs` (`Dashboard::key`,
  `click_dashboard`), `picker/action.rs` (`PROJECTS`), `session.rs`
  (`restore_session`).
- Wayland gives a client no say over window position: a new process
  cannot take the old window's place, so "same window" requires the
  switch to happen in this process.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Default action | Switch in place on `enter` / digit / click | The maintainer's request: picking a project is going there, not adding a window |
| Second action | `C-o` in picker and dashboard, `ctrl`+click on the dashboard; label `new window` | The maintainer wants both. `C-o` is free in the picker and dashboard input (`C-n`/`C-p` move, `C-v`/`C-s` split elsewhere); "o" as in `space o` |
| Kind | Core, not an experiment (maintainer's answer) | It replaces 052's default behaviour |
| Open files | Session written, files closed; modified documents refuse as quit does (maintainer's answer) | Nothing is lost: the layout comes back when switching back; recovery is not needed because nothing modified closes |
| Several windows | The whole Glyph switches; the focused window's OS window is kept, the others close into the old session (maintainer's answer) | A process has one project root |
| Target already open elsewhere | Hand over to that Glyph, then this one writes its session and quits; refused first on modified documents (maintainer left it to "the best") | Two Glyphs on one root break the one-per-project socket. Handing over and leaving gives the user the one window of the picked project, which is what a switch means; keeping this Glyph would bring back the two windows this change removes |
| New window from an empty Glyph | This Glyph stays | It was asked for explicitly; switching covers the empty case |
| Language servers | Shut down all on switch, start again lazily as documents open | Their workspace root is the project; reusing one across roots would send wrong `rootUri` |
| Working dir | `set_current_dir` to the root | Child processes (LSP, git, shell commands) and relative paths expect the project dir, as a fresh start has |
| Version | Next minor, untagged | **Breaking:** picking a project no longer starts a second Glyph by default (pre-1.0 minor) |

## Files created / modified

- `crates/glyph-editor/src/request.rs`: `ProjectOpen`, field `how`.
- `crates/glyph-editor/src/dashboard.rs`: `C-o` step, ctrl-click,
  request with `how`.
- `crates/glyph-editor/src/picker/action.rs`, `pickers.rs`:
  `ActionId::NewWindow`, `PROJECTS` hint row.
- `crates/glyph-editor/src/editor.rs` (or a new `project.rs` in the
  crate): `leave_project`.
- `crates/glyph-editor/src/session.rs`: `restore_session` into the
  kept window.
- `crates/glyph/src/app.rs`: `switch_project`, pending switch settled
  with the quit, `open_project` split by `how`, `launch` without the
  quit for `NewWindow`, mouse modifiers on dashboard clicks.
- `crates/glyph/src/instance.rs`: claim and release usable at run
  time (listener swap).
- `crates/glyph/src/session.rs`, `main.rs`: `Files` and workspace
  load reusable for a new root.
- `crates/glyph/src/lsp.rs`: shut down every group without quitting.
- `crates/glyph/src/project.rs`: `replaced` no longer drives a quit
  after a launch (removed if unused).
- Tests: `crates/glyph-editor/tests/dashboard.rs`, `tests/picker.rs`,
  a new `tests/leave_project.rs`; binary tests in `app.rs`,
  `instance.rs`, `session/tests.rs`.
- Docs listed in scope; `docs/roadmap.md`; `Cargo.toml` version;
  `Cargo.lock`.

## Phase A — Request and keys

`ProjectOpen` in the request; dashboard `C-o` and ctrl-click, picker
`C-o` with the hint; existing dashboard and picker tests updated to
`Switch`.

## Phase B — Leaving a project in the editor

`Editor::leave_project` and `restore_session` into the kept window;
unit tests that history, registers, theme and recent projects survive
and one window with an empty scratch remains.

## Phase C — Switching in the binary

Pending switch settled like quit; instance claim for the new root with
hand-off quit; session write, LSP shutdown, listener swap, working
dir, new session load and restore; `NewWindow` path without the quit.

## Phase D — Docs and release

Architecture docs, changelog, version, roadmap row, plan status.

## Tests

- Dashboard: `enter`, a digit and a click on a project row push
  `OpenProject { how: Switch }`; `C-o` and ctrl-click push `NewWindow`
  for the selected project row; `C-o` on a menu row does nothing.
- Picker: `enter` → `Switch`, `C-o` → `NewWindow`; the hint row shows
  `new window`.
- `leave_project`: documents, views, extra windows, jump lists and
  marks gone; history, registers, recent projects, theme kept; the
  focused window id kept.
- Binary: switch with a modified document refuses with the message and
  changes nothing; switch waits for a running save then goes on;
  switch to the own root only closes the dashboard; switch writes the
  old root's workspace and reads the new root's (temp state dir);
  `Claim::Joined` for the target leads to exit; `NewWindow` never sets
  `quitting`.
- Instance: a Glyph that switched answers hand-offs for the new root
  and no longer for the old one.
- `make ci` passes.

## Definition of done

- Picking a project on the dashboard or `space o` changes this Glyph's
  project in its window; `C-o` (and ctrl-click) opens it in a new
  window and keeps this one.
- Tests above pass; `make ci` green.
- `Cargo.toml` at the next minor, `CHANGELOG.md` entry with
  **Breaking:**, roadmap row, architecture docs updated, plan status
  filled.

## Open risks to watch during implementation

- Per-project state outside the editor that a fresh start resets:
  file watcher, git status / branch caches, file walk cache, grep and
  find jobs in flight, recovery offer, explorer state per root,
  window title. Each must be cleared or keyed by root; jobs in flight
  for the old root must not land in the new one (generation check).
- `restore_session` assumes a fresh editor; reusing it after
  `leave_project` may need view / window id counters left as they
  are rather than reset.
- `set_current_dir` is process-global: tests touching it must not run
  in parallel threads of one process.
- LSP shutdown is async; a server for the old root answering late
  must be dropped.
- Activation token for the hand-off case: the token belongs to the
  requesting surface, which this Glyph closes right after.

## Deviations

- The switch's waiting steps live in a new `crates/glyph/src/switch.rs`
  (`Switch`: pick, settle, claim answered) so they can be unit tested;
  `App` has no test harness (it needs a Wayland display). The binary
  tests of this plan are unit tests of `switch::Switch` (modified
  documents refuse with the message, a running save or commit is
  waited for, `Claim::Joined` quits, a later pick replaces, a pick of
  this project drops a claim in flight), of `Saver::switch` /
  `Files::with_root` / `session::load_workspace` (the left root's
  workspace written, the new one's read) and of `instance` (a switched
  Glyph answers for the new root only). "Own root only closes the
  dashboard" and "`NewWindow` never sets `quitting`" are not tested:
  they live in `App::open_project` / `App::launch`, which no longer
  touch `quitting` at all.
- `QuitStep::Cancel` carries the modified documents' names; quit and
  switch each format their message (`not quit: …`, `not switched: …`).
- The left session is written synchronously on the UI thread
  (`Saver::switch`) rather than as a worker job, so no job of the new
  root can overtake it.
- `restore_session` is unchanged; `Workspace::active_first` rotates the
  saved windows so the saved active one fills the kept window.
- `leave_project` is in a new `crates/glyph-editor/src/project.rs`,
  with a `leave()` per sub-state in its own module (`git_status`,
  `git_commit`, `git_sync`, `git_branch`, `navigate::Asks`,
  `file_ops`, `grep`, `pickers`) that empties it but keeps its sequence
  counter, and `Editor::forget_view_caches` in `editor.rs`.
- Language servers stop after `leave_project` (`Lsp::stop_all`), so
  they hear the documents close first; `Lsp::shutdown` is not used,
  since it stops servers from ever starting again. A server ignoring
  the shutdown is not killed until quit, as with a server stopped
  for having no documents.
- `instance.rs` needed no change: `claim` already runs at any time;
  the listener swap is replacing `App`'s listener after the new one is
  bound. `main.rs` only gains the `switch` module.
- `Outcome::Opened` carries a switch count (`epoch`, kept by
  `switch::Switch`): a file read asked in the left project is dropped
  when it lands after the switch.
- `project::replaced` is removed.

## Status

Done in 0.10.0 (untagged). `make ci` passes (2731 tests).

| Deferred | Why | Where it would go |
|---|---|---|
| Tests of `App::open_project` for the own root and of `NewWindow` leaving `quitting` alone | `App` needs a Wayland display; no event-loop test harness exists | A change adding an `App` harness |
