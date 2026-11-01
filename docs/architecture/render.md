# Platform and rendering (`glyph-render`)

Source: custom-drawn research, "GUI Rendering and Text Shaping
Technology Stack". Target: Wayland only, on Arch Linux, under the
maintainer's compositor [Locus](https://github.com/isemenkov/locus).
No X11 (no XWayland fallback either), no other OSes.

## Locus protocols

What Locus offers decides what Glyph can use (checked against
`locus-compositor` 0.5.22):

| Need | Protocol | In Locus |
|---|---|---|
| Window | `xdg_shell` | yes |
| Decorations | `xdg-decoration` | server side always; Glyph draws no titlebar |
| HiDPI | `wp_fractional_scale_v1` + `wp_viewporter` | yes |
| Cursor | `wp_cursor_shape_v1` | yes; no cursor theme loading needed |
| Clipboard | `wl_data_device` | yes |
| Primary selection | `zwp_primary_selection_v1` | yes |
| Focus requests | `xdg_activation_v1` | yes |
| Frame timing | `wp_presentation` | yes |
| GPU buffers | `zwp_linux_dmabuf_v1` | yes |
| IME | `zwp_text_input_v3` | **no**; planned in Locus change 037 (`input.input_method`) |

## Stack (proposed)

| Layer | Choice | Notes |
|---|---|---|
| Window, input | `winit` | Built with the `wayland` feature only (no `x11`, no client-side decoration feature) |
| GPU | `wgpu` | Vulkan on Linux |
| Text | `cosmic-text` | font discovery (`fontdb`), shaping (`rustybuzz`), raster (`swash`), color emoji |

`wgpu` provides no 2D renderer; Glyph owns a small one: a quad
pipeline for rectangles (selections, cursors, panels) and a glyph atlas
texture filled from `swash` rasters. `glyphon` (cosmic-text on wgpu)
could replace the text half; decide in the first rendering plan.

## Strategy

- Immediate mode: every frame the compositor asks components to emit
  draw commands; the renderer batches them into few draw calls.
- Full redraw on change first; damage tracking only if measurement
  shows it pays (see [roadmap](../roadmap.md) validation items).
- Redraw on demand (events, animations), not continuously.
- HiDPI: logical units in UI code, scale factor applied once in the
  renderer.

## Platform integration

| Area | Plan |
|---|---|
| IME | Locus has no `text-input-v3`, so no IME under Locus. Code keeps the `winit` IME events wired (cursor rectangle every frame) so it works once Locus gains the protocol. |
| Clipboard | `winit` has no clipboard API. Wayland only, so `smithay-clipboard` (data device + primary selection) is the candidate; chosen in a plan. |
| Decorations | None drawn; Locus draws borders. |
| Accessibility | AccessKit (`accesskit_winit`) is the likely route; validate with a spike. |
| File dialogs | None at first; the minibuffer and picker open files. |

## Open questions

- Research says the editor must "implement `zwp_input_method_v2`"; that
  protocol is for input methods, not apps. Apps use text-input-v3,
  which `winit` handles, but Locus does not offer it. IME needs a Locus
  change first (both `text-input-v3` and `input-method-v2`), or is
  dropped from scope.
- Research says `winit` gives basic clipboard; it gives none.
- Research suggests Slint as an accessibility reference; AccessKit is
  the Rust standard and is what `winit` integrates with.
- Font discovery: research prefers `fontdb` alone (no fontconfig, pure
  Rust); fontconfig gives correct fallback and user aliases. The dev
  image has fontconfig installed; decide in the first rendering plan.
