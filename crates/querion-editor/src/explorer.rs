//! The file explorer: one directory at a
//! time over the panes, `/` to filter it, `tab` to search every file
//! below it, the picker's preview beside it, each entry's git state and
//! marks for open documents and their diagnostics.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use querion_config::{Key, KeyCode, Modifiers};

use crate::editor::Editor;
use crate::error::EditorError;
use crate::explorer_git::{GitMark, GitMarks};
use crate::file_icon::FileIcon;
use crate::file_ops::{FileOp, Plan, check_name, extension_start, free_name};
use crate::git::Repo;
use crate::input::{KeyPress, has_command_modifier, printable};
use crate::layout::Axis;
use crate::line::LineInput;
use crate::mode::Mode;
use crate::picker::{
    Align, Cell, CellChar, CellStyle, Column, Cut, Item, Items, PickerId, PickerKind, Ranked,
    Target,
};
use crate::request::{Place, Request};

/// The hint row.
pub const EXPLORER_HINTS: &str = "ret open  h up  / filter  tab deep  v preview  ? keys";

/// Every key, as `?` lists them in the rows: the keys, then what they do.
pub const EXPLORER_KEYS: &[(&str, &str)] = &[
    ("j k  down up  C-n C-p", "next / previous row"),
    ("g g  G  home end", "first / last row"),
    ("C-d C-u  pagedown pageup", "half page / page down, up"),
    ("l  right  ret", "enter the directory, open the file"),
    ("C-v  C-s", "open the file in a split right / below"),
    (
        "h  left  backspace",
        "up to the parent, out of the deep search",
    ),
    ("/", "filter: ret keeps it, esc clears it"),
    ("tab", "search every file below"),
    ("v  A-p", "preview"),
    ("a", "new file; a name ending in / makes a directory"),
    (
        "r  R",
        "rename, the caret before the extension / at the end",
    ),
    ("space  A-a", "mark the row / every row shown"),
    (
        "y  x",
        "take the marked rows, else the row, to copy / to move",
    ),
    ("p", "paste what was taken into this directory"),
    ("d", "trash the marked rows, else the row"),
    ("S-up S-down  S-pageup S-pagedown", "scroll the preview"),
    (".", "hidden and ignored entries"),
    (
        "~  -  _",
        "home, the document's directory, the project root",
    ),
    (
        "q  esc  C-c",
        "close; esc first leaves an edit, a filter, what was taken",
    ),
];

/// The cells of a row: the entry's type icon (`▸` for a directory with
/// icons off), the name, a symlink's target, the git state, `●` open or
/// `●+` modified, errors and warnings counted.
pub const EXPLORER_COLUMNS: [Column; 7] = [
    Column {
        max: Some(1),
        cut: Cut::Right,
        fill: false,
        align: Align::Left,
        inline: false,
        icon: true,
        name: None,
    },
    Column {
        max: None,
        cut: Cut::Left,
        fill: true,
        align: Align::Left,
        inline: false,
        icon: false,
        name: Some("name"),
    },
    Column {
        max: Some(32),
        cut: Cut::Left,
        fill: false,
        align: Align::Left,
        inline: false,
        icon: false,
        name: None,
    },
    Column {
        max: Some(1),
        cut: Cut::Right,
        fill: false,
        align: Align::Left,
        inline: false,
        icon: false,
        name: None,
    },
    Column {
        max: Some(2),
        cut: Cut::Right,
        fill: false,
        align: Align::Left,
        inline: false,
        icon: false,
        name: None,
    },
    Column {
        max: Some(6),
        cut: Cut::Right,
        fill: false,
        align: Align::Left,
        inline: false,
        icon: false,
        name: None,
    },
    Column {
        max: Some(6),
        cut: Cut::Right,
        fill: false,
        align: Align::Left,
        inline: false,
        icon: false,
        name: None,
    },
];

const NAME_COLUMN: usize = 1;
const GIT_COLUMN: usize = 3;
const LINK_ARROW: &str = "→ ";

/// What a directory entry is; a symlink is what it points to, `Other`
/// when that is gone or neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Other,
}

/// One entry of a listed directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub kind: EntryKind,
    /// A symlink's target as it reads.
    pub link: Option<String>,
}

/// `a` against `b` with runs of digits compared as numbers, so `a2`
/// comes before `a10`, and letters case folded; names equal that way
/// keep their byte order.
#[must_use]
pub fn natural_cmp(left: &str, right: &str) -> Ordering {
    let mut lefts = left.chars().peekable();
    let mut rights = right.chars().peekable();
    loop {
        match (lefts.peek().copied(), rights.peek().copied()) {
            (None, None) => return left.cmp(right),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(one), Some(other)) if one.is_ascii_digit() && other.is_ascii_digit() => {
                let one = digits(&mut lefts);
                let other = digits(&mut rights);
                let one = one.trim_start_matches('0');
                let other = other.trim_start_matches('0');
                let order = one.len().cmp(&other.len()).then_with(|| one.cmp(other));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(one), Some(other)) => {
                lefts.next();
                rights.next();
                let order = one.to_lowercase().cmp(other.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

fn digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut run = String::new();
    while let Some(c) = chars.next_if(char::is_ascii_digit) {
        run.push(c);
    }
    run
}

/// Directories first, then the rest, each in `natural_cmp` order.
pub fn sort_entries(entries: &mut [DirEntry]) {
    entries.sort_by(|a, b| {
        (b.kind == EntryKind::Dir)
            .cmp(&(a.kind == EntryKind::Dir))
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
}

/// Where the listing for the rows is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listing {
    Done,
    /// More rows are coming.
    Coming,
    /// Asked again: the rows shown stay until the first answer replaces
    /// them.
    Replacing,
}

/// Whether row keys, the filter line or a row's name get the keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExplorerMode {
    Rows,
    Filter,
    /// A new entry's or a renamed one's name is typed in its row.
    Edit,
}

/// What the row being edited makes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EditKind {
    Create,
    Rename {
        from: PathBuf,
    },
    /// A taken entry pasted under another name, its own being taken here.
    Paste {
        from: PathBuf,
        copy: bool,
    },
}

/// A name typed in a row, and why it cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RowEdit {
    input: LineInput,
    kind: EditKind,
    error: Option<String>,
}

/// The row being edited as the explorer draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditRow<'a> {
    pub text: &'a str,
    /// In chars from the start of `text`.
    pub cursor: usize,
    /// The row number: the selected row for a rename, the new row's for
    /// a new or pasted entry.
    pub row: usize,
    /// Whether the row is a new one under the selected row.
    pub inserted: bool,
    /// Why the name cannot be used.
    pub error: Option<&'a str>,
}

/// What a key asks of the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Done,
    Close,
    Open(PathBuf, Option<Axis>),
    Enter(PathBuf),
    Up,
    Home,
    DocumentDir,
    Root,
    ToggleDeep,
    TogglePreview,
    ToggleHidden,
    PreviewLines(isize),
    PreviewPages(isize),
    Create,
    Rename { end: bool },
    Apply,
    Take { copy: bool },
    Paste,
    Delete,
    Escape,
    Answer(bool),
    Edited,
    Other,
}

/// The open explorer: the directory listed, its rows and the filter.
#[derive(Debug, Clone)]
pub struct Explorer {
    id: PickerId,
    dir: PathBuf,
    items: Items,
    /// Per item, whether it is a directory.
    dirs: Vec<bool>,
    widths: Vec<usize>,
    listing: Listing,
    /// The generation of the newest `Request::ListDir` for the rows.
    listed: u64,
    error: Option<String>,
    filter: Option<LineInput>,
    mode: ExplorerMode,
    /// The id of the deep search's `Request::ListFiles` while it shows.
    pub(crate) deep: Option<PickerId>,
    ranked: Option<(u64, Ranked)>,
    generation: u64,
    asked: u64,
    selected: usize,
    scroll: usize,
    /// The rows under the path bar.
    room: usize,
    hidden: bool,
    help: bool,
    /// `g` was pressed, waiting for the second `g`.
    g: bool,
    /// The row to select when its item comes.
    keep: Option<PathBuf>,
    /// The preview's scroll and the item it is for.
    preview: Option<(usize, isize)>,
    /// The marked entries and whether each is a directory, kept through
    /// filters and listings.
    marks: BTreeMap<PathBuf, bool>,
    edit: Option<RowEdit>,
    /// The question the next key answers, shown in the hint row.
    question: Option<String>,
    /// The git state of the repository holding the directory.
    git: Option<GitMarks>,
    /// The generation of the newest `Request::ExplorerGitStatus`.
    git_read: u64,
    opened: Opened,
}

/// What the explorer was opened on, for opening it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opened {
    Dir,
    /// The working directory, for a document without a path.
    Working,
}

impl Explorer {
    fn new(id: PickerId, dir: PathBuf, hidden: bool, room: usize) -> Self {
        Self {
            id,
            dir,
            items: Items::default(),
            dirs: Vec::new(),
            widths: Vec::new(),
            listing: Listing::Done,
            listed: 0,
            error: None,
            filter: None,
            mode: ExplorerMode::Rows,
            deep: None,
            ranked: None,
            generation: 0,
            asked: 0,
            selected: 0,
            scroll: 0,
            room,
            hidden,
            help: false,
            g: false,
            keep: None,
            preview: None,
            marks: BTreeMap::new(),
            edit: None,
            question: None,
            git: None,
            git_read: 0,
            opened: Opened::Dir,
        }
    }

    /// The request reading the git state for the rows.
    pub(crate) fn read_git(&mut self) -> Request {
        self.git_read += 1;
        Request::ExplorerGitStatus {
            explorer: self.id,
            generation: self.git_read,
            dir: self.dir.clone(),
        }
    }

    /// Whether the git state read covers the directory listed.
    fn git_covers(&self) -> bool {
        self.git
            .as_ref()
            .is_some_and(|git| self.dir.starts_with(git.root()))
    }

    fn git_mark(&self, path: &Path) -> Option<GitMark> {
        self.git.as_ref()?.get(path)
    }

    /// Takes the git state read and marks the rows shown with it.
    fn set_git(&mut self, git: Option<GitMarks>) {
        self.git = git;
        let mut n = 0;
        let items = self.items.map(|item| {
            let dir = self.is_dir(n);
            n += 1;
            let mark = match &item.target {
                Target::Path(path) => self.git_mark(path),
                _ => None,
            };
            let mut item = item.clone();
            if let Some(name) = item.cells.get_mut(NAME_COLUMN) {
                name.style = name_style(dir, mark);
            }
            if let Some(cell) = item.cells.get_mut(GIT_COLUMN) {
                *cell = git_cell(mark);
            }
            item
        });
        self.items = items;
        self.widths.clear();
        for item in self.items.iter() {
            crate::picker::widen(
                &mut self.widths,
                &EXPLORER_COLUMNS,
                std::slice::from_ref(item),
            );
        }
    }

    /// Whether the item at `item` is marked.
    #[must_use]
    pub fn is_marked(&self, item: usize) -> bool {
        match self.items.get(item).map(|item| &item.target) {
            Some(Target::Path(path)) => self.marks.contains_key(path),
            _ => false,
        }
    }

    #[must_use]
    pub fn marked_count(&self) -> usize {
        self.marks.len()
    }

    /// The question the next key answers: `y` for yes.
    #[must_use]
    pub fn question(&self) -> Option<&str> {
        self.question.as_deref()
    }

    pub(crate) fn set_question(&mut self, question: Option<String>) {
        self.question = question;
    }

    /// The row whose name is being typed.
    #[must_use]
    pub fn edit_row(&self) -> Option<EditRow<'_>> {
        let edit = self.edit.as_ref()?;
        let inserted = !matches!(edit.kind, EditKind::Rename { .. });
        let row = match (inserted, self.selected()) {
            (false, Some(row)) => row,
            (false, None) => return None,
            (true, Some(row)) => row + 1,
            (true, None) => 0,
        };
        Some(EditRow {
            text: edit.input.text(),
            cursor: edit.input.cursor(),
            row,
            inserted,
            error: edit.error.as_deref(),
        })
    }

    fn path_of(&self, item: usize) -> Option<&Path> {
        match &self.items.get(item)?.target {
            Target::Path(path) => Some(path),
            _ => None,
        }
    }

    /// The marked entries in order, else the selected one, each with
    /// whether it is a directory.
    fn chosen(&self) -> Vec<(PathBuf, bool)> {
        if self.marks.is_empty() {
            self.selected_path()
                .map_or_default(|(path, dir)| vec![(path.to_path_buf(), dir)])
        } else {
            self.marks
                .iter()
                .map(|(path, &dir)| (path.clone(), dir))
                .collect()
        }
    }

    fn toggle_mark(&mut self) {
        let Some((path, dir)) = self
            .selected_path()
            .map(|(path, dir)| (path.to_path_buf(), dir))
        else {
            return;
        };
        if self.marks.remove(&path).is_none() {
            self.marks.insert(path, dir);
        }
        self.step_by(1);
    }

    fn mark_all(&mut self) {
        let shown: Vec<(PathBuf, bool)> = (0..self.len())
            .filter_map(|n| self.item_of(n))
            .filter_map(|item| Some((self.path_of(item)?.to_path_buf(), self.is_dir(item))))
            .collect();
        if shown.iter().all(|(path, _)| self.marks.contains_key(path)) {
            for (path, _) in &shown {
                self.marks.remove(path);
            }
        } else {
            self.marks.extend(shown);
        }
    }

    pub(crate) fn clear_marks(&mut self) {
        self.marks.clear();
    }

    pub(crate) fn clear_marks_of<'a>(&mut self, paths: impl Iterator<Item = &'a Path>) {
        for path in paths {
            self.marks.remove(path);
        }
    }

    /// Whether an entry named `name` is listed.
    fn listed(&self, name: &str) -> Option<bool> {
        (0..self.items.len()).find_map(|item| {
            let path = self.path_of(item)?;
            (path.file_name()? == name).then(|| self.is_dir(item))
        })
    }

    fn start_edit(&mut self, kind: EditKind, text: &str, cursor: Option<usize>) {
        let mut input = LineInput::default();
        input.set(text.to_owned());
        if let Some(cursor) = cursor {
            input.home();
            for _ in 0..cursor {
                input.right();
            }
        }
        self.edit = Some(RowEdit {
            input,
            kind,
            error: None,
        });
        self.mode = ExplorerMode::Edit;
        self.check_edit();
        self.show_selected();
    }

    fn end_edit(&mut self) {
        self.edit = None;
        self.mode = ExplorerMode::Rows;
        self.show_selected();
    }

    fn edit_line(&mut self, change: impl FnOnce(&mut LineInput)) {
        if let Some(edit) = &mut self.edit {
            change(&mut edit.input);
        }
        self.check_edit();
    }

    /// Checks the typed name against the rules and the listed entries.
    fn check_edit(&mut self) {
        let Some(edit) = &self.edit else {
            return;
        };
        let text = edit.input.text().to_owned();
        let own = match &edit.kind {
            EditKind::Rename { from } => from.file_name().and_then(|name| name.to_str()),
            EditKind::Create | EditKind::Paste { .. } => None,
        }
        .map(str::to_owned);
        let error = check_name(&text).err().or_else(|| {
            if own.as_deref() == Some(text.as_str()) {
                return None;
            }
            let trimmed = text.trim_end_matches('/');
            let (first, below) = match trimmed.split_once('/') {
                Some((first, _)) => (first, true),
                None => (trimmed, false),
            };
            match self.listed(first) {
                Some(_) if !below => Some(format!("{first} already exists")),
                Some(false) => Some(format!("{first} is not a directory")),
                _ => None,
            }
        });
        if let Some(edit) = &mut self.edit {
            edit.error = error;
        }
    }

    #[must_use]
    pub const fn id(&self) -> PickerId {
        self.id
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[must_use]
    pub const fn mode(&self) -> ExplorerMode {
        self.mode
    }

    /// The filter typed or kept, shown in its row; `None` hides the row.
    #[must_use]
    pub fn filter(&self) -> Option<&str> {
        self.filter.as_ref().map(LineInput::text)
    }

    /// In chars from the start of the filter.
    #[must_use]
    pub fn filter_cursor(&self) -> usize {
        self.filter.as_ref().map_or(0, LineInput::cursor)
    }

    fn query(&self) -> &str {
        self.filter().unwrap_or("")
    }

    /// Whether the rows are every file below the directory.
    #[must_use]
    pub const fn deep(&self) -> bool {
        self.deep.is_some()
    }

    #[must_use]
    pub const fn hidden(&self) -> bool {
        self.hidden
    }

    /// Whether the rows show the key list.
    #[must_use]
    pub const fn help(&self) -> bool {
        self.help
    }

    /// Why the directory could not be read.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[must_use]
    pub const fn items(&self) -> &Items {
        &self.items
    }

    /// The widest cell of each column, cut to its `max`.
    #[must_use]
    pub fn widths(&self) -> &[usize] {
        &self.widths
    }

    /// Whether more rows are coming or those shown are not yet for the
    /// filter.
    #[must_use]
    pub fn is_stale(&self) -> bool {
        self.listing != Listing::Done
            || (!self.query().is_empty() && self.shown_generation() < self.generation)
    }

    /// Whether the directory is listed and has no entries.
    #[must_use]
    pub fn is_empty_dir(&self) -> bool {
        self.listing == Listing::Done && self.items.is_empty() && self.error.is_none()
    }

    fn shown_generation(&self) -> u64 {
        self.ranked
            .as_ref()
            .map_or(0, |(generation, _)| *generation)
    }

    fn ranking(&self) -> Option<&Ranked> {
        if self.query().is_empty() {
            return None;
        }
        self.ranked.as_ref().map(|(_, ranked)| ranked)
    }

    /// The rows shown.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ranking()
            .map_or(self.items.len(), |ranked| ranked.rows.len())
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many items the rows come from: all the filter matched, or
    /// every item.
    #[must_use]
    pub fn matched(&self) -> usize {
        self.ranking()
            .map_or(self.items.len(), |ranked| ranked.total)
    }

    /// Row `n`'s item and its matched chars.
    #[must_use]
    pub fn row(&self, n: usize) -> Option<(&Item, &[CellChar])> {
        match self.ranking() {
            Some(ranked) => {
                let row = ranked.rows.get(n)?;
                Some((self.items.get(row.item)?, row.indices.as_slice()))
            }
            None => Some((self.items.get(n)?, &[])),
        }
    }

    /// The index in `items` of row `n`'s item.
    #[must_use]
    pub fn item_of(&self, n: usize) -> Option<usize> {
        match self.ranking() {
            Some(ranked) => ranked.rows.get(n).map(|row| row.item),
            None => (n < self.items.len()).then_some(n),
        }
    }

    fn row_of(&self, item: usize) -> Option<usize> {
        match self.ranking() {
            Some(ranked) => ranked.rows.iter().position(|row| row.item == item),
            None => (item < self.items.len()).then_some(item),
        }
    }

    /// Whether the item at `item` is a directory.
    #[must_use]
    pub fn is_dir(&self, item: usize) -> bool {
        self.dirs.get(item).copied().unwrap_or(false)
    }

    /// The selected row; `None` without rows.
    #[must_use]
    pub fn selected(&self) -> Option<usize> {
        (self.selected < self.len()).then_some(self.selected)
    }

    #[must_use]
    pub const fn scroll(&self) -> usize {
        self.scroll
    }

    /// The rows shown at once: the room under the path bar, the filter
    /// row left out.
    #[must_use]
    pub fn height(&self) -> usize {
        let inserted = self
            .edit
            .as_ref()
            .is_some_and(|edit| !matches!(edit.kind, EditKind::Rename { .. }));
        self.room
            .saturating_sub(usize::from(self.filter.is_some()))
            .saturating_sub(usize::from(inserted))
            .max(1)
    }

    /// The selected row's path and whether it is a directory.
    #[must_use]
    pub fn selected_path(&self) -> Option<(&Path, bool)> {
        let item = self.item_of(self.selected()?)?;
        match &self.items.get(item)?.target {
            Target::Path(path) => Some((path, self.is_dir(item))),
            _ => None,
        }
    }

    fn selected_item(&self) -> Option<usize> {
        self.item_of(self.selected()?)
    }

    pub(crate) fn preview_scroll(&self) -> isize {
        match (self.preview, self.selected_item()) {
            (Some((item, scroll)), Some(selected)) if item == selected => scroll,
            _ => 0,
        }
    }

    pub(crate) fn set_preview_scroll(&mut self, scroll: isize) {
        self.preview = self.selected_item().map(|item| (item, scroll));
    }

    pub(crate) fn set_room(&mut self, rows: usize) {
        self.room = rows;
        self.show_selected();
    }

    fn show_selected(&mut self) {
        let height = self.height();
        let last_top = self.len().saturating_sub(height);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + height {
            self.scroll = self.selected + 1 - height;
        }
        self.scroll = self.scroll.min(last_top);
    }

    fn keeping_selection(&mut self, change: impl FnOnce(&mut Self)) {
        let item = self.selected_item();
        change(self);
        let row = item.and_then(|item| self.row_of(item));
        self.selected = row.unwrap_or(0);
        self.show_selected();
    }

    /// Selects row `n`, as a click does.
    pub(crate) fn select(&mut self, n: usize) {
        if n < self.len() {
            self.keep = None;
            self.selected = n;
            self.show_selected();
        }
    }

    /// Scrolls the rows by `lines`, the selection kept in view.
    pub(crate) fn scroll_by(&mut self, lines: isize) {
        let height = self.height();
        let last_top = self.len().saturating_sub(height);
        self.scroll = self.scroll.saturating_add_signed(lines).min(last_top);
        if !self.is_empty() {
            self.keep = None;
            self.selected = self
                .selected
                .clamp(self.scroll, (self.scroll + height - 1).min(self.len() - 1));
        }
    }

    fn go_to(&mut self, row: usize) {
        if self.is_empty() {
            return;
        }
        self.keep = None;
        self.selected = row.min(self.len() - 1);
        self.show_selected();
    }

    fn step_by(&mut self, by: isize) {
        self.go_to(self.selected.saturating_add_signed(by));
    }

    fn half(&self) -> isize {
        isize::try_from((self.height() / 2).max(1)).unwrap_or(isize::MAX)
    }

    fn page(&self) -> isize {
        isize::try_from(self.height()).unwrap_or(isize::MAX)
    }

    /// Shows the directory `dir` with no rows until its listing comes;
    /// `keep` is selected when it is listed.
    fn reset(&mut self, dir: PathBuf, keep: Option<PathBuf>) {
        self.dir = dir;
        self.items = Items::default();
        self.dirs.clear();
        self.widths.clear();
        self.error = None;
        self.filter = None;
        self.mode = ExplorerMode::Rows;
        self.deep = None;
        self.ranked = None;
        self.generation += 1;
        self.selected = 0;
        self.scroll = 0;
        self.keep = keep;
        self.preview = None;
        self.edit = None;
        self.question = None;
    }

    /// The request listing the directory for the rows.
    fn list(&mut self) -> Request {
        self.listed += 1;
        self.listing = Listing::Coming;
        Request::ListDir {
            explorer: self.id,
            generation: self.listed,
            dir: self.dir.clone(),
            hidden: self.hidden,
        }
    }

    /// Lists the directory again; the rows stay until the answer and the
    /// selection stays on its path.
    fn relist(&mut self) -> Request {
        self.keep = self
            .selected_path()
            .map(|(path, _)| path.to_path_buf())
            .or_else(|| self.keep.take());
        let request = self.list();
        self.listing = Listing::Replacing;
        request
    }

    /// Lists the directory again with the selection on `select` once
    /// listed, or on its path.
    pub(crate) fn relist_on(&mut self, select: Option<PathBuf>) -> Request {
        let request = self.relist();
        if select.is_some() {
            self.keep = select;
        }
        request
    }

    /// Drops the rows a listing in `Listing::Replacing` showed until its
    /// first answer.
    fn replaced(&mut self) {
        if self.listing != Listing::Replacing {
            return;
        }
        self.listing = Listing::Coming;
        self.items = Items::default();
        self.dirs.clear();
        self.widths.clear();
        self.ranked = None;
        self.selected = 0;
        self.scroll = 0;
        self.generation += 1;
    }

    /// Appends rows; the first answer of a listing again replaces the
    /// rows shown until then.
    fn append(&mut self, chunk: Vec<Item>, dirs: Vec<bool>, done: bool) {
        let scroll = self.scroll;
        self.replaced();
        self.scroll = scroll;
        let start = self.items.len();
        let added = !chunk.is_empty();
        widen(&mut self.widths, &chunk);
        self.dirs.extend(dirs);
        self.keeping_selection(|explorer| explorer.items.push(chunk));
        if done {
            self.listing = Listing::Done;
        }
        if added && !self.query().is_empty() {
            self.generation += 1;
        }
        self.settle_keep(start);
    }

    fn settle_keep(&mut self, start: usize) {
        let Some(keep) = &self.keep else {
            return;
        };
        let found = (start..self.items.len()).find(|&n| {
            self.items
                .get(n)
                .is_some_and(|item| item.target == Target::Path(keep.clone()))
        });
        if let Some(row) = found.and_then(|item| self.row_of(item)) {
            self.keep = None;
            self.selected = row;
            self.show_selected();
        } else if self.listing == Listing::Done {
            self.keep = None;
        }
    }

    fn failed(&mut self, message: String) {
        self.replaced();
        self.listing = Listing::Done;
        self.keep = None;
        self.error = Some(message);
    }

    fn take_ranking(&mut self, generation: u64, ranked: Ranked) -> bool {
        if generation <= self.shown_generation() || generation > self.generation {
            return false;
        }
        self.keeping_selection(|explorer| explorer.ranked = Some((generation, ranked)));
        true
    }

    pub(crate) fn ask_again(&mut self) {
        self.asked = self.asked.min(self.shown_generation());
    }

    fn wanted_ranking(&mut self) -> Option<(u64, String)> {
        if self.query().is_empty() || self.asked >= self.generation {
            return None;
        }
        self.asked = self.generation;
        Some((self.generation, self.query().to_owned()))
    }

    fn edit_filter(&mut self, edit: impl FnOnce(&mut LineInput)) {
        let before = self.query().to_owned();
        self.keeping_selection(|explorer| {
            if let Some(filter) = &mut explorer.filter {
                edit(filter);
            }
        });
        if self.query() != before {
            self.generation += 1;
            self.selected = 0;
            self.scroll = 0;
        }
    }

    fn clear_filter(&mut self) {
        let had = !self.query().is_empty();
        self.keeping_selection(|explorer| explorer.filter = None);
        self.mode = ExplorerMode::Rows;
        if had {
            self.generation += 1;
        }
        self.show_selected();
    }

    pub(crate) fn insert(&mut self, text: &str) {
        match self.mode {
            ExplorerMode::Filter => self.edit_filter(|filter| filter.insert(text)),
            ExplorerMode::Edit => self.edit_line(|line| line.insert(text)),
            ExplorerMode::Rows => {}
        }
    }

    /// The selected row opened: a directory entered, a file opened.
    fn accept(&self, axis: Option<Axis>) -> Step {
        match self.selected_path() {
            Some((path, true)) if axis.is_none() => Step::Enter(path.to_path_buf()),
            Some((path, false)) => Step::Open(path.to_path_buf(), axis),
            _ => Step::Done,
        }
    }

    fn key(&mut self, key: Key) -> Step {
        let ctrl = key.mods == Modifiers::CTRL;
        let alt = key.mods == Modifiers::ALT;
        let shift = key.mods == Modifiers::SHIFT;
        let plain = key.mods.is_empty();
        let was_help = std::mem::take(&mut self.help);
        let g = std::mem::take(&mut self.g);
        if self.question.is_some() {
            return Step::Answer(plain && key.code == KeyCode::Char('y'));
        }
        if self.mode == ExplorerMode::Edit {
            return self.edit_key(key);
        }
        match key.code {
            KeyCode::Char('c') if ctrl => return Step::Close,
            KeyCode::Char('p') if alt => return Step::TogglePreview,
            KeyCode::Up if shift => return Step::PreviewLines(-1),
            KeyCode::Down if shift => return Step::PreviewLines(1),
            KeyCode::PageUp if shift => return Step::PreviewPages(-1),
            KeyCode::PageDown if shift => return Step::PreviewPages(1),
            KeyCode::Tab if plain => return Step::ToggleDeep,
            KeyCode::Down if plain => self.step_by(1),
            KeyCode::Char('n') if ctrl => self.step_by(1),
            KeyCode::Up if plain => self.step_by(-1),
            KeyCode::Char('p') if ctrl => self.step_by(-1),
            KeyCode::PageDown if plain => self.step_by(self.page()),
            KeyCode::PageUp if plain => self.step_by(-self.page()),
            KeyCode::Char('d') if ctrl => self.step_by(self.half()),
            KeyCode::Char('u') if ctrl && self.mode == ExplorerMode::Rows => {
                self.step_by(-self.half());
            }
            KeyCode::Char('s') if ctrl => return self.accept(Some(Axis::Horizontal)),
            KeyCode::Char('v') if ctrl => return self.accept(Some(Axis::Vertical)),
            _ => {
                return match self.mode {
                    ExplorerMode::Rows => self.row_key(key, was_help, g),
                    ExplorerMode::Filter => self.filter_key(key),
                    ExplorerMode::Edit => self.edit_key(key),
                };
            }
        }
        Step::Done
    }

    fn row_key(&mut self, key: Key, was_help: bool, g: bool) -> Step {
        if key.mods == Modifiers::ALT && key.code == KeyCode::Char('a') {
            self.mark_all();
            return Step::Done;
        }
        if !key.mods.is_empty() {
            return Step::Other;
        }
        match key.code {
            KeyCode::Esc if self.filter.is_some() => self.clear_filter(),
            KeyCode::Esc => return Step::Escape,
            KeyCode::Char('q') => return Step::Close,
            KeyCode::Char(' ') => self.toggle_mark(),
            KeyCode::Char('a') => return Step::Create,
            KeyCode::Char('r') => return Step::Rename { end: false },
            KeyCode::Char('R') => return Step::Rename { end: true },
            KeyCode::Char('y') => return Step::Take { copy: true },
            KeyCode::Char('x') => return Step::Take { copy: false },
            KeyCode::Char('p') => return Step::Paste,
            KeyCode::Char('d') => return Step::Delete,
            KeyCode::Char('j') => self.step_by(1),
            KeyCode::Char('k') => self.step_by(-1),
            KeyCode::Char('g') if g => self.go_to(0),
            KeyCode::Char('g') => self.g = true,
            KeyCode::Home => self.go_to(0),
            KeyCode::Char('G') | KeyCode::End => self.go_to(usize::MAX),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => return self.accept(None),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace if self.deep.is_some() => {
                return Step::ToggleDeep;
            }
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => return Step::Up,
            KeyCode::Char('/') => {
                self.mode = ExplorerMode::Filter;
                self.filter.get_or_insert_default().end();
                self.show_selected();
            }
            KeyCode::Char('v') => return Step::TogglePreview,
            KeyCode::Char('.') => return Step::ToggleHidden,
            KeyCode::Char('~') => return Step::Home,
            KeyCode::Char('-') => return Step::DocumentDir,
            KeyCode::Char('_') => return Step::Root,
            KeyCode::Char('?') => self.help = !was_help,
            _ => return Step::Other,
        }
        Step::Done
    }

    fn filter_key(&mut self, key: Key) -> Step {
        let ctrl = key.mods == Modifiers::CTRL;
        let plain = key.mods.is_empty();
        match key.code {
            KeyCode::Esc if plain => self.clear_filter(),
            KeyCode::Enter if plain => {
                self.mode = ExplorerMode::Rows;
                if self.query().is_empty() {
                    self.filter = None;
                }
                self.show_selected();
            }
            KeyCode::Backspace if plain && self.query().is_empty() => self.clear_filter(),
            KeyCode::Backspace if plain => self.edit_filter(LineInput::backspace),
            KeyCode::Delete if plain => self.edit_filter(LineInput::delete),
            KeyCode::Left if plain => self.edit_filter(LineInput::left),
            KeyCode::Right if plain => self.edit_filter(LineInput::right),
            KeyCode::Home if plain => self.edit_filter(LineInput::home),
            KeyCode::Char('a') if ctrl => self.edit_filter(LineInput::home),
            KeyCode::End if plain => self.edit_filter(LineInput::end),
            KeyCode::Char('e') if ctrl => self.edit_filter(LineInput::end),
            KeyCode::Char('u') if ctrl => self.edit_filter(LineInput::clear_to_start),
            KeyCode::Char('w') if ctrl => self.edit_filter(LineInput::delete_word_back),
            _ => return Step::Other,
        }
        Step::Done
    }

    /// A key while a row's name is typed: `ret` applies it, `esc` puts
    /// the row back.
    fn edit_key(&mut self, key: Key) -> Step {
        let ctrl = key.mods == Modifiers::CTRL;
        let plain = key.mods.is_empty();
        match key.code {
            KeyCode::Char('c') if ctrl => self.end_edit(),
            KeyCode::Esc if plain => self.end_edit(),
            KeyCode::Enter if plain => return Step::Apply,
            KeyCode::Backspace if plain => self.edit_line(LineInput::backspace),
            KeyCode::Delete if plain => self.edit_line(LineInput::delete),
            KeyCode::Left if plain => self.edit_line(LineInput::left),
            KeyCode::Right if plain => self.edit_line(LineInput::right),
            KeyCode::Home if plain => self.edit_line(LineInput::home),
            KeyCode::Char('a') if ctrl => self.edit_line(LineInput::home),
            KeyCode::End if plain => self.edit_line(LineInput::end),
            KeyCode::Char('e') if ctrl => self.edit_line(LineInput::end),
            KeyCode::Char('u') if ctrl => self.edit_line(LineInput::clear_to_start),
            KeyCode::Char('w') if ctrl => self.edit_line(LineInput::delete_word_back),
            _ => return Step::Other,
        }
        Step::Edited
    }
}

fn widen(widths: &mut Vec<usize>, items: &[Item]) {
    crate::picker::widen(widths, &EXPLORER_COLUMNS, items);
}

/// What the rows mark of the documents at or below one entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Marks {
    modified: bool,
    errors: usize,
    warnings: usize,
}

fn name_style(dir: bool, mark: Option<GitMark>) -> CellStyle {
    let plain = if dir {
        CellStyle::Dir
    } else {
        CellStyle::Normal
    };
    mark.map_or(plain, GitMark::name_style)
}

fn git_cell(mark: Option<GitMark>) -> Cell {
    mark.map_or_else(
        || Cell::styled("", CellStyle::Normal),
        |mark| Cell::styled(mark.letter(), CellStyle::Git(mark)),
    )
}

fn counted(letter: char, n: usize, style: CellStyle) -> Cell {
    let text = if n == 0 {
        String::new()
    } else {
        format!("{letter}{n}")
    };
    Cell::styled(text, style)
}

fn mark_cells(marks: Option<Marks>) -> [Cell; 3] {
    let open = match marks {
        Some(Marks { modified: true, .. }) => Cell::styled("●+", CellStyle::Modified),
        Some(_) => Cell::styled("●", CellStyle::Dim),
        None => Cell::styled("", CellStyle::Normal),
    };
    let marks = marks.unwrap_or_default();
    [
        open,
        counted('E', marks.errors, CellStyle::Error),
        counted('W', marks.warnings, CellStyle::Warning),
    ]
}

/// The name of the entry of `dir` that `path` is or lies under.
fn first_name(dir: &Path, path: &Path) -> Option<String> {
    let rest = path.strip_prefix(dir).ok()?;
    match rest.components().next()? {
        Component::Normal(name) => name.to_str().map(str::to_owned),
        _ => None,
    }
}

/// Entries taken with `y` or `x` for a paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Taken {
    /// Each with whether it is a directory.
    paths: Vec<(PathBuf, bool)>,
    copy: bool,
}

/// What the explorer keeps between openings in this run.
#[derive(Debug, Default, Clone)]
pub(crate) struct ExplorerState {
    hidden: bool,
    /// Per project root, the directory left last and the row selected.
    last: HashMap<PathBuf, (PathBuf, Option<PathBuf>)>,
}

impl Editor {
    /// The entries taken for a paste and whether they are copied.
    #[must_use]
    pub fn explorer_taken(&self) -> Option<(usize, bool)> {
        self.explorer_taken
            .as_ref()
            .map(|taken| (taken.paths.len(), taken.copy))
    }

    /// The explorer drawn over the panes, if one is open.
    #[must_use]
    pub const fn explorer(&self) -> Option<&Explorer> {
        self.window.explorer.as_ref()
    }

    /// The id of the open picker or explorer.
    #[must_use]
    pub fn overlay_id(&self) -> Option<PickerId> {
        self.window
            .picker
            .as_ref()
            .map(crate::picker::Picker::id)
            .or_else(|| self.window.explorer.as_ref().map(Explorer::id))
    }

    /// The id whose `Request::ListFiles` is still wanted: the open
    /// picker's or the explorer's deep search.
    #[must_use]
    pub fn listing_id(&self) -> Option<PickerId> {
        self.window
            .picker
            .as_ref()
            .map(crate::picker::Picker::id)
            .or_else(|| {
                self.window
                    .explorer
                    .as_ref()
                    .and_then(|explorer| explorer.deep)
            })
    }

    fn next_id(&mut self) -> PickerId {
        let id = PickerId(self.next_picker);
        self.next_picker += 1;
        id
    }

    /// Opens the explorer on `dir` in place of any prompt or picker, `keep`
    /// selected once listed; nothing in insert mode.
    pub(crate) fn open_explorer(&mut self, dir: PathBuf, keep: Option<PathBuf>) {
        if self.window.mode == Mode::Insert {
            return;
        }
        if self.window.prompt.is_some() {
            self.displace_question();
            self.window.prompt = None;
            self.end_preview();
        }
        if self.window.picker.is_some() {
            self.take_picker();
        }
        self.window.explorer = None;
        let id = self.next_id();
        let mut explorer = Explorer::new(
            id,
            dir,
            self.window.explorer_state.hidden,
            self.window.picker_height,
        );
        explorer.keep = keep;
        let request = explorer.list();
        let git = explorer.read_git();
        self.window.explorer = Some(explorer);
        self.requests.push(request);
        self.requests.push(git);
        self.window.message = None;
        self.window.pending.clear();
    }

    /// `file_explorer_in_current_buffer_directory`: the focused document's directory, its row on the
    /// document; the working directory for a document without a path.
    pub(crate) fn explorer_here(&mut self) {
        let (dir, keep) = self.document_dir();
        let opened = if keep.is_none() {
            Opened::Working
        } else {
            Opened::Dir
        };
        self.open_explorer(dir, keep);
        if let Some(explorer) = &mut self.window.explorer {
            explorer.opened = opened;
        }
    }

    /// Lists what the explorer waited for until the directories of a
    /// remote Querion were known: one opened on a directory not known then
    /// opens on it now.
    pub(crate) fn list_placed_explorer(&mut self) {
        let Some(explorer) = &mut self.window.explorer else {
            return;
        };
        if explorer.dir.as_os_str().is_empty() {
            if explorer.opened == Opened::Working {
                self.explorer_here();
            } else {
                self.explorer_root();
            }
        } else if explorer.listing != Listing::Done {
            let request = explorer.list();
            self.requests.push(request);
        }
    }

    /// Ends the explorer's wait for a directory that will not be known.
    pub(crate) fn fail_placed_explorer(&mut self, message: &str) {
        if let Some(explorer) = &self.window.explorer
            && explorer.listing != Listing::Done
        {
            let (id, listed) = (explorer.id, explorer.listed);
            self.explorer_list_failed_here(id, listed, message);
        }
    }

    /// `file_explorer`: where it was left last under the project
    /// root, else the root.
    pub(crate) fn explorer_root(&mut self) {
        let root = self.project_root.clone();
        let (dir, keep) = self
            .window
            .explorer_state
            .last
            .get(&root)
            .cloned()
            .unwrap_or((root, None));
        self.open_explorer(dir, keep);
    }

    fn document_dir(&self) -> (PathBuf, Option<PathBuf>) {
        let path = self.focused_document().path();
        match path.and_then(|path| Some((path.parent()?, path))) {
            Some((dir, path)) => (dir.to_path_buf(), Some(path.to_path_buf())),
            None => (self.working_dir.clone(), None),
        }
    }

    /// Closes the explorer, remembering where it was for the project.
    pub fn close_explorer(&mut self) {
        self.take_explorer();
        self.open_offer();
    }

    fn take_explorer(&mut self) {
        let Some(explorer) = self.window.explorer.take() else {
            return;
        };
        self.forget_previews();
        self.window.explorer_state.hidden = explorer.hidden;
        let selected = if explorer.deep() {
            None
        } else {
            explorer.selected_path().map(|(path, _)| path.to_path_buf())
        };
        if explorer.dir.starts_with(&self.project_root) {
            self.window
                .explorer_state
                .last
                .insert(self.project_root.clone(), (explorer.dir, selected));
        }
    }

    /// Closes the explorer for a prompt or picker opening in its place.
    pub(crate) fn close_explorer_for_overlay(&mut self) {
        self.take_explorer();
    }

    /// Lists the directory again, its rows kept until the answer and the
    /// selection on its path; the previews are read again. Nothing in a
    /// deep search.
    pub fn refresh_explorer(&mut self) {
        self.in_every_window(Self::refresh_explorer_here);
    }

    pub(crate) fn refresh_explorer_here(&mut self) {
        let Some(explorer) = &mut self.window.explorer else {
            return;
        };
        if explorer.deep() {
            return;
        }
        let request = explorer.relist();
        self.requests.push(request);
        self.forget_previews();
    }

    /// Lists the directory again when `path` is in it or below it.
    pub(crate) fn refresh_explorer_for(&mut self, path: &Path) {
        self.in_every_window(|editor| {
            if editor
                .window
                .explorer
                .as_ref()
                .is_some_and(|explorer| path.starts_with(&explorer.dir))
            {
                editor.refresh_explorer_here();
            }
        });
    }

    fn explorer_enter(&mut self, dir: PathBuf, keep: Option<PathBuf>) {
        let Some(explorer) = &mut self.window.explorer else {
            return;
        };
        explorer.reset(dir, keep);
        let request = explorer.list();
        self.requests.push(request);
        if !explorer.git_covers() {
            explorer.git = None;
            let git = explorer.read_git();
            self.requests.push(git);
        }
    }

    /// Reads the git state of the explorer's rows again.
    pub fn refresh_explorer_git(&mut self) {
        self.in_every_window(Self::refresh_explorer_git_here);
    }

    pub(crate) fn refresh_explorer_git_here(&mut self) {
        if let Some(explorer) = &mut self.window.explorer {
            let request = explorer.read_git();
            self.requests.push(request);
        }
    }

    /// Reads the explorer's git state again when `path` can be in its
    /// repository.
    pub(crate) fn refresh_explorer_git_for(&mut self, path: &Path) {
        self.in_every_window(|editor| {
            let covers = editor.window.explorer.as_ref().is_some_and(|explorer| {
                explorer
                    .git
                    .as_ref()
                    .is_none_or(|git| path.starts_with(git.root()))
            });
            if covers {
                editor.refresh_explorer_git_here();
            }
        });
    }

    /// The repository whose git state the explorer shows.
    #[must_use]
    pub fn explorer_repo(&self) -> Option<&Repo> {
        Some(self.window.explorer.as_ref()?.git.as_ref()?.repo())
    }

    /// The answer to `Request::ExplorerGitStatus`: the repository and its
    /// status, `None` outside one or when it could not be read. Dropped
    /// unless it is the open explorer's newest read. True when taken.
    pub(crate) fn explorer_git_status_here(
        &mut self,
        explorer: PickerId,
        generation: u64,
        status: Option<(Repo, querion_git::Status)>,
    ) -> bool {
        let Some(open) = &mut self.window.explorer else {
            return false;
        };
        if open.id != explorer || open.git_read != generation {
            return false;
        }
        open.set_git(status.map(|(repo, status)| GitMarks::new(repo, &status.entries)));
        true
    }

    /// The marks of the open documents at or below each entry of `dir`
    /// by its name, or by its path relative to `dir` in a deep search.
    fn explorer_marks(&self, dir: &Path, deep: bool) -> HashMap<String, Marks> {
        let mut marks: HashMap<String, Marks> = HashMap::new();
        for doc in self.documents.values() {
            let Some(path) = doc.path() else {
                continue;
            };
            let key = if deep {
                path.strip_prefix(dir)
                    .ok()
                    .and_then(Path::to_str)
                    .map(str::to_owned)
            } else {
                first_name(dir, path)
            };
            let Some(key) = key else {
                continue;
            };
            let count = |severity| {
                doc.diagnostics()
                    .iter()
                    .filter(|diagnostic| diagnostic.severity == severity)
                    .count()
            };
            let entry = marks.entry(key).or_default();
            entry.modified |= doc.is_modified();
            entry.errors += count(crate::Severity::Error);
            entry.warnings += count(crate::Severity::Warning);
        }
        marks
    }

    fn explorer_git_mark(&self, path: &Path) -> Option<GitMark> {
        self.window.explorer.as_ref()?.git_mark(path)
    }

    fn entry_items(&self, dir: &Path, entries: Vec<DirEntry>) -> (Vec<Item>, Vec<bool>) {
        let marks = self.explorer_marks(dir, false);
        entries
            .into_iter()
            .map(|entry| {
                let is_dir = entry.kind == EntryKind::Dir;
                let path = dir.join(&entry.name);
                let mark = self.explorer_git_mark(&path);
                let icon = FileIcon::for_name(&entry.name, is_dir);
                let link = entry
                    .link
                    .as_ref()
                    .map_or_else(String::new, |link| format!("{LINK_ARROW}{link}"));
                let [open, errors, warnings] = mark_cells(marks.get(&entry.name).copied());
                let item = Item::new(
                    [
                        Cell::icon(icon),
                        Cell::new(entry.name, name_style(is_dir, mark), true),
                        Cell::styled(link, CellStyle::Dim),
                        git_cell(mark),
                        open,
                        errors,
                        warnings,
                    ],
                    Target::Path(path),
                );
                (item, is_dir)
            })
            .unzip()
    }

    /// Entries listed for `Request::ListDir`, in their order, added to the
    /// open explorer's rows when they are its newest listing; `done` once
    /// the listing ended. True when taken.
    pub(crate) fn explorer_listed_here(
        &mut self,
        explorer: PickerId,
        generation: u64,
        entries: Vec<DirEntry>,
        done: bool,
    ) -> bool {
        let Some(open) = &self.window.explorer else {
            return false;
        };
        if open.id != explorer || open.listed != generation || open.deep() {
            return false;
        }
        let dir = open.dir.clone();
        let (items, dirs) = self.entry_items(&dir, entries);
        if let Some(open) = &mut self.window.explorer {
            open.append(items, dirs, done);
        }
        true
    }

    /// The directory of `Request::ListDir` could not be read. True when
    /// taken.
    pub(crate) fn explorer_list_failed_here(
        &mut self,
        explorer: PickerId,
        generation: u64,
        message: &str,
    ) -> bool {
        let Some(open) = &mut self.window.explorer else {
            return false;
        };
        if open.id != explorer || open.listed != generation || open.deep() {
            return false;
        }
        if open.dir.as_os_str().is_empty() {
            open.failed(message.to_owned());
        } else {
            let dir = open.dir.display().to_string();
            open.failed(format!("cannot read {dir}: {message}"));
        }
        true
    }

    /// Files listed for the deep search's `Request::ListFiles`, relative
    /// to the directory. True when taken.
    pub(crate) fn explorer_files(&mut self, id: PickerId, labels: Vec<String>, done: bool) -> bool {
        let Some(open) = &self.window.explorer else {
            return false;
        };
        if open.deep != Some(id) {
            return false;
        }
        let dir = open.dir.clone();
        let marks = self.explorer_marks(&dir, true);
        let dirs = vec![false; labels.len()];
        let items = labels
            .into_iter()
            .map(|label| {
                let [open, errors, warnings] = mark_cells(marks.get(&label).copied());
                let path = dir.join(&label);
                let mark = self.explorer_git_mark(&path);
                Item::new(
                    [
                        Cell::file_icon(&label),
                        Cell::new(label, name_style(false, mark), true),
                        Cell::styled("", CellStyle::Dim),
                        git_cell(mark),
                        open,
                        errors,
                        warnings,
                    ],
                    Target::Path(path),
                )
            })
            .collect();
        if let Some(open) = &mut self.window.explorer {
            open.append(items, dirs, done);
        }
        true
    }

    /// The deep search's listing failed; what it listed stays.
    pub(crate) fn explorer_files_failed(&mut self, id: PickerId, message: &str) -> bool {
        let Some(open) = &mut self.window.explorer else {
            return false;
        };
        if open.deep != Some(id) {
            return false;
        }
        open.listing = Listing::Done;
        self.set_message(format!("cannot list files: {message}"));
        true
    }

    pub(crate) fn explorer_ranked(
        &mut self,
        explorer: PickerId,
        generation: u64,
        ranked: Ranked,
    ) -> bool {
        match &mut self.window.explorer {
            Some(open) if open.id == explorer => open.take_ranking(generation, ranked),
            _ => false,
        }
    }

    pub(crate) fn queue_explorer_ranking(&mut self) {
        let Some(explorer) = &mut self.window.explorer else {
            return;
        };
        if let Some((generation, query)) = explorer.wanted_ranking() {
            self.requests.push(Request::RankPicker {
                picker: explorer.id,
                generation,
                query,
                kind: PickerKind::Files {
                    root: explorer.dir.clone(),
                },
                items: explorer.items.clone(),
                narrow: explorer
                    .ranked
                    .as_ref()
                    .map(|(_, ranked)| ranked.narrow.clone()),
            });
        }
    }

    fn toggle_deep(&mut self) {
        let id = self.next_id();
        let Some(explorer) = &mut self.window.explorer else {
            return;
        };
        if explorer.deep.is_some() {
            let dir = explorer.dir.clone();
            let filter = explorer.filter.take();
            let mode = explorer.mode;
            explorer.reset(dir, None);
            explorer.filter = filter;
            explorer.mode = mode;
            let request = explorer.list();
            self.requests.push(request);
            return;
        }
        let filter = explorer.filter.take();
        let mode = explorer.mode;
        let dir = explorer.dir.clone();
        explorer.reset(dir.clone(), None);
        explorer.filter = filter;
        explorer.mode = mode;
        explorer.deep = Some(id);
        explorer.listing = Listing::Coming;
        self.requests.push(Request::ListFiles {
            picker: id,
            root: dir,
        });
    }

    /// A key while the explorer is open; the keymap is not used.
    pub(crate) fn explorer_key(&mut self, press: &KeyPress) -> Result<(), EditorError> {
        let Some(explorer) = &mut self.window.explorer else {
            return Ok(());
        };
        let mut step = explorer.key(press.key);
        if step == Step::Other {
            if matches!(explorer.mode, ExplorerMode::Filter | ExplorerMode::Edit)
                && !has_command_modifier(press.key)
                && let Some(text) = printable(press.text.as_deref())
            {
                explorer.insert(text);
                self.say_edit_error();
                return Ok(());
            }
            if let Some(fallback) = press.fallback {
                step = explorer.key(fallback);
            }
        }
        self.explorer_step(step)
    }

    fn explorer_step(&mut self, step: Step) -> Result<(), EditorError> {
        match step {
            Step::Done | Step::Other => {}
            Step::Close => self.close_explorer(),
            Step::Open(path, axis) => return self.explorer_open(path, axis),
            Step::Enter(dir) => self.explorer_enter(dir, None),
            Step::Up => {
                let Some(explorer) = &self.window.explorer else {
                    return Ok(());
                };
                let dir = explorer.dir.clone();
                if let Some(parent) = dir.parent() {
                    self.explorer_enter(parent.to_path_buf(), Some(dir));
                }
            }
            Step::Home => {
                if let Some(home) = self.home.clone() {
                    self.explorer_enter(home, None);
                }
            }
            Step::DocumentDir => {
                let (dir, keep) = self.document_dir();
                self.explorer_enter(dir, keep);
            }
            Step::Root => {
                let root = self.project_root.clone();
                self.explorer_enter(root, None);
            }
            Step::ToggleDeep => self.toggle_deep(),
            Step::TogglePreview => self.pickers.preview_on = !self.pickers.preview_on,
            Step::ToggleHidden => {
                if let Some(explorer) = &mut self.window.explorer {
                    explorer.hidden = !explorer.hidden;
                    self.window.explorer_state.hidden = explorer.hidden;
                    if !explorer.deep() {
                        let request = explorer.relist();
                        self.requests.push(request);
                    }
                    self.forget_previews();
                }
            }
            Step::PreviewLines(lines) => {
                self.scroll_picker_preview(lines);
            }
            Step::PreviewPages(pages) => {
                let rows = self.pickers.preview_rows.unwrap_or(1).max(1);
                let rows = isize::try_from(rows).unwrap_or(isize::MAX);
                self.scroll_picker_preview(pages.saturating_mul(rows));
            }
            Step::Create => self.explorer_create(),
            Step::Rename { end } => self.explorer_rename(end),
            Step::Apply => self.explorer_apply(),
            Step::Edited => self.say_edit_error(),
            Step::Take { copy } => self.explorer_take(copy),
            Step::Paste => self.explorer_paste(),
            Step::Delete => self.explorer_delete(),
            Step::Answer(yes) => self.answer_file_question(yes),
            Step::Escape => {
                let marked = self
                    .window
                    .explorer
                    .as_ref()
                    .is_some_and(|explorer| explorer.marked_count() > 0);
                if marked || self.explorer_taken.is_some() {
                    self.explorer_taken = None;
                    if let Some(explorer) = &mut self.window.explorer {
                        explorer.clear_marks();
                    }
                } else {
                    self.close_explorer();
                }
            }
        }
        Ok(())
    }

    /// The status bar says why the typed name cannot be used.
    fn say_edit_error(&mut self) {
        let error = self
            .window
            .explorer
            .as_ref()
            .and_then(Explorer::edit_row)
            .and_then(|row| row.error)
            .map(str::to_owned);
        if let Some(error) = error {
            self.set_message(error);
        }
    }

    /// Whether a file operation can start here; says why not.
    fn explorer_ready(&mut self) -> bool {
        let Some(explorer) = &self.window.explorer else {
            return false;
        };
        if explorer.deep() {
            self.set_message("leave the deep search first");
            return false;
        }
        if self.file_ops_running() {
            self.set_message("another file operation is running");
            return false;
        }
        true
    }

    fn explorer_create(&mut self) {
        if !self.explorer_ready() {
            return;
        }
        if let Some(explorer) = &mut self.window.explorer {
            explorer.start_edit(EditKind::Create, "", None);
        }
    }

    fn explorer_rename(&mut self, end: bool) {
        if !self.explorer_ready() {
            return;
        }
        let Some(explorer) = &mut self.window.explorer else {
            return;
        };
        let Some((path, dir)) = explorer
            .selected_path()
            .map(|(path, dir)| (path.to_path_buf(), dir))
        else {
            return;
        };
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return;
        };
        let name = name.to_owned();
        let cursor = (!end && !dir).then(|| extension_start(&name));
        explorer.start_edit(EditKind::Rename { from: path }, &name, cursor);
    }

    /// `ret` in a row edit: the entry is made, renamed or pasted under
    /// the typed name; a name that cannot be used is refused.
    fn explorer_apply(&mut self) {
        let Some(explorer) = &mut self.window.explorer else {
            return;
        };
        let Some(edit) = explorer.edit.clone() else {
            return;
        };
        if let Some(error) = edit.error {
            self.set_message(error);
            return;
        }
        let text = edit.input.text().to_owned();
        let dir = explorer.dir.clone();
        let trimmed = text.trim_end_matches('/');
        let target = dir.join(trimmed);
        let first = trimmed.split('/').next().unwrap_or(trimmed);
        let select = Some(dir.join(first));
        let op = match edit.kind {
            EditKind::Create => FileOp::Create {
                path: target,
                dir: text.ends_with('/'),
            },
            EditKind::Rename { from } if from == target => {
                explorer.end_edit();
                return;
            }
            EditKind::Rename { from } if trimmed.contains('/') => FileOp::Move { from, to: target },
            EditKind::Rename { from } => FileOp::Rename { from, to: target },
            EditKind::Paste { from, copy: true } => FileOp::Copy { from, to: target },
            EditKind::Paste { from, copy: false } => FileOp::Move { from, to: target },
        };
        explorer.end_edit();
        self.start_file_ops(Plan {
            ops: vec![op],
            select,
            ..Plan::default()
        });
    }

    fn explorer_take(&mut self, copy: bool) {
        let Some(explorer) = &self.window.explorer else {
            return;
        };
        let paths = explorer.chosen();
        if paths.is_empty() {
            return;
        }
        self.explorer_taken = Some(Taken { paths, copy });
    }

    /// Pastes the taken entries into the directory shown: a name taken
    /// there gets the next free suffix, or for one entry the suffixed
    /// name to edit first.
    fn explorer_paste(&mut self) {
        if !self.explorer_ready() {
            return;
        }
        let Some(taken) = self.explorer_taken.clone() else {
            self.set_message("nothing taken; y or x takes the marked rows");
            return;
        };
        let Some(explorer) = &mut self.window.explorer else {
            return;
        };
        let dir = explorer.dir.clone();
        let mut ops = Vec::new();
        let mut notes = Vec::new();
        let mut used: Vec<String> = Vec::new();
        let mut here = Vec::new();
        for (from, is_dir) in &taken.paths {
            let is_dir = *is_dir;
            let Some(name) = from.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !taken.copy && from.parent() == Some(dir.as_path()) {
                here.push(name.to_owned());
                continue;
            }
            let busy = |candidate: &str| {
                explorer.listed(candidate).is_some() || used.iter().any(|used| used == candidate)
            };
            let name = if busy(name) {
                let free = free_name(name, is_dir, busy);
                if taken.paths.len() == 1 {
                    explorer.start_edit(
                        EditKind::Paste {
                            from: from.clone(),
                            copy: taken.copy,
                        },
                        &free,
                        Some(extension_start(&free).min(free.chars().count())),
                    );
                    self.explorer_taken = None;
                    explorer.clear_marks();
                    return;
                }
                notes.push(format!("{name} as {free}"));
                free
            } else {
                name.to_owned()
            };
            used.push(name.clone());
            let to = dir.join(&name);
            ops.push(if taken.copy {
                FileOp::Copy {
                    from: from.clone(),
                    to,
                }
            } else {
                FileOp::Move {
                    from: from.clone(),
                    to,
                }
            });
        }
        if ops.is_empty() {
            if let Some(name) = here.first() {
                self.set_message(format!("{name} is already here"));
            }
            return;
        }
        let select = ops.first().map(|op| op.target().to_path_buf());
        explorer.clear_marks();
        self.explorer_taken = None;
        self.start_file_ops(Plan {
            ops,
            notes,
            select,
            ..Plan::default()
        });
    }

    /// Asks before trashing the marked rows, else the selected one; the
    /// row after them is selected once they are gone.
    fn explorer_delete(&mut self) {
        if self.file_ops_running() {
            self.set_message("another file operation is running");
            return;
        }
        let Some(explorer) = &self.window.explorer else {
            return;
        };
        let paths: Vec<PathBuf> = explorer
            .chosen()
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        let select = explorer.selected().and_then(|selected| {
            (selected..explorer.len())
                .chain((0..selected).rev())
                .filter_map(|n| explorer.item_of(n))
                .filter_map(|item| explorer.path_of(item))
                .find(|path| !paths.iter().any(|gone| path.starts_with(gone)))
                .map(Path::to_path_buf)
        });
        self.ask_trash(paths, select);
    }

    /// Closes the explorer and opens `path` in the focused view, or in a
    /// split off it along `axis`.
    ///
    /// # Errors
    ///
    /// `NoRoom` for a split.
    fn explorer_open(&mut self, path: PathBuf, axis: Option<Axis>) -> Result<(), EditorError> {
        let place = axis.map_or(Place::Focused, |axis| Place::Split {
            from: self.window.focused,
            axis,
        });
        self.close_explorer();
        self.open_target(Target::Path(path), place)?;
        self.scroll_to_cursor(self.window.focused);
        Ok(())
    }

    /// A click on row `row` of those shown; a double click opens it as
    /// `ret` does.
    ///
    /// # Errors
    ///
    /// As `ret`.
    pub fn click_explorer(&mut self, row: usize, count: u32) -> Result<bool, EditorError> {
        let Some(explorer) = &mut self.window.explorer else {
            return Ok(false);
        };
        let n = explorer.scroll() + row;
        if n >= explorer.len() {
            return Ok(false);
        }
        explorer.select(n);
        if count >= 2 {
            let step = explorer.accept(None);
            self.explorer_step(step)?;
        }
        Ok(true)
    }

    /// The text typed while the explorer is open: the filter's when it is
    /// being typed. True when typed.
    pub(crate) fn explorer_text(&mut self, text: &str) -> bool {
        let Some(explorer) = &mut self.window.explorer else {
            return false;
        };
        let typed = matches!(explorer.mode, ExplorerMode::Filter | ExplorerMode::Edit)
            && printable(Some(text)).is_some();
        if typed {
            explorer.insert(text);
            self.say_edit_error();
        }
        typed
    }

    /// The directory as the path bar shows it: under the home directory
    /// with `~` for it.
    #[must_use]
    pub fn explorer_label(&self) -> Option<String> {
        self.window
            .explorer
            .as_ref()
            .map(|explorer| self.root_label(&explorer.dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind) -> DirEntry {
        DirEntry {
            name: name.to_owned(),
            kind,
            link: None,
        }
    }

    #[test]
    fn names_sort_with_numbers_as_numbers_and_case_folded() {
        assert_eq!(natural_cmp("a2", "a10"), Ordering::Less);
        assert_eq!(natural_cmp("a10", "a2"), Ordering::Greater);
        assert_eq!(natural_cmp("B", "a"), Ordering::Greater);
        assert_eq!(natural_cmp("a", "B"), Ordering::Less);
        assert_eq!(natural_cmp("a02", "a2"), Ordering::Less);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
        assert_eq!(natural_cmp("x9y", "x10"), Ordering::Less);
        assert_eq!(natural_cmp("same", "same"), Ordering::Equal);
        assert_eq!(natural_cmp("A", "a"), Ordering::Less);
    }

    #[test]
    fn directories_come_first() {
        let mut entries = vec![
            entry("b.txt", EntryKind::File),
            entry("src", EntryKind::Dir),
            entry("a10", EntryKind::File),
            entry("A2", EntryKind::Dir),
            entry("a2", EntryKind::File),
            entry("gone", EntryKind::Other),
        ];
        sort_entries(&mut entries);
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["A2", "src", "a2", "a10", "b.txt", "gone"]);
    }

    #[test]
    fn first_names_are_under_the_directory() {
        let dir = Path::new("/w");
        assert_eq!(
            first_name(dir, Path::new("/w/src/a.rs")).as_deref(),
            Some("src")
        );
        assert_eq!(
            first_name(dir, Path::new("/w/a.rs")).as_deref(),
            Some("a.rs")
        );
        assert_eq!(first_name(dir, Path::new("/x/a.rs")), None);
        assert_eq!(first_name(dir, Path::new("/w")), None);
    }
}
