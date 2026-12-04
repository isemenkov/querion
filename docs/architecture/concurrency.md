# Concurrency

Source: custom-drawn research, "Event Handling and Concurrency Model".
The terminal blueprint's `tokio` is not used, but in the database
helper's process.

- **UI thread** runs the `winit` event loop and owns all editor state:
  documents, views, history, UI. It renders. Nothing else changes
  that state.
- **Workers** (`Workers` in the `querion` binary, since change 017) do
  anything that can block or take long: file read/write, LSP server
  I/O, large Tree-sitter parses, project search, external commands,
  session save. Pure crates start no lasting threads or pools; since
  change 103 `picker::rank` may split its scoring over scoped threads,
  all joined before it returns, so it stays a plain call on the
  worker that runs it.
  - Async jobs (`spawn`) run on a `smol` executor polled by 2 threads
    (`querion-worker-N`); more when LSP measurements ask for it.
  - Blocking jobs (`blocking`) get a thread of their own
    (`querion-job`) that exits when the job is done, so they never stall
    the async jobs. Not `smol::unblock`: in `blocking` 1.7 an idle
    pool thread wakes every 500 ms and exits only above the pool's
    500-thread limit, so the editor would never go fully idle.
  - `smol::block_on` starts `async-io`'s helper thread; once idle it
    blocks on the reactor and causes no wakeups (measured: no context
    switch in any worker thread over 3 s idle).
- **Messages only.** The UI thread sends a request with the data it
  needs (e.g. a rope clone) and gets a result back on a channel; workers
  never hold references into editor state.
  - Channel: `smol::channel` (the `async-channel` re-export): async
    jobs can `send().await`, the UI thread drains with `try_recv`.
  - Wake: the proxy carries only a unit `Wake`, results stay on the
    channel (`winit` 0.31 drops the proxy payload, and tests run
    without an event loop). Wakes coalesce through an `AtomicBool`: a
    sender wakes only when it flips the flag; `take` clears it before
    draining, so a result sent during the drain wakes again. A closed
    proxy after the event loop exits is ignored.
- **Panics** in a job are caught; the message is logged at `error` and
  turned into a result by the job's `on_panic`, so the caller knows
  which job failed and the pool survives.
- **Stale results** carry the document version they were computed for.
  Staleness differs per kind, so each handler checks
  `Editor::is_current(document, version)` (false once the document is
  closed or its text changed) instead of the pool dropping blindly: a
  parse or search result for an old version is dropped, a save result
  still records what was saved.
- **Shutdown**: dropping `Workers` stops and joins the executor
  threads; blocking jobs still running are not waited for. Waiting for
  saves on quit is a step of its own (change
  [022](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/022-minibuffer-and-commands.md)): a
  `Request::Quit { force }` sets a pending quit, and after every
  window event and worker result `Disk::quit_step` decides it: a save
  still running waits; then `force`, or no modified document, exits;
  otherwise the quit is cancelled with `not quit: <name> [and N more]
  not saved`, which covers a failed save and an edit made while
  waiting. A second window close while the quit question is open or a
  quit waits exits at once, so a hung save cannot trap the user.
- **First job** (change 017): loading the font system at startup runs
  while the window and GPU come up; nothing is drawn until it arrives,
  and a panic in it ends the app with `cannot load fonts`.
- **File jobs** (change [021](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/021-open-and-save.md),
  [files.md](files.md#reading-files)): open, save and the focus check
  are blocking jobs. Saves are serialised per document: at most one
  runs, the newest later request waits and starts with the stamp the
  running one returned. A save result always records the revision it
  saved; a check result reloads only an unmodified document still at
  the checked version with no save started since, and the reload
  change is computed on the worker so a 1 GB comparison stays off the
  UI thread.
- **Remote files** (change [076](../plans/glyph/076-ssh-remote.md),
  [remote.md](remote.md)): in a remote Querion the same file jobs run
  over the process's `Backend`, still blocking jobs: every SFTP call
  blocks the job's thread while the `querion-sftp` reader thread hands
  each reply to its sender by id, up to 64 requests in flight. ssh's
  stderr has its own `querion-ssh-stderr` thread. The connection's
  states and askpass questions reach the UI thread as worker results
  (`Outcome::Remote`), and answers go back on a channel per question.
  A walk lists up to 16 directories at once on scoped threads.
- **Search hits** (change
  [031](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/031-search-and-replace.md)): a
  `Request::FindAll` is a blocking job over the rope clone it carries
  (`Query::new` and `find_all` capped at `HIT_CAP`), its answer tagged
  with document, version and generation; `Editor::search_result`
  drops one that is not the last asked for or whose document moved on.
  At most one runs (`find::Latest<FindJob>`, generic since change 037);
  a newer request waits in place of any older waiting one, so typing in
  a large file never stacks scans.
- **Word index** (change
  [133](../plans/glyph/133-buffer-words.md),
  [editing-model.md](editing-model.md#popups)): `take_requests` asks
  `Request::IndexWords` with a rope clone for a document never indexed,
  and `tick` one 1 s after a document's last edit (its own deadline in
  `Editor::deadline`, reset by each edit). The blocking job
  (`words.rs`, `words::scan`) answers at `Editor::words_result`, which
  drops an answer older than the words held and hands back the set it
  replaced, freed off the UI thread. At most one index runs
  (`words::Indexes`); meanwhile the newest asked for each document
  waits, in place of its older one, so a session restoring many
  documents starts one thread at a time.
- **Path listing** (change
  [135](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/135-path-completion.md),
  [editing-model.md](editing-model.md#popups)): `Request::ListPathDir`
  starts a blocking job reading one directory (`list_dir::path_entries`,
  plain `read_dir`, at most 10 000 entries in natural order, folders
  first), since network mounts and large directories can block. It
  answers at `Editor::path_dir_result` with the request's `seq`; a
  failed read, a refused start or a panic answers with no entries. The
  editor asks again only for another directory, so a newer request
  makes an older answer stale rather than waiting behind it.
- **Pickers** (change [037](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/037-fuzzy-picker.md),
  [editing-model.md](editing-model.md#pickers)): `Request::ListFiles`
  starts a blocking job walking the root with `ignore`'s serial
  `WalkBuilder` (`walk.rs`); it delivers labels through the `Spawner`
  in batches of 4096 or every 50 ms, whichever comes first, then the
  rest as the job's result. At most 200 000 files (`FILE_CAP`), then
  the message `listed the first 200000 files`. Each walk has a stop
  flag (`Arc<AtomicBool>`) the job checks between entries; the binary
  sets it when the open picker is no longer the walk's, checked after
  every input and every batch, and before a new walk starts.
  `Request::RankPicker` is a blocking job running `picker::rank` over
  the `Items` copy it carries (a few `Arc`s), tagged with picker and
  generation; at most one runs (`Latest<RankJob>`), the newest waiting
  in place of older ones, and `Editor::picker_ranked` drops answers
  for a closed picker or an older generation than the one shown.
  `Request::Preview` (change
  [081](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/081-picker-foundation.md)) is a blocking job
  (`preview::PreviewJob`) reading a closed file for the picker's
  preview: at most `PREVIEW_BYTES` (8 MiB) of a regular file, `file too
  large to preview` above, `binary file` for a NUL in its first 8 KiB,
  the text as `open` decodes it (BOM dropped, invalid UTF-8 lossy).
  When `wants_colors` (a grammar named, at most 1 MiB) the job answers
  twice (change [089](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/089-preview-plain-first-cancel.md)):
  the plain text at once through `Spawner::deliver`, then the tree of
  `parse_until`, `None` when stopped. The stop is an `AtomicU64` in
  `App` holding the newest preview generation asked, stored before
  `Latest::request`, and 0 once that request's picker is gone
  (`check_walk`); a job stops when the value is not its generation.
  `Request::PreviewColors` parses kept plain text without a read. At
  most one runs (`Latest<PreviewJob>`), freed on a job's last answer,
  the newest waiting in place of older ones; `Editor::preview_result`
  and `Editor::preview_colors` drop an answer for a closed picker or
  one not the newest asked. A panic after the text answer delivers a
  stopped parse, before it the `cannot read the file` message.
  `nucleo`'s own thread pool is not used.
- **Grep** (change [082](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/082-picker-grep-and-prefixes.md),
  [editing-model.md](editing-model.md#grep)): `Request::Grep { picker,
  search, root, pattern, options, documents }` starts a blocking job
  (`grep::GrepJob`) walking the root with `ignore`'s parallel walker
  (the file picker's filters, on `min(available_parallelism, 8)`
  threads of its own) and searching each file with ripgrep's
  `grep-searcher` and `grep-regex` (`RegexMatcherBuilder`: literal
  unless regex, smart case unless case sensitive, whole word). Each
  walker thread keeps two searchers and matchers, one for files whose
  first line ends in `\n` and one for `\r\n` (`$` before `\r\n`).
  A file up to 64 MiB is read whole: its BOM dropped, skipped when it
  holds a NUL byte, so each match knows its char in the file; a larger
  one is searched as a stream (binary detection quits on a NUL) and
  gives the line only. The paths of `documents` (the modified open
  ones) are searched in their rope's text instead. Each match is one
  `GrepMatch { path, line, text, range, start }`. Matches go through
  the `Spawner` in batches of 512 or every 50 ms, a file's matches in
  one batch, the rest as the job's result with `capped`; the walk
  stops once `GREP_CAP` (10 000) matches are kept. A pattern that does
  not parse answers `GrepAnswer::Failed` with the error's last line.
  The job's stop flag (`App::listings.grep`, with picker and search)
  is set by a newer `Request::Grep`, by `Request::CancelGrep { picker
  }` (an empty query, freezing, closing the picker) and by
  `check_walk` once the open overlay is not the search's picker.
  `Editor::grep_result` drops answers of a closed picker or an older
  search.
- **Explorer** (change [073](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/073-file-explorer.md)):
  `Request::ListDir` is a blocking job (`list_dir::ListDir`) reading
  one directory with `ignore`'s `WalkBuilder` at depth 1 (the file
  picker's filters unless hidden entries are on), a `metadata` and
  `read_link` per symlink, sorted, then delivered in chunks of 512, the
  last as the job's result. Each runs on its own; the editor drops
  answers of an older generation or a closed explorer. The deep search
  is a `Request::ListFiles` walk under the explorer's id, stopped like
  the picker's (`Editor::listing_id`). `Request::PreviewDir` rides the
  preview's `Latest<PreviewJob>` (`PreviewWork::List`), so a directory
  preview and a file preview never run together; the preview stop
  follows `Editor::overlay_id`, the open picker or explorer.
- **File operations** (change
  [074](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/074-file-operations.md),
  [files.md](files.md#file-operations)): `Request::ResolveFileOps` and
  `Request::FileOp` are blocking jobs, one batch at a time (the editor
  refuses a second while one runs or waits for servers); the batch job
  also stats the moved documents' new paths. `Request::WillRenameFiles`
  goes to the language server tasks; the UI side ends the wait at its
  deadline in `Lsp::tick`. Answers carry the batch id, so a stale one
  is dropped.
- **Parses** (change
  [032](../plans/glyph/032-tree-sitter-highlighting.md),
  [syntax.md](syntax.md#parsing)): every Tree-sitter parse is a
  blocking job with a fresh `Parser` over the rope clone and the edited
  old tree a `Request::Parse` carries. `take_requests` asks once per
  document version whose tree is behind the text. At most one parse
  runs per document (`parse::Parses`), a newer request waits in place
  of an older waiting one, and `Editor::parse_result` drops a tree for
  an old version; the UI thread only applies `Tree::edit`s. A job with
  an old tree also returns `changed_bytes(old, new)`, the byte ranges
  whose syntax changed, so the UI drops only those lines' kept
  highlights (change
  [100](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/100-highlights-per-line.md)). The tree
  `parse_result` replaces, or a stale one it refuses, goes to the
  `querion-drop` thread (`workers::Dropper`), since freeing a big tree
  takes 0.2–0.5 ms at 100 000 lines. Worker
  results are followed by `take_requests`, so a file opened or a parse
  dropped as stale asks for its parse without waiting for a key.
- **Clipboard** (change
  [023](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/023-clipboard-and-primary-selection.md),
  [render.md](render.md#platform-integration)): a `querion-clipboard`
  thread owns the clipboard's Wayland event queue and sleeps in
  `blocking_dispatch` until an event comes, so it causes no idle
  wakeups; offers and owned sources sit behind a `Mutex` shared with
  the UI thread, which only sends requests and flushes. Other apps'
  offers do not wake the UI thread. `Workers::spawner()` gives the
  clipboard a cloneable `Spawner` (the outbox only) to start `querion-job`
  threads and deliver results: serving a paste to another app is a
  detached job (`workers::detached`, nothing delivered; a reader
  closing early logs at `debug`), reading a paste a job that delivers
  `Pasted { seq, target, result }`; `Lost` and `Disconnected` are
  delivered from the dispatch thread. The paste deadline (2 s) joins
  the caret blink in the event loop's `WaitUntil`. A source that never
  closes its pipe keeps one read job alive after the deadline. Dropping
  the clipboard sends a `sync` so the thread wakes, sees the stop flag
  and is joined.
- **Crash recovery** (change
  [024](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/024-crash-recovery.md),
  [files.md](files.md#crash-recovery)): the snapshot of modified
  documents is the one piece of editor data behind a `Mutex`, written
  only by the UI thread (one assignment after each input and each
  batch of results) and read by the panic hook. The writer is a
  blocking job, at most one at a time; its deadline (4 s after the last
  input, at most 60 s after the first unwritten change, at once for
  restored documents) joins the blink and paste deadlines in
  `about_to_wait`'s `WaitUntil` and is unset when everything is
  written. Scan and restore are blocking jobs, discard a detached one.
  The panic hook runs on the panicking thread before unwinding; only on
  the UI thread does it write files, and it never waits on a lock the
  panicking thread may hold (snapshot and log by `try_lock`, the
  session lock at most 2 s). Shutdown order: the event loop exits,
  `App` and with it `Workers` drop, then the session dir is removed
  (or kept when a save was cut short); a writer job still running
  finds the session closed and writes nothing more.
- **Sessions** (change [045](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/045-sessions.md),
  [files.md](files.md#sessions)): the idle write of the workspace and
  history is a blocking job, at most one at a time, on recovery's
  deadline rule; the snapshot is built and serialized on the UI thread.
  At quit `exit()` takes the last snapshot and `run` writes it on the
  UI thread once the event loop is gone. Blocking jobs are detached
  threads that dropping `Workers` does not join, so every write holds
  one shared `Mutex` with the newest written sequence number: the quit
  write waits for a running idle job, and an idle job that runs after
  it writes nothing.
- **Switching project** (change
  [157](../plans/glyph/157-switch-project-in-place.md),
  [editing-model.md](editing-model.md#switching-project)): the new
  root's socket is claimed on a blocking job (the lock waits up to 1 s,
  a hand-off 500 ms each way); its answer comes back as an outcome
  carrying the root, and one for a root no longer wanted is dropped,
  its listener with it. The switch itself runs on the UI thread: the
  left session written with the next sequence number under the shared
  `Mutex` (so a running idle job of the left root writes nothing after
  it), `leave_project`, the language servers stopped (`Lsp::stop_all`;
  a late answer finds no server and is dropped), the old listener
  dropped only after the new one is bound, then
  `env::set_current_dir`, process-wide but only touched on this
  thread. A file read asked before a switch carries the switch count
  (`epoch`) and is dropped when it lands after one; every other result
  is keyed by ids the switch never reuses.
- **Started Querions** (change
  [052](../plans/glyph/052-recent-projects.md)): opening a recent
  project spawns a Querion on the UI thread and hands the `Child` to a
  detached `querion-child` thread that only `wait()`s, so the child never
  stays a zombie (no `SIGCHLD` handling exists). If this Querion quits
  first the thread dies with it and init reaps the child. The
  activation token is taken out of the environment at the top of
  `main`, before any thread starts, since changing the environment
  races `getenv` in other threads.
- **Linked windows** (change
  [115](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/115-linked-windows.md),
  [files.md](files.md#command-line)): the owner's socket is answered
  on a `querion-instance` thread, one start at a time with a 500 ms
  timeout each way; a hand-off goes to the UI thread through a
  `Spawner` (held until `App` takes them, so a start answered before
  the event loop runs is kept). Dropping the listener sets a stop flag,
  connects once to wake `accept`, joins the thread and removes the
  socket. All windows share the UI thread: before handling a
  `WindowEvent` it activates that window's state, and requests queued
  meanwhile are drained before the next activation. Worker results go
  to the window that asked (by view, picker, popup, load or sequence
  number). File listings and grep runs are kept per picker, so one
  window's picker never stops another's; ranking and preview keep
  their newest-wins slot (`Latest`), and a window asks again on its
  next activation for what it did not get.
- **Language servers** (change
  [034](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/034-lsp-foundation.md),
  [lsp.md](lsp.md#servers-in-the-binary)): the
  first async jobs (`Workers::spawn`). Each server is one task owning
  its process, its `Client` and a `Framer`; it reads stdout
  concurrently with writing stdin, so neither side blocks the other,
  takes commands from an unbounded `smol::channel`, and delivers events
  through a `Spawner` as they come, tagged with a generation so a
  replaced process's results are dropped. All JSON is encoded and
  decoded in the task; the UI thread sends ropes and change lists. The
  project-root search stats files and is a blocking job. Restart
  deadlines join `about_to_wait`'s `WaitUntil`. On quit, after the
  event loop exits, the UI thread asks every task to shut down, waits
  for their results at most 1 s, then `SIGKILL`s every server's
  process group (`Groups`, a `Mutex`ed list the panic hook reads with
  `try_lock`).
- **Git** (change [056](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/056-git-backend.md),
  [git.md](git.md)): discovery per document and the base read per repository are
  blocking jobs running `git` in its own process group (added to
  `Groups`, killed on timeout after 5 s and on quit). At most one
  read runs per repository (`Latest<u64>`), a newer request waiting in
  place of an older one; the editor drops a base older than the one it
  has and the UI side one for a document that closed or moved. The
  git-dir watcher is one async task on the executor owning the
  inotify fd (`smol::Async`); the UI thread sends it watch and unwatch
  commands over an unbounded channel and it delivers debounced changes
  through a `Spawner`. It ends when `App` drops its handle. Since
  change [060](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/060-diff-hunks.md) the changed lines
  of a document are a blocking job over rope clones of its text and
  base, at most one per document (`Diffs`, as parses), asked when the
  base changes and 100 ms after the last edit; a result for another
  version or base generation is dropped.
- **Config reload** (change
  [117](../plans/glyph/117-config-reload.md),
  [config.md](config.md#reload)): a blocking job reads and parses the
  config files over clones of the settings and languages in use; the
  UI thread resolves the keymap and applies. At most one read runs
  (`config_watch::Reloads`); reads asked meanwhile wait as one and
  start after the running one applied. The config-dir watcher is a
  second `watch::Watcher` task, apart from the git one. `:theme` reads
  its theme as a blocking job; a result older than the newest `:theme`
  or reload start is dropped.
- **Git log** (change [059](../plans/glyph/059-git-log-view.md)):
  at most one load runs, a
  blocking job that discovers the repository, reads the refs, starts
  `git log` without a time limit in its own process group and reads
  its stdout in 64 KiB chunks. Each `LOG_BATCH` (2 000) commits are
  laid out into the load's `SharedGraph` (an `Arc<Mutex<Graph>>`; the
  UI thread locks it only to compute an ancestry) and delivered
  through the `Spawner`; then the job blocks on a `sync_channel(1)`
  until `Request::GitLogMore`, `git` held by pipe backpressure
  meanwhile. A new load, the log closing or a reload sets the stop
  flag, drops the channel's sender (the waiting job ends) and kills
  the process group; batches of an older load are dropped by number.
  The refs and one commit's details are short blocking jobs through
  `Runner::run` (5 s).
- **Push, pull, fetch** (change [069](../plans/glyph/069-git-sync.md)):
  each a blocking job, one per repository (a shared
  map of busy roots), without a time limit. The job reads git's stderr
  on its own thread and delivers progress (at most every 100 ms) and
  questions through a `Spawner`. Each git run has an askpass server
  thread on a Unix socket: it hands a question to the UI thread with a
  `Sender` for the answer, kept by `SyncJobs` by question id until
  `Request::GitSyncAnswer`, and waits for it in 100 ms steps so the end
  of the run (the server dropped: stop flag, a wake-up connection, the
  thread joined) refuses it. Cancel marks the job in a shared map and
  kills its process group.
- **Database helper** (change
  [180](../plans/glyph/180-database-helper.md),
  [database.md](database.md)): `querion-db`, a process of its own, driven
  by one async task as a language server is: commands in, framed stdout
  out, stderr logged, its group in `Groups`. Requests name a session or
  run, results the start they came from (a generation). Nothing of it
  exists before the first open. Inside the helper there is no executor:
  a reader, a writer and a thread per session.
- **Loader** (change [192](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/192-activity-loader.md),
  [ui.md](ui.md#loader)): work the user waits for is an *activity*.
  `crates/querion/src/activity.rs` starts one with `Loader::start` from
  any thread and gets a `Guard`; its drop ends the activity, so a
  return, a panic, a thread that does not start, a cancelled request
  and a dead server end it alike. Start, label and end go to the UI
  thread as results (`Outcome::Activity`), which alone changes
  `querion_editor::Activities` (pure, `Instant`s given in).
  `Spawner::blocking_held` drops the guard after the job's result is
  delivered, so the next job of a chain starts before the loader is
  empty. A guard belongs in the running job or where its answer is
  waited for (`lsp::Waiting`), never in a queue. Several parts that
  show as one (`Group`): the files of a restored session, the servers
  asked one question, the servers starting for one document. `Origin`
  says whose work it is (Querion's, a request's or, since change
  [193](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/193-lsp-progress.md), a server's), for the
  order and for joining a request with progress; new labels of one
  server's works go in one event (`ActivityEvent::Progresses`).
  `activity::shown` says for every `Request` where its work shows, with
  no wildcard arm as `route`. Followed instead of guarded by a job, as
  they span several: a paste, a file operation batch and a jump in the
  git log, each held by `App::follow` while the editor waits for it.
  The loader moves by a deadline in `about_to_wait` (`App::animate`,
  every 100 ms while a spinner shows, none otherwise), so an idle Querion
  has no wakeups.
- **Events inside the UI thread** (`DocumentChanged`, `Saved`, …) are
  plain dispatch to subscribers, no channel needed.

`tokio` is banned in `deny.toml` to keep one runtime in Querion. The
database helper, a process of its own, is the exception (change
[182](../plans/glyph/182-database-postgres.md)): each PostgreSQL
session runs a current-thread `tokio` runtime on its own thread for
`tokio-postgres`, and each MySQL one for `mysql_async` (change
[183](../plans/glyph/183-database-mysql.md)). The ban's `wrappers`
name `querion-db` and the driver crates, so `tokio` reached from any other
crate fails `cargo deny`.

## Open questions

None. The channel crate was decided in change 017.
