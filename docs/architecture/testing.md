# Testing

Source: both research docs, "Testing" and "Risk" sections.

- Runner: `cargo nextest` (`.config/nextest.toml`), via `make test` /
  `make ci` in the dev container. No GitHub CI.
- `make ci`: fmt check, clippy (`-D warnings`, pedantic), nextest, doc
  tests, `cargo deny`.

## By layer

| Layer | Tests |
|---|---|
| `glyph-core` | `proptest`: apply then invert restores the text; compose equals sequential apply; mapping through a composition equals mapping in sequence outside replaced spans; mapped selections stay normalized and in bounds; offset ↔ line/column round-trips; clones are independent; rope agrees with a `String` reference model. undo history checked step by step against a model that keeps the text of every revision and predicts merges (undo, redo, jumps, seals, pauses; each returned transaction replays the step), undo to the root restores the original, a jump to any revision gives its text. Unit tests for undo tree branching and grouping. |
| `glyph-editor` | Unit tests for open / close / focus, ids, the whole-file flag, edits from one view mapping the others, undo / redo, versions, seal rules for modes, focus and commands, registry, `Context` and requests, with test-only commands. `proptest`: two or three views on one document under random edits (multi-range, multi-byte), selections, undo, redo and focus changes follow a `String` model with a revision tree; every selection stays in bounds and the version counts text changes; undo to the root restores the original. Commands (S07 on) run without a window: input text + selections + command → expected text + selections, one `case(mode, before, command, after)` line each, written in a test-only notation (`tests/common`): `#[`…`]#` the primary range, `#(`…`)#` the others, `\|` the head, so `"he#[l\|]#lo"` is a block on the first `l` and `#[\|]#` a gap. `proptest`: random text (multi-byte, clusters, mixed breaks), cursors and sequences of built-in commands, typed text and counts keep every range on grapheme boundaries and in the cursor model of its mode; undo to the root restores the text. |
| `glyph-config` | Unit tests for every named key, char keys, modifier order and each key error; `proptest`: a generated `KeySequence` printed and parsed again is the same. Keymap: lines of bindings and mode tables after comments, quoted keys and multi-line inline tables; each error (syntax, non-table mode, non-string value, bad key, duplicate spelled two ways, prefix conflict in both orders) with file and line, all of a file reported at once; merge rules (replace, prefixes and extensions dropped, `""` unbinds, other modes untouched); the default keymap parses. `config.toml`: every `log-level`, unknown key, wrong type, bad level and syntax error with line and key, empty file. `glyph-editor` `tests/keymap.rs`: the built-in keymap resolves against the built-in registry and binds every command; unknown mode and command with file and line reject the keymap; `lookup` command, prefix, none. The binary tests loading from a temp dir: missing files, bad files keeping the previous value, read errors, `GLYPH_LOG` over `log-level`. |
| `glyph-render` | `choose_present_mode` (default `Fifo`, forced mode offered or not), `block_on` (ready and woken futures). `tests/offscreen.rs`: a device on the fallback adapter (lavapipe in the dev image) clears a 4×4 `Rgba8Unorm` and an `Rgba8UnormSrgb` texture, read back within 1 per channel; prints `skipped: …` and passes when no adapter exists. `text` unit tests: line cache (hit, miss on text, size or tab width, LRU eviction, a scrolled window reshapes one line, take / restore with duplicate lines, missing family falls back) and `Carets` on synthetic glyphs (even ligature split, RTL edge, merged cluster, empty line). `tests/text.rs` on the dev image's fonts: ASCII round trip, cell advance, tab stops, ligatures, combining mark, ZWJ emoji from the color font, Arabic levels and order, and `Hg` drawn offscreen on lavapipe lighting pixels only inside its box; a missing font or adapter prints `skipped: …` and passes. |
| `glyph` | Blink timer on a fake clock (phases, deadline, stop visible after 10 s idle, restart on key, one flip after a long sleep); `GLYPH_PRESENT_MODE` parsing; log target cap (own targets follow the level, others capped at `warn` below `trace`). The window itself is checked by hand on Locus ([render.md](render.md#targets-and-measurements)). |
| `glyph-syntax` | Real small grammar; highlights and text objects on fixed inputs. |
| `glyph-lsp` | Scripted fake server; framing split at every byte. |
| Rendering, UI | Render offscreen with `wgpu` on a software adapter (lavapipe), compare against stored PNGs with a small tolerance. `insta` for layout and draw-command snapshots. |
| Performance | `glyph-bench` (`make bench`, not in `make ci`, which only builds and lints it): `divan` benches of the text core on generated 1 MB / 100 MB / 1 GB text, one 1 GB line and one 10 MB grapheme cluster (open, full pass, clone, edits with one and many cursors, history, positions, grapheme steps, viewport), with allocation counts; a second target measures resident memory of rope, open peak and history from `/proc`. Numbers and limits in [core.md](core.md#large-files). Target `text`: shaping 200 visible lines cold / warm / one changed, the whole-file `Buffer` alternative, one 10 000-char line, and an offscreen 4K frame (lavapipe; `GLYPH_BENCH_GPU=hardware` in `make gui-shell` for the real GPU); numbers in [render.md](render.md#measurements). Later: search (S19), parse time (S20), typing latency end to end (S35). |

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
