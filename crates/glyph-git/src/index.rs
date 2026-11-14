use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::blob::ObjectId;

/// Mode of a new index entry for a plain file.
pub const MODE_FILE: &str = "100644";
/// Mode of a new index entry for an executable file.
pub const MODE_EXECUTABLE: &str = "100755";

/// The index entries of `path`, NUL terminated.
#[must_use]
pub fn entries_args(path: &Path) -> Vec<OsString> {
    vec![
        OsString::from("ls-files"),
        OsString::from("-s"),
        OsString::from("-z"),
        OsString::from("--"),
        path.as_os_str().to_os_string(),
    ]
}

/// One index entry: its mode, blob and stage, 0 unless conflicted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub mode: String,
    pub oid: ObjectId,
    pub stage: u8,
}

/// The entries of exactly `path` in the entries output, in order;
/// `None` when it holds anything else.
#[must_use]
pub fn parse_entries(out: &[u8], path: &Path) -> Option<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut rest = out;
    while !rest.is_empty() {
        let end = rest.iter().position(|&byte| byte == 0)?;
        let record = &rest[..end];
        rest = &rest[end + 1..];
        let tab = record.iter().position(|&byte| byte == b'\t')?;
        let (head, name) = (&record[..tab], &record[tab + 1..]);
        let head = std::str::from_utf8(head).ok()?;
        let mut fields = head.split(' ');
        let (mode, oid, stage) = (fields.next()?, fields.next()?, fields.next()?);
        let plain = fields.next().is_none()
            && mode.len() == 6
            && mode.bytes().all(|byte| matches!(byte, b'0'..=b'7'));
        if !plain {
            return None;
        }
        let oid = ObjectId::parse(oid)?;
        let stage = match stage {
            "0" => 0,
            "1" => 1,
            "2" => 2,
            "3" => 3,
            _ => return None,
        };
        if name == path.as_os_str().as_bytes() {
            entries.push(Entry {
                mode: mode.to_owned(),
                oid,
                stage,
            });
        }
    }
    Some(entries)
}

/// Writes stdin as a blob, cleaned as `git add` would clean the file at
/// `path`, and prints its id.
#[must_use]
pub fn hash_args(path: &Path) -> Vec<OsString> {
    let mut path_arg = OsString::from("--path=");
    path_arg.push(path.as_os_str());
    vec![
        OsString::from("hash-object"),
        OsString::from("-w"),
        OsString::from("--stdin"),
        path_arg,
    ]
}

/// The id `hash-object` printed; `None` for anything else.
#[must_use]
pub fn parse_hash(out: &[u8]) -> Option<ObjectId> {
    let line = out.strip_suffix(b"\n")?;
    ObjectId::parse(std::str::from_utf8(line).ok()?)
}

/// Points the index entry of `path` at blob `oid` with `mode`, adding
/// the entry when there is none.
#[must_use]
pub fn update_args(mode: &str, oid: &ObjectId, path: &Path) -> Vec<OsString> {
    let mut info = OsString::from(format!("{mode},{oid},"));
    info.push(path.as_os_str());
    vec![
        OsString::from("update-index"),
        OsString::from("--add"),
        OsString::from("--cacheinfo"),
        info,
    ]
}

/// Drops the index entry of `path`, keeping the file.
#[must_use]
pub fn remove_args(path: &Path) -> Vec<OsString> {
    vec![
        OsString::from("update-index"),
        OsString::from("--force-remove"),
        OsString::from("--"),
        path.as_os_str().to_os_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "422c2b7ab3b3c668038da977e4e93a5fc623169c";

    fn oid() -> ObjectId {
        ObjectId::parse(OID).unwrap_or_else(|| panic!("{OID}"))
    }

    #[test]
    fn args_name_the_path() {
        let path = Path::new("d/a b,c.rs");
        assert_eq!(
            entries_args(path),
            ["ls-files", "-s", "-z", "--", "d/a b,c.rs"]
        );
        assert_eq!(
            hash_args(path),
            ["hash-object", "-w", "--stdin", "--path=d/a b,c.rs"]
        );
        assert_eq!(
            update_args(MODE_EXECUTABLE, &oid(), path),
            [
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("100755,{OID},d/a b,c.rs")
            ]
        );
        assert_eq!(
            remove_args(path),
            ["update-index", "--force-remove", "--", "d/a b,c.rs"]
        );
    }

    #[test]
    fn entries_of_the_path_alone_are_kept() {
        let out = format!(
            "100644 {OID} 0\ta.rs\0100755 {OID} 0\ta.rs/x\0100644 {OID} 1\tb\0100644 {OID} 2\tb\0"
        );
        assert_eq!(
            parse_entries(out.as_bytes(), Path::new("a.rs")),
            Some(vec![Entry {
                mode: "100644".to_owned(),
                oid: oid(),
                stage: 0
            }])
        );
        let stages = parse_entries(out.as_bytes(), Path::new("b"))
            .unwrap_or_default()
            .iter()
            .map(|entry| entry.stage)
            .collect::<Vec<_>>();
        assert_eq!(stages, [1, 2]);
        assert_eq!(parse_entries(b"", Path::new("a")), Some(Vec::new()));
    }

    #[test]
    fn odd_entries_give_none() {
        for out in [
            format!("100644 {OID} 0\ta"),
            format!("100644 {OID} 0 a\0"),
            format!("100644 {OID} 4\ta\0"),
            format!("10064 {OID} 0\ta\0"),
            format!("100648 {OID} 0\ta\0"),
            format!("100644 {OID} 0 x\ta\0"),
            "100644 abc 0\ta\0".to_owned(),
        ] {
            assert_eq!(
                parse_entries(out.as_bytes(), Path::new("a")),
                None,
                "{out:?}"
            );
        }
    }

    #[test]
    fn a_hash_is_one_id_line() {
        assert_eq!(parse_hash(format!("{OID}\n").as_bytes()), Some(oid()));
        assert_eq!(parse_hash(OID.as_bytes()), None);
        assert_eq!(parse_hash(b"fatal\n"), None);
    }
}
