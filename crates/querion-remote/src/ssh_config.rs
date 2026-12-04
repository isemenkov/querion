//! What host completion needs of an OpenSSH client config: the host
//! names its `Host` lines give, and the files its `Include` lines name.

/// The names and includes of one config file, in the order written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    /// `Host` patterns that name one host: no `*`, `?` or leading `!`.
    pub hosts: Vec<String>,
    /// `Include` arguments as written, `~` and globs not expanded.
    pub includes: Vec<String>,
}

/// Reads `text` as `ssh_config(5)` does: a keyword, case-insensitive,
/// then its arguments after whitespace or one `=`, double quotes keeping
/// spaces in one, `#` starting a comment. `Match` lines do not end the
/// hosts after them.
#[must_use]
pub fn parse(text: &str) -> Config {
    let mut config = Config::default();
    for line in text.lines() {
        let Some((keyword, rest)) = keyword(line) else {
            continue;
        };
        if keyword.eq_ignore_ascii_case("host") {
            config.hosts.extend(
                arguments(rest)
                    .into_iter()
                    .filter(|pattern| !pattern.contains(['*', '?']) && !pattern.starts_with('!')),
            );
        } else if keyword.eq_ignore_ascii_case("include") {
            config.includes.extend(arguments(rest));
        }
    }
    config
}

/// The line's keyword and what follows it and its separator.
fn keyword(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    Some((keyword, rest))
}

/// The arguments of `rest`: split on whitespace, a double-quoted part
/// kept whole without its quotes, up to an unquoted `#` that starts a
/// word.
fn arguments(rest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = rest.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        match chars.peek() {
            None | Some('#') => return out,
            Some(_) => {}
        }
        let mut word = String::new();
        let mut quoted = false;
        while let Some(&c) = chars.peek() {
            if c == '"' {
                quoted = !quoted;
            } else if c.is_whitespace() && !quoted {
                break;
            } else {
                word.push(c);
            }
            chars.next();
        }
        if !word.is_empty() {
            out.push(word);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_and_comment_lines_have_no_keyword() {
        for line in ["", "  \t", "#", "  # Host a"] {
            assert_eq!(keyword(line), None, "{line:?}");
        }
        assert_eq!(keyword(" Host=a"), Some(("Host", "a")));
    }
}
