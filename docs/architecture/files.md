# Files, paths and logging

Where Glyph keeps its files and how it logs. Lives in the binary
(`crates/glyph`): it reads the environment and writes files, which pure
crates do not. Opening and saving files came with
[change 021](../plans/changes/021-open-and-save.md) (S13), recovery
files and the panic hook come with S16. Introduced by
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

## Command line

`glyph [--] [FILE]` (`parse_args` in `crates/glyph/src/main.rs`): one
optional path, made absolute with `std::path::absolute` (not
canonicalized, so the status bar shows the name typed and a symlink
stays a symlink). `--` ends options so a file may start with `-`; any
other `-…` argument or a second path prints the error and
`usage: glyph [--] [FILE]` to stderr and exits with code 2. Without a
path the compiled-in sample is the scratch document. With one the
scratch stays empty and `Request::Open` is queued before the event
loop; the read runs on a worker, so the first frame does not wait for
it.

## Reading files

`file::read` (`crates/glyph/src/file.rs`), on a worker:

- `stat` the path first and refuse anything but a regular file
  (`not a regular file`), so a FIFO cannot block the open; then open,
  `fstat` the handle (checked again, and the [stamp](#stamps) taken
  from it).
- Read an 8 KiB head: a UTF-8 byte order mark is stripped
  (`Encoding::Utf8Bom` on the document), a NUL byte in it marks the
  file binary.
- `Rope::from_reader(head.chain(file))` decodes the rest, so a sequence
  split at the head boundary is fine and valid files keep the measured
  open peak ([core.md](core.md#limits)). On `InvalidData` the file is
  read again whole and decoded with `String::from_utf8_lossy` (U+FFFD
  for bad bytes).
- Line endings stay as they are in the rope (`\r\n` included), so mixed
  files round-trip byte for byte; `Document::line_ending()` comes from
  the first break and is what newline commands insert
  ([editing-model.md](editing-model.md#editor-state)).
- Invalid UTF-8 opens read-only `InvalidUtf8`, a NUL in the head
  read-only `Binary` (binary wins). Read-only documents refuse edits
  and saves; a lossy decode is never written back.
- Results (`disk::Disk::opened`): the document opens in the focused
  view and the unmodified scratch closes; a missing file opens empty
  with the path and the message `new file`, and the first save creates
  it; any other error is the message `cannot open <path>: <reason>` and
  the scratch stays. A read-only file says `<name> is read-only:
  <reason>`.

## Saving

`write` (`C-s` in normal and insert mode) queues `Request::Save` with
a rope clone, the version and the history revision; it seals the
history so typing after it starts a new revision. `file::save(path,
text, encoding, expected stamp)` on a worker:

1. Resolve the target with `fs::canonicalize`, or the canonical parent
   plus the name for a new file. A symlink is followed and its target
   replaced, so the link stays a link; a dangling symlink fails.
2. Compare the target's stamp with the expected one (none: no file).
   Different → `<name> changed on disk; not saved`, nothing written.
3. Temp file `.<name>.glyph-<pid>-<n>` in the target's directory,
   `create_new` (a counter retries on `AlreadyExists`), mode `0o600`
   for an existing file, `0o666` less the umask for a new one.
4. Write the BOM if any, then the rope's chunks through a 64 KiB
   `BufWriter`.
5. Existing file: `fchown` to its owner and group (`EPERM` → group
   alone, then nothing), then its mode with set-id bits: owner first
   because `chown` clears them.
6. `sync_all`, `rename` over the target, `sync_all` on the directory;
   the stamp is taken from the still open handle after the rename
   (Linux updates `ctime` on rename). Any error before the rename
   removes the temp file.

Fallbacks: a file with other hard links (`nlink > 1`), or one whose
directory refuses the temp file with `PermissionDenied`, is written in
place (truncate, write, `sync_all`), keeping inode, links, owner and
mode. When the directory allows it the new text is first written and
synced to a temp file, removed after the overwrite and kept if the
overwrite fails; without a writable directory the in-place write is
not crash-safe.

Outcomes (`Disk::saved`): `<name> saved` (`info` in the log) and the
document reads unmodified at the saved revision, even when it moved on
since; the failure messages above or `cannot save <name>: <reason>`
(`warn`).

**Forced saves and save as** (change
[022](../plans/changes/022-minibuffer-and-commands.md)). `:write!`
sends `Save { force: true }`: `file::save_over` skips the stamp
comparison, the way past `changed on disk; not saved`. `:write <path>`
sends `Save { rename: true }`; `Disk::save` resolves the path as for
`:open` (below), and a path equal to the document's own is a plain
save. Otherwise the job expects no file there: an existing one is
kept with `<name> exists; :write! to overwrite`, unless forced. On
success the document takes the path (`Editor::set_path`) and the new
stamp, so later saves and checks use the new file.

**Typed paths.** `:open` and `:write` paths are resolved in the binary
by `paths::typed`: `~` and `~/…` under `HOME` when it is absolute
(otherwise kept literally), then `std::path::absolute` against the
working directory, not canonicalised, as for the command line. A path
already open shows that document (`Editor::document_at`,
`show_document`) instead of reading the file again, so two documents
never race saves to one file. `:log` opens the log file through the
same path; with logging on stderr the message is `no log file, logging
to stderr`.

**One save per document at a time.** `Disk` runs at most one save job
per document; a `write` while one runs is held, a newer held one
replaces it, and when the running one finishes the held one starts
with the stamp just returned. A held request not newer than the one
that finished is dropped. Two parallel saves could rename in either
order and leave the older text, and the second would see the first's
stamp as a change on disk.

## Stamps

`Stamp { dev, ino, len, mtime, ctime }` (nanoseconds), kept per
document by `Disk`, from the handle on open, save and reload. `ctime`
cannot be set from user space, so it catches rewrites that restore
size and mtime (`touch -d`, `git checkout`); `ino` catches tools that
rename a new file over the old one.

## Changes on disk

On `WindowEvent::Focused(true)` one blocking job gets the document,
version, path, stamp and a rope clone of every document with a path
and no save running (Glyph would otherwise see its own write). It
stats each file, reads the changed ones and computes the reload change
against the clone (`file::diff`: common char prefix and suffix, found
over the rope chunks byte by byte and cut on char boundaries, one
replace of the middle). Back on the UI thread, skipping documents a
save started on since:

- Unmodified and still at that version: `Editor::reload`, message
  `<name> reloaded` (none when the text is the same, e.g. after
  `chmod`). Cursors outside the changed region stay where they were;
  undo brings the old text back.
- Modified: message `<name> changed on disk`; the stamp is kept, so
  the next save refuses.
- Deleted: message `<name> was deleted on disk`; the document reads
  modified and its next save creates the file.
- Edited since the check: nothing; the next focus checks again.

## Known limits

- The stat-then-rename window: another writer between the check and
  the rename loses its change. Inherent without file locking.
- `rename` drops extended attributes, ACLs and SELinux labels; owner
  and mode are kept. Copying them needs `rustix` or `libc`.
- `ctime` also moves on `chmod`, so a permission change reads as a
  change on disk: a no-op reload for an unmodified document, a false
  conflict for a modified one.
- A save running when the window is closed twice is not waited for;
  the original survives the rename and a temp file may stay (S16
  cleans stale temp files). A single close or `:quit` waits for it
  ([concurrency.md](concurrency.md)).
- A check result for a path a document left by `:write <path>` is
  dropped; the next focus checks the new path.
- Only focus gain checks the disk; no `notify` watching.
- One changed region per reload: a reload with several changes moves
  cursors between them to the end of the replaced span.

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
| Panic hook logging the panic, recovery files, stale temp files | S16 |
| Encodings other than UTF-8 | Later change |
| `tracing` with profiling | S35 |
