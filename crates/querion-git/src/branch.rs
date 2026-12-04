use crate::ObjectId;

/// The short hash of `HEAD`; fails without a commit.
pub const SHORT_HEAD_ARGS: &[&str] = &[
    "rev-parse",
    "--verify",
    "--quiet",
    "--short=7",
    "--end-of-options",
    "HEAD",
];

/// Where `HEAD` is, as the status line shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    /// On a branch with commits.
    Branch(String),
    /// At a commit, by its short hash.
    Detached(String),
    /// On a branch without commits yet.
    Unborn(String),
}

impl Head {
    /// `main`, `(1a2b3c4)` when detached, `(no commits)` on an unborn
    /// branch.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Branch(name) => name.clone(),
            Self::Detached(hash) => format!("({hash})"),
            Self::Unborn(_) => "(no commits)".to_owned(),
        }
    }
}

/// `HEAD` from the output of `BRANCH_ARGS` and `SHORT_HEAD_ARGS`, each
/// `None` when the call exited 1; `None` when both did.
#[must_use]
pub fn parse_head_state(branch: Option<&[u8]>, short: Option<&[u8]>) -> Option<Head> {
    let line = |out: &[u8]| {
        let text = String::from_utf8_lossy(out).trim_end().to_owned();
        (!text.is_empty()).then_some(text)
    };
    let branch = branch.and_then(line);
    let short = short.and_then(line);
    match (branch, short) {
        (Some(branch), Some(_)) => Some(Head::Branch(branch)),
        (Some(branch), None) => Some(Head::Unborn(branch)),
        (None, Some(hash)) => Some(Head::Detached(hash)),
        (None, None) => None,
    }
}

/// Checks `name` as a new branch's name; git prints it back when it is
/// one.
#[must_use]
pub fn check_branch_args(name: &str) -> Vec<String> {
    vec![
        "check-ref-format".to_owned(),
        "--branch".to_owned(),
        name.to_owned(),
    ]
}

/// Whether `name` is a branch name git accepts as written: not starting
/// with `-` (git would read an option), and printed back unchanged by
/// `check_branch_args` (`@{-1}` is expanded, so it is not taken).
#[must_use]
pub fn valid_branch(name: &str, printed: &[u8]) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && String::from_utf8_lossy(printed).trim_end_matches('\n') == name
}

/// Exits 0 when the local branch `name` exists, 1 when not.
#[must_use]
pub fn branch_exists_args(name: &str) -> Vec<String> {
    vec![
        "show-ref".to_owned(),
        "--verify".to_owned(),
        "--quiet".to_owned(),
        format!("refs/heads/{name}"),
    ]
}

/// What a switch goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchTo {
    /// An existing local branch.
    Local(String),
    /// A new local branch `branch` tracking `<remote>/<branch>`.
    Track { remote: String, branch: String },
    /// A tag's commit, detached.
    Detach(String),
    /// A commit, detached.
    Commit(ObjectId),
    /// A new branch at `HEAD`.
    Create(String),
}

impl SwitchTo {
    /// The name the message says it switched to; a commit's short hash.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Local(name) | Self::Detach(name) | Self::Create(name) => name,
            Self::Track { branch, .. } => branch,
            Self::Commit(id) => id.as_str().get(..7).unwrap_or(id.as_str()),
        }
    }
}

/// `git switch` to `to`. A tag goes by its full ref name and a commit by
/// its full hash, neither of which can be read as an option or a branch.
#[must_use]
pub fn switch_args(to: &SwitchTo) -> Vec<String> {
    let mut args = vec!["switch".to_owned(), "--no-guess".to_owned()];
    match to {
        SwitchTo::Local(name) => args.push(name.clone()),
        SwitchTo::Track { remote, branch } => args.extend([
            "-c".to_owned(),
            branch.clone(),
            "--track".to_owned(),
            format!("refs/remotes/{remote}/{branch}"),
        ]),
        SwitchTo::Detach(tag) => args.extend(["--detach".to_owned(), format!("refs/tags/{tag}")]),
        SwitchTo::Commit(id) => args.extend(["--detach".to_owned(), id.to_string()]),
        SwitchTo::Create(name) => args.extend(["-c".to_owned(), name.clone()]),
    }
    args
}

/// A remote branch's name, `origin/feature/x`, split into the remote and
/// the branch at the longest of `remotes` it starts with, else at its
/// first `/`.
#[must_use]
pub fn split_remote<'a>(name: &'a str, remotes: &[&str]) -> Option<(&'a str, &'a str)> {
    let at = remotes
        .iter()
        .filter(|remote| {
            name.len() > remote.len() + 1
                && name.starts_with(*remote)
                && name.as_bytes()[remote.len()] == b'/'
        })
        .map(|remote| remote.len())
        .max()
        .or_else(|| name.find('/'))?;
    let (remote, branch) = (&name[..at], &name[at + 1..]);
    (!remote.is_empty() && !branch.is_empty()).then_some((remote, branch))
}

/// The first line of a failed switch's stderr worth showing: the first
/// `error:` or `fatal:` line with its prefix cut, else the first line.
#[must_use]
pub fn switch_error(stderr: &[u8]) -> String {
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
        .unwrap_or("git switch failed")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_states() {
        assert_eq!(
            parse_head_state(Some(b"main\n"), Some(b"1a2b3c4\n")),
            Some(Head::Branch("main".into()))
        );
        assert_eq!(
            parse_head_state(None, Some(b"1a2b3c4\n")),
            Some(Head::Detached("1a2b3c4".into()))
        );
        assert_eq!(
            parse_head_state(Some(b"main\n"), None),
            Some(Head::Unborn("main".into()))
        );
        assert_eq!(parse_head_state(None, None), None);
        assert_eq!(parse_head_state(Some(b"\n"), Some(b"")), None);
    }

    #[test]
    fn head_labels() {
        assert_eq!(Head::Branch("feature/x".into()).label(), "feature/x");
        assert_eq!(Head::Detached("1a2b3c4".into()).label(), "(1a2b3c4)");
        assert_eq!(Head::Unborn("main".into()).label(), "(no commits)");
    }

    #[test]
    fn branch_names() {
        assert!(valid_branch("feature/x", b"feature/x\n"));
        assert!(!valid_branch("@{-1}", b"main\n"));
        assert!(!valid_branch("-x", b"-x\n"));
        assert!(!valid_branch("", b"\n"));
    }

    #[test]
    fn switch_lines() {
        let line = |to: &SwitchTo| switch_args(to).join(" ");
        assert_eq!(
            line(&SwitchTo::Local("dev".into())),
            "switch --no-guess dev"
        );
        assert_eq!(
            line(&SwitchTo::Track {
                remote: "origin".into(),
                branch: "feature/x".into()
            }),
            "switch --no-guess -c feature/x --track refs/remotes/origin/feature/x"
        );
        assert_eq!(
            line(&SwitchTo::Detach("v1.0".into())),
            "switch --no-guess --detach refs/tags/v1.0"
        );
        let id = ObjectId::parse("5abd101ad1b642c3e35bd7cb9c93649d01c4b65d")
            .unwrap_or_else(|| panic!("id"));
        assert_eq!(
            line(&SwitchTo::Commit(id.clone())),
            "switch --no-guess --detach 5abd101ad1b642c3e35bd7cb9c93649d01c4b65d"
        );
        assert_eq!(SwitchTo::Commit(id).name(), "5abd101");
        assert_eq!(
            line(&SwitchTo::Create("new".into())),
            "switch --no-guess -c new"
        );
        assert_eq!(
            branch_exists_args("a/b").join(" "),
            "show-ref --verify --quiet refs/heads/a/b"
        );
    }

    #[test]
    fn remote_names_split_at_the_longest_remote() {
        let remotes = ["origin", "up", "up/stream"];
        assert_eq!(
            split_remote("origin/feature/x", &remotes),
            Some(("origin", "feature/x"))
        );
        assert_eq!(
            split_remote("up/stream/main", &remotes),
            Some(("up/stream", "main"))
        );
        assert_eq!(split_remote("up/main", &remotes), Some(("up", "main")));
        assert_eq!(
            split_remote("other/main", &remotes),
            Some(("other", "main"))
        );
        assert_eq!(split_remote("origin", &remotes), None);
        assert_eq!(split_remote("origin/", &[]), None);
    }

    #[test]
    fn the_shown_error_line() {
        let stderr = b"error: Your local changes to the following files would be overwritten by checkout:\n\ta.txt\nPlease commit your changes or stash them before you switch branches.\nAborting\n";
        assert_eq!(
            switch_error(stderr),
            "Your local changes to the following files would be overwritten by checkout:"
        );
        assert_eq!(switch_error(b"\nsomething odd\n"), "something odd");
        assert_eq!(switch_error(b""), "git switch failed");
    }
}
