# Glyph docs

| Doc | What |
|---|---|
| [process.md](process.md) | How changes are planned, built, versioned and committed |
| [roadmap.md](roadmap.md) | Phases and status of every change request |
| [keymap.md](keymap.md) | Every default key and the fixed keys of pickers and prompts |
| [implementation-plan.md](implementation-plan.md) | Ordered steps from scaffold to feature tiers |
| [architecture/](architecture/README.md) | Current design, one file per topic |
| [plans/changes/](plans/changes/) | Implementation plans (records) |
| [research/](research/) | Frozen background research, unverified |

Research inputs:

- [Custom-drawn editor](research/Architecting%20a%20Stable%2C%20Low-Maintenance%20Custom-Drawn%20Editor_%20A%20Synthesis%20of%20Emacs%20Concepts%20and%20Helix%27s%20Modal%20Model%20in%20Rust.markdown): primary source for platform, rendering,
  concurrency and architecture.
- [Terminal editor blueprint](research/A%20Solo%20Developer%27s%20Guide%20to%20Building%20a%20Stable%2C%20Maintainable%20Terminal%20Editor_%20An%20Architectural%20Blueprint%20in%20Rust.markdown): written for a terminal editor.
  Glyph is not one; only its editing model, feature priorities and
  phasing carry over (see [architecture/scope.md](architecture/scope.md)).

Follow-up research (2026-11-01), on gaps the two above leave open:

- [Clipboard on Locus without unsafe code](research/Clipboard%20on%20Locus%20without%20unsafe%20code.md):
  `smithay-clipboard` needs `unsafe`; data-control on its own connection
  does not.
- [Text positions, layout and fonts](research/Text%20positions%2C%20layout%20and%20fonts%20for%20a%20code%20editor.md):
  grapheme motions, shaping visible lines from the rope, long lines,
  `fontdb` vs fontconfig.
- [Frame pacing and keyboard input on Locus](research/Frame%20pacing%20and%20keyboard%20input%20on%20Locus.md):
  latency targets, present modes, hidden windows, keys in `keymap.toml`.
- [Files, crash safety and logging](research/Files%2C%20crash%20safety%20and%20logging.md):
  encodings, atomic save, outside changes, recovery files, logs.
- [Search, picker, grammars and LSP crates](research/Search%2C%20picker%2C%20grammars%20and%20LSP%20crates.md):
  regex over a rope, fuzzy matching, query licenses, `lsp-types`,
  child processes.
- [Editor state ownership across crates](research/Editor%20state%20ownership%20across%20crates.md):
  where `Editor`, documents, views and commands live.

Skipped research (kept for reference, not planned):

- [Agent Client Protocol](research/O_%20Integrating%20the%20Agent%20Client%20Protocol%20in%20Glyph%27s%20Architecture.markdown):
  AI coding agents over ACP (JSON-RPC over stdio, like LSP) in Glyph.
  Skipped by the maintainer, 2026-11-27.
