# Change 008 Implementation Plan — Replace yanked pin-project-lite

The `CI` run of commit 7b20f91 failed at `cargo deny check
advisories`: `pin-project-lite 0.2.17`, pulled in through `smol`,
`blocking`, `tokio`, `futures-util` and others, was yanked. The newest
compatible release is 0.2.19. This change moves the lock file to it so
`CI` passes again, before change [006](006-database-only-trim.md).

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [workspace.md](../../architecture/workspace.md).

## Scope recap

In scope: `cargo update -p pin-project-lite` (0.2.17 → 0.2.19) in
`Cargo.lock`, the version bump and changelog.

Out of scope: other lock updates, the duplicate versions and the
`hcloud` pin (v1.71.0, v1.72.1 available) the dependency check of
2026-12-06 also listed; those go through their own changes.

## Sources of truth

- `cargo deny check advisories` output of `CI` run 47490453688.
- `cargo update -p pin-project-lite --dry-run`: 0.2.17 → 0.2.19, no
  other package moves.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Kind of change | Core change, not an experiment | A dependency fix |
| Fix | Lock-only update to 0.2.19; no `[workspace.dependencies]` entry | A transitive dependency; no Querion crate uses it directly |
| Version | Next patch (untagged) | Process table: dependency bump |

## Files created / modified

`Cargo.lock`, `Cargo.toml` (version), `CHANGELOG.md`,
`docs/roadmap.md`, `docs/architecture/workspace.md` (dependency check
date).

## Phase A — Update

`cargo update -p pin-project-lite`, then the version bump
(`cargo update --workspace --offline`) and changelog.

## Tests

`make deny`; `make build` and `make lint` in the container. The full
check is left to the `CI` workflow.

## Definition of done

- `Cargo.lock` has `pin-project-lite 0.2.19` and no yanked crate;
  `make deny` passes.
- Version raised one patch step, `CHANGELOG.md` section
  `## [x.y.z] - YYYY-MM-DD (untagged)` with a Security entry.
- Roadmap row and Status filled.
- `CI` passes on the commit.

## Open risks to watch during implementation

- 0.2.19 may raise its minimum Rust version above the toolchain:
  `cargo update` already respects `rust-version` (it reported a
  Rust 1.100 compatible pick).

## Deviations

| Planned | Implemented | Why |
|---|---|---|

## Status

Implemented in 0.3.1 (untagged): `pin-project-lite` 0.2.19 in
`Cargo.lock`, `make deny`, `make build` and `make lint` pass. `CI`
passed on ac8a045.

| Deferred | Why | Where it would go |
|---|---|---|
| Duplicate versions, `hcloud` v1.72.1 | Not part of the failure | Own changes after review of the dependency check |
