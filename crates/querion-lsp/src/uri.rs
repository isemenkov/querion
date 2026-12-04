use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

const PREFIX: &str = "file://";

/// The `file` URI of an absolute path (RFC 8089), every byte outside the
/// RFC 3986 unreserved set and `/` percent-encoded; `None` for a relative
/// path.
#[must_use]
pub fn uri_from_path(path: &Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let mut uri = String::from(PREFIX);
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            uri.push(char::from(byte));
        } else {
            uri.push('%');
            uri.push(hex(byte >> 4));
            uri.push(hex(byte & 0xf));
        }
    }
    Some(uri)
}

/// The path of a `file` URI with an empty or `localhost` authority and an
/// absolute path; `None` for other schemes, hosts, a query or a bad
/// percent escape. The scheme and host compare without case.
#[must_use]
pub fn path_from_uri(uri: &str) -> Option<PathBuf> {
    let scheme = uri.get(..PREFIX.len())?;
    if !scheme.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let rest = &uri[PREFIX.len()..];
    let slash = rest.find('/')?;
    let host = &rest[..slash];
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return None;
    }
    let path = &rest[slash..];
    let path = path.split_once('#').map_or(path, |(path, _)| path);
    if path.contains('?') {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut iter = path.bytes();
    while let Some(byte) = iter.next() {
        if byte == b'%' {
            let high = unhex(iter.next()?)?;
            let low = unhex(iter.next()?)?;
            bytes.push(high << 4 | low);
        } else {
            bytes.push(byte);
        }
    }
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

fn hex(nibble: u8) -> char {
    char::from(b"0123456789ABCDEF"[usize::from(nibble)])
}

const fn unhex(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn uri(path: &str) -> Option<String> {
        uri_from_path(Path::new(path))
    }

    fn path(uri: &str) -> Option<PathBuf> {
        path_from_uri(uri)
    }

    #[test]
    fn paths_become_encoded_uris() {
        assert_eq!(uri("/a/b.rs"), Some("file:///a/b.rs".to_owned()));
        assert_eq!(
            uri("/a b/100%/#x?.rs"),
            Some("file:///a%20b/100%25/%23x%3F.rs".to_owned())
        );
        assert_eq!(uri("/é/~_-."), Some("file:///%C3%A9/~_-.".to_owned()));
        assert_eq!(uri("/"), Some("file:///".to_owned()));
        assert_eq!(uri("a/b"), None);
        assert_eq!(uri(""), None);
    }

    #[test]
    fn uris_become_paths() {
        assert_eq!(path("file:///a/b.rs"), Some(PathBuf::from("/a/b.rs")));
        assert_eq!(path("file:///a%20b/%c3%a9"), Some(PathBuf::from("/a b/é")));
        assert_eq!(path("FILE://localhost/x"), Some(PathBuf::from("/x")));
        assert_eq!(path("file:///x#frag"), Some(PathBuf::from("/x")));
        assert_eq!(path("file:///a b"), Some(PathBuf::from("/a b")));
        assert_eq!(path("file://host/x"), None);
        assert_eq!(path("file:x"), None);
        assert_eq!(path("file://"), None);
        assert_eq!(path("http:///x"), None);
        assert_eq!(path("untitled:1"), None);
        assert_eq!(path("file:///x?q"), None);
        assert_eq!(path("file:///%2"), None);
        assert_eq!(path("file:///%zz"), None);
        assert_eq!(path(""), None);
    }

    #[test]
    fn non_utf8_bytes_round_trip() {
        let raw = PathBuf::from(OsString::from_vec(b"/a\xff\x80".to_vec()));
        let Some(encoded) = uri_from_path(&raw) else {
            panic!("no uri");
        };
        assert_eq!(encoded, "file:///a%FF%80");
        assert_eq!(path_from_uri(&encoded), Some(raw));
    }

    proptest! {
        #[test]
        fn absolute_paths_round_trip(parts in proptest::collection::vec("[a-zé #%?&:@ä😀.]{1,8}", 0..5)) {
            let path = PathBuf::from(format!("/{}", parts.join("/")));
            let encoded = uri_from_path(&path);
            prop_assert!(encoded.is_some());
            let encoded = encoded.unwrap_or_default();
            prop_assert!(encoded.bytes().all(|b| b.is_ascii_graphic()));
            prop_assert_eq!(path_from_uri(&encoded), Some(path));
        }
    }
}
