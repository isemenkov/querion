//! The explorer's git marks: each file's state from `git status` and,
//! for a directory, the strongest state of the files under it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use querion_git::{EntryKind, StatusEntry};

use crate::git::Repo;
use crate::picker::CellStyle;

/// What happened to a file, or the strongest of what happened under a
/// directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitMark {
    /// `M` or `T`.
    Changed,
    /// `R` or `C`.
    Renamed,
    /// `A` in the index.
    Added,
    Untracked,
    /// `D` on either side.
    Deleted,
    /// Both sides of a merge changed it.
    Conflict,
}

impl GitMark {
    /// The mark of one `git status` entry.
    #[must_use]
    pub fn of_entry(entry: &StatusEntry) -> Self {
        let either = |letter| entry.index == Some(letter) || entry.worktree == Some(letter);
        match entry.kind {
            EntryKind::Conflicted => Self::Conflict,
            EntryKind::Untracked => Self::Untracked,
            _ if either('D') => Self::Deleted,
            _ if entry.index == Some('A') => Self::Added,
            _ if entry.kind == EntryKind::Renamed || either('R') || either('C') => Self::Renamed,
            _ => Self::Changed,
        }
    }

    /// The letter shown with icons off.
    #[must_use]
    pub const fn letter(self) -> &'static str {
        match self {
            Self::Changed => "M",
            Self::Renamed => "R",
            Self::Added => "A",
            Self::Untracked => "?",
            Self::Deleted => "D",
            Self::Conflict => "U",
        }
    }

    /// The style of the entry's name, in the mark's color.
    #[must_use]
    pub const fn name_style(self) -> CellStyle {
        match self {
            Self::Changed | Self::Renamed => CellStyle::Changed,
            Self::Added => CellStyle::Added,
            Self::Untracked => CellStyle::Dim,
            Self::Deleted | Self::Conflict => CellStyle::Deleted,
        }
    }

    const fn rank(self) -> u8 {
        match self {
            Self::Untracked => 0,
            Self::Added => 1,
            Self::Changed | Self::Renamed => 2,
            Self::Deleted => 3,
            Self::Conflict => 4,
        }
    }

    /// The stronger of the two, `self` when as strong.
    #[must_use]
    pub const fn stronger(self, other: Self) -> Self {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }

    /// The mark a directory takes from a file under it: a rename counts
    /// as a change.
    const fn in_dir(self) -> Self {
        match self {
            Self::Renamed => Self::Changed,
            other => other,
        }
    }
}

/// The marks of one repository's files and of the directories holding
/// them, by absolute path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitMarks {
    repo: Repo,
    marks: BTreeMap<PathBuf, GitMark>,
}

impl GitMarks {
    pub(crate) fn new(repo: Repo, entries: &[StatusEntry]) -> Self {
        let mut marks: BTreeMap<PathBuf, GitMark> = BTreeMap::new();
        let mut put = |path: &Path, mark: GitMark| {
            marks
                .entry(path.to_path_buf())
                .and_modify(|kept| *kept = kept.stronger(mark))
                .or_insert(mark);
        };
        for entry in entries {
            let path = repo.root.join(&entry.path);
            let mark = GitMark::of_entry(entry);
            put(&path, mark);
            for dir in path
                .ancestors()
                .skip(1)
                .take_while(|dir| *dir != repo.root && dir.starts_with(&repo.root))
            {
                put(dir, mark.in_dir());
            }
        }
        Self { repo, marks }
    }

    pub(crate) const fn repo(&self) -> &Repo {
        &self.repo
    }

    pub(crate) fn root(&self) -> &Path {
        &self.repo.root
    }

    /// The mark of the file or directory at `path`.
    pub(crate) fn get(&self, path: &Path) -> Option<GitMark> {
        self.marks.get(path).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pair: &str, path: &str) -> StatusEntry {
        let mut letters = pair.chars().map(|c| (c != '.').then_some(c));
        let index = letters.next().flatten();
        let worktree = letters.next().flatten();
        let kind = match pair {
            "??" => EntryKind::Untracked,
            "UU" | "AA" | "DD" | "AU" | "UA" | "DU" | "UD" => EntryKind::Conflicted,
            _ if pair.contains(['R', 'C']) => EntryKind::Renamed,
            _ => EntryKind::Changed,
        };
        StatusEntry {
            kind,
            index,
            worktree,
            path: PathBuf::from(path),
            old: (kind == EntryKind::Renamed).then(|| PathBuf::from("old")),
        }
    }

    fn repo(root: &str) -> Repo {
        Repo {
            root: PathBuf::from(root),
            git_dir: Path::new(root).join(".git"),
            common_dir: Path::new(root).join(".git"),
        }
    }

    #[test]
    fn each_letter_pair_has_its_mark() {
        let cases = [
            (".M", GitMark::Changed),
            ("M.", GitMark::Changed),
            ("MM", GitMark::Changed),
            (".T", GitMark::Changed),
            ("A.", GitMark::Added),
            ("AM", GitMark::Added),
            ("AD", GitMark::Deleted),
            (".D", GitMark::Deleted),
            ("D.", GitMark::Deleted),
            ("R.", GitMark::Renamed),
            ("RM", GitMark::Renamed),
            ("C.", GitMark::Renamed),
            ("??", GitMark::Untracked),
            ("UU", GitMark::Conflict),
            ("AA", GitMark::Conflict),
            ("DU", GitMark::Conflict),
        ];
        for (pair, mark) in cases {
            assert_eq!(GitMark::of_entry(&entry(pair, "a")), mark, "{pair}");
        }
    }

    #[test]
    fn letters_are_one_char() {
        for mark in [
            GitMark::Changed,
            GitMark::Renamed,
            GitMark::Added,
            GitMark::Untracked,
            GitMark::Deleted,
            GitMark::Conflict,
        ] {
            assert_eq!(mark.letter().chars().count(), 1, "{mark:?}");
        }
    }

    #[test]
    fn the_strongest_mark_wins_in_order() {
        let order = [
            GitMark::Untracked,
            GitMark::Added,
            GitMark::Changed,
            GitMark::Deleted,
            GitMark::Conflict,
        ];
        for (n, weak) in order.iter().enumerate() {
            for strong in &order[n..] {
                assert_eq!(weak.stronger(*strong), *strong);
                assert_eq!(strong.stronger(*weak), *strong);
            }
        }
        assert_eq!(
            GitMark::Changed.stronger(GitMark::Renamed),
            GitMark::Changed
        );
    }

    #[test]
    fn a_directory_takes_the_strongest_mark_under_it() {
        let marks = GitMarks::new(
            repo("/r"),
            &[
                entry("??", "src/new.rs"),
                entry(".M", "src/lib.rs"),
                entry(".D", "src/deep/gone.rs"),
                entry("R.", "docs/moved.md"),
                entry("A.", "docs/added.md"),
                entry("??", "notes/a/b/c.txt"),
            ],
        );
        let at = |path: &str| marks.get(Path::new(path));
        assert_eq!(at("/r/src"), Some(GitMark::Deleted));
        assert_eq!(at("/r/src/deep"), Some(GitMark::Deleted));
        assert_eq!(at("/r/src/lib.rs"), Some(GitMark::Changed));
        assert_eq!(at("/r/src/new.rs"), Some(GitMark::Untracked));
        assert_eq!(at("/r/docs"), Some(GitMark::Changed));
        assert_eq!(at("/r/docs/moved.md"), Some(GitMark::Renamed));
        assert_eq!(at("/r/notes"), Some(GitMark::Untracked));
        assert_eq!(at("/r/notes/a/b"), Some(GitMark::Untracked));
        assert_eq!(at("/r/notes/a/b/c.txt"), Some(GitMark::Untracked));
        assert_eq!(at("/r/other"), None);
        assert_eq!(at("/r"), None);
        assert_eq!(at("/"), None);
        assert_eq!(at("/x/src"), None);
    }

    #[test]
    fn one_path_listed_twice_keeps_the_stronger() {
        let marks = GitMarks::new(repo("/r"), &[entry("D.", "a"), entry("??", "a")]);
        assert_eq!(marks.get(Path::new("/r/a")), Some(GitMark::Deleted));
    }
}
