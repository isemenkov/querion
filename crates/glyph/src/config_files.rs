use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use glyph_config::{
    Color, Config, ConfigError, DEFAULT_THEME, Experiment, KeymapFile, Languages, Synced, Theme,
    ThemeFile, UserConfig, keymap,
};
use glyph_core::Rope;
use glyph_editor::{Encoding, Keymap, Registry};
use glyph_syntax::{GRAMMARS, Grammar};

use crate::file;

pub(crate) const CONFIG_FILE: &str = "config.toml";
pub(crate) const KEYMAP_FILE: &str = "keymap.toml";
pub(crate) const LANGUAGES_FILE: &str = "languages.toml";
pub(crate) const THEMES_DIR: &str = "themes";

/// `config.toml` with the theme it names under its `[colors]`, and the
/// theme's syntax colors.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Settings {
    pub(crate) config: Config,
    pub(crate) syntax: BTreeMap<String, Color>,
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
            syntax: theme.syntax,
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
    /// One line each, for the log.
    pub(crate) problems: Vec<String>,
}

/// The files from `dir` over the built-in defaults; without a dir only
/// the defaults.
pub(crate) fn load(dir: Option<&Path>, registry: &Registry) -> Loaded {
    let mut problems = Vec::new();
    let builtin = builtin_keymap(registry);
    let ((settings, config_text), keymap, languages) = match dir {
        Some(dir) => (
            load_config(dir, &Settings::defaults(), &mut problems),
            load_keymap(dir, registry, &builtin, &mut problems),
            load_languages(dir, &Languages::builtin(), &mut problems),
        ),
        None => (
            (Settings::defaults(), ConfigText::Rejected),
            builtin,
            Languages::builtin(),
        ),
    };
    Loaded {
        settings,
        config_text,
        keymap,
        languages,
        problems,
    }
}

pub(crate) fn builtin_keymap(registry: &Registry) -> Keymap {
    Keymap::resolve(&keymap::defaults(), &KeymapFile::default(), registry).unwrap_or_default()
}

/// `config.toml` over the defaults and its theme, or `previous` if the
/// file is bad; with the text it parsed from.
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
            (Settings::over(&user, load_theme(dir, name, problems)), text)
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
    let Some(synced) = glyph_config::sync(source, known) else {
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

/// `themes/<name>.toml` from `dir`, else the built-in theme of that name;
/// the built-in default when there is neither or the file is bad.
pub(crate) fn load_theme(dir: &Path, name: &str, problems: &mut Vec<String>) -> Theme {
    if Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name) {
        problems.push(format!(
            "theme {name:?} is not a file name, using {DEFAULT_THEME}"
        ));
        return Theme::default();
    }
    let path = dir.join(THEMES_DIR).join(format!("{name}.toml"));
    let builtin = ThemeFile::builtin(name).map(|file| file.resolve());
    let parsed = match read(&path) {
        Ok(Some(source)) => ThemeFile::parse(&source, &path).map_err(|e| vec![e.to_string()]),
        Ok(None) => {
            return builtin.unwrap_or_else(|| {
                problems.push(format!("no theme named {name}, using {DEFAULT_THEME}"));
                Theme::default()
            });
        }
        Err(problem) => Err(vec![problem]),
    };
    match parsed {
        Ok(file) => file.resolve(),
        Err(errors) => {
            reject(&path, "theme", errors, problems);
            builtin.unwrap_or_default()
        }
    }
}

/// `languages.toml` over the built-in languages, or `previous` if the
/// file is bad.
pub(crate) fn load_languages(
    dir: &Path,
    previous: &Languages,
    problems: &mut Vec<String>,
) -> Languages {
    let path = dir.join(LANGUAGES_FILE);
    let names = GRAMMARS.map(Grammar::name);
    let user = match read(&path) {
        Ok(None) => Ok(Languages::default()),
        Ok(Some(source)) => Languages::parse(&source, &path, &names).map_err(lines),
        Err(problem) => Err(vec![problem]),
    };
    match user {
        Ok(user) => Languages::builtin().merged(&user),
        Err(errors) => {
            reject(&path, "languages", errors, problems);
            previous.clone()
        }
    }
}

/// `keymap.toml` over the built-in keymap, or `previous` if the file is
/// bad.
pub(crate) fn load_keymap(
    dir: &Path,
    registry: &Registry,
    previous: &Keymap,
    problems: &mut Vec<String>,
) -> Keymap {
    let path = dir.join(KEYMAP_FILE);
    let user = match read(&path) {
        Ok(None) => Ok(KeymapFile::default()),
        Ok(Some(source)) => keymap::parse(&source, &path).map_err(lines),
        Err(problem) => Err(vec![problem]),
    };
    let resolved = user.and_then(|user| {
        Keymap::resolve_with_warnings(&keymap::defaults(), &user, registry).map_err(lines)
    });
    match resolved {
        Ok((keymap, warnings)) => {
            problems.extend(lines(warnings));
            keymap
        }
        Err(errors) => {
            reject(&path, "keymap", errors, problems);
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
    use glyph_config::{Key, KeySequence, LogLevel};
    use glyph_editor::{Editor, Lookup, Mode};

    use super::*;
    use crate::test_dir::TestDir;

    fn keys(text: &str) -> Vec<Key> {
        KeySequence::parse(text)
            .map(|seq| seq.keys().to_vec())
            .unwrap_or_default()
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
        let previous = Settings {
            config: Config {
                log_level: LogLevel::Trace,
                ..Config::defaults()
            },
            syntax: BTreeMap::new(),
        };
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
    fn the_default_settings_are_mocha_with_its_syntax_colors() {
        let settings = Settings::defaults();
        assert_eq!(settings.config, Config::defaults());
        assert_eq!(
            settings.syntax.get("keyword"),
            Some(&Color::rgb(0xcb, 0xa6, 0xf7))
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
            BTreeMap::from([("keyword".to_owned(), Color::rgb(0xff, 0, 0))])
        );
    }

    #[test]
    fn a_user_theme_wins_over_the_builtin_of_its_name() {
        let dir = TestDir::new("config");
        let themes = themes(&dir);
        assert!(
            fs::write(
                themes.join("catppuccin-mocha.toml"),
                "[syntax]\nstring = \"#00ff00\"\n"
            )
            .is_ok()
        );
        let loaded = load_from(&dir);
        assert_eq!(
            loaded.settings.syntax,
            BTreeMap::from([("string".to_owned(), Color::rgb(0, 0xff, 0))])
        );
    }

    #[test]
    fn unknown_or_bad_themes_fall_back_with_a_problem() {
        let dir = TestDir::new("config");
        write(&dir, CONFIG_FILE, "theme = \"nope\"\n");
        let loaded = load_from(&dir);
        assert_eq!(
            loaded.problems,
            ["no theme named nope, using catppuccin-mocha"]
        );
        assert_eq!(loaded.settings.syntax, Settings::defaults().syntax);
        assert_eq!(loaded.settings.config.theme, "nope");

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
        let theme = load_theme(dir.path(), "../x", &mut problems);
        assert_eq!(theme, Theme::default());
        assert_eq!(
            problems,
            ["theme \"../x\" is not a file name, using catppuccin-mocha"]
        );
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
            "[[language]]\nname = \"py\"\ngrammar = \"python\"\n",
        );
        let mut problems = Vec::new();
        let kept = load_languages(dir.path(), &loaded.languages, &mut problems);
        assert_eq!(kept, loaded.languages);
        let path = dir.path().join(LANGUAGES_FILE);
        assert_eq!(
            problems,
            [
                format!(
                    "{}:3: py: no built-in grammar \"python\", use one of json, rust, toml",
                    path.display()
                ),
                format!(
                    "{} not applied, keeping the previous languages",
                    path.display()
                ),
            ]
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
        let config = dir.path().join("glyph");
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
}
