# Configuration (`querion-config`)

Static TOML, no scripting. Source: custom-drawn research,
"Configuration and Extensibility Decision"; the terminal blueprint
agrees.

| File | Holds |
|---|---|
| `config.toml` | Editor and UI settings: theme, font, size, tab width, line numbers, per-color overrides (`[colors]`) |
| `keymap.toml` | Bindings per mode (keymap layers later), to command names |
| `languages.toml` | File types, grammar, language server and its settings, formatter |
| `databases.toml` | Database connections ([below](#databasestoml)) |
| `themes/<name>.toml` | Colors and styles by highlight and UI key |

- Location: `$XDG_CONFIG_HOME/querion/` (fallback and rules in
  [files.md](files.md#paths)); built-in defaults ship in the binary and
  user files override them. A missing file is no error.
- Parsed with `serde` + `toml` 1.1 (TOML 1.1, so inline tables may span
  lines). `querion-config` parses `&str` and takes the path only as a
  label; the binary reads the files ([files.md](files.md#config-files)).
- A bad file is rejected whole: the last good value stays (at start the
  built-in default) and every problem is logged at `warn` as
  `<path>:<line>: <fact>`, then `<path> not applied, keeping the
  previous keymap` (or `settings`). Since change
  [022](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/022-minibuffer-and-commands.md) the
  minibuffer shows the first at start, with ` (N more in the log)`
  when there are more. A [reload](#reload) uses the same rules with
  the value in use as the last good one.
- Read at start since [change 010](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/010-config-and-keymap.md):
  `config.toml` and `keymap.toml`; `languages.toml` and the theme file
  since change [032](../plans/glyph/032-tree-sitter-highlighting.md).
  A bad `languages.toml` or theme file is rejected whole the same way
  (`keeping the previous languages` / `theme`), and `databases.toml`
  since change [182](../plans/glyph/182-database-postgres.md)
  (`keeping the previous connections`).

## `config.toml`

Kebab-case keys; only keys something reads exist, so any other key is an
error.

| Key | Values | Default |
|---|---|---|
| `log-level` | `off`, `error`, `warn`, `info`, `debug`, `trace` (lower case) | `info` |
| `font-family` | a font family name; one no loaded font has falls back to a monospace font with a `warn` | `JetBrains Mono` (bundled) |
| `font-size` | number of logical pixels, 6 to 72 (integer or float) | `11.5` |
| `line-height` | number 1.0 to 2.0 (integer or float); the height of a text line as a factor of `font-size`, rounded to whole logical pixels; every row of the UI follows it, glyphs stay centred in the line and the cursor and highlights fill it (change [118](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/118-line-height.md)) | `1.2` |
| `ligatures` | `true`, `false`; `false` turns off contextual alternates and ligatures (`calt`, `liga`, `dlig`) | `true` |
| `primary-selection` | `true`, `false`; `true` makes a selection longer than one grapheme the primary selection other apps paste with a middle click ([editing-model.md](editing-model.md#registers)); `"*y` works either way | `true` |
| `auto-pairs` | `true`, `false`; `true` makes typing an opening bracket or quote in insert mode also insert its closer, with the rules in [editing-model.md](editing-model.md#auto-pairs) (change [040](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/040-auto-pairs.md)); `false` turns every pair rule off, whatever the language says | `true` |
| `mouse` | `true`, `false`; `false` makes pointer buttons and the wheel do nothing, for touchpads that click by accident ([editing-model.md](editing-model.md#mouse), change [049](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/049-mouse.md)); the pointer shape still follows | `true` |
| `soft-wrap` | `true`, `false`; `true` draws a line wider than its view on several rows instead of scrolling sideways, `j` / `k` moving by rows (change [125](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/125-soft-wrap.md)); `toggle_soft_wrap` (`space t w`) flips it until the next reload | `false` |
| `code-blocks` | `true`, `false`; `true` tints each multi-line block of a document view by its nesting depth and rules the left edge of the cursor's block in the focused view (change [132](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/132-code-blocks.md)); `toggle_code_blocks` (`space t b`) flips it until the next reload | `true` |
| `color-preview` | `true`, `false`; `true` shows a swatch before each color written in a file, found in the forms of its language's `color-formats` and given by its language server ([editing-model.md](editing-model.md#editor-state), change [139](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/139-color-preview.md)); `false` shows none, server colors included; `toggle_color_preview` (`space t c`) flips it for the rest of the run, a reload leaving the toggle | `true` |
| `scroll-lines` | integer 1 to 100; lines one wheel notch scrolls (touchpads scroll by their travel, one line per line height) (change 049); a sideways notch or Shift with a vertical one scrolls twice as many cells (change 124) | `3` |
| `jump-labels` | string of at least two characters, each printable (no space or control character), a grapheme on its own and listed once; the characters a [label jump](editing-model.md#label-jump) labels with, in order of preference, so another keyboard layout can put its home row first (change [126](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/126-label-jump.md)). A bad value names the character (`jump-labels: `a` is listed twice`) | `"sfnjklhodweimbuyvrgtaqpcxz"` |
| `search-labels` | `true`, `false`; `true` labels the visible matches of `/` and `?` while the pattern is typed, typing a label accepting the search at that match ([editing-model.md](editing-model.md#search), change [130](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/130-search-labels.md)); `false` keeps typing in the prompt as pattern text only. Applied on reload | `false` |
| `auto-completion` | `true`, `false`; `true` makes typing in insert mode ask the language server for completions by itself: at once after a trigger character of the server, after `completion-delay` without a key once `completion-trigger-len` word chars are before the cursor ([editing-model.md](editing-model.md#popups), change [050](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/050-lsp-popups.md)); `C-x` asks either way | `true` |
| `completion-trigger-len` | integer 1 to 10; word chars before the cursor that start completion (change 050) | `2` |
| `completion-delay` | integer 0 to 2000; milliseconds without a key before completion asks (change 050) | `250` |
| `word-completion` | `true`, `false`; `true` makes the completion menu also offer words from the open documents after the language server's items, and alone in a file without a server, by the same triggers ([editing-model.md](editing-model.md#popups), change [133](../plans/glyph/133-buffer-words.md)); `false` indexes nothing and leaves the menu the server's | `true` |
| `path-completion` | `true`, `false`; `true` makes the completion menu offer a directory's entries after a path starting with `/`, `./`, `../` or `~/`, relative paths taken from the document's directory, before the language server's items and in place of words ([editing-model.md](editing-model.md#popups), change [135](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/135-path-completion.md)); `false` reads no directory | `true` |
| `syntax-completion` | `true`, `false`; `true` makes completion menu rows show items as the code they read as, colored by the document's grammar and the syntax table (rust-analyzer's `push(…)` reads `push(&mut self, T)` with the name in the function color), for gopls, lua-language-server and Intelephense too, and labels colored by their kind for other servers ([ui.md](ui.md#popup), change [141](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/141-syntax-completion.md)); `false` shows plain labels with their detail dimmed | `true` |
| `restore-session` | `true`, `false`; `true` makes a start without a file bring back the project's last layout, views, jump lists and marks, and keeps them at quit ([files.md](files.md#sessions), change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md)); `false` neither restores nor writes the workspace. Prompt history, registers and palette commands are kept either way | `true` |
| `dashboard-on-last-close` | `true`, `false`; `true` makes closing the last open document (`:bc`, a tab's middle click, the buffer picker, a commit closing its message) show the [dashboard](editing-model.md#dashboard) over the new scratch in that window (change [116](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/116-dashboard-on-last-close.md)); `false` leaves the bare scratch | `true` |
| `auto-format` | `true`, `false`; `true` makes saving format the document first, with its language's `formatter` or its language server ([editing-model.md](editing-model.md#formatting), change [051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md)); a language's own `auto-format` in `languages.toml` wins | `false` |
| `line-numbers` | `absolute`, `relative`, `off`; the [gutter](ui.md#gutter)'s numbers: each line's own, or the distance to the primary cursor's line outside insert mode, or none (the sign cell stays) (change [046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md)) | `absolute` |
| `tab-bar` | `multiple`, `always`, `never`; when the [tab bar](ui.md#tab-bar) is shown: with two or more tabs, always, or never (change 046) | `multiple` |
| `breadcrumbs` | `full`, `file`, `symbols`, `off`; what the [breadcrumbs](ui.md#breadcrumbs) row over each pane shows: the directories, the file and the symbols around the cursor; the file and the symbols; the symbols alone; no row, the text taking it back and no symbols asked for (change [140](../plans/glyph/140-breadcrumbs.md)) | `full` |
| `picker-preview` | `true`, `false`; whether pickers show the selected row's [preview](editing-model.md#pickers) beside the list when the box has 80 cells for it; `A-p` toggles it for the run (change [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md)) | `true` |
| `picker-hints` | `true`, `false`; whether pickers list their keys in a row at the bottom of the box ([ui.md](ui.md#picker)) (change 081) | `true` |
| `icons` | `true`, `false`; `true` draws the UI's marks as Nerd Font icons from the bundled icon face: diagnostic signs, the modified and read-only marks, completion kinds, recent projects ([ui.md](ui.md#icons), change [075](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/075-nerd-font-icons.md)), file type icons in the explorer and the file pickers (change [160](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/160-file-type-icons.md)); `false` keeps the text marks (`●`, `[+]`, `[RO]`, two-letter kinds) | `true` |
| `theme` | name of a [theme](#themes) without `.toml` (change [032](../plans/glyph/032-tree-sitter-highlighting.md)) | `dark` (change [148](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/148-dark-theme.md)) |
| `[colors]` | table of the color keys in [Colors](#colors); each is optional, over the theme's `[ui]` | the theme's |
| `[panels]` | table of the [panel keys](#panels); each is optional (change [080](../plans/glyph/080-panels.md)) | as listed there |
| `[diagnostics]` | table of the [inline diagnostics keys](#diagnostics); each is optional (change [136](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/136-inline-diagnostics.md)) | as listed there |
| `[experimental]` | table of [experiment](#experimental-features) name to `true` / `false` (change [043](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/043-experimental-features.md)) | every one off |

The font keys are read since change 014; line height follows the size
(`round(font-size × line-height)`, `line-height` since change 118), and
tab width stays a constant until an editing step uses it.

`UserConfig::parse(source, path)` derives `serde::Deserialize` with
`deny_unknown_fields` and reports the first error (serde stops there).
`toml::de::Error` keeps its key path private, so the key is found by
locating the error's byte span in a `toml::de::DeTable` of the same
source, and put before the message unless the message already names it:
`config.toml:2: log-level: invalid type: integer `3`, expected a
string`. A range check is a `try_from` on the value's type
(`FontSize`, `LineHeight`), so it reports the same way: `config.toml:3: font-size:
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

Change [080](../plans/glyph/080-panels.md); the docks and panels of
[editing-model.md](editing-model.md#panels).

| Key | Values | Default |
|---|---|---|
| `left-size` | integer 12 to 200; the left dock's width in columns | `32` |
| `right-size` | integer 12 to 200; the right dock's width in columns | `40` |
| `bottom-size` | integer 3 to 100; the bottom dock's height in rows | `12` |
| `problems` | `left`, `right`, `bottom`; the dock the Problems panel is in | `bottom` |
| `locations` | `left`, `right`, `bottom`; the dock the Locations panel is in | `bottom` |
| `database` | `left`, `right`, `bottom`; the dock the Database panel is in (change [187](../plans/glyph/187-schema-tree.md)) | `left` |
| `preview-panel-selection` | `true`, `false`; whether moving the selection in a panel shows its place in the last view | `true` |

Errors read as other keys' (`config.toml:2: panels.left-size: must be
between 12 and 200, got 11`, `panels.problems: "top" is not a dock,
use left, right or bottom`). A size from the session wins at start; a
size changed in the config applies when the config is read.

### Diagnostics

Change [136](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/136-inline-diagnostics.md); the
diagnostics shown inside the text ([editing-model.md](editing-model.md#editor-state),
[ui.md](ui.md#component-trait)). Each key is the lowest severity the placement
shows: `error`, `warning`, `info`, `hint`, or `off` for none.

| Key | Values | Default |
|---|---|---|
| `cursor-line` | rows under the primary cursor's line, pointing at each diagnostic's column | `warning` |
| `other-lines` | the same rows under every other line | `off` |
| `end-of-line` | the most severe message after a line's text, on lines without rows | `warning` |

Another word names the list (`config.toml:2: diagnostics.cursor-line:
"warn" is not a severity, use error, warning, info, hint or off`).
`toggle_inline_diagnostics` (`space t d`) hides or shows both
placements for the rest of the run; a reload does not reset it.

### Experimental features

Since change [043](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/043-experimental-features.md), a
feature still being tried lands off by default behind
`[experimental] <name> = true`; the rules for adding, changing,
promoting and removing one are in
[process.md](../process.md#experimental-features). The start
dashboard of change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md) was
promoted in change [054](../plans/glyph/054-dashboard-core.md); the
explorer (`explorer`), git (`git`, `git_diff`, `git_log`) and symbol
pickers (`symbols`) in change
[112](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/112-git-explorer-symbols-core.md); the hex view
(`hex`) and ssh projects (`ssh`) in change
[197](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/197-hex-ssh-core.md). Current experiments:

| Experiment | What it turns on | What decides keeping it | Change |
|---|---|---|---|
| `laravel` | Laravel projects: routes, views, config, env, translations and Inertia pages from Laravel's language server, a routes picker. | A month of daily use on the maintainer's Laravel projects: completion and go to definition of route names, config keys and Inertia pages work in the Docker projects, Intelephense's answers are not crowded out, and no stuck or crashing server | [203](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/203-laravel-experiment.md) |
| `snippets` | Snippets from language servers: placeholders to fill, tab and shift-tab to move between them. | Daily use with rust-analyzer and one more server: argument placeholders save more typing than `tab` taken by the session costs; no stuck sessions or lost text | [134](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/134-snippet-tabstops.md) |

- `EXPERIMENTS: &[Experiment]` in `querion-config` lists the known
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
- Since change [088](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/088-experiments-listed-in-config.md)
  Querion lists every experiment in `config.toml` itself, so the file
  alone shows what can be switched. `querion_config::sync(source,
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
- An experiment is switched at start and on a [reload](#reload); the
  list is synced only at start, since a write while the user edits
  `config.toml` would reload their buffer under them. There is no Cargo feature per
  experiment: one binary, and `make ci` builds one feature set.

### Colors

Since change [020](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/020-catppuccin-colors.md). Values
are `"#rrggbb"` or `"#rrggbbaa"` (sRGB, straight alpha, hex digits in
either case; alpha `ff` when left out). Anything else is an error:
`config.toml:4: colors.cursor: "#12345" is not a color, use #rrggbb or
#rrggbbaa`. Unset keys keep the default, unknown keys are errors.

| Key | Draws | Default (Dark) |
|---|---|---|
| `background` | editor background | `#1e1f22` |
| `foreground` | text | `#bcbec4` |
| `current-line` | line under the primary cursor | `#26282e` |
| `selection` | selected text | `#214283` |
| `search-hit` | every match of the last search, under the selections (change [031](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/031-search-and-replace.md)) | `#114957` |
| `cursor` | primary cursor (block and bar) | `#5a5d63` |
| `secondary-cursor` | other cursors | `#43454a` |
| `status-background` | status bar | `#2b2d30` |
| `status-foreground` | status bar text | `#9da0a8` |
| `status-inactive-foreground` | status line text of a view without focus (change [039](../plans/glyph/039-splits.md)) | `#6f737a` |
| `separator` | the 1 px line between side-by-side views (change 039) | `#393b40` |
| `border` | the 1 px line around every framed box: the picker, the docks and the popups (change [159](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/159-panel-frame.md), before it `picker-border` and `popup-border`) | `#43454a` |
| `error` | error diagnostics: underline, gutter sign (change [034](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/034-lsp-foundation.md)) | `#f75464` |
| `warning` | warning diagnostics | `#f2c55c` |
| `info` | information diagnostics, and unknown severities | `#56a8f5` |
| `hint` | hint diagnostics | `#868a91` |
| `picker-background` | the picker's box (change [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md)) | `#2b2d30` |
| `picker-group` | the band of a git status group's header row (change [201](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/201-git-status-groups.md)) | `#33353a` |
| `picker-match` | chars of a picker row the query matched | `#548af7` |
| `tree-guide` | the lines of the git status and outline pickers' tree rows (change [202](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/202-drawn-tree-guides.md)) | `#6f737a` |
| `gutter-background` | the [gutter](ui.md#gutter) of every view, the git log's graph included (change [145](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/145-gutter-style.md)) | `#1e1f22` |
| `line-number` | gutter line numbers (change [046](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/046-gutter-scrollbar-tab-bar.md)) | `#4b5059` |
| `line-number-current` | the focused view's primary cursor line number; the bar under the focused tab | `#a1a3ab` |
| `mark` | mark letters in the gutter's sign cell | `#b189f5` |
| `scrollbar` | scrollbar thumb of a view without focus | `#ffffff26` (15 %) |
| `scrollbar-focused` | scrollbar thumb of the focused view | `#ffffff4d` (30 %) |
| `scrollbar-hit` | search hit ticks on the scrollbar (diagnostic ticks take their severity's color) | `#72d6d6` |
| `popup-background` | the box of the hover popup, the completion menu and its documentation, signature help (change [050](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/050-lsp-popups.md)) | `#2b2d30` |
| `markup-heading` | headings in hover text and documentation | `#cf8e6d` |
| `markup-code` | code in hover text and documentation (highlighted fences take the syntax colors) | `#d5b778` |
| `markup-link` | links in hover text and documentation | `#548af7` |
| `signature-active` | the active parameter in signature help | `#83acfc` |
| `explorer-dir` | directory names, `▸` and with icons the folder icon in the file explorer (change [073](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/073-file-explorer.md)) | `#dfe1e5` |
| `explorer-error` | a file explorer row whose typed name cannot be used (change [074](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/074-file-operations.md)) | `#f75464` |
| `panel-background` | the rows of a panel in a dock, and the active tab of its header (change [080](../plans/glyph/080-panels.md)) | `#2b2d30` |
| `git-lane-1` … `git-lane-8` | the git log graph's branch colors by color index, `git-lane-1` for `HEAD`'s branch (change [059](../plans/glyph/059-git-log-view.md)) | `#548af7`, `#cf8e6d`, `#73bd79`, `#c77dbb`, `#f2c55c`, `#2aacb8`, `#f75464`, `#fa7db1` |
| `git-head` | the badge of the branch `HEAD` points to in the git log | `#73bd79` |
| `git-branch` | a local branch's badge in the git log | `#548af7` |
| `git-remote` | a remote branch's badge in the git log | `#c77dbb` |
| `git-tag` | a tag's badge in the git log | `#f2c55c` |
| `diff-added` | added lines in the gutter's diff column and on the scrollbar (change [061](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/061-diff-signs.md)) | `#549159` |
| `diff-changed` | changed lines in the diff column and on the scrollbar | `#375fad` |
| `diff-deleted` | deleted lines' boundary in the diff column and on the scrollbar | `#f75464` |
| `diff-added-background` | the lines of added and changed hunks with the inline changes shown (change [065](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/065-inline-changes.md)) | `#5491592e` (18 %) |
| `diff-added-word` | changed words on those lines | `#54915966` (40 %) |
| `diff-deleted-background` | the old rows above a change with the inline changes shown | `#f754641f` (12 %) |
| `diff-deleted-word` | changed words on the old rows | `#f754644d` (30 %) |
| `conflict` | merge conflict bars in the diff column, scrollbar ticks, side badges and the operation in the status line (change [071](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/071-git-conflicts.md)) | `#de6a66` |
| `conflict-ours-background` | a conflict's `ours` lines | `#548af71f` (12 %) |
| `conflict-theirs-background` | a conflict's `theirs` lines | `#c77dbb1f` (12 %) |
| `conflict-base-background` | a conflict's base lines (diff3) | `#868a911a` (10 %) |
| `code-block-1` … `code-block-4` | the tint of a code block by depth (change [132](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/132-code-blocks.md)), going back and forth past the fourth, 1 2 3 4 3 2 1 2 …, so neighbouring depths always differ by one step (change [156](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/156-code-block-tint-bounce.md)); a ramp of cool grays, lighter per depth, so nesting reads as elevation without competing with syntax colors; (change [154](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/154-gray-code-blocks.md)); even steps of ΔE 6 to 8 between neighbouring depths, text keeping 4.5 : 1 through depth 3 and 3.7 : 1 on the rare depth 4 (change [155](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/155-code-block-gray-steps.md)) | `#a8adb80a` (4 %), `#a8adb817` (9 %), `#a8adb826` (15 %), `#a8adb838` (22 %) |
| `code-block-scope` | the dashed 2 px rule beside the cursor's block in the focused view | `#868a91` |
| `jump-label` | a [label jump](editing-model.md#label-jump)'s label text (change [126](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/126-label-jump.md)) | `#1e1f22` |
| `jump-label-background` | the cell under a label | `#cf8e6d` |
| `jump-label-preview` | a label shown before the second character, with no cell under it | `#868a91` |
| `jump-target` | the background of each pair a label jump marks | `#cf8e6d33` (20 %) |
| `snippet-tabstop` | the line under each tabstop of the snippet being filled in (experiment `snippets`, change [134](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/134-snippet-tabstops.md)) | `#56a8f5` (the `info` hue) |
| `inlay-foreground` | text shown inside lines that is not part of the file, such as inlay hints (change [138](../plans/glyph/138-inline-virtual-text.md)) | `#7a7e85` (the `comment` color) |
| `inlay-background` | the box under that text | `#2142834d` (`selection` at 30 %) |
| `file-icon` | any other file's icon (`cod-file`) in the explorer and the file pickers ([ui.md](ui.md#icons), change [160](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/160-file-type-icons.md)) | `#9da0a8` |
| `file-icon-rust` | Rust: `.rs`, `Cargo.toml`, `Cargo.lock` | `#dea584` |
| `file-icon-config` | config: `.toml`, `.ini`, `.conf`, `.cfg`, `.env`, `.editorconfig`, `.yaml`, `.yml` | `#8c9bb0` |
| `file-icon-json` | JSON | `#cbcb41` |
| `file-icon-markdown` | Markdown and `README*` | `#519aba` |
| `file-icon-shell` | shell scripts | `#89e051` |
| `file-icon-python` | Python | `#ffbc03` |
| `file-icon-javascript` | JavaScript | `#cbcb41` |
| `file-icon-typescript` | TypeScript, `.jsx`, `.tsx` | `#519aba` |
| `file-icon-vue` | Vue | `#8dc149` |
| `file-icon-html` | HTML | `#e44d26` |
| `file-icon-css` | CSS, Sass | `#42a5f5` |
| `file-icon-c` | C and C++ | `#599eff` |
| `file-icon-go` | Go, `go.mod`, `go.sum` | `#00add8` |
| `file-icon-lua` | Lua | `#51a0cf` |
| `file-icon-php` | PHP | `#a074c4` |
| `file-icon-git` | `.git*` files | `#f14c28` |
| `file-icon-docker` | Dockerfiles and compose files | `#458ee6` |
| `file-icon-make` | Makefiles, `.mk` | `#6d8086` |
| `file-icon-image` | images and SVG | `#a074c4` |
| `file-icon-archive` | archives | `#eca517` |
| `file-icon-lock` | lock files other than `Cargo.lock` | `#bbbbbb` |
| `file-icon-license` | `LICENSE*`, `COPYING*` | `#d0bf41` |

The cursor colors are dark surfaces, not an accent, because the block
is drawn under the character in `foreground`. The defaults are the
built-in `dark` theme's ([Themes](#themes)). `querion_config::Color`
holds the four bytes so `querion-config` stays free of `querion-render`;
the binary converts them. Since change
[032](../plans/glyph/032-tree-sitter-highlighting.md) the theme sets
the colors and `[colors]` is the per-color override layer over it, so
configs written before keep their meaning.

### Themes

`themes/<name>.toml` in the config dir, `<name>` from the `theme` key.
A user file wins over the built-in theme of the same name; the only
built-in theme is `dark` (`crates/querion-config/themes/dark.toml`,
change [148](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/148-dark-theme.md)), converted by hand
from the JetBrains New UI Dark editor scheme on `#1e1f22`. Querion keys
the scheme has no attribute for take colors from its own palette:
flat greys for surfaces, its accents for marks, low-alpha tints of
those accents for backgrounds. Captures the scheme draws in the text
color (types, modules, operators, punctuation, parameters) have no
`[syntax]` key. Before 0.9.0 the built-in theme was
`catppuccin-mocha`; a copy of it in `themes/` brings it back.

```toml
[ui]                      # the keys of [colors]; a missing one takes dark's
background = "#1e1f22"

[syntax]                  # highlight name to color or style
keyword = "#cf8e6d"
"function.macro" = "#56a8f5"
"function.call" = "#bcbec4"
constant = { color = "#c77dbb", italic = true }
"markup.strong" = { bold = true }
```

- `[syntax]` keys are highlight names, the capture names of the
  grammars' highlight queries ([syntax.md](syntax.md#highlighting)).
  A value is a color string, or since change
  [149](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/149-theme-font-styles.md) an inline table
  with optional `color`, `bold` and `italic` (booleans, default
  `false`); a table without `color` draws in the text color. A name
  without an entry takes the entry of its longest dotted prefix
  (`function.method` → `function`), whole, else the text color: under
  an italic `constant`, `"constant.builtin" = "#cf8e6d"` is upright.
  Dotted names are quoted: unquoted, TOML reads `function.method = …`
  as a table and the file is rejected (`syntax.function: unknown field
  `method`, expected one of `color`, `bold`, `italic``).
- Built-in `dark` sets `constant` and `comment.documentation` italic,
  as the scheme's constants and doc comments. Since change
  [150](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/150-call-highlights.md) it draws
  `function.call` and `function.method.call` in the text color, as the
  scheme draws calls, and declarations in `function`'s blue. Since
  change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md) Markdown's `markup.*`
  names: `markup.heading` bold orange (every level), `markup.strong`
  bold and `markup.italic` italic in the text color, `markup.quote`
  italic grey, `markup.raw` green, `markup.link` blue with
  `markup.link.url` grey, `markup.list` cyan, `markup.strikethrough`
  grey (no strikethrough style: change 149's deferral).
- Unknown keys outside `[syntax]`, unknown keys in a style table,
  non-boolean styles and bad colors are errors with file and line, as
  in `config.toml`.
- A `theme` naming no user file and no built-in theme logs `no theme
  named <name>, using dark` and uses it; a name that is
  not a plain file name (`../x`) likewise.
- Bold and italic draw in the family's bold and italic faces
  ([render.md](render.md#fonts)). UI keys stay plain colors.
- `:theme <name>` (change
  [117](../plans/glyph/117-config-reload.md)) uses another theme
  for the run, under the `[colors]` of `config.toml`, without writing
  the file; `:theme` alone shows `theme <name>` for the one in use, and
  `tab` completes the built-in names and the `themes/*.toml` stems. An
  unknown name (`no theme named <name>`) or a bad file changes nothing.
  The next config reload uses the theme `config.toml` names again.

## Reload

Since change [117](../plans/glyph/117-config-reload.md) the files
apply while Querion runs:

- Triggers: saving `config.toml`, `keymap.toml`, `languages.toml`,
  `databases.toml` or a `themes/*.toml` (an inotify watch on the config dir and its `themes`
  dir, one reload per 200 ms burst of writes, saves by rename
  included), and `:config-reload`. A config file that is a symlink
  into another dir is not followed: its edits need `:config-reload`.
  When the watch cannot start, `cannot watch the config dir, use
  :config-reload: …` is logged once.
- One reload reads all five files on a worker, the theme by the new
  `config.toml`'s name; the keymap is resolved on the UI thread. One
  read runs at a time; reads asked meanwhile wait as one, and the
  waiting one reads over what the running one applied.
- A bad file keeps the value in use, with the problems as at start.
- Only what changed is applied: editor settings, panel docks (a size
  only when its value changed, so a resized dock stays), drawing
  options and theme in every window, the font (every window lays out
  again), `log-level` (`QUERION_LOG` still wins), `mouse`,
  `scroll-lines`, the keymap (pending keys dropped) and the languages
  (each document takes its language again; language servers whose
  settings changed restart, ones whose language lost its server stop,
  [lsp.md](lsp.md)), and the connections (sessions open keep theirs).
  `restore-session` decides from then on whether the
  workspace is written; restoring stays a start-only act.
- Message: the first problem with ` (N more in the log)`; else
  `reloaded <files>` naming the files whose result changed
  (`reloaded config.toml, theme <name>, keymap.toml`), with `;
  restarting <command>` per restarted server; else `config unchanged`
  for `:config-reload` and nothing for a watch.

## `languages.toml`

Since change [032](../plans/glyph/032-tree-sitter-highlighting.md).
Which grammar highlights a file:

```toml
[[language]]
name = "jsonc"
grammar = "json"            # a compiled-in grammar (list below)
file-types = ["jsonc"]      # extensions without the dot; "d.ts" works
file-names = [".babelrc"]   # whole file names
roots = ["package.json"]    # file names marking a project root
auto-pairs = { "(" = ")", "[" = "]", "{" = "}", '"' = '"' }   # or false
formatter = { command = "prettier", args = ["--stdin-filepath", "%{path}"] }
auto-format = true          # format on save; left out: config.toml's auto-format
color-formats = ["hex", "functions"]   # forms that get a color swatch

[language.language-server]  # the server of the [[language]] above
command = "vscode-json-language-server"   # in PATH, or a path
args = ["--stdio"]                         # default empty
[language.language-server.initialization-options]   # any table, sent as JSON
provideFormatter = false
```

- Grammars: `css`, `go`, `html`, `javascript` (parses JSX too),
  `json`, `lua`, `markdown`, `php` (HTML around `<?php` as plain
  text), `python`, `rust`, `scss`, `sql`, `toml`, `tsx`, `typescript`,
  `vue` ([syntax.md](syntax.md#grammars)). `markdown_inline`, which only
  Markdown injects, is refused as a language's grammar.
- Built in (`crates/querion-config/src/default_languages.toml`), names
  being the LSP `languageId`s Querion sends; the servers are installed by
  the user, Querion ships none:

  | Language | Grammar | File types | Roots | Server |
  |---|---|---|---|---|
  | `css` | `css` | `css` | | `vscode-css-language-server --stdio` |
  | `go` | `go` | `go` | `go.work`, `go.mod` | `gopls` |
  | `html` | `html` | `html`, `htm` | | `vscode-html-language-server --stdio` |
  | `javascript` | `javascript` | `js`, `mjs`, `cjs` | `package.json`, `jsconfig.json` | `typescript-language-server --stdio` |
  | `javascriptreact` | `javascript` | `jsx` | as `javascript` | as `javascript` |
  | `json` | `json` | `json` | | |
  | `lua` | `lua` | `lua` | `.luarc.json`, `.luarc.jsonc`, `.stylua.toml`, `stylua.toml` | `lua-language-server` |
  | `markdown` | `markdown` | `md`, `markdown` | `.marksman.toml` | `marksman server` |
  | `php` | `php` | `php`, `phtml` | `composer.json` | `intelephense --stdio` |
  | `python` | `python` | `py`, `pyi` | `pyproject.toml`, `setup.py`, `setup.cfg`, `pyrightconfig.json`, `requirements.txt` | `pyright-langserver --stdio` |
  | `rust` | `rust` | `rs` | `Cargo.toml` | `rust-analyzer` |
  | `scss` | `scss` | `scss` | | as `css` |
  | `sql` | `sql` | `sql`, `psql`, `mysql`, `pgsql`, `ddl`, `dml` | | |
  | `toml` | `toml` | `toml`, `Cargo.lock` | | |
  | `typescript` | `typescript` | `ts`, `mts`, `cts` | `package.json`, `tsconfig.json` | as `javascript` |
  | `typescriptreact` | `tsx` | `tsx` | as `typescript` | as `javascript` |
  | `vue` | `vue` | `vue` | `package.json`, `vue.config.js`, `vite.config.js`, `vite.config.ts` | Vue before 2.7: `vls --stdio`; else `vue-language-server --stdio` and `typescript-language-server --stdio` |

  The four JavaScript and TypeScript languages of one root share one
  `typescript-language-server` ([lsp.md](lsp.md#servers-in-the-binary)).
  Since change [122](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/122-vue.md) it is started with the
  `@vue/typescript-plugin` plugin (`initialization-options.plugins`,
  location `/usr/lib/node_modules/@vue/language-server`, npm's global
  prefix on Arch), so `.vue` files share it too. A project whose
  installed `vue` is older than 2.7 gets Vetur's `vls` (npm `vls`), with
  the settings it needs at start, in the root of its own `roots` (a
  nested Vue app keeps its `@/` paths); its template service is on
  (hover, go to definition in `<template>`) and its template expression
  check off, since Vetur cannot type Vuex's helpers and reports each
  computed or method of a component using them as missing (change
  [171](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/171-vetur-template-features.md)); go to
  definition on a component tag, its `components:` name, its import or
  its path, which Vetur answers with its virtual file or the import
  line, reaches the component's file through Querion's own lookup
  (change [174](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/174-vue-component-definition.md),
  [lsp.md](lsp.md#features)); Volar 3 (`@vue/language-server`) gives
  `any` and false errors for Vue 2.6 templates. Others get Volar, whose
  TypeScript work the TypeScript server does
  ([lsp.md](lsp.md#several-servers-per-document)): `npm i -g
  @vue/language-server` (it brings the plugin) or `npm i -g vls`.
  Markdown (change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md)) pairs
  brackets, `"` and `` ` `` but not `'`, an apostrophe in prose; its
  server is marksman (links, references, heading completion and rename,
  broken-link diagnostics), Arch `extra` `marksman`; without it the
  highlights, outline and objects still work from the grammar.
  Arch packages: `gopls`, `pyright`, `lua-language-server`,
  `typescript-language-server` with `typescript`,
  `vscode-html-languageserver`, `vscode-css-languageserver` (change
  [121](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/121-injections.md); both get
  `provideFormatter = true` in their `initialization-options`, which
  they need to format, the HTML one also `embeddedLanguages` for CSS
  and JavaScript inside HTML); Intelephense from npm
  (`npm i -g intelephense`), its licence key in its own `licence.txt`
  (`~/intelephense/licence.txt`), never in Querion's files. Pyright does
  not format; a Ruff formatter is one entry away:

  ```toml
  [[language]]
  name = "python"
  grammar = "python"
  file-types = ["py", "pyi"]
  roots = ["pyproject.toml", "setup.py", "setup.cfg", "pyrightconfig.json", "requirements.txt"]
  auto-pairs = { "(" = ")", "[" = "]", "{" = "}", '"' = '"', "'" = "'" }
  formatter = { command = "ruff", args = ["format", "--stdin-filename", "%{path}", "-"] }

  [language.language-server]
  command = "pyright-langserver"
  args = ["--stdio"]
  ```

  A user entry with a built-in `name` replaces it in place, whole: a
  `rust` entry without `[language.language-server]` turns the server
  off (so the example repeats the built-in keys); a new name comes
  after the built-in ones. A user `vue` entry with another plugin
  location repeats the three servers and the JavaScript and TypeScript
  entries, so all four keep sharing one process.
- A file's language is the last entry naming its file name, else the
  last one with a matching extension (case-sensitive; a dot file such
  as `.rs` has no extension).
- `name` and `grammar` are required; `file-types`, `file-names` and
  `roots` default to empty. Every unknown grammar, repeated `name` and
  empty server `command` is reported with its line (`py: no built-in
  grammar "cobol", use one of css, go, html, javascript, json, lua,
  markdown, php, python, rust, scss, sql, toml, tsx, typescript, vue`), a
  syntax error
  or unknown key alone.
- `querion-config` takes the list of grammar names from the caller and
  knows no grammar; the binary passes the names of
  `querion_syntax::GRAMMARS` but the injected-only ones.
- Since change [034](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/034-lsp-foundation.md):
  `roots` and `[language.language-server]` (`command` required, `args`,
  `initialization-options`). The options table is read straight into a
  `serde_json::Value` (`serde_json` is the LSP crate's JSON, so no TOML
  to JSON converter); a TOML date or time in it has no JSON form and is
  an error at the table's line (`a date or time cannot be sent to a
  language server`). How servers run: [lsp.md](lsp.md).
- Since change [122](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/122-vue.md) a language may list
  several servers as `[[language.language-server]]`, in priority order;
  the single table stays valid and is a list of one. Each entry takes
  three more keys:

  ```toml
  [[language.language-server]]
  command = "vls"
  args = ["--stdio"]
  when-package = { vue = "<2.7" }      # only where vue < 2.7 is installed

  [[language.language-server]]
  command = "vue-language-server"
  args = ["--stdio"]
  unless-package = { vue = "<2.7" }    # not where vue < 2.7 is installed

  [[language.language-server]]
  command = "typescript-language-server"
  args = ["--stdio"]
  except-features = ["diagnostics"]    # or features = ["hover", …]
  ```

  `features` / `except-features` name what the entry is used for, or
  not, from `diagnostics`, `completion`, `hover`, `signature-help`,
  `goto-definition`, `goto-declaration`, `goto-type-definition`,
  `goto-implementation`, `references`, `rename`, `code-action`,
  `format`, `document-symbols`, `workspace-symbols`, `document-colors`;
  another word is an error with its line (`language.language-server.features:
  "lint" is not a feature, use one of …`), and an entry takes one of
  the two keys (`a: x takes features or except-features, not both`).
  `when-package` / `unless-package` map npm package names to version
  requirements (Cargo's syntax, read by `semver`; a bad one is `a:
  "two" is not a version requirement of vue: …` at its line). The
  version is the one installed for the file: the nearest
  `node_modules/<name>/package.json` from the file's directory up to
  the project root, else the lowest version the nearest `package.json`
  naming it as a dependency allows (`^2.6.12` is 2.6.12); a pre-release
  counts as its release. An entry with `when-package` runs only where
  every named package is found and matches; one with `unless-package`
  does not run where a named package is found and matches. The
  versions are read on a worker when the document gets its servers;
  Querion runs no command of the project to learn them. An entry naming
  the same command, args and options as an earlier one of the language
  is left out.
- Since change [172](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/172-server-roots.md) an entry
  takes `roots`, file names marking its own project root in place of
  the language's, found by the same rule (highest directory up to the
  nearest `.git` holding one); no marker found, or `roots = []`, gives
  the language's root. Not a list of strings is an error at its line
  (`language.language-server.roots: invalid type: …, expected a
  sequence`). The built-in `vls` has `roots = ["vetur.config.js",
  "vue.config.js", "jsconfig.json", "tsconfig.json"]`, since Vetur
  reads `jsconfig.json` / `tsconfig.json` only at its root.
- Since change [203](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/203-laravel-experiment.md)
  `roots-required = true` makes the markers a requirement: the entry
  runs only where one of its `roots`, or the language's when it names
  none, is found, and not at all elsewhere. Default `false`; not a
  boolean is an error at its line
  (`language.language-server.roots-required: invalid type: …, expected
  a boolean`). Meant for a tool server tied to a project kind, such as
  `laravel-lsp` with `roots = ["artisan"]`.
- Since change [040](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/040-auto-pairs.md):
  `auto-pairs = false` turns pairing off for the language, a table of
  opening to closing character (`auto-pairs = { "(" = ")", "<" = ">" }`)
  replaces the default pairs (`()`, `[]`, `{}`, `""`, `''` and two
  backticks) with its own. Left out, the language uses the default
  pairs. Each key and value is one character (`a: the opening
  character "/*" of a pair is not one character`, with its line); `true` and an empty table are errors
  (`true is the default, use false or a table of pairs …`, `a:
  auto-pairs is empty, use false to turn it off`); TOML itself rejects
  an opener given twice. The built-in `rust` entry has the default
  pairs without `'`, so lifetimes (`&'a`) do not get a closer; `python`
  and `lua` have them without the backticks, which neither language
  uses.
  `Language::auto_pairs` is `None` (default pairs), `Some(empty)` (off)
  or the pairs in file order; the toml crate reads tables sorted, so
  the entries are put back in order by their spans.
- Since change [051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md):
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
- `color-formats` (change [139](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/139-color-preview.md))
  lists the color forms in the language's text that get a swatch:
  `hex` (`#rrggbb`, `#rrggbbaa`), `hex-short` (`#rgb`, `#rgba`),
  `functions` (`rgb()`, `hsl()`, `hwb()`, `lab()`, `lch()`, `oklab()`,
  `oklch()`, `color()` and their alpha forms) and `names` (the CSS
  named colors and `transparent`). Another word names the list
  (`language.color-formats: "rgb" is not a color format, use hex,
  hex-short, functions or names`). Left out, and for files with no
  language, it is `["hex", "functions"]`; `[]` finds none, while the
  language server's colors still show. The built-in `css` and `scss`
  take all four, `html` all but `names` (prose words such as `red`
  would get swatches). Applied on reload.

## `databases.toml`

Since change [182](../plans/glyph/182-database-postgres.md), MySQL
since [183](../plans/glyph/183-database-mysql.md); what
Querion does with it is in [database.md](database.md#connections).
`database_config` opens it, made with every key commented out when
missing (mode 600). One table per connection, in file order:

```toml
[connections.shop]
engine = "postgres"
host = "db.example.com"   # or the directory of a socket, from /
port = 5432
user = "shop"
database = "shop"         # the server's default when left out
tls = "verify"            # off, prefer, require, verify
ca = "~/certs/ca.pem"
client-cert = "~/certs/me.pem"
client-key = "~/certs/me.key"
read-only = true
commit = "manual"         # or "auto"
keyring = false
projects = ["~/code/shop", "ssh://deploy@example.com/srv/shop"]

[connections.orders]
engine = "mysql"          # MySQL or MariaDB
host = "db.example.com"   # or socket = "/run/mysqld/mysqld.sock"
port = 3306
user = "orders"

[connections.behind]
engine = "postgres"
ssh = "deploy@bastion"    # host, user@host or ssh://[user@]host[:port]
host = "10.0.0.5"         # seen from the ssh host; 127.0.0.1 when left out
user = "app"

[connections.app]
engine = "postgres"
compose = "shop/db"       # or docker = "shop-db-1"; in place of host
docker-context = "prod"   # docker's current context when left out
docker-password = false   # read from the container's variables when left out
user = "app"

[connections.local]
engine = "sqlite"
path = "~/data/local.db"
```

- A name is 1 to 64 of `A-Z a-z 0-9 _ . -`, not starting with `.` or
  `-`, as a later change names a file after it.
- `engine`: `postgres` needs `host` and `user`, `port` defaults to
  5432; `mysql` (MySQL or MariaDB) needs `user` and `host` or `socket`,
  the socket's file from `/`, which takes the place of the host and has
  no `port`; `port` defaults to 3306; a `host` from `/` is the error `a
  socket is given as socket`; `sqlite` needs `path` and takes no server
  key. Paths start at `/` or `~/`. Values are not empty and have no
  control characters.
- `ssh` (change [188](../plans/glyph/188-database-ssh-tunnel.md)):
  the ssh host `host` and `port` are seen from, as `host`, `user@host`
  or `ssh://[user@]host[:port]` without a path, the host maybe an alias
  of `~/.ssh/config`; `host` may then be left out for `127.0.0.1`. Not
  for `sqlite`, nor with a socket. How the tunnel works is in
  [database.md](database.md#ssh-tunnels).
- `docker` / `compose` (change
  [195](../plans/glyph/195-database-docker.md)): the container the
  server runs in, by name or id, or by compose project and service as
  `<project>/<service>`; each part matches `[a-zA-Z0-9][a-zA-Z0-9_.-]*`,
  so no value reads as an option. One of the two, in place of `host`
  (`host: not used with docker`) and of MySQL's `socket`; `port` is the
  container's, its engine's default when left out. `docker-context` pins
  a context of the docker command; `docker-password = false` keeps the
  container's variables from being read. Either of these without
  `docker` or `compose` is `used with docker or compose only`; none of
  them is for `sqlite`. With `ssh`, docker runs on the ssh host. How the
  container is reached is in [database.md](database.md#docker-containers).
- `tls` defaults to `verify`, `prefer` for loopback hosts and for a
  container, unless its context is `tcp://` without TLS. A security
  setting that would be ignored is an error: `ca` without `tls =
  "verify"`, a client certificate with `tls = "off"` or without its
  key, TLS keys or `require` / `verify` on a socket.
- A `password` key is the error `passwords are not kept in config; use
  ~/.pgpass or ~/.my.cnf, the keyring or the prompt`, before any other
  check.
- `read-only = true` keeps every statement in a read-only transaction
  of its own and refuses transaction control; without it a connection
  is read-write (change [186](../plans/glyph/186-sql-console.md);
  read-only before it).
- `commit`: `manual` (the default) begins a transaction before the
  first statement that needs one and ends it only on `database_commit`
  or `database_rollback`; `auto` commits each statement by itself.
  `database_commit_mode` switches a session; another value is the error
  `"x" is not a mode, use manual or auto`.
- `projects` (change
  [196](../plans/glyph/196-project-connections.md)): the projects the
  connection belongs to, each an absolute or `~/` directory or an
  `ssh://` target with a path, covering the projects at or below it.
  Without the key a connection is every project's; `[]` is none's.
  Anything else, or more than 64 entries, is an error naming line and
  key. What binding does is in [database.md](database.md#projects).
- Querion writes the file itself from the connection form, `database_bind`
  and `database_remove`, keeping comments and the rest of the file as
  they are ([database.md](database.md#changing-databasestoml)).
- Unknown keys are errors; the file is rejected whole on any error.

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
  focused panel (change [080](../plans/glyph/080-panels.md)): bound
  only to global commands, and keys it leaves unbound reach the
  normal-mode bindings of global commands
  ([editing-model.md](editing-model.md#keymap)). `[select]` (change 027) holds
  only what differs from normal mode: select mode uses the normal-mode
  bindings with the `[select]` entries over them, and `""` there
  unbinds an inherited key in select mode alone
  ([editing-model.md](editing-model.md#keymap)). `git-log` (change
  [114](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/114-keymap-redesign.md)) holds the keys of
  the git log: looked up first while the focused view shows the log in
  normal or select mode, any command, the digit and `"` checks of
  normal mode; keys it leaves unbound reach that mode's bindings.
  `database-grid` (change [184](../plans/glyph/184-result-grid.md))
  is the same for a result grid. `database-tree` (change
  [187](../plans/glyph/187-schema-tree.md)) is looked up before
  `[panel]` while the Database panel is focused. An unknown table is
  `no mode named <name>, use normal, select, insert, panel, git-log,
  database-grid or database-tree`. Per-language and other minor-mode layers come
  with the first feature that needs one.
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
- The default keymap is `crates/querion-config/src/default_keymap.toml`,
  built in with `include_str!` and parsed by the same code
  (`keymap::defaults()`); a test proves it parses. Its `space ?`
  opens the command palette (change
  [038](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/038-command-palette.md)), which shows each
  command's bindings of the resolved keymap in the canonical spelling
  below. Its `C-w` rows (change [039](../plans/glyph/039-splits.md))
  split, close and move between views, each with a `C-w C-<key>` twin
  so the Ctrl key can stay down; since change 080 `C-w >` / `C-w +`
  grow and `C-w <` / `C-w -` shrink the focused or last focused dock,
  `space [`, `space ]` and `space -` toggle the left, right and bottom
  docks, `space d` and `space l` show Problems and Locations, `] l` /
  `[ l` (`] q` / `[ q` until change
  [114](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/114-keymap-redesign.md)) step through the
  locations, and `[panel]` binds `j`/`down`/`C-n`,
  `k`/`up`/`C-p`, `g g`/`home`, `G`/`end`, `C-d`/`pagedown`,
  `C-u`/`pageup`, `l`/`right` (expand), `h`/`left` (collapse), `ret`
  (open), `/` (filter), `tab`/`S-tab` (next and previous panel), `q`
  (hide the dock) and `esc` (back to the view). Every default key is
  listed in [keymap.md](../keymap.md), which a test keeps equal to
  this file.
- `querion-config` does not know the registry or `Mode`. `querion-editor`'s
  `Keymap::resolve(defaults, user, &Registry)` merges, maps mode names
  to `Mode` and checks every command name; unknown ones are reported
  with their file and line (`keymap.toml:12: no command named
  move_wrod`) and the keymap is rejected
  ([editing-model.md](editing-model.md#keymap)), except bindings to
  unregistered `exp_` commands, which `resolve_with_warnings` returns
  as warnings ([experimental features](#experimental-features)).

### Key notation

`querion_config::key`: `Key { code: KeyCode, mods: Modifiers }`,
`KeySequence` (keys separated by single spaces).

- Characters by the character they type: `a`, `A`, `$`, `é`, `-`.
  Bindings name logical keys. The binary (`crates/querion/src/keys.rs`,
  change [016](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/016-keyboard-input.md)) maps a `winit`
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
