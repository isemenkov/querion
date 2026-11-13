# Git

Phase 5 (change [055](../plans/changes/055-phase-5-git.md)). So far
the backend of change [056](../plans/changes/056-git-backend.md): the
repository and the `HEAD` and index text of every open file, kept
current for the diff steps that follow. All of it is the experiment
`git_diff` ([config.md](config.md#experimental-features)): off by
default, and off no `git` process runs and no directory is watched.

## Layers

- `glyph-git` (pure): argument lists, batch-check input lines, the
  parsing of `rev-parse` and `cat-file --batch-check` output, the
  failure classes of stderr and the text rules for blob bytes.
- `glyph-editor`: `Document::git_repo`, `git_base` and
  `git_base_generation`; `Editor::set_git_repo` and `set_git_base`
  store answers, `Request::GitRepo { document, path }` and
  `Request::GitForget { document }` ask. `Base { head, index }` holds a
  `Side { oid, text }` per version present; `text` is `None` for a blob
  that is not text.
- `glyph` (`git.rs`, `watch.rs`): the runner, the jobs, the per
  repository refresh state and the watcher.

## Calls

Every call runs `git` from `PATH` in its own process group with
`GIT_OPTIONAL_LOCKS=0` (a read never takes `index.lock`, so a refresh
cannot make the user's own `git` fail), `GIT_TERMINAL_PROMPT=0`,
`GIT_LFS_SKIP_SMUDGE=1` (nothing fetched), `GIT_LITERAL_PATHSPECS=1`,
`LC_ALL=C` (stderr is matched in English), and without `GIT_DIR`,
`GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`,
`GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`,
`GIT_NAMESPACE` and `GIT_PAGER`, so an environment inherited from a
hook cannot point it at another repository. Stdin is null except for
the batch-check. A call has 5 s; then its group is killed and the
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

## Watcher

One inotify instance (`rustix::fs::inotify`), read as `smol::Async` on
the worker executor, no thread of its own. The watcher is generic
(directories in, debounced changed paths per key out). Per repository
with an open document it watches the git dir (`HEAD`, `index`,
`MERGE_HEAD` and the other operation files), the common dir when it
differs (`packed-refs`) and every directory under `refs/`, a watch
added for each directory made later. Changes to `*.lock`, `objects`
and `logs` are ignored: git writes `<name>.lock` and renames it, so the
rename is the change. Changes of one repository within 200 ms come out
together and start one refresh; `IN_Q_OVERFLOW` refreshes every
repository. Two worktrees sharing a common dir share its watches.
Watches go when the repository's last document closes. A watch that
fails (`ENOSPC` past `fs.inotify.max_user_watches`, a file system
without inotify) logs at `warn` once and that repository falls back to
the other triggers.

## Missing git

The first call that finds no `git` shows `git not found: no git
changes are shown` once per run and logs it at `warn`; no further call
is made until restart. Any other failure logs at `warn` with stderr's
first line, and the document keeps the base it has.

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
