//! `~/.pgpass`, by libpq's rules.

use super::Password;

/// The password of the first line for one of `hosts` and the rest.
pub(super) fn password(
    file: &[u8],
    hosts: &[&str],
    port: &str,
    database: &str,
    user: &str,
) -> Option<Password> {
    file.split(|&byte| byte == b'\n')
        .filter(|line| !line.starts_with(b"#"))
        .find_map(|line| {
            let line = &line[..line.len() - line.iter().rev().take_while(|&&b| b == b'\r').count()];
            let rest = hosts.iter().find_map(|host| after_field(line, host))?;
            let rest = after_field(rest, port)?;
            let rest = after_field(rest, database)?;
            Some(unescape(after_field(rest, user)?))
        })
}

/// What follows the line's first field when that is `*` or `value`.
fn after_field<'a>(line: &'a [u8], value: &str) -> Option<&'a [u8]> {
    if let Some(rest) = line.strip_prefix(b"*:") {
        return Some(rest);
    }
    let mut value = value.bytes();
    let mut rest = line;
    loop {
        let (&byte, after) = rest.split_first()?;
        if byte == b':' && value.len() == 0 {
            return Some(after);
        }
        let (byte, after) = if byte == b'\\' {
            let (&escaped, after) = after.split_first()?;
            (escaped, after)
        } else {
            (byte, after)
        };
        if value.next() != Some(byte) {
            return None;
        }
        rest = after;
    }
}

fn unescape(field: &[u8]) -> Password {
    let mut password = Password::with_capacity(field.len());
    let mut bytes = field.iter().copied().peekable();
    while let Some(byte) = bytes.next().filter(|&byte| byte != b':') {
        password.push(match byte {
            b'\\' => bytes.next().unwrap_or(b'\\'),
            byte => byte,
        });
    }
    password
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn found(file: &str, host: &str) -> Option<String> {
        password(file.as_bytes(), &[host], "5432", "shop", "me").map(|p| p.text())
    }

    #[test]
    fn the_first_line_that_matches_wins() {
        let file = "# db:5432:shop:me:comment\n\
                    other:5432:shop:me:a\n\
                    db:5433:shop:me:b\n\
                    db:5432:shops:me:c\n\
                    db:5432:shop:you:d\n\
                    db:5432:shop:me:e\n\
                    db:5432:shop:me:f\n";
        assert_eq!(found(file, "db").as_deref(), Some("e"));
        assert_eq!(found(file, "d"), None);
        assert_eq!(found(file, "dbx"), None);
    }

    #[test]
    fn any_field_may_be_a_star() {
        assert_eq!(found("*:*:*:*:p", "db").as_deref(), Some("p"));
        assert_eq!(found("db:*:shop:*:p", "db").as_deref(), Some("p"));
        assert_eq!(found("*b:*:*:*:p", "db"), None);
        assert_eq!(found("*:*:*:**:p", "db"), None);
    }

    #[test]
    fn colons_and_backslashes_are_escaped() {
        assert_eq!(
            found(r"\:\:1:5432:shop:me:a\:b\\c\d:rest", "::1").as_deref(),
            Some(r"a:b\cd")
        );
        assert_eq!(
            found(r"a\\b:5432:shop:me:p\", r"a\b").as_deref(),
            Some(r"p\")
        );
        assert_eq!(found(r"db\", "db"), None);
    }

    #[test]
    fn missing_fields_do_not_match() {
        for line in ["", "db", "db:5432", "db:5432:shop:me", "*:*:*:*", "::::"] {
            assert_eq!(found(line, "db"), None, "{line}");
        }
        assert_eq!(found("db:5432:shop:me:", "db").as_deref(), Some(""));
    }

    #[test]
    fn line_ends_are_no_part_of_the_password() {
        assert_eq!(
            found("x\r\ndb:5432:shop:me:p \r\r\n", "db").as_deref(),
            Some("p ")
        );
    }

    #[test]
    fn a_password_need_not_be_utf8() {
        let got = password(b"*:*:*:*:\xff\x00a", &["db"], "1", "d", "u");
        assert_eq!(got.as_ref().map(Password::bytes), Some(&b"\xff\x00a"[..]));
    }

    #[test]
    fn a_host_has_several_names() {
        let hosts = ["localhost", "/run/postgresql"];
        for file in ["localhost:*:*:*:p", "/run/postgresql:*:*:*:p"] {
            let got = password(file.as_bytes(), &hosts, "5432", "shop", "me");
            assert_eq!(got.map(|p| p.text()).as_deref(), Some("p"), "{file}");
        }
    }

    proptest! {
        #[test]
        fn random_bytes_never_panic(
            file in proptest::collection::vec(prop_oneof![
                any::<u8>(),
                proptest::sample::select(&b"*:\\\n\r#db"[..]),
            ], 0..200),
        ) {
            let _ = password(&file, &["db", ""], "5432", "shop", "me");
        }

        #[test]
        fn what_is_escaped_comes_back(secret in "[^\r\n\u{0}]{0,20}") {
            let escaped = secret.replace('\\', r"\\").replace(':', r"\:");
            let file = format!("db:5432:shop:me:{escaped}");
            prop_assert_eq!(found(&file, "db"), Some(secret));
        }
    }
}
