# Change 010 Implementation Plan — serde_json RUSTSEC-2026-0649

The `CI` run of commit bfc2d7b (run 47825014255) failed at `cargo deny
check advisories`: `serde_json 1.0.154` has RUSTSEC-2026-0649
(deserializing `RawValue` from a `Map` skips JSON validation). The fix
is in 1.0.157. This change moves Querion to it so `CI` passes again,
before change [003](003-grid-editing.md).

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [workspace.md](../../architecture/workspace.md).

## Scope recap

In scope: `serde_json` 1.0.154 → 1.0.157, in
`[workspace.dependencies]` (the declared minimum, so no build can pick
an affected release) and in `Cargo.lock`; the version bump and
changelog.

Out of scope: other lock updates.

## Sources of truth

- `cargo deny check advisories` output of `CI` run 47825014255;
  advisory <https://rustsec.org/advisories/RUSTSEC-2026-0649>.
- `cargo update -p serde_json --dry-run`: 1.0.154 → 1.0.157, no other
  package moves.

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Kind of change | Core change, not an experiment | A dependency fix |
| Fix | Raise the workspace requirement to `1.0.157` and update the lock | `serde_json` is a direct workspace dependency; the requirement keeps affected releases out |
| Version | Next patch (untagged) | Process table: dependency bump |

## Files created / modified

`Cargo.toml` (`serde_json` requirement, version), `Cargo.lock`,
`CHANGELOG.md`, `docs/roadmap.md`.

## Phase A — Update

Raise the requirement, `cargo update -p serde_json`, then the version
bump (`cargo update --workspace --offline`) and changelog.

## Tests

`make deny`; `make build` and `make lint` in the container. The full
check is left to the `CI` workflow.

## Definition of done

- `Cargo.lock` has `serde_json 1.0.157`; `make deny` passes.
- Version raised one patch step, `CHANGELOG.md` section
  `## [x.y.z] - YYYY-MM-DD (untagged)` with a Security entry.
- Roadmap row and Status filled.
- `CI` passes on the commit.

## Open risks to watch during implementation

- None known: a patch release, picked within Rust 1.100.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| Files: no architecture doc | `docs/architecture/workspace.md` `serde_json` row says 1.0.157 | The row names the version; left at 1.0.154 it would contradict `Cargo.toml` |

## Status

Planned 2026-12-08. Implemented 2026-12-08 as 0.4.3 (untagged):
`Cargo.lock` has `serde_json 1.0.157`, no other package moved;
`make deny`, `make build` and `make lint` pass. `CI` pending on the
commit.

| Deferred | Why | Where it would go |
|---|---|---|
