# Change 005 Implementation Plan — No projects

Querion stops having projects. Glyph worked per project (the git root
of the start directory): connections bound to projects, a workspace and
an instance per project root, recent projects to switch between. A
database client has connections, not projects. Every connection is
shown everywhere, one Querion runs per user with one saved workspace,
and the files Querion opens are found from the directory it started in.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [files.md](../../architecture/files.md#sessions),
[editing-model.md](../../architecture/editing-model.md#switching-project),
[database.md](../../architecture/database.md#projects),
[config.md](../../architecture/config.md#databasestoml),
[ui.md](../../architecture/ui.md), plans
[052](../glyph/052-recent-projects.md),
[157](../glyph/157-switch-project-in-place.md),
[196](../glyph/196-project-connections.md).

## Scope recap

Leaves:

- **Project root**: `walk::project_root` (nearest `.git` ancestor) and
  `Editor::project_root`. The file picker, explorer, breadcrumbs,
  path completion, export paths and relative SQLite paths start from
  the working directory instead.
- **Recent projects**: `projects.json`, `querion_editor::projects`
  (`ProjectAt`, `RecentProjects`, `RunProjects`, `touch_project`,
  `seed_projects`), `crates/querion/src/project.rs`
  (`recorded_root`, launching a Querion on a root), `project_picker`,
  the picker item, the dashboard's `o Recent projects` row, project
  rows (`1`–`9`, `C-o`, ctrl+click), the open-project line and its
  `HEAD` request (`Request::ProjectHead`).
- **Switching project**: `Request::OpenProject`, `ProjectOpen`,
  `switch.rs`, `Editor::leave_project`, the launch-token wait, the
  activity kind `Shown::Project`.
- **Project name**: in the status bar and the window title (now
  `Querion`), `Editor::project_name`, `current_project`,
  `current_project_at`.
- **Connection binding**: the `projects` key of `databases.toml`,
  `database_bind`, the form's `projects` field, the `projects` column
  of the connections picker, `database_remove`'s "this project or
  everywhere" question, `database_tree_all` (`A`) and the tree's
  "this project's connections" filter.
- **Docker**: the project's compose containers listed first in
  `database_docker`; the `.env` host check matches a compose service
  by name alone.

Changes:

- **Workspace**: one file, `<state dir>/workspace.json`, restored on a
  start without a file when `restore-session` is on, wherever Querion
  starts. The explorer keeps one last place instead of one per root.
- **Instance**: one Querion per user. The socket in the runtime dir is
  `querion.sock` (lock `querion.lock`), not `<root key>.sock`; every
  later start hands its files (absolute) and activation token to it
  and exits, as a start in the same project does today.
- **`.env` import** (`A-v` in the form): a prompt for the file, filled
  with `.env` of the working directory, with path completion, instead
  of the project root's `.env` alone.

Out of scope: recent connections or any new dashboard rows (the
layout made for a database client, roadmap phase 3); a window title
naming the focused connection; deleting the old `sessions/` dir and
`projects.json` from users' state dirs.

## Sources of truth

- The code listed in the scope and its plans 052, 157, 196 and
  Glyph's 115 (linked windows), 176 (dashboard current project), 218
  (project name in the status bar).
- `toml_edit` for writing `databases.toml` without the key
  (`crates/querion-config/src/databases/edit.rs`).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core removal | Maintainer's answer; a removal behind a flag would keep both paths alive |
| Workspace | One global `workspace.json` | Maintainer's answer; the layout, consoles and marks come back wherever Querion starts, which is what a client without projects means |
| Instances | One per user, every later start joins it | Maintainer's answer; one workspace writer, no last-writer-wins between processes; `new_window` still opens a window in the same process |
| `projects` in an existing `databases.toml` | Read and ignored; one start-up warning `databases.toml: "projects" is no longer used, every connection is shown (line N)`; Querion drops the key from a connection it rewrites (form save, `database_remove`) | Maintainer's answer; an old file keeps loading instead of every bound connection failing |
| Directory files start from | The working directory, not its git root | Without projects the git root has no meaning; the working dir is what the user started in. A joining start's relative paths are made absolute by that start |
| Old state files | `sessions/` and `projects.json` left on disk, never read | Querion never deletes what it did not write in this run; they are small |
| Docker picker order | Docker's order (running time), no project preference | Nothing to prefer without a root |
| `.env` host check | A compose service whose name is the host, offered only when exactly one running container matches | Without the root filter two compose stacks with a `db` service would be a guess |
| `.env` import source | A prompt with the working dir's `.env` filled in | The file is no longer implied by a project; a prompt with completion reaches any `.env` and keeps `A-v ret` for the common case |
| Window title | `Querion` | The project name was its only variable part; a title per connection is out of scope |
| Version bump | Next minor, untagged | **Breaking:** a config key, commands (`project_picker`, `database_bind`, `database_tree_all`), keys (`A` in the tree, dashboard `o`, `1`–`9`) and the restore behaviour users rely on change, before 1.0 |

## Files created / modified

Created: none besides this plan.

Removed: `crates/querion-editor/src/projects.rs`,
`crates/querion-editor/src/project.rs`, `crates/querion/src/project.rs`,
`crates/querion/src/switch.rs`,
`crates/querion-editor/tests/leave_project.rs`, the dashboard
snapshots about projects in `crates/querion-ui/tests/snapshots/`.

Modified:

- `crates/querion`: `main.rs` (directories, instance claim, session
  load), `walk.rs`, `instance.rs`, `session.rs` and
  `session/tests.rs`, `app.rs` (open project, switch, title, `.env`
  read, recorded root), `activity.rs`, `paths.rs`,
  `database/docker_tests.rs`.
- `crates/querion-editor`: `editor.rs`, `lib.rs`, `session.rs`,
  `dashboard.rs`, `commands.rs`, `pickers.rs`, `picker/item.rs`,
  `picker/action.rs`, `picker/mod.rs`, `request.rs`, `explorer.rs`,
  `breadcrumbs.rs`, `popup.rs`, `database.rs`, `database/form.rs`,
  `database/form_tests.rs`, `database/docker.rs`,
  `database/passwords.rs`, `database_tree.rs`, `database_export.rs`,
  their tests (`dashboard.rs`, `database.rs`, `picker*.rs`,
  `activity.rs`, `main.rs`, `path_completion.rs`, `commands.rs`).
- `crates/querion-config`: `databases.rs`, `databases/edit.rs`,
  `databases/bind.rs` (removed if only binding uses it), keymap
  defaults for the removed keys.
- `crates/querion-ui`: `dashboard.rs`, `status_bar.rs`, `icons.rs`,
  `tests/scene.rs`, `tests/hit.rs`, `tests/common/mod.rs`, snapshots.
- Docs: `docs/architecture/{files,editing-model,database,config,ui,
  concurrency,remote,scope,testing}.md`, `docs/roadmap.md`,
  `CHANGELOG.md`, `Cargo.toml` and `Cargo.lock` (version).

## Phase A — Connections without projects

`databases.toml` reads `projects` as ignored with the warning; the
writer drops it from a rewritten connection. `database_bind`, the
form field, the picker column, the remove question, the tree filter
and `database_tree_all` go; `database_add` and `database_docker_save`
make plain connections named after the engine (`db` today without a
project). Docker order and the `.env` host check as decided.

## Phase B — Working directory instead of the project root

`walk::project_root` and `Editor::project_root` go; the file picker,
explorer (one remembered place), breadcrumbs, path completion, popup
paths, export paths and relative SQLite paths use the working dir.
`A-v` becomes the `.env` prompt.

## Phase C — No recent projects, no switching

Remove the projects module, file, picker, dashboard rows, open-project
line, `ProjectHead`, `OpenProject`, switch and launch code,
`leave_project`, project name in status bar and title.

## Phase D — One workspace, one instance

`workspace.json` replaces `sessions/<key>.json` (same shape, no root
field check); `instance` claims `querion.sock`; handed-off files are
absolute. Docs, changelog, version.

## Tests

- Config: a connection with `projects` loads, the warning names the
  line; a rewrite drops the key and keeps comments; no `projects` in
  a new connection.
- Editor: connections picker and tree list every connection; `A` and
  `database_bind` are unknown; `database_add` from any directory;
  `.env` prompt filled with the working dir's `.env`; compose offered
  for one matching service, not for two.
- Explorer and file picker list the working dir, not its git root;
  the explorer comes back at its one last place.
- Dashboard: menu rows only, no `o`, digits are counts; UI snapshots
  updated (no project line, no `Recent projects`).
- Session: `workspace.json` written and restored from another working
  dir; an old `sessions/` dir and `projects.json` are not read.
- Instance: a second claim from another directory joins the first and
  hands absolute paths.
- Status bar and title carry no project name.

## Definition of done

- No `project` left in `crates/` except docker compose projects and
  font glyph code; `make lint` and the touched crates' tests pass in
  the container; the full check is the `CI` workflow.
- Architecture docs, scope and roadmap describe a Querion without
  projects; plan 196's binding marked superseded in `database.md`.
- `Cargo.toml` at the next minor, `CHANGELOG.md` gains
  `## [x.y.0] - YYYY-MM-DD (untagged)` with **Breaking:** entries under
  Removed and Changed.

## Open risks to watch during implementation

- The per-root instance socket also links windows (Glyph 115); one
  per user must keep the token handoff and window focusing working.
- `restore-session` restoring the global workspace when a start names
  no file: a start from another directory must not mix relative paths
  (workspace paths are absolute; check).
- Removing `database_tree_all` and `A` from the default keymap: a
  user `keys.toml` binding them becomes an unknown-command error;
  confirm it is reported, not fatal.
- `leave_databases` is shared with quit; keep it when
  `leave_project` goes.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Relative SQLite paths in a `.env` from the working dir (Phase B) | Taken in the `.env` file's directory | The prompt can name a `.env` anywhere; its `DB_DATABASE` is relative to the app it belongs to, as Laravel reads it |
| New connections "named after the engine (`db` today)" | Always `db`, `db-2`, … | Without a directory to name it after, one plain default; naming by engine would be a new rule outside this change |
| Keep `leave_databases`, "shared with quit" (risk) | Removed with `leave_project` | It had no other caller; quit closes sessions on its own path |
| Docker listing unchanged | `WorkingDir` label and `Running.working_dir` dropped | Only the project filter read them |
| Files list | Also `crates/querion/src/config_files.rs` (warnings of `databases.toml`), `database/edit.rs` and `database/env.rs` (message `no such file`), `disk.rs` tests; `querion-config/src/databases/bind.rs` removed; `instance/tests.rs` rewritten for one socket | Found while removing the code |
| Leftover wording | Doc comments and a form test name that still said "project" reworded (`a_sqlite_file_not_absolute_is_in_the_env_file_directory`) | Definition of done: no `project` left outside compose and glyph code |
| Hit and snapshot tests | Project snapshots deleted, the rest renamed (`dashboard_with_logo_and_menu`, `dashboard_in_a_short_window_drops_the_logo`, `dashboard_is_the_version_and_the_menu`, `dashboard_in_a_narrow_window_cuts_the_labels`) | Their names described projects |

## Status

Implemented (2026-12-05), version 0.3.0 (untagged). Code, tests, docs and
changelog landed; `querion-config`, `querion-editor`, `querion` and
`querion-ui` tests and `make lint` pass in the container; the dashboard,
palette and breadcrumbs snapshots were reviewed and accepted. The full
check is left to the `CI` workflow.

| Deferred | Why | Where it would go |
|---|---|---|
| Recent connections on the dashboard | New feature, not a removal | Phase 3 layout change |
| Window title naming the focused connection | New feature | A later change |
| Cleaning old `sessions/` and `projects.json` | Querion does not delete state it did not write | Never, unless asked |
