//! The git status picker's rows as a tree: a header row per group of
//! changes (conflicts, staged, work tree changes, untracked files), then
//! that group's files under their folders, a folder whose only child is
//! one folder shown as one row. The folds are kept by group and folder
//! path.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use glyph_git::{EntryKind, StatusEntry};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher};

use crate::file_icon::FileIcon;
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Header { count: usize },
    Dir,
    File { letter: String, old: Option<String> },
}

/// One node: its group, what it is, the name shown and its path relative
/// to the root, empty for a header.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    group: ChangeGroup,
    kind: Kind,
    name: String,
    path: PathBuf,
}

/// The folders and files of one group while the tree is built.
#[derive(Debug, Default)]
struct Folder<'a> {
    dirs: BTreeMap<String, Folder<'a>>,
    files: Vec<(String, &'a ChangeFile)>,
}

impl<'a> Folder<'a> {
    fn insert(&mut self, file: &'a ChangeFile) {
        let names: Vec<String> = file
            .path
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

/// The changed files of the repository at `root` as a tree.
#[derive(Debug, Clone)]
pub struct ChangeTree {
    root: PathBuf,
    changes: Vec<Change>,
    tree: Tree,
    /// Each node by group, whether it is a header or folder, and path.
    index: BTreeMap<(ChangeGroup, bool, PathBuf), usize>,
    /// The folded headers and folders, by group and path.
    folds: BTreeSet<(ChangeGroup, PathBuf)>,
    files: usize,
}

impl ChangeTree {
    /// No rows yet, `folds` folded once they come.
    #[must_use]
    pub fn new(root: PathBuf, folds: BTreeSet<(ChangeGroup, PathBuf)>) -> Self {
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

    pub(crate) const fn folds(&self) -> &BTreeSet<(ChangeGroup, PathBuf)> {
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
                group,
                kind: Kind::Header { count },
                name: group.name().to_owned(),
                path: PathBuf::new(),
            });
            nodes.push(Node {
                parent: None,
                depth: 0,
                end: at + 1,
            });
            self.flatten(&folder, group, Path::new(""), at, &mut nodes);
            nodes[at].end = nodes.len();
        }
        self.files = files.len();
        self.index = self
            .changes
            .iter()
            .enumerate()
            .map(|(n, change)| {
                let dir = !matches!(change.kind, Kind::File { .. });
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
    /// folders as one, then its files by name, under node `parent`.
    fn flatten(
        &mut self,
        folder: &Folder<'_>,
        group: ChangeGroup,
        prefix: &Path,
        parent: usize,
        nodes: &mut Vec<Node>,
    ) {
        let depth = nodes[parent].depth + 1;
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
                kind: Kind::Dir,
                name,
                path: path.clone(),
            });
            nodes.push(Node {
                parent: Some(parent),
                depth,
                end: at + 1,
            });
            self.flatten(sub, group, &path, at, nodes);
            nodes[at].end = nodes.len();
        }
        let mut files: Vec<&(String, &ChangeFile)> = folder.files.iter().collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, file) in files {
            let at = self.changes.len();
            self.changes.push(Change {
                group,
                kind: Kind::File {
                    letter: file.letter.clone(),
                    old: file
                        .old
                        .as_ref()
                        .map(|old| old.to_string_lossy().into_owned()),
                },
                name: name.clone(),
                path: file.path.clone(),
            });
            nodes.push(Node {
                parent: Some(parent),
                depth,
                end: at + 1,
            });
        }
    }

    fn key_of(&self, target: &Target) -> Option<(ChangeGroup, bool, PathBuf)> {
        let Target::Change { group, path, dir } = target else {
            return None;
        };
        let relative = path.strip_prefix(&self.root).ok()?;
        Some((*group, *dir, relative.to_path_buf()))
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
        self.changes
            .get(n)
            .is_some_and(|change| !matches!(change.kind, Kind::File { .. }))
    }

    /// Whether node `n` is a group's header.
    pub(crate) fn is_header(&self, n: usize) -> bool {
        self.changes
            .get(n)
            .is_some_and(|change| matches!(change.kind, Kind::Header { .. }))
    }

    /// The group of node `n`.
    pub(crate) fn group(&self, n: usize) -> Option<ChangeGroup> {
        self.changes.get(n).map(|change| change.group)
    }

    /// The first file row.
    pub(crate) fn first_file(&self) -> Option<usize> {
        (0..self.changes.len()).find(|&n| !self.is_dir(n))
    }

    /// The files `target` stands for, in their order: itself, or every
    /// file under a folder or header in its group; with their absolute
    /// paths.
    pub(crate) fn files_of(&self, target: &Target) -> Vec<(ChangeGroup, PathBuf)> {
        let Some(n) = self.node_of(target) else {
            return Vec::new();
        };
        let end = self.tree.node(n).map_or(n + 1, |node| node.end);
        (n..end)
            .filter(|&m| !self.is_dir(m))
            .map(|m| (self.changes[m].group, self.root.join(&self.changes[m].path)))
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
        Target::Change {
            group: change.group,
            path,
            dir: self.is_dir(n),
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
            .map(|n| (!self.is_dir(n)).then(|| self.changes[n].path.to_string_lossy().into_owned()))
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
    /// old path and the change letter.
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
            let [icon, name, mark, detail, letter] = match &change.kind {
                Kind::Header { count } => [
                    Cell::styled("", CellStyle::GroupIcon(change.group)),
                    Cell::styled(
                        change.name.as_str(),
                        CellStyle::Group {
                            group: change.group,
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
                    empty(),
                ],
                Kind::Dir => [
                    Cell::styled("", CellStyle::File(FileIcon::Folder)),
                    Cell::styled(change.name.as_str(), name_style(CellStyle::Dir)),
                    Cell::styled(folded, CellStyle::Folded),
                    empty(),
                    empty(),
                ],
                Kind::File { letter, old } => [
                    Cell::styled("", CellStyle::File(FileIcon::for_name(&change.name, false))),
                    Cell::styled(change.name.as_str(), CellStyle::Normal),
                    empty(),
                    Cell::styled(old.as_deref().unwrap_or_default(), CellStyle::Dim),
                    Cell::styled(letter.as_str(), letter_style(letter, change.group)),
                ],
            };
            let cells = [lead.guides, lead.fold, icon, name, mark, detail, letter];
            items.push(Item::new(cells, self.target(n)));
        }
        items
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
            [
                (ChangeGroup::Changes, PathBuf::from("/r/p/q/z.rs")),
                (ChangeGroup::Changes, PathBuf::from("/r/p/w.rs")),
            ]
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
            entry(EntryKind::Changed, ".M", "crates/glyph-editor/src/a.rs"),
            entry(EntryKind::Changed, ".M", "crates/glyph-ui/src/b.rs"),
            entry(EntryKind::Changed, ".M", "editor.md"),
        ]);
        tree.refresh("glyph-editor");
        let items = tree.items();
        let names: Vec<&str> = items.iter().map(|item| &*item.cells[3].text).collect();
        assert_eq!(names, ["Changes", "crates", "glyph-editor/src", "a.rs"]);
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
        tree.refresh("%path:ui !%path:x");
        assert_eq!(tree.tree().matched(), 1);
        tree.refresh("%nope:x");
        assert_eq!(tree.tree().rows(), 0);
    }
}
