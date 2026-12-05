//! Completion items from a directory's entries, a database's schema and
//! the words of the open documents: ranking against the typed word,
//! snippet text made plain, and the edits accepting one makes.

use std::cmp::Reverse;

use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use querion_core::{Edit, RopeSlice};

use crate::motion::{Class, class_of};
use crate::path_complete;
use crate::popup::Doc;

/// Where a menu item comes from; the menu shows them in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Source {
    /// An entry of the directory a path before the cursor names.
    Path,
    /// A name of the schema of the database a document is bound to.
    Database,
    #[default]
    Words,
}

/// The `CompletionItemKind` of text, which word items show.
pub const TEXT_KIND: u32 = 1;

/// One item of a completion answer, its ranges in chars of the text the
/// request was made on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompletionItem {
    pub source: Source,
    /// Its rank among its source's items before the score: a
    /// database's columns before its functions and keywords.
    pub tier: u8,
    pub label: String,
    /// The `CompletionItemKind` number.
    pub kind: Option<u32>,
    /// `labelDetails.detail`, shown after the label.
    pub label_detail: Option<String>,
    /// `labelDetails.description`, shown after `label_detail`.
    pub label_description: Option<String>,
    /// The item's `detail`, such as its type.
    pub detail: Option<String>,
    pub documentation: Option<Doc>,
    pub preselect: bool,
    pub filter_text: Option<String>,
    pub insert_text: Option<String>,
    /// The text is snippet syntax.
    pub snippet: bool,
}

impl CompletionItem {
    /// The two-letter tag of its kind, empty for none.
    #[must_use]
    pub const fn kind_tag(&self) -> &'static str {
        match self.kind {
            Some(kind) => kind_tag(kind),
            None => "",
        }
    }

    /// What is shown dimmed after the label: the label details, else
    /// the detail.
    #[must_use]
    pub fn shown_detail(&self) -> Option<String> {
        let joined = [
            self.label_detail.as_deref(),
            self.label_description.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        if !joined.is_empty() {
            return Some(joined);
        }
        self.detail.clone().filter(|detail| !detail.is_empty())
    }

    fn filter(&self) -> &str {
        self.filter_text.as_deref().unwrap_or(&self.label)
    }

    /// A word item: `word` with `detail`, the document it is from.
    #[must_use]
    pub fn word(word: String, detail: Option<String>) -> Self {
        Self {
            source: Source::Words,
            label: word,
            kind: Some(TEXT_KIND),
            detail,
            ..Self::default()
        }
    }

    /// The text accepting inserts.
    #[must_use]
    pub fn new_text(&self) -> &str {
        self.insert_text.as_deref().unwrap_or(&self.label)
    }
}

/// `CompletionItemKind` to a two-letter tag.
#[must_use]
pub const fn kind_tag(kind: u32) -> &'static str {
    match kind {
        1 => "tx",
        2 => "md",
        3 => "fn",
        4 => "ct",
        5 => "fd",
        6 => "va",
        7 => "cl",
        8 => "if",
        9 => "mo",
        10 => "pr",
        11 => "un",
        12 => "vl",
        13 => "en",
        14 => "kw",
        15 => "sn",
        16 => "co",
        17 => "fi",
        18 => "rf",
        19 => "fo",
        20 => "em",
        21 => "cn",
        22 => "st",
        23 => "ev",
        24 => "op",
        25 => "tp",
        _ => "  ",
    }
}

/// What an item ranks by, in order, with its index last.
type Ranked = (Source, u8, bool, bool, Reverse<u32>, usize);

/// The items matching `query` as indices, best first: by source, then
/// tier, folders before files among path items, then by score, then in
/// their order; with an empty query the preselected first.
#[must_use]
pub fn rank(items: &[CompletionItem], query: &str) -> Vec<usize> {
    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::new(
        query,
        CaseMatching::Smart,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut buf = Vec::new();
    let empty = query.is_empty();
    let mut scored: Vec<Ranked> = items
        .iter()
        .enumerate()
        .filter_map(|(n, item)| {
            let score = if empty {
                0
            } else {
                pattern.score(haystack(item.filter(), &mut buf), &mut matcher)?
            };
            Some((
                item.source,
                item.tier,
                item.source == Source::Path && !path_complete::is_folder(item),
                !(empty && item.preselect),
                Reverse(score),
                n,
            ))
        })
        .collect();
    scored.sort_unstable();
    scored.into_iter().map(|(_, _, _, _, _, n)| n).collect()
}

/// The chars of `label` the query matches, sorted.
#[must_use]
pub fn matched(label: &str, query: &str) -> Vec<u32> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::new(
        query,
        CaseMatching::Smart,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut buf = Vec::new();
    let mut indices = Vec::new();
    pattern.indices(haystack(label, &mut buf), &mut matcher, &mut indices);
    indices.sort_unstable();
    indices.dedup();
    indices
}

/// `matched` for every label, with one matcher.
#[must_use]
pub fn matched_all<'a>(labels: impl IntoIterator<Item = &'a str>, query: &str) -> Vec<Vec<u32>> {
    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::new(
        query,
        CaseMatching::Smart,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut buf = Vec::new();
    labels
        .into_iter()
        .map(|label| {
            let mut indices = Vec::new();
            if !query.is_empty() {
                pattern.indices(haystack(label, &mut buf), &mut matcher, &mut indices);
                indices.sort_unstable();
                indices.dedup();
            }
            indices
        })
        .collect()
}

pub(crate) fn haystack<'a>(label: &'a str, buf: &'a mut Vec<char>) -> Utf32Str<'a> {
    if label.is_ascii() {
        return Utf32Str::Ascii(label.as_bytes());
    }
    buf.clear();
    buf.extend(label.chars());
    Utf32Str::Unicode(buf)
}

/// Where the word ending at `pos` starts: back over word chars.
#[must_use]
pub fn word_start(text: RopeSlice<'_>, pos: usize) -> usize {
    let mut start = pos;
    while start > 0 && class_of(text.char(start - 1)) == Class::Word {
        start -= 1;
    }
    start
}

/// Whether `text[from..to]` is all word chars.
#[must_use]
pub fn is_word(text: RopeSlice<'_>, from: usize, to: usize) -> bool {
    from <= to
        && to <= text.len_chars()
        && text
            .slice(from..to)
            .chars()
            .all(|c| class_of(c) == Class::Word)
}

/// Snippet syntax as plain text: tabstops dropped, placeholders and
/// variables replaced by their default, the first of a choice kept; with
/// the char offset of `$0` in it, if there is one.
#[must_use]
pub fn plain_snippet(snippet: &str) -> (String, Option<usize>) {
    crate::snippet::plain(snippet)
}

/// The edits accepting `text` makes: `start..cursor` of the primary
/// cursor replaced, then the same at every other cursor whose text
/// before it is the primary's replaced text; sorted, none overlapping.
#[must_use]
pub fn accept_edits(
    text: RopeSlice<'_>,
    start: usize,
    primary: usize,
    others: &[usize],
    new_text: &str,
) -> Vec<Edit> {
    let start = start.min(primary);
    let replaced: String = text.slice(start..primary).chars().collect();
    let len = primary - start;
    let mut main: Vec<(usize, usize)> = vec![(start, primary)];
    for &pos in others {
        if pos < len || pos == primary {
            continue;
        }
        let from = pos - len;
        if text.slice(from..pos).chars().eq(replaced.chars()) {
            main.push((from, pos));
        }
    }
    main.sort_unstable();
    main.dedup();
    let mut edits: Vec<Edit> = Vec::new();
    let mut end = 0;
    for (from, to) in main {
        if edits.is_empty() || from >= end {
            edits.push(Edit::replace(from, to, new_text));
            end = to;
        }
    }
    edits
}

#[cfg(test)]
mod tests {
    use querion_core::Rope;

    use super::*;

    fn item(label: &str) -> CompletionItem {
        CompletionItem {
            label: label.to_owned(),
            ..CompletionItem::default()
        }
    }

    fn labels(items: &[CompletionItem], query: &str) -> Vec<String> {
        rank(items, query)
            .into_iter()
            .map(|n| items[n].label.clone())
            .collect()
    }

    #[test]
    fn ranked_by_score_then_order() {
        let items = vec![
            item("into_iter"),
            item("iter"),
            item("iter_mut"),
            item("len"),
            CompletionItem {
                filter_text: Some("zz".to_owned()),
                ..item("iterate")
            },
        ];
        assert_eq!(labels(&items, "iter"), ["iter", "iter_mut", "into_iter"]);
        assert_eq!(labels(&items, "zz"), ["iterate"]);
        assert_eq!(labels(&items, "qq"), Vec::<String>::new());
        let same = vec![item("b"), item("a"), item("b")];
        assert_eq!(rank(&same, ""), [0, 1, 2]);
    }

    #[test]
    fn database_items_come_before_words_which_keep_their_order() {
        let database = |label: &str| CompletionItem {
            source: Source::Database,
            ..item(label)
        };
        let items = vec![
            CompletionItem::word("iterate".to_owned(), None),
            CompletionItem::word("item".to_owned(), Some("b.md".to_owned())),
            database("zitem"),
            database("item_mut"),
        ];
        assert_eq!(
            labels(&items, "it"),
            ["item_mut", "zitem", "iterate", "item"]
        );
        assert_eq!(labels(&items, ""), ["zitem", "item_mut", "iterate", "item"]);
        assert_eq!(items[1].kind_tag(), "tx");
        assert_eq!(items[1].shown_detail().as_deref(), Some("b.md"));
        assert_eq!(items[1].new_text(), "item");
    }

    #[test]
    fn path_items_lead_with_folders_first_then_by_score() {
        let path = |label: &str, kind| CompletionItem {
            source: Source::Path,
            kind: Some(kind),
            ..item(label)
        };
        let items = vec![
            item("main_server"),
            path("main.rs", path_complete::FILE_KIND),
            path("amain_dir/", path_complete::FOLDER_KIND),
            path("main/", path_complete::FOLDER_KIND),
            path("amain.rs", path_complete::FILE_KIND),
        ];
        assert_eq!(
            labels(&items, ""),
            ["amain_dir/", "main/", "main.rs", "amain.rs", "main_server"]
        );
        assert_eq!(
            labels(&items, "main"),
            ["main/", "amain_dir/", "main.rs", "amain.rs", "main_server"]
        );
    }

    #[test]
    fn preselected_items_lead_an_empty_query() {
        let items = vec![
            item("a"),
            CompletionItem {
                preselect: true,
                ..item("z")
            },
        ];
        assert_eq!(labels(&items, ""), ["z", "a"]);
        assert_eq!(labels(&items, "a"), ["a"]);
    }

    #[test]
    fn matched_chars_of_the_label() {
        assert_eq!(matched("into_iter", "it"), [5, 6]);
        assert_eq!(matched("len", "ln"), [0, 2]);
        assert_eq!(matched("len", ""), Vec::<u32>::new());
        assert_eq!(matched("été", "t"), [1]);
        assert_eq!(
            matched_all(["into_iter", "len"], "it"),
            [vec![5, 6], Vec::new()]
        );
    }

    #[test]
    fn kinds_have_tags() {
        let tags: Vec<&str> = (0..=26).map(kind_tag).collect();
        assert_eq!(
            tags,
            [
                "  ", "tx", "md", "fn", "ct", "fd", "va", "cl", "if", "mo", "pr", "un", "vl", "en",
                "kw", "sn", "co", "fi", "rf", "fo", "em", "cn", "st", "ev", "op", "tp", "  "
            ]
        );
        assert_eq!(kind_tag(99), "  ");
        assert_eq!(item("x").kind_tag(), "");
        let field = CompletionItem {
            kind: Some(5),
            ..item("x")
        };
        assert_eq!(field.kind_tag(), "fd");
        let detailed = CompletionItem {
            detail: Some("fn()".to_owned()),
            ..item("x")
        };
        assert_eq!(detailed.shown_detail().as_deref(), Some("fn()"));
        let labelled = CompletionItem {
            label_detail: Some("(…)".to_owned()),
            ..detailed
        };
        assert_eq!(labelled.shown_detail().as_deref(), Some("(…)"));
        let described = CompletionItem {
            label_description: Some(" fn(&self) ".to_owned()),
            ..labelled
        };
        assert_eq!(described.shown_detail().as_deref(), Some("(…) fn(&self)"));
    }

    #[test]
    fn words_end_at_the_cursor() {
        let rope = Rope::from_str("a.foo_bar(x");
        let text = rope.slice(..);
        assert_eq!(word_start(text, 9), 2);
        assert_eq!(word_start(text, 2), 2);
        assert_eq!(word_start(text, 1), 0);
        assert!(is_word(text, 2, 9));
        assert!(!is_word(text, 1, 9));
        assert!(is_word(text, 4, 4));
        assert!(!is_word(text, 5, 4));
    }

    #[test]
    fn snippets_become_plain_text() {
        assert_eq!(plain_snippet("foo($1)$0"), ("foo()".to_owned(), Some(5)));
        assert_eq!(plain_snippet("foo($0)"), ("foo()".to_owned(), Some(4)));
        assert_eq!(
            plain_snippet("let ${1:x} = ${2:y};"),
            ("let x = y;".to_owned(), None)
        );
        assert_eq!(
            plain_snippet("${1:outer ${2:inner}} end${0}"),
            ("outer inner end".to_owned(), Some(15))
        );
        assert_eq!(
            plain_snippet(r"cost \$5 \} \\"),
            (r"cost $5 } \".to_owned(), None)
        );
        assert_eq!(plain_snippet("${1|one,two|}"), ("one".to_owned(), None));
        assert_eq!(
            plain_snippet("$TM_FILENAME ${VAR:def}"),
            (" def".to_owned(), None)
        );
        assert_eq!(plain_snippet("a $ b ${"), ("a $ b ${".to_owned(), None));
        assert_eq!(
            plain_snippet("loop {\n    $0\n}"),
            ("loop {\n    \n}".to_owned(), Some(11))
        );
    }

    #[test]
    fn snippet_edge_cases() {
        assert_eq!(plain_snippet("a$1b"), ("ab".to_owned(), None));
        assert_eq!(plain_snippet("a$0b$0c"), ("abc".to_owned(), Some(1)));
        assert_eq!(plain_snippet(r"${1|a\,b,c|}"), ("a,b".to_owned(), None));
        assert_eq!(plain_snippet("${1/a/b/}x"), ("x".to_owned(), None));
        assert_eq!(
            plain_snippet("${TM_FILENAME/a/b/}x"),
            ("x".to_owned(), None)
        );
    }

    #[test]
    fn accept_replaces_the_word_at_matching_cursors() {
        let rope = Rope::from_str("ab x ab y ac");
        let text = rope.slice(..);
        let edits = accept_edits(text, 0, 2, &[7, 12], "abc");
        assert_eq!(
            edits,
            [Edit::replace(0, 2, "abc"), Edit::replace(5, 7, "abc")]
        );
    }

    #[test]
    fn cursors_before_the_primary_word_are_skipped() {
        let rope = Rope::from_str("x ab");
        let edits = accept_edits(rope.slice(..), 2, 4, &[1, 4], "abc");
        assert_eq!(edits, [Edit::replace(2, 4, "abc")]);
    }
}
