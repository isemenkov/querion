use crate::ObjectId;

const FORMAT: &str = "--format=%H%x00%P%x00%an%x00%ae%x00%ad%x00%B";
const DATE: &str = "--date=format-local:%Y-%m-%d %H:%M";
const NUL: u8 = 0;

/// The changed files of one commit listed at most; the rest are counted.
pub const SHOWN_FILES: usize = 50;

/// `git show` of one commit: its id, parents, author, mail, date and
/// message, NUL-separated, then the files it changed against its first
/// parent as `-z` numstat records. A merge lists no files.
#[must_use]
pub fn show_args(id: &ObjectId) -> Vec<String> {
    [
        "show",
        "--no-show-signature",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--numstat",
        "-z",
        DATE,
        FORMAT,
        "--end-of-options",
        id.as_str(),
        "--",
    ]
    .map(String::from)
    .to_vec()
}

/// A commit as `show_args` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub id: ObjectId,
    pub parents: Vec<ObjectId>,
    pub author: String,
    pub mail: String,
    /// Author date in the local time zone, `2026-10-02 14:03`.
    pub date: String,
    /// Subject and body, without trailing line breaks.
    pub message: String,
    /// At most `SHOWN_FILES`.
    pub files: Vec<FileStat>,
    /// Changed files past `SHOWN_FILES`.
    pub more: usize,
}

/// Lines added and deleted in one file; `None` for a binary file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStat {
    pub added: Option<u64>,
    pub deleted: Option<u64>,
    /// The new path; for a rename, `old => new`.
    pub path: String,
}

/// The commit in `show_args`'s output; `None` unless the header has its
/// six fields with valid ids.
#[must_use]
pub fn parse_show(out: &[u8]) -> Option<Details> {
    let mut fields = out.splitn(7, |&byte| byte == NUL);
    let id = ObjectId::parse(std::str::from_utf8(fields.next()?).ok()?)?;
    let parents = std::str::from_utf8(fields.next()?)
        .ok()?
        .split(' ')
        .filter(|parent| !parent.is_empty())
        .map(ObjectId::parse)
        .collect::<Option<Vec<_>>>()?;
    let author = String::from_utf8_lossy(fields.next()?).into_owned();
    let mail = String::from_utf8_lossy(fields.next()?).into_owned();
    let date = String::from_utf8_lossy(fields.next()?).into_owned();
    let message = fields.next()?;
    let message = String::from_utf8_lossy(message)
        .trim_end_matches(['\n', '\r'])
        .to_owned();
    let (files, more) = parse_numstat(fields.next().unwrap_or_default());
    Some(Details {
        id,
        parents,
        author,
        mail,
        date,
        message,
        files,
        more,
    })
}

/// `-z` numstat records: `added\tdeleted\tpath\0`, or for a rename
/// `added\tdeleted\t\0old\0new\0`; `-` counts for a binary file.
fn parse_numstat(bytes: &[u8]) -> (Vec<FileStat>, usize) {
    let bytes = bytes.strip_prefix(b"\n").unwrap_or(bytes);
    let mut parts = bytes.split(|&byte| byte == NUL);
    let mut files = Vec::new();
    let mut total = 0;
    while let Some(record) = parts.next() {
        let mut columns = record.splitn(3, |&byte| byte == b'\t');
        let (Some(added), Some(deleted), Some(path)) =
            (columns.next(), columns.next(), columns.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            let (Some(old), Some(new)) = (parts.next(), parts.next()) else {
                break;
            };
            format!(
                "{} => {}",
                String::from_utf8_lossy(old),
                String::from_utf8_lossy(new)
            )
        } else {
            String::from_utf8_lossy(path).into_owned()
        };
        total += 1;
        if files.len() < SHOWN_FILES {
            files.push(FileStat {
                added: count(added),
                deleted: count(deleted),
                path,
            });
        }
    }
    let more = total - files.len();
    (files, more)
}

fn count(field: &[u8]) -> Option<u64> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "5abd101ad1b642c3e35bd7cb9c93649d01c4b65d";
    const B: &str = "f795d0424397ee90d281d1b83d0cf18828665e49";

    fn id(hex: &str) -> ObjectId {
        ObjectId::parse(hex).unwrap_or_else(|| panic!("{hex}"))
    }

    fn sample() -> Vec<u8> {
        format!(
            "{A}\0{B}\0Ann Author\0ann@example.com\02026-10-02 14:03\0Subject\n\nBody line\n\0\n8\t0\tCHANGELOG.md\0-\t-\timage.png\01\t2\t\0old name.rs\0new.rs\0"
        )
        .into_bytes()
    }

    #[test]
    fn args_end_with_the_commit() {
        let args = show_args(&id(A));
        assert_eq!(args[0], "show");
        assert!(args.contains(&"--numstat".to_owned()) && args.contains(&"-z".to_owned()));
        assert!(args.ends_with(&["--end-of-options".into(), A.into(), "--".into()]));
    }

    #[test]
    fn every_field_and_file_is_read() {
        assert_eq!(
            parse_show(&sample()),
            Some(Details {
                id: id(A),
                parents: vec![id(B)],
                author: "Ann Author".into(),
                mail: "ann@example.com".into(),
                date: "2026-10-02 14:03".into(),
                message: "Subject\n\nBody line".into(),
                files: vec![
                    FileStat {
                        added: Some(8),
                        deleted: Some(0),
                        path: "CHANGELOG.md".into()
                    },
                    FileStat {
                        added: None,
                        deleted: None,
                        path: "image.png".into()
                    },
                    FileStat {
                        added: Some(1),
                        deleted: Some(2),
                        path: "old name.rs => new.rs".into()
                    },
                ],
                more: 0,
            })
        );
    }

    #[test]
    fn a_root_or_merge_without_files() {
        let out = format!("{A}\0\0a\0m\01\0Root\n\0");
        let details = parse_show(out.as_bytes());
        assert_eq!(details.as_ref().map(|d| d.parents.len()), Some(0));
        assert_eq!(details.map(|d| (d.files, d.more)), Some((Vec::new(), 0)));
    }

    #[test]
    fn files_past_the_limit_are_counted() {
        let mut out = format!("{A}\0\0a\0m\01\0s\n\0\n").into_bytes();
        for n in 0..SHOWN_FILES + 7 {
            out.extend(format!("1\t1\tf{n}\0").bytes());
        }
        let details = parse_show(&out);
        assert_eq!(
            details.map(|d| (d.files.len(), d.more)),
            Some((SHOWN_FILES, 7))
        );
    }

    #[test]
    fn a_cut_at_every_byte_never_panics_and_keeps_what_is_whole() {
        let bytes = sample();
        let whole = parse_show(&bytes).map(|d| d.files.len());
        for cut in 0..=bytes.len() {
            let details = parse_show(&bytes[..cut]);
            let header = bytes[..cut].iter().filter(|&&byte| byte == NUL).count() >= 5;
            assert_eq!(details.is_some(), header, "{cut}");
            if let Some(details) = details {
                assert!(Some(details.files.len()) <= whole, "{cut}");
            }
        }
    }
}
