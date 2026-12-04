use std::ffi::{OsStr, OsString};
use std::fmt::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::ObjectId;
use crate::commit::headed;

/// The message document of a reword in the git dir; not
/// `COMMIT_EDITMSG`, which keeps the draft of the next commit.
pub const REWORD_FILE: &str = "REWORD_EDITMSG";

/// The full name of the branch `HEAD` points to; fails when it is
/// detached.
pub const FULL_BRANCH_ARGS: &[&str] = &["symbolic-ref", "--quiet", "HEAD"];

/// Whether commits are signed; exits 1 with no output when unset.
pub const SIGN_ARGS: &[&str] = &["config", "--type=bool", "--get", "commit.gpgSign"];

/// Reads object names from stdin, one per line, and writes each one's
/// header line and bytes.
pub const RAW_COMMITS_ARGS: &[&str] = &["cat-file", "--batch"];

const UTF8: &str = "UTF-8";

/// Exits 1 with no output unless `HEAD` reaches `id`.
#[must_use]
pub fn ancestor_args(id: &ObjectId) -> [&str; 4] {
    ["merge-base", "--is-ancestor", id.as_str(), "HEAD"]
}

/// A remote branch that contains `id`, at most one.
#[must_use]
pub fn pushed_args(id: &ObjectId) -> Vec<String> {
    vec![
        "for-each-ref".to_owned(),
        "--count=1".to_owned(),
        "--format=%(refname)".to_owned(),
        format!("--contains={id}"),
        "refs/remotes".to_owned(),
    ]
}

/// The commits of `head` descended from `id`, without it, parents first,
/// one id per line.
#[must_use]
pub fn later_args(id: &ObjectId, head: &ObjectId) -> Vec<String> {
    vec![
        "rev-list".to_owned(),
        "--reverse".to_owned(),
        "--topo-order".to_owned(),
        "--ancestry-path".to_owned(),
        format!("{id}..{head}"),
        "--".to_owned(),
    ]
}

/// The ids `later_args` listed; `None` for output it does not write.
#[must_use]
pub fn parse_ids(out: &[u8]) -> Option<Vec<ObjectId>> {
    std::str::from_utf8(out)
        .ok()?
        .lines()
        .map(ObjectId::parse)
        .collect()
}

/// The message of `id` in UTF-8.
#[must_use]
pub fn message_args(id: &ObjectId) -> [&str; 6] {
    [
        "log",
        "-1",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--format=%B",
        id.as_str(),
    ]
}

/// The author of `id` in UTF-8, as `parse_author` reads it.
#[must_use]
pub fn author_args(id: &ObjectId) -> [&str; 7] {
    [
        "log",
        "-1",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--date=raw",
        "--format=%an <%ae> %ad",
        id.as_str(),
    ]
}

/// Amends `HEAD` with the message in `file` alone: `--only` without
/// paths leaves what is staged out, `--allow-empty` takes a commit that
/// changes nothing. The comment prefix is passed as `commit_args` does;
/// the file is UTF-8 whatever `i18n.commitEncoding` says.
#[must_use]
pub fn reword_head_args(file: &Path, comment: &str) -> Vec<OsString> {
    vec![
        OsString::from("-c"),
        OsString::from(format!("core.commentChar={comment}")),
        OsString::from("-c"),
        OsString::from(format!("i18n.commitEncoding={UTF8}")),
        OsString::from("commit"),
        OsString::from("--amend"),
        OsString::from("--only"),
        OsString::from("--allow-empty"),
        OsString::from("--cleanup=strip"),
        OsString::from("-F"),
        file.as_os_str().to_os_string(),
    ]
}

/// An author as a commit stores one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub name: OsString,
    pub mail: OsString,
    /// `<seconds> <zone>`.
    pub date: OsString,
}

impl Author {
    /// The variables that make `git commit-tree` write this author.
    #[must_use]
    pub fn env(&self) -> [(&'static str, OsString); 3] {
        let mut date = OsString::from("@");
        date.push(&self.date);
        [
            ("GIT_AUTHOR_NAME", self.name.clone()),
            ("GIT_AUTHOR_EMAIL", self.mail.clone()),
            ("GIT_AUTHOR_DATE", date),
        ]
    }
}

/// `Name <mail> <seconds> <zone>`, a line break after it or not.
#[must_use]
pub fn parse_author(line: &[u8]) -> Option<Author> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let close = line.iter().rposition(|&byte| byte == b'>')?;
    let open = line[..close].iter().rposition(|&byte| byte == b'<')?;
    let os = |bytes: &[u8]| OsStr::from_bytes(bytes.trim_ascii()).to_os_string();
    Some(Author {
        name: os(&line[..open]),
        mail: os(&line[open + 1..close]),
        date: os(&line[close + 1..]),
    })
}

/// A commit object, what `git commit-tree` takes to make it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCommit {
    pub id: ObjectId,
    pub tree: ObjectId,
    pub parents: Vec<ObjectId>,
    pub author: Author,
    /// The encoding of author and message; `None` for UTF-8.
    pub encoding: Option<OsString>,
    pub message: Vec<u8>,
}

/// The commits of `RAW_COMMITS_ARGS`'s stdout, in input order; `None`
/// when one is not a readable commit.
#[must_use]
pub fn parse_raw_commits(out: &[u8], count: usize) -> Option<Vec<RawCommit>> {
    let mut commits = Vec::with_capacity(count);
    let mut rest = out;
    while !rest.is_empty() {
        let end = rest.iter().position(|&byte| byte == b'\n')?;
        let mut fields = std::str::from_utf8(&rest[..end]).ok()?.split(' ');
        let id = ObjectId::parse(fields.next()?)?;
        if fields.next()? != "commit" {
            return None;
        }
        let size: usize = fields.next()?.parse().ok()?;
        let body = &rest[end + 1..];
        let bytes = body.get(..size)?;
        rest = body.get(size..)?.strip_prefix(b"\n")?;
        commits.push(raw_commit(id, bytes)?);
    }
    (commits.len() == count).then_some(commits)
}

fn raw_commit(id: ObjectId, bytes: &[u8]) -> Option<RawCommit> {
    let mut tree = None;
    let mut parents = Vec::new();
    let mut author = None;
    let mut encoding = None;
    let mut rest = bytes;
    while !rest.is_empty() {
        let end = rest
            .iter()
            .position(|&byte| byte == b'\n')
            .unwrap_or(rest.len());
        let line = &rest[..end];
        rest = rest.get(end + 1..).unwrap_or_default();
        if line.is_empty() {
            break;
        }
        let hex = |value: &[u8]| ObjectId::parse(std::str::from_utf8(value).ok()?);
        if let Some(value) = line.strip_prefix(b"tree ") {
            tree = Some(hex(value)?);
        } else if let Some(value) = line.strip_prefix(b"parent ") {
            parents.push(hex(value)?);
        } else if let Some(value) = line.strip_prefix(b"author ") {
            author = Some(parse_author(value)?);
        } else if let Some(value) = line.strip_prefix(b"encoding ") {
            encoding = Some(OsStr::from_bytes(value).to_os_string());
        }
    }
    Some(RawCommit {
        id,
        tree: tree?,
        parents,
        author: author?,
        encoding,
        message: rest.to_vec(),
    })
}

/// Whether `SIGN_ARGS` printed true.
#[must_use]
pub fn parse_sign(out: &[u8]) -> bool {
    out.trim_ascii() == b"true"
}

/// Writes `commit` again on `parents`, its message read from stdin in
/// `commit`'s encoding.
#[must_use]
pub fn commit_tree_args(commit: &RawCommit, parents: &[ObjectId], sign: bool) -> Vec<OsString> {
    let mut encoding = OsString::from("i18n.commitEncoding=");
    encoding.push(commit.encoding.as_deref().unwrap_or(OsStr::new(UTF8)));
    let mut args = vec![
        OsString::from("-c"),
        encoding,
        OsString::from("commit-tree"),
    ];
    if sign {
        args.push(OsString::from("-S"));
    }
    args.push(OsString::from(commit.tree.as_str()));
    for parent in parents {
        args.push(OsString::from("-p"));
        args.push(OsString::from(parent.as_str()));
    }
    args
}

/// Moves `branch`, a detached `HEAD` without one, from `old` to `new`;
/// fails when it is no longer at `old`.
#[must_use]
pub fn update_ref_args(
    branch: Option<&str>,
    subject: &str,
    new: &ObjectId,
    old: &ObjectId,
) -> Vec<String> {
    let mut args = vec![
        "update-ref".to_owned(),
        "-m".to_owned(),
        format!("reword: {subject}"),
    ];
    if branch.is_none() {
        args.push("--no-deref".to_owned());
    }
    args.extend([
        branch.unwrap_or("HEAD").to_owned(),
        new.to_string(),
        old.to_string(),
    ]);
    args
}

/// The subject of a message: its first paragraph on one line.
#[must_use]
pub fn subject(message: &str) -> String {
    let lines: Vec<&str> = message
        .lines()
        .skip_while(|line| line.trim().is_empty())
        .take_while(|line| !line.trim().is_empty())
        .map(str::trim)
        .collect();
    lines.join(" ")
}

/// What the message document of a reword says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewordTemplate<'a> {
    pub message: &'a str,
    pub comment: &'a str,
    /// The short hash of the commit.
    pub hash: &'a str,
    /// The short name of the branch; `None` detached.
    pub branch: Option<&'a str>,
    /// The commits after it, rewritten with it.
    pub later: usize,
}

impl RewordTemplate<'_> {
    /// The message, a blank line, then the comment lines.
    #[must_use]
    pub fn text(&self) -> String {
        let comment = self.comment;
        let heading = match self.branch {
            Some(branch) => format!("Rewording {} on {branch}", self.hash),
            None => format!("Rewording {} on a detached HEAD", self.hash),
        };
        let mut text = headed(self.message, comment, &heading);
        let _ = match self.later {
            0 => Ok(()),
            1 => writeln!(text, "{comment} 1 later commit gets a new id"),
            n => writeln!(text, "{comment} {n} later commits get new ids"),
        };
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

    fn id(n: u32) -> ObjectId {
        ObjectId::parse(&format!("{n:040x}")).unwrap_or_else(|| panic!("{n}"))
    }

    fn strings(args: &[OsString]) -> Vec<&str> {
        args.iter().filter_map(|arg| arg.to_str()).collect()
    }

    /// `commits` as `cat-file --batch` writes them.
    fn batch(commits: &[(u32, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (n, bytes) in commits {
            out.extend(format!("{} commit {}\n", id(*n), bytes.len()).bytes());
            out.extend_from_slice(bytes);
            out.push(b'\n');
        }
        out
    }

    fn one(bytes: &[u8]) -> RawCommit {
        parse_raw_commits(&batch(&[(1, bytes)]), 1)
            .unwrap_or_else(|| panic!("unreadable"))
            .remove(0)
    }

    #[test]
    fn a_merge_keeps_its_parents_author_and_message() {
        let raw = format!(
            "tree {TREE}\nparent {}\nparent {}\nauthor Ann A <a@x> 5 -0730\n\
             committer Bob <b@x> 6 +0000\n\nMerge\n\nauthor Eve <e@x> 1 +0000\n",
            id(2),
            id(3)
        );
        let commit = one(raw.as_bytes());
        assert_eq!(commit.id, id(1));
        assert_eq!(commit.tree.as_str(), TREE);
        assert_eq!(commit.parents, [id(2), id(3)]);
        assert_eq!(commit.encoding, None);
        assert_eq!(commit.message, b"Merge\n\nauthor Eve <e@x> 1 +0000\n");
        assert_eq!(
            commit.author.env(),
            [
                ("GIT_AUTHOR_NAME", OsString::from("Ann A")),
                ("GIT_AUTHOR_EMAIL", OsString::from("a@x")),
                ("GIT_AUTHOR_DATE", OsString::from("@5 -0730")),
            ]
        );
    }

    #[test]
    fn an_encoding_raw_bytes_and_headers_of_many_lines_are_read() {
        let mut raw = format!("tree {TREE}\nauthor ").into_bytes();
        raw.extend_from_slice(b"Ren\xe9 <r@x> 5 +0100\ncommitter c <c@x> 6 +0000\n");
        raw.extend_from_slice(
            b"encoding ISO-8859-1\ngpgsig -----BEGIN\n \n parent no\n -----END\n",
        );
        raw.extend_from_slice(b"\ncaf\xe9");
        let commit = one(&raw);
        assert_eq!(commit.parents, []);
        assert_eq!(commit.encoding, Some(OsString::from("ISO-8859-1")));
        assert_eq!(commit.author.name.as_bytes(), b"Ren\xe9");
        assert_eq!(commit.message, b"caf\xe9", "no line break added");
    }

    #[test]
    fn commits_are_split_by_size_and_an_empty_message_is_one() {
        let raw = format!("tree {TREE}\nauthor a <> 5 +0000\ncommitter a <> 5 +0000\n\n");
        let out = batch(&[(1, raw.as_bytes()), (2, raw.as_bytes())]);
        let commits = parse_raw_commits(&out, 2).unwrap_or_else(|| panic!("unreadable"));
        assert_eq!(commits[1].id, id(2));
        assert_eq!(commits[1].message, b"");
        assert_eq!(commits[1].author.mail, "");
        assert_eq!(parse_raw_commits(&out, 3), None);
        assert_eq!(parse_raw_commits(&out[..out.len() - 1], 2), None);
    }

    #[test]
    fn odd_batch_output_is_refused() {
        for out in [
            format!("{} missing\n", id(1)),
            format!("{} tree 0\n\n", id(1)),
            format!("{} commit 99\nx\n", id(1)),
            format!("{} commit 5\ntree \n", id(1)),
            "x".to_owned(),
        ] {
            assert_eq!(parse_raw_commits(out.as_bytes(), 1), None, "{out:?}");
        }
    }

    #[test]
    fn authors_need_a_mail_in_brackets() {
        let author = parse_author(b"A <b> c <a@x> 5 +0000\n").unwrap_or_else(|| panic!());
        assert_eq!(author.name, "A <b> c");
        assert_eq!(author.mail, "a@x");
        assert_eq!(author.date, "5 +0000");
        assert_eq!(parse_author(b"nobody 5 +0000"), None);
        assert_eq!(parse_author(b"> 5 +0000"), None);
    }

    #[test]
    fn ids_are_one_per_line() {
        let out = format!("{}\n{}\n", id(1), id(2));
        assert_eq!(parse_ids(out.as_bytes()), Some(vec![id(1), id(2)]));
        assert_eq!(parse_ids(b""), Some(Vec::new()));
        assert_eq!(parse_ids(b"no id\n"), None);
    }

    #[test]
    fn commit_tree_maps_parents_keeps_the_encoding_and_signs() {
        let raw = format!("tree {TREE}\nauthor a <a@x> 5 +0000\ncommitter a <a@x> 5 +0000\n\nm\n");
        let mut commit = one(raw.as_bytes());
        assert_eq!(
            strings(&commit_tree_args(&commit, &[id(7), id(8)], true)),
            [
                "-c",
                "i18n.commitEncoding=UTF-8",
                "commit-tree",
                "-S",
                TREE,
                "-p",
                id(7).as_str(),
                "-p",
                id(8).as_str(),
            ]
        );
        commit.encoding = Some(OsString::from("KOI8-R"));
        assert_eq!(
            strings(&commit_tree_args(&commit, &[], false)),
            ["-c", "i18n.commitEncoding=KOI8-R", "commit-tree", TREE]
        );
    }

    #[test]
    fn a_ref_moves_from_its_old_value() {
        assert_eq!(
            update_ref_args(Some("refs/heads/main"), "Fix", &id(2), &id(1)),
            [
                "update-ref",
                "-m",
                "reword: Fix",
                "refs/heads/main",
                id(2).as_str(),
                id(1).as_str()
            ]
        );
        assert_eq!(
            update_ref_args(None, "Fix", &id(2), &id(1))[3..5],
            ["--no-deref", "HEAD"]
        );
    }

    #[test]
    fn amending_leaves_staged_changes_out() {
        assert_eq!(
            strings(&reword_head_args(Path::new("/r/.git/REWORD_EDITMSG"), ";")),
            [
                "-c",
                "core.commentChar=;",
                "-c",
                "i18n.commitEncoding=UTF-8",
                "commit",
                "--amend",
                "--only",
                "--allow-empty",
                "--cleanup=strip",
                "-F",
                "/r/.git/REWORD_EDITMSG"
            ]
        );
    }

    #[test]
    fn reads_name_the_commit() {
        assert_eq!(
            ancestor_args(&id(1)),
            ["merge-base", "--is-ancestor", id(1).as_str(), "HEAD"]
        );
        assert_eq!(pushed_args(&id(1))[3], format!("--contains={}", id(1)));
        assert_eq!(
            later_args(&id(1), &id(2))[4],
            format!("{}..{}", id(1), id(2))
        );
        assert_eq!(message_args(&id(1))[5], id(1).as_str());
        assert_eq!(author_args(&id(1))[6], id(1).as_str());
        assert!(parse_sign(b"true\n"));
        assert!(!parse_sign(b"false\n"));
        assert!(!parse_sign(b""));
    }

    #[test]
    fn the_subject_is_the_first_paragraph() {
        assert_eq!(subject("Fix it\n\nBody\n"), "Fix it");
        assert_eq!(subject("\nFix\n  it\n\nBody"), "Fix it");
        assert_eq!(subject(""), "");
    }

    #[test]
    fn the_template_says_what_is_reworded_and_what_follows() {
        let mut template = RewordTemplate {
            message: "Fix it\n\nBody\n",
            comment: ";",
            hash: "abc1234",
            branch: Some("main"),
            later: 0,
        };
        assert_eq!(
            template.text(),
            "Fix it\n\nBody\n\n; Rewording abc1234 on main\n"
        );
        template.later = 1;
        assert!(
            template
                .text()
                .ends_with("\n; 1 later commit gets a new id\n")
        );
        template.later = 12;
        template.branch = None;
        assert!(template.text().ends_with(
            "\n; Rewording abc1234 on a detached HEAD\n; 12 later commits get new ids\n"
        ));
    }
}
