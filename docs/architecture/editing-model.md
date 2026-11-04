# Editing model

Emacs concepts as the frame, Helix selection-first editing as the
interaction. Source: custom-drawn research, "Reconciling Editing
Paradigms"; feature list in [scope.md](scope.md).

Crate: `glyph-editor` (pure) owns `Editor`, `Document` (text, history,
syntax tree), `View`, modes, the command registry, `Context` and the
commands. It builds on `glyph-core` for text and transactions,
`glyph-syntax` for trees and `glyph-config` for settings
([workspace](workspace.md)).

## From Emacs

- **Buffer vs view.** A `Document` holds text; a `View` is a viewport
  onto one document with its own selections and scroll. One document can
  be shown in several views (splits) at once.
- **Commands are named, first-class actions.** Every user action is a
  command in a registry. Keymaps, the command palette and the minibuffer
  all invoke commands by name.
- **Layered keymaps.** Lookup order: minor modes (temporary, additive),
  then major mode (per language), then global. Keymap layering is
  separate from the editing mode (normal, select, insert).
- **Minibuffer.** One prompt line for commands that need arguments (open
  file, search, `:` commands). Simplified: built-in commands only, no
  interpreter.

## From Helix

- **Select, then act.** Motions create or extend selections; actions
  (`d`, `c`, `y`, …) work on the current selections and take no motion
  argument.
- **Multiple selections are the base case.** A selection is a non-empty
  list of ranges with one primary; one cursor is a list of one.
- **Modes:** normal, select (motions extend), insert. More modes need
  a plan.
- **Commands do not keep state.** A command takes `&mut Context` (a
  borrow of the `Editor` plus count, register and pending input for
  this one invocation), reads selections, and applies its effects
  through `Context`: a `Transaction` (see [core.md](core.md)), a new
  selection, undo / redo, a mode change. File and process effects are
  queued as requests the binary carries out. `Editor` records history,
  maps other views and raises the version in one place, so no command
  can skip one; commands stay testable without a window.

## Editor state

`glyph-editor` (change [007](../plans/changes/007-editor-documents-views-modes.md)):

- **Ids.** `DocumentId`, `ViewId`: numbers from per-kind counters,
  never reused, so a stale request or worker result cannot hit a new
  document.
- **Documents.** `Document`: rope, `History`, optional path, a
  `version` raised by every change to the text (apply, undo, redo; not
  by selection-only or identity changes), and the whole-file flag
  ([core.md](core.md#limits)) set once on open. Text changes only
  through `Editor`. A document with no view stays open. Since change
  [021](../plans/changes/021-open-and-save.md) also its `encoding()`
  (`Utf8` / `Utf8Bom`), `read_only()` (`None`, `Some(InvalidUtf8)`,
  `Some(Binary)`) and the saved revision.
- **Files** (change 021). `Editor::open_file(path, FileText { text,
  encoding, read_only })` shows the file in the focused view, cursor
  at 0, and closes the document shown there before if it is unmodified
  and no other view shows it. `mark_saved(document, revision)` records
  the revision on disk; `mark_unsaved` records none (file deleted).
  `reload(document, version, &ChangeSet, &FileText)` applies the
  change as one sealed revision (undo takes it back), maps every
  view's selection and settles it into the mode, takes encoding,
  read-only state and line ending from the file and reads unmodified;
  for a stale version it changes nothing and returns false. It is the
  one path that changes a read-only document. Reading and saving are
  the binary's ([files.md](files.md#reading-files)).
- **Modified.** `is_modified()`: the saved revision is not the current
  one. Undo back to the saved text reads unmodified, another undo
  branch modified; a save records the revision its request was taken
  at, so edits made while it ran stay modified.
- **Read-only.** `apply`, `undo`, `redo` and `insert_text` refuse a
  read-only document with `EditorError::ReadOnly` (`the file is
  read-only: invalid UTF-8` / `binary`), in `Editor` so no command can
  skip it; `open_below` and `write` check first. Motions and mode
  changes work.
- **Message.** `Editor::set_message` / `message()`: one status line
  text, cleared by the next key. The binary sets it for file outcomes
  and for errors returned by `key` and `insert_text`.
- **Views.** `View`: its document, its selection, `top` (first
  visible line) and `height` (visible lines, 0 until the UI sets it
  with `Editor::set_view_height`), since change 015. Two views of one
  document scroll independently, and page down or "keep the cursor
  visible" run without a window.
- **Scrolling.** After `apply`, `undo`, `redo`, `set_selection`,
  `run` (focused view) and a height change, the view concerned scrolls
  as little as needed to keep its primary cursor's line visible with a
  scroll-off of 3 lines, `min(3, (height − 1) / 2)` in short views,
  and no scroll-off below the last line (the view never scrolls past
  it). Other views on an edited document keep their top line, clamped
  to the last line. Height 0 only clamps the top line.
- **Line ending.** `Document::line_ending()` is `Crlf` when the first
  line break on open or reload is `\r\n`, else `Lf` (also without a
  break). `insert_newline` and `open_below` insert it (change 021);
  the rope keeps the file's breaks as they are.
- **Always one view.** `Editor::new` opens an empty scratch document in
  a focused view; closing the last view (or the document of every
  view) is an error. Closing the focused view focuses the newest
  remaining one.
- **Edits.** `Editor::apply / undo / redo` take the view the edit comes
  from: that view gets the transaction's selection (or its own mapped),
  every other view on the document maps its selection through the
  change. `set_selection` records nothing in the history.
- **Mode.** `Mode { Normal, Insert }`, one per editor, following focus
  (select mode in S17).
- **Seal rules.** The focused document's history is sealed on a mode
  change, when focus moves to another view (or the focused view
  closes), and after every command whose mode after it is not insert,
  also when it fails. Only insert-mode typing merges into one undo step.
- **Commands.** `Command { name, doc, run }` with `run` a plain
  function; `Registry` keyed by name, iterated in name order, duplicate
  names refused. `Editor::run(name, Invocation { count, register, now })`
  is the one entry point for keymaps, palette and `:` commands; the
  caller passes the time of the input event.
- **Requests.** `Request::{Open, Save, Quit}` queued with
  `Context::request`, taken by the binary with `Editor::take_requests`
  after every input. `Save` carries a rope clone and the document
  version and history revision it was taken at.

## Cursor model

`cursor` module of `glyph-editor` (change
[008](../plans/changes/008-phase-1-commands.md)), pure functions over
`RopeSlice`. Lines are rope lines: the empty line after a final break
is a line (as in LSP and Tree-sitter), reachable with `j`.

- **Normal mode: block.** A cursor covers one grapheme of line content
  (a cluster such as `e` + U+0301, a ZWJ emoji or a flag is one block).
  On a line without content it covers the line break (`\r\n` is one
  block). On the empty last line (empty text, or text ending in a break)
  it is the *end cursor*, the empty range at the text end, the only
  empty range normal mode has. Extending motions (S17) make longer
  ranges.
- **Insert mode: gap.** An empty range on a grapheme boundary between
  the line start and the content end; text goes in there.
- **Cursor position of any range**: a gap's head; for a longer range
  the grapheme on the head side. Commands read every range this way,
  so a range mapped from another view or restored by undo still works.
- **`Esc`.** A gap becomes the block on the grapheme after it; only at
  the content end of a line with content the block goes on the grapheme
  before (the cursor leaves the line break). `i` then `Esc` changes
  nothing, as in Helix.
- **Settling.** After an edit or undo the cursors are put back into the
  model of the mode: blocks are re-made at their cursor position, and a
  gap the edit left inside a grapheme (typed `e` before a combining
  mark, a deletion joining `\r` and `\n`) moves to the boundary after
  it for inserts, before it for deletes.

## Built-in commands

`commands::builtin()`, registered by `Editor::with_builtin_commands()`
(`Editor::new()` keeps an empty registry for tests). Every command acts
on every range of the selection, in one transaction for edits. Default
key bindings are in the [keymap](#keymap) section.

| Command | Does | Count |
|---|---|---|
| `move_char_left`, `move_char_right` | Move by graphemes within the line content, stop at its ends | steps |
| `move_line_down`, `move_line_up` | Keep the grapheme column, clamp to the line's last cursor place, stop at the first / last line | lines |
| `goto_line_start`, `goto_line_end` | First grapheme; last content grapheme (normal) or content end (insert) | |
| `insert_mode`, `append_mode` | Gap at the block start / end; append on a line break or end cursor stays before it | |
| `open_below` | The line ending at the content end of each cursor's line, gap after it, insert mode; merges with the typing after it into one undo step | |
| `normal_mode` | `Esc` as above | |
| `delete_selection` | Delete each range, block at its start; on an empty line this joins lines | |
| `delete_char_backward`, `delete_char_forward` | Delete the grapheme before / after each cursor | |
| `insert_newline` | The document's line ending at each cursor | |
| `undo`, `redo` | Steps through the history, stopping at the root / a leaf, then settle the restored cursors | steps |
| `write` | Seal the history and queue `Request::Save` of the focused document; fails without a path (`the document has no file to save to`) or when read-only | |

**Typing.** `Editor::insert_text(text, now)` inserts typed text at
every cursor of the focused view in insert mode and leaves gaps after
it; it is not a command and does not seal, so typing stays one undo
step until a pause or a command. Outside insert mode, or for empty
text, it changes nothing and returns false. Key dispatch sends unbound
text here ([keymap](#keymap)); so does an input method's commit.

## Keymap

`glyph_editor::Keymap` (change
[010](../plans/changes/010-config-and-keymap.md)): per mode a
`BTreeMap<KeySequence, &'static str>`, the name taken from the
registry entry. `Keymap::resolve(defaults, user, &Registry)` merges a
user `keymap.toml` over the built-in one and checks every mode and
command name, reporting unknown ones with file and line
([config.md](config.md#keymaptoml)). `Keymap::lookup(mode, &[Key])`
gives `Command(name)`, `Prefix` (the keys start a longer binding,
found as the next key in the map) or `None` (also for no keys and for
keys past any binding). Since change
[016](../plans/changes/016-keyboard-input.md) the resolve also rejects
a normal-mode binding whose first key is an unmodified digit
(`keymap.toml:3: 5 is the count prefix in normal mode`); digits later
in a sequence stay bindable.

**Key dispatch** (`glyph_editor::input`, change 016). The `Editor`
holds the `Keymap` (`set_keymap`) and the pending input, a count and
keys (`Editor::pending`, shown by the status bar).
`Editor::key(&KeyPress { key, fallback, text }, now)`:

- Normal mode, no keys pending: an unmodified digit starts or extends
  the count; `0` only extends it. The count saturates at `MAX_COUNT`
  (100 000), since commands loop `count` times on the UI thread.
- Otherwise the key joins the pending keys and is looked up: `Command`
  runs it with the count and clears the pending input, `Prefix` waits
  for the next key.
- Unbound, in insert mode, as the first key, without `C-` or `A-`: its
  printable text goes to `insert_text`.
- Otherwise the `fallback` (the key at the same place on a US layout,
  for non-Latin layouts, [config.md](config.md#key-notation)) replaces
  the key and is looked up the same way; if that is unbound too, the
  key and the pending input are dropped, so `g esc` cancels without
  running `esc`.
- A mode change, a focus change or `set_keymap` clears the pending
  input.

There is no pending-sequence timeout: the keymap forbids a binding
that is a prefix of another, so a timeout would disambiguate nothing
(Helix has none either). Pending keys wait, shown in the status bar,
until the next key completes or cancels them.

Built-in bindings (`crates/glyph-config/src/default_keymap.toml`); a
test checks they resolve against `Editor::with_builtin_commands()` and
that every built-in command has one:

| Mode | Keys | Command |
|---|---|---|
| normal | `h` `j` `k` `l`, `left` `down` `up` `right` | `move_char_left`, `move_line_down`, `move_line_up`, `move_char_right` |
| normal | `home`, `g h` / `end`, `g l` | `goto_line_start` / `goto_line_end` |
| normal | `i` `a` `o` | `insert_mode`, `append_mode`, `open_below` |
| normal | `d` | `delete_selection` |
| normal | `u` / `U` | `undo` / `redo` |
| normal, insert | `C-s` | `write` |
| normal, insert | `esc` | `normal_mode` |
| insert | `backspace` / `del` | `delete_char_backward` / `delete_char_forward` |
| insert | `ret` | `insert_newline` |
| insert | `left` `down` `up` `right` | `move_char_left`, `move_line_down`, `move_line_up`, `move_char_right` |
| insert | `home` / `end` | `goto_line_start` / `goto_line_end` |

Line start and end follow Helix (`g h`, `g l`, `home`, `end`), not Vim
`0` / `$`: `0` would collide with the count prefix. Redo is `U`, leaving
`C-r` for registers (S15). An insert-mode arrow between typed text
splits the undo step, as any command does.

## Discoverability

A space-prefixed menu and a command palette list commands from the
registry with their current bindings, so the keymap can be found from
inside the editor.
