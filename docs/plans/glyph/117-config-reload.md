# Change 117 Implementation Plan — Config and theme reload

Roadmap step S34. Glyph reads `config.toml`, `keymap.toml`,
`languages.toml` and the theme file only at start; changing any of
them needs a restart. This change reloads them while Glyph runs: when
one of them is saved (watched through inotify) and on
`:config-reload`. A bad file is rejected whole and the last good value
stays, as at start. `:theme <name>` switches the theme for the run.
Language servers whose settings changed restart. Core functionality,
not an experiment.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [config.md](../../architecture/config.md) (loading, "last
good value"), [files.md](../../architecture/files.md#config-files)
(the binary reads the files), change
[010](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/010-config-and-keymap.md) (parse API taking the previous good
value "so S34 only adds the trigger"), change
[032](032-tree-sitter-highlighting.md) (themes, `:theme` deferred to
S34), [lsp.md](https://github.com/isemenkov/glyph/blob/master/docs/architecture/lsp.md) (servers per language and
root), [concurrency.md](../../architecture/concurrency.md) (workers,
stale results dropped) and the inotify `Watcher` of
`crates/glyph/src/watch.rs` (change 056).

## Scope recap

In scope:

- Reload of `config.toml`, the theme it names, `keymap.toml` and
  `languages.toml`, read and parsed on a worker, applied on the UI
  thread to the editor, every window (shown and parked) and the
  binary's own state.
- Triggers: a watch on the config dir and its `themes/` dir (one
  debounce window per burst of writes), and the typed command
  `:config-reload` (registry command `config_reload`, no default key).
- Every `config.toml` key takes effect on reload, with the exceptions
  in Decisions (`restore-session` restoring, which only a start does).
- Font changes (`font-family`, `font-size`, `ligatures`) re-shape and
  re-lay out every window.
- `:theme <name>`: the theme for this run, without writing
  `config.toml`; `:theme` alone names the theme in use; `tab` completes
  theme names (built-in and `themes/*.toml`).
- Language servers whose `[language.language-server]` changed restart
  with the new settings; ones whose language lost its server stop;
  documents whose language or grammar changed take the new one.
- Messages for what happened, tests, docs, changelog, version.

Out of scope:

- A `line-height` key (asked about while planning): a new setting, not
  a reload; deferred.
- A theme picker with live preview.
- A light variant of the dashboard logo (change 053 deferral).
- Writing `config.toml` from Glyph (`:set`, persisting `:theme`).
- Re-running the `[experimental]` list sync on reload.
- Watching config files that are symlinks into another directory
  (see Decisions; `:config-reload` covers them).

## Sources of truth

- `crates/glyph/src/config_files.rs` (`load`, `load_config`,
  `load_theme`, `load_languages`, `load_keymap`, `startup_message`,
  `reject`).
- `crates/glyph/src/main.rs` (start: load, log, log level, sync).
- `crates/glyph/src/app.rs` (`run`, `apply_settings`, `options`,
  `text_settings`, `theme`, `new_compositor`, `sync_window`, `parked`,
  `pointer_on`, `scroll_lines`, `Outcome`, `Latest`).
- `crates/glyph/src/watch.rs` (`Watcher`, `Spec`, `Changed`,
  `DEBOUNCE`) and its use in `crates/glyph/src/git.rs`.
- `crates/glyph/src/lsp.rs` (`ServerKey`, `Server::config`, `start`,
  `restart`, `forget_documents`).
- `crates/glyph-editor/src/editor.rs` (`set_languages`,
  `pick_language`, `set_keymap`, the `set_*` setters),
  `typed.rs` (`TypedCommand`, `lsp_restart`), `prompt.rs`
  (completion).
- `crates/glyph-ui/src/compositor.rs` (`Compositor::new(theme)`,
  `set_options`), `theme.rs`.
- `crates/glyph-render/src/text.rs` (`TextSystem::set_settings`).
- `crates/glyph/src/session.rs` (`Files`, the `restore` flag).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Core | Maintainer's call. A planned roadmap step that re-runs the existing loaders |
| Trigger | Watch + `:config-reload` | Maintainer's call. Saving a file is the natural "apply"; the command covers what the watch cannot see (symlinked files, a watch that failed to start) |
| What is watched | A second `Watcher<ConfigKey>` (own inotify instance) on the config dir and `themes/`, non-recursive; changes under a name other than the four files or `themes/*.toml` are ignored by `Spec::ignore` | Keeping it apart from git's watcher keeps the two lifetimes independent (git watches come and go with repositories). One extra inotify instance per process is the cost; the default limit is 128 per user. Watching dirs, not files, catches saves by rename (Glyph's own `save_over`, most editors) |
| Config dir missing | Start makes it (the experiments sync creates `config.toml`), so it exists; if the watch cannot start, `warn` once (`cannot watch the config dir, use :config-reload: …`) and go on | No silent failure; the command still works |
| Symlinked files | Not followed: a `config.toml` that is a symlink into a dotfiles repo is reloaded by `:config-reload`, or when the link itself changes | inotify on the link's directory does not see writes to the target. Following targets means watching arbitrary other dirs and re-resolving on change; deferred |
| Debounce | `watch::DEBOUNCE` (200 ms), already per key | Editors write temp file + rename, sometimes twice |
| What one reload reads | All four files every time (theme by the new `config.toml`'s name), whatever changed | A theme depends on `config.toml`; `keymap.toml` resolves against experiments from `config.toml`. Reading all is four small files and gives one consistent snapshot |
| Where reading happens | On a worker: read and parse `config.toml`, the theme, `languages.toml`, and parse `keymap.toml` into a `KeymapFile`; the UI thread resolves the keymap against the `Registry` and applies. Results through `Latest`, so an older reload landing after a newer one is dropped | No file I/O on the UI thread (concurrency.md). `Registry` stays on the UI thread |
| Bad file | As at start: rejected whole, the current value kept (`previous` = what is in use, no longer the built-in), each problem at `warn`, the first in the minibuffer with ` (N more in the log)` | Same rules as start; the loaders already take `previous` |
| Success message | `reloaded <files>` naming the files whose result changed (`reloaded config.toml, keymap.toml`); nothing changed: `config unchanged` on `:config-reload`, no message from the watch | Feedback after saving, without noise from a write that changed nothing (an editor touching the file) |
| Applying only what changed | Each group (editor settings, panel sizes, UI options, theme, font, keymap, languages, log level, mouse) is applied only when it differs from the current one. Panel sizes per key: a size is set only when its config value changed | A reload for an unrelated key must not reset a dock the user resized, nor clear pending keys, nor re-pick languages |
| Keymap | `set_keymap` when the resolved keymap differs; this clears pending keys | Pending keys built against the old keymap may not be a prefix any more |
| Experiments | `set_experiments` on change, then the keymap resolves with the new set | Same order as start |
| Font | `TextSystem::set_settings(text_settings(config))`, then every window re-lays out on its next frame (cell size, rows, columns, scroll clamps) as after a scale factor change; atlas entries of the old font age out by `trim` | `set_settings` already re-resolves the family; the layout follows the cell size every frame |
| Theme | New `Compositor::set_theme`, called on the shown and every parked compositor; colors resolve at draw time | New windows take `self.compositor.theme()`, so all stay equal |
| `:theme <name>` | Typed command, `ArgKind::Optional`. With a name: `Request::SetTheme { name }`, the binary loads it on a worker by `load_theme` rules and applies it over the current `[colors]` overrides; the name is kept as the run's theme. Without: message `theme <name>`. Unknown name: `no theme named <name>`, nothing changes; bad file: its errors as on reload, nothing changes | Maintainer's call. `[colors]` stays the user's override layer, as at start |
| `:theme` vs reload | A config reload uses the theme `config.toml` names again and drops the run's theme | Maintainer's call; the file is the source of truth, and saving it is an explicit act |
| Theme name completion | `TypedCommand` gains an optional argument completer; `tab` after `theme ` completes like command names, from `Editor::theme_names()`, which the binary sets (built-in names plus `themes/*.toml` stems) at start and on each reload | Prompt completion today completes names only; a generic completer is the smallest piece that fits the existing `tab` rules |
| Language servers | Maintainer's call: `Lsp::reconfigure(&Languages)` after `set_languages`. For each running server: language gone or without a server → shut down and forget its documents; config differs (`command`, `args`, `initialization-options`) → store the new config, `restart`; same → untouched | `pick_language` handles a document whose language changes; a same-language config change needs the binary, which owns `Server::config` |
| Formatter, auto-pairs per language | Read from `Languages` when used, so they follow `set_languages` | Nothing to restart |
| `log-level` | `log::set_max_level(effective_level(env, new))`; `GLYPH_LOG` still wins | Same rule as start |
| `restore-session` | On reload it decides whether quit writes the workspace; restoring stays a start-only act | The only effect left after start is the quit write; a doc row says so |
| `[experimental]` sync | Not on reload | Writing `config.toml` while the user edits it would reload their buffer under them; the list only changes with a new binary, which a start syncs |
| Messages | Facts only, no doc paths or change numbers | Process rule |
| Version bump | Patch, untagged: `0.7.1` | New backwards-compatible feature before 1.0 |

## Files created / modified

Created:

- `docs/plans/changes/117-config-reload.md` (this file)
- `crates/glyph/src/config_watch.rs` (the `Watcher` spec, key, ignore
  rule)

Modified:

- `crates/glyph/src/config_files.rs` (split read/parse from apply;
  `Reloaded` snapshot; `theme_names`; diff of two loads)
- `crates/glyph/src/main.rs` (keep what reload needs: env log level,
  config dir)
- `crates/glyph/src/app.rs` (`Outcome::ConfigLoaded`,
  `Outcome::ThemeLoaded`, watcher start, apply per group, all
  compositors, font, run's theme)
- `crates/glyph/src/lsp.rs` (`reconfigure`)
- `crates/glyph/src/session.rs` (quit write follows `restore-session`)
- `crates/glyph-ui/src/compositor.rs` (`set_theme`)
- `crates/glyph-editor/src/typed.rs` (`config-reload`, `theme`,
  argument completer), `prompt.rs` (argument completion),
  `commands.rs` (`config_reload`), `editor.rs` (`Request::ReloadConfig`,
  `Request::SetTheme`, `theme_names`)
- Tests in the crates above
- `Cargo.toml` (version), `Cargo.lock`
- `docs/architecture/config.md`, `files.md`, `editing-model.md`
  (typed commands, prompt completion), `lsp.md`, `concurrency.md`
  (new jobs), `docs/keymap.md` only if the command list there names
  unbound commands, `CHANGELOG.md`, `docs/roadmap.md` (row; S34 noted
  as change 117)

## Phase A — Loading as a snapshot

1. `config_files::read_all(dir, run_theme: Option<&str>) -> Read`
   (worker side): file texts parsed into `UserConfig` + warnings,
   `Theme`, `Languages` user part, `KeymapFile`, or their errors;
   plus `theme_names`.
2. `config_files::resolve(read, current, registry) -> Loaded` (UI
   side): the existing rules with `current` as `previous`. Start uses
   the same two calls with the built-in values, so start and reload
   share one path.
3. `Loaded::changes(&current) -> Changes`: which groups differ.
4. Tests: start behaviour unchanged (existing tests), a bad file keeps
   the current value not the built-in, changes reported per group.

## Phase B — Applying

1. `App::apply_loaded(loaded, changes, trigger)`: per group as in
   Decisions; panel sizes per key; log level; mouse and scroll lines;
   `ui_options` and theme into the shown and parked compositors
   (`Compositor::set_theme`); font into `TextSystem`; keymap; editor
   setters; `set_languages` then `Lsp::reconfigure`.
2. Messages: problems first; else `reloaded <files>`; else
   `config unchanged` for the command only.
3. `restore-session` into the session saver.

## Phase C — Triggers

1. `config_reload` registry command and `:config-reload` typed command
   → `Request::ReloadConfig`; the binary spawns the read job through a
   `Latest`.
2. `config_watch`: start after the first window opens; changes →
   the same job. Watch start failure: one `warn`.

## Phase D — `:theme`

1. `theme` typed command, `Request::SetTheme`, worker load,
   `Outcome::ThemeLoaded`, applied over `[colors]`, kept as the run's
   theme; reload drops it.
2. Argument completer on `TypedCommand`, prompt `tab` after a command
   with one; `Editor::theme_names`.

## Phase E — Language servers

1. `Lsp::reconfigure`: stop, restart or keep per server as in
   Decisions; messages `restarting <command>` as `:lsp-restart`.

## Phase F — Docs and check

1. config.md (reload section replacing the "S34" notes), files.md,
   editing-model.md, lsp.md, concurrency.md, changelog, version,
   roadmap row, plan status.
2. `df -h /`, `make ci`, clear the incremental cache.

## Tests

- Snapshot: each file good / bad / missing / unreadable on reload;
  bad keeps the current (not built-in) value with its problems and the
  `not applied, keeping the previous …` line.
- Changes: one key changed → only its group applied; a panel size
  changed in the config sets that dock, an unrelated change leaves a
  resized dock alone; equal keymap → pending keys kept.
- Theme: reload with a new `theme` applies its colors under `[colors]`;
  a theme file edit is picked up; unknown theme → message, Mocha as at
  start.
- `:theme x`: applied, `[colors]` kept over it; `:theme` names it;
  unknown name and bad file change nothing; a reload drops the run's
  theme; `tab` completes `themes/*.toml` and built-in names.
- Windows: two linked windows both get the new theme and options; a
  window opened after the reload too.
- Font: new `font-size` → `TextSystem::settings()` and line height
  follow; ligatures off re-shapes.
- Languages: a document's grammar changes with its entry; a server
  whose args changed restarts (scripted fake server: shutdown, start
  with new args, documents reopened); unchanged server untouched;
  removed server shut down and diagnostics cleared.
- Log level follows; `GLYPH_LOG` still wins.
- Watch: writing `config.toml` by rename and in place triggers one
  reload per debounce window; a write to an unrelated file in the dir
  does not; stale job result dropped (`Latest`).
- Experiments: turning one on resolves a keymap binding to its `exp_`
  command without the warning.
- `make ci`.

## Definition of done

- Saving any of the four files, or `:config-reload`, applies it while
  running; bad files keep the last good value with the problems shown;
  `:theme` switches for the run; changed servers restart.
- Version `0.7.1`, `CHANGELOG.md` `## [0.7.1] - <date> (untagged)`,
  **Added**: "Config reload: saving `config.toml`, `keymap.toml`,
  `languages.toml` or the theme file applies it at once, and
  `:config-reload` reloads them; a bad file keeps the last good
  settings. Language servers whose settings changed restart.";
  "`:theme <name>` switches the theme until the next config reload."
- Docs updated, roadmap row and plan status filled, `make ci` passes.

## Open risks to watch during implementation

- Saving `config.toml` from Glyph: the save's own rename fires the
  watch, and the disk-change check of that buffer must not see the
  reload as an outside change (it is not one; the file is the same).
- Font change mid-frame: the atlas and cached shaped lines keyed by
  the old settings must not be reused (`settings_key` covers it;
  check).
- Parked windows have no `running` surface until shown; theme and
  options must still reach their compositors.
- `Lsp::reconfigure` racing a server's own crash restart (generation
  check in `current`).
- A theme reload while the dashboard shows: the logo is unchanged
  (no light variant yet); acceptable, deferred.
- `session::Files` takes `restore` at construction; changing it may
  need a setter rather than rebuilding the files.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Registry command `config_reload` and typed `:config-reload` | Typed `:config-reload` only, as `:lsp-restart` | Maintainer's call: an unbound registry command breaks rule 4 of `docs/keymap.md` ("every built-in command has a key"), which a test checks |
| Watch starts after the first window opens | Starts in `app::run`, before the event loop | The config dir exists from start (the experiments sync makes it); waiting for a window gains nothing |
| `read_all(dir, run_theme)` | `read_all(dir, previous, languages)`; `:theme` reads through `config_files::switch_theme` | A reload drops the run's theme (Decisions), so the read never needs it |
| Bad theme file keeps "the current value" (Decisions) | `load_theme` takes `previous`: the theme in use on reload, the built-in default at start | Start behaves as before (the only built-in theme is the default); the message already said `keeping the previous theme` |
| Theme names from the binary | Plus `ThemeFile::builtin_names` in `glyph-config` | The built-in list is private to `glyph-config` |
| "Optional argument completer" | `TypedCommand::completes: Option<Completes>` (`Completes::Themes`) | A function taking the editor cannot run while the prompt is borrowed for completion; the enum names the list |
| `restarting <command>` as its own message | Appended to the reload message: `reloaded languages.toml; restarting <command>` | The reload message is set after the restart and would hide it |
| Pending keys cleared by `set_keymap` | In every window, not only the active one | A parked window's pending keys were built against the old keymap too |
| — | Without a config dir `:config-reload` says `no config dir, nothing to reload` | Reading nothing would reset every setting to the defaults |
| — | Fix in the language server task: once its command channel closes (restart, stop) it stops polling the channel | Found by this change's test: a closed channel is ready at once, so the task spun and never read the server's output; the old server never exited after `:lsp-restart` of a running one. Needed for restarts on reload; changelog **Fixed** |
| Tests through the app: two windows get the theme, font re-layout, log level, `GLYPH_LOG` winning, experiments resolving the keymap | Not written as automated tests; the parts are tested (loader, changes, messages, session restore, theme switch, LSP reconfigure, watch, prompt) | `App` needs a Wayland event loop; there is no harness for it. The keymap resolves against the registry, which holds every `exp_` command whatever the experiments, so no experiment test applies. Check by hand on Locus |

## Status

Planned 2026-11-15. Implemented 2026-11-15, `0.7.1` (untagged);
`make ci` passes. A check by hand on Locus (two windows, a font
change, a theme file edit) is pending.

| Deferred | Why | Where it would go |
|---|---|---|
| `line-height` key | A new setting, asked about while planning; not part of reload | Its own change |
| Following symlinked config files | Needs watching other dirs and re-resolving links | Follow-up if asked for |
| Theme picker with live preview | Bigger scope; `:theme` covers switching | Follow-up |
| Light dashboard logo | One built-in theme; needs a second asset and a rule to pick it | With a light built-in theme |
| `:set` and persisting `:theme` | Writing `config.toml` from Glyph is its own feature | Later change |
