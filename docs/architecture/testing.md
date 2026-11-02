# Testing

Source: both research docs, "Testing" and "Risk" sections.

- Runner: `cargo nextest` (`.config/nextest.toml`), via `make test` /
  `make ci` in the dev container. No GitHub CI.
- `make ci`: fmt check, clippy (`-D warnings`, pedantic), nextest, doc
  tests, `cargo deny`.

## By layer

| Layer | Tests |
|---|---|
| `glyph-core` | `proptest`: apply then invert restores text and selections; compose equals sequential apply; offset ↔ line/column round-trips; clones are independent; rope agrees with a `String` reference model. Unit tests for undo tree branching. |
| `glyph-editor` (commands) | Run against a `Context` without a window: input text + selections + command → expected text + selections. |
| `glyph-config` | Parse defaults, bad files give the right error. |
| `glyph-syntax` | Real small grammar; highlights and text objects on fixed inputs. |
| `glyph-lsp` | Scripted fake server; framing split at every byte. |
| Rendering, UI | Render offscreen with `wgpu` on a software adapter (lavapipe), compare against stored PNGs with a small tolerance. `insta` for layout and draw-command snapshots. |
| Performance | `divan` benches: typing latency, open 1 MB / 100 MB / 1 GB, single 1 GB line, parse time, memory. |

## Mutation testing

`make mutants` (`cargo mutants`, nextest profile `mutants`, memory
capped at 80% of the host's). Missed mutants are listed in
`mutants.out/missed.txt`; equivalent ones get an `exclude_re` entry in
`.cargo/mutants.toml`.

Last run: never (no code in pure crates yet)

## Open questions

- Research proposes CI on a Wayland VM; Glyph has no GitHub CI by
  process. Headless rendering tests in the container cover rendering;
  a real compositor run is manual: `make run` opens Glyph on the host
  Locus session.
- `loom` for LSP concurrency: `glyph-lsp` is sans-io and single-threaded,
  so it is not needed there.
