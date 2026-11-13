use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The work tree root, git dir and common dir of the repository holding
/// the directory the call runs in, one per line.
pub const DISCOVER_ARGS: &[&str] = &[
    "rev-parse",
    "--show-toplevel",
    "--absolute-git-dir",
    "--git-common-dir",
];

/// A repository with a work tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Repo {
    pub root: PathBuf,
    pub git_dir: PathBuf,
    /// Where refs and objects live: the git dir, except in a linked
    /// worktree.
    pub common_dir: PathBuf,
}

/// The repository in discovery's output, run in `cwd`; `None` unless it
/// is three lines with an absolute root and git dir. A relative common
/// dir is relative to `cwd`.
#[must_use]
pub fn parse_discover(cwd: &Path, out: &[u8]) -> Option<Repo> {
    let out = out.strip_suffix(b"\n")?;
    let mut lines = out.split(|&byte| byte == b'\n');
    let root = absolute(lines.next()?)?;
    let git_dir = absolute(lines.next()?)?;
    let common = lines.next().filter(|line| !line.is_empty())?;
    if lines.next().is_some() {
        return None;
    }
    let common = Path::new(OsStr::from_bytes(common));
    let common_dir = if common.is_absolute() {
        common.to_path_buf()
    } else {
        cwd.join(common)
    };
    Some(Repo {
        root,
        git_dir,
        common_dir,
    })
}

fn absolute(line: &[u8]) -> Option<PathBuf> {
    let path = Path::new(OsStr::from_bytes(line));
    path.is_absolute().then(|| path.to_path_buf())
}

/// Why discovery failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Not inside a work tree: no repository, a bare one, or inside a
    /// git dir.
    NotRepo,
    /// The repository belongs to another user and `safe.directory` does
    /// not allow it.
    Dubious,
    /// Anything else, with the first line of stderr.
    Other(String),
}

/// What a failed call's stderr says, read with `LC_ALL=C`.
#[must_use]
pub fn classify(stderr: &[u8]) -> Failure {
    let text = String::from_utf8_lossy(stderr);
    if text.contains("dubious ownership") {
        return Failure::Dubious;
    }
    let not_repo = [
        "not a git repository",
        "must be run in a work tree",
        "cannot change to",
    ];
    if not_repo.iter().any(|needle| text.contains(needle)) {
        return Failure::NotRepo;
    }
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no message");
    Failure::Other(first.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_gives_the_three_dirs() {
        let repo = parse_discover(Path::new("/w/r/d"), b"/w/r\n/w/r/.git\n/w/r/.git\n");
        assert_eq!(
            repo,
            Some(Repo {
                root: PathBuf::from("/w/r"),
                git_dir: PathBuf::from("/w/r/.git"),
                common_dir: PathBuf::from("/w/r/.git"),
            })
        );
    }

    #[test]
    fn a_relative_common_dir_is_taken_from_the_call_dir() {
        let repo = parse_discover(
            Path::new("/w/r/d"),
            b"/w/r\n/w/r/.git/worktrees/x\n../.git\n",
        );
        assert_eq!(
            repo.map(|repo| repo.common_dir),
            Some(PathBuf::from("/w/r/d/../.git"))
        );
    }

    #[test]
    fn odd_output_gives_no_repository() {
        let cwd = Path::new("/w");
        for out in [
            &b""[..],
            b"/w/r\n/w/r/.git\n",
            b"/w/r\n/w/r/.git\n/w/r/.git",
            b"/w/r\n/w/r/.git\n\n",
            b"r\n/w/r/.git\n.git\n",
            b"/w/r\n.git\n.git\n",
            b"/w/r\n/w/r/.git\n.git\nmore\n",
        ] {
            assert_eq!(parse_discover(cwd, out), None, "{out:?}");
        }
    }

    #[test]
    fn non_utf8_paths_are_kept() {
        let repo = parse_discover(Path::new("/"), b"/w/\xff\n/w/\xff/.git\n/w/\xff/.git\n");
        assert_eq!(
            repo.map(|repo| repo.root.into_os_string().into_encoded_bytes()),
            Some(b"/w/\xff".to_vec())
        );
    }

    #[test]
    fn failures_are_told_apart() {
        assert_eq!(
            classify(b"fatal: not a git repository (or any of the parent directories): .git\n"),
            Failure::NotRepo
        );
        assert_eq!(
            classify(b"fatal: this operation must be run in a work tree\n"),
            Failure::NotRepo
        );
        assert_eq!(
            classify(b"fatal: cannot change to '/x': No such file or directory\n"),
            Failure::NotRepo
        );
        assert_eq!(
            classify(
                b"fatal: detected dubious ownership in repository at '/w/r'\nTo add an exception...\n"
            ),
            Failure::Dubious
        );
        assert_eq!(
            classify(b"\n  fatal: bad config line 3  \nmore\n"),
            Failure::Other("fatal: bad config line 3".to_owned())
        );
        assert_eq!(classify(b""), Failure::Other("no message".to_owned()));
    }
}
