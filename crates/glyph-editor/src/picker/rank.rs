use std::cmp::Reverse;
use std::sync::Arc;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::PickerKind;
use super::item::{GAP, Item, Items};

/// Ranked rows kept at most; `Ranked::total` still counts every match.
pub const RANK_CAP: usize = 1000;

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

/// The best matches of one query, at most `RANK_CAP`, best first, and
/// how many items matched in all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ranked {
    pub rows: Arc<[Row]>,
    pub total: usize,
}

/// Every item matching `query` scored, the best `cap` kept in order of
/// score plus the item's bonus, then shorter haystack, then item order.
/// The haystack is the item's matched cells joined by two spaces. The
/// query is fzf syntax as `nucleo_matcher` parses it: words matched
/// separately, `'` exact, `^` prefix, `$` suffix, `!` negation; smart
/// case and smart normalization. Files, projects and changed files
/// score with path bonuses.
#[must_use]
pub fn rank(items: &Items, query: &str, kind: &PickerKind, cap: usize) -> Ranked {
    let config = match kind {
        PickerKind::Files { .. } | PickerKind::Projects | PickerKind::GitStatus { .. } => {
            Config::DEFAULT.match_paths()
        }
        PickerKind::Buffers
        | PickerKind::Commands { .. }
        | PickerKind::Jumps
        | PickerKind::Marks
        | PickerKind::Locations { .. }
        | PickerKind::CodeActions
        | PickerKind::Refs { .. }
        | PickerKind::Remotes { .. } => Config::DEFAULT,
    };
    let mut matcher = Matcher::new(config);
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut hay = Haystack::default();
    let mut scored: Vec<(Reverse<u32>, usize, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(n, item)| {
            let text = hay.of(item);
            let score = pattern.score(text, &mut matcher)?;
            Some((Reverse(score.saturating_add(item.bonus)), text.len(), n))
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
    Ranked { rows, total }
}

/// The haystack of one item at a time, in buffers kept between items.
#[derive(Debug, Default)]
struct Haystack {
    text: String,
    chars: Vec<char>,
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
        assert_eq!(empty, Ranked::default());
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
            [at(1, 2), at(1, 3), at(2, 0), at(2, 1), at(2, 2)]
        );
        let rows = rank(&items, "a", &PickerKind::Marks, RANK_CAP);
        assert_eq!(rows.total, 0);
        let rows = rank(&items, "fn", &PickerKind::Marks, RANK_CAP).rows;
        assert_eq!(rows[0].indices, [at(2, 0), at(2, 1)]);
    }

    #[test]
    fn a_gap_char_maps_to_no_cell() {
        let item = &spots(&[("a", "ab", "cd")])
            .iter()
            .cloned()
            .collect::<Vec<_>>()[0];
        assert_eq!(
            cell_chars(item, &[0, 1, 2, 3, 4, 5]),
            [at(1, 0), at(1, 1), at(2, 0), at(2, 1)]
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
}
