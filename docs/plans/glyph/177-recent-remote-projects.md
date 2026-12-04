# Change 177 Implementation Plan — Recent remote projects and ssh host completion

Change 076 left remote roots out of the recent projects, so a server
worked on yesterday has to be typed again in `exp_ssh_connect`. The
only memory of it is the prompt's history. This change records remote
projects in the same list as local ones, shows them in the project
picker and on the dashboard, and opens them with the `exp_ssh_connect`
launch. `tab` in the `exp_ssh_connect` prompt also completes host names
from `~/.ssh/config`, which is already the list of servers users keep.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [remote.md](../../architecture/remote.md),
[files.md](../../architecture/files.md#sessions) (recent projects),
[editing-model.md](../../architecture/editing-model.md#dashboard) and
[ui.md](../../architecture/ui.md#dashboard), and on changes
[052](052-recent-projects.md), [054](054-dashboard-core.md),
[076](076-ssh-remote.md), [157](157-switch-project-in-place.md) and
[176](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/176-dashboard-current-project.md).

## Scope recap

In scope:

- **Recording.** A remote Glyph records its project as a local Glyph
  does, keyed by the target's authority (`ssh://[user@]host[:port]`)
  and the root on the host. A local and a remote `/srv/app`, or the
  same path on two hosts, are separate entries.
- **One list.** Remote entries sit in `projects.json` with local ones,
  newest first, under the same cap of 50. They show in the project
  picker (`space o`) and in the dashboard's recent projects with a
  remote icon and their target as the label.
- **Opening.** A remote entry starts a new Glyph on its target, as
  `exp_ssh_connect` does. The Glyph it is picked in stays as it is,
  for `ret` and `C-o` alike. In a remote Glyph, its own entry behaves as
  a local Glyph's own project does.
- **No automatic removal.** Remote entries are never hidden or dropped
  because a host is unreachable. The picker's `forget` action (`A-d`)
  removes one, as it removes a local entry.
- **The experiment.** With `ssh` off, remote entries are not shown and
  not recorded, but stay in the file.
- **Host completion.** `tab` / `S-tab` in the `exp_ssh_connect` prompt
  complete the host part of `ssh://[user@]host` with the prompt's
  existing completion: the common prefix first, then each match in
  turn. Names come from the `Host` lines of `~/.ssh/config` and
  `/etc/ssh/ssh_config`, following `Include`, together with the hosts
  of the recent remote projects and of the prompt's history.
- Docs, changelog, version.

Out of scope:

- Completing the remote path after the host, which needs a connection
  before the prompt is accepted.
- Hosts from `known_hosts`. They are usually hashed, and a host seen
  once is no project.
- Saved servers or bookmarks in Glyph's own config.
- Showing the remote home as `~` in labels. A local Glyph does not know
  the remote home.
- Starting a remote project in place (`Switch`). The backend is fixed
  per process (076).

## Sources of truth

- `crates/glyph-editor/src/projects.rs`: `RecentProjects`, `Project`,
  `touch`, `merge`, `listed`, `RunProjects::forget` / `merge`,
  `seed_projects`, `touch_project`, `project_gone`.
- `crates/glyph-editor/src/dashboard.rs` (`show_dashboard`,
  `DashboardAction::Project`, `run_dashboard_row`) and
  `crates/glyph-editor/src/pickers.rs` (`project_items`,
  `Target::Project`, `ActionId::ForgetProject`, `NewWindow`).
- `crates/glyph-editor/src/request.rs`: `Request::OpenProject`,
  `Request::SshConnect`.
- `crates/glyph-editor/src/remote.rs`: `ssh_connect_prompt`,
  `ssh_prompt_history`, `accept_ssh_target`.
- `crates/glyph-editor/src/prompt.rs` (`Prompt::complete_after`) and
  the prompt key handler in `crates/glyph-editor/src/editor.rs`
  (`prompt_key`, where `tab` is ignored in the ssh prompt today).
- `crates/glyph/src/app.rs`: `opened` (where recording is skipped for
  a remote backend), `open_project`, the `OpenProject` routing that
  forces `NewWindow` in a remote Glyph. `crates/glyph/src/main.rs`:
  `load_session` (the `is_dir` hiding). `crates/glyph/src/app/ssh.rs`:
  `enter_remote`, `ssh_connect`, `launch_ssh`, `route`.
- `crates/glyph-remote/src/target.rs`: `Target`, `authority`,
  `Display`, `with_path`.
- `ssh_config(5)` of OpenSSH 9.x: `Host` patterns (`*`, `?`, `!`),
  `Match`, `Include` (relative to `~/.ssh` for the user file and to
  `/etc/ssh` for the system file, `~` expanded, glob(7) patterns, at
  most 16 levels deep, as `READCONF_MAX_DEPTH`), case-insensitive
  keywords, `keyword=value`, quoted arguments, `#` comments.
- `glyphnames.json` of Nerd Fonts v3.5.1 for the remote icon's code
  point.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Part of the existing experiment `ssh` (maintainer, 2026-11-24). Its description in `config.toml` stays as it is | It only adds to how remote projects open, and is kept or dropped with them |
| One list or a servers list | One list: remote entries in the recent projects (maintainer, 2026-11-24) | One habit and one key for every project. A host without a path cannot be opened in one step anyway |
| Entry key | `ProjectAt { target: Option<String>, root: PathBuf }`, `target` the authority (`None` locally). It replaces the bare `PathBuf` in `Project`, `listed`, `forgotten`, `hidden_projects`, `Target::Project`, `DashboardAction::Project` and `Request::OpenProject` | The authority already keys sessions, recovery and the instance socket (076). Two hosts with the same path, or a host and the local machine, must not merge |
| Saved form | `{"root": …, "last-used": …}` plus `"target": "ssh://…"` on remote entries only. Stays `version` 1, with no reader for an older shape (maintainer rule before 1.0) | Local entries are written exactly as today. Older builds refuse a file holding a remote entry (`deny_unknown_fields`), report `cannot read the recent projects`, and replace it on their next write |
| Rejected: the target in `root` as `ssh://…` text | — | It would make every reader parse a path to know where it lives |
| When a remote project is recorded | As locally: when a document with a path opens in a remote Glyph and lies under its project root (`Place::root` from `Backend::place`), the root being neither `/` nor the remote home | Same rule as `recorded_root`. A Glyph opened on a host's home with no file records nothing. The `.git` lookup already ran on the host in `place` |
| Experiment off | Remote entries are left out of the picker, the dashboard and the host candidates, are not recorded, and stay in the file through merges | Turning the experiment on again brings them back. A file shared by builds never loses entries |
| Hiding gone projects | Only local entries get the `is_dir` check at start and when opened. Remote entries are never checked | Checking a remote path on the local disk is wrong, and a down host does not mean a gone project |
| Removal | The existing `forget` action (`A-d`) in the project picker works on remote entries too | No new command needed |
| Label | The target as `glyph` accepts it: `ssh://me@box:2222/srv/app` (`Target::with_path(Absolute(root))`, `Display`) | Exact and unambiguous, and the same text the prompt and the command line take |
| Narrow rows | A remote label keeps its authority and cuts the path from the left after it: `ssh://box/…/app` | The host names the project more than the start of its path does |
| Icon | `cod-remote` U+EB3A if the bundled face has it (checked against `glyphnames.json` 3.5.1 in Phase C), else `cod-globe` U+EB01. New `Icon::Remote`. With `icons = false`: nothing, since the label already starts with `ssh://` | Codicon family, as the folder icon of local rows |
| Opening a remote entry from a local Glyph | `ret` and `C-o` both start a new Glyph on the target through `launch_ssh` (activation token, `--` argument). The picker closes. The dashboard stays as `C-o` leaves it today | The backend cannot change in place. The Glyph the user is in should not quit for it |
| Opening in a remote Glyph | The same authority and root: as a local Glyph's own project (`Switch` closes the dashboard, `C-o` opens a linked window). Another remote entry: a new Glyph on it. A local entry: a new local Glyph (as today) | Consistent with `project::is_own`, using the authority as well as the root |
| A Glyph on that target already running | Unchanged: the new process claims the instance on the authority and root, joins the running one and quits (076) | No second connection to the same project |
| Host candidates | `Host` patterns without `*`, `?` or a leading `!`, from `~/.ssh/config` then `/etc/ssh/ssh_config`, following `Include` up to 16 levels deep, hosts inside `Match` blocks included. Plus the hosts of the shown remote entries and of the `ssh` prompt history. Each name once, sorted by the prompt's completion | These are the names `ssh` accepts as aliases. Recent and typed hosts cover servers reached by plain host names that have no config entry |
| Where the config is read | `Request::SshHosts { seq }` when the prompt opens. A blocking job reads and parses the files and answers `Editor::set_ssh_hosts(seq, hosts)`. The newest answer wins, and the list lives while the prompt is open | No file I/O in the editor. A config edited between two prompts is read fresh. `tab` before the answer completes from recent and typed hosts only |
| Parser | Pure, in `glyph-remote` (`ssh_config.rs`): text to `Host` names and `Include` arguments. I/O and glob expansion in the binary (`crates/glyph/src/remote/ssh_config.rs`) with `globset`, which is already in `[workspace.dependencies]` and now also a dependency of `glyph` | `glyph-remote` stays without I/O. `globset` matches glob(7) for each path component; no new version, no `deny.toml` change |
| What `tab` completes | The host only: input `ssh://`, `ssh://partial` or `ssh://user@partial` with no `/`, `:` or `]` after the scheme, completed after `ssh://` or after the `@`. Otherwise `tab` does nothing, as today | The path needs a connection (out of scope), and the port is not completed |
| Errors reading the config | A missing file: nothing. Unreadable or a bad `Include`: logged at `debug`, the rest still used. No message | Completion is a convenience. ssh itself reports a broken config when it connects |
| Version | Next patch, untagged | New experimental behaviour, backwards compatible, before 1.0 |

## Files created / modified

Created:

- `crates/glyph-remote/src/ssh_config.rs`: `parse(text) -> Config {
  hosts, includes }`.
- `crates/glyph-remote/tests/ssh_config.rs`.
- `crates/glyph/src/remote/ssh_config.rs`: `hosts(home) -> Vec<String>`
  (reading, `Include` expansion, depth cap), with its unit tests.

Modified:

- `crates/glyph-editor/src/projects.rs`: `ProjectAt`, `Project.target`,
  the keyed `touch`, `merge`, `listed`, `forget`; `seed_projects`,
  `touch_project` and `project_gone` take a `ProjectAt`; the
  experiment filter.
- `crates/glyph-editor/src/editor.rs`: `hidden_projects` keyed by
  `ProjectAt`; `tab` in the ssh prompt goes to host completion;
  `ssh_hosts` state.
- `crates/glyph-editor/src/remote.rs`: the `SshHosts` request on
  opening the prompt, `set_ssh_hosts`, the candidate list and where
  completion starts in the input.
- `crates/glyph-editor/src/dashboard.rs`, `pickers.rs`: rows and items
  from `ProjectAt`, remote labels, `DashboardRow` / picker cell icons.
- `crates/glyph-editor/src/request.rs`: `OpenProject { project:
  ProjectAt, how }`, `SshHosts { seq }`.
- `crates/glyph/src/app.rs`: recording in `opened` for a remote
  backend, `open_project` for remote entries, the `OpenProject` arm.
- `crates/glyph/src/app/ssh.rs`: the place root and remote home kept
  for recording, `route` classifies `SshHosts` (unchanged: it reads
  local files), `launch_ssh` called for a remote entry.
- `crates/glyph/src/main.rs`: `load_session` hides only missing local
  roots.
- `crates/glyph/src/remote.rs`: the `ssh_config` module.
- `crates/glyph/Cargo.toml`: `globset.workspace = true`.
- `crates/glyph-remote/src/lib.rs`, `crates/glyph-remote/tests/main.rs`.
- `crates/glyph-ui/src/dashboard.rs`, `crates/glyph-ui/src/icons.rs`
  (`Icon::Remote`), picker cell drawing if the icon goes through it.
- Tests: `crates/glyph-editor/tests/remote.rs`,
  `crates/glyph-editor/tests/dashboard.rs`, the project picker tests,
  `crates/glyph/src/session/tests.rs`, the `glyph-ui` dashboard tests.
- `docs/architecture/remote.md` (targets, recent projects, host
  completion), `docs/architecture/files.md` (recent projects format and
  recording), `docs/architecture/ui.md` (dashboard rows, icons table),
  `docs/architecture/editing-model.md` (dashboard and project picker),
  `docs/architecture/workspace.md` (`globset` in `glyph`, why),
  `CHANGELOG.md`, `Cargo.toml` version, `docs/roadmap.md`.

## Phase A — Keyed recent projects

1. `ProjectAt { target: Option<String>, root: PathBuf }` (`Ord`,
   `Hash`), `Project { at: ProjectAt (flattened: root, target),
   last_used }`. `serde`: `target` skipped when `None`, `deny_unknown_
   fields` kept.
2. `touch`, `merge`, `RunProjects::forget` / `merge` keyed by
   `ProjectAt`. `listed(current: &ProjectAt, shown)` yields
   `&ProjectAt`.
3. `Editor`: `hidden_projects: BTreeSet<ProjectAt>`, `touch_project`,
   `project_gone`, `seed_projects` keyed the same. The shown filter
   leaves out remote entries while `ssh` is off. `current_project_at()`
   gives the authority of a remote Glyph (set with `set_remote`) and
   the project root.
4. `Target::Project`, `DashboardAction::Project` and
   `Request::OpenProject` carry a `ProjectAt`.
5. `load_session` hides an entry only when it is local and its root is
   not a directory.

The existing tests of `projects.rs` move to `ProjectAt` with `target:
None` and keep their assertions.

## Phase B — Recording and opening remote projects

1. `opened` in a remote Glyph: with `ssh` on, a path under the place's
   root, and a root neither `/` nor the remote home, touches
   `ProjectAt { target: Some(authority), root }`.
2. `open_project(at, how)`: local entries as today. A remote entry
   that is this Glyph's own (same authority and root) goes the own
   way. Any other remote entry calls the `ssh_connect` path with
   `Target::with_path(Absolute(root))` printed, which parses it again
   and launches it, `how` ignored.
3. The `OpenProject` arm keeps forcing `NewWindow` for a local entry
   in a remote Glyph.

## Phase C — Labels and icons

1. `root_label` for a remote `ProjectAt`: the target text. Narrow
   dashboard rows keep the authority and cut the path after it.
2. `Icon::Remote` with the code point checked in the bundled face, on
   dashboard rows and picker items of remote entries.

## Phase D — Host completion

1. `glyph_remote::ssh_config::parse`: lines split on whitespace or
   one `=`, `#` comments, double-quoted arguments, keywords
   case-insensitive. `Host` arguments: every pattern without `*`, `?`
   or a leading `!`. `Include` arguments kept in order. `Match` lines
   ignored (the hosts after them still count).
2. Binary `ssh_config::hosts(home)`: `~/.ssh/config`, then
   `/etc/ssh/ssh_config`. Each `Include` argument has `~` expanded,
   relative ones joined to `~/.ssh` or `/etc/ssh` by the file they
   came from, is globbed component by component with `globset`
   (sorted, as glob(3)), and is read in place, up to depth 16.
3. `Request::SshHosts { seq }` when `exp_ssh_connect` opens its
   prompt. A blocking job answers `set_ssh_hosts(seq, hosts)`, which
   drops older numbers and answers that come after the prompt closed.
4. `tab` / `S-tab` in the ssh prompt: the completion start is after
   `ssh://` or after the last `@` before any `/`. No completion when the
   host part holds `/`, `:` or `]`. Candidates: the config hosts, the
   hosts of shown remote entries, and the hosts parsed from the
   prompt's history, through `Prompt::complete_after`.

## Phase E — Docs and check

1. remote.md, files.md, ui.md, editing-model.md, workspace.md.
2. Changelog, version, roadmap row; `make ci`.

## Tests

- `projects.rs`: a local and a remote entry of the same root, and one
  root on two hosts, stay apart through `touch`, `merge` and `forget`.
  The saved form writes `target` only for remote entries, and the old
  local JSON reads unchanged. An unknown key is still refused. The
  merge proptest covers entries with and without a target.
- Editor: with `ssh` off the picker and dashboard show no remote entry
  and an existing one survives `projects_state`; with it on, they show
  with the target label. `listed` leaves out a remote Glyph's own
  entry but not the local entry of the same path. Picking a remote
  entry, with `ret` or `C-o`, pushes `OpenProject` with its
  `ProjectAt`. `A-d` forgets it.
- Binary: `load_session` keeps a remote entry whose root does not
  exist locally. `open_project` of a remote entry starts a launch for
  its target and never calls `project_gone`. A remote Glyph's own
  entry closes the dashboard. Recording in a remote Glyph: a file under
  the root records `(authority, root)`, a Glyph on the remote home with
  no project records nothing, and nothing is recorded with `ssh` off.
  These use the plain `sftp-server` `Spawn` of 076's tests.
- `ssh_config::parse`: `Host a b`, `Host=a`, `host a`, quoted names,
  wildcards and `!` dropped, comments, `Match` ignored, several
  `Include` arguments.
- Binary `hosts`: a temp home with a config including `config.d/*`
  (two files, sorted), a relative and a `~` include, a missing
  include, and an include cycle stopped at depth 16 without hanging.
- Prompt: `ssh://` + `tab` gives the common prefix, then cycles;
  `S-tab` goes back; `ssh://me@b` completes after `@`; nothing happens
  with `/` or `:` typed; recent and history hosts are candidates before
  the config answer; an answer after the prompt closed or with an old
  `seq` is dropped.
- UI: a remote dashboard row has the remote icon; with `icons = false`
  no icon; a narrow window keeps `ssh://host/…`.
- Every existing test keeps its assertions; `make ci` green.

## Definition of done

- With `ssh` on, a remote project worked in shows in `space o` and on
  the dashboard, opens a new Glyph on its target, and survives the
  host being down. `A-d` removes it.
- `tab` in `exp_ssh_connect` completes `Host` aliases from
  `~/.ssh/config` and its includes.
- With `ssh` off, nothing of it shows and the file keeps the entries.
- `[workspace.package] version` one patch up; `CHANGELOG.md` gets
  `## [x.y.z] - <date> (untagged)` with **Experimental:** Added
  entries for recent remote projects and host completion.
- remote.md, files.md, ui.md, editing-model.md and workspace.md
  updated; roadmap row `done`; `make ci` passes; incremental cache
  cleared.

## Open risks to watch during implementation

- `ProjectAt` touches several call sites that take a bare root today
  (`is_own`, `project_gone`, switch in place). A missed one would
  check a remote path on the local disk. The `OpenProject` arm and
  `open_project` must match on the target before any `is_dir`.
- Older builds sharing the state dir refuse the file once it holds a
  remote entry, and replace it on their next write, losing the remote
  entries. This is accepted before 1.0 and named in the changelog.
- Globbing `Include` over `/etc/ssh` on a system with many files is
  cheap but still a blocking job; it must not run on the event loop.
- `cod-remote` may be missing from the bundled subset; the fallback is
  named in Decisions.
- An authority with a user typed differently (`me@box` vs `box` with
  `User me` in the config) makes two entries. That is right: they are
  different targets for `glyph`, as for sessions.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `glyph-editor` labels remote entries through `Target::with_path` (dependency not named in Files) | `glyph-editor` now depends on `glyph-remote` (`Cargo.toml`, crate graph in workspace.md) | The label and the hosts of typed targets need `Target`'s encoding and parsing; `glyph-remote` is pure and has no dependencies |
| `Project { at: ProjectAt (flattened) }` with `deny_unknown_fields` kept | `Project` (de)serializes through a private flat `SavedProject` (`serde(from, into)`) | serde does not support `deny_unknown_fields` together with `flatten` |
| `root_label` for a remote `ProjectAt` | New `Editor::project_label(&ProjectAt)`; `root_label(&Path)` stays for local paths | Its callers label local paths (launch, switch, explorer) |
| `set_remote` unchanged | `set_remote` takes `Option<&Target>` and keeps the authority in `Remote` | `current_project_at` needs the authority, not only the host |
| `hosts(home)` | `hosts(home, system)`, `SYSTEM` = `/etc/ssh/ssh_config` | The system file is a parameter so tests use a temp dir |
| Binary tests drive `open_project` and recording through the app | The decisions are pure and tested there: `project::remote_opening`, `main::gone_projects`, `project::under_root` with `Backend::place` over `sftp-server` | `App` needs a Wayland event loop; there is no app-level harness |
| Remote picker icon via the picker cell drawing "if needed" | `CellStyle::Remote` in an inline icon column of the Projects picker | Local rows keep their look; remote rows get the icon in the picker's own layout |

## Status

Done in 0.11.35 (untagged).

| Deferred | Why | Where it would go |
|---|---|---|
| Remote path completion after the host | Needs a connection before the prompt is accepted | A later remote change |
| Hosts from `known_hosts` | Usually hashed; a host seen once is no project | If asked for |
| `~` for the remote home in labels | A local Glyph does not know the remote home | Storing the home with the entry, if wanted |
