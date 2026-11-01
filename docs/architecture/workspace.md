# Workspace

Cargo workspace, edition 2024, toolchain pinned in `rust-toolchain.toml`
and the dev image. One version for all crates in `[workspace.package]`.

## Crates

| Crate | Role | Pure |
|---|---|---|
| `glyph-core` | Rope buffer, selections, transactions, undo history, modes and commands | yes |
| `glyph-config` | TOML settings, keymaps, themes | yes |
| `glyph-syntax` | Tree-sitter parsing, highlights, structural text objects | yes |
| `glyph-lsp` | Sans-io JSON-RPC / LSP client state machine | yes |
| `glyph-render` | `wgpu` surface, `cosmic-text` shaping, glyph atlas | no |
| `glyph-ui` | Compositor and components (pane, status bar, picker, popup) | no |
| `glyph` | Binary: `winit` event loop, worker pool, wiring | no |

Pure crates do no I/O, spawn no threads and never depend on
`glyph-render`, `glyph-ui` or windowing crates; they are unit-, property-
and mutation-tested. Dependencies point downward: `glyph` → `glyph-ui` →
`glyph-render` / `glyph-core` / `glyph-syntax` / `glyph-config`;
`glyph-lsp` only talks to `glyph` through messages.

## Dependencies

None yet beyond the workspace crates. Candidates from research, each
adopted by its own change plan: `ropey`, `winit`, `wgpu`, `cosmic-text`,
`tree-sitter`, `smol`, `serde` / `serde_json`, `lsp-types`, `toml`,
`proptest`, `insta`.

## Dependency check

Last checked: 2026-11-01
