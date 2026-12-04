use std::borrow::Cow;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use crate::document::DocumentId;
use crate::explorer_git::GitMark;
use crate::file_icon::FileIcon;
use crate::git_tree::ChangeGroup;
use crate::jump::Spot;
use crate::projects::ProjectAt;
use crate::rows::Guide;

/// The gap drawn between two shown columns, and between the matched
/// cells of a haystack.
pub const GAP: &str = "  ";

/// What a picker row's cell is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellStyle {
    Normal,
    /// The status text color.
    Dim,
    Modified,
    Error,
    Warning,
    Info,
    Hint,
    Mark,
    /// A directory's name in the explorer.
    Dir,
    /// A git change letter: added or untracked, changed, deleted or
    /// conflicted.
    Added,
    Changed,
    Deleted,
    /// A symbol kind's icon, or its tag with icons off, in the syntax
    /// color of the kind's capture; in the status text color when `dim`.
    /// The text is the tag.
    Kind {
        kind: u32,
        dim: bool,
    },
    /// A fold marker: open or folded, in the status text color. The text
    /// is `▾` or `▸` and what follows.
    Fold {
        open: bool,
    },
    /// What a folded row shows after its name: `…` with what precedes.
    Folded,
    /// Struck through: a deprecated name.
    Struck,
    /// An explorer entry's git state: its icon, or its letter with icons
    /// off, in the state's color. The text is the letter.
    Git(GitMark),
    /// A file or directory's type icon with icons on, in its color; with
    /// icons off the text, `▸` for a directory and nothing for a file.
    File(FileIcon),
    /// The remote icon before a project on an ssh host with icons on;
    /// with icons off the text, nothing.
    Remote,
    /// A git status group's header name, in the group's color; in the
    /// status text color when `dim`, as a context row. A row with it is
    /// drawn as the group's section bar.
    Group {
        group: ChangeGroup,
        dim: bool,
    },
    /// A git status group's icon with icons on, in the group's color;
    /// with icons off the text, nothing.
    GroupIcon(ChangeGroup),
    /// A tree row's guides, drawn as lines over the text's two spaces
    /// per part; fainter on a `context` row.
    Guides {
        context: bool,
    },
}

/// One cell of a row; the query matches the `matched` cells. `hits` are
/// char ranges of the text drawn in `picker-match` whatever the query.
/// A `CellStyle::Guides` cell's `guides` are its parts in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub text: Box<str>,
    pub style: CellStyle,
    pub matched: bool,
    pub hits: Box<[Range<usize>]>,
    pub guides: Box<[Guide]>,
}

impl Cell {
    #[must_use]
    pub fn new(text: impl Into<Box<str>>, style: CellStyle, matched: bool) -> Self {
        Self {
            text: text.into(),
            style,
            matched,
            hits: Box::default(),
            guides: Box::default(),
        }
    }

    /// A tree row's `guides`, two spaces each, not matched.
    #[must_use]
    pub fn guides(guides: Vec<Guide>, context: bool) -> Self {
        let text = "  ".repeat(guides.len());
        Self {
            guides: guides.into(),
            ..Self::styled(text, CellStyle::Guides { context })
        }
    }

    /// The text, guides drawn as box-drawing characters: how the cell
    /// reads as plain text.
    #[must_use]
    pub fn sketch(&self) -> Cow<'_, str> {
        if self.guides.is_empty() {
            Cow::Borrowed(&self.text)
        } else {
            Cow::Owned(self.guides.iter().map(|guide| guide.sketch()).collect())
        }
    }

    /// With `hits` drawn in `picker-match`.
    #[must_use]
    pub fn with_hits(self, hits: impl Into<Box<[Range<usize>]>>) -> Self {
        Self {
            hits: hits.into(),
            ..self
        }
    }

    /// Matched, drawn as plain text.
    #[must_use]
    pub fn matched(text: impl Into<Box<str>>) -> Self {
        Self::new(text, CellStyle::Normal, true)
    }

    /// Not matched, drawn in `style`.
    #[must_use]
    pub fn styled(text: impl Into<Box<str>>, style: CellStyle) -> Self {
        Self::new(text, style, false)
    }

    /// The type icon of the file `name`, a name or a path, not matched.
    #[must_use]
    pub fn file_icon(name: &str) -> Self {
        Self::icon(FileIcon::for_name(name, false))
    }

    /// `icon`'s cell, its text the mark shown with icons off.
    #[must_use]
    pub fn icon(icon: FileIcon) -> Self {
        Self::styled(icon.text(), CellStyle::File(icon))
    }

    #[must_use]
    pub fn chars(&self) -> usize {
        self.text.chars().count()
    }
}

/// Which end of a cell too wide for its column is cut, with `…` there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    Left,
    Right,
}

/// Where a cell shorter than its column sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// One column of a kind's rows: at most `max` cells wide; the `fill`
/// column takes the room the others leave. An `inline` column's cell is
/// drawn just before the next column's cell, inside that column's width,
/// with no gap: their texts are cut and padded as one, so a row's lead
/// (a tree's guides) can differ in width from row to row. A query word
/// `%<name>:<text>` matches the cell of the column with that `name`.
/// An `icon` column holds `CellStyle::File` or `CellStyle::Remote`
/// cells: one cell wide with icons on, as wide as its texts with icons
/// off; an inline one is drawn with a space after its icon and counts as
/// `INLINE_ICON` cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Column {
    pub max: Option<usize>,
    pub cut: Cut,
    pub fill: bool,
    pub align: Align,
    pub inline: bool,
    pub icon: bool,
    pub name: Option<&'static str>,
}

impl Column {
    /// As wide as its widest cell, shrinking when the row is short of
    /// room.
    pub(crate) const fn path() -> Self {
        Self {
            max: None,
            cut: Cut::Left,
            fill: false,
            align: Align::Left,
            inline: false,
            icon: false,
            name: None,
        }
    }

    /// As `path`, cut at the right.
    pub(crate) const fn shrink() -> Self {
        Self {
            cut: Cut::Right,
            ..Self::path()
        }
    }

    /// As wide as its widest cell up to `max`.
    pub(crate) const fn up_to(max: usize) -> Self {
        Self {
            max: Some(max),
            cut: Cut::Right,
            fill: false,
            align: Align::Left,
            inline: false,
            icon: false,
            name: None,
        }
    }

    pub(crate) const fn fill(cut: Cut) -> Self {
        Self {
            max: None,
            cut,
            fill: true,
            align: Align::Left,
            inline: false,
            icon: false,
            name: None,
        }
    }

    /// A file type icon before a path.
    pub(crate) const fn icon() -> Self {
        Self {
            icon: true,
            ..Self::up_to(1)
        }
    }

    /// Drawn before the next column's cell, in its width.
    pub(crate) const fn inline() -> Self {
        Self {
            inline: true,
            ..Self::up_to(0)
        }
    }

    /// A file type icon drawn inline before the next column's cell.
    pub(crate) const fn inline_icon() -> Self {
        Self {
            icon: true,
            ..Self::inline()
        }
    }

    /// Its cells right aligned.
    pub(crate) const fn right(self) -> Self {
        Self {
            align: Align::Right,
            ..self
        }
    }

    /// Matched alone by `%<name>:` words.
    pub(crate) const fn named(self, name: &'static str) -> Self {
        Self {
            name: Some(name),
            ..self
        }
    }
}

/// The cells each column takes in a row of `room` cells, 0 for one not
/// shown, from the columns' `widths` (the widest cell of each, cut to its
/// `max`). Empty columns are not shown; the others keep their width and a
/// gap between them. A column without `max` shrinks when they do not fit,
/// the `fill` column takes what is left and is not shown without room.
/// With `icons` an icon column is one cell wide.
#[must_use]
pub fn layout(columns: &[Column], widths: &[usize], room: usize, icons: bool) -> Vec<usize> {
    let width = |n: usize| {
        if columns[n].inline {
            0
        } else if icons && columns[n].icon {
            1
        } else {
            widths.get(n).copied().unwrap_or(0)
        }
    };
    let shown: Vec<usize> = (0..columns.len()).filter(|&n| width(n) > 0).collect();
    let mut out = vec![0; columns.len()];
    let fill = shown.iter().copied().find(|&n| columns[n].fill);
    let fixed: Vec<usize> = shown.iter().copied().filter(|&n| Some(n) != fill).collect();
    let gaps = GAP.len() * fixed.len().saturating_sub(1);
    let set: usize = fixed
        .iter()
        .filter(|&&n| columns[n].max.is_some())
        .map(|&n| width(n))
        .sum();
    let mut left = room.saturating_sub(gaps + set);
    for &n in &fixed {
        out[n] = if columns[n].max.is_some() {
            width(n)
        } else {
            let take = width(n).min(left).max(1);
            left = left.saturating_sub(take);
            take
        };
    }
    if let Some(n) = fill {
        let used: usize = out.iter().sum::<usize>() + gaps;
        let gap = if fixed.is_empty() { 0 } else { GAP.len() };
        out[n] = room.saturating_sub(used + gap);
    }
    out
}

/// What choosing an item opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An absolute path.
    Path(PathBuf),
    Document(DocumentId),
    Command(CommandEntry),
    /// A jump list entry or a place a language server named.
    Spot(Spot),
    /// The mark `name`.
    Mark {
        name: char,
        spot: Spot,
    },
    /// A recent project's root, to start a Querion in.
    Project(ProjectAt),
    /// Code action `index` of the list asked for with `seq`; a disabled
    /// one says why instead.
    Action {
        seq: u64,
        index: usize,
        disabled: Option<String>,
    },
    /// A branch or tag and its commit.
    Ref {
        kind: querion_git::RefKind,
        name: String,
        target: querion_git::ObjectId,
    },
    /// Every ref, for the git log's filter.
    AllRefs,
    /// A remote to push to, by name.
    Remote(String),
    /// A password in the keyring.
    Password(querion_db_protocol::KeyringItem),
    /// A connection of `databases.toml`, by name.
    Connection(String),
    /// A format `database_export` writes.
    ExportFormat(querion_db_protocol::Format),
    /// The row that opens the form of a new connection.
    NewConnection,
    /// A running container that holds a database.
    Container(Box<crate::database::docker::Picked>),
    /// A field of the connection form.
    FormField(crate::database::ConnectionField),
    /// A row of the git status picker: a file of `group`, or with `dir`
    /// a folder or, at the root, the group's header; `path` absolute.
    Change {
        group: ChangeGroup,
        path: PathBuf,
        dir: bool,
    },
    /// Symbol `symbol` of the open outline, and where its name is.
    Symbol {
        symbol: usize,
        spot: Spot,
    },
    /// A file picker prefix, to type.
    Prefix(super::Prefix),
    /// A language server's state or message: what its preview shows, and
    /// copies.
    ServerMessage {
        title: String,
        text: String,
    },
    /// A file a commit changed, to open as it was in the commit.
    CommitFile(Box<crate::git_commit_files::CommitFile>),
    /// A folder of the files a commit changed, `path` absolute.
    CommitDir {
        path: PathBuf,
    },
}

/// A command palette row beside its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    pub run: Run,
    /// The key sequences bound to it, or a `:` command's aliases,
    /// `, `-joined; empty when none.
    pub keys: String,
    pub doc: &'static str,
}

/// How a palette row runs its command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Registered(&'static str),
    /// A `:` command; one needing an argument opens the `:` line with its
    /// name typed.
    Typed {
        name: &'static str,
        needs_argument: bool,
    },
}

/// One row to choose: its cells in the kind's columns and what it opens.
/// `bonus` is added to the matcher's score.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub cells: Box<[Cell]>,
    pub target: Target,
    pub bonus: u32,
}

impl Item {
    #[must_use]
    pub fn new(cells: impl Into<Box<[Cell]>>, target: Target) -> Self {
        Self {
            cells: cells.into(),
            target,
            bonus: 0,
        }
    }

    /// The cells that are not empty, joined by the gap.
    #[must_use]
    pub fn label(&self) -> String {
        let cells: Vec<&str> = self
            .cells
            .iter()
            .map(|cell| &*cell.text)
            .filter(|text| !text.is_empty())
            .collect();
        cells.join(GAP)
    }
}

/// The cells an inline icon and the space after it take with icons on.
pub(crate) const INLINE_ICON: usize = 2;

/// The widest cell of each column, cut to its `max`; the cells of the
/// inline columns before a column count as part of its cell, and an
/// inline column's own width stays 0.
pub(crate) fn widen(widths: &mut Vec<usize>, columns: &[Column], items: &[Item]) {
    if widths.len() < columns.len() {
        widths.resize(columns.len(), 0);
    }
    for item in items {
        let mut lead = 0;
        for (n, column) in columns.iter().enumerate() {
            let cell = item.cells.get(n).map_or(0, Cell::chars);
            if column.inline {
                lead += if column.icon {
                    cell.max(INLINE_ICON)
                } else {
                    cell
                };
                continue;
            }
            let chars = lead + cell;
            lead = 0;
            let chars = column.max.map_or(chars, |max| chars.min(max));
            widths[n] = widths[n].max(chars);
        }
    }
}

/// A picker's items in append-only chunks: a copy is a few `Arc`s and an
/// index stays valid while more chunks arrive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Items {
    /// Each chunk with the index of its first item.
    chunks: Vec<(usize, Arc<[Item]>)>,
    len: usize,
}

impl Items {
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[must_use]
    pub fn get(&self, n: usize) -> Option<&Item> {
        let chunk = self.chunks.partition_point(|(start, _)| *start <= n);
        let (start, items) = self.chunks.get(chunk.checked_sub(1)?)?;
        items.get(n - start)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Item> {
        self.chunks.iter().flat_map(|(_, items)| items.iter())
    }

    /// The index of the first item with `target`.
    #[must_use]
    pub fn position(&self, target: &Target) -> Option<usize> {
        self.iter().position(|item| item.target == *target)
    }

    /// The items from `range.start` up to `range.end`, with their indices.
    pub(crate) fn range(&self, range: Range<usize>) -> impl Iterator<Item = (usize, &Item)> {
        let first = self
            .chunks
            .partition_point(|(start, _)| *start <= range.start)
            .saturating_sub(1);
        self.chunks
            .get(first..)
            .unwrap_or_default()
            .iter()
            .flat_map(|(start, items)| {
                items
                    .iter()
                    .enumerate()
                    .map(move |(n, item)| (start + n, item))
            })
            .skip_while(move |(n, _)| *n < range.start)
            .take_while(move |(n, _)| *n < range.end)
    }

    /// Whether `before` is these items or the same chunks with fewer
    /// appended: not when the items were replaced since.
    pub(crate) fn extends(&self, before: &Self) -> bool {
        before.chunks.len() <= self.chunks.len()
            && before
                .chunks
                .iter()
                .zip(&self.chunks)
                .all(|((a, old), (b, new))| a == b && Arc::ptr_eq(old, new))
    }

    /// Each item replaced by what `change` makes of it, in the same order
    /// and chunks.
    pub(crate) fn map(&self, mut change: impl FnMut(&Item) -> Item) -> Self {
        Self {
            chunks: self
                .chunks
                .iter()
                .map(|(start, items)| (*start, items.iter().map(&mut change).collect()))
                .collect(),
            len: self.len,
        }
    }

    pub(crate) fn push(&mut self, chunk: Vec<Item>) {
        if chunk.is_empty() {
            return;
        }
        let len = chunk.len();
        self.chunks.push((self.len, chunk.into()));
        self.len += len;
    }
}

impl FromIterator<Item> for Items {
    fn from_iter<I: IntoIterator<Item = Item>>(iter: I) -> Self {
        let mut items = Self::default();
        items.push(iter.into_iter().collect());
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(cells: &[&str]) -> Item {
        Item::new(
            cells
                .iter()
                .map(|text| Cell::matched(*text))
                .collect::<Vec<_>>(),
            Target::Path(PathBuf::from("/x")),
        )
    }

    #[test]
    fn widths_are_the_widest_cell_up_to_the_max() {
        let columns = [Column::path(), Column::up_to(3), Column::fill(Cut::Right)];
        let mut widths = Vec::new();
        widen(&mut widths, &columns, &[item(&["ab", "abcdef", "x"])]);
        assert_eq!(widths, [2, 3, 1]);
        widen(
            &mut widths,
            &columns,
            &[item(&["\u{e9}t\u{e9}s", "a"]), item(&[])],
        );
        assert_eq!(widths, [4, 3, 1]);
    }

    #[test]
    fn columns_keep_their_width_and_the_fill_takes_the_rest() {
        let palette = [
            Column::up_to(32),
            Column::up_to(24),
            Column::fill(Cut::Right),
        ];
        assert_eq!(layout(&palette, &[10, 5, 40], 40, false), [10, 5, 21]);
        assert_eq!(layout(&palette, &[10, 5, 40], 17, false), [10, 5, 0]);
        assert_eq!(layout(&palette, &[10, 5, 40], 8, false), [10, 5, 0]);
        assert_eq!(layout(&palette, &[10, 0, 40], 20, false), [10, 0, 8]);
        let files = [Column::fill(Cut::Left)];
        assert_eq!(layout(&files, &[100], 30, false), [30]);
        assert_eq!(layout(&files, &[0], 30, false), [0]);
    }

    #[test]
    fn a_path_column_shrinks_to_keep_the_others() {
        let buffers = [
            Column::path(),
            Column::up_to(3),
            Column::up_to(6),
            Column::up_to(6),
        ];
        assert_eq!(layout(&buffers, &[30, 3, 2, 0], 50, false), [30, 3, 2, 0]);
        assert_eq!(layout(&buffers, &[30, 3, 2, 0], 20, false), [11, 3, 2, 0]);
        assert_eq!(layout(&buffers, &[30, 3, 2, 0], 3, false), [1, 3, 2, 0]);
        let spots = [Column::path(), Column::fill(Cut::Right)];
        assert_eq!(layout(&spots, &[12, 40], 30, false), [12, 16]);
        assert_eq!(layout(&spots, &[40, 40], 30, false), [30, 0]);
    }

    #[test]
    fn inline_cells_count_in_the_next_column() {
        let columns = [
            Column::inline(),
            Column::inline(),
            Column::shrink(),
            Column::up_to(7).right(),
        ];
        let mut widths = Vec::new();
        widen(
            &mut widths,
            &columns,
            &[
                item(&["│ ├╴", "▾ ", "name", "12"]),
                item(&["", "  ", "longer", "3"]),
            ],
        );
        assert_eq!(widths, [0, 0, 10, 2]);
        assert_eq!(layout(&columns, &widths, 30, false), [0, 0, 10, 2]);
        assert_eq!(layout(&columns, &widths, 8, false), [0, 0, 4, 2]);
    }

    #[test]
    fn an_icon_column_is_one_cell_with_icons_and_its_texts_without() {
        let columns = [Column::icon(), Column::fill(Cut::Left)];
        let mut widths = Vec::new();
        widen(&mut widths, &columns, &[item(&["", "src/main.rs"])]);
        assert_eq!(widths, [0, 11]);
        assert_eq!(layout(&columns, &widths, 20, true), [1, 17]);
        assert_eq!(layout(&columns, &widths, 20, false), [0, 20]);
        widen(&mut widths, &columns, &[item(&["▸", "src"])]);
        assert_eq!(layout(&columns, &widths, 20, false), [1, 17]);
        assert_eq!(layout(&columns, &widths, 20, true), [1, 17]);
    }

    #[test]
    fn labels_join_the_cells_that_are_not_empty() {
        assert_eq!(item(&["a", "", "b c"]).label(), "a  b c");
        assert_eq!(item(&[]).label(), "");
    }
}
