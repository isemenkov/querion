use std::error::Error;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

/// Where a value came from: the file as the caller named it and the
/// 1-based line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub file: Arc<Path>,
    pub line: usize,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file.display(), self.line)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub file: Arc<Path>,
    /// `None` when the parser gave no position.
    pub line: Option<usize>,
    pub message: String,
}

impl ConfigError {
    #[must_use]
    pub fn at(at: &Location, message: impl Into<String>) -> Self {
        Self {
            file: Arc::clone(&at.file),
            line: Some(at.line),
            message: message.into(),
        }
    }

    pub(crate) fn from_toml(file: &Arc<Path>, source: &str, error: &toml::de::Error) -> Self {
        Self {
            file: Arc::clone(file),
            line: error.span().map(|span| line_of(source, span.start)),
            message: error.message().trim_end().to_owned(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{line}: {}", self.file.display(), self.message),
            None => write!(f, "{}: {}", self.file.display(), self.message),
        }
    }
}

impl Error for ConfigError {}

pub(crate) fn line_of(source: &str, offset: usize) -> usize {
    let end = offset.min(source.len());
    source.as_bytes()[..end].split(|&b| b == b'\n').count()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn file(name: &str) -> Arc<Path> {
        Arc::from(PathBuf::from(name))
    }

    #[test]
    fn lines_count_from_one() {
        let source = "a\nb\r\nc";
        assert_eq!(line_of(source, 0), 1);
        assert_eq!(line_of(source, 1), 1);
        assert_eq!(line_of(source, 2), 2);
        assert_eq!(line_of(source, 5), 3);
        assert_eq!(line_of(source, 99), 3);
    }

    #[test]
    fn display_has_file_line_and_fact() {
        let at = Location {
            file: file("/c/keymap.toml"),
            line: 12,
        };
        assert_eq!(at.to_string(), "/c/keymap.toml:12");
        assert_eq!(
            ConfigError::at(&at, "no command named move_wrod").to_string(),
            "/c/keymap.toml:12: no command named move_wrod"
        );
        let no_line = ConfigError {
            file: file("k.toml"),
            line: None,
            message: "bad".into(),
        };
        assert_eq!(no_line.to_string(), "k.toml: bad");
    }
}
