# Change 001 Implementation Plan — Querion from Glyph

Querion is a graphical database client: connections to PostgreSQL,
MySQL / MariaDB and SQLite, local, over SSH and in Docker, an SQL
console, result grids, a schema tree, schema completion, export and
cell editing. It starts as Glyph's code with its history (Glyph change
236 removes the same features from Glyph), renamed, with Glyph's
project structure, rules and CI. This change makes that copy build
and pass CI as Querion; trimming it to a database client is change
002.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Source: `git@github.com:isemenkov/glyph.git`, `master` at the import
(`b12fac9` or later), plus Glyph's uncommitted change 190.

## Scope recap

In scope:

- **History**: a clone of Glyph rewritten by `git filter-repo`,
  dropping `docs/research/` files and plans that are not about
  databases (kept: 078, 180–191, 195, 196, 235 and everything they
  link to in `docs/plans/`), pushed into `~/code/querion` as `master`.
  Every other path keeps its history.
- **Renames** (one commit after the import): crates `glyph-*` →
  `querion-*` (`querion`, `querion-core`, `querion-editor`,
  `querion-config`, `querion-syntax`, `querion-render`, `querion-ui`,
  `querion-remote`, `querion-db` (binary), `querion-db-protocol`,
  `querion-sql`, `querion-bench`, and for now `querion-git`,
  `querion-lsp`, `querion-laravel`); identifiers `glyph_*`; binaries
  `querion` and `querion-db`; app id, desktop file, icons;
  config / state / cache dirs `~/.config/querion` etc.; the keyring
  service name; env vars `GLYPH_*` → `QUERION_*`; text the app shows
  ("Glyph" → "Querion").
- **Version**: `0.1.0`, a new `CHANGELOG.md` whose first entry says
  Querion starts from Glyph 0.12.30 with its database features.
- **Docs**: `CLAUDE.md` and `docs/process.md` with the same rules,
  names changed; `docs/README.md`, `docs/roadmap.md` (new phases,
  change table starting here; Glyph's imported plans listed under
  "From Glyph" with their Glyph numbers and versions),
  `docs/architecture/` (all files kept, names changed;
  `scope.md` rewritten for a database client).
- **Imported plans** move to `docs/plans/glyph/` unchanged (records),
  links fixed by the move only.
- **Build and CI**: `Makefile`, `docker-compose.yml` (project name
  `querion`, so container and image names do not clash with Glyph's),
  `docker/`, `ci/`, `.github/workflows/` (`CI` on Ubicloud on push to
  `master`, `Mutants`, `Mutants due`, `Profile`, Hetzner reaper),
  `deny.toml`, `.cargo/mutants.toml`, `packaging/arch/PKGBUILD`,
  `rust-toolchain.toml`, `clippy.toml`.
- **Change 190**: its working tree from Glyph applied uncommitted on
  top, its plan renumbered as Querion change 003 (after 002's trim),
  status kept `planned`.
- **Memory / process for the assistant**: Querion's `CLAUDE.md` is the
  short copy of its `process.md`, as in Glyph.

Out of scope:

- Removing features a database client does not need (git, language
  servers, Laravel, file explorer, …): change 002, its list agreed with
  the maintainer before it is written.
- A new UI layout for a database client: later changes.
- Migrating users' Glyph `databases.toml` or keyring entries: Querion
  reads its own `~/.config/querion/databases.toml`; a copy is the
  user's step, named in the README.

## Sources of truth

- Glyph's repository at the import commit; Glyph's `docs/process.md`
  and `CLAUDE.md` for the rules.
- [git-filter-repo](https://github.com/newren/git-filter-repo)
  manual (`--path`, `--invert-paths`, `--paths-from-file`).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Shared code | Querion owns a copy of every crate; no dependency on Glyph | Maintainer's choice |
| History | `git filter-repo` on a fresh clone; non-database plans and research dropped, the rest kept | Maintainer's choice; history of the database crates and the editor they grew in stays `blame`-able |
| `git-filter-repo` | Run with `uvx git-filter-repo` (no system install) | Not installed on the host; one script, nothing left behind |
| Rename in history | No: history keeps `glyph-*` paths; the rename is one commit, so `git log --follow` crosses it | Rewriting paths in history makes every old commit's `Cargo.toml` disagree with its paths |
| Plan numbering | Querion's changes start at 001; imported plans in `docs/plans/glyph/` with Glyph's numbers | No clash, records stay as written |
| Crates kept in 001 | All, renamed | 001 builds and passes CI before anything is cut; 002 cuts with review |
| Config dir | `~/.config/querion`; no fallback to Glyph's | Separate applications |
| GitHub | `gh repo create isemenkov/querion --private --source ~/code/querion --remote origin` in Phase C, confirmed with the maintainer at that moment; no push until a commit is asked for. Ubicloud app access and the `HCLOUD_TOKEN` / `RUNNER_TOKEN` secrets are the maintainer's steps | Same owner and setup as Glyph; private until made public on purpose; secrets never pass through the assistant |
| Version | `0.1.0`, untagged | New project |

## Files created / modified

Everything in the repository (import), then in the rename commit:
every `Cargo.toml`, `Cargo.lock`, `crates/*` (directory names,
`use glyph_*`, strings), `Makefile`, `docker-compose.yml`, `docker/*`,
`ci/*`, `.github/workflows/*`, `deny.toml`, `.cargo/mutants.toml`,
`packaging/`, `assets/` (desktop file, icon names), `README.md`,
`CLAUDE.md`, `CHANGELOG.md`, `docs/**`.

## Phase A — Import

- `git clone` Glyph into the scratchpad, `uvx git-filter-repo` with
  the drop list, check `git log --oneline | wc -l` and that
  `crates/glyph-db` keeps its log; push to `~/code/querion` `master`.
- Copy Glyph's change 190 working tree (diff and untracked files) on
  top, uncommitted.

## Phase B — Rename

- Directory and crate renames, identifiers, strings, paths, env vars,
  app id; `git grep -i glyph` left only in `docs/plans/glyph/`,
  `CHANGELOG.md`'s origin line and the README's origin paragraph.
- `docker compose build`, `cargo check --workspace --all-targets`,
  `cargo clippy`, the tests of the database crates and the app.

## Phase C — Process, docs, CI

- `CLAUDE.md`, `process.md`, `roadmap.md`, `scope.md`, `README.md`,
  `CHANGELOG.md`; links checked.
- Workflows pointed at Querion; `make lint`, `make deny`.

## Tests

- Every test that passes in Glyph at the import passes in Querion after
  the rename (same code); the count is recorded in Status.
- `querion` starts, opens `databases.toml` from its own dir, connects
  to the dev container's MariaDB / PostgreSQL (by hand, maintainer).

## Definition of done

- `~/code/querion` `master` has the filtered history plus the rename
  commit (when the maintainer asks to commit); `cargo` builds
  `querion` and `querion-db`; `make lint` passes; `CI` green on the
  first push.
- Version `0.1.0`, changelog, roadmap row 001 done.

## Open risks to watch during implementation

- Hard-coded `glyph` in places the compiler does not see (shell
  scripts, workflow YAML, systemd/desktop files, insta snapshots,
  test fixtures, the PKGBUILD): `git grep -i glyph` is the check.
- Docker volumes named after the compose project: a new project name
  makes new volumes; Glyph's are never touched.
- Ubicloud runner availability for a new repository: the first `CI`
  run may wait for the maintainer to install the app.
- Glyph change 190's working tree may not apply cleanly after the
  rename: applied before the rename, then renamed with the rest.

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| `uvx git-filter-repo` | `git-filter-repo` a40bce548d2c from a venv in the session's scratch directory | `uv` is not installed on the host either; nothing left outside the scratch directory |
| Kept plans: 078, 180–191, 195, 196, 235 "and everything they link to" | Those 16 and the 16 plans they link to directly (032, 039, 052, 054, 059, 069, 076, 080, 117, 120, 124, 133, 138, 140, 157, 177); 280 of Glyph's 281 commits stay (one touched only dropped files) | Following links all the way keeps 104 of 236 plans, most not about databases; maintainer: "make the best" |
| Imported plans unchanged, links fixed by the move only | Also: their links to plans that were dropped and to `docs/research/` point to Glyph's repository on GitHub; the same in `docs/architecture/` and `docs/process.md` | A relative link to a dropped file would not resolve |
| `gh repo create` in Phase C | Not run | `origin` was already `git@github.com:isemenkov/querion.git`, an existing empty repository |
| `git grep -i glyph` left only in `docs/plans/glyph/`, the changelog and the README | Also: "glyph" in its typographic sense (glyph atlas, `glyphon`, `--glyph-names`, `glyph_id`), links to Glyph's repository, the "From Glyph" roadmap rows, and the plans 001 and 002 | Those are not the application's name |
| — | `lsp/tests.rs`: one `Edit` bound to a local | The longer crate name made `rustfmt` wrap a call, taking a test over `clippy::too_many_lines` |
| — | `Last run:` of the mutation record names the rewritten commit (`9c41789` → `4c7294f`) | Hashes change under `git filter-repo`; `ci/mutants-due.sh` needs a commit that exists |
| — | Desktop entry, `querion` crate description and PKGBUILD describe a database client | They described a text editor |
| — | Test fixtures follow the longer name: five `querion-ui` scene snapshots (text widths), `%path:-ui` in a `git_tree` test (`querion-editor` matched `ui`), the log filter's `querion_` prefix | Failures the rename made |
| — | New logo art from the maintainer: `querion_logo_on_dark.png` (1402 × 1122); `querion_logo_on_light.png` made from it (light parts in `#141416`, the blue kept, speckles under alpha 32 cleared); the logo test's size and `render.md` follow | Asked during the change |
| Change 190 applied before the rename | Applied before the rename; its three new files were renamed after | — |

## Status

Implemented and committed 2026-12-04, without change 190's edits; the
first `CI` run waits for the push and the `pin-project-lite` update.

- History: 280 commits; `crates/querion-db` (then `crates/glyph-db`)
  keeps its 12 commits.
- Checked on the working tree without change 190's files (that is the
  import commit, renamed): `cargo fmt --check` and
  `cargo clippy --workspace --all-targets -- -D warnings` pass;
  `cargo nextest run --workspace --profile ci`: 4314 tests, 34 skipped,
  as in Glyph's `CI` at `b12fac9`. After the fixes below all pass but
  `export::mariadb::a_million_rows_of_one_snapshot_in_flat_memory`,
  which runs past nextest's 300 s on this host (271 s with a longer
  limit; Glyph's own copy took 255 s here, its `CI` passes): a slow
  test to look at in its own change. `shellcheck` and `ci/test.sh`
  (79) pass.
- `cargo deny check`: bans, licenses and sources pass; advisories fail
  on `pin-project-lite` 0.2.17, yanked after Glyph's last `CI` run (the
  same `Cargo.lock`). The update is a dependency change with its own
  plan, needed before the first `CI` run can pass.
- Change 190's working tree (Querion's 003) does not compile: the
  editor does not match its new `FromHelper` messages yet, as in Glyph.
  It stays uncommitted on top; the commit of this change leaves its
  edits out.
- Not done here: the start against the dev container's databases (by
  hand, maintainer); Ubicloud app access and the `HCLOUD_TOKEN` /
  `RUNNER_TOKEN` secrets (maintainer).

| Deferred | Why | Where it would go |
|---|---|---|
| Trimming to a database client | Needs the maintainer's list | Change 002 |
| Cell editing (Glyph's 190) | Carried uncommitted | Change 003 |
