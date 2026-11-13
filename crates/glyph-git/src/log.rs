use crate::ObjectId;

/// Commit order of the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    /// Children before parents, a branch's commits kept together.
    #[default]
    Topo,
    /// Children before parents, otherwise by commit date.
    Date,
}

/// The commits a log shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope<'a> {
    /// Every ref but the stash.
    All,
    /// What one ref reaches.
    Ref(&'a str),
}

const FORMAT: &str = "--format=%H%x1f%P%x1f%D%x1f%an%x1f%at%x1f%s";
const FIELD: u8 = 0x1f;
const RECORD: u8 = 0;

/// The first-parent chain of `HEAD`, newest first, one id per line.
pub const HEAD_CHAIN_ARGS: &[&str] = &["rev-list", "--first-parent", "HEAD", "--"];

/// `git log` printing one NUL-terminated record per commit, fields
/// split by the unit separator, refs by their full names.
#[must_use]
pub fn log_args(order: Order, scope: Scope<'_>) -> Vec<String> {
    let order = match order {
        Order::Topo => "--topo-order",
        Order::Date => "--date-order",
    };
    let mut args: Vec<String> = [
        "log",
        order,
        "-z",
        "--no-show-signature",
        "--no-color",
        "--decorate=full",
        FORMAT,
    ]
    .map(String::from)
    .to_vec();
    match scope {
        Scope::All => args.extend(["--exclude=refs/stash", "--all"].map(String::from)),
        Scope::Ref(name) => args.extend(["--end-of-options", name].map(String::from)),
    }
    args.push("--".into());
    args
}

/// One commit of the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub id: ObjectId,
    /// First parent first; empty for a root.
    pub parents: Vec<ObjectId>,
    pub refs: Vec<Ref>,
    pub author: String,
    /// Author time, seconds since the Unix epoch.
    pub time: i64,
    pub subject: String,
}

impl Commit {
    /// Whether `HEAD` points here.
    #[must_use]
    pub fn is_head(&self) -> bool {
        self.refs.iter().any(|r| r.kind == RefKind::Head)
    }
}

/// A ref pointing at a commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ref {
    pub kind: RefKind,
    /// Short name: `main`, `origin/main`, `v1.0`; for `Head`, the branch
    /// `HEAD` points to, or `HEAD` when detached.
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    /// `HEAD` and, when attached, its branch.
    Head,
    Local,
    Remote,
    Tag,
}

/// Splits the log's stdout into commits, fed in chunks cut anywhere.
#[derive(Debug, Default)]
pub struct LogReader {
    pending: Vec<u8>,
    skipped: usize,
}

impl LogReader {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The commits whose record ends in `bytes`.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Commit> {
        let mut commits = Vec::new();
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|&byte| byte == RECORD) {
            if self.pending.is_empty() {
                self.record(&rest[..end], &mut commits);
            } else {
                self.pending.extend_from_slice(&rest[..end]);
                let record = std::mem::take(&mut self.pending);
                self.record(&record, &mut commits);
            }
            rest = &rest[end + 1..];
        }
        self.pending.extend_from_slice(rest);
        commits
    }

    /// The last commit when the output did not end in a NUL.
    pub fn finish(&mut self) -> Vec<Commit> {
        let record = std::mem::take(&mut self.pending);
        let mut commits = Vec::new();
        if !record.is_empty() {
            self.record(&record, &mut commits);
        }
        commits
    }

    /// Records dropped so far for missing or malformed fields.
    #[must_use]
    pub fn skipped(&self) -> usize {
        self.skipped
    }

    fn record(&mut self, record: &[u8], commits: &mut Vec<Commit>) {
        match parse_record(record) {
            Some(commit) => commits.push(commit),
            None => self.skipped += 1,
        }
    }
}

fn parse_record(record: &[u8]) -> Option<Commit> {
    let mut fields = record.splitn(6, |&byte| byte == FIELD);
    let id = ObjectId::parse(std::str::from_utf8(fields.next()?).ok()?)?;
    let parents = std::str::from_utf8(fields.next()?).ok()?;
    let parents = parents
        .split(' ')
        .filter(|parent| !parent.is_empty())
        .map(ObjectId::parse)
        .collect::<Option<Vec<_>>>()?;
    let refs = parse_refs(&String::from_utf8_lossy(fields.next()?));
    let author = String::from_utf8_lossy(fields.next()?).into_owned();
    let time = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
    let subject = String::from_utf8_lossy(fields.next()?).into_owned();
    Some(Commit {
        id,
        parents,
        refs,
        author,
        time,
        subject,
    })
}

/// The refs of `%D` printed with `--decorate=full`; refs outside heads,
/// remotes and tags (notes, pull request refs) are left out.
#[must_use]
pub fn parse_refs(decoration: &str) -> Vec<Ref> {
    decoration
        .split(", ")
        .filter_map(|item| {
            if item == "HEAD" {
                return Some(Ref {
                    kind: RefKind::Head,
                    name: "HEAD".into(),
                });
            }
            if let Some(target) = item.strip_prefix("HEAD -> ") {
                let name = target.strip_prefix("refs/heads/").unwrap_or(target);
                return Some(Ref {
                    kind: RefKind::Head,
                    name: name.into(),
                });
            }
            let (kind, name) = if let Some(name) = item.strip_prefix("tag: refs/tags/") {
                (RefKind::Tag, name)
            } else if let Some(name) = item.strip_prefix("refs/heads/") {
                (RefKind::Local, name)
            } else {
                (RefKind::Remote, item.strip_prefix("refs/remotes/")?)
            };
            (!name.is_empty()).then(|| Ref {
                kind,
                name: name.into(),
            })
        })
        .collect()
}

/// Splits `rev-list` output into ids, fed in chunks cut anywhere; lines
/// that are not an id are dropped.
#[derive(Debug, Default)]
pub struct IdReader {
    pending: Vec<u8>,
}

impl IdReader {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<ObjectId> {
        self.pending.extend_from_slice(bytes);
        let Some(last) = self.pending.iter().rposition(|&byte| byte == b'\n') else {
            return Vec::new();
        };
        let ids = self.pending[..last]
            .split(|&byte| byte == b'\n')
            .filter_map(|line| ObjectId::parse(std::str::from_utf8(line).ok()?))
            .collect();
        self.pending.drain(..=last);
        ids
    }

    pub fn finish(&mut self) -> Vec<ObjectId> {
        let line = std::mem::take(&mut self.pending);
        std::str::from_utf8(&line)
            .ok()
            .and_then(ObjectId::parse)
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const A: &str = "5abd101ad1b642c3e35bd7cb9c93649d01c4b65d";
    const B: &str = "f795d0424397ee90d281d1b83d0cf18828665e49";
    const C: &str = "0746594760bc3a6f99138a60d605690254c70435";

    fn id(hex: &str) -> ObjectId {
        ObjectId::parse(hex).unwrap_or_else(|| panic!("{hex}"))
    }

    fn record(id: &str, parents: &str, refs: &str, subject: &str) -> String {
        format!("{id}\x1f{parents}\x1f{refs}\x1fAnn Author\x1f1794588137\x1f{subject}\0")
    }

    fn sample() -> String {
        [
            record(
                A,
                &format!("{B} {C}"),
                "HEAD -> refs/heads/master, refs/remotes/origin/master",
                "Merge x",
            ),
            record(B, C, "tag: refs/tags/v1, refs/heads/feature/x", ""),
            record(C, "", "", "Root \u{1f600}"),
        ]
        .concat()
    }

    #[test]
    fn args_name_order_and_scope() {
        let all = log_args(Order::Topo, Scope::All);
        assert_eq!(all[..3], ["log", "--topo-order", "-z"]);
        assert!(all.ends_with(&["--exclude=refs/stash".into(), "--all".into(), "--".into()]));
        let one = log_args(Order::Date, Scope::Ref("-x"));
        assert_eq!(one[1], "--date-order");
        assert!(one.ends_with(&["--end-of-options".into(), "-x".into(), "--".into()]));
    }

    #[test]
    fn every_field_is_read() {
        let commits = LogReader::new().feed(sample().as_bytes());
        assert_eq!(commits.len(), 3);
        assert_eq!(
            commits[0],
            Commit {
                id: id(A),
                parents: vec![id(B), id(C)],
                refs: vec![
                    Ref {
                        kind: RefKind::Head,
                        name: "master".into()
                    },
                    Ref {
                        kind: RefKind::Remote,
                        name: "origin/master".into()
                    },
                ],
                author: "Ann Author".into(),
                time: 1_794_588_137,
                subject: "Merge x".into(),
            }
        );
        assert!(commits[0].is_head());
        assert_eq!(
            commits[1].refs,
            vec![
                Ref {
                    kind: RefKind::Tag,
                    name: "v1".into()
                },
                Ref {
                    kind: RefKind::Local,
                    name: "feature/x".into()
                },
            ]
        );
        assert_eq!(commits[1].subject, "");
        assert!(commits[2].parents.is_empty() && commits[2].refs.is_empty());
        assert_eq!(commits[2].subject, "Root \u{1f600}");
    }

    #[test]
    fn detached_head_and_other_refs() {
        assert_eq!(
            parse_refs("HEAD, refs/stash, refs/pull/1/head, refs/heads/main"),
            vec![
                Ref {
                    kind: RefKind::Head,
                    name: "HEAD".into()
                },
                Ref {
                    kind: RefKind::Local,
                    name: "main".into()
                },
            ]
        );
        assert_eq!(parse_refs(""), Vec::new());
    }

    #[test]
    fn malformed_records_are_skipped_and_counted() {
        let mut reader = LogReader::new();
        let bytes = format!(
            "{A}\x1f\x1f\x1fx\0nothex\x1f\x1f\x1fa\x1f1\x1fs\0{A}\x1f\x1f\x1fa\x1fsoon\x1fs\0{}",
            record(B, "", "", "kept")
        );
        let commits = reader.feed(bytes.as_bytes());
        assert_eq!(commits.len(), 1);
        assert_eq!(reader.skipped(), 3);
    }

    #[test]
    fn a_subject_with_a_separator_keeps_it() {
        let commits = LogReader::new().feed(record(A, "", "", "a\x1fb").as_bytes());
        assert_eq!(commits[0].subject, "a\x1fb");
    }

    #[test]
    fn an_unterminated_last_record_comes_with_finish() {
        let mut reader = LogReader::new();
        let text = record(A, "", "", "s");
        assert_eq!(reader.feed(&text.as_bytes()[..text.len() - 1]), Vec::new());
        assert_eq!(reader.finish().len(), 1);
        assert_eq!(reader.finish(), Vec::new());
    }

    #[test]
    fn a_split_at_every_byte_reads_the_same() {
        let bytes = sample().into_bytes();
        let whole = LogReader::new().feed(&bytes);
        for cut in 0..=bytes.len() {
            let mut reader = LogReader::new();
            let mut commits = reader.feed(&bytes[..cut]);
            commits.extend(reader.feed(&bytes[cut..]));
            commits.extend(reader.finish());
            assert_eq!(commits, whole, "{cut}");
        }
    }

    #[test]
    fn chain_ids_split_by_line() {
        let mut reader = IdReader::new();
        let text = format!("{A}\n{B}\n{C}");
        let (head, tail) = text.split_at(50);
        let mut ids = reader.feed(head.as_bytes());
        ids.extend(reader.feed(tail.as_bytes()));
        ids.extend(reader.finish());
        assert_eq!(ids, vec![id(A), id(B), id(C)]);
    }

    proptest! {
        #[test]
        fn records_split_anywhere_read_the_same(cuts in proptest::collection::vec(any::<prop::sample::Index>(), 0..6)) {
            let bytes = sample().into_bytes();
            let mut cuts: Vec<usize> = cuts.iter().map(|cut| cut.index(bytes.len() + 1)).collect();
            cuts.sort_unstable();
            let mut reader = LogReader::new();
            let mut commits = Vec::new();
            let mut start = 0;
            for cut in cuts.into_iter().chain([bytes.len()]) {
                commits.extend(reader.feed(&bytes[start..cut]));
                start = cut;
            }
            commits.extend(reader.finish());
            prop_assert_eq!(commits, LogReader::new().feed(&bytes));
            prop_assert_eq!(reader.skipped(), 0);
        }
    }
}
