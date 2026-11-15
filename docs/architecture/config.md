# Configuration (`glyph-config`)

Static TOML, no scripting. Source: custom-drawn research,
"Configuration and Extensibility Decision"; the terminal blueprint
agrees.

| File | Holds |
|---|---|
| `config.toml` | Editor and UI settings: theme, font, size, tab width, line numbers, per-color overrides (`[colors]`) |
| `keymap.toml` | Bindings per mode (keymap layers later), to command names |
| `languages.toml` | File types, grammar, language server and its settings, formatter |
| `themes/<name>.toml` | Colors and styles by highlight and UI key |

- Location: `$XDG_CONFIG_HOME/glyph/` (fallback and rules in
  [files.md](files.md#paths)); built-in defaults ship in the binary and
  user files override them. A missing file is no error.
- Parsed with `serde` + `toml` 1.1 (TOML 1.1, so inline tables may span
  lines). `glyph-config` parses `&str` and takes the path only as a
  label; the binary reads the files ([files.md](files.md#config-files)).
- A bad file is rejected whole: the last good value stays (at start the
  built-in default) and every problem is logged at `warn` as
  `<path>:<line>: <fact>`, then `<path> not applied, keeping the
  previous keymap` (or `settings`). Since change
  [022](../plans/changes/022-minibuffer-and-commands.md) the
  minibuffer shows the first at start, with ` (N more in the log)`
  when there are more; reload while running is S34, which calls the
  same functions with the last good value.
- Read at start since [change 010](../plans/changes/010-config-and-keymap.md):
  `config.toml` and `keymap.toml`; `languages.toml` and the theme file
  since change [032](../plans/changes/032-tree-sitter-highlighting.md).
  A bad `languages.toml` or theme file is rejected whole the same way
  (`keeping the previous languages` / `theme`).

## `config.toml`

Kebab-case keys; only keys something reads exist, so any other key is an
error.

| Key | Values | Default |
|---|---|---|
| `log-level` | `off`, `error`, `warn`, `info`, `debug`, `trace` (lower case) | `info` |
| `font-family` | a font family name; one no loaded font has falls back to a monospace font with a `warn` | `JetBrains Mono` (bundled) |
| `font-size` | number of logical pixels, 6 to 72 (integer or float) | `11.5` |
| `ligatures` | `true`, `false`; `false` turns off contextual alternates and ligatures (`calt`, `liga`, `dlig`) | `true` |
| `primary-selection` | `true`, `false`; `true` makes a selection longer than one grapheme the primary selection other apps paste with a middle click ([editing-model.md](editing-model.md#registers)); `"*y` works either way | `true` |
| `auto-pairs` | `true`, `false`; `true` makes typing an opening bracket or quote in insert mode also insert its closer, with the rules in [editing-model.md](editing-model.md#auto-pairs) (change [040](../plans/changes/040-auto-pairs.md)); `false` turns every pair rule off, whatever the language says | `true` |
| `mouse` | `true`, `false`; `false` makes pointer buttons and the wheel do nothing, for touchpads that click by accident ([editing-model.md](editing-model.md#mouse), change [049](../plans/changes/049-mouse.md)); the pointer shape still follows | `true` |
| `scroll-lines` | integer 1 to 100; lines one wheel notch scrolls (touchpads scroll by their travel, one line per line height) (change 049) | `3` |
| `auto-completion` | `true`, `false`; `true` makes typing in insert mode ask the language server for completions by itself: at once after a trigger character of the server, after `completion-delay` without a key once `completion-trigger-len` word chars are before the cursor ([editing-model.md](editing-model.md#popups), change [050](../plans/changes/050-lsp-popups.md)); `C-x` asks either way | `true` |
| `completion-trigger-len` | integer 1 to 10; word chars before the cursor that start completion (change 050) | `2` |
| `completion-delay` | integer 0 to 2000; milliseconds without a key before completion asks (change 050) | `250` |
| `restore-session` | `true`, `false`; `true` makes a start without a file bring back the project's last layout, views, jump lists and marks, and keeps them at quit ([files.md](files.md#sessions), change [045](../plans/changes/045-sessions.md)); `false` neither restores nor writes the workspace. Prompt history, registers and palette commands are kept either way | `true` |
| `auto-format` | `true`, `false`; `true` makes saving format the document first, with its language's `formatter` or its language server ([editing-model.md](editing-model.md#formatting), change [051](../plans/changes/051-lsp-navigation.md)); a language's own `auto-format` in `languages.toml` wins | `false` |
| `line-numbers` | `absolute`, `relative`, `off`; the [gutter](ui.md#gutter)'s numbers: each line's own, or the distance to the primary cursor's line outside insert mode, or none (the sign cell stays) (change [046](../plans/changes/046-gutter-scrollbar-tab-bar.md)) | `absolute` |
| `tab-bar` | `multiple`, `always`, `never`; when the [tab bar](ui.md#tab-bar) is shown: with two or more tabs, always, or never (change 046) | `multiple` |
| `picker-preview` | `true`, `false`; whether pickers show the selected row's [preview](editing-model.md#pickers) beside the list when the box has 80 cells for it; `A-p` toggles it for the run (change [081](../plans/changes/081-picker-foundation.md)) | `true` |
| `picker-hints` | `true`, `false`; whether pickers list their keys in a row at the bottom of the box ([ui.md](ui.md#picker)) (change 081) | `true` |
| `icons` | `true`, `false`; `true` draws the UI's marks as Nerd Font icons from the bundled icon face: diagnostic signs, the modified and read-only marks, completion kinds, recent projects ([ui.md](ui.md#icons), change [075](../plans/changes/075-nerd-font-icons.md)); `false` keeps the text marks (`●`, `[+]`, `[RO]`, two-letter kinds) | `true` |
| `theme` | name of a [theme](#themes) without `.toml` (change [032](../plans/changes/032-tree-sitter-highlighting.md)) | `catppuccin-mocha` |
| `[colors]` | table of the color keys in [Colors](#colors); each is optional, over the theme's `[ui]` | the theme's |
| `[panels]` | table of the [panel keys](#panels); each is optional (change [080](../plans/changes/080-panels.md)) | as listed there |
| `[experimental]` | table of [experiment](#experimental-features) name to `true` / `false` (change [043](../plans/changes/043-experimental-features.md)) | every one off |

The font keys are read since change 014; line height follows the size
(`round(font-size × 1.2)`), and tab width stays a constant until an
editing step uses it.

`UserConfig::parse(source, path)` derives `serde::Deserialize` with
`deny_unknown_fields` and reports the first error (serde stops there).
`toml::de::Error` keeps its key path private, so the key is found by
locating the error's byte span in a `toml::de::DeTable` of the same
source, and put before the message unless the message already names it:
`config.toml:2: log-level: invalid type: integer `3`, expected a
string`. A range check is a `try_from` on the value's type
(`FontSize`), so it reports the same way: `config.toml:3: font-size:
must be between 6 and 72, got 200`; a word outside its list names the
list (`config.toml:1: line-numbers: "hybrid" is not a line number
style, use absolute, relative or off`). A key in a table gets its dotted
path (`colors.cursor: …`). The span of a `[table]` header ends at the
header, so tables are searched by their keys first. When serde's
message already names the key, only the table path goes before it:
`colors: unknown field `caret`, expected one of …`.
`UserConfig::apply(&Config)` lays the set values over the defaults
(`Config::defaults()` with the theme's colors). The same lookup also
searches arrays of tables, so a `[[language]]` error reads
`language.grammar: …`.

### Panels

Change [080](../plans/changes/080-panels.md); the docks and panels of
[editing-model.md](editing-model.md#panels).

| Key | Values | Default |
|---|---|---|
| `left-size` | integer 12 to 200; the left dock's width in columns | `32` |
| `right-size` | integer 12 to 200; the right dock's width in columns | `40` |
| `bottom-size` | integer 3 to 100; the bottom dock's height in rows | `12` |
| `problems` | `left`, `right`, `bottom`; the dock the Problems panel is in | `bottom` |
| `locations` | `left`, `right`, `bottom`; the dock the Locations panel is in | `bottom` |
| `preview-panel-selection` | `true`, `false`; whether moving the selection in a panel shows its place in the last view | `true` |

Errors read as other keys' (`config.toml:2: panels.left-size: must be
between 12 and 200, got 11`, `panels.problems: "top" is not a dock,
use left, right or bottom`). A size from the session wins at start; a
size changed in the config applies when the config is read.

### Experimental features

Since change [043](../plans/changes/043-experimental-features.md), a
feature still being tried lands off by default behind
`[experimental] <name> = true`; the rules for adding, changing,
promoting and removing one are in
[process.md](../process.md#experimental-features). The start
dashboard of change [053](../plans/changes/053-start-dashboard.md) was
promoted in change [054](../plans/changes/054-dashboard-core.md).
Current experiments:

| Experiment | Change | What it does |
|---|---|---|
| `explorer` | [073](../plans/changes/073-file-explorer.md), [074](../plans/changes/074-file-operations.md) | A file explorer over the panes: one directory at a time, filter, deep search, preview (`exp_explorer`, `exp_explorer_root`, the dashboard row `e` of [090](../plans/changes/090-dashboard-explorer-row.md), [editing-model.md](editing-model.md#explorer)); create, rename, copy, move and trash from it and with `:exp_explorer_move`, `:exp_explorer_copy`, `:exp_explorer_delete`, `:exp_explorer_new` |
| `git` | [067](../plans/changes/067-git-status-picker.md), [068](../plans/changes/068-git-commit.md), [069](../plans/changes/069-git-sync.md), [070](../plans/changes/070-git-branches.md), [071](../plans/changes/071-git-conflicts.md) | Git repository work: a status picker that stages and unstages files ([git.md](git.md#status-picker)), commit and amend ([git.md](git.md#commit)), push, pull and fetch ([git.md](git.md#push-pull-and-fetch)), switching and creating branches with the branch in the status line ([git.md](git.md#branches)), resolving merge conflicts and continuing or aborting a merge, rebase, cherry-pick or revert ([git.md](git.md#conflicts)): `exp_git_status`, `:exp_git_add`, `:exp_git_unstage`, `exp_git_commit`, `exp_git_commit_amend`, `exp_git_push`, `exp_git_pull`, `exp_git_fetch`, `exp_git_cancel`, `exp_git_switch`, `exp_git_branch_create`, `exp_git_conflict_next`, `exp_git_conflict_prev`, `exp_git_conflict_ours`, `exp_git_conflict_theirs`, `exp_git_conflict_base`, `exp_git_conflict_both`, `exp_git_conflict_both_reverse`, `exp_git_continue`, `exp_git_abort`. Kept when daily use shows the whole flow (status, stage, commit, push, pull, switch, resolve; changes 067–071) needs no terminal and never surprises (an unexpected merge, lost staging, lost unsaved text) |
| `git_diff` | [056](../plans/changes/056-git-backend.md) and the later diff steps of [055](../plans/changes/055-phase-5-git.md) | Git diff signs, hunks and inline changes against HEAD and the index; so far ([git.md](git.md)) the repository and the HEAD and index text of every opened file, read in the background and kept current, and one message when `git` is missing; the diff signs in the gutter and on the scrollbar (061), the hunk commands (062), the inline changes (065, `exp_git_diff_toggle`) and staging and unstaging hunks (066, the first write to the index) |
| `git_log` | [059](../plans/changes/059-git-log-view.md) | A read-only git log with a drawn commit graph, a branch and tag picker and commit details ([editing-model.md](editing-model.md#git-log), [ui.md](ui.md#git-log)): `exp_git_log`, `exp_git_log_refresh`, `exp_git_log_branches`, `exp_git_log_filter`, `exp_git_log_details`, `exp_git_log_copy_hash`, `exp_git_log_order`. Kept when daily use shows the graph reads right on this repository and the Linux kernel, scrolling and loading stay smooth, and the picker and popup cover what PhpStorm's log was used for |
| `symbols` | [079](../plans/changes/079-symbol-picker.md), [110](../plans/changes/110-outline-centered-picker.md) | A symbol outline of the focused file with a preview of each symbol's code, and a workspace symbol search ([editing-model.md](editing-model.md#pickers), [ui.md](ui.md#picker)): `exp_symbols`, `exp_symbols_workspace`. Kept if the maintainer uses the outline daily for a few weeks and the preview and the fold keys feel right on real Rust files |

- `EXPERIMENTS: &[Experiment]` in `glyph-config` lists the known
  experiments: `name` (lower-case letters, digits, `_`) and `about`,
  the one line on what it turns on that its plan gives and the
  experiments table repeats. `Config::experimental` is an
  `Experiments`: the known list and the enabled names among it.
  `Experiments::is_on(name)` with a name not in the list fails a
  `debug_assert`, so a typo in code fails the tests. Tests build
  their own lists with `Experiments::none(known)` and `set`.
- `[experimental]` is the one exception to `deny_unknown_fields`: it
  is read as a map of name to `Spanned<bool>`, and a name not in the
  list is a warning with its line, not an error
  (`config.toml:7: no experimental feature named foo, ignored`); the
  rest of the file applies, so a removed or renamed experiment never
  rejects a config. `UserConfig::parse` returns the warnings beside
  the values; the binary logs them with the other config problems
  (the first one is also the startup message). A non-boolean value is
  an error as usual (`experimental.foo: invalid type: integer `1`,
  expected a boolean`).
- Experimental commands are named `exp_<name>` or
  `exp_<name>_<action>` (`Experiments::of_command` takes the longest
  matching name); the default keymap binds none. In `keymap.toml` a
  binding to an unregistered `exp_` command is a warning
  (`keymap.toml:3: no command named exp_gone, ignored`) and is left
  out before the merge, so the default binding of its keys stays; any
  other unknown command still rejects the keymap. Hiding and running
  them: [editing-model.md](editing-model.md#experimental-commands).
- Since change [088](../plans/changes/088-experiments-listed-in-config.md)
  Glyph lists every experiment in `config.toml` itself, so the file
  alone shows what can be switched. `glyph_config::sync(source,
  known)` (pure, `toml_edit`, so comments, order and formatting stay)
  returns the new text with the added and removed names, or nothing
  when nothing changes:
  - no file: `[experimental]` and, per experiment, `# <about>` above
    `<name> = false`;
  - a file without the table: the table appended after a blank line,
    the rest byte for byte;
  - missing names: added at the table's end in `EXPERIMENTS` order, in
    the table's form (`[experimental]` lines with their comment,
    `experimental.<name> = false` dotted lines with their comment, or
    `, <name> = false` in an inline table, which has no comment);
    existing lines never move or change;
  - an unknown name set to `false` (a removed or renamed experiment)
    is dropped with the comment lines above it; one set to `true` stays
    and keeps its warning, since the user chose it.

  `main` runs it once logging is set, through
  `config_files::sync_experiments`, only when `config.toml` was absent
  or parsed without errors (a rejected file is never touched); it
  creates the config dir when needed, writes with `file::save_over`
  (temp file and rename) and logs at `info`
  (`…/config.toml: created with the experimental features list`,
  `added experimental features a, b`, `removed experimental feature
  c`). A write failure is a `warn` and start goes on. The `about`
  comment is written once and never rewritten, so edits to it stay.
- An experiment is switched at start; reloading the config (S34) will
  cover the table with the rest. There is no Cargo feature per
  experiment: one binary, and `make ci` builds one feature set.

### Colors

Since change [020](../plans/changes/020-catppuccin-colors.md). Values
are `"#rrggbb"` or `"#rrggbbaa"` (sRGB, straight alpha, hex digits in
either case; alpha `ff` when left out). Anything else is an error:
`config.toml:4: colors.cursor: "#12345" is not a color, use #rrggbb or
#rrggbbaa`. Unset keys keep the default, unknown keys are errors.

| Key | Draws | Default (Mocha) |
|---|---|---|
| `background` | editor background | base `#1e1e2e` |
| `foreground` | text | text `#cdd6f4` |
| `current-line` | line under the primary cursor | surface0 `#313244` |
| `selection` | selected text | overlay2 at 25 % `#9399b240` |
| `search-hit` | every match of the last search, under the selections (change [031](../plans/changes/031-search-and-replace.md)) | yellow at 20 % `#f9e2af33` |
| `cursor` | primary cursor (block and bar) | surface2 `#585b70` |
| `secondary-cursor` | other cursors | surface1 `#45475a` |
| `status-background` | status bar | mantle `#181825` |
| `status-foreground` | status bar text | subtext1 `#bac2de` |
| `status-inactive-foreground` | status line text of a view without focus (change [039](../plans/changes/039-splits.md)) | overlay1 `#7f849c` |
| `separator` | the 1 px line between side-by-side views (change 039) | surface0 `#313244` |
| `error` | error diagnostics: underline, gutter sign (change [034](../plans/changes/034-lsp-foundation.md)) | red `#f38ba8` |
| `warning` | warning diagnostics | yellow `#f9e2af` |
| `info` | information diagnostics, and unknown severities | sky `#89dceb` |
| `hint` | hint diagnostics | teal `#94e2d5` |
| `picker-background` | the picker's box (change [037](../plans/changes/037-fuzzy-picker.md)) | mantle `#181825` |
| `picker-match` | chars of a picker row the query matched | blue `#89b4fa` |
| `line-number` | gutter line numbers (change [046](../plans/changes/046-gutter-scrollbar-tab-bar.md)) | surface1 `#45475a` |
| `line-number-current` | the focused view's primary cursor line number; the bar under the focused tab | lavender `#b4befe` |
| `mark` | mark letters in the gutter's sign cell | mauve `#cba6f7` |
| `scrollbar` | scrollbar thumb of a view without focus | overlay0 at 40 % `#6c708666` |
| `scrollbar-focused` | scrollbar thumb of the focused view | overlay2 at 60 % `#9399b299` |
| `scrollbar-hit` | search hit ticks on the scrollbar (diagnostic ticks take their severity's color) | yellow `#f9e2af` |
| `popup-background` | the box of the hover popup, the completion menu and its documentation, signature help (change [050](../plans/changes/050-lsp-popups.md)) | mantle `#181825` |
| `popup-border` | the 1 px line around a popup's box | surface1 `#45475a` |
| `markup-heading` | headings in hover text and documentation | blue `#89b4fa` |
| `markup-code` | code in hover text and documentation (highlighted fences take the syntax colors) | peach `#fab387` |
| `markup-link` | links in hover text and documentation | sapphire `#74c7ec` |
| `signature-active` | the active parameter in signature help | yellow `#f9e2af` |
| `explorer-dir` | directory names and `▸` in the file explorer (change [073](../plans/changes/073-file-explorer.md)) | lavender `#b4befe` |
| `explorer-error` | a file explorer row whose typed name cannot be used (change [074](../plans/changes/074-file-operations.md)) | red `#f38ba8` |
| `panel-background` | the rows of a panel in a dock, and the active tab of its header (change [080](../plans/changes/080-panels.md)) | mantle `#181825` |
| `git-lane-1` … `git-lane-8` | the git log graph's branch colors by color index, `git-lane-1` for `HEAD`'s branch (change [059](../plans/changes/059-git-log-view.md)) | blue `#89b4fa`, peach `#fab387`, green `#a6e3a1`, mauve `#cba6f7`, yellow `#f9e2af`, teal `#94e2d5`, red `#f38ba8`, pink `#f5c2e7` |
| `git-head` | the badge of the branch `HEAD` points to in the git log | green `#a6e3a1` |
| `git-branch` | a local branch's badge in the git log | blue `#89b4fa` |
| `git-remote` | a remote branch's badge in the git log | mauve `#cba6f7` |
| `git-tag` | a tag's badge in the git log | yellow `#f9e2af` |
| `diff-added` | added lines in the gutter's diff column and on the scrollbar (change [061](../plans/changes/061-diff-signs.md)) | green `#a6e3a1` |
| `diff-changed` | changed lines in the diff column and on the scrollbar | blue `#89b4fa` |
| `diff-deleted` | deleted lines' boundary in the diff column and on the scrollbar | red `#f38ba8` |
| `diff-added-background` | the lines of added and changed hunks with the inline changes shown (change [065](../plans/changes/065-inline-changes.md)) | green `#a6e3a11f` (12 %) |
| `diff-added-word` | changed words on those lines | green `#a6e3a14d` (30 %) |
| `diff-deleted-background` | the old rows above a change with the inline changes shown | red `#f38ba826` (15 %) |
| `diff-deleted-word` | changed words on the old rows | red `#f38ba859` (35 %) |
| `conflict` | merge conflict bars in the diff column, scrollbar ticks, side badges and the operation in the status line (change [071](../plans/changes/071-git-conflicts.md)) | peach `#fab387` |
| `conflict-ours-background` | a conflict's `ours` lines | blue `#89b4fa1f` (12 %) |
| `conflict-theirs-background` | a conflict's `theirs` lines | mauve `#cba6f71f` (12 %) |
| `conflict-base-background` | a conflict's base lines (diff3) | overlay 2 `#9399b21a` (10 %) |

The cursor colors are dark surfaces, not an accent, because the block
is drawn under the character in `foreground`. `glyph_config::Color`
holds the four bytes so `glyph-config` stays free of `glyph-render`;
the binary converts them. Since change
[032](../plans/changes/032-tree-sitter-highlighting.md) the theme sets
the colors and `[colors]` is the per-color override layer over it, so
configs written before keep their meaning.

### Themes

`themes/<name>.toml` in the config dir, `<name>` from the `theme` key.
A user file wins over the built-in theme of the same name; the only
built-in theme is `catppuccin-mocha`
(`crates/glyph-config/themes/catppuccin-mocha.toml`, colors from the
Catppuccin style guide, MIT).

```toml
[ui]                      # the keys of [colors]; a missing one takes Mocha's
background = "#1e1e2e"

[syntax]                  # highlight name to color
keyword = "#cba6f7"
"function.macro" = "#f5e0dc"
```

- `[syntax]` keys are highlight names, the capture names of the
  grammars' highlight queries ([syntax.md](syntax.md#highlighting)).
  A name without a color takes the color of its longest dotted prefix
  (`function.method` → `function`), else the text color. Dotted names
  are quoted: unquoted, TOML reads `function.method = …` as a table
  and the file is rejected (`syntax.function: invalid type: map,
  expected a string`).
- Unknown keys outside `[syntax]` and bad colors are errors with file
  and line, as in `config.toml`.
- A `theme` naming no user file and no built-in theme logs `no theme
  named <name>, using catppuccin-mocha` and uses it; a name that is
  not a plain file name (`../x`) likewise.
- Styles (bold, italic) are not read yet: they need bold and italic
  faces of the bundled font and split shaping runs (deferred in change
  032).

## `languages.toml`

Since change [032](../plans/changes/032-tree-sitter-highlighting.md).
Which grammar highlights a file:

```toml
[[language]]
name = "jsonc"
grammar = "json"            # a compiled-in grammar: json, rust, toml
file-types = ["jsonc"]      # extensions without the dot; "d.ts" works
file-names = [".babelrc"]   # whole file names
roots = ["package.json"]    # file names marking a project root
auto-pairs = { "(" = ")", "[" = "]", "{" = "}", '"' = '"' }   # or false
formatter = { command = "prettier", args = ["--stdin-filepath", "%{path}"] }
auto-format = true          # format on save; left out: config.toml's auto-format

[language.language-server]  # the server of the [[language]] above
command = "vscode-json-language-server"   # in PATH, or a path
args = ["--stdio"]                         # default empty
[language.language-server.initialization-options]   # any table, sent as JSON
provideFormatter = false
```

- Built in (`crates/glyph-config/src/default_languages.toml`): `json`
  (`.json`), `rust` (`.rs`, root `Cargo.toml`, server
  `rust-analyzer`), `toml` (`.toml`, `Cargo.lock`). A user entry with a
  built-in `name` replaces it in place, whole: a `rust` entry without
  `[language.language-server]` turns the server off; a new name comes
  after the built-in ones.
- A file's language is the last entry naming its file name, else the
  last one with a matching extension (case-sensitive; a dot file such
  as `.rs` has no extension).
- `name` and `grammar` are required; `file-types`, `file-names` and
  `roots` default to empty. Every unknown grammar, repeated `name` and
  empty server `command` is reported with its line (`py: no built-in
  grammar "python", use one of json, rust, toml`), a syntax error or
  unknown key alone.
- `glyph-config` takes the list of grammar names from the caller and
  knows no grammar; the binary passes `glyph_syntax::GRAMMARS`.
- Since change [034](../plans/changes/034-lsp-foundation.md):
  `roots` and `[language.language-server]` (`command` required, `args`,
  `initialization-options`). The options table is read straight into a
  `serde_json::Value` (`serde_json` is the LSP crate's JSON, so no TOML
  to JSON converter); a TOML date or time in it has no JSON form and is
  an error at the table's line (`a date or time cannot be sent to a
  language server`). How servers run: [lsp.md](lsp.md).
- Since change [040](../plans/changes/040-auto-pairs.md):
  `auto-pairs = false` turns pairing off for the language, a table of
  opening to closing character (`auto-pairs = { "(" = ")", "<" = ">" }`)
  replaces the default pairs (`()`, `[]`, `{}`, `""`, `''` and two
  backticks) with its own. Left out, the language uses the default
  pairs. Each key and value is one character (`a: the opening
  character "/*" of a pair is not one character`, with its line); `true` and an empty table are errors
  (`true is the default, use false or a table of pairs …`, `a:
  auto-pairs is empty, use false to turn it off`); TOML itself rejects
  an opener given twice. The built-in `rust` entry has the default
  pairs without `'`, so lifetimes (`&'a`) do not get a closer.
  `Language::auto_pairs` is `None` (default pairs), `Some(empty)` (off)
  or the pairs in file order; the toml crate reads tables sorted, so
  the entries are put back in order by their spans.
- Since change [051](../plans/changes/051-lsp-navigation.md):
  `formatter = { command, args }` formats the language's documents
  instead of its language server: the text on stdin, the formatted
  text on stdout ([editing-model.md](editing-model.md#formatting)).
  `command` is required and not blank (`a: the formatter command is
  empty`); `%{path}` in an argument becomes the document's absolute
  path, any other `%{…}` is an error at the table's line (`a: unknown
  placeholder %{file} in a formatter argument, use %{path}`). A value
  that is not a table reads `language.formatter: invalid type: …,
  expected a table such as { command = "rustfmt", args = [] }`.
  `auto-format = true` / `false` formats before every save of the
  language's documents, or never; left out, the global `auto-format`
  of `config.toml` applies (`Language::auto_format` is `Option<bool>`,
  the editor resolves it). Both are read at start; the built-in
  languages set neither.

## `keymap.toml`

One table per mode, one binding per line, the key a key sequence and the
value a command name:

```toml
[normal]
"g h" = "goto_line_start"
U = "redo"
u = ""
```

- Modes: `normal`, `select`, `insert`, and `panel` for the keys of a
  focused panel (change [080](../plans/changes/080-panels.md)): bound
  only to global commands, and keys it leaves unbound reach the
  normal-mode bindings of global commands
  ([editing-model.md](editing-model.md#keymap)). `[select]` (change 027) holds
  only what differs from normal mode: select mode uses the normal-mode
  bindings with the `[select]` entries over them, and `""` there
  unbinds an inherited key in select mode alone
  ([editing-model.md](editing-model.md#keymap)). Per-language and
  minor-mode layers come with the first feature that needs one.
- `keymap::parse(source, path) -> Result<KeymapFile, Vec<ConfigError>>`
  walks `toml::de::DeTable`, whose keys and values carry byte spans,
  so every binding and mode table keeps file and line (`Location`). A
  TOML syntax error is reported alone; otherwise every bad mode table,
  value, key sequence, duplicate and prefix conflict in one pass, in
  line order.
- Within one mode a sequence may appear once, however it is spelled
  (`"C-A-x"` and `"A-C-x"` are the same), and no bound sequence may be a
  prefix of another (`g` and `g h`): a key cannot both run a command
  and wait for more. The later line is the error.
- `""` unbinds: it removes the default binding of exactly that sequence
  and takes part in the duplicate check only.
- `KeymapFile::merge(&user)` lays a user file over the defaults per
  mode: a user binding replaces the default with its sequence and
  removes the defaults that are its prefix or extend it (binding `g`
  drops `g h` and `g l`); a mode only the user file has is added.
- The default keymap is `crates/glyph-config/src/default_keymap.toml`,
  built in with `include_str!` and parsed by the same code
  (`keymap::defaults()`); a test proves it parses. Its `space ?`
  opens the command palette (change
  [038](../plans/changes/038-command-palette.md)), which shows each
  command's bindings of the resolved keymap in the canonical spelling
  below. Its `C-w` rows (change [039](../plans/changes/039-splits.md))
  split, close and move between views, each with a `C-w C-<key>` twin
  so the Ctrl key can stay down; since change 080 `C-w >` / `C-w +`
  grow and `C-w <` / `C-w -` shrink the focused or last focused dock,
  `space [`, `space ]` and `space -` toggle the left, right and bottom
  docks, `space d` and `space l` show Problems and Locations, `] q` /
  `[ q` step through the locations, and `[panel]` binds `j`/`down`,
  `k`/`up`, `g g`/`home`, `G`/`end`, `C-d`/`pagedown`,
  `C-u`/`pageup`, `l`/`right` (expand), `h`/`left` (collapse), `ret`
  (open), `/` (filter), `tab`/`S-tab` (next and previous panel), `q`
  (hide the dock) and `esc` (back to the view).
- `glyph-config` does not know the registry or `Mode`. `glyph-editor`'s
  `Keymap::resolve(defaults, user, &Registry)` merges, maps mode names
  to `Mode` and checks every command name; unknown ones are reported
  with their file and line (`keymap.toml:12: no command named
  move_wrod`) and the keymap is rejected
  ([editing-model.md](editing-model.md#keymap)), except bindings to
  unregistered `exp_` commands, which `resolve_with_warnings` returns
  as warnings ([experimental features](#experimental-features)).

### Key notation

`glyph_config::key`: `Key { code: KeyCode, mods: Modifiers }`,
`KeySequence` (keys separated by single spaces).

- Characters by the character they type: `a`, `A`, `$`, `é`, `-`.
  Bindings name logical keys. The binary (`crates/glyph/src/keys.rs`,
  change [016](../plans/changes/016-keyboard-input.md)) maps a `winit`
  key event to the character of its logical key with Shift folded in.
  For a non-ASCII character it adds a fallback, the US-QWERTY character
  of the physical key (with Shift), tried when the character finds no
  binding and does not type text, so a Russian layout reaches `j` with
  `о` and `C-x` with `C-ч` and needs no physical-key notation. Latin
  layouts (Dvorak, French) never reach it. `winit` does not expose the
  xkb keymap, so the fallback is a fixed table, not the layout's first
  group.
- Named keys, lower case: `esc`, `ret`, `tab`, `backspace`, `del`,
  `ins`, `space`, `left`, `right`, `up`, `down`, `home`, `end`,
  `pageup`, `pagedown`, `f1` … `f24`. `space` is named because a bare
  space separates keys.
- Modifiers `C-` (Ctrl), `A-` (Alt), `S-` (Shift) in any order before
  the key, each once. `S-` goes only with named keys (`S-tab`); `S-a`
  is an error saying to write `A`, so one key has one spelling. There is
  no Super, Hyper or Meta: key events with Super held are ignored,
  since Locus binds Super globally. Dead keys type nothing until xkb
  composes them; keys with no name here are ignored.
- Printing is canonical (modifiers as `C-A-S-`), and parsing what was
  printed gives the same sequence (property test). Errors, the status
  bar and the palette show this spelling.

## Extensibility

None at runtime: no Lisp, Lua, WASM or plugins. "Extensible feel"
comes from the command registry, layered keymaps, the palette, and
piping selections through shell commands. A future scripting system
needs its own decision.
