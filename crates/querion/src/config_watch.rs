//! The watch on the config dir and its `themes` dir, and the one config
//! read running at a time.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::config_files::{CONFIG_FILE, DATABASES_FILE, KEYMAP_FILE, LANGUAGES_FILE, THEMES_DIR};
use crate::watch::{Dir, Spec};

/// The config dir, the one key of the config watcher.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ConfigKey(pub(crate) PathBuf);

// The watcher names a key it cannot watch by its `Debug` form.
impl fmt::Debug for ConfigKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the config dir {}", self.0.display())
    }
}

/// The config dir, and its `themes` dir when there is one; a `themes`
/// dir made later shows as a change in the config dir.
pub(crate) fn spec(dir: &Path) -> Spec {
    let themes = dir.join(THEMES_DIR);
    let mut dirs = vec![Dir {
        path: dir.to_path_buf(),
        recursive: false,
    }];
    if themes.is_dir() {
        dirs.push(Dir {
            path: themes,
            recursive: false,
        });
    }
    Spec { dirs, ignore }
}

/// Anything but the config files, the `themes` dir and the theme files.
fn ignore(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return true;
    };
    let in_themes = path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|parent| parent == THEMES_DIR);
    if in_themes {
        return Path::new(name).extension().is_none_or(|ext| ext != "toml");
    }
    ![
        CONFIG_FILE,
        KEYMAP_FILE,
        LANGUAGES_FILE,
        DATABASES_FILE,
        THEMES_DIR,
    ]
    .contains(&name)
}

/// At most one config read runs; reads asked for meanwhile wait as one,
/// asked for by a command when any of them was.
#[derive(Debug, Default)]
pub(crate) struct Reloads {
    running: bool,
    waiting: Option<bool>,
}

impl Reloads {
    /// Whether to start a read now; `asked` when a command asked for it.
    pub(crate) fn request(&mut self, asked: bool) -> Option<bool> {
        if self.running {
            self.waiting = Some(self.waiting.unwrap_or(false) || asked);
            return None;
        }
        self.running = true;
        Some(asked)
    }

    /// After the running read finished: the waiting one to start next.
    pub(crate) fn finished(&mut self) -> Option<bool> {
        let next = self.waiting.take();
        self.running = next.is_some();
        next
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::test_dir::TestDir;
    use crate::watch::{Changed, DEBOUNCE, Sink, Watcher};

    #[test]
    fn only_config_files_and_themes_count() {
        let dir = Path::new("/c/querion");
        for kept in [
            "config.toml",
            "keymap.toml",
            "languages.toml",
            "databases.toml",
            "themes",
            "themes/mine.toml",
        ] {
            assert!(!ignore(&dir.join(kept)), "{kept}");
        }
        for ignored in [
            "config.toml.tmp",
            ".config.toml.swp",
            "other.toml",
            "themes/mine.toml~",
            "themes/notes.txt",
        ] {
            assert!(ignore(&dir.join(ignored)), "{ignored}");
        }
    }

    #[test]
    fn the_themes_dir_is_watched_when_there_is_one() {
        let dir = TestDir::new("config-watch-spec");
        assert_eq!(spec(dir.path()).dirs.len(), 1);
        fs::create_dir(dir.path().join(THEMES_DIR)).unwrap_or_else(|e| panic!("{e}"));
        let dirs: Vec<PathBuf> = spec(dir.path()).dirs.into_iter().map(|d| d.path).collect();
        assert_eq!(
            dirs,
            [dir.path().to_path_buf(), dir.path().join(THEMES_DIR)]
        );
    }

    #[test]
    fn reads_asked_while_one_runs_wait_as_one() {
        let mut reloads = Reloads::default();
        assert_eq!(reloads.request(false), Some(false));
        assert_eq!(reloads.request(true), None);
        assert_eq!(reloads.request(false), None);
        assert_eq!(reloads.finished(), Some(true));
        assert_eq!(reloads.finished(), None);
        assert_eq!(reloads.request(false), Some(false));
    }

    fn started() -> (Watcher<ConfigKey>, mpsc::Receiver<Changed<ConfigKey>>) {
        let (sender, received) = mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        let sink: Sink<ConfigKey> = Arc::new(move |changed| {
            if let Ok(sender) = sender.lock() {
                sender.send(changed).ok();
            }
        });
        let (watcher, task) = Watcher::start(sink).unwrap_or_else(|err| panic!("{err}"));
        thread::spawn(move || smol::block_on(task));
        (watcher, received)
    }

    fn write(path: &Path, text: &str) {
        fs::write(path, text).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    }

    fn next(received: &mpsc::Receiver<Changed<ConfigKey>>) -> Option<Changed<ConfigKey>> {
        received.recv_timeout(Duration::from_secs(3)).ok()
    }

    fn quiet(received: &mpsc::Receiver<Changed<ConfigKey>>) -> bool {
        received.recv_timeout(DEBOUNCE * 3).is_err()
    }

    #[test]
    fn saving_a_config_file_in_place_or_by_rename_is_one_change() {
        let dir = TestDir::new("config-watch");
        let key = ConfigKey(dir.path().to_path_buf());
        let config = dir.path().join(CONFIG_FILE);
        write(&config, "");
        let (watcher, received) = started();
        watcher.watch(key.clone(), spec(dir.path()));
        thread::sleep(Duration::from_millis(50));

        write(&dir.path().join("notes.txt"), "1");
        assert!(quiet(&received));

        write(&config, "mouse = false\n");
        assert_eq!(
            next(&received),
            Some(Changed::Paths(
                key.clone(),
                BTreeSet::from([config.clone()])
            ))
        );
        assert!(quiet(&received));

        let temp = dir.path().join(".config.toml.tmp");
        write(&temp, "mouse = true\n");
        fs::rename(&temp, &config).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            next(&received),
            Some(Changed::Paths(key, BTreeSet::from([config])))
        );
        assert!(quiet(&received));
    }
}
