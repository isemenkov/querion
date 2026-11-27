use std::ffi::{OsStr, OsString};
use std::fmt::Write;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The draft of the next commit's message, git's own file in the git
/// dir.
pub const MESSAGE_FILE: &str = "COMMIT_EDITMSG";

/// The draft git keeps during a merge, cherry-pick or revert.
pub const MERGE_MESSAGE_FILE: &str = "MERGE_MSG";

/// The files in the git dir that tell a merge, cherry-pick or revert
/// waits for its commit.
pub const SEQUENCE_HEADS: &[&str] = &["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"];

/// The staged changes against `HEAD`, one record per file, NUL
/// terminated, renames found.
pub const STAGED_ARGS: &[&str] = &[
    "diff",
    "--cached",
    "--name-status",
    "-z",
    "-M",
    "--no-ext-diff",
];

/// The conflicted files, NUL terminated.
pub const CONFLICTED_ARGS: &[&str] = &["diff", "--name-only", "--diff-filter=U", "-z"];

/// The configured comment prefix; exits 1 with no output when unset.
pub const COMMENT_CHAR_ARGS: &[&str] = &["config", "--get", "core.commentChar"];

/// The branch `HEAD` points to; fails when it is detached.
pub const BRANCH_ARGS: &[&str] = &["symbolic-ref", "--quiet", "--short", "HEAD"];

/// The short hash and full message of `HEAD`, NUL between.
pub const LAST_MESSAGE_ARGS: &[&str] = &["log", "-1", "--format=%h%x00%B"];

/// The messages of the commits of the last 50 entries of `HEAD`'s
/// reflog, newest first, each followed by a NUL.
pub const REFLOG_MESSAGES_ARGS: &[&str] =
    &["log", "-g", "--max-count=50", "--format=%B%x00", "HEAD"];

/// The short hash and subject of `HEAD`, NUL between.
pub const COMMITTED_ARGS: &[&str] = &["log", "-1", "--format=%h%x00%s"];

/// Commits the index with the message in `file`, comment lines and
/// surrounding blank lines dropped. The comment prefix is passed along so
/// the lines written with it are the ones dropped, also under `auto`,
/// which would otherwise pick a prefix the draft does not start lines
/// with.
#[must_use]
pub fn commit_args(file: &Path, comment: &str, amend: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        OsString::from("-c"),
        OsString::from(format!("core.commentChar={comment}")),
        OsString::from("commit"),
        OsString::from("--cleanup=strip"),
        OsString::from("-F"),
        file.as_os_str().to_os_string(),
    ];
    if amend {
        args.push(OsString::from("--amend"));
    }
    args
}

/// One staged file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    /// Git's letter: `M`, `T`, `A`, `D`, `R`, `C`, `U`.
    pub letter: char,
    /// Relative to the repository root.
    pub path: PathBuf,
    /// The path before a rename or copy.
    pub old: Option<PathBuf>,
}

/// The files `STAGED_ARGS` listed; `None` for output it does not write.
#[must_use]
pub fn parse_staged(out: &[u8]) -> Option<Vec<Staged>> {
    let mut fields = out.split(|&byte| byte == 0);
    let mut staged = Vec::new();
    while let Some(status) = fields.next() {
        if status.is_empty() {
            return fields.next().is_none().then_some(staged);
        }
        let letter = char::from(*status.first()?);
        if !letter.is_ascii_uppercase() {
            return None;
        }
        let first = path(fields.next()?)?;
        let (path, old) = if matches!(letter, 'R' | 'C') {
            (self::path(fields.next()?)?, Some(first))
        } else {
            (first, None)
        };
        staged.push(Staged { letter, path, old });
    }
    Some(staged)
}

/// The paths `CONFLICTED_ARGS` listed.
#[must_use]
pub fn parse_paths(out: &[u8]) -> Vec<PathBuf> {
    out.split(|&byte| byte == 0).filter_map(path).collect()
}

fn path(field: &[u8]) -> Option<PathBuf> {
    (!field.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(field)))
}

/// What `core.commentChar` is set to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommentChar {
    Prefix(String),
    /// `auto`: the first of `#;@!$%^&|:` no line of the message starts
    /// with.
    Auto,
}

impl Default for CommentChar {
    fn default() -> Self {
        Self::Prefix("#".to_owned())
    }
}

/// The value `COMMENT_CHAR_ARGS` printed; empty output is the default.
#[must_use]
pub fn parse_comment_char(out: &[u8]) -> CommentChar {
    let value = String::from_utf8_lossy(out);
    let value = value.trim_end_matches(['\n', '\r']);
    match value {
        "" => CommentChar::default(),
        "auto" => CommentChar::Auto,
        value => CommentChar::Prefix(value.to_owned()),
    }
}

impl CommentChar {
    /// The prefix for comment lines next to `message`.
    #[must_use]
    pub fn prefix(&self, message: &str) -> String {
        match self {
            Self::Prefix(prefix) => prefix.clone(),
            Self::Auto => "#;@!$%^&|:"
                .chars()
                .find(|&c| !message.lines().any(|line| line.starts_with(c)))
                .unwrap_or('#')
                .to_string(),
        }
    }
}

/// The short hash and the message of `LAST_MESSAGE_ARGS`, or the hash
/// and subject of `COMMITTED_ARGS`.
#[must_use]
pub fn parse_hash_text(out: &[u8]) -> Option<(String, String)> {
    let text = std::str::from_utf8(out).ok()?;
    let (hash, rest) = text.split_once('\0')?;
    (!hash.is_empty()).then(|| (hash.to_owned(), rest.trim_end_matches('\n').to_owned()))
}

/// The messages `REFLOG_MESSAGES_ARGS` listed, blank ones dropped.
#[must_use]
pub fn parse_messages(out: &[u8]) -> Vec<String> {
    out.split(|&byte| byte == 0)
        .map(|message| {
            String::from_utf8_lossy(message)
                .trim_matches('\n')
                .to_owned()
        })
        .filter(|message| !message.trim().is_empty())
        .collect()
}

const COMMITTING_ON: &str = "Committing on ";
const AMENDING: &str = "Amending ";

/// The heading of a commit message: `Amending <hash>` when `amending`
/// names one, else `Committing on <branch>`, else `Committing on a
/// detached HEAD`.
#[must_use]
pub fn heading(amending: Option<&str>, branch: Option<&str>) -> String {
    match (amending, branch) {
        (Some(hash), _) => format!("{AMENDING}{hash}"),
        (None, Some(branch)) => format!("{COMMITTING_ON}{branch}"),
        (None, None) => format!("{COMMITTING_ON}a detached HEAD"),
    }
}

/// The bytes of `text` from its last heading line, as `heading` makes
/// it after `comment` and a space, to the end; `None` without one, or
/// when a line below it is neither a comment line nor blank.
#[must_use]
pub fn block_range(text: &str, comment: &str) -> Option<Range<usize>> {
    let mut start = None;
    let mut at = 0;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        let heading = line
            .strip_prefix(comment)
            .and_then(|rest| rest.strip_prefix(' '))
            .and_then(|rest| {
                rest.strip_prefix(COMMITTING_ON)
                    .or_else(|| rest.strip_prefix(AMENDING))
            })
            .is_some_and(|rest| !rest.trim().is_empty());
        if heading {
            start = Some(at);
        } else if !line.starts_with(comment) && !line.trim().is_empty() {
            start = None;
        }
        at += raw.len();
    }
    start.map(|start| start..text.len())
}

/// `text` as `--cleanup=strip` leaves it: lines starting with `comment`
/// dropped, trailing spaces cut, runs of blank lines made one and blank
/// lines at the start and end dropped.
#[must_use]
pub fn strip(text: &str, comment: &str) -> String {
    let mut out = String::new();
    let mut blank = false;
    for line in text.lines() {
        if line.starts_with(comment) {
            continue;
        }
        let line = line.trim_end();
        if line.is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if blank {
            out.push('\n');
            blank = false;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The draft, a blank line, then `heading` as a comment line.
pub(crate) fn headed(draft: &str, comment: &str, heading: &str) -> String {
    let mut text = above(draft);
    let _ = writeln!(text, "{comment} {heading}");
    text
}

/// The draft and a blank line after it.
fn above(draft: &str) -> String {
    let draft = draft.trim_end_matches('\n');
    let mut text = String::new();
    if !draft.is_empty() {
        text.push_str(draft);
        text.push('\n');
    }
    text.push('\n');
    text
}

/// What the message document says below the draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template<'a> {
    /// The draft the message starts from, comment lines kept.
    pub draft: &'a str,
    pub comment: &'a str,
    /// `Committing on <branch>`, `Amending <hash>`.
    pub heading: &'a str,
    pub staged: &'a [Staged],
}

impl Template<'_> {
    /// The draft, a blank line, then the comment lines.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = above(self.draft);
        text.push_str(&self.comments());
        text
    }

    /// The comment lines: the heading and the staged files as `  M path`.
    #[must_use]
    pub fn comments(&self) -> String {
        let comment = self.comment;
        let mut text = String::new();
        let _ = writeln!(text, "{comment} {}", self.heading);
        if self.staged.is_empty() {
            let _ = writeln!(text, "{comment} No staged changes");
        } else {
            let _ = writeln!(text, "{comment} Staged:");
        }
        for file in self.staged {
            let path = file.path.to_string_lossy();
            let _ = match &file.old {
                Some(old) => writeln!(
                    text,
                    "{comment}   {} {} -> {path}",
                    file.letter,
                    old.to_string_lossy()
                ),
                None => writeln!(text, "{comment}   {} {path}", file.letter),
            };
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staged(letter: char, path: &str, old: Option<&str>) -> Staged {
        Staged {
            letter,
            path: PathBuf::from(path),
            old: old.map(PathBuf::from),
        }
    }

    #[test]
    fn staged_files_are_read_with_renames() {
        let out = b"M\0a.txt\0R100\0old.txt\0new.txt\0A\0d/\xff\0";
        let files = parse_staged(out).unwrap_or_else(|| panic!("unreadable"));
        assert_eq!(files[0], staged('M', "a.txt", None));
        assert_eq!(files[1], staged('R', "new.txt", Some("old.txt")));
        assert_eq!(files[2].letter, 'A');
        assert_eq!(
            files[2].path.as_os_str().as_bytes(),
            b"d/\xff",
            "non-UTF-8 kept"
        );
        assert_eq!(parse_staged(b""), Some(Vec::new()));
    }

    #[test]
    fn odd_staged_output_is_refused() {
        for out in [&b"M\0"[..], b"m\0a\0", b"R100\0a\0", b"M\0a\0\0x\0"] {
            assert_eq!(parse_staged(out), None, "{out:?}");
        }
    }

    #[test]
    fn conflicted_paths_are_split() {
        assert_eq!(
            parse_paths(b"a\0b/c\0"),
            [PathBuf::from("a"), PathBuf::from("b/c")]
        );
        assert_eq!(parse_paths(b""), Vec::<PathBuf>::new());
    }

    #[test]
    fn the_comment_char_defaults_to_hash() {
        assert_eq!(parse_comment_char(b""), CommentChar::default());
        assert_eq!(
            parse_comment_char(b";\n"),
            CommentChar::Prefix(";".to_owned())
        );
        assert_eq!(parse_comment_char(b"auto\n"), CommentChar::Auto);
        assert_eq!(CommentChar::default().prefix("# x"), "#");
    }

    #[test]
    fn auto_picks_a_prefix_no_line_starts_with() {
        assert_eq!(CommentChar::Auto.prefix("fix\n\nbody"), "#");
        assert_eq!(CommentChar::Auto.prefix("#1 fix\n;x"), "@");
    }

    #[test]
    fn hash_and_text_are_split() {
        assert_eq!(
            parse_hash_text(b"abc1234\0Subject\n\nBody\n\n"),
            Some(("abc1234".to_owned(), "Subject\n\nBody".to_owned()))
        );
        assert_eq!(parse_hash_text(b"abc1234"), None);
        assert_eq!(parse_hash_text(b"\0x"), None);
    }

    #[test]
    fn strip_drops_comments_and_extra_blank_lines() {
        let text = "\n\nSubject  \n# note\n\n\nBody\n\n# Staged:\n";
        assert_eq!(strip(text, "#"), "Subject\n\nBody\n");
        assert_eq!(strip("\n# only\n  \n", "#"), "");
        assert_eq!(strip("; a\n# b\n", ";"), "# b\n");
    }

    #[test]
    fn a_new_message_starts_empty_above_the_comments() {
        let files = [staged('M', "a.txt", None), staged('R', "b", Some("a"))];
        let template = Template {
            draft: "",
            comment: "#",
            heading: "Committing on main",
            staged: &files,
        };
        assert_eq!(
            template.text(),
            "\n# Committing on main\n# Staged:\n#   M a.txt\n#   R a -> b\n"
        );
    }

    #[test]
    fn a_draft_goes_first_with_a_blank_line_after_it() {
        let template = Template {
            draft: "Fix it\n\nBody\n",
            comment: ";",
            heading: "Amending abc1234",
            staged: &[],
        };
        assert_eq!(
            template.text(),
            "Fix it\n\nBody\n\n; Amending abc1234\n; No staged changes\n"
        );
    }

    #[test]
    fn reflog_messages_are_split() {
        let out = b"Second\n\x00\nFirst\n\nBody\n\x00\n";
        assert_eq!(parse_messages(out), ["Second", "First\n\nBody"]);
        assert_eq!(parse_messages(b""), Vec::<String>::new());
        assert_eq!(parse_messages(b"\n"), Vec::<String>::new());
    }

    #[test]
    fn headings_name_the_amended_commit_or_the_branch() {
        assert_eq!(heading(Some("abc1234"), Some("main")), "Amending abc1234");
        assert_eq!(heading(None, Some("main")), "Committing on main");
        assert_eq!(heading(None, None), "Committing on a detached HEAD");
    }

    fn block<'a>(text: &'a str, comment: &str) -> Option<&'a str> {
        block_range(text, comment).map(|range| &text[range])
    }

    #[test]
    fn the_block_runs_from_the_heading_to_the_end() {
        for heading in [
            "Committing on main",
            "Committing on a detached HEAD",
            "Amending abc1234",
        ] {
            let text = format!("Fix\n\n# {heading}\n# Staged:\n#   M a\n");
            assert_eq!(
                block(&text, "#"),
                Some(format!("# {heading}\n# Staged:\n#   M a\n").as_str())
            );
        }
    }

    #[test]
    fn comments_above_the_heading_are_kept() {
        let text = "Fix\n# mine\n\n# Committing on main\n# No staged changes\n\n";
        assert_eq!(
            block(text, "#"),
            Some("# Committing on main\n# No staged changes\n\n")
        );
    }

    #[test]
    fn text_below_the_block_or_no_heading_leaves_none() {
        assert_eq!(block("Fix\n\n# Committing on main\nmore\n", "#"), None);
        assert_eq!(block("Fix\n\n# Staged:\n#   M a\n", "#"), None);
        assert_eq!(block("Fix\n# Committing on \n", "#"), None);
        assert_eq!(block("", "#"), None);
    }

    #[test]
    fn the_last_heading_wins() {
        let text = "# Committing on old\nquoted\n\n# Amending abc1234\n# Staged:\n";
        assert_eq!(block(text, "#"), Some("# Amending abc1234\n# Staged:\n"));
    }

    #[test]
    fn the_block_takes_the_prefix_given() {
        let text = "Fix\n\n# Committing on main\n; Committing on dev\n; Staged:\n";
        assert_eq!(block(text, ";"), Some("; Committing on dev\n; Staged:\n"));
        assert_eq!(block("Fix\n\n;Committing on dev\n", ";"), None);
    }

    #[test]
    fn the_comments_are_the_text_below_the_draft() {
        let files = [staged('A', "b", None)];
        let template = Template {
            draft: "Fix\n",
            comment: "#",
            heading: "Committing on main",
            staged: &files,
        };
        assert_eq!(
            template.comments(),
            "# Committing on main\n# Staged:\n#   A b\n"
        );
        assert_eq!(template.text(), format!("Fix\n\n{}", template.comments()));
    }

    #[test]
    fn commit_args_pass_the_prefix_and_amend() {
        let args = commit_args(Path::new("/r/.git/COMMIT_EDITMSG"), ";", true);
        let args: Vec<&str> = args.iter().filter_map(|arg| arg.to_str()).collect();
        assert_eq!(
            args,
            [
                "-c",
                "core.commentChar=;",
                "commit",
                "--cleanup=strip",
                "-F",
                "/r/.git/COMMIT_EDITMSG",
                "--amend"
            ]
        );
    }
}
