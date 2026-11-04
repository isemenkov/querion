# Testing

Source: both research docs, "Testing" and "Risk" sections.

- Runner: `cargo nextest` (`.config/nextest.toml`), via `make test` /
  `make ci` in the dev container. No GitHub CI.
- `make ci`: fmt check, clippy (`-D warnings`, pedantic), nextest, doc
  tests, `cargo deny`. Which changes run it, and which run less or
  nothing: [process.md](../process.md#building-and-testing).

## By layer

| Layer | Tests |
|---|---|
| `glyph-core` | `proptest`: apply then invert restores the text; compose equals sequential apply; mapping through a composition equals mapping in sequence outside replaced spans; mapped selections stay normalized and in bounds; offset ↔ line/column round-trips; clones are independent; rope agrees with a `String` reference model. undo history checked step by step against a model that keeps the text of every revision and predicts merges (undo, redo, jumps, seals, pauses; each returned transaction replays the step), undo to the root restores the original, a jump to any revision gives its text. Unit tests for undo tree branching and grouping. `keep_breaks` (since change 026): a `\n` inserted after a lone `\r` (LF and CRLF endings), text ending in `\r` inserted before a `\n`, a deletion between them, an edit joining on both sides, several edits in one set, the lone `\r`s before a join taking an LF ending, no fix for pairs inside one inserted text, for a `\r` or `\n` that was half of a `\r\n` and for edits not next to a `\r`, the length check; the fixed text keeps the line count; `map_kept` keeps positions next to their chars. |
| `glyph-editor` | Unit tests for open / close / focus, ids, the whole-file flag, edits from one view mapping the others, undo / redo, versions, seal rules for modes, focus and commands, registry, `Context` and requests, with test-only commands. `proptest`: two or three views on one document under random edits (multi-range, multi-byte), selections, undo, redo and focus changes follow a `String` model with a revision tree; every selection stays in bounds and the version counts text changes (the model keeps breaks with `keep_breaks`); undo to the root restores the original. Commands (S07 on) run without a window: input text + selections + command → expected text + selections, one `case(mode, before, command, after)` line each, written in a test-only notation (`tests/common`): `#[`…`]#` the primary range, `#(`…`)#` the others, `\|` the head, so `"he#[l\|]#lo"` is a block on the first `l` and `#[\|]#` a gap. `proptest`: random text (multi-byte, clusters, mixed breaks), cursors and sequences of built-in commands, typed text and counts keep every range on grapheme boundaries and in the cursor model of its mode; undo to the root restores the text. Saved seeds in `tests/*.proptest-regressions` run first. Lone `\r` (since change 026): a linewise `P` after a lone-`\r` line, `enter`, `d`, backspace and delete, and typed `\n` or text ending in `\r` next to a lone `\r` keep every line break (LF and CRLF documents), and undo restores the text. Scrolling (since change 015): unit tests of the top line for a cursor inside, below and above the view, on the last lines, in views of height 0, 1, 2, 3, 4 and 7 (scroll-off shrinking), `set_view_height`, an edit clamping another view's top line and undo scrolling back; `tests/scroll.rs`: built-in commands and typing scroll the focused view; `proptest`: after any selection in a view of height ≥ 1 the primary cursor's line is visible and the top line exists. `cursor_position` and `grapheme_column`; line ending detection (empty, LF, CRLF first, mixed, lone CR). Key dispatch (`tests/keys.rs`, since change 016): keys in key notation through the built-in keymap, text + selections + keys → text + selections: a key, a count, `0` extending a count and dropped alone, count saturation, sequences waiting and running, an unbound key or `esc` cancelling the pending input, typing in insert mode as one undo step, `C-` / `A-` and control text not typed, unbound text in normal mode ignored, the US fallback in normal mode and for `C-` keys in insert mode but not for typed text, mode, focus and keymap changes clearing the pending input, arrows and `home` / `end`; `proptest`: random keys never panic, the pending keys are always a bound prefix and the count stays within `MAX_COUNT`. `Keymap::resolve` rejects normal-mode bindings that start with a digit. `is_current` (since change 017): a fresh document at version 0, an edit and an undo making the old version stale, a closed document. Files (`tests/files.rs`, since change 021): `open_file` replacing an unmodified scratch and keeping a modified one; a read-only document refusing `apply`, `undo`, `redo`, `insert_text`, deleting, newline, `open_below` and `write` with text and version unchanged while motions and mode changes run; modified following the saved revision (edit, undo back, a save of an older revision, another undo branch, `mark_unsaved`); `insert_newline` and `open_below` inserting `\r\n` in a CRLF document; `write` requests and its no-path error; `reload` keeping cursors outside the change, settling one inside it in both modes, mapping other views, undoing in one step, refusing a stale version, switching read-only and encoding, an identity reload keeping the version; the message cleared by the next key. Prompt and `:` commands (`tests/prompt.rs`, since change 022): `:` opening the prompt and clearing the message; editing over a combining cluster and a ZWJ emoji, `home` / `end` / `C-a` / `C-e`, `C-u`, `C-w`, a `C-` key found through its fallback; `backspace` on an empty line, `esc` and `C-c` cancelling without running; input method text going into the prompt; keymap bindings not running while it is open; history recall, prefix search, no repeated lines, capped at `HISTORY_LEN`; registry fallback (`:undo`) and its refusal with `!` or an argument, unknown names, missing and unwanted arguments; completion by common prefix, cycling, `S-tab`, no match; `:open` queuing the path as typed and showing an open document; `:write` plain, `!`, to a path, read-only and no-path errors; `:quit` with nothing modified, the question and `y` saving every modified document, `n`, `esc`, a scratch offering no save, a hidden modified document counted; `:wq`, `:wq!`, `:log`; typed command names unique. Unit tests of the line parser, name lookup and argument checks. Registers (`tests/registers.rs`, since change 023): `x` with its break, again and with a count, on the last line and the end cursor, `%`, `x` and `%` doing nothing in insert mode; `i` / `a` on a line selection and a motion collapsing it; linewise `p` / `P` (also after a last line without a break, and of a line ended by a lone `\r`, before an empty line keeping both breaks), charwise, counts, one undo step; `d` yanking, `A-d` and `"_d` not, named registers apart, empty and unknown registers as errors; the `"` prefix with a count on either side, in the pending keys, `esc` after it and a name through the fallback; `C-r` in the typing step and `C-r esc`; pasted breaks taking the document's line ending (lone `\r` kept); grapheme clusters kept whole; system registers queuing `SetSelection`, a paste waiting and replaying held keys and text in order, a timeout and `esc` replaying without pasting, a late result dropped, a paste held behind another, paste errors, an empty paste, an owned or unavailable clipboard pasting the kept value, the held-input cap, read-only and oversize pastes refused; the automatic primary selection offered once per range, not for blocks, off by default in the helper and by `set_primary_selection`, and after a paste's replay. `register` unit tests: names, values, black hole, ownership, the unavailable message once, `ClipText` joins. `Keymap::resolve` also rejects bindings starting with `"` (normal) or `C-r` (insert). Recovery (`tests/recovery.rs`, since change 024): `offer_recovery` opening the prompt with one and several names, waiting behind an open `:` line until `esc` or `close_prompt`, an empty list giving `nothing to recover`; `y` / `n` / `esc` / `C-c` queuing `Recover { true }`, `Recover { false }` and nothing, other keys ignored; `:recover` queuing `ScanRecovery` and refusing `!` and an argument; `restore` giving the recovered text, modified, one `u` back to the base and unmodified, two restores on one path as two undo steps, onto a document already open at the path (views mapped, its encoding kept), without a path, the encoding taken, views settled in the mode, a change set not fitting the base and a read-only open document refused with nothing changed. |
| `glyph-config` | Unit tests for every named key, char keys, modifier order and each key error; `proptest`: a generated `KeySequence` printed and parsed again is the same. Keymap: lines of bindings and mode tables after comments, quoted keys and multi-line inline tables; each error (syntax, non-table mode, non-string value, bad key, duplicate spelled two ways, prefix conflict in both orders) with file and line, all of a file reported at once; merge rules (replace, prefixes and extensions dropped, `""` unbinds, other modes untouched); the default keymap parses. `config.toml`: every `log-level`, `primary-selection` (off, wrong type with line), the font keys (applied, integer and float `font-size`, both range ends accepted and out of range rejected, wrong types), unknown key, wrong type, bad level and syntax error with line and key, empty file, defaults. `glyph-editor` `tests/keymap.rs`: the built-in keymap resolves against the built-in registry and binds every command; unknown mode and command with file and line reject the keymap; `lookup` command, prefix, none. The binary tests loading from a temp dir: missing files, bad files keeping the previous value, read errors, `GLYPH_LOG` over `log-level`. |
| `glyph-render` | `choose_present_mode` (default `Fifo`, forced mode offered or not), `block_on` (ready and woken futures). `tests/offscreen.rs`: a device on the fallback adapter (lavapipe in the dev image) clears a 4×4 `Rgba8Unorm` and an `Rgba8UnormSrgb` texture to an `Rgba`, read back within 1 per channel, and one opaque quad fills exactly its rectangle; prints `skipped: …` and passes when no adapter exists. `scene` unit tests: sRGB → linear at 0, both sides of the 0.04045 knee, 0.5 and 1; premultiplying; edge snapping at 1.0 / 1.25 / 1.5 / 2.0, adjacent rectangles sharing an edge, sub-pixel and negative-size rectangles empty, negative origin. `quad`: bytes of one instance, per-group ranges with empty quads dropped, buffer capacity doubling and never shrinking. `text_draw`: a run past the shaped lines is an error. `text` unit tests on the bundled font: line cache (hit, miss on text, size, tab width or ligatures, LRU eviction, a scrolled window reshapes one line, take / restore with duplicate lines, missing family falls back), `->` keeps its default glyphs with ligatures off and gets `calt` ones with them on, and `Carets` on synthetic glyphs (even ligature split, RTL edge, merged cluster, empty line). `tests/text.rs` on the dev image's fonts: ASCII round trip, cell advance, tab stops, ligatures, combining mark, ZWJ emoji from the color font, Arabic levels and order, and `Hg` drawn offscreen through `Renderer` on lavapipe lighting pixels only inside its box; a missing font or adapter prints `skipped: …` and passes. `tests/png.rs`: [PNG references](#png-references). |
| `glyph` | Blink timer on a fake clock (phases, deadline, stop visible after 10 s idle, restart on key, one flip after a long sleep); `GLYPH_PRESENT_MODE` parsing; config → `TextSettings` (derived line height); key events to `KeyPress` (Shift folded into characters, `S-tab`, `space`, `C-a` keeping its text, Super, dead and unnamed keys ignored, the US fallback for `о`, `ж`, Shift + `ж`, `C-ч`, none for ASCII); the sample opened as a scratch document; log target cap (own targets follow the level, others capped at `warn` below `trace`). Workers (since change 017), with a counting wake: a blocking job arrives and wakes once; 100 jobs arrive whole with 1 to 100 wakes; a result after `take` wakes again; a pending wake is not repeated until taken; a panicking blocking or async job yields its message and the next job runs; an async job arrives; dropping joins the executor threads. Files (since change 021, temp dirs through `test_dir`): `file::read` of empty, ASCII, multi-byte, CRLF and mixed text, BOM alone and with text, a NUL inside the head and just past it, invalid UTF-8 at the start, the end and across the head boundary (lossy, read-only), a 4-byte sequence split by the head (valid), a directory, a FIFO and a missing file; `file::save` creating a new file with the umask mode, a missing directory failing, keeping mode `02640` and writing the BOM, no temp file after a forced failure, a symlink kept and its target written, a dangling symlink failing, a hard-linked file written in place, a read-only directory written in place (skipped as root), a rewrite, a rename-over and a same-size same-mtime rewrite (ctime) refused with the file untouched, the returned stamp equal to a fresh stat; `diff` identity, middle replace and char-boundary cuts; `proptest`: `diff` turns old into new and replaces exactly between the common char prefix and suffix (also on ropes of many chunks), and read then save gives the same bytes for random text with or without a BOM and with `\n` / `\r\n` / `\r` breaks. `Disk`: a second `write` during a save runs after it with the new stamp, three quick writes run two saves with the newest text, a held save not newer than the finished one is dropped, a changed file refuses the save, focus reloading an unmodified document and not a modified, edited or saving one, a deleted file reading modified and recreated on save, a missing file opening as `new file`, open errors and read-only files as the message. Since change 022: `save_over` replacing a changed file; a forced save over a changed file; save as taking the new path and stamp, refused over an existing file unless forced, a plain save for the own path, an old-path check result dropped; the quit rule (exit with nothing modified, waiting for a running save, a failed save or an edit while waiting cancelling with the message, `force` exiting after saves); `paths::typed` for absolute, `~`, `~/`, relative, `~user`, unset and relative `HOME`; the startup message with one and several config problems. Command line: none, one path, two paths, `-x`, `--help`, `-- -x`. Clipboard (since change 023): MIME choice (order, charset case and spaces, none), `read_text` (UTF-8, empty, the size cap, invalid UTF-8, a pipe closed by the writer), `write_text` (chunks and joins, a closed reader as `BrokenPipe`), a `Spawner` on another thread delivering, running blocking and detached jobs and surviving their panics; against a fake compositor (`clipboard/fake.rs`: `wayland-server` with a seat and ext data-control, and another app as a second client) a copy from Glyph read in each MIME type, a paste of the app's text, an offer without text, the primary selection both ways, only losing the current source reported, Glyph taking the selection cancelling the app's source, a silent source not blocking and ending when closed, 16 MB both ways, no data-control global, and a closed compositor making the clipboard unavailable. Crash recovery (since change 024, temp dirs through `test_dir`): headers round trip for UTF-8, non-UTF-8, `-` and no path and both encodings, `proptest` over random path bytes, text and times; truncated, wrong magic, bad escape, empty path, unknown encoding, bad time, missing empty line and oversize headers refused; the session dir made locked with modes `0700` / `0600`, a rewrite replacing the file, no temp left after success or a failed write (failure message once), a BOM document written without its BOM; scan skipping a live session (lock held), this session and dot dirs, listing a dead one oldest first, removing an empty dead dir, leaving an unreadable file unlisted and its dir in place; discard removing the files and the dir; the snapshot following modified documents and dropping saved, closed and undone ones, read-only ones never in it, the writer getting only unwritten versions; `due` and the deadline on a fake clock (none when all is written, 4 s after the last input, the 60 s cap under steady input, immediate for restored ones, none while a job runs, no retry after `StorageFull` until a new version, other failures waiting for input), an inert recovery never waking; restore against the file, a missing file, text equal to the file, a file changed after the crash, a binary file, an open document, two sessions on one path in `written-ms` order, an unreadable copy left alone, old sessions removed only by the write after the restore; quit removing the dir and stopping writes, `keep` writing what is unwritten and keeping the dir. Panic hook: the test binary re-runs itself (`env::current_exe`, `--exact recovery::tests::panic_child`) as a child that installs the hook over a temp state dir: a panic on the UI thread leaves the recovery file and an `error` line with the message, the count and a backtrace; one on a spawned thread is logged and writes nothing; one while holding the logger's lock still writes the file and exits (60 s limit). `PanicLog` writing into the logger's file and skipping a held or poisoned lock; stale save temps (a dead pid listed, the own pid, another name and garbage not; reported on open, never removed); `Disk::restored` keeping an existing stamp. The window itself is checked by hand on Locus ([render.md](render.md#targets-and-measurements)). |
| `glyph-syntax` | Real small grammar; highlights and text objects on fixed inputs. |
| `glyph-lsp` | Scripted fake server; framing split at every byte. |
| Rendering, UI | Render offscreen with `wgpu` on a software adapter (lavapipe), compare against stored PNGs with a small tolerance ([PNG references](#png-references), since change 014). `insta` scene snapshots in `glyph-ui` since change 015 ([scene snapshots](#scene-snapshots)). |
| Performance | `glyph-bench` (`make bench`, not in `make ci`, which only builds and lints it): `divan` benches of the text core on generated 1 MB / 100 MB / 1 GB text, one 1 GB line and one 10 MB grapheme cluster (open, full pass, clone, edits with one and many cursors, history, positions, grapheme steps, viewport), with allocation counts; a second target measures resident memory of rope, open peak and history from `/proc`. Numbers and limits in [core.md](core.md#large-files). Target `text`: shaping 200 visible lines cold / warm / one changed, the whole-file `Buffer` alternative, one 10 000-char line, and an offscreen 4K frame with 200 quads through `Renderer` (lavapipe; `GLYPH_BENCH_GPU=hardware` in `make gui-shell` for the real GPU); numbers in [render.md](render.md#measurements). Target `typing` (change 025): one key typed (char and backspace in turn), a cursor move (`l` / `h`) and a one-line scroll (`j` on the bottom row) through `Editor`, `Compositor` (pane, status bar, minibuffer) and `Renderer` at 1080p and 4K, full redraw and a damage prototype (item diff, scissored redraw into a retained texture, full copy), with key, frame, diff, `prepare` and draw timed apart; before timing, each damage case checks its image against a full redraw (tolerance 2 per channel); `diff_4k` and `copy_4k` time the diff and the copy alone; numbers in [render.md](render.md#typing-and-damage). Later: search (S19), parse time (S20), typing latency end to end (S35). |

## Scene snapshots

Since change 015. `crates/glyph-ui/tests/scene.rs` builds an editor
with one document, a `Compositor` with an `EditorPane`, a
`StatusBar` and a `Minibuffer` (since change 022), and a `TextSystem::bundled_only` at 14 px (line height
20), sets the view height from the layout, then dumps the `Scene` of
one frame as text (`tests/common/mod.rs`): the view's top line, then
per layer one line per quad and text run (rectangles at 0.01 px,
colors as hex) with each run's line texts. `insta::assert_snapshot!`
compares it with `crates/glyph-ui/tests/snapshots/scene__<case>.snap`.

- Cases: empty scratch; normal block at line start and mid-line;
  insert bar at a line end; end cursor on the empty last line;
  primary and other cursor; a selection over two lines with its line
  break; cursor hidden by the blink; a view scrolled to its cursor; a
  block over a tab and over a ZWJ emoji (the whole cluster); a line
  wider than the pane (cursor past the edge not shown); status bar with
  a path and `CRLF`; a window shorter than one row (only the
  minibuffer row); status bar with a pending count, pending keys and
  both; `[+]` with a message in the minibuffer, and `[RO]` and `UTF-8
  BOM` (change 021); a `:` prompt with the caret mid-input, the quit
  question and a prompt wider than the row scrolled to its caret
  (change 022); plus tests of `StatusBar::texts` and
  `Minibuffer::text`. Unit tests beside them check
  `Compositor::caret()`: block, bar, end cursor, cursor outside the
  pane, the prompt's bar while a prompt is open.
- Update: `docker compose run --rm -e INSTA_UPDATE=always dev cargo
  nextest run -p glyph-ui --test scene`, then read the changed
  `.snap` files before committing. A bundled-font or `cosmic-text`
  bump that moves x values regenerates them in its own change.
- `glyph-ui` unit tests: layout (bottom docking, a window shorter than
  the fixed heights), pane rows at several heights, quad clipping,
  `Lines` order and buffer reuse.

## PNG references

Since change 014. `crates/glyph-render/tests/png.rs` draws a `Scene`
through `Renderer` on the fallback adapter (lavapipe in the dev image)
into an `Rgba8UnormSrgb` target, reads it back and compares it with
`crates/glyph-render/tests/png/<name>.png` (8-bit RGBA).

- Pass: every channel of every pixel within 2 of the reference.
  lavapipe and `swash` are deterministic; the tolerance only absorbs
  blend rounding.
- A failure writes `<name>.actual.png` and `<name>.diff.png` (bad
  pixels red over the dimmed frame) to `png-diff/` in the target
  directory (`$CARGO_TARGET_DIR`, `/home/dev/target` in the dev image).
  A missing reference fails the same way.
- `GLYPH_UPDATE_PNG=1` rewrites the references instead
  (`docker compose run --rm -e GLYPH_UPDATE_PNG=1 dev cargo nextest run
  -p glyph-render --test png`); look at them before committing.
- Text uses `TextSystem::bundled_only`, so references do not depend on
  the image's font packages. A Mesa bump in the image that moves blend
  rounding past the tolerance regenerates them in its own change.
- No adapter: `skipped: …` and pass, as in `tests/offscreen.rs`.
- Cases: quads at scale 1.0, 1.25 and 2.0 (fractional edges, alpha over
  alpha, an `over` quad, a later layer covering an earlier one); two
  lines of text at 1.0 and 1.5; text cut to its run's clip; quads under
  and over text. Also checked without a reference: a run naming lines
  that were not shaped is an error, its quads still draw and its text
  does not.

## Generated text (`glyph-core`)

`crates/glyph-core/tests/common` builds each case by inserting pieces at
random char positions into both a `Rope` and a `String` model. Pieces
cover every class where char, byte, UTF-16 and grapheme counts differ:
ASCII, `\n` / `\r\n` / lone `\r`, combining marks, lone ZWJ, ZWJ emoji,
flags and lone regional indicators, CJK, astral chars, a Devanagari
conjunct (InCB), and NEL / U+2028 / VT / FF (no line break). The model
uses `unicode-segmentation` over the whole string and splits lines by
hand.

Tests build `ropey` with `small_chunks` (9-byte chunks): with default
~1 KB chunks short texts are a single chunk and chunk-edge code would
never run. `\r\n` is never split across chunks (a `ropey` invariant),
so no test builds that case. Change-set tests
generate sorted, non-overlapping edits over that text (`edits`,
`text_and_edits`, `text_and_two_edits`) and apply them to the `String`
model by byte offsets (`model_apply`). History tests draw a sequence of
`HistoryOp`s (`history_ops`) whose edits are built from seeds against
the text length at that step (`edits_from`). Failing cases go to
`proptest-regressions/` and are committed.

## Mutation testing

`make mutants` (`cargo mutants`, nextest profile `mutants`, memory
capped at 80% of the host's). Missed mutants are listed in
`mutants.out/missed.txt`; equivalent ones get an `exclude_re` entry in
`.cargo/mutants.toml`.

Last run: never

## Open questions

- Research proposes CI on a Wayland VM; Glyph has no GitHub CI by
  process. Headless rendering tests in the container cover rendering;
  a real compositor run is manual: `make run` opens Glyph on the host
  Locus session.
- `loom` for LSP concurrency: `glyph-lsp` is sans-io and single-threaded,
  so it is not needed there.
