use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

const APP: &str = "glyph";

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
        self.state.join("glyph.log")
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

pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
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
            Ok(paths("/c/glyph", "/s/glyph", "/k/glyph"))
        );
    }

    #[test]
    fn unset_vars_fall_back_to_home() {
        let vars = [("HOME", "/home/u")];
        assert_eq!(
            Paths::resolve(env(&vars)),
            Ok(paths(
                "/home/u/.config/glyph",
                "/home/u/.local/state/glyph",
                "/home/u/.cache/glyph"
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
            Ok(paths("/c/glyph", "/h/.local/state/glyph", "/k/glyph"))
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
                "/h/.config/glyph",
                "/h/.local/state/glyph",
                "/h/.cache/glyph"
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
                "/h/.config/glyph",
                "/h/.local/state/glyph",
                "/h/.cache/glyph"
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
            Ok(paths("/c/glyph", "/s/glyph", "/k/glyph"))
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
            Ok(Some("/c/glyph"))
        );
        assert_eq!(
            resolved.as_ref().map(|p| p.state.to_str()),
            Ok(Some("/s/glyph"))
        );
        assert_eq!(
            resolved.as_ref().map(|p| p.cache.to_str()),
            Ok(Some("/h/.cache/glyph"))
        );
    }

    #[test]
    fn log_file_is_in_the_state_dir() {
        assert_eq!(
            paths("/c", "/s/glyph", "/k").log_file(),
            PathBuf::from("/s/glyph/glyph.log")
        );
    }

    #[test]
    fn state_dir_is_created_private() {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "glyph-paths-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let state = root.join("state").join("glyph");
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
}
