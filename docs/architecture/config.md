# Configuration (`glyph-config`)

Static TOML, no scripting. Source: custom-drawn research,
"Configuration and Extensibility Decision"; the terminal blueprint
agrees.

| File | Holds |
|---|---|
| `config.toml` | Editor and UI settings: theme, font, size, tab width, line numbers |
| `keymap.toml` | Bindings per mode and keymap layer, to command names |
| `languages.toml` | File types, grammar, language server and its settings, formatter |
| `themes/<name>.toml` | Colors and styles by highlight and UI key |

- Location: `$XDG_CONFIG_HOME/glyph/` (fallback and rules in
  [files.md](files.md#paths)); built-in defaults ship in the binary and
  user files override them.
- Parsed with `serde` + `toml` (proposed); unknown keys are errors with
  file, line and key in the message.
- Validated at startup and on reload. A bad file keeps the last good
  config and shows the error.
- Keymaps parse to `(mode, key sequence) → command name`, keeping file
  and line per binding. `glyph-config` does not know the command
  registry; `glyph-editor` checks the names and reports unknown ones
  with that file and line.

## Extensibility

None at runtime: no Lisp, Lua, WASM or plugins. "Extensible feel"
comes from the command registry, layered keymaps, the palette, and
piping selections through shell commands. A future scripting system
needs its own decision.
