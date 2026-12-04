# Changelog

All notable changes to this project are documented here. Format:
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions:
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
