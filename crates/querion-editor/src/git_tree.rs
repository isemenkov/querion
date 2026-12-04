//! The git status picker's rows as a tree: a header row per group of
//! changes (conflicts, staged, work tree changes, untracked files), then
//! that group's files under their folders, a folder whose only child is
//! one folder shown as one row. The commit files picker's rows are the
//! same tree under no header, its folders with the summed line counts of
//! their files. The folds are kept by group and folder path.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher};
use querion_git::{ChangedFile, EntryKind, FileChange, StatusEntry};

use crate::file_icon::FileIcon;
use crate::git_commit_files::CommitFile;
use crate::picker::tree::{FOLDED, Folds, NAME_CELL, Node, Tree, haystack};
use crate::picker::{Cell, CellChar, CellStyle, GIT_STATUS, Item, Parsed, Target, parse_filters};

/// A group of the status picker's rows, in the order they show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangeGroup {
    Conflicts,
    Staged,
    Changes,
    Untracked,
}

impl ChangeGroup {
    pub const ALL: [Self; 4] = [
        Self::Conflicts,
        Self::Staged,
        Self::Changes,
        Self::Untracked,
    ];

    /// As its header row names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Conflicts => "Conflicts",
            Self::Staged => "Staged",
            Self::Changes => "Changes",
            Self::Untracked => "Untracked",
        }
    }
}

/// One row of a changed file: its group, its path relative to the root,
/// its change letter and the path it was renamed or copied from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChangeFile {
    pub(crate) group: ChangeGroup,
    pub(crate) path: PathBuf,
    pub(crate) letter: String,
    pub(crate) old: Option<PathBuf>,
}

fn letter_style(letter: &str, group: ChangeGroup) -> CellStyle {
    match letter.chars().next() {
        _ if group == ChangeGroup::Untracked => CellStyle::Dim,
        _ if group == ChangeGroup::Conflicts => CellStyle::Deleted,
        Some('A') => CellStyle::Added,
        Some('M' | 'R' | 'T' | 'C') => CellStyle::Changed,
        Some('D' | 'U') => CellStyle::Deleted,
        _ => CellStyle::Normal,
    }
}

/// The rows of `entries`: a conflicted file in `Conflicts` with both its
/// letters; else a row in `Staged` for changes in the index and one in
/// `Changes` for those in the work tree, or in `Untracked` for a file git
/// does not track. A rename's old path goes with its `R` or `C` row.
pub(crate) fn change_files<'a>(
    entries: impl IntoIterator<Item = &'a StatusEntry>,
) -> Vec<ChangeFile> {
    let mut files = Vec::new();
    for entry in entries {
        let mut push = |group, letter: String| {
            let old = entry.old.clone().filter(|_| letter.starts_with(['R', 'C']));
            files.push(ChangeFile {
                group,
                path: entry.path.clone(),
                letter,
                old,
            });
        };
        match entry.kind {
            EntryKind::Conflicted => {
                let letters = entry.index.into_iter().chain(entry.worktree).collect();
                push(ChangeGroup::Conflicts, letters);
            }
            EntryKind::Untracked => push(ChangeGroup::Untracked, "?".to_owned()),
            _ => {
                if let Some(letter) = entry.index {
                    push(ChangeGroup::Staged, letter.to_string());
                }
                match entry.worktree {
                    Some('?') => push(ChangeGroup::Untracked, "?".to_owned()),
                    Some(letter) => push(ChangeGroup::Changes, letter.to_string()),
                    None => {}
                }
            }
        }
    }
    files
}

/// Lines added and deleted by a commit's text files; `text` false while
/// only binary files are counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Sums {
    added: u64,
    deleted: u64,
    text: bool,
}

impl Sums {
    fn of(file: &ChangedFile) -> Self {
        match (file.added, file.deleted) {
            (Some(added), Some(deleted)) => Self {
                added,
                deleted,
                text: true,
            },
            _ => Self::default(),
        }
    }

    const fn plus(self, other: Self) -> Self {
        Self {
            added: self.added + other.added,
            deleted: self.deleted + other.deleted,
            text: self.text || other.text,
        }
    }

    fn add_to(sums: &mut Option<Self>, more: Option<Self>) {
        if let Some(more) = more {
            *sums = Some(sums.unwrap_or_default().plus(more));
        }
    }

    fn text(self) -> String {
        if self.text {
            format!("+{} −{}", self.added, self.deleted)
        } else {
            "-".to_owned()
        }
    }
}

fn count(n: Option<u64>) -> String {
    n.map_or_else(|| "-".to_owned(), |n| n.to_string())
}

const fn commit_style(change: FileChange) -> CellStyle {
    match change {
        FileChange::Added => CellStyle::Added,
        FileChange::Deleted => CellStyle::Deleted,
        FileChange::Modified
        | FileChange::Renamed
        | FileChange::Copied
        | FileChange::TypeChanged => CellStyle::Changed,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Header {
        count: usize,
    },
    /// A folder; a commit's with the sums of the files under it.
    Dir {
        sums: Option<Sums>,
    },
    File {
        letter: String,
        old: Option<String>,
    },
    Commit(Box<CommitFile>),
}

/// One node: its group, none in a commit's tree, what it is, the name
/// shown and its path relative to the root, empty for a header.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    group: Option<ChangeGroup>,
    kind: Kind,
    name: String,
    path: PathBuf,
}

/// A file row the tree is built from.
trait Leaf {
    /// Where it sits, relative to the root.
    fn path(&self) -> &Path;
    fn kind(&self) -> Kind;
    /// What it adds to its folders' sums.
    fn sums(&self) -> Option<Sums>;
}

impl Leaf for ChangeFile {
    fn path(&self) -> &Path {
        &self.path
    }

    fn kind(&self) -> Kind {
        Kind::File {
            letter: self.letter.clone(),
            old: self
                .old
                .as_ref()
                .map(|old| old.to_string_lossy().into_owned()),
        }
    }

    fn sums(&self) -> Option<Sums> {
        None
    }
}

impl Leaf for CommitFile {
    fn path(&self) -> &Path {
        &self.file.path
    }

    fn kind(&self) -> Kind {
        Kind::Commit(Box::new(self.clone()))
    }

    fn sums(&self) -> Option<Sums> {
        Some(Sums::of(&self.file))
    }
}

/// The folders and files of one group while the tree is built.
#[derive(Debug)]
struct Folder<'a, T> {
    dirs: BTreeMap<String, Self>,
    files: Vec<(String, &'a T)>,
}

impl<T> Default for Folder<'_, T> {
    fn default() -> Self {
        Self {
            dirs: BTreeMap::new(),
            files: Vec::new(),
        }
    }
}

impl<'a, T: Leaf> Folder<'a, T> {
    fn insert(&mut self, file: &'a T) {
        let names: Vec<String> = file
            .path()
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        let Some((name, dirs)) = names.split_last() else {
            return;
        };
        let mut folder = self;
        for dir in dirs {
            folder = folder.dirs.entry(dir.clone()).or_default();
        }
        folder.files.push((name.clone(), file));
    }
}

/// The folded nodes of a tree, by group (none in a commit's tree) and
/// path.
pub(crate) type FoldKeys = BTreeSet<(Option<ChangeGroup>, PathBuf)>;

/// The changed files of the repository at `root` as a tree: the status
/// picker's under a header per group, a commit's under no header.
#[derive(Debug, Clone)]
pub struct ChangeTree {
    root: PathBuf,
    changes: Vec<Change>,
    tree: Tree,
    /// Each node by group, whether it is a header or folder, and path.
    index: BTreeMap<(Option<ChangeGroup>, bool, PathBuf), usize>,
    folds: FoldKeys,
    files: usize,
}

impl ChangeTree {
    /// No rows yet, `folds` folded once they come.
    #[must_use]
    pub fn new(root: PathBuf, folds: FoldKeys) -> Self {
        Self {
            root,
            changes: Vec::new(),
            tree: Tree::default(),
            index: BTreeMap::new(),
            folds,
            files: 0,
        }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The file rows, in every group.
    #[must_use]
    pub const fn files(&self) -> usize {
        self.files
    }

    pub(crate) const fn tree(&self) -> &Tree {
        &self.tree
    }

    pub(crate) const fn folds(&self) -> &FoldKeys {
        &self.folds
    }

    /// The rows of `files` in place of the old, the folds kept by group
    /// and path.
    pub(crate) fn set_files(&mut self, files: &[ChangeFile]) {
        self.changes.clear();
        let mut nodes = Vec::new();
        for group in ChangeGroup::ALL {
            let mut folder = Folder::default();
            let mut count = 0;
            for file in files.iter().filter(|file| file.group == group) {
                folder.insert(file);
                count += 1;
            }
            if count == 0 {
                continue;
            }
            let at = self.changes.len();
            self.changes.push(Change {
                group: Some(group),
                kind: Kind::Header { count },
                name: group.name().to_owned(),
                path: PathBuf::new(),
            });
            nodes.push(Node {
                parent: None,
                depth: 0,
                end: at + 1,
            });
            self.flatten(&folder, Some(group), Path::new(""), Some(at), &mut nodes);
            nodes[at].end = nodes.len();
        }
        self.finish(nodes, files.len());
    }

    /// The rows of a commit's `files` in place of the old, under no
    /// header, the folds kept by path.
    pub(crate) fn set_commit_files(&mut self, files: &[CommitFile]) {
        self.changes.clear();
        let mut nodes = Vec::new();
        let mut folder = Folder::default();
        for file in files {
            folder.insert(file);
        }
        self.flatten(&folder, None, Path::new(""), None, &mut nodes);
        self.finish(nodes, files.len());
    }

    fn finish(&mut self, nodes: Vec<Node>, files: usize) {
        self.files = files;
        self.index = self
            .changes
            .iter()
            .enumerate()
            .map(|(n, change)| {
                let dir = change.is_dir();
                ((change.group, dir, change.path.clone()), n)
            })
            .collect();
        self.tree.set_nodes(nodes);
        for n in 0..self.changes.len() {
            let change = &self.changes[n];
            if self.tree.has_children(n)
                && self.folds.contains(&(change.group, change.path.clone()))
            {
                self.tree.set_folded(n, true);
            }
        }
    }

    /// The folders of `folder`, each by name and a chain of single
    /// folders as one, then its files by name, under node `parent`; the
    /// sums of the files under it.
    fn flatten<T: Leaf>(
        &mut self,
        folder: &Folder<'_, T>,
        group: Option<ChangeGroup>,
        prefix: &Path,
        parent: Option<usize>,
        nodes: &mut Vec<Node>,
    ) -> Option<Sums> {
        let depth = parent.map_or(0, |up| nodes[up].depth + 1);
        let mut sums = None;
        for (name, sub) in &folder.dirs {
            let mut name = name.clone();
            let mut path = prefix.join(&name);
            let mut sub = sub;
            while sub.files.is_empty() && sub.dirs.len() == 1 {
                let Some((next, inner)) = sub.dirs.iter().next() else {
                    break;
                };
                name.push('/');
                name.push_str(next);
                path.push(next);
                sub = inner;
            }
            let at = self.changes.len();
            self.changes.push(Change {
                group,
                kind: Kind::Dir { sums: None },
                name,
                path: path.clone(),
            });
            nodes.push(Node {
                parent,
                depth,
                end: at + 1,
            });
            let inner = self.flatten(sub, group, &path, Some(at), nodes);
            self.changes[at].kind = Kind::Dir { sums: inner };
            Sums::add_to(&mut sums, inner);
            nodes[at].end = nodes.len();
        }
        let mut files: Vec<&(String, &T)> = folder.files.iter().collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, file) in files {
            Sums::add_to(&mut sums, file.sums());
            let at = self.changes.len();
            self.changes.push(Change {
                group,
                kind: file.kind(),
                name: name.clone(),
                path: file.path().to_path_buf(),
            });
            nodes.push(Node {
                parent,
                depth,
                end: at + 1,
            });
        }
        sums
    }

    fn key_of(&self, target: &Target) -> Option<(Option<ChangeGroup>, bool, PathBuf)> {
        let relative = |path: &Path| Some(path.strip_prefix(&self.root).ok()?.to_path_buf());
        match target {
            Target::Change { group, path, dir } => Some((Some(*group), *dir, relative(path)?)),
            Target::CommitDir { path } => Some((None, true, relative(path)?)),
            Target::CommitFile(file) if file.root == self.root => {
                Some((None, false, file.file.path.clone()))
            }
            _ => None,
        }
    }

    /// The node `target` is the row of.
    pub(crate) fn node_of(&self, target: &Target) -> Option<usize> {
        self.index.get(&self.key_of(target)?).copied()
    }

    /// The node of `target`, else of the nearest folder above it in its
    /// group, else of its group's header.
    pub(crate) fn node_near(&self, target: &Target) -> Option<usize> {
        let (group, dir, mut path) = self.key_of(target)?;
        if let Some(&n) = self.index.get(&(group, dir, path.clone())) {
            return Some(n);
        }
        while path.pop() {
            if let Some(&n) = self.index.get(&(group, true, path.clone())) {
                return Some(n);
            }
        }
        None
    }

    /// Whether node `n` is a header or a folder.
    pub(crate) fn is_dir(&self, n: usize) -> bool {
        self.changes.get(n).is_some_and(Change::is_dir)
    }

    /// Whether node `n` is a group's header.
    pub(crate) fn is_header(&self, n: usize) -> bool {
        self.changes
            .get(n)
            .is_some_and(|change| matches!(change.kind, Kind::Header { .. }))
    }

    /// The group of node `n`.
    pub(crate) fn group(&self, n: usize) -> Option<ChangeGroup> {
        self.changes.get(n)?.group
    }

    /// The first file row.
    pub(crate) fn first_file(&self) -> Option<usize> {
        (0..self.changes.len()).find(|&n| !self.is_dir(n))
    }

    /// The first file row no fold hides, else the first file row.
    pub(crate) fn first_unfolded_file(&self) -> Option<usize> {
        let hidden = |n: usize| {
            let mut up = self.tree.parent(n);
            while let Some(m) = up {
                if self.tree.is_folded(m) {
                    return true;
                }
                up = self.tree.parent(m);
            }
            false
        };
        (0..self.changes.len())
            .find(|&n| !self.is_dir(n) && !hidden(n))
            .or_else(|| self.first_file())
    }

    /// The files `target` stands for, in their order: itself, or every
    /// file under a folder or header in its group; by absolute path.
    pub(crate) fn files_of(&self, target: &Target) -> Vec<PathBuf> {
        let Some(n) = self.node_of(target) else {
            return Vec::new();
        };
        let end = self.tree.node(n).map_or(n + 1, |node| node.end);
        (n..end)
            .filter(|&m| !self.is_dir(m))
            .map(|m| self.root.join(&self.changes[m].path))
            .collect()
    }

    /// What row `n` stands for.
    pub(crate) fn target(&self, n: usize) -> Target {
        let change = &self.changes[n];
        let path = if change.path.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.root.join(&change.path)
        };
        match (&change.kind, change.group) {
            (Kind::Commit(file), _) => Target::CommitFile(file.clone()),
            (_, Some(group)) => Target::Change {
                group,
                path,
                dir: change.is_dir(),
            },
            (_, None) => Target::CommitDir { path },
        }
    }

    /// The text a query matches of node `n`: a file's path, `old -> new`
    /// for a commit's rename or copy; `None` for a folder or header.
    fn haystack_of(&self, n: usize) -> Option<String> {
        let change = &self.changes[n];
        match &change.kind {
            Kind::Header { .. } | Kind::Dir { .. } => None,
            Kind::File { .. } => Some(change.path.to_string_lossy().into_owned()),
            Kind::Commit(file) => Some(match &file.file.old {
                Some(old) => format!("{} -> {}", old.display(), file.file.path.display()),
                None => file.file.path.to_string_lossy().into_owned(),
            }),
        }
    }

    /// The rows for `query`: with an empty query the tree, folds applied;
    /// otherwise the files whose path relative to the root matches it,
    /// `%path:` words too, with their folders and header as context rows,
    /// folds ignored.
    pub(crate) fn refresh(&mut self, query: &str) {
        if query.trim().is_empty() {
            self.tree.show_all();
            return;
        }
        let mut patterns = Vec::new();
        if let Parsed::Words { rest, filters } = parse_filters(query, &GIT_STATUS) {
            let pattern =
                |text: &str| Pattern::parse(text, CaseMatching::Smart, Normalization::Smart);
            if !rest.trim().is_empty() {
                patterns.push(pattern(&rest));
            }
            patterns.extend(filters.iter().map(|filter| pattern(&filter.atom)));
        } else {
            self.tree.show_matches(&[], |_| Vec::new());
            return;
        }
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut chars = Vec::new();
        let paths: Vec<Option<String>> = (0..self.changes.len())
            .map(|n| self.haystack_of(n))
            .collect();
        let scores: Vec<Option<u32>> = paths
            .iter()
            .map(|path| {
                let path = path.as_deref()?;
                patterns.iter().try_fold(0, |sum: u32, pattern| {
                    let score = pattern.score(haystack(path, &mut chars), &mut matcher)?;
                    Some(sum.saturating_add(score))
                })
            })
            .collect();
        let changes = &self.changes;
        let mut found = Vec::new();
        self.tree.show_matches(&scores, |n| {
            let Some(path) = paths[n].as_deref() else {
                return Vec::new();
            };
            found.clear();
            for pattern in &patterns {
                pattern.indices(haystack(path, &mut chars), &mut matcher, &mut found);
            }
            found.sort_unstable();
            found.dedup();
            let offset = path.chars().count() - changes[n].name.chars().count();
            found
                .iter()
                .filter_map(|&index| (index as usize).checked_sub(offset))
                .map(|index| CellChar {
                    cell: NAME_CELL,
                    index,
                })
                .collect()
        });
    }

    /// The rows as picker items: guides, fold marker, icon and name
    /// inline, then the folded mark (a header's count first), a rename's
    /// old path, in a commit's tree `+a −d`, and the change letter.
    #[must_use]
    pub fn items(&self) -> Vec<Item> {
        let leads = self.tree.leads();
        let mut items = Vec::with_capacity(leads.len());
        for (row, lead) in leads.into_iter().enumerate() {
            let Some(n) = self.tree.row_node(row) else {
                continue;
            };
            let change = &self.changes[n];
            let context = self.tree.is_context(row);
            let folded = if lead.folded { FOLDED } else { "" };
            let empty = || Cell::styled("", CellStyle::Normal);
            let name_style = |style| if context { CellStyle::Dim } else { style };
            let file_icon =
                || Cell::styled("", CellStyle::File(FileIcon::for_name(&change.name, false)));
            let (icon, name, mark, detail, counts, letter) = match &change.kind {
                Kind::Header { count } => {
                    let group = change.group.unwrap_or(ChangeGroup::Changes);
                    (
                        Cell::styled("", CellStyle::GroupIcon(group)),
                        Cell::styled(
                            change.name.as_str(),
                            CellStyle::Group {
                                group,
                                dim: context,
                            },
                        ),
                        Cell::styled(
                            format!(" {count}{folded}"),
                            if lead.folded {
                                CellStyle::Folded
                            } else {
                                CellStyle::Dim
                            },
                        ),
                        empty(),
                        None,
                        empty(),
                    )
                }
                Kind::Dir { sums } => (
                    Cell::styled("", CellStyle::File(FileIcon::Folder)),
                    Cell::styled(change.name.as_str(), name_style(CellStyle::Dir)),
                    Cell::styled(folded, CellStyle::Folded),
                    empty(),
                    sums.map(|sums| Cell::styled(sums.text(), CellStyle::Dim)),
                    empty(),
                ),
                Kind::File { letter, old } => (
                    file_icon(),
                    Cell::styled(change.name.as_str(), CellStyle::Normal),
                    empty(),
                    Cell::styled(old.as_deref().unwrap_or_default(), CellStyle::Dim),
                    None,
                    Cell::styled(
                        letter.as_str(),
                        letter_style(letter, change.group.unwrap_or(ChangeGroup::Changes)),
                    ),
                ),
                Kind::Commit(file) => (
                    file_icon(),
                    Cell::styled(change.name.as_str(), CellStyle::Normal),
                    empty(),
                    Cell::styled(
                        file.file
                            .old
                            .as_ref()
                            .map_or_default(|old| old.to_string_lossy().into_owned()),
                        CellStyle::Dim,
                    ),
                    Some(Cell::styled(
                        format!("+{} −{}", count(file.file.added), count(file.file.deleted)),
                        CellStyle::Dim,
                    )),
                    Cell::styled(
                        file.file.change.letter().to_string(),
                        commit_style(file.file.change),
                    ),
                ),
            };
            let mut cells = vec![lead.guides, lead.fold, icon, name, mark, detail];
            if change.group.is_none() {
                cells.push(counts.unwrap_or_else(empty));
            }
            cells.push(letter);
            items.push(Item::new(cells, self.target(n)));
        }
        items
    }
}

impl Change {
    const fn is_dir(&self) -> bool {
        !matches!(self.kind, Kind::File { .. } | Kind::Commit(_))
    }
}

impl Folds for ChangeTree {
    fn tree(&self) -> &Tree {
        &self.tree
    }

    fn set_fold(&mut self, n: usize, folded: bool) {
        if !self.tree.set_folded(n, folded) {
            return;
        }
        let Some(change) = self.changes.get(n) else {
            return;
        };
        let key = (change.group, change.path.clone());
        if folded {
            self.folds.insert(key);
        } else {
            self.folds.remove(&key);
        }
    }

    fn forget_folds(&mut self) {
        self.folds.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: EntryKind, letters: &str, path: &str) -> StatusEntry {
        let letter = |c: char| (c != '.').then_some(c);
        let mut chars = letters.chars();
        let (x, y) = (chars.next().unwrap_or('.'), chars.next().unwrap_or('.'));
        StatusEntry {
            kind,
            index: letter(x),
            worktree: letter(y),
            path: PathBuf::from(path),
            old: None,
        }
    }

    fn tree(entries: &[StatusEntry]) -> ChangeTree {
        let mut tree = ChangeTree::new(PathBuf::from("/r"), BTreeSet::new());
        tree.set_files(&change_files(entries));
        tree.refresh("");
        tree
    }

    /// Each row's lead, name, folded mark and letter.
    fn rows(tree: &ChangeTree) -> Vec<String> {
        tree.items()
            .iter()
            .map(|item| {
                let lead: String = item.cells[..=4].iter().map(|cell| cell.sketch()).collect();
                let letter = &item.cells[6].text;
                format!("{lead} {letter}").trim_end().to_owned()
            })
            .collect()
    }

    #[test]
    fn groups_show_in_order_with_counts_folders_first() {
        let tree = tree(&[
            entry(EntryKind::Untracked, "??", "z.md"),
            entry(EntryKind::Changed, "MM", "src/b.rs"),
            entry(EntryKind::Changed, ".M", "src/a/x.rs"),
            entry(EntryKind::Conflicted, "UU", "c.rs"),
            entry(EntryKind::Changed, "A.", "a.rs"),
        ]);
        assert_eq!(
            rows(&tree),
            [
                "▾ Conflicts 1",
                "└╴  c.rs UU",
                "▾ Staged 2",
                "├╴▾ src",
                "│ └╴  b.rs M",
                "└╴  a.rs A",
                "▾ Changes 2",
                "└╴▾ src",
                "  ├╴▾ a",
                "  │ └╴  x.rs M",
                "  └╴  b.rs M",
                "▾ Untracked 1",
                "└╴  z.md ?",
            ]
        );
        assert_eq!(tree.files(), 6);
        let items = tree.items();
        assert_eq!(items[4].cells[6].style, CellStyle::Changed);
        assert_eq!(items[0].cells[6].style, CellStyle::Normal);
        assert_eq!(items[1].cells[6].style, CellStyle::Deleted);
        assert_eq!(items[12].cells[6].style, CellStyle::Dim);
        assert_eq!(
            items[4].target,
            Target::Change {
                group: ChangeGroup::Staged,
                path: PathBuf::from("/r/src/b.rs"),
                dir: false
            }
        );
        assert_eq!(
            items[2].target,
            Target::Change {
                group: ChangeGroup::Staged,
                path: PathBuf::from("/r"),
                dir: true
            }
        );
    }

    #[test]
    fn single_folder_chains_compact_and_a_folder_with_files_does_not() {
        let tree = tree(&[
            entry(EntryKind::Changed, ".M", "a/b/c/x.rs"),
            entry(EntryKind::Changed, ".M", "a/b/c/y.rs"),
            entry(EntryKind::Changed, ".M", "p/q/z.rs"),
            entry(EntryKind::Changed, ".M", "p/w.rs"),
        ]);
        assert_eq!(
            rows(&tree),
            [
                "▾ Changes 4",
                "├╴▾ a/b/c",
                "│ ├╴  x.rs M",
                "│ └╴  y.rs M",
                "└╴▾ p",
                "  ├╴▾ q",
                "  │ └╴  z.rs M",
                "  └╴  w.rs M",
            ]
        );
        let near = tree.node_near(&Target::Change {
            group: ChangeGroup::Changes,
            path: PathBuf::from("/r/a/b/c/gone.rs"),
            dir: false,
        });
        assert_eq!(near, Some(1));
        let files = tree.files_of(&tree.target(4));
        assert_eq!(
            files,
            [PathBuf::from("/r/p/q/z.rs"), PathBuf::from("/r/p/w.rs")]
        );
    }

    #[test]
    fn a_rename_shows_its_old_path_and_an_index_removal_is_also_untracked() {
        let mut renamed = entry(EntryKind::Renamed, "RM", "new.rs");
        renamed.old = Some(PathBuf::from("old.rs"));
        let tree = tree(&[renamed, entry(EntryKind::Changed, "D?", "kept")]);
        let items = tree.items();
        let detail: Vec<&str> = items.iter().map(|item| &*item.cells[5].text).collect();
        assert_eq!(detail, ["", "", "old.rs", "", "", "", ""]);
        assert_eq!(
            rows(&tree),
            [
                "▾ Staged 2",
                "├╴  kept D",
                "└╴  new.rs R",
                "▾ Changes 1",
                "└╴  new.rs M",
                "▾ Untracked 1",
                "└╴  kept ?",
            ]
        );
    }

    #[test]
    fn folds_keep_by_group_and_path_across_new_files() {
        let mut tree = tree(&[
            entry(EntryKind::Changed, "M.", "src/a.rs"),
            entry(EntryKind::Changed, ".M", "src/b.rs"),
        ]);
        assert_eq!(tree.fold(1), Some(1));
        tree.refresh("");
        assert_eq!(rows(&tree)[1], "└╴▸ src …");
        tree.set_files(&change_files(&[
            entry(EntryKind::Changed, "M.", "src/a.rs"),
            entry(EntryKind::Changed, "M.", "src/c.rs"),
            entry(EntryKind::Changed, ".M", "src/b.rs"),
        ]));
        tree.refresh("");
        assert_eq!(
            rows(&tree),
            [
                "▾ Staged 2",
                "└╴▸ src …",
                "▾ Changes 1",
                "└╴▾ src",
                "  └╴  b.rs M"
            ]
        );
        tree.fold(0);
        tree.refresh("");
        assert_eq!(rows(&tree)[0], "▸ Staged 2 …");
        tree.fold_all(false);
        tree.refresh("");
        assert_eq!(rows(&tree).len(), 7);
    }

    #[test]
    fn a_query_matches_paths_with_folders_as_context() {
        let mut tree = tree(&[
            entry(EntryKind::Changed, ".M", "crates/querion-editor/src/a.rs"),
            entry(EntryKind::Changed, ".M", "crates/querion-ui/src/b.rs"),
            entry(EntryKind::Changed, ".M", "editor.md"),
        ]);
        tree.refresh("querion-editor");
        let items = tree.items();
        let names: Vec<&str> = items.iter().map(|item| &*item.cells[3].text).collect();
        assert_eq!(names, ["Changes", "crates", "querion-editor/src", "a.rs"]);
        assert_eq!(tree.tree().matched(), 1);
        assert!((0..3).all(|row| tree.tree().is_context(row)));
        assert_eq!(items[1].cells[3].style, CellStyle::Dim);
        assert_eq!(tree.tree().indices(3), []);
        tree.refresh("a.rs");
        assert_eq!(
            tree.tree().indices(3),
            [0, 1, 2, 3].map(|index| CellChar {
                cell: NAME_CELL,
                index
            })
        );
        tree.refresh("%path:-ui !%path:x");
        assert_eq!(tree.tree().matched(), 1);
        tree.refresh("%nope:x");
        assert_eq!(tree.tree().rows(), 0);
    }

    fn commit_file(
        change: FileChange,
        path: &str,
        old: Option<&str>,
        lines: Option<u64>,
    ) -> CommitFile {
        let id = |n: usize| {
            querion_git::ObjectId::parse(&format!("{n:040x}")).unwrap_or_else(|| panic!("{n}"))
        };
        CommitFile {
            root: PathBuf::from("/r"),
            id: id(2),
            parent: Some(id(1)),
            file: ChangedFile {
                change,
                path: PathBuf::from(path),
                old: old.map(PathBuf::from),
                new: None,
                before: None,
                added: lines,
                deleted: lines.map(|n| n + 1),
            },
        }
    }

    fn commit_tree(files: &[CommitFile]) -> ChangeTree {
        let mut tree = ChangeTree::new(PathBuf::from("/r"), FoldKeys::new());
        tree.set_commit_files(files);
        tree.refresh("");
        tree
    }

    /// Each row's lead and name, folded mark, old path, counts and letter.
    fn commit_rows(tree: &ChangeTree) -> Vec<String> {
        tree.items()
            .iter()
            .map(|item| {
                let lead: String = item.cells[..=4].iter().map(|cell| cell.sketch()).collect();
                let [old, counts, letter] = [5, 6, 7].map(|n| &*item.cells[n].text);
                format!("{lead} [{old}] [{counts}] {letter}")
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn a_commits_files_show_under_their_folders_with_sums_and_no_header() {
        let tree = commit_tree(&[
            commit_file(FileChange::Modified, "src/b.rs", None, Some(2)),
            commit_file(FileChange::Renamed, "src/a/x.rs", Some("old/x.rs"), Some(1)),
            commit_file(FileChange::Deleted, "gone.rs", None, Some(0)),
            commit_file(FileChange::Added, "src/img.png", None, None),
            commit_file(FileChange::Added, "art/a/b.png", None, None),
        ]);
        assert_eq!(
            commit_rows(&tree),
            [
                "▾ art/a [] [-]",
                "└╴  b.png [] [+- −-] A",
                "▾ src [] [+3 −5]",
                "├╴▾ a [] [+1 −2]",
                "│ └╴  x.rs [old/x.rs] [+1 −2] R",
                "├╴  b.rs [] [+2 −3] M",
                "└╴  img.png [] [+- −-] A",
                "  gone.rs [] [+0 −1] D",
            ]
        );
        assert_eq!(tree.files(), 5);
        let items = tree.items();
        assert_eq!(items[4].cells[7].style, CellStyle::Changed);
        assert_eq!(items[7].cells[7].style, CellStyle::Deleted);
        assert_eq!(items[1].cells[7].style, CellStyle::Added);
        assert_eq!(items[2].cells[6].style, CellStyle::Dim);
        assert_eq!(items[4].cells[5].style, CellStyle::Dim);
        assert_eq!(
            items[2].target,
            Target::CommitDir {
                path: PathBuf::from("/r/src")
            }
        );
        let Target::CommitFile(file) = &items[4].target else {
            panic!("{:?}", items[4].target);
        };
        assert_eq!(file.file.path, Path::new("src/a/x.rs"));
        assert_eq!(tree.node_of(&items[4].target), Some(4));
        assert_eq!(tree.node_of(&items[2].target), Some(2));
        assert_eq!(tree.first_file(), Some(1));
        assert!(!tree.is_header(0));
    }

    #[test]
    fn a_commits_folded_folder_keeps_its_sums_and_folds_keep_by_path() {
        let files = [
            commit_file(FileChange::Modified, "src/a.rs", None, Some(1)),
            commit_file(FileChange::Modified, "src/b.rs", None, Some(1)),
            commit_file(FileChange::Modified, "c.rs", None, Some(1)),
        ];
        let mut tree = commit_tree(&files);
        assert_eq!(tree.fold(1), Some(0));
        tree.refresh("");
        assert_eq!(
            commit_rows(&tree),
            ["▸ src … [] [+2 −4]", "  c.rs [] [+1 −2] M"]
        );
        assert_eq!(
            tree.folds(),
            &FoldKeys::from([(None, PathBuf::from("src"))])
        );
        let mut next = ChangeTree::new(PathBuf::from("/r"), tree.folds().clone());
        next.set_commit_files(&files[..1]);
        next.refresh("");
        assert_eq!(commit_rows(&next), ["▸ src … [] [+1 −2]"]);
    }

    #[test]
    fn a_commit_query_matches_paths_and_old_paths_with_folders_as_context() {
        let mut tree = commit_tree(&[
            commit_file(
                FileChange::Renamed,
                "src/new.rs",
                Some("lib/old.rs"),
                Some(1),
            ),
            commit_file(FileChange::Modified, "src/main.rs", None, Some(1)),
            commit_file(FileChange::Modified, "readme.md", None, Some(1)),
        ]);
        tree.refresh("old");
        let names = |tree: &ChangeTree| -> Vec<String> {
            tree.items()
                .iter()
                .map(|item| item.cells[3].text.to_string())
                .collect()
        };
        assert_eq!(names(&tree), ["src", "new.rs"]);
        assert!(tree.tree().is_context(0));
        assert_eq!(tree.tree().indices(1), []);
        assert_eq!(tree.tree().matched(), 1);
        tree.refresh("main");
        assert_eq!(names(&tree), ["src", "main.rs"]);
        assert_eq!(
            tree.tree().indices(1),
            [0, 1, 2, 3].map(|index| CellChar {
                cell: NAME_CELL,
                index
            })
        );
        tree.refresh("%path:readme");
        assert_eq!(names(&tree), ["readme.md"]);
    }
}
