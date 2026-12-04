/// A merge, rebase, cherry-pick or revert stopped in the repository,
/// as its git dir tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Merge,
    /// With the step it stopped at and the steps in all, when git wrote
    /// them.
    Rebase {
        step: Option<(u32, u32)>,
    },
    CherryPick,
    Revert,
}

/// The git dir's directory of an interactive or merge-backend rebase.
pub const REBASE_MERGE_DIR: &str = "rebase-merge";
/// The git dir's directory of an apply-backend rebase, or of `git am`.
pub const REBASE_APPLY_DIR: &str = "rebase-apply";

impl Operation {
    /// `MERGING`, `REBASING 2/5`, `CHERRY-PICKING`, `REVERTING`.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Merge => "MERGING".to_owned(),
            Self::Rebase {
                step: Some((at, of)),
            } => format!("REBASING {at}/{of}"),
            Self::Rebase { step: None } => "REBASING".to_owned(),
            Self::CherryPick => "CHERRY-PICKING".to_owned(),
            Self::Revert => "REVERTING".to_owned(),
        }
    }

    /// `merge`, `rebase`, `cherry-pick`, `revert`: git's command.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase { .. } => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }

    /// `git <command> --abort`.
    #[must_use]
    pub fn abort_args(&self) -> [&'static str; 2] {
        [self.name(), "--abort"]
    }
}

/// Continues a rebase; run with `REBASE_ENV`, so each commit keeps its
/// message.
pub const REBASE_CONTINUE_ARGS: &[&str] = &["rebase", "--continue"];

/// `GIT_EDITOR=true` takes the message git offers unchanged; nothing
/// prompts.
pub const REBASE_ENV: &[(&str, &str)] = &[
    ("GIT_EDITOR", "true"),
    ("GIT_SEQUENCE_EDITOR", "true"),
    ("GIT_TERMINAL_PROMPT", "0"),
];

/// The operation the git dir shows: `exists` tells whether a path
/// relative to the git dir exists, `read` gives a file's text. A rebase
/// wins over the heads it leaves, such as `CHERRY_PICK_HEAD` of a pick
/// that stopped.
#[must_use]
pub fn read_operation(
    exists: impl Fn(&str) -> bool,
    read: impl Fn(&str) -> Option<String>,
) -> Option<Operation> {
    let number = |path: &str| read(path)?.trim().parse::<u32>().ok();
    let step = |dir: &str, at: &str, of: &str| {
        let at = number(&format!("{dir}/{at}"))?;
        let of = number(&format!("{dir}/{of}"))?;
        (of > 0).then_some((at.min(of), of))
    };
    if exists(REBASE_MERGE_DIR) {
        return Some(Operation::Rebase {
            step: step(REBASE_MERGE_DIR, "msgnum", "end"),
        });
    }
    if exists(REBASE_APPLY_DIR) && !exists(&format!("{REBASE_APPLY_DIR}/applying")) {
        return Some(Operation::Rebase {
            step: step(REBASE_APPLY_DIR, "next", "last"),
        });
    }
    if exists("MERGE_HEAD") {
        return Some(Operation::Merge);
    }
    if exists("CHERRY_PICK_HEAD") {
        return Some(Operation::CherryPick);
    }
    if exists("REVERT_HEAD") {
        return Some(Operation::Revert);
    }
    None
}

/// The first line worth showing of a failed `git rebase --continue`,
/// `git <op> --abort`: the first `error:` or `fatal:` line with its
/// prefix cut, else the first line.
#[must_use]
pub fn operation_error(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines
        .iter()
        .find_map(|line| {
            line.strip_prefix("error: ")
                .or_else(|| line.strip_prefix("fatal: "))
        })
        .or_else(|| lines.first().copied())
        .unwrap_or("no message")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn read_in(files: &[(&str, &str)]) -> Option<Operation> {
        let files: BTreeMap<&str, &str> = files.iter().copied().collect();
        read_operation(
            |path| {
                files
                    .keys()
                    .any(|file| *file == path || file.starts_with(&format!("{path}/")))
            },
            |path| files.get(path).map(|text| (*text).to_owned()),
        )
    }

    #[test]
    fn each_operation_is_told_by_its_file() {
        assert_eq!(read_in(&[]), None);
        assert_eq!(read_in(&[("MERGE_HEAD", "abc\n")]), Some(Operation::Merge));
        assert_eq!(
            read_in(&[("CHERRY_PICK_HEAD", "abc\n")]),
            Some(Operation::CherryPick)
        );
        assert_eq!(
            read_in(&[("REVERT_HEAD", "abc\n")]),
            Some(Operation::Revert)
        );
    }

    #[test]
    fn a_rebase_has_its_step_and_wins() {
        let files = [
            ("rebase-merge/msgnum", "2\n"),
            ("rebase-merge/end", "5\n"),
            ("CHERRY_PICK_HEAD", "abc\n"),
        ];
        assert_eq!(
            read_in(&files),
            Some(Operation::Rebase { step: Some((2, 5)) })
        );
        let apply = [("rebase-apply/next", "3"), ("rebase-apply/last", "4")];
        assert_eq!(
            read_in(&apply),
            Some(Operation::Rebase { step: Some((3, 4)) })
        );
        assert_eq!(
            read_in(&[("rebase-merge/end", "x")]),
            Some(Operation::Rebase { step: None })
        );
    }

    #[test]
    fn git_am_is_no_rebase() {
        assert_eq!(read_in(&[("rebase-apply/applying", "")]), None);
    }

    #[test]
    fn labels_and_abort_lines() {
        assert_eq!(Operation::Merge.label(), "MERGING");
        assert_eq!(
            Operation::Rebase { step: Some((2, 5)) }.label(),
            "REBASING 2/5"
        );
        assert_eq!(Operation::Rebase { step: None }.label(), "REBASING");
        assert_eq!(Operation::CherryPick.label(), "CHERRY-PICKING");
        assert_eq!(Operation::Revert.label(), "REVERTING");
        assert_eq!(
            Operation::CherryPick.abort_args(),
            ["cherry-pick", "--abort"]
        );
        assert_eq!(
            Operation::Rebase { step: None }.abort_args(),
            ["rebase", "--abort"]
        );
    }

    #[test]
    fn the_shown_error_line() {
        assert_eq!(
            operation_error(b"hint: x\nerror: could not apply 1a2b3c4... b\n"),
            "could not apply 1a2b3c4... b"
        );
        assert_eq!(operation_error(b"\nodd\n"), "odd");
        assert_eq!(operation_error(b""), "no message");
    }
}
