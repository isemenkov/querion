use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

/// Reads object names from stdin, one per line, and answers each with
/// its id, type and size, or that it is missing.
///
/// Not `--batch --filters`: in batch mode the header gives the size
/// before filtering while the bytes after it are filtered, so the stream
/// cannot be split, and the object name ends at the first space.
pub const CHECK_ARGS: &[&str] = &["cat-file", "--batch-check"];

/// Bytes looked at for a NUL, as when opening a file.
pub const TEXT_HEAD: usize = 8 * 1024;

const BOM: &[u8] = b"\xEF\xBB\xBF";
const LFS_POINTER: &[u8] = b"version https://git-lfs";

/// A hex object id, SHA-1 or SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId(String);

impl ObjectId {
    /// `None` unless `hex` is 40 or 64 lower-case hex digits.
    #[must_use]
    pub fn parse(hex: &str) -> Option<Self> {
        let valid = matches!(hex.len(), 40 | 64)
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        valid.then(|| Self(hex.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Which version of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rev {
    /// The commit checked out.
    Head,
    /// Stage 0 of the index: what is staged, absent while conflicted.
    Index,
}

/// The batch-check input line for `path` at `rev`, `path` relative to the
/// work tree root; `None` for a path one line cannot carry (a line
/// break or carriage return in it) or one that is not plainly relative.
#[must_use]
pub fn check_line(rev: Rev, path: &Path) -> Option<Vec<u8>> {
    let plain = path
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    let bytes = path.as_os_str().as_bytes();
    if !plain || bytes.is_empty() || bytes.iter().any(|&byte| matches!(byte, b'\n' | b'\r')) {
        return None;
    }
    let prefix: &[u8] = match rev {
        Rev::Head => b"HEAD:",
        Rev::Index => b":0:",
    };
    let mut line = Vec::with_capacity(prefix.len() + bytes.len() + 1);
    line.extend_from_slice(prefix);
    line.extend_from_slice(bytes);
    line.push(b'\n');
    Some(line)
}

/// The batch-check input line for the object `oid`.
#[must_use]
pub fn oid_line(oid: &ObjectId) -> Vec<u8> {
    let mut line = oid.as_str().as_bytes().to_vec();
    line.push(b'\n');
    line
}

/// One batch-check answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// `size` is the stored size, before any filter.
    Blob { oid: ObjectId, size: u64 },
    /// A tree, a commit (a submodule) or a tag.
    NotBlob,
    /// Missing or ambiguous: untracked, a new file, no commit yet, or a
    /// conflict for the index.
    Missing,
}

/// The `count` answers in batch-check's stdout, in input order; `None`
/// when it holds anything else.
#[must_use]
pub fn parse_check(out: &[u8], count: usize) -> Option<Vec<Check>> {
    let mut answers = Vec::with_capacity(count);
    let mut rest = out;
    while !rest.is_empty() {
        let end = rest.iter().position(|&byte| byte == b'\n')?;
        answers.push(check(&rest[..end])?);
        rest = &rest[end + 1..];
    }
    (answers.len() == count).then_some(answers)
}

fn check(line: &[u8]) -> Option<Check> {
    if let Some(found) = found(line) {
        return Some(found);
    }
    let gone = line.ends_with(b" missing") || line.ends_with(b" ambiguous");
    gone.then_some(Check::Missing)
}

fn found(line: &[u8]) -> Option<Check> {
    let line = std::str::from_utf8(line).ok()?;
    let mut fields = line.split(' ');
    let (oid, kind, size) = (fields.next()?, fields.next()?, fields.next()?);
    if fields.next().is_some() {
        return None;
    }
    let oid = ObjectId::parse(oid)?;
    let size = size.parse().ok()?;
    match kind {
        "blob" => Some(Check::Blob { oid, size }),
        "tree" | "commit" | "tag" => Some(Check::NotBlob),
        _ => None,
    }
}

/// Writes the blob `oid` to stdout as a checkout would write it at
/// `path`: end-of-line conversion, `ident` and smudge filters applied.
#[must_use]
pub fn read_args(oid: &ObjectId, path: &Path) -> Vec<OsString> {
    let mut path_arg = OsString::from("--path=");
    path_arg.push(path.as_os_str());
    vec![
        OsString::from("cat-file"),
        OsString::from("--filters"),
        path_arg,
        OsStr::new(oid.as_str()).to_os_string(),
    ]
}

/// The text of a blob as read, without a byte order mark, by the rules of
/// opening a file; `None` for one that would open read-only (a NUL in the
/// head, invalid UTF-8) and for a Git LFS pointer.
#[must_use]
pub fn text(bytes: &[u8]) -> Option<&str> {
    let bytes = bytes.strip_prefix(BOM).unwrap_or(bytes);
    let head = &bytes[..bytes.len().min(TEXT_HEAD)];
    if head.contains(&0) || bytes.starts_with(LFS_POINTER) {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use std::fmt::Write as _;

    use proptest::prelude::*;

    use super::*;

    const OID: &str = "422c2b7ab3b3c668038da977e4e93a5fc623169c";

    fn oid() -> ObjectId {
        ObjectId::parse(OID).unwrap_or_else(|| panic!("{OID}"))
    }

    #[test]
    fn object_ids_are_hex_of_either_length() {
        assert_eq!(
            ObjectId::parse(OID).map(|oid| oid.to_string()),
            Some(OID.to_owned())
        );
        assert!(ObjectId::parse(&"a".repeat(64)).is_some());
        for bad in ["", "abc", &"A".repeat(40), &"g".repeat(40), &"a".repeat(41)] {
            assert_eq!(ObjectId::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn lines_name_head_and_stage_zero() {
        assert_eq!(
            check_line(Rev::Head, Path::new("d/a b.rs")),
            Some(b"HEAD:d/a b.rs\n".to_vec())
        );
        assert_eq!(
            check_line(Rev::Index, Path::new("x")),
            Some(b":0:x\n".to_vec())
        );
    }

    #[test]
    fn paths_one_line_cannot_carry_get_none() {
        for path in ["", "a\nb", "a\r", "/a", "../a", "./a", "a/../b"] {
            assert_eq!(check_line(Rev::Head, Path::new(path)), None, "{path:?}");
        }
    }

    #[test]
    fn an_object_line_is_its_id() {
        assert_eq!(oid_line(&oid()), format!("{OID}\n").into_bytes());
    }

    #[test]
    fn answers_come_in_order() {
        let out = format!(
            "{OID} blob 4\nHEAD:a b missing\n{OID} tree 29\n:0:x ambiguous\n{OID} commit 200\n{OID} blob 0\n"
        );
        assert_eq!(
            parse_check(out.as_bytes(), 6),
            Some(vec![
                Check::Blob {
                    oid: oid(),
                    size: 4
                },
                Check::Missing,
                Check::NotBlob,
                Check::Missing,
                Check::NotBlob,
                Check::Blob {
                    oid: oid(),
                    size: 0
                },
            ])
        );
    }

    #[test]
    fn a_path_that_looks_like_an_answer_is_still_missing() {
        let out = format!("HEAD:{OID} blob 4 missing\n");
        assert_eq!(parse_check(out.as_bytes(), 1), Some(vec![Check::Missing]));
    }

    #[test]
    fn odd_answers_give_none() {
        let odd = [
            format!("{OID} blob 4"),
            format!("{OID} blob 4\n"),
            format!("{OID} blob x\n"),
            format!("{OID} blob\n"),
            format!("{OID} blob 4 more\n"),
            format!("{OID} weird 4\n"),
            "fatal: bad\n".to_owned(),
        ];
        let counts = [1, 2, 1, 1, 1, 1, 1];
        for (out, count) in odd.iter().zip(counts) {
            assert_eq!(parse_check(out.as_bytes(), count), None, "{out:?}");
        }
        assert_eq!(parse_check(b"", 0), Some(Vec::new()));
    }

    #[test]
    fn reads_name_the_path_for_filters() {
        let args = read_args(&oid(), &PathBuf::from("d/a b.rs"));
        assert_eq!(args, ["cat-file", "--filters", "--path=d/a b.rs", OID]);
    }

    #[test]
    fn text_follows_the_open_rules() {
        assert_eq!(text(b"a\nb\n"), Some("a\nb\n"));
        assert_eq!(text(b""), Some(""));
        assert_eq!(text(b"\xEF\xBB\xBFa\r\n"), Some("a\r\n"));
        assert_eq!(text(b"a\0b"), None);
        assert_eq!(text(b"a\xffb"), None);
        assert_eq!(
            text(b"version https://git-lfs.github.com/spec/v1\noid sha256:ab\nsize 3\n"),
            None
        );
        let mut late_nul = vec![b'a'; TEXT_HEAD];
        late_nul.push(0);
        assert_eq!(text(&late_nul).map(str::len), Some(TEXT_HEAD + 1));
        let mut early_nul = vec![b'a'; TEXT_HEAD - 1];
        early_nul.push(0);
        assert_eq!(text(&early_nul), None);
    }

    fn answer() -> impl Strategy<Value = Check> {
        prop_oneof![
            (any::<[u8; 20]>(), any::<u64>()).prop_map(|(bytes, size)| {
                let hex = bytes.iter().fold(String::new(), |mut hex, byte| {
                    let _ = write!(hex, "{byte:02x}");
                    hex
                });
                Check::Blob {
                    oid: ObjectId::parse(&hex).unwrap_or_else(|| panic!("{hex}")),
                    size,
                }
            }),
            Just(Check::NotBlob),
            Just(Check::Missing),
        ]
    }

    fn render(answer: &Check, name: &str) -> String {
        match answer {
            Check::Blob { oid, size } => format!("{oid} blob {size}\n"),
            Check::NotBlob => format!("{OID} tree 7\n"),
            Check::Missing => format!("HEAD:{name} missing\n"),
        }
    }

    proptest! {
        #[test]
        fn rendered_answers_parse_back(
            answers in proptest::collection::vec(answer(), 0..20),
            name in "[^\n]{0,30}",
        ) {
            let out: String = answers.iter().map(|answer| render(answer, &name)).collect();
            prop_assert_eq!(parse_check(out.as_bytes(), answers.len()), Some(answers));
        }

        #[test]
        fn utf8_without_nul_is_its_own_text(body in "[^\u{0}\u{feff}]{0,200}") {
            let lfs = body.as_bytes().starts_with(LFS_POINTER);
            prop_assert_eq!(text(body.as_bytes()), (!lfs).then_some(body.as_str()));
        }

        #[test]
        fn any_bytes_give_text_only_when_valid(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
            if let Some(found) = text(&bytes) {
                prop_assert!(bytes.ends_with(found.as_bytes()));
                prop_assert!(!found.as_bytes()[..found.len().min(TEXT_HEAD)].contains(&0));
            }
        }
    }
}
