# Git

Phase 5 (change [055](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/055-phase-5-git.md)). So far
the backend of change [056](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/056-git-backend.md): the
repository and the `HEAD` and index text of every open file, kept
current for the diff steps that follow, and since change
[060](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/060-diff-hunks.md) the changed lines of each
file against them ([Changed lines](#changed-lines)), drawn in the
gutter and on the scrollbar since change
[061](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/061-diff-signs.md) ([ui.md](ui.md#gutter)), with
commands to go to, select and revert hunks since change
[062](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/062-hunk-commands.md) ([Hunk
commands](#hunk-commands)), and to stage and unstage them since change
[066](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/066-stage-hunks.md) ([Staging](#staging)), the
first write to a repository.
Change [058](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/058-commit-graph-layout.md) adds the
pure part of the upcoming git log: reading `git log` and laying out the
commit graph ([Log and graph](#log-and-graph)). Change
[067](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/067-git-status-picker.md) starts the repository
workflow with the status picker ([Status picker](#status-picker)).
Change [068](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/068-git-commit.md) adds commit and
amend ([Commit](#commit)), change [070](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/070-git-branches.md)
switching and creating branches and the branch in the status line
([Branches](#branches)). These were the experiments `git_diff`, `git`
and `git_log` until change
[112](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/112-git-explorer-symbols-core.md) made them core:
every opened file's repository is found, read and watched, and a
missing `git` binary is one message.

## Layers

- `querion-git` (pure): argument lists, batch-check input lines, the
  parsing of `rev-parse` and `cat-file --batch-check` output, the
  failure classes of stderr and the text rules for blob bytes; the
  index write's arguments and the parsing of `ls-files -s -z` and
  `hash-object` output (`index.rs`); the
  log's arguments and parser and the commit graph layout (`log.rs`,
  `graph.rs`); the status, add, restore, `rm --cached` and diff
  arguments and the porcelain v2 reader (`status.rs`); the switch,
  check-ref-format and head arguments, the head state and the remote
  branch split (`branch.rs`); the `diff-tree` arguments and reader of a
  commit's files (`commit_files.rs`).
- `querion-core`: `diff::lines`, the line diff ([core.md](core.md#diff)).
- `querion-editor`: `Document::git_repo`, `git_base` and
  `git_base_generation`; `Editor::set_git_repo` and `set_git_base`
  store answers, `Request::GitRepo { document, path }` and
  `Request::GitForget { document }` ask. `Base { head, index }` holds a
  `Side { oid, text }` per version present; `text` is `None` for a blob
  that is not text. `git_diff.rs`: `Changes`, `Hunk`,
  `Changes::hunks_in`, `Document::git_changes` and
  `git_changes_serial` (raised when a diff result replaces or drops
  them), `Request::GitDiff` and
  `Editor::set_git_changes`; `stage_text`, `unstage_text` and
  `Request::GitWriteIndex` with its `IndexWrite`.
  `git_status.rs`: the status picker's rows, `Request::GitStatus`,
  `Request::GitStageFiles` and their answers.
- `querion` (`git.rs`, `git_diff.rs`, `git_status.rs`, `watch.rs`): the
  runner, the jobs, the per repository refresh state, the diff jobs,
  the status and stage jobs and the watcher.

## Calls

Every call runs `git` from `PATH` in its own process group with
`GIT_OPTIONAL_LOCKS=0` (a read never takes `index.lock`, so a refresh
cannot make the user's own `git` fail), `GIT_TERMINAL_PROMPT=0`,
`GIT_LFS_SKIP_SMUDGE=1` (nothing fetched), `GIT_LITERAL_PATHSPECS=1`,
`LC_ALL=C` (stderr is matched in English), and without `GIT_DIR`,
`GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`,
`GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`,
`GIT_NAMESPACE` and `GIT_PAGER`, so an environment inherited from a
hook cannot point it at another repository. Calls that write the index
(`Runner::write`, [Staging](#staging)) leave out `GIT_OPTIONAL_LOCKS`:
they take `index.lock` as any `git add` does. Stdin is null except for
the batch-check, `hash-object` and the status picker's path
lists (`--pathspec-from-file=-`). A call has 5 s; then its group is killed and the
refresh is lost (logged at `warn`).

- **Discovery**, per document when it opens or its path changes (`:write
  <path>`, a move in the explorer): `git rev-parse --show-toplevel
  --absolute-git-dir --git-common-dir` in the nearest existing
  directory above the file. A relative common dir is taken from that
  directory, then resolved. Not a work tree (no repository, bare,
  inside a git dir) gives no repository and no message. A path that is
  itself a symlink gets none: git tracks the link text, not the
  target. "Dubious ownership" (`safe.directory`) gives none and logs
  at `warn` once per directory. Linked worktrees and submodules find
  their own repository.
- **Refresh**, per repository: one `git cat-file --batch-check` with
  `HEAD:<path>` and `:0:<path>` per document (path relative to the
  root, its directories resolved as git resolves the root). An answer
  that is missing (untracked, ignored, no commit yet, a conflict for
  stage 0) gives no side; a tree or commit (a submodule) none either;
  both missing give no base. Then one `git cat-file --filters
  --path=<path> <oid>` per side whose blob is new to the document,
  read once when both sides share it; a side whose blob did not change
  keeps its text, so a refresh without changes is one process per
  repository.
- Not `cat-file --batch --filters`: in batch mode the header gives the
  size before filtering while the bytes after it are filtered, and the
  object name ends at the first space, so the stream cannot be split
  (seen with git 2.47).
- `--filters` applies the conversion of a checkout (end of line,
  `ident`, smudge filters), so a CRLF work tree file is not one big
  change.
- **Git log** (change [059](../plans/glyph/059-git-log-view.md)), run in the repository root: discovery of the
  focused document's path, else of the working directory
  (`discover_in`); `REFS_ARGS` (`git for-each-ref` over
  `refs/heads`, `refs/remotes`, `refs/tags`, fields split by `%1f`:
  name, id, peeled id, `%(HEAD)`, `%(upstream:track,nobracket)`,
  `%(creatordate:unix)`; remote `HEAD`s dropped) and `HEAD_ARGS`
  (`rev-parse --verify --quiet HEAD`) at each load and refresh, their
  answer the `RefsState` a refresh compares; for a log of one ref the
  whole `HEAD_CHAIN_ARGS` stream before the log (for every ref `HEAD`
  alone seeds lane 0: the log shows it before any commit of its
  chain); then `log_args` streamed without a time limit
  (`Runner::stream`). Details: `show_args` (`git show --numstat -z
  --date=format-local:%Y-%m-%d %H:%M` with `%H %P %an %ae %ad %B`
  NUL-separated), files against the first parent (a merge lists none),
  renames as `old => new`, at most `SHOWN_FILES` (50) kept and the rest
  counted. Without `-s`: git before 2.42 drops `--numstat` with it.
- **Commit files** (change
  [200](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/200-git-log-commit-files.md)), in the
  repository root: `git diff-tree -r -z -M --raw --numstat
  --no-commit-id --no-ext-diff --no-textconv --end-of-options <parent>
  <id>`, or `--root … <id>` for a root commit ([Commit
  files](#commit-files)); then the blobs of one file as the refresh
  reads them: one batch-check of their ids, one `cat-file --filters
  --path=<path> <blob>` each.

## Text rules

As opening a file ([files.md](files.md#reading-files)): a UTF-8 byte
order mark is dropped; a NUL in the first 8 KiB or invalid UTF-8 gives
no text for that side. A blob over `WHOLE_FILE_LIMIT` (from the
batch-check size, and again after filtering) gives no text and is not
read; a document without whole-file features is not asked for at all.
A Git LFS pointer (`version https://git-lfs` at the start) gives no
text. A path with a line break or carriage return, which a batch-check
line cannot carry, gets no base.

## Refresh

A refresh of a repository runs on open (after discovery), after a
save (hooks can move the index or `HEAD`), on focus gained (started
right after the disk check) and on a change in its git dir. At most
one runs per repository; a newer request waits in place of an older
one. Each has a number; the editor applies a base only from a newer
number than the last applied one, and the UI side drops results for a
document that closed or moved. `git_base_generation` rises only when
the base differs, and an edit does not touch the base.

## Changed lines

Change 060. `Changes { hunks, unstaged, version }` of a document with
a base: `hunks` against `HEAD`, each `Hunk { base, current, kind,
stage }` in lines (`base` at `HEAD`, `current` in the text), sorted;
`unstaged`, the `LineHunk`s against the index, kept for revert and
staging; `version`, the document version they were computed at.
Nothing draws them yet.

- **Lines**: `diff::lines` (`imara-diff` Myers, then git's slider
  rules with the indent heuristic, so hunk edges are those of `git
  diff`); lines compared with their breaks, so a changed line ending
  is a change.
- **Kind**: `Added` (no `HEAD` lines), `Deleted` (no current lines,
  the hunk sits on a line boundary), else `Changed`.
- **Stage**: `Staged` when no hunk of diff(index, text) is in the
  hunk's text block, `Unstaged` when no hunk of diff(`HEAD`, index) is
  in its `HEAD` block (none of it is in the index), else `Partly`.
  When the index blob is the `HEAD` blob, diff(index, text) is the
  `HEAD` diff and is not run again.
- **Blocks** (change [093](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/093-hunk-matching-slides.md)):
  the three diffs are over different texts and can align one edit at
  different repeated lines (`b a a c` → `a c c` puts the added `c`
  before `HEAD`'s `c`, the index diff after it), so their ranges need
  not touch. An anchor is a line of the text compared in (the
  document, or `HEAD`) that all three diffs leave unchanged and map
  to the same lines; a block is the run of lines between two anchors
  (`Blocks` in `git_diff.rs`), where the three texts correspond. A
  hunk's changes in the other diffs are those in its block. Hunks
  with no anchor between them share a block and stage together. One
  linear walk of the lines per block set.
- **Missing sides**: no `HEAD` side (a file added to the index) diffs
  against an empty text, so the file is one `Added` hunk, staged as
  above. A base without either side, which only a file a commit added
  has ([Commit files](#commit-files)), is one `Added` hunk, unstaged. No index side (a conflict, or removed from the index): every
  hunk `Unstaged`, `unstaged` empty. A side present without text
  (binary, too large, LFS) gives no `Changes`; so does no base.
- **When**: a `GitDiff` is asked at once when the base arrives or
  changes (generation), and `DIFF_DEBOUNCE` (100 ms) after the last
  edit (the deadline joins `about_to_wait`'s `WaitUntil` through
  `Editor::deadline`). It carries rope clones of the text and the
  base, the version and the base generation; the worker runs one diff
  per document at a time, the newest request waiting in place of an
  older one. `set_git_changes` drops a result for another version or
  generation. A base gone drops the changes; a base changed keeps them
  until the new result.
- **Through edits**: until the next result, every edit moves the hunks
  (`Document::edited`). Each run of a change set covers the lines it
  replaced: just those for a run of whole lines, else the lines it
  starts and ends in; runs sharing a line are one. Lines inserted or
  removed before a hunk shift it. An edit touching hunks, adjacent
  lines included, joins them into one `Unstaged` hunk covering the
  edit; an edit away from every hunk becomes one. Kinds follow from
  the ranges. The lines outside the hunks stay equal to the `HEAD`
  lines they are paired with, so the hunks are a correct, if wider,
  diff (property test), and the worker narrows them after the pause.

### Hunk commands

Change 062, in `git_diff.rs`, `Scope::Text`; `] g` / `[ g` go to the
next / previous change and `] G` / `[ G` to the last / first (change
[112](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/112-git-explorer-symbols-core.md), as Helix);
since change [114](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/114-keymap-redesign.md) `m g`
selects, `space g r` reverts ([keymap.md](../keymap.md)). Each works
on the hunks as they stand, moved through edits when a diff is in
flight; without `Changes` (no base, untracked, not text) each shows
`not a git file`.

- **Start of a hunk**: the start of its first current line; for a
  deletion the line after it, the last line when it is at the end.
- **`goto_next_change` / `goto_prev_change`**: each range
  moves to the first hunk start after its cursor / the last one before
  it, `count` hunks on, stopping at the last there is; no wrap. A
  motion: normal mode puts the block there, select mode extends. One
  jump list entry, as `goto_line`. No range moved: `no next change` /
  `no previous change`.
- **`goto_first_change` / `goto_last_change`**: every range
  to the first / last hunk start, as a motion and a jump; none:
  `no changes`.
- **`git_select_hunk`**: each range is replaced by one range a
  hunk it touches (`Changes::hunks_in` over its lines; a range ending
  right after a line break ends on its line), forward over the hunk's
  whole lines, break included. A range touching only deletions stays.
  None touched: `no change here`.
- **`git_revert_hunk`**: for each hunk the ranges touch, a
  hunk not `Staged` with an index side gets the lines of every
  `unstaged` hunk in its block replaced by their index lines (`git
  restore -p`, staged work kept); a `Staged` hunk, or any without an
  index side (a conflict), gets its lines replaced by its `HEAD` lines
  (none for a file not at `HEAD`). One transaction, one undo step;
  each replaced span is selected after (a block where it became
  empty). Message `reverted N changes` (`1 change`). Read-only
  documents refuse it.

### Staging

Change [066](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/066-stage-hunks.md), as Zed does it: the
index entry is pointed at a new blob holding the text to stage, not
patched (`git apply --cached`), so no patch context can drift and any
number of hunks is one blob. `Scope::Text`; `space g s` stages,
`space g u` unstages (change 114, [keymap.md](../keymap.md#git-space-g)).

- **`git_stage_hunk`**: the new index text is the index text
  with the lines of every `unstaged` hunk in the block of a hunk the
  ranges touch as the document has them, saved or not; the file on
  disk is not written. Without an index side (a file removed from the index)
  it is the `HEAD` text with those hunks' lines. Message `staged N
  changes` once written (`1 change`); none of them with unstaged lines:
  `nothing to stage`; an index side that is not text: `cannot stage:
  the staged file is not text`.
- **`git_unstage_hunk`**: the index text with each region of
  `Changes::staged` (the index against `HEAD`, kept from the diff and
  not moved by edits) in the `HEAD` block of a hunk the ranges touch
  put back as `HEAD` has them. `unstaged N changes`, or `nothing to
  unstage`. A file not at `HEAD` whose index text becomes empty has its
  entry removed instead, as `git restore --staged` does.
- None touched: `no change here`; without `Changes`: `not a git file`.
- **Bytes**: the text with the document's byte order mark, line
  breaks as they are; `hash-object --path` applies the clean filter
  and `text` / `eol` attributes as `git add` would, so a CRLF work
  tree file under `core.autocrlf=true` stages LF.
- **Write** (`Request::GitWriteIndex`, one blocking job per document,
  a newer request waiting for the running one): `git ls-files -s -z --
  <path>` gives the entry; any stage other than 0 refuses with `cannot
  stage a conflicted file`; an entry blob other than the one the base
  was read with (none without an index side) refuses with `index
  changed, try again` and refreshes, so a `git add` from a terminal is
  never overwritten. Then `git hash-object -w --stdin --path=<path>`
  and `git update-index --add --cacheinfo <mode>,<oid>,<path>`, the
  entry's mode kept, a new entry `100755` when the file's owner may
  execute it, else `100644`; or `git update-index --force-remove --
  <path>` for a removal. A failing call shows `cannot stage: <first
  stderr line>` (`cannot unstage: …`), a held `index.lock` included.
- **After**: the same job reads the document's base with a refresh
  number of its own, applied with the message, so the next command
  builds on the new index; a failed read refreshes the repository.

### Status picker

Change [067](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/067-git-status-picker.md).
`git_status` (`Scope::Global`, `space g` since change
[112](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/112-git-explorer-symbols-core.md), `space g g`
since change [114](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/114-keymap-redesign.md)) reads the
status of the repository of the focused document, else of the working
directory (`Request::GitStatus { seq, at, glob }`, a blocking job), and
opens `PickerKind::GitStatus { root }` over its rows; outside a
repository it says `not a git repository`, with nothing changed `no
changes` and opens nothing. Only the newest read's answer
(`Editor::git_status_result`) is taken.

- **Read**: `git status --porcelain=v2 -z --branch
  --untracked-files=all --renames` in the root, a read
  (`GIT_OPTIONAL_LOCKS=0`). `StatusReader` reads ordinary (`1`),
  renamed (`2`, the old path in the next field), unmerged (`u`) and
  untracked (`?`) entries in pieces split anywhere; ignored ones (`!`)
  are skipped; `# branch.oid (initial)` tells a repository without
  commits.
- **Rows** (a tree since change
  [161](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/161-git-status-tree.md),
  `querion_editor::git_tree::ChangeTree` on the shared picker tree,
  [editing-model.md](editing-model.md#pickers)): a header row per
  non-empty group, `Conflicts`, `Staged`, `Changes`, `Untracked`
  (`ChangeGroup`), with its file count dim, then the group's files
  under their folders, folders before files, each by name; a folder
  whose only child is one folder is one row (`crates/querion-editor/src`).
  A conflicted file is in `Conflicts` with both letters (`UU`, `AA`,
  `DU`, …); else a file with index changes has a row in `Staged` (the
  index letter) and one with work tree changes a row in `Changes` (the
  work tree letter), so `MM` shows in both; an untracked file is in
  `Untracked` (`?`), as is a file removed from the index and untracked
  (`git rm --cached`, `D` in `Staged` and `?` in `Untracked`). A row is
  guides, fold marker, icon (`cod-folder` for a folder, the file's type
  icon) and name, then a rename's or copy's old path dim on its `R` /
  `C` row, then the letter right-aligned: `A` in `diff-added`, `M`,
  `R`, `T`, `C` in `diff-changed`, `D` in `diff-deleted`, a conflict's
  letters in `diff-deleted`, `?` dim. Targets are `Target::Change {
  group, path, dir }` (absolute path; a header's is the root with
  `dir`), so the two rows of one file are told apart and marks and the
  selection keep across reads.
- **Groups** (change [201](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/201-git-status-groups.md)):
  a header row is drawn as a section bar, a rounded band in
  `picker-group` under the selection, with the group's icon
  (`cod-warning`, `cod-check`, `cod-edit`, `cod-question`; none with
  icons off) and name in the group's color (`Conflicts` `diff-deleted`,
  `Staged` `diff-added`, `Changes` `diff-changed`, `Untracked` dim),
  then its count dim, and a `separator` line over it unless it is the
  first row shown; as a query's context row its name is dim. While the
  first row shown is inside a group whose header is scrolled above,
  that header is drawn pinned in the first row slot with a line under
  it (`Picker::pinned_header`), the selection kept out of that slot by
  every move and scroll; a click there selects the header
  (`Picker::row_in_slot`). `A-j` / `A-k` select the next / previous
  group, wrapping: its header, or with a query its first match, the
  header at the top of the list as far as the list allows. The hint row
  follows the selected row (`Picker::hints`): on a header with no row
  marked it shows `ret fold`, the group's one staging key (`A-u unstage
  all` on `Staged`, `A-s mark all resolved` on `Conflicts`, `A-s stage
  all` on the others), `A-j/A-k group`, `A-J/A-K file` and `A-p
  preview`. `A-J` / `A-K` select the next / previous file row,
  wrapping, skipping headers, folders and context rows, the row kept
  in view as `down` keeps it (change
  [234](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/234-picker-next-file.md)); a file in two
  groups is visited once per group.
- **Opening position**: closing the picker, by any way, keeps for its
  repository root the selected row's target and its offset from the
  top of the list (`StatusState::positions`, written in
  `close_status`, kept through a project switch, not in the session).
  The next `git_status` of that root selects the row through
  `ChangeTree::node_near` (the nearest folder above a gone file, else
  its group's header), a folded row through its shown folder, and
  scrolls it to the same offset as far as the list allows. A root with
  nothing kept, or with no such row, opens on the first file row. The
  query and marks are not kept; `space .` still restores them.
- **Folds**: `A-h` / `A-l` / `A-H` / `A-L` as in the outline, and
  `ret` on a folder or header row toggles its fold (with no rows
  marked). Folds are kept per repository root by group and folder path
  while Querion runs (`StatusState::folds`, kept through a project
  switch), so the read after a stage, `space .` and the next opening
  keep them; everything starts unfolded. A marked row folded away
  stays marked and counted.
- **Query**: empty, the tree with folds. Otherwise every file whose
  path relative to the root matches (`nucleo`, smart case; `%path:`
  words too, an unknown column matching nothing), with its folders and
  header as dim context rows, in tree order, folds ignored; the
  selection goes to the best match and moving skips context rows. The
  matched chars inside the name are drawn in `picker-match`. The count
  is matched files / file rows.
- **Open** (`ret`, `C-v`, `C-s`, as files): the files of the marked
  rows, else of the selected one, each once; a folder or header row
  stands for every file under it in its group. A file gone from the
  work tree is not opened (`deleted in the work tree`). The views
  opened show the file's changes (`git_diff_toggle` on), once the
  document arrives.
- **Stage** (`A-s`) and **unstage** (`A-u`) apply to the files of the
  marked rows, else of the selected one, each file once, a folder or
  header row standing for its files; on either row of an `MM` file
  they stage or unstage the file. `A-a` marks every row shown but
  context rows, so `A-a A-s` stages every file shown. The picker stays
  open; once written the status is read again and the tree built
  again, the query, folds and marks kept by target and the selection on
  its row, else on the nearest folder above it in its group, else its
  header. A file open
  with unsaved edits stages its text (066's blob write: `ls-files -s`,
  `hash-object -w --stdin --path`, `update-index --add --cacheinfo`
  with the entry's mode, stage 2's for a conflict), so staging matches
  what is shown. The other files go in one call with the paths on stdin
  (`--pathspec-from-file=- --pathspec-file-nul`): `git add` (changes,
  deletions, untracked files; a conflicted file is marked resolved);
  unstaging `git restore --staged` (a rename with its old path; a file
  not at `HEAD` is dropped from the index), or in a repository without
  commits `git rm --cached -f --quiet`. When that call fails each file
  is tried alone, so the message names the one failing: `cannot stage
  <path>: <first stderr line>`, else `staged N files` (`unstaged …`).
  Unstaging leaves out untracked files and files without staged
  changes; a conflicted file is not unstaged (`cannot unstage a
  conflicted file`). Writes run one at a time, in order; after each
  the open documents' bases are read again.
- **Preview**: `Preview::Diff { root, path, old, staged }`, read on the
  preview worker as `git diff --no-color --no-ext-diff -M [--cached] --
  <path> [<old>]`: staged on a `Staged` row (with a rename's old path),
  the work tree's on a `Conflicts` or `Changes` row; an `Untracked`
  row previews as a file, a folder or header row has none. The preview
  cache keeps a file and its staged and work tree diffs apart. At most
  `PREVIEW_BYTES` (`diff too large to preview`), none `no changes`.
  Drawn without line numbers, a third from the top at the first hunk:
  lines before it and `@@` lines dim, `+` lines in `diff-added`, `-`
  lines in `diff-deleted`. The cache is emptied each time the rows are
  read again.
- **Resume and history**: `space .` reads the status again, the tree
  of the rows read last shown until it answers, and puts back query,
  folds, selection and marks by target; queries are kept as
  `git-status`.
- **By glob**: `:git-add <glob>` and `:git-unstage <glob>` read
  `git status … -- ':(glob)<glob>'` in the root (`*` within a
  directory, `**` across) with `GIT_LITERAL_PATHSPECS=0`
  (`GLOB_ENV`; literal pathspecs take the magic as part of the path),
  then stage or unstage the matching files as above. `no changed file
  matches <glob>`; unstaging when none is staged: `no staged file
  matches <glob>`.

### Explorer status

Change [113](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/113-explorer-git-status.md)
([editing-model.md](editing-model.md#explorer)). While the explorer is
open, `Request::ExplorerGitStatus { explorer, generation, dir }` reads
the status of the repository holding the listed directory with the
same read as the status picker (`read_status`, a blocking job on the
status jobs). It is its own request, so it never replaces a pending
status picker or `:git-add` read. At most one explorer read runs; a
newer one waits in place of an older one. No repository and errors
log at `debug` and show no marks. Triggers: opening the explorer, a
move to a directory outside the repository shown, an explorer file
operation, a save in the repository, focus gained and a change in its
git dir ([watcher](#watcher)).

### Commit

Change [068](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/068-git-commit.md);
`git_commit.rs` in `querion-git` (args, parsing, the template),
`querion-editor` (commands, the message document) and the binary (jobs).
`git_commit` and `git_commit_amend` (`Scope::Global`, `space g c` /
`space g C` since change 114) ask for the message document of the focused document's
repository, else the working directory's
(`Request::GitCommitMessage { seq, at, amend, open }`, a blocking
job; only the newest answer, `Editor::git_commit_message`, is taken).

- **Refusals**: outside a repository `not a git repository`; nothing
  staged (`git diff --cached --name-status -z -M` empty) `nothing
  staged`, except while a merge, cherry-pick or revert waits
  (`MERGE_HEAD`, `CHERRY_PICK_HEAD` or `REVERT_HEAD` in the git dir);
  amending without commits (`rev-parse --verify --quiet HEAD` exits 1)
  `no commit to amend`. Amending with nothing staged is allowed: only
  the message changes.
- **Message document**: `<git dir>/COMMIT_EDITMSG`, git's own draft
  file, written by the job and opened in the focused view. Text: the
  draft, a blank line, then comment lines: `Committing on <branch>`
  (`Committing on a detached HEAD`), or `Amending <hash7>`, then
  `Staged:` and the staged files as `  M path` (`  R old -> new`), or
  `No staged changes`. The draft is, in order: non-comment text left in
  the file by an earlier attempt, unless it is the message of a commit
  `HEAD` pointed to lately (git leaves the last message there after
  every commit, from a terminal too, and `HEAD` may have moved since by
  a pull, checkout, reword or rebase): since change
  [206](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/206-commit-draft-leftover.md) the messages of
  the last 50 entries of `HEAD`'s reflog (`log -g --max-count=50
  --format=%B%x00 HEAD`) and `HEAD`'s own, which is the only one when
  the reflog is missing or unreadable (`core.logAllRefUpdates` off),
  all compared after stripping; a failed attempt's text matches no
  commit and stays; `<git dir>/MERGE_MSG` during a merge, cherry-pick or revert;
  `HEAD`'s message (`log -1 --format=%h%x00%B`) when amending; else
  empty. The comment prefix is `core.commentChar` (`#` unset); `auto`
  picks the first of `#;@!$%^&|:` no draft line starts with. A message
  document already open (its path in `open`) is not written again, only
  focused, keeping its text and prefix. It takes the language named
  `git-commit` when `languages.toml` has one, else its file's; the
  status line shows `commit` for its file name.
- **Refresh** (change 206): the comment block of an open message (its
  last heading line, `<prefix> Committing on …` or `<prefix> Amending
  …`, through the end, when every line below the heading is a comment
  or blank) is read again (`Request::GitCommitComments { seq, repo,
  comment, amend }`, a blocking job reading `HEAD`, the branch and the
  staged files as above; only the newest answer,
  `Editor::git_commit_comments`, is taken) when `git_commit` or
  `git_commit_amend` focuses it (amend switching the heading to
  `Amending <hash7>` and back), on a watcher event of its repository
  and wherever `Git::refresh_all` runs (focus, status writes, switch,
  pull, operations, a commit that failed). Not while its commit runs.
  The new block replaces the old one as one sealed revision (undo takes
  it back, selections map through it); text above it, comment lines
  there too, is never touched, a message without a heading or with
  text below it is left as it is, and the same block changes nothing.
  The draft itself is never rewritten. A message that read unmodified
  is saved right away and reads unmodified again: that save does not
  commit and leaves the status message as it was, unless a save of the
  document is asked before it finishes. A modified one stays modified.
- **Commit on save**: when the save of the message document finishes
  (`:write`, `:wq`, a save then `buffer_close`),
  `Editor::commit_saved` asks for `Request::GitCommit { repo, file,
  comment, amend }`. The job refuses while a file is conflicted (`git
  diff --name-only --diff-filter=U -z`): `resolve conflicts first:
  <path>`; a message of only comments and blank lines (stripped as
  `--cleanup=strip` does) gives `empty message, not committed` without
  running git. Otherwise `git -c core.commentChar=<prefix> commit
  --cleanup=strip -F <file> [--amend]`, the prefix passed so `auto`
  strips the lines written with it. Stdin is null, no time limit, only
  `GIT_TERMINAL_PROMPT=0` set (`COMMIT_ENV`), so hooks run in the
  user's locale; signing, hooks and identity come from the user's
  config. Stderr past 64 KiB is read and dropped (for every call), so
  a hook writing much is not stopped by a full pipe. The loader
  ([ui.md](ui.md#loader)) says `committing`.
- **Outcome**: committed, the document closes (kept if edited since the
  save) and the message says `committed <hash7> <subject>` (`log -1
  --format=%h%x00%s`); a failure keeps the document, says `commit
  failed: <first non-empty stderr line>` and logs the whole stderr at
  `warn`. Either way the open documents' bases and the git log are read
  again and the files checked against the disk, since git rewrites
  `COMMIT_EDITMSG` during a commit. Commits run one at a time; one asked
  for while one runs waits and is dropped when that one commits. A
  pending quit (`:wq` on the last view) waits for the commit and is
  cancelled when it fails. Closing the document without saving commits
  nothing; the file keeps the last saved draft.

### Reword

Change [198](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/198-git-log-reword.md); `reword.rs` in
`querion-git` (args, parsing, the template), `git_reword.rs` in
`querion-editor` (command, question, message document) and in the binary
(jobs, without a time limit). `git_log_reword` (`R` in the git log)
changes the message of the commit under the primary cursor
([editing-model.md](editing-model.md#git-log)), any commit `HEAD`
reaches.

- **Refusals**, when the message is asked for and again when it is
  saved: a merge, rebase, cherry-pick or revert stopped there `finish
  the <operation> first`; a push, pull or fetch running there `<cmd> is
  running`; when it is asked for, a commit `HEAD` does not reach
  (`merge-base --is-ancestor <id> HEAD`) `<hash7> is not on the current
  branch`; when it is saved, `HEAD` or its branch other than when the
  message opened (`RewordHead`) `the branch moved, reword again`.
- **Pushed commits**: a remote branch that contains the commit
  (`for-each-ref --count=1 --contains=<id> refs/remotes`) asks
  `<hash7> is already pushed; rewrite it? (y/n)`
  (`PromptKind::GitReword`) before the message opens; `y` asks again
  with `confirmed`.
- **Message document**: `<git dir>/REWORD_EDITMSG`, so the draft in
  `COMMIT_EDITMSG` is kept; the commit's message in UTF-8, a blank line,
  `Rewording <hash7> on <branch>` (`on a detached HEAD`) and, for an
  older commit, `<n> later commits get new ids` as comment lines;
  prefix and language as a [commit](#commit)'s; the status line shows
  `reword`. One already open in the repository is shown as it is,
  `already rewording <hash7>` when it is another commit's. A document
  on the file left from before (opened by hand) is closed first;
  modified, it refuses: `save or close REWORD_EDITMSG first`.
- **Reword on save** (`Request::GitReword`, one job at a time): only
  comments and blank lines `empty message, not reworded`; the commit's
  message after stripping `message unchanged`; neither runs anything.
  - `HEAD`: `git -c core.commentChar=<prefix> -c
    i18n.commitEncoding=UTF-8 commit --amend --only --allow-empty
    --cleanup=strip -F <file>` with `COMMIT_ENV`: hooks, signing and
    identity as any commit. `--only` without paths leaves the staged
    changes out; git refuses to amend an empty commit without
    `--allow-empty`.
  - An older commit: it and the commits of `rev-list --reverse
    --topo-order --ancestry-path <id>..HEAD`, read with `cat-file
    --batch` (256 a call), are written again parents first, each with
    `git -c i18n.commitEncoding=<its encoding> commit-tree [-S] <tree>
    -p <parents>`: the message on stdin (the later commits' raw bytes),
    the author in `GIT_AUTHOR_*`, the committer the user, `-S` when
    `commit.gpgSign` is true (`commit-tree` does not read it), parents
    mapped when rewritten. Then `update-ref -m "reword: <subject>"
    <branch> <new> <old>` (`--no-deref HEAD` detached), which fails when
    the branch moved meanwhile. Trees do not change, so work tree, index
    and staged changes stay. No hooks run. About 3 ms a commit (500 in
    1.5 s in the dev container).
- **Outcome**: the document closes (edited since the save, it stays
  and goes on rewording the new commit), `reworded <hash7> <subject>`,
  with later commits `reworded <hash7>, <n> commits rewritten` (`n`
  counts the reworded one); a failure keeps it, `reword failed: <first
  stderr line>`, the whole stderr at `warn`. Then bases, log and files
  are read again as after a commit; the log's cursors go to what their
  commits became (`Editor::move_log_commits`). Quitting and project
  switches wait for it as for a commit. The loader says `rewording`.

### Push, pull and fetch

Change [069](../plans/glyph/069-git-sync.md);
`sync.rs` in `querion-git` (args, stderr parsing, prompt kinds),
`git_sync.rs` in `querion-editor` (commands, questions, the remotes
picker) and in the binary (jobs), `askpass.rs` in the binary.
`git_push`, `git_pull`, `git_fetch` (`Scope::Global`, `space g P` /
`space g p` / `space g f` since change 114; `git_cancel` `space g x`) ask for `Request::GitSync { job, command, at, remote,
modified }` in the focused document's repository, else the working
directory's; the loader ([ui.md](ui.md#loader)) says `git <cmd>`.
`git_cancel` stops every
running sync (`nothing to cancel` without one).

- **One per repository**: a second sync of a repository while one runs
  ends with `<cmd> is running`, naming the running one. Syncs of
  different repositories run side by side.
- **Branch and upstream**: `symbolic-ref --quiet --short HEAD`, then
  `for-each-ref --format=%(refname)%00%(upstream:short)%00%(upstream:remotename)
  refs/heads/`, the branch's own line taken (the pattern also matches
  `refs/heads/<branch>/…`). Detached `HEAD`: pull and push end with
  `not on a branch`; fetch fetches every remote.
- **Fetch**: `git fetch --prune --progress <remote>` with the upstream's
  remote, else `--all`; ends `fetched`.
- **Pull**: refused with `save or close modified files first` when a
  modified document lies in the repository (`modified` holds their
  paths), and with `no upstream for <branch>` without an upstream.
  `git pull --no-rebase --ff-only --progress`: `--no-rebase` so a
  configured `pull.rebase` cannot turn it into a rebase. `Not possible
  to fast-forward` gives `cannot fast-forward: the branch and
  <upstream> diverged`; nothing moves. Success counts `rev-list --count
  <old>..<new>`: `pulled N commits`, `pulled 1 commit`, or `already up
  to date`.
- **Push**: with an upstream `git push --progress` (where it goes is the
  user's `push.default`), ending `pushed to <upstream>`, or `already up
  to date` on `Everything up-to-date`. Without one the remotes are read
  (`config --get-regexp ^remote\..*\.url$`, config order, first URL of
  each): none `no remote to push to`; one is used at once; several open
  the remotes picker (`PickerKind::Remotes { root, branch }`, rows the
  name matched and the URL `Dim`, `ret push` alone in its action table,
  no preview, not resumed). Then `git push --progress --set-upstream
  <remote> <branch>`, ending `pushed to <remote>/<branch>`. A `!
  [rejected]` ref line with `(fetch first)` or `(non-fast-forward)`
  gives `push rejected: pull first`. No force push.
- **Running**: `git` in its own process group (added to the groups
  killed on quit), stdin and stdout null, no time limit, `SYNC_ENV`:
  `GIT_TERMINAL_PROMPT=0` and `LC_ALL=C` (the parsing reads git's
  English; hooks run in that locale too), Git LFS as configured.
  Stderr is read as it comes; segments end in `\r` (progress) or `\n`
  (lines, at most 1 000 of 1 KiB kept). The newest `<Phase>: NN% (`
  segment, `remote: ` cut, shows in the loader as `git <cmd>: <phase>
  NN%` at most every 100 ms, whatever keys are typed (change
  [192](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/192-activity-loader.md)). A failure says `<cmd> failed: <line>`: the first `fatal:`,
  `error:` or `!` line with that prefix cut, else the first line that
  is no progress, `hint:` or `remote:`; all lines are logged at `warn`.
- **Cancel**: `git_cancel`, or `C-c` in a question, marks the job
  cancelled and kills its process group (git, ssh and a waiting
  helper); it ends `<cmd> cancelled`. A job cancelled before its git
  starts runs none.
- **After**: whatever the outcome, the open documents' bases and the
  git log are read again and the files checked against the disk, so
  pulled files reload as on focus gain ([files.md](files.md#changes-on-disk)).

**Askpass.** Credential helpers run first, as always, so stored
credentials prompt nothing. When git or ssh still asks, Querion answers:

- Each git run gets a socket `askpass-<pid>-<n>` (mode `0600`) in
  `$XDG_RUNTIME_DIR/querion`, else `<temp dir>/querion-<uid>` (made `0700`,
  refused when it is no directory of this user), removed when the run
  ends. The environment has `GIT_ASKPASS` and `SSH_ASKPASS` set to
  Querion's own path (`current_exe`), `SSH_ASKPASS_REQUIRE=force` and
  `QUERION_ASKPASS=<socket>`. Without the directory nothing can be
  asked (logged) and a prompt fails as `terminal prompts disabled`.
- **Helper mode**: `querion` started with `QUERION_ASKPASS` set, before
  anything else in `main`, connects, writes its first argument (the
  prompt), shuts its write side and reads one byte: `1` and the
  answer, which it prints with a line break and exits 0, or `0`
  (refused), exit 1. It opens no window and reads no config. A helper
  whose socket is gone exits 1.
- **Server**: a thread per run accepts helpers one at a time; a peer of
  another user (`SO_PEERCRED`) is dropped unanswered. The prompt (at
  most 4 KiB, 5 s to send it) goes to the editor as
  `Editor::git_sync_ask(job, ask, prompt)`; the answer comes back as
  `Request::GitSyncAnswer { ask, answer }`. A run that ends refuses
  its waiting question.
- **Questions**: one at a time in the minibuffer, opened at once or when
  the open prompt, picker or explorer closes; one taken over by another
  prompt or a picker goes back first in line, and while another window
  shows one the next waits. A prompt naming a
  password, passphrase, PIN or token (by word) is `PromptKind::Secret`,
  else `PromptKind::Answer` (a username, ssh's host-key `yes/no`). `ret`
  answers, `esc` refuses (git then fails with its own message), `C-c`
  refuses and cancels the job. A job that ends closes its question.
- **Secrets**: a secret prompt draws a lock (`cod-lock`, `[hidden]`
  with `icons = false`) before its label and nothing of what is
  typed, as a terminal does; the caret stays after the label. Its text
  goes in no history or register; it reserves 256 bytes so typing does
  not move it, and its text, the `Answer` the request carries
  (`Debug` shows `Answer(..)`) and the bytes sent are overwritten with
  zeros when dropped. Best effort: a move of a `String` can leave a
  copy.
- `SSH_ASKPASS_REQUIRE` needs OpenSSH 8.4 or newer; an older ssh
  without a terminal uses the askpass program only when `DISPLAY` is
  set.

### Branches

Change [070](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/070-git-branches.md);
`branch.rs` in `querion-git`, `git_branch.rs` in `querion-editor`
(commands, the switch picker, the head of each document) and in the
binary (jobs). `git_switch` and `git_branch_create`
(`Scope::Global`, `space g b` / `space g B` since change 114) work in the focused document's
repository, else the working directory's. The jobs run `git` without
a time limit, `git switch` with `WRITE_ENV` (it takes `index.lock`).

- **Refusals**: outside a repository `not a git repository`; while a
  push, pull or fetch runs in it `<cmd> is running` (the sync jobs'
  busy roots, read, not held); a switch while a modified document lies
  in the repository `save or close modified files first`, checked when
  the refs are read and again when one is chosen. Creating keeps local
  changes and unsaved text, as `git switch -c` does.
- **Switch picker**: `Request::GitSwitchRefs { seq, at, modified }`
  reads `REFS_ARGS` (059's `for-each-ref` and parser); only the newest
  answer is taken (`Editor::git_switch_refs`). The refs picker opens as
  `PickerKind::Refs { mode: RefsMode::Switch { root, commit: None } }` with 059's
  cells, the current branch left out, newest first; its action table
  is `ret switch` alone. Nothing else to switch to: `no other branch or
  tag`. `space .` reads the refs again into the resumed picker. The log's
  own modes are `RefsMode::Jump` and `RefsMode::Filter`.
- **Switch** (`Request::GitSwitch { root, to, modified }`, the loader
  says `switching to <name>`): a local branch `git switch --no-guess
  <name>`; a remote branch is split into remote and branch at the
  longest configured remote name it starts with (`config
  --get-regexp`), else its first `/`, then `git switch --no-guess
  <branch>` when `show-ref --verify --quiet refs/heads/<branch>` finds
  a local one, else `git switch --no-guess -c <branch> --track
  refs/remotes/<remote>/<branch>`; a tag `git switch --no-guess
  --detach refs/tags/<tag>`; a commit (`SwitchRef::Commit`,
  `SwitchTo::Commit`) `git switch --no-guess --detach <id>`, named by
  its short hash. `--no-guess` so a missing local branch
  is never made by git's guess. A local branch that is the one
  `symbolic-ref --quiet --short HEAD` names (a remote branch whose
  local one is checked out) runs nothing: `already on <name>`
  (change [199](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/199-git-log-switch.md)). Success:
  `switched to <name>`; failure
  (local changes in the way included): `cannot switch: <line>`, the
  first `error:` or `fatal:` line with its prefix cut, else the first,
  the whole stderr logged at `warn`.
- **Create**: a plain prompt `new branch: ` (`PromptKind::Branch`, no
  history, input trimmed, empty does nothing), then
  `Request::GitBranchCreate { at, name }`: a name starting with `-`, or
  one `git check-ref-format --branch <name>` refuses or prints back
  changed (`@{-1}` is expanded) gives `not a valid branch name`; an
  existing branch `branch <name> exists`; else `git switch --no-guess
  -c <name>`, `created and switched to <name>`.
- **From the git log** (change
  [199](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/199-git-log-switch.md)): `git_log_switch`
  (`c` in `[git-log]`) takes the refs of the commit under the primary
  cursor of the focused log view (`Commit::refs` without its `Head`
  refs, so without the current branch, and without remote `HEAD`s),
  each with the date and upstream counts the load's refs give it.
  Outside the log's view `not in the git log`; a modified document in
  the repository `save or close modified files first` at once. One ref
  is switched to (`Request::GitSwitch`, as above). Several open the
  refs picker as `RefsMode::Switch { root, commit: Some(id) }` over
  them; a resume reads the refs again and keeps those at `commit`. None
  asks `detach HEAD at <hash7>? (y/n)` (`PromptKind::GitDetach { root,
  id }`): `y` switches to `SwitchRef::Commit(id)`, any other key does
  nothing. A row with only the current branch says `already on
  <branch>`, one with only a detached `HEAD` `already at <hash7>`. The
  refs are those of the load: a branch moved since is switched to
  where it is now. The reload after the switch keeps each view on its
  commit ([editing-model.md](editing-model.md#git-log)).
- **After** a switch or create, failed or not: the open documents'
  bases and heads and the git log are read again and the files checked
  against the disk, so files of the other branch reload and files gone
  show `deleted on disk` ([files.md](files.md#changes-on-disk)).
- **Head**: each refresh of a repository also runs
  `symbolic-ref --quiet --short HEAD` and `rev-parse --verify --quiet
  --short=7 HEAD`: a branch with a commit is `Head::Branch`, a branch
  without one `Head::Unborn`, a commit without a branch
  `Head::Detached`. `Editor::set_git_head` keeps the newest refresh's
  per document; `Editor::git_head_label` gives the status line's text
  ([ui.md](ui.md#component-trait), `StatusBar`).
- **Project head** (change
  [176](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/176-dashboard-current-project.md)): the
  dashboard's branch does not depend on open documents.
  `Request::ProjectHead { seq, root }` runs `discover_in(root)` and,
  in a repository, the two head calls at its root
  (`read_project_head`), answering `(Repo, Option<Head>)` or `None` to
  `Editor::set_project_head`. Asked when a dashboard shows, when the
  root changes under one, on every `Git::refresh_all` (focus gained,
  after a switch, commit, sync, operation or index write, watcher
  overflow) and on a change in the project's git dir, only while a
  window shows a dashboard. A missing `git` goes through the one
  `git not found` message; any other failure logs at `debug` and shows
  no branch.

### Conflicts

Change [071](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/071-git-conflicts.md);
`operation.rs` in `querion-git` (operation state, continue and abort
lines), `git_conflict.rs` in `querion-editor` (parser, commands, resolve
on save) and in the binary (continue and abort jobs). Starting a merge
or rebase is not in Querion: the conflicts come from outside.

- **Unmerged files and operation**: each refresh of a repository also
  runs `CONFLICTED_ARGS` (`diff --name-only --diff-filter=U -z`) and
  reads the git dir: `rebase-merge/` (step
  from `msgnum` / `end`) or `rebase-apply/` without `applying` (step
  from `next` / `last`; `applying` is `git am`) is a rebase, else
  `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`
  (`querion_git::read_operation`; a rebase wins over the heads its
  stopped pick leaves). `Editor::set_git_merge(document, refresh,
  operation, unmerged)` keeps the newest per document, `unmerged` the
  path git knows the file by. The watcher already sees these files and
  directories (the git dir is watched, not recursively).
- **Parsing** (`git_conflict::parse`): only for a document whose file
  is unmerged, once per edited version (`Document::sync_conflicts`
  from `take_requests`; a line scan, so the whole document is parsed
  again, not the edited region). Markers are git's at a line start,
  `MARKER_SIZE` 7 chars then a space, a line break or the end:
  `<<<<<<<`, an optional `|||||||` (diff3, zdiff3), `=======`,
  `>>>>>>>`; the text after the marker is its label. A marker out of
  order or a region left open is plain text; a `<<<<<<<` inside a
  region starts a new one there. `Conflict { whole, ours, base,
  theirs, labels }` in lines; `conflicts_in(conflicts, lines)` takes
  those on drawn lines.
- **Commands** (`Scope::Text`; since change 114 `] x` / `[ x`,
  `space g o` `t` `O` `T` `m`, [keymap.md](../keymap.md#git-space-g)), on the conflicts the
  selections touch, parsed from the text at the time:
  `git_conflict_next` and `_prev` (count, jump list, as the hunk
  motions; `no next conflict`, `no previous conflict`);
  `git_conflict_ours`, `_theirs`, `_base`, `_both` (ours, then
  theirs), `_both_reverse` (theirs, then ours): each conflict, marker
  lines included, is replaced by the kept lines in one transaction and
  the kept lines selected (an empty side leaves a cursor), message
  `resolved N conflicts, M left`. A touched conflict without a base
  stops `_base` with `no base in this conflict` before anything
  changes. Not unmerged or no markers: `no conflicts`; none touched:
  `no conflict here`. The whole file: `%` first.
- **Resolved on save**: after a save of an unmerged document that is
  not modified again since (`Editor::conflict_saved`), no conflict left
  stages the file, `GitStageFiles` with `resolve: Some(<name>)` (`git
  add` of the path, 067's job): `<name> resolved`, or `cannot mark
  <name> resolved: <line>`; then bases and an open status picker are
  read again. Markers left: `<name>: N conflicts left`, nothing staged.
- **Continue** (`git_continue`, `space g ret`, `Request::GitOperation { step:
  Continue, at, modified }`): refusals as for branches (not a
  repository, a sync running); nothing stopped `no merge, rebase,
  cherry-pick or revert in progress`; a conflicted file left `resolve
  conflicts first: <path>`. A merge, cherry-pick or revert opens the
  commit message document of 068 (its draft is `MERGE_MSG`); a rebase
  refuses a modified document in the repository, then runs `git rebase
  --continue` untimed with `REBASE_ENV` (`GIT_EDITOR=true`,
  `GIT_SEQUENCE_EDITOR=true`: each commit keeps its message). After it:
  no rebase left `rebase finished`; conflicted files `rebase stopped: N
  conflicted files`; else (an `edit` step, an error) `rebase stopped:
  <line>`, stderr logged at `warn`.
- **Abort** (`git_abort`, `space g A`): `CheckAbort` refuses a modified document
  in the repository (`save or close modified files first`), else the
  prompt `abort the <merge>? (y/n)` (`PromptKind::GitAbort`: `y`
  aborts, any other key says `not aborted`); then `Abort`, checked
  again, runs `git <op> --abort` with `WRITE_ENV`: `<op> aborted` or
  `cannot abort the <op>: <line>`.
- **After** a rebase step or an abort: bases, heads, the git log and
  the files are read again, as after a switch, so rewritten files
  reload.
- **Drawn** ([ui.md](ui.md#gutter)): side backgrounds, dimmed marker
  lines with a `ours` / `base` / `theirs` badge, a `conflict` bar in the
  diff column, scrollbar ticks, the operation in the status line.

### Inline changes

Change [065](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/065-inline-changes.md), in
`git_diff.rs`. **`git_diff_toggle`** (`Scope::Text`, `space g d`
since change 114, `Editor::toggle_changes(view)`) shows or hides the changes of
the focused view's document in that view: `changes shown` /
`changes hidden`, `not a git file` without `Changes`. The state is
per view and per document shown in it (`View::changes_shown`, a map
from each document the view shows changes for to its `ChangesBase`,
carried by `Editor::put` when the view switches documents; change
[208](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/208-inline-changes-per-document.md)): going to
another file and back by any way shows the changes again, a file gone
to keeps its own setting, and a closed document leaves every view's
map. Empty when a view, split or window opens, not kept in sessions;
the gutter signs stay either way.

- **Base** (change
  [209](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/209-inline-changes-against-index.md)):
  `ChangesBase::Head` or `Index`, `View::changes_base()`. The toggle
  hides a shown document whatever its base, else shows it against
  `HEAD`. The status picker opens a file from a `Changes` row against
  the index, as that row's preview diffs it; from `Staged`,
  `Conflicts` and `Untracked`, against `HEAD`. A folder or header row
  gives its group's base to every file under it; a file in two opened
  rows takes the first one's. Against the index the view shows
  `Changes::unstaged` (hunks of the text against the index, all
  `Stage::Unstaged`, words against the index text; `hunks` itself when
  index and `HEAD` are one blob, empty without an index side, so a
  conflict shows no old rows); `Changes::shown(base)` and
  `shown_in(base, lines)` pick the list. `Changes::map` moves both lists
  alike. The base sets the old rows, the new lines' backgrounds and
  words in the pane and the gutter's old marks; the gutter's signs,
  the scrollbar ticks and the hunk commands stay on the hunks against
  `HEAD`.

- **Old rows**: `Editor::sync_change_blocks` (run by `take_requests`
  and the toggle) gives each showing view, as `BlockSource::GitDiff`,
  one block per hunk against its base with lines in the base (changed
  and deleted): those base lines, line breaks removed, above its first
  current line (a deletion: above the line after it). Blocks are built
  again when the changes are replaced, the document version moves (the
  hunks moved through an edit), the view's base changes or the base's
  tree arrives; rows of hunks an edit left alone come from a cache per
  document and base (`GitState::old`, one `OldSide` each) keyed by
  their base lines. Rows have the `Role::Diff { mark: Old, staged }`
  background and the syntax colors of the base text.
- **Base highlighting**: while a view shows changes, the document's
  text of that base (`HEAD` or index) is parsed once per base
  generation with the document's grammar (`Request::ParseBase { side
  }`, a one-per-document-and-side queue in the binary,
  `Editor::base_parse_result`); none without syntax or past the
  whole-file limit, and lines over the highlight line limit stay plain.
  Until the tree arrives the rows are plain.
- **Changed words**: `Changes::compute` gives a changed hunk with as
  many old as new lines, at most `WORD_DIFF_LINES` (50), its `Words`:
  each old line against its new line by `querion_core::diff::words`
  (similar's word diff, words and whitespace runs as tokens), runs of
  chars per line. An edit touching the hunk drops them (`Hunk::new`)
  until the next result; other hunks get none.
- **Drawing**: see [ui.md](ui.md#gutter) and the panes there. Staged
  hunks draw their backgrounds at half alpha.

### Commit files

Change [200](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/200-git-log-commit-files.md),
`querion_editor::git_commit_files` and the binary's
`git_commit_files.rs` (run as git log jobs). **`git_log_files`**
(`Scope::Global`, `d` in `[git-log]`) takes the commit under the
primary cursor of the focused log view (`not in the git log` outside
it) and asks `Request::GitCommitFiles { seq, root, id, parent }`,
`parent` its first parent, none for a root commit; only the newest
answer is taken, in the window that asked.

- **Read**: `querion_git::commit_files_args` ([Calls](#calls)): against
  the first parent named, so a merge lists what it brought into its
  first parent (`diff-tree --first-parent` alone lists nothing for a
  merge without `-m`), a root commit against the empty tree.
  `parse_commit_files` reads the `--raw` records (modes, blobs, the
  status letter, a rename's or copy's two paths), then as many
  `--numstat` records in the same order, each checked against its raw
  record's paths; `-` counts for a binary file. A submodule's side has
  no blob. Anything else gives `git diff-tree gave unreadable output`;
  none changed: `no changed files`. A commit of 20 000 added files
  (git 2.56, 2026-11-25) takes about 335 ms and 2.5 MB, so the picker
  reads every file, under the 16 MiB answer limit (about 120 000).
- **Picker**: `PickerKind::CommitFiles { root, id, title }`, its title
  `<hash7> <subject>`. Its rows are a tree since change
  [207](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/207-commit-files-tree.md), the status
  picker's `ChangeTree` under no header (a node's group is `None`):
  the files under their folders, folders before files, each by name, a
  folder whose only child is one folder one row; a renamed or copied
  file under its new path, a deleted one under its old path. A row is
  guides, fold marker, icon and name, then a rename's or copy's old
  path dim, then `+a −d` dim (`-` for a binary file), then the letter
  right-aligned (`A` in `diff-added`, `M`, `R`, `C`, `T` in
  `diff-changed`, `D` in `diff-deleted`, as the status picker). A
  folder row shows `+a −d` summed over the files under it, binary files
  left out, `-` for a folder of binary files only; folded, it keeps its
  sums. Targets: `Target::CommitFile` on a file, `Target::CommitDir {
  path }` (absolute) on a folder. `ret` on a folder toggles its fold,
  on a file opens it; `A-h` / `A-l` / `A-H` / `A-L` fold and `A-J` /
  `A-K` step file to file as in the status picker; no marks. A query matches each file's path, `old ->
  new` for a rename or copy (`nucleo`, smart case, `%path:` words), its
  folders shown as dim context rows in tree order, folds ignored; the
  count is matched files / files. It opens on the first file row no
  fold hides. Folds are kept per repository root by folder path while
  Querion runs, through a project switch, not in the session, written
  when the picker closes. `space .` resumes over the same tree with its
  query, folds and selection; queries are kept as `commit-files`. For
  the 20 000 files of the commit measured above (spread over 2 000
  folders, release build, 2026-11-27) building the tree takes about
  50 ms, its rows and items about 35 ms more, a query about 17 ms.
- **Preview**: `Preview::Commit { root, path, at, blob }` of the
  version that opens, read on the preview worker by the same blob read
  as opening, at most `PREVIEW_BYTES` (`file too large to preview`),
  `not text` otherwise, colored by the path's grammar; kept apart from
  the file and its diffs (`Kept::Commit` in the preview cache). Title
  `<path> @ <hash7>`. A folder row has none.
- **Document**: `Request::GitCommitFile` reads the version that opens
  (the commit's; a deleted file's at the parent) and the parent's (the
  old path of a rename), one batch-check and one filtered read each,
  by the [text rules](#text-rules): not text, or past
  `WHOLE_FILE_LIMIT`, says `<path> is not text at <hash7>` and opens
  nothing. Otherwise a generated document (`ReadOnly::Generated`,
  no path, kept out of sessions and recovery) named `<path> @
  <hash7>` (`@ <parent7>` for a deleted file) opens in the focused
  view, its language and syntax from the path, no language server
  (`Document::commit_file` holds root, commit and path; one already
  open is focused instead).
- **Changes**: the document's base is the parent's version as the
  `HEAD` side and no index side (none at all for an added file, so
  every line is added; no base for a deleted file, which shows the
  parent's version). The diff, gutter signs, scrollbar marks, hunk
  motions and `git_diff_toggle`'s old rows work as for a file; every
  hunk is unstaged. The document has no repository, so no refresh or
  watcher event replaces the base. Staging, unstaging and reverting
  refuse with `the file is read-only: generated`.

### Diff measurements

`make bench ARGS="--bench git_diff"` (2026-11-13, dev container),
`diff::lines` of generated Rust-like lines against a copy with one
line changed, with every tenth line changed and every 37th removed,
and against itself:

| Text | One change | Many changes | No change |
|---|---|---|---|
| 1 MiB | 0.17 ms | 10 ms | 0.18 ms |
| 256 MiB (whole-file limit) | 66 ms | 3.5 s | 78 ms |

`slide_past_edge_*` (change
[233](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/233-diff-trim-slide-edge.md), 2026-12-01, load
about 6 of 20 cores): one changed line, 10 lines, then a run of 300
equal lines with one removed, whose hunk slides past the trimmed edge.
Growing that end's context to 512 lines and diffing again takes 1 MiB
from 0.19 ms (wrong hunk) to 0.37 ms and leaves 256 MiB at 72 ms;
diffing that end untrimmed took 5 to 10 ms and 3.5 s.

Lines equal at both ends, but for 128 kept for the slider heuristic,
are compared as bytes chunk by chunk before anything is interned;
without that, the 256 MiB text against itself took 13 s. The worst
case holds one worker for seconds while the hunks moved through edits
stay shown, so there is no size cap.

`words_1000_lines` (2026-11-14): `diff::words` of 1000 line pairs of
about 80 chars with three words changed each takes about 3.5 ms
(`similar` 3.2.1; 3.6 ms on 2.7.0), so the at most 50 line pairs of a
hunk take well under a millisecond.

## Watcher

One inotify instance (`rustix::fs::inotify`), read as `smol::Async` on
the worker executor, no thread of its own. The watcher is generic
(directories in, debounced changed paths per key out). Per repository
with an open document, for the open git log's repository (a change
there refreshes the log) and since change
[113](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/113-explorer-git-status.md) for the repository
whose state the open explorer shows (a change there reads its status
again), and since change
[176](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/176-dashboard-current-project.md) for the
project's repository while a dashboard shows its branch (a change
there reads its `HEAD` again), and since change
[206](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/206-commit-draft-leftover.md) for the open
commit message's repository, whose file lives in the git dir (a change
there reads its comment block again), it watches the git dir (`HEAD`, `index`,
`MERGE_HEAD` and the other operation files), the common dir when it
differs (`packed-refs`) and every directory under `refs/`, a watch
added for each directory made later. Changes to `*.lock`, `objects`
and `logs` are ignored: git writes `<name>.lock` and renames it, so the
rename is the change. Changes of one repository within 200 ms come out
together and start one refresh; `IN_Q_OVERFLOW` refreshes every
repository. Two worktrees sharing a common dir share its watches.
Watches go when the repository has no open document, git log,
explorer, dashboard or commit message left. A watch that
fails (`ENOSPC` past `fs.inotify.max_user_watches`, a file system
without inotify) logs at `warn` once and that repository falls back to
the other triggers.

## Missing git

The first call that finds no `git` shows `git not found: no git
changes are shown` once per run and logs it at `warn`; no further call
is made until restart. Any other failure logs at `warn` with stderr's
first line, and the document keeps the base it has.

## Log and graph

Change 058; run by the git log view (change
[059](../plans/glyph/059-git-log-view.md), [Calls](#calls)).

### Log format

`log_args(order, scope)`: `git log --topo-order` (or `--date-order`)
`-z --no-show-signature --no-color --decorate=full
--format=%H%x1f%P%x1f%D%x1f%an%x1f%at%x1f%s`, then `--exclude=refs/stash
--all --` or `--end-of-options <ref> --`. Records end in NUL, fields
are split by the unit separator; a subject holding one keeps it (the
last field takes the rest). `LogReader` takes stdout in chunks cut
anywhere; a record with fewer fields, a bad id or time is skipped and
counted (`skipped()`), for the caller to log. Author and subject are
read lossily as UTF-8.

`%D` with `--decorate=full` names refs in full, so `feature/x` (local)
and `origin/x` (remote) are told apart: `HEAD -> refs/heads/main` is
`Ref { Head, "main" }`, a detached `HEAD` is `Ref { Head, "HEAD" }`,
`refs/heads/`, `refs/remotes/` and `tag: refs/tags/` give `Local`,
`Remote` and `Tag` with the prefix dropped; other refs (notes, pull
request refs) are left out. Ref names hold no space, so `, ` splits
them.

`HEAD_CHAIN_ARGS` is `git rev-list --first-parent HEAD --`, read with
`IdReader`, a line per id.

### Layout

`Graph::new(head_chain)`, `push(&[Commit]) -> Vec<Row>`, `finish()`.
A row has the dot's `lane` and `color`, its `kind` (`Head` over
`Merge` over `Normal`), `segments` and `cuts`. A segment runs from the
top of the row at `from_lane` to its middle at `to_lane` (`Top`), from
the middle to the bottom (`Bottom`) or straight through (`Through`);
equal lanes draw straight, others as an S-curve. Rows come out in log
order and are final when returned, but `push` holds the last `UP_ROWS`
(2) back, since a cut line may still come back in them; `finish` ends
the log and returns them.

1. A lane holds the id of the commit it waits for. A commit takes the
   leftmost lane waiting for it; the others waiting curve into it and
   free.
2. Its first parent takes over its lane. Each other parent joins the
   lane already waiting for it (a curve from the dot), else forks to
   the leftmost free lane, else is cut at once (below).
3. Lane 0 is the trunk: the first-parent chain of `HEAD`. It is kept
   free until the chain's first commit in the log, which lands there;
   from there first parents keep the chain in lane 0, so only that
   first id of the chain is used, and the set is dropped. After the
   trunk's root, lane 0 is free for others. With no `HEAD`, no lane is
   kept.
4. A lane's color index is fixed where it starts: 0 for the trunk and
   for `HEAD`; at another tip from the name of its first local branch,
   else of its first ref (FNV-1a), else from the lane number, as 1 to
   7; a fork from its lane number. First parents keep it. 059 maps the
   8 indices to theme colors.
5. A free lane is taken leftmost, one without a cut arrow in the row
   above first, so a new line does not start under an arrow.

### Cuts

- A lane passing `CUT_ROWS` (64) rows without its commit is cut: its
  line ends in the middle of that row with a `Down` arrow, and the
  lane is free.
- A fork past `LANE_CAP` (12) lanes, or toward a commit a cut line
  already waits for, is cut at once: a `Down` arrow at the dot.
- A dot with no free lane frees one: the line of the row above with
  the fewest edges ending there that waited longest is cut in that row
  (the trunk never), so no row uses more than 12 lanes.
- A cut line comes back `UP_ROWS` rows above its commit with an `Up`
  arrow, in the dot's lane or the leftmost one free in those rows, and
  runs into the dot. With no such lane (or a cut less than 3 rows
  above), the `Up` arrow is drawn in the commit's row at the dot.
- Lines still waiting at `finish` end with `Fade` in the last row:
  their commit is not in the log.

### Ancestry

`ancestors(row) -> RowSet` holds the row and every row it reaches
through any parent, among the rows laid out, in one pass down the
rows (a parent is always below its child). Each segment and cut
carries an `Edge`: the edges from one row, or a join of two when a
parent joins a lane already waiting for it, so `contains_edge` tells
exactly whether a line carries an edge from the set, also below a
join. Parents are resolved to rows as they arrive, from the edges the
lanes carry, so no id map is kept.

### Measurements

`make bench ARGS="--bench git_graph"`, a generated history of 1 000 000
commits (a trunk with up to 8 feature branches at a time, one in 50
long-lived, merged back), in batches of 2 000 (2026-11-13, dev
container):

| What | Result |
|---|---|
| Whole layout | 0.84 s (0.84 µs per commit) |
| One batch of 2 000 at the middle | 1.1 ms |
| `ancestors` of the first row | 3.4 ms |
| Rows | 128.5 MiB (about 10 segments per row, 10 lanes at most) |
| Rows and graph resident | 166 MiB |

Segments stay stored per row: the plan's risk of hundreds of MiB, which
would have meant storing lanes per row and deriving segments when
drawn, did not show. Rows leave the graph with their vectors shrunk to
fit (175 MiB before).

## Known limits

- A slow smudge filter of `.gitattributes` hits the 5 s timeout and
  that refresh is lost.
- A changed `.gitattributes` or `core.autocrlf` does not re-read sides
  whose blob did not change; reopening the file does.
- A file renamed in the index reads as added (`HEAD:<path>` is missing
  for the new name) until status lands.
- Many repositories (submodules) start one process each per focus
  gain.
- A repository with thousands of ref directories uses one watch each;
  past the user's limit the fallback applies.
- A line cut toward a commit that never comes (filtered or missing)
  keeps its `Down` arrow; only lines still open at the end fade.
- A log of one ref that holds no commit of `HEAD`'s chain leaves lane
  0 empty.
- When a dot frees a lane, it sits right under the arrow of the line
  cut there.
- A clean filter that rewrites more than line endings (a formatter in
  `.gitattributes`) stages a blob other than the text shown; the
  difference then shows as unstaged.
- Staging checks the index entry, not `HEAD`: unstaging right after a
  commit from a terminal, before the refresh lands, puts back the old
  `HEAD` lines.
- A change staged and then undone in the work tree, where the text
  equals `HEAD` again, shows no hunk and cannot be unstaged by hunk.
- A hunk moved through an edit that touches it becomes `Unstaged`
  until the next diff, even when the hunk was staged.
- The status picker reads the whole status before it opens; a work
  tree with huge untracked trees can take long and hit the 5 s timeout
  (`cannot read the git status: git timed out`).
- Staging many files with an open modified document among them is one
  `git add` plus one blob write per document.
- A sync's hooks (`pre-push`) run with `LC_ALL=C`, which the stderr
  parsing needs.
- A question waits while a picker or the explorer is open; git waits
  with it.
- Rewording an older commit runs no `commit-msg` or `post-rewrite`
  hook, drops the signatures of the commits after it unless
  `commit.gpgSign` is on, and the `mergetag` header of merged signed
  tags. A later commit with an empty author name fails the reword
  (`commit-tree` refuses it); one with a message that is not UTF-8 and
  no `encoding` header is written in UTF-8, read as Latin-1.
- Other local branches that contain a reworded commit keep the old one.
- Conflict markers are taken at git's default size, 7; a
  `conflict-marker-size` attribute is not read.
- `git_continue` of a cherry-pick or revert of several commits
  commits the stopped one; the rest of the sequence needs `git
  cherry-pick --continue` from a terminal.
- A line diff over lines that repeat for more than 128 lines can place
  a hunk edge other than `git diff` does: the slider stops at the kept
  lines.
