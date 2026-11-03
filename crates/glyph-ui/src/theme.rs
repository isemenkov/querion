use glyph_render::Rgba;

/// Built-in colors until theme files exist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub background: Rgba,
    pub foreground: Rgba,
    pub current_line: Rgba,
    pub selection: Rgba,
    pub cursor: Rgba,
    pub secondary_cursor: Rgba,
    pub status_background: Rgba,
    pub status_foreground: Rgba,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            background: Rgba::rgb(0x27, 0x30, 0x3f),
            foreground: Rgba::rgb(0xd4, 0xd4, 0xd4),
            current_line: Rgba::rgb(0x31, 0x3c, 0x4e),
            selection: Rgba::rgb(0x3d, 0x4f, 0x6e),
            cursor: Rgba::rgb(0x52, 0x6f, 0xa0),
            secondary_cursor: Rgba::rgb(0x46, 0x57, 0x75),
            status_background: Rgba::rgb(0x1e, 0x25, 0x31),
            status_foreground: Rgba::rgb(0xd4, 0xd4, 0xd4),
        }
    }
}
