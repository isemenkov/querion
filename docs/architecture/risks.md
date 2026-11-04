# Risks

Merged from both research docs. Review when a phase ends.

| Risk | Impact | Mitigation |
|---|---|---|
| Scope creep, solo burnout | Project stalls | Feature tiers in [scope.md](scope.md); phase order in [roadmap](../roadmap.md); plan per change |
| `wgpu` / `winit` / `cosmic-text` / `glyphon` breaking releases | Rework | Only `glyph-render` and the binary touch them; versions pinned (`wgpu` 30.0.1, `winit` 0.30.13, `cosmic-text` 0.19.0, `glyphon` 0.12.0; `winit` 0.31 has a reworked API and is its own change); bumps are planned changes |
| `glyphon` follows `wgpu` majors | A `wgpu` bump waits for a `glyphon` release | Measured in change 025 ([render.md](render.md#wgpu-and-glyphon-churn)): `wgpu` 22–30 shipped a major about every 13 weeks; 6 of 9 broke Glyph's code, 2–4 call sites each, all in `glyph-render`; `glyphon` followed 7 of 9 (median 6 days, at most 61) and skipped 26 and 27. Cadence: bump `wgpu` only with the `glyphon` release for it, at most once per major, never ahead; skip a major `glyphon` skips. Text drawing is one module (`text_draw.rs`); if `glyphon` stops following, an own atlas replaces it there ([render.md](render.md#drawing)) |
| Older Locus or Mesa: `Fifo` without `fifo-v1` waits on frame callbacks and may stall on a hidden workspace | Frozen UI thread while hidden | Glyph's docs name Locus 0.5.28; `GLYPH_PRESENT_MODE=mailbox` as the workaround |
| Mesa / lavapipe bump in the dev image changes blend rounding | PNG reference tests fail without a real regression | Tolerance of 2 per channel; text uses the bundled font only; an image bump that breaks references regenerates them in its own change ([testing](testing.md#png-references)) |
| IME: Locus's `input.input_method` is off by default, or no input method runs | No CJK / compose input via input methods | Locus 0.5.27 offers text-input v3, input-method v2 and virtual keyboard v1 behind the switch; docs say to turn it on and run an input method; keep `winit` IME wiring |
| Clipboard, primary selection | Basic workflow broken | Own `ext-data-control-v1` client since change 023 ([render.md](render.md#platform-integration)); without data-control `+` and `*` work inside Glyph only. `weston` has no data-control, so the second-compositor check below covers no clipboard. Locus may later limit data-control to privileged clients; Glyph would then need a Locus config entry. A paste right after another app takes the selection can read Glyph's old offer and paste nothing |
| Glyph exposes a Locus bug | Hard to tell whose fault | Reproduce under a second compositor (e.g. `weston` nested) before blaming either |
| Crash, kill or logout loses unsaved text | Lost work | Recovery files since change 024 ([files.md](files.md#crash-recovery)): panic hook and fatal exit write synchronously, a kill loses at most 4 s (60 s while typing). No signal handlers yet (`SIGTERM`, `SIGHUP`); stack overflow and `abort` run no hook. `flock` on an NFS home shared between hosts can make a live session look dead |
| Accessibility | Unusable with screen readers | AccessKit spike; component tree designed so it can map to an accessibility tree |
| Huge files, long lines | Freezes | Measured in change 006: text core fine to 1 GB and on a 1 GB line; whole-file features off past 256 MiB ([core.md](core.md#large-files)). Open: a huge grapheme cluster (fuzzed or hostile input) freezes grapheme stepping, 91 ms at 10 MB; cap is a follow-up change. Shaping a 10 000-char line takes 10 ms (K3, [render.md](render.md#measurements)); shaping and highlighting long lines get their own limits (long-line step, S20) |
| C dependencies (`-sys`) | Harder builds | `cargo tree` in `make deps-check`; Tree-sitter accepted as the known one |
| Unmaintained transitive crates (e.g. `ttf-parser` under `fontdb`) | `cargo deny` failures | Documented `deny.toml` ignores with reason, as in locus |
| "Not extensible enough" | Missing workflows | Command registry, keymaps, pipe-to-shell; revisit only with a decision |
