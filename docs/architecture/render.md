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
| Clipboard | `wl_data_device` | yes |
| Primary selection | `zwp_primary_selection_v1` | yes |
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
| Text | `cosmic-text` (proposed) | font discovery (`fontdb`), shaping (`rustybuzz`), raster (`swash`), color emoji |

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

## Frame pacing

Since change 011 (spike K2) the `glyph` binary opens one window and
clears it to a color; S09 and S10 draw into it.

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
- Blink stand-in for the cursor: 500 ms per phase, stops (visible)
  after 10 s without a key press, restarts on the next key. The policy
  becomes the real cursor's in S10.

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

## Platform integration

| Area | Plan |
|---|---|
| IME | Locus offers `text-input-v3` when `input.input_method` is on and an input method (e.g. fcitx5) runs; with the default config there is no IME. Glyph needs nothing more from Locus: S11 wires the `winit` IME events (cursor rectangle every frame); preedit and commit handling is a later step. |
| Clipboard | `winit` has no clipboard API. Wayland only, so `smithay-clipboard` (data device + primary selection) is the candidate; chosen in a plan. |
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
- Research says `winit` gives basic clipboard; it gives none.
- Research suggests Slint as an accessibility reference; AccessKit is
  the Rust standard and is what `winit` integrates with.
- Font discovery: research prefers `fontdb` alone (no fontconfig, pure
  Rust); fontconfig gives correct fallback and user aliases. The dev
  image has fontconfig installed; decide in the first rendering plan.
