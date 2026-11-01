# Syntax (`glyph-syntax`)

Tree-sitter, built in. Source: custom-drawn research, "Advanced
Tooling".

- One parser per language, created when a file of that language opens.
- Each `Transaction` is converted to Tree-sitter `InputEdit`s (byte
  offsets and points) and the tree is re-parsed incrementally.
- Highlight queries map nodes to highlight names; the UI maps names to
  theme colors.
- Also from queries: text objects (function, class, argument),
  expand/shrink selection, indentation, injections (e.g. code blocks in
  Markdown).
- Parsing large edits runs on a worker; the UI keeps the last tree's
  highlights until the new one arrives.

## Grammars

How grammars ship is open: grammar crates compiled in (simple,
reproducible, bigger binary) vs. loading `.so` files at runtime (Helix
style). Start with a few compiled in.

## Open questions

- Research proposes testing with "fake parsers that return hardcoded
  trees". Tree-sitter trees cannot be built by hand; test with a real
  small grammar instead.
- `tree-sitter` is a C library (`cc` at build time); the "pure Rust"
  goal does not hold here and that is accepted.
