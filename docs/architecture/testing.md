# Testing

Source: both research docs, "Testing" and "Risk" sections.

- Runner: `cargo nextest` (`.config/nextest.toml`), via `make test` /
  `make ci` in the dev container, and the `CI` workflow
  ([cloud runs](#cloud-runs)).
- `make ci` runs `docker/ci.sh`: `cargo fmt --all` (it formats, so a
  formatting slip does not stop the run; `make lint` and the `CI`
  workflow's `docker/ci.sh --check` keep the read-only `--check`),
  shellcheck over `ci/` and `docker/` scripts, `ci/test.sh` (the CI
  scripts against `ci/testdata/`), then clippy (`-D warnings`,
  pedantic), nextest, doc tests, `cargo deny`.
  The cargo steps run with `--locked`: a `Cargo.lock` out of date with
  `Cargo.toml` fails instead of being rewritten. Which changes run it,
  and which run less or nothing:
  [process.md](../process.md#building-and-testing).
- `make pkg` checks packaging: the Arch package of the committed
  `HEAD` builds and passes its `check()` (the pure crates' tests),
  namcap runs, and the installed binary starts
  ([workspace.md](workspace.md#install-and-packaging)).
- Dependencies build at `opt-level = 1` in the dev profile
  (`.cargo/config.toml`, next to their `debug = false`; change
  [095](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/095-faster-ci.md)); workspace crates stay at
  `0`. Tests pushing large data through dependencies (`ropey`,
  `wayland-client`) ran seconds at `0`: the 16 MiB clipboard test
  took 11.2 s, 0.13 s alone at `1`. The cost is a slower cold
  dependency build, once per dependency change.
- `querion-editor`'s integration tests build as one binary, `editor`,
  rooted at `tests/main.rs` (`autotests = false`, change
  [084](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/084-one-editor-test-binary.md)): a new
  `tests/<name>.rs` needs a `mod <name>;` line there, or it is not
  built. Its tests run as `querion-editor::editor <file>::<test>`.

## By layer

| Layer | Tests |
|---|---|
| `querion-core` | `proptest`: apply then invert restores the text; compose equals sequential apply; mapping through a composition equals mapping in sequence outside replaced spans; mapped selections stay normalized and in bounds; offset ↔ line/column round-trips; clones are independent; rope agrees with a `String` reference model. undo history checked step by step against a model that keeps the text of every revision and predicts merges (undo, redo, jumps, seals, pauses; each returned transaction replays the step), undo to the root restores the original, a jump to any revision gives its text. Unit tests for undo tree branching and grouping. `keep_breaks` (since change 026): a `\n` inserted after a lone `\r` (LF and CRLF endings), text ending in `\r` inserted before a `\n`, a deletion between them, an edit joining on both sides, several edits in one set, the lone `\r`s before a join taking an LF ending, no fix for pairs inside one inserted text, for a `\r` or `\n` that was half of a `\r\n` and for edits not next to a `\r`, the length check; the fixed text keeps the line count; `map_kept` keeps positions next to their chars. Search (since change 031, `search` unit tables on `small_chunks` ropes): smart case both ways and with `(?-i)`, `\W` / `[A-Z]` / `\p{Greek}`, Unicode digits, words and `\b`; `^` / `$` on LF, CRLF and lone-CR lines; invalid patterns' messages; next / previous from inside, before and after matches and past the end, wrapping and its flag, no match, empty text; the byte bound cutting both directions and the wrap short; empty matches skipped; widening over `e` + U+0301, a ZWJ emoji and `\r\n`; matches across chunk edges and multi-byte chars at them; `find_all` cap and flag; `matches_in` at range edges with `^` and `\b` seeing outside; replacements with numbered, named, missing groups and `$$`, not widened; `escape`. `proptest`: `find_all` equals the same engine over the text as one `&str`, widened; `find_prev` with a small first window equals the last match of whole-prefix iteration for single-line literals, and for literals across lines finds a real match before the cursor exactly when there is one. |
| `querion-editor` | Unit tests for open / close / focus, ids, the whole-file flag, edits from one view mapping the others, undo / redo, versions, seal rules for modes, focus and commands, registry, `Context` and requests, with test-only commands. `proptest`: two or three views on one document under random edits (multi-range, multi-byte), selections, undo, redo and focus changes follow a `String` model with a revision tree; every selection stays in bounds and the version counts text changes (the model keeps breaks with `keep_breaks`); undo to the root restores the original. Commands (S07 on) run without a window: input text + selections + command → expected text + selections, one `case(mode, before, command, after)` line each, written in a test-only notation (`tests/common`): `#[`…`]#` the primary range, `#(`…`)#` the others, `\|` the head, so `"he#[l\|]#lo"` is a block on the first `l` and `#[\|]#` a gap. `proptest`: random text (multi-byte, clusters, mixed breaks), cursors and sequences of built-in commands, typed text and counts keep every range on grapheme boundaries and in the cursor model of its mode (select mode: boundaries only; normal mode: ranges of one grapheme must be valid blocks); undo to the root restores the text. Select mode (`tests/select.rs`, since change 027): `v` motions extending with counts, crossing the anchor, over ZWJ, flag, combining and `\r\n` clusters, from the end cursor; `esc` / `v` keeping ranges; leaving select mode by `esc`, `v`, `y`, `space y`, an empty-register `p` and a `:s` without a match fitting a lone line break of a line with content (one range and several) while keeping longer ranges, backward blocks, a break of an empty line and the end cursor; `d`, `A-d` and `R` acting on a selected break, the yank keeping it in the register, an unknown register leaving select mode untouched (since change 042); `d`, `A-d`, `y`, `p`, `P`, `R` returning to normal mode, `i` / `a` / `o` entering insert mode, `x`, `%`, `;`, `u` staying; count and register prefix; `;`, `A-;`, `,`, `A-,` (with the single-range error), `(` / `)` with counts and wrapping; `C` / `A-C` (columns, short lines and empty lines, first / last line, counts, multi-line spans, merging, line selections as in Helix, then extending in select mode); `A-s` (CRLF, breaks only, empty lines, backward ranges, several ranges); edits on three ranges as one undo step. `cursor::extend` unit tests. Saved seeds in `tests/*.proptest-regressions` run first; a case found without a kept seed is pinned as a fixed step list through the same check (`yank_from_select_mode_keeps_the_cursor_model`, change 042). Lone `\r` (since change 026): a linewise `P` after a lone-`\r` line, `enter`, `d`, backspace and delete, and typed `\n` or text ending in `\r` next to a lone `\r` keep every line break (LF and CRLF documents), and undo restores the text. Scrolling (since change 015): unit tests of the top line for a cursor inside, below and above the view, on the last lines, in views of height 0, 1, 2, 3, 4 and 7 (scroll-off shrinking), `set_view_size`, an edit clamping another view's top line and undo scrolling back; `tests/scroll.rs`: built-in commands and typing scroll the focused view; `proptest`: after any selection in a view of height ≥ 1 the primary cursor's line is visible and the top line exists. `cursor_position` and `grapheme_column`; line ending detection (empty, LF, CRLF first, mixed, lone CR). Key dispatch (`tests/keys.rs`, since change 016): keys in key notation through the built-in keymap, text + selections + keys → text + selections: a key, a count, `0` extending a count and dropped alone, count saturation, sequences waiting and running, an unbound key or `esc` cancelling the pending input, typing in insert mode as one undo step, `C-` / `A-` and control text not typed, unbound text in normal mode ignored, the US fallback in normal mode and for `C-` keys in insert mode but not for typed text, mode, focus and keymap changes clearing the pending input, arrows and `home` / `end`; `proptest`: random keys never panic, the pending keys are always a bound prefix and the count stays within `MAX_COUNT`. `Keymap::resolve` rejects normal-mode bindings that start with a digit. `is_current` (since change 017): a fresh document at version 0, an edit and an undo making the old version stale, a closed document. Files (`tests/files.rs`, since change 021): `open_file` replacing an unmodified scratch and keeping a modified one; a read-only document refusing `apply`, `undo`, `redo`, `insert_text`, deleting, newline, `open_below` and `write` with text and version unchanged while motions and mode changes run; modified following the saved revision (edit, undo back, a save of an older revision, another undo branch, `mark_unsaved`); `insert_newline` and `open_below` inserting `\r\n` in a CRLF document; `write` requests and its no-path error; `reload` keeping cursors outside the change, settling one inside it in both modes, mapping other views, undoing in one step, refusing a stale version, switching read-only and encoding, an identity reload keeping the version; the message cleared by the next key. Prompt and `:` commands (`tests/prompt.rs`, since change 022): `:` opening the prompt and clearing the message; editing over a combining cluster and a ZWJ emoji, `home` / `end` / `C-a` / `C-e`, `C-u`, `C-w`, a `C-` key found through its fallback; `backspace` on an empty line, `esc` and `C-c` cancelling without running; input method text going into the prompt; keymap bindings not running while it is open; history recall, prefix search, no repeated lines, capped at `HISTORY_LEN`; registry fallback (`:undo`) and its refusal with `!` or an argument, unknown names, missing and unwanted arguments; completion by common prefix, cycling, `S-tab`, no match; `:open` queuing the path as typed and showing an open document; `:write` plain, `!`, to a path, read-only and no-path errors; `:quit` with nothing modified, the question and `y` saving every modified document, `n`, `esc`, a scratch offering no save, a hidden modified document counted; `:wq`, `:wq!`, `:log`; typed command names unique. Unit tests of the line parser, name lookup and argument checks. Registers (`tests/registers.rs`, since change 023): `x` with its break, again and with a count, on the last line and the end cursor, `%`, `x` and `%` doing nothing in insert mode; `i` / `a` on a line selection and a motion collapsing it; linewise `p` / `P` (also after a last line without a break, and of a line ended by a lone `\r`, before an empty line keeping both breaks), charwise, counts, one undo step; `d` yanking, `A-d` and `"_d` not, named registers apart, empty and unknown registers as errors; the `"` prefix with a count on either side, in the pending keys, `esc` after it and a name through the fallback; `C-r` in the typing step and `C-r esc`; pasted breaks taking the document's line ending (lone `\r` kept); grapheme clusters kept whole; system registers queuing `SetSelection`, a paste waiting and replaying held keys and text in order, a timeout and `esc` replaying without pasting, a late result dropped, a paste held behind another, paste errors, an empty paste, an owned or unavailable clipboard pasting the kept value, the held-input cap, read-only and oversize pastes refused; the automatic primary selection offered once per range, not for blocks, off by default in the helper and by `set_primary_selection`, and after a paste's replay. Since change 027: one value per range for equal counts (`p`, `P`, counts, linewise, two ranges at one spot in range order, `C-r`), the joined values otherwise and always for `+`; `R` per range, joined, with a count, of a line, of a lone break, from a system paste, refused when read-only. `register` unit tests: names, values, black hole, ownership, the unavailable message once, `ClipText` joins. `Keymap::resolve` also rejects bindings starting with `"` (normal) or `C-r` (insert). Recovery (`tests/recovery.rs`, since change 024): `offer_recovery` opening the prompt with one and several names, waiting behind an open `:` line until `esc` or `close_prompt`, an empty list giving `nothing to recover`; `y` / `n` / `esc` / `C-c` queuing `Recover { true }`, `Recover { false }` and nothing, other keys ignored; `:recover` queuing `ScanRecovery` and refusing `!` and an argument; `restore` giving the recovered text, modified, one `u` back to the base and unmodified, two restores on one path as two undo steps, onto a document already open at the path (views mapped, its encoding kept), without a path, the encoding taken, views settled in the mode, a change set not fitting the base and a read-only open document refused with nothing changed. Motions (since change 028): `motion` unit tables for grapheme classes, word / WORD start, end and previous start over punctuation, whitespace, line breaks (`\r\n`, empty lines), clusters and the text ends, find / till hits, misses, counts, adjacent targets, line-break and cluster targets, paragraphs (`\r\n`, no blank lines, both ends), nested and mixed brackets, and scans stopping at the byte bound given as a parameter; `tests/motions.rs` at key level: `w d`, counts, select-mode extension crossing the anchor, `f` `t` `F` `T` with `ret` / `tab`, the wait shown, keeping count and register, cancelled by `esc`, `C-a`, a key without text and a mode change, a wait started from the `:` line; paragraphs, `g g` / `G` / `g e` with counts and clamping, `:goto` / `:g` with `0`, past the end and refused arguments; `m m` both ways, nested, failing, per range; the sticky column across short and empty lines, in select mode, dropped by `h`, an edit and a new selection, per range. The cursor-model property test runs every motion, the finds with a random character, over text with brackets, `_` and tabs. Search (`tests/search.rs`, since change 031, keys through the built-in keymap): `/` and `?` with `n`, `N`, `3n`, the wrap and no-match messages, several ranges becoming the match; the preview while typing (backspace, `C-u`) and `esc` / `C-c` / `backspace` restoring the selection and the top line; an invalid pattern kept while typing and failing on `ret`; an empty line taking `/` and failing without it; the pattern history apart from `:`, `tab` doing nothing; `*` on a word, part of a word, regex characters and duplicates, `A-*`; `c` / `A-c` with the register, several ranges, at a line end, one undo step with the typing; `% s foo ret c bar esc`; select-mode `n` adding ranges; `s` per range with the primary, `S` with leading, trailing and adjacent separators, `K`, `A-K`, nothing left, the preview of `s`; the size refusal with a small `scan_limit`; `:s` with `/`, `#`, `\/`, a space form, groups, `$$`, several ranges, deletion, `%`, one undo step, the shape, pattern, missing-argument and empty-register errors, no match, a read-only document; `"/p`; hits asked for after a search and answered, a new pattern dropping the old answer, edits mapping the hits (shifted, one inside dropped) as provisional until the new answer, stale version and generation dropped, a closed document's answer dropped, focus changes asking for the other document, `esc` clearing until `n`, and no request or preview without whole-file features. `search` unit tests: hit lookup, mapping through edits, shown patterns, the `:s` argument parser, `*` patterns. The cursor-model property test also runs the search commands and the pattern prompts with random literals. Pickers (change [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md)): `picker::rank` on fixed lists (exact over fuzzy, word and path-segment starts, smart case, fzf atoms, no match, no items, ties by length then order, the cap with `total` above it, char indices on multi-byte labels), chunked `Items`, selection wrapping, paging and scrolling, rankings taken newest first; `tests/picker.rs` through the built-in keymap: `space f` asking for the working directory, batches in order, one `RankPicker` per generation, older and closed pickers' answers dropped with the rows kept, the selection staying on its item, `ret` opening a path, showing an open document or a buffer, `buffer closed`, `esc` / `C-c`, query editing and input method text, bindings not running while open, `space b` order and labels, the listing error, no picker in insert mode, prompt and picker replacing each other, the recovery offer waiting. The cursor-model property test opens a picker with random keys and cancels it, the selection untouched. Splits (change [039](../plans/glyph/039-splits.md)): `layout` unit tests (sibling vs nested split, collapse and merge on remove, the view taking the space, exact areas with remainders and gaps, a gap that does not fit, neighbors with their overlap, `next` wrapping) and a property test (random splits and removes keep the invariants; areas stay inside, never overlap and tile the area without gaps); `tests/splits.rs` through the built-in keymap: `C-w v` / `C-w C-v` copying selection, top line and size, edits mapped and scrolling apart, focus keys and `C-w w` following the geometry and recency, `no room to split the view`, focus changes sealing, `C-w q` / `C-w o`, `close_document` over several splits, a pattern preview on a closed view dropped, `open_file` with `Place::Split` (from a gone view, without room); `:vs` / `:hs`, `:q` / `:qa` / `:wq` with several views (`tests/prompt.rs`); picker `C-v` / `C-s` (`tests/picker.rs`); a unit test of the overlap rule for never-focused views. The cursor-model property test runs the split commands and checks that the layout's leaves are the views. Auto-pairs (change [040](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/040-auto-pairs.md)): `pairs` unit tests of each typing rule with the next grapheme at the end, a space, a line break, a closer and a letter, quotes after letters, `_`, the same quote and combining marks, step-over, Rust pairs, backspace, the pair around blanks and the closing-bracket dedent; `tests/pairs.rs` through the built-in keymap: cursors deciding apart in one step, one undo for a typed run, backspace in `(|)(|)` and `(|)|`, `ret` splitting a pair without syntax, dedent with two cursors in one line's whitespace, `set_auto_pairs(false)` and a language with `false` or `<` `>`, longer text and `C-r` unchanged, a read-only document; `proptest` (`tests/commands.rs`): typing pair characters and backspace with one cursor follows a model of the rules written out and undo restores the text, and with several cursors over random text keeps every cursor a gap on a grapheme boundary. Surround (change [041](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/041-surround.md)): `surround` unit tests of every surround character class (brackets both ways, quotes, other punctuation, `t`, `m`, letters, digits, whitespace, control), add inline (block, several graphemes, backward, ZWJ emoji, touching ranges giving `(a)(b)`, a lone break, the end cursor) and on whole lines (`\n` and `\r\n`, tab and space indentation, a blank line left unindented, several lines, a quote staying inline, the last line without a break inline), finding brackets nested, on a bracket, with counts and past the outermost, `m` taking the smallest kind, same characters with counts and not across lines, delete taking lines an end is alone on and keeping lines with other text, replace keeping the layout, one pair from two ranges edited once, a shared quote an overlap; `proptest`: `m s <c>` then `m d <c>` on the content restores inline text, and on whole lines restores it with the content one unit deeper. `object` unit test of `quote_ends` with a count. `tests/surround.rs` through the built-in keymap: `m s` on several ranges as one undo step, nesting, `x m s {` making a block (detected indent unit) and `m d {` removing it, `x m s "` inline; `m d` / `m r` with brackets, quotes, `m`, counts and a cursor on the bracket; a block delete leaving no blank lines; ranges without a pair staying; the none-found names, unknown characters, `m` refused as a pair to add, the overlap error, each leaving text and selection; select mode staying, insert mode doing nothing; the second wait shown as `m r (` with count and register, cancelled by `esc` after either key, a `C-` key and a mode change; from the `:` line; a read-only document refused before the wait; undo to the root. The cursor-model property test runs the three with random characters over text with brackets and quotes. Since change [043](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/043-experimental-features.md), `tests/experimental.rs` registers a test `exp_demo` command against a test-only experiment list: hidden from the palette and `:` completion while off, `ExperimentOff` and no change when run off (by name, key and `:` line), runs when on; `keymap.toml` bindings to unregistered `exp_` commands are warnings that keep the default binding, other unknown commands stay errors; no command is named `exp_` since change 002, and bindings to the old `exp_` names of the commands changes [112](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/112-git-explorer-symbols-core.md) and [197](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/197-hex-ssh-core.md) promoted are warnings, as are bindings to the commands change [006](../plans/changes/006-database-only-trim.md) removed (in `[keys]` and `[panel]`, the rest of the file applied). Jumps (change [044](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/044-marks-and-jump-list.md)): `jump` unit tests of push (the entries after the position dropped, an older same-line entry removed with another column or other secondary ranges, other lines and documents kept, the cap), back (pushing the present at the head, skipping same-line entries, counts clamped to the oldest, nothing at the oldest or with only the present place), forward (counts clamped to the newest, nothing at the present place), a push after going back, entries dropped before, at and after the position; `Spot::map` through edits before, over and after it and of another document; `close` with and without a path; `reopen` matching the path as written and clamping; `fit` on a shorter text, inside a combining cluster, across `\r\n`, next to a lone `\r`, on an empty text, per mode; `proptest`: random pushes, backs, forwards and drops follow a plain model, keep the position in `0..=len`, at most `JUMP_LIMIT` entries and no two adjacent entries on the same place. `tests/jumps.rs` through the built-in keymap: `g g`, `C-o`, `C-i`, `tab`; `G` with and without a count, `g e`, `:goto`, `/ ret`, `? ret`, `n`, `N`, `] d` each pushing the place left; `w`, `f`, `m m`, `*`, `j` `k`, `/ esc` and failed searches pushing nothing; `n` along one line leaving one entry; `2 C-o`, `9 C-o`, `9 C-i`; a jump after going back dropping the forward entries; several ranges and select mode restored whole; entries following an edit, undo, a reload and a recovery restore, an edit over one collapsing it; `space b` to another document and back; `:open` closing the first file, `C-o` queuing its `Open` and the answer landing the selection, a shorter file clamping it, an answer for another path or into another view not landing; a scratch's entries gone with it; splits copying the list and diverging; `save_selection`. The cursor-model property test runs the jump commands. Sessions (change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md)): `session` unit tests round-trip the saved types through `serde_json`, refuse version 2 and wrong shapes, read a bad selection as a cursor at 0, merge disjoint, overlapping and over-cap lists (this run's order wins, the oldest cut), the newest-first palette, registers set here winning over the file's and `+` / over-cap ones dropped; a `proptest` merges random lists with no duplicates, within the cap, every line of this run kept when it fits, and merging again changing nothing. `path_text`: printable ASCII kept, `%` and other bytes escaped, a lone `-`, decode in either case, bad escapes and empty text refused, a `proptest` round-tripping any bytes through JSON as ASCII. `layout`: shapes round trip, empty splits dropped, one-child and same-axis splits normalized, a view twice refused. `jump`: `from_entries` keeps the newest and clamps the position. `tests/session.rs`: snapshot then restore of three views on two files (splits both ways, focus nested, several ranges, scrolled tops, jumps) gives the same workspace once the opens are answered in any order; one open per path filling both views; a shorter file clamped, a selection inside a combining cluster and between `\r\n` fitted; a failed path closing its views and counted once after the last answer, every path failing leaving the sample in one view; a view showing another file before its open is not taken over; `C-o` reopening a closed file at its entry; `C-o` to a file still being restored waiting for it without a second open; scratch views left out with their split collapsing, no workspace on a scratch alone; a non-UTF-8 path kept; closed spots kept and scratch spots dropped with the position; the seeded history in `up` and `"ap`, registers set counted, a register over 64 KiB not kept. `tests/picker.rs`: commands run from the palette first, newest first, a repeat moved to the front, the order with a query unchanged, recents seeded from the history with unknown and repeated labels skipped. Tabs (change [046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md), `tests/tabs.rs`): opening a file keeping the one it replaces and dropping the empty scratch; `tabs()` leaving out only an unmodified pathless document in no view; `g n` / `g p` wrapping and taking a count, `:bn` / `:bp`, one tab not moving; a tab coming back where it was left with the step a jump; the place left following edits from another view; `:bc` showing the most recently shown other tab, every view of the closed document replaced, a new scratch after the last, a modified document refused without `!`; `language()` following `set_path`. Tests that needed a document closed after another replaced it close it with `close_document` since. a `proptest` merging random lists: no duplicate root, within the cap, sorted by time, idempotent, absorbing either side and the same both ways. Dashboard (change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md)): `dashboard` unit tests of the menu rows, moves wrapping both ways, a row key and `ret` running rows, a digit passing through as a count, `esc` closing, other keys passing, selecting and an empty dashboard, a `:` command's shortest name. `tests/dashboard.rs`: the menu rows with the live keys (`space f`, `:q`), an unbound command with none and a rebound one with its new keys; moves leaving the text alone; `exp_dashboard` over a split and `esc` back with the layout and focus unchanged, `ExperimentOff` while off; `:` opening the prompt over it; a picker file closing it only once it lands; `f` and `p` opening their pickers over it; `i` closing it, a motion and keys after a prefix passing through without closing it, a digit being a count; `n` keeping the empty scratch or showing a new one over a file; `q` quitting; hover and click; select mode left; every restored file failing showing it over an empty scratch with the message, one opening showing none. Picker foundation (change [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md)): `picker` unit tests of column widths with `max` and new chunks, `layout` (widths kept, the fill taking the rest or left out, a path column shrinking), haystacks over matched cells and index mapping across cells (multi-byte, an unmatched cell between, a gap char dropped), action tables (keys unique per kind, `ret` first, no picker key), marks per kind, the hint row, `tab` / `S-tab` / `A-a`, marks through queries, the front and last order and its row mapping, rebuilt items keeping marks and selection by target, a move before the item arrives winning, history browsing with a prefix, clicks and the wheel; a `proptest` of random marks, queries, rankings and rebuilds keeping marks on existing items and the selection in range. `tests/picker_actions.rs`: `tab` / `S-tab` / `A-a` both ways and `tab` moving in the palette; `ret` with marked files (the selected or first marked in the view, the rest as tabs); `C-v` with more marks than room (splits, then tabs, the message); `Place::Tab` opening in no view; `A-d` / `A-w` on buffers (modified kept with its message, the rows rebuilt with selection and marks); query history per kind, seeded and browsed with a prefix; recent files first with the current one last. The cursor-model property test opens pickers with random keys including `tab`, `S-tab`, `A-a` and history, then cancels; since change [082](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/082-picker-grep-and-prefixes.md) the keys `A-r` `A-c` `A-w` `A-f` `>` `/` `?` (no longer picker keys since change [002](../plans/changes/002-database-client-trim.md), still sent as keys a picker ignores). Change 082: unit tests of prefix splitting and `\` escapes, field filter parsing (atoms, negation, escapes, unknown columns, open names), filter scoring and marked chars, the prefix `backspace`, line queries; `tests/picker.rs`: each prefix switching and back with the rest kept, `\>`, `:` going to a line with a jump, the `?` list, `%doc:`, `%path:` and `!%path:`. |
| `querion-config` | Unit tests for every named key, char keys, modifier order and each key error; `proptest`: a generated `KeySequence` printed and parsed again is the same. Keymap: lines of bindings and mode tables after comments, quoted keys and multi-line inline tables; each error (syntax, non-table mode, non-string value, bad key, duplicate spelled two ways, prefix conflict in both orders) with file and line, all of a file reported at once; merge rules (replace, prefixes and extensions dropped, `""` unbinds, other modes untouched); the default keymap parses. `config.toml`: every `log-level`, `search-hit` (change 031, wrong type with line), `primary-selection` and `auto-pairs` (off, wrong type with line), the font keys (applied, integer and float `font-size` and `line-height`, both range ends accepted and out of range rejected, wrong types), unknown key, wrong type, bad level and syntax error with line and key, empty file, defaults. `querion-editor` `tests/keymap.rs`: the built-in keymap resolves against the built-in registry and binds every command; the select map inheriting normal (built-in and user) bindings, `[select]` overrides and `""` unbinds, an overlap with an inherited binding named on the `[select]` line, a built-in `[select]` entry giving way to a user normal binding, digit, `"` and command checks in `[select]` (change 027); unknown mode and command with file and line reject the keymap; `lookup` command, prefix, none. The binary tests loading from a temp dir: missing files, bad files keeping the previous value, read errors, `QUERION_LOG` over `log-level`. `[experimental]` (change [043](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/043-experimental-features.md)) against a test-only known list: on, off, absent and empty table, unknown names as warnings with lines while the rest of the file applies, non-boolean values as errors with their key; `Experiments::is_on` of an unknown name panics in debug; `of_command` picks the longest matching name; the real list is well formed, each with a one-line description; promoted names set to `true` are warnings (changes 112 and 197). `sync` (change [088](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/088-experiments-listed-in-config.md)) against a test-only list: no file, an empty list, a file without the table kept byte for byte, missing names after present ones, dotted and inline forms, nothing to change, gone `false` names dropped with their comment and `true` ones kept, and every result parsing to the same settings plus the added names off and needing no second sync; the binary creates `config.toml` in a missing config dir and leaves it alone on the next start, reports added and removed names, never rewrites a bad file and reports an unwritable dir. `restore-session` parsed, default `true`, a non-boolean refused with file and line (change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md)). `line-numbers` and `tab-bar`: every value, defaults, a word outside the list named with the list, wrong type; the gutter and scrollbar colors defaulting to the built-in theme's and each set by its own key (change [046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md)). Since change [005](../plans/changes/005-no-projects.md): a `projects` key read and ignored with one warning at its first line, a rewritten connection losing it with its comments kept; `Databases::edit` over headers, dotted and inline tables, comments, CRLF and quoted names, each edit parsed back, `proptest`: random connections survive add, edit, rename and remove; connection URLs of Laravel, Symfony, Prisma and Rails (`#`, `/`, `@` and quotes in passwords, percent signs, IPv6, sockets, TLS modes, errors that never quote the URL, `proptest`: never panic, an encoded password comes back); `.env` as phpdotenv reads it (quotes, escapes, comments, `export`, CRLF, `${NAME}` of the same file only, a cycle, `$(id)` as text, errors without values, `proptest`: never panic) |
| `querion-render` | `choose_present_mode` (default `Fifo`, forced mode offered or not), `block_on` (ready and woken futures). `tests/offscreen.rs`: a device on the fallback adapter (lavapipe in the dev image) clears a 4×4 `Rgba8Unorm` and an `Rgba8UnormSrgb` texture to an `Rgba`, read back within 1 per channel, and one opaque quad fills exactly its rectangle; prints `skipped: …` and passes when no adapter exists. `scene` unit tests: sRGB → linear at 0, both sides of the 0.04045 knee, 0.5 and 1; premultiplying; edge snapping at 1.0 / 1.25 / 1.5 / 2.0, adjacent rectangles sharing an edge, sub-pixel and negative-size rectangles empty, negative origin. `quad`: bytes of one instance, per-layer ranges (base opaque and blended pieces, `under`, `over`) with empty quads dropped, buffer capacity doubling and never shrinking; since change [167](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/167-code-block-opaque-fill.md) the base flattened: no quads, nested, touching (joined across and down) and crossing quads, corner pieces keeping their square with color and outside composited, a second corner over a cell blended over the first, and a `proptest` of up to 8 random quads with corners on a 24 px grid, sRGB and not: pieces disjoint, covering exactly the quads' union, each pixel as blending the quads in order draws it (within 1e-4). `tests/offscreen.rs` also draws a base of nested, crossing and cornered quads with a quad blended after it against the same quads in `under` on `Rgba8UnormSrgb` and `Rgba8Unorm` at scale 1 and 1.5, within 2 per channel. `shape` (change [057](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/057-shape-pipeline.md)): bytes of one segment instance, circles, rings and boxes in physical pixels, thin strokes raised to half a pixel, shapes with a non-finite value, a disc of no radius or a box of no area dropped with group ranges kept, a curve split in two or more pieces (64 at most) ending on its ends; `proptest`: each quadratic within 0.25 px (+0.01) of its cubic piece at 17 parameters, pieces joined, and the bounds of curves, segments, rings and boxes holding every point of the shape plus its stroke and the soft edge. `text_draw`: a run past the shaped lines is an error. `text` unit tests on the bundled font: line cache (hit, miss on text, size, tab width or ligatures, LRU eviction, a scrolled window reshapes one line, take / restore with duplicate lines, missing family falls back), `->` keeps its default glyphs with ligatures off and gets `calt` ones with them on, and `Carets` on synthetic glyphs (even ligature split, RTL edge, merged cluster, empty line). `tests/text.rs` on the dev image's fonts: ASCII round trip, cell advance, tab stops, ligatures, combining mark, ZWJ emoji from the color font, Arabic levels and order, and `Hg` drawn offscreen through `Renderer` on lavapipe lighting pixels only inside its box; a missing font or adapter prints `skipped: …` and passes. `tests/png.rs`: [PNG references](#png-references). |
| `querion` | Blink timer on a fake clock (phases, deadline, stop visible after 10 s idle, restart on key, one flip after a long sleep); `QUERION_PRESENT_MODE` parsing; config → `TextSettings` (line height from `font-size × line-height`, rounded, at the default and the range ends); key events to `KeyPress` (Shift folded into characters, `S-tab`, `space`, `C-a` keeping its text, Super, dead and unnamed keys ignored, the US fallback for `о`, `ж`, Shift + `ж`, `C-ч`, none for ASCII); the sample opened as a scratch document; log target cap (own targets follow the level, others capped at `warn` below `trace`). Workers (since change 017), with a counting wake: a blocking job arrives and wakes once; 100 jobs arrive whole with 1 to 100 wakes; a result after `take` wakes again; a pending wake is not repeated until taken; a panicking blocking or async job yields its message and the next job runs; an async job arrives; dropping joins the executor threads. Files (since change 021, temp dirs through `test_dir`): `file::read` of empty, ASCII, multi-byte, CRLF and mixed text, BOM alone and with text, a NUL inside the head and just past it, invalid UTF-8 at the start, the end and across the head boundary (lossy, read-only), a 4-byte sequence split by the head (valid), a directory, a FIFO and a missing file; `file::save` creating a new file with the umask mode, a missing directory failing, keeping mode `02640` and writing the BOM, no temp file after a forced failure, a symlink kept and its target written, a dangling symlink failing, a hard-linked file written in place, a read-only directory written in place (skipped as root), a rewrite, a rename-over and a same-size same-mtime rewrite (ctime) refused with the file untouched, the returned stamp equal to a fresh stat; `diff` identity, middle replace and char-boundary cuts; `proptest`: `diff` turns old into new and replaces exactly between the common char prefix and suffix (also on ropes of many chunks), and read then save gives the same bytes for random text with or without a BOM and with `\n` / `\r\n` / `\r` breaks. `Disk`: a second `write` during a save runs after it with the new stamp, three quick writes run two saves with the newest text, a held save not newer than the finished one is dropped, a changed file refuses the save, focus reloading an unmodified document and not a modified, edited or saving one, a deleted file reading modified and recreated on save, a missing file opening as `new file`, open errors and read-only files as the message. Since change 022: `save_over` replacing a changed file; a forced save over a changed file; save as taking the new path and stamp, refused over an existing file unless forced, a plain save for the own path, an old-path check result dropped; the quit rule (exit with nothing modified, waiting for a running save, a failed save or an edit while waiting cancelling with the message, `force` exiting after saves); `paths::typed` for absolute, `~`, `~/`, relative, `~user`, unset and relative `HOME`; the startup message with one and several config problems. Command line: none, one path, two paths, `-x`, `--help`, `-- -x`. Clipboard (since change 023): MIME choice (order, charset case and spaces, none), `read_text` (UTF-8, empty, the size cap, invalid UTF-8, a pipe closed by the writer), `write_text` (chunks and joins, a closed reader as `BrokenPipe`), a `Spawner` on another thread delivering, running blocking and detached jobs and surviving their panics; against a fake compositor (`clipboard/fake.rs`: `wayland-server` with a seat and ext data-control, and another app as a second client) a copy from Querion read in each MIME type, a paste of the app's text, an offer without text, the primary selection both ways, only losing the current source reported, Querion taking the selection cancelling the app's source, a silent source not blocking and ending when closed, 16 MB both ways, no data-control global, and a closed compositor making the clipboard unavailable. Crash recovery (since change 024, temp dirs through `test_dir`): headers round trip for UTF-8, non-UTF-8, `-` and no path and both encodings, `proptest` over random path bytes, text and times; truncated, wrong magic, bad escape, empty path, unknown encoding, bad time, missing empty line and oversize headers refused; the session dir made locked with modes `0700` / `0600`, a rewrite replacing the file, no temp left after success or a failed write (failure message once), a BOM document written without its BOM; scan skipping a live session (lock held), this session and dot dirs, listing a dead one oldest first, removing an empty dead dir, leaving an unreadable file unlisted and its dir in place; discard removing the files and the dir; the snapshot following modified documents and dropping saved, closed and undone ones, read-only ones never in it, the writer getting only unwritten versions; `due` and the deadline on a fake clock (none when all is written, 4 s after the last input, the 60 s cap under steady input, immediate for restored ones, none while a job runs, no retry after `StorageFull` until a new version, other failures waiting for input), an inert recovery never waking; restore against the file, a missing file, text equal to the file, a file changed after the crash, a binary file, an open document, two sessions on one path in `written-ms` order, an unreadable copy left alone, old sessions removed only by the write after the restore; quit removing the dir and stopping writes, `keep` writing what is unwritten and keeping the dir. Panic hook: the test binary re-runs itself (`env::current_exe`, `--exact recovery::tests::panic_child`) as a child that installs the hook over a temp state dir: a panic on the UI thread leaves the recovery file and an `error` line with the message, the count and a backtrace; one on a spawned thread is logged and writes nothing; one while holding the logger's lock still writes the file and exits (60 s limit). `PanicLog` writing into the logger's file and skipping a held or poisoned lock; stale save temps (a dead pid listed, the own pid, another name and garbage not; reported on open, never removed); `Disk::restored` keeping an existing stamp. Search hits (since change 031): a find-all job returning every match for its version and an invalid pattern's message, `Finder` running one job with the newest waiting in place of older ones, and an editor request answered by the job taken as the hits. The window itself is checked by hand on Locus ([render.md](render.md#targets-and-measurements)). File walk (change 037): a temp git tree with `.gitignore` (ignored file, negated pattern, nested file), hidden files, a symlinked directory not followed and a symlinked file listed, name order, batches into the editor, the cap, the stop flag, an unreadable directory skipped and a missing root failing (git's global excludes off, so the host's do not count); a rank job's answer; `Latest<J>` as the find-all scheduling. Config loading logs the warnings of a gone experiment in `config.toml` and `keymap.toml` and applies both files (change [043](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/043-experimental-features.md)). Sessions (change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md), temp dirs): the FNV-1a key of the reference vectors; the workspace file only with `restore-session` on, no file given and a root; `load` with no files, of what a quit wrote, of another root, of invalid JSON and version 2 (messages, files left) and a missing field; writes making `0700` dirs and `0600` files, replacing them, no temp left after success or a forced failure, a missing workspace removing its file, the history merged with what another instance wrote, an older job running late writing nothing; `Saver` on a fake clock: no deadline without input, 4 s after the last input, the 60 s cap, none while a job runs, no job for an unchanged snapshot, one after a change, a failure told once and retried after input, nothing without files, a file argument writing the history only; since change [005](../plans/changes/005-no-projects.md) one `workspace.json` read back from any working directory, the old `sessions/` and `projects.json` never read. `start_editor` restoring a workspace instead of the sample and a command-line file winning over it; `Disk::opened` closing a missing restored file's view instead of opening `new file`. Since change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md): the start-up choice (dashboard over an empty scratch with the experiment and no file or workspace, none without it, none with a file or a workspace until every restored file failed), the compiled-in logo decoding to the full 1228 × 1281 art with transparent and opaque pixels (change 210), a broken PNG an error, and the logo's states (decode once shown, resize to the wanted size and upload, a size wanted while resizing resized after it, a stale copy dropped, the held size not resized again and the replaced copy removed, remove on close dropping the art and decode again, late results dropped, a failed decode or resize not retried). `instance`: the first start owning `querion.sock` (`0600` in a `0700` dir), a second start handing its absolute files and token, starts answered before the editor runs kept, a stale socket replaced, two starts at once making one owner, no runtime dir running alone, a bad line refused, the owner's exit removing its socket. The event loop itself has no test harness (it needs a Wayland display).. Since change [188](../plans/glyph/188-database-ssh-tunnel.md) the ssh tunnels (`src/database/tunnel_tests.rs`) against a private `sshd` per test (`openssh-server` in the dev image, run as the user on a free port of `127.0.0.1` from a temp dir, key login, a `python3` askpass stand-in): a forward reaching a greeting server through a `0600` socket, sessions sharing one master and forward, the idle close removing every file, a wrong key and a refused host key failing the open with ssh's last line, a refusing port still forwarded, sshd killed (sessions lost, the next statement reopening the tunnel or failing alone), and a user config with `ControlMaster auto`, `RemoteCommand` and a taken `LocalForward` changing nothing; the arguments, IPv6 forwards, too long a path and the sweep of ended Querions' files without ssh |
| `querion-syntax` | The compiled-in grammars on fixed samples (no `ERROR` nodes); highlight spans and their precedence; predicates over nodes split across rope chunks; a property test that an incremental re-parse after `input_edits` equals a fresh parse (node kinds and byte ranges) over generated multi-range edits of valid SQL with CRLF, a lone `\r` and non-ASCII text (change [032](../plans/glyph/032-tree-sitter-highlighting.md)). SQL fixtures for three dialects in `crates/querion-syntax/tests/fixtures/sql/` (since change [185](../plans/glyph/185-sql-language.md)): captures of its tokens and the block walk against the query; JSON and TOML, text objects, indentation and blocks on inline samples. Glyph's fixtures of its other grammars left in change [002](../plans/changes/002-database-client-trim.md). `querion-ui` checks every capture name of every grammar has a theme key or is plain on purpose. |
| `querion-remote` | Since change [076](../plans/glyph/076-ssh-remote.md): targets parsed and printed (user, port, IPv6, `/~/`, percent escapes, rejects; printed targets parse back, `proptest`); the `Host` names of an ssh config (patterns and negations, comments, `Match` blocks, `Include`). Glyph's SFTP tests left with remote projects in change [002](../plans/changes/002-database-client-trim.md) |
| `querion-db-protocol` | Since change [180](../plans/glyph/180-database-helper.md): every message round-trips (paths that are not UTF-8 too), frames split anywhere (`proptest` over random messages and chunks), oversized lengths refused, random bytes never panic, `Debug` without statements and values, cells and rows cut at their limits, the heaviest page under a frame. Since change [181](../plans/glyph/181-database-credentials.md) answers hidden in `Debug`, nothing left in a wiping framer. Since change [196](../plans/glyph/196-project-connections.md) `Store`, `Stored` and `Has` round-trip, `Store` hidden in `Debug` |
| `querion-db` | Process tests over pipes: hello and version mismatch, nonsense and the end of stdin (idle and busy), sessions at once, missing and foreign files, columns, values, pages of 200, errors with their place, nothing written (`VACUUM INTO` too), cancel under a second, queued, closed and superseded runs, snapshots. A panicking session with a stand-in driver. Since change [181](../plans/glyph/181-database-credentials.md) the password file parsers (`proptest` on random bytes), the order of the sources with a fake server and keyring, and a helper process with a fake server whose output is searched for its passwords; the desktop's keyring only by an ignored test (`cargo test -p querion-db --bin querion-db -- --ignored desktop`, in a session with a keyring), as the image has none. The editor side (`crates/querion-editor/tests/database.rs`) without a process; the task (`crates/querion/src/database/tests.rs`) against a `sh` helper that replays frames, and once against the real one when the workspace was built; a typed password is searched for in the log at `trace`. Since change [182](../plans/glyph/182-database-postgres.md) PostgreSQL from Debian in the dev image (`tests/postgres.rs`, harness `tests/server.rs`): one `initdb` template per container run in the temp dir, copied for each test, which starts its own server on a socket in its own directory and a port of `127.0.0.1` and stops it with `immediate`; nextest runs each test in a process of its own, so no server is shared. Every built-in type, arrays, a composite, an enum and a domain read as `psql` prints them (`psql` runs beside); origins, pages of 200, a later statement closing a result, `SHOW`, `EXPLAIN`, `SET` kept; writes, `SET` and `set_config` to read-write, `VACUUM`, `CALL` and `DO` with `COMMIT`, two statements, transaction control, `COPY`, `DISCARD ALL` refused, also after `RESET ALL`; errors with their place, notices, cancel in `pg_sleep`, a backend killed mid-result (lost, then connected again), SCRAM asked again after a wrong password, a refused prompt, `~/.pgpass`; TLS from a CA made by `openssl` (`verify` with `ca`, a wrong name and no `ca` refused, `require`'s notice, a client certificate) and a server without TLS under each mode. The idle close runs in the helper's own tests (`src/postgres/tests.rs`) with an idle of 300 ms. A PostgreSQL test takes about 3 s alone and up to 10 s under `make ci`'s load, the tests running side by side; `make ci` took 72 s of tests with them. Since change [183](../plans/glyph/183-database-mysql.md) MariaDB from Debian in the dev image (`tests/mysql.rs`, harness `Mysql` in `tests/server.rs`, shared with the helper's own tests through `test_server`): one `mariadb-install-db` template per container run, made under a lock as many at once fail, copied for each test, which starts its own `mariadbd` without Linux AIO on a socket and a port of `127.0.0.1`. Every column type as the `mariadb` client prints it (zero dates, `BIT`, JSON, geometry, unsigned 64-bit, binary and text collations) and their names and origins; the session read-only, `utf8mb4` and its `net_write_timeout`; pages; a later statement stopping a million-row result; 40 results stopped after their last row was sent, the next statement unhurt; cancel in `SLEEP`; writes and DDL refused by the server, transaction control, `SET` of the mode, an executable comment first, two statements and `LOAD DATA LOCAL` refused, nothing changed; a procedure that commits closes the session; errors and their numbers, no statement, parameters; a connection killed mid-result (lost, then connected again); a result left past a `net_write_timeout` of 2 s; `mysql_native_password` and `ed25519` asked again after a wrong password, `~/.my.cnf`; TLS (`verify` with `ca`, a wrong name and no `ca` refused, `require`'s notice, a client certificate) and a server without TLS under each mode. The idle close in `src/mysql/tests.rs`. The tests of `mysql84::`, ignored, are the shared part with `caching_sha2_password` (with and without TLS, full and cached, `program_name` without TLS) against the MySQL 8.4 of `make test-mysql` (`QUERION_TEST_MYSQL`), which runs them alone in about 75 s, most of it the server's start; the `CI` workflow runs them too, in a step after `Check`, since change [009](../plans/changes/009-test-fixes-and-coverage.md) (two had failed unseen). `definitions_run_back` gives its user `SHOW_ROUTINE` on MySQL; `a_routine_body_not_shown_is_an_error` reads a routine without it. Since change [196](../plans/glyph/196-project-connections.md) `Store` and `Has` against the fake keyring (kept, had without unlocking, no service); the editor side of the connection form in `crates/querion-editor/tests/database.rs` (a password given drawn as `given` and in no request, history or row, kept in the keyring before the file is written, saved without it when the keyring is not available, a test answering with the form's password and keeping a typed one, a URL in a secret prompt, `.env` asked for in a prompt with the working directory's filled in (a relative path from there, `~/` from home, `esc` back to the form) filling the form without connecting, a relative SQLite path taken in the `.env` file's directory, a `.env` host offered as `compose` for one running compose service and not for two, every connection listed in file order from any directory, the old identity offered to be forgotten, a changed connection's session marked); the `.env` reader in `crates/querion/src/database/env.rs`. Since change [188](../plans/glyph/188-database-ssh-tunnel.md) `tests/tunnel.rs`: PostgreSQL and MariaDB through a real `ssh -N -L` to a private `sshd`, their certificates checked against `host` (`localhost` taken, another name refused), a cancel through the tunnel, a closed port named with host, port and ssh host, `Lose` and the next statement connecting again, ssh ending under a running statement; the MySQL bridge (`src/bridge.rs`): bytes both ways, another process refused, `/proc/net/tcp` addresses. Since change [195](../plans/glyph/195-database-docker.md) `tests/docker.rs`: ways in tried in order past refused, closed and silent ones against PostgreSQL and MariaDB, nothing sent to a way before the server spoke, the container's password asked of Querion and a wrong one falling through to the prompt, `docker-password = false`; a container's `.pgpass` line is its own name, never `localhost`. The app's side (`crates/querion/src/database/docker_tests.rs`) with a fake `docker` on `PATH` that answers from files and runs `exec` here: lookups and their errors, contexts, compose labels, quoting over ssh, variables and `_FILE`, the relay with `bash`, `socat` and `nc` and without a tool, sessions held, looked up again and released. `make test-docker` (`docker_live.rs`, ignored otherwise) runs the official PostgreSQL, MySQL 8.4 and MariaDB 11 images in a `docker:dind` daemon unpublished, published, on loopback only, on an internal network, on `none` and `host`, with compose labels and a password file, recreated while connected, and through a `tcp://` context, each through the whole of Querion |
| `querion-sql` | Since change [182](../plans/glyph/182-database-postgres.md): strings with their escapes, `E''`, `U&''`, dollar quotes with tags, nested comments, `::`, `?` operators, SQLite trigger bodies, unclosed text running to the end; `proptest`: tokens cover the input in order, never panic, splitting joined statements gives them back; on valid SQL the token bounds agree with `sqlparser`'s (`tests/oracle.rs`). Since change [183](../plans/glyph/183-database-mysql.md) the MySQL dialect: backslash escapes, `"` strings, backquotes, `#` and `-- ` comments (`--1` is not one), executable comments, variables, operators, procedure bodies under `DELIMITER`, a dump's `/*!50003 … */`, `mysql_action`; in the property tests too (the joined statements without `DELIMITER`), and against `sqlparser`'s MySQL dialect |
| Rendering, UI | Render offscreen with `wgpu` on a software adapter (lavapipe), compare against stored PNGs with a small tolerance ([PNG references](#png-references), since change 014). `insta` scene snapshots in `querion-ui` since change 015 ([scene snapshots](#scene-snapshots)). |
| Performance | `querion-bench` (`make bench`, not in `make ci`, which only builds and lints it): `divan` benches of the text core on generated 1 MB / 100 MB / 1 GB text, one 1 GB line and one 10 MB grapheme cluster (open, full pass, clone, edits with one and many cursors, history, positions, grapheme steps, grapheme steps capped at 1 000 and 10 000 chars (change 098), viewport), with allocation counts; a second target measures resident memory of rope, open peak and history from `/proc`. Numbers and limits in [core.md](core.md#large-files). Target `text`: shaping 200 visible lines cold / warm / one changed, the whole-file `Buffer` alternative, one 10 000-char line, an offscreen 4K frame with 200 quads through `Renderer` and one of 10 000 shapes (change 057) (lavapipe; `QUERION_BENCH_GPU=hardware` in `make gui-shell` for the real GPU); numbers in [render.md](render.md#measurements). Target `typing` (change 025): one key typed (char and backspace in turn), a cursor move (`l` / `h`) and a one-line scroll (`j` on the bottom row) through `Editor`, `Compositor` (pane, status bar, minibuffer; since change 046 the tab bar, a second open document and the hits of a search, so the gutter, tab bar and scrollbar ticks are drawn) and `Renderer` at 1080p and 4K, full redraw and a damage prototype (item diff, scissored redraw into a retained texture, full copy), with key, frame, diff, `prepare` and draw timed apart; before timing, each damage case checks its image against a full redraw (tolerance 2 per channel); `diff_4k` and `copy_4k` time the diff and the copy alone; numbers in [render.md](render.md#typing-and-damage). Since change [098](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/098-profiling-research.md) it also times one typed char with 0 to 100 000 search hits (`hits_type_char`) and the worker's `find_all`, one typed char in the document as SQL with the highlights and reparse after it (`highlight_type_char`), bench-only candidates for mapping hits and keeping highlights (`remap_*`, `respan_*`, in `benches/research/`), and the 4K frame split per component and `prepare` per layer (`split_4k`); numbers in the plan. Since change [105](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/105-prepare-fixed-cost.md): `prepare` of a scene of one item or of N shaped lines alone (`prepare_alone_4k`), of the typing scene cut to each kind of item (`prepare_split_4k`), and one `write_buffer` (`prepare_write_buffer`); numbers in the plan. Change [109](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/109-kept-line-buffers.md) removed its bench-only model of handing the shaped lines to `glyphon` (`prepare_lines_4k`) once the kept buffers became the product. Since change [167](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/167-code-block-opaque-fill.md), `QUERION_BENCH_RESOLVE=1` copies one pixel out of the target after each full-redraw draw, which makes RADV resolve its fast clear as presenting a frame does, so pixels left at the clear color are paid for as in the editor. Target `search` (change 031): `find_next` and `find_prev` misses and `find_all` with and without hits on 1 MB and 100 MB; numbers in [core.md](core.md#measurements). Target `syntax` (change [032](../plans/glyph/032-tree-sitter-highlighting.md)): since change [002](../plans/changes/002-database-client-trim.md) SQL alone: first parse, re-parse, `Syntax::edit` and `input_edits` after one typed char of 1 MiB of a dump, one long `INSERT` line and statements the grammar does not parse, the highlight query over 200 visible lines and over one line of 1 KiB to 64 KiB (Glyph's Rust, PHP and Markdown inputs left with their grammars); numbers in [syntax.md](syntax.md#measurements). Target `picker` (change 081): ranking 100 000 rows and a query typed char by char over 10 000 to 1 000 000 rows now and with narrowing and scoring on threads (`typed_*`, change 098). Target `panels` (change [080](../plans/glyph/080-panels.md)): a 4K compositor frame with the database panel open in the left dock against one without (within 10 %). Target `frames` (change [097](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/097-frame-hot-paths.md)): a 4K compositor frame of parsed SQL with one and two side-by-side views, and with 1 and 10 000 cursors spread over the document or kept below the screen; numbers in [render.md](render.md#profiling). `loader_4k` (change [192](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/192-activity-loader.md)): the frame without and with the loader in the minibuffer (within 10 %). Since change [165](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/165-text-prepare-research.md): the text-only `prepare` and draw of the typing frames at 4K and 1080p (`text_prepare_4k`, `text_prepare_1080p`: a typed char, a cursor move, a blink, a one-line and a 3-line wheel scroll, two side-by-side panes, the command palette over a pane); change [166](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/166-text-prepare-kept.md) removed 165's bench-only candidates (`benches/research/text_prepare.rs`, `tests/text_prepare.rs`) once the product keeps glyph instances per line, and checks the kept renderer's frames against a fresh renderer's before timing; numbers in the plans. `make bench-check` (change [029](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/029-profiling.md)) runs `typing`'s full-redraw cases against latency budgets and fails on a miss ([render.md](render.md#profiling)); not in `make ci`. Key to photon on Locus stays manual. |

## Scene snapshots

Since change 015. `crates/querion-ui/tests/scene.rs` builds an editor
with one document, a `Compositor` with `Panes` (an `EditorPane` and a
`StatusBar` per view, since change 039) and a `Minibuffer` (since
change 022), and a `TextSystem::bundled_only` at 14 px (line height
20; `Case::line_height` sets another, as the 14 and 28 px snapshots of
`line-height` 1.0 and 2.0 do since change 118), sets the view sizes from the layout (`Case::resize`), then dumps the `Scene` of
one frame as text (`tests/common/mod.rs`): the view's top line, then
per layer one line per quad and text run (rectangles at 0.01 px,
colors as hex) with each run's line texts. `insta::assert_snapshot!`
compares it with `crates/querion-ui/tests/snapshots/scene__<case>.snap`.

- Cases: empty scratch; normal block at line start and mid-line;
  insert bar at a line end; end cursor on the empty last line;
  primary and other cursor; a selection over two lines with its line
  break; cursor hidden by the blink; a view scrolled to its cursor; a
  block over a tab and over a ZWJ emoji (the whole cluster); a line
  wider than the pane (cursor past the edge not shown); status bar with
  a path and `CRLF`; a window shorter than one row (only the
  minibuffer row); status bar with a pending count, pending keys and
  both; `[+]` with a message in the minibuffer, and `[RO]` and `UTF-8
  BOM` (change 021); `SEL` with a block cursor, `2/5` and a pending
  count before `2/2` (change 027); a `:` prompt with the caret mid-input, the quit
  question and a prompt wider than the row scrolled to its caret
  (change 022); search hits under the selection with `1/4`, and hits
  crossing lines partly in a scrolled view (change 031, with the
  counts `2/5`, `5`, `…`, none after `esc` and `100000+` checked
  through `StatusBar::texts`); plus tests of `StatusBar::texts` and
  `Minibuffer::text`. Diagnostics are set on the document directly
  (Glyph's `Case::served` ran `rust-analyzer`, gone with the servers
  in change [002](../plans/changes/002-database-client-trim.md)):
  signs in the most severe color per line, diagnostics in a file
  without a language, and the status counts with the message under
  the cursor. Since change 037 `Case::with_picker` adds the `Picker`: a
  file picker with a query, matched chars, the selected row, a label
  cut from the left and `3/4…` while listing; a list scrolled to its
  selection; a buffer picker; a window with room for the input row
  only; no picker drawing an empty layer and leaving the pane's
  viewport unchanged; the picker's caret. Since change
  [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md) with the hint row:
  marked file rows with `●` and `2 marked · 3/3`, buffer rows with
  `[+]` and `E2` `W1` in their colors, the palette's names, keys and
  docs in columns, a narrow window leaving the doc out, hints off
  giving their row to the list;
  `cut_left` / `cut_right`, rows under a point. Since change
  [039](../plans/glyph/039-splits.md): two views side by side and
  stacked, three nested with the separator through the status lines,
  unfocused cursors staying while the focused one blinks, an
  unfocused view in insert mode drawing blocks, odd widths (the extra
  pixel to the first pane), panes shorter than their status line; the
  viewports of every view with rows and columns, the caret from the
  focused pane, `StatusBar::texts` of an unfocused view. Since change
  [046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md) every case
  has a `TabBar` first in the stack and the gutter (the old cases moved
  right by it and gained line numbers and the language in the status
  line); `Case::options` sets `Options`, and `Case::keys` gives
  printable keys their text: relative numbers, the same absolute in
  insert mode, numbers off keeping the sign cell, a 1200-line document's four-digit column, scrollbar
  ticks for diagnostics and hits and none while the hits are stale, two
  panes with their gutters and thumbs, the bar under `always` with one
  tab and none under `multiple` or `never`, three tabs in their three
  states, same-name tabs with parents, overflowing tabs around the
  current one. Unit tests beside them check
  `Compositor::caret()`: block, bar, end cursor, cursor outside the
  pane, the prompt's bar while a prompt is open.
- Dashboard (change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md)):
  `Case::dashboard` draws an empty scratch under the dashboard with
  `DashboardBox` after `Panes` and the picker on top; its snapshots
  write the version as `<version>` so a bump leaves them alone. A full
  window with the logo (a real `ImageId` from a renderer on lavapipe;
  skipped without an adapter) and the menu; the logo's space kept
  before the image is there; the logo's physical size asked for at
  scale 1 and 1.5 and none in a short window (change 210); unit tests
  of the logo's lines (at most 16, 35 %, none under 24) and of its rect
  on whole physical pixels with the art's aspect at scales 1, 1.25,
  1.5 and 2, and shrunk to a narrow area; a short window (no logo);
  the version and the menu alone; a narrow window cutting the labels at
  the left. Hit tests: a menu row and the last one, no row on the blank
  and version lines, below the rows or beside them, the minibuffer below,
  a picker over the dashboard taking the pointer, the panes again once
  it closed.
- Update: `docker compose run --rm -e INSTA_UPDATE=always dev cargo
  nextest run -p querion-ui --test scene`, then read the changed
  `.snap` files before committing. A bundled-font or `cosmic-text`
  bump that moves x values regenerates them in its own change.
- `querion-ui` unit tests: layout (bottom docking, a window shorter than
  the fixed heights, overlays over the fill, top bars above the fill
  and the overlay), pane rows and picker rows at several heights, quad
  clipping, `Lines` order and buffer reuse; since change 046 the
  number column width at 0 to 100 000 lines, relative numbers, the
  scrollbar thumb (fitting text, top,
  middle, end, minimum height, past the end, one row), ticks (severity
  over a hit, rows on a short track) and the tick cache rebuilt only
  for a new version, total, height or view, tab names with parents
  (three deep included), labels cut at the left on a grapheme, the
  window of tabs keeping the current one in view, and when the bar is
  shown.

## PNG references

Since change 014. `crates/querion-render/tests/png.rs` draws a `Scene`
through `Renderer` on the fallback adapter (lavapipe in the dev image)
into an `Rgba8UnormSrgb` target, reads it back and compares it with
`crates/querion-render/tests/png/<name>.png` (8-bit RGBA).

- Pass: every channel of every pixel within 2 of the reference.
  lavapipe and `swash` are deterministic; the tolerance only absorbs
  blend rounding.
- A failure writes `<name>.actual.png` and `<name>.diff.png` (bad
  pixels red over the dimmed frame) to `png-diff/` in the target
  directory (`$CARGO_TARGET_DIR`, `/home/dev/target` in the dev image).
  A missing reference fails the same way.
- `QUERION_UPDATE_PNG=1` rewrites the references instead
  (`docker compose run --rm -e QUERION_UPDATE_PNG=1 dev cargo nextest run
  -p querion-render --test png`); look at them before committing.
- Text uses `TextSystem::bundled_only`, so references do not depend on
  the image's font packages. A Mesa bump in the image that moves blend
  rounding past the tolerance regenerates them in its own change.
- No adapter: `skipped: …` and pass, as in `tests/offscreen.rs`.
- Cases: quads at scale 1.0, 1.25 and 2.0 (fractional edges, alpha over
  alpha, an `over` quad, a later layer covering an earlier one); two
  lines of text at 1.0 and 1.5; text cut to its run's clip; quads under
  and over text. Also checked without a reference: a run naming lines
  that were not shaped is an error, its quads still draw and its text
  does not. Since change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md)
  images: an opaque checker at its own size (every texel exact since
  change 210),
  the same at half size (its mip level), a white square with a
  transparent ring scaled up over a red quad (no pixel darker than the
  red: no dark fringe) and an image between a layer's `under` quad and
  its text, under its `over` quad; a removed image is left out.
  Since change [057](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/057-shape-pipeline.md) shapes: a
  segment at 0°, 30° and 90°, a fork S-curve, a disc, a ring and a
  translucent rounded box at scales 1 and 2 (the disc's centre exact,
  its edge between disc and background); 1 px lines on, between and
  across pixel centres, a 0.2 px line raised to half a pixel and a
  curve at 1.25; a rounded box under text, a disc over an image, a
  line over an `under` quad and under text, all under an `over`
  quad.
- Text frame sequences (change
  [166](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/166-text-prepare-kept.md)), checked without a
  reference: an editor's text (tab bar, panes with gutters, status
  line, popup) typed into, the cursor moved and blinking, scrolled by
  one and three lines, a popup opened and closed, panes split, the
  scale changed; every frame drawn by one renderer kept across the
  frames equals the same frame drawn by a fresh renderer. The text
  pass's unit tests place each line's kept instances against a
  reimplementation of `glyphon` 0.12's placement (integer, fractional
  and negative origins, cut clips, scales 1, 1.5 and 2), check which
  areas and layers are written again, and fill a small glyph atlas
  until it clears itself, every frame equal to a fresh pass's.
- `image` unit tests (change 053): mip chain sizes down to 1 × 1 for
  odd sizes, an odd row keeping its mean, transparent texels staying
  zero at every level whatever their colour, a half-covered white
  2 × 2 averaging to premultiplied 0.5 in linear light, `f16` bits of
  0, ±, 1, 0.5, the largest finite, overflow, infinity, NaN, the
  smallest normal and subnormals, rounding to nearest even, and the
  bytes and format per target.

## Generated text (`querion-core`)

`crates/querion-core/tests/common` builds each case by inserting pieces at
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

`make mutants` runs `docker/mutants.sh` in the `mutants` compose
service: `cargo mutants -p` over `querion-core`, `querion-editor`,
`querion-config`, `querion-db-protocol`, `querion-remote`,
`querion-sql` and `querion-syntax`, plus `ARGS`. `--changed-since <rev>` in `ARGS` keeps
the crates with a file changed in `rev..HEAD` (`last`: the commit of
`Last run:` below, every crate when none is recorded), and stops
without a run when none changed; `ci/mutants-due.sh` reads the crate
list from the script. The service caps memory at `MUTANTS_MEM_PERCENT` (90) % of the host's with
no swap, and the script refuses to run without a cgroup memory limit
unless given `--no-memory-limit`. Each worker builds in the `target/`
of its own copy under `/tmp` (`CARGO_TARGET_DIR` unset; a shared one
makes parallel workers test each other's builds) and tests under the
nextest `mutants` profile (stops at the first failure and terminates
the tests still running, `terminate = "immediate"`; 20 s per test: `period = "10s"`,
`terminate-after = 2`) with CPUs / jobs test threads. A test over the
limit fails the baseline (the tests without mutations), so no mutant is
tested; `docker/ci.sh` therefore runs `ci/slow-tests.sh` on the JUnit
report of the `ci` profile and fails when a test of a pure crate ran
longer than half that limit, naming the tests. The script reads the
limit from `.config/nextest.toml` and the crates from
`docker/mutants.sh`, and refuses a `mutants` profile with overrides.

Jobs default to the smallest of CPUs / 4, the memory limit / 3200 MiB
and (free `/tmp` − 2 GiB) / 1600 MiB, between 1 and 8; a `--jobs` or
`-j` in `ARGS` wins. The per-worker numbers are one `querion-editor`
worker's peak memory and copy size, measured 2026-11-04, plus 25 %.
The run does not start unless every job's copy fits with 2 GiB spare,
and is stopped with SIGINT (keeping `mutants.out/`) when `/tmp` falls
under 1 GiB free. Afterwards it prints how many processes the memory
limit killed and explains exit codes 2 (missed), 3 (timeout) and 4
(baseline failed).

Each test process also runs under its own data limit (`RLIMIT_DATA`,
2 GiB), so a mutant that loops while allocating aborts with "memory
allocation of N bytes failed" (a failure, so the mutant is caught)
instead of filling the container, where the kernel may kill another
worker's `rustc`, linker or test and leave that worker's mutant
untested. The script sets `CARGO_TARGET_<host triple>_RUNNER` to
`docker/test-limit.sh`, which runs each test binary (not `rustc` or
build scripts) under `prlimit --data`, or `ulimit -d` without
`prlimit`; it refuses to run when that runner is already set.
`RLIMIT_DATA` counts the heap and private writable mappings but not
reserved address space such as glibc's 64 MiB thread arenas, which a
low `RLIMIT_AS` would count against healthy threaded tests. The limit
is the largest peak RSS of a test process without mutations, times 2,
rounded up to whole GiB, at least 2 GiB: 568 MiB on 2026-12-03
(`querion-editor`
`labels::a_document_without_whole_file_features_still_labels`, a test
change 006 removed with label jumps).
`MUTANTS_TEST_MEM=<GiB>` overrides it. To measure again, run the pure
crates' tests (`cargo nextest run --profile mutants -p <crate> …`) in
the dev container with the runner set and
`QUERION_TEST_DATA=measure:<file>`: the runner then sets no limit and
appends each test's peak RSS in KiB (`ru_maxrss` of `wait4`, from
`python3`) and command line to the file. cargo-mutants has no
baseline-only run, and a measuring mutation run would count the
mutants' tests too. After a run the script counts the tests that
aborted on the limit. Without the immediate termination a mutant that
one test fails at once would still wait for a test leaking slowly in
parallel, which reaches the limit only after cargo-mutants' 20 s
timeout and turns the caught mutant into a timeout.

Missed mutants are listed in `mutants.out/missed.txt`. Each one is
either killed by a test that checks the behaviour it breaks, removed by
simplifying code that has no effect, or, when it cannot change
behaviour, excluded by an `exclude_re` entry in `.cargo/mutants.toml`
with the reason above it. An exclusion names the function, not the line,
and adds the column only where the function has two such operators.
Limits and constants are tested with literal values (`4096`,
`67108864`), not the constant, which would move with the mutant.

Records the date of the last run and the commit it tested,
`Last run: YYYY-MM-DD (<commit>)`; `ci/mutants-due.sh due` reads it.

Last run: 2026-12-10 (db4bc0d)

## Coverage

`make coverage` (`docker/coverage.sh`, change
[009](../plans/changes/009-test-fixes-and-coverage.md)) runs the
workspace's tests under `cargo-llvm-cov` in the dev container, in its
own target dir (`llvm-cov-target`), and writes `coverage/summary.txt`
(line coverage per crate and per file) and `coverage/html/`
(git-ignored); `ARGS` go to `cargo llvm-cov nextest`. Left out: the
ignored MySQL 8.4 and Docker tests and the million-row memory tests,
which pass nextest's 300 s limit instrumented. Not part of `CI` and no
threshold: an instrumented build doubles the run, and a percentage
rewards running code over checking it, which mutation testing measures.

The database helper's tests run it as a child process; its lines count
only when it exits by itself, as its profile is written on exit, so the
test `Helper` closes stdin on drop and kills only after 2 s.

Instrumented, the MariaDB TLS tests take about 55 s each; under other
load at the same time they can pass the tests' 20 s wait for a message.
Run it on an idle machine.

Line coverage, 2026-12-07 (change 009):

| Crate | Before | After |
|---|---|---|
| `querion-core` | 99.4 % | 99.4 % |
| `querion-editor` | 94.0 % | 94.6 % |
| `querion-config` | 97.7 % | 97.7 % |
| `querion-db-protocol` | 91.4 % | 97.0 % |
| `querion-remote` | 98.6 % | 98.6 % |
| `querion-sql` | 98.7 % | 98.7 % |
| `querion-syntax` | 95.8 % | 95.8 % |
| `querion-db` | 55.2 % | 88.6 % |
| `querion-render` | 95.0 % | 95.0 % |
| `querion-ui` | 95.2 % | 95.2 % |
| `querion` | 71.1 % | 71.1 % |
| total | 86.6 % | 90.2 % |

"Before" counted no line the helper ran in a killed child process;
most of `querion-db`'s and `querion-db-protocol`'s gain is that
measurement, not new tests. `querion`'s gap is the event loop, window
and GPU code, which needs a harness of its own.

## Test health check

`make test-health` (`docker/test-health.sh`, `RUNS ?= 10`) times each
`make ci` step (formatting with `--check`), runs the whole nextest
suite `RUNS` times at twice the CPU count in test threads (nextest
profile `health`, JUnit report) and prints tests that failed in some
runs (flaky) or in all (broken) with their failure counts and first
message, the 15 slowest tests by median and each run's time. It
changes nothing and retries nothing. When it is offered and what
follows: [process.md](../process.md#test-health-check).

Last checked: 2026-11-14

## Cloud runs

Change [213](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/213-cloud-ci.md), the same setup as
Locus's. Workflows in `.github/workflows/`:

| Workflow | When | Where | What |
|---|---|---|---|
| `CI` (`ci.yml`) | Push to `master`, or manual on any branch; not on pull requests, so a commit pushed to a branch with a pull request and then to `master` runs once. A newer push waits for the running one | `ubicloud-standard-2`, 120 min | Frees the runner's preinstalled toolchains, builds the dev image with buildx (layer cache `type=gha`, scope `querion-dev`), restores the cargo registry, git and target dir (bound through `ci/compose.yml` to `$CI_CACHE`), runs `docker/ci.sh --check`; on `master` pushes drops `incremental/` and saves the cache. No secrets |
| `Mutants` (`mutants.yml`) | Manual: scope `changed` (default), `full` or `diff` (`--in-diff` against `base`), server type, `max-price` (0.05 EUR/h net), `max-cost` (0.80 EUR net per run) | `ubuntu-slim` for the gate, then a Hetzner server for the run | First `ci/hetzner.sh ci-passed` checks the newest `CI` run of the dispatched commit: it waits while that run is queued or in progress (up to 45 min, every 30 s) and stops the workflow before any server exists when it failed, was cancelled or never ran. Then `make mutants` with `--changed-since last`, nothing or `--in-diff`, until done or until `max-cost` is spent; `mutants.out/` as an artifact; the job summary lists mutants per crate (`ci/mutants-due.sh summary`), the server type, the `Last run:` line to record and the server's cost |
| `Mutation run due` (`mutants-due.yml`) | Mondays 06:17 UTC, or manual | `ubuntu-slim` | `ci/mutants-due.sh due`; when due, opens or updates one issue "Mutation run due". Never starts a run |
| `Profile` (`profile.yml`) | Manual: base (empty: head's parent), head (the dispatched commit), one bench or all, server type, `max-price` (0.15 EUR/h net), hours | Hetzner server with dedicated vCPUs | Base and head resolved to commits; when they are one commit, head alone is profiled and timed. Otherwise both checked out side by side on one server, each profiled with head's compose file and `docker/bench-profile.sh --hot`; then per bench `timings` four times, base, head, head, base (change [224](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/224-profile-same-commit-and-noise.md)), and `compare`; artifact and summary below |
| `Hetzner reaper` (`hetzner-reaper.yml`) | Every 3 h, or manual with `dry-run` | `ubuntu-slim` | Deletes `querion-ci` servers past their `deadline` label |

Hetzner servers (`ci/hetzner.sh`): `install` fetches the pinned
`hcloud` CLI and checks its checksum; `up <name> <kind|type> [<hours>]
[--perf]` asks GitHub for a just-in-time runner config labelled with
the server's name `querion-ci-<run>-<attempt>`, creates the server from
the `docker-ce` image with label `querion-ci`, labels `run` and
`deadline` (hours + 15 min), firewall `querion-ci` (no inbound rules, so
all inbound is dropped) and SSH key `querion-ci` (only the public half
exists; without a key Hetzner mails a root password), and waits up to
10 min for the runner; cloud-init starts the runner as user `runner`,
and with `--perf` sets `kernel.perf_event_paranoid=1`. The type is
picked from live `hcloud server-type list` prices at each `up`, every
candidate tried per location until one is created: `mutants` the
lowest net price per vCPU-hour among x86 types with at least 1 GiB per
vCPU and 8 or more vCPUs, `profile` the cheapest x86 type with 4
dedicated vCPUs, in locations that still order them. Only candidates
at or under `MAX_PRICE` (net EUR per hour; 0.05 for `mutants`, 0.15
for `profile`, none for a named type) are tried; when all are sold out,
`up` waits a minute and tries again, 5 times, then fails without
creating anything, never taking a dearer type. `ci/hetzner.sh types
<kind>` lists the candidates within and over the cap. With `MAX_COST`
(net EUR per run, change
[219](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/219-mutants-cost-cap.md)) each candidate gets
`floor(MAX_COST / hourly)` started hours, at most 24, and one that
cannot afford an hour is skipped; without it the server gets `<hours>`.
`up` outputs `hours`, `price-hourly` and `job-minutes` (hours × 60 −
10), the mutation job's timeout, so a run goes on until done and only a
hung one is cut off. `down` deletes the server and the runner
registration and runs in an `if: always()` job; before it, `cost
<name> <hourly>` writes `Server cost: N h × P EUR/h = C EUR net` (started
hours since the server's `created`; the primary IPv4 is billed apart)
to the mutation run's summary. Job timeouts sit 10 min under the
server's hours, as Hetzner bills started hours, and the reaper catches
the rest, up to 3 h past the deadline. The
Hetzner jobs cache the dev image under scope `querion-dev-hetzner`:
Ubicloud serves the Actions cache from storage the Hetzner runners do
not reach.

Secrets: `HCLOUD_TOKEN` (Hetzner Cloud project token, read and write)
and `RUNNER_TOKEN` (fine-grained GitHub token, Administration: write on
`querion` alone, for the runner configs). The `CI` workflow needs the
Ubicloud GitHub App installed for the repository. Locus's servers use
`locus-ci` names and labels, so the two reapers never touch each
other's servers in a shared project.

Profiling (`docker/bench-profile.sh`, also `make bench-profile ARGS=...`
in the `bench-profile` service, the dev image with `CAP_PERFMON`):
every divan bench of `querion-bench` (those calling `divan::main`;
`large_file_memory` prints its own tables and is left out) or one, with an optional divan filter. Each is built with
`CARGO_PROFILE_BENCH_DEBUG=line-tables-only` and
`-Wl,-z,separate-code` (perf's libdw unwinder rejects rust-lld's shared
code and read-only pages), `--timings` runs it once without perf into
`<bench>.divan.txt` (`timings <bench> <dir> <run>` does that alone, run
2 into `<bench>.divan.2.txt`, building only when the binary is stale),
then `perf record -F 999 --all-user --call-graph
dwarf` with `--min-time 1`, on `cycles` or on `cpu-clock` where the VM
has no hardware counters (exit 3 when perf has neither). Stacks keep
inlined frames; where `perf script` prints a mangled symbol above the
frames inlined into it at one address (Rust's symbols differ from their
names in the debug info), the symbol is moved below them first, so
callers nest over their callees (change
[013](../plans/changes/013-grid-layout-cost.md), `ci/test.sh` holds a
raw `perf` 6.12 sample). They are demangled with `rustfilt` and
collapsed with `inferno` into `<bench>.folded` and `<bench>.svg`;
`--hot` writes the 15 function symbols with the most self time and
their share (`<bench>.hot.md`), from a second collapse of `perf script
--no-inline`, since inlined frames would split a function's time into
`next`, `index` and closures, with
lavapipe's JIT-compiled shaders (`[perf-<pid>.map]`, no symbols by
nature) as `[JIT code]`; libc's functions are named through the dev
image's `libc6-dbg`; the
`.data` file is deleted unless `--keep-data`. `compare <base> <head>`
writes a differential flamegraph per bench (`inferno-diff-folded`, red
where head spends more) and `summary.md`: divan medians base against
head, each the mean of the tree's two runs, with the change and a noise
column (the larger gap between a tree's two runs, relative to their
mean; `–` with one run), a change within twice the noise marked
`(noise)`; a bench without base timings gets head's medians and noise
alone; then head's hot tables. Cloud timings report;
they do not fail a run.

`make deps-check` also runs `ci/pins.sh`, which sets each `uses:` pin
of the workflows and `HCLOUD_VERSION` / `RUNNER_VERSION` of
`ci/hetzner.sh` against the newest release tag of its repository
(`git ls-remote`); a major-only pin (`v7`) is current while the newest
tag has its major.

## Open questions

- Research proposes CI on a Wayland VM. The `CI` workflow runs the
  container's headless rendering tests (lavapipe); a real compositor
  run is manual: `make run` opens Querion on the host Locus session.
