//! Paths as printable ASCII: every byte outside `0x20..=0x7E` and `%` as
//! `%XX`, so non-UTF-8 paths survive text files exactly.

use std::error::Error;
use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// Why encoded text is no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathTextError {
    BadEscape,
    Empty,
}

impl fmt::Display for PathTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadEscape => f.write_str("bad escape in the path"),
            Self::Empty => f.write_str("empty path"),
        }
    }
}

impl Error for PathTextError {}

/// The path's bytes encoded; a lone `-` too, as `%2D`, so `-` can stand
/// for no path.
#[must_use]
pub fn encode(path: &Path) -> String {
    let bytes = path.as_os_str().as_bytes();
    if bytes == b"-" {
        return "%2D".to_owned();
    }
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        if (0x20..=0x7E).contains(&byte) && byte != b'%' {
            out.push(char::from(byte));
        } else {
            write!(out, "%{byte:02X}").ok();
        }
    }
    out
}

/// # Errors
///
/// `BadEscape` for a `%` not followed by two hex digits, `Empty` when
/// nothing is left.
pub fn decode(encoded: &[u8]) -> Result<PathBuf, PathTextError> {
    let hex = |byte: u8| {
        char::from(byte)
            .to_digit(16)
            .and_then(|digit| u8::try_from(digit).ok())
    };
    let mut out = Vec::with_capacity(encoded.len());
    let mut bytes = encoded.iter().copied();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let high = bytes.next().and_then(hex);
        let low = bytes.next().and_then(hex);
        match (high, low) {
            (Some(high), Some(low)) => out.push(high * 16 + low),
            _ => return Err(PathTextError::BadEscape),
        }
    }
    if out.is_empty() {
        return Err(PathTextError::Empty);
    }
    Ok(PathBuf::from(OsString::from_vec(out)))
}

/// For `#[serde(with = "path_text::serde")]` on a `PathBuf`.
pub mod serde {
    use std::path::{Path, PathBuf};

    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    /// # Errors
    ///
    /// The serializer's own.
    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&super::encode(path))
    }

    /// # Errors
    ///
    /// Not a string, or not an encoded path.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        let text = String::deserialize(deserializer)?;
        super::decode(text.as_bytes()).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn path(bytes: &[u8]) -> PathBuf {
        PathBuf::from(OsString::from_vec(bytes.to_vec()))
    }

    #[test]
    fn printable_ascii_stays_and_the_rest_is_escaped() {
        assert_eq!(encode(Path::new("/t/a b.txt")), "/t/a b.txt");
        assert_eq!(encode(Path::new("/t/100%")), "/t/100%25");
        assert_eq!(encode(Path::new("/t/é")), "/t/%C3%A9");
        assert_eq!(encode(&path(b"/t/\xff\n")), "/t/%FF%0A");
        assert_eq!(encode(Path::new("-")), "%2D");
        assert_eq!(encode(Path::new("/-")), "/-");
    }

    #[test]
    fn decode_takes_either_case_and_rejects_bad_escapes() {
        assert_eq!(decode(b"/t/%c3%A9"), Ok(path("/t/é".as_bytes())));
        assert_eq!(decode(b"%2D"), Ok(path(b"-")));
        assert_eq!(decode(b"/t/%4"), Err(PathTextError::BadEscape));
        assert_eq!(decode(b"/t/%zz"), Err(PathTextError::BadEscape));
        assert_eq!(decode(b"/t/%"), Err(PathTextError::BadEscape));
        assert_eq!(decode(b""), Err(PathTextError::Empty));
    }

    #[derive(Debug, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
    struct Wrapped {
        #[serde(with = "super::serde")]
        path: PathBuf,
    }

    #[test]
    fn json_refuses_what_is_no_path() {
        for bad in [r#"{"path":""}"#, r#"{"path":"%x1"}"#, r#"{"path":3}"#] {
            assert!(serde_json::from_str::<Wrapped>(bad).is_err(), "{bad}");
        }
    }

    proptest! {
        #[test]
        fn any_path_round_trips(bytes in prop::collection::vec(any::<u8>(), 1..64)) {
            let original = path(&bytes);
            let encoded = encode(&original);
            prop_assert!(encoded.bytes().all(|b| (0x20..=0x7E).contains(&b)));
            prop_assert_eq!(decode(encoded.as_bytes()), Ok(original.clone()));
            let json = serde_json::to_string(&Wrapped { path: original.clone() });
            let json = json.map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert!(json.is_ascii());
            let back: Wrapped = serde_json::from_str(&json)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(back.path, original);
        }
    }
}
