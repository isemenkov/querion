use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Every changed and untracked file of the work tree, NUL terminated,
/// with the `HEAD` commit in a header; with `glob`, only the files git's
/// `glob` pathspec magic matches, relative to the directory the call runs
/// in. A call with `glob` needs `GLOB_ENV`.
#[must_use]
pub fn status_args(glob: Option<&str>) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--untracked-files=all",
        "--renames",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    if let Some(glob) = glob {
        args.push(OsString::from("--"));
        args.push(OsString::from(format!(":(glob){glob}")));
    }
    args
}

/// Stages the paths on stdin, NUL terminated: their changes, deletions
/// and untracked files.
pub const ADD_ARGS: &[&str] = &["add", "--pathspec-from-file=-", "--pathspec-file-nul"];

/// Puts the index entries of the paths on stdin back to `HEAD`, dropping
/// those not at `HEAD`.
pub const RESTORE_ARGS: &[&str] = &[
    "restore",
    "--staged",
    "--pathspec-from-file=-",
    "--pathspec-file-nul",
];

/// Drops the index entries of the paths on stdin, keeping the files; for
/// a repository without commits. `-f` because `rm` refuses a file whose
/// staged text differs from the file and from `HEAD`, though `--cached`
/// keeps the file.
pub const REMOVE_CACHED_ARGS: &[&str] = &[
    "rm",
    "--cached",
    "-f",
    "--quiet",
    "--pathspec-from-file=-",
    "--pathspec-file-nul",
];

/// The stdin of `ADD_ARGS`, `RESTORE_ARGS` and `REMOVE_CACHED_ARGS`.
#[must_use]
pub fn pathspec_input<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<u8> {
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_os_str().as_bytes());
        input.push(0);
    }
    input
}

/// The changes of `paths`, staged ones when `staged`, else those of the
/// work tree, as plain text with renames found.
#[must_use]
pub fn diff_args<'a>(staged: bool, paths: impl IntoIterator<Item = &'a Path>) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["diff", "--no-color", "--no-ext-diff", "-M"]
        .into_iter()
        .map(OsString::from)
        .collect();
    if staged {
        args.push(OsString::from("--cached"));
    }
    args.push(OsString::from("--"));
    args.extend(
        paths
            .into_iter()
            .map(|path| path.as_os_str().to_os_string()),
    );
    args
}

/// One changed file as `git status` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    pub kind: EntryKind,
    /// Git's letter for the change in the index, `None` for none: `M`,
    /// `T`, `A`, `D`, `R`, `C`, `U`, `?` for an untracked file.
    pub index: Option<char>,
    /// The same for the work tree.
    pub worktree: Option<char>,
    /// Relative to the repository root.
    pub path: PathBuf,
    /// The path before a rename or copy.
    pub old: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Changed,
    Renamed,
    /// Both sides of a merge changed it.
    Conflicted,
    Untracked,
}

/// What `status_args` listed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    /// Whether `HEAD` names a commit; false in a repository without
    /// commits.
    pub head: bool,
    pub entries: Vec<StatusEntry>,
}

/// Reads the output of `status_args` as it comes, in pieces split
/// anywhere.
#[derive(Debug, Clone, Default)]
pub struct StatusReader {
    rest: Vec<u8>,
    /// A rename read but for its old path.
    renamed: Option<StatusEntry>,
    head: Option<bool>,
}

impl StatusReader {
    /// The entries complete in `bytes` and what came before; `None` for
    /// output that is not porcelain v2.
    pub fn push(&mut self, bytes: &[u8]) -> Option<Vec<StatusEntry>> {
        self.rest.extend_from_slice(bytes);
        let mut entries = Vec::new();
        let mut start = 0;
        while let Some(end) = self.rest[start..].iter().position(|&byte| byte == 0) {
            let record = &self.rest[start..start + end];
            start += end + 1;
            if let Some(mut entry) = self.renamed.take() {
                entry.old = Some(path(record)?);
                entries.push(entry);
                continue;
            }
            match record_of(record)? {
                Record::Entry(entry) if entry.kind == EntryKind::Renamed => {
                    self.renamed = Some(entry);
                }
                Record::Entry(entry) => entries.push(entry),
                Record::Head(head) => self.head = Some(head),
                Record::Skipped => {}
            }
        }
        self.rest.drain(..start);
        Some(entries)
    }

    /// Whether `HEAD` names a commit, true when no header said; `None`
    /// when the output ended inside a record.
    #[must_use]
    pub fn finish(self) -> Option<bool> {
        (self.rest.is_empty() && self.renamed.is_none()).then_some(self.head.unwrap_or(true))
    }
}

/// The whole output of `status_args`, entries in git's order.
#[must_use]
pub fn parse_status(out: &[u8]) -> Option<Status> {
    let mut reader = StatusReader::default();
    let entries = reader.push(out)?;
    let head = reader.finish()?;
    Some(Status { head, entries })
}

enum Record {
    Entry(StatusEntry),
    Head(bool),
    Skipped,
}

fn record_of(record: &[u8]) -> Option<Record> {
    let (tag, rest) = record.split_first()?;
    match tag {
        b'#' => {
            let oid = rest.strip_prefix(b" branch.oid ");
            Some(oid.map_or(Record::Skipped, |oid| Record::Head(oid != b"(initial)")))
        }
        b'!' => Some(Record::Skipped),
        b'?' => Some(Record::Entry(StatusEntry {
            kind: EntryKind::Untracked,
            index: Some('?'),
            worktree: Some('?'),
            path: path(rest.strip_prefix(b" ")?)?,
            old: None,
        })),
        b'1' => changed(rest, 7, EntryKind::Changed),
        b'2' => changed(rest, 8, EntryKind::Renamed),
        b'u' => changed(rest, 9, EntryKind::Conflicted),
        _ => None,
    }
}

/// An entry of `fields` space-separated fields after the tag, the first
/// `XY`, then its path.
fn changed(rest: &[u8], fields: usize, kind: EntryKind) -> Option<Record> {
    let rest = rest.strip_prefix(b" ")?;
    let mut parts = rest.splitn(fields + 1, |&byte| byte == b' ');
    let xy = parts.next()?;
    for _ in 1..fields {
        parts.next().filter(|field| !field.is_empty())?;
    }
    let &[x, y] = xy else {
        return None;
    };
    if !known(x) || !known(y) {
        return None;
    }
    Some(Record::Entry(StatusEntry {
        kind,
        index: letter(x),
        worktree: letter(y),
        path: path(parts.next()?)?,
        old: None,
    }))
}

fn known(byte: u8) -> bool {
    matches!(byte, b'.' | b'M' | b'T' | b'A' | b'D' | b'R' | b'C' | b'U')
}

/// The change a known letter byte names, `None` for `.`.
fn letter(byte: u8) -> Option<char> {
    (byte != b'.').then(|| char::from(byte))
}

fn path(bytes: &[u8]) -> Option<PathBuf> {
    (!bytes.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "422c2b7ab3b3c668038da977e4e93a5fc623169c";

    fn sample() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(format!("# branch.oid {OID}\0# branch.head main\0").as_bytes());
        out.extend_from_slice(
            format!("1 .M N... 100644 100644 100644 {OID} {OID} src/a b.rs\0").as_bytes(),
        );
        out.extend_from_slice(
            format!("2 R. N... 100644 100644 100644 {OID} {OID} R100 new\nname\0old name\0")
                .as_bytes(),
        );
        out.extend_from_slice(
            format!("u UU N... 100644 100644 100644 100644 {OID} {OID} {OID} both\0").as_bytes(),
        );
        out.extend_from_slice(b"? fresh file\0! ignored\0");
        out.extend_from_slice(
            format!("1 D. N... 100644 000000 000000 {OID} {OID} gone\0").as_bytes(),
        );
        out
    }

    fn entry(
        kind: EntryKind,
        letters: (Option<char>, Option<char>),
        path: &str,
        old: Option<&str>,
    ) -> StatusEntry {
        StatusEntry {
            kind,
            index: letters.0,
            worktree: letters.1,
            path: PathBuf::from(path),
            old: old.map(PathBuf::from),
        }
    }

    fn expected() -> Status {
        Status {
            head: true,
            entries: vec![
                entry(EntryKind::Changed, (None, Some('M')), "src/a b.rs", None),
                entry(
                    EntryKind::Renamed,
                    (Some('R'), None),
                    "new\nname",
                    Some("old name"),
                ),
                entry(EntryKind::Conflicted, (Some('U'), Some('U')), "both", None),
                entry(
                    EntryKind::Untracked,
                    (Some('?'), Some('?')),
                    "fresh file",
                    None,
                ),
                entry(EntryKind::Changed, (Some('D'), None), "gone", None),
            ],
        }
    }

    #[test]
    fn each_entry_kind_is_read() {
        assert_eq!(parse_status(&sample()), Some(expected()));
    }

    #[test]
    fn a_split_at_any_byte_reads_the_same() {
        let out = sample();
        for at in 0..=out.len() {
            let mut reader = StatusReader::default();
            let mut entries = reader.push(&out[..at]).unwrap_or_else(|| panic!("{at}"));
            entries.extend(reader.push(&out[at..]).unwrap_or_else(|| panic!("{at}")));
            assert_eq!(reader.finish(), Some(true), "{at}");
            assert_eq!(entries, expected().entries, "{at}");
        }
    }

    #[test]
    fn a_repository_without_commits_has_no_head() {
        let out = b"# branch.oid (initial)\0# branch.head main\0? a\0";
        assert_eq!(parse_status(out).map(|status| status.head), Some(false));
        assert_eq!(
            parse_status(b""),
            Some(Status {
                head: true,
                entries: Vec::new()
            })
        );
    }

    #[test]
    fn odd_output_gives_none() {
        let cut = format!("2 R. N... 100644 100644 100644 {OID} {OID} R100 new\0");
        for out in [
            "x thing\0".to_owned(),
            "?a\0".to_owned(),
            "? \0".to_owned(),
            format!("1 .X N... 100644 100644 100644 {OID} {OID} a\0"),
            format!("1 .M N... 100644 100644 {OID} {OID} a\0"),
            format!("1 M N... 100644 100644 100644 {OID} {OID} a\0"),
            "1 .M N... 100644 100644 100644 a b \0".to_owned(),
            cut,
            "? a".to_owned(),
        ] {
            assert_eq!(parse_status(out.as_bytes()), None, "{out:?}");
        }
    }

    #[test]
    fn args_carry_the_glob_as_pathspec_magic() {
        assert_eq!(
            status_args(None),
            [
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--untracked-files=all",
                "--renames"
            ]
        );
        assert_eq!(status_args(Some("**/*.md"))[6..], ["--", ":(glob)**/*.md"]);
        assert_eq!(
            pathspec_input([Path::new("a b"), Path::new("c\nd")]),
            b"a b\0c\nd\0"
        );
        assert_eq!(
            diff_args(false, [Path::new("a b")]),
            ["diff", "--no-color", "--no-ext-diff", "-M", "--", "a b"]
        );
        assert_eq!(
            diff_args(true, [Path::new("new"), Path::new("old")]),
            [
                "diff",
                "--no-color",
                "--no-ext-diff",
                "-M",
                "--cached",
                "--",
                "new",
                "old"
            ]
        );
    }
}
