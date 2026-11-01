# Glyph docs

| Doc | What |
|---|---|
| [process.md](process.md) | How changes are planned, built, versioned and committed |
| [roadmap.md](roadmap.md) | Phases and status of every change request |
| [architecture/](architecture/README.md) | Current design, one file per topic |
| [plans/changes/](plans/changes/) | Implementation plans (records) |
| [research/](research/) | Frozen background research, unverified |

Research inputs:

- [Custom-drawn editor](research/Architecting%20a%20Stable%2C%20Low-Maintenance%20Custom-Drawn%20Editor_%20A%20Synthesis%20of%20Emacs%20Concepts%20and%20Helix%27s%20Modal%20Model%20in%20Rust.markdown): primary source for platform, rendering,
  concurrency and architecture.
- [Terminal editor blueprint](research/A%20Solo%20Developer%27s%20Guide%20to%20Building%20a%20Stable%2C%20Maintainable%20Terminal%20Editor_%20An%20Architectural%20Blueprint%20in%20Rust.markdown): written for a terminal editor.
  Glyph is not one; only its editing model, feature priorities and
  phasing carry over (see [architecture/scope.md](architecture/scope.md)).
