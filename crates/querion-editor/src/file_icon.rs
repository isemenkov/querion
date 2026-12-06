//! The icon of a file's type, from its name: exact names first, then the
//! extension.

/// What a file or directory row shows before its name with icons on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileIcon {
    Folder,
    File,
    Config,
    Json,
    Sql,
}

/// The color group of a file icon, one theme key each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileColor {
    File,
    Config,
    Json,
}

impl FileColor {
    /// Every group, in the order of their theme keys.
    pub const ALL: [Self; 3] = [Self::File, Self::Config, Self::Json];

    /// The group's place in `ALL`.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

const NAMES: [(&str, FileIcon); 2] = [
    (".env", FileIcon::Config),
    (".editorconfig", FileIcon::Config),
];

/// The longest extension of the table.
const LONGEST: usize = 5;

impl FileIcon {
    /// The icon of `name`, a file or directory name or a path whose last
    /// part is one: a directory's is the folder; a file's comes from its
    /// exact name, then its last extension in any case, else the plain
    /// file icon.
    #[must_use]
    pub fn for_name(name: &str, is_dir: bool) -> Self {
        if is_dir {
            return Self::Folder;
        }
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if let Some(&(_, icon)) = NAMES.iter().find(|(exact, _)| *exact == name) {
            return icon;
        }
        name.rsplit_once('.')
            .and_then(|(_, extension)| by_extension(extension))
            .unwrap_or(Self::File)
    }

    /// The theme color group of the icon; none for the folder, drawn in
    /// the text color.
    #[must_use]
    pub const fn color(self) -> Option<FileColor> {
        Some(match self {
            Self::Folder => return None,
            Self::File => FileColor::File,
            Self::Config | Self::Sql => FileColor::Config,
            Self::Json => FileColor::Json,
        })
    }

    /// The mark with icons off: `▸` for a directory, nothing for a file.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Folder => "▸",
            _ => "",
        }
    }
}

fn by_extension(extension: &str) -> Option<FileIcon> {
    if extension.len() > LONGEST {
        return None;
    }
    let mut lower = [0; LONGEST];
    let lower = &mut lower[..extension.len()];
    lower.copy_from_slice(extension.as_bytes());
    lower.make_ascii_lowercase();
    let icon = match &*lower {
        b"toml" | b"ini" | b"conf" | b"cfg" | b"env" | b"yaml" | b"yml" => FileIcon::Config,
        b"json" | b"jsonc" | b"json5" => FileIcon::Json,
        b"sql" | b"psql" | b"mysql" | b"pgsql" | b"ddl" | b"dml" => FileIcon::Sql,
        _ => return None,
    };
    Some(icon)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon(name: &str) -> FileIcon {
        FileIcon::for_name(name, false)
    }

    #[test]
    fn extensions_go_by_the_last_one_in_any_case() {
        assert_eq!(icon("other.toml"), FileIcon::Config);
        assert_eq!(icon("ci.YAML"), FileIcon::Config);
        assert_eq!(icon("a.tar.json"), FileIcon::Json);
        assert_eq!(icon("schema.sql"), FileIcon::Sql);
        assert_eq!(icon("dump.PGSQL"), FileIcon::Sql);
        assert_eq!(FileIcon::Sql.color(), Some(FileColor::Config));
    }

    #[test]
    fn dotfiles_and_names_without_an_extension() {
        assert_eq!(icon(".env"), FileIcon::Config);
        assert_eq!(icon(".bashrc"), FileIcon::File);
        assert_eq!(icon("notes"), FileIcon::File);
        assert_eq!(icon("name."), FileIcon::File);
        assert_eq!(icon(""), FileIcon::File);
    }

    #[test]
    fn unknown_and_long_extensions_are_plain_files() {
        assert_eq!(icon("notes.txt"), FileIcon::File);
        assert_eq!(icon("rows.csv"), FileIcon::File);
        assert_eq!(icon("main.rs"), FileIcon::File);
        assert_eq!(icon("x.averyverylongextension"), FileIcon::File);
        assert_eq!(icon("x.ÄÖ"), FileIcon::File);
    }

    #[test]
    fn a_path_takes_its_last_part() {
        assert_eq!(icon("crates/querion/Cargo.toml"), FileIcon::Config);
        assert_eq!(icon("src\\q.sql"), FileIcon::Sql);
        assert_eq!(icon("Cargo.toml/notes"), FileIcon::File);
    }

    #[test]
    fn a_directory_is_a_folder_whatever_its_name() {
        assert_eq!(FileIcon::for_name("src", true), FileIcon::Folder);
        assert_eq!(FileIcon::for_name("q.sql", true), FileIcon::Folder);
        assert_eq!(FileIcon::Folder.color(), None);
        assert_eq!(FileIcon::Folder.text(), "▸");
        assert_eq!(FileIcon::Sql.text(), "");
    }

    #[test]
    fn color_groups_index_their_place() {
        for (n, color) in FileColor::ALL.iter().enumerate() {
            assert_eq!(color.index(), n);
        }
    }
}
