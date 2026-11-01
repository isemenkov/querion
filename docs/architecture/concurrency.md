# Concurrency

Source: custom-drawn research, "Event Handling and Concurrency Model".
The terminal blueprint's `tokio` is not used.

- **UI thread** runs the `winit` event loop and owns all editor state:
  documents, views, history, UI. It renders. Nothing else changes
  that state.
- **Workers** (`smol` executor on a small thread pool) do anything that
  can block or take long: file read/write, LSP server I/O, large
  Tree-sitter parses, project search, external commands, session save.
- **Messages only.** The UI thread sends a request with the data it
  needs (e.g. a rope clone) and gets a result back on a channel; workers
  never hold references into editor state. Results wake the event loop
  through a `winit` `EventLoopProxy`.
- **Stale results** carry the document version they were computed for
  and are dropped if the document moved on.
- **Events inside the UI thread** (`DocumentChanged`, `Saved`, …) are
  plain dispatch to subscribers, no channel needed.

`tokio` is banned in `deny.toml` to keep one runtime.

## Open questions

- Channel crate: `async-channel` (works with `smol`, used in locus) vs
  `crossbeam-channel`; pick in the plan that adds workers.
