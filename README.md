# Glyph

A custom-drawn desktop text editor in Rust. Glyph takes its frame from
Emacs (documents and views, named commands, layered keymaps, a
minibuffer) and its interaction from Helix (select first, then act;
multiple selections as the normal case). It draws everything itself:
own window through `winit`, GPU rendering through `wgpu`, own text
pipeline. It is not a terminal editor.

Glyph is Wayland only and Linux only. It is built for and tested on the
[Locus](https://github.com/isemenkov/locus) compositor on Arch Linux;
there is no X11, XWayland, macOS or Windows support.

**Status:** scaffold. The workspace, crates, dev container and docs
exist; there is no editor to use yet. See [docs/roadmap.md](docs/roadmap.md).

## Goals

- **Stable and low-maintenance.** A solo-maintained editor that stays
  usable: small dependency set, pure crates that are unit-, property-
  and mutation-tested, every change planned and versioned.
- **Selection-first modal editing.** Normal, select and insert modes.
  Motions create or extend selections; actions such as delete, change
  and yank work on the current selections.
- **Programming support built in.** Tree-sitter highlighting and
  structural text objects, a built-in LSP client, fuzzy picker, splits.
- **Discoverable.** Every action is a named command in a registry; a
  command palette shows commands with their current bindings.

## Non-goals

- No scripting or plugin runtime: no Lisp, Lua, WASM or plugins.
  Configuration is static TOML; flexibility comes from the command
  registry, layered keymaps, the palette and piping selections through
  shell commands.
- No terminal UI, no native widgets, no embedded AI tools.
- No platforms beyond Wayland on Linux.

## Features by priority

| Tier | Features |
|---|---|
| Must | Modal editing (normal, select, insert), rope buffer, selection-first keymap, multiple selections, undo tree, search and replace, Tree-sitter highlighting, fuzzy file picker, splits |
| Should | LSP (diagnostics, hover, go-to-definition, completion), auto-pairs, surround, marks, sessions |
| Could | DAP, file tree panel, embedded terminal, snippets, pipe selection through shell commands |
| Not | Scripting or plugin runtime, embedded AI tools |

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
  commands, which the renderer batches into few draw calls. Glyph owns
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
  `themes/<name>.toml` under `$XDG_CONFIG_HOME/glyph/`, overriding
  built-in defaults. Unknown keys are errors naming file, line and key;
  a bad file keeps the last good config.

Library choices marked proposed in the architecture docs are adopted
one by one, each through its own change plan. Full design:
[docs/architecture/](docs/architecture/README.md).

## Crates

| Crate | Role | Pure |
|---|---|---|
| `glyph-core` | Rope buffer, positions, selections, change sets, undo history | yes |
| `glyph-editor` | Editor state: documents, views, modes, command registry, commands | yes |
| `glyph-config` | TOML settings, keymaps, themes | yes |
| `glyph-syntax` | Tree-sitter parsing, highlights, structural text objects | yes |
| `glyph-lsp` | Sans-io JSON-RPC / LSP client state machine | yes |
| `glyph-render` | `wgpu` surface, text shaping, glyph atlas | no |
| `glyph-ui` | Compositor and components | no |
| `glyph` | Binary: `winit` event loop, worker pool, wiring | no |

Pure crates do no I/O, spawn no threads and never depend on rendering,
UI or windowing crates. Dependencies point downward:

```
glyph         → glyph-ui, glyph-editor, glyph-core, glyph-lsp, glyph-config, glyph-syntax, glyph-render
glyph-ui      → glyph-render, glyph-editor, glyph-config
glyph-editor  → glyph-core, glyph-syntax, glyph-config
glyph-syntax  → glyph-core
glyph-core    → (none)
glyph-config  → (none)
glyph-lsp     → (none)
glyph-render  → (none)
```

`glyph-lsp` talks to `glyph` only through messages. Details:
[docs/architecture/workspace.md](docs/architecture/workspace.md).

## Platform

Glyph uses what Locus offers: `xdg_shell` windows with server-side
decorations (Glyph draws no titlebar), fractional scaling, cursor shape,
clipboard and primary selection, activation, presentation timing,
FIFO present (`fifo-v1`, `commit-timing-v1`, Locus 0.5.28) and dmabuf.
Locus offers `text-input-v3` for IME from 0.5.27 when its
`input.input_method` switch is on; Glyph wires the `winit` IME events.
Details: [docs/architecture/render.md](docs/architecture/render.md).

## Roadmap

1. **Smallest useful editor:** window and GPU surface, text rendering,
   rope document with one selection, normal and insert modes,
   undo/redo, open and save.
2. **Programming support:** multiple selections, motions, select mode,
   Tree-sitter highlighting, LSP foundation, fuzzy picker, splits.
3. **Polish:** surround, marks, sessions, status bar, completion and
   diagnostics popups, profiling.
4. **Optional:** DAP, snippets, pipe to shell commands.

Open questions (damage tracking, `wgpu` churn, accessibility, huge
files) each get a spike before the phase that depends on them. Known
risks: [docs/architecture/risks.md](docs/architecture/risks.md).

## Install

Glyph runs on Wayland and needs a Vulkan driver. All routes build in
Docker; the host needs only `make` and Docker.

Arch package (`glyph-git`, built from the checked-out commit):

```sh
make pkg                                      # target/pkg/glyph-git-*.pkg.tar.zst
sudo pacman -U target/pkg/glyph-git-[0-9]*.pkg.tar.zst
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

Installing over a running Glyph is safe: open windows keep the old
binary until restarted. The desktop entry adds Glyph to the launcher and
to "Open with" for text and source files. Install never changes default
applications; to open text files in Glyph by default:

```sh
xdg-mime default glyph.desktop text/plain
```

Uninstall keeps your files: config in `~/.config/glyph`, sessions,
state and logs in `~/.local/state/glyph`.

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

Glyph bundles the JetBrains Mono font (Regular, 2.304), licensed under
the [SIL Open Font License 1.1](crates/glyph-render/fonts/OFL.txt).

The `glyph` binary includes the crate `nucleo-matcher` 0.3.1, unmodified,
licensed under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/);
its source is at <https://github.com/helix-editor/nucleo> and
<https://crates.io/crates/nucleo-matcher/0.3.1>.
