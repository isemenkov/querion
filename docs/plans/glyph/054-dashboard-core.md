# Change 054 Implementation Plan — Dashboard as a core feature

The start dashboard of change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md) leaves the
experiments: a start with no file and no workspace to restore shows it
without `[experimental] dashboard = true`, and `exp_dashboard` becomes
`dashboard`. The compiled-in sample it replaced goes, since nothing
shows it any more. The dashboard's Quit row, which over splits closed
one view (open in 053), now quits Glyph.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md),
[config.md](../../architecture/config.md#experimental-features) and
[process.md](../../process.md#experimental-features) (promotion).

## Scope recap

In scope:

- **No gate:** `"dashboard"` leaves `EXPERIMENTS` (the list is empty;
  the mechanism of change 043 stays). A bare start (no file, no
  workspace restored, or every restored file failed) always shows the
  dashboard over an empty scratch. A config still holding
  `[experimental] dashboard = true` gets the existing warning
  `config.toml:N: no experimental feature named dashboard, ignored`.
- **Command:** `exp_dashboard` is renamed `dashboard` (doc "Show the
  start dashboard over the panes."), in the palette and as
  `:dashboard`, bound by no default key. A `keymap.toml` binding to
  `exp_dashboard` gets the existing warning `no command named
  exp_dashboard, ignored`.
- **Quit row:** runs `:quit-all` instead of `:quit`, so it quits Glyph
  with splits open; its keys show `:qa`. Modified documents stop it as
  `:qa` does.
- **Sample removed:** `crates/glyph/src/sample.rs` and its use go.
  `Fresh` (scratch text or dashboard) is no longer needed: a restore
  whose every file failed shows the dashboard over an empty scratch;
  `restore_session` loses its `fresh` argument.
- **Docs:** `config.md` (experiment row removed, table says none),
  `editing-model.md` (dashboard section, fresh start), `files.md`
  (start-up choice, restore), `ui.md` (no experiment note), `scope.md`
  (no "experiment"), roadmap row of 053 unchanged, `CHANGELOG.md`.

Out of scope:

- A config key to turn the dashboard off or choose its rows (053's
  deferred "menu and logo in `config.toml`" stays deferred).
- A default key for `dashboard`.
- Recent files, light-theme logo (053's deferral table).

## Sources of truth

- [process.md](../../process.md#experimental-features): promotion drops
  the gate, renames `exp_` commands, is a patch before 1.0, removes the
  row in `config.md`.
- `crates/glyph-config/src/experimental.rs` (`EXPERIMENTS`),
  `crates/glyph-editor/src/commands.rs` (`exp_dashboard`),
  `dashboard.rs` (`MENU`), `session.rs` (`Fresh`, `restore_failed`),
  `crates/glyph/src/app.rs` (`start_editor`), `sample.rs`,
  `typed.rs` (`quit-all`, alias `qa`).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Switchable | No config key; always on at a bare start | The maintainer asked to move it to core as implemented; a key with no request to turn it off would only widen the scope. Deferred in 053's table |
| Sample | Removed | With the dashboard always on, no start shows it; keeping it would be dead code compiled into the binary |
| Command name | `dashboard`, no default key | Matches the noun-named registered commands (`file_picker`, `command_palette`); no key is free and obvious, and the dashboard is a start screen first |
| Quit row | `:quit-all` | "Quit" on a start screen means leave Glyph; `:quit` over splits closed one view (053 open item) |
| `EXPERIMENTS` | Empty list, mechanism kept | Change 043's gate serves future experiments |
| Version | 0.3.7, patch, untagged | Promoting an experiment before 1.0 is a patch |

## Files created / modified

| File | Change |
|---|---|
| `Cargo.toml`, `Cargo.lock` | Version 0.3.7 |
| `crates/glyph-config/src/experimental.rs` | `EXPERIMENTS` empty |
| `crates/glyph-editor/src/commands.rs` | `exp_dashboard` → `dashboard` |
| `crates/glyph-editor/src/dashboard.rs` | Quit row `quit-all`; unit test of its keys |
| `crates/glyph-editor/src/session.rs` | `Fresh` removed; `restore_session` and `restore_failed` show the dashboard |
| `crates/glyph-editor/src/lib.rs` | `Fresh` export removed |
| `crates/glyph-editor/tests/dashboard.rs`, `tests/session*.rs`, `tests/commands.rs` | No experiment set-up; `dashboard` name; restore without `Fresh` |
| `crates/glyph/src/app.rs` | `start_editor` without the experiment or the sample; its tests |
| `crates/glyph/src/sample.rs` | Deleted |
| Docs | As in the scope; `CHANGELOG.md`, `docs/roadmap.md`, this plan |

## Phase A — Code

Drop the gate, rename the command, change the Quit row, remove `Fresh`
and the sample; adjust the tests.

## Phase B — Docs and release

Docs, changelog, version, `make ci`.

## Tests

- `glyph` unit: a bare start shows the dashboard over an empty scratch
  with default experiments; a file or a restored workspace shows none.
- `glyph-editor`: `dashboard` is registered and shows it; no
  `exp_dashboard` command; a keymap binding `exp_dashboard` warns and
  is ignored; a restore whose every file failed shows the dashboard;
  the Quit row's keys are `:qa` and running it with splits quits.
- `glyph-config`: `[experimental] dashboard = true` is a warning.
- Existing dashboard scene, hit and key tests pass unchanged.

## Definition of done

- Version 0.3.7; `## [0.3.7] - 2026-11-07 (untagged)` in
  `CHANGELOG.md` (Changed: dashboard no longer experimental, command
  renamed; Removed: the sample; Fixed: Quit row).
- `config.md` experiment table has no `dashboard` row; docs updated.
- Roadmap row filled; this plan's status set.
- `make ci` passes.

## Open risks to watch during implementation

- Tests outside the dashboard ones may rely on the sample text at a
  bare start; they move to an explicit document.
- An empty `EXPERIMENTS` may trip a lint (empty loop, unused import);
  fix in the test, not by keeping a fake name.

## Deviations

- `crates/glyph-ui/tests/common/mod.rs` also turned the experiment on
  for the scene tests; the set-up went. Four dashboard snapshots show
  `:qa`, two palette snapshots count one more command (`dashboard` is
  listed now).
- `tests/keymap.rs` (unbound commands) and the cursor-model proptest
  of `tests/commands.rs` list `dashboard` by name, as they did through
  the `exp_` prefix before.
- `crates/glyph/src/disk.rs` test lost its `Fresh` argument;
  `render.md` gained a line that the sample is gone.
- An extra test runs `:dashboard`.

## Status

Implemented 2026-11-07, 0.3.7 (untagged). `make ci` passes.

| Deferred | Why | Where it would go |
|---|---|---|
| Config key to turn the dashboard off or pick its rows | Not asked for | Follow-up |
| Default key for `dashboard` | No free, obvious key | Follow-up if wanted |
