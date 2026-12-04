# LSP (`querion-lsp`)

Built-in client, sans-io. Source: custom-drawn research, "Advanced
Tooling". Since change
[034](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/034-lsp-foundation.md): diagnostics; since
change [050](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/050-lsp-popups.md): hover, completion
and signature help; since change
[051](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/051-lsp-navigation.md): go to, references,
rename, code actions, workspace edits and formatting; since change
[122](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/122-vue.md): several servers per document and
Volar's hybrid mode.

## `querion-lsp`

A state machine: bytes in, messages and events out. It spawns nothing,
owns no sockets and depends on no Querion crate; `serde` and
`serde_json` (with `raw_value`) only.

- `Framer`: `Content-Length` framing both ways. `feed(&[u8])` takes any
  split of the stream and yields whole bodies; a bad header, a missing
  `Content-Length` or a header over 8 KiB is an error naming it, and
  the stream resynchronises at the next `Content-Length`. A body over
  64 MiB is skipped across feeds.
- `protocol`: hand-written serde types for exactly the messages in use,
  in LSP 3.17 field names, checked against the specification. One
  `Message` envelope (`id`, `method`, `params`, `result`, `error`)
  keeps its payloads as `Box<RawValue>`, so a body is decoded once into
  the envelope and each payload once its method or pending request is
  known. Reading is lenient: unknown fields are ignored, unknown enum
  numbers kept (`Severity::Other(n)`, shown as information), and a
  payload that does not decode is logged with its method and skipped.
  Later changes add the types of their requests: change 050 adds
  hover (`MarkupContent`, the deprecated `MarkedString` forms),
  completion (`CompletionItem` with `labelDetails`, both `textEdit`
  forms, `itemDefaults`), `completionItem/resolve`, signature help
  (string and offset parameter labels) and `$/cancelRequest`. An
  item's `data` is kept as the server wrote it (`RawJson`, a
  `RawValue` copy) and written back unchanged; since `RawValue` cannot
  be read from serde's buffered untagged content, a completion answer
  is told apart by its first byte (`[` array, `{` list) instead of an
  untagged enum. `lsp-types` is not
  used (see [workspace.md](workspace.md#crates-not-taken)).
- `Client`, one per server: `new(Init)` queues `initialize` (client
  info, root URI and one workspace folder, `initializationOptions`,
  capabilities `general.positionEncodings: ["utf-8", "utf-16"]`,
  `textDocument.synchronization.didSave`,
  `textDocument.publishDiagnostics.versionSupport` (and since change
  [137](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/137-diagnostic-docs.md)
  `codeDescriptionSupport`), and since change
  050 `hover.contentFormat` (markdown, plaintext), `completion` with
  `snippetSupport` from `Init::snippet_support` (true while the
  `snippets` experiment is on, change
  [134](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/134-snippet-tabstops.md); the server key holds
  it, so turning the experiment on or off restarts running servers on
  reload as a settings change does), documentation formats, deprecated, preselect
  and tag support, `insertReplaceSupport`, `labelDetailsSupport`,
  `resolveSupport.properties: ["documentation", "detail"]` (so imports
  come with the list), `contextSupport` and `completionList.itemDefaults`
  (`editRange`, `insertTextFormat`, `data`), and `signatureHelp` with
  documentation formats, `labelOffsetSupport`,
  `activeParameterSupport` and `contextSupport`); `outgoing()`
  drains the framed bytes, `receive(body)` returns `Event`s. After the
  answer it sends `initialized` and the document notifications held
  until then. It tracks the negotiated encoding (UTF-16 when the
  server names none or one it was not offered), the sync kind
  (incremental, full, or none: no `didChange`) and whether the server
  wants `didSave`. `didOpen` and a full `didChange` take the text in
  pieces (a rope's chunks) and escape it piece by piece. Request ids
  count up; an answer to an unknown id is logged and dropped.
  `shutdown()` sends `shutdown`, then `exit` once answered (at once
  during the handshake).
- Requests (change 050): `hover(uri, position)`, `completion(uri,
  position, trigger)` (`Invoked`, `Character(c)`, `Incomplete` as
  `triggerKind` 1, 2, 3), `resolve(&item)` and `signature_help(uri,
  position, trigger, active)` (`isRetrigger` when `active` carries the
  help shown) return a `RequestId`, or `None` before the handshake
  (the position would be stale by the answer) and for a feature the
  server lacks. `cancel(id)` frames `$/cancelRequest` for a request
  still waiting; its answer then gives no event. A list's
  `itemDefaults` are filled into every item that leaves them out
  (`editRange` as a `textEdit` with `textEditText` or the label).
- Requests (change 051): `goto(kind, uri, position)` (`Goto::{Definition,
  Declaration, TypeDefinition, Implementation}`), `references`
  (`includeDeclaration: true`), `prepare_rename` (only with
  `prepareProvider`), `rename`, `code_action(uri, range, diagnostics)`
  (`triggerKind` 1, the diagnostics as the server published them),
  `resolve_code_action(raw)` (the action's JSON sent back unchanged,
  only with `resolveProvider`), `execute_command` (only for a command
  in `executeCommandProvider.commands`), `formatting` and
  `range_formatting` (`tabSize`, `insertSpaces`). Capabilities offered
  with them: `definition`, `declaration`, `typeDefinition`,
  `implementation` with `linkSupport`, `references`, `rename` with
  `prepareSupport`, `codeAction` with `codeActionLiteralSupport` (every
  3.17 kind), `isPreferredSupport`, `disabledSupport`, `dataSupport`,
  `resolveSupport.properties: ["edit"]`, `formatting`,
  `rangeFormatting`; `workspace.applyEdit`, `workspace.workspaceEdit`
  (`documentChanges: true`, `resourceOperations: []`,
  `failureHandling: "transactional"`) and `workspace.executeCommand`.
  A code action answer mixes `Command`s and `CodeAction`s, told apart
  by `command` being a string; each item is decoded on its own, as
  `RawJson` cannot be read through an untagged enum.
- Requests (change [079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md)):
  `document_symbols(uri)` (`textDocument/documentSymbol`) and
  `workspace_symbols(query)` (`workspace/symbol`, the empty query too),
  only with `documentSymbolProvider` / `workspaceSymbolProvider`
  (`Features::document_symbols`, `workspace_symbols`). Capabilities
  offered: `textDocument.documentSymbol` with
  `hierarchicalDocumentSymbolSupport: true`, `symbolKind.valueSet`
  1–26, `tagSupport.valueSet: [1]`, `labelSupport: false`;
  `workspace.symbol` with the same kinds and tags, no
  `resolveSupport`. A document answer is `DocumentSymbol[]` (kept
  nested), `SymbolInformation[]` or null; a flat list is nested by
  range containment (ends included), the symbol another's
  `containerName` names holding it when their ranges are equal, else
  the earlier one, siblings in the server's order. A workspace answer
  is `SymbolInformation[]` or `WorkspaceSymbol[]` (tried in that order)
  as `WorkspaceSymbol { name, kind, deprecated, uri, range,
  container_name }`, `range` `None` for a location naming only its
  file. Deprecated is tag `1` or `deprecated: true`; unknown kinds are
  kept. A recorded rust-analyzer answer for
  `querion-editor/src/editor.rs` is a test fixture
  (`tests/fixtures/rust-analyzer-symbols.json`): impls are `Object`
  (19) named `impl Trait for Type`, functions taking `self` `Method`
  (6), the others `Function` (12), details are signatures
  (`fn(&self) -> T`) and field and constant types.
- `workspace/applyEdit` from the server becomes `Event::ApplyEdit { id,
  edit }` and waits for `answer_apply_edit(id, result)` (`{ applied }`,
  `failureReason` on refusal); one that does not decode is refused at
  once, and `shutdown` refuses every one still waiting.
- Server requests are answered so no server waits:
  `window/workDoneProgress/create` (its token is kept) and
  `client/registerCapability` with `null`, `workspace/configuration` with one `null` per item,
  `window/showMessageRequest` with `null`, nothing chosen (change
  [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md), its text an
  `Event::Message`), anything else with `MethodNotFound`.
- Progress (change [193](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/193-lsp-progress.md)):
  `initialize` offers `window.workDoneProgress`, without which servers
  send none. `$/progress` of a created token becomes `Event::Progress {
  token, progress }` with `WorkDoneProgress::{Begin, Report, End}`
  (percentages clamped to 0 to 100); a token is forgotten with its
  `end`. A token the server did not create, a value that does not
  decode and anything after `shutdown` give none, logged at `debug`.
  Recorded messages of rust-analyzer, `gopls` and
  `typescript-language-server` are test fixtures
  (`tests/fixtures/*-progress.jsonl`).
- Events: `Ready { encoding, sync, server, features }`, `Diagnostics {
  uri, version, items }`, `Log { level, text }` (`window/logMessage` and what
  the client says itself, such as a message that does not decode),
  since change [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md) `Message
  { level, text }` (`window/showMessage`, `showMessageRequest`), `Failed(reason)` (initialize refused),
  `Exited` (`exit` sent). `Features { hover, completion: { triggers,
  resolve }, signature: { triggers, retriggers } }` comes from the
  server's capabilities (`hoverProvider` as `true` or options). Answers
  (change 050): `Hover { id, contents }` (one `Markup`, the parts of a
  `MarkedString` array as markdown between rules, code in a fence;
  `None` for null or empty), `Completion { id, incomplete, items }`,
  (change 051) `Locations` (a link as its `targetSelectionRange`,
  equal ones once, server order), `PrepareRename` (`Prepared::Range {
  range, placeholder }` or `Default`; `None` for null and
  `defaultBehavior: false`), `Rename`, `CodeActions`,
  `ResolvedAction`, `Executed`, `Formatting` (empty for null),
  (change 079) `DocumentSymbols` and `WorkspaceSymbols` (empty for
  null);
  `Diagnostics` also carries each item's raw JSON;
  `Resolved { id, item }`, `SignatureHelp { id, help }` (`None` for no
  signatures) and `RequestFailed { id, failure, message }`. Since change
  [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md) every answer gives an event:
  `failure` is `ContentModified` (-32801), `Cancelled` (-32800 and
  -32802, given up by the server) or `Failed`; only a request the
  client cancelled itself gives none. `TsserverAnswer { id, result }`
  is the TypeScript server's body, `None` for null, no content and a
  request given up, or its error (`success: false` too).
- `uri_from_path` / `path_from_uri`: `file` URIs (RFC 8089) with every
  byte outside the unreserved set and `/` percent-encoded (RFC 3986);
  an empty or `localhost` authority, other schemes and relative paths
  rejected. URIs stay `String`s.

## Servers in the binary

`crates/querion/src/lsp.rs`.

- One server per (server settings, root): `ServerKey { command, args,
  options, root }`, the options as JSON with object keys sorted. Since
  change [120](../plans/glyph/120-go-python-lua-php-js-ts.md) the
  language is not part of it, so languages with equal settings share
  one process in a root (`javascript`, `javascriptreact`, `typescript`
  and `typescriptreact` share one `typescript-language-server`, and
  cross-file features see the whole project); each document still
  opens with its own language as `languageId`. The root is the highest
  directory from the file's up to the nearest one holding `.git` that
  holds one of the language's `roots`, else the file's directory, so
  one `rust-analyzer` serves a whole Cargo workspace. The search stats
  files, so it is a blocking job. Languages with equal settings but
  different `roots` can find different roots and then run apart.
  Since change [172](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/172-server-roots.md) a server
  entry with its own `roots` gets its root by the same rule from its
  markers, the language's root when none is found; the same job finds
  the language root and one root per distinct marker list
  (`ServerRoots` on the document), and package versions are still read
  up to the language's root. So one document's servers may run in
  different roots: the built-in `vls` starts in a nested Vue app
  (`vue.config.js`, `jsconfig.json`, …) under a top `package.json`,
  while Volar and the TypeScript server keep the top. A reload that
  names a marker list a document has no root for sends it back to the
  worker, like unread package versions.
- On a languages reload (`Lsp::reconfigure`) each document goes to the
  server of its language's new settings: a document whose settings
  changed is closed on its old server and opened on the new key's,
  started if it does not run (its command goes into the `restarting`
  message); a document whose language has no server any more is
  dropped; a server left without documents shuts down. So changing one
  of two sharing languages splits them, and making them equal again
  joins them on the server that already runs.
- Built-in servers ([config.md](config.md#languagestoml)): `gopls`,
  `pyright-langserver --stdio`, `lua-language-server`,
  `typescript-language-server --stdio` (needs `typescript` installed;
  without it the server fails with its own message), `intelephense
  --stdio` and since change [123](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/123-markdown.md)
  `marksman server`, besides `rust-analyzer`. None runs in the dev container or
  `make ci`; the script servers of the process tests cover the client.
  Intelephense reads its licence key from `licence.txt` in its global
  storage directory (`~/intelephense/licence.txt` by default) or from
  `initializationOptions.licenceKey`; the built-in entry sets no key, so
  it stays on the host and out of Querion's files and repository. It asks
  `workspace/configuration` for `intelephense`, which Querion answers
  with `null` (its defaults).
- Started on the first `Request::LanguageServer` for its key:
  `std::process::Command` in the root with `process_group(0)`, turned
  into a `smol::process::Command` with piped stdin, stdout and stderr.
  Its process group id goes into `Groups`, a shared list.
- Each server is one async task on the workers owning its `Client`: it
  reads stdout through a `Framer` (concurrently, so the server never
  blocks on output), writes the client's bytes to stdin, logs stderr
  lines at `debug` (bytes that are not UTF-8 replaced, the last 20
  kept for a crash), and takes commands from a channel (`Open`,
  `Change`, `ChangeFull`, `Save`, `Close`, `Shutdown`). All JSON
  encoding and decoding happens there; `didOpen` of a large file is
  serialised from the rope on the worker. Events go to the UI thread
  on the results channel, tagged with the server's generation so those
  of a replaced process are dropped.
- The UI thread keeps the documents of each server with their LSP
  version (an `i32` counted per document, not the editor version). On
  `Ready` it calls `Editor::sync(document, encoding)` and sends `Open`
  with the rope at that moment for every waiting document, so edits
  before the handshake need no change list.
- Changes: the editor turns each applied transaction into
  `TextChange`s at apply time ([editing-model.md](editing-model.md#language-servers));
  a `Request::DidChange` per document carries them and the rope, sent
  as ranges (incremental) or as the whole text (full).
- Diagnostics: URI → path → document; LSP positions in the negotiated
  encoding → chars of the current rope, a line past the end clamped to
  the end, a column past the line's end to the line end, one inside a
  char to its start. A set with a `version` older than the last
  `didChange` is dropped. A missing severity reads as error.
  `codeDescription.href` becomes the diagnostic's `docs` link; a
  missing or malformed `codeDescription` leaves it `None` and keeps
  the diagnostic (change
  [137](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/137-diagnostic-docs.md)). The binary's
  `link::open` starts `xdg-open <url>` for `Request::OpenUrl` on a
  blocking job, without input or output, in its own process group,
  never waited on by the editor (a thread reaps it, since some setups
  keep it running until the browser exits); a missing program reports
  `xdg-open not found`, another spawn error `xdg-open failed: <reason>`.
  Each
  `Editor::set_diagnostics` raises a diagnostics counter (also raised
  when a document closes, reopens, changes path or loses its server),
  which the Problems panel rebuilds from at most once per key or frame
  (change [080](../plans/glyph/080-panels.md),
  [editing-model.md](editing-model.md#panels)). Each set also shows
  inside the text at once, on rows under lines and after them (change
  [136](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/136-inline-diagnostics.md),
  [editing-model.md](editing-model.md#editor-state)).
- Document colors (change [139](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/139-color-preview.md)):
  `document_colors(uri)` (`textDocument/documentColor`), only with
  `colorProvider` (`Features::document_colors`); the client declares
  `textDocument.colorProvider: {}`. Each `ColorInformation`'s channels
  (0 to 1, clamped) become 8-bit RGBA when decoded; null is no colors.
  The editor asks (`Request::DocumentColors { document, seq, text }`)
  once the server is ready and, after an edit, once no edit came for
  300 ms, its changes sent first. The task keeps one color request per
  document, a newer one cancelling the older with `$/cancelRequest`,
  and answers each color's start as a char of the request's rope; a
  failed request keeps the colors shown. The editor
  maps an answer through the edits since its request, as completion
  answers are, and drops one that is not the newest.
- Popup requests (change 050): `Request::Hover`, `Completion`,
  `Resolve` and `SignatureHelp` become task commands carrying the
  request's rope (a cheap clone). The task keeps a map of request id
  to (kind, editor sequence number, document, rope) and the newest id
  of each kind; a newer request of a kind cancels the older one with
  `$/cancelRequest` when it is unanswered. Answer ranges become chars
  of the request's rope with `char_at`, off the UI thread, and go back
  as `LspDone::Answer` (an `InsertReplaceEdit` gives its insert range;
  a deprecated tag or flag, a snippet `insertTextFormat`,
  `labelDetails.detail` and `.description` kept apart, trimmed). The
  task keeps the last completion list (for `completionItem/resolve`,
  which sends the item as the server gave it, `data` byte for byte) and the last signature help (sent
  back as `activeSignatureHelp` on a retrigger). A failed request is
  logged at `warn` and answered with its failure (change
  [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md), [below](#failures-messages-and-states)).
  On `Ready` the server's
  `Features` reach the editor with `Editor::set_server_features`
  next to `sync`, with the server's command (`ServerFeatures::server`),
  which picks the rules its completion items are shown by. The completion menu has sources (change
  [133](../plans/glyph/133-buffer-words.md)): the server's items
  (`Source::Server`) come first, then words of the open documents
  (`Source::Words`), never sent to the server; an empty answer keeps
  the words ([editing-model.md](editing-model.md#popups)).
- Shown text (change [141](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/141-syntax-completion.md),
  `completion_style`): when an answer lands each item gets a `Shown`
  (string work only): its row text, where its label sits in it, the
  parameters to cut first, the detail left for the right, its kind's
  highlight name and, for a server with rules, a line of code made of
  static wrapper text around part of the row text. Rules go by the
  server command's file name: rust-analyzer (functions and methods as
  `name(params) -> ret` from `fn(…)` in `labelDetails.description`
  inside `fn … {}`, a `self.` or `iter().` prefix kept outside the
  code; fields `name: T` in `struct S { … }`; locals `let`; constants
  and statics `const`; enum members in `enum E { … }`; snippet
  patterns `Some(…)` in a `match` arm), gopls (functions and methods
  `name(params) ret` in `func … {}`, fields, `var`, `const`),
  lua-language-server (the label `name(params)` in `function … end`)
  and Intelephense (`name($a): ret` in `function … {}`). Pyright and
  typescript-language-server send no detail before resolve and get
  kind colors, as does every other server and an item no rule reads.
  The kind map: method `function.method`, function `function`,
  constructor `constructor`, field and property `property`, variable
  `variable`, constant and enum member `constant`, class, struct,
  interface, enum and type parameter `type`, module `namespace`,
  keyword `keyword`, operator `operator`, others plain. The editor
  highlights the code of the rows shown (on open, refilter, step,
  scroll and resolve) with the document's grammar through the hover
  fences' `markup::highlight`, once per item; a line over 256 bytes, a
  parse with an error, or no grammar fall back to the kind color over
  the label, as does a label the grammar left plain. Word and path
  items stay plain.
- Navigation and edits (change 051): `Request::Goto`, `PrepareRename`,
  `Rename`, `CodeActions`, `ChooseAction` and server `Format` become task
  commands. Go-to and references share one slot, rename and its
  prepare another, code actions a third: a newer request cancels an
  unanswered older one; formats and resolves all run. The task keeps
  each URI's published diagnostics raw (replaced on publish, dropped on
  close) and sends the ones overlapping the range with a code action
  request, and keeps the last code action list: choosing an action
  without an edit resolves it first. Formatting edits become a
  `ChangeSet` on the task against the request's rope: a single edit of
  the whole text is diffed (`querion_core::diff`), others applied as
  given (overlapping ones refused); a range format sends one request
  per range and answers once all are in. Locations in open documents
  are converted on the UI thread when the answer lands
  (`Location::from_units`, the line read once); closed files are read
  by one blocking job, each file once, a file that cannot be read or
  is over `WHOLE_FILE_LIMIT` giving its places by line alone.
- Symbols (change [079](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/079-symbol-picker.md)):
  `Request::DocumentSymbols` and `Request::WorkspaceSymbols` become
  task commands, each kind in a slot of its own, so a newer request
  cancels the unanswered older one. A document's symbols are converted
  to chars on the task against the rope the request was made on
  (`SymbolNode`) and go to `Editor::document_symbols_result`; a
  workspace answer's places are read as go-to locations are (open
  documents now, closed files on one blocking job, a symbol known by
  its file alone at the file's start) and go to
  `Editor::workspace_symbols_result` as `WorkspaceSymbolRow`s. A
  request that cannot reach a running server, or a server without the
  feature, is answered at once with the server's state, else `the
  language server has not started yet` / `the language server has no
  document symbols`, so the outline falls back to the tree. `Request::SyntaxSymbols` is a
  worker job (`querion_syntax::symbols`), answered with
  `Editor::syntax_symbols_result`. Since change
  [140](../plans/glyph/140-breadcrumbs.md) the documents' symbol
  caches for the breadcrumbs ask through the same two requests;
  `Editor` routes an answer by its `seq` to the document that asked,
  else to the outline ([editing-model.md](editing-model.md#breadcrumbs)).
- Workspace edits (rename, code actions, `applyEdit`): `documentChanges`
  over `changes`; a file operation refuses the edit (`file operations are
  not supported`). Each document's edits are checked on the UI thread:
  a versioned one must name the server's version of an open document
  whose editor version is still the one last sent to the server, so an
  edit made before changes still queued is refused too (`<name> changed
  since the server made this edit`); an unversioned one for an open
  document is checked the same way. The edit then goes to the editor
  with a token; `Request::EditDone { token, result }` answers the
  server's `applyEdit` or runs the code action's command
  (`workspace/executeCommand` when the server lists it, else `<command>
  is not supported`).
- External formatters (`crates/querion/src/format.rs`): a blocking job
  runs the command in the document's directory with `process_group(0)`
  (its group joins `Groups`), the text on stdin from a thread, stdout
  read up to 64 MiB on another; no output within 5 s kills the group
  (`<command> timed out`). A non-zero exit gives `<command> failed:
  <first stderr line>`, output that is not UTF-8 or too long `<command>
  gave unreadable output`, a missing program `<command> not found`. The
  output is diffed against the text on the worker.
- Crash or exit: the server's documents lose their diagnostics and are
  unsynced; restart after 1, 2, 4, 8, 16 s; a sixth crash within 3
  minutes stops it with `<name> stopped after 5 crashes` until
  `:lsp-restart`, which also restarts a running server. A missing
  command logs once and shows `<command> not found`; a refused
  `initialize` shows `<name> failed to start: <reason>`. Neither
  restarts.
- Config reload (change [117](../plans/glyph/117-config-reload.md)):
  after `languages.toml` changes, `Lsp::reconfigure` moves each
  document whose language's `[language.language-server]` (`command`,
  `args`, `initialization-options`) changed to a server with the new
  settings, opened again there, forgets documents whose language is
  gone or has no server any more, and shuts down for good a server left
  without documents (since change
  [120](../plans/glyph/120-go-python-lua-php-js-ts.md), see the server
  key above); others are untouched. A server task whose command channel closes (restart or
  stop) shuts the server down and stops reading the channel, so the
  server's output keeps being read until it exits.
- Quit: `Shutdown` to every task (`shutdown`, then `exit`), at most 1 s
  for all, then `SIGKILL` to every process group, which also ends
  their children (rust-analyzer's `cargo check`, the proc-macro
  server). Each task kills its group when its server ends. The panic
  hook kills the live groups on a UI-thread panic (list read with
  `try_lock`). Querion killed with `SIGKILL` runs no hook: servers see
  end of input on stdin ([risks](risks.md)).

- **Shown** (change [192](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/192-activity-loader.md),
  [ui.md](ui.md#loader)): a starting server is `starting <server>` until
  it is ready, fails or ends, those started together for one document
  one entry. A hover, go-to, references, rename, code actions and
  format show as `<server>: definition` (format as `formatting <name>`):
  the command carries a `Part` into the task (`Sent`), kept in
  `Waiting`, so the answer, a newer ask, a cancel and the server's end
  drop it. Several servers asked are one activity named by the first in
  priority order still out; a newer ask of the kind and the decided
  answer end it, whatever its servers still do.
- **Progress** (change [193](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/193-lsp-progress.md),
  `lsp/progress.rs`): the server's task holds a guard per token, so
  `end`, a crash and a stopped or restarted server end its work; a
  second `begin` replaces it. The label is title, message and
  percentage on one line without control characters, title and message
  cut to 200 chars; a report without a message keeps the earlier one,
  without a percentage it has none. Reports reach the UI thread at most
  every 100 ms per server, in one event for all its tokens, the newest
  text of each; `begin` and `end` at once. A server that never sends
  `end` shows its work until it stops. A request carries the
  `ServerId`s of all servers of its document (`Origin::Request`), so
  the loader joins it with what any of them works on: Volar sends no
  progress, the TypeScript server it waits for does.

## Failures, messages and states

Change [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md). What fails is shown
where the user looks, and kept.

- **Every ask is answered.** The answers of `lsp.rs` carry
  `Result<_, Fault>` (`lsp/fault.rs`): what was asked and `Why`
  (`Failed` with the server's error, `Modified`, `Cancelled`, `Ended`,
  `Own` for Querion's reason). As a server ends, is restarted or stopped,
  its task answers everything still waiting and every command still in
  its channel with `Ended` before it waits for the process
  (`LspDone::Answer { ended: true }`, taken also after another process
  took its place: the sequence number names the ask); the channel is
  closed first, so a later command is refused and answered at once. A
  request without a server to go to is answered with the state of the
  document's first server that does not run. Closing a document or
  leaving a project says nothing: the editor dropped the asks.
- **Texts.** `<name>: <what> failed: <first line>`, `<name> dropped the
  request, the text changed`, `<name> cancelled the request`, `<name>
  ended before answering`; `<name>` is the command's file name. A
  result of another server wins over a failure, which is then only
  kept; Vue's own component lookup still runs first.
- **Kept.** Each failure of the server, what it shows
  (`window/showMessage`) and logs (`window/logMessage` from info up,
  messages that do not decode), its crashes and failed starts go to
  `Editor::note_server_message`
  ([editing-model.md](editing-model.md#server-messages)); failures
  with a changed text or given up as info. A crash and a refused start
  (`LspDone::Refused`) carry the last 20 stderr lines, 1 KiB each, read
  until the end or 200 ms after the group was killed.
- **Said.** `showMessage` from info up, crashes (`vls crashed (exit
  status: 1), starting again in 2 s`), missing and failed servers go
  to the minibuffer with `Editor::say_of_server`; `logMessage` does
  not. A crash's reason (`crash_reason`) is the exit status, or `did
  not exit` after 1 s; a failed write to the server comes before it
  (`cannot write to the server: …; exit status: 1`), except a broken
  pipe to a server that exited, which is only its exit. `showMessage` errors and failures shown to the user mark the
  status bar until the list is opened.
- **States.** On each change `Lsp::tell` gives the editor the
  `ServerStatus` of every server of each document and of all servers.
  A server that starts after a crash stays marked until it is ready.
- **Volar's bridge.** Volar always gets its answer; a TypeScript server
  that fails its request, or a missing one, is said once per Volar
  start (`typescript-language-server cannot answer
  vue-language-server: …`, `vue-language-server has no TypeScript
  server, script features are off`) and kept each time. A go to or
  another gathered request Volar has not answered yet remembers it
  (`Gather::unhelped`, also when the TypeScript server ended): with
  nothing found and nothing failed it is said in place of `no
  definition found`, since the TypeScript server answers `[]` at once
  while its project loads and Volar answers `[]` without its help.

## Several servers per document

Change [122](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/122-vue.md). A language lists its
servers in priority order (`[[language.language-server]]`,
[config.md](config.md#languagestoml)); a document gets those whose
package conditions hold, each the one process of its key, so Vue,
TypeScript and JavaScript files of a root share one
`typescript-language-server`.

- `Doc` holds an `Attached` per server: its key, its language entry
  (for the feature limits), its own LSP version, the editor version it
  has, whether it is open. The editor is synced once, by the first
  server to open the document, in that server's encoding; a server
  opened later, or one with another encoding or full sync, gets the
  next change as the whole text (it may already have some of the
  changes still pending in the editor), then ranges if its encoding is
  the synced one.
- Features: `Editor::set_server_features` gets the open servers'
  features merged, each cut to what its entry uses (any server's
  feature counts; trigger characters are joined; completion items are
  shown by the rules of the first server that completes). A request
  goes to every open server whose entry uses the feature and that has
  it, else to the first open server.
- Answers (`Route`): completion and code actions wait for every server
  asked and are merged in priority order (`Gather`); the server and
  length of each part are kept, so `completionItem/resolve` and a
  chosen action go to the server the item came from, with its index
  there. Hover, signature help, go to and references, rename and its
  prepare, document and workspace symbols and document colors take the
  first answer, in priority order, that is not empty, waiting only for
  the servers before it; with nothing found the first failure stands
  (change [194](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/194-lsp-messages.md)), which says why, else the
  first server's empty answer; a merged list without rows is the first
  failure. Formatting goes to the first server with the feature. A
  request a server cannot be asked (not ready, no such feature) is
  answered empty at once by its task, so no gather waits for it; a
  server that ends answers that it ended. A newer request of
  a route drops the older gather. With one server nothing is gathered
  and answers pass as before.
- Diagnostics: each `Diagnostic` carries `server`, its server's place
  among the document's; `Editor::set_server_diagnostics` replaces one
  server's and keeps the others' (moved with the edits since they
  came), so the Problems panel and the inline rows show all of them.
  An entry whose `features` leave out `diagnostics` has its sets
  dropped. A server that ends clears its own diagnostics only; the
  document stays synced while another server has it open.
- Restart and reload: `:lsp-restart` restarts every server of the
  document (`restarting vue-language-server, typescript-language-server`).
  `Lsp::reconfigure` compares each document's new list of servers
  (keys and entries) with the old: a change closes it on all of them
  and opens it on the new list; a language whose package conditions
  name a package not read yet finds its servers again on a worker.
  The rule is the same for every language: a second server added for
  linting merges its diagnostics, while its hover only shows when the
  first server has none.
- Volar's hybrid mode (`@vue/language-server` 3, captured from 3.3.14):
  Volar answers template features itself and asks a TypeScript server
  for everything about script, with the notification `tsserver/request`
  `[[id, command, args]]` (`_vue:projectInfo`, `_vue:getComponentNames`,
  `_vue:quickinfo`, …). `querion-lsp` decodes it as
  `Event::TsserverRequest`; the binary sends it to another server of a
  document Volar has that lists `typescript.tsserverRequest`
  (`typescript-language-server` with `@vue/typescript-plugin`), whose
  task runs `workspace/executeCommand typescript.tsserverRequest`
  `[command, args, {isAsync: true, lowPriority: true}]` and answers
  with the tsserver response's `body` (`Event::TsserverAnswer`, `None`
  when it failed or was cancelled). The binary sends it back to Volar
  as `tsserver/response` `[[id, body]]`. A request waits while such a
  server is starting; with none, or when it ends with the request
  unanswered, Volar gets `null` at once, since it waits for every
  answer.
- Required roots, root options and raw requests (change
  [203](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/203-laravel-experiment.md)): `ServerRoots`
  maps each marker list to its root or `None`; an entry with
  `roots-required` whose markers are not found gets no server. A
  `RootOptions` hook (`Lsp::set_root_options`) gives the entries it
  `wants` initialization options from their root: asked on the worker
  that finds the roots, kept per command and root in the `Doc`, and
  merged under the entry's own keys, which win, before the `ServerKey`
  is made. `Lsp::reconfigure` finds a document's servers again when a
  wanting entry's root has no options yet. `:lsp-restart` on a
  document with a wanting server makes the hook `forget` that root,
  stops the server and finds the servers of each of its documents
  again, so the options are asked anew; the document's other servers
  restart as before. `Lsp::request_raw` sends a method of a server's
  own (`Client::request_raw`, answered as `Event::Answered` with the
  raw result) to the document's first server an entry predicate
  takes, and hands the answer or the failure line, with the server's
  root, to a callback on the UI thread.
- Laravel (experiment `laravel`, change
  [203](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/203-laravel-experiment.md)): with the
  experiment on, `crates/querion/src/laravel.rs` appends
  `querion_laravel::server_entry()` (`laravel-lsp`, `roots =
  ["artisan"]`, `roots-required = true`) after the `php` servers,
  unless one already runs `laravel-lsp`, so it is a second server
  behind Intelephense in Laravel projects only. Its hook runs
  `docker compose config --format json` in a root with a default
  compose file (10 s at most, on a worker, once per root until
  `:lsp-restart`) and picks the service that binds the root at its
  working directory, or anywhere without one (several: `app`, `php`,
  `laravel`, else name order); found, `phpCommand` is
  `docker compose exec -T -w <dir> <service> php`, else none and
  `laravel-lsp`'s own `phpEnvironment = "auto"` runs. What was picked,
  or why none, is logged. `exp_laravel_routes` (registered by the
  binary, `Request::Run`) sends `laravel/data` `{name: "routes"}` and
  opens the routes as a locations picker (`Editor::open_locations`):
  method, URI, name, `Controller@method`, at the action's file and
  line; a file under the container's project directory maps to the
  root.

## File operations

Change [074](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/074-file-operations.md). The client
announces `workspace.fileOperations` (`willRename`, `didRename`,
`didCreate`, `didDelete`, no dynamic registration). A server's
`workspace.fileOperations` filters become `Features::file_operations`
(`querion_lsp::file_ops`): scheme `file` or none, a `globset` glob over
the absolute path with `/` literal (`**`, `{a,b}`, `[!x]`), `matches`
`file` / `folder`, `ignoreCase`; a glob that does not parse takes
nothing.

- Before a rename or move (`Request::WillRenameFiles`) every ready
  server gets `Command::WillRename`; its task sends
  `workspace/willRenameFiles` with the renames its filters take, or
  answers at once without any. The UI side waits at most 1 s
  (`WILL_RENAME_WAIT`, in `Lsp::deadline`); a server that does not
  answer in time, fails or ends is left behind (logged). Each edit is
  checked as a rename's (`editor_edit`) and applied before anything
  moves, so it lands at the old paths as the specification intends;
  the message adds `, <n> files updated`.
- After a batch, `Command::FileOps` sends `didRenameFiles`,
  `didCreateFiles` (a copy counts as a creation) and `didDeleteFiles`
  (trash counts as delete; a deleted entry is matched as file and
  folder, being gone) for what each server's filters take.
- Moved documents are closed on their server and opened under the new
  URI by `Editor::set_path`.

## Features

By priority: diagnostics (change 034), hover, completion and signature
help (change 050), go to, references, formatting, code actions, rename
(change 051), semantic tokens (on top of Tree-sitter highlights).
Document and workspace symbols (change 079, the symbol pickers) and
document colors (change 139, color swatches) are done;
`textDocument/colorPresentation` is not. Change annotations, file operations inside workspace edits,
`workspaceSymbol/resolve`, call and type hierarchy, inlay hints and
code lens are not done.
Pull diagnostics, `window/workDoneProgress/cancel`, progress of
Querion's own requests, `relatedInformation`, diagnostic tags,
completion `commitCharacters`, item `command`s and `insertTextMode`
are not read yet.

Since change [174](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/174-vue-component-definition.md),
a go-to, references or workspace symbol place in a file that is
neither open nor on disk is dropped, for every server (Vetur's
`/vue-temp/vue-editor-bridge.ts`); a file that exists but cannot be
read keeps its place by line. In a document whose grammar is `vue`,
a definition the server answers with nothing, an error or only the
document's own import bindings is looked up by Querion on the workers
(`lsp/component.rs`): the cursor's component tag in `<template>`
(through the `components:` keys, else an import binding, names alike
in PascalCase, camelCase and kebab-case), import binding or import
path (followed as a default import), or the import those bindings
belong to. `module_path.rs` resolves the specifier (relative, or the
`compilerOptions.paths` of the nearest `tsconfig.json` /
`jsconfig.json` up to the root, comments and trailing commas allowed,
against `baseUrl`; then `.vue`, `.js`, `.ts`, `.jsx`, `.tsx`, `.mjs`
and `index` with each) and follows the name through re-exports (at
most 8 files, each once) to its declaration, a `.vue` file's top or
the top of the last file. A found file replaces the answer; nothing
found leaves it. Package specifiers, `extends`, global components and
`.js` / `.ts` documents are not handled. The Go-to request's
document, kind and position are kept (`goto_ask`) for this; other
answers are unchanged.

## Tests

`querion-lsp` against scripted JSON in-process (framing at every split,
protocol types against the specification's shapes and captured
`rust-analyzer` output, the client's lifecycle); no real server in unit
tests. The binary's process tests run `sh` scripts as servers: spawn,
handshake, `didOpen` and `didChange` received, diagnostics converted,
crash and backoff, the crash limit and `:lsp-restart`, a missing
command, and the group (script and a `sleep` child) gone after
shutdown and after a kill. Since change 051 scripts also answer
definitions and references (UTF-16, a closed non-ASCII file), a rename
across an open document and a closed file and one with a stale version,
a code action resolved and its command run with the server's
`applyEdit` answered, and formatting by range; an external formatter
gets `%{path}`, and format on save gives up after 5 s. Since change 050 scripts also answer hover,
completion (with `additionalTextEdits`, resolved with its `data` byte
for byte) and signature help in UTF-16 onto the right chars; a
completion answer held until two chars were typed lands mapped; a
hover answer after an edit is dropped; a superseded completion is
cancelled on the wire. One test runs the real `rust-analyzer` of
the dev image on a temporary crate: a type error arrives on the right
chars and clears after the fix is saved, and the server exits on
shutdown; a second one hovers a function (markdown with a highlighted
` ```rust ` fence) and completes `len` on a `String`; a third (change 051)
goes to a definition in another file of the crate, renames it in both
files and formats one through rustfmt (in every `make ci` since change
[036](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/036-run-the-rust-analyzer-test.md)). Since
change 174 scripts answer places in missing files (dropped, with `no
definition found`), and a Vetur stand-in answers a component tag with
its virtual file, a `components:` name with its import binding, an
import path with an error (each landing on the component's file, one
through a barrel) and a real place elsewhere (kept).
