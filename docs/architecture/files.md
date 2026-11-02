# Files, paths and logging

Where Glyph keeps its files and how it logs. Lives in the binary
(`crates/glyph`): it reads the environment and writes files, which pure
crates do not. File safety (atomic saves) comes with S13, recovery files
and the panic hook with S16. Introduced by
[change 002](../plans/changes/002-logging-and-paths.md).

## Paths

`Paths::resolve` (`crates/glyph/src/paths.rs`) follows the
[XDG Base Directory Specification](https://specifications.freedesktop.org/basedir-spec/latest/)
with std alone (no `dirs` crate):

| Dir | Variable | Fallback |
|---|---|---|
| Config | `$XDG_CONFIG_HOME/glyph` | `$HOME/.config/glyph` |
| State | `$XDG_STATE_HOME/glyph` | `$HOME/.local/state/glyph` |
| Cache | `$XDG_CACHE_HOME/glyph` | `$HOME/.cache/glyph` |

- A variable counts only if set, non-empty and absolute; relative values
  are ignored, as the spec says. The same holds for `HOME`.
- Repeated or trailing separators are normalised (`/s//` → `/s/glyph`).
- If a dir has neither a valid variable nor a valid `HOME`, `resolve`
  fails naming the variable; the logger then writes to stderr.
- `resolve` takes the environment lookup as a function, so tests never
  read the process environment.
- The state dir is created on start (`ensure_state_dir`) with mode
  `0700`, parents included; existing dirs keep their mode.

The config dir is where [config.md](config.md) files live. The cache
dir has no users yet.

## Config files

`crates/glyph/src/config_files.rs` reads `<config dir>/config.toml` and
`<config dir>/keymap.toml` on start with `fs::read_to_string`, after
logging is up:

- A missing file (or config dir) means the built-in defaults, with no
  warning. Another read error rejects that file.
- `load_config(dir, previous)` and `load_keymap(dir, registry,
  previous)` return the parsed value over the defaults, or `previous`
  for a bad file, and collect one line per problem; `main` logs each at
  `warn`. At start `previous` is the built-in value; reload (S34)
  passes the last good one.
- The keymap is resolved against the built-in registry
  (`Editor::with_builtin_commands()`); nothing uses it before the event
  loop (S11), so `main` only logs its size at `debug`.
- If `Paths::resolve` fails, no file is read and the defaults hold.

## Logging

Facade: `log`. Only the binary depends on it now; other crates add the
edge when they first log. Pure crates may log through the facade, since
it does no I/O itself.

`FileLogger` (`crates/glyph/src/log_file.rs`):

- File: `<state dir>/glyph.log`, opened for append.
- Rotation: when the file is at least 1 MiB, at open or after a write,
  it is renamed to `glyph.log.1` (replacing it) and a new file opened.
  At most about 2 MiB on disk.
- Line: `2026-11-02T10:15:03.123Z INFO 12345 glyph: message` — UTC time
  with milliseconds (truncated), level, pid, target, message, one
  newline. The date comes from `SystemTime` with Howard Hinnant's
  `civil_from_days`; no time crate.
- Each line is one `write_all` under a `Mutex`, no buffering, so lines
  reach the file before a crash. A poisoned lock is recovered.
- Level: `GLYPH_LOG` = `error`, `warn`, `info`, `debug`, `trace` or
  `off`, any case, wins for that run; unset or empty means the
  `log-level` of `config.toml` ([config.md](config.md#configtoml)),
  default `info`; another value is ignored with a warning line naming
  it. Logging starts at the `GLYPH_LOG` level or `info` and is set to
  the final level once `config.toml` is read.
- If the state dir or file cannot be used, the same format goes to
  stderr, after one warning line saying why. Logging never stops the
  editor starting.
- Other crates' records (target not `glyph`, `glyph::…` or
  `glyph_…`: `wgpu_core`, `naga`, `winit`, `calloop`, …) pass only at
  `warn` or worse, unless the level is `trace`, which shows everything
  for a driver bug. No extra `GLYPH_LOG` syntax.

On start `main` logs the version and the log path at `info`, config
problems at `warn`, then the three dirs and the keymap size at `debug`
(after the final level is set). The window adds: at `info` the GPU
adapter, driver and backend, the present mode chosen, and `window
closed`; at `debug` each surface configuration (size, format, mode),
scale factor changes, `Occluded`, startup to first frame and key to
present in µs; at `warn` an invalid `GLYPH_PRESENT_MODE`, a forced
present mode the surface does not offer, and surface timeouts. No line
per idle or blink frame. Fatal errors (no Wayland display, no window,
no GPU adapter, device or surface failure) go to the log at `error`
and to stderr, and the exit code is 1.

`GLYPH_PRESENT_MODE` (`mailbox` or `fifo`, any case) forces the present
mode ([render.md](render.md#frame-pacing)); unset or empty means `Fifo`.

## Open risks

- Writes hit the file on the calling thread (the UI thread later). Fine
  at current volume; if a change logs per keystroke or frame, move
  writes to a logger thread.
- Two instances rotating at once may lose a few lines; the pid shows
  which instance wrote a line.

## Planned

| Item | Where |
|---|---|
| `:log` opens the log in a buffer | S14 |
| Panic hook logging the panic, recovery files | S16 |
| Atomic saves | S13 |
| `tracing` with profiling | S35 |
