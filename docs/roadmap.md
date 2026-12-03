# Glyph — Roadmap

Phases follow [architecture/scope.md](architecture/scope.md); each item
becomes one or more change requests with a plan. Step order:
[implementation-plan.md](implementation-plan.md).

1. **Smallest useful editor:** window and GPU surface, text rendering,
   rope document with one selection, normal and insert modes, undo/redo,
   open and save.
2. **Programming support:** multiple selections, motions, select mode,
   Tree-sitter highlighting, LSP foundation, fuzzy picker, splits.
3. **Polish:** surround, marks, sessions, status bar, completion and
   diagnostics popups, profiling.
4. **Optional:** DAP, snippets, pipe to shell commands.
5. **Git:** diff signs and hunks against HEAD and the index, inline
   changes, stage and unstage hunks, copy location reference, a drawn
   read-only log, and the minimum flow without a terminal (status,
   commit, sync, branches, conflicts) (change
   [055](plans/changes/055-phase-5-git.md)); experiments until change
   [112](plans/changes/112-git-explorer-symbols-core.md) made them core.
6. **Databases:** connections to PostgreSQL, MySQL / MariaDB and SQLite,
   local, over SSH and in Docker, from a helper process `glyph-db`;
   credentials outside the config, SQL console with manual commit,
   result grid, schema tree, schema-aware completion, cell editing,
   export (change [078](plans/changes/078-phase-6-databases.md)).

Open validation questions (accessibility, huge files) from the
research get a spike change each before the phase that depends on
them; damage tracking and `wgpu` churn were answered by change 025.
Locus offers IME (`text-input-v3`) from 0.5.27 when its `input.input_method` switch is on.

## Change requests

| # | Change | Status | Version |
|---|---|---|---|
| — | Project scaffold (workspace, dev container, docs) | landed | 0.1.0 (untagged) |
| [001](plans/changes/001-editor-crate-layout.md) | Crate layout for editor state (S01) | landed | 0.1.1 (untagged) |
| [002](plans/changes/002-logging-and-paths.md) | Logging and XDG paths (S02) | landed | 0.1.2 (untagged) |
| [003](plans/changes/003-rope-and-positions.md) | Rope and positions (S03) | implemented, mutation run pending | 0.1.3 (untagged) |
| [004](plans/changes/004-selections-and-transactions.md) | Selections and transactions (S04) | implemented, mutation run pending | 0.1.4 (untagged) |
| [005](plans/changes/005-undo-tree.md) | Undo tree (S05) | implemented, mutation run pending | 0.1.5 (untagged) |
| [006](plans/changes/006-large-file-benchmark.md) | Large-file benchmark (K1) | landed | 0.1.6 (untagged) |
| [007](plans/changes/007-editor-documents-views-modes.md) | Editor, documents, views, modes (S06) | implemented, mutation run pending | 0.1.7 (untagged) |
| [008](plans/changes/008-phase-1-commands.md) | Phase 1 commands (S07) | implemented, mutation run pending | 0.1.8 (untagged) |
| [009](plans/changes/009-phase-5-vcs-basics.md) | Phase 5: VCS basics (docs) | superseded by 055 | — (docs-only) |
| [010](plans/changes/010-config-and-keymap.md) | Config and keymap loading (S08) | implemented, mutation run pending | 0.1.9 (untagged) |
| [011](plans/changes/011-window-and-frame-pacing.md) | Window and frame pacing spike (K2) | landed | 0.1.10 (untagged) |
| [012](plans/changes/012-locus-0-5-28-protocols.md) | Locus 0.5.28 protocols in the docs | landed | — (docs-only) |
| [013](plans/changes/013-text-shaping-spike.md) | Text shaping spike (K3) | landed | 0.1.11 (untagged) |
| [014](plans/changes/014-renderer.md) | Renderer (S09) | landed | 0.1.12 (untagged) |
| [015](plans/changes/015-compositor-pane-status-bar.md) | Compositor, editor pane, status bar (S10) | landed | 0.1.13 (untagged) |
| [016](plans/changes/016-keyboard-input.md) | Keyboard input (S11) | implemented, mutation run pending | 0.1.14 (untagged) |
| [017](plans/changes/017-event-loop-and-workers.md) | Event loop and workers (S12) | landed | 0.1.15 (untagged) |
| [018](plans/changes/018-mit-only-license.md) | MIT-only license | landed | 0.1.16 (untagged) |
| [019](plans/changes/019-checks-by-change-kind.md) | Checks by change kind | landed | — (docs-only) |
| [020](plans/changes/020-catppuccin-colors.md) | Catppuccin Mocha colors in config | landed | 0.1.17 (untagged) |
| [021](plans/changes/021-open-and-save.md) | Open and save (S13) | implemented, mutation run and Locus check pending | 0.1.18 (untagged) |
| [022](plans/changes/022-minibuffer-and-commands.md) | Minibuffer and `:` commands (S14) | implemented, mutation run pending | 0.1.19 (untagged) |
| [023](plans/changes/023-clipboard-and-primary-selection.md) | Clipboard and primary selection (S15) | implemented, mutation run and Locus check pending | 0.1.20 (untagged) |
| [024](plans/changes/024-crash-recovery.md) | Crash recovery (S16) | implemented, Locus check pending | 0.1.21 (untagged) |
| [025](plans/changes/025-damage-and-wgpu-churn-spike.md) | Damage tracking and `wgpu` churn spike (K4) | landed | 0.1.22 (untagged) |
| [026](plans/changes/026-lone-cr-joined-by-edits.md) | Edits never join a lone `\r` with a `\n` (fix) | landed | 0.1.23 (untagged) |
| [027](plans/changes/027-multiple-selections-and-select-mode.md) | Multiple selections and select mode (S17) | landed | 0.1.24 (untagged) |
| [028](plans/changes/028-motions.md) | Motions (S18) | landed | 0.1.25 (untagged) |
| [029](plans/changes/029-profiling.md) | Profiling and latency budgets (S35) | landed | 0.5.14 (untagged) |
| [030](plans/changes/030-mutation-run-fixes.md) | Mutation run fixes: pure crates, own target dirs, parallel jobs (fix) | landed | 0.3.8 (untagged) |
| [031](plans/changes/031-search-and-replace.md) | Search and replace (S19) | implemented, Locus check pending | 0.1.26 (untagged) |
| [032](plans/changes/032-tree-sitter-highlighting.md) | Tree-sitter highlighting (S20) | implemented, Locus check pending | 0.1.27 (untagged) |
| [033](plans/changes/033-syntax-text-objects.md) | Syntax text objects (S21) | landed | 0.1.28 (untagged) |
| [034](plans/changes/034-lsp-foundation.md) | LSP foundation (S22) | landed | 0.1.29 (untagged) |
| [035](plans/changes/035-text-object-on-a-line-break.md) | Text object on a lone line break (fix to 033) | landed | 0.1.30 (untagged) |
| [036](plans/changes/036-run-the-rust-analyzer-test.md) | Run the rust-analyzer test in CI (fix to 034) | landed | 0.1.31 (untagged) |
| [037](plans/changes/037-fuzzy-picker.md) | Fuzzy picker (S23) | implemented, check on Locus pending | 0.1.32 (untagged) |
| [038](plans/changes/038-command-palette.md) | Command palette (S24) | implemented, check on Locus pending | 0.1.33 (untagged) |
| [039](plans/changes/039-splits.md) | Splits (S25) | implemented, check on Locus pending | 0.1.34 (untagged) |
| [040](plans/changes/040-auto-pairs.md) | Auto-pairs (S26) | implemented, check on Locus pending | 0.2.0 (untagged) |
| [041](plans/changes/041-surround.md) | Surround (S27) | implemented, check on Locus pending | 0.2.1 (untagged) |
| [042](plans/changes/042-leave-select-block.md) | Leaving select mode keeps valid blocks | implemented | 0.2.3 (untagged) |
| [043](plans/changes/043-experimental-features.md) | Experimental features | implemented | 0.2.2 (untagged) |
| [044](plans/changes/044-marks-and-jump-list.md) | Marks and jump list (S28) | implemented, check on Locus pending | 0.2.4 (untagged) |
| [045](plans/changes/045-sessions.md) | Sessions (S29) | implemented, check on Locus pending | 0.2.5 (untagged) |
| [046](plans/changes/046-gutter-scrollbar-tab-bar.md) | Gutter, scrollbar, tab bar, full status bar (S30) | implemented, check on Locus pending | 0.3.0 (untagged) |
| [047](plans/changes/047-best-option-over-simplest.md) | Best option over simplest (rule) | implemented | — (docs-only) |
| [048](plans/changes/048-adjacent-search-matches.md) | Adjacent search matches on the rope | implemented | 0.3.1 (untagged) |
| [049](plans/changes/049-mouse.md) | Mouse (S31) | implemented, mutation run pending | 0.3.2 (untagged) |
| [050](plans/changes/050-lsp-popups.md) | LSP popups: hover, diagnostics, completion, signature help (S32) | implemented, mutation run and Locus check pending | 0.3.3 (untagged) |
| [051](plans/changes/051-lsp-navigation.md) | LSP navigation and edits: go to, references, rename, code actions, formatting (S33) | implemented, mutation run and Locus check pending | 0.3.6 (untagged) |
| [052](plans/changes/052-recent-projects.md) | Recent projects: kept across runs, `project_picker`, open in a new Glyph | implemented, Locus focus check pending | 0.3.4 (untagged) |
| [053](plans/changes/053-start-dashboard.md) | Start dashboard: logo, version, menu, recent projects (experiment) | implemented | 0.3.5 (untagged) |
| [054](plans/changes/054-dashboard-core.md) | Dashboard as a core feature: no experiment, `dashboard` command, sample removed | implemented | 0.3.7 (untagged) |
| [055](plans/changes/055-phase-5-git.md) | Phase 5: Git, replacing 009 (docs) | landed | — (docs-only) |
| [056](plans/changes/056-git-backend.md) | Git backend, base text and git-dir watcher (S36, experiment) | implemented | 0.4.10 (untagged) |
| [057](plans/changes/057-shape-pipeline.md) | Shape pipeline: anti-aliased lines, curves, circles, rounded boxes (S43) | implemented | 0.4.11 (untagged) |
| [058](plans/changes/058-commit-graph-layout.md) | Commit graph layout (S44) | implemented | 0.4.12 (untagged) |
| [059](plans/changes/059-git-log-view.md) | Git log view: drawn graph, branch picker, details popup, copy hash (S45, experiment) | implemented, Locus check pending | 0.4.13 (untagged) |
| [060](plans/changes/060-diff-hunks.md) | Line diff (`imara-diff`) and hunk model (S37, experiment) | implemented | 0.4.14 (untagged) |
| [061](plans/changes/061-diff-signs.md) | Diff signs in the gutter and scrollbar (S38, experiment) | implemented | 0.4.15 (untagged) |
| [062](plans/changes/062-hunk-commands.md) | Hunk commands: go to, select, revert (S39, experiment) | implemented | 0.5.1 (untagged) |
| [063](plans/changes/063-copy-location.md) | Copy location reference `path:line` (S40) | implemented | 0.4.16 (untagged) |
| [064](plans/changes/064-virtual-rows.md) | Virtual rows between lines (S41a) | implemented | 0.5.2 (untagged) |
| [065](plans/changes/065-inline-changes.md) | Inline changes and `exp_git_diff_toggle` (S41b, experiment) | implemented | 0.5.3 (untagged) |
| [066](plans/changes/066-stage-hunks.md) | Stage and unstage hunks (S42, experiment) | implemented | 0.5.4 (untagged) |
| [067](plans/changes/067-git-status-picker.md) | Git status picker: changed files with their diff previewed, stage and unstage files and marked rows (S46, experiment) | implemented | 0.5.5 (untagged) |
| [068](plans/changes/068-git-commit.md) | Commit and amend (S47, experiment) | implemented | 0.5.6 (untagged) |
| [069](plans/changes/069-git-sync.md) | Push, pull, fetch with credential prompts (S48, experiment) | implemented | 0.5.10 (untagged) |
| [070](plans/changes/070-git-branches.md) | Switch and create branches, branch in the status line (S49, experiment) | implemented | 0.5.11 (untagged) |
| [071](plans/changes/071-git-conflicts.md) | Conflict resolution inline, continue and abort (S50, experiment) | implemented | 0.5.13 (untagged) |
| [072](plans/changes/072-hex-view.md) | Hex view for binary files, `exp_hex_toggle` (experiment) | done | 0.11.33 (untagged) |
| [073](plans/changes/073-file-explorer.md) | File explorer: one column, filter, deep search, preview, marks (experiment) | landed | 0.4.5 (untagged) |
| [074](plans/changes/074-file-operations.md) | File operations: create, rename, move, copy, trash, `:` commands, LSP file events (experiment) | landed | 0.4.7 (untagged) |
| [075](plans/changes/075-nerd-font-icons.md) | Nerd Font icons: bundled codicon subset, gutter, tabs, status bar, completion kinds, `icons` key | landed | 0.4.4 (untagged) |
| [076](plans/changes/076-ssh-remote.md) | Remote projects over SSH: OpenSSH + SFTP, open, save, picker, askpass prompts (experiment) | done | 0.11.34 (untagged) |
| [077](plans/changes/077-dependency-choice.md) | Dependencies chosen as options: bans and duplicates are costs, not vetoes (process) | implemented | — (docs-only) |
| [078](plans/changes/078-phase-6-databases.md) | Phase 6: Databases: helper process, credentials, SQL console, result grid, schema tree, SSH tunnel, Docker (docs) | landed | — (docs-only) |
| [079](plans/changes/079-symbol-picker.md) | Symbol outline picker: tree with icons, details, live follow, folds, kind filter, workspace search; LSP with Tree-sitter fallback (experiment) | implemented | 0.5.28 (untagged) |
| [080](plans/changes/080-panels.md) | Panels: left, right and bottom docks, Problems, Locations (`C-q`, `] q`), `[panel]` keys, `[panels]` config | landed | 0.4.8 (untagged) |
| [081](plans/changes/081-picker-foundation.md) | Picker foundation: cell rows, split preview, actions and hint row, marks (`tab`, breaking), resume, query history, recent files first, mouse | landed | 0.4.0 (untagged) |
| [082](plans/changes/082-picker-grep-and-prefixes.md) | Project grep (`space /`, live, freeze), quick-open prefixes (`>` `/` `:` `?` `@` `#`), field filters (`%path:`) | implemented | 0.5.30 (untagged) |
| [083](plans/changes/083-fast-big-file-search-test.md) | Fast big-file search test: shared rope nodes, mutants baseline passes | landed | 0.3.8 (untagged) |
| [084](plans/changes/084-one-editor-test-binary.md) | One glyph-editor integration test binary: faster mutation and CI builds | landed | 0.3.9 (untagged) |
| [085](plans/changes/085-missed-mutants-2026-11-08.md) | Missed mutants of the 2026-11-08 run: 65 killed by tests, 8 removed by simplifications, 14 equivalent ones excluded | landed | 0.3.10 (untagged) |
| [086](plans/changes/086-line-breaks-at-cursors-in-one-gap.md) | Line breaks at several cursors in one whitespace gap: one break each instead of an overlap error | landed | 0.3.11 (untagged) |
| [087](plans/changes/087-preview-parse-cap-research.md) | Preview parse cap research: parse cost by size and grammar, cancel and time-budget parses, walk simulation, recommendation (plain first + cancel, asked) | landed | 0.4.2 (untagged) |
| [088](plans/changes/088-experiments-listed-in-config.md) | Experiments listed in config.toml: Glyph creates the file and adds each experiment as `name = false` | landed | 0.4.1 (untagged) |
| [089](plans/changes/089-preview-plain-first-cancel.md) | Preview: plain text first, then colors; a newer selection or closing the picker stops the parse | landed | 0.4.3 (untagged) |
| [090](plans/changes/090-dashboard-explorer-row.md) | Dashboard row `e` File explorer while the `explorer` experiment is on (experiment) | landed | 0.4.6 (untagged) |
| [091](plans/changes/091-clippy-clean.md) | Clippy clean again: the warnings of changes 074 and 080 fixed so `make ci` passes | landed | 0.4.9 (untagged) |
| [092](plans/changes/092-smaller-default-font.md) | Default font size 11.5, line height 1.2 × font size | landed | 0.5.0 (untagged) |
| [093](plans/changes/093-hunk-matching-slides.md) | Hunk staging, stage state and revert match an edit the diffs align differently, so `make ci` passes | landed | 0.5.7 (untagged) |
| [094](plans/changes/094-hung-formatter-test-wait.md) | The hung formatter test waits for the kill instead of failing at random under load | landed | 0.5.8 (untagged) |
| [095](plans/changes/095-faster-ci.md) | `make ci` formats, uses `--locked`, builds dependencies at `opt-level = 1` (tests about 12 s → 9 s); `make test-health`, offered every 14 days | landed | 0.5.9 (untagged) |
| [096](plans/changes/096-ime-in-rename-prompt.md) | The rename prompt takes input-method text; IME rule per prompt kind decided exhaustively | landed | 0.5.12 (untagged) |
| [097](plans/changes/097-frame-hot-paths.md) | Frame hot paths: highlight answer per view, pane draws visible cursors only, carets kept with the shaped line (fix) | landed | 0.5.15 (untagged) |
| [098](plans/changes/098-profiling-research.md) | Profiling research: search hit remap, picker ranking, highlight per edit, typing frame growth, huge clusters; benches and one recommendation each, all approved | landed | 0.5.16 (untagged) |
| [099](plans/changes/099-highlight-precedence.md) | Highlight colors no longer depend on where the queried range starts (fix) | landed | 0.5.17 (untagged) |
| [100](plans/changes/100-highlights-per-line.md) | Highlights kept per line: a typed char queries its line only, the parse worker sends the ranges whose syntax changed (fix) | landed | 0.5.18 (untagged) |
| [101](plans/changes/101-hits-mapped-on-read.md) | Search hits keep the edits since the last answer and are mapped only where a pane reads them (fix) | landed | 0.5.22 (untagged) |
| [102](plans/changes/102-pane-rope-walks.md) | Pane walks the rope once for its visible lines; hits, selections and diagnostics find their lines without it (fix) | landed | 0.5.23 (untagged) |
| [103](plans/changes/103-picker-narrow-and-threads.md) | Picker ranking narrows to the last matches and scores on up to 8 threads (fix) | done | 0.5.24 (untagged) |
| [104](plans/changes/104-grapheme-scan-cap.md) | Grapheme steps scan at most 4 KiB, so huge clusters stay within the 1 ms budget (fix) | done | 0.5.25 (untagged) |
| [105](plans/changes/105-prepare-fixed-cost.md) | Research: the fixed cost of `Renderer::prepare` is the shaped lines moved out of the line cache and back each frame; benches and one recommendation, approved | done | 0.5.26 (untagged) |
| [106](plans/changes/106-rust-1-100.md) | Rust 1.100.0 toolchain: pins, dev image, new lints and unused dependencies fixed (tooling) | landed | 0.5.19 (untagged) |
| [107](plans/changes/107-minor-dependency-updates.md) | Semver-compatible dependency updates: `wgpu` 30.0.2 fixes, `toml`, `toml_edit`, `trash`, `tree-sitter` (dependency bump) | landed | 0.5.20 (untagged) |
| [108](plans/changes/108-similar-3.md) | `similar` 3: faster diff of formatting results, changed words measured (dependency bump) | landed | 0.5.21 (untagged) |
| [109](plans/changes/109-kept-line-buffers.md) | Shaped lines kept in their own buffers: `prepare` borrows them instead of moving every visible line each frame (fix) | done | 0.5.27 (untagged) |
| [110](plans/changes/110-outline-centered-picker.md) | Outline (`exp_symbols`) as a centered picker with a preview pane instead of the right-docked box with live follow (experiment) | done | 0.5.29 (untagged) |
| [111](plans/changes/111-preview-kinds-doc.md) | Preview docs name every picker kind without previews: branches and tags, remotes too (docs) | done | — |
| [112](plans/changes/112-git-explorer-symbols-core.md) | Explorer, git, git diff, git log and symbols as core features: no experiments, core command names, default keys | done | 0.5.31 (untagged) |
| [113](plans/changes/113-explorer-git-status.md) | Git status in the explorer: an icon or letter per file and directory, opened or not | done | 0.5.32 (untagged) |
| [114](plans/changes/114-keymap-redesign.md) | Keymap redesign: every command bound, `space g` git prefix, `[git-log]` layer, bracket families, same list keys everywhere, `docs/keymap.md` (breaking) | done | 0.6.0 (untagged) |
| [115](plans/changes/115-linked-windows.md) | Linked windows: several windows on one project share documents, undo, LSP, git and registers, mode per window; `new_window` (`C-w n`), a second `glyph` joins the running one, windows icon in the minibuffer | done | 0.6.1 (untagged) |
| [116](plans/changes/116-dashboard-on-last-close.md) | Dashboard after closing the last buffer instead of an empty scratch; `dashboard-on-last-close` turns it off (breaking) | done | 0.7.0 (untagged) |
| [117](plans/changes/117-config-reload.md) | Config and theme reload (S34): saving a config file or `:config-reload` applies it, `:theme <name>`, changed language servers restart | done | 0.7.1 (untagged) |
| [118](plans/changes/118-line-height.md) | `line-height` in `config.toml`: line height as a factor of `font-size`, 1.0 to 2.0, default 1.2 | done | 0.7.2 (untagged) |
| [119](plans/changes/119-install.md) | Install: `make install` (`~/.local`), `make install-system` (`/usr/local`), Arch `glyph-git` package checked by `make pkg`, desktop entry, icon, window app id `glyph` | done | 0.7.3 (untagged) |
| [120](plans/changes/120-go-python-lua-php-js-ts.md) | Go, Python, Lua, PHP, JavaScript/JSX, TypeScript/TSX: grammars, queries, built-in languages and servers; one server process per settings and root | done | 0.7.11 (untagged) |
| [121](plans/changes/121-injections.md) | Injections: code of one language inside another (HTML in PHP, script and style in HTML), layered parsing; HTML, CSS, SCSS languages and servers | done | 0.8.1 (untagged) |
| [122](plans/changes/122-vue.md) | Vue 2 and 3: Vue grammar with block injections, several language servers per language, Volar hybrid mode with tsserver, Vetur for Vue before 2.7 | done | 0.11.23 (untagged) |
| [123](plans/changes/123-markdown.md) | Markdown: block and inline grammar, fenced code in its language, heading outline, marksman | done | 0.11.30 (untagged) |
| [124](plans/changes/124-horizontal-scroll.md) | Horizontal scroll: the view follows the cursor sideways, Shift+wheel and touchpad scroll it, a horizontal scrollbar shows over long lines | done | 0.7.4 (untagged) |
| [125](plans/changes/125-soft-wrap.md) | Soft wrap: `soft-wrap` in `config.toml` (default off), `toggle_soft_wrap` on `space w`, `j`/`k` by screen rows | done | 0.7.5 (untagged) |
| [126](plans/changes/126-label-jump.md) | Label jump: `g w` and two characters, labels in every visible view, safe labels and auto-jump, `jump-labels` in `config.toml` | done | 0.7.9 (untagged) |
| [127](plans/changes/127-page-and-screen-motions.md) | Page and screen motions: `C-f` `C-b` `C-d` `C-u`, `g t` `g c` `g b`, `g s`, repeat the last motion with `A-.` | done | 0.7.8 (untagged) |
| [128](plans/changes/128-more-text-objects.md) | More text objects: indentation, any quote, subword, number, URL, HTML/XML tag, key and value | done | 0.7.10 (untagged) |
| [129](plans/changes/129-syntax-node-labels.md) | Syntax node labels: `m n` labels every enclosing node, one key selects it | done | 0.11.20 (untagged) |
| [130](plans/changes/130-search-labels.md) | Labels on `/` and `?` matches while typing, `search-labels` in `config.toml` (default off) | done | 0.11.21 (untagged) |
| [131](plans/changes/131-move-text.md) | Move text: `A-j` `A-k` move lines (reindented), `A-h` `A-l` move a selection or indent, a run undone in one step | implemented | 0.11.22 (untagged) |
| [132](plans/changes/132-code-blocks.md) | Code blocks: multi-line blocks tinted by nesting depth from a `blocks.scm` query (indentation without one), a rule on the cursor's block, `code-blocks` in `config.toml`, `toggle_code_blocks` on `space i` | done | 0.7.6 (untagged) |
| [133](plans/changes/133-buffer-words.md) | Buffer-word completion: words from open documents after the server's items, completion without a server, menu sources, `word-completion` in `config.toml` (default on) | done | 0.11.11 (untagged) |
| [134](plans/changes/134-snippet-tabstops.md) | Snippet tabstops from language servers: `snippetSupport`, placeholders selected, `tab` / `S-tab` between them, mirrors, choices (experiment `snippets`) | done | 0.11.14 (untagged) |
| [135](plans/changes/135-path-completion.md) | Path completion in insert mode after `./` `../` `~/` `/`, folders walk down, `path-completion` in `config.toml` (default on) | done | 0.11.12 (untagged) |
| [136](plans/changes/136-inline-diagnostics.md) | Inline diagnostics: the cursor line's on rows under it pointing at their column, other lines' after their text, `[diagnostics]` severity thresholds in `config.toml`, `toggle_inline_diagnostics` on `space t d` | done | 0.11.15 (untagged) |
| [137](plans/changes/137-diagnostic-docs.md) | Diagnostic docs and copy: `open_diagnostic_docs` on `space K` opens the server's rule link, `copy_diagnostic` on `space D`, link in the hover popup | done | 0.11.16 (untagged) |
| [138](plans/changes/138-inline-virtual-text.md) | Inline virtual text: read-only text and color swatches inside a line, skipped by cursors, selections and clicks, `inlay-foreground` / `inlay-background` theme keys | done | 0.11.17 (untagged) |
| [139](plans/changes/139-color-preview.md) | Color preview: a swatch before hex, CSS function and CSS named colors and server `documentColor` results, `color-preview` in `config.toml`, `color-formats` per language (all four forms for `css` and `scss`), `toggle_color_preview` on `space t c` | done | 0.11.18 (untagged) |
| [140](plans/changes/140-breadcrumbs.md) | Breadcrumbs: a header row per pane with the path, modified mark and the symbols around the cursor with kind icons; clicks open the outline on a symbol and the explorer on the file or a directory; outline opens from the shared symbols; `breadcrumbs = full\|file\|symbols\|off` in `config.toml` (default `full`) | done | 0.11.19 (untagged) |
| [141](plans/changes/141-syntax-completion.md) | Syntax-colored completion items: rust-analyzer items shown as code (`push(&mut self, T)`) colored by the grammar, other items colored by kind, `syntax-completion` in `config.toml` (default on) | done | 0.11.13 (untagged) |
| [142](plans/changes/142-code-block-width.md) | Code block boxes end past the widest drawn row (at least 100 cells) instead of the text area's edge, cutting their GPU fill about four times at 4K (fix) | done | 0.7.7 (untagged) |
| [143](plans/changes/143-keymap-after-119.md) | Keymap for changes 120–142: toggles under `space t` (`space t w` wrap, `space t b` code blocks), keys for planned 136, 137, 139, label jump, text-object and planned keys in `docs/keymap.md` (breaking) | done | 0.8.0 (untagged) |
| [144](plans/changes/144-lone-cr-tree-points.md) | Highlights kept after editing a file with a lone `\r` line break: edits give Tree-sitter its own points (rows count `\n` only), taken from the tree (fix) | done | 0.11.10 (untagged) |
| [145](plans/changes/145-gutter-style.md) | Roomier, tinted gutter: 8 px, sign, gap, numbers, gap, diff bar, gap; `gutter-background` theme key (Mocha mantle `#181825`); line numbers in overlay0 `#6c7086` | done | 0.8.2 (untagged) |
| [146](plans/changes/146-code-block-style.md) | Code blocks full width with inner padding and rounded corners (corner quads), distinct default tints, 2 px dashed cursor rule | done | 0.8.3 (untagged) |
| [147](plans/changes/147-code-block-vertical-padding.md) | Code blocks get vertical padding: quarter-row gaps where boxes start and end, view rows with heights through drawing, scrolling and hit tests | done | 0.8.4 (untagged) |
| [148](plans/changes/148-dark-theme.md) | Built-in `dark` theme from the JetBrains New UI Dark scheme (`#1e1f22`) replaces `catppuccin-mocha` as the only built-in and the default (breaking) | done | 0.9.0 (untagged) |
| [149](plans/changes/149-theme-font-styles.md) | Bold and italic from the theme: `[syntax]` entries as `{ color, bold, italic }`, bundled JetBrains Mono Bold, Italic, Bold Italic; Dark italic constants and doc comments | done | 0.9.2 (untagged) |
| [150](plans/changes/150-call-highlights.md) | Calls apart from definitions: `function.call` and `function.method.call` captures in every grammar; Dark draws calls in the text color | done | 0.9.3 (untagged) |
| [151](plans/changes/151-trash-jiff.md) | `trash` 5.4.0 with `jiff` instead of the unmaintained `chrono` (RUSTSEC-2026-0543), unblocking `cargo deny` | done | 0.9.1 (untagged) |
| [152](plans/changes/152-code-block-corners.md) | Code block corners rounded by 8 px across gap units and rows (corner pieces naming their square), bottom corners at the document's end, clipped corners kept (fix) | done | 0.9.4 (untagged) |
| [153](plans/changes/153-sibling-block-gaps.md) | One gap unit in the parent's tint between sibling code blocks and `} else {` blocks; cursor block rule with 3/4-line dashes in `#868a91` | done | 0.9.5 (untagged) |
| [154](plans/changes/154-gray-code-blocks.md) | Code block tints in Dark become a ramp of cool grays, lighter per depth (`#a8adb8` at 5 / 9 / 12 / 16 %) | done | 0.9.6 (untagged) |
| [155](plans/changes/155-code-block-gray-steps.md) | Wider steps between Dark's gray code block tints (`#a8adb8` at 4 / 9 / 15 / 22 %) | done | 0.9.7 (untagged) |
| [156](plans/changes/156-code-block-tint-bounce.md) | Code block tints walk back and forth past depth 4 (1 2 3 4 3 2 1 …) instead of wrapping to the first | done | 0.9.8 (untagged) |
| [157](plans/changes/157-switch-project-in-place.md) | Picking a project on the dashboard or `space o` switches this Glyph to it in place; `C-o` (dashboard also ctrl+click) opens it in a new window | done | 0.10.0 (untagged) |
| [158](plans/changes/158-picker-box-style.md) | Picker box 80 % × 80 % of the window (no 120-cell cap), 1 px `picker-border` border and 8 px rounded corners | done | 0.10.1 (untagged) |
| [159](plans/changes/159-panel-frame.md) | Docks framed by a 1 px border with 8 px rounded pane-facing corners; `picker-border` and `popup-border` become one `border` key (breaking) | done | 0.11.0 (untagged) |
| [160](plans/changes/160-file-type-icons.md) | File type icons (Nerd Font Seti-UI and Devicons) in the explorer and the file pickers, colored per language by `file-icon-*` theme keys, under `icons` | done | 0.11.1 (untagged) |
| [161](plans/changes/161-git-status-tree.md) | Git status picker as a tree per group (Conflicts, Staged, Changes, Untracked) with folders, compact folders, folds and folder staging; outline and status share one picker tree | done | 0.11.2 (untagged) |
| [162](plans/changes/162-screen-rows-once.md) | A pane's rows built once per frame from one rope walk: 4K typing frame CPU back from 1.55 ms, wrapped wheel scroll under 2 ms (fix) | done | 0.11.3 (untagged) |
| [163](plans/changes/163-code-block-edges-across-edits.md) | Research: code block edges kept across edits instead of rebuilt per key (key 26 → 190 µs since 147); benches and one recommendation | done | 0.11.5 (untagged) |
| [164](plans/changes/164-code-block-fill-research.md) | Research: GPU cost of full-width code block boxes (4K draw 0.33 → 2.36 ms on RADV); opaque tints, merged quads, corner shapes; benches and one recommendation | done | 0.11.4 (untagged) |
| [165](plans/changes/165-text-prepare-research.md) | Research: text `prepare` per frame (`glyphon` redoes every glyph, about 530 µs at 4K): skip unchanged layers, renderers per pane, own text pass, `glyphon` change; benches and one recommendation (own text pass with instances kept per line: 4–6× less text `prepare` when typing or scrolling) | done | 0.11.8 (untagged) |
| [166](plans/changes/166-text-prepare-kept.md) | Own text pass with glyph instances kept per shaped line in place of `glyphon`: per frame only changed areas copied and written, unchanged layers left in place (4K text `prepare` on RADV: typed char 383–415 → 54–86 µs, scroll 455–492 → 94–106 µs, blink → 16 µs) (fix, from 165) | done | 0.11.9 (untagged) |
| [167](plans/changes/167-code-block-opaque-fill.md) | Code block boxes, row backgrounds and current line drawn as opaque base quads composited and merged in the renderer, full width kept (4K typing draw on RADV 2.41 → 1.6 ms); clear to the main color measured and dropped (fix, from 164) | done | 0.11.6 (untagged) |
| [168](plans/changes/168-code-block-edges-kept.md) | Code block edges kept per document and mapped through edits and new trees, line indents kept without a tree: key and plain frame back down (fix, from 163) | done | 0.11.7 (untagged) |
| [169](plans/changes/169-code-block-rule-outside.md) | Cursor code block rule drawn outside the box, in the gutter gap at indent 0, no longer over text (fix) | done | 0.11.24 (untagged) |
| [170](plans/changes/170-dashed-diagnostic-underline.md) | Diagnostic underlines dashed per cell like the code block rule, severity color kept; snippet tabstops stay solid | done | 0.11.25 (untagged) |
| [171](plans/changes/171-vetur-template-features.md) | Vetur's interpolation errors off for Vue 2, since Vuex helpers make them all false; template service pinned on by a test (fix) | done | 0.11.28 |
| [172](plans/changes/172-server-roots.md) | `roots` per language server, same rule as the language's; built-in `vls` starts in a nested Vue app (`vue.config.js`, `jsconfig.json`, …) so its `@/` paths resolve | done | 0.11.26 (untagged) |
| [173](plans/changes/173-ci-after-170.md) | `make ci` green after 170: scoped cast allows in the dashed underline code, two test asserts formatted (fix) | done | 0.11.27 (untagged) |
| [174](plans/changes/174-vue-component-definition.md) | Go to definition on a Vue component tag, name or import path reaches its file when the server cannot (Vetur, Vue 3 load window); places in missing files dropped for every server (fix) | done | 0.11.29 (untagged) |
| [175](plans/changes/175-lazy-layer-moves.md) | Lazy layer moves: an edit moves only the injected layers around it, the rest when first read, so typing in files with thousands of injections stays fast (refactor) | done | 0.11.31 (untagged) |
| [176](plans/changes/176-dashboard-current-project.md) | Dashboard shows the open project's root and its git branch under the version, kept current while open | done | 0.11.32 (untagged) |
| [177](plans/changes/177-recent-remote-projects.md) | Recent remote projects in the project picker and on the dashboard, opened as a new Glyph on their target; `tab` completes ssh hosts from `~/.ssh/config` in `exp_ssh_connect` (experiment) | done | 0.11.35 (untagged) |
| [178](plans/changes/178-git-status-position.md) | `git_status` opens on the row it was closed on, at the same place in the list, per repository root while Glyph runs | done | 0.11.36 (untagged) |
| [179](plans/changes/179-prompt-paste.md) | Paste into the minibuffer: `C-v` / `C-V` the system clipboard, `C-r` then a register name, as one line, in every text prompt | done | 0.11.37 (untagged) |
| [180](plans/changes/180-database-helper.md) | Database helper `glyph-db`, its protocol and process handling, SQLite read-only (S51) | done | 0.11.42 (untagged) |
| [181](plans/changes/181-database-credentials.md) | Database credentials: `~/.pgpass`, `~/.my.cnf`, optional keyring, minibuffer prompt (S52) | done | 0.11.43 (untagged) |
| [182](plans/changes/182-database-postgres.md) | Connections in `databases.toml`, TLS, read-only, PostgreSQL, SQL lexer `glyph-sql` (S53a) | done | 0.11.44 (untagged) |
| [183](plans/changes/183-database-mysql.md) | MySQL and MariaDB (S53b): `engine = "mysql"` with host or socket, TLS, read-only transactions, rows paged off the connection, `KILL QUERY` to stop and cancel, the MySQL dialect in `glyph-sql` with `DELIMITER`; MariaDB in `make ci`, MySQL 8.4 by `make test-mysql` | done | 0.11.53 (untagged) |
| [184](plans/changes/184-result-grid.md) | Result grid: aligned cells, header row, pages as it scrolls, copy as TSV / CSV (S54) | done | 0.11.54 (untagged) |
| [185](plans/changes/185-sql-language.md) | SQL language: `tree-sitter-sequel`, queries, `.sql` files (S55a) | done | 0.11.57 (untagged) |
| [186](plans/changes/186-sql-console.md) | SQL console: run the statement under the cursor, results in grids, manual commit, questions before dangerous statements (S55b) | done | 0.12.0 (untagged) |
| [187](plans/changes/187-schema-tree.md) | Schema tree panel, lazily read, rows and definitions, schema cache (S56) | planned | next patch (untagged) |
| [188](plans/changes/188-database-ssh-tunnel.md) | SSH tunnels for database connections (S57) | planned | next patch (untagged) |
| [189](plans/changes/189-schema-completion.md) | Schema-aware completion in SQL consoles (S58) | planned | next patch (untagged) |
| [190](plans/changes/190-grid-editing.md) | Editing cells: pending changes, review, one transaction on submit (S59) | planned | next patch (untagged) |
| [191](plans/changes/191-database-export.md) | Export to CSV, TSV, JSON and SQL, streamed (S60) | planned | next patch (untagged) |
| [192](plans/changes/192-activity-loader.md) | Loader at the minibuffer's right end for background work (ssh connect, files, git, language servers), loading text in views that stay empty, a host that does not answer named | done | 0.11.38 (untagged) |
| [193](plans/changes/193-lsp-progress.md) | Language servers' `$/progress` (indexing, project load) in the loader, joined with the request that waits for it | done | 0.11.39 (untagged) |
| [194](plans/changes/194-lsp-messages.md) | Language server errors shown: failed and dropped requests, crashes and server states in the minibuffer, a status bar mark, the `lsp_messages` list | done | 0.11.40 (untagged) |
| [195](plans/changes/195-database-docker.md) | Databases in Docker containers: by container or compose service, published port, container address or `docker exec` relay, picker of running ones, also over ssh (S61) | planned | next patch (untagged) |
| [196](plans/changes/196-project-connections.md) | Database connections bound to projects; add, edit, test and remove them in a form, filled from a URL or `.env`, passwords kept in the keyring on a yes (S53c) | done | 0.12.24 (untagged) |
| [197](plans/changes/197-hex-ssh-core.md) | Hex view and ssh projects as core features: no experiments, core command names, default keys | done | 0.11.41 (untagged) |
| [198](plans/changes/198-git-log-reword.md) | Reword a commit of the current branch from the git log: `HEAD` amended without staged changes, older commits rewritten without touching the work tree | done | 0.11.47 (untagged) |
| [199](plans/changes/199-git-log-switch.md) | Switch to the branch or tag on a git log row, a picker for several, detached `HEAD` at a commit without one | done | 0.11.45 (untagged) |
| [200](plans/changes/200-git-log-commit-files.md) | Files a commit changed in a picker from the git log, opened read-only as in that commit with signs against its parent | done | 0.11.46 (untagged) |
| [201](plans/changes/201-git-status-groups.md) | Git status groups as section bars with icon, color and count, the group scrolled into pinned at the top, `A-j` / `A-k` between groups, the group's actions in the hints | done | 0.11.48 (untagged) |
| [202](plans/changes/202-drawn-tree-guides.md) | Picker tree guides and inline diagnostic connectors drawn as thin lines with rounded corners instead of box-drawing characters | done | 0.11.49 (untagged) |
| [203](plans/changes/203-laravel-experiment.md) | Experiment `laravel`: Laravel's language server as a second PHP server in projects with `artisan`, PHP run in the project's compose service, a routes picker | done | 0.11.51 (untagged) |
| [204](plans/changes/204-rust-analyzer-test-target-dir.md) | The rust-analyzer tests check their crate in their own target dir, not the workspace's, and wait as long after a save as at the start | done | 0.11.50 (untagged) |
| [205](plans/changes/205-rounded-popups.md) | Rounded corners on popups (hover, completion menu and its documentation, signature help), the menu and its documentation joined as one box | done | 0.11.52 (untagged) |
| [206](plans/changes/206-commit-draft-leftover.md) | A commit message no longer starts from an earlier commit's message left in `COMMIT_EDITMSG` after more commits, a pull or a branch switch; an open commit message's heading and staged list follow the repository | done | 0.11.55 (untagged) |
| [207](plans/changes/207-commit-files-tree.md) | The git log's commit files picker shows the files as a tree like the git status picker, folders with summed `+a −d`, folds kept per repository; the other file lists checked and kept as lists | done | 0.11.56 (untagged) |
| [208](plans/changes/208-inline-changes-per-document.md) | Inline changes shown per document in a view: the old lines come back after going to another file and returning, a file gone to keeps its own setting | done | 0.11.58 (untagged) |
| [209](plans/changes/209-inline-changes-against-index.md) | A file opened from the git status picker's Changes rows shows its inline changes against the index, as the row's preview did; Staged rows and the toggle stay against `HEAD` | done | 0.11.59 (untagged) |
| [210](plans/changes/210-sharp-dashboard-logo.md) | Dashboard logo drawn sharp from a copy resized to its exact pixels, and up to 16 lines high instead of 12 | done | 0.11.60 (untagged) |
| [211](plans/changes/211-insert-mode-tab.md) | `tab` in insert mode inserts the document's indent step (a tab, or spaces to the next indent stop); before it inserted nothing | done | 0.12.1 (untagged) |
| [212](plans/changes/212-mip-chain-odd-sizes.md) | No crash drawing images of some odd sizes (such as the dashboard logo at some window sizes): mip levels built with exact integer spans | done | 0.12.2 (untagged) |
| [213](plans/changes/213-cloud-ci.md) | Cloud CI: the full check on Ubicloud for every push to `master`; mutation and benchmark profiling runs on Hetzner servers created per run; weekly mutation-due issue | implemented, CI run and Hetzner dispatches pending | 0.12.3 (untagged) |
| [214](plans/changes/214-rust-analyzer-rename-retry.md) | The rust-analyzer rename test retries the rename and the format until the server is ready, as its definition step does; it failed on the 2-vCPU CI runner | implemented, incomplete: finished by 216 | 0.12.4 (untagged) |
| [215](plans/changes/215-curve25519-advisory.md) | `cargo deny` ignores RUSTSEC-2026-0620 (`curve25519-dalek` 4.1.3 under `mysql_async`, AVX-512 backend on nightly only) until a `mysql_async` release on dalek 5.1 | implemented | none (config-only) |
| [216](plans/changes/216-rust-analyzer-rename-submit-retry.md) | The rust-analyzer rename test retries the rename request itself, not only the prompt; change 214 left it asked once and its retry never waited for an answer; it failed on the 2-vCPU CI runner | implemented | 0.12.5 (untagged) |
| [217](plans/changes/217-crash-message-broken-pipe.md) | A language server that exits before the editor's first write is reported by its exit status (`crashed (exit status: 3)`), not with a broken pipe error before it; the message read either way by a race | implemented | 0.12.6 (untagged) |
| [218](plans/changes/218-project-name-in-status-bar.md) | The focused view's status bar shows the project's name after the mode, and window titles read `<project> — Glyph`, so windows on different projects can be told apart | implemented | 0.12.7 (untagged) |
| [219](plans/changes/219-mutants-cost-cap.md) | Hetzner servers capped by hourly price (`max-price`, retried when sold out, never a dearer type); mutation runs go on until done, capped by cost per run (`max-cost`) instead of fixed hours; the job summary shows the cost | implemented | 0.12.8 (untagged) |
| [220](plans/changes/220-hetzner-runs-cache-and-profile-cap.md) | Hetzner runs no longer fail when the GitHub Actions cache cannot be written (`ignore-error=true`); the profile run's default `max-price` rises from 0.10 to 0.15 EUR/h net, above the cheapest 4-dedicated-vCPU type | implemented | 0.12.9 (untagged) |
| [221](plans/changes/221-mutants-baseline-gate.md) | Mutation runs start a server only for a commit that passed `CI`; the mutants per-test limit rises from 5 s to 20 s; `CI` fails on pure-crate tests over 10 s; `rows_stop_at_the_cap` made cheap | implemented | 0.12.10 (untagged) |
| [222](plans/changes/222-profile-hot-table-sigpipe.md) | Profile runs no longer fail on a bench with many hot functions: the hot-function table takes its rows without `head`, whose early exit killed `sort` with SIGPIPE | implemented | 0.12.11 (untagged) |
| [223](plans/changes/223-move-text-down-cursor-on-break.md) | `move_text_down` of a selection over the last line no longer leaves the normal-mode cursor on a line break | implemented | 0.12.12 (untagged) |
| [224](plans/changes/224-profile-same-commit-and-noise.md) | Profile runs compare head with its parent by default and profile a commit once when base equals head; divan timings run twice per tree, interleaved, with a noise column; libc's functions named in hot tables | implemented | 0.12.13 (untagged) |
| [225](plans/changes/225-inline-diagnostics-placement.md) | Inline diagnostic rows placed without slicing to the document's end or a rope lookup per grapheme: a chunk-walking grapheme iterator in `glyph-core`; a publish of 10 000 diagnostics rebuilds its rows about 1.7× faster | implemented | 0.12.14 (untagged) |
| [226](plans/changes/226-format-change-225.md) | Code of change 225 formatted, which failed `CI` at its formatting step; local checks of a Rust change include `make lint` | implemented | 0.12.15 (untagged) |
| [227](plans/changes/227-missed-mutants-2026-11-30-core.md) | Missed mutants of the 2026-11-30 run in `glyph-core` (33): 22 killed by tests (diff trimming and `common`, long grapheme clusters, line spans), 11 equivalent ones excluded | implemented | 0.12.16 (untagged) |
| [228](plans/changes/228-missed-mutants-2026-11-30-sql.md) | Missed mutants of the 2026-11-30 run in `glyph-sql` (30): 18 killed by tests (lexer, danger checks, statement split, `DEALLOCATE`), 8 removed with code no input could steer (`number`'s base check, `after_char`, a `dollar` guard), 4 equivalent ones excluded | implemented | 0.12.18 (untagged) |
| [229](plans/changes/229-missed-mutants-2026-11-30-protocols.md) | Missed mutants of the 2026-11-30 run in `glyph-remote`, `glyph-db-protocol`, `glyph-lsp`, `glyph-config` (49): 35 killed by tests (framer limits and compaction, a wiping framer, SFTP extensions and file types, targets, row and error limits, error texts), 3 removed with a buffer reset no input reached, 11 equivalent ones excluded | implemented | 0.12.19 (untagged) |
| [230](plans/changes/230-missed-mutants-2026-11-30-syntax.md) | Missed mutants of the 2026-11-30 run in `glyph-syntax` (100): 40 killed by tests (layer edits and lookups, host and layer ranges, injected range cuts, header indents, imports, shrink, changed ranges, grammar flags), 45 equivalent ones excluded, 15 in reparse-from-old and injection search left to a follow-up; the widened generator found a lazy layer lookup bug | implemented | 0.12.21 (untagged) |
| [231](plans/changes/231-missed-mutants-2026-11-30-editor.md) | Missed mutants of the 2026-11-30 run in `glyph-editor` (97): 70 killed by tests (kept code block edges through edits and new trees, line signatures, color swatches, the loader of restored views and previews, breadcrumbs, row moves, completion styles), 1 removed (the paste size check uses the whole-file limit's check), 26 equivalent ones excluded | implemented | 0.12.22 (untagged) |
| [232](plans/changes/232-mutants-per-test-memory-limit.md) | Mutation runs limit each test process's data memory to 2 GiB (measured peak 568 MiB × 2, rounded up), so a mutant that loops while allocating fails on its own instead of filling the container until the kernel kills a process, possibly another worker's; the `mutants` nextest profile terminates running tests at the first failure, so a caught mutant never waits for a leaking test | implemented | 0.12.23 (untagged) |
| [233](plans/changes/233-diff-trim-slide-edge.md) | Git signs place a hunk as `git diff` does when it slides through a run of equal lines longer than the trimmed context: a side whose hunk lands near the trimmed edge is diffed again with four times the context until none does | implemented | 0.12.17 (untagged) |
| [234](plans/changes/234-picker-next-file.md) | `A-J` / `A-K` move to the next / previous file in the git status and commit files trees (skipping headers and folders) and to the first row of the next / previous file in project search and Locations | implemented | 0.12.20 (untagged) |
| [235](plans/changes/235-database-connect-routed.md) | Connections of `databases.toml` open again: `DatabaseConnect` reaches the database helper (dropped since change 182); the app's request dispatch lists every request, so one without a route does not compile | planned | next patch (untagged) |
