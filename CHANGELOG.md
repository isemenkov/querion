# Changelog

All notable changes to this project are documented here. Format:
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions:
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0] - 2026-12-05 (untagged)

### Removed

- **Breaking:** Git: the status picker, staging and hunks, diff signs,
  the commit, conflict, branch, push, pull and fetch flows, the git
  log and its `[git-log]` key table, the explorer's git column, and
  every `git_*` command with its `space g`, `] g`, `[ x`, `m g` keys.
- **Breaking:** Language servers: diagnostics, hover, completion,
  signature help, go to definition and the other `goto_*` commands,
  references, rename, code actions, workspace symbols, inlay hints,
  `lsp_messages` and `:lsp-restart`. Diagnostics now come from the
  database console alone; hover shows them.
- **Breaking:** `languages.toml` loses `language-server` tables and
  their keys (`command`, `args`, `initialization-options`, `features`,
  `except-features`, `roots`, `when-package`, `unless-package`);
  `config.toml` loses `syntax-completion`. A file still naming them
  is refused as any unknown key is.
- **Breaking:** The `laravel` and `snippets` experiments with their
  `exp_snippets_*` commands; completion inserts plain text.
- **Breaking:** Global search (`global_search`, `space /`, `:grep`,
  the picker's `/` and `#` prefixes), the hex view (`hex_toggle`,
  `space t h`; binary files open read-only as text), the markdown
  preview, `open_diagnostic_docs` (`space K`) and `format_selections`
  (`=`); `format` formats the whole document.
- **Breaking:** Remote projects over SSH: `querion ssh://…`,
  `ssh_connect` (`space O`), `ssh_reconnect` (`space R`). Recent
  projects on SSH hosts are dropped from the list. Tunnels and Docker
  over SSH stay.
- **Breaking:** Grammars other than SQL, JSON and TOML, and the
  languages that used them.
- **Breaking:** Theme keys of the removed features: `git-*`, `diff-*`,
  `conflict*`, `signature-active`, `snippet-tabstop`, `picker-group`.

### Fixed

- A SQL string spanning lines no longer turns number-colored on its
  other lines when its start is edited to begin with a digit.

## [0.1.0] - 2026-12-04 (untagged)

### Added

- Querion starts from Glyph 0.12.30 with its database features:
  connections to PostgreSQL, MySQL / MariaDB and SQLite, local, over
  SSH and in Docker containers, credentials from `~/.pgpass`,
  `~/.my.cnf`, the keyring or a prompt, the SQL console, result grids,
  the schema tree, schema-aware completion and export. Glyph's editor
  and its other tools come along until they are trimmed.

### Changed

- The application is Querion: binaries `querion` and `querion-db`,
  desktop entry `querion.desktop`, window app id `querion`.
- Config, state and runtime files live under `querion`
  (`~/.config/querion`, `~/.local/state/querion`, …); Glyph's are not
  read. Keyring entries carry `application=querion`, so Glyph's are
  not found.
- Environment variables start with `QUERION_` (`QUERION_LOG`,
  `QUERION_PRESENT_MODE`, …).
