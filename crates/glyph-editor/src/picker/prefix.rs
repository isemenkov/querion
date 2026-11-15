/// A char starting a file picker query that switches it to another
/// picker, as VS Code's quick open does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prefix {
    Commands,
    Grep,
    Line,
    Help,
    Outline,
    WorkspaceSymbols,
}

impl Prefix {
    /// In the order the `?` list shows them.
    pub const ALL: [Self; 6] = [
        Self::Commands,
        Self::Grep,
        Self::Line,
        Self::Outline,
        Self::WorkspaceSymbols,
        Self::Help,
    ];

    #[must_use]
    pub const fn char(self) -> char {
        match self {
            Self::Commands => '>',
            Self::Grep => '/',
            Self::Line => ':',
            Self::Help => '?',
            Self::Outline => '@',
            Self::WorkspaceSymbols => '#',
        }
    }

    #[must_use]
    pub fn of(c: char) -> Option<Self> {
        Self::ALL.into_iter().find(|prefix| prefix.char() == c)
    }

    /// The picker's name, shown as its title.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Commands => "Commands",
            Self::Grep => "Grep",
            Self::Line => "Go to line",
            Self::Help => "Prefixes",
            Self::Outline => "Outline",
            Self::WorkspaceSymbols => "Workspace symbols",
        }
    }

    /// What the `?` list says it opens.
    #[must_use]
    pub const fn doc(self) -> &'static str {
        match self {
            Self::Commands => "Run a command",
            Self::Grep => "Search the text of the project's files",
            Self::Line => "Go to a line of the focused file",
            Self::Help => "List the prefixes",
            Self::Outline => "Go to a symbol of the focused file",
            Self::WorkspaceSymbols => "Search the symbols of the workspace",
        }
    }

    /// The experimental command it needs on, if any.
    #[must_use]
    pub const fn command(self) -> Option<&'static str> {
        match self {
            Self::Outline => Some("exp_symbols"),
            Self::WorkspaceSymbols => Some("exp_symbols_workspace"),
            Self::Commands | Self::Grep | Self::Line | Self::Help => None,
        }
    }
}

/// The prefix `query` starts with, among those `on` allows, and the rest.
#[must_use]
pub fn split(query: &str, on: impl Fn(Prefix) -> bool) -> Option<(Prefix, &str)> {
    let mut chars = query.chars();
    let prefix = Prefix::of(chars.next()?).filter(|&prefix| on(prefix))?;
    Some((prefix, chars.as_str()))
}

/// A file query as ranked: `\` before a prefix char dropped, so `\>name`
/// finds `>name`.
#[must_use]
pub fn unescape(query: &str) -> &str {
    match query.strip_prefix('\\') {
        Some(rest) if rest.chars().next().and_then(Prefix::of).is_some() => rest,
        _ => query,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leading_prefix_char_splits_the_query() {
        let all = |_| true;
        assert_eq!(split(">save", all), Some((Prefix::Commands, "save")));
        assert_eq!(split("/fn rank", all), Some((Prefix::Grep, "fn rank")));
        assert_eq!(split(":12:4", all), Some((Prefix::Line, "12:4")));
        assert_eq!(split("?", all), Some((Prefix::Help, "")));
        assert_eq!(split("@run", all), Some((Prefix::Outline, "run")));
        assert_eq!(
            split("#Item", all),
            Some((Prefix::WorkspaceSymbols, "Item"))
        );
        assert_eq!(split("src/>x", all), None);
        assert_eq!(split("\\>x", all), None);
        assert_eq!(split("", all), None);
        let no_symbols = |prefix: Prefix| prefix.command().is_none();
        assert_eq!(split("@run", no_symbols), None);
        assert_eq!(split(">x", no_symbols), Some((Prefix::Commands, "x")));
    }

    #[test]
    fn an_escaped_prefix_char_is_ranked_as_typed() {
        assert_eq!(unescape("\\>name"), ">name");
        assert_eq!(unescape("\\?"), "?");
        assert_eq!(unescape("\\x"), "\\x");
        assert_eq!(unescape("plain"), "plain");
        assert_eq!(unescape("\\"), "\\");
    }
}
