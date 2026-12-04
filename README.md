# Querion

A graphical database client for PostgreSQL, MySQL / MariaDB and SQLite,
in Rust: saved connections, local, over SSH and in Docker containers;
an SQL console with manual commit; result grids; a schema tree;
schema-aware completion; export; and cell editing. Querion draws
everything itself: own window through `winit`, GPU rendering through
`wgpu`, own text pipeline. The SQL console and `.sql` scripts are
edited with a built-in modal editor (select first, then act; multiple
selections as the normal case).

Querion is Wayland only and Linux only. It is built for and tested on the
[Locus](https://github.com/isemenkov/locus) compositor on Arch Linux;
there is no X11, XWayland, macOS or Windows support.

**Status:** Querion starts as the code of
[Glyph](https://github.com/isemenkov/glyph) 0.12.30, a modal text
editor, with its history and its database features. It still carries
Glyph's code editor tools (git, language servers, project search); they
leave in the next change. See [docs/roadmap.md](docs/roadmap.md).

## Coming from Glyph

Querion keeps its own files: config in `~/.config/querion`, state in
`~/.local/state/querion`, and its own keyring entries. To reuse Glyph's
connections, copy them:

```sh
mkdir -p ~/.config/querion
cp ~/.config/glyph/databases.toml ~/.config/querion/
```

Passwords Glyph kept in the keyring are not copied; Querion asks for
them again and offers to keep them.

## Goals

- **Stable and low-maintenance.** A solo-maintained application that
  stays usable: small dependency set, pure crates that are unit-,
  property- and mutation-tested, every change planned and versioned.
- **Drivers apart from the window.** Database drivers run in a helper
  process, `querion-db`; a driver that blocks or crashes does not take
  the window with it.
- **Careful with data.** Manual commit, read-only connections,
  questions before dangerous statements, edits reviewed as the
  statements they become and applied in one transaction.
- **Discoverable.** Every action is a named command in a registry; a
  command palette shows commands with their current bindings.

## Non-goals

- No scripting or plugin runtime. Configuration is static TOML.
- No terminal UI, no native widgets, no embedded AI tools.
- No ER diagrams, no user and permission management.
- No platforms beyond Wayland on Linux.

Full scope: [docs/architecture/scope.md](docs/architecture/scope.md).

## Editing model

- **Documents and views.** A document holds text; a view is a viewport
  onto one document with its own selections and scroll. One document
  can be open in several splits at once.
- **Commands.** Keymaps, the command palette and the minibuffer all
  invoke commands by name. A command reads the current selections and
  returns its effect as a transaction plus new selections, so it can be
  tested without a window.
- **Layered keymaps.** Lookup runs through minor modes, then the major
  mode of the language, then global bindings. Layers are separate from
  the editing mode.
- **Selections.** A selection is a non-empty list of ranges with one
  primary; a single cursor is a list of one.

Details: [docs/architecture/editing-model.md](docs/architecture/editing-model.md).
Every key: [docs/keymap.md](docs/keymap.md).

## Design

- **Text core.** The buffer is a rope (O(log n) edits, cheap snapshot
  clones). Every edit is a transaction: a change set covering the whole
  document plus the selections after it. Change sets compose (to merge
  keystrokes into one undo step) and invert. Undo history is a tree, so
  undoing and then editing starts a new branch and keeps the old one.
- **Rendering.** Immediate mode: each frame UI components emit draw
  commands, which the renderer batches into few draw calls. Querion owns
  a small 2D renderer (a quad pipeline and a glyph atlas); text shaping
  and rasterizing come from `cosmic-text` (proposed). Frames are drawn
  on demand, not continuously. HiDPI through fractional scaling.
- **UI.** A compositor stacks layers: editor panes, then status bar,
  then popups and pickers. Components include the editor pane, gutter,
  scrollbar, status bar, minibuffer, picker, popup and tab bar. They
  return actions to the editor instead of changing its state.
- **Syntax.** One Tree-sitter parser per language, re-parsed
  incrementally from each transaction. Queries give highlights, text
  objects, expand/shrink selection, indentation and injections.
- **LSP.** A sans-io client: a state machine that takes bytes and
  returns messages and events. The binary spawns language servers and
  restarts them with backoff when they crash.
- **Concurrency.** The UI thread runs the event loop and owns all
  editor state. Anything that can block (file I/O, language servers,
  large parses, project search, shell commands) runs on a small `smol`
  worker pool and talks to the UI thread only through messages.
  Results computed for an old document version are dropped. `tokio` is
  not used.
- **Configuration.** `config.toml`, `keymap.toml`, `languages.toml` and
  `themes/<name>.toml` under `$XDG_CONFIG_HOME/querion/`, overriding
  built-in defaults. Unknown keys are errors naming file, line and key;
  a bad file keeps the last good config.

Library choices marked proposed in the architecture docs are adopted
one by one, each through its own change plan. Full design:
[docs/architecture/](docs/architecture/README.md).

## Crates

| Crate | Role | Pure |
|---|---|---|
| `querion-core` | Rope buffer, positions, selections, change sets, undo history | yes |
| `querion-editor` | Editor state: documents, views, modes, command registry, commands | yes |
| `querion-config` | TOML settings, keymaps, themes | yes |
| `querion-syntax` | Tree-sitter parsing, highlights, structural text objects | yes |
| `querion-lsp` | Sans-io JSON-RPC / LSP client state machine | yes |
| `querion-render` | `wgpu` surface, text shaping, glyph atlas | no |
| `querion-ui` | Compositor and components | no |
| `querion` | Binary: `winit` event loop, worker pool, wiring | no |

Pure crates do no I/O, spawn no threads and never depend on rendering,
UI or windowing crates. Dependencies point downward:

```
querion         → querion-ui, querion-editor, querion-core, querion-lsp, querion-config, querion-syntax, querion-render
querion-ui      → querion-render, querion-editor, querion-config
querion-editor  → querion-core, querion-syntax, querion-config
querion-syntax  → querion-core
querion-core    → (none)
querion-config  → (none)
querion-lsp     → (none)
querion-render  → (none)
```

`querion-lsp` talks to `querion` only through messages. Details:
[docs/architecture/workspace.md](docs/architecture/workspace.md).

## Platform

Querion uses what Locus offers: `xdg_shell` windows with server-side
decorations (Querion draws no titlebar), fractional scaling, cursor shape,
clipboard and primary selection, activation, presentation timing,
FIFO present (`fifo-v1`, `commit-timing-v1`, Locus 0.5.28) and dmabuf.
Locus offers `text-input-v3` for IME from 0.5.27 when its
`input.input_method` switch is on; Querion wires the `winit` IME events.
Details: [docs/architecture/render.md](docs/architecture/render.md).

## Roadmap

1. **Import:** Glyph's code and history, renamed, building and passing
   CI.
2. **Trim:** what a database client does not use leaves.
3. **Databases:** cell editing, then a layout made for a database
   client.

Details: [docs/roadmap.md](docs/roadmap.md). Known risks:
[docs/architecture/risks.md](docs/architecture/risks.md).

## Install

Querion runs on Wayland and needs a Vulkan driver. All routes build in
Docker; the host needs only `make` and Docker.

Arch package (`querion-git`, built from the checked-out commit):

```sh
make pkg                                      # target/pkg/querion-git-*.pkg.tar.zst
sudo pacman -U target/pkg/querion-git-[0-9]*.pkg.tar.zst
```

User-local, no root (`~/.local/bin` must be on `PATH`):

```sh
make install       # ~/.local: binary, desktop entry, icon
make uninstall
```

System-wide, `/usr/local` (`PREFIX` and `DESTDIR` work as usual):

```sh
make release                  # build as yourself, never under sudo
sudo make install-system
sudo make uninstall-system
```

Installing over a running Querion is safe: open windows keep the old
binary until restarted. The desktop entry adds Querion to the launcher and
to "Open with" for text and source files. Install never changes default
applications; to open text files in Querion by default:

```sh
xdg-mime default querion.desktop text/plain
```

Uninstall keeps your files: config in `~/.config/querion`, sessions,
state and logs in `~/.local/state/querion`.

## Build

Everything builds and tests in Docker; no Rust toolchain is needed on
the host.

```sh
make docker-build   # dev images
make build          # debug build
make test           # tests (cargo nextest)
make ci             # fmt, clippy, tests, doc tests, cargo deny
make run            # open the editor on the host Wayland (Locus) session
make profile        # record a release editor under perf into profile/perf.data
make bench-check    # typing latency against its budgets
make help           # all targets
```

Tests: property tests for the text core, a scripted fake server for
the LSP client, offscreen rendering on a software adapter compared
against stored images, benchmarks for typing latency and large files,
and mutation testing of the pure crates. See
[docs/architecture/testing.md](docs/architecture/testing.md).

## Contributing

Every code change starts with an implementation plan in
`docs/plans/changes/`, is listed in the roadmap and bumps the workspace
version. Rules: [docs/process.md](docs/process.md). Docs index:
[docs/README.md](docs/README.md).

## License

Licensed under the [MIT license](LICENSE).

Querion bundles the JetBrains Mono font (Regular, 2.304), licensed under
the [SIL Open Font License 1.1](crates/querion-render/fonts/OFL.txt).

The `querion` binary includes the crate `nucleo-matcher` 0.3.1, unmodified,
licensed under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/);
its source is at <https://github.com/helix-editor/nucleo> and
<https://crates.io/crates/nucleo-matcher/0.3.1>.
