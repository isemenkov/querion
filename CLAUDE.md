# Querion

Docs index: [docs/README.md](docs/README.md). Architecture:
[docs/architecture/](docs/architecture/README.md); status:
[docs/roadmap.md](docs/roadmap.md). The rules below are a short copy of
[docs/process.md](docs/process.md), which has the full version and wins
where they differ.

## Every change goes through an implementation plan

Before writing any code for a change request (feature, fix, refactor,
dependency bump, tooling change):

1. Write `docs/plans/changes/NNN-<slug>.md` (next free three-digit
   number) in the plan format of `docs/process.md`: scope recap, sources
   of truth, decisions, files created / modified, phases, tests,
   definition of done, open risks, deviations, status with deferral table.
2. Add it to the "Change requests" table in `docs/roadmap.md`.
3. Show the plan and wait for explicit approval, then implement against
   it. Record departures in the plan's `Deviations` section.
4. When done, fill the plan's status, update the table row, and update
   `docs/architecture/<topic>.md` and `CHANGELOG.md` where affected.
   A landed plan is a record: afterwards only its status, deviations
   and roadmap row change.

Only exception: config-only changes, which edit configuration values alone
(`*.toml` tool configs, docker settings) and touch no Rust code in
`crates/`. If a config change turns out to need code, write the plan
before the code.

## Question decisions

Architecture, plans and research may be wrong (research, Querion's in
`docs/research/` and Glyph's linked from the docs, is unverified AI
discussion). On an inconsistency between docs, code
contradicting a doc, or a clearly better option: stop and ask, naming
the item, evidence and proposal. Never silently follow or silently
change it. The fix needs approval and a plan.

## Best option, not simplest

Between options, take the best for users within the step's
scope, not the simplest; less code alone never decides. Do not
widen the scope. Unsure which is best: ask, with the options and
a recommendation. A request for a minimal change wins.

## Git

Never commit or push unless explicitly asked to commit the current
changes. "yes", "go ahead" or plan approval are not enough; ask first.

## Build and test only in the dev container

Never run `cargo` on the host. Use `make build|test|lint|fmt|ci`, or
`docker compose run --rm dev <command>` for anything narrower (e.g.
`docker compose run --rm dev cargo nextest run -p querion-core`).
`make pkg` builds in the project's Arch container.

After building a new image, remove the project's old containers and
replaced images (`docker compose rm -f`, `docker image prune -f
--filter label=com.docker.compose.project=querion`); never other
projects' containers or any volume.

When a task that built is finished, every time: clear the rebuildable
cache, `docker compose run --rm dev sh -c 'rm -rf /home/dev/target/*/incremental'`.

The check depends on what the change touches (table in
`docs/process.md`): Markdown alone or config-only → none (config
reported as not built); package metadata alone (version, license,
description) or `LICENSE` files → `cargo update --workspace --offline`
if the version moved, then `make deny`; Rust code, doc comments,
dependencies, features, lints, toolchain, CI scripts → the `CI`
workflow. Mixed → strongest. Cache clearing and the disk check apply
only when building.

The full check is the `CI` workflow (`docker/ci.sh --check` on
Ubicloud, on every push to `master`; never pull requests), not a
local run. Never run `make ci` locally unless the maintainer asks;
check a change locally only with narrow commands in the container (one
crate's tests, `cargo clippy -p <crate>`, `ci/test.sh`), ending a
Rust change with `make lint` (formatting is `CI`'s first step), and
report that the full check is left to CI.

Before a local `make ci` (on request) or `make mutants`, check free
disk space (`df -h /`). Under 10 GiB: clear the incremental cache
first; still under 10 GiB, stop and tell the maintainer (a full disk
kills the linker with `signal 7`).

## Last CI run

At session start and before each new task, check the last `CI` run on
`master` (`gh run list --workflow CI --branch master --limit 1`).
Failed: read `gh run view <id> --log-failed`, report cause and commit,
fix it before the new task (a plan unless config-only, own bump, no
commit unless asked). Runner, network or cache failure: `gh run rerun
<id> --failed`. Running: check its result before the task's commit.

## Mutation testing

Mutation runs take hours. Every run, a due one included, starts only
after explicit approval: say which run and why, then wait. A run is
due when `Last run: YYYY-MM-DD (<commit>)` under `## Mutation testing`
in `docs/architecture/testing.md` is 14 or more days old and a pure
crate changed since that commit (`ci/mutants-due.sh due`; a weekly
workflow opens a "Mutation run due" issue); no commit recorded counts
every pure crate as changed. At session start, if one is due, say so.
No runs before tags, after bumps or inside plans. Once approved: the
`Mutants` workflow on a Hetzner server (scope `changed`, `full`, or
`diff` against a base), or locally in the background `make mutants`
with `ARGS="--changed-since last"`, `ARGS="--in-diff mutants.diff"`
(`git diff master > mutants.diff`) or none for full. Report missed
mutants per crate, set the line to the run's date and commit
(record-only edit, no plan). Missed mutants go to follow-up changes;
equivalent ones to `exclude_re` in `.cargo/mutants.toml` with a
reason. One run at a time.

## Dependencies

Pick dependencies like any option: the best for users wins. Std
and existing `[workspace.dependencies]` win only when as good. A
`deny.toml` ban, a duplicate version or a second runtime is a
cost named in the plan, not a veto; picking a banned crate lifts
its ban in that change. License, advisory and source checks stay
blocking. Record why in `docs/architecture/workspace.md` or the
topic file using it. Every dependency is declared once in
`[workspace.dependencies]` with an explicit version; `cargo deny` must
pass. Adding or bumping one is a change with a plan.

At the start of a session, if `Last checked:` under `## Dependency
check` in `docs/architecture/workspace.md` is 7 or more days old: run
`make deps-check`, report its findings, set the date (a date-only edit
needs no plan). Updates go through change plans, vulnerable ones first.

## Test health check

At session start, if `Last checked:` under `## Test health check` in
`docs/architecture/testing.md` is 14 or more days old: say the check
is due and ask; run `make test-health` only on a yes (a no skips it
for the session). Analyze the report with the code (timing asserts,
sleeps, slow setup, build settings), report flaky and slow tests with
options and a recommendation, set the date (date-only edit, no plan).
Each fix is its own change with a plan, flaky tests first.

## App messages

Text Querion shows or logs (status bar, prompts, config and database errors,
log lines) never refers to docs: no paths, no change numbers. Say the
fact itself. Code comments may cite docs.

## Docs

- `docs/research/` is frozen; never edit it (Querion has none yet;
  Glyph's stays in Glyph's repository). Plans imported from Glyph,
  `docs/plans/glyph/`, are records. Current truth lives in
  `docs/architecture/`, `docs/roadmap.md`, `docs/process.md`; update
  them in the same change that affects them.
- After moving or renaming a doc, check every relative link resolves.

## Commit messages are short and plain

- Subject: imperative, capitalized, no period, at most 50 characters.
- Body only if needed: one to three lines (wrapped at 72) on what
  changed and why. No file lists or implementation narrative.
- Planned changes end the body with `Change NNN.`; trailers go last.

## Experimental features

Before writing the plan of a new feature or behaviour change, ask
whether it is an experiment or core functionality, unless the request
says; the plan's `Decisions` records the answer.

A feature being tried lands off by default behind `[experimental]
<name> = true` in `config.toml`; its commands are `exp_<name>` or
`exp_<name>_<action>`, bound by no default key. The plan names the
experiment in `Decisions` with its one-line description (written
above it in `config.toml`) and what decides keeping it. Adding: patch.
Changing or removing: patch at any version, never **Breaking:**.
Promoting: patch before 1.0, minor from 1.0. Changelog entries start
with **Experimental:**. Removal deletes the code and the `EXPERIMENTS`
entry and marks the adding plan `removed in NNN` in the roadmap; the
experiment table in `docs/architecture/config.md` loses its row on
promotion or removal.

## Every change bumps the version

The workspace version lives once, in `[workspace.package] version` of the
root `Cargo.toml`; every crate inherits it. Every change raises it one
step by [Semantic Versioning](https://semver.org/spec/v2.0.0.html):

| Change | Before 1.0 (`0.y.z`) | From 1.0 (`x.y.z`) |
|---|---|---|
| Breaking: changed config key, command, keybinding or default behaviour users rely on | minor (`0.y+1.0`) | major (`x+1.0.0`) |
| New feature, backwards compatible | patch (`0.y.z+1`) | minor (`x.y+1.0`) |
| Fix, refactor, dependency bump, tooling | patch (`0.y.z+1`) | patch (`x.y.z+1`) |

- One change, one version: add `## [x.y.z] - YYYY-MM-DD` on top of
  `CHANGELOG.md` (Added, Changed, Deprecated, Removed, Fixed, Security);
  breaking entries start with **Breaking:**.
- Tag only when the maintainer asks; otherwise headings end with
  ` (untagged)`. The `CI` workflow on Ubicloud is the check; `make ci`
  is optional locally. Releases and `make pkg` stay local.
- The plan names the bump in its `Decisions` table (level, why, tagged or
  not), and its definition of done includes the version and changelog
  lines. Plans never pin a version number: they say "next patch" (or
  minor, major), since plans may land in any order. The number is the
  next step from `Cargo.toml` when the change is implemented; the
  roadmap row shows the level until it lands.
- Config-only and docs-only changes (Markdown alone, no code, config or
  doc comments in `crates/`) skip the bump and the changelog.
