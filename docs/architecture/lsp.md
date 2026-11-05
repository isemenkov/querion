# LSP (`glyph-lsp`)

Built-in client, sans-io. Source: custom-drawn research, "Advanced
Tooling". Since change
[034](../plans/changes/034-lsp-foundation.md): diagnostics.

## `glyph-lsp`

A state machine: bytes in, messages and events out. It spawns nothing,
owns no sockets and depends on no Glyph crate; `serde` and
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
  Later changes add the types of their requests. `lsp-types` is not
  used (see [workspace.md](workspace.md#crates-not-taken)).
- `Client`, one per server: `new(Init)` queues `initialize` (client
  info, root URI and one workspace folder, `initializationOptions`,
  capabilities `general.positionEncodings: ["utf-8", "utf-16"]`,
  `textDocument.synchronization.didSave`,
  `textDocument.publishDiagnostics.versionSupport`); `outgoing()`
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
- Server requests are answered so no server waits:
  `window/workDoneProgress/create` and `client/registerCapability` with
  `null`, `workspace/configuration` with one `null` per item, anything
  else with `MethodNotFound`.
- Events: `Ready { encoding, sync, server }`, `Diagnostics { uri,
  version, items }`, `Log { level, text }` (`window/logMessage` and
  `window/showMessage`), `Failed(reason)` (initialize refused),
  `Exited` (`exit` sent).
- `uri_from_path` / `path_from_uri`: `file` URIs (RFC 8089) with every
  byte outside the unreserved set and `/` percent-encoded (RFC 3986);
  an empty or `localhost` authority, other schemes and relative paths
  rejected. URIs stay `String`s.

## Servers in the binary

`crates/glyph/src/lsp.rs`.

- One server per (language, root). The root is the highest directory
  from the file's up to the nearest one holding `.git` that holds one
  of the language's `roots`, else the file's directory, so one
  `rust-analyzer` serves a whole Cargo workspace. The search stats
  files, so it is a blocking job.
- Started on the first `Request::LanguageServer` for its key:
  `std::process::Command` in the root with `process_group(0)`, turned
  into a `smol::process::Command` with piped stdin, stdout and stderr.
  Its process group id goes into `Groups`, a shared list.
- Each server is one async task on the workers owning its `Client`: it
  reads stdout through a `Framer` (concurrently, so the server never
  blocks on output), writes the client's bytes to stdin, logs stderr
  lines at `debug`, and takes commands from a channel (`Open`,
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
- Crash or exit: the server's documents lose their diagnostics and are
  unsynced; restart after 1, 2, 4, 8, 16 s; a sixth crash within 3
  minutes stops it with `<command> stopped after 5 crashes` until
  `:lsp-restart`, which also restarts a running server. A missing
  command logs once and shows `<command> not found`; a refused
  `initialize` shows `<command> failed to start: <reason>`. Neither
  restarts.
- Quit: `Shutdown` to every task (`shutdown`, then `exit`), at most 1 s
  for all, then `SIGKILL` to every process group, which also ends
  their children (rust-analyzer's `cargo check`, the proc-macro
  server). Each task kills its group when its server ends. The panic
  hook kills the live groups on a UI-thread panic (list read with
  `try_lock`). Glyph killed with `SIGKILL` runs no hook: servers see
  end of input on stdin ([risks](risks.md)).

## Features

By priority: diagnostics (change 034), go-to-definition, references,
hover, completion, formatting, signature help, code actions, rename,
semantic tokens (on top of Tree-sitter highlights). Pull diagnostics,
progress, `relatedInformation` and tags are not read yet.

## Tests

`glyph-lsp` against scripted JSON in-process (framing at every split,
protocol types against the specification's shapes and captured
`rust-analyzer` output, the client's lifecycle); no real server in unit
tests. The binary's process tests run `sh` scripts as servers: spawn,
handshake, `didOpen` and `didChange` received, diagnostics converted,
crash and backoff, the crash limit and `:lsp-restart`, a missing
command, and the group (script and a `sleep` child) gone after
shutdown and after a kill. One test runs the real `rust-analyzer` of
the dev image on a temporary crate: a type error arrives on the right
chars and clears after the fix is saved, and the server exits on
shutdown (in every `make ci` since change
[036](../plans/changes/036-run-the-rust-analyzer-test.md)).
