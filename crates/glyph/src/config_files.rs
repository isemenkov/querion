use std::fs;
use std::io;
use std::path::Path;

use glyph_config::{Config, ConfigError, KeymapFile, UserConfig, keymap};
use glyph_editor::{Keymap, Registry};

pub(crate) const CONFIG_FILE: &str = "config.toml";
pub(crate) const KEYMAP_FILE: &str = "keymap.toml";

#[derive(Debug)]
pub(crate) struct Loaded {
    pub(crate) config: Config,
    pub(crate) keymap: Keymap,
    /// One line each, for the log.
    pub(crate) problems: Vec<String>,
}

/// Both files from `dir` over the built-in defaults; without a dir only
/// the defaults.
pub(crate) fn load(dir: Option<&Path>, registry: &Registry) -> Loaded {
    let mut problems = Vec::new();
    let builtin = builtin_keymap(registry);
    let (config, keymap) = match dir {
        Some(dir) => (
            load_config(dir, &Config::defaults(), &mut problems),
            load_keymap(dir, registry, &builtin, &mut problems),
        ),
        None => (Config::defaults(), builtin),
    };
    Loaded {
        config,
        keymap,
        problems,
    }
}

pub(crate) fn builtin_keymap(registry: &Registry) -> Keymap {
    Keymap::resolve(&keymap::defaults(), &KeymapFile::default(), registry).unwrap_or_default()
}

/// `config.toml` over the defaults, or `previous` if the file is bad.
pub(crate) fn load_config(dir: &Path, previous: &Config, problems: &mut Vec<String>) -> Config {
    let path = dir.join(CONFIG_FILE);
    let parsed = match read(&path) {
        Ok(None) => return Config::defaults(),
        Ok(Some(source)) => UserConfig::parse(&source, &path).map_err(|e| vec![e.to_string()]),
        Err(problem) => Err(vec![problem]),
    };
    match parsed {
        Ok(user) => user.apply(&Config::defaults()),
        Err(errors) => {
            reject(&path, "settings", errors, problems);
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
    let resolved =
        user.and_then(|user| Keymap::resolve(&keymap::defaults(), &user, registry).map_err(lines));
    match resolved {
        Ok(keymap) => keymap,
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
        assert_eq!(loaded.config, Config::defaults());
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
        assert_eq!(loaded.config, Config::defaults());
        assert_eq!(loaded.problems, Vec::<String>::new());
        let loaded = load(None, Editor::with_builtin_commands().registry());
        assert_eq!(loaded.config, Config::defaults());
        assert!(!loaded.keymap.is_empty());
    }

    #[test]
    fn good_files_are_applied() {
        let dir = TestDir::new("config");
        write(&dir, CONFIG_FILE, "log-level = \"debug\"\n");
        write(&dir, KEYMAP_FILE, "[normal]\nu = \"redo\"\n");
        let loaded = load_from(&dir);
        assert_eq!(loaded.config.log_level, LogLevel::Debug);
        assert_eq!(
            loaded.keymap.lookup(Mode::Normal, &keys("u")),
            Lookup::Command("redo")
        );
        assert_eq!(loaded.problems, Vec::<String>::new());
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
        let previous = Config {
            log_level: LogLevel::Trace,
            ..Config::defaults()
        };
        let mut problems = Vec::new();
        let config = load_config(dir.path(), &previous, &mut problems);
        assert_eq!(config, previous);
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
        assert_eq!(loaded.config, Config::defaults());
        assert_eq!(loaded.problems.len(), 2);
        let path = dir.path().join(CONFIG_FILE);
        assert!(
            loaded.problems[0].starts_with(&format!("cannot read {}: ", path.display())),
            "{:?}",
            loaded.problems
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
}
