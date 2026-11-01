# LSP (`glyph-lsp`)

Built-in client, sans-io. Source: custom-drawn research, "Advanced
Tooling".

- `glyph-lsp` is a state machine: bytes in, messages and events out. It
  frames JSON-RPC (`Content-Length`), matches responses to requests and
  tracks server capabilities. It spawns nothing and owns no sockets.
- The `glyph` binary spawns servers (stdio pipes) on workers and feeds
  the state machine. A crashed server is restarted with backoff.
- Types: `lsp-types` + `serde_json` (proposed).
- Document sync: `didOpen`, incremental `didChange` from transactions
  (positions in the server's negotiated encoding, UTF-16 by default),
  `didSave`, `didClose`.
- Features by priority: diagnostics, go-to-definition, references,
  hover, completion, formatting, signature help, code actions, rename,
  semantic tokens (on top of Tree-sitter highlights).
- Server per language from `languages.toml` (see [config.md](config.md)).

Tests: a scripted fake server in-process (scripted JSON in, expected
JSON out); no real server in unit tests.
