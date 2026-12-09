# Change 012 Implementation Plan — App icon

The app icon (`dist/icons/`, installed into the `hicolor` theme and
named by `querion.desktop`) is still Glyph's "G|" mark. Replace it with
Querion's own mark, drawn from the logo in `assets/`: the C holding a
database stack, the cursor at its foot and the blue bar.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [workspace.md](../../architecture/workspace.md#install-and-packaging)
(install layout, icon).

## Scope recap

In scope:

- `dist/icons/querion.svg` redrawn: the same dark rounded tile
  (`#0f1525`, `rx 104` on 512) and colors (`#c3d2f3` mark, `#0049fd`
  bar) as now, with Querion's mark in place of "G|": a thick C open to
  the right, a three-tier database stack (top disc and two bands) inside
  it, a cursor arrow under the C's lower end, the blue bar to the right
  of the C's top. Plain filled shapes, no gradients or strokes, so it
  stays legible at 16 px.
- `dist/icons/{16,24,32,48,64,128,256,512}.png` re-rendered from it with
  the command recorded in `workspace.md`.

Out of scope: the dashboard logo (`assets/querion_logo_*.png`), the
install layout, the desktop file. See the deferral table.

## Sources of truth

- `assets/querion_logo_on_dark.png`: the mark's shapes and colors.
- `dist/icons/querion.svg` (current): tile, colors, size.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Mark | The logo's symbol simplified (C, stack, cursor, bar), no word mark | The word mark is unreadable at panel sizes; the symbol is what tells Querion apart |
| Tile and palette | Kept from the current icon | Same as the logo's colors; only the shape was Glyph's |
| Detail | Stack as solid disc and bands, not the logo's outlined top ring | The ring closes up below 32 px |
| Check | Render each PNG and look at 16, 32, 256; no build | No Rust, config or CI script changes; the PNGs are committed assets |
| Version | Next patch, untagged | Changes what users see on install; not a feature, nothing breaks |

## Files created / modified

- Modified: `dist/icons/querion.svg`, `dist/icons/*.png` (8 files).
- Modified: `docs/architecture/workspace.md` (icon description),
  `docs/roadmap.md` (row), `CHANGELOG.md`, `Cargo.toml` and
  `Cargo.lock` (version).

## Phase A — Icon

Write the SVG, render the PNGs, check them at 16, 32 and 256 px.

## Phase B — Records

Version, changelog, `workspace.md`, roadmap row, this plan's status.

## Tests

None in code. The PNGs are looked at after rendering; `make install`
puts them where the desktop file finds them, unchanged.

## Definition of done

- Icon SVG and the eight PNGs show Querion's mark.
- `workspace.md` describes the new mark.
- `Cargo.toml` at the next patch, `Cargo.lock` updated offline,
  `CHANGELOG.md` has `## [x.y.z] - YYYY-MM-DD (untagged)` with a
  `### Changed` line on the icon.

## Open risks to watch during implementation

- Icon caches keep the old picture after install until
  `gtk-update-icon-cache` runs or the session restarts; not a defect.

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Planned 2026-12-09. Implemented 2026-12-09 as 0.4.7 (untagged): SVG
redrawn, the eight PNGs rendered with `rsvg-convert` and looked at at
16, 32 and 256 px.

| Deferred | Why | Where it would go |
|---|---|---|
| Cleaner dashboard logo PNGs (stray specks around the art) | Separate asset; not the icon | Own change |
