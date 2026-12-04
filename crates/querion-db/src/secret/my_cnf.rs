//! The password in `~/.my.cnf`, by the rules of the `mysql` client.

use super::Password;

/// The line, from 1, the `mysql` client would refuse the file for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BadLine(pub(super) usize);

/// The last `password` of the groups `client` and `mysql`.
pub(super) fn password(file: &[u8]) -> Result<Option<Password>, BadLine> {
    let mut found = None;
    let mut group: Option<&[u8]> = None;
    for (n, line) in file.split(|&byte| byte == b'\n').enumerate() {
        let line = trim(line);
        match line.first() {
            None | Some(b'#' | b';' | b'!') => continue,
            Some(b'[') => {
                let end = line.iter().position(|&byte| byte == b']');
                group = Some(trim_end(&line[1..end.ok_or(BadLine(n + 1))?]));
                continue;
            }
            Some(_) => {}
        }
        let group = group.ok_or(BadLine(n + 1))?;
        if group != b"client" && group != b"mysql" {
            continue;
        }
        let line = before_comment(line);
        let equals = line.iter().position(|&byte| byte == b'=');
        let (name, value) = line.split_at(equals.unwrap_or(line.len()));
        if trim(name) == b"password" {
            found = value.split_first().map(|(_, value)| unquote(trim(value)));
        }
    }
    Ok(found)
}

const fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t'..=b'\r')
}

fn trim(text: &[u8]) -> &[u8] {
    let start = text.iter().take_while(|&&byte| is_space(byte)).count();
    trim_end(&text[start..])
}

fn trim_end(text: &[u8]) -> &[u8] {
    let end = text
        .iter()
        .rev()
        .take_while(|&&byte| is_space(byte))
        .count();
    &text[..text.len() - end]
}

/// The line up to a `#` outside quotes.
fn before_comment(line: &[u8]) -> &[u8] {
    let mut quote = None;
    let mut escaped = false;
    for (at, &byte) in line.iter().enumerate() {
        if matches!(byte, b'\'' | b'"') && !escaped {
            quote = match quote {
                None => Some(byte),
                Some(open) if open == byte => None,
                open => open,
            };
        }
        if quote.is_none() && byte == b'#' {
            return &line[..at];
        }
        escaped = quote.is_some() && byte == b'\\' && !escaped;
    }
    line
}

fn unquote(value: &[u8]) -> Password {
    let inner = match value {
        [first @ (b'\'' | b'"'), inner @ .., last] if first == last => inner,
        value => value,
    };
    let mut password = Password::with_capacity(inner.len());
    let mut bytes = inner.iter().copied();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            password.push(byte);
            continue;
        }
        match bytes.next() {
            None => password.push(b'\\'),
            Some(b'n') => password.push(b'\n'),
            Some(b't') => password.push(b'\t'),
            Some(b'r') => password.push(b'\r'),
            Some(b'b') => password.push(0x08),
            Some(b's') => password.push(b' '),
            Some(byte @ (b'"' | b'\'' | b'\\')) => password.push(byte),
            Some(byte) => {
                password.push(b'\\');
                password.push(byte);
            }
        }
    }
    password
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn found(file: &str) -> Option<String> {
        password(file.as_bytes())
            .unwrap_or_else(|err| panic!("{err:?}"))
            .map(|p| p.text())
    }

    fn value(value: &str) -> Option<String> {
        found(&format!("[client]\npassword={value}\n"))
    }

    #[test]
    fn only_the_client_and_mysql_groups_count() {
        let file = "[mysqld]\npassword=server\n[client]\nuser=me\npassword = one\n\
                    [mysqldump]\npassword=dump\n";
        assert_eq!(found(file).as_deref(), Some("one"));
        assert_eq!(found("[mysql]\npassword=p").as_deref(), Some("p"));
        assert_eq!(found("[ client ]\r\n password\t=\tp \r\n").as_deref(), None);
        assert_eq!(
            found("[client ]\r\n password\t=\tp \r\n").as_deref(),
            Some("p")
        );
        assert_eq!(found("[clients]\npassword=p"), None);
        assert_eq!(found(""), None);
    }

    #[test]
    fn the_last_password_wins() {
        let file = "[mysql]\npassword=a\n[client]\npassword=b\npasswords=c\n";
        assert_eq!(found(file).as_deref(), Some("b"));
        assert_eq!(found("[client]\npassword=a\npassword\n"), None);
    }

    #[test]
    fn comments_are_cut_outside_quotes() {
        assert_eq!(value("a#b").as_deref(), Some("a"));
        assert_eq!(value("a;b").as_deref(), Some("a;b"));
        assert_eq!(value("'a#b'").as_deref(), Some("a#b"));
        assert_eq!(value("\"a'#b\" # c").as_deref(), Some("a'#b"));
        assert_eq!(value("\"a\\\"#b\" # c").as_deref(), Some("a\"#b"));
        let file = "# [x\n;password=c\n\n[client]\n# password=a\n  ; password=b\n!include /x\n";
        assert_eq!(found(file), None);
    }

    #[test]
    fn quotes_and_escapes_are_those_of_the_client() {
        assert_eq!(value("").as_deref(), Some(""));
        assert_eq!(value("' a '").as_deref(), Some(" a "));
        assert_eq!(value("\"a'").as_deref(), Some("\"a'"));
        assert_eq!(value("'").as_deref(), Some("'"));
        assert_eq!(value("''").as_deref(), Some(""));
        assert_eq!(value("a=b").as_deref(), Some("a=b"));
        assert_eq!(
            value(r"\n\t\r\b\s\\\'\x\").as_deref(),
            Some("\n\t\r\u{8} \\'\\x\\")
        );
    }

    #[test]
    fn what_the_client_refuses_is_refused() {
        assert_eq!(password(b"\npassword=a\n").err(), Some(BadLine(2)));
        assert_eq!(password(b"[client\npassword=a\n").err(), Some(BadLine(1)));
    }

    proptest! {
        #[test]
        fn random_bytes_never_panic(
            file in proptest::collection::vec(prop_oneof![
                any::<u8>(),
                proptest::sample::select(&b"[]=#;'\"\\\n! "[..]),
            ], 0..200),
        ) {
            let _ = password(&file);
            let mut file = file;
            file.splice(..0, *b"[client]\npassword=");
            let _ = password(&file);
        }
    }
}
