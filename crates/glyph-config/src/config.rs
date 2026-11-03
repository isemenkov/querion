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

pub const FONT_SIZE_MIN: f32 = 6.0;
pub const FONT_SIZE_MAX: f32 = 72.0;

/// A font size in logical pixels, within `FONT_SIZE_MIN..=FONT_SIZE_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Deserialize)]
#[serde(try_from = "f64")]
pub struct FontSize(f32);

impl FontSize {
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

impl TryFrom<f64> for FontSize {
    type Error = String;

    #[allow(clippy::cast_possible_truncation)]
    fn try_from(value: f64) -> Result<Self, String> {
        if (f64::from(FONT_SIZE_MIN)..=f64::from(FONT_SIZE_MAX)).contains(&value) {
            Ok(Self(value as f32))
        } else {
            Err(format!(
                "must be between {FONT_SIZE_MIN} and {FONT_SIZE_MAX}, got {value}"
            ))
        }
    }
}

/// Settings in effect: the built-in defaults with the user's values over
/// them.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub log_level: LogLevel,
    pub font_family: String,
    /// Logical pixels.
    pub font_size: f32,
    pub ligatures: bool,
}

impl Config {
    #[must_use]
    pub fn defaults() -> Self {
        Self {
            log_level: LogLevel::Info,
            font_family: "JetBrains Mono".to_owned(),
            font_size: 14.0,
            ligatures: true,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::defaults()
    }
}

/// The values a `config.toml` sets; unset keys keep the value below.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct UserConfig {
    pub log_level: Option<LogLevel>,
    pub font_family: Option<String>,
    pub font_size: Option<FontSize>,
    pub ligatures: Option<bool>,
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
            font_family: self
                .font_family
                .clone()
                .unwrap_or_else(|| below.font_family.clone()),
            font_size: self.font_size.map_or(below.font_size, FontSize::get),
            ligatures: self.ligatures.unwrap_or(below.ligatures),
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
    const KEYS: &str = "`log-level`, `font-family`, `font-size`, `ligatures`";

    fn parse(source: &str) -> Result<UserConfig, String> {
        UserConfig::parse(source, Path::new(FILE)).map_err(|e| e.to_string())
    }

    #[test]
    fn defaults() {
        let config = Config::defaults();
        assert_eq!(config.log_level, LogLevel::Info);
        assert_eq!(config.font_family, "JetBrains Mono");
        assert!((config.font_size - 14.0).abs() < f32::EPSILON);
        assert!(config.ligatures);
        assert_eq!(Config::default(), config);
    }

    #[test]
    fn font_keys_apply_over_the_defaults() {
        let user = parse("font-family = \"Iosevka\"\nfont-size = 13.5\nligatures = false\n");
        let config = user.map(|user| user.apply(&Config::defaults()));
        assert_eq!(
            config,
            Ok(Config {
                font_family: "Iosevka".to_owned(),
                font_size: 13.5,
                ligatures: false,
                ..Config::defaults()
            })
        );
    }

    #[test]
    fn integer_font_size_and_both_ends_are_accepted() {
        for (text, size) in [("16", 16.0), ("6", 6.0), ("72", 72.0), ("6.0", 6.0)] {
            let user = parse(&format!("font-size = {text}\n"));
            assert_eq!(
                user.map(|user| user.apply(&Config::defaults()).font_size),
                Ok(size),
                "{text}"
            );
        }
    }

    #[test]
    fn font_size_out_of_range_has_line_and_key() {
        assert_eq!(
            parse("log-level = \"warn\"\n\nfont-size = 200\n"),
            Err(format!(
                "{FILE}:3: font-size: must be between 6 and 72, got 200"
            ))
        );
        assert_eq!(
            parse("font-size = 5.5\n"),
            Err(format!(
                "{FILE}:1: font-size: must be between 6 and 72, got 5.5"
            ))
        );
        assert_eq!(
            parse("font-size = 72.5\n"),
            Err(format!(
                "{FILE}:1: font-size: must be between 6 and 72, got 72.5"
            ))
        );
    }

    #[test]
    fn font_keys_of_the_wrong_type_have_line_and_key() {
        assert_eq!(
            parse("font-family = 3\n"),
            Err(format!(
                "{FILE}:1: font-family: invalid type: integer `3`, expected a string"
            ))
        );
        assert_eq!(
            parse("font-size = \"big\"\n"),
            Err(format!(
                "{FILE}:1: font-size: invalid type: string \"big\", expected f64"
            ))
        );
        assert_eq!(
            parse("ligatures = \"no\"\n"),
            Err(format!(
                "{FILE}:1: ligatures: invalid type: string \"no\", expected a boolean"
            ))
        );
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
                    log_level: Some(level),
                    ..UserConfig::default()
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
                "{FILE}:3: unknown field `colour`, expected one of {KEYS}"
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
                "{FILE}:1: unknown field `ui`, expected one of {KEYS}"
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
