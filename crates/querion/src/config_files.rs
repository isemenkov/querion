use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use querion_config::{
    Config, ConfigError, DEFAULT_THEME, Databases, Experiment, KeymapFile, Languages, Synced,
    SyntaxStyle, Theme, ThemeFile, UserConfig, keymap,
};
use querion_core::Rope;
use querion_editor::{Encoding, Keymap, Registry};
use querion_syntax::{GRAMMARS, Grammar};

use crate::file;

pub(crate) const CONFIG_FILE: &str = "config.toml";
pub(crate) const KEYMAP_FILE: &str = "keymap.toml";
pub(crate) const LANGUAGES_FILE: &str = "languages.toml";
pub(crate) const DATABASES_FILE: &str = "databases.toml";
pub(crate) const THEMES_DIR: &str = "themes";

/// `config.toml` with the theme it names under its `[colors]`, and the
/// theme's syntax colors; with the file's settings and the theme apart.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Settings {
    pub(crate) config: Config,
    pub(crate) syntax: BTreeMap<String, SyntaxStyle>,
    user: UserConfig,
    theme: Theme,
}

impl Settings {
    pub(crate) fn defaults() -> Self {
        Self::over(&UserConfig::default(), Theme::default())
    }

    fn over(user: &UserConfig, theme: Theme) -> Self {
        let below = Config {
            colors: theme.colors,
            ..Config::defaults()
        };
        Self {
            config: user.apply(&below),
            syntax: theme.syntax.clone(),
            user: user.clone(),
            theme,
        }
    }

    /// The same `config.toml` over the theme `name` instead of the one it
    /// names.
    pub(crate) fn with_theme(&self, name: &str, theme: Theme) -> Self {
        let user = UserConfig {
            theme: Some(name.to_owned()),
            ..self.user.clone()
        };
        Self {
            user: self.user.clone(),
            ..Self::over(&user, theme)
        }
    }
}

/// What `config.toml` held when it was loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigText {
    Absent,
    Parsed(String),
    /// Bad, unreadable or without a config dir: never written.
    Rejected,
}

#[derive(Debug)]
pub(crate) struct Loaded {
    pub(crate) settings: Settings,
    pub(crate) config_text: ConfigText,
    pub(crate) keymap: Keymap,
    pub(crate) languages: Languages,
    pub(crate) databases: Databases,
    /// The built-in themes and those of the `themes` dir, sorted.
    pub(crate) theme_names: Vec<String>,
    /// One line each, for the log.
    pub(crate) problems: Vec<String>,
}

/// The files read and parsed, all but the keymap applied over what is
/// in use; `resolve` finishes it where the commands are.
#[derive(Debug)]
pub(crate) struct Read {
    settings: Settings,
    config_text: ConfigText,
    config_problems: Vec<String>,
    keymap_path: PathBuf,
    keymap: Result<KeymapFile, Vec<String>>,
    languages: Languages,
    languages_problems: Vec<String>,
    databases: Databases,
    databases_problems: Vec<String>,
    theme_names: Vec<String>,
}

/// The files from `dir` over the built-in defaults; without a dir only
/// the defaults.
pub(crate) fn load(dir: Option<&Path>, registry: &Registry) -> Loaded {
    let read = read_all(
        dir,
        &Settings::defaults(),
        &Languages::builtin(),
        &Databases::default(),
    );
    resolve(read, registry, &builtin_keymap(registry))
}

/// Every file of `dir`, each bad one keeping its value of `previous`,
/// `languages` and `databases`; the defaults without a dir.
pub(crate) fn read_all(
    dir: Option<&Path>,
    previous: &Settings,
    languages: &Languages,
    databases: &Databases,
) -> Read {
    let Some(dir) = dir else {
        return Read {
            settings: Settings::defaults(),
            config_text: ConfigText::Rejected,
            config_problems: Vec::new(),
            keymap_path: PathBuf::new(),
            keymap: Ok(KeymapFile::default()),
            languages: Languages::builtin(),
            languages_problems: Vec::new(),
            databases: Databases::default(),
            databases_problems: Vec::new(),
            theme_names: theme_names(None),
        };
    };
    let mut config_problems = Vec::new();
    let (settings, config_text) = load_config(dir, previous, &mut config_problems);
    let mut languages_problems = Vec::new();
    let languages = load_languages(dir, languages, &mut languages_problems);
    let mut databases_problems = Vec::new();
    let databases = load_databases(dir, databases, &mut databases_problems);
    Read {
        settings,
        config_text,
        config_problems,
        keymap_path: dir.join(KEYMAP_FILE),
        keymap: read_keymap(dir),
        languages,
        languages_problems,
        databases,
        databases_problems,
        theme_names: theme_names(Some(dir)),
    }
}

/// The keymap of `read` resolved against `registry`, or `previous` if
/// it is bad.
pub(crate) fn resolve(read: Read, registry: &Registry, previous: &Keymap) -> Loaded {
    let mut problems = read.config_problems;
    let keymap = resolve_keymap(
        &read.keymap_path,
        read.keymap,
        registry,
        previous,
        &mut problems,
    );
    problems.extend(read.languages_problems);
    problems.extend(read.databases_problems);
    Loaded {
        settings: read.settings,
        config_text: read.config_text,
        keymap,
        languages: read.languages,
        databases: read.databases,
        theme_names: read.theme_names,
        problems,
    }
}

/// A file a reload may change the result of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigPart {
    Config,
    Theme,
    Keymap,
    Languages,
    Databases,
}

/// Which of the files a reload changed the result of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Changes([bool; 5]);

impl Changes {
    pub(crate) fn between(
        loaded: &Loaded,
        settings: &Settings,
        keymap: &Keymap,
        languages: &Languages,
        databases: &Databases,
    ) -> Self {
        Self([
            loaded.settings.user != settings.user,
            loaded.settings.theme != settings.theme
                || loaded.settings.config.theme != settings.config.theme,
            loaded.keymap != *keymap,
            loaded.languages != *languages,
            loaded.databases != *databases,
        ])
    }

    pub(crate) const fn has(self, file: ConfigPart) -> bool {
        self.0[file as usize]
    }

    #[cfg(test)]
    fn of(files: &[ConfigPart]) -> Self {
        let mut changes = Self::default();
        for &file in files {
            changes.0[file as usize] = true;
        }
        changes
    }

    /// The files named in the message, the theme by its name.
    fn names(self, theme: &str) -> Vec<String> {
        [
            (ConfigPart::Config, CONFIG_FILE.to_owned()),
            (ConfigPart::Theme, format!("theme {theme}")),
            (ConfigPart::Keymap, KEYMAP_FILE.to_owned()),
            (ConfigPart::Languages, LANGUAGES_FILE.to_owned()),
            (ConfigPart::Databases, DATABASES_FILE.to_owned()),
        ]
        .into_iter()
        .filter_map(|(file, name)| self.has(file).then_some(name))
        .collect()
    }
}

/// The minibuffer line after a reload: its first problem, else what
/// changed, else for a reload asked for that nothing did.
pub(crate) fn reload_message(
    problems: &[String],
    changes: Changes,
    theme: &str,
    asked: bool,
) -> Option<String> {
    if let Some(message) = startup_message(problems) {
        return Some(message);
    }
    let names = changes.names(theme);
    if names.is_empty() {
        return asked.then(|| "config unchanged".to_owned());
    }
    Some(format!("reloaded {}", names.join(", ")))
}

pub(crate) fn builtin_keymap(registry: &Registry) -> Keymap {
    Keymap::resolve(&keymap::defaults(), &KeymapFile::default(), registry).unwrap_or_default()
}

/// `config.toml` over the defaults and its theme, or `previous` if the
/// file is bad; with the text it parsed from. A bad theme file keeps the
/// theme of `previous`.
pub(crate) fn load_config(
    dir: &Path,
    previous: &Settings,
    problems: &mut Vec<String>,
) -> (Settings, ConfigText) {
    let path = dir.join(CONFIG_FILE);
    let parsed = match read(&path) {
        Ok(None) => Ok((UserConfig::default(), ConfigText::Absent)),
        Ok(Some(source)) => UserConfig::parse(&source, &path)
            .map(|(user, warnings)| {
                problems.extend(lines(warnings));
                (user, ConfigText::Parsed(source))
            })
            .map_err(|e| vec![e.to_string()]),
        Err(problem) => Err(vec![problem]),
    };
    match parsed {
        Ok((user, text)) => {
            let name = user.theme.as_deref().unwrap_or(DEFAULT_THEME);
            let theme = load_theme(dir, name, &previous.theme, problems);
            (Settings::over(&user, theme), text)
        }
        Err(errors) => {
            reject(&path, "settings", errors, problems);
            (previous.clone(), ConfigText::Rejected)
        }
    }
}

/// Writes `config.toml` in `dir` with every experiment of `known` it
/// lacks and without the gone ones set to `false`, creating `dir` when
/// needed; the line for the log when it wrote. A rejected file is left
/// alone.
///
/// # Errors
///
/// The line for the log when `dir` or the file cannot be written.
pub(crate) fn sync_experiments(
    dir: &Path,
    text: &ConfigText,
    known: &[Experiment],
) -> Result<Option<String>, String> {
    let source = match text {
        ConfigText::Absent => None,
        ConfigText::Parsed(source) => Some(source.as_str()),
        ConfigText::Rejected => return Ok(None),
    };
    let Some(synced) = querion_config::sync(source, known) else {
        return Ok(None);
    };
    let path = dir.join(CONFIG_FILE);
    fs::create_dir_all(dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    file::save_over(&path, &Rope::from_str(&synced.text), Encoding::Utf8)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(Some(format!(
        "{}: {}",
        path.display(),
        synced_line(source.is_none(), &synced)
    )))
}

fn synced_line(created: bool, synced: &Synced) -> String {
    fn features(names: &[impl AsRef<str>]) -> String {
        let list: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
        let noun = if list.len() == 1 {
            "feature"
        } else {
            "features"
        };
        format!("experimental {noun} {}", list.join(", "))
    }
    if created {
        return "created with the experimental features list".to_owned();
    }
    let mut parts = Vec::new();
    if !synced.added.is_empty() {
        parts.push(format!("added {}", features(&synced.added)));
    }
    if !synced.removed.is_empty() {
        parts.push(format!("removed {}", features(&synced.removed)));
    }
    if parts.is_empty() {
        return "added the [experimental] table".to_owned();
    }
    parts.join("; ")
}

/// What looking for a theme by name found.
enum Found {
    /// The theme and the warnings about its file.
    Theme(Box<Theme>, Vec<String>),
    NotAName,
    Missing,
    /// The file is bad: its problems, the last naming the file.
    Bad(Vec<String>),
}

/// `themes/<name>.toml` from `dir`, else the built-in theme of that name.
fn find_theme(dir: Option<&Path>, name: &str) -> Found {
    if Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name) {
        return Found::NotAName;
    }
    let builtin = || {
        ThemeFile::builtin(name).map_or(Found::Missing, |file| {
            Found::Theme(Box::new(file.resolve()), Vec::new())
        })
    };
    let Some(dir) = dir else {
        return builtin();
    };
    let path = dir.join(THEMES_DIR).join(format!("{name}.toml"));
    let parsed = match read(&path) {
        Ok(Some(source)) => ThemeFile::parse(&source, &path).map_err(|e| vec![e.to_string()]),
        Ok(None) => return builtin(),
        Err(problem) => Err(vec![problem]),
    };
    match parsed {
        Ok((file, warnings)) => Found::Theme(Box::new(file.resolve()), lines(warnings)),
        Err(errors) => {
            let mut problems = Vec::new();
            reject(&path, "theme", errors, &mut problems);
            Found::Bad(problems)
        }
    }
}

/// `themes/<name>.toml` from `dir`, else the built-in theme of that name;
/// the built-in default when there is neither, `previous` when the file
/// is bad.
pub(crate) fn load_theme(
    dir: &Path,
    name: &str,
    previous: &Theme,
    problems: &mut Vec<String>,
) -> Theme {
    match find_theme(Some(dir), name) {
        Found::Theme(theme, warnings) => {
            problems.extend(warnings);
            *theme
        }
        Found::NotAName => {
            problems.push(format!(
                "theme {name:?} is not a file name, using {DEFAULT_THEME}"
            ));
            Theme::default()
        }
        Found::Missing => {
            problems.push(format!("no theme named {name}, using {DEFAULT_THEME}"));
            Theme::default()
        }
        Found::Bad(found) => {
            problems.extend(found);
            previous.clone()
        }
    }
}

/// The theme `name` asked for by `:theme`, or the problems that keep the
/// one in use.
pub(crate) fn switch_theme(dir: Option<&Path>, name: &str) -> Result<Theme, Vec<String>> {
    match find_theme(dir, name) {
        Found::Theme(theme, _) => Ok(*theme),
        Found::NotAName | Found::Missing => Err(vec![format!("no theme named {name}")]),
        Found::Bad(problems) => Err(problems),
    }
}

/// The built-in theme names and the `.toml` stems of `dir`'s `themes`
/// dir, sorted, each once.
pub(crate) fn theme_names(dir: Option<&Path>) -> Vec<String> {
    let mut names: Vec<String> = ThemeFile::builtin_names().map(str::to_owned).collect();
    if let Some(entries) = dir.and_then(|dir| fs::read_dir(dir.join(THEMES_DIR)).ok()) {
        names.extend(entries.flatten().filter_map(|entry| {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "toml") {
                return None;
            }
            path.file_stem()?.to_str().map(str::to_owned)
        }));
    }
    names.sort_unstable();
    names.dedup();
    names
}

/// `languages.toml` over the built-in languages, or `previous` if the
/// file is bad.
pub(crate) fn load_languages(
    dir: &Path,
    previous: &Languages,
    problems: &mut Vec<String>,
) -> Languages {
    let path = dir.join(LANGUAGES_FILE);
    let names: Vec<&str> = GRAMMARS.into_iter().map(Grammar::name).collect();
    let user = match read(&path) {
        Ok(None) => Ok((Languages::default(), Vec::new())),
        Ok(Some(source)) => Languages::parse_with_warnings(&source, &path, &names).map_err(lines),
        Err(problem) => Err(vec![problem]),
    };
    match user {
        Ok((user, warnings)) => {
            problems.extend(lines(warnings));
            Languages::builtin().merged(&user)
        }
        Err(errors) => {
            reject(&path, "languages", errors, problems);
            previous.clone()
        }
    }
}

/// The connections of `databases.toml`, or `previous` if the file is
/// bad.
pub(crate) fn load_databases(
    dir: &Path,
    previous: &Databases,
    problems: &mut Vec<String>,
) -> Databases {
    let path = dir.join(DATABASES_FILE);
    let parsed = match read(&path) {
        Ok(None) => Ok((Databases::default(), Vec::new())),
        Ok(Some(source)) => Databases::parse_with_warnings(&source, &path).map_err(lines),
        Err(problem) => Err(vec![problem]),
    };
    match parsed {
        Ok((databases, warnings)) => {
            problems.extend(lines(warnings));
            databases
        }
        Err(errors) => {
            reject(&path, "connections", errors, problems);
            previous.clone()
        }
    }
}

const DATABASES_EXAMPLE: &str = r##"# Database connections, opened with :database_connect and :database_console,
# added and changed with :database_add and :database_edit.
# Passwords are not kept here: they come from ~/.pgpass or ~/.my.cnf, from
# the keyring with keyring = true, or are asked for.
#
# [connections.shop]
# engine = "postgres"
# host = "db.example.com"        # or the directory of a socket
# port = 5432
# user = "shop"
# database = "shop"              # the user's name when left out
# tls = "verify"                 # off, prefer, require or verify
# ca = "~/certs/ca.pem"          # instead of the system's
# client-cert = "~/certs/me.pem"
# client-key = "~/certs/me.key"
# read-only = true              # read-write when left out
# commit = "manual"              # or "auto": each statement commits
# keyring = false
# color = "#e06c75"              # its name and rows drawn in it; #rrggbbaa sets the tint
#
# [connections.orders]
# engine = "mysql"               # MySQL or MariaDB
# host = "db.example.com"        # or socket = "/run/mysqld/mysqld.sock"
# port = 3306
# user = "orders"
#
# [connections.local]
# engine = "sqlite"
# path = "~/data/local.db"
"##;

/// `databases.toml` of `dir`, made with a commented example when there
/// is none.
///
/// # Errors
///
/// The message when it cannot be made.
pub(crate) fn make_databases(dir: &Path) -> Result<PathBuf, String> {
    let path = dir.join(DATABASES_FILE);
    let made = fs::create_dir_all(dir).and_then(|()| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(DATABASES_EXAMPLE.as_bytes())
    });
    match made {
        Ok(()) => Ok(path),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(path),
        Err(err) => Err(format!("cannot make {}: {err}", path.display())),
    }
}

/// Makes the console file at `path`, empty, when missing: its directory
/// `0700`, the file `0600`, as statements may hold values.
pub(crate) fn make_console(path: &Path) -> Result<PathBuf, String> {
    let made = path
        .parent()
        .map_or(Ok(()), crate::paths::create_private_dir)
        .and_then(|()| {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .map(drop)
        });
    match made {
        Ok(()) => Ok(path.to_path_buf()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(path.to_path_buf()),
        Err(err) => Err(format!("cannot make {}: {err}", path.display())),
    }
}

fn read_keymap(dir: &Path) -> Result<KeymapFile, Vec<String>> {
    let path = dir.join(KEYMAP_FILE);
    match read(&path) {
        Ok(None) => Ok(KeymapFile::default()),
        Ok(Some(source)) => keymap::parse(&source, &path).map_err(lines),
        Err(problem) => Err(vec![problem]),
    }
}

fn resolve_keymap(
    path: &Path,
    user: Result<KeymapFile, Vec<String>>,
    registry: &Registry,
    previous: &Keymap,
    problems: &mut Vec<String>,
) -> Keymap {
    let resolved = user.and_then(|user| {
        Keymap::resolve_with_warnings(&keymap::defaults(), &user, registry).map_err(lines)
    });
    match resolved {
        Ok((keymap, warnings)) => {
            problems.extend(lines(warnings));
            keymap
        }
        Err(errors) => {
            reject(path, "keymap", errors, problems);
            previous.clone()
        }
    }
}

/// The first problem for the minibuffer, with how many more the log has.
pub(crate) fn startup_message(problems: &[String]) -> Option<String> {
    let first = problems.first()?;
    Some(match problems.len() {
        1 => first.clone(),
        n => format!("{first} ({} more in the log)", n - 1),
    })
}

fn lines(errors: Vec<ConfigError>) -> Vec<String> {
    errors.into_iter().map(|e| e.to_string()).collect()
}

fn reject(path: &Path, what: &str, errors: Vec<String>, problems: &mut Vec<String>) {
    problems.extend(errors);
    problems.push(format!(
        "{} not applied, keeping the previous {what}",
        path.display()
    ));
}

fn read(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(source) => Ok(Some(source)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use querion_config::{Color, Key, KeySequence, LogLevel};
    use querion_editor::{Editor, Lookup, Mode};

    use super::*;
    use crate::test_dir::TestDir;

    /// `keymap.toml` over the built-in keymap, or `previous` if the file is
    /// bad.
    fn load_keymap(
        dir: &Path,
        registry: &Registry,
        previous: &Keymap,
        problems: &mut Vec<String>,
    ) -> Keymap {
        resolve_keymap(
            &dir.join(KEYMAP_FILE),
            read_keymap(dir),
            registry,
            previous,
            problems,
        )
    }

    fn keys(text: &str) -> Vec<Key> {
        KeySequence::parse(text).map_or_default(|seq| seq.keys().to_vec())
    }

    fn write(dir: &TestDir, name: &str, source: &str) {
        assert!(fs::write(dir.path().join(name), source).is_ok());
    }

    fn load_from(dir: &TestDir) -> Loaded {
        load(Some(dir.path()), Editor::with_builtin_commands().registry())
    }

    #[test]
    fn missing_files_give_defaults_and_no_problem() {
        let dir = TestDir::new("config");
        let loaded = load_from(&dir);
        assert_eq!(loaded.settings, Settings::defaults());
        assert_eq!(loaded.settings.config, Config::defaults());
        assert_eq!(loaded.languages, Languages::builtin());
        assert_eq!(
            loaded.keymap,
            builtin_keymap(Editor::with_builtin_commands().registry())
        );
        assert!(!loaded.keymap.is_empty());
        assert_eq!(loaded.problems, Vec::<String>::new());
    }

    #[test]
    fn missing_dir_gives_defaults() {
        let dir = TestDir::new("config");
        let loaded = load(
            Some(&dir.path().join("absent")),
            Editor::with_builtin_commands().registry(),
        );
        assert_eq!(loaded.settings, Settings::defaults());
        assert_eq!(loaded.problems, Vec::<String>::new());
        let loaded = load(None, Editor::with_builtin_commands().registry());
        assert_eq!(loaded.settings, Settings::defaults());
        assert_eq!(loaded.languages, Languages::builtin());
        assert!(!loaded.keymap.is_empty());
    }

    #[test]
    fn good_files_are_applied() {
        let dir = TestDir::new("config");
        write(&dir, CONFIG_FILE, "log-level = \"debug\"\n");
        write(&dir, KEYMAP_FILE, "[normal]\nu = \"redo\"\n");
        let loaded = load_from(&dir);
        assert_eq!(loaded.settings.config.log_level, LogLevel::Debug);
        assert_eq!(
            loaded.keymap.lookup(Mode::Normal, &keys("u")),
            Lookup::Command("redo")
        );
        assert_eq!(loaded.problems, Vec::<String>::new());
    }

    #[test]
    fn gone_experiments_are_warnings_and_the_files_apply() {
        let dir = TestDir::new("config");
        write(
            &dir,
            CONFIG_FILE,
            "log-level = \"debug\"\n\n[experimental]\ngone = true\n",
        );
        write(
            &dir,
            KEYMAP_FILE,
            "[normal]\nu = \"redo\"\nx = \"exp_gone\"\n[select]\ny = \"exp_gone_run\"\n",
        );
        let loaded = load_from(&dir);
        let config = dir.path().join(CONFIG_FILE);
        let keymap = dir.path().join(KEYMAP_FILE);
        assert_eq!(
            loaded.problems,
            [
                format!(
                    "{}:4: no experimental feature named gone, ignored",
                    config.display()
                ),
                format!("{}:3: no command named exp_gone, ignored", keymap.display()),
                format!(
                    "{}:5: no command named exp_gone_run, ignored",
                    keymap.display()
                ),
            ]
        );
        assert_eq!(loaded.settings.config.log_level, LogLevel::Debug);
        assert_eq!(
            loaded.keymap.lookup(Mode::Normal, &keys("u")),
            Lookup::Command("redo")
        );
        assert_eq!(
            loaded.keymap.lookup(Mode::Normal, &keys("x")),
            builtin_keymap(Editor::with_builtin_commands().registry())
                .lookup(Mode::Normal, &keys("x"))
        );
    }

    #[test]
    fn bad_keymap_keeps_defaults_and_names_each_problem() {
        let dir = TestDir::new("config");
        write(
            &dir,
            KEYMAP_FILE,
            "[normal]\nu = \"redo\"\nw = \"move_wrod\"\n\"S-a\" = \"undo\"\n",
        );
        let loaded = load_from(&dir);
        let path = dir.path().join(KEYMAP_FILE);
        let path = path.display();
        assert_eq!(
            loaded.problems,
            [
                format!(
                    "{path}:4: \"S-a\": S-a: S- goes only with named keys, write the character it types (A)"
                ),
                format!("{path} not applied, keeping the previous keymap"),
            ]
        );
        assert_eq!(
            loaded.keymap.lookup(Mode::Normal, &keys("u")),
            Lookup::Command("undo")
        );
    }

    #[test]
    fn unknown_command_keeps_defaults() {
        let dir = TestDir::new("config");
        write(
            &dir,
            KEYMAP_FILE,
            "[normal]\nu = \"redo\"\nw = \"move_wrod\"\n",
        );
        let loaded = load_from(&dir);
        let path = dir.path().join(KEYMAP_FILE);
        let path = path.display();
        assert_eq!(
            loaded.problems,
            [
                format!("{path}:3: no command named move_wrod"),
                format!("{path} not applied, keeping the previous keymap"),
            ]
        );
        assert_eq!(
            loaded.keymap.lookup(Mode::Normal, &keys("u")),
            Lookup::Command("undo")
        );
    }

    #[test]
    fn bad_config_keeps_the_previous_one() {
        let dir = TestDir::new("config");
        write(&dir, CONFIG_FILE, "log-level = \"loud\"\n");
        let mut previous = Settings::defaults();
        previous.config.log_level = LogLevel::Trace;
        previous.syntax = BTreeMap::new();
        let mut problems = Vec::new();
        let (settings, text) = load_config(dir.path(), &previous, &mut problems);
        assert_eq!(settings, previous);
        assert_eq!(text, ConfigText::Rejected);
        let path = dir.path().join(CONFIG_FILE);
        let path = path.display();
        assert_eq!(
            problems,
            [
                format!(
                    "{path}:1: log-level: \"loud\" is not a log level, use off, error, warn, info, debug or trace"
                ),
                format!("{path} not applied, keeping the previous settings"),
            ]
        );
    }

    #[test]
    fn bad_keymap_keeps_the_previous_one() {
        let dir = TestDir::new("config");
        let registry = Editor::with_builtin_commands();
        let mut problems = Vec::new();
        write(&dir, KEYMAP_FILE, "[normal]\nu = \"redo\"\n");
        let good = load_keymap(
            dir.path(),
            registry.registry(),
            &Keymap::default(),
            &mut problems,
        );
        write(&dir, KEYMAP_FILE, "[normal]\nu = \n");
        let kept = load_keymap(dir.path(), registry.registry(), &good, &mut problems);
        assert_eq!(kept, good);
        assert_eq!(problems.len(), 2);
    }

    #[test]
    fn unreadable_file_is_a_problem() {
        let dir = TestDir::new("config");
        assert!(fs::create_dir(dir.path().join(CONFIG_FILE)).is_ok());
        let loaded = load_from(&dir);
        assert_eq!(loaded.settings, Settings::defaults());
        assert_eq!(loaded.problems.len(), 2);
        let path = dir.path().join(CONFIG_FILE);
        assert!(
            loaded.problems[0].starts_with(&format!("cannot read {}: ", path.display())),
            "{:?}",
            loaded.problems
        );
    }

    fn themes(dir: &TestDir) -> std::path::PathBuf {
        let themes = dir.path().join(THEMES_DIR);
        assert!(fs::create_dir_all(&themes).is_ok());
        themes
    }

    #[test]
    fn the_default_settings_are_dark_with_its_syntax_colors() {
        let settings = Settings::defaults();
        assert_eq!(settings.config, Config::defaults());
        assert_eq!(
            settings.syntax.get("keyword"),
            Some(&SyntaxStyle::from(Color::rgb(0xcf, 0x8e, 0x6d)))
        );
    }

    #[test]
    fn colors_apply_over_the_named_theme() {
        let dir = TestDir::new("config");
        write(
            &dir,
            CONFIG_FILE,
            "theme = \"mine\"\n[colors]\ncursor = \"#010203\"\n",
        );
        let themes = themes(&dir);
        assert!(
            fs::write(
                themes.join("mine.toml"),
                "[ui]\nbackground = \"#000000\"\ncursor = \"#ffffff\"\n[syntax]\nkeyword = \"#ff0000\"\n"
            )
            .is_ok()
        );
        let loaded = load_from(&dir);
        assert_eq!(loaded.problems, Vec::<String>::new());
        let colors = loaded.settings.config.colors;
        assert_eq!(colors.background, Color::rgb(0, 0, 0));
        assert_eq!(colors.cursor, Color::rgb(1, 2, 3));
        assert_eq!(colors.foreground, Config::defaults().colors.foreground);
        assert_eq!(
            loaded.settings.syntax,
            BTreeMap::from([(
                "keyword".to_owned(),
                SyntaxStyle::from(Color::rgb(0xff, 0, 0))
            )])
        );
    }

    #[test]
    fn a_user_theme_wins_over_the_builtin_of_its_name() {
        let dir = TestDir::new("config");
        let themes = themes(&dir);
        assert!(fs::write(themes.join("dark.toml"), "[syntax]\nstring = \"#00ff00\"\n").is_ok());
        let loaded = load_from(&dir);
        assert_eq!(
            loaded.settings.syntax,
            BTreeMap::from([(
                "string".to_owned(),
                SyntaxStyle::from(Color::rgb(0, 0xff, 0))
            )])
        );
    }

    #[test]
    fn unknown_or_bad_themes_fall_back_with_a_problem() {
        let dir = TestDir::new("config");
        write(&dir, CONFIG_FILE, "theme = \"nope\"\n");
        let loaded = load_from(&dir);
        assert_eq!(loaded.problems, ["no theme named nope, using dark"]);
        assert_eq!(loaded.settings.syntax, Settings::defaults().syntax);
        assert_eq!(loaded.settings.config.theme, "nope");

        write(&dir, CONFIG_FILE, "theme = \"catppuccin-mocha\"\n");
        let loaded = load_from(&dir);
        assert_eq!(
            loaded.problems,
            ["no theme named catppuccin-mocha, using dark"]
        );
        assert_eq!(loaded.settings.config.colors, Config::defaults().colors);
        assert_eq!(loaded.settings.syntax, Settings::defaults().syntax);
        write(&dir, CONFIG_FILE, "theme = \"nope\"\n");

        let themes = themes(&dir);
        assert!(fs::write(themes.join("nope.toml"), "[ui]\ncaret = \"#000000\"\n").is_ok());
        let loaded = load_from(&dir);
        let path = themes.join("nope.toml");
        assert_eq!(loaded.problems.len(), 2, "{:?}", loaded.problems);
        assert!(
            loaded.problems[0]
                .starts_with(&format!("{}:2: ui: unknown field `caret`", path.display()))
        );
        assert_eq!(
            loaded.problems[1],
            format!("{} not applied, keeping the previous theme", path.display())
        );
        assert_eq!(loaded.settings.syntax, Settings::defaults().syntax);

        let mut problems = Vec::new();
        let theme = load_theme(dir.path(), "../x", &Theme::default(), &mut problems);
        assert_eq!(theme, Theme::default());
        assert_eq!(problems, ["theme \"../x\" is not a file name, using dark"]);
    }

    #[test]
    fn languages_file_adds_and_bad_one_keeps_the_previous() {
        let dir = TestDir::new("config");
        write(
            &dir,
            LANGUAGES_FILE,
            "[[language]]\nname = \"jsonc\"\ngrammar = \"json\"\nfile-types = [\"jsonc\"]\n",
        );
        let loaded = load_from(&dir);
        assert_eq!(loaded.problems, Vec::<String>::new());
        let found = loaded
            .languages
            .language_for(Path::new("a.jsonc"))
            .map(|language| language.grammar.as_str());
        assert_eq!(found, Some("json"));

        write(
            &dir,
            LANGUAGES_FILE,
            "[[language]]\nname = \"py\"\ngrammar = \"cobol\"\n",
        );
        let mut problems = Vec::new();
        let kept = load_languages(dir.path(), &loaded.languages, &mut problems);
        assert_eq!(kept, loaded.languages);
        let path = dir.path().join(LANGUAGES_FILE);
        assert_eq!(
            problems,
            [
                format!(
                    "{}:3: py: no built-in grammar \"cobol\", use one of json, sql, toml",
                    path.display()
                ),
                format!(
                    "{} not applied, keeping the previous languages",
                    path.display()
                ),
            ]
        );

        write(
            &dir,
            LANGUAGES_FILE,
            "[[language]]\nname = \"notes\"\ngrammar = \"markdown_inline\"\n",
        );
        let mut problems = Vec::new();
        let kept = load_languages(dir.path(), &loaded.languages, &mut problems);
        assert_eq!(kept, loaded.languages);
        assert!(
            problems[0].contains("notes: no built-in grammar \"markdown_inline\""),
            "{problems:?}"
        );
    }

    #[test]
    fn startup_message_is_the_first_problem() {
        assert_eq!(startup_message(&[]), None);
        let one = ["a:1: bad".to_owned()];
        assert_eq!(startup_message(&one).as_deref(), Some("a:1: bad"));
        let three = ["a:1: bad".to_owned(), "b".to_owned(), "c".to_owned()];
        assert_eq!(
            startup_message(&three).as_deref(),
            Some("a:1: bad (2 more in the log)")
        );
    }

    const AB: &[Experiment] = &[
        Experiment {
            name: "a",
            about: "about a",
        },
        Experiment {
            name: "b",
            about: "about b",
        },
    ];

    fn sync_in(dir: &Path) -> Result<Option<String>, String> {
        let (_, text) = load_config(dir, &Settings::defaults(), &mut Vec::new());
        sync_experiments(dir, &text, AB)
    }

    fn read_config(dir: &Path) -> String {
        fs::read_to_string(dir.join(CONFIG_FILE)).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn a_start_without_config_creates_it_and_the_next_one_keeps_it() {
        let dir = TestDir::new("config");
        let config = dir.path().join("querion");
        let path = config.join(CONFIG_FILE);
        assert_eq!(
            sync_in(&config),
            Ok(Some(format!(
                "{}: created with the experimental features list",
                path.display()
            )))
        );
        let created = read_config(&config);
        assert_eq!(
            created,
            "[experimental]\n# about a\na = false\n# about b\nb = false\n"
        );
        assert_eq!(sync_in(&config), Ok(None));
        assert_eq!(read_config(&config), created);
    }

    #[test]
    fn missing_and_gone_experiments_are_reported() {
        let dir = TestDir::new("config");
        let path = dir.path().join(CONFIG_FILE);
        write(&dir, CONFIG_FILE, "[experimental]\nz = false\ny = false\n");
        assert_eq!(
            sync_in(dir.path()),
            Ok(Some(format!(
                "{}: added experimental features a, b; removed experimental features z, y",
                path.display()
            )))
        );
        write(&dir, CONFIG_FILE, "[experimental]\nb = true\n");
        assert_eq!(
            sync_in(dir.path()),
            Ok(Some(format!(
                "{}: added experimental feature a",
                path.display()
            )))
        );
        assert_eq!(
            synced_line(
                false,
                &Synced {
                    text: String::new(),
                    added: Vec::new(),
                    removed: Vec::new(),
                }
            ),
            "added the [experimental] table"
        );
    }

    #[test]
    fn a_bad_config_is_not_rewritten() {
        let dir = TestDir::new("config");
        write(&dir, CONFIG_FILE, "log-level = \"loud\"\n");
        assert_eq!(sync_in(dir.path()), Ok(None));
        assert_eq!(read_config(dir.path()), "log-level = \"loud\"\n");
        assert_eq!(
            sync_experiments(dir.path(), &ConfigText::Rejected, AB),
            Ok(None)
        );
        assert_eq!(read_config(dir.path()), "log-level = \"loud\"\n");
    }

    #[test]
    fn an_unwritable_dir_is_a_problem_and_nothing_else() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("config");
        let set_mode = |mode| {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode))
                .unwrap_or_else(|e| panic!("{e}"));
        };
        set_mode(0o500);
        let result = sync_in(dir.path());
        let created = dir.path().join(CONFIG_FILE).exists();
        set_mode(0o700);
        let problem = result.err().unwrap_or_default();
        assert!(
            problem.starts_with(&format!(
                "cannot write {}: ",
                dir.path().join(CONFIG_FILE).display()
            )),
            "{problem}"
        );
        assert!(!created);
    }

    #[test]
    fn loading_reports_what_config_toml_held() {
        let dir = TestDir::new("config");
        assert_eq!(load_from(&dir).config_text, ConfigText::Absent);
        write(&dir, CONFIG_FILE, "log-level = \"debug\"\n");
        assert_eq!(
            load_from(&dir).config_text,
            ConfigText::Parsed("log-level = \"debug\"\n".into())
        );
        assert_eq!(
            load(None, Editor::with_builtin_commands().registry()).config_text,
            ConfigText::Rejected
        );
        assert!(!dir.path().join(KEYMAP_FILE).exists());
    }

    const CONNECTION: &str = "[connections.a]\nengine = \"sqlite\"\npath = \"/a.db\"\n";

    #[test]
    fn databases_toml_is_made_once_and_parses() {
        let dir = TestDir::new("config");
        let config = dir.path().join("querion");
        let path = config.join(DATABASES_FILE);
        assert_eq!(make_databases(&config), Ok(path.clone()));
        let text = fs::read_to_string(&path).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            Databases::parse(&text, &path).map(|made| made.is_empty()),
            Ok(true)
        );
        let example: String = text
            .lines()
            .skip_while(|line| !line.starts_with("# ["))
            .filter_map(|line| Some(format!("{}\n", line.strip_prefix("# ")?)))
            .collect();
        let parsed = Databases::parse(&example, &path).unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(parsed.iter().count(), 3);
        assert!(fs::write(&path, CONNECTION).is_ok());
        assert_eq!(make_databases(&config), Ok(path.clone()));
        assert_eq!(
            fs::read_to_string(&path).ok().as_deref(),
            Some(CONNECTION),
            "kept"
        );
    }

    fn reload(dir: &TestDir, current: &Loaded) -> Loaded {
        let registry = Editor::with_builtin_commands();
        let read = read_all(
            Some(dir.path()),
            &current.settings,
            &current.languages,
            &current.databases,
        );
        resolve(read, registry.registry(), &current.keymap)
    }

    fn changes(loaded: &Loaded, current: &Loaded) -> Changes {
        Changes::between(
            loaded,
            &current.settings,
            &current.keymap,
            &current.languages,
            &current.databases,
        )
    }

    #[test]
    fn a_bad_file_on_reload_keeps_what_is_in_use_not_the_default() {
        let dir = TestDir::new("config");
        write(
            &dir,
            CONFIG_FILE,
            "log-level = \"debug\"\ntheme = \"mine\"\n",
        );
        write(&dir, KEYMAP_FILE, "[normal]\nu = \"redo\"\n");
        write(
            &dir,
            LANGUAGES_FILE,
            "[[language]]\nname = \"jsonc\"\ngrammar = \"json\"\nfile-types = [\"jsonc\"]\n",
        );
        write(&dir, DATABASES_FILE, CONNECTION);
        let themes = themes(&dir);
        write(
            &dir,
            "themes/mine.toml",
            "[syntax]\nkeyword = \"#ff0000\"\n",
        );
        let current = load_from(&dir);
        assert_eq!(current.problems, Vec::<String>::new());
        assert!(current.databases.get("a").is_some());

        write(
            &dir,
            DATABASES_FILE,
            "[connections.b]\nengine = \"oracle\"\n",
        );
        write(&dir, CONFIG_FILE, "log-level = \"loud\"\n");
        write(&dir, KEYMAP_FILE, "[normal]\nu = \n");
        write(&dir, LANGUAGES_FILE, "[[language]]\nname = 1\n");
        let loaded = reload(&dir, &current);
        assert_eq!(loaded.settings, current.settings);
        assert_eq!(loaded.keymap, current.keymap);
        assert_eq!(loaded.languages, current.languages);
        assert_eq!(loaded.databases, current.databases);
        assert_eq!(loaded.config_text, ConfigText::Rejected);
        assert_eq!(changes(&loaded, &current), Changes::default());
        let kept: Vec<&String> = loaded
            .problems
            .iter()
            .filter(|problem| problem.contains("not applied"))
            .collect();
        assert_eq!(kept.len(), 4, "{:?}", loaded.problems);
        assert_eq!(
            *kept[3],
            format!(
                "{} not applied, keeping the previous connections",
                dir.path().join(DATABASES_FILE).display()
            )
        );

        write(
            &dir,
            CONFIG_FILE,
            "log-level = \"debug\"\ntheme = \"mine\"\n",
        );
        assert!(fs::write(themes.join("mine.toml"), "[syntax]\nkeyword = 1\n").is_ok());
        let loaded = reload(&dir, &current);
        assert_eq!(loaded.settings, current.settings);
        let theme = format!(
            "{} not applied, keeping the previous theme",
            themes.join("mine.toml").display()
        );
        assert!(loaded.problems.contains(&theme), "{:?}", loaded.problems);
    }

    #[test]
    fn changes_name_each_file_whose_result_changed() {
        let dir = TestDir::new("config");
        let current = load_from(&dir);
        assert_eq!(
            changes(&reload(&dir, &current), &current),
            Changes::default()
        );

        write(&dir, CONFIG_FILE, "mouse = false\n");
        let loaded = reload(&dir, &current);
        let changed = changes(&loaded, &current);
        assert_eq!(changed, Changes::of(&[ConfigPart::Config]));
        assert_eq!(
            reload_message(&loaded.problems, changed, DEFAULT_THEME, false).as_deref(),
            Some("reloaded config.toml")
        );

        write(&dir, CONFIG_FILE, "");
        write(&dir, DATABASES_FILE, CONNECTION);
        let loaded = reload(&dir, &current);
        let changed = changes(&loaded, &current);
        assert_eq!(changed, Changes::of(&[ConfigPart::Databases]));
        assert_eq!(
            reload_message(&loaded.problems, changed, DEFAULT_THEME, false).as_deref(),
            Some("reloaded databases.toml")
        );
        assert!(fs::remove_file(dir.path().join(DATABASES_FILE)).is_ok());
        assert_eq!(reload(&dir, &loaded).databases, Databases::default());

        write(&dir, KEYMAP_FILE, "[normal]\nu = \"redo\"\n");
        let _ = themes(&dir);
        write(
            &dir,
            "themes/dark.toml",
            "[syntax]\nkeyword = \"#ff0000\"\n",
        );
        let loaded = reload(&dir, &current);
        let changed = changes(&loaded, &current);
        assert_eq!(
            changed,
            Changes::of(&[ConfigPart::Theme, ConfigPart::Keymap])
        );
        assert_eq!(
            reload_message(&[], changed, DEFAULT_THEME, true).as_deref(),
            Some("reloaded theme dark, keymap.toml")
        );
        assert_eq!(
            reload_message(&[], Changes::default(), DEFAULT_THEME, true).as_deref(),
            Some("config unchanged")
        );
        assert_eq!(
            reload_message(&[], Changes::default(), DEFAULT_THEME, false),
            None
        );
        let problems = ["a:1: bad".to_owned(), "b".to_owned()];
        assert_eq!(
            reload_message(&problems, changed, DEFAULT_THEME, true).as_deref(),
            Some("a:1: bad (1 more in the log)")
        );
    }

    #[test]
    fn switching_the_theme_keeps_the_colors_of_config_toml_over_it() {
        let dir = TestDir::new("config");
        write(&dir, CONFIG_FILE, "[colors]\ncursor = \"#010203\"\n");
        let themes = themes(&dir);
        assert!(
            fs::write(
                themes.join("mine.toml"),
                "[ui]\nbackground = \"#000000\"\ncursor = \"#ffffff\"\n"
            )
            .is_ok()
        );
        let current = load_from(&dir);
        let theme = switch_theme(Some(dir.path()), "mine").unwrap_or_else(|e| panic!("{e:?}"));
        let switched = current.settings.with_theme("mine", theme);
        assert_eq!(switched.config.theme, "mine");
        assert_eq!(switched.config.colors.background, Color::rgb(0, 0, 0));
        assert_eq!(switched.config.colors.cursor, Color::rgb(1, 2, 3));

        let loaded = reload(
            &dir,
            &Loaded {
                settings: switched,
                ..load_from(&dir)
            },
        );
        assert_eq!(loaded.settings, current.settings);

        assert_eq!(
            switch_theme(Some(dir.path()), "nope"),
            Err(vec!["no theme named nope".to_owned()])
        );
        assert_eq!(
            switch_theme(Some(dir.path()), "../mine"),
            Err(vec!["no theme named ../mine".to_owned()])
        );
        assert!(fs::write(themes.join("bad.toml"), "[ui]\ncaret = 1\n").is_ok());
        let bad = switch_theme(Some(dir.path()), "bad")
            .err()
            .unwrap_or_default();
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert_eq!(
            switch_theme(None, DEFAULT_THEME).ok(),
            Some(Theme::default())
        );
    }

    #[test]
    fn theme_names_are_the_builtin_ones_and_the_theme_files() {
        let dir = TestDir::new("config");
        assert_eq!(theme_names(Some(dir.path())), [DEFAULT_THEME]);
        let themes = themes(&dir);
        for name in ["b.toml", "a.toml", "notes.txt", "dark.toml"] {
            assert!(fs::write(themes.join(name), "").is_ok());
        }
        assert_eq!(theme_names(Some(dir.path())), ["a", "b", DEFAULT_THEME]);
        assert_eq!(theme_names(None), [DEFAULT_THEME]);
        assert_eq!(load_from(&dir).theme_names, ["a", "b", DEFAULT_THEME]);
    }
}
