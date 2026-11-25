use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use crate::ObjectId;

const NUL: u8 = 0;
/// The mode of a submodule entry, whose object is a commit.
const MODE_GITLINK: &str = "160000";

/// `git diff-tree` of `id` against `parent`, or of a root commit against
/// the empty tree: per changed file a `--raw` record (modes, blobs,
/// status, paths), then per file a `--numstat` record, in the same
/// order, NUL-terminated; renames found.
#[must_use]
pub fn commit_files_args(id: &ObjectId, parent: Option<&ObjectId>) -> Vec<String> {
    let mut args: Vec<String> = [
        "diff-tree",
        "-r",
        "-z",
        "-M",
        "--raw",
        "--numstat",
        "--no-commit-id",
        "--no-ext-diff",
        "--no-textconv",
    ]
    .map(String::from)
    .to_vec();
    if parent.is_none() {
        args.push("--root".to_owned());
    }
    args.push("--end-of-options".to_owned());
    args.extend(parent.map(ObjectId::to_string));
    args.push(id.to_string());
    args
}

/// How a commit changed a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileChange {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    /// A file became a symlink, a submodule, or back.
    TypeChanged,
}

impl FileChange {
    /// The letter `git status` and `git diff --name-status` show.
    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Copied => 'C',
            Self::TypeChanged => 'T',
        }
    }
}

/// One version of a changed file: its blob, `None` for a submodule.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileSide {
    pub blob: Option<ObjectId>,
}

/// A file a commit changed against its parent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangedFile {
    pub change: FileChange,
    /// Relative to the root; the new path of a rename or copy.
    pub path: PathBuf,
    /// The path in the parent of a rename or copy.
    pub old: Option<PathBuf>,
    /// The file in the commit; `None` when deleted.
    pub new: Option<FileSide>,
    /// The file in the parent; `None` when added.
    pub before: Option<FileSide>,
    /// Lines added and deleted; `None` for a binary file.
    pub added: Option<u64>,
    pub deleted: Option<u64>,
}

impl ChangedFile {
    /// The path in the parent: the old path of a rename or copy.
    #[must_use]
    pub fn before_path(&self) -> &std::path::Path {
        self.old.as_deref().unwrap_or(&self.path)
    }
}

/// The files in `commit_files_args`' output, in its order; `None` when it
/// holds anything else.
#[must_use]
pub fn parse_commit_files(out: &[u8]) -> Option<Vec<ChangedFile>> {
    let mut parts = out.split(|&byte| byte == NUL).peekable();
    let mut files = Vec::new();
    while let Some(header) = parts.next_if(|part| part.first() == Some(&b':')) {
        let (change, before, new) = raw(header)?;
        let first = path(parts.next()?)?;
        let file = if matches!(change, FileChange::Renamed | FileChange::Copied) {
            ChangedFile {
                change,
                path: path(parts.next()?)?,
                old: Some(first),
                new,
                before,
                added: None,
                deleted: None,
            }
        } else {
            ChangedFile {
                change,
                path: first,
                old: None,
                new,
                before,
                added: None,
                deleted: None,
            }
        };
        files.push(file);
    }
    for file in &mut files {
        let record = parts.next()?;
        let mut columns = record.splitn(3, |&byte| byte == b'\t');
        let (added, deleted, rest) = (columns.next()?, columns.next()?, columns.next()?);
        let named = if rest.is_empty() {
            let (old, new) = (parts.next()?, parts.next()?);
            Some(old) == file.old.as_deref().map(|old| old.as_os_str().as_bytes())
                && new == file.path.as_os_str().as_bytes()
        } else {
            rest == file.path.as_os_str().as_bytes()
        };
        if !named {
            return None;
        }
        file.added = count(added);
        file.deleted = count(deleted);
    }
    match (parts.next(), parts.next()) {
        (None | Some(b""), None) => Some(files),
        _ => None,
    }
}

/// `:<old mode> <new mode> <old blob> <new blob> <status>[score]`.
fn raw(header: &[u8]) -> Option<(FileChange, Option<FileSide>, Option<FileSide>)> {
    let header = std::str::from_utf8(header.strip_prefix(b":")?).ok()?;
    let mut fields = header.split(' ');
    let (old_mode, new_mode) = (fields.next()?, fields.next()?);
    let (old_blob, new_blob) = (fields.next()?, fields.next()?);
    let status = fields.next()?;
    if fields.next().is_some() {
        return None;
    }
    let change = match status.as_bytes().first()? {
        b'A' => FileChange::Added,
        b'M' => FileChange::Modified,
        b'D' => FileChange::Deleted,
        b'R' => FileChange::Renamed,
        b'C' => FileChange::Copied,
        b'T' => FileChange::TypeChanged,
        _ => return None,
    };
    let side = |mode: &str, blob: &str, present: bool| -> Option<Option<FileSide>> {
        let oid = ObjectId::parse(blob)?;
        Some(present.then(|| FileSide {
            blob: (mode != MODE_GITLINK).then_some(oid),
        }))
    };
    let before = side(old_mode, old_blob, change != FileChange::Added)?;
    let new = side(new_mode, new_blob, change != FileChange::Deleted)?;
    Some((change, before, new))
}

fn path(bytes: &[u8]) -> Option<PathBuf> {
    (!bytes.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(bytes)))
}

fn count(field: &[u8]) -> Option<u64> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "5abd101ad1b642c3e35bd7cb9c93649d01c4b65d";
    const B: &str = "f795d0424397ee90d281d1b83d0cf18828665e49";
    const ZERO: &str = "0000000000000000000000000000000000000000";

    fn id(hex: &str) -> ObjectId {
        ObjectId::parse(hex).unwrap_or_else(|| panic!("{hex}"))
    }

    fn blob(hex: &str) -> FileSide {
        FileSide {
            blob: Some(id(hex)),
        }
    }

    fn sample() -> Vec<u8> {
        format!(
            ":100644 100644 {A} {B} M\0a b.txt\0\
             :000000 100644 {ZERO} {B} A\0added\0\
             :100644 000000 {A} {ZERO} D\0gone.png\0\
             :100644 120000 {A} {B} T\0link\0\
             :100644 100644 {A} {B} R091\0old.rs\0d/new.rs\0\
             :160000 160000 {A} {B} M\0sub\0\
             1\t2\ta b.txt\0\
             3\t0\tadded\0\
             -\t-\tgone.png\0\
             1\t1\tlink\0\
             4\t5\t\0old.rs\0d/new.rs\0\
             1\t1\tsub\0"
        )
        .into_bytes()
    }

    fn file(change: FileChange, path: &str) -> ChangedFile {
        ChangedFile {
            change,
            path: PathBuf::from(path),
            old: None,
            new: Some(blob(B)),
            before: Some(blob(A)),
            added: Some(1),
            deleted: Some(1),
        }
    }

    fn expected() -> Vec<ChangedFile> {
        vec![
            ChangedFile {
                deleted: Some(2),
                ..file(FileChange::Modified, "a b.txt")
            },
            ChangedFile {
                before: None,
                added: Some(3),
                deleted: Some(0),
                ..file(FileChange::Added, "added")
            },
            ChangedFile {
                new: None,
                added: None,
                deleted: None,
                ..file(FileChange::Deleted, "gone.png")
            },
            file(FileChange::TypeChanged, "link"),
            ChangedFile {
                old: Some(PathBuf::from("old.rs")),
                added: Some(4),
                deleted: Some(5),
                ..file(FileChange::Renamed, "d/new.rs")
            },
            ChangedFile {
                new: Some(FileSide { blob: None }),
                before: Some(FileSide { blob: None }),
                ..file(FileChange::Modified, "sub")
            },
        ]
    }

    #[test]
    fn args_name_the_parent_or_the_root() {
        let args = commit_files_args(&id(A), Some(&id(B)));
        assert_eq!(args[0], "diff-tree");
        assert!(args.contains(&"--raw".to_owned()) && args.contains(&"--numstat".to_owned()));
        assert!(!args.contains(&"--root".to_owned()));
        assert!(args.ends_with(&["--end-of-options".into(), B.into(), A.into()]));
        let root = commit_files_args(&id(A), None);
        assert!(root.contains(&"--root".to_owned()));
        assert!(root.ends_with(&["--end-of-options".into(), A.into()]));
    }

    #[test]
    fn every_kind_of_change_is_read() {
        assert_eq!(parse_commit_files(&sample()), Some(expected()));
        assert_eq!(expected()[4].before_path(), std::path::Path::new("old.rs"));
        assert_eq!(expected()[0].before_path(), std::path::Path::new("a b.txt"));
    }

    #[test]
    fn no_changes_is_no_files() {
        assert_eq!(parse_commit_files(b""), Some(Vec::new()));
    }

    #[test]
    fn letters_are_gits() {
        let letters: String = [
            FileChange::Added,
            FileChange::Modified,
            FileChange::Deleted,
            FileChange::Renamed,
            FileChange::Copied,
            FileChange::TypeChanged,
        ]
        .map(FileChange::letter)
        .iter()
        .collect();
        assert_eq!(letters, "AMDRCT");
    }

    #[test]
    fn odd_output_gives_none() {
        let odd = [
            format!(":100644 100644 {A} {B} X\0a\0"),
            format!(":100644 100644 {A} bad M\0a\0"),
            format!(":100644 100644 {A} {B} M\0a\0"),
            format!(":100644 100644 {A} {B} M\0a\01\t1\tb\0"),
            format!(":100644 100644 {A} {B} M extra\0a\01\t1\ta\0"),
            "1\t1\ta\0".to_owned(),
            format!(":100644 100644 {A} {B} M\0\01\t1\t\0"),
        ];
        for out in odd {
            assert_eq!(parse_commit_files(out.as_bytes()), None, "{out:?}");
        }
    }

    #[test]
    fn a_cut_at_any_byte_never_panics_and_reads_only_whole_output() {
        let bytes = sample();
        for cut in 0..bytes.len() {
            if let Some(files) = parse_commit_files(&bytes[..cut]) {
                assert!(files.is_empty() || files == expected(), "{cut}");
            }
        }
    }
}
