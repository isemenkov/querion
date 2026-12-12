# Change 016 Implementation Plan — Keymap doc in step with the code

`docs/keymap.md` promises every key Querion binds. Its binding tables
are held to `default_keymap.toml` by a test, but the prose and the
fixed-key tables around them are not, and they drifted through the
trims (changes [002](002-database-client-trim.md),
[006](006-database-only-trim.md)) and the database features since:
toggles that no longer exist, Glyph's change numbers, a picker with no
row and most yes / no questions missing. Bring those parts back in
step with the code.

Roadmap row: [change requests](../../roadmap.md#change-requests).
Builds on [editing-model.md](../../architecture/editing-model.md)
(keymap, fixed keys) and [database.md](../../architecture/database.md)
(pickers, form and questions of the database features).

## Scope recap

In scope, all in `docs/keymap.md`:

1. **Toggles (`space t`)**: the intro names `space t b`, `space t c`
   and `space t h`, which neither the default keymap binds nor any
   command backs. Keep only what `space t w` and `space t d` do.
2. **Planned keys**: "changes 131 and 134 landed theirs above" cites
   Glyph's numbering. Say "None now."
3. **Pickers**: add the keyring passwords picker (`space q k`, `ret`
   forget); name `space q O` beside `space q N` and `space q C` on the
   connection form row.
4. **Questions**: add every yes / no question `PromptKind` asks that
   the table lacks, each with its keys as the code handles them:
   keep a database password in the keyring, keep the form's password,
   drop the form's changes, forget a password, remove a connection,
   run a statement a danger was found in, roll back the open
   transaction to go on, replace the file on export, submit a grid's
   changes, drop grid changes not submitted to go on.

Out of scope: binding tables (test-checked and correct), text prompts
that read a value (file, statement, cell value, `.env` path, container
user: the `:`-line table covers their keys), any change to keys or
code, and a test for the fixed-key tables (see the deferral table).

## Sources of truth

- `crates/querion-config/src/default_keymap.toml` (bound keys).
- `crates/querion-editor/src/prompt.rs` (`PromptKind`, the key
  handling of each question) and the call sites that open each one,
  for which command or action asks it.
- `crates/querion-editor/src/picker/action.rs` (picker actions) and
  `picker/mod.rs` (`PickerKind`).
- `crates/querion-editor/src/database/` (`runs.rs` opens the
  passwords picker; `connections.rs` opens the form, also from
  `database_docker_save`).

## Decisions

| Decision | Proposal | Why |
|---|---|---|
| Experiment or core | Neither: docs only, no behaviour change | Fixes a doc that contradicts the code |
| Questions table shape | Keep the two-column table (question, keys), one row per question, named by what it asks, not by `PromptKind` | Matches the rows already there; users know the question text, not the type |
| Questions where any other key backs out | Write "`y` …, any other key …" as the code does | `esc` is not special in those; saying only `esc` would mislead |
| Servers picker (`A-f`) | Stay inside the form row | It is only reached from the form, and the row already says what `ret` and `esc` do there |
| Version | None: docs-only changes skip the bump and the changelog | `docs/process.md`, versioning |

## Files created / modified

- Created: this plan.
- Modified: `docs/keymap.md`, `docs/roadmap.md` (row).

## Phase A — Prose and pickers

Items 1–3 of the scope.

## Phase B — Questions

Item 4: read each question's key handling and its caller, write the
rows, ordered as the table is (editor first, then connections and
passwords, then statements, export and grid).

## Phase C — Records

Roadmap row, this plan's status.

## Tests

None run: Markdown alone needs no check (`docs/process.md`). Relative
links in `docs/keymap.md` checked to resolve by hand.

## Definition of done

- Every key, picker and question named in `docs/keymap.md` exists in
  the code, and every picker kind and yes / no question the code has
  is named.
- No version or changelog line (docs-only).
- Roadmap row `done`.

## Open risks to watch during implementation

- A question's keys may differ from its doc comment in `prompt.rs`;
  the handling code wins, and a mismatch in the comment is reported,
  not fixed here (it would be a code change).

## Deviations

| Planned | Implemented | Why |
|---|---|---|
| — | `PromptKind::KeepPassword`'s doc comment says `n` and `esc` decline; the code also declines on `C-c` and ignores other keys. The doc follows the code; the comment is left (code change) | Open risk seen |

## Status

Planned 2026-12-12. Done 2026-12-12.

| Deferred | Why | Where it would go |
|---|---|---|
| A test that the fixed-key tables (pickers, questions) match `PickerKind` and `PromptKind` | Code change, not asked; the drift here shows it would pay | Its own change with a plan |
