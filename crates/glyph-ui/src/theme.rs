use glyph_render::Rgba;

/// The colors panes draw with. The default is the built-in Catppuccin
/// Mocha, the same values as `glyph_config::Colors::default()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub background: Rgba,
    pub foreground: Rgba,
    pub current_line: Rgba,
    pub selection: Rgba,
    pub search_hit: Rgba,
    pub cursor: Rgba,
    pub secondary_cursor: Rgba,
    pub status_background: Rgba,
    pub status_foreground: Rgba,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            background: Rgba::rgb(0x1e, 0x1e, 0x2e),
            foreground: Rgba::rgb(0xcd, 0xd6, 0xf4),
            current_line: Rgba::rgb(0x31, 0x32, 0x44),
            selection: Rgba::new(0x93, 0x99, 0xb2, 0x40),
            search_hit: Rgba::new(0xf9, 0xe2, 0xaf, 0x33),
            cursor: Rgba::rgb(0x58, 0x5b, 0x70),
            secondary_cursor: Rgba::rgb(0x45, 0x47, 0x5a),
            status_background: Rgba::rgb(0x18, 0x18, 0x25),
            status_foreground: Rgba::rgb(0xba, 0xc2, 0xde),
        }
    }
}
