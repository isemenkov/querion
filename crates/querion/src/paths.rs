use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

const APP: &str = "querion";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Paths {
    pub(crate) config: PathBuf,
    pub(crate) state: PathBuf,
    pub(crate) cache: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PathsError {
    var: &'static str,
}

impl fmt::Display for PathsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "neither {} nor HOME is set to an absolute path",
            self.var
        )
    }
}

impl Error for PathsError {}

impl Paths {
    pub(crate) fn resolve(env: impl Fn(&str) -> Option<OsString>) -> Result<Self, PathsError> {
        Ok(Self {
            config: base_dir(&env, "XDG_CONFIG_HOME", ".config")?,
            state: base_dir(&env, "XDG_STATE_HOME", ".local/state")?,
            cache: base_dir(&env, "XDG_CACHE_HOME", ".cache")?,
        })
    }

    pub(crate) fn log_file(&self) -> PathBuf {
        self.state.join("querion.log")
    }

    /// Where sessions keep copies of unsaved documents.
    pub(crate) fn recovery_dir(&self) -> PathBuf {
        self.state.join("recovery")
    }

    /// The windows, views and marks as the last run left them.
    pub(crate) fn workspace_file(&self) -> PathBuf {
        self.state.join("workspace.json")
    }

    /// The prompt history, registers and palette commands of every run.
    pub(crate) fn history_file(&self) -> PathBuf {
        self.state.join("history.json")
    }

    /// Where the SQL consoles are, one file per connection.
    pub(crate) fn consoles_dir(&self) -> PathBuf {
        self.state.join("consoles")
    }

    pub(crate) fn ensure_state_dir(&self) -> io::Result<()> {
        create_private_dir(&self.state)
    }
}

fn base_dir(
    env: &impl Fn(&str) -> Option<OsString>,
    var: &'static str,
    home_suffix: &str,
) -> Result<PathBuf, PathsError> {
    if let Some(dir) = absolute(env(var)) {
        return Ok(dir.join(APP));
    }
    absolute(env("HOME"))
        .map(|home| home.join(home_suffix).join(APP))
        .ok_or(PathsError { var })
}

fn absolute(value: Option<OsString>) -> Option<PathBuf> {
    value
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.components().collect())
}

/// A path as typed in a command: `~` or `~/…` under `home` when that is
/// absolute, then made absolute against the working directory without
/// resolving links.
pub(crate) fn typed(path: &Path, home: Option<&OsStr>) -> io::Result<PathBuf> {
    let home = home.map(Path::new).filter(|home| home.is_absolute());
    let expanded = match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) if rest.as_os_str().is_empty() => home.to_path_buf(),
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    };
    std::path::absolute(expanded)
}

/// Where an export typed as `path` goes: `~` read, a relative path from
/// `base`, else from home; and whether a file is there already.
pub(crate) fn export_target(
    path: &Path,
    base: Option<&Path>,
    home: Option<&OsStr>,
) -> Result<(PathBuf, bool), String> {
    let home_dir = home.map(Path::new).filter(|home| home.is_absolute());
    let expanded = match (path.strip_prefix("~"), home_dir) {
        (Ok(rest), Some(home)) => home.join(rest),
        (Ok(_), None) => return Err("there is no home directory".to_owned()),
        _ => path.to_path_buf(),
    };
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        match base.or(home_dir) {
            Some(base) => base.join(expanded),
            None => return Err("there is no home directory".to_owned()),
        }
    };
    let target = std::path::absolute(&joined).map_err(|err| err.to_string())?;
    let shown = target.display();
    if path.as_os_str().as_encoded_bytes().ends_with(b"/") || target.file_name().is_none() {
        return Err(format!("{shown} names a directory, not a file"));
    }
    match fs::metadata(&target) {
        Ok(meta) if meta.is_dir() => Err(format!("{shown} is a directory")),
        Ok(_) => Ok((target, true)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let parent = target.parent().unwrap_or(Path::new("/"));
            match fs::metadata(parent) {
                Ok(meta) if meta.is_dir() => Ok((target, false)),
                Ok(_) => Err(format!("{} is not a directory", parent.display())),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    Err(format!("{} does not exist", parent.display()))
                }
                Err(err) => Err(format!("{}: {err}", parent.display())),
            }
        }
        Err(err) => Err(format!("{shown}: {err}")),
    }
}

/// `file` as a location reference shows it: relative to its repository's
/// root, the nearest ancestor holding `.git`, else to `working` when
/// under it, else whole; not UTF-8 lossy, as the text goes to other
/// programs.
pub(crate) fn location_path(file: &Path, working: &Path) -> String {
    let repository = file
        .parent()
        .and_then(|dir| dir.ancestors().find(|dir| dir.join(".git").exists()));
    let shown = repository
        .or_else(|| (!working.as_os_str().is_empty()).then_some(working))
        .and_then(|root| file.strip_prefix(root).ok())
        .unwrap_or(file);
    shown.to_string_lossy().into_owned()
}

pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn env<'a>(vars: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    fn paths(config: &str, state: &str, cache: &str) -> Paths {
        Paths {
            config: PathBuf::from(config),
            state: PathBuf::from(state),
            cache: PathBuf::from(cache),
        }
    }

    #[test]
    fn absolute_xdg_vars_are_used() {
        let vars = [
            ("HOME", "/home/u"),
            ("XDG_CONFIG_HOME", "/c"),
            ("XDG_STATE_HOME", "/s"),
            ("XDG_CACHE_HOME", "/k"),
        ];
        assert_eq!(
            Paths::resolve(env(&vars)),
            Ok(paths("/c/querion", "/s/querion", "/k/querion"))
        );
    }

    #[test]
    fn unset_vars_fall_back_to_home() {
        let vars = [("HOME", "/home/u")];
        assert_eq!(
            Paths::resolve(env(&vars)),
            Ok(paths(
                "/home/u/.config/querion",
                "/home/u/.local/state/querion",
                "/home/u/.cache/querion"
            ))
        );
    }

    #[test]
    fn each_unset_var_falls_back_alone() {
        let vars = [
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", "/c"),
            ("XDG_CACHE_HOME", "/k"),
        ];
        assert_eq!(
            Paths::resolve(env(&vars)),
            Ok(paths("/c/querion", "/h/.local/state/querion", "/k/querion"))
        );
    }

    #[test]
    fn empty_value_falls_back_to_home() {
        let vars = [
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", ""),
            ("XDG_STATE_HOME", ""),
            ("XDG_CACHE_HOME", ""),
        ];
        assert_eq!(
            Paths::resolve(env(&vars)),
            Ok(paths(
                "/h/.config/querion",
                "/h/.local/state/querion",
                "/h/.cache/querion"
            ))
        );
    }

    #[test]
    fn relative_value_falls_back_to_home() {
        let vars = [
            ("HOME", "/h"),
            ("XDG_CONFIG_HOME", "c"),
            ("XDG_STATE_HOME", "./s"),
            ("XDG_CACHE_HOME", "k/"),
        ];
        assert_eq!(
            Paths::resolve(env(&vars)),
            Ok(paths(
                "/h/.config/querion",
                "/h/.local/state/querion",
                "/h/.cache/querion"
            ))
        );
    }

    #[test]
    fn xdg_vars_are_enough_without_home() {
        let vars = [
            ("XDG_CONFIG_HOME", "/c"),
            ("XDG_STATE_HOME", "/s"),
            ("XDG_CACHE_HOME", "/k"),
        ];
        assert_eq!(
            Paths::resolve(env(&vars)),
            Ok(paths("/c/querion", "/s/querion", "/k/querion"))
        );
    }

    #[test]
    fn no_home_and_no_vars_is_an_error() {
        assert_eq!(
            Paths::resolve(env(&[])),
            Err(PathsError {
                var: "XDG_CONFIG_HOME"
            })
        );
    }

    #[test]
    fn missing_var_without_home_is_named() {
        let vars = [("XDG_CONFIG_HOME", "/c"), ("XDG_CACHE_HOME", "/k")];
        let error = Paths::resolve(env(&vars)).err();
        assert_eq!(
            error,
            Some(PathsError {
                var: "XDG_STATE_HOME"
            })
        );
        assert_eq!(
            error.map(|e| e.to_string()),
            Some("neither XDG_STATE_HOME nor HOME is set to an absolute path".to_owned())
        );
    }

    #[test]
    fn relative_home_is_ignored() {
        let vars = [("HOME", "home/u")];
        assert!(Paths::resolve(env(&vars)).is_err());
    }

    #[test]
    fn trailing_slash_does_not_double_the_separator() {
        let vars = [
            ("HOME", "/h/"),
            ("XDG_CONFIG_HOME", "/c/"),
            ("XDG_STATE_HOME", "/s//"),
        ];
        let resolved = Paths::resolve(env(&vars));
        assert_eq!(
            resolved.as_ref().map(|p| p.config.to_str()),
            Ok(Some("/c/querion"))
        );
        assert_eq!(
            resolved.as_ref().map(|p| p.state.to_str()),
            Ok(Some("/s/querion"))
        );
        assert_eq!(
            resolved.as_ref().map(|p| p.cache.to_str()),
            Ok(Some("/h/.cache/querion"))
        );
    }

    #[test]
    fn log_file_is_in_the_state_dir() {
        assert_eq!(
            paths("/c", "/s/querion", "/k").log_file(),
            PathBuf::from("/s/querion/querion.log")
        );
    }

    #[test]
    fn recovery_dir_is_in_the_state_dir() {
        assert_eq!(
            paths("/c", "/s/querion", "/k").recovery_dir(),
            PathBuf::from("/s/querion/recovery")
        );
    }

    #[test]
    fn consoles_are_in_the_state_dir() {
        let paths = paths("/c/querion", "/h/.local/state/querion", "/k/querion");
        assert_eq!(
            paths.consoles_dir(),
            PathBuf::from("/h/.local/state/querion/consoles")
        );
    }

    #[test]
    fn session_files_are_in_the_state_dir() {
        let paths = paths("/c", "/s/querion", "/k");
        assert_eq!(
            paths.workspace_file(),
            PathBuf::from("/s/querion/workspace.json")
        );
        assert_eq!(
            paths.history_file(),
            PathBuf::from("/s/querion/history.json")
        );
    }

    #[test]
    fn a_location_is_relative_to_the_repository_then_the_working_directory() {
        use std::os::unix::ffi::OsStrExt as _;

        let dir = crate::test_dir::TestDir::new("location");
        let make = |path: &Path| fs::create_dir_all(path).unwrap_or_else(|err| panic!("{err}"));
        let repo = dir.path().join("repo");
        make(&repo.join(".git"));
        make(&repo.join("src"));
        let plain = dir.path().join("plain");
        make(&plain.join("sub"));
        assert_eq!(
            location_path(&repo.join("src/main.rs"), &plain),
            "src/main.rs"
        );
        assert_eq!(
            location_path(&repo.join("src/main.rs"), &repo.join("src")),
            "src/main.rs"
        );
        assert_eq!(location_path(&plain.join("sub/a.txt"), &plain), "sub/a.txt");
        let outside = dir.path().join("other/b.txt");
        assert_eq!(location_path(&outside, &plain), outside.to_string_lossy());
        assert_eq!(
            location_path(&plain.join("a.txt"), Path::new("")),
            plain.join("a.txt").to_string_lossy()
        );
        let odd = plain.join(OsStr::from_bytes(b"x\xffy.txt"));
        assert_eq!(location_path(&odd, &plain), "x\u{fffd}y.txt");
    }

    #[test]
    fn state_dir_is_created_private() {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "querion-paths-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let state = root.join("state").join("querion");
        let created = paths("/c", state.to_str().unwrap_or_default(), "/k").ensure_state_dir();
        let modes = [root.join("state"), state.clone()].map(|dir| {
            fs::metadata(dir)
                .map(|m| m.permissions().mode() & 0o777)
                .ok()
        });
        let again = create_private_dir(&state);
        let _ = fs::remove_dir_all(&root);
        assert!(created.is_ok());
        assert_eq!(modes, [Some(0o700), Some(0o700)]);
        assert!(again.is_ok());
    }

    #[test]
    fn typed_paths_expand_home_and_become_absolute() {
        let home = Some(OsStr::new("/home/u"));
        let cwd = std::env::current_dir().unwrap_or_else(|err| panic!("{err}"));
        let typed = |path: &str, home| typed(Path::new(path), home).ok();
        assert_eq!(typed("/a/b", home), Some(PathBuf::from("/a/b")));
        assert_eq!(typed("~/a b", home), Some(PathBuf::from("/home/u/a b")));
        assert_eq!(typed("~", home), Some(PathBuf::from("/home/u")));
        assert_eq!(typed("a/../b", home), Some(cwd.join("a/../b")));
        assert_eq!(typed("~u/a", home), Some(cwd.join("~u/a")));
        assert_eq!(typed("~/a", None), Some(cwd.join("~/a")));
        assert_eq!(typed("~/a", Some(OsStr::new("rel"))), Some(cwd.join("~/a")));
    }

    #[test]
    fn an_export_goes_from_the_base_else_home_and_says_what_is_there() {
        let root = std::env::temp_dir().join(format!("querion-export-{}", std::process::id()));
        let dir = root.join("w");
        fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        fs::write(dir.join("old.csv"), "").unwrap_or_else(|err| panic!("{err}"));
        let home = Some(root.as_os_str());
        let at = |path: &str, base: Option<&Path>| export_target(Path::new(path), base, home);
        assert_eq!(at("a.csv", Some(&dir)), Ok((dir.join("a.csv"), false)));
        assert_eq!(at("old.csv", Some(&dir)), Ok((dir.join("old.csv"), true)));
        assert_eq!(at("w/a.csv", None), Ok((dir.join("a.csv"), false)));
        assert_eq!(
            at("~/w/a.csv", Some(Path::new("/x"))),
            Ok((dir.join("a.csv"), false))
        );
        assert_eq!(
            at("w", None),
            Err(format!("{} is a directory", dir.display()))
        );
        assert!(
            at("new/", Some(&dir)).is_err_and(|err| err.ends_with("names a directory, not a file"))
        );
        assert_eq!(
            at("none/a.csv", Some(&dir)),
            Err(format!("{} does not exist", dir.join("none").display()))
        );
        assert_eq!(
            export_target(Path::new("a.csv"), None, None),
            Err("there is no home directory".to_owned())
        );
        fs::remove_dir_all(&root).unwrap_or_else(|err| panic!("{err}"));
    }
}
