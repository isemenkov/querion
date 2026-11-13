use crate::{ObjectId, RefKind};

/// Branches, remote branches and tags, one line each, fields split by
/// the unit separator: full name, id, peeled id of an annotated tag,
/// `*` on the branch `HEAD` points to, the upstream's ahead and behind
/// counts, the creation date.
pub const REFS_ARGS: &[&str] = &[
    "for-each-ref",
    "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(HEAD)%1f%(upstream:track,nobracket)%1f%(creatordate:unix)",
    "refs/heads",
    "refs/remotes",
    "refs/tags",
];

/// The commit `HEAD` points to; fails without one.
pub const HEAD_ARGS: &[&str] = &[
    "rev-parse",
    "--verify",
    "--quiet",
    "--end-of-options",
    "HEAD",
];

const FIELD: u8 = 0x1f;

/// One ref of `REFS_ARGS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefEntry {
    /// `Local`, `Remote` or `Tag`.
    pub kind: RefKind,
    /// Short name: `main`, `origin/main`, `v1.0`.
    pub name: String,
    /// The commit it points to, an annotated tag peeled.
    pub target: ObjectId,
    /// Whether `HEAD` points to this branch.
    pub current: bool,
    /// Commits ahead of and behind its upstream, for a local branch with
    /// one.
    pub track: Option<(u32, u32)>,
    /// Seconds since the Unix epoch; 0 when unknown.
    pub date: i64,
}

/// The refs of `REFS_ARGS`'s output; lines that do not parse, remote
/// `HEAD`s and refs outside the three kinds are left out.
#[must_use]
pub fn parse_ref_list(out: &[u8]) -> Vec<RefEntry> {
    out.split(|&byte| byte == b'\n')
        .filter_map(parse_line)
        .collect()
}

fn parse_line(line: &[u8]) -> Option<RefEntry> {
    let line = std::str::from_utf8(line).ok()?;
    let mut fields = line.split(FIELD as char);
    let full = fields.next()?;
    let object = fields.next()?;
    let peeled = fields.next()?;
    let head = fields.next()?;
    let track = fields.next()?;
    let date = fields.next()?;
    if fields.next().is_some() {
        return None;
    }
    let (kind, name) = if let Some(name) = full.strip_prefix("refs/heads/") {
        (RefKind::Local, name)
    } else if let Some(name) = full.strip_prefix("refs/remotes/") {
        if name.ends_with("/HEAD") {
            return None;
        }
        (RefKind::Remote, name)
    } else {
        (RefKind::Tag, full.strip_prefix("refs/tags/")?)
    };
    if name.is_empty() {
        return None;
    }
    let target = ObjectId::parse(if peeled.is_empty() { object } else { peeled })?;
    Some(RefEntry {
        kind,
        name: name.to_owned(),
        target,
        current: kind == RefKind::Local && head == "*",
        track: parse_track(track),
        date: date.parse().unwrap_or(0),
    })
}

/// `ahead 1, behind 2`, either part alone, or nothing; `gone` and an
/// empty field are no upstream to count against.
fn parse_track(field: &str) -> Option<(u32, u32)> {
    if field.is_empty() || field == "gone" {
        return None;
    }
    let (mut ahead, mut behind) = (0, 0);
    for part in field.split(", ") {
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.parse().ok()?;
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.parse().ok()?;
        } else {
            return None;
        }
    }
    Some((ahead, behind))
}

/// The id `HEAD_ARGS` printed.
#[must_use]
pub fn parse_head(out: &[u8]) -> Option<ObjectId> {
    let line = std::str::from_utf8(out).ok()?;
    ObjectId::parse(line.trim_end_matches('\n'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "5abd101ad1b642c3e35bd7cb9c93649d01c4b65d";
    const B: &str = "f795d0424397ee90d281d1b83d0cf18828665e49";

    fn line(full: &str, object: &str, peeled: &str, head: &str, track: &str, date: &str) -> String {
        format!("{full}\x1f{object}\x1f{peeled}\x1f{head}\x1f{track}\x1f{date}\n")
    }

    fn sample() -> String {
        [
            line(
                "refs/heads/master",
                A,
                "",
                "*",
                "ahead 1, behind 2",
                "1794590594",
            ),
            line("refs/heads/feature/x", B, "", " ", "", "1794588137"),
            line("refs/remotes/origin/HEAD", A, "", " ", "", "1"),
            line("refs/remotes/origin/master", A, "", " ", "", "1794588137"),
            line("refs/tags/v1", B, A, " ", "", "17"),
            line("refs/tags/light", B, "", " ", "behind 3", ""),
        ]
        .concat()
    }

    fn id(hex: &str) -> ObjectId {
        ObjectId::parse(hex).unwrap_or_else(|| panic!("{hex}"))
    }

    #[test]
    fn every_kind_is_read() {
        let refs = parse_ref_list(sample().as_bytes());
        let names: Vec<(&str, RefKind)> = refs.iter().map(|r| (r.name.as_str(), r.kind)).collect();
        assert_eq!(
            names,
            [
                ("master", RefKind::Local),
                ("feature/x", RefKind::Local),
                ("origin/master", RefKind::Remote),
                ("v1", RefKind::Tag),
                ("light", RefKind::Tag),
            ]
        );
        assert_eq!(
            refs[0],
            RefEntry {
                kind: RefKind::Local,
                name: "master".into(),
                target: id(A),
                current: true,
                track: Some((1, 2)),
                date: 1_794_590_594,
            }
        );
        assert!(!refs[1].current);
        assert_eq!(refs[1].track, None);
        assert_eq!(refs[3].target, id(A), "an annotated tag is peeled");
        assert_eq!(refs[4].target, id(B));
        assert_eq!(refs[4].date, 0);
    }

    #[test]
    fn tracking_counts() {
        assert_eq!(parse_track("ahead 3"), Some((3, 0)));
        assert_eq!(parse_track("behind 4"), Some((0, 4)));
        assert_eq!(parse_track("ahead 1, behind 2"), Some((1, 2)));
        assert_eq!(parse_track("gone"), None);
        assert_eq!(parse_track(""), None);
        assert_eq!(parse_track("sideways 1"), None);
    }

    #[test]
    fn malformed_lines_are_left_out() {
        let text = format!(
            "refs/heads/a\x1fnothex\x1f\x1f \x1f\x1f1\nrefs/heads/b\x1f{A}\nrefs/notes/x\x1f{A}\x1f\x1f \x1f\x1f1\n{}",
            line("refs/heads/", A, "", " ", "", "1")
        );
        assert_eq!(parse_ref_list(text.as_bytes()), Vec::new());
    }

    #[test]
    fn a_cut_at_every_byte_keeps_the_whole_lines_before_it() {
        let bytes = sample().into_bytes();
        let whole = parse_ref_list(&bytes);
        for cut in 0..=bytes.len() {
            let start = bytes[..cut]
                .iter()
                .rposition(|&byte| byte == b'\n')
                .map_or(0, |end| end + 1);
            let mut refs = parse_ref_list(&bytes[..start]);
            refs.extend(parse_ref_list(&bytes[start..]));
            assert_eq!(refs, whole, "{cut}");
        }
    }

    #[test]
    fn head_id() {
        assert_eq!(parse_head(format!("{A}\n").as_bytes()), Some(id(A)));
        assert_eq!(parse_head(b""), None);
    }
}
