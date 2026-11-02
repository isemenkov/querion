# Changelog

All notable changes to this project are documented here. Format:
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions:
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.1] - 2026-11-02 (untagged)

### Changed

- New pure crate `glyph-editor` for editor state, modes and commands,
  between the text core and the UI; `glyph-core` keeps rope,
  selections, change sets and history.

### Fixed

- `make ci` failed `cargo fmt --check` on the empty crate sources.

## [0.1.0] - 2026-11-01 (untagged)

### Added

- Cargo workspace with core, config, syntax, lsp, render, ui and binary
  crates.
- Docker dev and GUI containers, Makefile targets, lint and deny config.
