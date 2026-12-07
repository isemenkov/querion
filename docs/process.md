# Querion — Process

How changes are planned, versioned and documented. `CLAUDE.md` at the
repository root carries a short copy of these rules; this file is the
full one, and wins where they differ.

## Change requests

Every change request (feature, fix, refactor, dependency bump, tooling
change) gets a plan before any code is written:

1. Take the next free number `NNN` (zero-padded, three digits) and write
   `docs/plans/changes/NNN-<slug>.md` in the [plan format](#plan-format).
2. Add a row to the change-request table in
   [roadmap.md](roadmap.md#change-requests) with status `planned`.
3. Show the plan and wait for explicit approval of it, then implement
   against it. Departures go into the plan's `Deviations` section, not
   silently into code.
4. When done, fill the plan's status section, update the roadmap row,
   and update [architecture/](architecture/README.md) and `CHANGELOG.md`
   where the change touches them.

A landed plan is a record: afterwards only its status section,
`Deviations` table and roadmap row change.

Exempt: config-only changes, ones that edit configuration values alone
(`*.toml` tool configs, docker settings) and touch no Rust code in
`crates/`. A change that starts as config-only and turns out to need
code gets a plan at that point, before the code.

## Building and testing

Every build, test, lint and `cargo` command runs in the dev container,
never on the host: `make build`, `make test`, `make lint`, `make fmt`,
`make ci`, or `docker compose run --rm dev <command>` for anything else.
`make pkg` builds in the project's Arch container (`arch` service).
`make ci` formats the code first (`cargo fmt --all`), so check the diff
for what it changed; `make lint` only checks formatting. Its cargo
steps run with `--locked`, so a version bump needs `cargo update
--workspace --offline` before it.
The container pins the toolchain and system libraries. The full check
is the `CI` workflow: `docker/ci.sh --check` (the steps of `make ci`
with formatting checked, not applied) in the dev image on an Ubicloud
runner for every push to `master`, or started by hand on a branch;
pull requests start no run, so a commit is checked once
([cloud runs](architecture/testing.md#cloud-runs)). `make ci` is
optional locally and the agent runs it only when the maintainer asks;
a change is checked locally with narrow commands in the container (one
crate's tests, `cargo clippy -p <crate>`, `ci/test.sh`), and the
report says the full check is left to CI. The narrow checks of a Rust
change end with `make lint`: formatting is the first step of `CI`, and
tests and clippy do not check it. Releases and `make pkg` stay
local.
`make test-mysql` runs the database helper's tests against MySQL 8.4
(change [183](plans/glyph/183-database-mysql.md)), in a `mysql`
service under its own profile, started and removed for them; `make ci`
has MariaDB alone, in the dev image. The `CI` workflow runs them in a
step after `Check` (change
[009](plans/changes/009-test-fixes-and-coverage.md)); run them locally
when the helper's MySQL code changes.
`make test-docker` runs the Docker tests (change
[195](plans/glyph/195-database-docker.md)) against a `docker:dind`
daemon under the `test-docker` profile: the official PostgreSQL, MySQL
and MariaDB images in each network setup, through all of Querion. The
daemon, its images (about 2 GB) and volumes are removed afterwards; it
never sees the host's daemon. Run it when the code of
`crates/querion/src/database/docker.rs`, `relay.rs` or the ways in
changes; `make ci` has a fake `docker` alone.

`make run` and `make gui-shell` use the `gui` service, which mounts the
host Wayland socket and `/dev/dri` so the editor opens a window on the
host session.

After building a new `querion-dev`, `querion-gui` or `querion-arch` image, remove the
project's old containers and the images the build replaced:
`docker compose rm -f` and `docker image prune -f --filter
label=com.docker.compose.project=querion`. Leave other projects'
containers and every volume alone.

When a task that built is finished (its last build or test done),
clear the rebuildable compiler cache in the target volume: `docker
compose run --rm dev sh -c 'rm -rf /home/dev/target/*/incremental'`. Compiled
dependencies in `deps/` stay, so the next build does not start from
scratch. Do it every time, also when the disk is not full.

Which check a change runs depends on what it touches:

| Change touches | Check |
|---|---|
| Markdown alone: `docs/`, `README.md`, `CHANGELOG.md`, `CLAUDE.md` | none |
| Configuration values alone (config-only) | none; reported as not built |
| Package metadata alone (`[workspace.package]` or `[package]` fields such as version, license, description, repository; no dependency, feature or lint table) and `LICENSE` files | `cargo update --workspace --offline` if the version moved, then `make deny` |
| Rust code, doc comments, dependencies, features, lint tables, toolchain, `.cargo/`, `.config/nextest.toml`, `ci/`, `docker/*.sh`, workflows | the `CI` workflow; narrow commands locally |

A change touching several rows runs the strongest check among them.
While working, use narrow commands (`docker compose run --rm dev cargo
nextest run -p <crate>`, `make lint`, `docker compose run --rm dev
ci/test.sh`), not a full run per edit or phase.

The cache-clearing and disk-space rules apply to changes that build.
Before a local `make ci` (on request) or `make mutants`, check free
space on the disk holding the target volume (`df -h /`). Under 10 GiB free, clear the incremental cache as
above first; still under 10 GiB, stop and tell the maintainer instead
of running it. A full disk makes the linker die with a bus error
(`signal 7`), which reads like a toolchain bug.

## Last CI run

At the start of a session and before starting each new task, check the
last `CI` workflow run on `master` (`gh run list --workflow CI --branch
master --limit 1`):

- Success: go on with the task.
- In progress or queued: say so, go on, and check its result when it
  ends, before the task's own commit.
- Failure: read the failed step's log (`gh run view <id>
  --log-failed`), report the cause and the commit, and fix it before
  the new task. A failure of the runner, network or cache service, not
  of the code, is rerun (`gh run rerun <id> --failed`) instead. A code
  fix follows the usual rules: a plan unless config-only, its own
  version bump, the check of its row in the table above, and no
  commit without being asked.

## Test health check

At the start of a session, when `Last checked:` under `## Test health
check` in [testing](architecture/testing.md#test-health-check) is 14 or
more days old, say that the check is due and ask whether to run it. It
takes minutes, so it runs only on a yes; a no skips it for that
session. On a yes: run `make test-health`, then analyze its report
together with the code (timing asserts, sleeps, slow setup, build
settings) and report the flaky and the slow tests with the options to
fix or speed up each and a recommendation. Set the date to today (a
date-only edit needs no plan). Each fix is its own change with a plan,
flaky tests first.

## Mutation testing

`make mutants` runs `cargo mutants` over the pure crates (the list in
`docker/mutants.sh`: `querion-core`, `querion-editor`, `querion-config`,
`querion-db-protocol`, `querion-remote`, `querion-sql`,
`querion-syntax`) with memory capped at 90% of the host's
(`MUTANTS_MEM_PERCENT`), and each test process's data memory at
2 GiB (`MUTANTS_TEST_MEM`). How to read its output: [testing](architecture/testing.md#mutation-testing).

Mutation runs take hours. Every run, a due one included, starts only
after the maintainer approves it: name the run (changed crates, diff,
one crate or full) and why, then wait. No run before a tag, after a
toolchain bump or as part of a plan.

| When | Run |
|---|---|
| On request | What was asked: changed crates, diff, one crate (`--package <crate>`) or full |
| `Last run: YYYY-MM-DD (<commit>)` under `## Mutation testing` in [testing](architecture/testing.md#mutation-testing) is 14 or more days old and a pure crate changed since that commit (`ci/mutants-due.sh due`; the weekly `Mutation run due` workflow opens an issue), at the start of a session | Say a run of the changed crates is due; a line without a commit counts every pure crate as changed |

Once approved, start the `Mutants` workflow, which runs `make mutants`
on a Hetzner server created for the run (scope `changed`, `full`, or
`diff` against a base; [cloud runs](architecture/testing.md#cloud-runs)),
or run `make mutants` locally in the background (`ARGS="--changed-since
last"`, `ARGS="--in-diff mutants.diff"` after `git diff master >
mutants.diff`, or none for full). Report missed mutants per crate, then
set the line to the run's date and commit, which the workflow's summary
prints (a record-only edit needs no plan).

Missed mutants go to follow-up changes. Equivalent mutants get an
`exclude_re` entry in `.cargo/mutants.toml` with a one-line reason.
Never two runs at once; they share `mutants.out/`.

## Questioning decisions

Architecture, plans and research may be wrong: research, Querion's in
`docs/research/` and [Glyph's](https://github.com/isemenkov/glyph/tree/master/docs/research) linked from the docs, is
unverified AI discussion. On an inconsistency between docs, code
that contradicts a doc, or a clearly better option, stop and ask,
naming the item, the evidence and the proposal. Never silently follow
it or silently change it. The fix needs approval and goes through a
plan like any other change.

## Choosing between options

When a plan or an implementation chooses between options (a
behaviour, a default, a data structure, an edge case handled or
not), take the best one for the users within the step's scope,
not the simplest: correct in the edge cases, fitting the
architecture, holding up as the code grows. Cost and complexity
weigh in, but less code or fewer cases alone never decides. The
rule chooses within the scope; it does not widen it, and work
outside it goes to the plan's deferral table. A `Decisions` row
says why its pick beats the others. When it is not clear which
option is best, ask the maintainer, naming the options, the
trade-off and a recommendation, instead of falling back to the
simple one. A request for a minimal or quick change wins over
this rule.

## Dependencies

- A dependency is an option like any other and is chosen by
  [Choosing between options](#choosing-between-options): the one
  that serves users best wins, weighing correctness, fit,
  maintenance, size and build time. Std or a crate already in
  `[workspace.dependencies]` wins when it is as good, not because it
  is already there. A crate banned in `deny.toml`, one adding a
  duplicate version, or a second async runtime is a cost to name in
  the plan's `Decisions` row, not a veto; a plan that picks a banned
  crate lifts the ban in the same change and says why. License,
  advisory and source checks stay blocking. Record why each new
  crate is used in [architecture/workspace.md](architecture/workspace.md)
  or the topic file that uses it, in the same change.
- Every dependency goes through `[workspace.dependencies]` with an
  explicit version; `cargo deny` (license, advisories, duplicates,
  bans) must pass.
- Adding, removing or bumping a dependency is a change with a plan.
- At the start of a session, when the `Last checked:` date in
  [workspace.md](architecture/workspace.md#dependency-check) is 7 or
  more days old: run `make deps-check`, report what it found and set
  the date to today. Each update it suggests is its own change with a
  plan, vulnerable crates first.

## Git

Never commit or push unless explicitly asked to commit the current
changes. "yes", "go ahead" or approving a plan is not a request to
commit; ask first. The default branch is `master`.

## Messages the software shows

Text Querion shows or logs (status bar, prompts, config and database errors,
log lines) never refers to the docs: no paths, no change numbers. It
states the fact itself. Code comments may cite docs.

## Plan format

- Title `# Change NNN Implementation Plan — <name>`, the request in one
  paragraph, a link to the roadmap row and to the architecture files it
  builds on.
- **Scope recap**, with what is out of scope.
- **Sources of truth**: specs, upstream code, files the change copies
  from.
- **Decisions** table (decision, proposal, why), including the version
  bump: its level and why, and whether the version is tagged. The plan
  names the level only ("next patch"), never a version number: plans
  may be implemented in any order.
- **Files created / modified**.
- **Phases** (`## Phase A — …`), each small enough to review alone.
- **Tests**, **Definition of done** (including the version and changelog
  lines), **Open risks to watch during implementation**.
- **Deviations** table (planned, implemented, why).
- **Status** with measured actuals and an explicit deferral table
  (deferred, why, where it would go): nothing is dropped silently.

## Versioning

The workspace version lives once, in `[workspace.package] version` of the
root `Cargo.toml`; every crate inherits it. Every change raises it one
step from the current version by
[Semantic Versioning](https://semver.org/spec/v2.0.0.html), whether or
not the version is tagged:

| Change | Before 1.0 (`0.y.z`) | From 1.0 (`x.y.z`) |
|---|---|---|
| Breaking: changed config key, command, keybinding or default behaviour users rely on | minor (`0.y+1.0`) | major (`x+1.0.0`) |
| New feature, backwards compatible | patch (`0.y.z+1`) | minor (`x.y+1.0`) |
| Fix, refactor, dependency bump, tooling | patch (`0.y.z+1`) | patch (`x.y.z+1`) |

- The concrete version is fixed when the change is implemented: one
  step from the version in `Cargo.toml` at that time. Until it lands,
  the plan and its roadmap row name only the level (`next patch
  (untagged)`); landing writes the number into the row and the
  changelog.
- One change, one version. The change adds its own section on top of
  `CHANGELOG.md`, `## [x.y.z] - YYYY-MM-DD`, with Added, Changed,
  Deprecated, Removed, Fixed or Security subsections; breaking entries
  start with **Breaking:**.
- Versions are tagged when the maintainer asks. Untagged versions end
  their heading with ` (untagged)`; dropping the marker tags one. Only
  tagged versions get a link at the bottom of `CHANGELOG.md`.
- Config-only and docs-only changes (Markdown alone: `docs/`,
  `README.md`; no code, config or doc comments in `crates/`) skip the
  bump and the changelog.

## Experimental features

A feature the maintainer wants to try in daily use before deciding to
keep it can land on `master` as an experiment: off by default, turned
on with `[experimental] <name> = true` in `config.toml`, and outside
the compatibility promise. How it works in code:
[config.md](architecture/config.md#experimental-features).

- Before writing the plan of a new feature or a change of behaviour,
  ask the maintainer whether it lands as an experiment or as core
  functionality, unless the request already says. Never pick one
  silently; the plan's `Decisions` records the answer.
- A plan marks its feature experimental in `Decisions`, naming the
  experiment (lower-case letters, digits, `_`), its one-line
  description (the `about` of its `EXPERIMENTS` entry, which Querion
  writes above its line in `config.toml`) and what decides keeping it.
- Its commands are named `exp_<name>` or `exp_<name>_<action>`; the
  default keymap binds none.
- Adding one is a patch (a new feature, off by default). Changing or
  removing one is a patch at any version, never **Breaking:**.
  Promoting one (dropping the gate, a real config key if it stays
  switchable, `exp_` commands renamed) is a patch before 1.0 and a
  minor from 1.0.
- Changelog entries of an experiment start with **Experimental:**.
- Removal deletes the code and its `EXPERIMENTS` entry; the plan that
  added it gets roadmap status `removed in NNN`.
- [config.md](architecture/config.md#experimental-features) keeps a
  table of current experiments (name, change, what it does);
  promotion or removal deletes the row.

## Commit messages

Short and plain, readable by someone who has not seen the change:

- Subject: imperative, capitalized, no trailing period, at most 50
  characters.
- Body only when the subject is not enough: a blank line, then one to
  three lines (wrapped at 72) saying what changed and why. No
  file-by-file lists, no implementation narrative.
- A change with a plan ends the body with `Change NNN.`
- Trailers such as `Co-Authored-By:` go last, after a blank line.

## Where docs go

| Kind | Place |
| --- | --- |
| What Querion is, build, quick start | `README.md` |
| User-visible changes per release | `CHANGELOG.md` |
| How Querion is built, kept current | `docs/architecture/<topic>.md`, listed in its `README.md` |
| Change status | `docs/roadmap.md` |
| Plans (records, not edited after the work except status) | `docs/plans/changes/` |
| Plans imported from Glyph, under their Glyph numbers (records) | `docs/plans/glyph/` |
| Background research, added as new files, never edited | `docs/research/` |
| These rules | `docs/process.md` |

A new architecture topic gets its own file and a row in
[architecture/README.md](architecture/README.md); file names are topics,
not numbers. Links between docs are relative.

- `docs/research/` is a frozen input: new research is added as a new
  file, existing files are never edited. Glyph's research stays in
  [Glyph's repository](https://github.com/isemenkov/glyph/tree/master/docs/research).
- After moving or renaming a doc, check that every relative link to and
  from it still resolves.
