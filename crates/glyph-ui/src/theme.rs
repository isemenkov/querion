use std::collections::BTreeMap;

use glyph_editor::{DiffMark, HunkKind, Severity};
use glyph_render::Rgba;

/// The colors panes draw with. The default is the built-in Catppuccin
/// Mocha, the same values as `glyph_config::Colors::default()`, without
/// syntax colors.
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
    pub status_inactive_foreground: Rgba,
    pub separator: Rgba,
    pub error: Rgba,
    pub warning: Rgba,
    pub info: Rgba,
    pub hint: Rgba,
    pub picker_background: Rgba,
    pub picker_match: Rgba,
    pub gutter_background: Rgba,
    pub line_number: Rgba,
    pub line_number_current: Rgba,
    pub mark: Rgba,
    pub scrollbar: Rgba,
    pub scrollbar_focused: Rgba,
    pub scrollbar_hit: Rgba,
    pub popup_background: Rgba,
    pub popup_border: Rgba,
    pub markup_heading: Rgba,
    pub markup_code: Rgba,
    pub markup_link: Rgba,
    pub signature_active: Rgba,
    pub explorer_dir: Rgba,
    pub explorer_error: Rgba,
    pub panel_background: Rgba,
    /// The git log graph's branch colors, by color index.
    pub git_lanes: [Rgba; 8],
    /// Ref badge fills in the git log.
    pub git_head: Rgba,
    pub git_branch: Rgba,
    pub git_remote: Rgba,
    pub git_tag: Rgba,
    /// Diff signs in the gutter and on the scrollbar, by kind.
    pub diff_added: Rgba,
    pub diff_changed: Rgba,
    pub diff_deleted: Rgba,
    /// The inline changes: lines and changed words, old and new.
    pub diff_added_background: Rgba,
    pub diff_added_word: Rgba,
    pub diff_deleted_background: Rgba,
    pub diff_deleted_word: Rgba,
    /// Merge conflicts: their marks, then the backgrounds of their
    /// sides.
    pub conflict: Rgba,
    pub conflict_ours_background: Rgba,
    pub conflict_theirs_background: Rgba,
    pub conflict_base_background: Rgba,
    /// The tints of code blocks by depth, cycling, and the rule beside
    /// the cursor's block.
    pub code_blocks: [Rgba; 4],
    pub code_block_scope: Rgba,
    /// A label jump's label text, the cell under it, a label shown before
    /// the second character, and the pairs it marks.
    pub jump_label: Rgba,
    pub jump_label_background: Rgba,
    pub jump_label_preview: Rgba,
    pub jump_target: Rgba,
    /// Highlight names such as `function.method` to text colors.
    pub syntax: BTreeMap<String, Rgba>,
}

impl Theme {
    /// Underlines, gutter signs and scrollbar ticks of diagnostics.
    #[must_use]
    pub const fn severity(&self, severity: Severity) -> Rgba {
        match severity {
            Severity::Error => self.error,
            Severity::Warning => self.warning,
            Severity::Info => self.info,
            Severity::Hint => self.hint,
        }
    }

    /// Gutter marks and scrollbar ticks of git changes.
    #[must_use]
    pub const fn diff(&self, kind: HunkKind) -> Rgba {
        match kind {
            HunkKind::Added => self.diff_added,
            HunkKind::Changed => self.diff_changed,
            HunkKind::Deleted => self.diff_deleted,
        }
    }

    /// The background of the inline changes `mark` covers, at half its
    /// alpha when `staged`.
    #[must_use]
    pub const fn diff_mark(&self, mark: DiffMark, staged: bool) -> Rgba {
        let Rgba([r, g, b, a]) = match mark {
            DiffMark::Old => self.diff_deleted_background,
            DiffMark::New => self.diff_added_background,
            DiffMark::OldWord => self.diff_deleted_word,
            DiffMark::NewWord => self.diff_added_word,
        };
        Rgba([r, g, b, if staged { a / 2 } else { a }])
    }

    /// The color of the longest dotted prefix of `name` the theme has:
    /// `function.method`, else `function`; `None` draws the foreground.
    #[must_use]
    pub fn syntax_color(&self, name: &str) -> Option<Rgba> {
        let mut name = name;
        loop {
            if let Some(&color) = self.syntax.get(name) {
                return Some(color);
            }
            name = &name[..name.rfind('.')?];
        }
    }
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
            status_inactive_foreground: Rgba::rgb(0x7f, 0x84, 0x9c),
            separator: Rgba::rgb(0x31, 0x32, 0x44),
            error: Rgba::rgb(0xf3, 0x8b, 0xa8),
            warning: Rgba::rgb(0xf9, 0xe2, 0xaf),
            info: Rgba::rgb(0x89, 0xdc, 0xeb),
            hint: Rgba::rgb(0x94, 0xe2, 0xd5),
            picker_background: Rgba::rgb(0x18, 0x18, 0x25),
            picker_match: Rgba::rgb(0x89, 0xb4, 0xfa),
            gutter_background: Rgba::rgb(0x18, 0x18, 0x25),
            line_number: Rgba::rgb(0x6c, 0x70, 0x86),
            line_number_current: Rgba::rgb(0xb4, 0xbe, 0xfe),
            mark: Rgba::rgb(0xcb, 0xa6, 0xf7),
            scrollbar: Rgba::new(0x6c, 0x70, 0x86, 0x66),
            scrollbar_focused: Rgba::new(0x93, 0x99, 0xb2, 0x99),
            scrollbar_hit: Rgba::rgb(0xf9, 0xe2, 0xaf),
            popup_background: Rgba::rgb(0x18, 0x18, 0x25),
            popup_border: Rgba::rgb(0x45, 0x47, 0x5a),
            markup_heading: Rgba::rgb(0x89, 0xb4, 0xfa),
            markup_code: Rgba::rgb(0xfa, 0xb3, 0x87),
            markup_link: Rgba::rgb(0x74, 0xc7, 0xec),
            signature_active: Rgba::rgb(0xf9, 0xe2, 0xaf),
            explorer_dir: Rgba::rgb(0xb4, 0xbe, 0xfe),
            explorer_error: Rgba::rgb(0xf3, 0x8b, 0xa8),
            panel_background: Rgba::rgb(0x18, 0x18, 0x25),
            git_lanes: [
                Rgba::rgb(0x89, 0xb4, 0xfa),
                Rgba::rgb(0xfa, 0xb3, 0x87),
                Rgba::rgb(0xa6, 0xe3, 0xa1),
                Rgba::rgb(0xcb, 0xa6, 0xf7),
                Rgba::rgb(0xf9, 0xe2, 0xaf),
                Rgba::rgb(0x94, 0xe2, 0xd5),
                Rgba::rgb(0xf3, 0x8b, 0xa8),
                Rgba::rgb(0xf5, 0xc2, 0xe7),
            ],
            git_head: Rgba::rgb(0xa6, 0xe3, 0xa1),
            git_branch: Rgba::rgb(0x89, 0xb4, 0xfa),
            git_remote: Rgba::rgb(0xcb, 0xa6, 0xf7),
            git_tag: Rgba::rgb(0xf9, 0xe2, 0xaf),
            diff_added: Rgba::rgb(0xa6, 0xe3, 0xa1),
            diff_changed: Rgba::rgb(0x89, 0xb4, 0xfa),
            diff_deleted: Rgba::rgb(0xf3, 0x8b, 0xa8),
            diff_added_background: Rgba::new(0xa6, 0xe3, 0xa1, 0x1f),
            diff_added_word: Rgba::new(0xa6, 0xe3, 0xa1, 0x4d),
            diff_deleted_background: Rgba::new(0xf3, 0x8b, 0xa8, 0x26),
            diff_deleted_word: Rgba::new(0xf3, 0x8b, 0xa8, 0x59),
            conflict: Rgba::rgb(0xfa, 0xb3, 0x87),
            conflict_ours_background: Rgba::new(0x89, 0xb4, 0xfa, 0x1f),
            conflict_theirs_background: Rgba::new(0xcb, 0xa6, 0xf7, 0x1f),
            conflict_base_background: Rgba::new(0x93, 0x99, 0xb2, 0x1a),
            code_blocks: [
                Rgba::new(0x89, 0xb4, 0xfa, 0x24),
                Rgba::new(0xf9, 0xe2, 0xaf, 0x17),
                Rgba::new(0xcb, 0xa6, 0xf7, 0x24),
                Rgba::new(0x94, 0xe2, 0xd5, 0x17),
            ],
            code_block_scope: Rgba::rgb(0x7f, 0x84, 0x9c),
            jump_label: Rgba::rgb(0x11, 0x11, 0x1b),
            jump_label_background: Rgba::rgb(0xfa, 0xb3, 0x87),
            jump_label_preview: Rgba::rgb(0x93, 0x99, 0xb2),
            jump_target: Rgba::new(0xfa, 0xb3, 0x87, 0x33),
            syntax: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_color_falls_back_by_dotted_prefix() {
        let red = Rgba::rgb(255, 0, 0);
        let blue = Rgba::rgb(0, 0, 255);
        let theme = Theme {
            syntax: BTreeMap::from([
                ("function".to_owned(), red),
                ("function.macro".to_owned(), blue),
            ]),
            ..Theme::default()
        };
        assert_eq!(theme.syntax_color("function"), Some(red));
        assert_eq!(theme.syntax_color("function.method"), Some(red));
        assert_eq!(theme.syntax_color("function.macro"), Some(blue));
        assert_eq!(theme.syntax_color("function.macro.x"), Some(blue));
        assert_eq!(theme.syntax_color("functions"), None);
        assert_eq!(theme.syntax_color("keyword"), None);
        assert_eq!(theme.syntax_color(""), None);
        assert_eq!(Theme::default().syntax_color("function"), None);
    }

    #[test]
    fn severities_have_their_colors() {
        let theme = Theme::default();
        assert_eq!(
            [
                Severity::Error,
                Severity::Warning,
                Severity::Info,
                Severity::Hint
            ]
            .map(|severity| theme.severity(severity)),
            [theme.error, theme.warning, theme.info, theme.hint]
        );
        assert_ne!(theme.error, theme.warning);
    }

    #[test]
    fn bundled_themes_color_every_capture_but_the_plain_ones() {
        const PLAIN: [&str; 2] = ["embedded", "variable"];
        for name in glyph_config::ThemeFile::builtin_names() {
            let syntax = glyph_config::ThemeFile::builtin(name).map_or_default(|file| file.syntax);
            let colored = |capture: &str| {
                let mut capture = capture;
                loop {
                    if syntax.contains_key(capture) {
                        return true;
                    }
                    match capture.rfind('.') {
                        Some(dot) => capture = &capture[..dot],
                        None => return false,
                    }
                }
            };
            let mut uncolored: Vec<&str> = glyph_syntax::GRAMMARS
                .iter()
                .flat_map(|grammar| grammar.highlight_names().iter().copied())
                .filter(|capture| !colored(capture) && !PLAIN.contains(capture))
                .collect();
            uncolored.sort_unstable();
            uncolored.dedup();
            assert!(uncolored.is_empty(), "{name}: {uncolored:?}");
        }
    }
}
