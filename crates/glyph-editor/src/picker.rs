use std::cmp::Reverse;
use std::fmt;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;

use glyph_config::{Key, KeyCode, Modifiers};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::document::DocumentId;
use crate::jump::Spot;
use crate::layout::Axis;
use crate::line::LineInput;

/// Ranked rows kept at most; `Ranked::total` still counts every match.
pub const RANK_CAP: usize = 1000;

/// Never reused within an editor, so answers for a closed picker are
/// told apart from the open one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PickerId(pub(crate) u64);

impl fmt::Display for PickerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What a picker lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerKind {
    /// The files under `root`, labelled by their path relative to it.
    Files { root: PathBuf },
    /// The open documents.
    Buffers,
    /// Every registered and `:` command, given the count and register the
    /// palette was opened with when chosen.
    Commands {
        count: Option<NonZeroUsize>,
        register: Option<char>,
    },
    /// The focused view's jump list, newest first.
    Jumps,
    /// The set marks.
    Marks,
    /// The recent projects, newest first.
    Projects,
    /// Places a language server named: definitions, references, ….
    Locations { title: &'static str },
    /// The language server's code actions, the preferred ones first.
    CodeActions,
}

/// What choosing an item opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An absolute path.
    Path(PathBuf),
    Document(DocumentId),
    Command(CommandEntry),
    /// A jump list entry or a mark.
    Spot(Spot),
    /// A recent project's root, to start a Glyph in.
    Project(PathBuf),
    /// Code action `index` of the list asked for with `seq`; a disabled
    /// one says why instead.
    Action {
        seq: u64,
        index: usize,
        disabled: Option<String>,
    },
}

/// A command palette row beside its label.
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub target: Target,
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

/// One ranked item: its index in `Items` and the char indices of its
/// label the query matched, ascending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub item: usize,
    pub indices: Vec<u32>,
}

/// The best matches of one query, at most `RANK_CAP`, best first, and
/// how many items matched in all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ranked {
    pub rows: Arc<[Row]>,
    pub total: usize,
}

/// Every item matching `query` scored, the best `cap` kept in order of
/// score, then shorter label, then item order. The query is fzf syntax as
/// `nucleo_matcher` parses it: words matched separately, `'` exact, `^`
/// prefix, `$` suffix, `!` negation; smart case and smart normalization.
/// Files score with path bonuses; commands match on the name alone.
#[must_use]
pub fn rank(items: &Items, query: &str, kind: &PickerKind, cap: usize) -> Ranked {
    let config = match kind {
        PickerKind::Files { .. } | PickerKind::Projects => Config::DEFAULT.match_paths(),
        PickerKind::Buffers
        | PickerKind::Commands { .. }
        | PickerKind::Jumps
        | PickerKind::Marks
        | PickerKind::Locations { .. }
        | PickerKind::CodeActions => Config::DEFAULT,
    };
    let mut matcher = Matcher::new(config);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(Reverse<u32>, usize, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(n, item)| {
            let score = pattern.score(haystack(&item.label, &mut buf), &mut matcher)?;
            Some((Reverse(score), item.label.chars().count(), n))
        })
        .collect();
    let total = scored.len();
    if cap < scored.len() {
        if cap == 0 {
            scored.clear();
        } else {
            scored.select_nth_unstable(cap - 1);
            scored.truncate(cap);
        }
    }
    scored.sort_unstable();
    let rows = scored
        .into_iter()
        .filter_map(|(_, _, n)| {
            let item = items.get(n)?;
            let mut indices = Vec::new();
            pattern.indices(haystack(&item.label, &mut buf), &mut matcher, &mut indices);
            indices.sort_unstable();
            indices.dedup();
            Some(Row { item: n, indices })
        })
        .collect();
    Ranked { rows, total }
}

/// The label as chars, so match indices are char indices.
/// `Utf32Str::new` folds each grapheme to its first char and keeps some
/// non-ASCII labels as bytes, which would index neither chars nor bytes.
fn haystack<'a>(label: &'a str, buf: &'a mut Vec<char>) -> Utf32Str<'a> {
    if label.is_ascii() {
        return Utf32Str::Ascii(label.as_bytes());
    }
    buf.clear();
    buf.extend(label.chars());
    Utf32Str::Unicode(buf)
}

/// What a key did to the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyResult {
    Done,
    Accept,
    /// Accept into a new view split off the focused one.
    AcceptSplit(Axis),
    Close,
    /// Not a picker key.
    Other,
}

/// A list to choose from, narrowed by a query. With an empty query the
/// items show in order; otherwise the newest ranking taken, which may be
/// for an older query until the newer one arrives.
#[derive(Debug, Clone)]
pub struct Picker {
    id: PickerId,
    kind: PickerKind,
    input: LineInput,
    items: Items,
    /// The items in the order an empty query shows them, as indices;
    /// empty for item order.
    order: Vec<usize>,
    walking: bool,
    /// The ranking taken last and the generation it was asked for.
    ranked: Option<(u64, Ranked)>,
    selected: usize,
    scroll: usize,
    height: usize,
    /// Raised by every change that makes the ranking stale.
    generation: u64,
    /// The newest generation a ranking was asked for.
    asked: u64,
}

impl Picker {
    pub(crate) fn new(id: PickerId, kind: PickerKind, items: Items, walking: bool) -> Self {
        Self {
            id,
            kind,
            input: LineInput::default(),
            items,
            order: Vec::new(),
            walking,
            ranked: None,
            selected: 0,
            scroll: 0,
            height: 0,
            generation: 0,
            asked: 0,
        }
    }

    #[must_use]
    pub const fn id(&self) -> PickerId {
        self.id
    }

    #[must_use]
    pub const fn kind(&self) -> &PickerKind {
        &self.kind
    }

    #[must_use]
    pub fn query(&self) -> &str {
        self.input.text()
    }

    /// In chars from the start of the query.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.input.cursor()
    }

    #[must_use]
    pub const fn items(&self) -> &Items {
        &self.items
    }

    /// Whether more files are still being listed.
    #[must_use]
    pub const fn walking(&self) -> bool {
        self.walking
    }

    /// Whether more items may come or the rows shown are not yet for the
    /// query.
    #[must_use]
    pub fn is_stale(&self) -> bool {
        self.walking || (!self.query().is_empty() && self.shown_generation() < self.generation)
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

    /// The rows shown: the ranked ones, or every item.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ranking()
            .map_or(self.items.len(), |ranked| ranked.rows.len())
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many items the rows shown come from: all matches of the
    /// ranking, or every item.
    #[must_use]
    pub fn matched(&self) -> usize {
        self.ranking()
            .map_or(self.items.len(), |ranked| ranked.total)
    }

    /// Row `n`'s item and its matched char indices.
    #[must_use]
    pub fn row(&self, n: usize) -> Option<(&Item, &[u32])> {
        match self.ranking() {
            Some(ranked) => {
                let row = ranked.rows.get(n)?;
                Some((self.items.get(row.item)?, row.indices.as_slice()))
            }
            None => Some((self.items.get(self.plain_item(n)?)?, &[])),
        }
    }

    fn item_of(&self, n: usize) -> Option<usize> {
        match self.ranking() {
            Some(ranked) => ranked.rows.get(n).map(|row| row.item),
            None => self.plain_item(n),
        }
    }

    /// The item on row `n` with an empty query.
    fn plain_item(&self, n: usize) -> Option<usize> {
        let item = self.order.get(n).copied().unwrap_or(n);
        (item < self.items.len()).then_some(item)
    }

    /// The row of `item` with an empty query.
    fn plain_row(&self, item: usize) -> Option<usize> {
        if item >= self.items.len() {
            return None;
        }
        Some(self.order.iter().position(|&n| n == item).unwrap_or(item))
    }

    /// Shows the items in `order`, a permutation of their indices, while
    /// the query is empty; the first row is selected.
    pub(crate) fn set_order(&mut self, order: Vec<usize>) {
        debug_assert!(
            order.len() == self.items.len() && {
                let mut sorted = order.clone();
                sorted.sort_unstable();
                sorted.iter().enumerate().all(|(n, &item)| n == item)
            },
            "{order:?} is not a permutation of the items"
        );
        self.order = order;
        self.selected = 0;
        self.scroll = 0;
    }

    /// The selected row; `None` without rows.
    #[must_use]
    pub fn selected(&self) -> Option<usize> {
        (self.selected < self.len()).then_some(self.selected)
    }

    /// The first row shown.
    #[must_use]
    pub const fn scroll(&self) -> usize {
        self.scroll
    }

    pub(crate) fn target(&self) -> Option<&Target> {
        let (item, _) = self.row(self.selected()?)?;
        Some(&item.target)
    }

    /// Runs `change`, then selects the row of the item selected before,
    /// or the first row when it is gone.
    fn keeping_selection(&mut self, change: impl FnOnce(&mut Self)) {
        let item = self.selected().and_then(|n| self.item_of(n));
        change(self);
        let row = item.and_then(|item| match self.ranking() {
            Some(ranked) => ranked.rows.iter().position(|row| row.item == item),
            None => self.plain_row(item),
        });
        self.selected = row.unwrap_or(0);
        self.show_selected();
    }

    fn show_selected(&mut self) {
        let height = self.height.max(1);
        let last_top = self.len().saturating_sub(height);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + height {
            self.scroll = self.selected + 1 - height;
        }
        self.scroll = self.scroll.min(last_top);
    }

    pub(crate) fn set_height(&mut self, rows: usize) {
        self.height = rows;
        self.show_selected();
    }

    pub(crate) fn append(&mut self, chunk: Vec<Item>, done: bool) {
        let added = !chunk.is_empty();
        self.keeping_selection(|picker| picker.items.push(chunk));
        self.walking = !done;
        if added && !self.query().is_empty() {
            self.generation += 1;
        }
    }

    pub(crate) const fn stop_walking(&mut self) {
        self.walking = false;
    }

    /// Takes a ranking newer than the one shown; false when it is not.
    pub(crate) fn take_ranking(&mut self, generation: u64, ranked: Ranked) -> bool {
        if generation <= self.shown_generation() || generation > self.generation {
            return false;
        }
        self.keeping_selection(|picker| picker.ranked = Some((generation, ranked)));
        true
    }

    /// The generation and query to rank when the newest is not asked for
    /// yet; marks it asked.
    pub(crate) fn wanted_ranking(&mut self) -> Option<(u64, String)> {
        if self.query().is_empty() || self.asked >= self.generation {
            return None;
        }
        self.asked = self.generation;
        Some((self.generation, self.query().to_owned()))
    }

    pub(crate) fn insert(&mut self, text: &str) {
        self.edit(|input| input.insert(text));
    }

    fn edit(&mut self, edit: impl FnOnce(&mut LineInput)) {
        let before = self.input.text().to_owned();
        self.keeping_selection(|picker| edit(&mut picker.input));
        if self.input.text() != before {
            self.generation += 1;
        }
    }

    fn step(&mut self, forward: bool) {
        let len = self.len();
        if len == 0 {
            return;
        }
        self.selected = if forward {
            (self.selected + 1) % len
        } else {
            (self.selected + len - 1) % len
        };
        self.show_selected();
    }

    fn page(&mut self, forward: bool) {
        let len = self.len();
        if len == 0 {
            return;
        }
        let by = self.height.max(1);
        self.selected = if forward {
            (self.selected + by).min(len - 1)
        } else {
            self.selected.saturating_sub(by)
        };
        self.show_selected();
    }

    pub(crate) fn key(&mut self, key: Key) -> KeyResult {
        let ctrl = key.mods == Modifiers::CTRL;
        let plain = key.mods.is_empty();
        let shift = key.mods == Modifiers::SHIFT;
        match key.code {
            KeyCode::Enter if plain => return KeyResult::Accept,
            KeyCode::Char('v') if ctrl => return KeyResult::AcceptSplit(Axis::Vertical),
            KeyCode::Char('s') if ctrl => return KeyResult::AcceptSplit(Axis::Horizontal),
            KeyCode::Esc if plain => return KeyResult::Close,
            KeyCode::Char('c') if ctrl => return KeyResult::Close,
            KeyCode::Down | KeyCode::Tab if plain => self.step(true),
            KeyCode::Char('n') if ctrl => self.step(true),
            KeyCode::Up if plain => self.step(false),
            KeyCode::Tab if shift => self.step(false),
            KeyCode::Char('p') if ctrl => self.step(false),
            KeyCode::PageDown if plain => self.page(true),
            KeyCode::PageUp if plain => self.page(false),
            KeyCode::Backspace if plain => self.edit(LineInput::backspace),
            KeyCode::Delete if plain => self.edit(LineInput::delete),
            KeyCode::Left if plain => self.edit(LineInput::left),
            KeyCode::Right if plain => self.edit(LineInput::right),
            KeyCode::Home if plain => self.edit(LineInput::home),
            KeyCode::Char('a') if ctrl => self.edit(LineInput::home),
            KeyCode::End if plain => self.edit(LineInput::end),
            KeyCode::Char('e') if ctrl => self.edit(LineInput::end),
            KeyCode::Char('u') if ctrl => self.edit(LineInput::clear_to_start),
            KeyCode::Char('w') if ctrl => self.edit(LineInput::delete_word_back),
            _ => return KeyResult::Other,
        }
        KeyResult::Done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(labels: &[&str]) -> Items {
        labels
            .iter()
            .map(|label| Item {
                label: (*label).to_owned(),
                target: Target::Path(PathBuf::from("/r").join(label)),
            })
            .collect()
    }

    fn paths() -> PickerKind {
        PickerKind::Files {
            root: PathBuf::from("/r"),
        }
    }

    fn labels(items: &Items, ranked: &Ranked) -> Vec<String> {
        ranked
            .rows
            .iter()
            .filter_map(|row| items.get(row.item))
            .map(|item| item.label.clone())
            .collect()
    }

    fn ranked(labels_in: &[&str], query: &str) -> Vec<String> {
        let items = files(labels_in);
        labels(&items, &rank(&items, query, &paths(), RANK_CAP))
    }

    #[test]
    fn exact_beats_fuzzy() {
        assert_eq!(
            ranked(&["e_d_i_t_o_r.rs", "src/editor.rs"], "editor"),
            ["src/editor.rs", "e_d_i_t_o_r.rs"]
        );
    }

    #[test]
    fn word_and_segment_starts_win() {
        assert_eq!(
            ranked(&["xmainx.rs", "src/main.rs"], "main"),
            ["src/main.rs", "xmainx.rs"]
        );
        assert_eq!(
            ranked(&["abfoo_bar", "foo_bar_ab"], "fb"),
            ["foo_bar_ab", "abfoo_bar"]
        );
    }

    #[test]
    fn smart_case() {
        assert_eq!(ranked(&["readme.md", "README.md"], "README"), ["README.md"]);
        assert_eq!(ranked(&["readme.md", "README.md"], "readme").len(), 2);
    }

    #[test]
    fn fzf_atoms() {
        let all = ["src/app.rs", "docs/app.md", "app/readme.md", "lib/xapp.rs"];
        assert_eq!(ranked(&all, "^app"), ["app/readme.md"]);
        assert_eq!(ranked(&all, ".rs$"), ["src/app.rs", "lib/xapp.rs"]);
        assert_eq!(
            ranked(&all, "app !docs !lib"),
            ["src/app.rs", "app/readme.md"]
        );
        assert_eq!(ranked(&all, "'xap"), ["lib/xapp.rs"]);
        assert_eq!(ranked(&all, "app md"), ["docs/app.md", "app/readme.md"]);
    }

    #[test]
    fn no_match_and_no_items() {
        let items = files(&["a.rs"]);
        let none = rank(&items, "zz", &paths(), RANK_CAP);
        assert_eq!((none.rows.len(), none.total), (0, 0));
        let empty = rank(&Items::default(), "a", &PickerKind::Buffers, RANK_CAP);
        assert_eq!(empty, Ranked::default());
    }

    #[test]
    fn ties_go_to_the_shorter_label_then_item_order() {
        assert_eq!(ranked(&["ab", "abc", "ab"], "ab"), ["ab", "ab", "abc"]);
        let items = files(&["xb", "xa", "xb"]);
        let rows = rank(&items, "x", &paths(), RANK_CAP).rows;
        let order: Vec<usize> = rows.iter().map(|row| row.item).collect();
        assert_eq!(order, [0, 1, 2]);
    }

    #[test]
    fn the_cap_keeps_the_best_and_counts_all() {
        let mut names: Vec<String> = (0..50).map(|n| format!("dir/f{n:02}")).collect();
        names.push("f".to_owned());
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let items = files(&refs);
        let capped = rank(&items, "f", &paths(), 3);
        assert_eq!(capped.total, 51);
        assert_eq!(labels(&items, &capped), ["f", "dir/f00", "dir/f01"]);
        let none = rank(&items, "f", &paths(), 0);
        assert_eq!((none.rows.len(), none.total), (0, 51));
    }

    #[test]
    fn indices_are_chars_on_multi_byte_labels() {
        let items = files(&["\u{e9}t\u{e9}/caf\u{e9}.txt", "e\u{301}x"]);
        let rows = rank(&items, "cf", &paths(), RANK_CAP).rows;
        assert_eq!(rows[0].indices, [4, 6]);
        let rows = rank(&items, "x", &paths(), RANK_CAP).rows;
        assert_eq!(rows.len(), 2);
        let combining = rows.iter().find(|row| row.item == 1);
        assert_eq!(combining.map(|row| row.indices.clone()), Some(vec![2]));
        let rows = rank(&items, "\u{e9}t", &paths(), RANK_CAP).rows;
        assert_eq!(rows[0].indices, [0, 1]);
    }

    #[test]
    fn items_index_across_chunks() {
        let mut items = files(&["a", "b"]);
        items.push(Vec::new());
        items.push(files(&["c"]).iter().cloned().collect());
        assert_eq!(items.len(), 3);
        let labels: Vec<&str> = (0..4)
            .map(|n| items.get(n).map_or("-", |item| item.label.as_str()))
            .collect();
        assert_eq!(labels, ["a", "b", "c", "-"]);
        assert_eq!(items.iter().count(), 3);
        assert!(Items::default().get(0).is_none());
    }

    fn commands(rows: &[(&str, &'static str)]) -> Items {
        rows.iter()
            .map(|(label, doc)| Item {
                label: (*label).to_owned(),
                target: Target::Command(CommandEntry {
                    run: Run::Registered("x"),
                    keys: "space q".to_owned(),
                    doc,
                }),
            })
            .collect()
    }

    #[test]
    fn commands_match_on_the_name_and_word_starts_win() {
        let items = commands(&[
            ("yank", "Copy the selections into the register."),
            ("smell", "Moves."),
            ("move_line_down", "Moves."),
        ]);
        let kind = PickerKind::Commands {
            count: None,
            register: None,
        };
        let found = rank(&items, "register", &kind, RANK_CAP);
        assert_eq!((found.rows.len(), found.total), (0, 0));
        assert_eq!(rank(&items, "space", &kind, RANK_CAP).total, 0);
        let ranked = rank(&items, "ml", &kind, RANK_CAP);
        assert_eq!(labels(&items, &ranked), ["move_line_down", "smell"]);
    }

    fn picker(labels: &[&str]) -> Picker {
        Picker::new(PickerId(1), paths(), files(labels), false)
    }

    fn key(picker: &mut Picker, text: &str) -> KeyResult {
        let key = Key::parse(text).unwrap_or_else(|err| panic!("{err}"));
        picker.key(key)
    }

    #[test]
    fn steps_wrap_and_pages_stop_at_the_ends() {
        let mut p = picker(&["a", "b", "c", "d", "e"]);
        p.set_height(2);
        assert_eq!(p.selected(), Some(0));
        key(&mut p, "up");
        assert_eq!((p.selected(), p.scroll()), (Some(4), 3));
        key(&mut p, "tab");
        assert_eq!((p.selected(), p.scroll()), (Some(0), 0));
        key(&mut p, "pagedown");
        key(&mut p, "pagedown");
        assert_eq!((p.selected(), p.scroll()), (Some(4), 3));
        key(&mut p, "pagedown");
        assert_eq!(p.selected(), Some(4));
        key(&mut p, "pageup");
        assert_eq!((p.selected(), p.scroll()), (Some(2), 2));
        key(&mut p, "S-tab");
        key(&mut p, "C-p");
        key(&mut p, "C-n");
        assert_eq!((p.selected(), p.scroll()), (Some(1), 0));
        p.set_height(1);
        assert_eq!(p.scroll(), 1);
        p.set_height(10);
        assert_eq!(p.scroll(), 0);
        let mut empty = picker(&[]);
        key(&mut empty, "down");
        key(&mut empty, "pageup");
        assert_eq!(empty.selected(), None);
    }

    #[test]
    fn rankings_are_taken_newest_first_and_keep_the_selection() {
        let mut p = picker(&["ab", "b", "abc"]);
        key(&mut p, "down");
        key(&mut p, "down");
        assert_eq!(p.wanted_ranking(), None);
        p.insert("a");
        p.insert("b");
        assert_eq!(p.wanted_ranking(), Some((2, "ab".to_owned())));
        assert_eq!(p.wanted_ranking(), None);
        assert!(p.is_stale());
        let old = rank(p.items(), "a", p.kind(), RANK_CAP);
        let new = rank(p.items(), "ab", p.kind(), RANK_CAP);
        assert!(!p.take_ranking(3, new.clone()));
        assert!(p.take_ranking(2, new));
        assert!(!p.take_ranking(1, old));
        assert!(!p.is_stale());
        assert_eq!(p.matched(), 2);
        assert_eq!(p.row(1).map(|(item, _)| item.label.as_str()), Some("abc"));
        assert_eq!(p.selected(), Some(1));
        key(&mut p, "C-u");
        assert_eq!(p.selected(), Some(2));
        assert_eq!(p.len(), 3);
    }

    #[test]
    fn line_keys_edit_the_query() {
        let mut p = picker(&[]);
        p.insert("ab cd");
        for k in [
            "C-w",
            "left",
            "backspace",
            "home",
            "del",
            "C-e",
            "end",
            "right",
            "C-a",
        ] {
            assert_eq!(key(&mut p, k), KeyResult::Done, "{k}");
        }
        assert_eq!((p.query(), p.cursor()), (" ", 0));
        assert_eq!(key(&mut p, "ret"), KeyResult::Accept);
        assert_eq!(key(&mut p, "C-v"), KeyResult::AcceptSplit(Axis::Vertical));
        assert_eq!(key(&mut p, "C-s"), KeyResult::AcceptSplit(Axis::Horizontal));
        assert_eq!(key(&mut p, "esc"), KeyResult::Close);
        assert_eq!(key(&mut p, "C-c"), KeyResult::Close);
        assert_eq!(key(&mut p, "x"), KeyResult::Other);
        assert_eq!(key(&mut p, "A-x"), KeyResult::Other);
    }

    #[test]
    fn items_arriving_with_a_query_make_the_ranking_stale() {
        let mut p = Picker::new(PickerId(1), paths(), Items::default(), true);
        p.append(files(&["a"]).iter().cloned().collect(), false);
        assert_eq!(p.wanted_ranking(), None);
        p.insert("a");
        assert_eq!(p.wanted_ranking(), Some((1, "a".to_owned())));
        p.append(files(&["b"]).iter().cloned().collect(), true);
        assert!(!p.walking());
        assert_eq!(p.wanted_ranking(), Some((2, "a".to_owned())));
        p.append(Vec::new(), true);
        assert_eq!(p.wanted_ranking(), None);
    }
}
