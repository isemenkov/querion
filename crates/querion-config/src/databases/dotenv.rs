//! A project's `.env`, read as `vlucas/phpdotenv` reads it, for the
//! database it names. `${NAME}` takes names of the same file only:
//! neither the process environment nor a command is ever read.

use zeroize::Zeroizing;

use super::url::{Fill, FillEngine, parse_url};

/// Laravel's file when `DB_DATABASE` is empty.
const LARAVEL_SQLITE: &str = "database/database.sqlite";

/// The values of a `.env`, later ones over earlier ones.
struct Vars(Vec<(String, Zeroizing<String>)>);

impl Vars {
    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn text(&self, name: &str) -> Option<String> {
        self.get(name)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    }
}

/// The database `.env`'s `text` names: `DATABASE_URL`, else Laravel's
/// `DB_URL`, else its `DB_CONNECTION` and the `DB_` values with it.
///
/// # Errors
///
/// A quote not closed, or no database named; never a value's text.
pub fn parse_env(text: &str) -> Result<Fill, String> {
    let vars = read(text)?;
    for url in ["DATABASE_URL", "DB_URL"] {
        if let Some(value) = vars.get(url).filter(|value| !value.trim().is_empty()) {
            return parse_url(value).map_err(|why| format!("{url}: {why}"));
        }
    }
    let Some(connection) = vars.get("DB_CONNECTION").filter(|value| !value.is_empty()) else {
        return Err(
            ".env names no database: it has no DATABASE_URL, DB_URL or DB_CONNECTION".to_owned(),
        );
    };
    let engine = match connection.to_ascii_lowercase().as_str() {
        "pgsql" | "postgres" | "postgresql" => FillEngine::Postgres,
        "mysql" | "mariadb" => FillEngine::Mysql,
        "sqlite" => FillEngine::Sqlite,
        _ => {
            return Err(
                "DB_CONNECTION is no engine Querion opens; pgsql, mysql, mariadb and sqlite are"
                    .to_owned(),
            );
        }
    };
    let mut fill = Fill {
        engine: Some(engine),
        ..Fill::default()
    };
    if engine == FillEngine::Sqlite {
        fill.path = Some(
            vars.text("DB_DATABASE")
                .unwrap_or_else(|| LARAVEL_SQLITE.to_owned()),
        );
        return Ok(fill);
    }
    fill.host = vars.text("DB_HOST");
    if engine == FillEngine::Mysql {
        fill.socket = vars.text("DB_SOCKET");
    }
    if let Some(port) = vars.get("DB_PORT").filter(|port| !port.is_empty()) {
        match port.trim().parse::<u16>() {
            Ok(port) if port > 0 => fill.port = Some(port.to_string()),
            _ => return Err("DB_PORT is not a port".to_owned()),
        }
    }
    fill.database = vars.text("DB_DATABASE");
    fill.user = vars.text("DB_USERNAME");
    fill.password = vars
        .get("DB_PASSWORD")
        .filter(|password| !password.is_empty())
        .map(|password| Zeroizing::new(password.to_owned()));
    Ok(fill)
}

/// Every `NAME=value` of the file; a line that is none is skipped.
fn read(text: &str) -> Result<Vars, String> {
    let mut vars = Vars(Vec::new());
    let mut rest = text;
    let mut line = 1;
    while !rest.is_empty() {
        let (entry, after, lines) = next_entry(rest, line, &vars)?;
        if let Some(entry) = entry {
            vars.0.push(entry);
        }
        rest = after;
        line += lines;
    }
    Ok(vars)
}

type Entry = (String, Zeroizing<String>);

/// The entry starting `text`, the text after it and the lines it took.
fn next_entry<'a>(
    text: &'a str,
    line: usize,
    vars: &Vars,
) -> Result<(Option<Entry>, &'a str, usize), String> {
    let end = text.find('\n').map_or(text.len(), |at| at + 1);
    let head = text[..end].trim_start();
    let head = head.strip_prefix("export ").map_or(head, str::trim_start);
    let Some((name, value)) = head.split_once('=') else {
        return Ok((None, &text[end..], 1));
    };
    let name = name.trim();
    if !is_name(name) {
        return Ok((None, &text[end..], 1));
    }
    let start = end - value.len();
    let value = text[start..].trim_start_matches([' ', '\t']);
    let at = text.len() - value.len();
    if let Some(quote @ ('\'' | '"')) = value.chars().next() {
        let (parsed, used) = quoted(&value[1..], quote, vars)
            .ok_or_else(|| format!(".env line {line}: a quote is not closed"))?;
        let close = at + 1 + used;
        let end = text[close..]
            .find('\n')
            .map_or(text.len(), |at| close + at + 1);
        let lines = text[..end].matches('\n').count().max(1);
        return Ok((Some((name.to_owned(), parsed)), &text[end..], lines));
    }
    let raw = text[at..end].trim_end_matches(['\n', '\r']);
    let raw = cut_comment(raw).trim_end();
    Ok((
        Some((name.to_owned(), substitute(raw, vars))),
        &text[end..],
        1,
    ))
}

fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.'))
}

/// An unquoted value up to a `#` after a blank.
fn cut_comment(raw: &str) -> &str {
    if raw.starts_with('#') {
        return "";
    }
    raw.char_indices()
        .zip(raw.chars().skip(1))
        .find(|((_, c), next)| c.is_whitespace() && *next == '#')
        .map_or(raw, |((at, _), _)| &raw[..at])
}

/// The value of a quoted text after its opening `quote`, and the bytes
/// up to and with its closing one; `None` when it is not closed.
fn quoted(text: &str, quote: char, vars: &Vars) -> Option<(Zeroizing<String>, usize)> {
    if quote == '\'' {
        let close = text.find('\'')?;
        return Some((Zeroizing::new(text[..close].to_owned()), close + 1));
    }
    let mut value = Zeroizing::new(String::with_capacity(text.len()));
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let tail = &text[at..];
        match c {
            '"' => return Some((value, at + 1)),
            '\\' => {
                let escaped = tail[1..].chars().next()?;
                match escaped {
                    'n' => value.push('\n'),
                    'r' => value.push('\r'),
                    't' => value.push('\t'),
                    'f' => value.push('\u{c}'),
                    'v' => value.push('\u{b}'),
                    '$' | '"' | '\\' => value.push(escaped),
                    other => {
                        value.push('\\');
                        value.push(other);
                    }
                }
                at += 1 + escaped.len_utf8();
            }
            '$' => at += variable(tail, vars, &mut value),
            c => {
                value.push(c);
                at += c.len_utf8();
            }
        }
    }
    None
}

/// At a `$` of `tail`: the value of `${NAME}` pushed when `NAME` is
/// before it in the file, else the text as written; the bytes taken.
fn variable(tail: &str, vars: &Vars, value: &mut String) -> usize {
    if let Some(inner) = tail.strip_prefix("${")
        && let Some(close) = inner.find('}')
        && is_name(&inner[..close])
    {
        match vars.get(&inner[..close]) {
            Some(found) => value.push_str(found),
            None => value.push_str(&tail[..close + 3]),
        }
        return close + 3;
    }
    value.push('$');
    1
}

/// An unquoted value with `${NAME}` replaced as `variable` does; `\$`
/// is a `$`.
fn substitute(raw: &str, vars: &Vars) -> Zeroizing<String> {
    let mut value = Zeroizing::new(String::with_capacity(raw.len()));
    let mut at = 0;
    while let Some(found) = raw[at..].find(['$', '\\']) {
        value.push_str(&raw[at..at + found]);
        at += found;
        let tail = &raw[at..];
        if tail.starts_with("\\$") {
            value.push('$');
            at += 2;
        } else if tail.starts_with('$') {
            at += variable(tail, vars, &mut value);
        } else {
            value.push('\\');
            at += 1;
        }
    }
    value.push_str(&raw[at..]);
    value
}

#[cfg(test)]
#[path = "dotenv_tests.rs"]
mod tests;
