use querion_editor::completion::kind_tag;
use querion_editor::symbols::kind_tag as symbol_tag;
use querion_editor::{ChangeGroup, FileIcon, GitMark, Severity, TreeIcon};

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
    /// Before each recent project on the dashboard.
    Project,
    /// Before a recent project on an ssh host, on the dashboard and in
    /// the project picker.
    Remote,
    /// Before the open project's branch on the dashboard.
    Branch,
    /// An LSP `CompletionItemKind`.
    Kind(u32),
    /// An LSP `SymbolKind`.
    Symbol(u32),
    /// Before an outline row with children: open, or folded.
    Fold {
        open: bool,
    },
    /// After a folded outline row's name.
    Folded,
    /// An explorer entry's git state.
    Git(GitMark),
    /// Before the window number in the minibuffer of linked windows.
    Windows,
    /// A file's type or a directory, before its name.
    File(FileIcon),
    /// Between two parts of the breadcrumbs.
    Crumb,
    /// Before a git status group's name on its header row.
    Group(ChangeGroup),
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
    /// two-letter tag, nothing before a project, a remote project, a
    /// branch, a window number or a git status group, a git state's
    /// letter, nothing before a schema tree row, `▸` for a directory, nothing for a file and `›` between
    /// breadcrumbs.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Error | Self::Warning | Self::Info | Self::Hint => "●",
            Self::Modified => "[+]",
            Self::ReadOnly => "[RO]",
            Self::Secret => "[hidden]",
            Self::Project
            | Self::Remote
            | Self::Branch
            | Self::Windows
            | Self::Group(_)
            | Self::Tree(_) => "",
            Self::Kind(kind) => kind_tag(kind),
            Self::Symbol(kind) => symbol_tag(kind),
            Self::Fold { open: true } => "▾",
            Self::Fold { open: false } => "▸",
            Self::Folded => "…",
            Self::Git(mark) => mark.letter(),
            Self::File(icon) => icon.text(),
            Self::Crumb => "›",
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
            Self::Project | Self::Kind(19) => "\u{ea83}",
            Self::Symbol(kind) => symbol_glyph(kind),
            Self::Fold { open: true } => "\u{eab4}",
            Self::Fold { open: false } | Self::Crumb => "\u{eab6}",
            Self::Folded => "\u{ea7c}",
            Self::Git(mark) => git_glyph(mark),
            Self::Windows => "\u{eb23}",
            Self::Remote => "\u{eb3a}",
            Self::Branch => "\u{ec6f}",
            Self::File(icon) => file_glyph(icon),
            Self::Group(group) => group_glyph(group),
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

/// The codicon of a git state: `diff_modified`, `diff_renamed`,
/// `diff_added` for an added or untracked file, `diff_removed`, `warning`
/// for a conflict.
const fn git_glyph(mark: GitMark) -> &'static str {
    match mark {
        GitMark::Changed => "\u{eade}",
        GitMark::Renamed => "\u{eae0}",
        GitMark::Added | GitMark::Untracked => "\u{eadc}",
        GitMark::Deleted => "\u{eadf}",
        GitMark::Conflict => "\u{ea6c}",
    }
}

/// The codicon of a git status group: `warning` for conflicts, `check`
/// for staged changes, `edit` for work tree changes, `question` for
/// untracked files.
const fn group_glyph(group: ChangeGroup) -> &'static str {
    match group {
        ChangeGroup::Conflicts => "\u{ea6c}",
        ChangeGroup::Staged => "\u{eab2}",
        ChangeGroup::Changes => "\u{ea73}",
        ChangeGroup::Untracked => "\u{eb32}",
    }
}

/// A file type's Seti-UI icon, `dev-rust` for Cargo's files, the
/// codicons `folder` and `file` for a directory and any other file.
const fn file_glyph(icon: FileIcon) -> &'static str {
    match icon {
        FileIcon::Folder => "\u{ea83}",
        FileIcon::File => "\u{ea7b}",
        FileIcon::Rust => "\u{e68b}",
        FileIcon::Cargo => "\u{e7a8}",
        FileIcon::Config => "\u{e615}",
        FileIcon::Yaml => "\u{e6a8}",
        FileIcon::Json => "\u{e60b}",
        FileIcon::Markdown => "\u{e609}",
        FileIcon::Readme => "\u{e66a}",
        FileIcon::Shell => "\u{e691}",
        FileIcon::Python => "\u{e606}",
        FileIcon::JavaScript => "\u{e60c}",
        FileIcon::TypeScript => "\u{e628}",
        FileIcon::React => "\u{e625}",
        FileIcon::Vue => "\u{e6a0}",
        FileIcon::Html => "\u{e60e}",
        FileIcon::Css => "\u{e614}",
        FileIcon::Sass => "\u{e603}",
        FileIcon::C => "\u{e649}",
        FileIcon::Cpp => "\u{e646}",
        FileIcon::Go => "\u{e627}",
        FileIcon::Lua => "\u{e620}",
        FileIcon::Php => "\u{e608}",
        FileIcon::Sql => "\u{e64d}",
        FileIcon::Git => "\u{e65d}",
        FileIcon::Docker => "\u{e650}",
        FileIcon::Make => "\u{e673}",
        FileIcon::Image => "\u{e60d}",
        FileIcon::Svg => "\u{e698}",
        FileIcon::Archive => "\u{e6aa}",
        FileIcon::Lock => "\u{e672}",
        FileIcon::License => "\u{e60a}",
    }
}

/// The codicon VS Code shows for a symbol kind; a space for an unknown
/// one. `symbol_null` is not in `glyphnames.json` 3.5.1, so null takes
/// `symbol_boolean`, the same codepoint.
const fn symbol_glyph(kind: u32) -> &'static str {
    match kind {
        1 => "\u{eb60}",
        2 | 3 | 19 => "\u{ea8b}",
        4 => "\u{eb29}",
        5 => "\u{eb5b}",
        6 | 9 | 12 => "\u{ea8c}",
        7 => "\u{eb65}",
        8 => "\u{eb5f}",
        10 => "\u{ea95}",
        11 => "\u{eb61}",
        13 => "\u{ea88}",
        14 => "\u{eb5d}",
        15 => "\u{eb8d}",
        16 => "\u{ea90}",
        17 | 21 => "\u{ea8f}",
        18 => "\u{ea8a}",
        20 => "\u{ea93}",
        22 => "\u{eb5e}",
        23 => "\u{ea91}",
        24 => "\u{ea86}",
        25 => "\u{eb64}",
        26 => "\u{ea92}",
        _ => " ",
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
            Icon::Project,
            Icon::Remote,
            Icon::Branch,
        ];
        icons.extend((1..=25).map(Icon::for_kind));
        icons.extend((1..=26).map(Icon::Symbol));
        icons.extend([
            Icon::Fold { open: true },
            Icon::Fold { open: false },
            Icon::Folded,
        ]);
        icons.extend(GIT_MARKS.map(Icon::Git));
        icons.extend([Icon::Windows, Icon::Crumb, Icon::Key]);
        icons.extend(FILE_ICONS.map(Icon::File));
        icons.extend(ChangeGroup::ALL.map(Icon::Group));
        icons.extend(TreeIcon::ALL.map(Icon::Tree));
        icons
    }

    const FILE_ICONS: [FileIcon; 32] = [
        FileIcon::Folder,
        FileIcon::File,
        FileIcon::Rust,
        FileIcon::Cargo,
        FileIcon::Config,
        FileIcon::Yaml,
        FileIcon::Json,
        FileIcon::Markdown,
        FileIcon::Readme,
        FileIcon::Shell,
        FileIcon::Python,
        FileIcon::JavaScript,
        FileIcon::TypeScript,
        FileIcon::React,
        FileIcon::Vue,
        FileIcon::Html,
        FileIcon::Css,
        FileIcon::Sass,
        FileIcon::C,
        FileIcon::Cpp,
        FileIcon::Go,
        FileIcon::Lua,
        FileIcon::Php,
        FileIcon::Sql,
        FileIcon::Git,
        FileIcon::Docker,
        FileIcon::Make,
        FileIcon::Image,
        FileIcon::Svg,
        FileIcon::Archive,
        FileIcon::Lock,
        FileIcon::License,
    ];

    #[test]
    fn file_icons_are_a_folder_and_types_with_a_directory_mark() {
        for icon in FILE_ICONS {
            let text = if icon == FileIcon::Folder { "▸" } else { "" };
            assert_eq!(Icon::File(icon).show(false), text, "{icon:?}");
        }
        assert_eq!(Icon::File(FileIcon::Folder).querion(), '\u{ea83}');
        assert_eq!(Icon::File(FileIcon::Rust).querion(), '\u{e68b}');
        assert_eq!(Icon::File(FileIcon::Cargo).querion(), '\u{e7a8}');
    }

    const GIT_MARKS: [GitMark; 6] = [
        GitMark::Changed,
        GitMark::Renamed,
        GitMark::Added,
        GitMark::Untracked,
        GitMark::Deleted,
        GitMark::Conflict,
    ];

    #[test]
    fn git_states_take_their_codicon_or_letter() {
        let shown: Vec<(u32, &str)> = GIT_MARKS
            .iter()
            .map(|&mark| {
                (
                    u32::from(Icon::Git(mark).querion()),
                    Icon::Git(mark).show(false),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (0xeade, "M"),
                (0xeae0, "R"),
                (0xeadc, "A"),
                (0xeadc, "?"),
                (0xeadf, "D"),
                (0xea6c, "U")
            ]
        );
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
        for kind in [0, 27, 99] {
            assert_eq!(Icon::Symbol(kind).querion(), ' ');
            assert_eq!(Icon::Symbol(kind).show(false), "??");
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
        assert_eq!(Icon::Project.show(false), "");
        assert_eq!(Icon::Branch.show(false), "");
        assert_eq!(Icon::Remote.show(false), "");
        assert_eq!(Icon::Remote.querion(), '\u{eb3a}');
        assert_eq!(Icon::Branch.querion(), '\u{ec6f}');
        assert_eq!(Icon::Windows.show(false), "");
        assert_eq!(Icon::Windows.querion(), '\u{eb23}');
        for group in ChangeGroup::ALL {
            assert_eq!(Icon::Group(group).show(false), "");
        }
        assert_eq!(
            ChangeGroup::ALL.map(|group| u32::from(Icon::Group(group).querion())),
            [0xea6c, 0xeab2, 0xea73, 0xeb32]
        );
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
