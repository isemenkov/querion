# Platform and rendering (`glyph-render`)

Source: custom-drawn research, "GUI Rendering and Text Shaping
Technology Stack". Target: Wayland only, on Arch Linux, under the
maintainer's compositor [Locus](https://github.com/isemenkov/locus).
No X11 (no XWayland fallback either), no other OSes.

## Locus protocols

What Locus offers decides what Glyph can use (checked against
`locus-compositor` 0.5.28):

| Need | Protocol | In Locus |
|---|---|---|
| Window | `xdg_shell` | yes |
| Decorations | `xdg-decoration` | server side always; Glyph draws no titlebar |
| HiDPI | `wp_fractional_scale_v1` + `wp_viewporter` | yes |
| Cursor | `wp_cursor_shape_v1` | yes; no cursor theme loading needed |
| Clipboard, primary selection | `ext_data_control_v1` (Glyph's choice, change 023); also `wl_data_device`, `zwp_primary_selection_v1`, `zwlr_data_control_v1` | yes; data-control open to every client (`handlers/selection.rs`, read in research for 0.5.22; Locus check of change 023 pending) |
| Focus requests | `xdg_activation_v1` | yes |
| Frame timing | `wp_presentation` | yes |
| FIFO present | `wp_fifo_v1` + `wp_commit_timing_v1` | yes, always on (0.5.28); Mesa's Wayland WSI uses both for Vulkan `FIFO` from Mesa 24.3. Barriers of a hidden surface clear on a timer at its last output's refresh, or 1 s without one |
| GPU buffers | `zwp_linux_dmabuf_v1` | yes |
| IME | `zwp_text_input_v3` | yes (0.5.27), only when `input.input_method` is on (off by default); Locus also offers `zwp_input_method_v2` and `zwp_virtual_keyboard_v1` for the input method |

## Stack

| Layer | Choice | Notes |
|---|---|---|
| Window, input | `winit` 0.30.13 | Features `wayland`, `wayland-dlopen`, `rwh_06` only (no `x11`, no client-side decorations). Used by the `glyph` binary only |
| GPU | `wgpu` 30.0.1 | Features `std`, `vulkan` only. `glyph-render` takes any `wgpu` window handle, so it has no `winit` dependency |
| Text | `cosmic-text` 0.19.0 | Features `std`, `swash`. Font discovery (`fontdb` 0.23), shaping (`harfrust`), outlines (`skrifa`), raster (`swash`), color emoji. See [Text](#text) |
| Glyph drawing | `glyphon` 0.12.0 | `cosmic-text` on `wgpu` 30: mask and color glyph atlases (`etagere`, LRU trim), one instanced draw. Turns on `cosmic-text`'s default features (`fontconfig` = `fontconfig-parser`) and `wgpu`'s `wgsl` |

`wgpu` provides no 2D renderer. Text is drawn with `glyphon` (decided
in change 013, see [Text](#text)); Glyph owns the rest: a quad pipeline
for rectangles (selections, cursors, panels), since change 014 (S09,
see [Renderer](#renderer)).

## Strategy

- Immediate mode: every frame the compositor asks components to emit
  draw commands; the renderer batches them into few draw calls.
- Full redraw on change first; damage tracking only if measurement
  shows it pays (see [roadmap](../roadmap.md) validation items).
- Redraw on demand (events, animations), not continuously.
- HiDPI: logical units in UI code, scale factor applied once in the
  renderer (`Viewport::scale`, see [Renderer](#renderer)).

## Frame pacing

Since change 011 (spike K2) the `glyph` binary opens one window; since
change 013 (spike K3) it draws a compiled-in sample text, `j` / `k`
scroll it one line; since change 014 (S09) it draws a `Scene` with the
top visible line highlighted and a blinking block cursor over its first
cell; since change 015 (S10) it shows the sample as a scratch document
through the compositor ([ui.md](ui.md#compositor)): `j` / `k` move the
cursor and the view follows it, `i` / `Esc` switch modes and insert
mode types text; since change 016 (S11) keys go through the keymap
([editing-model.md](editing-model.md#keymap)), key repeats like
presses.

- Draws only on `WindowEvent::RedrawRequested`; anything that changes
  the picture calls `request_redraw`. `ControlFlow::Wait`, or
  `WaitUntil` the next animation deadline. No frame loop.
- `Window::pre_present_notify()` right before each present: `winit`
  asks Locus for a frame callback and holds the next `RedrawRequested`
  until it arrives. Locus sends no frame callbacks to hidden surfaces,
  so a hidden Glyph draws nothing in either present mode, and a redraw
  requested while hidden is delivered on return.
- Present mode `Fifo` by default. `GLYPH_PRESENT_MODE=mailbox` or
  `fifo` forces one; a mode the surface does not offer is a warning
  and `Fifo`. On Locus 0.5.28 Mesa paces `Fifo` with `wp_fifo_v1` and
  `wp_commit_timing_v1` (one `set_timestamp`, `set_barrier`, two
  `wait_barrier` + commit per frame), and Locus clears the barriers of
  hidden surfaces on a timer, so `present` never stalls. With the
  frame-callback gate Glyph submits at most one frame per refresh, so
  `Fifo` costs no latency over `Mailbox` (measured below). On a Locus
  before 0.5.28, `Fifo` may stall on a hidden workspace:
  `GLYPH_PRESENT_MODE=mailbox` is the workaround.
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
  a second `glyph` thread (driver side) per frame. Without input or animation nothing wakes,
  visible or hidden.
- `WindowEvent::Occluded` never fired on Wayland with `winit` 0.30.13;
  the frame-callback gate alone keeps a hidden window from drawing.
- Present mode stays `Fifo`: same latency as `Mailbox`, no stall while
  hidden on Locus 0.5.28.

## Renderer

Since change 014 (S09). Modules `glyph_render::scene`, `quad`,
`renderer`; `text_draw` draws the text runs.

- A frame is a `Scene { background, layers }` in logical pixels. Each
  `Layer` holds `under` quads, `text` runs and `over` quads, drawn in
  that order; later layers cover earlier ones. No z-index sort:
  selections and the current line go under text, a bar cursor over it,
  popups and pickers are later layers. The types are plain data with no
  GPU types, so `glyph-ui` builds and snapshots scenes without a
  device.
- `Rgba` is sRGB with straight alpha. On an sRGB target (the surface K2
  picked, the PNG tests) quads and the background are converted to
  linear on the CPU; on a non-sRGB target the sRGB values go as they
  are. Text colors go to `glyphon`, which converts in its shader
  (`ColorMode::Accurate`).
- `Renderer::prepare(gpu, &mut TextSystem, &Scene, Viewport)` then
  `render(&mut RenderPass)`; `Viewport { size (physical), scale }`.
  `Gpu::draw` / `WindowSurface::draw` clear to the scene's background
  and run the pass callback. A text failure (glyph texture full, a run
  naming lines that were not shaped) is returned as
  `RenderError::Text`; the quads are drawn regardless.
- Quads: own WGSL pipeline, one instance per rectangle (physical
  `[left, top, right, bottom]` and premultiplied color, 32 bytes,
  written with `f32::to_ne_bytes`), a 4-vertex triangle strip from
  `vertex_index`, premultiplied-alpha blending, a viewport uniform. One
  instance buffer for the frame, grown by doubling and never shrunk;
  one draw per non-empty `under` / `over` group.
- Fractional scale: each quad edge is `round(v × scale)` on its own,
  so 1 px selection edges and cursors stay crisp and adjacent quads
  share an edge; a quad thinner than half a physical pixel is dropped.
  Text is shaped and cached in logical units; `glyphon`'s
  `TextArea::scale` rasterizes at `font size × scale` and places
  glyphs, so a scale change reshapes nothing. Clip rectangles snap like
  quads.
- Text runs: a `TextRun` names a range of the lines of the last
  `shape_visible`, an origin, a clip rectangle and a color. One
  `glyphon` `Buffer` per run (pooled), one `TextRenderer` per layer
  (pooled) over one shared atlas, so pane and status bar text share the
  glyph cache. `prepare` moves each run's lines from the line cache
  into its buffer and back; a line in two runs moves into the first and
  is cloned for the other.
- Tests: `crates/glyph-render/tests/png.rs` renders scenes on lavapipe
  into an `Rgba8UnormSrgb` target and compares with PNGs in
  `tests/png/` ([testing](testing.md#png-references)).

## Text

Decided by spike K3 (change 013). Module `glyph_render::text`
(`TextSystem`, `Carets`) and `glyph_render::text_draw` (`TextPass`).

### Layout: shape the visible lines only (option B)

- The text lives once, in the rope. Each frame the caller passes the
  visible lines as `(line index, &str)` to `TextSystem::shape_visible`;
  `glyph-render` has no rope type.
- Line cache: one shaped and laid-out `cosmic-text` `BufferLine` per
  distinct line text, keyed by a hash of the text plus family, size,
  line height, tab width and ligatures; a hit also compares the text.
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

- `TextPass` (crate-private since change 014) holds `glyphon`'s atlas
  and viewport, and pools of `Buffer`s and `TextRenderer`s (see
  [Renderer](#renderer)). `prepare` moves the visible `BufferLine`s out
  of the cache into the runs' buffers' public `lines` (a line shown
  twice is cloned), runs `glyphon`'s `prepare`, and moves them back.
  `glyphon` only reads the lines' cached shape and layout, so nothing
  is reshaped.
- The text draws in the same render pass as the clear
  (`Gpu::draw` / `WindowSurface::draw` take a pass callback);
  `Renderer::trim` after each frame frees unused atlas space.
- Glyphs land on integer physical pixels (`glyphon` default) at the
  viewport's scale. Color emoji go through `glyphon`'s color atlas
  (`swash` reads Noto Color Emoji's CBDT).
- `glyphon` stays (no own atlas): the 4K frame is at the 4 ms target
  on RADV and 2.5 ms of it is `prepare` on the CPU, which rebuilds
  every glyph's vertex each frame; an own atlas would not change that.
  If S09 or S35 miss the target, the lever is caching vertices per
  line, a change of its own. Cost: `glyphon` releases follow `wgpu`
  majors, so a `wgpu` bump waits for it ([risks](risks.md)).
- `glyphon` does not expose atlas sizes, so the spike logs glyph
  counts only (`debug`, on frames that shaped a line).

### Char offsets and x (`Carets`)

Built per line from `LayoutGlyph` `start` / `end` (byte offsets of the
glyph's cluster), `x`, `w` and bidi `level`:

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

- `fontdb` through `cosmic-text`'s `FontSystem`. `glyphon` turns on
  `fontdb`'s `fontconfig` feature, which is `fontconfig-parser`: a
  pure Rust reader of `fonts.conf` for font directories, not the C
  library, so no aliases and no fontconfig fallback order. Fallback is
  `cosmic-text`'s own per-script list. Loading the system fonts takes
  about 60 ms in a debug build in the dev image. Since change 017 it
  runs on a worker at startup, overlapping window and GPU setup; the
  first frame waits for it ([concurrency](concurrency.md)).
- Family, size and ligatures come from `config.toml` (`font-family`,
  `font-size`, `ligatures`, see [config](config.md#configtoml)) since
  change 014. A family no loaded font has is a `warn` and
  `cosmic-text`'s monospace choice. Line height is derived:
  `round(font-size × 1.43)` logical px (20 at 14). `ligatures = false`
  turns off `calt`, `liga` and `dlig` through `Attrs::font_features`;
  the setting is part of the line-cache key.
- Bundled font (change 014): JetBrains Mono Regular 2.304, the
  upstream release's `fonts/ttf/JetBrainsMono-Regular.ttf` (SHA-256
  `a0bf60ef…898d138f`, 273 900 bytes) with its `OFL.txt`, in
  `crates/glyph-render/fonts/`, compiled in with `include_bytes!`.
  `TextSystem::new` loads it after the system fonts, so the default
  family exists on any system. Debian's `fonts-jetbrains-mono` is a
  rebuild from source with a different hash, so it is not the copy
  bundled. `TextSystem::bundled_only` loads only it: unit and PNG tests
  use it, so they do not depend on the image's font packages. Only
  Regular is bundled; bold and italic come with themes (S20).
- `TextSystem::cell_width()` (change 015): the advance of `0` in the
  family in use at the current size, measured on every settings
  change. The editor pane uses it for a block cursor on a line break
  or the end cursor and for a selected line break.
- The dev image adds `fonts-noto-color-emoji` and `fonts-noto-core`
  (Arabic and other scripts, about 54 MB) for the tests that need
  fallback fonts (`tests/text.rs`).

### Measurements

2026-11-02, dev image (Mesa 25.0.7), `make bench ARGS="--bench text"`
(release), JetBrains Mono 14 px, lines from this repository's sources.
Allocation figures are `divan`'s `AllocProfiler`.

| Measure | Target | Result |
|---|---|---|
| Shape 200 visible lines, option B, cold (empty cache) | recorded | 7.8 ms median |
| … warm (all cached) | under 1 ms | 36 µs |
| … one line changed | under 1 ms | 55 µs |
| Option A: `set_text` of a 100 000-line file, shape the first 200 lines | recorded | 32 ms, 48.5 MB allocated |
| Option A: one-line edit, `shape_until_scroll` | recorded | 7 µs |
| One 10 000-char line, shaped once | recorded | 9.9 ms |
| 4K frame (3840×2160 `Rgba8UnormSrgb`, 200 lines × 120 columns, 24 000 glyphs, warm): `prepare` + `render` + submit + `poll(Wait)` | under 4 ms on RADV | RADV (R7 240, Oland): 3.8–4.4 ms median over runs, of which `prepare` 2.5 ms; lavapipe 34.6 ms |
| Key to frame submitted with text, p50 / p99 / max (261 presses) | under 4 ms | debug build: RADV 5.55 / 11.95 / 16.57 ms, lavapipe 9.88 / 17.03 / 20.09 ms; release build: RADV 1.34 / 2.24 / 2.35 ms, lavapipe 4.13 / 5.41 / 5.84 ms |
| Startup to first frame with text | recorded | debug: RADV 496 ms, lavapipe 757 ms; release: RADV 127 ms, lavapipe 332 ms |
| Max 2D texture size | atlas fits | 4K target and atlas fit on Oland (no limit hit) |
| 4K frame with 200 quads (change 014): the frame above through `Renderer`, plus one quad of 1280 × 10.8 px at alpha 160 under each line | under 4 ms on RADV | 2026-11-03: RADV 4.6–5.0 ms median over runs, of which `prepare` 2.7 ms; lavapipe 42.7 ms, `prepare` 3.3 ms |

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
- Key to submit with text meets 4 ms only in a release build (RADV
  p99 2.2 ms); the debug build misses it (RADV p50 5.6 ms, against
  1.6 ms for K2's clear-only frame) because shaping and `prepare` run
  unoptimized. Debug startup to first frame grew from 137 ms to
  496 ms the same way. Latency targets are judged on release builds
  from here on; S35 measures them there.

## Platform integration

| Area | Plan |
|---|---|
| IME | Locus offers `text-input-v3` when `input.input_method` is on and an input method (e.g. fcitx5) runs; with the default config there is no IME. Glyph needs nothing more from Locus. Since change 016 the `winit` IME is allowed in insert mode only (in normal mode it would route command keys through the input method), `Ime::Commit` goes to `insert_text`, and the cursor area is set from `Compositor::caret()` after a frame when it moved. Preedit is ignored until a later step draws it. |
| Clipboard | `winit` has no clipboard API and does not hand out its connection safely. Since change 023 the `glyph` binary's `clipboard` module is a client of its own on a second Wayland connection: it binds `wl_seat` and `ext_data_control_manager_v1` (v1) and gets a data device, so neither window focus nor an input serial is needed. A `glyph-clipboard` thread runs `blocking_dispatch` and tracks the current clipboard and primary offers with their MIME types; the UI thread creates sources, calls `set_selection` / `receive` and flushes, never dispatches (a full socket is flushed again from a job). Glyph offers `text/plain;charset=utf-8`, `UTF8_STRING`, `text/plain` and accepts the first of them offered (charset compared ignoring case). An app pasting Glyph's text gets it written chunk by chunk on a blocking job; a paste is read from a std pipe on a blocking job, at most 256 MiB, UTF-8 only. `cancelled` of the current source ends Glyph's ownership. Without the global or the connection, `+` and `*` stay registers inside Glyph. No `unsafe`, no new package in the runtime tree (`smithay-clipboard` needed an `unsafe` display pointer, `wl-clipboard-rs` more crates). |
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
  Rust) and the `glyph` binary does not load either library. Removing
  `libfontconfig-dev` / `libfreetype-dev` from the dev image is a
  config-only change that rebuilds the image.
- Answered by K3, the three "to verify" items of the layout research:
  200 lines at 4K with option B ([Measurements](#measurements)); cluster
  to char mapping for ligature, ZWJ emoji and Arabic, and `cosmic-text`
  tab handling ([Char offsets and x](#char-offsets-and-x-carets)).
