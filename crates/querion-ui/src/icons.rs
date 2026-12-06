use querion_editor::completion::kind_tag;
use querion_editor::{FileIcon, Severity, TreeIcon};

/// A mark the UI draws: an icon from the bundled icon face, or with
/// icons off the text mark Querion showed before icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Error,
    Warning,
    Info,
    Hint,
    Modified,
    ReadOnly,
    /// Before a password or passphrase prompt.
    Secret,
    /// An LSP `CompletionItemKind`.
    Kind(u32),
    /// A file's type or a directory, before its name.
    File(FileIcon),
    /// Before the name of a key column of a result grid.
    Key,
    /// Before a row of the schema tree.
    Tree(TreeIcon),
}

impl Icon {
    #[must_use]
    pub const fn for_severity(severity: Severity) -> Self {
        match severity {
            Severity::Error => Self::Error,
            Severity::Warning => Self::Warning,
            Severity::Info => Self::Info,
            Severity::Hint => Self::Hint,
        }
    }

    /// The icon of a completion kind, VS Code's mapping; a kind outside
    /// 1 to 25 shows a blank cell.
    #[must_use]
    pub const fn for_kind(kind: u32) -> Self {
        Self::Kind(kind)
    }

    /// The Nerd Font char, a space for an unknown kind.
    #[must_use]
    pub fn querion(self) -> char {
        self.glyph_str().chars().next().unwrap_or(' ')
    }

    /// The text mark: `●` for a diagnostic, `[+]`, `[RO]`, the kind's
    /// two-letter tag, nothing before a schema tree row, `▸` for a
    /// directory and nothing for a file.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Error | Self::Warning | Self::Info | Self::Hint => "●",
            Self::Modified => "[+]",
            Self::ReadOnly => "[RO]",
            Self::Secret => "[hidden]",
            Self::Tree(_) => "",
            Self::Kind(kind) => kind_tag(kind),
            Self::File(icon) => icon.text(),
            Self::Key => "*",
        }
    }

    /// The icon with `icons`, else the text mark.
    #[must_use]
    pub const fn show(self, icons: bool) -> &'static str {
        if icons { self.glyph_str() } else { self.text() }
    }

    const fn glyph_str(self) -> &'static str {
        match self {
            Self::Error => "\u{ea87}",
            Self::Warning => "\u{ea6c}",
            Self::Info => "\u{ea74}",
            Self::Hint => "\u{ea61}",
            Self::Modified => "\u{ea71}",
            Self::ReadOnly | Self::Secret => "\u{ea75}",
            Self::Kind(19) => "\u{ea83}",
            Self::File(icon) => file_glyph(icon),
            Self::Key => "\u{eb11}",
            Self::Tree(icon) => tree_glyph(icon),
            Self::Kind(kind) => match kind {
                1 => "\u{ea93}",
                2..=4 => "\u{ea8c}",
                5 => "\u{eb5f}",
                6 => "\u{ea88}",
                7 => "\u{eb5b}",
                8 => "\u{eb61}",
                9 => "\u{ea8b}",
                10 => "\u{eb65}",
                11 => "\u{ea96}",
                12 | 13 => "\u{ea95}",
                14 => "\u{eb62}",
                15 => "\u{eb66}",
                16 => "\u{eb5c}",
                17 => "\u{eb60}",
                18 => "\u{eb36}",
                20 => "\u{eb5e}",
                21 => "\u{eb5d}",
                22 => "\u{ea91}",
                23 => "\u{ea86}",
                24 => "\u{eb64}",
                25 => "\u{ea92}",
                _ => " ",
            },
        }
    }
}

/// The codicon of a schema tree row: `database`, `symbol-namespace`,
/// `folder`, `table`, `eye` for a view, `symbol-method`, `symbol-field`,
/// `list-ordered` for an index, `key`, `symbol-event` for a trigger.
const fn tree_glyph(icon: TreeIcon) -> &'static str {
    match icon {
        TreeIcon::Connection => "\u{eace}",
        TreeIcon::Schema => "\u{ea8b}",
        TreeIcon::Folder => "\u{ea83}",
        TreeIcon::Table => "\u{ebb7}",
        TreeIcon::View => "\u{ea70}",
        TreeIcon::Routine => "\u{ea8c}",
        TreeIcon::Column => "\u{eb5f}",
        TreeIcon::Index => "\u{eb05}",
        TreeIcon::Key => "\u{eb11}",
        TreeIcon::Trigger => "\u{ea86}",
    }
}

/// A file type's Seti-UI icon, the codicons `folder` and `file` for a
/// directory and any other file.
const fn file_glyph(icon: FileIcon) -> &'static str {
    match icon {
        FileIcon::Folder => "\u{ea83}",
        FileIcon::File => "\u{ea7b}",
        FileIcon::Config => "\u{e615}",
        FileIcon::Json => "\u{e60b}",
        FileIcon::Sql => "\u{e64d}",
    }
}

#[cfg(test)]
mod tests {
    use querion_render::{ICON_FAMILY, TextSettings, TextSystem, is_icon};

    use super::*;

    fn all() -> Vec<Icon> {
        let mut icons = vec![
            Icon::Error,
            Icon::Warning,
            Icon::Info,
            Icon::Hint,
            Icon::Modified,
            Icon::ReadOnly,
            Icon::Secret,
        ];
        icons.extend((1..=25).map(Icon::for_kind));
        icons.push(Icon::Key);
        icons.extend(FILE_ICONS.map(Icon::File));
        icons.extend(TreeIcon::ALL.map(Icon::Tree));
        icons
    }

    const FILE_ICONS: [FileIcon; 5] = [
        FileIcon::Folder,
        FileIcon::File,
        FileIcon::Config,
        FileIcon::Json,
        FileIcon::Sql,
    ];

    #[test]
    fn file_icons_are_a_folder_and_types_with_a_directory_mark() {
        for icon in FILE_ICONS {
            let text = if icon == FileIcon::Folder { "▸" } else { "" };
            assert_eq!(Icon::File(icon).show(false), text, "{icon:?}");
        }
        assert_eq!(Icon::File(FileIcon::Folder).querion(), '\u{ea83}');
        assert_eq!(Icon::File(FileIcon::Sql).querion(), '\u{e64d}');
    }

    #[test]
    fn every_icon_is_one_char_of_the_icon_face() {
        for icon in all() {
            assert_eq!(icon.show(true).chars().count(), 1, "{icon:?}");
            assert!(is_icon(icon.querion()), "{icon:?}");
        }
        for kind in [0, 26, 99] {
            assert_eq!(Icon::for_kind(kind).querion(), ' ');
        }
    }

    #[test]
    fn the_text_marks_are_the_old_ones() {
        for severity in [
            Severity::Error,
            Severity::Warning,
            Severity::Info,
            Severity::Hint,
        ] {
            assert_eq!(Icon::for_severity(severity).show(false), "●");
        }
        assert_eq!(Icon::Modified.show(false), "[+]");
        assert_eq!(Icon::ReadOnly.show(false), "[RO]");
        for kind in 0..=26 {
            assert_eq!(Icon::for_kind(kind).show(false), kind_tag(kind));
        }
    }

    #[test]
    fn kinds_follow_the_vs_code_mapping() {
        let glyphs: Vec<u32> = (1..=25)
            .map(|kind| u32::from(Icon::for_kind(kind).querion()))
            .collect();
        assert_eq!(
            glyphs,
            [
                0xea93, 0xea8c, 0xea8c, 0xea8c, 0xeb5f, 0xea88, 0xeb5b, 0xeb61, 0xea8b, 0xeb65,
                0xea96, 0xea95, 0xea95, 0xeb62, 0xeb66, 0xeb5c, 0xeb60, 0xeb36, 0xea83, 0xeb5e,
                0xeb5d, 0xea91, 0xea86, 0xeb64, 0xea92
            ]
        );
    }

    #[test]
    fn every_icon_shapes_from_the_icon_face_in_one_cell() {
        for font_size in [12.0, 14.0, 18.0] {
            let mut text = TextSystem::bundled_only(TextSettings {
                family: "JetBrains Mono".to_owned(),
                font_size,
                line_height: font_size * 1.4,
                tab_width: 4,
                ligatures: true,
            });
            let cell = text.cell_width();
            for icon in all() {
                text.shape_visible([(0, icon.show(true))]);
                let glyphs: Vec<_> = text.visible_line(0).map_or_default(|line| {
                    line.glyphs()
                        .map(|g| (g.glyph_id, g.w, g.font_id))
                        .collect()
                });
                assert_eq!(glyphs.len(), 1, "{icon:?}");
                let (id, width, font) = glyphs[0];
                assert_ne!(id, 0, "{icon:?}");
                assert!(
                    (width - cell).abs() < 1e-3,
                    "{icon:?} is {width} wide at {font_size}"
                );
                let face = text.font_system().db().face(font);
                assert_eq!(
                    face.and_then(|face| face.families.first())
                        .map(|(name, _)| name.as_str()),
                    Some(ICON_FAMILY),
                    "{icon:?}"
                );
            }
        }
    }
}
