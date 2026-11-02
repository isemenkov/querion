# UI (`glyph-ui`)

All UI is drawn by Glyph; no native widgets. Source: custom-drawn
research, "Custom-Drawing UI Component Architecture".

## Compositor

- A stack of layers; higher layers draw on top (editor panes, then
  status bar, then popups and pickers).
- Each frame: layout, then each visible component emits draw commands.
- Input: keyboard goes to the focused component (normally the editor
  pane); mouse events are hit-tested top layer first.
- Components return actions (`SwitchView`, `Open(path)`, …) to the
  editor instead of changing editor state themselves.

## Component trait

`render`, `handle_event`, `size` (intrinsic size for layout). Components
keep only UI state (hover, input text); document and view state,
scroll position included, comes from `glyph-editor`, which `glyph-ui`
reads but does not change. `EditorPane` draws the scroll position its
`View` holds.

## Components

| Component | Shows |
|---|---|
| `EditorPane` | Text of a `View`, selections, cursors, inline diagnostics, search hits |
| `Gutter` | Line numbers, diagnostic and mark signs |
| `Scrollbar` | Thumb sized to the visible part; click and drag |
| `StatusBar` | Mode, file, position, encoding, messages |
| `Minibuffer` | Prompt line with input and completion |
| `Picker` | Fuzzy list (files, buffers, commands, symbols) |
| `Popup` | Hover, completion, signature help, positioned at a document point |
| `TabBar` | Open buffers |

Splits are a layout tree of `EditorPane`s.

## Theme

Colors, fonts and sizes from a theme file in [config.md](config.md);
Tree-sitter highlight names map to theme keys.
