# Glyph — Architecture

Current design. Research in [../research/](../research/) is input only:
its recommendations are proposals until a change plan adopts them, and
items listed under "Open questions" in a topic are claims checked and
found doubtful. Glyph is a custom-drawn GUI editor (`winit` + `wgpu`),
not a terminal editor.

| Topic | File |
|---|---|
| What Glyph is and is not, feature priorities | [scope.md](scope.md) |
| Buffers, views, commands, keymaps, modes | [editing-model.md](editing-model.md) |
| Rope, transactions, undo tree | [core.md](core.md) |
| Window, GPU, text, IME, clipboard | [render.md](render.md) |
| Compositor and components | [ui.md](ui.md) |
| Tree-sitter | [syntax.md](syntax.md) |
| Language server client | [lsp.md](lsp.md) |
| Git repositories, base texts, git-dir watcher | [git.md](git.md) |
| Config files, extensibility | [config.md](config.md) |
| XDG paths, log file | [files.md](files.md) |
| Threads, runtime, message passing | [concurrency.md](concurrency.md) |
| Databases: helper process, protocol, SQLite | [database.md](database.md) |
| Remote projects over SSH and SFTP | [remote.md](remote.md) |
| Crates, layering, dependencies | [workspace.md](workspace.md) |
| Tests, benchmarks, mutation testing | [testing.md](testing.md) |
| Risks | [risks.md](risks.md) |
