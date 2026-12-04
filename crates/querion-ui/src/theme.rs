use std::collections::BTreeMap;

use std::ops::Range;

use querion_editor::{DiffMark, FileColor, HunkKind, Severity};
use querion_render::{ColorSpan, Face, Rgba};

/// The colors panes draw with. The default is the built-in Dark theme,
/// the same values as `querion_config::Colors::default()`, without syntax
/// colors.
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
    pub border: Rgba,
    pub error: Rgba,
    pub warning: Rgba,
    pub info: Rgba,
    pub hint: Rgba,
    pub picker_background: Rgba,
    pub picker_group: Rgba,
    pub picker_match: Rgba,
    pub tree_guide: Rgba,
    pub gutter_background: Rgba,
    pub line_number: Rgba,
    pub line_number_current: Rgba,
    pub mark: Rgba,
    pub scrollbar: Rgba,
    pub scrollbar_focused: Rgba,
    pub scrollbar_hit: Rgba,
    pub popup_background: Rgba,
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
    /// The tints of code blocks by depth, going back and forth past the
    /// fourth, and the rule beside the cursor's block.
    pub code_blocks: [Rgba; 4],
    pub code_block_scope: Rgba,
    /// A label jump's label text, the cell under it, a label shown before
    /// the second character, and the pairs it marks.
    pub jump_label: Rgba,
    pub jump_label_background: Rgba,
    pub jump_label_preview: Rgba,
    pub jump_target: Rgba,
    /// Under the tabstops of the snippet being filled in.
    pub snippet_tabstop: Rgba,
    /// Text shown inside lines that is not part of the file, and the box
    /// under it.
    pub inlay_foreground: Rgba,
    pub inlay_background: Rgba,
    /// File type icons, by `FileColor` index.
    pub file_icons: [Rgba; FileColor::ALL.len()],
    /// Highlight names such as `function.method` to text styles.
    pub syntax: BTreeMap<String, SyntaxStyle>,
}

/// How a highlight name draws: its color, or the text color for
/// `None`, and its face.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyntaxStyle {
    pub color: Option<Rgba>,
    pub bold: bool,
    pub italic: bool,
}

impl SyntaxStyle {
    #[must_use]
    pub const fn face(&self) -> Face {
        Face::new(self.bold, self.italic)
    }
}

impl From<Rgba> for SyntaxStyle {
    fn from(color: Rgba) -> Self {
        Self {
            color: Some(color),
            ..Self::default()
        }
    }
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

    /// A file type icon's color.
    #[must_use]
    pub const fn file_icon(&self, color: FileColor) -> Rgba {
        self.file_icons[color.index()]
    }

    /// The style of the longest dotted prefix of `name` the theme has,
    /// whole: `function.method`, else `function`; `None` draws plain.
    #[must_use]
    pub fn syntax_style(&self, name: &str) -> Option<SyntaxStyle> {
        let mut name = name;
        loop {
            if let Some(&style) = self.syntax.get(name) {
                return Some(style);
            }
            name = &name[..name.rfind('.')?];
        }
    }

    /// `bytes` drawn as the highlight `name`, in `text` when its style
    /// has no color; `None` when the theme leaves the name plain.
    #[must_use]
    pub fn syntax_span(&self, name: &str, bytes: Range<usize>, text: Rgba) -> Option<ColorSpan> {
        let style = self.syntax_style(name)?;
        Some(ColorSpan {
            bytes,
            color: style.color.unwrap_or(text),
            face: style.face(),
        })
    }
}

impl Default for Theme {
    #[allow(clippy::too_many_lines)]
    fn default() -> Self {
        Self {
            background: Rgba::rgb(0x1e, 0x1f, 0x22),
            foreground: Rgba::rgb(0xbc, 0xbe, 0xc4),
            current_line: Rgba::rgb(0x26, 0x28, 0x2e),
            selection: Rgba::rgb(0x21, 0x42, 0x83),
            search_hit: Rgba::rgb(0x11, 0x49, 0x57),
            cursor: Rgba::rgb(0x5a, 0x5d, 0x63),
            secondary_cursor: Rgba::rgb(0x43, 0x45, 0x4a),
            status_background: Rgba::rgb(0x2b, 0x2d, 0x30),
            status_foreground: Rgba::rgb(0x9d, 0xa0, 0xa8),
            status_inactive_foreground: Rgba::rgb(0x6f, 0x73, 0x7a),
            separator: Rgba::rgb(0x39, 0x3b, 0x40),
            border: Rgba::rgb(0x43, 0x45, 0x4a),
            error: Rgba::rgb(0xf7, 0x54, 0x64),
            warning: Rgba::rgb(0xf2, 0xc5, 0x5c),
            info: Rgba::rgb(0x56, 0xa8, 0xf5),
            hint: Rgba::rgb(0x86, 0x8a, 0x91),
            picker_background: Rgba::rgb(0x2b, 0x2d, 0x30),
            picker_group: Rgba::rgb(0x33, 0x35, 0x3a),
            picker_match: Rgba::rgb(0x54, 0x8a, 0xf7),
            tree_guide: Rgba::rgb(0x6f, 0x73, 0x7a),
            gutter_background: Rgba::rgb(0x1e, 0x1f, 0x22),
            line_number: Rgba::rgb(0x4b, 0x50, 0x59),
            line_number_current: Rgba::rgb(0xa1, 0xa3, 0xab),
            mark: Rgba::rgb(0xb1, 0x89, 0xf5),
            scrollbar: Rgba::new(0xff, 0xff, 0xff, 0x26),
            scrollbar_focused: Rgba::new(0xff, 0xff, 0xff, 0x4d),
            scrollbar_hit: Rgba::rgb(0x72, 0xd6, 0xd6),
            popup_background: Rgba::rgb(0x2b, 0x2d, 0x30),
            markup_heading: Rgba::rgb(0xcf, 0x8e, 0x6d),
            markup_code: Rgba::rgb(0xd5, 0xb7, 0x78),
            markup_link: Rgba::rgb(0x54, 0x8a, 0xf7),
            signature_active: Rgba::rgb(0x83, 0xac, 0xfc),
            explorer_dir: Rgba::rgb(0xdf, 0xe1, 0xe5),
            explorer_error: Rgba::rgb(0xf7, 0x54, 0x64),
            panel_background: Rgba::rgb(0x2b, 0x2d, 0x30),
            git_lanes: [
                Rgba::rgb(0x54, 0x8a, 0xf7),
                Rgba::rgb(0xcf, 0x8e, 0x6d),
                Rgba::rgb(0x73, 0xbd, 0x79),
                Rgba::rgb(0xc7, 0x7d, 0xbb),
                Rgba::rgb(0xf2, 0xc5, 0x5c),
                Rgba::rgb(0x2a, 0xac, 0xb8),
                Rgba::rgb(0xf7, 0x54, 0x64),
                Rgba::rgb(0xfa, 0x7d, 0xb1),
            ],
            git_head: Rgba::rgb(0x73, 0xbd, 0x79),
            git_branch: Rgba::rgb(0x54, 0x8a, 0xf7),
            git_remote: Rgba::rgb(0xc7, 0x7d, 0xbb),
            git_tag: Rgba::rgb(0xf2, 0xc5, 0x5c),
            diff_added: Rgba::rgb(0x54, 0x91, 0x59),
            diff_changed: Rgba::rgb(0x37, 0x5f, 0xad),
            diff_deleted: Rgba::rgb(0xf7, 0x54, 0x64),
            diff_added_background: Rgba::new(0x54, 0x91, 0x59, 0x2e),
            diff_added_word: Rgba::new(0x54, 0x91, 0x59, 0x66),
            diff_deleted_background: Rgba::new(0xf7, 0x54, 0x64, 0x1f),
            diff_deleted_word: Rgba::new(0xf7, 0x54, 0x64, 0x4d),
            conflict: Rgba::rgb(0xde, 0x6a, 0x66),
            conflict_ours_background: Rgba::new(0x54, 0x8a, 0xf7, 0x1f),
            conflict_theirs_background: Rgba::new(0xc7, 0x7d, 0xbb, 0x1f),
            conflict_base_background: Rgba::new(0x86, 0x8a, 0x91, 0x1a),
            code_blocks: [
                Rgba::new(0xa8, 0xad, 0xb8, 0x0a),
                Rgba::new(0xa8, 0xad, 0xb8, 0x17),
                Rgba::new(0xa8, 0xad, 0xb8, 0x26),
                Rgba::new(0xa8, 0xad, 0xb8, 0x38),
            ],
            code_block_scope: Rgba::rgb(0x86, 0x8a, 0x91),
            jump_label: Rgba::rgb(0x1e, 0x1f, 0x22),
            jump_label_background: Rgba::rgb(0xcf, 0x8e, 0x6d),
            jump_label_preview: Rgba::rgb(0x86, 0x8a, 0x91),
            jump_target: Rgba::new(0xcf, 0x8e, 0x6d, 0x33),
            snippet_tabstop: Rgba::rgb(0x56, 0xa8, 0xf5),
            inlay_foreground: Rgba::rgb(0x7a, 0x7e, 0x85),
            inlay_background: Rgba::new(0x21, 0x42, 0x83, 0x4d),
            file_icons: [
                Rgba::rgb(0x9d, 0xa0, 0xa8),
                Rgba::rgb(0xde, 0xa5, 0x84),
                Rgba::rgb(0x8c, 0x9b, 0xb0),
                Rgba::rgb(0xcb, 0xcb, 0x41),
                Rgba::rgb(0x51, 0x9a, 0xba),
                Rgba::rgb(0x89, 0xe0, 0x51),
                Rgba::rgb(0xff, 0xbc, 0x03),
                Rgba::rgb(0xcb, 0xcb, 0x41),
                Rgba::rgb(0x51, 0x9a, 0xba),
                Rgba::rgb(0x8d, 0xc1, 0x49),
                Rgba::rgb(0xe4, 0x4d, 0x26),
                Rgba::rgb(0x42, 0xa5, 0xf5),
                Rgba::rgb(0x59, 0x9e, 0xff),
                Rgba::rgb(0x00, 0xad, 0xd8),
                Rgba::rgb(0x51, 0xa0, 0xcf),
                Rgba::rgb(0xa0, 0x74, 0xc4),
                Rgba::rgb(0xf1, 0x4c, 0x28),
                Rgba::rgb(0x45, 0x8e, 0xe6),
                Rgba::rgb(0x6d, 0x80, 0x86),
                Rgba::rgb(0xa0, 0x74, 0xc4),
                Rgba::rgb(0xec, 0xa5, 0x17),
                Rgba::rgb(0xbb, 0xbb, 0xbb),
                Rgba::rgb(0xd0, 0xbf, 0x41),
            ],
            syntax: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_style_falls_back_by_dotted_prefix() {
        let red = SyntaxStyle::from(Rgba::rgb(255, 0, 0));
        let blue = SyntaxStyle::from(Rgba::rgb(0, 0, 255));
        let theme = Theme {
            syntax: BTreeMap::from([
                ("function".to_owned(), red),
                ("function.macro".to_owned(), blue),
            ]),
            ..Theme::default()
        };
        assert_eq!(theme.syntax_style("function"), Some(red));
        assert_eq!(theme.syntax_style("function.method"), Some(red));
        assert_eq!(theme.syntax_style("function.method.call"), Some(red));
        assert_eq!(theme.syntax_style("function.macro"), Some(blue));
        assert_eq!(theme.syntax_style("function.macro.x"), Some(blue));
        assert_eq!(theme.syntax_style("functions"), None);
        assert_eq!(theme.syntax_style("keyword"), None);
        assert_eq!(theme.syntax_style(""), None);
        assert_eq!(Theme::default().syntax_style("function"), None);
    }

    #[test]
    fn the_longest_prefix_entry_wins_whole() {
        let purple = Rgba::rgb(0xc7, 0x7d, 0xbb);
        let orange = Rgba::rgb(0xcf, 0x8e, 0x6d);
        let theme = Theme {
            syntax: BTreeMap::from([
                (
                    "constant".to_owned(),
                    SyntaxStyle {
                        color: Some(purple),
                        bold: false,
                        italic: true,
                    },
                ),
                ("constant.builtin".to_owned(), SyntaxStyle::from(orange)),
                (
                    "markup.strong".to_owned(),
                    SyntaxStyle {
                        color: None,
                        bold: true,
                        italic: false,
                    },
                ),
            ]),
            ..Theme::default()
        };
        let text = theme.foreground;
        let span = |name: &str| theme.syntax_span(name, 0..3, text);
        assert_eq!(
            span("constant.character"),
            Some(ColorSpan {
                bytes: 0..3,
                color: purple,
                face: Face::Italic,
            })
        );
        assert_eq!(
            span("constant.builtin.boolean"),
            Some(ColorSpan {
                bytes: 0..3,
                color: orange,
                face: Face::Regular,
            })
        );
        assert_eq!(
            span("markup.strong"),
            Some(ColorSpan {
                bytes: 0..3,
                color: text,
                face: Face::Bold,
            })
        );
        assert_eq!(
            theme.syntax_style("markup.strong").and_then(|s| s.color),
            None
        );
        assert_eq!(span("markup"), None);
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
        const PLAIN: [&str; 11] = [
            "constructor",
            "embedded",
            "module",
            "module.builtin",
            "operator",
            "punctuation.bracket",
            "punctuation.delimiter",
            "punctuation.special",
            "type",
            "variable",
            "variable.parameter",
        ];
        for name in querion_config::ThemeFile::builtin_names() {
            let syntax =
                querion_config::ThemeFile::builtin(name).map_or_default(|file| file.syntax);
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
            let mut uncolored: Vec<&str> = querion_syntax::GRAMMARS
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
