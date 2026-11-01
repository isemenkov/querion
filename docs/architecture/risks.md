# Risks

Merged from both research docs. Review when a phase ends.

| Risk | Impact | Mitigation |
|---|---|---|
| Scope creep, solo burnout | Project stalls | Feature tiers in [scope.md](scope.md); phase order in [roadmap](../roadmap.md); plan per change |
| `wgpu` / `winit` / `cosmic-text` breaking releases | Rework | Only `glyph-render` and the binary touch them; versions pinned; bumps are planned changes |
| IME: Locus has no `text-input-v3` | No CJK / compose input via input methods | Keep `winit` IME wiring; Locus change 037 adds text-input v3, input-method v2 and virtual keyboard v1 |
| Clipboard, primary selection | Basic workflow broken | Locus supports both; pick a Wayland clipboard crate in phase 1 |
| Glyph exposes a Locus bug | Hard to tell whose fault | Reproduce under a second compositor (e.g. `weston` nested) before blaming either |
| Accessibility | Unusable with screen readers | AccessKit spike; component tree designed so it can map to an accessibility tree |
| Huge files, long lines | Freezes | Benchmarks early; size limit that turns features off |
| C dependencies (`-sys`) | Harder builds | `cargo tree` in `make deps-check`; Tree-sitter accepted as the known one |
| Unmaintained transitive crates (e.g. `ttf-parser` under `fontdb`) | `cargo deny` failures | Documented `deny.toml` ignores with reason, as in locus |
| "Not extensible enough" | Missing workflows | Command registry, keymaps, pipe-to-shell; revisit only with a decision |
