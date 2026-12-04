use std::cmp::Reverse;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::Arc;
use std::thread;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::PickerKind;
use super::filter::{self, Parsed};
use super::item::{GAP, Item, Items};
use super::prefix;

/// Ranked rows kept at most; `Ranked::total` still counts every match.
pub const RANK_CAP: usize = 1000;

/// Items to score from which the scoring splits over threads.
const SPLIT_FROM: usize = 20_000;

/// Scoring threads at most.
const MAX_THREADS: usize = 8;

/// A matched char: its cell and its char index in the cell's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CellChar {
    pub cell: usize,
    pub index: usize,
}

/// One ranked item: its index in `Items` and the chars the query matched,
/// in cell order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub item: usize,
    pub indices: Vec<CellChar>,
}

/// The best matches of one query, at most `RANK_CAP`, best first, how
/// many items matched in all, and every match for the next query.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ranked {
    pub rows: Arc<[Row]>,
    pub total: usize,
    pub narrow: Narrow,
}

/// What a ranking matched: the query, the items it ranked and the
/// indices of those that matched, ascending. A later query extending
/// the query scores only those and the items appended since.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Narrow {
    query: String,
    items: Items,
    matched: Arc<[usize]>,
}

impl Narrow {
    /// The items `query` can match among `items`, when this ranking
    /// narrows them: the query extends this one, no match can come back,
    /// and `items` are these with more appended.
    fn candidates<'a>(&'a self, items: &Items, query: &str) -> Option<Candidates<'a>> {
        (extends(&self.query, query) && items.extends(&self.items)).then(|| Candidates {
            matched: &self.matched,
            appended: self.items.len()..items.len(),
        })
    }
}

/// Whether every match of `query` is a match of `before`. Typing on
/// extends a word or adds one, which only removes matches; smart case
/// and smart normalization only get stricter with more chars. A
/// negation, a suffix anchor, an escape followed by more text or a
/// field filter whose column name is still being typed can add matches.
fn extends(before: &str, query: &str) -> bool {
    query.starts_with(before)
        && !before.contains('!')
        && !before.ends_with(['$', '\\'])
        && !filter::open_name(before)
}

/// The items to score, in item order: the earlier matches, then the
/// appended items.
#[derive(Debug, Clone)]
struct Candidates<'a> {
    matched: &'a [usize],
    appended: Range<usize>,
}

impl Candidates<'_> {
    const fn len(&self) -> usize {
        self.matched.len() + self.appended.end.saturating_sub(self.appended.start)
    }
}

type Scored = (Reverse<u32>, usize, usize);

/// Every item matching `query` scored, the best `cap` kept in order of
/// score plus the item's bonus, then shorter haystack, then item order.
/// The haystack is the item's matched cells joined by two spaces. The
/// query is fzf syntax as `nucleo_matcher` parses it: words matched
/// separately, `'` exact, `^` prefix, `$` suffix, `!` negation; smart
/// case and smart normalization. A word `%<column>:<text>` matches
/// `<text>` against that named column's cell alone, `!%…` negated; one
/// naming no column matches nothing. Files, projects and changed files
/// score with path bonuses; a file query's `\` before a prefix char is
/// dropped.
#[must_use]
pub fn rank(items: &Items, query: &str, kind: &PickerKind, cap: usize) -> Ranked {
    rank_after(items, query, kind, cap, None)
}

/// `rank`, scoring only what `before`, an earlier ranking of the same
/// picker, leaves possible. From `SPLIT_FROM` items to score the
/// scoring splits over up to `MAX_THREADS` threads.
#[must_use]
pub fn rank_after(
    items: &Items,
    query: &str,
    kind: &PickerKind,
    cap: usize,
    before: Option<&Narrow>,
) -> Ranked {
    let candidates = before.and_then(|before| before.candidates(items, query));
    let len = candidates.as_ref().map_or(items.len(), Candidates::len);
    let threads = if len < SPLIT_FROM {
        1
    } else {
        thread::available_parallelism()
            .map_or(1, NonZeroUsize::get)
            .min(MAX_THREADS)
    };
    ranked_on(items, query, kind, cap, candidates, threads)
}

fn ranked_on(
    items: &Items,
    query: &str,
    kind: &PickerKind,
    cap: usize,
    candidates: Option<Candidates<'_>>,
    threads: usize,
) -> Ranked {
    let config = match kind {
        PickerKind::Files { .. }
        | PickerKind::Projects
        | PickerKind::GitStatus { .. }
        | PickerKind::CommitFiles { .. } => Config::DEFAULT.match_paths(),
        PickerKind::Buffers
        | PickerKind::Commands { .. }
        | PickerKind::Jumps
        | PickerKind::Marks
        | PickerKind::Locations { .. }
        | PickerKind::CodeActions
        | PickerKind::Refs { .. }
        | PickerKind::Remotes { .. }
        | PickerKind::Symbols { .. }
        | PickerKind::WorkspaceSymbols { .. }
        | PickerKind::Grep { .. }
        | PickerKind::Line { .. }
        | PickerKind::Prefixes
        | PickerKind::ServerMessages
        | PickerKind::Passwords
        | PickerKind::Containers { .. }
        | PickerKind::ExportFormat
        | PickerKind::Connections { .. }
        | PickerKind::Bind
        | PickerKind::ConnectionForm { .. } => Config::DEFAULT,
    };
    let Some(patterns) = Patterns::of(query, kind) else {
        return Ranked {
            rows: Arc::from([]),
            total: 0,
            narrow: Narrow {
                query: query.to_owned(),
                items: items.clone(),
                matched: Arc::from([]),
            },
        };
    };
    let candidates = candidates.unwrap_or(Candidates {
        matched: &[],
        appended: 0..items.len(),
    });
    let mut scored = score_split(items, &candidates, &patterns, &config, threads);
    let total = scored.len();
    let all_matches: Arc<[usize]> = scored.iter().map(|&(_, _, n)| n).collect();
    if cap < scored.len() {
        if cap == 0 {
            scored.clear();
        } else {
            scored.select_nth_unstable(cap - 1);
            scored.truncate(cap);
        }
    }
    scored.sort_unstable();
    let mut matcher = Matcher::new(config);
    let mut hay = Haystack::default();
    let mut indices = Vec::new();
    let rows = scored
        .into_iter()
        .filter_map(|(_, _, n)| {
            let item = items.get(n)?;
            Some(Row {
                item: n,
                indices: patterns.indices(item, &mut hay, &mut matcher, &mut indices),
            })
        })
        .collect();
    Ranked {
        rows,
        total,
        narrow: Narrow {
            query: query.to_owned(),
            items: items.clone(),
            matched: all_matches,
        },
    }
}

/// The words matched against an item's haystack and the field filters,
/// each against its cell.
#[derive(Debug, Clone)]
struct Patterns {
    words: Pattern,
    filters: Vec<(usize, Pattern)>,
}

impl Patterns {
    /// The query's patterns for `kind`; `None` when a filter names no
    /// column of it.
    fn of(query: &str, kind: &PickerKind) -> Option<Self> {
        let typed = match kind {
            PickerKind::Files { .. } => prefix::unescape(query),
            _ => query,
        };
        let Parsed::Words { rest, filters } = filter::parse(typed, kind.columns()) else {
            return None;
        };
        let parse = |text: &str| Pattern::parse(text, CaseMatching::Smart, Normalization::Smart);
        Some(Self {
            words: parse(&rest),
            filters: filters
                .into_iter()
                .map(|filter| (filter.cell, parse(&filter.atom)))
                .collect(),
        })
    }

    /// The chars of `item` the words and filters match, in cell order.
    fn indices(
        &self,
        item: &Item,
        hay: &mut Haystack,
        matcher: &mut Matcher,
        indices: &mut Vec<u32>,
    ) -> Vec<CellChar> {
        indices.clear();
        self.words.indices(hay.of(item), matcher, indices);
        indices.sort_unstable();
        indices.dedup();
        let mut chars = cell_chars(item, indices);
        for (cell, filter) in &self.filters {
            let Some(text) = item.cells.get(*cell) else {
                continue;
            };
            indices.clear();
            filter.indices(hay.cell(&text.text), matcher, indices);
            chars.extend(indices.iter().map(|&index| CellChar {
                cell: *cell,
                index: index as usize,
            }));
        }
        if !self.filters.is_empty() {
            chars.sort_unstable();
            chars.dedup();
        }
        chars
    }

    /// The item's score: the words' on the haystack plus each filter's on
    /// its cell; `None` when one does not match.
    fn score(
        &self,
        hay: &mut Haystack,
        item: &Item,
        matcher: &mut Matcher,
    ) -> Option<(u32, usize)> {
        let text = hay.of(item);
        let len = text.len();
        let mut score = self.words.score(text, matcher)?;
        for (cell, filter) in &self.filters {
            let cell = item.cells.get(*cell).map_or("", |cell| &cell.text);
            score = score.saturating_add(filter.score(hay.cell(cell), matcher)?);
        }
        Some((score, len))
    }
}

/// The candidates scored in `threads` equal parts, one on this thread,
/// concatenated in order, so in item order.
fn score_split(
    items: &Items,
    candidates: &Candidates<'_>,
    pattern: &Patterns,
    config: &Config,
    threads: usize,
) -> Vec<Scored> {
    let len = candidates.len();
    if threads <= 1 || len == 0 {
        return score(items, candidates, 0..len, pattern, config);
    }
    let part = len.div_ceil(threads);
    thread::scope(|scope| {
        let others: Vec<_> = (part..len)
            .step_by(part)
            .map(|start| {
                let range = start..(start + part).min(len);
                let spawned = thread::Builder::new()
                    .name("querion-rank".to_owned())
                    .spawn_scoped(scope, {
                        let range = range.clone();
                        move || score(items, candidates, range, pattern, config)
                    });
                (range, spawned)
            })
            .collect();
        let mut scored = score(items, candidates, 0..part.min(len), pattern, config);
        for (range, spawned) in others {
            match spawned {
                Ok(handle) => match handle.join() {
                    Ok(part) => scored.extend(part),
                    Err(panic) => std::panic::resume_unwind(panic),
                },
                Err(_) => scored.extend(score(items, candidates, range, pattern, config)),
            }
        }
        scored
    })
}

/// The matches among the candidates at positions `range`.
fn score(
    items: &Items,
    candidates: &Candidates<'_>,
    range: Range<usize>,
    pattern: &Patterns,
    config: &Config,
) -> Vec<Scored> {
    let mut matcher = Matcher::new(config.clone());
    let mut hay = Haystack::default();
    let mut scored = Vec::new();
    let mut one = |n: usize, item: &Item| {
        if let Some((score, len)) = pattern.score(&mut hay, item, &mut matcher) {
            scored.push((Reverse(score.saturating_add(item.bonus)), len, n));
        }
    };
    let earlier = candidates.matched.len();
    let narrowed = candidates
        .matched
        .get(range.start.min(earlier)..range.end.min(earlier))
        .unwrap_or_default();
    for &n in narrowed {
        if let Some(item) = items.get(n) {
            one(n, item);
        }
    }
    let from = candidates.appended.start + range.start.saturating_sub(earlier);
    let to = candidates.appended.start + range.end.saturating_sub(earlier);
    for (n, item) in items.range(from..to) {
        one(n, item);
    }
    scored
}

/// The haystack of one item at a time, in buffers kept between items.
#[derive(Debug, Default)]
struct Haystack {
    text: String,
    chars: Vec<char>,
    cell: Vec<char>,
}

impl Haystack {
    /// As chars, so match indices are char indices. `Utf32Str::new`
    /// folds each grapheme to its first char and keeps some non-ASCII
    /// text as bytes, which would index neither chars nor bytes.
    fn of<'a>(&'a mut self, item: &'a Item) -> Utf32Str<'a> {
        let mut matched = item.cells.iter().filter(|cell| cell.matched);
        let text: &str = match (matched.next(), matched.next()) {
            (None, _) => "",
            (Some(only), None) => &only.text,
            (Some(first), Some(second)) => {
                self.text.clear();
                self.text.push_str(&first.text);
                for cell in std::iter::once(second).chain(matched) {
                    self.text.push_str(GAP);
                    self.text.push_str(&cell.text);
                }
                &self.text
            }
        };
        if text.is_ascii() {
            return Utf32Str::Ascii(text.as_bytes());
        }
        self.chars.clear();
        self.chars.extend(text.chars());
        Utf32Str::Unicode(&self.chars)
    }

    /// One cell's text, as `of` gives a haystack.
    fn cell<'a>(&'a mut self, text: &'a str) -> Utf32Str<'a> {
        if text.is_ascii() {
            return Utf32Str::Ascii(text.as_bytes());
        }
        self.cell.clear();
        self.cell.extend(text.chars());
        Utf32Str::Unicode(&self.cell)
    }
}

/// Haystack char indices, ascending, as cell chars; those in a gap go.
fn cell_chars(item: &Item, indices: &[u32]) -> Vec<CellChar> {
    let mut out = Vec::with_capacity(indices.len());
    let mut indices = indices.iter().map(|&n| n as usize).peekable();
    let mut start = 0;
    for (cell, matched) in item
        .cells
        .iter()
        .enumerate()
        .filter(|(_, cell)| cell.matched)
    {
        let len = matched.chars();
        while let Some(&n) = indices.peek() {
            if n >= start + len {
                break;
            }
            indices.next();
            if let Some(index) = n.checked_sub(start) {
                out.push(CellChar { cell, index });
            }
        }
        start += len + GAP.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use proptest::prelude::*;

    use super::*;
    use crate::picker::item::{Cell, CellStyle, CommandEntry, Run, Target};

    fn files(labels: &[&str]) -> Items {
        labels
            .iter()
            .map(|label| {
                Item::new(
                    [Cell::matched(*label)],
                    Target::Path(PathBuf::from("/r").join(label)),
                )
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
            .map(Item::label)
            .collect()
    }

    fn ranked(labels_in: &[&str], query: &str) -> Vec<String> {
        let items = files(labels_in);
        labels(&items, &rank(&items, query, &paths(), RANK_CAP))
    }

    fn at(cell: usize, index: usize) -> CellChar {
        CellChar { cell, index }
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
        assert_eq!((empty.rows.len(), empty.total), (0, 0));
    }

    #[test]
    fn ties_go_to_the_shorter_haystack_then_item_order() {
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
        assert_eq!(rows[0].indices, [at(0, 4), at(0, 6)]);
        let rows = rank(&items, "x", &paths(), RANK_CAP).rows;
        assert_eq!(rows.len(), 2);
        let combining = rows.iter().find(|row| row.item == 1);
        assert_eq!(
            combining.map(|row| row.indices.clone()),
            Some(vec![at(0, 2)])
        );
        let rows = rank(&items, "\u{e9}t", &paths(), RANK_CAP).rows;
        assert_eq!(rows[0].indices, [at(0, 0), at(0, 1)]);
    }

    fn spots(rows: &[(&str, &str, &str)]) -> Items {
        rows.iter()
            .map(|(letter, place, text)| {
                Item::new(
                    [
                        Cell::styled(*letter, CellStyle::Mark),
                        Cell::file_icon(place),
                        Cell::matched(*place),
                        Cell::new(*text, CellStyle::Dim, true),
                    ],
                    Target::Path(PathBuf::from("/x")),
                )
            })
            .collect()
    }

    #[test]
    fn matched_cells_join_and_indices_map_back_across_them() {
        let items = spots(&[("a", "\u{e9}.rs:1:1", "let x"), ("b", "b.rs:2:1", "fn")]);
        let rows = rank(&items, "rs let", &PickerKind::Marks, RANK_CAP).rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].indices,
            [at(2, 2), at(2, 3), at(3, 0), at(3, 1), at(3, 2)]
        );
        let rows = rank(&items, "a", &PickerKind::Marks, RANK_CAP);
        assert_eq!(rows.total, 0);
        let rows = rank(&items, "fn", &PickerKind::Marks, RANK_CAP).rows;
        assert_eq!(rows[0].indices, [at(3, 0), at(3, 1)]);
    }

    #[test]
    fn a_gap_char_maps_to_no_cell() {
        let item = &spots(&[("a", "ab", "cd")])
            .iter()
            .cloned()
            .collect::<Vec<_>>()[0];
        assert_eq!(
            cell_chars(item, &[0, 1, 2, 3, 4, 5]),
            [at(2, 0), at(2, 1), at(3, 0), at(3, 1)]
        );
        assert_eq!(cell_chars(item, &[9]), []);
    }

    #[test]
    fn a_bonus_decides_between_close_matches_only() {
        let mut items: Vec<Item> = files(&["src/lib.rs", "src/lid.rs", "lib.rs"])
            .iter()
            .cloned()
            .collect();
        let plain = rank(&items.iter().cloned().collect(), "lib", &paths(), RANK_CAP);
        let plain = labels(&items.iter().cloned().collect(), &plain);
        assert_eq!(plain[0], "lib.rs");
        items[0].bonus = 16;
        let boosted: Items = items.into_iter().collect();
        let order = labels(&boosted, &rank(&boosted, "lib", &paths(), RANK_CAP));
        assert_eq!(order[0], "src/lib.rs");
    }

    fn commands(rows: &[(&str, &'static str)]) -> Items {
        rows.iter()
            .map(|(name, doc)| {
                Item::new(
                    [
                        Cell::matched(*name),
                        Cell::styled("space q", CellStyle::Dim),
                        Cell::styled(*doc, CellStyle::Dim),
                    ],
                    Target::Command(CommandEntry {
                        run: Run::Registered("x"),
                        keys: "space q".to_owned(),
                        doc,
                    }),
                )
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
        let names: Vec<String> = ranked
            .rows
            .iter()
            .filter_map(|row| items.get(row.item))
            .map(|item| item.cells[0].text.to_string())
            .collect();
        assert_eq!(names, ["move_line_down", "smell"]);
    }

    /// The ranking before narrowing and threads, kept as the oracle.
    fn oracle(items: &Items, query: &str, kind: &PickerKind, cap: usize) -> (Vec<Row>, usize) {
        let config = match kind {
            PickerKind::Files { .. } | PickerKind::Projects | PickerKind::GitStatus { .. } => {
                Config::DEFAULT.match_paths()
            }
            _ => Config::DEFAULT,
        };
        let mut matcher = Matcher::new(config);
        let query = match kind {
            PickerKind::Files { .. } => prefix::unescape(query),
            _ => query,
        };
        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let mut hay = Haystack::default();
        let mut scored: Vec<Scored> = items
            .iter()
            .enumerate()
            .filter_map(|(n, item)| {
                let text = hay.of(item);
                let score = pattern.score(text, &mut matcher)?;
                Some((Reverse(score.saturating_add(item.bonus)), text.len(), n))
            })
            .collect();
        let total = scored.len();
        scored.sort_unstable();
        scored.truncate(cap);
        let mut indices = Vec::new();
        let rows = scored
            .into_iter()
            .filter_map(|(_, _, n)| {
                let item = items.get(n)?;
                indices.clear();
                pattern.indices(hay.of(item), &mut matcher, &mut indices);
                indices.sort_unstable();
                indices.dedup();
                Some(Row {
                    item: n,
                    indices: cell_chars(item, &indices),
                })
            })
            .collect();
        (rows, total)
    }

    fn row(cells: &[String], bonus: u32) -> Item {
        let mut item = Item::new(
            cells
                .iter()
                .map(|text| Cell::matched(text.as_str()))
                .collect::<Vec<_>>(),
            Target::Path(PathBuf::from("/x")),
        );
        item.bonus = bonus;
        item
    }

    fn text() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop::sample::select(vec![
                'a', 'b', 'A', 'B', '/', '.', ' ', '\u{e9}', '\u{c9}', '\u{301}', '\u{4e2d}',
            ]),
            0..8,
        )
        .prop_map(|chars| chars.into_iter().collect())
    }

    fn rows() -> impl Strategy<Value = Vec<Item>> {
        prop::collection::vec(
            (prop::collection::vec(text(), 1..3), 0u32..3)
                .prop_map(|(cells, bonus)| row(&cells, bonus)),
            0..12,
        )
    }

    #[derive(Debug, Clone)]
    enum Step {
        Type(char),
        Erase,
        Append(Vec<Item>),
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            6 => prop::sample::select(vec![
                'a', 'b', 'A', 'B', '\u{e9}', '\u{c9}', '\u{301}', '/', '.', ' ', '!', '\'', '^', '$', '\\',
            ])
            .prop_map(Step::Type),
            2 => Just(Step::Erase),
            1 => rows().prop_map(Step::Append),
        ]
    }

    fn kinds() -> [PickerKind; 2] {
        [paths(), PickerKind::Jumps]
    }

    proptest! {
        #[test]
        fn narrowing_and_threads_rank_as_from_scratch(
            start in rows(),
            steps in prop::collection::vec(step(), 0..24),
            cap in prop::sample::select(vec![0, 2, RANK_CAP]),
        ) {
            for kind in kinds() {
                for threads in [1, 8] {
                    let mut items = Items::default();
                    items.push(start.clone());
                    let mut query = String::new();
                    let mut shown: Option<Ranked> = None;
                    for step in &steps {
                        match step {
                            Step::Type(c) => query.push(*c),
                            Step::Erase => {
                                query.pop();
                            }
                            Step::Append(more) => items.push(more.clone()),
                        }
                        let candidates = shown
                            .as_ref()
                            .and_then(|shown| shown.narrow.candidates(&items, &query));
                        let ranked = ranked_on(&items, &query, &kind, cap, candidates, threads);
                        let (rows, total) = oracle(&items, &query, &kind, cap);
                        prop_assert_eq!(&*ranked.rows, rows.as_slice(), "{:?}", query);
                        prop_assert_eq!(ranked.total, total);
                        prop_assert_eq!(ranked.narrow.matched.len(), total);
                        shown = Some(ranked);
                    }
                }
            }
        }
    }

    #[test]
    fn a_field_filter_scores_its_cell_and_marks_its_chars() {
        let items = spots(&[
            ("a", "src/a.rs:1:1", "let x"),
            ("b", "test/b.rs:2:1", "let y"),
        ]);
        let found = rank(&items, "%path:src let", &PickerKind::Marks, RANK_CAP);
        assert_eq!(found.total, 1);
        assert_eq!(
            found.rows[0].indices,
            [at(2, 0), at(2, 1), at(2, 2), at(3, 0), at(3, 1), at(3, 2)]
        );
        let letter = rank(&items, "%letter:b", &PickerKind::Marks, RANK_CAP);
        assert_eq!(
            letter.rows.iter().map(|row| row.item).collect::<Vec<_>>(),
            [1]
        );
        let negated = rank(&items, "!%path:test", &PickerKind::Marks, RANK_CAP);
        assert_eq!(
            negated.rows.iter().map(|row| row.item).collect::<Vec<_>>(),
            [0]
        );
        let unknown = rank(&items, "%size:1", &PickerKind::Marks, RANK_CAP);
        assert_eq!((unknown.rows.len(), unknown.total), (0, 0));
        assert!(!extends("%pa", "%path:x"));
        assert!(extends("%path:a", "%path:ab"));
    }

    #[test]
    fn narrowing_is_refused_where_matches_can_come_back() {
        assert!(extends("ab", "abc"));
        assert!(extends("ab", "ab c"));
        assert!(extends("^a", "^ab$"));
        assert!(extends("a\\ ", "a\\ b"));
        assert!(!extends("abc", "ab"));
        assert!(!extends("ab", "xab"));
        assert!(!extends("!a", "!ab"));
        assert!(!extends("a !b", "a !b c"));
        assert!(!extends("ab$", "ab$c"));
        assert!(!extends("a\\", "a\\ b"));
    }

    #[test]
    fn narrowing_needs_the_same_items_with_more_appended() {
        let mut items = files(&["ab", "b"]);
        let first = rank(&items, "a", &paths(), RANK_CAP);
        let narrowed = first.narrow.candidates(&items, "ab");
        assert_eq!(
            narrowed.map(|c| (c.matched.to_vec(), c.appended)),
            Some((vec![0], 2..2))
        );
        items.push(vec![Item::new(
            [Cell::matched("abc")],
            Target::Path(PathBuf::from("/r/abc")),
        )]);
        let narrowed = first.narrow.candidates(&items, "ab");
        assert_eq!(narrowed.map(|c| c.appended), Some(2..3));
        assert_eq!(
            rank_after(&items, "ab", &paths(), RANK_CAP, Some(&first.narrow)).total,
            2
        );
        let replaced = files(&["ab", "b"]);
        assert!(first.narrow.candidates(&replaced, "ab").is_none());
        assert!(first.narrow.candidates(&items, "b").is_none());
    }

    #[test]
    fn large_lists_split_and_rank_the_same() {
        let names: Vec<String> = (0..SPLIT_FROM + 7)
            .map(|n| format!("d{}/f{n}", n % 13))
            .collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let items = files(&refs);
        let first = rank(&items, "f1", &paths(), RANK_CAP);
        let (rows, total) = oracle(&items, "f1", &paths(), RANK_CAP);
        assert_eq!((&*first.rows, first.total), (rows.as_slice(), total));
        let second = rank_after(&items, "f12", &paths(), RANK_CAP, Some(&first.narrow));
        let (rows, total) = oracle(&items, "f12", &paths(), RANK_CAP);
        assert_eq!((&*second.rows, second.total), (rows.as_slice(), total));
    }
}
