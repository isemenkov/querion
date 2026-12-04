//! The icon of a file's type, from its name: exact names first, then the
//! extension.

/// What a file or directory row shows before its name with icons on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileIcon {
    Folder,
    File,
    Rust,
    /// `Cargo.toml` and `Cargo.lock`.
    Cargo,
    Config,
    Yaml,
    Json,
    Markdown,
    Readme,
    Shell,
    Python,
    JavaScript,
    TypeScript,
    /// `.jsx` and `.tsx`.
    React,
    Vue,
    Html,
    Css,
    Sass,
    C,
    Cpp,
    Go,
    Lua,
    Php,
    Sql,
    Git,
    Docker,
    Make,
    Image,
    Svg,
    Archive,
    Lock,
    License,
}

/// The color group of a file icon, one theme key each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileColor {
    File,
    Rust,
    Config,
    Json,
    Markdown,
    Shell,
    Python,
    JavaScript,
    TypeScript,
    Vue,
    Html,
    Css,
    C,
    Go,
    Lua,
    Php,
    Git,
    Docker,
    Make,
    Image,
    Archive,
    Lock,
    License,
}

impl FileColor {
    /// Every group, in the order of their theme keys.
    pub const ALL: [Self; 23] = [
        Self::File,
        Self::Rust,
        Self::Config,
        Self::Json,
        Self::Markdown,
        Self::Shell,
        Self::Python,
        Self::JavaScript,
        Self::TypeScript,
        Self::Vue,
        Self::Html,
        Self::Css,
        Self::C,
        Self::Go,
        Self::Lua,
        Self::Php,
        Self::Git,
        Self::Docker,
        Self::Make,
        Self::Image,
        Self::Archive,
        Self::Lock,
        Self::License,
    ];

    /// The group's place in `ALL`.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

const NAMES: [(&str, FileIcon); 20] = [
    ("Cargo.toml", FileIcon::Cargo),
    ("Cargo.lock", FileIcon::Cargo),
    ("go.mod", FileIcon::Go),
    ("go.sum", FileIcon::Go),
    (".git", FileIcon::Git),
    (".gitignore", FileIcon::Git),
    (".gitattributes", FileIcon::Git),
    (".gitmodules", FileIcon::Git),
    ("Dockerfile", FileIcon::Docker),
    ("Containerfile", FileIcon::Docker),
    (".dockerignore", FileIcon::Docker),
    ("compose.yaml", FileIcon::Docker),
    ("compose.yml", FileIcon::Docker),
    ("docker-compose.yaml", FileIcon::Docker),
    ("docker-compose.yml", FileIcon::Docker),
    ("Makefile", FileIcon::Make),
    ("makefile", FileIcon::Make),
    ("GNUmakefile", FileIcon::Make),
    (".env", FileIcon::Config),
    (".editorconfig", FileIcon::Config),
];

const PREFIXES: [(&str, FileIcon); 4] = [
    ("LICENSE", FileIcon::License),
    ("LICENCE", FileIcon::License),
    ("COPYING", FileIcon::License),
    ("README", FileIcon::Readme),
];

/// The longest extension of the table.
const LONGEST: usize = 10;

impl FileIcon {
    /// The icon of `name`, a file or directory name or a path whose last
    /// part is one: a directory's is the folder; a file's comes from its
    /// exact name, then a `LICENSE`, `COPYING` or `README` prefix, then
    /// its last extension in any case, else the plain file icon.
    #[must_use]
    pub fn for_name(name: &str, is_dir: bool) -> Self {
        if is_dir {
            return Self::Folder;
        }
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if let Some(&(_, icon)) = NAMES.iter().find(|(exact, _)| *exact == name) {
            return icon;
        }
        if let Some(&(_, icon)) = PREFIXES.iter().find(|(prefix, _)| name.starts_with(prefix)) {
            return icon;
        }
        name.rsplit_once('.')
            .and_then(|(_, extension)| by_extension(extension))
            .unwrap_or(Self::File)
    }

    /// The theme color group of the icon; none for the folder, drawn in
    /// the directory color.
    #[must_use]
    pub const fn color(self) -> Option<FileColor> {
        Some(match self {
            Self::Folder => return None,
            Self::File => FileColor::File,
            Self::Rust | Self::Cargo => FileColor::Rust,
            Self::Config | Self::Yaml | Self::Sql => FileColor::Config,
            Self::Json => FileColor::Json,
            Self::Markdown | Self::Readme => FileColor::Markdown,
            Self::Shell => FileColor::Shell,
            Self::Python => FileColor::Python,
            Self::JavaScript => FileColor::JavaScript,
            Self::TypeScript | Self::React => FileColor::TypeScript,
            Self::Vue => FileColor::Vue,
            Self::Html => FileColor::Html,
            Self::Css | Self::Sass => FileColor::Css,
            Self::C | Self::Cpp => FileColor::C,
            Self::Go => FileColor::Go,
            Self::Lua => FileColor::Lua,
            Self::Php => FileColor::Php,
            Self::Git => FileColor::Git,
            Self::Docker => FileColor::Docker,
            Self::Make => FileColor::Make,
            Self::Image | Self::Svg => FileColor::Image,
            Self::Archive => FileColor::Archive,
            Self::Lock => FileColor::Lock,
            Self::License => FileColor::License,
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
        b"rs" => FileIcon::Rust,
        b"toml" | b"ini" | b"conf" | b"cfg" | b"env" => FileIcon::Config,
        b"yaml" | b"yml" => FileIcon::Yaml,
        b"json" | b"jsonc" | b"json5" => FileIcon::Json,
        b"md" | b"markdown" => FileIcon::Markdown,
        b"sh" | b"bash" | b"zsh" | b"fish" => FileIcon::Shell,
        b"py" => FileIcon::Python,
        b"js" | b"mjs" | b"cjs" => FileIcon::JavaScript,
        b"ts" | b"mts" | b"cts" => FileIcon::TypeScript,
        b"jsx" | b"tsx" => FileIcon::React,
        b"vue" => FileIcon::Vue,
        b"html" | b"htm" => FileIcon::Html,
        b"css" => FileIcon::Css,
        b"scss" | b"sass" => FileIcon::Sass,
        b"c" | b"h" => FileIcon::C,
        b"cpp" | b"hpp" | b"cc" | b"cxx" | b"hh" => FileIcon::Cpp,
        b"go" => FileIcon::Go,
        b"lua" => FileIcon::Lua,
        b"php" => FileIcon::Php,
        b"sql" | b"psql" | b"mysql" | b"pgsql" | b"ddl" | b"dml" => FileIcon::Sql,
        b"dockerfile" => FileIcon::Docker,
        b"mk" => FileIcon::Make,
        b"png" | b"jpg" | b"jpeg" | b"gif" | b"webp" | b"ico" | b"bmp" => FileIcon::Image,
        b"svg" => FileIcon::Svg,
        b"zip" | b"tar" | b"gz" | b"xz" | b"zst" | b"7z" | b"bz2" | b"tgz" => FileIcon::Archive,
        b"lock" => FileIcon::Lock,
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
    fn exact_names_win_over_extensions() {
        assert_eq!(icon("Cargo.toml"), FileIcon::Cargo);
        assert_eq!(icon("Cargo.lock"), FileIcon::Cargo);
        assert_eq!(icon("yarn.lock"), FileIcon::Lock);
        assert_eq!(icon("other.toml"), FileIcon::Config);
        assert_eq!(icon("compose.yaml"), FileIcon::Docker);
        assert_eq!(icon("ci.yaml"), FileIcon::Yaml);
        assert_eq!(icon("Dockerfile"), FileIcon::Docker);
        assert_eq!(icon("Makefile"), FileIcon::Make);
        assert_eq!(icon("go.mod"), FileIcon::Go);
    }

    #[test]
    fn licenses_and_readmes_go_by_prefix() {
        assert_eq!(icon("LICENSE"), FileIcon::License);
        assert_eq!(icon("LICENSE-MIT"), FileIcon::License);
        assert_eq!(icon("COPYING.txt"), FileIcon::License);
        assert_eq!(icon("README.md"), FileIcon::Readme);
        assert_eq!(icon("readme.md"), FileIcon::Markdown);
    }

    #[test]
    fn extensions_go_by_the_last_one_in_any_case() {
        assert_eq!(icon("IMG.PNG"), FileIcon::Image);
        assert_eq!(icon("main.Rs"), FileIcon::Rust);
        assert_eq!(icon("a.tar.gz"), FileIcon::Archive);
        assert_eq!(icon("app.Dockerfile"), FileIcon::Docker);
        assert_eq!(icon("logo.svg"), FileIcon::Svg);
        assert_eq!(icon("view.tsx"), FileIcon::React);
        assert_eq!(icon("schema.sql"), FileIcon::Sql);
        assert_eq!(icon("dump.PGSQL"), FileIcon::Sql);
        assert_eq!(FileIcon::Sql.color(), Some(FileColor::Config));
    }

    #[test]
    fn dotfiles_and_names_without_an_extension() {
        assert_eq!(icon(".env"), FileIcon::Config);
        assert_eq!(icon(".gitignore"), FileIcon::Git);
        assert_eq!(icon(".bashrc"), FileIcon::File);
        assert_eq!(icon(".zsh"), FileIcon::Shell);
        assert_eq!(icon("notes"), FileIcon::File);
        assert_eq!(icon("name."), FileIcon::File);
        assert_eq!(icon(""), FileIcon::File);
    }

    #[test]
    fn unknown_and_long_extensions_are_plain_files() {
        assert_eq!(icon("notes.txt"), FileIcon::File);
        assert_eq!(icon("x.averyverylongextension"), FileIcon::File);
        assert_eq!(icon("x.ÄÖ"), FileIcon::File);
    }

    #[test]
    fn a_path_takes_its_last_part() {
        assert_eq!(icon("crates/querion/Cargo.toml"), FileIcon::Cargo);
        assert_eq!(icon("src\\lib.rs"), FileIcon::Rust);
        assert_eq!(icon("Cargo.toml/notes"), FileIcon::File);
    }

    #[test]
    fn a_directory_is_a_folder_whatever_its_name() {
        assert_eq!(FileIcon::for_name("src", true), FileIcon::Folder);
        assert_eq!(FileIcon::for_name("main.rs", true), FileIcon::Folder);
        assert_eq!(FileIcon::for_name(".git", true), FileIcon::Folder);
        assert_eq!(FileIcon::Folder.color(), None);
        assert_eq!(FileIcon::Folder.text(), "▸");
        assert_eq!(FileIcon::Rust.text(), "");
    }

    #[test]
    fn color_groups_index_their_place() {
        for (n, color) in FileColor::ALL.iter().enumerate() {
            assert_eq!(color.index(), n);
        }
        assert_eq!(FileIcon::Cargo.color(), Some(FileColor::Rust));
        assert_eq!(FileIcon::React.color(), Some(FileColor::TypeScript));
        assert_eq!(FileIcon::Svg.color(), Some(FileColor::Image));
    }
}
