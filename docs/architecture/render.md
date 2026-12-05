# Platform and rendering (`querion-render`)

Source: custom-drawn research, "GUI Rendering and Text Shaping
Technology Stack". Target: Wayland only, on Arch Linux, under the
maintainer's compositor [Locus](https://github.com/isemenkov/locus).
No X11 (no XWayland fallback either), no other OSes.

## Locus protocols

What Locus offers decides what Querion can use (checked against
`locus-compositor` 0.5.28):

| Need | Protocol | In Locus |
|---|---|---|
| Window | `xdg_shell` | yes |
| Decorations | `xdg-decoration` | server side always; Querion draws no titlebar |
| HiDPI | `wp_fractional_scale_v1` + `wp_viewporter` | yes |
| Cursor | `wp_cursor_shape_v1` | yes; no cursor theme loading needed |
| Clipboard, primary selection | `ext_data_control_v1` (Querion's choice, change 023); also `wl_data_device`, `zwp_primary_selection_v1`, `zwlr_data_control_v1` | yes; data-control open to every client (`handlers/selection.rs`, read in research for 0.5.22; Locus check of change 023 pending) |
| Focus requests | `xdg_activation_v1` | yes |
| Frame timing | `wp_presentation` | yes |
| FIFO present | `wp_fifo_v1` + `wp_commit_timing_v1` | yes, always on (0.5.28); Mesa's Wayland WSI uses both for Vulkan `FIFO` from Mesa 24.3. Barriers of a hidden surface clear on a timer at its last output's refresh, or 1 s without one |
| GPU buffers | `zwp_linux_dmabuf_v1` | yes |
| IME | `zwp_text_input_v3` | yes (0.5.27), only when `input.input_method` is on (off by default); Locus also offers `zwp_input_method_v2` and `zwp_virtual_keyboard_v1` for the input method |

## Stack

| Layer | Choice | Notes |
|---|---|---|
| Window, input | `winit` 0.30.13 | Features `wayland`, `wayland-dlopen`, `rwh_06` only (no `x11`, no client-side decorations). Used by the `querion` binary only |
| GPU | `wgpu` 30.0.2 | Features `std`, `vulkan`, `wgsl` only. `querion-render` takes any `wgpu` window handle, so it has no `winit` dependency |
| Text | `cosmic-text` 0.19.0 | Features `std`, `swash`, `fontconfig` (`fontconfig-parser`). Font discovery (`fontdb` 0.23), shaping (`harfrust`), outlines (`skrifa`), raster (`swash`), color emoji. See [Text](#text) |
| Querion drawing | Own text pass, `etagere` 0.3.0 | Since change [166](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/166-text-prepare-kept.md): mask and color glyph textures packed with `etagere`, rasterized by `cosmic-text`'s `SwashCache`, glyph instances kept per shaped line, one instanced draw per layer ([Drawing](#drawing)). `glyphon` 0.12.0 drew text from change 013 to 165 |

### `wgpu` and `glyphon` churn

Change 025 (spike K4). What a bump can break, by `grep` over
`crates/querion-render` and `crates/querion` (7 files, all in
`querion-render` except `PresentMode` in the binary):

- `wgpu`: `Instance` (`InstanceDescriptor::new_with_display_handle` /
  `new_without_display_handle`, `InstanceFlags`, `Backends`),
  `RequestAdapterOptions`, `Adapter`, `DeviceDescriptor`, `Device`
  (encoders, textures, buffers, shader module, bind groups, pipeline
  layout, render pipeline, `poll` with `PollType`), `Queue` (`submit`,
  `write_buffer`), `Buffer` (`map_async`, `get_mapped_range`),
  render pass types (`RenderPassDescriptor`, color attachment,
  `LoadOp`, `StoreOp`, `RenderPass` draw calls), texel copies,
  `Surface` (`get_capabilities`, `configure` with
  `SurfaceConfiguration` and `SurfaceColorSpace`,
  `get_current_texture` with `CurrentSurfaceTexture`), `PresentMode`,
  `CompositeAlphaMode`, the quad pipeline's descriptor types.
- The text pass (change 166): its pipeline, shader and bind groups
  in `text_draw.rs`; the glyph textures (`create_texture`,
  `Queue::write_texture`, `copy_texture_to_texture`) in
  `glyph_atlas.rs`. Until change 166, `glyphon`'s `Cache`,
  `TextAtlas`, `TextRenderer`, `Viewport`, `Resolution`, `TextArea`,
  `TextBounds`, `PrepareError` and `RenderError` stood here.

History, release dates from crates.io; call sites are those of
today's code that each major's breaking entries in the `wgpu`
changelog would have changed (read, not compiled):

| `wgpu` major | Released | Breaking entries touching Querion | Call sites | `glyphon` | Lag |
|---|---|---|---|---|---|
| 22 | 2024-07-18 | `RenderPass` lifetime loosened (no edit) | 0 | 0.6.0, 2024-09-17 | 61 days |
| 23 | 2024-10-30 | `entry_point` became `Option` | 2 | 0.7.0, 2024-11-05 | 6 days |
| 24 | 2025-01-15 | `Instance::new` by reference; env handling (`with_env`) | 2 | 0.8.0, 2025-01-21 | 6 days |
| 25 | 2025-04-10 | `poll` reworked (`PollType`, `Result`); `request_adapter` returns `Result` | 3 | 0.9.0, 2025-04-11 | 1 day |
| 26 | 2025-07-10 | none | 0 | none | skipped |
| 27 | 2025-10-01 | `PollType::Wait` with timeout | 2 | none | skipped |
| 28 | 2025-12-18 | none (`immediates`, multiview fields defaulted) | 0 | 0.10.0, 2025-12-18 | 0 days (161 days after 26) |
| 29 | 2026-03-19 | `CurrentSurfaceTexture`; `InstanceDescriptor` constructors; optional bind group layouts | 3 | 0.11.0, 2026-04-13 | 25 days |
| 30 | 2026-07-01 | optional vertex buffer slots; `color_space`; `apply_limit_buckets`; `get_mapped_range` returns `Result` | 4 | 0.12.0, 2026-07-09 | 8 days |

- Nine majors in two years, about one every 13 weeks; 6 of 9 broke
  something Querion uses, 2 to 4 call sites each, 16 in all, all inside
  `querion-render`. `glyphon` supported 7 of 9, usually within a week
  (median 6 days), but skipped 26 and 27; each `glyphon` release also
  moved `cosmic-text` (0.12 to 0.19 over the period).
- No `wgpu` major after 30.0.1 existed on 2026-11-04, so no trial
  bump was run.
- Cadence ([risks](risks.md)): until change 166, `wgpu` was bumped
  only together with the `glyphon` release for it. Since Querion draws
  its own text, a `wgpu` bump is a planned change like any other,
  at most once per major.

`wgpu` provides no 2D renderer. Text was drawn with `glyphon` from
change 013 to 165 and by Querion's own text pass since change 166 (see
[Drawing](#drawing)); Querion also owns a quad pipeline for rectangles
(selections, cursors, panels), since change 014 (S09, see
[Renderer](#renderer)).

## Strategy

- Immediate mode: every frame the compositor asks components to emit
  draw commands; the renderer batches them into few draw calls.
- Full redraw on change, no damage tracking: change 025 (spike K4)
  measured a typing frame at 4K at 1.0 ms on RADV with a full redraw,
  and a damage prototype slower than that, since without buffer age
  it must copy the whole retained image each frame
  ([Typing and damage](#typing-and-damage)). Revisit when `wgpu`
  offers buffer age or partial present.
- Redraw on demand (events, animations), not continuously.
- HiDPI: logical units in UI code, scale factor applied once in the
  renderer (`Viewport::scale`, see [Renderer](#renderer)).

## Frame pacing

Since change 011 (spike K2) the `querion` binary opens one window; since
change 013 (spike K3) it draws a compiled-in sample text, `j` / `k`
scroll it one line; since change 014 (S09) it draws a `Scene` with the
top visible line highlighted and a blinking block cursor over its first
cell; since change 015 (S10) it shows the sample as a scratch document
through the compositor ([ui.md](ui.md#compositor)): `j` / `k` move the
cursor and the view follows it, `i` / `Esc` switch modes and insert
mode types text; since change 016 (S11) keys go through the keymap
([editing-model.md](editing-model.md#keymap)), key repeats like
presses. Since change 054 the sample is gone: a bare start shows the
dashboard over an empty scratch.

Since change [115](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/115-linked-windows.md) one Querion
can own several OS windows ([editing-model.md](editing-model.md#windows)).
The process has one `Gpu` (instance, adapter, device, queue), made with
the first window's surface by `WindowSurface::open`, and one
`TextSystem`; each later window gets its surface from
`WindowSurface::attach(gpu, window, size, forced)`, which refuses a
surface the adapter cannot present to (`is_surface_supported`). Per
window: its `WindowSurface`, its own `Renderer` (atlases and per-frame
buffers, made for that surface's format, so one window's frame never
overwrites another's before it is presented), `Compositor`, scale,
pointer, modifiers, IME state and logo. The binary keeps the shown
window's parts inline and parks the others by editor `WindowId`, as
the editor does with its window state. Every `WindowEvent` makes its
window the active (input) or shown (redraw, resize, scale) one before
it is handled. Each window has its own `request_redraw` and
`pre_present_notify`, so a hidden window's missing frame callback holds
only its own redraws. One blink timer: the window with the keyboard
focus (the one focused last) blinks, the others draw their cursor steady.
A window that cannot open closes its editor window with the message; the
first one failing fails the start as before.

- Draws only on `WindowEvent::RedrawRequested`; anything that changes
  the picture calls `request_redraw`. `ControlFlow::Wait`, or
  `WaitUntil` the next animation deadline. No frame loop.
- `Window::pre_present_notify()` right before each present: `winit`
  asks Locus for a frame callback and holds the next `RedrawRequested`
  until it arrives. Locus sends no frame callbacks to hidden surfaces,
  so a hidden Querion draws nothing in either present mode, and a redraw
  requested while hidden is delivered on return.
- Present mode `Fifo` by default. `QUERION_PRESENT_MODE=mailbox` or
  `fifo` forces one; a mode the surface does not offer is a warning
  and `Fifo`. On Locus 0.5.28 Mesa paces `Fifo` with `wp_fifo_v1` and
  `wp_commit_timing_v1` (one `set_timestamp`, `set_barrier`, two
  `wait_barrier` + commit per frame), and Locus clears the barriers of
  hidden surfaces on a timer, so `present` never stalls. With the
  frame-callback gate Querion submits at most one frame per refresh, so
  `Fifo` costs no latency over `Mailbox` (measured below). On a Locus
  before 0.5.28, `Fifo` may stall on a hidden workspace:
  `QUERION_PRESENT_MODE=mailbox` is the workaround.
- `desired_maximum_frame_latency = 1`; sRGB surface format preferred.
- Surface results (`wgpu` 30 `CurrentSurfaceTexture`): `Outdated`
  reconfigures and redraws; `Lost` creates the surface again and
  redraws; `Suboptimal` presents, then reconfigures; `Timeout`
  (`warn`) and `Occluded` (`debug`) skip the frame; `Validation` is
  fatal. `Resized` and `ScaleFactorChanged` reconfigure to the new
  physical size (at least 1×1).
- Cursor blink: 500 ms per phase, stops (visible) after 10 s without a
  key press, restarts on the next key. Since change 014 it shows and
  hides the stand-in block cursor (before, it dimmed the background);
  since change 015 it hides the editor pane's cursors.

### Targets and measurements

Measured 2026-11-02 on Locus 0.5.28, 60 Hz output, `make run` debug
build (wgpu validation on), Mesa 25.0.7 from the dev image, on RADV
(Radeon R7 240, Oland) and lavapipe (`VK_ICD_FILENAMES`). Keys came
from `wtype` through Locus's virtual keyboard: 20 single presses 300 ms
apart and one 10 s hold (Locus key repeat), 257 presses per run;
workspaces switched with `locusctl`. Key to frame shown is
`wl_keyboard.key` to the `wl_callback.done` after the commit carrying
that frame, from `WAYLAND_DEBUG=1`. Context switches are summed over
`/proc/<pid>/task/*/status`, UI thread in brackets.

| Measure | Target | RADV Fifo | RADV Mailbox | lavapipe Fifo | lavapipe Mailbox |
|---|---|---|---|---|---|
| Key to frame submitted, p50 / p99 / max | under 4 ms | 1.56 / 2.22 / 2.38 ms | 1.51 / 2.30 / 2.41 ms | 2.37 / 3.02 / 3.12 ms | 2.35 / 2.82 / 4.94 ms |
| Key to frame shown, p50 / max (20 presses) | ≤ 21 ms at 60 Hz | 16.4 / 23.2 ms | 14.4 / 23.3 ms | 19.1 / 26.4 ms | 18.2 / 25.5 ms |
| FIFO protocols in use | under Fifo only | yes | no requests | yes | no requests |
| Redraw waits for the frame callback | always | yes: no frame request or second buffer before the previous `done` | yes | yes | yes |
| Commits while hidden 70 s (blink running the first 8 s) | none | 0 | 0 | 0 | 0 |
| First frame after return to the workspace | at once | +10 ms | +6 ms | +13 ms | +3 ms |
| Context switches, visible blink, 8 s | about 2/s on the UI thread | 53 (53) | 52 (52) | 1376 (93) | 1351 (95) |
| Context switches, hidden blink, 8 s | timer only | 17 (17) | 16 (16) | 16 (16) | 16 (16) |
| Context switches, hidden idle and visible idle, 60 s each | zero | 0 and 0 | 0 and 0 | 0 and 0 | 0 and 0 |
| Startup to first present | recorded | 137 ms | 97 ms | 108 ms | 151 ms |

Findings:

- Key to submit is well under 4 ms for a clear-only frame; that is the
  floor S09 and S35 build on.
- Key to frame shown has p50 under one refresh, but the worst press is
  2–5 ms past 21 ms in every mode: a press that lands just after a
  frame callback waits a full refresh for the next one. `Mailbox` does
  not avoid it, since the frame-callback gate paces both. Kept as the
  target; S35 measures it with `wp_presentation` feedback.
- A visible blink costs about 3 UI-thread wake-ups per phase (timer,
  frame callback, presentation feedback), 6.5/s, not 2/s; hidden, only
  the timer (2/s). lavapipe adds its 20 `llvmpipe` worker threads and
  a second `querion` thread (driver side) per frame. Without input or animation nothing wakes,
  visible or hidden.
- `WindowEvent::Occluded` never fired on Wayland with `winit` 0.30.13;
  the frame-callback gate alone keeps a hidden window from drawing.
- Present mode stays `Fifo`: same latency as `Mailbox`, no stall while
  hidden on Locus 0.5.28.

## Renderer

Since change 014 (S09). Modules `querion_render::scene`, `quad`, `shape`,
`renderer`; `text_draw` draws the text runs.

- A frame is a `Scene { background, layers }` in logical pixels. Each
  `Layer` holds a `base` (since change
  [167](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/167-code-block-opaque-fill.md)), `under` quads, `images` (since change
  [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md)), `shapes` (since
  change [057](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/057-shape-pipeline.md)), `text` runs
  and `over` quads, drawn in that order; later layers cover earlier ones. No z-index sort:
  selections and the current line go under text, a bar cursor over it,
  popups and pickers are later layers. The types are plain data with no
  GPU types, so `querion-ui` builds and snapshots scenes without a
  device.
- `Rgba` is sRGB with straight alpha. On an sRGB target (the surface K2
  picked, the PNG tests) quads and the background are converted to
  linear on the CPU; on a non-sRGB target the sRGB values go as they
  are. Text colors go to the text pass as sRGB bytes, which its
  shader converts to linear on an sRGB target, as `glyphon`'s
  `ColorMode::Accurate` did (since change 166 they also stay as they
  are on a non-sRGB target, as quads do).
- `Renderer::prepare(gpu, &mut TextSystem, &Scene, Viewport)` then
  `render(&mut RenderPass)`; `Viewport { size (physical), scale }`.
  `Gpu::draw` / `WindowSurface::draw` clear to the scene's background
  and run the pass callback. A text failure (glyph texture full, a run
  naming lines that were not shaped) is returned as
  `RenderError::Text`; quads, images and shapes are drawn regardless.
- Quads: own WGSL pipeline, one instance per rectangle (physical
  `[left, top, right, bottom]`, premultiplied color, premultiplied
  color outside a corner and the corner's arc, 64 bytes, written with
  `f32::to_ne_bytes`), a 4-vertex triangle strip from `vertex_index`,
  premultiplied-alpha blending, a viewport uniform. One instance
  buffer for the frame, grown by doubling and never shrunk; one draw
  per non-empty group.
- Base quads (change [167](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/167-code-block-opaque-fill.md)):
  `Layer::base` is a `Base { color, quads }`, translucent quads meant
  to be blended in order over `color`, which must be what lies under
  them (the scene's background where no earlier layer or quad draws).
  `prepare` flattens them on the CPU (`quad::flatten`): a sweep over
  bands at every physical top and bottom edge, per band cells at the
  left and right edges of the quads crossing it, each cell's quads
  composited bottom up over `color` as the clear stores it, in the
  target's blend space (linear on an sRGB target). A corner's color
  and outside are both composited over what lies under it, and quads
  over a corner go over both, since blending is affine in what it
  covers; the arc stays the corner square's. Cells of one look join
  across, then down (equal left and right edges). The disjoint opaque
  pieces are drawn first in the layer by a second pipeline of the same
  shader without blending: each pixel is written once, where stacked
  blended quads wrote it once per quad. A cell under a second corner
  keeps its quads from that corner on as pieces blended over it (one
  instance draws one arc). The pane puts its row backgrounds and marks,
  the current line and the code block tints in its base over the
  theme's background; everything drawn after the tints (the cursor
  block's rule, inline changes, conflicts, search hits, selections)
  stays in `under`. Images equal the blended ones within 2 per
  channel (no 8-bit rounding between quads).
- Rounded corners (change 146): a `Quad` may carry a `Corner`
  (`CornerAt`, its `square` in logical px, outside color). The quad
  may be any part of the square (change
  [152](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/152-code-block-corners.md)), so one arc can
  span several quads. The encoder snaps the square like a rect; the
  radius is its shorter physical side and the arc's center lies one
  radius in from its `at` corner on both axes; the
  fragment shader takes the distance past the arc, covers the pixel by
  `clamp(0.5 - distance, 0, 1)` (one physical pixel of anti-aliasing)
  and mixes the outside and inside colors by that, both premultiplied,
  so a corner quad is one write per pixel blended like any quad. The
  UI draws a box's corner squares this way, cut into pieces by its
  slices, the box's color inside and the box around it outside.
- Fractional scale: each quad edge is `round(v × scale)` on its own,
  so 1 px selection edges and cursors stay crisp and adjacent quads
  share an edge; a quad thinner than half a physical pixel is dropped.
  Text is shaped and cached in logical units; the text pass
  rasterizes at `font size × scale` and places glyphs, so a scale
  change reshapes nothing. Clip rectangles snap like
  quads.
- Text runs: a `TextRun` names a range of the lines of the last
  `shape_visible`, an origin, a clip rectangle and a color; its lines
  are one line height apart, so the UI splits a view's text at the
  gaps between rows into runs of their own (change
  [147](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/147-code-block-vertical-padding.md)). One
  text area per line of a run over that line's own `Buffer` in the
  line cache; every layer's glyphs share one atlas and one instance
  buffer, a draw range per layer. Since change
  [109](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/109-kept-line-buffers.md) `prepare` borrows
  the lines in place; a line in two runs, or shown twice, is one
  buffer in two areas.
- Images (change [053](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/053-start-dashboard.md), the
  dashboard's logo): `Image` is width, height and straight-alpha sRGB
  RGBA8 pixels, no file format, so the crate stays format-free and the
  binary decodes. `Renderer::add_image(gpu, &Image) -> ImageId` makes
  one texture with its whole mip chain, built on the CPU with an
  area-weighted box filter (odd sizes keep their mean; texel spans in
  exact integer units, so no tap rounds past the row) in
  premultiplied colour: linear light in `Rgba16Float` (packed with a
  round-to-nearest-even `f16` conversion; `f16` is not stable on the
  pinned toolchain) for an sRGB target, the sRGB values in
  `Rgba8Unorm` for another. Premultiplying before filtering keeps
  transparent edges from darkening, and filtering in linear light keeps
  scaled-down art from going dark. `ImageId` carries the image's size
  so the UI can keep its aspect. `remove_image` frees the texture;
  draws of an id the renderer no longer holds are left out. A layer's
  `ImageDraw { image, rect }`s are drawn after its `under` quads by
  their own pipeline (one instance per draw, a viewport uniform, one
  bind group per image, a linear sampler with linear mipmaps,
  premultiplied blending), the rect snapped to physical pixels like a
  quad. No clip: the UI fits the rect.
- Shapes (change [057](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/057-shape-pipeline.md), for
  Glyph's git log graph; now the picker's tree guides and the code
  block boxes): `Shape::Segment { from, to, width, color }` (round
  caps), `Curve { from, c1, c2, to, width, color }` (a cubic Bézier),
  `Circle { center, radius, ring: Option<f32>, color }` (a disc, or a
  ring that wide centered on the radius) and `RoundBox { rect, radius,
  color }` (radius at most half the shorter side), in logical pixels
  with straight sRGB colour like `Quad`. Drawn after a layer's images
  and before its text, so text lies over badges and lanes and `over`
  quads stay on top. One WGSL pipeline from signed distance fields
  (Inigo Quilez's segment, circle, ring, rounded box and quadratic
  Bézier): one 68-byte instance per piece (physical bounds, three
  points, half stroke, radius, premultiplied colour, kind), a quad
  over the piece's bounds plus 1 px from `vertex_index`, coverage
  `clamp(0.5 - d, 0, 1)` with `d` in physical pixels, so edges are
  1 px soft at any scale. Premultiplied blending, a viewport uniform,
  one instance buffer per frame grown by doubling, one draw per
  non-empty layer. A cubic is split on the CPU into equal parameter
  steps, each drawn as the quadratic closest at its middle: two steps,
  more when `√3/36 · |p3 − 3p2 + 3p1 − p0| / n³` (the largest gap
  between a cubic and that quadratic) exceeds 0.25 physical px, at
  most 64. The quadratic distance refines its roots with two Newton
  steps, since the closed form loses precision on curves close to
  straight. Points are scaled and not rounded (rounding would bend
  curves): a 1 px line is crisp only when centered on a pixel centre
  (`x.5` at scale 1). Strokes thinner than half a physical pixel are
  drawn half a pixel wide, so thin lines never vanish. Shapes with a
  value that is not finite, a disc of no radius and a box of no area
  are left out. No clip, as images: the UI keeps shapes inside its
  area.
- The logo assets: `assets/querion_logo_on_dark.png` (light letters) and
  `assets/querion_logo_on_light.png` (dark letters) are the source art,
  1402 × 1122 RGBA on transparent, named by the background they suit.
  The binary compiles in only the on-dark one as it is (about 500 KiB),
  the theme being dark, so the logo stays sharp up to 1122 physical
  pixels high (change
  [210](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/210-sharp-dashboard-logo.md); before it a
  512 px high copy). The on-light art waits for a light theme.
- Resizing (change [210](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/210-sharp-dashboard-logo.md)):
  `resize(&Image, width, height) -> Image` resamples on the CPU with a
  separable Lanczos3 filter (`sinc(x) · sinc(x / 3)`, its support
  widened by the shrink factor when downscaling, weights normalized
  per output pixel, edge taps dropped) on premultiplied linear light in
  `f32`, horizontal pass then vertical, clamped to `[0, alpha]` so the
  filter's overshoot leaves no halo on transparent edges, back to
  straight sRGB RGBA8; the same size returns the input. The binary
  draws the dashboard's logo from a copy of exactly the physical
  pixels it covers: drawn 1:1 the sampler reads level 0 at texel
  centres, so the mip chain's box filter never softens it.
- Tests: `crates/querion-render/tests/png.rs` renders scenes on lavapipe
  into an `Rgba8UnormSrgb` target and compares with PNGs in
  `tests/png/` ([testing](testing.md#png-references)).

## Text

Decided by spike K3 (change 013). Module `querion_render::text`
(`TextSystem`, `Carets`) and `querion_render::text_draw` (`TextPass`).

### Layout: shape the visible lines only (option B)

- The text lives once, in the rope. Each frame the caller passes the
  visible lines as `(line index, &str)` or `(line index, &str,
  &[ColorSpan])` to `TextSystem::shape_visible`; `querion-render` has no
  rope type.
- Line cache: one shaped and laid-out `cosmic-text` `BufferLine` per
  distinct line text and spans, the only line of its own `Buffer`
  (metrics of the settings it was shaped with) so a frame draws it in
  place, keyed by a hash of the text, the color
  spans plus family, size, line height, tab width and ligatures; a hit
  also compares the text and the spans.
- Syntax colors (change
  [032](../plans/glyph/032-tree-sitter-highlighting.md)): each
  `ColorSpan { bytes, color, face }` becomes an `Attrs::color` span in
  the line's `AttrsList`; the text pass draws a glyph in its
  `color_opt` and the rest in the run's color. Color does not split shaping runs
  (`Attrs::compatible` compares family, stretch, style and weight
  only), so a ligature across a color change stays one glyph in the
  first char's color. A recolored line (a new parse) misses the cache
  and is shaped again.
- Faces (change [149](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/149-theme-font-styles.md)):
  `Face` is `Regular` (default), `Bold`, `Italic` or `BoldItalic`;
  the span's attrs get `Weight::BOLD` and `Style::Italic` to match.
  Weight and style do split shaping runs, so a ligature across a style
  change splits into its chars, as in JetBrains IDEs. The face is part
  of the span, so of the cache key and compare. Icons keep their own
  span (size, regular face). Measured below: 200 lines shaped cold
  with every word in its own span take 7.1–7.6 ms all regular and
  8.8–9.4 ms with the four faces in turn (6.5 ms without spans);
  only cache misses pay it.
  Least recently used entries go once the cache holds more than
  `max(256, 3 × visible lines)`. Equal lines (blank lines, `}`) share
  one entry. Scrolling one line shapes one line.
- No wrap (`Wrap::None`), no ellipsis, unhinted, `Shaping::Advanced`.
  `cosmic-text`'s `shape-run-cache` stays off, so nothing is cached
  twice.
- Option A (one `cosmic-text` `Buffer` holding the whole file) was
  measured beside it and not taken: it keeps a second copy of the text
  in `BufferLine`s (48 MB for a 100 000-line, 4 MB file, 12× the text;
  a 1 GB file cannot open), `set_text` takes 32 ms for that file, and
  after any line edit `shape_until_scroll` scans every line for stale
  shaping. Its one-line edit is faster (7 µs against 55 µs) because B
  rehashes all visible lines each frame; both are far under the 1 ms
  target. Keying the cache by line and rope revision instead of text
  would remove that cost if S10 needs it. Since S10 (change 015) the
  editor pane also copies each visible rope line into the frame's
  reused line buffer before shaping.

### Drawing

Since change [166](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/166-text-prepare-kept.md) Querion
draws text with its own pass in `querion-render`; `glyphon` 0.12 did
from change 013 to 165, redoing every glyph of every visible line each
frame (352 µs of text `prepare` for a typed char at 4K on RADV, change
[165](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/165-text-prepare-research.md)).

- Areas: `TextPass::prepare` takes the font system and the visible
  lines from `TextSystem` at once and makes one area per line of each
  run: line `k` sits below the run's origin by the heights of the run's
  lines before it (each layout line's `line_height_opt`, else the
  buffer's line height), as they would stack in one buffer, with the
  run's clip and color. Nothing is reshaped, moved or cloned (change
  [109](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/109-kept-line-buffers.md)).
- Querion atlas (`glyph_atlas.rs`): a mask texture (`R8Unorm`) and a
  color texture (`Rgba8UnormSrgb`, color emoji, which `swash` reads
  from Noto Color Emoji's CBDT), packed with `etagere`'s bucketed
  allocator, rasterized by `cosmic-text`'s `SwashCache`, keyed by its
  `CacheKey`. Each starts at 256² and doubles on a failed allocation,
  copying itself into the larger texture so places stay, up to 4096²
  for masks and 2048² for color (16 MiB each) or the device limit.
  Full at the cap, the atlas is cleared whole and starts a new epoch;
  the frame is built again once, and a frame whose own glyphs do not
  fit is `TextDrawError::AtlasFull` (logged at `debug` with the
  epoch). No per-glyph use marks: an editor's glyph set is small, and
  marking each frame's glyphs was the cost this pass removes.
- Kept instances: each line cache entry keeps its glyph instances
  (quad relative to the line's origin, atlas place, own color if any)
  for up to four (scale, origin fraction, atlas epoch) variants, the
  most recently used kept. An area's origin splits into whole pixels,
  towards zero, and the fraction left; the variant is placed for the
  fraction as `glyphon` placed glyphs (`LayoutGlyph::physical`, the
  `CacheKey`'s subpixel bin, `line_y` rounded) and the whole pixels
  move it, so glyphs and places equal `glyphon`'s. Epochs are unique
  across atlases, so two renderers over one `TextSystem` never share
  instances. Each entry carries a generation, new each time a line is
  shaped, so a line reshaped under the same key is told apart.
- Frame assembly: per area, the variant's instances moved into place,
  the layout run left out when outside the area's bounds and each
  glyph cut to the bounds within the screen, as `glyphon` did. Per
  layer the last frame's areas are kept with (line key, generation,
  origin, clip, color) and their byte range: an area equal at the
  same index copies its bytes, layers equal to the last frame's at the
  same place, from the first on, are left as they are (a blink or a
  hover copies and writes nothing), and only byte ranges that moved or
  changed are written, joined across gaps under 4 KiB, one
  `write_buffer` each.
  The frame's size, scale and atlas epoch must equal the last frame's
  for any reuse. Instances are 24 bytes (position, size, atlas place,
  color, mask or color), one buffer for every layer grown by doubling,
  a draw range per layer.
- Shader (`text.wgsl`): one instanced triangle strip per glyph, the
  texel fetched with `textureLoad`, mask coverage times the text color
  (converted to linear on an sRGB target), color glyphs as they are,
  alpha blended. Glyphs land on integer physical pixels at the
  viewport's scale.
- The text draws in the same render pass as the clear
  (`Gpu::draw` / `WindowSurface::draw` take a pass callback). There is
  no `Renderer::trim` (since change 166); `Renderer::render` keeps its
  `Result` though nothing in it fails any more.
- Costs (change 165): own code for what `glyphon` maintained, and its
  glyph rasterization bugs are Querion's; in return a `wgpu` bump no
  longer waits for a `glyphon` release ([risks](risks.md)). Line cache
  entries grow by their instances, under 1 MiB at 4K.

### Char offsets and x (`Carets`)

Built per line from `LayoutGlyph` `start` / `end` (byte offsets of the
glyph's cluster), `x`, `w` and bidi `level`, the first time a frame asks
for them, and kept with the shaped line in the line cache until it is
evicted (change [097](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/097-frame-hot-paths.md)): the
layout is made once when the line is shaped, so they cannot go stale.

- Glyphs with the same `start..end` form one cluster (left edge to
  right edge).
- A cluster holding several graphemes (a ligature that became one
  glyph) is split evenly between them, so a caret can sit inside `->`
  without turning ligatures off.
- Inside a grapheme (combining mark, ZWJ emoji) there is no position:
  every offset in it maps to the grapheme start's x.
- An RTL cluster (odd level) starts at its right edge; offsets stay in
  logical order and `cosmic-text` reorders for display. Bidi cursor
  motion is not handled (same as Helix); logical order only.
- `offset(x)` picks the nearest boundary in the cluster under `x`;
  right of the line is the line end, left of it the line start.

What the fonts did (dev image, JetBrains Mono 14 px):

- Ligatures: JetBrains Mono's `calt` alternates are applied (glyph ids
  change for `->`, `!=`), but one glyph per char, each in its own
  cluster; the even split never triggers with it and is covered by a
  unit test.
- `e` + U+0301 and 👩‍💻 are one cluster each; the emoji comes from Noto
  Color Emoji through `cosmic-text`'s fallback.
- Arabic (`مرحبا`, Noto Naskh Arabic by fallback): odd levels, one
  cluster per letter, x decreasing with the offset.
- Tabs: shaped as a space, advanced to the next stop at
  `tab_width × space advance`, so columns in a monospace font: `\tx`
  and `ab\tx` put `x` at column 4, `abcd\tx` at column 8
  (`tab_width` 4).

### Fonts

- `fontdb` through `cosmic-text`'s `FontSystem`. `cosmic-text`'s
  `fontconfig` feature (on explicitly since change 166; `glyphon` turned
  it on before) turns on `fontdb`'s, which is `fontconfig-parser`: a
  pure Rust reader of `fonts.conf` for font directories, not the C
  library, so no aliases and no fontconfig fallback order. Fallback is
  `cosmic-text`'s own per-script list, with the bundled icon family
  put first in its common list since change 075 (below). Loading the system fonts takes
  about 60 ms in a debug build in the dev image. Since change 017 it
  runs on a worker at startup, overlapping window and GPU setup; the
  first frame waits for it ([concurrency](concurrency.md)).
- Family, size and ligatures come from `config.toml` (`font-family`,
  `font-size`, `ligatures`, see [config](config.md#configtoml)) since
  change 014. A family no loaded font has is a `warn` and
  `cosmic-text`'s monospace choice. Line height is derived:
  `round(font-size × line-height)` logical px (14 at the defaults 11.5
  and 1.2; `line-height` since change 118). `cosmic-text` centres the
  glyphs in the line, so extra height splits above and below; the
  icon face keeps its size from `font-size`.
  `ligatures = false` turns off `calt`, `liga` and `dlig` through
  `Attrs::font_features`; the setting is part of the line-cache key.
- Bundled font (change 014): JetBrains Mono Regular 2.304, the
  upstream release's `fonts/ttf/JetBrainsMono-Regular.ttf` (SHA-256
  `a0bf60ef…898d138f`, 273 900 bytes) with its `OFL.txt`, in
  `crates/querion-render/fonts/`, compiled in with `include_bytes!`.
  `TextSystem::new` loads it after the system fonts, so the default
  family exists on any system. Debian's `fonts-jetbrains-mono` is a
  rebuild from source with a different hash, so it is not the copy
  bundled. `TextSystem::bundled_only` loads only it: unit and PNG tests
  use it, so they do not depend on the image's font packages. Only
  Regular is bundled; bold and italic theme styles are deferred (change
  [032](../plans/glyph/032-tree-sitter-highlighting.md)).
- Bold, Italic and Bold Italic faces (change
  [149](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/149-theme-font-styles.md)): JetBrains Mono
  2.304 `fonts/ttf/JetBrainsMono-Bold.ttf` (277 828 bytes, SHA-256
  `5590990c82e097397517f275f430af4546e1c45cff408bde4255dad142479dcb`),
  `-Italic.ttf` (276 840 bytes,
  `9d0a1f7a708e6af183f1193b7e81d40da294f5c67682c085d8401c60aac8ded4`)
  and `-BoldItalic.ttf` (279 832 bytes,
  `4039d5ce0ed225bf9c8b2c8c6436290ae2f356b7e90d70fa666227238324aa3b`)
  from the release archive `JetBrainsMono-2.304.zip` (SHA-256
  `6f6376c6ed2960ea8a963cd7387ec9d76e3f629125bc33d1fdcd7eb7012f7bbf`),
  whose Regular matches the bundled one byte for byte and whose
  `OFL.txt` is the one already bundled. Static faces, compiled in
  and loaded with Regular, so the bundled database holds five faces.
  All four have the same 600-unit advance: a styled line is as wide as
  the plain one. `fontdb` matching picks a family's bold or italic face
  by weight and style, so an installed `font-family` with those faces
  uses them. A family without an italic face is slanted by
  `cosmic-text` 0.19.0 (`CacheKeyFlags::FAKE_ITALIC`, a 14° skew at
  raster time); one without a bold face draws bold spans in its
  regular weight (no synthetic bold). A bold face wider than the
  regular one would break the cell grid; common coding fonts keep one
  advance, and nothing enforces it.
- Icon face (change [075](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/075-nerd-font-icons.md),
  file type blocks since change
  [160](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/160-file-type-icons.md)): three blocks of
  `SymbolsNerdFontMono-Regular.ttf` from the Nerd Fonts v3.5.1
  `NerdFontsSymbolsOnly.tar.xz` (archive SHA-256 `01172f37…23a69996`,
  font `fe471e53…0df0e749`): Seti-UI and Nerd Fonts' custom icons
  U+E5FA–U+E6BB (194 codepoints), Devicons U+E700–U+E958 (601) and
  codicons U+EA60–U+EC84 (`cod-add` to `cod-new_session`, 540 glyphs).
  `docker/icons-subset.sh` cuts them with `pyftsubset` (fonttools
  4.60.1, in a throwaway `python:3.13-slim` container) into
  `crates/querion-render/fonts/SymbolsNerdFontMono-Icons.ttf` (SHA-256
  `aba02fcf…31ea4c1bc2`, 550 648 bytes; the codicon block alone was
  154 752, the Seti block adds about 63 KB and Devicons about 330 KB),
  compiled in with `include_bytes!` and loaded after JetBrains Mono by
  both constructors. Family `Symbols Nerd Font Mono` (`ICON_FAMILY`),
  blocks `ICONS` (`is_icon(c)`). The script downloads the pinned
  archive and the three icon set licenses, checks every hash, and
  writes the font and the licenses; rerun it to regenerate. Whole
  blocks are kept so later changes pick icons without a new cut.
  Licenses beside it: `NerdFonts-LICENSE`, the archive's own `LICENSE`
  file (MIT, Ryan L McIntyre); `Codicons-LICENSE`, CC BY 4.0 from
  `microsoft/vscode-codicons` v0.0.45 (SHA-256 `af5e0308…92aec665`);
  `SetiUI-LICENSE`, MIT from `jesseweed/seti-ui` `LICENSE.md` at
  commit `2d6c5e68` (SHA-256 `d4d2d888…64575b88`); `Devicons-LICENSE`,
  MIT from `vorillaz/devicons` `LICENSE` at commit `ed0c5672`
  (SHA-256 `508a77d2…5c8874d1`). Attribution: icons are Codicons by
  Microsoft Corporation, CC BY 4.0, Seti-UI icons by Jesse Weed, MIT,
  and Devicons from `vorillaz/devicons`, MIT, through Nerd Fonts; cut to
  the three blocks, otherwise unchanged.
- `IconFallback` (change 075): a `cosmic-text` `Fallback` that returns
  the platform lists with `Symbols Nerd Font Mono` first in
  `common_fallback`. `cosmic-text` 0.19.0 tries the `font-family`
  face first, then script fallbacks (none for private-use chars), then
  the common list, and only then every loaded face. So a user's own
  Nerd Font draws its icons, and any other family falls back to the
  bundled face, never to whichever system font covers the codepoint.
  `TextSystem::new` gets the system fonts from `FontSystem::new()`,
  takes them back with `into_locale_and_db` and builds the
  `FontSystem` again with the bundled faces and `IconFallback`.
- Icon size (change 075): Symbols Nerd Font Mono has no base font, so
  its glyphs are 1 em square (2048 units), 1.67 cells of JetBrains
  Mono. On every settings change `TextSystem` shapes `cod-error` and
  compares its advance with `cell_width`; when they differ, chars in
  the `ICONS` blocks are shaped in their own `Attrs::metrics` span at
  `font-size × cell / advance`, so each icon is exactly one cell in
  any family (8.4 px at 14 px JetBrains Mono), keeping its span's
  color. A Nerd Font Mono family whose icons already are one cell is
  left alone. The size follows family and size, which the cache key
  holds already.
- Startup (change 075, dev image, release, 313 system faces):
  `TextSystem::new` took 20–23 ms with the icon face against 45–62 ms
  for the constructor before it, six runs each: building the font
  database a second time does not slow startup. With the three-block
  face (change 160, same setup) it took
  13.5–22.5 ms against 13.3–17.6 ms with the codicon face alone, six
  runs each: a few ms to parse the larger face.
- `TextSystem::cell_width()` (change 015): the advance of `0` in the
  family in use at the current size, measured on every settings
  change. The editor pane uses it for a block cursor on a line break
  or the end cursor and for a selected line break.
- The dev image adds `fonts-noto-color-emoji` and `fonts-noto-core`
  (Arabic and other scripts, about 54 MB) for the tests that need
  fallback fonts (`tests/text.rs`).

### Grapheme advances

Since change [125](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/125-soft-wrap.md)
`TextSystem::advances()` gives `Advances`: each grapheme's advance in
logical pixels as the system shapes it alone (same family, size,
ligature setting and icon size), cached per grapheme (started over
past 4096), with the tab stop (`tab-width` spaces) and the cell. It
holds a font system of its own over a copy of the font database, so
the editor measures text for soft wrap from any command without
borrowing the `TextSystem`; the binary builds a new one when fonts are
ready and on every change of the text settings. Kerning and ligatures
across graphemes are not measured; soft wrap leaves 1 px of slack.

### Measurements

2026-11-02, dev image (Mesa 25.0.7), `make bench ARGS="--bench text"`
(release), JetBrains Mono 14 px, lines from this repository's sources.
Allocation figures are `divan`'s `AllocProfiler`.

| Measure | Target | Result |
|---|---|---|
| Shape 200 visible lines, option B, cold (empty cache) | recorded | 7.8 ms median |
| … warm (all cached) | under 1 ms | 36 µs |
| … cold, a span per word (change 149, 2026-11-19, `visible_only::cold_*`, medians of two runs) | recorded | no spans 6.5 ms; all regular 7.1–7.6 ms; Regular, Bold, Italic, Bold Italic in turn 8.8–9.4 ms |
| … one line changed | under 1 ms | 55 µs |
| Option A: `set_text` of a 100 000-line file, shape the first 200 lines | recorded | 32 ms, 48.5 MB allocated |
| Option A: one-line edit, `shape_until_scroll` | recorded | 7 µs |
| One 10 000-char line, shaped once | recorded | 9.9 ms |
| 4K frame (3840×2160 `Rgba8UnormSrgb`, 200 lines × 120 columns, 24 000 glyphs, warm): `prepare` + `render` + submit + `poll(Wait)` | under 4 ms on RADV | RADV (R7 240, Oland): 3.8–4.4 ms median over runs, of which `prepare` 2.5 ms; lavapipe 34.6 ms |
| Key to frame submitted with text, p50 / p99 / max (261 presses) | under 4 ms | debug build: RADV 5.55 / 11.95 / 16.57 ms, lavapipe 9.88 / 17.03 / 20.09 ms; release build: RADV 1.34 / 2.24 / 2.35 ms, lavapipe 4.13 / 5.41 / 5.84 ms |
| Startup to first frame with text | recorded | debug: RADV 496 ms, lavapipe 757 ms; release: RADV 127 ms, lavapipe 332 ms |
| Max 2D texture size | atlas fits | 4K target and atlas fit on Oland (no limit hit) |
| 4K frame with 200 quads (change 014): the frame above through `Renderer`, plus one quad of 1280 × 10.8 px at alpha 160 under each line | under 4 ms on RADV | 2026-11-03: RADV 4.6–5.0 ms median over runs, of which `prepare` 2.7 ms; lavapipe 42.7 ms, `prepare` 3.3 ms |
| Code block tints at 4K (changes 132, 142): `querion-bench`'s nested Rust screen (six deep, 184 `under` quads) through the editor's compositor and `Renderer`, `render` + submit + `poll(Wait)` after one `prepare`, medians over 40 frames, three runs | blocks add under 0.5 ms on RADV | 2026-11-15, RADV (R7 240, Oland): off 0.17–0.25 ms; boxes to the text area's edge (132) 1.72–1.81 ms; boxes ending two cells past the widest row, at least 100 cells (142), 0.61–0.64 ms |
| Code block tints at 4K, full width (change 146): the same screen and timing, headless, and with a 1×1 copy out of the target after each frame, which makes RADV resolve the fast clear as a present does; 200 warm-up frames, medians over 60 | full width adds under 0.8 ms on RADV | 2026-11-18, RADV (R7 240, Oland), clocks on `auto`: headless alone, off 0.22–0.28 ms, 142's edge 0.66–0.75 ms, full width 1.79–1.88 ms (opaque fills 1.69–1.80 ms); with the copy, off 1.74 ms, 142's edge 1.82 ms, full width 1.97 ms (opaque 1.91 ms) at high clock and +0.45–0.50 ms at low clock. In the editor, presented frames at 1906×1042: off 0.93 ms, 142's edge 1.01 ms, full width 0.95–0.98 ms (high clock); 1.72–1.76, 1.93–1.97 and 1.94 ms (low clock) |
| Base quads at 4K and 1080p (change [167](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/167-code-block-opaque-fill.md)): `typing` `full_4k` / `full_1080p`, headless and with `QUERION_BENCH_RESOLVE=1` (a 1×1 copy after each frame), before (0.11.5) and after, two runs each | 4K `type_char` draw at or below 1.7 ms headless | 2026-11-19, RADV (R7 240, Oland): 4K `type_char` draw headless 2412 → 1634 / 1595 µs, `move_cursor` 2363 → 1681 / 1586, `scroll_line` 2453 → 1684 / 1609; resolved 2828 / 2821 → 2045 / 2007 µs; 1080p `type_char` headless 779 → 588 / 558, resolved 842 / 845 → 642 / 646 µs. Quad `prepare` 150 → 201–213 µs (747 base quads flattened). lavapipe 4K `type_char` draw 12.2 ms (change 164's product: 16.6–17.4 ms) |
| 10 000 shapes at 4K, no text (change 057, `shapes_4k`): lane segments, fork curves, dots, rings and 36 × 16 px badges in turn, 40 px cells in rows 8 px apart (about 5 × overdraw), alpha 220 | recorded | 2026-11-13: RADV 3.7 ms median, of which `prepare` 1.9 ms; lavapipe 31 ms, `prepare` 2.6 ms |

Key to frame submitted and startup were measured as in K2 (Locus
0.5.28, `Fifo`, keys from `wtype`: 20 presses of `j` 300 ms apart, a
10 s hold, 5 presses of `k`; window 1906×1042, 53 rows), in the debug
build K2 used and in a release build. Each `j` shaped one line;
the cache ended at 245 lines, about 1 500 glyphs per frame. Text,
ligatures, emoji, Arabic and tabs showed as expected.

200 lines do not fit 2160 px at 20 px, so the 4K bench sets lines
10.8 px apart; glyph size and count are those of 14 px text.

Findings:

- Warm and one-changed frames are far under target; a cold screen
  (opening a file, a jump) costs about 8 ms, two frames at 60 Hz.
- A 10 000-char line costs 10 ms to shape: one such line on screen
  misses a frame whenever it changes. Input for the long-line step.
- Frame time at 4K is dominated by `glyphon`'s per-frame `prepare`
  (CPU), not the GPU.
- With 200 blended quads (about 2.8 million blended pixels, far more
  than an editor frame draws) the 4K frame is 0.6–1.0 ms over the 4 ms
  target on Oland; the quads cost little CPU (`prepare` 2.5 → 2.7 ms),
  the rest is fill on a low-end GPU. Input for S35 (vertex caching per
  line, damage tracking).
- Blended fill cost follows the area covered: code block boxes cut
  from the text area's width to past the code (change 142) took about
  1.1 ms off a 4K Oland frame with the same quad count, measured
  headless.
- Headless frames understate what a cleared pixel costs: RADV clears
  the target with a fast clear and never resolves it when nothing
  reads the target, so pixels left at the background cost almost
  nothing. A presented frame resolves it first, writing every pixel
  still at the clear color. Forcing that resolve in the bench, or
  timing presented frames in the editor, full-width code block boxes
  cost about as much as boxes cut past the code (change 146). Opaque
  fills with blending off saved 1–3 %: Oland is bound by pixels
  written, not by reading them back. What pays is writing each pixel
  once: change 167 composites the stacked backgrounds, current line
  and tints into disjoint opaque pieces, and the 4K typing draw drops
  by about 0.8 ms headless and with the resolve forced alike.
- Clearing to the base color that covers the most pixels and drawing
  the background as quads where no base lies does not pay (change
  167): on the 4K typing screen no base color covers more than the
  background shows, and at 1080p, where one does, the draw is no
  faster headless or with the resolve forced.
- Clocks on `auto` (`power_dpm_force_performance_level`) move between
  states mid-run, by about 3.5 times; compare variants within one run,
  after a warm-up.
- Key to submit with text meets 4 ms only in a release build (RADV
  p99 2.2 ms); the debug build misses it (RADV p50 5.6 ms, against
  1.6 ms for K2's clear-only frame) because shaping and `prepare` run
  unoptimized. Debug startup to first frame grew from 137 ms to
  496 ms the same way. Latency targets are judged on release builds
  from here on; S35 measures them there.

### Typing and damage

Change 025 (spike K4), 2026-11-04, `make bench ARGS="--bench typing"`
(release) in the dev image (Mesa 25.0.7); RADV (R7 240, Oland) with
`QUERION_BENCH_GPU=hardware` in the `gui` container. One editor with
100 000 lines of this repository's sources, the binary's components
(pane, status bar, minibuffer), default theme, JetBrains Mono 14 px,
20 px lines, scale 1, `Rgba8UnormSrgb` offscreen target. Each
iteration presses one key through `Editor::key`: typing alternates
`x` and backspace in insert mode in the middle row, a cursor move `l`
and `h` in normal mode, a scroll `j` on the bottom row. Parts are
medians over 50 iterations: key, `Compositor::frame` (with
`viewports`), `Renderer::prepare`, render + submit + `poll(Wait)` +
`trim`.

Damage prototype (bench only): every quad and text line of the new
scene is hashed with its layer, place and color; the union of the
items only one of the old and new scene has is the damage, one
rectangle. The scene is cut to it (a background quad first, the quads
reaching into it, the text lines within one line of it), drawn with
`LoadOp::Load` and a scissor into a retained texture, which is then
copied whole into a second texture standing in for the swapchain
image. Before timing, each case compares that image with a full
redraw of the same scene six times: equal within 2 per channel.

| Measure | Target | RADV | lavapipe |
|---|---|---|---|
| Type one char, full redraw, 4K: key / frame / `prepare` / draw = sum | under 4 ms on RADV | 11 / 235 / 494 / 295 µs = 1.04 ms | 22 / 270 / 547 / 5 186 µs = 6.03 ms |
| … 1080p | recorded | 10 / 122 / 237 / 229 µs = 0.60 ms | 13 / 152 / 256 / 2 074 µs = 2.50 ms |
| Cursor move, full, 1080p / 4K | recorded | 0.64 / 0.98 ms | 2.51 / 5.96 ms |
| Scroll one line, full, 1080p / 4K | recorded | 0.84 / 1.18 ms | 2.99 / 6.43 ms |
| Type one char, damage, 1080p / 4K (of which draw + copy) | saves 1 ms at 4K | 1.32 (1.01) / 3.83 (3.27) ms | 4.22 (3.79) / 13.6 (12.8) ms |
| Cursor move, damage, 1080p / 4K | recorded | 1.35 / 3.81 ms | 4.24 / 13.96 ms |
| Scroll one line, damage, 1080p / 4K | recorded | 1.70 / 4.99 ms | 6.83 / 20.9 ms |
| Share of the target redrawn | recorded | typing and cursor move 45 % (1080p), 50 % (4K); scroll 97–99 % | same |
| Diff alone, 4K scene (111 items) | recorded | 13–14 µs | 15–16 µs |
| Whole 4K texture copy alone | recorded | 2.38 ms | 3.82 ms |
| Glyphs drawn, typing at 4K, full / damage | recorded | 3 078 / 1 659 | same |
| Surface offers `COPY_DST` (`SurfaceCapabilities::usages`, Locus window) | yes / no | yes | yes |
| Damage sent to Locus (`WAYLAND_DEBUG=1 make run`, typing) | whole buffer or not | whole: every frame `wl_surface.damage(0, 0, INT32_MAX, INT32_MAX)` from Mesa's WSI (237 frames) | whole (197 frames) |

Findings:

- Adoption rule of change 025 not met: a full-redraw typing frame at
  4K takes 1.0 ms on RADV, a quarter of the 4 ms target, and the
  damage prototype is 2.8 ms slower, not 1 ms faster. Full redraw
  stays.
- The copy decides it: copying the retained 4K image alone (2.4 ms on
  Oland) costs more than a whole full-redraw frame. `wgpu` 30 has no
  buffer age, so the swapchain image cannot be assumed to hold the
  last frame and the copy cannot be dropped; even one damaged row
  would not win.
- One union rectangle is too coarse: the status bar changes with
  every key (cursor position), so the union runs from the edited row
  down to it, about half the window. A list of rectangles would fix
  that, not the copy.
- Diffing costs 13 µs at 4K; `prepare` is the largest CPU part
  (0.5 ms at 4K), far below the 2.5 ms of the synthetic 200-line
  frame above (24 000 glyphs against about 3 000 here).
- lavapipe misses 4 ms at 4K (6.0 ms), as it did for the frames
  above; RADV is the target.
- Locus gets whole-buffer damage whatever Querion draws: `wgpu` 30 has
  no partial present (no `PresentRegions` / `incremental_present` in
  `wgpu`, `wgpu-hal` or `wgpu-types`), so Mesa damages the whole
  surface on each present. Both drivers' surfaces offer `COPY_DST`,
  so a retained image could be copied into the swapchain image
  directly, at the copy cost above.

### Profiling

Change [029](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/029-profiling.md) (S35).

- **Frame phases, always on.** `redraw` in the binary stamps five
  points with `Instant::now` and pushes one `FrameSample` per presented
  frame into a ring of the last 1024 (`crates/querion/src/profile.rs`):
  key to frame start (when a key caused the frame), layout (dock and
  view sizes, picker and popup room, `Compositor::frame`), `prepare`,
  draw (render, submit, present notify, present) and key to present.
  Background jobs go into a second ring of 256: `Workers` delivers each
  result of `blocking` and `spawn` with the time from start to
  delivery, and the binary files it under its kind (fonts, open, save,
  disk check, recovery, session write, search, word index, file and
  directory list, picker rank, preview, parse, symbols, file
  operations, format, logo, config); a system paste is timed from the
  request to its answer. Database helper messages, file watches and
  the clipboard's own events are not jobs and are not timed. The rings allocate once.
- **`:profile`** shows key to present p50 / p99, the frame count and the
  build kind (`debug` or `release`) in the status bar, writes the whole
  table (p50, p99, max and samples per phase and job kind, startup to
  first frame) to the log at `info`, then clears the rings. Latency is
  judged on release builds; the build kind keeps a debug number from
  reading as a regression.
- **`make profile ARGS="<file>"`** builds `querion` with the `profiling`
  profile (release plus line tables, not stripped, in
  `profiling/` of the target directory) and runs it under
  `perf record -e cycles:u --user-callchains -F 999 --call-graph dwarf`
  (`PERF_ARGS` overrides) in the `profile` compose service: `gui` plus
  `cap_add: PERFMON`, which lets Docker's seccomp profile pass
  `perf_event_open`. User-space cycles and call stacks only: with the
  host's `perf_event_paranoid` 2 a record that asks for kernel call
  stacks is refused even with `PERFMON`. It writes
  `profile/perf.data`; `make profile-report` opens `perf report` on it.
  DWARF unwinding, not frame pointers: the prebuilt std and Debian's
  Mesa and Vulkan libraries have no frame pointers, so frame-pointer
  stacks would stop inside `wgpu`'s driver calls.
- **Budgets.** `make bench-check` runs the `typing` bench's full-redraw
  cases with `QUERION_BENCH_BUDGET=1`: each case's median sum (key, frame,
  `prepare`, draw) is checked against twice the slowest change 025
  median for its backend and size, rounded up to 0.5 ms, and the run
  exits non-zero after all cases if any missed. Run in `make gui-shell`
  with `QUERION_BENCH_GPU=hardware` for RADV. The budgets are for the
  maintainer's machine; other hardware edits the constants in
  `typing.rs` or leaves the variable unset.

| Backend | 1080p | 4K |
|---|---|---|
| RADV (R7 240, Oland) | 2.0 ms | 2.5 ms |
| lavapipe (dev image) | 6.0 ms | 13 ms |

- **Frame hot paths** (change
  [097](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/097-frame-hot-paths.md)). Bench target
  `frames`: a 4K compositor frame of parsed Rust (20 000 lines) as a
  blink redraws it, medians in the dev container:

| Case | Before 097 | After 097 |
|---|---|---|
| One view | 246 µs | 234 µs |
| Two views side by side, at different lines | 2.16 ms | 521 µs |
| One cursor | 374 µs | 234 µs |
| 10 000 cursors, about 50 on screen | 9.74 ms | 353 µs |
| 10 000 cursors, the primary on screen, the rest below it | not measured | 235 µs |

  Two views ran the highlight query once per pane per frame; each view
  now keeps its own answer. Every range was walked twice per frame;
  now only the ranges reaching the visible lines are. Each visible
  cursor or span rebuilt its line's `Carets`; they are now kept with
  the shaped line. What is left above one cursor is drawing the cursors
  on screen.
- **One rope walk per pane** (change
  [102](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/102-pane-rope-walks.md)). `EditorPane` reads
  the visible lines' char and byte offsets and text from a `LineTable`
  built by one pass over the rope's chunks from the first visible
  line; a line inside one chunk borrows its text from it. Search hits,
  selections, diagnostics and cursors find their line by a binary
  search over the table, the rope only for chars outside it. Medians
  on RADV, `typing` bench, 100 000 lines, two runs:

| Case | Before 102 | After 102 |
|---|---|---|
| `split_4k type_char`: panes `lines` | 190 µs | 38–42 µs |
| `split_4k type_char`: panes `render` | 34 µs | 25–26 µs |
| `split_4k type_char`: frame | 310 µs | 134–144 µs |
| `hits_type_char` frame, 0 hits | 258 µs | 111–112 µs |
| `hits_type_char` frame, 100 000 hits | 444 µs | 124–148 µs |

  About half of what is left in panes `lines` is the gutter and the
  status bar.
- **No fixed cost in `prepare`** (change
  [105](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/105-prepare-fixed-cost.md)). An empty scene
  prepares in under 1 µs on RADV and one quad, image or shape in about
  5 µs (one `write_buffer`, 3 µs). What change 098 took for a fixed
  110 µs is `TextPass::prepare` moving every line of the last
  `shape_visible` out of the line cache and back, about 0.3 µs a line
  whether a run names it or not: 116 µs of the 4K typing frame's
  490 µs `prepare` (215 lines). Quads, images and shapes add nothing
  measurable; the rest is `glyphon`'s per-glyph `prepare`.
- **Shaped lines drawn in place** (change
  [109](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/109-kept-line-buffers.md)): each cache entry
  keeps its line in a one-line `Buffer` and `prepare` hands `glyphon`
  one text area per run line over it, looking up only the lines a run
  names. Medians, `typing` bench, 4K, two runs each:

| Case | RADV before | RADV after | lavapipe before | lavapipe after |
|---|---|---|---|---|
| `prepare_split_4k type_char`: every layer emptied | 116–125 µs | 0.8–0.9 µs | 159–172 µs | 2.2–3.6 µs |
| `prepare_split_4k type_char`: whole | 501–578 µs | 388–447 µs | 580–604 µs | 453–643 µs |
| `prepare_alone_4k visible_400` | 148–167 µs | 0.4–0.6 µs | 208–221 µs | 2.1–2.7 µs |
| `full_4k type_char`: `prepare` | 549–604 µs | 427–468 µs | 708–721 µs | 517–549 µs |
| `full_4k type_char`: sum | 1036–1123 µs | 913–970 µs | 6552–6677 µs | 6367–6532 µs |

  What is left of `prepare` is `glyphon`'s per-glyph work; one run
  per line now costs the same as the runs of the frame.
- **Querion instances kept per line** (change
  [166](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/166-text-prepare-kept.md)): Querion's own text
  pass replaces `glyphon`. Text-only `prepare` at 4K on RADV, two
  runs: a typed char 383–415 → 54–86 µs, a cursor move 430–452 →
  29–33 µs, a blink 386–497 → 16 µs, a one-line scroll 455–492 →
  94–106 µs, a wheel notch 497–503 → 125–128 µs, two panes 816–1076
  → 79–99 µs, the command palette 1270–1592 → 72–73 µs. `full_4k`
  `prepare` 844 → 256–368 µs and sum 3.02 → 2.23–2.67 ms for a typed
  char, 3.02 → 2.60–2.63 ms for a scroll. All cases and lavapipe in
  the plan.
- **A pane's rows built once per frame** (change
  [162](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/162-screen-rows-once.md)). Each pane's
  `Screen` was built nine times per frame, and each build asked the
  rope's tree for every drawn row's line and, with soft wrap on, hashed
  every visible line's text two or more times for the wrap cache.
  `Panes` now builds it once in `shape` and keeps it to `render`
  ([ui.md](ui.md)); `ViewRows` reads the lines' lengths from one pass
  over the rope's chunks and keeps each line's breaks
  ([editing-model.md](editing-model.md)). Medians, 2026-11-19, two
  runs where two are given:

| Case | Before 162 | After 162 |
|---|---|---|
| `frames split_4k 1` (dev container) | 712 µs | 199 µs |
| `frames split_4k 2` | 1.99 ms | 543 µs |
| `frames wheel_wrapped_4k false` | 1.33 ms | 432 µs |
| `frames wheel_wrapped_4k true` | 4.94 ms | 826 µs |
| `frames long_line_4k false` | 818 µs | 229 µs |
| `frames code_blocks_4k true` | 770 µs | 373 µs |
| `frames code_blocks_key_4k true` | 1.08 ms | 668 µs |
| `typing full_4k type_char` frame, RADV | 1577–1595 µs | 632–794 µs |
| `typing full_4k type_char` frame, lavapipe | 1138–1141 µs | 622–634 µs |
| `typing full_1080p type_char` frame, RADV | 511–573 µs | 255–294 µs |
| `typing split_4k type_char` panes `lines` + `render`, RADV | 1207–1248 µs | 644 µs |
| `typing split_4k type_char` frame, lavapipe | 1140–1144 µs | 618–623 µs |

  The 4K typing frame on RADV still misses its 2.5 ms budget (sum
  3.8–4.2 ms): the draw (2.3–2.4 ms) is changes
  [163](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/163-code-block-edges-across-edits.md) and
  [164](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/164-code-block-fill-research.md), `prepare`
  [165](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/165-text-prepare-research.md).
  Since change [168](https://github.com/isemenkov/glyph/blob/master/docs/plans/changes/168-code-block-edges-kept.md)
  documents keep their code block edges across edits: in the dev
  image `typing full_4k type_char`'s key went from 195 to 93 µs and
  its frame from 627 to 415 µs, `frames code_blocks_key_4k true`
  from 526–532 to 404–427 µs (off 200–243 µs).

## Platform integration

| Area | Plan |
|---|---|
| IME | Locus offers `text-input-v3` when `input.input_method` is on and an input method (e.g. fcitx5) runs; with the default config there is no IME. Querion needs nothing more from Locus. The `winit` IME is allowed in insert mode (change 016), in a picker, the explorer's and a panel's filter, and in the text prompts: `:`, search, surround tag, the database's file, statement, container user, export path and form field prompts, and ssh's answer prompt. It stays off in normal mode, where it would route command keys through the input method; in the one-key prompts (quit, recover, file question, the database's questions), where it would hold the key in preedit; and in the secret prompts, since an input method sees and may store what is typed (prediction, history), so a password must not reach it. `ime_prompt` in `app.rs` decides each prompt kind in an exhaustive `match`. `Ime::Commit` goes to `insert_text`, and the cursor area is set from `Compositor::caret()` after a frame when it moved. Preedit is ignored until a later step draws it. |
| Clipboard | `winit` has no clipboard API and does not hand out its connection safely. Since change 023 the `querion` binary's `clipboard` module is a client of its own on a second Wayland connection: it binds `wl_seat` and `ext_data_control_manager_v1` (v1) and gets a data device, so neither window focus nor an input serial is needed. A `querion-clipboard` thread runs `blocking_dispatch` and tracks the current clipboard and primary offers with their MIME types; the UI thread creates sources, calls `set_selection` / `receive` and flushes, never dispatches (a full socket is flushed again from a job). Querion offers `text/plain;charset=utf-8`, `UTF8_STRING`, `text/plain` and accepts the first of them offered (charset compared ignoring case). An app pasting Querion's text gets it written chunk by chunk on a blocking job; a paste is read from a std pipe on a blocking job, at most 256 MiB, UTF-8 only. `cancelled` of the current source ends Querion's ownership. Without the global or the connection, `+` and `*` stay registers inside Querion. No `unsafe`, no new package in the runtime tree (`smithay-clipboard` needed an `unsafe` display pointer, `wl-clipboard-rs` more crates). |
| Decorations | None drawn; Locus draws borders. |
| Accessibility | AccessKit (`accesskit_winit`) is the likely route; validate with a spike. |
| File dialogs | None at first; the minibuffer and picker open files. |

## Open questions

- Answered: research says the editor must "implement
  `zwp_input_method_v2`"; that protocol is for input methods, not apps.
  The app side is text-input-v3, which `winit` handles; the input
  method side (`input-method-v2`) is Locus's job, done in Locus 0.5.27
  behind `input.input_method`.
- Answered by K2 (change 011), the three "to verify" items of the
  frame pacing research: `request_redraw` after `pre_present_notify`
  waits for the frame callback in `winit` 0.30.13; a window blinking on
  a hidden Locus workspace neither blocks the UI thread nor draws, and
  only its blink timer wakes it; key to submit and key to frame shown
  are in [Frame pacing](#targets-and-measurements) (`WAYLAND_DEBUG`,
  since `winit` does not expose `wp_presentation`).
- Research says `winit` gives basic clipboard; it gives none. Answered
  by change 023 (own data-control client, above).
- Research suggests Slint as an accessibility reference; AccessKit is
  the Rust standard and is what `winit` integrates with.
- Answered by K3 (change 013): font discovery is `fontdb` with its
  pure Rust `fonts.conf` reader, no C fontconfig (see [Fonts](#fonts));
  user aliases and fontconfig's fallback order are not honoured.
  Change 014 checked that nothing in the build links them: no crate in
  the tree links fontconfig or freetype (`fontconfig-parser` is pure
  Rust) and the `querion` binary does not load either library. Removing
  `libfontconfig-dev` / `libfreetype-dev` from the dev image is a
  config-only change that rebuilds the image.
- Answered by K3, the three "to verify" items of the layout research:
  200 lines at 4K with option B ([Measurements](#measurements)); cluster
  to char mapping for ligature, ZWJ emoji and Arabic, and `cosmic-text`
  tab handling ([Char offsets and x](#char-offsets-and-x-carets)).
