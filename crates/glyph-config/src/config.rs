use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use toml::de::{DeTable, DeValue};

use crate::error::ConfigError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum LogLevel {
    Off,
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

const LEVELS: [(&str, LogLevel); 6] = [
    ("off", LogLevel::Off),
    ("error", LogLevel::Error),
    ("warn", LogLevel::Warn),
    ("info", LogLevel::Info),
    ("debug", LogLevel::Debug),
    ("trace", LogLevel::Trace),
];

impl TryFrom<String> for LogLevel {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        LEVELS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, level)| *level)
            .ok_or_else(|| {
                format!("{text:?} is not a log level, use off, error, warn, info, debug or trace")
            })
    }
}

/// Settings in effect: the built-in defaults with the user's values over
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub log_level: LogLevel,
}

impl Config {
    #[must_use]
    pub const fn defaults() -> Self {
        Self {
            log_level: LogLevel::Info,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::defaults()
    }
}

/// The values a `config.toml` sets; unset keys keep the value below.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct UserConfig {
    pub log_level: Option<LogLevel>,
}

impl UserConfig {
    /// `file` only labels the error.
    ///
    /// # Errors
    ///
    /// The first syntax error, unknown key or bad value, with its line
    /// and key.
    pub fn parse(source: &str, file: &Path) -> Result<Self, ConfigError> {
        let file: Arc<Path> = Arc::from(file);
        toml::from_str(source).map_err(|error| {
            let mut config_error = ConfigError::from_toml(&file, source, &error);
            if let Some(key) = error.span().and_then(|span| key_at(source, span.start)) {
                let quoted = format!("`{key}`");
                if !config_error.message.contains(&quoted) {
                    config_error.message = format!("{key}: {}", config_error.message);
                }
            }
            config_error
        })
    }

    #[must_use]
    pub fn apply(&self, below: &Config) -> Config {
        Config {
            log_level: self.log_level.unwrap_or(below.log_level),
        }
    }
}

fn key_at(source: &str, offset: usize) -> Option<String> {
    let root = DeTable::parse(source).ok()?;
    let mut path = Vec::new();
    find_key(root.get_ref(), offset, &mut path);
    (!path.is_empty()).then(|| path.join("."))
}

fn find_key(table: &DeTable<'_>, offset: usize, path: &mut Vec<String>) {
    for (key, value) in table {
        let start = key.span().start;
        let end = key.span().end.max(value.span().end);
        if (start..end).contains(&offset) {
            path.push(key.get_ref().to_string());
            if let DeValue::Table(inner) = value.get_ref() {
                find_key(inner, offset, path);
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "/c/glyph/config.toml";

    fn parse(source: &str) -> Result<UserConfig, String> {
        UserConfig::parse(source, Path::new(FILE)).map_err(|e| e.to_string())
    }

    #[test]
    fn defaults_log_at_info() {
        assert_eq!(Config::defaults().log_level, LogLevel::Info);
        assert_eq!(Config::default(), Config::defaults());
    }

    #[test]
    fn empty_file_changes_nothing() {
        assert_eq!(parse(""), Ok(UserConfig::default()));
        assert_eq!(parse("# nothing\n\n"), Ok(UserConfig::default()));
        assert_eq!(
            UserConfig::default().apply(&Config::defaults()),
            Config::defaults()
        );
    }

    #[test]
    fn every_log_level() {
        for (text, level) in LEVELS {
            let user = parse(&format!("log-level = \"{text}\"\n"));
            assert_eq!(
                user,
                Ok(UserConfig {
                    log_level: Some(level)
                })
            );
            let applied = user.map(|u| u.apply(&Config::defaults()).log_level);
            assert_eq!(applied, Ok(level));
        }
    }

    #[test]
    fn unknown_key_has_line_and_key() {
        assert_eq!(
            parse("log-level = \"warn\"\n\ncolour = \"red\"\n"),
            Err(format!(
                "{FILE}:3: unknown field `colour`, expected `log-level`"
            ))
        );
    }

    #[test]
    fn wrong_type_has_line_and_key() {
        assert_eq!(
            parse("\nlog-level = 3\n"),
            Err(format!(
                "{FILE}:2: log-level: invalid type: integer `3`, expected a string"
            ))
        );
    }

    #[test]
    fn bad_level_has_line_and_key() {
        assert_eq!(
            parse("log-level = \"loud\"\n"),
            Err(format!(
                "{FILE}:1: log-level: \"loud\" is not a log level, use off, error, warn, info, debug or trace"
            ))
        );
    }

    #[test]
    fn level_is_lower_case() {
        assert_eq!(
            parse("log-level = \"Info\"\n"),
            Err(format!(
                "{FILE}:1: log-level: \"Info\" is not a log level, use off, error, warn, info, debug or trace"
            ))
        );
    }

    #[test]
    fn unknown_table_is_an_unknown_key() {
        let error = parse("[ui]\nfont = \"x\"\n");
        assert_eq!(
            error,
            Err(format!(
                "{FILE}:1: unknown field `ui`, expected `log-level`"
            ))
        );
    }

    #[test]
    fn syntax_error_has_line() {
        assert_eq!(
            parse("log-level = \"warn\"\nlog-level =\n"),
            Err(format!(
                "{FILE}:2: string values must be quoted, expected literal string"
            ))
        );
    }
}
